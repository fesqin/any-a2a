pub mod antigravity;
pub mod claude;
pub mod cli_common;
pub mod codex;
pub mod command;
pub mod dsh_headless;
pub mod n8n;
pub mod ollama;
pub mod omp;
pub mod openclaw;
pub mod pi;
pub mod rpc;
pub mod session;

use std::sync::Arc;

use crate::agent::Agent;
use crate::config::AdapterConfig;

/// Build an agent from validated adapter configuration.
pub fn build_agent(
    adapter: &AdapterConfig,
    working_dir: &std::path::Path,
    timeout_seconds: f64,
    secret_vars: &[String],
) -> Result<Arc<dyn Agent>, String> {
    match adapter {
        AdapterConfig::Claude { .. } => {
            claude::build(adapter, working_dir, timeout_seconds, secret_vars)
        }
        AdapterConfig::Codex { .. } => {
            codex::build(adapter, working_dir, timeout_seconds, secret_vars)
        }
        AdapterConfig::Antigravity { .. } => {
            antigravity::build(adapter, working_dir, timeout_seconds, secret_vars)
        }
        AdapterConfig::Pi { .. } => pi::build(adapter, working_dir, timeout_seconds, secret_vars),
        AdapterConfig::Omp { .. } => omp::build(adapter, working_dir, timeout_seconds, secret_vars),
        AdapterConfig::Openclaw { .. } => {
            openclaw::build(adapter, working_dir, timeout_seconds, secret_vars)
        }
        AdapterConfig::DshHeadless { .. } => {
            dsh_headless::build(adapter, working_dir, timeout_seconds, secret_vars)
        }
        AdapterConfig::N8n { .. } => n8n::build(adapter, timeout_seconds),
        AdapterConfig::Ollama { .. } => ollama::build(adapter, timeout_seconds),
        AdapterConfig::Command { .. } => {
            command::build(adapter, working_dir, timeout_seconds, secret_vars)
        }
    }
}
