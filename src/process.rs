use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use command_group::{AsyncCommandGroup, AsyncGroupChild};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::watch;

use crate::error::AgentError;

pub const OUTPUT_LIMIT: usize = 10 * 1024 * 1024;
const MIN_TAIL_WAIT: Duration = Duration::from_millis(100);

/// One streamed line parsed into an event by an adapter.
#[derive(Debug, Clone, Default)]
pub struct StreamEvent {
    pub text: Option<String>,
    pub session_id: Option<String>,
    pub error: Option<String>,
    pub new_message: bool,
}

/// Fully resolved command to run.
#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub argv: Vec<String>,
    pub stdin: Option<String>,
    pub cwd: std::path::PathBuf,
    pub env: Vec<(String, String)>,
    pub binary_not_found: String,
}

/// Result of a completed non-streaming command.
#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub stdout: String,
    pub stderr: String,
    pub status: Option<i32>,
    pub cancelled: bool,
}

/// Handle that cancels a running process tree.
#[derive(Clone, Debug)]
pub struct CancelHandle {
    tx: Arc<watch::Sender<bool>>,
}

impl CancelHandle {
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        Self { tx: Arc::new(tx) }
    }

    pub fn cancel(&self) {
        let _ = self.tx.send(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.tx.subscribe()
    }
}

impl Default for CancelHandle {
    fn default() -> Self {
        Self::new()
    }
}

/// Environment for a child process: inherited environment minus secrets, plus
/// adapter overrides.
pub fn child_env(overrides: &[(String, String)], secret_vars: &[String]) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| {
            !secret_vars.iter().any(|s| s == k)
                && k != "A2A_AUTH_TOKEN"
                && !k.to_ascii_uppercase().contains("AUTH_TOKEN")
        })
        .collect();
    for (k, v) in overrides {
        if secret_vars.iter().any(|s| s == k)
            || k == "A2A_AUTH_TOKEN"
            || k.to_ascii_uppercase().contains("AUTH_TOKEN")
        {
            continue;
        }
        env.retain(|(ek, _)| ek != k);
        env.push((k.clone(), v.clone()));
    }
    env
}

fn build_command(spec: &CommandSpec, secret_vars: &[String]) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(&spec.argv[0]);
    cmd.args(&spec.argv[1..]);
    cmd.current_dir(&spec.cwd);
    cmd.stdin(if spec.stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.env_clear();
    for (k, v) in child_env(&spec.env, secret_vars) {
        cmd.env(k, v);
    }
    cmd
}

async fn spawn_group(
    spec: &CommandSpec,
    secret_vars: &[String],
) -> Result<AsyncGroupChild, AgentError> {
    if !Path::new(&spec.cwd).is_dir() {
        return Err(AgentError::internal(format!(
            "Working directory does not exist: '{}'",
            spec.cwd.display()
        )));
    }
    let mut cmd = build_command(spec, secret_vars);
    let mut builder = cmd.group();
    builder.kill_on_drop(true);
    match builder.spawn() {
        Ok(child) => Ok(child),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(AgentError::internal(spec.binary_not_found.clone()))
        }
        Err(err) => Err(AgentError::internal(format!(
            "Failed to start command: {err}"
        ))),
    }
}

async fn write_stdin(mut stdin: Option<tokio::process::ChildStdin>, data: Option<String>) {
    if let (Some(mut pipe), Some(text)) = (stdin.take(), data) {
        let _ = pipe.write_all(text.as_bytes()).await;
        let _ = pipe.shutdown().await;
    }
}

