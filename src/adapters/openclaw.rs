use std::collections::BTreeMap;
use std::sync::Arc;

use a2a_protocol_types::message::Part;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::agent::{Agent, AgentMetadata, AgentResult, BoxFuture, InvokeRequest};
use crate::config::AdapterConfig;
use crate::error::AgentError;
use crate::image_input::InlineImage;

use super::cli_common::{CliAdapterCore, CliHooks, ParsedOutput, cli_metadata};
use super::session::SessionStore;

const SESSION_ID_MAX_LEN: usize = 64;
const SESSION_HASH_HEX: usize = 24;
const ERROR_JSON_MAX_LEN: usize = 500;
const MEDIA_UNAVAILABLE: &str = "OpenClaw returned media that A2A clients cannot access.";

const MEDIA_TYPES: [(&str, &str); 10] = [
    (".png", "image/png"),
    (".jpg", "image/jpeg"),
    (".jpeg", "image/jpeg"),
    (".gif", "image/gif"),
    (".webp", "image/webp"),
    (".pdf", "application/pdf"),
    (".mp4", "video/mp4"),
    (".webm", "video/webm"),
    (".mp3", "audio/mpeg"),
    (".wav", "audio/wav"),
];
const DEFAULT_MEDIA_TYPE: &str = "application/octet-stream";

pub struct OpenClawHooks {
    pub executable: String,
    pub args: Vec<String>,
    pub session_id: String,
    pub agent_id: Option<String>,
    pub thinking: String,
    pub media_output: bool,
}

pub fn build(
    adapter: &AdapterConfig,
    working_dir: &std::path::Path,
    timeout_seconds: f64,
    secret_vars: &[String],
) -> Result<Arc<dyn Agent>, String> {
    let AdapterConfig::Openclaw {
        executable,
        args,
        env,
        timeout,
        session_id,
        agent_id,
        thinking,
        media_output,
    } = adapter
    else {
        return Err("openclaw adapter configuration expected".to_owned());
    };
    if !["off", "minimal", "low", "medium", "high", "xhigh"].contains(&thinking.as_str()) {
        return Err(format!(
            "Invalid thinking level: {thinking}. Valid values: off, minimal, low, medium, high, xhigh"
        ));
    }
    let timeout_seconds = timeout.unwrap_or(timeout_seconds);
    let core = Arc::new(CliAdapterCore::new(
        working_dir.to_path_buf(),
        timeout_seconds,
        env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        secret_vars.to_vec(),
        SessionStore::new(None),
    ));
    let session_id = session_id
        .clone()
        .unwrap_or_else(|| format!("a2a-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));
    let hooks = Arc::new(OpenClawHooks {
        executable: executable.clone().unwrap_or_else(|| "openclaw".to_owned()),
        args: args.clone(),
        session_id,
        agent_id: agent_id.clone(),
        thinking: thinking.clone(),
        media_output: *media_output,
    });
    let mut output_modes = vec!["text".to_owned()];
    if *media_output {
        let mut types: Vec<&str> = MEDIA_TYPES.iter().map(|(_, t)| *t).collect();
        types.sort_unstable();
        types.dedup();
        output_modes.extend(types.into_iter().map(str::to_owned));
        output_modes.push(DEFAULT_MEDIA_TYPE.to_owned());
    }
    let mut metadata = cli_metadata("OpenClaw", "OpenClaw AI agent", &[], false);
    metadata.output_modes = output_modes;
    Ok(Arc::new(OpenClawAgent {
        core,
        hooks,
        metadata,
    }))
}

struct OpenClawAgent {
    core: Arc<CliAdapterCore>,
    hooks: Arc<OpenClawHooks>,
    metadata: AgentMetadata,
}

impl Agent for OpenClawAgent {
    fn metadata(&self) -> AgentMetadata {
        self.metadata.clone()
    }

    fn invoke<'a>(&'a self, req: InvokeRequest) -> BoxFuture<'a, Result<AgentResult, AgentError>> {
        Box::pin(async move {
            super::cli_common::invoke_cli(&self.core, self.hooks.as_ref(), &req).await
        })
    }

    fn cancel<'a>(
        &'a self,
        task_id: &'a str,
        _context_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move { self.core.cancel(task_id).await })
    }
}

