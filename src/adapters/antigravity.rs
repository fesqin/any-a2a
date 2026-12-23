use std::sync::Arc;

use serde_json::Value;

use crate::agent::Agent;
use crate::config::AdapterConfig;
use crate::error::AgentError;
use crate::image_input::InlineImage;
use crate::process::StreamEvent;

use super::cli_common::{
    CliAdapterCore, CliHooks, ParsedOutput, SimpleCliAgent, StreamRunState, cli_metadata,
};
use super::session::{SessionStore, default_session_store};

const MAX_PROMPT_BYTES: usize = 128 * 1024 - 1 - "--print=".len();

pub struct AntigravityHooks {
    pub executable: String,
    pub args: Vec<String>,
    pub skip_permissions: bool,
}

pub fn build(
    adapter: &AdapterConfig,
    working_dir: &std::path::Path,
    timeout_seconds: f64,
    secret_vars: &[String],
) -> Result<Arc<dyn Agent>, String> {
    let AdapterConfig::Antigravity {
        executable,
        args,
        env,
        timeout,
        skip_permissions,
        session_store_path,
    } = adapter
    else {
        return Err("antigravity adapter configuration expected".to_owned());
    };
    let timeout_seconds = timeout.unwrap_or(timeout_seconds);
    let skip = skip_permissions.unwrap_or_else(|| {
        std::env::var("A2A_ANTIGRAVITY_SKIP_PERMISSIONS")
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true"))
            .unwrap_or(false)
    });
    let sessions = match session_store_path {
        Some(path) => SessionStore::new(Some(std::path::PathBuf::from(path))),
        None => default_session_store("antigravity", working_dir),
    };
    let core = Arc::new(CliAdapterCore::new(
        working_dir.to_path_buf(),
        timeout_seconds,
        env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        secret_vars.to_vec(),
        sessions,
    ));
    let hooks = Arc::new(AntigravityHooks {
        executable: executable.clone().unwrap_or_else(|| "agy".to_owned()),
        args: args.clone(),
        skip_permissions: skip,
    });
    Ok(Arc::new(SimpleCliAgent {
        metadata: cli_metadata("Antigravity", "Google Antigravity coding agent", &[], true),
        core,
        hooks,
        image_policy: None,
    }))
}

fn events(stdout: &str) -> impl Iterator<Item = Value> + '_ {
    stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .filter(Value::is_object)
}

