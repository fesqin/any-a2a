use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde_json::Value;

use crate::adapters;
use crate::config::{
    AdapterConfig, AgentSection, Config, Overrides, ServerSection, SkillConfig,
    validate_adapter_config,
};
use crate::display::Verbosity;
use crate::server::{self, ServerConfig};

/// CLI error with an exit code.
#[derive(Debug)]
pub struct CliError {
    message: String,
    code: u8,
}

impl CliError {
    pub fn usage(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: 2,
        }
    }

    fn runtime(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: 1,
        }
    }

    pub fn exit_code(&self) -> u8 {
        self.code
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}

#[derive(Debug, Parser)]
#[command(
    name = "any-a2a",
    version,
    about = "Expose a supported local agent as an A2A server.",
    after_help = "For CLI-backed agents, pass native options after '--'."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the agent defined in a TOML configuration file.
    Serve(ServeArgs),
    /// Serve Pi over its JSONL RPC mode.
    Pi(PiArgs),
    /// Serve the OpenAI Codex CLI.
    Codex(CodexArgs),
    /// Serve Claude Code.
    Claude(ClaudeArgs),
    /// Serve Google Antigravity (agy).
    Antigravity(AntigravityArgs),
    /// Serve omp over its JSONL RPC mode.
    Omp(OmpArgs),
    /// Serve OpenClaw.
    Openclaw(OpenClawArgs),
    /// Serve DeepSeek Harness in headless profile mode.
    Dsh(DshArgs),
}

#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Path to the TOML configuration file.
    #[arg(long)]
    pub config: PathBuf,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args, Clone)]
pub struct CommonArgs {
    /// Working directory for the agent.
    #[arg(long)]
    pub cwd: Option<String>,
    /// Bind host.
    #[arg(long)]
    pub host: Option<String>,
    /// Bind port.
    #[arg(long, value_parser = parse_port)]
    pub port: Option<u16>,
    /// Bearer token (overrides A2A_AUTH_TOKEN).
    #[arg(long)]
    pub auth_token: Option<String>,
    #[arg(long, overrides_with = "no_push_notifications")]
    pub push_notifications: bool,
    #[arg(long)]
    pub no_push_notifications: bool,
    #[arg(long, overrides_with = "no_allow_private_push_urls")]
    pub allow_private_push_urls: bool,
    #[arg(long)]
    pub no_allow_private_push_urls: bool,
    #[arg(long)]
    pub expose_error_details: bool,
    /// Per-run timeout in seconds.
    #[arg(long, value_parser = parse_positive_float)]
    pub timeout: Option<f64>,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub description: Option<String>,
    /// Skill as a JSON object (repeatable).
    #[arg(long = "skill", value_parser = parse_skill)]
    pub skills: Vec<SkillConfig>,
    #[arg(long)]
    pub log_level: Option<String>,
    #[arg(short, long, conflicts_with_all = ["verbose", "debug"])]
    pub quiet: bool,
    #[arg(short, long, conflicts_with_all = ["quiet", "debug"])]
    pub verbose: bool,
    #[arg(long, conflicts_with_all = ["quiet", "verbose"])]
    pub debug: bool,
    #[arg(long)]
    pub executable: Option<String>,
}

#[derive(Debug, Args, Clone)]
pub struct ImageArgs {
    #[arg(long)]
    pub image_input: bool,
    #[arg(long = "image-mime-type")]
    pub image_mime_types: Vec<String>,
}

#[derive(Debug, Args)]
pub struct PiArgs {
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(flatten)]
    pub image: ImageArgs,
    #[arg(long)]
    pub session_id: Option<String>,
    #[arg(long)]
    pub session_dir: Option<String>,
}

#[derive(Debug, Args)]
pub struct CodexArgs {
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(flatten)]
    pub image: ImageArgs,
}

#[derive(Debug, Args)]
pub struct ClaudeArgs {
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(flatten)]
    pub image: ImageArgs,
}

#[derive(Debug, Args)]
pub struct AntigravityArgs {
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct OmpArgs {
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(flatten)]
    pub image: ImageArgs,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long, value_enum)]
    pub approval_mode: Option<ApprovalMode>,
    #[arg(long)]
    pub session_dir: Option<String>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ApprovalMode {
    #[value(name = "always-ask")]
    AlwaysAsk,
    #[value(name = "always-ask-cached")]
    AlwaysAskCached,
    Write,
    Yolo,
}

