use std::sync::Arc;
use std::time::{Duration, Instant};

use a2a_protocol_types::message::Part;
use base64::Engine as _;
use serde_json::{Map, Value, json};

use crate::agent::{Agent, AgentMetadata, AgentResult, BoxFuture, InvokeRequest};
use crate::config::AdapterConfig;
use crate::error::AgentError;

pub struct N8nAdapter {
    webhook_url: String,
    timeout: Duration,
    headers: Vec<(String, String)>,
    max_retries: u32,
    backoff: f64,
    retry_on_server_error: bool,
    payload_template: Option<Value>,
    message_field: String,
    parse_json_input: bool,
    default_inputs: Option<Value>,
    multimodal_mode: bool,
    file_field: String,
    image_field: String,
    encode_files_base64: bool,
    client: reqwest::Client,
}

pub fn build(adapter: &AdapterConfig, timeout_seconds: f64) -> Result<Arc<dyn Agent>, String> {
    let AdapterConfig::N8n {
        webhook_url,
        timeout,
        headers,
        max_retries,
        backoff,
        retry_on_server_error,
        payload_template,
        message_field,
        parse_json_input,
        default_inputs,
        multimodal_mode,
        file_field,
        image_field,
        encode_files_base64,
        fetch_file_urls: _,
        max_file_bytes: _,
    } = adapter
    else {
        return Err("n8n adapter configuration expected".to_owned());
    };
    if webhook_url.trim().is_empty() {
        return Err("n8n webhook_url must not be empty".to_owned());
    }
    let timeout_seconds = timeout.unwrap_or(timeout_seconds);
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("cannot build HTTP client: {e}"))?;
    Ok(Arc::new(N8nAdapter {
        webhook_url: webhook_url.clone(),
        timeout: Duration::from_secs_f64(timeout_seconds.max(0.001)),
        headers: headers
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        max_retries: *max_retries,
        backoff: *backoff,
        retry_on_server_error: *retry_on_server_error,
        payload_template: payload_template.clone(),
        message_field: message_field.clone(),
        parse_json_input: *parse_json_input,
        default_inputs: default_inputs.clone(),
        multimodal_mode: *multimodal_mode,
        file_field: file_field.clone(),
        image_field: image_field.clone(),
        encode_files_base64: *encode_files_base64,
        client,
    }))
}

fn merge(base: &mut Map<String, Value>, overlay: &Map<String, Value>) {
    for (k, v) in overlay {
        base.insert(k.clone(), v.clone());
    }
}