/// Run a command to completion with a whole-run deadline and cancellation.
pub async fn run_command(
    spec: &CommandSpec,
    timeout: Duration,
    timeout_seconds: f64,
    secret_vars: &[String],
    cancel: &CancelHandle,
) -> Result<CommandOutput, AgentError> {
    if cancel.is_cancelled() {
        return Err(AgentError::Cancelled(
            "Task cancelled before execution started".to_owned(),
        ));
    }
    let mut child = spawn_group(spec, secret_vars).await?;
    let stdin = child.inner().stdin.take();
    let stdout = child.inner().stdout.take().expect("piped stdout");
    let stderr = child.inner().stderr.take().expect("piped stderr");

    let stdin_task = tokio::spawn(write_stdin(stdin, spec.stdin.clone()));
    let stdout_task = tokio::spawn(read_limited(stdout));
    let stderr_task = tokio::spawn(read_limited(stderr));

    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let mut cancel_rx = cancel.subscribe();

    let status = tokio::select! {
        biased;
        _ = cancel_rx.changed() => {
            if *cancel_rx.borrow() {
                kill_child(&mut child).await;
                let _ = stdin_task.await;
                return Err(AgentError::Cancelled("Task was killed by cancel request".to_owned()));
            }
            // Sender dropped without cancelling; continue waiting.

            child.wait().await.map_err(|e| AgentError::internal(format!("Command wait failed: {e}")))?
        }
        _ = &mut deadline => {
            kill_child(&mut child).await;
            let _ = stdin_task.await;
            return Err(AgentError::timeout(timeout_seconds));
        }
        result = child.wait() => {
            result.map_err(|e| AgentError::internal(format!("Command wait failed: {e}")))?
        }
    };

    let _ = stdin_task.await;
    let (stdout_bytes, stdout_truncated) = stdout_task.await.unwrap_or_default();
    let (stderr_bytes, _) = stderr_task.await.unwrap_or_default();
    if stdout_truncated {
        return Err(AgentError::internal("Command output exceeded limit"));
    }
    Ok(CommandOutput {
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).trim().to_owned(),
        status: status.code(),
        cancelled: cancel.is_cancelled(),
    })
}

async fn kill_child(child: &mut AsyncGroupChild) {
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

async fn read_limited<R: tokio::io::AsyncRead + Unpin>(mut reader: R) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    let mut truncated = false;
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if out.len() + n > OUTPUT_LIMIT {
                    let remaining = OUTPUT_LIMIT.saturating_sub(out.len());
                    out.extend_from_slice(&buf[..remaining]);
                    truncated = true;
                    continue;
                }
                out.extend_from_slice(&buf[..n]);
            }
            Err(_) => break,
        }
    }
    (out, truncated)
}

/// Handle for a running streaming subprocess.
pub struct StreamingChild {
    pub child: AsyncGroupChild,
    pub stderr_task: tokio::task::JoinHandle<(Vec<u8>, bool)>,
    pub stdin_task: tokio::task::JoinHandle<()>,
}

