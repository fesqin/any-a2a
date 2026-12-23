use std::path::PathBuf;
use std::sync::Arc;

use crate::agent::Agent;
use crate::config::AdapterConfig;
use crate::error::AgentError;
use crate::image_input::InlineImage;

use super::cli_common::{CliAdapterCore, CliHooks, ParsedOutput, SimpleCliAgent, cli_metadata};
use super::session::SessionStore;

pub struct DshHooks {
    pub executable: String,
    pub args: Vec<String>,
    pub profile: String,
}

pub fn build(
    adapter: &AdapterConfig,
    working_dir: &std::path::Path,
    timeout_seconds: f64,
    secret_vars: &[String],
) -> Result<Arc<dyn Agent>, String> {
    let AdapterConfig::DshHeadless {
        executable,
        args,
        env,
        timeout,
        dsh_home,
        profile,
    } = adapter
    else {
        return Err("dsh-headless adapter configuration expected".to_owned());
    };
    let mut env_map: std::collections::BTreeMap<String, String> = env.clone();
    let env_home = env_map
        .get("DSH_HOME")
        .map(|v| v.trim().to_owned())
        .unwrap_or_default();
    let resolved_home = if !env_home.is_empty() {
        resolve_against(working_dir, &env_home)
    } else if let Some(home) = dsh_home {
        resolve_against(working_dir, home)
    } else if let Ok(env_value) = std::env::var("DSH_HOME") {
        if env_value.trim().is_empty() {
            default_dsh_home(working_dir)
        } else {
            resolve_against(working_dir, env_value.trim())
        }
    } else {
        default_dsh_home(working_dir)
    };
    let _ = std::fs::create_dir_all(&resolved_home);
    env_map.insert(
        "DSH_HOME".to_owned(),
        resolved_home.to_string_lossy().into_owned(),
    );
    let timeout_seconds = timeout.unwrap_or(timeout_seconds);
    let core = Arc::new(CliAdapterCore::new(
        working_dir.to_path_buf(),
        timeout_seconds,
        env_map.into_iter().collect(),
        secret_vars.to_vec(),
        SessionStore::new(None),
    ));
    let hooks = Arc::new(DshHooks {
        executable: executable.clone().unwrap_or_else(|| "dsh".to_owned()),
        args: args.clone(),
        profile: profile.clone(),
    });
    Ok(Arc::new(SimpleCliAgent {
        metadata: cli_metadata(
            "DeepSeek Harness (headless)",
            "DeepSeek Harness coding agent, one task per request",
            &[],
            false,
        ),
        core,
        hooks,
        image_policy: None,
    }))
}

fn resolve_against(working_dir: &std::path::Path, value: &str) -> PathBuf {
    let expanded = crate::config::expand_tilde(value);
    let joined = if expanded.is_absolute() {
        expanded
    } else {
        working_dir.join(expanded)
    };
    std::path::absolute(&joined).unwrap_or(joined)
}

fn default_dsh_home(working_dir: &std::path::Path) -> PathBuf {
    super::session::default_state_dir("deepseek-harness", working_dir)
}

impl CliHooks for DshHooks {
    fn binary_not_found(&self) -> String {
        format!(
            "dsh binary not found at '{}'. Check dsh_path.",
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
        let mut argv = vec![
            self.executable.clone(),
            "--profile".to_owned(),
            self.profile.clone(),
        ];
        argv.extend(self.args.iter().cloned());
        Ok((argv, Some(prompt.to_owned())))
    }

    fn validate_prompt(&self, prompt: &str) -> Result<(), AgentError> {
        if prompt.trim().is_empty() {
            return Err(AgentError::internal(
                "DeepSeek Harness headless needs a non-empty task",
            ));
        }
        Ok(())
    }

    fn parse_output(&self, stdout: &str) -> Result<ParsedOutput, AgentError> {
        Ok(ParsedOutput {
            text: stdout.trim().to_owned(),
            session_id: None,
            parts: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_headless_profile_command() {
        let hooks = DshHooks {
            executable: "dsh".into(),
            args: vec!["--verbose".into()],
            profile: "headless".into(),
        };
        let (argv, stdin) = hooks.build_command("do it", &[], None, None).unwrap();
        assert_eq!(argv, vec!["dsh", "--profile", "headless", "--verbose"]);
        assert_eq!(stdin.as_deref(), Some("do it"));
        assert!(hooks.validate_prompt("  ").is_err());
    }

    #[test]
    fn resolves_relative_dsh_home_against_working_dir() {
        let dir = tempfile::tempdir().unwrap();
        let path = resolve_against(dir.path(), "state");
        assert!(path.starts_with(dir.path()));
    }
}
