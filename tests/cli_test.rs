use std::path::PathBuf;

use any_a2a::cli::{Cli, Command, run, run_command};
use clap::Parser;

fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
    let mut full = vec!["any-a2a"];
    full.extend_from_slice(args);
    Cli::try_parse_from(full)
}

#[test]
fn parses_every_subcommand() {
    assert!(matches!(
        parse(&["serve", "--config", "x.toml"]).unwrap().command,
        Command::Serve(_)
    ));
    assert!(matches!(parse(&["pi"]).unwrap().command, Command::Pi(_)));
    assert!(matches!(
        parse(&["codex"]).unwrap().command,
        Command::Codex(_)
    ));
    assert!(matches!(
        parse(&["claude"]).unwrap().command,
        Command::Claude(_)
    ));
    assert!(matches!(
        parse(&["antigravity"]).unwrap().command,
        Command::Antigravity(_)
    ));
    assert!(matches!(parse(&["omp"]).unwrap().command, Command::Omp(_)));
    assert!(matches!(
        parse(&["openclaw"]).unwrap().command,
        Command::Openclaw(_)
    ));
    assert!(matches!(parse(&["dsh"]).unwrap().command, Command::Dsh(_)));
}

#[test]
fn parses_common_and_agent_specific_flags() {
    let cli = parse(&[
        "claude",
        "--cwd",
        "/tmp",
        "--host",
        "0.0.0.0",
        "--port",
        "9010",
        "--auth-token",
        "tok",
        "--push-notifications",
        "--allow-private-push-urls",
        "--expose-error-details",
        "--timeout",
        "12.5",
        "--name",
        "N",
        "--description",
        "D",
        "--skill",
        r#"{"id":"a","name":"A","description":"D","tags":["t"]}"#,
        "--log-level",
        "info",
        "--verbose",
        "--executable",
        "claude-bin",
        "--image-input",
        "--image-mime-type",
        "image/png",
    ])
    .unwrap();
    let Command::Claude(args) = cli.command else {
        panic!("claude")
    };
    assert_eq!(args.common.port, Some(9010));
    assert_eq!(args.common.timeout, Some(12.5));
    assert!(args.common.push_notifications);
    assert!(args.common.allow_private_push_urls);
    assert!(args.common.expose_error_details);
    assert!(args.common.verbose);
    assert!(args.image.image_input);
    assert_eq!(args.image.image_mime_types, vec!["image/png"]);

    let Command::Pi(args) = parse(&["pi", "--session-id", "s", "--session-dir", "/tmp/s"])
        .unwrap()
        .command
    else {
        panic!("pi")
    };
    assert_eq!(args.session_id.as_deref(), Some("s"));
    let Command::Omp(args) = parse(&[
        "omp",
        "--model",
        "m",
        "--approval-mode",
        "yolo",
        "--session-dir",
        "/tmp/s",
    ])
    .unwrap()
    .command
    else {
        panic!("omp")
    };
    assert_eq!(
        args.approval_mode.map(|m| format!("{m:?}")).as_deref(),
        Some("Yolo")
    );
    let Command::Openclaw(args) = parse(&[
        "openclaw",
        "--session-id",
        "s",
        "--agent-id",
        "a",
        "--thinking",
        "high",
        "--media-output",
    ])
    .unwrap()
    .command
    else {
        panic!("openclaw")
    };
    assert_eq!(args.thinking, "high");
    assert!(args.media_output);
    let Command::Dsh(args) = parse(&[
        "dsh",
        "--profile",
        "p",
        "--provider",
        "prov",
        "--model",
        "m",
        "--reasoning-effort",
        "high",
        "--max-tokens",
        "10",
        "--dsh-home",
        "/tmp/h",
        "--startup-timeout",
        "5",
    ])
    .unwrap()
    .command
    else {
        panic!("dsh")
    };
    assert_eq!(args.profile, "p");
    assert_eq!(args.max_tokens, Some(10));
}

#[test]
fn rejects_bad_flag_values() {
    assert!(parse(&["claude", "--port", "0"]).is_err());
    assert!(parse(&["claude", "--port", "70000"]).is_err());
    assert!(parse(&["claude", "--timeout", "0"]).is_err());
    assert!(parse(&["claude", "--quiet", "--verbose"]).is_err());
    assert!(parse(&["claude", "--skill", "not-json"]).is_err());
    assert!(
        parse(&[
            "claude",
            "--skill",
            r#"{"id":"a","name":"A","description":"D","tags":["t"],"x":1}"#
        ])
        .is_err()
    );
    assert!(parse(&["omp", "--approval-mode", "nope"]).is_err());
    assert!(parse(&["serve"]).is_err());
}