impl N8nAdapter {
    fn build_payload(
        &self,
        text: &str,
        context_id: Option<&str>,
        images: &[crate::image_input::InlineImage],
    ) -> Result<Value, AgentError> {
        let mut payload = Map::new();
        if let Some(Value::Object(map)) = &self.default_inputs {
            merge(&mut payload, map);
        }
        let parsed = if self.parse_json_input && text.trim_start().starts_with('{') {
            serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|v| v.as_object().cloned())
        } else {
            None
        };
        match parsed {
            Some(map) => {
                merge(&mut payload, &map);
                if let Some(Value::Object(t)) = &self.payload_template {
                    merge(&mut payload, t);
                }
                self.set_context(&mut payload, context_id);
            }
            None => {
                if let Some(Value::Object(t)) = &self.payload_template {
                    merge(&mut payload, t);
                }
                payload.insert(self.message_field.clone(), Value::String(text.to_owned()));
                self.set_context(&mut payload, context_id);
            }
        }
        if self.multimodal_mode && !images.is_empty() {
            if !self.encode_files_base64 {
                return Err(AgentError::internal(
                    "encode_files_base64=False cannot send file bytes in a JSON payload: set it to True, or send only URL parts without fetch_file_urls",
                ));
            }
            let mut image_entries = Vec::new();
            for img in images {
                image_entries.push(json!({
                    "name": format!("image.{}", img.suffix()),
                    "mime_type": img.media_type,
                    "data": base64::engine::general_purpose::STANDARD.encode(&img.data),
                }));
            }
            if !image_entries.is_empty() {
                payload.insert(self.image_field.clone(), Value::Array(image_entries));
            }
        }
        Ok(Value::Object(payload))
    }

    fn set_context(&self, payload: &mut Map<String, Value>, context_id: Option<&str>) {
        let has_template = self.payload_template.as_ref().is_some_and(Value::is_object);
        let metadata = payload.get("metadata").cloned();
        if !has_template {
            let mut meta = match metadata {
                Some(Value::Object(map)) => map,
                _ => Map::new(),
            };
            meta.insert(
                "context_id".to_owned(),
                context_id
                    .map(|c| Value::String(c.to_owned()))
                    .unwrap_or(Value::Null),
            );
            payload.insert("metadata".to_owned(), Value::Object(meta));
            return;
        }
        let template = self.payload_template.as_ref().and_then(Value::as_object);
        let template_has_context = template.is_some_and(|t| t.contains_key("context_id"));
        if !template_has_context {
            payload.insert(
                "context_id".to_owned(),
                context_id
                    .map(|c| Value::String(c.to_owned()))
                    .unwrap_or(Value::Null),
            );
        }
        let template_has_metadata = template.is_some_and(|t| t.contains_key("metadata"));
        if !template_has_metadata
            && let Some(Value::Object(mut meta)) = metadata
            && meta.contains_key("context_id")
        {
            meta.insert(
                "context_id".to_owned(),
                context_id
                    .map(|c| Value::String(c.to_owned()))
                    .unwrap_or(Value::Null),
            );
            payload.insert("metadata".to_owned(), Value::Object(meta));
        }
    }

    async fn post_with_retry(&self, payload: &Value) -> Result<Value, AgentError> {
        let req_id = uuid::Uuid::new_v4().to_string();
        let mut headers = vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            ("X-Request-Id".to_owned(), req_id.clone()),
        ];
        headers.extend(self.headers.iter().cloned());

        let mut attempt = 0u32;
        loop {
            let start = Instant::now();
            let mut request = self
                .client
                .post(&self.webhook_url)
                .timeout(self.timeout)
                .json(payload);
            for (k, v) in &headers {
                request = request.header(k, v);
            }
            match request.send().await {
                Ok(response) => {
                    let status = response.status();
                    let dur_ms = start.elapsed().as_millis();
                    if status.is_client_error() {
                        let text = response.text().await.unwrap_or_default();
                        let preview: String = text.chars().take(512).collect();
                        return Err(AgentError::internal(format!(
                            "n8n webhook returned {} (req_id={req_id}, {dur_ms}ms): {preview}",
                            status.as_u16()
                        )));
                    }
                    if status.is_server_error() {
                        if self.retry_on_server_error && attempt < self.max_retries {
                            self.sleep_backoff(attempt).await;
                            attempt += 1;
                            continue;
                        }
                        return Err(AgentError::internal(format!(
                            "n8n upstream {} (req_id={req_id}, attempts={}): HTTP {}",
                            status.as_u16(),
                            attempt + 1,
                            status.as_u16()
                        )));
                    }
                    let content_type = response
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_owned();
                    let body = response.bytes().await.map_err(|e| {
                        AgentError::internal(format!("n8n upstream timeout or connection error (req_id={req_id}, attempts={}): {e}", attempt + 1))
                    })?;
                    return decode_body(&body, &content_type, &req_id);
                }
                Err(err) => {
                    let is_connect = err.is_connect() || is_connection_refused(&err);
                    if is_connect || err.is_timeout() {
                        if is_connect && attempt < self.max_retries {
                            self.sleep_backoff(attempt).await;
                            attempt += 1;
                            continue;
                        }
                        if err.is_timeout()
                            && self.retry_on_server_error
                            && attempt < self.max_retries
                        {
                            self.sleep_backoff(attempt).await;
                            attempt += 1;
                            continue;
                        }
                        if is_connect {
                            return Err(AgentError::internal(format!(
                                "n8n upstream unavailable/timeout after retries (req_id={req_id}): {err}"
                            )));
                        }
                        return Err(AgentError::internal(format!(
                            "n8n upstream timeout or connection error (req_id={req_id}, attempts={}): {err}{}",
                            attempt + 1,
                            diagnostics(&err)
                        )));
                    }
                    if self.retry_on_server_error && attempt < self.max_retries {
                        self.sleep_backoff(attempt).await;
                        attempt += 1;
                        continue;
                    }
                    return Err(AgentError::internal(format!(
                        "n8n upstream timeout or connection error (req_id={req_id}, attempts={}): {err}{}",
                        attempt + 1,
                        diagnostics(&err)
                    )));
                }
            }
        }
    }

    async fn sleep_backoff(&self, attempt: u32) {
        let delay = self.backoff * 2f64.powi(attempt as i32);
        if delay > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(delay)).await;
        }
    }

    fn extract_response(&self, output: &Value) -> Result<AgentResult, AgentError> {
        raise_if_workflow_error(output)?;
        if self.multimodal_mode {
            let mut parts = Vec::new();
            let text = self.extract_response_text(output);
            if !text.is_empty() {
                parts.push(Part::text(text));
            }
            let items: Vec<&Value> = match output {
                Value::Array(items) => items.iter().collect(),
                other => vec![other],
            };
            for item in items {
                if let Value::Object(map) = item {
                    parts.extend(file_ref_parts(map.get(&self.file_field), None));
                    parts.extend(file_ref_parts(
                        map.get(&self.image_field),
                        Some("image/png"),
                    ));
                }
            }
            if parts.is_empty() {
                parts.push(Part::text("[Empty response]"));
            }
            return Ok(AgentResult::Parts(parts));
        }
        Ok(AgentResult::Text(self.extract_response_text(output)))
    }

    fn extract_response_text(&self, output: &Value) -> String {
        let items: Vec<&Value> = match output {
            Value::Array(items) => items.iter().collect(),
            Value::Null => Vec::new(),
            other => vec![other],
        };
        let texts: Vec<String> = items
            .iter()
            .map(|item| self.extract_text_from_item(item))
            .filter(|t| !t.is_empty())
            .collect();
        texts.join("\n")
    }

    fn extract_text_from_item(&self, item: &Value) -> String {
        let Some(map) = item.as_object() else {
            return value_text(item);
        };
        for key in ["output", "result", "message", "text", "response", "content"] {
            if let Some(value) = map.get(key)
                && !value.is_null()
            {
                return value_text(value);
            }
        }
        let filtered: Map<String, Value> = map
            .iter()
            .filter(|(k, _)| *k != &self.file_field && *k != &self.image_field)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if filtered.values().all(Value::is_null) {
            return String::new();
        }
        serde_json::to_string_pretty(&Value::Object(filtered)).unwrap_or_default()
    }
}

