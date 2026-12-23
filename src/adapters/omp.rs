use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, mpsc};

use crate::agent::{
    Agent, AgentMetadata, AgentResult, BoxFuture, InvokeRequest, StreamChunk, StreamStream,
};
use crate::config::AdapterConfig;
use crate::error::AgentError;
use crate::image_input::{ImageInputPolicy, extract_image_input};
use crate::process::CommandSpec;

use super::rpc::RpcHandle;
use super::session::default_state_dir;

pub struct OmpAdapter {
    working_dir: PathBuf,
    executable: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
    secret_vars: Vec<String>,
    session_dir: PathBuf,
    model: Option<String>,
    approval_mode: Option<String>,
    timeout: Duration,
    startup_timeout: Duration,
    cancel_grace_timeout: Duration,
    enforce_single_context: bool,
    policy: ImageInputPolicy,
    rpc: Mutex<Option<Arc<RpcHandle>>>,
    turn_lock: Mutex<()>,
    bound_context: Mutex<Option<String>>,
    active_task: Arc<Mutex<Option<String>>>,
}

pub fn build(
    adapter: &AdapterConfig,
    working_dir: &std::path::Path,
    timeout_seconds: f64,
    secret_vars: &[String],
) -> Result<Arc<dyn Agent>, String> {
    let AdapterConfig::Omp {
        executable,
        args,
        env,
        timeout,
        model,
        approval_mode,
        session_dir,
        startup_timeout,
        cancel_grace_timeout,
        enforce_single_context,
        image_input,
        image_mime_types,
    } = adapter
    else {
        return Err("omp adapter configuration expected".to_owned());
    };
    if let Some(mode) = approval_mode
        && !["always-ask", "always-ask-cached", "write", "yolo"].contains(&mode.as_str())
    {
        return Err(format!(
            "invalid approval mode {mode:?}; expected always-ask, always-ask-cached, write or yolo"
        ));
    }
    let policy = ImageInputPolicy::new(*image_input, image_mime_types.as_deref())?;
    if policy.enabled {
        crate::config::validate_omp_image_args(args)?;
    }
    let timeout_seconds = timeout.unwrap_or(timeout_seconds);
    let session_dir = session_dir
        .clone()
        .map(PathBuf::from)
        .unwrap_or_else(|| default_state_dir("omp", working_dir).join("sessions"));
    Ok(Arc::new(OmpAdapter {
        working_dir: working_dir.to_path_buf(),
        executable: executable.clone().unwrap_or_else(|| "omp".to_owned()),
        args: args.clone(),
        env: env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        secret_vars: secret_vars.to_vec(),
        session_dir,
        model: model.clone(),
        approval_mode: approval_mode.clone(),
        timeout: Duration::from_secs_f64(timeout_seconds.max(0.001)),
        startup_timeout: Duration::from_secs_f64(*startup_timeout),
        cancel_grace_timeout: Duration::from_secs_f64(*cancel_grace_timeout),
        enforce_single_context: *enforce_single_context,
        policy,
        rpc: Mutex::new(None),
        turn_lock: Mutex::new(()),
        bound_context: Mutex::new(None),
        active_task: Arc::new(Mutex::new(None)),
    }))
}

fn is_home(path: &std::path::Path) -> bool {
    let Some(home) = crate::config::home_dir() else {
        return false;
    };
    let a = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let b = std::fs::canonicalize(&home).unwrap_or(home);
    a == b
}

fn result_outcome(frame: &Value, image_mode: bool) -> Option<AgentError> {
    let status = frame.get("status").and_then(Value::as_str).unwrap_or("");
    match status {
        "completed" => None,
        "aborted" => Some(AgentError::internal("omp aborted the turn")),
        "error" => {
            let code = frame
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let message = frame
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if code == "cost_cap" {
                return Some(AgentError::user_facing("omp stopped at its cap"));
            }
            if image_mode {
                Some(AgentError::user_facing("omp image request failed"))
            } else if message.is_empty() {
                Some(AgentError::protocol("omp turn failed"))
            } else {
                Some(AgentError::protocol(format!("omp turn failed: {message}")))
            }
        }
        other => Some(AgentError::protocol(format!(
            "omp ended the turn with an unknown status {other:?}"
        ))),
    }
}

