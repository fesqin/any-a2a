use std::io::IsTerminal;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verbosity {
    Quiet,
    Normal,
    Verbose,
    Debug,
}

impl Verbosity {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.to_ascii_lowercase().as_str() {
            "quiet" => Ok(Self::Quiet),
            "normal" => Ok(Self::Normal),
            "verbose" => Ok(Self::Verbose),
            "debug" => Ok(Self::Debug),
            other => Err(format!(
                "invalid verbosity {other:?}; expected quiet, normal, verbose or debug"
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BackendInfo {
    pub command: String,
    pub cwd: String,
    pub timeout: f64,
}

#[derive(Debug, Clone)]
pub struct CardSummary {
    pub name: String,
    pub description: String,
    pub skills: Vec<String>,
}

/// Terminal activity display writing compact rows to stderr.
#[derive(Debug)]
pub struct ActivityDisplay {
    verbosity: Verbosity,
    color: bool,
    backend: BackendInfo,
    started: Mutex<Option<std::time::Instant>>,
}

impl ActivityDisplay {
    pub fn new(verbosity: Verbosity, backend: BackendInfo) -> Self {
        let color = std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            && std::env::var("TERM").map(|t| t != "dumb").unwrap_or(true)
            && std::io::stderr().is_terminal();
        Self {
            verbosity,
            color,
            backend,
            started: Mutex::new(None),
        }
    }

    pub fn verbosity(&self) -> Verbosity {
        self.verbosity
    }

    fn write(&self, line: &str) {
        let mut err = std::io::stderr().lock();
        use std::io::Write;
        let _ = writeln!(err, "{line}");
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }

    pub fn ready(&self, card: CardSummary) {
        if self.verbosity == Verbosity::Quiet {
            return;
        }
        self.write(&self.paint("1", &sanitize(&card.name)).to_string());
        if !card.description.is_empty() {
            self.write(&sanitize(&card.description));
        }
        for skill in &card.skills {
            self.write(&format!("  skill: {}", sanitize(skill)));
        }
        self.write(&format!(
            "backend: {}  cwd: {}  timeout: {}",
            sanitize(&self.backend.command),
            sanitize(&self.backend.cwd),
            format_timeout(self.backend.timeout)
        ));
        self.write("waiting for requests…");
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        glyph: &str,
        role: &str,
        operation: &str,
        context_id: Option<&str>,
        task_id: Option<&str>,
        state: &str,
        detail: &str,
    ) {
        if self.verbosity == Verbosity::Quiet && role != "error" {
            return;
        }
        let elapsed = self
            .started
            .lock()
            .ok()
            .and_then(|g| *g)
            .map(|t| format_elapsed(t.elapsed()))
            .unwrap_or_default();
        let mut line = format!(
            "{glyph} {operation:<16} {:<6} {:<6} {state:<14} {elapsed:>7}",
            short_id(context_id),
            short_id(task_id)
        );
        if !detail.is_empty() {
            line.push(' ');
            line.push_str(&sanitize_detail(detail));
        }
        self.write(&line);
    }

    pub fn task_submitted(&self, task_id: &str, context_id: &str, prompt: &str) {
        if let Ok(mut g) = self.started.lock() {
            *g = Some(std::time::Instant::now());
        }
        let preview = preview(prompt);
        self.row(
            "←",
            "in",
            "message/send",
            Some(context_id),
            Some(task_id),
            "submitted",
            &preview,
        );
    }

    pub fn task_working(&self, task_id: &str, context_id: &str) {
        self.row(
            "·",
            "status",
            "message/send",
            Some(context_id),
            Some(task_id),
            "working",
            "",
        );
    }

    pub fn task_completed(
        &self,
        task_id: &str,
        context_id: &str,
        text: &str,
        chunks: Option<usize>,
    ) {
        let detail = match chunks {
            Some(n) => format!("{n} chunk{}", if n == 1 { "" } else { "s" }),
            None => String::new(),
        };
        let preview = preview(text);
        let detail = if detail.is_empty() {
            preview
        } else {
            format!("{detail} · {preview}")
        };
        self.row(
            "→",
            "out",
            "message/send",
            Some(context_id),
            Some(task_id),
            "completed",
            &detail,
        );
        if let Ok(mut g) = self.started.lock() {
            *g = None;
        }
    }

    pub fn task_input_required(&self, task_id: &str, context_id: &str, text: &str) {
        self.row(
            "→",
            "out",
            "message/send",
            Some(context_id),
            Some(task_id),
            "input-required",
            &preview(text),
        );
        if let Ok(mut g) = self.started.lock() {
            *g = None;
        }
    }

    pub fn task_failed(&self, task_id: &str, context_id: &str, error: &str) {
        self.row(
            "✗",
            "error",
            "message/send",
            Some(context_id),
            Some(task_id),
            "failed",
            &format!("{task_id}: {error}"),
        );
        if let Ok(mut g) = self.started.lock() {
            *g = None;
        }
    }

    pub fn task_canceled(&self, task_id: &str, context_id: &str) {
        self.row(
            "·",
            "status",
            "message/send",
            Some(context_id),
            Some(task_id),
            "canceled",
            "",
        );
        if let Ok(mut g) = self.started.lock() {
            *g = None;
        }
    }

    pub fn request_rejected(&self, method: &str, path: &str) {
        self.row(
            "✗",
            "error",
            "unauthorized",
            None,
            None,
            "",
            &format!("401 {method} {path}"),
        );
    }

    pub fn stopped(&self) {
        if self.verbosity != Verbosity::Quiet {
            self.write("stopped");
        }
    }

    pub fn debug_log(&self, label: &str, value: &Value) {
        if self.verbosity != Verbosity::Debug {
            return;
        }
        self.write(&format!("debug {label}: {}", redact_json(value)));
    }
}

/// Redact attachment payloads from JSON before display.
pub fn redact_json(value: &Value) -> String {
    let mut cloned = value.clone();
    redact_value(&mut cloned);
    serde_json::to_string_pretty(&cloned).unwrap_or_else(|_| "[invalid JSON omitted]".to_owned())
}

pub fn contains_attachment(value: &Value) -> bool {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "raw"
                        | "file"
                        | "filename"
                        | "bytes"
                        | "fileWithBytes"
                        | "file_with_bytes"
                        | "fileWithUri"
                        | "file_with_uri"
                ) {
                    return true;
                }
                if k == "url" && map.contains_key("mediaType") || (k == "url" && value_is_part(map))
                {
                    return true;
                }
                if k == "parts"
                    && let Value::Array(items) = v
                    && items.iter().any(contains_attachment_part)
                {
                    return true;
                }
                if contains_attachment(v) {
                    return true;
                }
            }
            false
        }
        Value::Array(items) => items.iter().any(contains_attachment),
        _ => false,
    }
}

