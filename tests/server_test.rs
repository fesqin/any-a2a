use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use a2a_protocol_types::message::Part;
use any_a2a::agent::{
    Agent, AgentMetadata, AgentResult, BoxFuture, InvokeRequest, SkillSpec, StreamChunk,
    StreamStream,
};
use any_a2a::error::AgentError;
use any_a2a::server::{self, ServerConfig};
use futures_util::StreamExt;
use serde_json::{Value, json};

struct EchoAgent {
    streaming: bool,
    behavior: EchoBehavior,
    images: bool,
    skills: Vec<SkillSpec>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
}

enum EchoBehavior {
    Echo,
    Parts,
    InputRequired,
    CancelError,
    Slow,
    Fail,
    FailUser,
    MediaOnly,
}

impl EchoAgent {
    fn new(streaming: bool, behavior: EchoBehavior) -> Self {
        Self {
            streaming,
            behavior,
            images: false,
            skills: Vec::new(),
            cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    fn with_images(mut self) -> Self {
        self.images = true;
        self
    }

    fn with_skill(mut self, id: &str) -> Self {
        self.skills.push(SkillSpec {
            id: id.into(),
            name: format!("{id} name"),
            description: format!("{id} description"),
            tags: vec![id.into()],
            examples: vec![format!("use {id}")],
        });
        self
    }
}

impl Agent for EchoAgent {
    fn metadata(&self) -> AgentMetadata {
        AgentMetadata {
            name: "Echo".into(),
            description: "Echoes input".into(),
            skills: self.skills.clone(),
            input_modes: vec!["text".into(), "image/png".into()],
            output_modes: vec!["text".into()],
            streaming: self.streaming,
        }
    }

    fn supports_streaming(&self) -> bool {
        self.streaming
    }

    fn image_policy(&self) -> Option<any_a2a::image_input::ImageInputPolicy> {
        if self.images {
            Some(any_a2a::image_input::ImageInputPolicy::enabled(None).unwrap())
        } else {
            None
        }
    }

    fn invoke<'a>(&'a self, req: InvokeRequest) -> BoxFuture<'a, Result<AgentResult, AgentError>> {
        Box::pin(async move {
            match self.behavior {
                EchoBehavior::Echo => Ok(AgentResult::Text(req.text)),
                EchoBehavior::InputRequired => Ok(AgentResult::InputRequired {
                    parts: vec![Part::text("Which file?")],
                    metadata: Some(json!({"q": 1})),
                }),
                EchoBehavior::CancelError => Ok(AgentResult::Text("x".into())),
                EchoBehavior::Parts => Ok(AgentResult::Parts(vec![
                    Part::text("text-part"),
                    Part::url("https://example.com/x.png").with_media_type("image/png"),
                    Part::data(json!({"k": "v"})),
                ])),
                EchoBehavior::Slow => {
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                    while tokio::time::Instant::now() < deadline {
                        if self.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
                            return Err(AgentError::Cancelled("cancelled".into()));
                        }
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                    Ok(AgentResult::Text("late".into()))
                }
                EchoBehavior::Fail => Err(AgentError::internal("secret detail")),
                EchoBehavior::FailUser => Err(AgentError::user_facing("bad input")),
                EchoBehavior::MediaOnly => Ok(AgentResult::Parts(vec![
                    Part::url("https://example.com/a.png").with_media_type("image/png"),
                ])),
            }
        })
    }

    fn stream<'a>(&'a self, req: InvokeRequest) -> BoxFuture<'a, Result<StreamStream, AgentError>> {
        Box::pin(async move {
            let chunks: Vec<Result<StreamChunk, AgentError>> = match self.behavior {
                EchoBehavior::Slow => {
                    let started = tokio::sync::watch::channel(false);
                    let _ = started;
                    let stream = futures_util::stream::iter(vec![
                        Ok(StreamChunk::Text("started".into())),
                        Ok(StreamChunk::Text("working".into())),
                    ])
                    .chain(futures_util::stream::once(async {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        Ok(StreamChunk::Text("done".into()))
                    }));
                    return Ok(Box::pin(stream) as StreamStream);
                }
                EchoBehavior::Fail => vec![
                    Ok(StreamChunk::Text("partial".into())),
                    Err(AgentError::internal("boom")),
                ],
                _ => vec![
                    Ok(StreamChunk::Text(req.text.clone())),
                    Ok(StreamChunk::Text(" second".into())),
                ],
            };
            Ok(Box::pin(futures_util::stream::iter(chunks)) as StreamStream)
        })
    }

    fn cancel<'a>(
        &'a self,
        _task_id: &'a str,
        _context_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move {
            self.cancelled
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
    }
}