impl ApprovalMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::AlwaysAsk => "always-ask",
            Self::AlwaysAskCached => "always-ask-cached",
            Self::Write => "write",
            Self::Yolo => "yolo",
        }
    }
}

#[derive(Debug, Args)]
pub struct OpenClawArgs {
    #[command(flatten)]
    pub common: CommonArgs,
    #[arg(long)]
    pub session_id: Option<String>,
    #[arg(long)]
    pub agent_id: Option<String>,
    #[arg(long, default_value = "low")]
    pub thinking: String,
    #[arg(long)]
    pub media_output: bool,
}

#[derive(Debug, Args)]
pub struct DshArgs {
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(flatten)]
    pub image: ImageArgs,
    #[arg(long, default_value = "headless")]
    pub profile: String,
    #[arg(long)]
    pub provider: Option<String>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub reasoning_effort: Option<String>,
    #[arg(long)]
    pub max_tokens: Option<u32>,
    #[arg(long)]
    pub dsh_home: Option<String>,
    #[arg(long)]
    pub startup_timeout: Option<f64>,
}

fn parse_port(value: &str) -> Result<u16, String> {
    let port: u32 = value
        .parse()
        .map_err(|_| "port must be between 1 and 65535".to_owned())?;
    if !(1..=65535).contains(&port) {
        return Err("port must be between 1 and 65535".to_owned());
    }
    Ok(port as u16)
}

fn parse_positive_float(value: &str) -> Result<f64, String> {
    let parsed: f64 = value
        .parse()
        .map_err(|_| "value must be a number".to_owned())?;
    if !(parsed.is_finite() && parsed > 0.0) {
        return Err("value must be greater than zero".to_owned());
    }
    Ok(parsed)
}

fn parse_skill(value: &str) -> Result<SkillConfig, String> {
    let parsed: Value =
        serde_json::from_str(value).map_err(|e| format!("--skill must be a JSON object: {e}"))?;
    let Some(map) = parsed.as_object() else {
        return Err("--skill must be a JSON object".to_owned());
    };
    let known = ["id", "name", "description", "tags", "examples"];
    let unknown: Vec<&str> = map
        .keys()
        .map(String::as_str)
        .filter(|k| !known.contains(k))
        .collect();
    if !unknown.is_empty() {
        let mut sorted = unknown.clone();
        sorted.sort_unstable();
        return Err(format!("--skill has unknown keys: {}", sorted.join(", ")));
    }
    let field = |key: &str| -> Result<String, String> {
        match map.get(key) {
            Some(Value::String(s)) if !s.is_empty() => Ok(s.clone()),
            _ => Err(format!("--skill needs a non-empty string {key:?}")),
        }
    };
    let id = field("id")?;
    let name = field("name")?;
    let description = field("description")?;
    let tags = match map.get("tags") {
        Some(Value::Array(items))
            if !items.is_empty()
                && items
                    .iter()
                    .all(|t| t.as_str().is_some_and(|s| !s.is_empty())) =>
        {
            items
                .iter()
                .map(|t| t.as_str().unwrap().to_owned())
                .collect()
        }
        _ => return Err("--skill needs 'tags': a non-empty list of non-empty strings".to_owned()),
    };
    let examples = match map.get("examples") {
        None => Vec::new(),
        Some(Value::Array(items)) if items.iter().all(Value::is_string) => items
            .iter()
            .map(|e| e.as_str().unwrap().to_owned())
            .collect(),
        _ => return Err("--skill 'examples' must be a list of strings".to_owned()),
    };
    Ok(SkillConfig {
        id,
        name,
        description,
        tags,
        examples,
    })
}

fn split_agent_args(argv: Vec<String>) -> (Vec<String>, Vec<String>) {
    match argv.iter().position(|a| a == "--") {
        Some(index) => {
            let mut rest = argv.clone();
            let tail = rest.split_off(index + 1);
            rest.pop();
            (rest, tail)
        }
        None => (argv, Vec::new()),
    }
}