#[test]
fn run_rejects_invalid_agent_args_and_cwd() {
    let err = run(vec![
        "claude".to_string(),
        "--".to_string(),
        "--output-format".to_string(),
        "json".to_string(),
    ])
    .unwrap_err();
    assert!(err.to_string().contains("managed by a2a-adapter"));
    assert_eq!(err.exit_code(), 2);

    let err = run(vec![
        "claude".to_string(),
        "--cwd".to_string(),
        "/definitely/not/a/real/dir/xyz".to_string(),
    ])
    .unwrap_err();
    assert!(err.to_string().contains("working directory does not exist"));

    let err = run(vec![
        "codex".to_string(),
        "--".to_string(),
        "resume".to_string(),
    ])
    .unwrap_err();
    assert!(err.to_string().contains("Codex subcommands are managed"));

    let err = run(vec!["dsh".to_string(), "--".to_string(), "--x".to_string()]).unwrap_err();
    assert!(
        err.to_string()
            .contains("dsh does not accept native options")
    );

    let err = run(vec!["pi".to_string(), "--image-input".to_string()]).unwrap_err();
    assert!(err.to_string().contains("--no-extensions"));

    let err = run(vec![
        "claude".to_string(),
        "--port".to_string(),
        "abc".to_string(),
    ])
    .unwrap_err();
    assert_eq!(err.exit_code(), 2);
}

#[test]
fn run_serve_reports_config_errors() {
    let err = run(vec![
        "serve".to_string(),
        "--config".to_string(),
        "/definitely/not/here.toml".to_string(),
    ])
    .unwrap_err();
    assert!(err.to_string().contains("cannot read configuration"));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.toml");
    std::fs::write(
        &path,
        "[server]\nbogus = 1\n[adapter]\ntype = \"command\"\nexecutable = \"x\"",
    )
    .unwrap();
    let err = run(vec![
        "serve".to_string(),
        "--config".to_string(),
        path.to_string_lossy().into_owned(),
    ])
    .unwrap_err();
    assert!(err.to_string().contains("invalid configuration"));

    let path = dir.path().join("bad2.toml");
    std::fs::write(
        &path,
        "[adapter]\ntype = \"command\"\nexecutable = \"x\"\nargs = [\"--\"]",
    )
    .unwrap();
    let err = run(vec![
        "serve".to_string(),
        "--config".to_string(),
        path.to_string_lossy().into_owned(),
    ])
    .unwrap_err();
    assert!(err.to_string().contains("must not contain '--'"));
}

#[test]
fn serve_config_path_builds_adapter_and_errors_for_bad_working_dir() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[agent]\nworking_dir = \"/definitely/not/a/dir\"\n[adapter]\ntype = \"command\"\nexecutable = \"echo\"\n",
    )
    .unwrap();
    let err = run(vec![
        "serve".to_string(),
        "--config".to_string(),
        path.to_string_lossy().into_owned(),
    ])
    .unwrap_err();
    assert!(err.to_string().contains("working directory does not exist"));
}

#[test]
fn cli_parses_serve_overrides() {
    let Cli { command } = parse(&[
        "serve", "--config", "a.toml", "--port", "1234", "--host", "0.0.0.0", "--quiet",
    ])
    .unwrap();
    let Command::Serve(args) = command else {
        panic!("serve")
    };
    assert_eq!(args.common.port, Some(1234));
    assert_eq!(args.common.host.as_deref(), Some("0.0.0.0"));
    assert!(args.common.quiet);
    assert_eq!(args.config, PathBuf::from("a.toml"));
}

#[test]
fn run_agent_public_helper_and_managed_flags() {
    use any_a2a::cli::CommonArgs;
    let common = CommonArgs {
        cwd: Some(
            std::env::current_dir()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        ),
        host: None,
        port: None,
        auth_token: None,
        push_notifications: false,
        no_push_notifications: false,
        allow_private_push_urls: false,
        no_allow_private_push_urls: false,
        expose_error_details: false,
        timeout: None,
        name: None,
        description: None,
        skills: vec![],
        log_level: None,
        quiet: false,
        verbose: false,
        debug: false,
        executable: None,
    };
    let err = any_a2a::cli::run_agent_for_test("claude", &common, &["--print".into()], |_, _| {
        Err(any_a2a::cli::CliError::usage("should not build"))
    })
    .unwrap_err();
    assert!(err.to_string().contains("managed by a2a-adapter"));

    let err = any_a2a::cli::run_agent_for_test("dsh", &common, &["--x".into()], |_, _| {
        Err(any_a2a::cli::CliError::usage("should not build"))
    })
    .unwrap_err();
    assert!(err.to_string().contains("dsh does not accept"));

    let err = any_a2a::cli::run_agent_for_test("omp", &common, &["subcommand".into()], |_, _| {
        Err(any_a2a::cli::CliError::usage("should not build"))
    })
    .unwrap_err();
    assert!(err.to_string().contains("omp subcommands"));
}