fn value_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn workflow_error_text(item: &Value) -> Option<String> {
    let map = item.as_object()?;
    let error = map.get("error")?;
    if error.is_null() || error == &Value::Bool(false) || error == &Value::from(0) {
        return None;
    }
    if map.iter().any(|(k, v)| {
        k != "error"
            && k != "stack"
            && !matches!(v, Value::Null)
            && v != ""
            && !(v.is_array() && v.as_array().is_some_and(Vec::is_empty))
            && !(v.is_object() && v.as_object().is_some_and(Map::is_empty))
    }) {
        return None;
    }
    if let Some(message) = error
        .get("message")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
    {
        return Some(message.to_owned());
    }
    Some(value_text(error))
}

fn raise_if_workflow_error(output: &Value) -> Result<(), AgentError> {
    let items: Vec<&Value> = match output {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let errors: Vec<Option<String>> = items.iter().map(|i| workflow_error_text(i)).collect();
    if !errors.is_empty() && errors.iter().all(Option::is_some) {
        let mut unique = Vec::new();
        for e in errors.into_iter().flatten() {
            if !unique.contains(&e) {
                unique.push(e);
            }
        }
        return Err(AgentError::internal(format!(
            "n8n workflow reported an error: {}",
            unique.join("; ")
        )));
    }
    Ok(())
}

// TEMPORARY DIAGNOSTIC: removed once the Windows source chain is known.
fn diagnostics(err: &reqwest::Error) -> String {
    let mut out = format!(" [debug={err:?}]");
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(current) = source {
        out.push_str(&format!(" [source={current}]"));
        source = current.source();
    }
    out
}

fn is_connection_refused(err: &reqwest::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(current) = source {
        if let Some(io_err) = current.downcast_ref::<std::io::Error>() {
            if io_err.kind() == std::io::ErrorKind::ConnectionRefused {
                return true;
            }
            if let Some(code) = io_err.raw_os_error() {
                // WSAECONNREFUSED on Windows, ECONNREFUSED on Unix.
                if matches!(code, 10061 | 111) {
                    return true;
                }
            }
        }
        source = current.source();
    }
    false
}

fn decode_body(body: &[u8], content_type: &str, req_id: &str) -> Result<Value, AgentError> {
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(Value::Null);
    }
    let media_type = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if media_type.ends_with("/json") || media_type.ends_with("+json") {
        return serde_json::from_slice(body).map_err(|e| {
            AgentError::internal(format!("n8n returned invalid JSON (req_id={req_id}): {e}"))
        });
    }
    let text = std::str::from_utf8(body).map_err(|e| {
        AgentError::internal(format!(
            "n8n returned an undecodable {} body (req_id={req_id}): {e}",
            if content_type.is_empty() {
                "untyped"
            } else {
                content_type
            }
        ))
    })?;
    let candidate = text.trim_start_matches('\u{feff}').trim_start();
    if (candidate.starts_with('{') || candidate.starts_with('['))
        && let Ok(value) = serde_json::from_str(candidate)
    {
        return Ok(value);
    }
    Ok(Value::String(text.to_owned()))
}