fn run_outcome(messages: Option<&Value>) -> Option<AgentError> {
    let messages = messages?.as_array()?;
    for message in messages.iter().rev() {
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let stop = message
            .get("stopReason")
            .and_then(Value::as_str)
            .unwrap_or("");
        if stop == "error" {
            let detail = message
                .get("errorMessage")
                .and_then(Value::as_str)
                .unwrap_or("");
            return Some(if detail.is_empty() {
                AgentError::protocol("omp background run failed")
            } else {
                AgentError::protocol(format!("omp background run failed: {detail}"))
            });
        }
        if stop == "aborted" {
            return Some(AgentError::internal("omp aborted a background run"));
        }
        break;
    }
    None
}

impl OmpAdapter {
    async fn ensure_started(&self) -> Result<Arc<RpcHandle>, AgentError> {
        let mut guard = self.rpc.lock().await;
        if let Some(rpc) = guard.as_ref()
            && rpc.is_alive()
        {
            return Ok(Arc::clone(rpc));
        }
        if let Some(stale) = guard.take() {
            stale.close().await;
        }
        let session_dir =
            std::path::absolute(&self.session_dir).unwrap_or_else(|_| self.session_dir.clone());
        let _ = std::fs::create_dir_all(&session_dir);
        let mut argv = vec![self.executable.clone()];
        argv.extend(self.args.iter().cloned());
        argv.extend([
            "--mode".to_owned(),
            "rpc".to_owned(),
            "--session-dir".to_owned(),
            session_dir.to_string_lossy().into_owned(),
        ]);
        if let Some(model) = &self.model {
            argv.push("--model".to_owned());
            argv.push(model.clone());
        }
        if let Some(mode) = &self.approval_mode {
            argv.push("--approval-mode".to_owned());
            argv.push(mode.clone());
        }
        if is_home(&self.working_dir) {
            argv.push("--allow-home".to_owned());
        }
        let spec = CommandSpec {
            argv,
            stdin: None,
            cwd: self.working_dir.clone(),
            env: self.env.clone(),
            binary_not_found: format!(
                "omp executable not found at '{}'. Install omp or set omp_command.",
                self.executable
            ),
        };
        let (rpc, mut frames) = RpcHandle::spawn(&spec, &self.secret_vars, "omp").await?;
        // Wait for the ready frame.
        let ready = tokio::time::timeout(self.startup_timeout, async {
            loop {
                match frames.recv().await {
                    Ok(frame) => match frame.get("type").and_then(Value::as_str) {
                        Some("ready") => return Ok(()),
                        Some("notice") => continue,
                        Some("__failure__") => {
                            let failure = rpc
                                .failure()
                                .await
                                .map(|e| e.to_string())
                                .unwrap_or_else(|| "omp process failed".to_owned());
                            let stderr = rpc.stderr_tail().await;
                            return Err(AgentError::protocol(format!(
                                "omp's ready frame was not received (process failed: {failure}). {stderr}"
                            )));
                        }
                        Some(other) => {
                            return Err(AgentError::protocol(format!(
                                "omp's first frame was {other:?}, not 'ready'"
                            )));
                        }
                        None => {
                            return Err(AgentError::protocol(
                                "omp's first frame was unexpected, not 'ready'",
                            ));
                        }
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => {
                        return Err(AgentError::protocol(format!(
                            "omp's ready frame was not received ({}). {}",
                            "process exited",
                            rpc.stderr_tail().await
                        )));
                    }
                }
            }
        })
        .await;
        match ready {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                rpc.close().await;
                return Err(err);
            }
            Err(_) => {
                rpc.close().await;
                return Err(AgentError::protocol(format!(
                    "omp's ready frame was not received (none within {} seconds)",
                    self.startup_timeout.as_secs()
                )));
            }
        }
        let mut open = json!({"type": "open_session", "sessionDir": session_dir.to_string_lossy()});
        if self.model.is_some() {
            let state = rpc
                .request(json!({"type": "get_state"}), self.startup_timeout)
                .await?;
            let current = state.get("data").and_then(|d| d.get("model"));
            let provider = current
                .and_then(|m| m.get("provider"))
                .and_then(Value::as_str);
            let model_id = current.and_then(|m| m.get("id")).and_then(Value::as_str);
            if let (Some(provider), Some(model_id)) = (provider, model_id) {
                open["provider"] = Value::String(provider.to_owned());
                open["modelId"] = Value::String(model_id.to_owned());
            }
        }
        match rpc.request(open, self.startup_timeout).await {
            Ok(opened) => {
                if opened
                    .get("data")
                    .and_then(|d| d.get("cancelled"))
                    .and_then(Value::as_bool)
                    == Some(true)
                {
                    rpc.close().await;
                    return Err(AgentError::protocol(format!(
                        "omp cancelled opening the session in {} (an extension refused the switch)",
                        session_dir.display()
                    )));
                }
            }
            Err(err) => {
                rpc.close().await;
                return Err(AgentError::protocol(format!(
                    "omp could not open the session in {}: {}",
                    session_dir.display(),
                    err
                )));
            }
        }
        *guard = Some(Arc::clone(&rpc));
        Ok(rpc)
    }