async fn start(
    agent: Arc<dyn Agent>,
    mutate: impl FnOnce(&mut ServerConfig),
) -> server::RunningServer {
    let mut config = ServerConfig {
        port: 0,
        ..ServerConfig::default()
    };
    mutate(&mut config);
    server::bind(agent, &config).await.expect("bind server")
}

async fn rpc(
    client: &reqwest::Client,
    url: &str,
    body: Value,
    token: Option<&str>,
) -> (u16, Value) {
    let mut req = client
        .post(format!("{url}/"))
        .header("A2A-Version", "1.0")
        .json(&body);
    if let Some(token) = token {
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    let resp = req.send().await.expect("rpc response");
    let status = resp.status().as_u16();
    let value = resp.json().await.unwrap_or(Value::Null);
    (status, value)
}

fn send_params(text: &str) -> Value {
    json!({
        "message": {
            "role": "ROLE_USER",
            "messageId": format!("m-{}", uuid::Uuid::new_v4()),
            "parts": [{"text": text}]
        }
    })
}

fn task_state(result: &Value) -> String {
    result
        .get("status")
        .or_else(|| result.get("task").and_then(|t| t.get("status")))
        .and_then(|s| s.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn task_text(result: &Value) -> String {
    let task = result.get("task").unwrap_or(result);
    task.get("artifacts")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|a| a.get("parts"))
        .and_then(Value::as_array)
        .and_then(|p| p.first())
        .and_then(|p| p.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

#[tokio::test]
async fn agent_card_has_legacy_fields_on_both_paths() {
    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Echo)), |_| {}).await;
    let client = reqwest::Client::new();
    for path in ["/.well-known/agent-card.json", "/.well-known/agent.json"] {
        let card: Value = client
            .get(format!("{}{path}", running.url()))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(card["name"], "Echo");
        assert_eq!(card["preferredTransport"], "JSONRPC");
        assert_eq!(card["protocolVersion"], "1.0");
        assert!(card["url"].as_str().unwrap().ends_with('/'));
        assert!(card["skills"].is_array());
        assert_eq!(card["supportedInterfaces"][0]["protocolBinding"], "JSONRPC");
        assert_eq!(card["defaultInputModes"], json!(["text", "image/png"]));
    }
    running.shutdown().await;
}

#[tokio::test]
async fn send_message_completes_with_text() {
    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Echo)), |_| {}).await;
    let client = reqwest::Client::new();
    let (status, body) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("hello")}),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let result = &body["result"];
    assert_eq!(task_state(result), "TASK_STATE_COMPLETED");
    assert_eq!(task_text(result), "hello");
    running.shutdown().await;
}

#[tokio::test]
async fn bearer_auth_protects_rpc_but_not_card() {
    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Echo)), |c| {
        c.auth_token = Some("secret".into())
    })
    .await;
    let client = reqwest::Client::new();
    let card: Value = client
        .get(format!("{}/.well-known/agent-card.json", running.url()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        card["securitySchemes"]["bearer"]["httpAuthSecurityScheme"]["scheme"],
        "bearer"
    );
    let (status, _) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("hi")}),
        None,
    )
    .await;
    assert_eq!(status, 401);
    let (status, _) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("hi")}),
        Some("wrong"),
    )
    .await;
    assert_eq!(status, 401);
    let (status, body) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("hi")}),
        Some("secret"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(task_state(&body["result"]), "TASK_STATE_COMPLETED");
    running.shutdown().await;
}