const PI_MANAGED: &[&str] = &[
    "--mode",
    "--print",
    "-p",
    "--continue",
    "-c",
    "--resume",
    "-r",
    "--session",
    "--session-id",
    "--session-dir",
    "--fork",
    "--no-session",
];
const CODEX_MANAGED: &[&str] = &[
    "--json",
    "--output-last-message",
    "-o",
    "--ephemeral",
    "--cd",
    "-C",
];
const CLAUDE_MANAGED: &[&str] = &[
    "--print",
    "-p",
    "--output-format",
    "--resume",
    "--continue",
    "-c",
    "--session-id",
    "--disallowedTools",
];
const ANTIGRAVITY_MANAGED: &[&str] = &[
    "--print",
    "--prompt",
    "-p",
    "--output-format",
    "--input-format",
    "--conversation",
    "--continue",
    "-c",
    "--disable-slash-commands",
];
const OMP_MANAGED: &[&str] = &[
    "--mode",
    "--print",
    "-p",
    "--continue",
    "-c",
    "--resume",
    "-r",
    "--session",
    "--session-id",
    "--fork",
    "--restore",
    "--session-dir",
    "--no-session",
    "--goal",
    "--export",
    "--alias",
    "--from-claude",
    "--from-codex",
    "--cwd",
    "--model",
    "--provider",
    "--approval-mode",
    "--max-time",
    "--auto-approve",
    "--yolo",
];
const OPENCLAW_MANAGED: &[&str] = &[
    "--local",
    "--message",
    "-m",
    "--message-file",
    "--json",
    "--session-id",
    "--thinking",
    "--agent",
];
const GLUED_SHORT_AGENTS: &[&str] = &["codex", "claude", "antigravity", "openclaw"];

fn managed_options(agent: &str) -> &'static [&'static str] {
    match agent {
        "pi" => PI_MANAGED,
        "codex" => CODEX_MANAGED,
        "claude" => CLAUDE_MANAGED,
        "antigravity" => ANTIGRAVITY_MANAGED,
        "omp" => OMP_MANAGED,
        "openclaw" => OPENCLAW_MANAGED,
        _ => &[],
    }
}

fn validate_agent_args(agent: &str, agent_args: &[String]) -> Result<(), String> {
    if agent == "dsh" && !agent_args.is_empty() {
        return Err(
            "dsh does not accept native options after '--'; use the dsh options instead".to_owned(),
        );
    }
    if agent_args.iter().any(|a| a == "--") {
        return Err(format!(
            "{agent} options after '--' cannot contain another '--'"
        ));
    }
    let managed = managed_options(agent);
    let glued = GLUED_SHORT_AGENTS.contains(&agent);
    for value in agent_args {
        let option_name = value.split('=').next().unwrap_or(value);
        let matched = if managed.contains(&option_name) {
            Some(option_name.to_owned())
        } else if glued {
            managed
                .iter()
                .find(|m| m.len() == 2 && m.starts_with('-') && value.starts_with(**m))
                .map(|m| (*m).to_owned())
        } else {
            None
        };
        if let Some(option) = matched {
            return Err(format!(
                "{agent} option {option:?} is managed by a2a-adapter and cannot be passed after '--'"
            ));
        }
    }
    if agent == "codex" && agent_args.iter().any(|v| v == "resume" || v == "review") {
        return Err("Codex subcommands are managed by a2a-adapter".to_owned());
    }
    if agent == "omp" && agent_args.first().is_some_and(|v| !v.starts_with('-')) {
        return Err("omp subcommands are managed by a2a-adapter".to_owned());
    }
    Ok(())
}

fn product_name(agent: &str) -> &'static str {
    match agent {
        "pi" => "Pi",
        "codex" => "Codex",
        "claude" => "Claude Code",
        "antigravity" => "Antigravity",
        "omp" => "omp",
        "openclaw" => "OpenClaw",
        "dsh" => "DeepSeek Harness",
        _ => "Agent",
    }
}

fn default_identity(
    agent: &str,
    working_dir: &std::path::Path,
    name: Option<&str>,
    description: Option<&str>,
) -> (String, String) {
    let product = product_name(agent);
    let folder = working_dir
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = name
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if folder.is_empty() {
                product.to_owned()
            } else {
                format!("{product} ({folder})")
            }
        });
    let description = description
        .filter(|d| !d.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if folder.is_empty() {
                format!("{product} agent")
            } else {
                format!("{product} agent working in {folder}")
            }
        });
    (name, description)
}