fn invalid_host_command(mut command: Command, dir: &std::path::Path) -> Command {
    use any_a2a::cli::CommonArgs;
    let set = |c: &mut CommonArgs| {
        c.cwd = Some(dir.to_string_lossy().into_owned());
        c.host = Some("256.256.256.256".into());
        c.executable = Some("definitely-not-a-real-binary-xyz".into());
        c.port = Some(9000);
        c.quiet = true;
    };
    match &mut command {
        Command::Pi(a) => set(&mut a.common),
        Command::Codex(a) => set(&mut a.common),
        Command::Claude(a) => set(&mut a.common),
        Command::Antigravity(a) => set(&mut a.common),
        Command::Omp(a) => set(&mut a.common),
        Command::Openclaw(a) => set(&mut a.common),
        Command::Dsh(a) => set(&mut a.common),
        Command::Serve(_) => {}
    }
    command
}

#[test]
fn every_agent_subcommand_builds_agent_then_fails_on_invalid_host() {
    let dir = tempfile::tempdir().unwrap();
    for sub in [
        "pi",
        "codex",
        "claude",
        "antigravity",
        "omp",
        "openclaw",
        "dsh",
    ] {
        let mut full = vec!["any-a2a", sub];
        let cli = Cli::try_parse_from(full.split_off(0)).unwrap();
        let command = invalid_host_command(cli.command, dir.path());
        let err = run_command(command, &[]).unwrap_err();
        assert_eq!(err.exit_code(), 1, "{sub}: {err}");
        assert!(err.to_string().contains("cannot bind"), "{sub}: {err}");
    }
}

#[test]
fn serve_config_runs_every_adapter_type_until_bind_fails() {
    let dir = tempfile::tempdir().unwrap();
    let configs = [
        "type = \"claude\"\nexecutable = \"claude\"\nimage_input = true",
        "type = \"codex\"\nexecutable = \"codex\"",
        "type = \"antigravity\"\nexecutable = \"agy\"",
        "type = \"pi\"\nexecutable = \"pi\"",
        "type = \"omp\"\nexecutable = \"omp\"",
        "type = \"openclaw\"\nexecutable = \"openclaw\"",
        "type = \"dsh-headless\"\nexecutable = \"dsh\"",
        "type = \"n8n\"\nwebhook_url = \"http://127.0.0.1:1/x\"",
        "type = \"ollama\"\nbase_url = \"http://127.0.0.1:1\"",
        "type = \"command\"\nexecutable = \"cat\"",
    ];
    for (i, adapter) in configs.iter().enumerate() {
        let path = dir.path().join(format!("config-{i}.toml"));
        let body = format!(
            "[server]\nhost = \"256.256.256.256\"\nport = 9000\nverbosity = \"quiet\"\n\n[agent]\nname = \"A\"\ndescription = \"D\"\nworking_dir = {:?}\n\n[adapter]\n{adapter}\n",
            dir.path().to_string_lossy()
        );
        std::fs::write(&path, body).unwrap();
        let err = run(vec![
            "serve".into(),
            "--config".into(),
            path.to_string_lossy().into_owned(),
        ])
        .unwrap_err();
        assert_eq!(err.exit_code(), 1, "{adapter}: {err}");
        assert!(err.to_string().contains("cannot bind"), "{adapter}: {err}");
    }
}

#[test]
fn pi_and_omp_env_command_overrides_are_used() {
    let dir = tempfile::tempdir().unwrap();
    let cli = Cli::try_parse_from([
        "any-a2a",
        "pi",
        "--host",
        "256.256.256.256",
        "--cwd",
        dir.path().to_str().unwrap(),
        "--quiet",
    ])
    .unwrap();
    let err = run_command(cli.command, &["--no-extensions".into()]).unwrap_err();
    assert!(err.to_string().contains("cannot bind"), "{err}");
    let cli = Cli::try_parse_from([
        "any-a2a",
        "omp",
        "--host",
        "256.256.256.256",
        "--cwd",
        dir.path().to_str().unwrap(),
        "--quiet",
    ])
    .unwrap();
    let err = run_command(cli.command, &[]).unwrap_err();
    assert!(err.to_string().contains("cannot bind"), "{err}");
}

#[test]
fn serve_config_cli_overrides_apply() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        format!(
            "[server]\nhost = \"127.0.0.1\"\nport = 9000\n\n[agent]\nworking_dir = {:?}\n\n[adapter]\ntype = \"command\"\nexecutable = \"cat\"\n",
            dir.path().to_string_lossy()
        ),
    )
    .unwrap();
    let err = run(vec![
        "serve".into(),
        "--config".into(),
        path.to_string_lossy().into_owned(),
        "--host".into(),
        "256.256.256.256".into(),
        "--name".into(),
        "Override".into(),
        "--quiet".into(),
    ])
    .unwrap_err();
    assert!(err.to_string().contains("cannot bind"), "{err}");
}