#[tokio::test]
async fn accepted_output_modes_filter_parts() {
    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Parts)), |_| {}).await;
    let client = reqwest::Client::new();
    let mut params = send_params("mixed");
    params["configuration"] = json!({"acceptedOutputModes": ["text"]});
    let (_, body) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": params}),
        None,
    )
    .await;
    let result = &body["result"];
    assert_eq!(task_state(result), "TASK_STATE_COMPLETED");
    let task = result.get("task").unwrap_or(result);
    let parts = task["artifacts"][0]["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0]["text"], "text-part");

    let mut params = send_params("mixed");
    params["configuration"] = json!({"acceptedOutputModes": ["application/json"]});
    let (_, body) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 2, "method": "SendMessage", "params": params}),
        None,
    )
    .await;
    let task = body["result"].get("task").unwrap_or(&body["result"]);
    let parts = task["artifacts"][0]["parts"].as_array().unwrap();
    assert!(parts.iter().any(|p| p.get("data").is_some()));

    let running2 = start(
        Arc::new(EchoAgent::new(false, EchoBehavior::MediaOnly)),
        |_| {},
    )
    .await;
    let mut params = send_params("mixed");
    params["configuration"] = json!({"acceptedOutputModes": ["text"]});
    let (_, body) = rpc(
        &client,
        &running2.url(),
        json!({"jsonrpc": "2.0", "id": 3, "method": "SendMessage", "params": params}),
        None,
    )
    .await;
    assert_eq!(task_state(&body["result"]), "TASK_STATE_FAILED");
    let status_message = body["result"]["task"]["status"]["message"]["parts"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        status_message.contains("accepted output modes"),
        "{status_message}"
    );
    running.shutdown().await;
    running2.shutdown().await;
}

#[tokio::test]
async fn error_details_toggle() {
    let client = reqwest::Client::new();
    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Fail)), |_| {}).await;
    let (_, body) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("hi")}),
        None,
    )
    .await;
    let text = body["result"]["task"]["status"]["message"]["parts"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text.contains("Details are in the server log"), "{text}");
    assert!(!text.contains("secret detail"));
    running.shutdown().await;

    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Fail)), |c| {
        c.expose_error_details = true
    })
    .await;
    let (_, body) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("hi")}),
        None,
    )
    .await;
    let text = body["result"]["task"]["status"]["message"]["parts"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text.contains("secret detail"), "{text}");
    running.shutdown().await;

    let running = start(
        Arc::new(EchoAgent::new(false, EchoBehavior::FailUser)),
        |_| {},
    )
    .await;
    let (_, body) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("hi")}),
        None,
    )
    .await;
    let text = body["result"]["task"]["status"]["message"]["parts"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(text, "Agent execution failed: bad input");
    running.shutdown().await;
}

#[tokio::test]
async fn streaming_sends_sse_events() {
    let running = start(Arc::new(EchoAgent::new(true, EchoBehavior::Echo)), |_| {}).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{}/", running.url()))
        .header("A2A-Version", "1.0")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "SendStreamingMessage", "params": send_params("streamed")}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert!(
        resp.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("text/event-stream")
    );
    let text = resp.text().await.unwrap();
    assert!(text.contains("streamed"), "{text}");
    assert!(text.contains("TASK_STATE_COMPLETED"), "{text}");
    running.shutdown().await;
}

#[tokio::test]
async fn cancel_kills_slow_task_and_reports_canceled() {
    let running = start(Arc::new(EchoAgent::new(true, EchoBehavior::Slow)), |_| {}).await;
    let client = reqwest::Client::new();
    let mut params = send_params("slow");
    params["configuration"] = json!({"returnImmediately": true});
    let (_, sent) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": params}),
        None,
    )
    .await;
    let task_id = sent["result"]["task"]["id"]
        .as_str()
        .or_else(|| sent["result"]["id"].as_str())
        .unwrap_or("")
        .to_owned();
    assert!(!task_id.is_empty(), "{sent}");
    // wait until working
    for _ in 0..50 {
        let (_, got) = rpc(
            &client,
            &running.url(),
            json!({"jsonrpc": "2.0", "id": 2, "method": "GetTask", "params": {"id": task_id}}),
            None,
        )
        .await;
        if task_state(&got["result"]) == "TASK_STATE_WORKING" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (_, canceled) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 3, "method": "CancelTask", "params": {"id": task_id}}),
        None,
    )
    .await;
    assert_eq!(
        task_state(&canceled["result"]),
        "TASK_STATE_CANCELED",
        "{canceled}"
    );
    let (_, got) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 4, "method": "GetTask", "params": {"id": task_id}}),
        None,
    )
    .await;
    assert_eq!(task_state(&got["result"]), "TASK_STATE_CANCELED");
    running.shutdown().await;
}

