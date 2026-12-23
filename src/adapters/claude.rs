use std::sync::Arc;

use serde_json::{Value, json};

use crate::agent::Agent;
use crate::config::AdapterConfig;
use crate::error::AgentError;
use crate::image_input::{ImageInputPolicy, InlineImage};
use crate::process::StreamEvent;

use super::cli_common::{
    CliAdapterCore, CliHooks, ParsedOutput, SimpleCliAgent, StreamRunState, cli_metadata,
};
use super::session::default_session_store;

const STALE_PATTERN: &str = "no conversation found with session id";
const RESULT_ERROR_FALLBACK: &str = "Claude Code reported an error result without a message";

pub struct ClaudeHooks {
    pub executable: String,
    pub args: Vec<String>,
    pub skip_permissions: bool,
    pub image_enabled: bool,
}

pub fn build(
    adapter: &AdapterConfig,
    working_dir: &std::path::Path,
    timeout_seconds: f64,
    secret_vars: &[String],
) -> Result<Arc<dyn Agent>, String> {
    let AdapterConfig::Claude {
        executable,
        args,
        env,
        timeout,
        skip_permissions,
        session_store_path,
        image_input,
        image_mime_types,
    } = adapter
    else {
        return Err("claude adapter configuration expected".to_owned());
    };
    let policy = ImageInputPolicy::new(*image_input, image_mime_types.as_deref())?;
    if policy.enabled {
        for arg in args {
            if matches!(
                arg.split('=').next().unwrap_or(""),
                "--input-format" | "--replay-user-messages"
            ) {
                return Err("image_input manages input format and forbids user replay".to_owned());
            }
        }
    }
    let timeout_seconds = timeout.unwrap_or(timeout_seconds);
    let skip = skip_permissions.unwrap_or_else(|| env_flag("A2A_CLAUDE_SKIP_PERMISSIONS"));
    let sessions = match session_store_path {
        Some(path) => super::session::SessionStore::new(Some(std::path::PathBuf::from(path))),
        None => default_session_store("claude-code", working_dir),
    };
    let core = Arc::new(CliAdapterCore::new(
        working_dir.to_path_buf(),
        timeout_seconds,
        env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        secret_vars.to_vec(),
        sessions,
    ));
    let hooks = Arc::new(ClaudeHooks {
        executable: executable.clone().unwrap_or_else(|| "claude".to_owned()),
        args: args.clone(),
        skip_permissions: skip,
        image_enabled: policy.enabled,
    });
    Ok(Arc::new(SimpleCliAgent {
        metadata: cli_metadata(
            "Claude Code",
            "Claude Code coding agent",
            &policy.mime_types,
            true,
        ),
        core,
        hooks,
        image_policy: Some(policy),
    }))
}

pub fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true"))
        .unwrap_or(false)
}

fn result_error(obj: &Value) -> Option<String> {
    if !obj
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    let message = obj
        .get("result")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    Some(message.unwrap_or(RESULT_ERROR_FALLBACK).to_owned())
}

fn error_message(obj: &Value) -> String {
    match obj.get("error") {
        Some(Value::Object(map)) => map
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => "Unknown error".to_owned(),
    }
}

fn extract_text(obj: &Value) -> Vec<String> {
    let mut chunks = Vec::new();
    if let Some(content) = obj
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
    {
        for block in content {
            if block.get("type").and_then(Value::as_str) == Some("text")
                && let Some(text) = block.get("text").and_then(Value::as_str)
                && !text.is_empty()
            {
                chunks.push(text.to_owned());
            }
        }
    }
    chunks
}

fn event_shows_started_work(obj: &Value) -> bool {
    let obj_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
    if matches!(obj_type, "assistant" | "tool_progress" | "tool_use_summary") {
        return true;
    }
    if obj_type == "user"
        && let Some(content) = obj
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
    {
        return content
            .iter()
            .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"));
    }
    false
}

fn error_records(stdout: &str) -> Vec<String> {
    let mut records = Vec::new();
    for line in stdout.lines() {
        let Ok(obj) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        match obj.get("type").and_then(Value::as_str) {
            Some("error") => records.push(error_message(&obj)),
            Some("result")
                if obj
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false) =>
            {
                records.push(
                    obj.get("result")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                );
            }
            _ => {}
        }
    }
    records
}

fn transcript_shows_started_work(stdout: &str) -> bool {
    stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .any(|obj| event_shows_started_work(&obj))
}

