use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Mutex as AsyncMutex;

use crate::agent::{
    Agent, AgentMetadata, AgentResult, BoxFuture, InvokeRequest, StreamChunk, StreamStream,
};
use crate::error::AgentError;
use crate::process::{CancelHandle, CommandSpec, StreamEvent, spawn_streaming};

use super::session::SessionStore;

/// A parsed non-streaming result from a CLI transcript.
#[derive(Debug, Clone, Default)]
pub struct ParsedOutput {
    pub text: String,
    pub session_id: Option<String>,
    pub parts: Vec<a2a_protocol_types::message::Part>,
}

/// Registry of active task cancellations for CLI adapters.
#[derive(Default)]
pub struct ActiveRuns {
    inner: Mutex<HashMap<String, CancelHandle>>,
}

impl ActiveRuns {
    pub fn register(&self, task_id: &str) -> CancelHandle {
        let handle = CancelHandle::new();
        if let Ok(mut map) = self.inner.lock() {
            map.insert(task_id.to_owned(), handle.clone());
        }
        handle
    }

    pub fn remove(&self, task_id: &str) {
        if let Ok(mut map) = self.inner.lock() {
            map.remove(task_id);
        }
    }

    pub fn cancel(&self, task_id: &str) -> bool {
        let handle = self.inner.lock().ok().and_then(|m| m.get(task_id).cloned());
        match handle {
            Some(h) => {
                h.cancel();
                true
            }
            None => false,
        }
    }
}