    async fn bind_context(&self, context_id: Option<&str>) -> Result<(), AgentError> {
        if !self.enforce_single_context {
            return Ok(());
        }
        let Some(context_id) = context_id else {
            return Ok(());
        };
        let mut bound = self.bound_context.lock().await;
        match bound.as_deref() {
            None => {
                *bound = Some(context_id.to_owned());
                Ok(())
            }
            Some(existing) if existing == context_id => Ok(()),
            Some(existing) => Err(AgentError::internal(format!(
                "This OmpAdapter exposes one session and is already bound to A2A context {existing:?}; received {context_id:?}"
            ))),
        }
    }

    async fn prepare_turn(
        &self,
        req: InvokeRequest,
    ) -> Result<(Arc<RpcHandle>, broadcast::Receiver<Value>), AgentError> {
        let _turn = self.turn_lock.lock().await;
        self.bind_context(req.context_id.as_deref()).await?;
        let rpc = self.ensure_started().await?;
        *self.active_task.lock().await = Some(req.task_id.clone());
        let images = if !req.images.is_empty() {
            if !self.policy.enabled {
                return Err(AgentError::user_facing("Attachment input is not enabled."));
            }
            let parts: Vec<a2a_protocol_types::message::Part> = req
                .images
                .iter()
                .map(|img| {
                    a2a_protocol_types::message::Part::raw(img.base64_data())
                        .with_media_type(img.media_type.clone())
                })
                .collect();
            extract_image_input(&parts, &self.policy)
                .map_err(AgentError::user_facing)?
                .map(|e| e.images())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if !images.is_empty() {
            let state = rpc
                .request(json!({"type": "get_state"}), self.startup_timeout)
                .await?;
            if !model_supports_images(&state) {
                *self.active_task.lock().await = None;
                return Err(AgentError::user_facing(
                    "The active model does not support image input.",
                ));
            }
        }
        let mut events = rpc.subscribe();
        let turn_id = format!("turn-{}", uuid::Uuid::new_v4().simple());
        let mut payload = json!({"type": "prompt", "id": turn_id, "message": req.text});
        if !images.is_empty() {
            payload["images"] = Value::Array(
                images
                    .iter()
                    .map(|img| json!({"type": "image", "data": img.base64_data(), "mimeType": img.media_type}))
                    .collect(),
            );
        }
        if let Err(err) = rpc.write_json(&payload).await {
            *self.active_task.lock().await = None;
            return Err(err);
        }
        // Wait for the prompt reply to detect local slash commands and image handling.
        let reply = tokio::time::timeout(self.timeout, async {
            loop {
                match events.recv().await {
                    Ok(frame) => {
                        if frame.get("type").and_then(Value::as_str) == Some("response")
                            && frame.get("id").and_then(Value::as_str) == Some(turn_id.as_str())
                        {
                            return Ok(frame);
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => {
                        return Err(AgentError::protocol("omp RPC process exited"));
                    }
                }
            }
        })
        .await;
        let reply = match reply {
            Ok(Ok(frame)) => frame,
            Ok(Err(err)) => {
                *self.active_task.lock().await = None;
                return Err(err);
            }
            Err(_) => {
                *self.active_task.lock().await = None;
                rpc.close().await;
                return Err(AgentError::timeout(self.timeout.as_secs_f64()));
            }
        };
        if reply.get("success").and_then(Value::as_bool) != Some(true) {
            let error = reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            *self.active_task.lock().await = None;
            return Err(AgentError::protocol(format!(
                "omp rejected the prompt: {error}"
            )));
        }
        let invoked = reply.get("data").and_then(|d| d.get("agentInvoked"));
        if invoked.and_then(Value::as_bool) == Some(false) && !images.is_empty() {
            *self.active_task.lock().await = None;
            rpc.close().await;
            return Err(AgentError::user_facing(
                "omp handled the image prompt locally instead of running it.",
            ));
        }
        Ok((rpc, events))
    }
}

fn model_supports_images(state: &Value) -> bool {
    state
        .get("data")
        .and_then(|d| d.get("model"))
        .and_then(|m| m.get("input"))
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().all(Value::is_string) && items.iter().any(|v| v.as_str() == Some("image"))
        })
}

impl Agent for OmpAdapter {
    fn metadata(&self) -> AgentMetadata {
        let mut input_modes = vec!["text".to_owned()];
        input_modes.extend(self.policy.mime_types.iter().cloned());
        AgentMetadata {
            name: "omp".to_owned(),
            description: "omp (oh-my-pi) coding agent".to_owned(),
            skills: Vec::new(),
            input_modes,
            output_modes: vec!["text".to_owned()],
            streaming: true,
        }
    }