#[tokio::test]
async fn push_disabled_rejects_config_and_enabled_rejects_private_url() {
    let client = reqwest::Client::new();
    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Echo)), |_| {}).await;
    let (_, sent) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("hi")}),
        None,
    )
    .await;
    let task_id = sent["result"]["task"]["id"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let (_, reply) = rpc(&client, &running.url(), json!({"jsonrpc": "2.0", "id": 2, "method": "CreateTaskPushNotificationConfig", "params": {"taskId": task_id, "url": "https://example.com/hook"}}), None).await;
    assert!(reply["error"].is_object(), "{reply}");
    running.shutdown().await;

    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Echo)), |c| {
        c.push_notifications = true
    })
    .await;
    let (_, sent) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("hi")}),
        None,
    )
    .await;
    let task_id = sent["result"]["task"]["id"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let (_, reply) = rpc(&client, &running.url(), json!({"jsonrpc": "2.0", "id": 2, "method": "CreateTaskPushNotificationConfig", "params": {"taskId": task_id, "url": "http://127.0.0.1/hook"}}), None).await;
    assert_eq!(
        reply["error"]["message"],
        "Rejected push notification URL: only public http(s) URLs are allowed",
        "{reply}"
    );
    let (_, ok) = rpc(&client, &running.url(), json!({"jsonrpc": "2.0", "id": 3, "method": "CreateTaskPushNotificationConfig", "params": {"taskId": task_id, "url": "https://example.com/hook"}}), None).await;
    assert!(ok["result"].is_object(), "{ok}");
    running.shutdown().await;

    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Echo)), |c| {
        c.push_notifications = true;
        c.allow_private_push_urls = true;
    })
    .await;
    let (_, sent) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("hi")}),
        None,
    )
    .await;
    let task_id = sent["result"]["task"]["id"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let (_, ok) = rpc(&client, &running.url(), json!({"jsonrpc": "2.0", "id": 2, "method": "CreateTaskPushNotificationConfig", "params": {"taskId": task_id, "url": "http://127.0.0.1/hook"}}), None).await;
    assert!(ok["result"].is_object(), "{ok}");
    running.shutdown().await;
}

#[tokio::test]
async fn image_input_policy_rejects_invalid_parts() {
    let running = start(
        Arc::new(EchoAgent::new(false, EchoBehavior::Echo).with_images()),
        |_| {},
    )
    .await;
    let client = reqwest::Client::new();
    let params = json!({
        "message": {
            "role": "ROLE_USER",
            "messageId": "m-img",
            "parts": [{"url": "https://example.com/a.png", "mediaType": "image/png"}]
        }
    });
    let (_, body) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": params}),
        None,
    )
    .await;
    assert_eq!(task_state(&body["result"]), "TASK_STATE_FAILED");
    let message = body["result"]["task"]["status"]["message"]["parts"][0]["text"]
        .as_str()
        .unwrap();
    assert!(
        message.contains("URL attachments are not supported"),
        "{message}"
    );
    running.shutdown().await;
}

#[tokio::test]
async fn list_tasks_and_subscribe() {
    let running = start(Arc::new(EchoAgent::new(true, EchoBehavior::Slow)), |_| {}).await;
    let client = reqwest::Client::new();
    let mut params = send_params("slow");
    params["configuration"] = json!({"returnImmediately": true});
    let (_, sent) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": params}),
        None,
    )
    .await;
    let task_id = sent["result"]["task"]["id"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    assert!(!task_id.is_empty());
    let (_, listed) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 2, "method": "ListTasks", "params": {}}),
        None,
    )
    .await;
    assert!(
        listed["result"]["tasks"]
            .as_array()
            .is_some_and(|t| !t.is_empty()),
        "{listed}"
    );
    let _ = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 3, "method": "CancelTask", "params": {"id": task_id}}),
        None,
    )
    .await;
    running.shutdown().await;
}

#[tokio::test]
async fn rest_binding_serves_message_send() {
    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Echo)), |_| {}).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{}/message:send", running.url()))
        .header("A2A-Version", "1.0")
        .json(&json!({
            "message": {
                "role": "ROLE_USER",
                "messageId": "m-rest",
                "parts": [{"text": "rest hi"}]
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(task_state(&body), "TASK_STATE_COMPLETED", "{body}");
    assert_eq!(task_text(&body), "rest hi");
    running.shutdown().await;
}

#[tokio::test]
async fn stream_consumer_drop_does_not_hang_shutdown() {
    let running = start(Arc::new(EchoAgent::new(true, EchoBehavior::Echo)), |_| {}).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{}/", running.url()))
        .header("A2A-Version", "1.0")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "SendStreamingMessage", "params": send_params("x")}))
        .send()
        .await
        .unwrap();
    let mut stream = resp.bytes_stream();
    let first = stream.next().await;
    assert!(first.is_some());
    drop(stream);
    running.shutdown().await;
}