/// Map an A2A context id to an OpenClaw session id.
pub fn context_session_id(prefix: &str, context_id: Option<&str>) -> String {
    let Some(context_id) = context_id.filter(|c| !c.is_empty()) else {
        return prefix.to_owned();
    };
    let verbatim = format!("{prefix}-{context_id}");
    if verbatim.len() <= SESSION_ID_MAX_LEN
        && valid_verbatim_context(context_id)
        && !looks_hashed(&verbatim)
    {
        return verbatim;
    }
    let mut hasher = Sha256::new();
    hasher.update(prefix.as_bytes());
    hasher.update([0u8]);
    hasher.update(context_id.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().take(12).map(|b| format!("{b:02x}")).collect();
    let tail = format!("-h-{hex}");
    let lower = verbatim.to_ascii_lowercase();
    let readable: String = lower
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let readable = readable.trim_matches(|c| c == '-' || c == '_');
    let max_head = SESSION_ID_MAX_LEN - tail.len();
    let head = readable.chars().take(max_head).collect::<String>();
    let head = head.trim_end_matches(['-', '_']);
    let head = if head.is_empty() { "a2a" } else { head };
    format!("{head}{tail}")
}

fn valid_verbatim_context(context_id: &str) -> bool {
    let bytes = context_id.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let is_edge = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    let is_mid = |b: u8| is_edge(b) || b == b'-';
    is_edge(bytes[0]) && is_edge(bytes[bytes.len() - 1]) && bytes.iter().all(|&b| is_mid(b))
}

fn looks_hashed(value: &str) -> bool {
    value.rsplit_once("-h-").is_some_and(|(_, tail)| {
        tail.len() == SESSION_HASH_HEX
            && tail
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

/// Parse an OpenClaw JSON object from output that may carry prefix text.
pub fn extract_json(output: &str) -> Result<Value, AgentError> {
    if output.is_empty() {
        return Err(AgentError::internal(
            "OpenClaw command returned empty output",
        ));
    }
    if let Ok(value) = serde_json::from_str::<Value>(output) {
        return Ok(value);
    }
    let Some(start) = output.find('{') else {
        let preview: String = output.chars().take(200).collect();
        return Err(AgentError::internal(format!(
            "OpenClaw output does not contain JSON object: {preview}"
        )));
    };
    let mut stream = serde_json::Deserializer::from_str(&output[start..]).into_iter::<Value>();
    match stream.next() {
        Some(Ok(value)) => Ok(value),
        Some(Err(err)) => Err(AgentError::internal(format!(
            "Failed to parse OpenClaw JSON output: {err}"
        ))),
        None => Err(AgentError::internal(
            "Failed to parse OpenClaw JSON output: empty",
        )),
    }
}

fn error_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        }
        Value::Null => None,
        Value::Bool(false) => None,
        Value::Object(map) => {
            for key in ["message", "kind"] {
                if let Some(text) = map
                    .get(key)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(text.to_owned());
                }
            }
            let text = value.to_string();
            Some(text.chars().take(ERROR_JSON_MAX_LEN).collect())
        }
        other => Some(other.to_string().chars().take(ERROR_JSON_MAX_LEN).collect()),
    }
}

fn has_visible_payload(output: &Value) -> bool {
    output
        .get("payloads")
        .and_then(Value::as_array)
        .is_some_and(|payloads| {
            payloads.iter().any(|payload| {
                payload
                    .get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|t| !t.trim().is_empty())
                    || payload
                        .get("mediaUrl")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                    || payload
                        .get("mediaUrls")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty())
            })
        })
}