fn file_ref_parts(refs: Option<&Value>, default_media_type: Option<&str>) -> Vec<Part> {
    let Some(Value::Array(refs)) = refs else {
        return Vec::new();
    };
    let mut parts = Vec::new();
    for reference in refs {
        let Some(map) = reference.as_object() else {
            continue;
        };
        let filename = string_field(map, &["name"]);
        let media_type = string_field(map, &["mime_type", "mimeType"])
            .or_else(|| default_media_type.map(str::to_owned));
        let location = string_field(map, &["url", "uri"]);
        let mut part = if let Some(location) = location {
            Part::url(location)
        } else if let Some(data) = map
            .get("data")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            match base64::engine::general_purpose::STANDARD.decode(data) {
                Ok(raw) => Part::raw(base64::engine::general_purpose::STANDARD.encode(raw)),
                Err(_) => continue,
            }
        } else {
            continue;
        };
        if let Some(name) = filename {
            part = part.with_filename(name);
        }
        if let Some(mime) = media_type {
            part = part.with_media_type(mime);
        }
        parts.push(part);
    }
    parts
}

fn string_field(map: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = map
            .get(*key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Some(value.to_owned());
        }
    }
    None
}

impl Agent for N8nAdapter {
    fn metadata(&self) -> AgentMetadata {
        let mut input_modes = vec!["text".to_owned()];
        let mut output_modes = vec!["text".to_owned()];
        if self.multimodal_mode {
            for m in [
                "image/jpeg",
                "image/png",
                "image/gif",
                "image/webp",
                "application/pdf",
                "application/json",
                "application/octet-stream",
            ] {
                input_modes.push(m.to_owned());
            }
            for m in [
                "image/jpeg",
                "image/png",
                "application/pdf",
                "application/json",
            ] {
                output_modes.push(m.to_owned());
            }
        }
        AgentMetadata {
            name: "n8n".to_owned(),
            description: "n8n workflow agent".to_owned(),
            skills: Vec::new(),
            input_modes,
            output_modes,
            streaming: false,
        }
    }