fn conversation_id(event: &Value) -> Option<String> {
    let direct = event
        .get("conversation_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    if direct.is_some() {
        return direct.map(str::to_owned);
    }
    event
        .get("result")
        .and_then(|r| r.get("conversation_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn agent_delta(event: &Value) -> Option<String> {
    if event.get("event").and_then(Value::as_str) != Some("step_update") {
        return None;
    }
    let step = event.get("step_update")?;
    if step.get("step_type").and_then(Value::as_str) != Some("agent_response") {
        return None;
    }
    step.get("text_delta")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn result_error(result: &Value) -> Option<String> {
    let status = result.get("status").and_then(Value::as_str).unwrap_or("");
    if status == "SUCCESS" {
        return None;
    }
    let detail = result
        .get("error")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let base = if status == "WAITING" {
        "Antigravity run ended waiting on input (status WAITING), which a headless run cannot answer".to_owned()
    } else {
        format!(
            "Antigravity run failed (status {})",
            if status.is_empty() { "missing" } else { status }
        )
    };
    Some(match detail {
        Some(d) => format!("{base}: {d}"),
        None => base,
    })
}

impl CliHooks for AntigravityHooks {
    fn binary_not_found(&self) -> String {
        format!(
            "Antigravity CLI binary not found at '{}'. Ensure the Antigravity CLI (agy) is installed and in PATH.",
            self.executable
        )
    }

    fn build_command(
        &self,
        prompt: &str,
        _images: &[InlineImage],
        session: Option<&str>,
        _context_id: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>), AgentError> {
        if prompt.len() > MAX_PROMPT_BYTES {
            return Err(AgentError::internal(format!(
                "Prompt too large for the Antigravity CLI: agy takes it as one command-line argument, limited to {MAX_PROMPT_BYTES} bytes"
            )));
        }
        let mut argv = vec![self.executable.clone()];
        argv.extend(self.args.iter().cloned());
        argv.push("--output-format".to_owned());
        argv.push("stream-json".to_owned());
        argv.push("--disable-slash-commands".to_owned());
        if self.skip_permissions {
            argv.push("--dangerously-skip-permissions".to_owned());
        }
        if let Some(id) = session {
            argv.push("--conversation".to_owned());
            argv.push(id.to_owned());
        }
        argv.push(format!("--print={prompt}"));
        Ok((argv, None))
    }

    fn parse_output(&self, stdout: &str) -> Result<ParsedOutput, AgentError> {
        let mut deltas = String::new();
        let mut conversation = None;
        let mut result: Option<Value> = None;
        for event in events(stdout) {
            if let Some(id) = conversation_id(&event) {
                conversation = Some(id);
            }
            if let Some(delta) = agent_delta(&event) {
                deltas.push_str(&delta);
            }
            if event.get("event").and_then(Value::as_str) == Some("result")
                && let Some(r) = event.get("result").filter(|r| r.is_object())
            {
                result = Some(r.clone());
            }
        }
        let Some(result) = result else {
            return Err(AgentError::internal(
                "Antigravity run ended without a result event",
            ));
        };
        if let Some(error) = result_error(&result) {
            return Err(AgentError::internal(error));
        }
        let text = if !deltas.is_empty() {
            deltas
        } else {
            result
                .get("response")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        if text.trim().is_empty() {
            return Err(AgentError::internal("Antigravity returned no output"));
        }
        Ok(ParsedOutput {
            text,
            session_id: conversation,
            parts: Vec::new(),
        })
    }

    fn extract_error(&self, stdout: &str) -> Option<String> {
        events(stdout)
            .filter(|e| e.get("event").and_then(Value::as_str) == Some("result"))
            .filter_map(|e| {
                e.get("result")
                    .filter(|r| r.is_object())
                    .and_then(result_error)
            })
            .last()
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn handle_stream_line(&self, line: &str, state: &mut StreamRunState) -> Option<StreamEvent> {
        let event: Value = serde_json::from_str(line).ok()?;
        if !event.is_object() {
            return None;
        }
        state.any_event = true;
        if event.get("event").and_then(Value::as_str) == Some("result")
            && let Some(result) = event.get("result").filter(|r| r.is_object())
        {
            state.result_seen = true;
            if let Some(error) = result_error(result) {
                return Some(StreamEvent {
                    error: Some(error),
                    ..Default::default()
                });
            }
            let response = result.get("response").and_then(Value::as_str).unwrap_or("");
            let fallback = !state.text_seen && !response.trim().is_empty();
            return Some(StreamEvent {
                text: if fallback {
                    Some(response.to_owned())
                } else {
                    None
                },
                session_id: conversation_id(&event),
                ..Default::default()
            });
        }
        if let Some(delta) = agent_delta(&event) {
            state.text_seen = true;
            return Some(StreamEvent {
                text: Some(delta),
                ..Default::default()
            });
        }
        None
    }

    fn is_stale_stream(&self, _line: &str) -> bool {
        false
    }

    fn is_stale_after_run(&self, state: &StreamRunState, _stderr: &str) -> bool {
        // agy does not fail on a stale conversation; it starts a new one.
        if state.any_event {
            return false;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hooks() -> AntigravityHooks {
        AntigravityHooks {
            executable: "agy".into(),
            args: vec![],
            skip_permissions: false,
        }
    }

    #[test]
    fn parses_deltas_and_result() {
        let stdout = r#"{"event":"init","conversation_id":"c1"}
{"event":"step_update","step_update":{"step_type":"tool","text_delta":"no"}}
{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"hel"}}
{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"lo"}}
{"event":"result","result":{"status":"SUCCESS","response":"hello","conversation_id":"c1"}}"#;
        let parsed = hooks().parse_output(stdout).unwrap();
        assert_eq!(parsed.text, "hello");
        assert_eq!(parsed.session_id.as_deref(), Some("c1"));
    }

    #[test]
    fn reports_waiting_and_missing_result() {
        let stdout = r#"{"event":"result","result":{"status":"WAITING","error":"need approval"}}"#;
        let err = hooks().parse_output(stdout).unwrap_err();
        assert!(err.message().contains("status WAITING"));
        assert!(err.message().contains("need approval"));
        let err = hooks().parse_output("").unwrap_err();
        assert_eq!(
            err.message(),
            "Antigravity run ended without a result event"
        );
    }

    #[test]
    fn builds_print_flag_without_stdin() {
        let (argv, stdin) = hooks()
            .build_command("hi", &[], Some("conv"), None)
            .unwrap();
        assert_eq!(argv.last().unwrap(), "--print=hi");
        assert!(argv.contains(&"--conversation".to_owned()));
        assert!(stdin.is_none());
    }
}
