use std::collections::BTreeMap;
use std::sync::Arc;

use any_a2a::adapters;
use any_a2a::agent::InvokeRequest;
use any_a2a::config::AdapterConfig;
use any_a2a::error::AgentError;
use serde_json::json;

fn invoke_req(text: &str) -> InvokeRequest {
    InvokeRequest {
        task_id: "t-1".into(),
        context_id: Some("ctx-1".into()),
        text: text.into(),
        images: vec![],
    }
}

fn shell_command(script: &str) -> AdapterConfig {
    if cfg!(windows) {
        AdapterConfig::Command {
            executable: "cmd".into(),
            args: vec!["/C".into(), script.into()],
            env: BTreeMap::new(),
            timeout: Some(5.0),
        }
    } else {
        AdapterConfig::Command {
            executable: "sh".into(),
            args: vec!["-c".into(), script.into()],
            env: BTreeMap::new(),
            timeout: Some(5.0),
        }
    }
}

#[tokio::test]
async fn command_adapter_echoes_stdin() {
    let dir = std::env::current_dir().unwrap();
    let script = if cfg!(windows) { "more" } else { "cat" };
    let agent = adapters::build_agent(&shell_command(script), &dir, 5.0, &[]).unwrap();
    let result = agent.invoke(invoke_req("hello world")).await.unwrap();
    match result {
        any_a2a::agent::AgentResult::Text(text) => assert_eq!(text.trim(), "hello world"),
        _ => panic!("expected text"),
    }
}

#[tokio::test]
async fn command_adapter_reports_failure_and_timeout() {
    let dir = std::env::current_dir().unwrap();
    let script = if cfg!(windows) {
        "echo boom 1>&2 & exit /b 3"
    } else {
        "echo boom >&2; exit 3"
    };
    let agent = adapters::build_agent(&shell_command(script), &dir, 5.0, &[]).unwrap();
    let err = agent.invoke(invoke_req("x")).await.unwrap_err();
    assert!(err.message().contains("exit code 3"), "{}", err.message());
    assert!(err.message().contains("boom"), "{}", err.message());

    let sleep = if cfg!(windows) {
        "ping -n 20 127.0.0.1 >NUL"
    } else {
        "sleep 20"
    };
    let agent = adapters::build_agent(&shell_command(sleep), &dir, 0.3, &[]).unwrap();
    let err = agent.invoke(invoke_req("x")).await.unwrap_err();
    assert!(matches!(err, AgentError::Timeout(_)));
}