fn value_is_part(map: &serde_json::Map<String, Value>) -> bool {
    map.keys().all(|k| {
        matches!(
            k.as_str(),
            "url" | "mediaType" | "filename" | "metadata" | "text"
        )
    })
}

fn contains_attachment_part(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.keys().any(|k| {
            matches!(
                k.as_str(),
                "raw"
                    | "url"
                    | "file"
                    | "fileWithBytes"
                    | "file_with_bytes"
                    | "fileWithUri"
                    | "file_with_uri"
            )
        }),
        _ => false,
    }
}

fn redact_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let has_media_type = map.contains_key("mediaType");
            for (k, v) in map.iter_mut() {
                if matches!(
                    k.as_str(),
                    "raw" | "data" | "bytes" | "fileWithBytes" | "file_with_bytes"
                ) && v.is_string()
                {
                    *v = Value::String("[attachment payload omitted]".to_owned());
                } else if k == "url" && v.is_string() && has_media_type {
                    *v = Value::String("[attachment url omitted]".to_owned());
                } else {
                    redact_value(v);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_value),
        _ => {}
    }
}

fn sanitize(text: &str) -> String {
    sanitize_detail(text)
}

fn sanitize_detail(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\t' => out.push(' '),
            c if c.is_control() || is_bidi(c) => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn is_bidi(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{2028}' | '\u{2029}')
}

fn short_id(id: Option<&str>) -> String {
    match id {
        None => "—".to_owned(),
        Some("") => "—".to_owned(),
        Some(v) => v.replace('-', "").chars().take(4).collect(),
    }
}

fn preview(text: &str) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > 60 {
        let cut: String = collapsed.chars().take(59).collect();
        format!("· \"{cut}…\"")
    } else {
        format!("· \"{collapsed}\"")
    }
}

fn format_elapsed(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs_f64();
    if seconds < 1.0 {
        format!("{}ms", (seconds * 1000.0).round() as u64)
    } else if seconds < 60.0 {
        format!("{seconds:.1}s")
    } else {
        let minutes = (seconds / 60.0).floor() as u64;
        let rest = seconds - (minutes as f64 * 60.0);
        format!("{minutes}m{rest:02.0}s")
    }
}

fn format_timeout(seconds: f64) -> String {
    if seconds.fract() == 0.0 {
        format!("{}s", seconds as u64)
    } else {
        format!("{seconds}s")
    }
}

