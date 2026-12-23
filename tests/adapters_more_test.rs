use std::collections::BTreeMap;

use any_a2a::adapters;
use any_a2a::agent::{AgentResult, InvokeRequest, StreamChunk};
use any_a2a::config::AdapterConfig;
use futures_util::StreamExt;

fn req(text: &str) -> InvokeRequest {
    InvokeRequest {
        task_id: "t-1".into(),
        context_id: Some("ctx".into()),
        text: text.into(),
        images: vec![],
    }
}

fn fake_binary(dir: &std::path::Path, name: &str, script: &str) -> String {
    let body = format!("#!/bin/sh\n{script}");
    if cfg!(windows) {
        let sh_path = dir.join(format!("{name}.sh"));
        std::fs::write(&sh_path, body).unwrap();
        let cmd_path = dir.join(format!("{name}.cmd"));
        let cmd = format!("@bash \"%~dp0{name}.sh\" %*\r\n");
        std::fs::write(&cmd_path, cmd).unwrap();
        return cmd_path.to_string_lossy().into_owned();
    }
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path.to_string_lossy().into_owned()
}

fn shell(script: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        ("bash".into(), vec!["-c".into(), script.into()])
    } else {
        ("sh".into(), vec!["-c".into(), script.into()])
    }
}

#[tokio::test]
async fn claude_adapter_invokes_and_streams() {
    let script = r#"
prompt=$(cat)
printf '{"type":"system","subtype":"init"}\n'
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"claude says %s"}]}}\n' "$prompt"
printf '{"type":"result","is_error":false,"session_id":"sess-1"}\n'
"#;
    let (exe, args) = shell(script);
    let config = AdapterConfig::Claude {
        executable: Some(exe),
        args,
        env: BTreeMap::new(),
        timeout: Some(5.0),
        skip_permissions: Some(false),
        session_store_path: None,
        image_input: false,
        image_mime_types: None,
    };
    let dir = tempfile::tempdir().unwrap();
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    assert!(agent.supports_streaming());
    let result = agent.invoke(req("hi")).await.unwrap();
    match result {
        AgentResult::Text(text) => assert_eq!(text, "claude says hi"),
        other => panic!("unexpected {other:?}"),
    }
    let mut stream = agent.stream(req("stream")).await.unwrap();
    let mut collected = String::new();
    while let Some(item) = stream.next().await {
        if let StreamChunk::Text(t) = item.unwrap() {
            collected.push_str(&t);
        }
    }
    assert_eq!(collected, "claude says stream");
    // Second call resumes the saved session and passes --resume.
    let result = agent.invoke(req("again")).await.unwrap();
    assert!(matches!(result, AgentResult::Text(t) if t == "claude says again"));
}

#[tokio::test]
async fn claude_adapter_recovers_from_stale_session() {
    let script = r#"
args="$*"
prompt=$(cat)
case "$args" in
  *--resume*)
    printf '{"type":"result","is_error":true,"result":"No conversation found with session ID: old"}\n' >&2
    exit 1 ;;