/// Shared state for one-shot CLI adapters.
pub struct CliAdapterCore {
    pub working_dir: std::path::PathBuf,
    pub timeout: Duration,
    pub timeout_seconds: f64,
    pub env: Vec<(String, String)>,
    pub secret_vars: Vec<String>,
    pub sessions: SessionStore,
    pub active: ActiveRuns,
    pub context_locks: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

impl CliAdapterCore {
    pub fn new(
        working_dir: std::path::PathBuf,
        timeout_seconds: f64,
        env: Vec<(String, String)>,
        secret_vars: Vec<String>,
        sessions: SessionStore,
    ) -> Self {
        Self {
            working_dir,
            timeout: Duration::from_secs_f64(timeout_seconds.max(0.001)),
            timeout_seconds,
            env,
            secret_vars,
            sessions,
            active: ActiveRuns::default(),
            context_locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn lock_for(&self, key: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self.context_locks.lock().expect("locks mutex poisoned");
        locks
            .entry(key.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    pub fn command(
        &self,
        argv: Vec<String>,
        stdin: Option<String>,
        binary_not_found: String,
    ) -> CommandSpec {
        CommandSpec {
            argv,
            stdin,
            cwd: self.working_dir.clone(),
            env: self.env.clone(),
            binary_not_found,
        }
    }

    pub async fn run(
        &self,
        task_id: &str,
        spec: &CommandSpec,
    ) -> Result<crate::process::CommandOutput, AgentError> {
        let cancel = self.active.register(task_id);
        let result = crate::process::run_command(
            spec,
            self.timeout,
            self.timeout_seconds,
            &self.secret_vars,
            &cancel,
        )
        .await;
        self.active.remove(task_id);
        result
    }

    pub async fn cancel(&self, task_id: &str) -> Result<(), AgentError> {
        self.active.cancel(task_id);
        Ok(())
    }
}

/// Hooks for a one-shot (non-streaming or streaming) CLI adapter.
pub trait CliHooks: Send + Sync {
    fn binary_not_found(&self) -> String;

    /// Build argv and stdin for a turn; `session` is the stored session id, if any.
    fn build_command(
        &self,
        prompt: &str,
        images: &[crate::image_input::InlineImage],
        session: Option<&str>,
        context_id: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>), AgentError>;

    /// Parse successful stdout.
    fn parse_output(&self, stdout: &str) -> Result<ParsedOutput, AgentError>;

    /// Error detail to prefer over stderr on non-zero exit.
    fn extract_error(&self, _stdout: &str) -> Option<String> {
        None
    }

    /// Whether stdout/stderr indicates a stale session.
    fn is_stale_session(&self, _stdout: &str, _stderr: &str) -> bool {
        false
    }

    /// Text to parse on success; defaults to stdout.
    fn select_output<'a>(&self, stdout: &'a str, _stderr: &str) -> &'a str {
        stdout
    }

    fn validate_prompt(&self, _prompt: &str) -> Result<(), AgentError> {
        Ok(())
    }

    /// Whether the adapter supports streaming output.
    fn supports_streaming(&self) -> bool {
        false
    }

    /// Parse one stdout line into a stream event.
    fn handle_stream_line(&self, _line: &str, _state: &mut StreamRunState) -> Option<StreamEvent> {
        None
    }

    /// Whether an error line or stderr indicates a stale session during streaming.
    fn is_stale_stream(&self, _line: &str) -> bool {
        false
    }

    /// Extra check after a resumed stream ended with no output.
    fn is_stale_after_run(&self, _state: &StreamRunState, _stderr: &str) -> bool {
        false
    }
}

/// Per-run state passed to stream line handlers.
#[derive(Debug, Default)]
pub struct StreamRunState {
    pub started: bool,
    pub any_event: bool,
    pub result_seen: bool,
    pub text_seen: bool,
    pub resumed_id: Option<String>,
    pub image_session_id: Option<String>,
}

/// Invoke a CLI adapter with stale-session retry.
pub async fn invoke_cli(
    core: &CliAdapterCore,
    hooks: &dyn CliHooks,
    req: &InvokeRequest,
) -> Result<AgentResult, AgentError> {
    hooks.validate_prompt(&req.text)?;
    let transient = match req.context_id.as_deref() {
        Some(key) if !key.is_empty() => key.to_owned(),
        _ => req.task_id.clone(),
    };
    let lock = core.lock_for(&transient);
    let _guard = lock.lock().await;
    core.sessions.touch(req.context_id.as_deref());

    let mut allow_retry = true;
    loop {
        let session = core.sessions.get(req.context_id.as_deref());
        let (argv, stdin) = hooks.build_command(
            &req.text,
            &req.images,
            session.as_deref(),
            req.context_id.as_deref(),
        )?;
        let used_resume = session.is_some();
        let spec = core.command(argv, stdin, hooks.binary_not_found());
        let output = core.run(&req.task_id, &spec).await?;
        if output.cancelled {
            return Err(AgentError::Cancelled(
                "Task was killed by cancel request".to_owned(),
            ));
        }
        if output.status != Some(0) {
            if allow_retry
                && used_resume
                && output.status.unwrap_or(1) > 0
                && ((output.stdout.trim().is_empty() && output.stderr.is_empty())
                    || hooks.is_stale_session(&output.stdout, &output.stderr))
            {
                core.sessions.forget(req.context_id.as_deref());
                allow_retry = false;
                continue;
            }
            let detail = hooks
                .extract_error(&output.stdout)
                .or_else(|| {
                    if output.stderr.is_empty() {
                        None
                    } else {
                        Some(output.stderr.clone())
                    }
                })
                .unwrap_or_else(|| "(no stderr)".to_owned());
            return Err(AgentError::internal(format!(
                "Command failed with exit code {}: {detail}",
                output.status.unwrap_or(-1)
            )));
        }
        let selected = hooks.select_output(&output.stdout, &output.stderr);
        if selected.trim().is_empty() {
            return Err(AgentError::internal("Command returned empty output"));
        }
        match hooks.parse_output(selected) {
            Ok(parsed) => {
                if let Some(session_id) = &parsed.session_id {
                    core.sessions
                        .remember(req.context_id.as_deref(), session_id);
                }
                if parsed.parts.is_empty() {
                    return Ok(AgentResult::Text(parsed.text));
                }
                return Ok(AgentResult::Parts(parsed.parts));
            }
            Err(err) => {
                if allow_retry && hooks.is_stale_session(&output.stdout, &output.stderr) {
                    core.sessions.forget(req.context_id.as_deref());
                    allow_retry = false;
                    continue;
                }
                return Err(err);
            }
        }
    }
}

/// Metadata for a CLI adapter, including image input modes when enabled.
pub fn cli_metadata(
    name: &str,
    description: &str,
    image_mimes: &[String],
    streaming: bool,
) -> AgentMetadata {
    let mut input_modes = vec!["text".to_owned()];
    input_modes.extend(image_mimes.iter().cloned());
    AgentMetadata {
        name: name.to_owned(),
        description: description.to_owned(),
        skills: Vec::new(),
        input_modes,
        output_modes: vec!["text".to_owned()],
        streaming,
    }
}

/// Build a streaming result for a CLI adapter.
pub fn stream_cli(
    core: Arc<CliAdapterCore>,
    hooks: Arc<dyn CliHooks>,
    req: InvokeRequest,
) -> StreamStream {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<StreamChunk, AgentError>>(16);
    tokio::spawn(async move {
        let result = run_stream_cli(&core, hooks.as_ref(), &req, &tx).await;
        if let Err(err) = result {
            let _ = tx.send(Err(err)).await;
        }
    });
    Box::pin(ChannelStream { rx })
}

struct ChannelStream {
    rx: tokio::sync::mpsc::Receiver<Result<StreamChunk, AgentError>>,
}

impl futures_util::Stream for ChannelStream {
    type Item = Result<StreamChunk, AgentError>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

async fn run_stream_cli(
    core: &CliAdapterCore,
    hooks: &dyn CliHooks,
    req: &InvokeRequest,
    tx: &tokio::sync::mpsc::Sender<Result<StreamChunk, AgentError>>,
) -> Result<(), AgentError> {
    hooks.validate_prompt(&req.text)?;
    let transient = match req.context_id.as_deref() {
        Some(key) if !key.is_empty() => key.to_owned(),
        _ => req.task_id.clone(),
    };
    let lock = core.lock_for(&transient);
    let _guard = lock.lock().await;
    core.sessions.touch(req.context_id.as_deref());

    let mut allow_retry = true;
    let deadline = tokio::time::Instant::now() + core.timeout;
    let mut yielded_any = false;

    loop {
        let session = core.sessions.get(req.context_id.as_deref());
        let (argv, stdin) = hooks.build_command(
            &req.text,
            &req.images,
            session.as_deref(),
            req.context_id.as_deref(),
        )?;
        let used_resume = session.is_some();
        let spec = core.command(argv, stdin, hooks.binary_not_found());
        let cancel = core.active.register(&req.task_id);
        let mut state = StreamRunState {
            resumed_id: session.clone(),
            ..Default::default()
        };
        let mut running = match spawn_streaming(&spec, &core.secret_vars).await {
            Ok(r) => r,
            Err(err) => {
                core.active.remove(&req.task_id);
                return Err(err);
            }
        };
        let stdout = running.child.inner().stdout.take().expect("piped stdout");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let mut cancel_rx = cancel.subscribe();
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            running.kill().await;
            core.active.remove(&req.task_id);
            return Err(AgentError::timeout(core.timeout_seconds));
        }
        let line_deadline = tokio::time::sleep(remaining);
        tokio::pin!(line_deadline);
        let mut killed_for_retry = false;
        let mut timed_out = false;
        loop {
            line.clear();
            let read = tokio::select! {
                biased;
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        running.kill().await;
                        core.active.remove(&req.task_id);
                        return Err(AgentError::Cancelled("Task was killed by cancel request".to_owned()));
                    }
                    continue;
                }
                _ = &mut line_deadline => {
                    timed_out = true;
                    break;
                }
                res = reader.read_line(&mut line) => res,
            };
            let n = match read {
                Ok(n) => n,
                Err(err) => {
                    running.kill().await;
                    core.active.remove(&req.task_id);
                    return Err(AgentError::internal(format!(
                        "Failed to read command output: {err}"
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
            let Some(event) = hooks.handle_stream_line(text, &mut state) else {
                continue;
            };
            if let Some(error) = event.error {
                if allow_retry && used_resume && !yielded_any && hooks.is_stale_stream(&error) {
                    killed_for_retry = true;
                    running.kill().await;
                    break;
                }
                running.kill().await;
                core.active.remove(&req.task_id);
                return Err(AgentError::internal(error));
            }
            if let Some(session_id) = event.session_id {
                core.sessions
                    .remember(req.context_id.as_deref(), &session_id);
            }
            if let Some(mut text) = event.text {
                if event.new_message && yielded_any {
                    text = format!("\n\n{text}");
                }
                yielded_any = true;
                if tx.send(Ok(StreamChunk::Text(text))).await.is_err() {
                    running.kill().await;
                    core.active.remove(&req.task_id);
                    return Err(AgentError::Cancelled("stream consumer closed".to_owned()));
                }
            }
        }
        if timed_out {
            running.kill().await;
            core.active.remove(&req.task_id);
            return Err(AgentError::timeout(core.timeout_seconds));
        }
        if killed_for_retry {
            let _ = running.stdin_task.await;
            let _ = running.stderr_task.await;
            core.active.remove(&req.task_id);
            core.sessions.forget(req.context_id.as_deref());
            allow_retry = false;
            continue;
        }
        // stdout closed; wait for process and stderr bounded by the deadline.
        let remaining = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .max(Duration::from_millis(100));
        let wait = tokio::time::timeout(remaining, running.child.wait()).await;
        let tail_timed_out = wait.is_err();
        if tail_timed_out {
            running.kill().await;
        }
        let _ = running.stdin_task.await;
        let (stderr_bytes, _) = running.stderr_task.await.unwrap_or_default();
        let status = running
            .child
            .try_wait()
            .ok()
            .flatten()
            .and_then(|s| s.code());
        let cancelled = cancel.is_cancelled();
        core.active.remove(&req.task_id);
        if tail_timed_out {
            return Err(AgentError::timeout(core.timeout_seconds));
        }
        if cancelled {
            return Err(AgentError::Cancelled(
                "Task was killed by cancel request".to_owned(),
            ));
        }
        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
        if allow_retry
            && used_resume
            && !yielded_any
            && ((status.unwrap_or(0) > 0 && stderr.is_empty())
                || hooks.is_stale_session("", &stderr)
                || hooks.is_stale_after_run(&state, &stderr))
        {
            core.sessions.forget(req.context_id.as_deref());
            allow_retry = false;
            continue;
        }
        if status != Some(0) {
            let detail = if stderr.is_empty() {
                "(no stderr)"
            } else {
                stderr.as_str()
            };
            return Err(AgentError::internal(format!(
                "Command failed with exit code {}: {detail}",
                status.unwrap_or(-1)
            )));
        }
        if !yielded_any {
            return Err(AgentError::internal("Command returned no output"));
        }
        return Ok(());
    }
}

/// Simple adapter wrapping a core and hooks, non-streaming.
pub struct SimpleCliAgent {
    pub core: Arc<CliAdapterCore>,
    pub hooks: Arc<dyn CliHooks>,
    pub metadata: AgentMetadata,
    pub image_policy: Option<crate::image_input::ImageInputPolicy>,
}

impl Agent for SimpleCliAgent {
    fn metadata(&self) -> AgentMetadata {
        self.metadata.clone()
    }

    fn image_policy(&self) -> Option<crate::image_input::ImageInputPolicy> {
        self.image_policy.clone()
    }

    fn supports_streaming(&self) -> bool {
        self.hooks.supports_streaming()
    }

    fn invoke<'a>(&'a self, req: InvokeRequest) -> BoxFuture<'a, Result<AgentResult, AgentError>> {
        Box::pin(async move { invoke_cli(&self.core, self.hooks.as_ref(), &req).await })
    }

    fn stream<'a>(&'a self, req: InvokeRequest) -> BoxFuture<'a, Result<StreamStream, AgentError>> {
        Box::pin(async move {
            Ok(stream_cli(
                Arc::clone(&self.core),
                Arc::clone(&self.hooks),
                req,
            ))
        })
    }

    fn cancel<'a>(
        &'a self,
        task_id: &'a str,
        _context_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move { self.core.cancel(task_id).await })
    }
}
