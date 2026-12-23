use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use a2a_protocol_server::executor::AgentExecutor;
use a2a_protocol_server::request_context::RequestContext;
use a2a_protocol_server::streaming::EventQueueWriter;
use a2a_protocol_types::artifact::{Artifact, ArtifactId};
use a2a_protocol_types::error::{A2aError, A2aResult};
use a2a_protocol_types::events::{StreamResponse, TaskArtifactUpdateEvent, TaskStatusUpdateEvent};
use a2a_protocol_types::message::{Message, Part, PartContent};
use a2a_protocol_types::task::{TaskState, TaskStatus};
use futures_util::StreamExt;
use tokio::sync::Mutex;

use crate::agent::{Agent, AgentResult, InvokeRequest, StreamChunk};
use crate::display;
use crate::error::AgentError;
use crate::image_input::{ImageInputPolicy, extract_image_input};
use crate::output_modes::{
    filter_parts, normalize_modes, part_accepted, part_media_type, part_text,
};

pub const NO_ACCEPTED_PARTS: &str =
    "The agent's response has no parts in the accepted output modes.";
const CANCEL_SETTLE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_FINISHED_FLAGS: usize = 1000;

#[derive(Default)]
struct FinishedFlags {
    flags: HashMap<String, Arc<AtomicBool>>,
    order: VecDeque<String>,
}

impl FinishedFlags {
    fn get_or_insert(&mut self, task_id: &str) -> Arc<AtomicBool> {
        if let Some(flag) = self.flags.get(task_id) {
            return Arc::clone(flag);
        }
        let flag = Arc::new(AtomicBool::new(false));
        self.flags.insert(task_id.to_owned(), Arc::clone(&flag));
        self.order.push_back(task_id.to_owned());
        self.prune();
        flag
    }

    fn prune(&mut self) {
        if self.flags.len() <= MAX_FINISHED_FLAGS {
            return;
        }
        let mut retained = VecDeque::with_capacity(self.order.len());
        while let Some(id) = self.order.pop_front() {
            if self.flags.len() > MAX_FINISHED_FLAGS
                && self
                    .flags
                    .get(&id)
                    .is_some_and(|f| f.load(Ordering::SeqCst))
            {
                self.flags.remove(&id);
            } else {
                retained.push_back(id);
            }
        }
        self.order = retained;
    }
}

/// A2A executor bridging the protocol framework to an [`Agent`].
pub struct AdapterExecutor {
    agent: Arc<dyn Agent>,
    expose_error_details: bool,
    finished: Mutex<FinishedFlags>,
}

impl AdapterExecutor {
    pub fn new(agent: Arc<dyn Agent>, expose_error_details: bool) -> Self {
        Self {
            agent,
            expose_error_details,
            finished: Mutex::new(FinishedFlags::default()),
        }
    }

    fn client_error(&self, prefix: &str, task_id: &str, err: &AgentError) -> String {
        if self.expose_error_details || err.is_client_visible() {
            format!("{prefix}: {err}")
        } else {
            format!("{prefix} (task {task_id}). Details are in the server log.")
        }
    }

    async fn finished_flag(&self, task_id: &str) -> Arc<AtomicBool> {
        self.finished.lock().await.get_or_insert(task_id)
    }
}

