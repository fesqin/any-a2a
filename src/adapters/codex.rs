use std::sync::Arc;

use serde_json::Value;

use crate::agent::Agent;
use crate::config::AdapterConfig;
use crate::error::AgentError;
use crate::image_input::{ImageInputPolicy, InlineImage};
use crate::process::StreamEvent;

use super::cli_common::{
    CliAdapterCore, CliHooks, ParsedOutput, SimpleCliAgent, StreamRunState, cli_metadata,
};
use super::session::{SessionStore, default_session_store};

const STALE_PATTERNS: [&str; 4] = [
    "no saved session found with id ",
    "no rollout found for thread id ",
    "no rollout found for conversation id ",
    "thread not found: ",
];

pub struct CodexHooks {
    pub executable: String,
    pub args: Vec<String>,
    pub bypass_approvals: bool,
    pub skip_git_check: bool,
    pub image_enabled: bool,
}

pub fn build(
    adapter: &AdapterConfig,
    working_dir: &std::path::Path,
    timeout_seconds: f64,
    secret_vars: &[String],
) -> Result<Arc<dyn Agent>, String> {
    let AdapterConfig::Codex {
        executable,
        args,
        env,
        timeout,
        bypass_approvals,
        skip_git_check,
        session_store_path,
        image_input,
        image_mime_types,
    } = adapter
    else {
        return Err("codex adapter configuration expected".to_owned());
    };
    let policy = ImageInputPolicy::new(*image_input, image_mime_types.as_deref())?;
    if policy.enabled {
        for arg in args {
            let name = arg.split('=').next().unwrap_or("");
            if matches!(name, "--image" | "--remote" | "--remote-auth-token-env")
                || arg.starts_with("-i")
                || matches!(arg.as_str(), "review" | "resume" | "fork")
            {
                return Err(
                    "Codex image input manages local image paths and requires local exec."
                        .to_owned(),
                );
            }
        }
    }
    let timeout_seconds = timeout.unwrap_or(timeout_seconds);
    let bypass = bypass_approvals.unwrap_or_else(|| env_flag("A2A_CODEX_BYPASS_APPROVALS"));
    let skip_git = skip_git_check.unwrap_or_else(|| env_flag("A2A_CODEX_SKIP_GIT_CHECK"));
    let sessions = match session_store_path {
        Some(path) => SessionStore::new(Some(std::path::PathBuf::from(path))),
        None => default_session_store("codex", working_dir),
    };
    let core = Arc::new(CliAdapterCore::new(
        working_dir.to_path_buf(),
        timeout_seconds,
        env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        secret_vars.to_vec(),
        sessions,
    ));
    let hooks = Arc::new(CodexHooks {
        executable: executable.clone().unwrap_or_else(|| "codex".to_owned()),
        args: args.clone(),
        bypass_approvals: bypass,
        skip_git_check: skip_git,
        image_enabled: policy.enabled,
    });
    Ok(Arc::new(SimpleCliAgent {
        metadata: cli_metadata(
            "Codex",
            "OpenAI Codex coding agent",
            &policy.mime_types,
            false,
        ),
        core,
        hooks,
        image_policy: Some(policy),
    }))
}

fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true"))
        .unwrap_or(false)
}

fn extract_thread_id(event: &Value) -> Option<String> {
    if let Some(id) = event
        .get("thread_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(id.to_owned());
    }
    event
        .get("thread")
        .and_then(|t| t.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn unwrap_api_error(message: &str) -> String {
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(message)
        && let Some(inner) = map
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
        && !inner.is_empty()
    {
        return inner.to_owned();
    }
    message.to_owned()
}

fn error_records(stdout: &str) -> Vec<String> {
    let mut records = Vec::new();
    for line in stdout.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("error") => records.push(
                event
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            ),
            Some("turn.failed") => {
                let message = match event.get("error") {
                    Some(Value::Object(map)) => map
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => String::new(),
                };
                records.push(message);
            }
            _ => {}
        }
    }
    records
}

