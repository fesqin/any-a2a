use std::future::Future;
use std::pin::Pin;

use a2a_protocol_types::message::Part;
use serde_json::Value;

use crate::error::AgentError;
use crate::image_input::{ImageInputPolicy, InlineImage};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One skill advertised on the Agent Card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSpec {
    pub id: String,
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub examples: Vec<String>,
}

/// Static description of an agent.
#[derive(Debug, Clone)]
pub struct AgentMetadata {
    pub name: String,
    pub description: String,
    pub skills: Vec<SkillSpec>,
    pub input_modes: Vec<String>,
    pub output_modes: Vec<String>,
    pub streaming: bool,
}

impl AgentMetadata {
    pub fn text_only(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            skills: Vec::new(),
            input_modes: vec!["text".to_owned()],
            output_modes: vec!["text".to_owned()],
            streaming: false,
        }
    }
}

/// Input for one agent turn.
#[derive(Debug, Clone)]
pub struct InvokeRequest {
    pub task_id: String,
    pub context_id: Option<String>,
    pub text: String,
    pub images: Vec<InlineImage>,
}

/// Output of a non-streaming turn.
#[derive(Debug, Clone)]
pub enum AgentResult {
    Text(String),
    Parts(Vec<Part>),
    InputRequired {
        parts: Vec<Part>,
        metadata: Option<Value>,
    },
}

/// One chunk of a streaming turn.
#[derive(Debug, Clone)]
pub enum StreamChunk {
    Text(String),
    Part(Part),
    InputRequired {
        parts: Vec<Part>,
        metadata: Option<Value>,
    },
}

pub type StreamStream =
    Pin<Box<dyn futures_util::Stream<Item = Result<StreamChunk, AgentError>> + Send>>;

/// An A2A agent implementation.
pub trait Agent: Send + Sync {
    fn metadata(&self) -> AgentMetadata;

    /// Image input policy, when the agent accepts inline images.
    fn image_policy(&self) -> Option<ImageInputPolicy> {
        None
    }

    fn supports_streaming(&self) -> bool {
        false
    }

    fn invoke<'a>(&'a self, req: InvokeRequest) -> BoxFuture<'a, Result<AgentResult, AgentError>>;

    fn stream<'a>(
        &'a self,
        _req: InvokeRequest,
    ) -> BoxFuture<'a, Result<StreamStream, AgentError>> {
        Box::pin(async { Err(AgentError::internal("agent does not support streaming")) })
    }

    fn cancel<'a>(
        &'a self,
        _task_id: &'a str,
        _context_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }

    fn close<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}