fn user_text(ctx: &RequestContext) -> String {
    ctx.message
        .parts
        .iter()
        .filter_map(part_text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn agent_message(ctx: &RequestContext, parts: Vec<Part>) -> Message {
    let mut message = Message::agent(uuid::Uuid::new_v4().to_string(), parts);
    message.task_id = Some(ctx.task_id.clone());
    message.context_id = Some(ctx.context_id.clone());
    message
}

async fn write_status(
    ctx: &RequestContext,
    queue: &dyn EventQueueWriter,
    state: TaskState,
    message: Option<Message>,
) -> A2aResult<()> {
    let mut status = TaskStatus::with_timestamp(state);
    status.message = message;
    queue
        .write(StreamResponse::StatusUpdate(TaskStatusUpdateEvent::new(
            ctx.task_id.clone(),
            ctx.context_id.clone(),
            status,
        )))
        .await
}

async fn write_artifact(
    ctx: &RequestContext,
    queue: &dyn EventQueueWriter,
    artifact_id: &str,
    parts: Vec<Part>,
    append: bool,
    last_chunk: bool,
) -> A2aResult<()> {
    let event = TaskArtifactUpdateEvent::new(
        ctx.task_id.clone(),
        ctx.context_id.clone(),
        Artifact::new(ArtifactId::new(artifact_id), parts),
    )
    .with_append(append)
    .with_last_chunk(last_chunk);
    queue.write(StreamResponse::ArtifactUpdate(event)).await
}

fn parts_from_chunk(chunk: &StreamChunk) -> Vec<Part> {
    match chunk {
        StreamChunk::Text(text) => vec![Part::text(text.clone())],
        StreamChunk::Part(part) => vec![part.clone()],
        StreamChunk::InputRequired { parts, .. } => parts.clone(),
    }
}

fn chunk_text(chunk: &StreamChunk) -> Option<&str> {
    match chunk {
        StreamChunk::Text(text) => Some(text),
        StreamChunk::Part(part) => part_text(part),
        StreamChunk::InputRequired { .. } => None,
    }
}

fn is_empty_chunk(chunk: &StreamChunk) -> bool {
    match chunk {
        StreamChunk::Text(text) => text.is_empty(),
        StreamChunk::Part(part) => match &part.content {
            PartContent::Text(text) => text.is_empty(),
            _ => false,
        },
        StreamChunk::InputRequired { .. } => false,
    }
}

fn chunk_accepted(chunk: &StreamChunk, modes: &[String]) -> bool {
    if modes.is_empty() {
        return true;
    }
    match chunk {
        StreamChunk::Text(_) => true,
        StreamChunk::Part(part) => part_accepted(part, modes),
        StreamChunk::InputRequired { .. } => true,
    }
}

fn dropped_key(chunk: &StreamChunk) -> String {
    match chunk {
        StreamChunk::Part(part) => {
            let media = part_media_type(part);
            if media.is_empty() {
                "untyped".to_owned()
            } else {
                media
            }
        }
        _ => "text".to_owned(),
    }
}

fn extract_text_from_parts(parts: &[Part]) -> String {
    let texts: Vec<&str> = parts
        .iter()
        .filter_map(part_text)
        .filter(|t| !t.is_empty())
        .collect();
    if texts.is_empty() {
        "[Non-text response]".to_owned()
    } else {
        texts.join(" ")
    }
}

fn concatenate_chunks(chunks: &[StreamChunk]) -> String {
    if chunks.is_empty() {
        return "[Empty response]".to_owned();
    }
    let text: String = chunks.iter().filter_map(chunk_text).collect();
    if text.is_empty() {
        "[Streamed non-text content]".to_owned()
    } else {
        text
    }
}

impl AdapterExecutor {
    async fn execute_inner(
        &self,
        ctx: &RequestContext,
        queue: &dyn EventQueueWriter,
        finished: Arc<AtomicBool>,
    ) -> A2aResult<()> {
        let display = display::current();
        let mut text = user_text(ctx);
        let mut images = Vec::new();
        let policy = self
            .agent
            .image_policy()
            .unwrap_or_else(ImageInputPolicy::disabled);
        if crate::image_input::has_attachments(&ctx.message.parts) {
            match extract_image_input(&ctx.message.parts, &policy) {
                Ok(Some(extracted)) => {
                    text = extracted.text();
                    images = extracted.images();
                }
                Ok(None) => {}
                Err(message) => {
                    let _ = write_status(ctx, queue, TaskState::Working, None).await;
                    let msg = agent_message(
                        ctx,
                        vec![Part::text(format!("Agent execution failed: {message}"))],
                    );
                    write_status(ctx, queue, TaskState::Failed, Some(msg)).await?;
                    finished.store(true, Ordering::SeqCst);
                    if let Some(d) = &display {
                        d.task_failed(
                            &ctx.task_id.0,
                            &ctx.context_id.0,
                            &format!("UserFacingError: {message}"),
                        );
                    }
                    return Ok(());
                }
            }
        }
        if text.is_empty() && images.is_empty() {
            tracing::warn!("Empty user input for task {}", ctx.task_id);
        }
        if let Some(d) = &display {
            d.task_submitted(&ctx.task_id.0, &ctx.context_id.0, &text);
        }
        write_status(ctx, queue, TaskState::Working, None).await?;
        if let Some(d) = &display {
            d.task_working(&ctx.task_id.0, &ctx.context_id.0);
        }

        let req = InvokeRequest {
            task_id: ctx.task_id.0.clone(),
            context_id: Some(ctx.context_id.0.clone()),
            text,
            images,
        };
        let modes = normalize_modes(ctx.accepted_output_modes());
        let result = if self.agent.supports_streaming() {
            self.execute_streaming(ctx, queue, req, &modes).await
        } else {
            self.execute_invoke(ctx, queue, req, &modes).await
        };

        match result {
            Ok(Outcome::Completed { text, chunks }) => {
                let message = agent_message(ctx, vec![Part::text(text.clone())]);
                write_status(ctx, queue, TaskState::Completed, Some(message)).await?;
                if let Some(d) = &display {
                    d.task_completed(&ctx.task_id.0, &ctx.context_id.0, &text.clone(), chunks);
                }
            }
            Ok(Outcome::InputRequired { parts, metadata }) => {
                let mut message = agent_message(ctx, parts);
                message.metadata = metadata;
                write_status(ctx, queue, TaskState::InputRequired, Some(message)).await?;
                if let Some(d) = &display {
                    d.task_input_required(&ctx.task_id.0, &ctx.context_id.0, &text_preview(ctx));
                }
            }
            Err(AgentError::Cancelled(_)) => {
                tracing::info!(task_id = %ctx.task_id, "task cancelled by adapter");
            }
            Err(err) => {
                if ctx.cancellation_token.is_cancelled() {
                    tracing::info!(task_id = %ctx.task_id, error = %err, "task raised during cancel; ignored");
                } else {
                    tracing::error!(task_id = %ctx.task_id, error = %err, "adapter execution failed");
                    let detail = format!("{err:?}");
                    let message = agent_message(
                        ctx,
                        vec![Part::text(self.client_error(
                            "Agent execution failed",
                            &ctx.task_id.0,
                            &err,
                        ))],
                    );
                    write_status(ctx, queue, TaskState::Failed, Some(message)).await?;
                    if let Some(d) = &display {
                        d.task_failed(&ctx.task_id.0, &ctx.context_id.0, &detail);
                    }
                }
            }
        }
        finished.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn execute_invoke(
        &self,
        ctx: &RequestContext,
        queue: &dyn EventQueueWriter,
        req: InvokeRequest,
        modes: &[String],
    ) -> Result<Outcome, AgentError> {
        let result = self.agent.invoke(req).await?;
        match result {
            AgentResult::InputRequired { parts, metadata } => {
                let (parts, _) = filter_parts(parts, modes);
                let parts = if parts.is_empty() {
                    vec![Part::text("[Input required]")]
                } else {
                    parts
                };
                Ok(Outcome::InputRequired { parts, metadata })
            }
            AgentResult::Text(text) => {
                let parts = vec![Part::text(text.clone())];
                let (parts, dropped) = filter_parts(parts, modes);
                if !dropped.is_empty() && parts.is_empty() {
                    return Err(AgentError::user_facing(NO_ACCEPTED_PARTS));
                }
                if !parts.is_empty() {
                    write_artifact(
                        ctx,
                        queue,
                        &uuid::Uuid::new_v4().simple().to_string(),
                        parts,
                        false,
                        true,
                    )
                    .await
                    .map_err(a2a_to_agent)?;
                }
                let response_text = if text.is_empty() {
                    "[Empty response]".to_owned()
                } else {
                    text
                };
                Ok(Outcome::Completed {
                    text: response_text,
                    chunks: None,
                })
            }
            AgentResult::Parts(parts) => {
                let response_text = extract_text_from_parts(&parts);
                let (parts, dropped) = filter_parts(parts, modes);
                if !dropped.is_empty() && parts.is_empty() {
                    return Err(AgentError::user_facing(NO_ACCEPTED_PARTS));
                }
                if !parts.is_empty() {
                    write_artifact(
                        ctx,
                        queue,
                        &uuid::Uuid::new_v4().simple().to_string(),
                        parts,
                        false,
                        true,
                    )
                    .await
                    .map_err(a2a_to_agent)?;
                }
                Ok(Outcome::Completed {
                    text: response_text,
                    chunks: None,
                })
            }
        }
    }

    async fn execute_streaming(
        &self,
        ctx: &RequestContext,
        queue: &dyn EventQueueWriter,
        req: InvokeRequest,
        modes: &[String],
    ) -> Result<Outcome, AgentError> {
        let mut stream = self.agent.stream(req).await?;
        let artifact_id = uuid::Uuid::new_v4().simple().to_string();
        let mut chunks: Vec<StreamChunk> = Vec::new();
        let mut prev: Option<StreamChunk> = None;
        let mut paused: Option<(Vec<Part>, Option<serde_json::Value>)> = None;
        let mut dropped = 0usize;

        loop {
            if ctx.cancellation_token.is_cancelled() {
                return Err(AgentError::Cancelled("Task was cancelled".to_owned()));
            }
            let next = stream.next().await;
            let Some(item) = next else { break };
            let chunk = item?;
            if let StreamChunk::InputRequired { parts, metadata } = chunk {
                paused = Some((parts, metadata));
                break;
            }
            if is_empty_chunk(&chunk) {
                continue;
            }
            if !chunk_accepted(&chunk, modes) {
                let _ = dropped_key(&chunk);
                dropped += 1;
                continue;
            }
            if let Some(previous) = prev.take() {
                chunks.push(previous.clone());
                let parts = parts_from_chunk(&previous);
                write_artifact(ctx, queue, &artifact_id, parts, chunks.len() > 1, false)
                    .await
                    .map_err(a2a_to_agent)?;
            }
            prev = Some(chunk);
        }

        if paused.is_none() && prev.is_none() && dropped > 0 {
            return Err(AgentError::user_facing(NO_ACCEPTED_PARTS));
        }
        if let Some(previous) = prev.take() {
            chunks.push(previous.clone());
            let parts = parts_from_chunk(&previous);
            write_artifact(ctx, queue, &artifact_id, parts, chunks.len() > 1, true)
                .await
                .map_err(a2a_to_agent)?;
        }
        if let Some((parts, metadata)) = paused {
            let (parts, _) = filter_parts(parts, modes);
            let parts = if parts.is_empty() {
                vec![Part::text("[Input required]")]
            } else {
                parts
            };
            return Ok(Outcome::InputRequired { parts, metadata });
        }
        let full_text = concatenate_chunks(&chunks);
        Ok(Outcome::Completed {
            text: full_text,
            chunks: Some(chunks.len()),
        })
    }
}

enum Outcome {
    Completed {
        text: String,
        chunks: Option<usize>,
    },
    InputRequired {
        parts: Vec<Part>,
        metadata: Option<serde_json::Value>,
    },
}

fn text_preview(ctx: &RequestContext) -> String {
    user_text(ctx)
}

fn a2a_to_agent(err: A2aError) -> AgentError {
    AgentError::internal(err.message)
}

impl AgentExecutor for AdapterExecutor {
    fn execute<'a>(
        &'a self,
        ctx: &'a RequestContext,
        queue: &'a dyn EventQueueWriter,
    ) -> Pin<Box<dyn std::future::Future<Output = A2aResult<()>> + Send + 'a>> {
        Box::pin(async move {
            let finished = self.finished_flag(&ctx.task_id.0).await;
            let result = self.execute_inner(ctx, queue, Arc::clone(&finished)).await;
            if result.is_err() {
                finished.store(true, Ordering::SeqCst);
            }
            result
        })
    }

    fn cancel<'a>(
        &'a self,
        ctx: &'a RequestContext,
        queue: &'a dyn EventQueueWriter,
    ) -> Pin<Box<dyn std::future::Future<Output = A2aResult<()>> + Send + 'a>> {
        Box::pin(async move {
            let task_id = ctx.task_id.0.clone();
            let context_id = ctx.context_id.0.clone();
            let display = display::current();
            let cancel_result = tokio::time::timeout(
                CANCEL_SETTLE_TIMEOUT,
                self.agent.cancel(&task_id, Some(&context_id)),
            )
            .await;
            match cancel_result {
                Ok(Ok(())) => {
                    write_status(ctx, queue, TaskState::Canceled, None).await?;
                    if let Some(d) = &display {
                        d.task_canceled(&task_id, &context_id);
                    }
                    Ok(())
                }
                Ok(Err(err)) => {
                    let flag = self.finished_flag(&task_id).await;
                    if flag.load(Ordering::SeqCst) {
                        write_status(ctx, queue, TaskState::Canceled, None).await?;
                        if let Some(d) = &display {
                            d.task_canceled(&task_id, &context_id);
                        }
                        Ok(())
                    } else {
                        tracing::warn!(task_id = %task_id, error = %err, "adapter cancel failed and run is still going");
                        let message = agent_message(
                            ctx,
                            vec![Part::text(self.client_error(
                                "Cancel failed",
                                &task_id,
                                &err,
                            ))],
                        );
                        write_status(ctx, queue, TaskState::Failed, Some(message)).await?;
                        if let Some(d) = &display {
                            d.task_failed(&task_id, &context_id, &format!("cancel failed: {err}"));
                        }
                        Ok(())
                    }
                }
                Err(_) => {
                    let err = AgentError::internal("cancel did not finish in time");
                    tracing::warn!(task_id = %task_id, "cancel timed out");
                    let message = agent_message(
                        ctx,
                        vec![Part::text(self.client_error(
                            "Cancel failed",
                            &task_id,
                            &err,
                        ))],
                    );
                    write_status(ctx, queue, TaskState::Failed, Some(message)).await?;
                    Ok(())
                }
            }
        })
    }

    fn on_shutdown<'a>(&'a self) -> Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            self.agent.close().await;
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_flags_are_bounded_and_keep_active_tasks() {
        let mut flags = FinishedFlags::default();
        let active = flags.get_or_insert("active");
        for i in 0..MAX_FINISHED_FLAGS + 5 {
            let flag = flags.get_or_insert(&format!("done-{i}"));
            flag.store(true, Ordering::SeqCst);
        }
        assert!(flags.flags.len() <= MAX_FINISHED_FLAGS);
        assert!(flags.flags.contains_key("active"));
        assert!(!active.load(Ordering::SeqCst));
        let again = flags.get_or_insert("active");
        assert!(Arc::ptr_eq(&active, &again));
        assert_eq!(flags.order.len(), flags.flags.len());
    }
}
