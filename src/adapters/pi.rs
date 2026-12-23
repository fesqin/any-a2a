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

pub struct PiAdapter {
    working_dir: PathBuf,
    executable: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
    secret_vars: Vec<String>,
    session_id: String,
    session_dir: PathBuf,
    model: Option<String>,
    model_provider: Option<String>,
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
    let AdapterConfig::Pi {
        executable,
        args,
        env,
        timeout,
        session_id,
        session_dir,
        model,
        model_provider,
        startup_timeout,
        cancel_grace_timeout,
        enforce_single_context,
        image_input,
        image_mime_types,
    } = adapter
    else {
        return Err("pi adapter configuration expected".to_owned());
    };
    crate::config::validate_pi_session_id(session_id)?;
    let policy = ImageInputPolicy::new(*image_input, image_mime_types.as_deref())?;
    if policy.enabled {
        crate::config::validate_pi_image_args(args)?;
    }
    let timeout_seconds = timeout.unwrap_or(timeout_seconds);
    let session_dir = session_dir
        .clone()
        .map(PathBuf::from)
        .unwrap_or_else(|| default_state_dir("pi", working_dir).join("sessions"));
    Ok(Arc::new(PiAdapter {
        working_dir: working_dir.to_path_buf(),
        executable: executable.clone().unwrap_or_else(|| "pi".to_owned()),
        args: args.clone(),
        env: env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        secret_vars: secret_vars.to_vec(),
        session_id: session_id.clone(),
        session_dir,
        model: model.clone(),
        model_provider: Some(model_provider.clone()).filter(|p| !p.is_empty()),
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

impl PiAdapter {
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
        let _ = std::fs::create_dir_all(&self.session_dir);
        let mut argv = vec![self.executable.clone()];
        argv.extend(self.args.iter().cloned());
        argv.extend([
            "--mode".to_owned(),
            "rpc".to_owned(),
            "--session-id".to_owned(),
            self.session_id.clone(),
            "--session-dir".to_owned(),
            self.session_dir.to_string_lossy().into_owned(),
        ]);
        if let Some(provider) = &self.model_provider {
            argv.push("--provider".to_owned());
            argv.push(provider.clone());
        }
        if let Some(model) = &self.model {
            argv.push("--model".to_owned());
            argv.push(model.clone());
        }
        let spec = CommandSpec {
            argv,
            stdin: None,
            cwd: self.working_dir.clone(),
            env: self.env.clone(),
            binary_not_found: format!(
                "Pi executable not found at '{}'. Install Pi or provide a source command with pi_command.",
                self.executable
            ),
        };
        let (rpc, _) = RpcHandle::spawn(&spec, &self.secret_vars, "Pi").await?;
        match rpc
            .request(json!({"type": "get_state"}), self.startup_timeout)
            .await
        {
            Ok(value) => {
                let actual = value
                    .get("data")
                    .and_then(|d| d.get("sessionId"))
                    .and_then(Value::as_str);
                if actual != Some(self.session_id.as_str()) {
                    rpc.close().await;
                    return Err(AgentError::protocol(format!(
                        "Pi readiness check returned an unexpected session ID: {}",
                        actual.unwrap_or("None")
                    )));
                }
            }
            Err(err) => {
                rpc.close().await;
                return Err(err);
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
                "This PiAdapter exposes one session and is already bound to A2A context {existing:?}; received {context_id:?}"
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

        let mut command = json!({"type": "prompt", "message": req.text});
        if !images.is_empty() {
            let blocks: Vec<Value> = images
                .iter()
                .map(|img| json!({"type": "image", "data": img.base64_data(), "mimeType": img.media_type}))
                .collect();
            command["images"] = Value::Array(blocks);
        }
        let events = rpc.subscribe();
        let response = rpc.request(command, self.timeout).await;
        let response = match response {
            Ok(v) => v,
            Err(err) => {
                *self.active_task.lock().await = None;
                return Err(err);
            }
        };
        if !images.is_empty() {
            let disposition = response
                .get("data")
                .and_then(|d| d.get("disposition"))
                .and_then(Value::as_str);
            if disposition != Some("started") {
                *self.active_task.lock().await = None;
                rpc.close().await;
                return Err(match disposition {
                    Some("handled") => AgentError::user_facing(
                        "Pi handled the image prompt locally instead of running it.",
                    ),
                    Some("queued") => {
                        AgentError::user_facing("Pi queued the image prompt instead of running it.")
                    }
                    _ => AgentError::user_facing("Pi did not confirm starting the image prompt."),
                });
            }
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

impl Agent for PiAdapter {
    fn metadata(&self) -> AgentMetadata {
        let mut input_modes = vec!["text".to_owned()];
        input_modes.extend(self.policy.mime_types.iter().cloned());
        AgentMetadata {
            name: "Pi".to_owned(),
            description: "Pi coding agent".to_owned(),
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
                return Err(AgentError::protocol("Pi returned no output"));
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
                let mut turn_error: Option<AgentError> = None;
                let deadline = tokio::time::Instant::now() + timeout;
                loop {
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining.is_zero() {
                        let _ = tx.send(Err(AgentError::timeout(timeout.as_secs_f64())));
                        break;
                    }
                    match tokio::time::timeout(remaining, events.recv()).await {
                        Err(_) => {
                            let _ = tx.send(Err(AgentError::timeout(timeout.as_secs_f64())));
                            break;
                        }
                        Ok(Err(broadcast::error::RecvError::Closed)) => {
                            let _ = tx.send(Err(AgentError::protocol("Pi returned no output")));
                            break;
                        }
                        Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                        Ok(Ok(event)) => {
                            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
                            if kind == "__failure__" {
                                let err = rpc
                                    .failure()
                                    .await
                                    .unwrap_or_else(|| AgentError::protocol("Pi process was lost"));
                                let _ = tx.send(Err(err));
                                break;
                            }
                            if kind == "message_update" {
                                let delta = event.get("assistantMessageEvent");
                                let delta_type = delta
                                    .and_then(|d| d.get("type"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                if delta_type == "text_delta" {
                                    if let Some(text) = delta
                                        .and_then(|d| d.get("delta"))
                                        .and_then(Value::as_str)
                                        .filter(|s| !s.is_empty())
                                        && tx.send(Ok(StreamChunk::Text(text.to_owned()))).is_err()
                                    {
                                        break;
                                    }
                                } else if delta_type == "error" {
                                    let reason = delta
                                        .and_then(|d| d.get("reason"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("error");
                                    turn_error = Some(if reason == "aborted" {
                                        AgentError::internal("Pi turn was aborted")
                                    } else {
                                        AgentError::protocol(format!(
                                            "Pi assistant stream failed: {reason}"
                                        ))
                                    });
                                }
                            } else if kind == "agent_settled" {
                                if let Some(err) = turn_error.take() {
                                    let _ = tx.send(Err(err));
                                }
                                break;
                            }
                        }
                    }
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
                let _ = tokio::time::timeout(
                    self.cancel_grace_timeout,
                    rpc.request(json!({"type": "abort"}), self.cancel_grace_timeout),
                )
                .await;
                if self.active_task.lock().await.as_deref() == Some(task_id) {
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

/// Exposed for unit tests of model image support parsing.
pub fn model_supports_images_for_test(state: &Value) -> bool {
    model_supports_images(state)
}