fn all_payloads_failed(output: &Value) -> Option<String> {
    let payloads = output.get("payloads").and_then(Value::as_array)?;
    if payloads.is_empty()
        || !payloads
            .iter()
            .all(|p| p.get("isError").and_then(Value::as_bool) == Some(true))
    {
        return None;
    }
    let texts: Vec<String> = payloads
        .iter()
        .filter_map(|p| p.get("text").and_then(Value::as_str))
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect();
    if texts.is_empty() {
        Some("Every OpenClaw payload was marked as an error".to_owned())
    } else {
        Some(texts.join("\n\n"))
    }
}

fn extract_failure_message(output: &Value, exit_failed: bool) -> Option<String> {
    for key in ["error", "error_message"] {
        if let Some(value) = output.get(key)
            && let Some(text) = error_text(value)
        {
            return Some(text);
        }
    }
    if (exit_failed || !has_visible_payload(output))
        && let Some(message) = output
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(message.to_owned());
    }
    if let Some(meta) = output.get("meta").filter(|m| m.is_object()) {
        for key in ["error", "error_message"] {
            if let Some(value) = meta.get(key)
                && let Some(text) = error_text(value)
            {
                return Some(text);
            }
        }
    }
    all_payloads_failed(output)
}

fn status_hint(output: &Value) -> Option<String> {
    let meta = output.get("meta")?;
    if let Some(stop_reason) = meta
        .get("stopReason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(format!(
            "OpenClaw completed without visible output (stop reason: {stop_reason})"
        ));
    }
    meta.get("warning")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn media_refs(payload: &Value) -> Option<Vec<String>> {
    let urls = payload.get("mediaUrls");
    let url = payload.get("mediaUrl");
    let mut refs = Vec::new();
    if let Some(urls) = urls {
        let array = urls.as_array()?;
        for item in array {
            let s = item.as_str()?;
            refs.push(s.to_owned());
        }
    }
    if let Some(url) = url {
        refs.push(url.as_str()?.to_owned());
    }
    Some(
        refs.into_iter()
            .map(|r| r.trim().to_owned())
            .filter(|r| !r.is_empty())
            .collect(),
    )
}

/// Validate a media reference as a public https URL; returns a skip reason.
pub fn media_skip_reason(reference: &str) -> Option<&'static str> {
    if reference
        .chars()
        .any(|c| c <= ' ' || ('\u{7f}'..='\u{9f}').contains(&c) || c == '\\' || c.is_whitespace())
    {
        return Some("invalid");
    }
    let Ok(parsed) = reqwest::Url::parse(reference) else {
        return Some("invalid");
    };
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return Some("scheme");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Some("credentials");
    }
    let Some(host) = parsed.host_str() else {
        return Some("host");
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.split('.').any(|label| label.is_empty()) {
        return Some("host");
    }
    if host.contains('%') {
        return Some("host");
    }
    if [
        ".localhost",
        ".local",
        ".internal",
        ".localdomain",
        ".home.arpa",
    ]
    .iter()
    .any(|s| host.ends_with(s))
    {
        return Some("host");
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return if is_public_ip(ip) { None } else { Some("host") };
    }
    let last_label = host.rsplit('.').next().unwrap_or("");
    if !last_label.is_empty()
        && (last_label.chars().all(|c| c.is_ascii_digit())
            || (last_label.starts_with("0x")
                && last_label[2..].chars().all(|c| c.is_ascii_hexdigit())))
    {
        return Some("host");
    }
    if !host.contains('.') {
        return Some("host");
    }
    None
}

fn is_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast())
        }
        std::net::IpAddr::V6(v6) => {
            let seg = v6.segments();
            if (seg[0] & 0xffc0) == 0xfec0 {
                return false;
            }
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip(std::net::IpAddr::V4(v4));
            }
            !(v6.is_loopback() || v6.is_unspecified() || v6.is_multicast())
        }
    }
}

fn detect_mime_type(url: &str) -> String {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase();
    for (ext, mime) in MEDIA_TYPES {
        if path.ends_with(ext) {
            return mime.to_owned();
        }
    }
    DEFAULT_MEDIA_TYPE.to_owned()
}

impl CliHooks for OpenClawHooks {
    fn binary_not_found(&self) -> String {
        format!(
            "OpenClaw binary not found at '{}'. Ensure OpenClaw is installed and in PATH.",
            self.executable
        )
    }