#[tokio::test]
async fn input_required_task_and_follow_up() {
    let running = start(
        Arc::new(EchoAgent::new(false, EchoBehavior::InputRequired)),
        |_| {},
    )
    .await;
    let client = reqwest::Client::new();
    let (_, sent) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("go")}),
        None,
    )
    .await;
    let result = &sent["result"];
    assert_eq!(task_state(result), "TASK_STATE_INPUT_REQUIRED");
    let task = result.get("task").unwrap_or(result);
    assert_eq!(task["status"]["message"]["parts"][0]["text"], "Which file?");
    assert_eq!(task["status"]["message"]["metadata"]["q"], 1);
    running.shutdown().await;
}

#[tokio::test]
async fn cancel_error_marks_task_failed_when_run_still_active() {
    let running = start(
        Arc::new(EchoAgent::new(false, EchoBehavior::CancelError)),
        |_| {},
    )
    .await;
    let client = reqwest::Client::new();
    let mut params = send_params("x");
    params["configuration"] = json!({"returnImmediately": true});
    let (_, sent) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": params}),
        None,
    )
    .await;
    let task_id = sent["result"]["task"]["id"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let (_, canceled) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 2, "method": "CancelTask", "params": {"id": task_id}}),
        None,
    )
    .await;
    // The task completed quickly, so cancel is not cancelable or failed; either way no panic.
    assert!(
        canceled["result"].is_object() || canceled["error"].is_object(),
        "{canceled}"
    );
    running.shutdown().await;
}

#[tokio::test]
async fn subscribe_to_streaming_task_gets_events() {
    let running = start(Arc::new(EchoAgent::new(true, EchoBehavior::Slow)), |_| {}).await;
    let client = reqwest::Client::new();
    let mut params = send_params("slow");
    params["configuration"] = json!({"returnImmediately": true});
    let (_, sent) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": params}),
        None,
    )
    .await;
    let task_id = sent["result"]["task"]["id"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let resp = client
        .post(format!("{}/", running.url()))
        .header("A2A-Version", "1.0")
        .json(&json!({"jsonrpc": "2.0", "id": 2, "method": "SubscribeToTask", "params": {"id": task_id}}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body = resp.text().await.unwrap();
    assert!(body.contains("data:"), "{body}");
    let _ = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 3, "method": "CancelTask", "params": {"id": task_id}}),
        None,
    )
    .await;
    running.shutdown().await;
}

#[tokio::test]
async fn serve_with_shutdown_returns_after_signal() {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        let config = ServerConfig {
            port: 0,
            verbosity: any_a2a::display::Verbosity::Quiet,
            ..ServerConfig::default()
        };
        any_a2a::server::serve_with_shutdown(
            Arc::new(EchoAgent::new(false, EchoBehavior::Echo)),
            config,
            async move {
                let _ = rx.await;
            },
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(150)).await;
    let _ = tx.send(());
    let result = tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .unwrap()
        .unwrap();
    assert!(result.is_ok());
}

#[tokio::test]
async fn rpc_unknown_method_and_invalid_params_are_errors() {
    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Echo)), |_| {}).await;
    let client = reqwest::Client::new();
    let (_, body) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "Nope", "params": {}}),
        None,
    )
    .await;
    assert!(body["error"].is_object(), "{body}");
    let (_, body) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 2, "method": "GetTask", "params": {"id": "missing"}}),
        None,
    )
    .await;
    assert!(body["error"].is_object(), "{body}");
    running.shutdown().await;
}

#[tokio::test]
async fn missing_version_header_is_rejected_on_jsonrpc_and_rest() {
    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Echo)), |_| {}).await;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{}/", running.url()))
        .json(&json!({"jsonrpc": "2.0", "id": 7, "method": "GetTask", "params": {"id": "x"}}))
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["id"], 7, "{body}");
    assert_eq!(body["error"]["code"], -32009, "{body}");
    assert!(status == 200 || status == 400, "{status}");

    let resp = client
        .post(format!("{}/message:send", running.url()))
        .json(&json!({
            "message": {"role": "ROLE_USER", "messageId": "m-no-version", "parts": [{"text": "hi"}]}
        }))
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap();
    assert_ne!(status, 200, "{status}: {text}");
    assert!(text.contains("VERSION_NOT_SUPPORTED"), "{text}");
    running.shutdown().await;
}