fn common_overrides(common: &CommonArgs) -> Overrides {
    let verbosity = if common.quiet {
        Some(Verbosity::Quiet)
    } else if common.verbose {
        Some(Verbosity::Verbose)
    } else if common.debug {
        Some(Verbosity::Debug)
    } else {
        None
    };
    Overrides {
        cwd: common.cwd.clone(),
        host: common.host.clone(),
        port: common.port,
        timeout: common.timeout,
        auth_token: common.auth_token.clone(),
        push_notifications: if common.push_notifications {
            Some(true)
        } else if common.no_push_notifications {
            Some(false)
        } else {
            None
        },
        allow_private_push_urls: if common.allow_private_push_urls {
            Some(true)
        } else if common.no_allow_private_push_urls {
            Some(false)
        } else {
            None
        },
        expose_error_details: if common.expose_error_details {
            Some(true)
        } else {
            None
        },
        log_level: common.log_level.clone(),
        verbosity,
        name: common.name.clone(),
        description: common.description.clone(),
        skills: if common.skills.is_empty() {
            None
        } else {
            Some(common.skills.clone())
        },
        executable: common.executable.clone(),
    }
}

fn image_args(image: &ImageArgs) -> (bool, Option<Vec<String>>) {
    let mimes = if image.image_mime_types.is_empty() {
        None
    } else {
        Some(image.image_mime_types.clone())
    };
    (image.image_input, mimes)
}

fn env_command(
    var: &str,
    default: &str,
    executable: Option<&str>,
) -> Result<Vec<String>, CliError> {
    if let Some(exe) = executable {
        return Ok(vec![exe.to_owned()]);
    }
    let raw = std::env::var(var).unwrap_or_else(|_| default.to_owned());
    let parts = split_shell_words(&raw).map_err(CliError::usage)?;
    if parts.is_empty() {
        return Err(CliError::usage(format!("{var} must not be empty")));
    }
    Ok(parts)
}

fn split_shell_words(input: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else {
                    current.push(c);
                }
            }
            None => match c {
                '\'' | '"' => quote = Some(c),
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if !current.is_empty() {
                        words.push(std::mem::take(&mut current));
                    }
                }
                c => current.push(c),
            },
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    Ok(words)
}

pub fn run<I, T>(args: I) -> Result<(), CliError>
where
    I: IntoIterator<Item = T>,
    T: Into<String> + Clone,
{
    let raw: Vec<String> = args.into_iter().map(Into::into).collect();
    let (wrapper, agent_args) = split_agent_args(raw);
    let mut full = vec!["any-a2a".to_owned()];
    full.extend(wrapper);
    let cli = Cli::try_parse_from(full).map_err(|e| match e.kind() {
        clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion => {
            print!("{e}");
            std::process::exit(0);
        }
        _ => CliError::usage(e.to_string().trim().to_owned()),
    })?;

    run_command(cli.command, &agent_args)
}