    fn invoke<'a>(&'a self, req: InvokeRequest) -> BoxFuture<'a, Result<AgentResult, AgentError>> {
        Box::pin(async move {
            let payload = self.build_payload(&req.text, req.context_id.as_deref(), &req.images)?;
            let response = self.post_with_retry(&payload).await?;
            self.extract_response(&response)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::Agent;
    use std::sync::Arc;

    fn adapter(template: Option<Value>) -> N8nAdapter {
        N8nAdapter {
            webhook_url: "http://127.0.0.1:1/webhook".into(),
            timeout: Duration::from_secs(1),
            headers: Vec::new(),
            max_retries: 0,
            backoff: 0.0,
            retry_on_server_error: false,
            payload_template: template,
            message_field: "message".into(),
            parse_json_input: true,
            default_inputs: None,
            multimodal_mode: false,
            file_field: "files".into(),
            image_field: "images".into(),
            encode_files_base64: true,
            client: reqwest::Client::new(),
        }
    }

    #[test]
    fn payload_precedence_and_context() {
        let a = adapter(None);
        let payload = a
            .build_payload(
                "{\"query\":\"hi\",\"metadata\":{\"x\":1}}",
                Some("ctx"),
                &[],
            )
            .unwrap();
        assert_eq!(payload["query"], "hi");
        assert_eq!(payload["metadata"]["context_id"], "ctx");
        assert_eq!(payload["metadata"]["x"], 1);

        let a = adapter(Some(json!({"route": "operator"})));
        let payload = a
            .build_payload(
                "{\"query\":\"hi\",\"route\":\"client\",\"context_id\":\"forged\"}",
                Some("ctx"),
                &[],
            )
            .unwrap();
        assert_eq!(payload["route"], "operator");
        assert_eq!(payload["context_id"], "ctx");

        let a = adapter(None);
        let payload = a.build_payload("plain", None, &[]).unwrap();
        assert_eq!(payload["message"], "plain");
    }

    #[test]
    fn extracts_text_and_workflow_errors() {
        let a = adapter(None);
        let out = a
            .extract_response(&json!([{"output": "first"}, {"result": "second"}]))
            .unwrap();
        match out {
            AgentResult::Text(t) => assert_eq!(t, "first\nsecond"),
            _ => panic!("expected text"),
        }
        let err = a
            .extract_response(&json!([{"error": {"message": "private workflow error"}}]))
            .unwrap_err();
        assert_eq!(
            err.message(),
            "n8n workflow reported an error: private workflow error"
        );
        let ok = a
            .extract_response(&json!({"error": "x", "success": false}))
            .unwrap();
        match ok {
            AgentResult::Text(t) => assert!(t.contains("success")),
            _ => panic!("expected text"),
        }
    }

    #[test]
    fn decodes_bodies() {
        let v = decode_body(b"{\"a\":1}", "application/json", "r").unwrap();
        assert_eq!(v["a"], 1);
        assert!(
            decode_body(b"not json", "application/json", "r")
                .unwrap_err()
                .message()
                .contains("invalid JSON")
        );
        assert_eq!(decode_body(b"", "text/plain", "r").unwrap(), Value::Null);
        assert_eq!(decode_body(b"  ", "text/plain", "r").unwrap(), Value::Null);
        assert_eq!(
            decode_body(b"plain text", "text/plain", "r").unwrap(),
            json!("plain text")
        );
    }

    #[tokio::test]
    async fn posts_with_retry_and_handles_error_statuses() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let hits = Arc::clone(&hits_clone);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 65536];
                    let mut total = 0;
                    loop {
                        let n = socket.read(&mut buf[total..]).await.unwrap_or(0);
                        total += n;
                        if n == 0 {
                            break;
                        }
                        if let Some(pos) = buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                            let len = head
                                .lines()
                                .find_map(|l| {
                                    l.strip_prefix("content-length:")
                                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                                })
                                .unwrap_or(0);
                            if total >= pos + 4 + len {
                                break;
                            }
                        }
                    }
                    let body_text = String::from_utf8_lossy(&buf);
                    let count = hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    let (status, body) = if body_text.contains("bad") {
                        ("400 Bad Request", "bad input")
                    } else if body_text.contains("flaky") && count == 1 {
                        ("500 Internal Server Error", "oops")
                    } else if body_text.contains("unavailable") {
                        ("503 Service Unavailable", "down")
                    } else {
                        ("200 OK", "{\"output\":\"ok\"}")
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        let dir = std::env::current_dir().unwrap();
        let mut a = adapter(None);
        a.webhook_url = format!("http://127.0.0.1:{port}/webhook");
        a.max_retries = 2;
        a.retry_on_server_error = true;
        a.backoff = 0.0;
        let result = a
            .invoke(InvokeRequest {
                task_id: "t".into(),
                context_id: None,
                text: "flaky".into(),
                images: vec![],
            })
            .await
            .unwrap();
        match result {
            AgentResult::Text(t) => assert_eq!(t, "ok"),
            _ => panic!("expected text"),
        }
        let err = a
            .invoke(InvokeRequest {
                task_id: "t".into(),
                context_id: None,
                text: "bad".into(),
                images: vec![],
            })
            .await
            .unwrap_err();
        assert!(
            err.message().contains("n8n webhook returned 400"),
            "{}",
            err.message()
        );
        let err = a
            .invoke(InvokeRequest {
                task_id: "t".into(),
                context_id: None,
                text: "unavailable".into(),
                images: vec![],
            })
            .await
            .unwrap_err();
        assert!(
            err.message().contains("n8n upstream 503"),
            "{}",
            err.message()
        );

        // Connection refused is retried and reported as unavailable.
        let mut dead = adapter(None);
        dead.webhook_url = "http://127.0.0.1:1/webhook".into();
        dead.max_retries = 1;
        dead.backoff = 0.0;
        let err = dead
            .invoke(InvokeRequest {
                task_id: "t".into(),
                context_id: None,
                text: "x".into(),
                images: vec![],
            })
            .await
            .unwrap_err();
        assert!(
            err.message().contains("n8n upstream unavailable/timeout"),
            "{}",
            err.message()
        );
        let _ = dir;
    }

    #[test]
    fn multimodal_extracts_file_parts() {
        let mut a = adapter(None);
        a.multimodal_mode = true;
        let out = a
            .extract_response(&json!([{
                "text": "done",
                "images": [{"name": "x.png", "mime_type": "image/png", "data": "AAAA"}, {"url": "https://x/y"}]
            }]))
            .unwrap();
        match out {
            AgentResult::Parts(parts) => {
                assert_eq!(parts.len(), 3);
                assert!(parts[0].text_content().is_some());
            }
            _ => panic!("expected parts"),
        }
    }
}