esac
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"fresh"}]}}\n'
printf '{"type":"result","is_error":false,"session_id":"new"}\n'
"#;
    let (exe, args) = shell(script);
    let dir = tempfile::tempdir().unwrap();
    let sessions = dir.path().join("sessions.json");
    std::fs::write(&sessions, "{\"ctx\":\"old\"}").unwrap();
    let config = AdapterConfig::Claude {
        executable: Some(exe),
        args,
        env: BTreeMap::new(),
        timeout: Some(5.0),
        skip_permissions: Some(false),
        session_store_path: Some(sessions.to_string_lossy().into_owned()),
        image_input: false,
        image_mime_types: None,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let result = agent.invoke(req("hi")).await.unwrap();
    match result {
        AgentResult::Text(text) => assert_eq!(text, "fresh"),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn claude_adapter_reports_errors_and_missing_binary() {
    let script = r#"
cat >/dev/null
printf '{"type":"error","error":{"message":"boom"}}\n'
"#;
    let (exe, args) = shell(script);
    let dir = tempfile::tempdir().unwrap();
    let config = AdapterConfig::Claude {
        executable: Some(exe),
        args,
        env: BTreeMap::new(),
        timeout: Some(5.0),
        skip_permissions: Some(false),
        session_store_path: None,
        image_input: false,
        image_mime_types: None,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let err = agent.invoke(req("hi")).await.unwrap_err();
    assert_eq!(err.message(), "Claude Code error: boom");

    let config = AdapterConfig::Claude {
        executable: Some("definitely-not-a-real-claude".into()),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        skip_permissions: Some(false),
        session_store_path: None,
        image_input: false,
        image_mime_types: None,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let err = agent.invoke(req("hi")).await.unwrap_err();
    assert!(err.message().contains("Claude Code binary not found"));
}

#[tokio::test]
async fn codex_adapter_invokes_and_resumes() {
    let script = r#"
prompt=$(cat)
printf '{"type":"thread.started","thread_id":"t1"}\n'
printf '{"type":"item.completed","item":{"type":"agent_message","text":"codex says %s"}}\n' "$prompt"
"#;
    let dir = tempfile::tempdir().unwrap();
    let exe = fake_binary(dir.path(), "codex", script);
    let sessions = dir.path().join("sessions.json");
    std::fs::write(&sessions, "{\"ctx\":\"t1\"}").unwrap();
    let config = AdapterConfig::Codex {
        executable: Some(exe),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        bypass_approvals: Some(false),
        skip_git_check: Some(true),
        session_store_path: Some(sessions.to_string_lossy().into_owned()),
        image_input: false,
        image_mime_types: None,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    assert!(!agent.supports_streaming());
    let result = agent.invoke(req("hi")).await.unwrap();
    match result {
        AgentResult::Text(text) => assert_eq!(text, "codex says hi"),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn antigravity_adapter_invokes_and_streams() {
    let script = r#"
args="$*"
printf '{"event":"init","conversation_id":"c1"}\n'
printf '{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"hello"}}\n'
printf '{"event":"result","result":{"status":"SUCCESS","response":"hello","conversation_id":"c1"}}\n'
echo "$args" > "$ANTIGRAVITY_ARGS_FILE"
"#;
    let (exe, mut args) = shell(script);
    let dir = tempfile::tempdir().unwrap();
    let args_file = dir.path().join("args.txt");
    args.push("$ANTIGRAVITY_ARGS_FILE".into());
    let mut env = BTreeMap::new();
    env.insert(
        "ANTIGRAVITY_ARGS_FILE".into(),
        args_file.to_string_lossy().into_owned(),
    );
    let config = AdapterConfig::Antigravity {
        executable: Some(exe),
        args,
        env,
        timeout: Some(5.0),
        skip_permissions: Some(false),
        session_store_path: None,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let result = agent.invoke(req("hi")).await.unwrap();
    match result {
        AgentResult::Text(text) => assert_eq!(text, "hello"),
        other => panic!("unexpected {other:?}"),
    }
    let mut stream = agent.stream(req("hi")).await.unwrap();
    let mut collected = String::new();
    while let Some(item) = stream.next().await {
        if let StreamChunk::Text(t) = item.unwrap() {
            collected.push_str(&t);
        }
    }
    assert!(collected.contains("hello"), "{collected}");
    let recorded = std::fs::read_to_string(&args_file).unwrap();
    assert!(recorded.contains("--print=hi"), "{recorded}");
}

#[tokio::test]
async fn openclaw_adapter_invokes_with_media() {
    let script = r#"
cat >/dev/null
printf '{"payloads":[{"text":"answer","mediaUrls":["https://cdn.example.com/a.png","http://127.0.0.1/b.png"]}]}\n'
"#;
    let dir = tempfile::tempdir().unwrap();
    let exe = fake_binary(dir.path(), "openclaw", script);
    let config = AdapterConfig::Openclaw {
        executable: Some(exe),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        session_id: Some("base".into()),
        agent_id: Some("main".into()),
        thinking: "low".into(),
        media_output: true,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let result = agent.invoke(req("hi")).await.unwrap();
    match result {
        AgentResult::Parts(parts) => {
            assert!(parts.len() >= 2);
            assert!(parts.iter().any(|p| p.text_content() == Some("answer")));
            assert!(
                parts
                    .iter()
                    .any(|p| matches!(p.content, a2a_protocol_types::message::PartContent::Url(_)))
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(agent.metadata().output_modes.len() > 1);
}

#[tokio::test]
async fn dsh_headless_adapter_invokes_and_validates_empty() {
    let script = r#"
cat
"#;
    let dir = tempfile::tempdir().unwrap();
    let exe = fake_binary(dir.path(), "dsh", script);
    let config = AdapterConfig::DshHeadless {
        executable: Some(exe),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        dsh_home: Some(dir.path().join("dsh").to_string_lossy().into_owned()),
        profile: "headless".into(),
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let result = agent.invoke(req("task")).await.unwrap();
    match result {
        AgentResult::Text(text) => assert_eq!(text, "task"),
        other => panic!("unexpected {other:?}"),
    }
    let err = agent.invoke(req("   ")).await.unwrap_err();
    assert!(err.message().contains("non-empty task"));
    // DSH_HOME is passed to the child process.
    let check = fake_binary(dir.path(), "dsh-home", "printf '%s' \"$DSH_HOME\"");
    let config = AdapterConfig::DshHeadless {
        executable: Some(check),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        dsh_home: Some(dir.path().join("dsh").to_string_lossy().into_owned()),
        profile: "headless".into(),
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    match agent.invoke(req("task")).await.unwrap() {
        AgentResult::Text(text) => assert_eq!(text, dir.path().join("dsh").to_string_lossy()),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn cli_adapter_rejects_bad_image_args() {
    let dir = tempfile::tempdir().unwrap();
    let config = AdapterConfig::Claude {
        executable: Some("claude".into()),
        args: vec!["--input-format=stream-json".into()],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        skip_permissions: Some(false),
        session_store_path: None,
        image_input: true,
        image_mime_types: None,
    };
    let err = adapters::build_agent(&config, dir.path(), 5.0, &[])
        .err()
        .unwrap();
    assert!(err.contains("image_input manages input format"));
}

#[tokio::test]
async fn adapter_metadata_reports_image_modes() {
    let dir = tempfile::tempdir().unwrap();
    let config = AdapterConfig::Claude {
        executable: Some("claude".into()),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        skip_permissions: Some(false),
        session_store_path: None,
        image_input: true,
        image_mime_types: Some(vec!["image/png".into()]),
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    assert_eq!(agent.metadata().input_modes, vec!["text", "image/png"]);
    assert!(agent.image_policy().is_some());
}

#[tokio::test]
async fn command_adapter_reports_missing_binary() {
    let dir = tempfile::tempdir().unwrap();
    let config = AdapterConfig::Command {
        executable: "definitely-not-a-real-command-xyz".into(),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let err = agent.invoke(req("hi")).await.unwrap_err();
    assert!(err.message().contains("Command binary not found"));
    assert_eq!(agent.metadata().name, "Command");
    assert!(!agent.supports_streaming());
}

#[tokio::test]
async fn claude_adapter_streams_and_recovers_stale_on_stream() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
args="$*"
cat >/dev/null
case "$args" in
  *--resume*)
    printf '{"type":"result","is_error":true,"result":"No conversation found with session ID: old"}\n'
    exit 1 ;;
esac
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"streamed"}]}}\n'
printf '{"type":"result","is_error":false,"session_id":"s2"}\n'
"#;
    let exe = fake_binary(dir.path(), "claude", script);
    let sessions = dir.path().join("sessions.json");
    std::fs::write(&sessions, "{\"ctx\":\"old\"}").unwrap();
    let config = AdapterConfig::Claude {
        executable: Some(exe),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        skip_permissions: Some(true),
        session_store_path: Some(sessions.to_string_lossy().into_owned()),
        image_input: false,
        image_mime_types: None,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let mut stream = agent.stream(req("hi")).await.unwrap();
    let mut collected = String::new();
    while let Some(item) = stream.next().await {
        if let StreamChunk::Text(t) = item.unwrap() {
            collected.push_str(&t);
        }
    }
    assert_eq!(collected, "streamed");
}

#[tokio::test]
async fn codex_adapter_reports_turn_failure_and_stale() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
cat >/dev/null
printf '{"type":"turn.failed","error":{"message":"bad turn"}}\n'
"#;
    let exe = fake_binary(dir.path(), "codex", script);
    let config = AdapterConfig::Codex {
        executable: Some(exe),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        bypass_approvals: Some(false),
        skip_git_check: Some(false),
        session_store_path: None,
        image_input: false,
        image_mime_types: None,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let err = agent.invoke(req("hi")).await.unwrap_err();
    assert!(
        err.message().contains("Codex turn failed") || err.message().contains("exit code"),
        "{}",
        err.message()
    );
}

#[tokio::test]
async fn antigravity_reports_failure_status_and_missing_result() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
printf '{"event":"result","result":{"status":"FAILED","error":"bad"}}\n'
"#;
    let exe = fake_binary(dir.path(), "agy", script);
    let config = AdapterConfig::Antigravity {
        executable: Some(exe),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        skip_permissions: Some(false),
        session_store_path: None,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let err = agent.invoke(req("hi")).await.unwrap_err();
    assert!(
        err.message().contains("Antigravity run failed"),
        "{}",
        err.message()
    );

    let script = "printf 'not json\\n'";
    let exe = fake_binary(dir.path(), "agy2", script);
    let config = AdapterConfig::Antigravity {
        executable: Some(exe),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        skip_permissions: Some(false),
        session_store_path: None,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let err = agent.invoke(req("hi")).await.unwrap_err();
    assert!(
        err.message()
            .contains("Antigravity run ended without a result event"),
        "{}",
        err.message()
    );
}

#[tokio::test]
async fn openclaw_reports_failure_and_empty() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
cat >/dev/null
printf '{"error":{"message":"bad claw"}}\n'
"#;
    let exe = fake_binary(dir.path(), "openclaw", script);
    let config = AdapterConfig::Openclaw {
        executable: Some(exe),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        session_id: Some("base".into()),
        agent_id: None,
        thinking: "low".into(),
        media_output: false,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let err = agent.invoke(req("hi")).await.unwrap_err();
    assert_eq!(err.message(), "OpenClaw reported a failure: bad claw");

    let script = "cat >/dev/null; printf '{}'";
    let exe = fake_binary(dir.path(), "openclaw2", script);
    let config = AdapterConfig::Openclaw {
        executable: Some(exe),
        args: vec![],
        env: BTreeMap::new(),
        timeout: Some(5.0),
        session_id: Some("base".into()),
        agent_id: None,
        thinking: "low".into(),
        media_output: false,
    };
    let agent = adapters::build_agent(&config, dir.path(), 5.0, &[]).unwrap();
    let result = agent.invoke(req("hi")).await.unwrap();
    match result {
        AgentResult::Text(t) => assert_eq!(t, ""),
        other => panic!("unexpected {other:?}"),
    }
}