/// Build and run the adapter described by a parsed command.
pub fn run_command(command: Command, agent_args: &[String]) -> Result<(), CliError> {
    match command {
        Command::Serve(args) => run_serve(args),
        Command::Pi(args) => run_agent(
            "pi",
            &args.common,
            Some(&args.image),
            agent_args,
            |overrides, _working_dir| {
                let (image_input, image_mime_types) = image_args(&args.image);
                let command = env_command("A2A_PI_COMMAND", "pi", overrides.executable.as_deref())?;
                let mut argv = command;
                argv.extend(agent_args.to_vec());
                Ok(AdapterConfig::Pi {
                    executable: argv.first().cloned(),
                    args: argv.into_iter().skip(1).collect(),
                    env: Default::default(),
                    timeout: None,
                    session_id: args
                        .session_id
                        .clone()
                        .unwrap_or_else(|| "a2a-pi-agent".to_owned()),
                    session_dir: args.session_dir.clone(),
                    model: None,
                    model_provider: "pi".to_owned(),
                    startup_timeout: 30.0,
                    cancel_grace_timeout: 10.0,
                    enforce_single_context: true,
                    image_input,
                    image_mime_types,
                })
            },
        ),
        Command::Codex(args) => run_agent(
            "codex",
            &args.common,
            Some(&args.image),
            agent_args,
            |overrides, _| {
                let (image_input, image_mime_types) = image_args(&args.image);
                Ok(AdapterConfig::Codex {
                    executable: Some(
                        overrides
                            .executable
                            .clone()
                            .unwrap_or_else(|| "codex".to_owned()),
                    ),
                    args: agent_args.to_vec(),
                    env: Default::default(),
                    timeout: None,
                    bypass_approvals: None,
                    skip_git_check: None,
                    session_store_path: None,
                    image_input,
                    image_mime_types,
                })
            },
        ),
        Command::Claude(args) => run_agent(
            "claude",
            &args.common,
            Some(&args.image),
            agent_args,
            |overrides, _| {
                let (image_input, image_mime_types) = image_args(&args.image);
                Ok(AdapterConfig::Claude {
                    executable: Some(
                        overrides
                            .executable
                            .clone()
                            .unwrap_or_else(|| "claude".to_owned()),
                    ),
                    args: agent_args.to_vec(),
                    env: Default::default(),
                    timeout: None,
                    skip_permissions: None,
                    session_store_path: None,
                    image_input,
                    image_mime_types,
                })
            },
        ),
        Command::Antigravity(args) => run_agent(
            "antigravity",
            &args.common,
            None,
            agent_args,
            |overrides, _| {
                Ok(AdapterConfig::Antigravity {
                    executable: Some(
                        overrides
                            .executable
                            .clone()
                            .unwrap_or_else(|| "agy".to_owned()),
                    ),
                    args: agent_args.to_vec(),
                    env: Default::default(),
                    timeout: None,
                    skip_permissions: None,
                    session_store_path: None,
                })
            },
        ),
        Command::Omp(args) => run_agent(
            "omp",
            &args.common,
            Some(&args.image),
            agent_args,
            |overrides, _| {
                let (image_input, image_mime_types) = image_args(&args.image);
                let command =
                    env_command("A2A_OMP_COMMAND", "omp", overrides.executable.as_deref())?;
                let mut argv = command;
                argv.extend(agent_args.to_vec());
                Ok(AdapterConfig::Omp {
                    executable: argv.first().cloned(),
                    args: argv.into_iter().skip(1).collect(),
                    env: Default::default(),
                    timeout: None,
                    model: args.model.clone(),
                    approval_mode: args.approval_mode.map(|m| m.as_str().to_owned()),
                    session_dir: args.session_dir.clone(),
                    startup_timeout: 30.0,
                    cancel_grace_timeout: 10.0,
                    enforce_single_context: true,
                    image_input,
                    image_mime_types,
                })
            },
        ),
        Command::Openclaw(args) => run_agent(
            "openclaw",
            &args.common,
            None,
            agent_args,
            |overrides, _| {
                Ok(AdapterConfig::Openclaw {
                    executable: Some(
                        overrides
                            .executable
                            .clone()
                            .unwrap_or_else(|| "openclaw".to_owned()),
                    ),
                    args: agent_args.to_vec(),
                    env: Default::default(),
                    timeout: None,
                    session_id: args.session_id.clone(),
                    agent_id: args.agent_id.clone(),
                    thinking: args.thinking.clone(),
                    media_output: args.media_output,
                })
            },
        ),
        Command::Dsh(args) => run_agent("dsh", &args.common, None, agent_args, |overrides, _| {
            Ok(AdapterConfig::DshHeadless {
                executable: Some(
                    overrides
                        .executable
                        .clone()
                        .unwrap_or_else(|| "dsh".to_owned()),
                ),
                args: agent_args.to_vec(),
                env: Default::default(),
                timeout: None,
                dsh_home: args.dsh_home.clone(),
                profile: args.profile.clone(),
            })
        }),
    }
}

fn run_agent<F>(
    agent: &str,
    common: &CommonArgs,
    _image: Option<&ImageArgs>,
    agent_args: &[String],
    build_adapter: F,
) -> Result<(), CliError>
where
    F: FnOnce(&Overrides, &std::path::Path) -> Result<AdapterConfig, CliError>,
{
    validate_agent_args(agent, agent_args).map_err(CliError::usage)?;
    let overrides = common_overrides(common);
    let cwd_raw = overrides.cwd.clone().unwrap_or_else(|| ".".to_owned());
    let working_dir = crate::config::resolve_working_dir(&cwd_raw).map_err(CliError::usage)?;
    let (name, description) = default_identity(
        agent,
        &working_dir,
        common.name.as_deref(),
        common.description.as_deref(),
    );
    let skills = if common.skills.is_empty() {
        vec![SkillConfig {
            id: agent.to_owned(),
            name: name.clone(),
            description: description.clone(),
            tags: vec![agent.to_owned()],
            examples: Vec::new(),
        }]
    } else {
        common.skills.clone()
    };
    let adapter = build_adapter(&overrides, &working_dir)?;
    validate_adapter_config(&adapter).map_err(CliError::usage)?;
    let config = Config {
        server: ServerSection {
            host: None,
            port: None,
            timeout: None,
            auth_token: None,
            auth_token_env: None,
            push_notifications: None,
            allow_private_push_urls: None,
            expose_error_details: None,
            log_level: None,
            verbosity: None,
            allowed_hosts: Vec::new(),
        },
        agent: AgentSection {
            name: Some(name),
            description: Some(description),
            working_dir: Some(working_dir.to_string_lossy().into_owned()),
            skills,
        },
        adapter,
    };
    let mut overrides = overrides;
    overrides.cwd = Some(working_dir.to_string_lossy().into_owned());
    run_with_config(&config, &overrides)
}