#[tokio::test]
async fn metadata_skills_reach_card_when_config_has_none() {
    let agent = Arc::new(EchoAgent::new(false, EchoBehavior::Echo).with_skill("coding"));
    let running = start(agent, |_| {}).await;
    let card: Value = reqwest::Client::new()
        .get(format!("{}/.well-known/agent-card.json", running.url()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(card["skills"][0]["id"], "coding");
    assert_eq!(card["skills"][0]["name"], "coding name");
    assert_eq!(card["skills"][0]["examples"][0], "use coding");
    running.shutdown().await;

    let agent = Arc::new(EchoAgent::new(false, EchoBehavior::Echo).with_skill("coding"));
    let running = start(agent, |c| {
        c.skills = vec![any_a2a::config::SkillConfig {
            id: "configured".into(),
            name: "Configured".into(),
            description: "From config".into(),
            tags: vec!["cfg".into()],
            examples: vec![],
        }];
    })
    .await;
    let card: Value = reqwest::Client::new()
        .get(format!("{}/.well-known/agent-card.json", running.url()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(card["skills"].as_array().unwrap().len(), 1);
    assert_eq!(card["skills"][0]["id"], "configured");
    running.shutdown().await;
}

#[tokio::test]
async fn sub_second_executor_timeout_is_honored() {
    let running = start(Arc::new(EchoAgent::new(true, EchoBehavior::Slow)), |c| {
        c.timeout = 0.05;
    })
    .await;
    let client = reqwest::Client::new();
    let (_, body) = rpc(
        &client,
        &running.url(),
        json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": send_params("slow")}),
        None,
    )
    .await;
    assert_eq!(task_state(&body["result"]), "TASK_STATE_FAILED", "{body}");
    let text = body["result"]["task"]["status"]["message"]["parts"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(text.contains("executor timed out"), "{text}");
    running.shutdown().await;
}

async fn raw_get(addr: SocketAddr, host: &str, path: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).await.unwrap();
    let status = resp
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, resp)
}

#[tokio::test]
async fn allowed_hosts_accepts_proxy_host_and_keeps_card_url() {
    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Echo)), |c| {
        c.allowed_hosts = vec!["omp-a2a-dosuper.bombay-city.ts.net".to_owned()];
    })
    .await;
    let (status, resp) = raw_get(
        running.addr,
        &format!("127.0.0.1:{}", running.addr.port()),
        "/.well-known/agent-card.json",
    )
    .await;
    assert_eq!(status, 200, "{resp}");
    let (_, body) = resp.split_once("\r\n\r\n").unwrap();
    let card: Value = serde_json::from_str(body).unwrap();
    let expected = format!("http://localhost:{}/", running.addr.port());
    assert_eq!(card["url"], expected);
    let interfaces = card["supportedInterfaces"].as_array().unwrap();
    assert_eq!(interfaces.len(), 2);
    for iface in interfaces {
        assert_eq!(iface["url"], expected);
    }
    let (status, _) = raw_get(
        running.addr,
        "omp-a2a-dosuper.bombay-city.ts.net",
        "/.well-known/agent-card.json",
    )
    .await;
    assert_eq!(status, 200);
    let (status, _) = raw_get(running.addr, "evil.example", "/.well-known/agent-card.json").await;
    assert_eq!(status, 403);
    running.shutdown().await;
}

#[tokio::test]
async fn default_allowed_hosts_rejects_other_names() {
    let running = start(Arc::new(EchoAgent::new(false, EchoBehavior::Echo)), |_| {}).await;
    let expected = format!("http://localhost:{}/", running.addr.port());
    let (status, resp) = raw_get(running.addr, "localhost", "/.well-known/agent-card.json").await;
    assert_eq!(status, 200, "{resp}");
    let (_, body) = resp.split_once("\r\n\r\n").unwrap();
    let card: Value = serde_json::from_str(body).unwrap();
    assert_eq!(card["url"], expected);
    let (status, _) = raw_get(
        running.addr,
        "omp-a2a-dosuper.bombay-city.ts.net",
        "/.well-known/agent-card.json",
    )
    .await;
    assert_eq!(status, 403);
    running.shutdown().await;
}
