use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::agent::{
    Agent, AgentMetadata, AgentResult, BoxFuture, InvokeRequest, StreamChunk, StreamStream,
};
use crate::config::AdapterConfig;
use crate::error::AgentError;

pub struct OllamaAdapter {
    model: String,
    base_url: String,
    system_prompt: Option<String>,
    temperature: Option<f64>,
    keep_alive: Option<String>,
    timeout: Duration,
    client: reqwest::Client,
}

pub fn build(adapter: &AdapterConfig, timeout_seconds: f64) -> Result<Arc<dyn Agent>, String> {
    let AdapterConfig::Ollama {
        model,
        base_url,
        system_prompt,
        temperature,
        keep_alive,
        timeout,
    } = adapter
    else {
        return Err("ollama adapter configuration expected".to_owned());
    };
    if base_url.trim().is_empty() {
        return Err("ollama base_url must not be empty".to_owned());
    }
    let timeout_seconds = timeout.unwrap_or(timeout_seconds);
    let client = reqwest::Client::builder()
        .build()
        .map_err(|e| format!("cannot build HTTP client: {e}"))?;
    Ok(Arc::new(OllamaAdapter {
        model: model.clone(),
        base_url: base_url.trim_end_matches('/').to_owned(),
        system_prompt: system_prompt.clone(),
        temperature: *temperature,
        keep_alive: keep_alive.clone(),
        timeout: Duration::from_secs_f64(timeout_seconds.max(0.001)),
        client,
    }))
}

impl OllamaAdapter {
    fn payload(&self, text: &str, stream: bool) -> Value {
        let mut messages = Vec::new();
        if let Some(system) = &self.system_prompt {
            messages.push(json!({"role": "system", "content": system}));
        }
        messages.push(json!({"role": "user", "content": text}));
        let mut payload = json!({
            "model": self.model,
            "messages": messages,
            "stream": stream,
        });
        if let Some(temperature) = self.temperature {
            payload["options"] = json!({"temperature": temperature});
        }
        if let Some(keep_alive) = &self.keep_alive {
            payload["keep_alive"] = json!(keep_alive);
        }
        payload
    }

    fn connect_error(&self, err: &impl std::fmt::Display) -> AgentError {
        AgentError::internal(format!(
            "Cannot connect to Ollama at {}. Is Ollama running? (ollama serve): {err}",
            self.base_url
        ))
    }

    async fn error_detail(response: reqwest::Response) -> String {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text)
            && let Some(error) = map.get("error").and_then(Value::as_str)
        {
            return error.to_owned();
        }
        let detail: String = text.chars().take(512).collect();
        if detail.is_empty() {
            format!("HTTP {}", status.as_u16())
        } else {
            detail
        }
    }

    async fn chat(&self, text: &str) -> Result<String, AgentError> {
        let response = self
            .client
            .post(format!("{}/api/chat", self.base_url))
            .timeout(self.timeout)
            .json(&self.payload(text, false))
            .send()
            .await
            .map_err(|e| self.connect_error(&e))?;
        if !response.status().is_success() {
            let detail = Self::error_detail(response).await;
            return Err(AgentError::internal(format!(
                "Ollama error for model '{}': {detail}",
                self.model
            )));
        }
        let data: Value = response
            .json()
            .await
            .map_err(|e| AgentError::internal(format!("Ollama returned invalid JSON: {e}")))?;
        Ok(data
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned())
    }
}

impl Agent for OllamaAdapter {
    fn metadata(&self) -> AgentMetadata {
        AgentMetadata {
            name: "Ollama".to_owned(),
            description: "Ollama chat model".to_owned(),
            skills: Vec::new(),
            input_modes: vec!["text".to_owned()],
            output_modes: vec!["text".to_owned()],
            streaming: true,
        }
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn invoke<'a>(&'a self, req: InvokeRequest) -> BoxFuture<'a, Result<AgentResult, AgentError>> {
        Box::pin(async move { Ok(AgentResult::Text(self.chat(&req.text).await?)) })
    }

    fn stream<'a>(&'a self, req: InvokeRequest) -> BoxFuture<'a, Result<StreamStream, AgentError>> {
        Box::pin(async move {
            let payload = self.payload(&req.text, true);
            let response = self
                .client
                .post(format!("{}/api/chat", self.base_url))
                .timeout(self.timeout)
                .json(&payload)
                .send()
                .await
                .map_err(|e| self.connect_error(&e))?;
            if !response.status().is_success() {
                let status = response.status();
                let text = response.text().await.unwrap_or_default();
                let detail = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
                    .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
                return Err(AgentError::internal(format!(
                    "Ollama error for model '{}': {detail}",
                    self.model
                )));
            }
            let model = self.model.clone();
            let (tx, rx) = tokio::sync::mpsc::channel(16);
            tokio::spawn(async move {
                use futures_util::StreamExt;
                let mut stream = response.bytes_stream();
                let mut buffer = Vec::new();
                let mut done = false;
                while let Some(chunk) = stream.next().await {
                    let bytes = match chunk {
                        Ok(b) => b,
                        Err(e) => {
                            let _ = tx
                                .send(Err(AgentError::internal(format!(
                                    "Ollama error for model '{model}': {e}"
                                ))))
                                .await;
                            return;
                        }
                    };
                    buffer.extend_from_slice(&bytes);
                    while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = buffer.drain(..=pos).collect();
                        let text = String::from_utf8_lossy(&line);
                        let text = text.trim();
                        if text.is_empty() {
                            continue;
                        }
                        let Ok(chunk) = serde_json::from_str::<Value>(text) else {
                            continue;
                        };
                        if let Some(error) = chunk
                            .get("error")
                            .filter(|e| !e.is_null() && **e != Value::Bool(false))
                        {
                            let detail = error
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| error.to_string());
                            let _ = tx
                                .send(Err(AgentError::internal(format!(
                                    "Ollama error for model '{model}': {detail}"
                                ))))
                                .await;
                            return;
                        }
                        let content = chunk
                            .get("message")
                            .and_then(|m| m.get("content"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if !content.is_empty()
                            && tx
                                .send(Ok(StreamChunk::Text(content.to_owned())))
                                .await
                                .is_err()
                        {
                            return;
                        }
                        if chunk.get("done").and_then(Value::as_bool) == Some(true) {
                            done = true;
                            break;
                        }
                    }
                    if done {
                        return;
                    }
                }
                if !done {
                    let _ = tx
                        .send(Err(AgentError::internal(
                            "Ollama stream ended before it was done",
                        )))
                        .await;
                }
            });
            Ok(Box::pin(ChannelStream { rx }) as StreamStream)
        })
    }
}

struct ChannelStream {
    rx: tokio::sync::mpsc::Receiver<Result<StreamChunk, AgentError>>,
}

impl futures_util::Stream for ChannelStream {
    type Item = Result<StreamChunk, AgentError>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter() -> OllamaAdapter {
        OllamaAdapter {
            model: "test-model".into(),
            base_url: "http://127.0.0.1:1".into(),
            system_prompt: Some("be brief".into()),
            temperature: Some(0.25),
            keep_alive: None,
            timeout: Duration::from_secs(1),
            client: reqwest::Client::new(),
        }
    }

    #[test]
    fn builds_chat_payload() {
        let payload = adapter().payload("hello", true);
        assert_eq!(
            payload,
            json!({
                "model": "test-model",
                "messages": [{"role": "system", "content": "be brief"}, {"role": "user", "content": "hello"}],
                "stream": true,
                "options": {"temperature": 0.25}
            })
        );
    }
}