fn run_serve(args: ServeArgs) -> Result<(), CliError> {
    let config = Config::load(&args.config).map_err(CliError::usage)?;
    validate_adapter_config(&config.adapter).map_err(CliError::usage)?;
    let overrides = common_overrides(&args.common);
    run_with_config(&config, &overrides)
}

fn run_with_config(config: &Config, overrides: &Overrides) -> Result<(), CliError> {
    let (server_settings, agent_settings) = config.resolve(overrides).map_err(CliError::usage)?;
    let secret_vars = vec![
        server_settings.auth_token_env.clone(),
        "A2A_AUTH_TOKEN".to_owned(),
    ];
    let agent = adapters::build_agent(
        &config.adapter,
        &agent_settings.working_dir,
        server_settings.timeout,
        &secret_vars,
    )
    .map_err(CliError::usage)?;
    let server_config = ServerConfig {
        host: server_settings.host,
        port: server_settings.port,
        timeout: server_settings.timeout,
        auth_token: server_settings.auth_token,
        push_notifications: server_settings.push_notifications,
        allow_private_push_urls: server_settings.allow_private_push_urls,
        expose_error_details: server_settings.expose_error_details,
        log_level: server_settings.log_level,
        verbosity: server_settings.verbosity,
        name: agent_settings.name,
        description: agent_settings.description,
        skills: agent_settings.skills,
        auth_token_env: server_settings.auth_token_env,
        allowed_hosts: server_settings.allowed_hosts,
    };
    init_logging(&server_config.log_level);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| CliError::runtime(format!("cannot start runtime: {e}")))?;
    runtime.block_on(async move {
        server::serve(agent, server_config)
            .await
            .map_err(|e| CliError::runtime(e.to_string()))
    })
}

fn init_logging(level: &str) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level.to_ascii_lowercase()));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}

