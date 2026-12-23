use std::sync::Arc;

use crate::agent::Agent;
use crate::config::AdapterConfig;
use crate::error::AgentError;
use crate::image_input::InlineImage;

use super::cli_common::{CliAdapterCore, CliHooks, ParsedOutput, SimpleCliAgent, cli_metadata};
use super::session::SessionStore;

pub struct CommandHooks {
    pub executable: String,
    pub args: Vec<String>,
}

pub fn build(
    adapter: &AdapterConfig,
    working_dir: &std::path::Path,
    timeout_seconds: f64,
    secret_vars: &[String],
) -> Result<Arc<dyn Agent>, String> {
    let AdapterConfig::Command {
        executable,
        args,
        env,
        timeout,
    } = adapter
    else {
        return Err("command adapter configuration expected".to_owned());
    };
    let timeout_seconds = timeout.unwrap_or(timeout_seconds);
    let core = Arc::new(CliAdapterCore::new(
        working_dir.to_path_buf(),
        timeout_seconds,
        env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        secret_vars.to_vec(),
        SessionStore::new(None),
    ));
    let hooks = Arc::new(CommandHooks {
        executable: executable.clone(),
        args: args.clone(),
    });
    Ok(Arc::new(SimpleCliAgent {
        metadata: cli_metadata("Command", "Generic command adapter", &[], false),
        core,
        hooks,
        image_policy: None,
    }))
}

impl CliHooks for CommandHooks {
    fn binary_not_found(&self) -> String {
        format!(
            "Command binary not found at '{}'. Ensure it is installed and in PATH.",
            self.executable
        )
    }

    fn build_command(
        &self,
        prompt: &str,
        _images: &[InlineImage],
        _session: Option<&str>,
        _context_id: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>), AgentError> {
        let mut argv = vec![self.executable.clone()];
        argv.extend(self.args.iter().cloned());
        Ok((argv, Some(prompt.to_owned())))
    }

    fn parse_output(&self, stdout: &str) -> Result<ParsedOutput, AgentError> {
        Ok(ParsedOutput {
            text: stdout.trim_end_matches(['\r', '\n']).to_owned(),
            session_id: None,
            parts: Vec::new(),
        })
    }
}