pub fn missing_thread(stdout: &str, stderr: &str, thread_id: &str) -> bool {
    let expected: Vec<String> = STALE_PATTERNS
        .iter()
        .map(|p| format!("{p}{}", thread_id.to_ascii_lowercase()))
        .collect();
    let mut messages: Vec<String> = if stderr.is_empty() {
        Vec::new()
    } else {
        vec![stderr.to_owned()]
    };
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
            return false;
        };
        let Some(obj) = event.as_object() else {
            return false;
        };
        let target = match obj.get("type").and_then(Value::as_str) {
            Some("turn.failed") => obj.get("error"),
            Some("error") => Some(&event),
            _ => return false,
        };
        let Some(message) = target
            .and_then(|t| t.get("message"))
            .and_then(Value::as_str)
        else {
            return false;
        };
        messages.push(message.to_owned());
    }
    !messages.is_empty()
        && messages.iter().all(|m| {
            let normalized = m.trim().to_ascii_lowercase();
            let normalized = normalized.strip_prefix("error: ").unwrap_or(&normalized);
            expected.iter().any(|e| e == normalized)
        })
}

impl CliHooks for CodexHooks {
    fn binary_not_found(&self) -> String {
        format!(
            "Codex binary not found at '{}'. Ensure the OpenAI Codex CLI is installed and in PATH.",
            self.executable
        )
    }

    fn build_command(
        &self,
        prompt: &str,
        images: &[InlineImage],
        session: Option<&str>,
        _context_id: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>), AgentError> {
        if !images.is_empty() && prompt.trim().is_empty() {
            return Err(AgentError::user_facing(
                "Codex requires a text prompt alongside images.",
            ));
        }
        let mut argv = vec![self.executable.clone(), "exec".to_owned()];
        argv.extend(self.args.iter().cloned());
        if let Some(thread) = session {
            argv.push("resume".to_owned());
            argv.push(thread.to_owned());
        }
        argv.push("--json".to_owned());
        if self.bypass_approvals {
            argv.push("--dangerously-bypass-approvals-and-sandbox".to_owned());
        }
        if self.skip_git_check {
            argv.push("--skip-git-repo-check".to_owned());
        }
        if !images.is_empty() {
            let dir = tempfile::Builder::new()
                .prefix("a2a-codex-")
                .tempdir()
                .map_err(|_| {
                    AgentError::user_facing("Codex could not process the image request.")
                })?;
            let root = dir.path().to_path_buf();
            if root.to_string_lossy().contains(',') {
                return Err(AgentError::user_facing(
                    "Codex requires a temporary directory without commas.",
                ));
            }
            for (index, image) in images.iter().enumerate() {
                let path = root.join(format!("{index}.{}", image.suffix()));
                std::fs::write(&path, &image.data).map_err(|_| {
                    AgentError::user_facing("Codex could not process the image request.")
                })?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
                }
                argv.push("--image".to_owned());
                argv.push(path.to_string_lossy().into_owned());
            }
            // Keep the temp dir alive until the process exits by returning the path in stdin? We instead
            // leak the dir path into the prompt? No: store it in a static temp registry.
            crate::adapters::codex::keep_temp_dir(dir);
        }
        argv.push("-".to_owned());
        Ok((argv, Some(prompt.to_owned())))
    }

    fn parse_output(&self, stdout: &str) -> Result<ParsedOutput, AgentError> {
        let mut thread_id = None;
        let mut text_parts = Vec::new();
        for line in stdout.lines() {
            let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            match event.get("type").and_then(Value::as_str) {
                Some("thread.started") => thread_id = extract_thread_id(&event),
                Some("item.completed") => {
                    let item = event.get("item");
                    if item.and_then(|i| i.get("type")).and_then(Value::as_str)
                        == Some("agent_message")
                        && let Some(text) = item.and_then(|i| i.get("text")).and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        text_parts.push(text.to_owned());
                    }
                }
                Some("turn.failed") => {
                    let message = event
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("Unknown error");
                    return Err(AgentError::internal(format!(
                        "Codex turn failed: {message}"
                    )));
                }
                _ => {}
            }
        }
        if text_parts.is_empty() {
            return Err(AgentError::internal("Codex returned no visible output"));
        }
        Ok(ParsedOutput {
            text: text_parts.join("\n\n"),
            session_id: thread_id,
            parts: Vec::new(),
        })
    }

    fn extract_error(&self, stdout: &str) -> Option<String> {
        let mut error_msg: Option<String> = None;
        for line in stdout.lines() {
            let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            match event.get("type").and_then(Value::as_str) {
                Some("turn.failed") => {
                    if let Some(msg) = event
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str)
                        && !msg.is_empty()
                    {
                        error_msg = Some(msg.to_owned());
                    }
                }
                Some("error") if error_msg.is_none() => {
                    let msg = event
                        .get("message")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Codex reported an error");
                    error_msg = Some(msg.to_owned());
                }
                _ => {}
            }
        }
        error_msg.map(|m| unwrap_api_error(&m))
    }

    fn is_stale_session(&self, stdout: &str, stderr: &str) -> bool {
        let mut errors = error_records(stdout);
        errors.push(stderr.to_owned());
        let output = errors.join("\n").to_ascii_lowercase();
        STALE_PATTERNS.iter().any(|p| output.contains(p))
    }

    fn supports_streaming(&self) -> bool {
        false
    }

    fn handle_stream_line(&self, _line: &str, _state: &mut StreamRunState) -> Option<StreamEvent> {
        None
    }
}