/// Run the CLI in-process with a prebuilt server config, used by tests.
pub fn run_agent_for_test(
    agent: &str,
    common: &CommonArgs,
    agent_args: &[String],
    build_adapter: impl FnOnce(&Overrides, &std::path::Path) -> Result<AdapterConfig, CliError>,
) -> Result<(), CliError> {
    run_agent(agent, common, None, agent_args, build_adapter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_args_override_helpers_cover_branches() {
        let common = CommonArgs {
            cwd: None,
            host: None,
            port: None,
            auth_token: Some("tok".into()),
            push_notifications: false,
            no_push_notifications: true,
            allow_private_push_urls: false,
            no_allow_private_push_urls: true,
            expose_error_details: false,
            timeout: None,
            name: None,
            description: None,
            skills: vec![SkillConfig {
                id: "a".into(),
                name: "A".into(),
                description: "D".into(),
                tags: vec!["t".into()],
                examples: vec![],
            }],
            log_level: None,
            quiet: false,
            verbose: true,
            debug: false,
            executable: None,
        };
        let o = common_overrides(&common);
        assert_eq!(o.push_notifications, Some(false));
        assert_eq!(o.allow_private_push_urls, Some(false));
        assert_eq!(o.verbosity, Some(Verbosity::Verbose));
        assert!(o.skills.is_some());
        let mut common2 = common.clone();
        common2.verbose = false;
        common2.debug = true;
        assert_eq!(common_overrides(&common2).verbosity, Some(Verbosity::Debug));
        let mut common3 = common.clone();
        common3.verbose = false;
        common3.quiet = true;
        assert_eq!(common_overrides(&common3).verbosity, Some(Verbosity::Quiet));
        assert_eq!(
            image_args(&ImageArgs {
                image_input: true,
                image_mime_types: vec![]
            }),
            (true, None)
        );
        let (name, desc) = default_identity("dsh", std::path::Path::new("/"), None, None);
        assert_eq!(name, "DeepSeek Harness");
        assert_eq!(desc, "DeepSeek Harness agent");
        assert_eq!(product_name("other"), "Agent");
    }

    #[test]
    fn validate_agent_args_edge_cases() {
        assert!(validate_agent_args("pi", &[]).is_ok());
        assert!(validate_agent_args("codex", &["--model".into(), "review".into()]).is_err());
        assert!(validate_agent_args("omp", &["--foo".into(), "x".into()]).is_ok());
        assert!(validate_agent_args("omp", &["--model".into()]).is_err());
        assert!(validate_agent_args("openclaw", &["-mfoo".into()]).is_err());
        assert!(validate_agent_args("dsh", &[]).is_ok());
        assert!(validate_agent_args("antigravity", &["-pfoo".into()]).is_err());
        assert!(validate_agent_args("claude", &["--foo=bar".into()]).is_ok());
    }

    #[test]
    fn splits_shell_words_and_env_command() {
        assert_eq!(split_shell_words("a b").unwrap(), vec!["a", "b"]);
        assert_eq!(
            split_shell_words("'a b' \"c d\" e\\ f").unwrap(),
            vec!["a b", "c d", "e f"]
        );
        assert_eq!(split_shell_words("  ").unwrap(), Vec::<String>::new());
        assert_eq!(
            env_command("A2A_TEST_CMD_UNSET_VAR", "pi --flag", None).unwrap(),
            vec!["pi", "--flag"]
        );
        assert_eq!(
            env_command("A2A_TEST_CMD_UNSET_VAR", "pi", Some("custom")).unwrap(),
            vec!["custom"]
        );
        assert!(
            env_command("A2A_TEST_CMD_EMPTY", "", None)
                .unwrap_err()
                .to_string()
                .contains("must not be empty")
        );
    }

    #[test]
    fn splits_first_double_dash() {
        let (a, b) = split_agent_args(vec![
            "claude".into(),
            "--port".into(),
            "1".into(),
            "--".into(),
            "--flag".into(),
        ]);
        assert_eq!(a, vec!["claude", "--port", "1"]);
        assert_eq!(b, vec!["--flag"]);
    }

    #[test]
    fn validates_managed_options() {
        assert!(validate_agent_args("claude", &["--model".into()]).is_ok());
        assert!(validate_agent_args("claude", &["--output-format=json".into()]).is_err());
        assert!(validate_agent_args("claude", &["-pfoo".into()]).is_err());
        assert!(validate_agent_args("pi", &["-pfoo".into()]).is_ok());
        assert!(validate_agent_args("codex", &["resume".into()]).is_err());
        assert!(validate_agent_args("omp", &["acp".into()]).is_err());
        assert!(validate_agent_args("omp", &["--foo".into(), "bar".into()]).is_ok());
        assert!(validate_agent_args("dsh", &["--x".into()]).is_err());
        assert!(validate_agent_args("claude", &["--".into()]).is_err());
    }

    #[test]
    fn parses_skill_json() {
        let skill =
            parse_skill(r#"{"id":"a","name":"A","description":"D","tags":["t"],"examples":["e"]}"#)
                .unwrap();
        assert_eq!(skill.id, "a");
        assert!(parse_skill(r#"{"id":"a","name":"A","description":"D","tags":[]}"#).is_err());
        assert!(
            parse_skill(r#"{"id":"a","name":"A","description":"D","tags":["t"],"extra":1}"#)
                .unwrap_err()
                .contains("unknown keys")
        );
        assert!(parse_skill("[]").is_err());
    }

    #[test]
    fn parses_numbers() {
        assert_eq!(parse_port("9000").unwrap(), 9000);
        assert_eq!(
            parse_port("0").unwrap_err(),
            "port must be between 1 and 65535"
        );
        assert_eq!(
            parse_positive_float("0").unwrap_err(),
            "value must be greater than zero"
        );
        assert_eq!(parse_positive_float("2.5").unwrap(), 2.5);
    }

    #[test]
    fn default_identity_matches_product_folder() {
        let dir = std::path::Path::new("/tmp/myproj");
        assert_eq!(
            default_identity("claude", dir, None, None),
            (
                "Claude Code (myproj)".into(),
                "Claude Code agent working in myproj".into()
            )
        );
        assert_eq!(
            default_identity("pi", dir, Some("N"), Some("D")),
            ("N".into(), "D".into())
        );
    }
}