    fn image_policy(&self) -> Option<ImageInputPolicy> {
        Some(self.policy.clone())
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn invoke<'a>(&'a self, req: InvokeRequest) -> BoxFuture<'a, Result<AgentResult, AgentError>> {
        Box::pin(async move {
            let mut stream = self.stream(req).await?;
            use futures_util::StreamExt;
            let mut text = String::new();
            while let Some(item) = stream.next().await {
                match item? {
                    StreamChunk::Text(t) => text.push_str(&t),
                    StreamChunk::Part(p) => {
                        if let Some(t) = p.text_content() {
                            text.push_str(t);
                        }
                    }
                    StreamChunk::InputRequired { .. } => {}
                }
            }
            if text.is_empty() {
                return Err(AgentError::protocol("omp returned no output"));
            }
            Ok(AgentResult::Text(text))
        })
    }

    fn stream<'a>(&'a self, req: InvokeRequest) -> BoxFuture<'a, Result<StreamStream, AgentError>> {
        Box::pin(async move {
            let (rpc, mut events) = self.prepare_turn(req).await?;
            let (tx, rx) = mpsc::unbounded_channel();
            let timeout = self.timeout;
            let stream_rpc = Arc::clone(&rpc);
            let active_task = Arc::clone(&self.active_task);
            tokio::spawn(async move {
                let mut outcome: Option<AgentError> = None;
                let deadline = tokio::time::Instant::now() + timeout;
                let mut post_result = false;
                let mut wake_failure: Option<AgentError> = None;
                loop {
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining.is_zero() {
                        outcome = Some(AgentError::timeout(timeout.as_secs_f64()));
                        break;
                    }
                    match tokio::time::timeout(remaining, events.recv()).await {
                        Err(_) => {
                            outcome = Some(AgentError::timeout(timeout.as_secs_f64()));
                            break;
                        }
                        Ok(Err(broadcast::error::RecvError::Closed)) => {
                            outcome = Some(AgentError::protocol("omp RPC process exited"));
                            break;
                        }
                        Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                        Ok(Ok(frame)) => {
                            let kind = frame.get("type").and_then(Value::as_str).unwrap_or("");
                            if kind == "__failure__" {
                                outcome = Some(rpc.failure().await.unwrap_or_else(|| {
                                    AgentError::protocol("omp process was lost")
                                }));
                                break;
                            }
                            if kind == "message_update" {
                                if let Some(text) = frame
                                    .get("assistantMessageEvent")
                                    .filter(|e| {
                                        e.get("type").and_then(Value::as_str) == Some("text_delta")
                                    })
                                    .and_then(|e| e.get("delta"))
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    && tx.send(Ok(StreamChunk::Text(text.to_owned()))).is_err()
                                {
                                    break;
                                }
                            } else if kind == "prompt_result" {
                                if post_result {
                                    continue;
                                }
                                if frame.get("sessionSettled").and_then(Value::as_bool)
                                    == Some(false)
                                {
                                    post_result = true;
                                    continue;
                                }
                                outcome = result_outcome(&frame, false);
                                break;
                            } else if kind == "agent_end" {
                                if post_result
                                    && frame.get("isTerminal").and_then(Value::as_bool)
                                        != Some(false)
                                {
                                    wake_failure = run_outcome(frame.get("messages"));
                                }
                            } else if kind == "session_settled" && post_result {
                                outcome = wake_failure.take();
                                break;
                            }
                        }
                    }
                }
                if let Some(err) = outcome {
                    let _ = tx.send(Err(err));
                }
                *active_task.lock().await = None;
            });
            Ok(Box::pin(ReceiverStream {
                rx,
                _rpc: stream_rpc,
            }) as StreamStream)
        })
    }

    fn cancel<'a>(
        &'a self,
        task_id: &'a str,
        _context_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move {
            if let Some(rpc) = self.rpc.lock().await.as_ref().cloned() {
                let abort_id = format!("abort-{}", uuid::Uuid::new_v4().simple());
                let _ = tokio::time::timeout(
                    self.cancel_grace_timeout,
                    rpc.write_json(&json!({"type": "abort", "id": abort_id})),
                )
                .await;
                if self.active_task.lock().await.as_deref() == Some(task_id) {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    rpc.close().await;
                }
            }
            Ok(())
        })
    }

    fn close<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if let Some(rpc) = self.rpc.lock().await.take() {
                rpc.close().await;
            }
        })
    }
}

