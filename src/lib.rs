//! Expose local agents and HTTP services as A2A 1.0 servers.

pub mod adapters;
pub mod agent;
pub mod auth;
pub mod card;
pub mod cli;
pub mod config;
pub mod display;
pub mod error;
pub mod executor;
pub mod image_input;
pub mod output_modes;
pub mod process;
pub mod push;
pub mod server;
pub mod task_store;

pub use agent::{
    Agent, AgentMetadata, AgentResult, BoxFuture, InvokeRequest, StreamChunk, StreamStream,
};
pub use config::Config;
pub use error::AgentError;
pub use server::{RunningServer, ServerConfig, serve};
