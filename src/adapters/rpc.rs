use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use command_group::AsyncGroupChild;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, broadcast, oneshot};

use crate::error::AgentError;
use crate::process::{CommandSpec, spawn_rpc};

const BLOCKING_UI_METHODS: [&str; 6] = ["select", "confirm", "input", "editor", "form", "ask"];

/// A persistent newline-delimited JSON RPC subprocess.
pub struct RpcHandle {
    label: String,
    stdin: Mutex<Option<tokio::process::ChildStdin>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    events_tx: broadcast::Sender<Value>,
    child: Mutex<Option<AsyncGroupChild>>,
    next_id: AtomicU64,
    alive: AtomicBool,
    failure: Mutex<Option<AgentError>>,
    stderr_tail: Mutex<String>,
}

impl RpcHandle {
    pub async fn spawn(
        spec: &CommandSpec,
        secret_vars: &[String],
        label: &str,
    ) -> Result<(Arc<Self>, broadcast::Receiver<Value>), AgentError> {
        let (mut child, stdout, stderr) = spawn_rpc(spec, secret_vars).await?;
        let stdin = child.inner().stdin.take().expect("piped stdin");
        let (events_tx, early_rx) = broadcast::channel(256);
        let handle = Arc::new(Self {
            label: label.to_owned(),
            stdin: Mutex::new(Some(stdin)),
            pending: Mutex::new(HashMap::new()),
            events_tx,
            child: Mutex::new(Some(child)),
            next_id: AtomicU64::new(0),
            alive: AtomicBool::new(true),
            failure: Mutex::new(None),
            stderr_tail: Mutex::new(String::new()),
        });
        let reader_handle = Arc::clone(&handle);
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) => {
                        reader_handle
                            .fail(AgentError::protocol(format!(
                                "{} RPC process exited",
                                reader_handle.label
                            )))
                            .await;
                        break;
                    }
                    Ok(_) => {
                        let text = line.trim();
                        if text.is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<Value>(text) {
                            Ok(value) if value.is_object() => {
                                reader_handle.dispatch(value).await;
                            }
                            _ => {
                                reader_handle
                                    .fail(AgentError::protocol(format!(
                                        "{} emitted malformed JSONL",
                                        reader_handle.label
                                    )))
                                    .await;
                                break;
                            }
                        }
                    }
                    Err(err) => {
                        reader_handle
                            .fail(AgentError::protocol(format!(
                                "{} stdout reader failed: {err}",
                                reader_handle.label
                            )))
                            .await;
                        break;
                    }
                }
            }
        });
        let stderr_handle = Arc::clone(&handle);
        tokio::spawn(async move {
            let mut reader = stderr;
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => {
                        let mut tail = stderr_handle.stderr_tail.lock().await;
                        tail.push_str(&String::from_utf8_lossy(&buf[..n]));
                        if tail.len() > 2000 {
                            let cut = tail.len() - 2000;
                            let cut = tail.floor_char_boundary(cut);
                            *tail = tail[cut..].to_owned();
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        Ok((handle, early_rx))
    }

    async fn dispatch(&self, value: Value) {
        let frame_type = value.get("type").and_then(Value::as_str).unwrap_or("");
        if frame_type == "response" {
            if let Some(id) = value.get("id").and_then(Value::as_str) {
                let sender = self.pending.lock().await.remove(id);
                if let Some(sender) = sender {
                    let _ = sender.send(value);
                    return;
                }
            }
            let _ = self.events_tx.send(value);
            return;
        }
        if frame_type == "extension_ui_request" {
            let method = value.get("method").and_then(Value::as_str).unwrap_or("");
            if BLOCKING_UI_METHODS.contains(&method)
                && let Some(id) = value.get("id").cloned()
            {
                let response =
                    json!({"type": "extension_ui_response", "id": id, "cancelled": true});
                let _ = self.write_json(&response).await;
            }
            return;
        }
        let _ = self.events_tx.send(value);
    }

    async fn fail(&self, error: AgentError) {
        if !self.alive.swap(false, Ordering::SeqCst) {
            return;
        }
        {
            let mut slot = self.failure.lock().await;
            if slot.is_none() {
                *slot = Some(error);
            }
        }
        let _ = self.events_tx.send(json!({"type": "__failure__"}));
        let mut pending = self.pending.lock().await;
        pending.clear();
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events_tx.subscribe()
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub async fn failure(&self) -> Option<AgentError> {
        self.failure.lock().await.clone()
    }

    pub async fn stderr_tail(&self) -> String {
        self.stderr_tail.lock().await.clone()
    }

    pub async fn write_json(&self, payload: &Value) -> Result<(), AgentError> {
        let encoded = format!(
            "{}\n",
            serde_json::to_string(payload).map_err(|e| AgentError::internal(e.to_string()))?
        );
        let mut guard = self.stdin.lock().await;
        let Some(stdin) = guard.as_mut() else {
            return Err(AgentError::protocol(format!(
                "{} RPC process is not running",
                self.label
            )));
        };
        stdin
            .write_all(encoded.as_bytes())
            .await
            .map_err(|e| AgentError::protocol(format!("{} RPC write failed: {e}", self.label)))?;
        stdin
            .flush()
            .await
            .map_err(|e| AgentError::protocol(format!("{} RPC write failed: {e}", self.label)))?;
        Ok(())
    }

    /// Send a correlated RPC command and await its response.
    pub async fn request(
        &self,
        mut command: Value,
        timeout: Duration,
    ) -> Result<Value, AgentError> {
        if !self.is_alive() {
            if let Some(err) = self.failure().await {
                return Err(err);
            }
            return Err(AgentError::protocol(format!(
                "{} RPC process is not running",
                self.label
            )));
        }
        let id = format!("a2a-{}", self.next_id.fetch_add(1, Ordering::SeqCst) + 1);
        command["id"] = Value::String(id.clone());
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id.clone(), tx);
        if let Err(err) = self.write_json(&command).await {
            self.pending.lock().await.remove(&id);
            return Err(err);
        }
        let kind = command
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("command")
            .to_owned();
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(value)) => {
                if value.get("success").and_then(Value::as_bool) == Some(true) {
                    Ok(value)
                } else {
                    let error = value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown RPC error");
                    Err(AgentError::protocol(format!(
                        "{} rejected '{kind}': {error}",
                        self.label
                    )))
                }
            }
            Ok(Err(_)) => Err(AgentError::protocol(format!(
                "{} RPC process exited",
                self.label
            ))),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(AgentError::timeout(timeout.as_secs_f64()))
            }
        }
    }

    pub async fn kill(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let mut guard = self.child.lock().await;
        if let Some(child) = guard.as_mut() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
        }
        *guard = None;
    }

    pub async fn close(&self) {
        self.kill().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::CommandSpec;

    fn shell_spec(script: &str) -> CommandSpec {
        CommandSpec {
            argv: vec!["sh".to_owned(), "-c".to_owned(), script.to_owned()],
            stdin: None,
            cwd: std::env::current_dir().unwrap(),
            env: Vec::new(),
            binary_not_found: "missing".to_owned(),
        }
    }

    #[tokio::test]
    async fn request_times_out_and_reports_rejection_and_exit() {
        let script = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *'"type":"slow"'*) sleep 0.2 ;;
    *'"type":"bad"'*) printf '{"type":"response","id":"%s","success":false,"error":"nope"}\n' "$id" ;;
    *'"type":"crash"'*) exit 3 ;;
    *'"type":"ui"'*)
      printf '{"type":"extension_ui_request","id":"u1","method":"confirm"}\n'
      printf '{"type":"response","id":"%s","success":true}\n' "$id" ;;
    *) printf '{"type":"response","id":"%s","success":true}\n' "$id" ;;
  esac