struct ReceiverStream {
    rx: mpsc::UnboundedReceiver<Result<StreamChunk, AgentError>>,
    _rpc: Arc<RpcHandle>,
}

impl futures_util::Stream for ReceiverStream {
    type Item = Result<StreamChunk, AgentError>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_prompt_result_outcomes() {
        assert!(result_outcome(&json!({"status": "completed"}), false).is_none());
        assert_eq!(
            result_outcome(&json!({"status": "aborted"}), false)
                .unwrap()
                .message(),
            "omp aborted the turn"
        );
        let cap = result_outcome(
            &json!({"status": "error", "error": {"code": "cost_cap", "message": "limit"}}),
            false,
        )
        .unwrap();
        assert_eq!(cap.message(), "omp stopped at its cap");
        assert!(cap.is_client_visible());
        let other = result_outcome(
            &json!({"status": "error", "error": {"message": "boom"}}),
            false,
        )
        .unwrap();
        assert_eq!(other.message(), "omp turn failed: boom");
    }

    #[test]
    fn checks_model_image_support() {
        assert!(model_supports_images(
            &json!({"data": {"model": {"input": ["text", "image"]}}})
        ));
        assert!(!model_supports_images(
            &json!({"data": {"model": {"input": ["text"]}}})
        ));
    }
}