#[tokio::test]
async fn n8n_adapter_posts_payload_and_extracts_text() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let received = Arc::new(tokio::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let received_clone = Arc::clone(&received);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let received = Arc::clone(&received_clone);
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = vec![0u8; 65536];
                let mut total = 0;
                let mut header_end = None;
                loop {
                    let n = match socket.read(&mut buf[total..]).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    total += n;
                    if let Some(pos) = buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&buf[..pos]);
                        let len = head
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if total >= pos + 4 + len {
                            break;
                        }
                    }
                    if total == buf.len() {
                        buf.resize(buf.len() * 2, 0);
                    }
                }
                let end = header_end.unwrap_or(total);
                let body = &buf[end..total];
                let value: serde_json::Value =
                    serde_json::from_slice(body).unwrap_or(serde_json::Value::Null);
                received.lock().await.push(value.clone());
                let response_body = if value.get("query").and_then(|v| v.as_str()) == Some("error")
                {
                    r#"{"error":{"message":"private workflow error"}}"#.to_owned()
                } else {
                    r#"[{"output":"first"},{"result":"second"}]"#.to_owned()
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response_body.len(),
                    response_body
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });

    let config = AdapterConfig::N8n {
        webhook_url: format!("http://127.0.0.1:{port}/webhook/test"),
        timeout: Some(5.0),
        headers: BTreeMap::new(),
        max_retries: 0,
        backoff: 0.0,
        retry_on_server_error: false,
        payload_template: Some(json!({"route": "operator"})),
        message_field: "message".into(),
        parse_json_input: true,
        default_inputs: None,
        multimodal_mode: false,
        file_field: "files".into(),
        image_field: "images".into(),
        encode_files_base64: true,
        fetch_file_urls: false,
        max_file_bytes: 1024,
    };
    let dir = std::env::current_dir().unwrap();
    let agent = adapters::build_agent(&config, &dir, 5.0, &[]).unwrap();
    let result = agent
        .invoke(invoke_req(
            r#"{"query":"hello","route":"client","context_id":"forged"}"#,
        ))
        .await
        .unwrap();
    match result {
        any_a2a::agent::AgentResult::Text(text) => assert_eq!(text, "first\nsecond"),
        _ => panic!("expected text"),
    }
    {
        let sent = received.lock().await;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["query"], "hello");
        assert_eq!(sent[0]["route"], "operator");
        assert_eq!(sent[0]["context_id"], "ctx-1");
    }

    let err = agent
        .invoke(invoke_req(r#"{"query":"error"}"#))
        .await
        .unwrap_err();
    assert_eq!(
        err.message(),
        "n8n workflow reported an error: private workflow error"
    );
}

#[tokio::test]
async fn ollama_adapter_streams_ndjson() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = vec![0u8; 65536];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]);
                let text = if request.contains("\"unavailable\"") {
                    let body = "{\"error\":\"private model error\"}";
                    let resp = format!(
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    return;
                } else if request.contains("stream\":true") {
                    let body = "{\"message\":{\"content\":\"first\"},\"done\":false}\n{\"message\":{\"content\":\" second\"},\"done\":true}\n";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                } else {
                    let body = "{\"message\":{\"content\":\"full reply\"}}";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                };
                let _ = socket.write_all(text.as_bytes()).await;
            });
        }
    });
    let config = AdapterConfig::Ollama {
        model: "test-model".into(),
        base_url: format!("http://127.0.0.1:{port}"),
        system_prompt: Some("be brief".into()),
        temperature: Some(0.25),
        keep_alive: None,
        timeout: Some(5.0),
    };
    let dir = std::env::current_dir().unwrap();
    let agent = adapters::build_agent(&config, &dir, 5.0, &[]).unwrap();
    let result = agent.invoke(invoke_req("hello")).await.unwrap();
    match result {
        any_a2a::agent::AgentResult::Text(text) => assert_eq!(text, "full reply"),
        _ => panic!("expected text"),
    }
    use futures_util::StreamExt;
    let mut stream = agent.stream(invoke_req("hello")).await.unwrap();
    let mut collected = String::new();
    while let Some(item) = stream.next().await {
        if let any_a2a::agent::StreamChunk::Text(t) = item.unwrap() {
            collected.push_str(&t)
        }
    }
    assert_eq!(collected, "first second");
    let err = agent.invoke(invoke_req("unavailable")).await.unwrap_err();
    assert!(
        err.message()
            .contains("Ollama error for model 'test-model'"),
        "{}",
        err.message()
    );
}

#[tokio::test]
async fn config_loads_and_builds_command_adapter() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    std::fs::write(
        &config_path,
        format!(
            "[server]\nport = 0\n\n[agent]\nname = \"Smoke\"\ndescription = \"Smoke agent\"\nworking_dir = {:?}\n\n[adapter]\ntype = \"command\"\nexecutable = \"{}\"\nargs = [{}]\n",
            dir.path().display().to_string(),
            if cfg!(windows) { "cmd" } else { "cat" },
            if cfg!(windows) { "\"/C\", \"more\"" } else { "" }
        ),
    )
    .unwrap();
    let config = any_a2a::Config::load(&config_path).unwrap();
    let (server, agent) = config.resolve(&Default::default()).unwrap();
    assert_eq!(agent.name, "Smoke");
    assert_eq!(server.port, 0);
    let built =
        adapters::build_agent(&config.adapter, &agent.working_dir, server.timeout, &[]).unwrap();
    assert_eq!(built.metadata().name, "Command");
}