// Temp dirs must live until the child process exits. A small process-global
// list with cleanup on drop at process exit is enough for staged images.
static TEMP_DIRS: std::sync::Mutex<Vec<tempfile::TempDir>> = std::sync::Mutex::new(Vec::new());

fn keep_temp_dir(dir: tempfile::TempDir) {
    if let Ok(mut dirs) = TEMP_DIRS.lock() {
        dirs.push(dir);
        if dirs.len() > 64 {
            dirs.remove(0);
        }
    }
}

/// Build argv for tests without spawning.
pub fn build_argv_for_test(
    hooks: &CodexHooks,
    prompt: &str,
    session: Option<&str>,
) -> (Vec<String>, Option<String>) {
    hooks.build_command(prompt, &[], session, None).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codex_events() {
        let hooks = CodexHooks {
            executable: "codex".into(),
            args: vec![],
            bypass_approvals: false,
            skip_git_check: false,
            image_enabled: false,
        };
        let stdout = r#"{"type":"thread.started","thread_id":"t1"}
{"type":"item.completed","item":{"type":"agent_message","text":"one"}}
{"type":"item.completed","item":{"type":"agent_message","text":"two"}}"#;
        let parsed = hooks.parse_output(stdout).unwrap();
        assert_eq!(parsed.text, "one\n\ntwo");
        assert_eq!(parsed.session_id.as_deref(), Some("t1"));
        let err = hooks
            .parse_output(r#"{"type":"turn.failed","error":{"message":"bad"}}"#)
            .unwrap_err();
        assert_eq!(err.message(), "Codex turn failed: bad");
        let err = hooks.parse_output("").unwrap_err();
        assert_eq!(err.message(), "Codex returned no visible output");
    }

    #[test]
    fn detects_stale_thread_and_unwraps_api_errors() {
        let hooks = CodexHooks {
            executable: "codex".into(),
            args: vec![],
            bypass_approvals: false,
            skip_git_check: false,
            image_enabled: false,
        };
        assert!(
            hooks.is_stale_session(r#"{"type":"error","message":"thread not found: ABC"}"#, "")
        );
        assert_eq!(
            hooks
                .extract_error(
                    r#"{"type":"error","message":"{\"error\":{\"message\":\"inner\"}}"}"#
                )
                .as_deref(),
            Some("inner")
        );
        assert!(missing_thread(
            r#"{"type":"error","message":"thread not found: abc"}"#,
            "",
            "abc"
        ));
        assert!(!missing_thread(
            r#"{"type":"item.completed","item":{}}"#,
            "",
            "abc"
        ));
    }
}