/// Global activity display handle used by the server and adapters.
static DISPLAY: Mutex<Option<std::sync::Arc<ActivityDisplay>>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn install(display: std::sync::Arc<ActivityDisplay>) {
    if let Ok(mut g) = DISPLAY.lock() {
        *g = Some(display);
    }
    ACTIVE.store(true, Ordering::SeqCst);
}

pub fn current() -> Option<std::sync::Arc<ActivityDisplay>> {
    if !ACTIVE.load(Ordering::SeqCst) {
        return None;
    }
    DISPLAY.lock().ok().and_then(|g| g.clone())
}

pub fn clear() {
    if let Ok(mut g) = DISPLAY.lock() {
        *g = None;
    }
    ACTIVE.store(false, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_attachment_payloads() {
        let value = serde_json::json!({
            "message": {"parts": [{"raw": "AAAA", "mediaType": "image/png"}, {"url": "https://x", "mediaType": "image/png"}, {"text": "hi"}]}
        });
        let text = redact_json(&value);
        assert!(text.contains("[attachment payload omitted]"));
        assert!(text.contains("[attachment url omitted]"));
        assert!(text.contains("\"hi\""));
        assert!(contains_attachment(&value));
        assert!(!contains_attachment(
            &serde_json::json!({"message": {"parts": [{"text": "hi"}]}})
        ));
    }

    #[test]
    fn sanitizes_control_characters() {
        let out = sanitize_detail("a\nb\u{202e}c");
        assert_eq!(out, "a\\nb\\u{202e}c");
    }

    #[test]
    fn renders_activity_rows_and_redacts_debug() {
        let display = ActivityDisplay::new(
            Verbosity::Debug,
            BackendInfo {
                command: "cmd".into(),
                cwd: "/tmp".into(),
                timeout: 12.5,
            },
        );
        display.ready(CardSummary {
            name: "A".into(),
            description: "D".into(),
            skills: vec!["s".into()],
        });
        display.task_submitted("task-1", "ctx-1", "hello world");
        display.task_working("task-1", "ctx-1");
        display.task_completed("task-1", "ctx-1", "done", Some(1));
        display.task_completed("task-1", "ctx-1", "done", Some(2));
        display.task_input_required("task-2", "ctx-2", "which?");
        display.task_failed("task-3", "ctx-3", "boom");
        display.task_canceled("task-4", "ctx-4");
        display.request_rejected("POST", "/");
        display.debug_log("request", &serde_json::json!({"raw": "AAAA", "text": "hi"}));
        display.stopped();
        let quiet = ActivityDisplay::new(
            Verbosity::Quiet,
            BackendInfo {
                command: "c".into(),
                cwd: "d".into(),
                timeout: 1.0,
            },
        );
        quiet.ready(CardSummary {
            name: "A".into(),
            description: String::new(),
            skills: vec![],
        });
        quiet.task_submitted("t", "c", "p");
        quiet.task_failed("t", "c", "e");
        quiet.stopped();
        let normal = ActivityDisplay::new(
            Verbosity::Normal,
            BackendInfo {
                command: "c".into(),
                cwd: "d".into(),
                timeout: 1.0,
            },
        );
        normal.debug_log("x", &serde_json::json!({}));
        assert_eq!(normal.verbosity(), Verbosity::Normal);
    }

    #[test]
    fn helpers_format_ids_and_previews() {
        assert_eq!(short_id(None), "—");
        assert_eq!(short_id(Some("")), "—");
        assert_eq!(short_id(Some("ab-cd-ef")), "abcd");
        assert_eq!(preview("a  b"), "· \"a b\"");
        let long = "x".repeat(80);
        assert!(preview(&long).ends_with("…\""));
        assert_eq!(format_timeout(600.0), "600s");
        assert_eq!(format_timeout(1.5), "1.5s");
        assert_eq!(Verbosity::parse("DEBUG").unwrap(), Verbosity::Debug);
        assert!(Verbosity::parse("loud").is_err());
        assert!(contains_attachment(
            &serde_json::json!({"parts": [{"url": "https://x"}]})
        ));
        assert!(contains_attachment(&serde_json::json!([{"raw": "x"}])));
    }

    #[test]
    fn formats_elapsed() {
        assert_eq!(format_elapsed(Duration::from_millis(250)), "250ms");
        assert_eq!(format_elapsed(Duration::from_millis(1500)), "1.5s");
        assert_eq!(format_elapsed(Duration::from_secs(125)), "2m05s");
    }
}