impl StreamingChild {
    pub async fn kill(&mut self) {
        let _ = self.child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

/// Spawn a persistent RPC command with piped stdin, stdout and stderr.
pub async fn spawn_rpc(
    spec: &CommandSpec,
    secret_vars: &[String],
) -> Result<
    (
        AsyncGroupChild,
        tokio::process::ChildStdout,
        tokio::process::ChildStderr,
    ),
    AgentError,
> {
    if !Path::new(&spec.cwd).is_dir() {
        return Err(AgentError::internal(format!(
            "Working directory does not exist: '{}'",
            spec.cwd.display()
        )));
    }
    let mut cmd = build_command(spec, secret_vars);
    cmd.stdin(Stdio::piped());
    let mut builder = cmd.group();
    builder.kill_on_drop(true);
    let mut child = match builder.spawn() {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(AgentError::internal(spec.binary_not_found.clone()));
        }
        Err(err) => {
            return Err(AgentError::internal(format!(
                "Failed to start command: {err}"
            )));
        }
    };
    let stdout = child.inner().stdout.take().expect("piped stdout");
    let stderr = child.inner().stderr.take().expect("piped stderr");
    Ok((child, stdout, stderr))
}

/// Spawn a streaming command, feeding stdin concurrently.
pub async fn spawn_streaming(
    spec: &CommandSpec,
    secret_vars: &[String],
) -> Result<StreamingChild, AgentError> {
    let mut child = spawn_group(spec, secret_vars).await?;
    let stdin = child.inner().stdin.take();
    let stderr = child.inner().stderr.take().expect("piped stderr");
    let stdin_task = tokio::spawn(write_stdin(stdin, spec.stdin.clone()));
    let stderr_task = tokio::spawn(read_limited(stderr));
    Ok(StreamingChild {
        child,
        stderr_task,
        stdin_task,
    })
}

/// Outcome of a streaming command run.
pub struct StreamRunOutcome {
    pub yielded_any: bool,
    pub stderr: String,
    pub status: Option<i32>,
    pub cancelled: bool,
    pub tail_timed_out: bool,
    pub killed_for_retry: bool,
}

/// Run a streaming command, invoking `on_line` for every non-empty stdout line.
///
/// Returns when stdout closes and the process exits. A line handler error is
/// returned immediately after killing the process tree.
pub async fn run_streaming<F>(
    spec: &CommandSpec,
    timeout: Duration,
    timeout_seconds: f64,
    secret_vars: &[String],
    cancel: &CancelHandle,
    mut on_line: F,
) -> Result<StreamRunOutcome, AgentError>
where
    F: FnMut(&str) -> Result<StreamLineAction, AgentError>,
{
    if cancel.is_cancelled() {
        return Err(AgentError::Cancelled(
            "Task cancelled before execution started".to_owned(),
        ));
    }
    let mut running = spawn_streaming(spec, secret_vars).await?;
    let stdout = running.child.inner().stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let mut yielded_any = false;
    let mut killed_for_retry = false;
    let deadline = tokio::time::Instant::now() + timeout;
    let mut cancel_rx = cancel.subscribe();
    let mut tail_timed_out = false;

    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            running.kill().await;
            return Err(AgentError::timeout(timeout_seconds));
        }
        line.clear();
        let read = tokio::select! {
            biased;
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    running.kill().await;
                    let _ = running.stdin_task.await;
                    return Err(AgentError::Cancelled("Task was killed by cancel request".to_owned()));
                }
                continue;
            }
            _ = tokio::time::sleep(remaining) => {
                running.kill().await;
                return Err(AgentError::timeout(timeout_seconds));
            }
            res = reader.read_line(&mut line) => res,
        };
        let n = match read {
            Ok(n) => n,
            Err(e) => {
                running.kill().await;
                return Err(AgentError::internal(format!(
                    "Failed to read command output: {e}"
                )));
            }
        };
        if n == 0 {
            break;
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        match on_line(text) {
            Ok(StreamLineAction::Continue { yielded }) => {
                if yielded {
                    yielded_any = true;
                }
            }
            Ok(StreamLineAction::StopForRetry) => {
                killed_for_retry = true;
                running.kill().await;
                break;
            }
            Ok(StreamLineAction::Stop) => {
                running.kill().await;
                break;
            }
            Err(err) => {
                running.kill().await;
                return Err(err);
            }
        }
    }

    if !killed_for_retry {
        // stdout closed; wait for the process and helpers bounded by the same deadline.
        let remaining = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .max(MIN_TAIL_WAIT);
        let wait = tokio::time::timeout(remaining, running.child.wait()).await;
        if wait.is_err() {
            tail_timed_out = true;
            running.kill().await;
        }
    }
    let _ = running.stdin_task.await;
    let (stderr_bytes, _) = running.stderr_task.await.unwrap_or_default();
    let status = running
        .child
        .try_wait()
        .ok()
        .flatten()
        .and_then(|s| s.code());
    if tail_timed_out {
        return Err(AgentError::timeout(timeout_seconds));
    }
    Ok(StreamRunOutcome {
        yielded_any,
        stderr: String::from_utf8_lossy(&stderr_bytes).trim().to_owned(),
        status,
        cancelled: cancel.is_cancelled(),
        tail_timed_out,
        killed_for_retry,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamLineAction {
    Continue { yielded: bool },
    StopForRetry,
    Stop,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(command: &str) -> CommandSpec {
        if cfg!(windows) {
            CommandSpec {
                argv: vec!["cmd".to_owned(), "/C".to_owned(), command.to_owned()],
                stdin: None,
                cwd: std::env::current_dir().unwrap(),
                env: Vec::new(),
                binary_not_found: "shell not found".to_owned(),
            }
        } else {
            CommandSpec {
                argv: vec!["sh".to_owned(), "-c".to_owned(), command.to_owned()],
                stdin: None,
                cwd: std::env::current_dir().unwrap(),
                env: Vec::new(),
                binary_not_found: "shell not found".to_owned(),
            }
        }
    }

    #[tokio::test]
    async fn runs_command_with_stdin_and_env() {
        let mut spec = shell(if cfg!(windows) {
            "findstr /R \".*\" & echo %ANY_A2A_TEST_ENV%"
        } else {
            "cat; echo $ANY_A2A_TEST_ENV"
        });
        spec.stdin = Some("hello\n".to_owned());
        spec.env = vec![("ANY_A2A_TEST_ENV".to_owned(), "world".to_owned())];
        let cancel = CancelHandle::new();
        let out = run_command(&spec, Duration::from_secs(10), 10.0, &[], &cancel)
            .await
            .unwrap();
        assert_eq!(out.status, Some(0));
        let lines: Vec<&str> = out
            .stdout
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(lines, vec!["hello", "world"]);
    }

    #[tokio::test]
    async fn strips_auth_token_env() {
        let mut spec = shell(if cfg!(windows) {
            "echo %A2A_AUTH_TOKEN%"
        } else {
            "echo ${A2A_AUTH_TOKEN:-absent}"
        });
        spec.env = vec![("A2A_AUTH_TOKEN".to_owned(), "secret".to_owned())];
        let cancel = CancelHandle::new();
        let out = run_command(&spec, Duration::from_secs(10), 10.0, &[], &cancel)
            .await
            .unwrap();
        assert!(!out.stdout.contains("secret"));
    }

    #[tokio::test]
    async fn times_out_and_cancels() {
        let spec = shell(if cfg!(windows) {
            "ping -n 30 127.0.0.1 >NUL"
        } else {
            "sleep 30"
        });
        let cancel = CancelHandle::new();
        let start = std::time::Instant::now();
        let err = run_command(&spec, Duration::from_millis(200), 0.2, &[], &cancel)
            .await
            .unwrap_err();
        assert!(matches!(err, AgentError::Timeout(_)));
        assert!(start.elapsed() < Duration::from_secs(5));

        let cancel = CancelHandle::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            c2.cancel();
        });
        let err = run_command(&spec, Duration::from_secs(30), 30.0, &[], &cancel)
            .await
            .unwrap_err();
        assert!(matches!(err, AgentError::Cancelled(_)));
    }

    #[tokio::test]
    async fn missing_binary_uses_message() {
        let spec = CommandSpec {
            argv: vec!["definitely-not-a-real-binary-xyz".to_owned()],
            stdin: None,
            cwd: std::env::current_dir().unwrap(),
            env: Vec::new(),
            binary_not_found: "custom not found".to_owned(),
        };
        let cancel = CancelHandle::new();
        let err = run_command(&spec, Duration::from_secs(5), 5.0, &[], &cancel)
            .await
            .unwrap_err();
        assert_eq!(err.message(), "custom not found");
    }

    #[tokio::test]
    async fn streams_lines() {
        let spec = shell(if cfg!(windows) {
            "echo one & echo two"
        } else {
            "printf 'one\\ntwo\\n'"
        });
        let cancel = CancelHandle::new();
        let mut seen = Vec::new();
        let outcome = run_streaming(&spec, Duration::from_secs(10), 10.0, &[], &cancel, |line| {
            seen.push(line.to_owned());
            Ok(StreamLineAction::Continue { yielded: true })
        })
        .await
        .unwrap();
        assert_eq!(seen, vec!["one", "two"]);
        assert!(outcome.yielded_any);
    }
}