impl ClaudeHooks {
    fn image_stdin(images: &[InlineImage], text: &str) -> String {
        let mut content = Vec::new();
        if !text.is_empty() {
            content.push(json!({"type": "text", "text": text}));
        }
        for image in images {
            content.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": image.media_type,
                    "data": image.base64_data(),
                }
            }));
        }
        let message = json!({
            "type": "user",
            "session_id": "default",
            "message": {"role": "user", "content": content}
        });
        format!("{message}\n")
    }
}

impl CliHooks for ClaudeHooks {
    fn binary_not_found(&self) -> String {
        format!(
            "Claude Code binary not found at '{}'. Ensure Claude Code CLI is installed and in PATH.",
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
        let mut argv = vec![self.executable.clone()];
        argv.extend(self.args.iter().cloned());
        argv.extend([
            "-p".to_owned(),
            "--output-format".to_owned(),
            "stream-json".to_owned(),
            "--verbose".to_owned(),
            "--disallowedTools".to_owned(),
            "AskUserQuestion".to_owned(),
        ]);
        if self.skip_permissions {
            argv.push("--dangerously-skip-permissions".to_owned());
        }
        if let Some(session) = session {
            argv.push("--resume".to_owned());
            argv.push(session.to_owned());
        }
        if !images.is_empty() {
            argv.push("--input-format".to_owned());
            argv.push("stream-json".to_owned());
            return Ok((argv, Some(Self::image_stdin(images, prompt))));
        }
        Ok((argv, Some(prompt.to_owned())))
    }

    fn parse_output(&self, stdout: &str) -> Result<ParsedOutput, AgentError> {
        let mut accumulated = Vec::new();
        let mut session_id = None;
        for line in stdout.lines() {
            let Ok(obj) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            match obj.get("type").and_then(Value::as_str) {
                Some("error") => {
                    return Err(AgentError::internal(format!(
                        "Claude Code error: {}",
                        error_message(&obj)
                    )));
                }
                Some("assistant") => {
                    let text: String = extract_text(&obj).concat();
                    if !text.is_empty() {
                        accumulated.push(text);
                    }
                }
                Some("result") => {
                    if let Some(error) = result_error(&obj) {
                        return Err(AgentError::internal(format!("Claude Code error: {error}")));
                    }
                    session_id = obj
                        .get("session_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                }
                _ => {}
            }
        }
        if accumulated.is_empty() {
            return Err(AgentError::internal("Claude Code returned no output"));
        }
        Ok(ParsedOutput {
            text: accumulated.join("\n\n"),
            session_id,
            parts: Vec::new(),
        })
    }

    fn extract_error(&self, stdout: &str) -> Option<String> {
        for line in stdout.lines().rev() {
            if let Ok(obj) = serde_json::from_str::<Value>(line.trim())
                && obj.get("type").and_then(Value::as_str) == Some("result")
            {
                return result_error(&obj);
            }
        }
        None
    }

    fn is_stale_session(&self, stdout: &str, stderr: &str) -> bool {
        if transcript_shows_started_work(stdout) {
            return false;
        }
        let mut errors = error_records(stdout);
        errors.push(stderr.to_owned());
        let output = errors.join("\n").to_ascii_lowercase();
        output.contains(STALE_PATTERN)
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn handle_stream_line(&self, line: &str, state: &mut StreamRunState) -> Option<StreamEvent> {
        let obj: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                if state.image_session_id.is_some() {
                    state.started = true;
                }
                return None;
            }
        };
        let obj_type = obj.get("type").and_then(Value::as_str);
        if state.image_session_id.is_some() {
            let allowed_prefix = (obj_type == Some("system")
                && obj.get("subtype").and_then(Value::as_str) == Some("init"))
                || obj_type == Some("error")
                || (obj_type == Some("result")
                    && obj
                        .get("is_error")
                        .and_then(Value::as_bool)
                        .unwrap_or(false));
            if !allowed_prefix {
                state.started = true;
            }
        }
        state.any_event = true;
        if obj_type == Some("error") {
            return Some(StreamEvent {
                error: Some(format!("Claude Code error: {}", error_message(&obj))),
                ..Default::default()
            });
        }
        if event_shows_started_work(&obj) {
            state.started = true;
        }
        if obj_type == Some("assistant") {
            let text: String = extract_text(&obj).concat();
            if text.is_empty() {
                return None;
            }
            state.text_seen = true;
            return Some(StreamEvent {
                text: Some(text),
                new_message: true,
                ..Default::default()
            });
        }
        if obj_type == Some("result") {
            if let Some(error) = result_error(&obj) {
                return Some(StreamEvent {
                    error: Some(format!("Claude Code error: {error}")),
                    ..Default::default()
                });
            }
            state.result_seen = true;
            return Some(StreamEvent {
                session_id: obj
                    .get("session_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                ..Default::default()
            });
        }
        None
    }

    fn is_stale_stream(&self, line: &str) -> bool {
        line.to_ascii_lowercase().contains(STALE_PATTERN)
    }

    fn is_stale_after_run(&self, state: &StreamRunState, stderr: &str) -> bool {
        if state.started {
            return false;
        }
        if let Some(expected) = &state.image_session_id {
            let expected = format!(
                "no conversation found with session id: {}",
                expected.to_ascii_lowercase()
            );
            return stderr
                .trim()
                .to_ascii_lowercase()
                .strip_prefix("error: ")
                .unwrap_or(stderr.trim().to_ascii_lowercase().as_str())
                == expected;
        }
        stderr.to_ascii_lowercase().contains(STALE_PATTERN)
    }
}

/// Build an image stdin frame for tests.
pub fn image_stdin_for_test(text: &str, images: &[InlineImage]) -> String {
    ClaudeHooks::image_stdin(images, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_assistant_text_and_session() {
        let hooks = ClaudeHooks {
            executable: "claude".into(),
            args: vec![],
            skip_permissions: false,
            image_enabled: false,
        };
        let stdout = r#"{"type":"system","subtype":"init"}
{"type":"assistant","message":{"content":[{"type":"text","text":"hello"},{"type":"text","text":"world"}]}}
{"type":"assistant","message":{"content":[{"type":"text","text":"again"}]}}
{"type":"result","is_error":false,"session_id":"sess-1"}"#;
        let parsed = hooks.parse_output(stdout).unwrap();
        assert_eq!(parsed.text, "helloworld\n\nagain");
        assert_eq!(parsed.session_id.as_deref(), Some("sess-1"));
    }

    #[test]
    fn reports_errors_and_empty_output() {
        let hooks = ClaudeHooks {
            executable: "claude".into(),
            args: vec![],
            skip_permissions: false,
            image_enabled: false,
        };
        let err = hooks
            .parse_output(r#"{"type":"error","error":{"message":"boom"}}"#)
            .unwrap_err();
        assert_eq!(err.message(), "Claude Code error: boom");
        let err = hooks
            .parse_output(r#"{"type":"result","is_error":true}"#)
            .unwrap_err();
        assert_eq!(
            err.message(),
            format!("Claude Code error: {RESULT_ERROR_FALLBACK}")
        );
        let err = hooks.parse_output("").unwrap_err();
        assert_eq!(err.message(), "Claude Code returned no output");
    }

    #[test]
    fn stale_session_detection_respects_started_work() {
        let hooks = ClaudeHooks {
            executable: "claude".into(),
            args: vec![],
            skip_permissions: false,
            image_enabled: false,
        };
        let stale = r#"{"type":"result","is_error":true,"result":"No conversation found with session ID: abc"}"#;
        assert!(hooks.is_stale_session(stale, ""));
        let started = format!("{stale}\n{{\"type\":\"assistant\",\"message\":{{\"content\":[]}}}}");
        assert!(!hooks.is_stale_session(&started, ""));
        assert!(!hooks.is_stale_session("", "some other error"));
    }

    #[test]
    fn streams_assistant_text_and_session() {
        let hooks = ClaudeHooks {
            executable: "claude".into(),
            args: vec![],
            skip_permissions: false,
            image_enabled: false,
        };
        let mut state = StreamRunState::default();
        let ev = hooks
            .handle_stream_line(
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hi"}]}}"#,
                &mut state,
            )
            .unwrap();
        assert_eq!(ev.text.as_deref(), Some("hi"));
        assert!(ev.new_message);
        let ev = hooks
            .handle_stream_line(
                r#"{"type":"result","is_error":false,"session_id":"s"}"#,
                &mut state,
            )
            .unwrap();
        assert_eq!(ev.session_id.as_deref(), Some("s"));
        assert!(state.started);
    }

    #[test]
    fn image_stdin_is_single_json_line() {
        let image = InlineImage {
            data: vec![1, 2, 3],
            media_type: "image/png".into(),
        };
        let stdin = image_stdin_for_test("look", &[image]);
        assert!(stdin.ends_with('\n'));
        let value: Value = serde_json::from_str(stdin.trim()).unwrap();
        assert_eq!(value["type"], "user");
        assert_eq!(value["session_id"], "default");
        assert_eq!(value["message"]["content"][0]["text"], "look");
        let expected = {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3])
        };
        assert_eq!(value["message"]["content"][1]["source"]["data"], expected);
    }
}