done
"#;
        let (rpc, _rx) = RpcHandle::spawn(&shell_spec(script), &[], "Test")
            .await
            .unwrap();
        assert!(rpc.is_alive());
        let ok = rpc
            .request(json!({"type":"ok"}), Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(ok["success"], true);
        let err = rpc
            .request(json!({"type":"bad"}), Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(
            err.message().contains("Test rejected 'bad': nope"),
            "{}",
            err.message()
        );
        let err = rpc
            .request(json!({"type":"slow"}), Duration::from_millis(100))
            .await
            .unwrap_err();
        assert!(matches!(err, AgentError::Timeout(_)));
        let ui = rpc
            .request(json!({"type":"ui"}), Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(ui["success"], true);
        let _ = rpc
            .request(json!({"type":"crash"}), Duration::from_secs(2))
            .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!rpc.is_alive());
        let err = rpc
            .request(json!({"type":"ok"}), Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(
            err.message().contains("not running") || err.message().contains("exited"),
            "{}",
            err.message()
        );
        rpc.close().await;
    }

    #[tokio::test]
    async fn spawn_reports_missing_binary_and_bad_json() {
        let spec = CommandSpec {
            argv: vec!["definitely-not-a-real-rpc-binary".to_owned()],
            stdin: None,
            cwd: std::env::current_dir().unwrap(),
            env: Vec::new(),
            binary_not_found: "custom missing".to_owned(),
        };
        let err = RpcHandle::spawn(&spec, &[], "Test").await.err().unwrap();
        assert_eq!(err.message(), "custom missing");

        let (rpc, _rx) =
            RpcHandle::spawn(&shell_spec("printf 'not json\\n'; sleep 2"), &[], "Test")
                .await
                .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!rpc.is_alive());
        let _ = rpc.failure().await;
        let _ = rpc.stderr_tail().await;
        rpc.close().await;
    }
}