    fn build_command(
        &self,
        prompt: &str,
        _images: &[InlineImage],
        _session: Option<&str>,
        context_id: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>), AgentError> {
        let session = context_session_id(&self.session_id, context_id);
        let mut argv = vec![self.executable.clone(), "agent".to_owned()];
        argv.extend(self.args.iter().cloned());
        argv.extend([
            "--local".to_owned(),
            "--message-file".to_owned(),
            "-".to_owned(),
            "--json".to_owned(),
            "--session-id".to_owned(),
            session,
            "--thinking".to_owned(),
            self.thinking.clone(),
        ]);
        if let Some(agent_id) = &self.agent_id {
            argv.push("--agent".to_owned());
            argv.push(agent_id.clone());
        }
        Ok((argv, Some(prompt.to_owned())))
    }

    fn parse_output(&self, stdout: &str) -> Result<ParsedOutput, AgentError> {
        let parsed = extract_json(stdout.trim())?;
        if !parsed.is_object() {
            return Err(AgentError::internal(format!(
                "OpenClaw returned unexpected JSON: {}",
                preview(stdout)
            )));
        }
        if let Some(failure) = extract_failure_message(&parsed, false) {
            return Err(AgentError::internal(format!(
                "OpenClaw reported a failure: {failure}"
            )));
        }
        let payloads = match parsed.get("payloads") {
            None => Vec::new(),
            Some(Value::Array(items)) if items.iter().all(Value::is_object) => items.clone(),
            Some(_) => {
                return Err(AgentError::internal(format!(
                    "OpenClaw returned unexpected JSON: {}",
                    preview(stdout)
                )));
            }
        };
        if self.media_output {
            return parse_media_output(&parsed, &payloads, stdout);
        }
        let text = response_text(&parsed);
        if text.trim().is_empty()
            && let Some(hint) = status_hint(&parsed)
        {
            return Ok(ParsedOutput {
                text: hint,
                session_id: None,
                parts: Vec::new(),
            });
        }
        Ok(ParsedOutput {
            text,
            session_id: None,
            parts: Vec::new(),
        })
    }

    fn extract_error(&self, stdout: &str) -> Option<String> {
        let parsed = extract_json(stdout.trim()).ok()?;
        if !parsed.is_object() {
            return None;
        }
        extract_failure_message(&parsed, true)
    }
}

fn preview(text: &str) -> String {
    text.chars().take(200).collect()
}

fn response_text(output: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(payloads) = output.get("payloads").and_then(Value::as_array) {
        for payload in payloads {
            if let Some(text) = payload
                .get("text")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
            {
                parts.push(text.to_owned());
            }
        }
    }
    parts.join("\n\n")
}

fn parse_media_output(
    parsed: &Value,
    payloads: &[Value],
    stdout: &str,
) -> Result<ParsedOutput, AgentError> {
    let mut parts: Vec<Part> = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    let mut pending: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut skipped: BTreeMap<&'static str, usize> = BTreeMap::new();
    for payload in payloads {
        let text = payload.get("text");
        let Some(refs) = media_refs(payload) else {
            return Err(AgentError::internal(format!(
                "OpenClaw returned unexpected JSON: {}",
                preview(stdout)
            )));
        };
        if let Some(text) = text {
            let Some(s) = text.as_str() else {
                return Err(AgentError::internal(format!(
                    "OpenClaw returned unexpected JSON: {}",
                    preview(stdout)
                )));
            };
            if !s.trim().is_empty() {
                texts.push(s.to_owned());
                pending.push(s.to_owned());
            }
        }
        for reference in refs {
            if seen.contains(&reference) {
                continue;
            }
            seen.push(reference.clone());
            if let Some(reason) = media_skip_reason(&reference) {
                *skipped.entry(reason).or_default() += 1;
                continue;
            }
            if !pending.is_empty() {
                parts.push(Part::text(pending.join("\n\n")));
                pending.clear();
            }
            parts.push(Part::url(reference.clone()).with_media_type(detect_mime_type(&reference)));
        }
    }
    if parts.is_empty() {
        if !seen.is_empty() && texts.is_empty() {
            if let Some(message) = parsed
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Err(AgentError::internal(format!(
                    "OpenClaw reported a failure: {message}"
                )));
            }
            return Err(AgentError::user_facing(MEDIA_UNAVAILABLE));
        }
        return Ok(ParsedOutput {
            text: response_text(parsed),
            session_id: None,
            parts: Vec::new(),
        });
    }
    if !pending.is_empty() {
        parts.push(Part::text(pending.join("\n\n")));
    }
    Ok(ParsedOutput {
        text: texts.join("\n\n"),
        session_id: None,
        parts,
    })
}

/// Build an OpenClaw AgentResult with parts when media output is enabled.
pub struct OpenClawParts {
    pub text: String,
    pub parts: Vec<Part>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hooks(media: bool) -> OpenClawHooks {
        OpenClawHooks {
            executable: "openclaw".into(),
            args: vec![],
            session_id: "base".into(),
            agent_id: None,
            thinking: "low".into(),
            media_output: media,
        }
    }

    #[test]
    fn session_ids_match_python_contract() {
        assert_eq!(context_session_id("base", None), "base");
        assert_eq!(
            context_session_id("base", Some("Ctx-1")),
            "base-ctx-1-h-94bd5aaa3f78febcc5d6354b"
        );
        assert_eq!(context_session_id("base", Some("ctx1")), "base-ctx1");
        let long = "a".repeat(100);
        let id = context_session_id("base", Some(&long));
        assert!(id.len() <= SESSION_ID_MAX_LEN);
        assert!(id.contains("-h-"));
    }

    #[test]
    fn parses_payloads_and_failures() {
        let parsed = hooks(false)
            .parse_output(r#"{"payloads":[{"text":"one"},{"text":"two"}]}"#)
            .unwrap();
        assert_eq!(parsed.text, "one\n\ntwo");
        let err = hooks(false)
            .parse_output(r#"{"error":{"message":"bad"}}"#)
            .unwrap_err();
        assert_eq!(err.message(), "OpenClaw reported a failure: bad");
        let err = hooks(false).parse_output("prefix only").unwrap_err();
        assert!(err.message().contains("does not contain JSON object"));
        let ok = hooks(false)
            .parse_output("warning line\n{\"payloads\":[{\"text\":\"hi\"}]}")
            .unwrap();
        assert_eq!(ok.text, "hi");
    }

    #[test]
    fn media_output_filters_private_and_keeps_order() {
        let output = r#"{"payloads":[{"text":"see","mediaUrls":["https://cdn.example.com/a.png","http://127.0.0.1/x.png","https://example.com/b.pdf"]}]}"#;
        let parsed = hooks(true).parse_output(output).unwrap();
        let parts: Vec<String> = parsed
            .parts
            .iter()
            .map(|p| format!("{:?}", p.content))
            .collect();
        assert!(parts.iter().any(|p| p.contains("cdn.example.com/a.png")));
        assert!(parts.iter().any(|p| p.contains("example.com/b.pdf")));
        assert!(!parts.iter().any(|p| p.contains("127.0.0.1")));
        let unavailable = r#"{"payloads":[{"mediaUrls":["https://127.0.0.1/x.png"]}]}"#;
        assert_eq!(
            hooks(true).parse_output(unavailable).unwrap_err().message(),
            MEDIA_UNAVAILABLE
        );
    }

    #[test]
    fn builds_argv_with_stdin_prompt() {
        let (argv, stdin) = hooks(false)
            .build_command("hello", &[], None, Some("ctx"))
            .unwrap();
        assert_eq!(argv[0], "openclaw");
        assert!(argv.contains(&"--message-file".to_owned()));
        assert!(argv.contains(&"--local".to_owned()));
        assert!(argv.contains(&"base-ctx".to_owned()));
        assert_eq!(stdin.as_deref(), Some("hello"));
    }
}
