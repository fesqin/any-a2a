use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::display::Verbosity;
use crate::image_input::ImageInputPolicy;

pub const DEFAULT_HOST: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 9000;
pub const DEFAULT_TIMEOUT: f64 = 600.0;
pub const DEFAULT_AUTH_TOKEN_ENV: &str = "A2A_AUTH_TOKEN";
pub const DEFAULT_LOG_LEVEL: &str = "warning";

/// Complete configuration file schema.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub server: ServerSection,
    #[serde(default)]
    pub agent: AgentSection,
    pub adapter: AdapterConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[derive(Default)]
pub struct ServerSection {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub timeout: Option<f64>,
    pub auth_token: Option<String>,
    pub auth_token_env: Option<String>,
    pub push_notifications: Option<bool>,
    pub allow_private_push_urls: Option<bool>,
    pub expose_error_details: Option<bool>,
    pub log_level: Option<String>,
    pub verbosity: Option<String>,
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSection {
    pub name: Option<String>,
    pub description: Option<String>,
    pub working_dir: Option<String>,
    #[serde(default)]
    pub skills: Vec<SkillConfig>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SkillConfig {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub examples: Vec<String>,
}

fn default_pi_session_id() -> String {
    "a2a-pi-agent".to_owned()
}

fn default_openclaw_thinking() -> String {
    "low".to_owned()
}

fn default_dsh_profile() -> String {
    "headless".to_owned()
}

fn default_message_field() -> String {
    "message".to_owned()
}

fn default_n8n_retries() -> u32 {
    2
}

fn default_n8n_backoff() -> f64 {
    0.25
}

fn default_n8n_file_field() -> String {
    "files".to_owned()
}

fn default_n8n_image_field() -> String {
    "images".to_owned()
}

fn default_n8n_max_file_bytes() -> usize {
    10 * 1024 * 1024
}

fn default_true() -> bool {
    true
}

fn default_ollama_model() -> String {
    "llama3.2".to_owned()
}

fn default_ollama_base_url() -> String {
    "http://localhost:11434".to_owned()
}

fn default_startup_timeout() -> f64 {
    30.0
}

fn default_cancel_grace_timeout() -> f64 {
    10.0
}

fn default_pi_model_provider() -> String {
    "pi".to_owned()
}

/// Adapter configuration, tagged by `type`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum AdapterConfig {
    Claude {
        #[serde(default)]
        executable: Option<String>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        timeout: Option<f64>,
        #[serde(default)]
        skip_permissions: Option<bool>,
        #[serde(default)]
        session_store_path: Option<String>,
        #[serde(default)]
        image_input: bool,
        #[serde(default)]
        image_mime_types: Option<Vec<String>>,
    },
    Codex {
        #[serde(default)]
        executable: Option<String>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        timeout: Option<f64>,
        #[serde(default)]
        bypass_approvals: Option<bool>,
        #[serde(default)]
        skip_git_check: Option<bool>,
        #[serde(default)]
        session_store_path: Option<String>,
        #[serde(default)]
        image_input: bool,
        #[serde(default)]
        image_mime_types: Option<Vec<String>>,
    },
    Antigravity {
        #[serde(default)]
        executable: Option<String>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        timeout: Option<f64>,
        #[serde(default)]
        skip_permissions: Option<bool>,
        #[serde(default)]
        session_store_path: Option<String>,
    },
    Pi {
        #[serde(default)]
        executable: Option<String>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        timeout: Option<f64>,
        #[serde(default = "default_pi_session_id")]
        session_id: String,
        #[serde(default)]
        session_dir: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default = "default_pi_model_provider")]
        model_provider: String,
        #[serde(default = "default_startup_timeout")]
        startup_timeout: f64,
        #[serde(default = "default_cancel_grace_timeout")]
        cancel_grace_timeout: f64,
        #[serde(default = "default_true")]
        enforce_single_context: bool,
        #[serde(default)]
        image_input: bool,
        #[serde(default)]
        image_mime_types: Option<Vec<String>>,
    },
    Omp {
        #[serde(default)]
        executable: Option<String>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        timeout: Option<f64>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        approval_mode: Option<String>,
        #[serde(default)]
        session_dir: Option<String>,
        #[serde(default = "default_startup_timeout")]
        startup_timeout: f64,
        #[serde(default = "default_cancel_grace_timeout")]
        cancel_grace_timeout: f64,
        #[serde(default = "default_true")]
        enforce_single_context: bool,
        #[serde(default)]
        image_input: bool,
        #[serde(default)]
        image_mime_types: Option<Vec<String>>,
    },
    Openclaw {
        #[serde(default)]
        executable: Option<String>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        timeout: Option<f64>,
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        agent_id: Option<String>,
        #[serde(default = "default_openclaw_thinking")]
        thinking: String,
        #[serde(default)]
        media_output: bool,
    },
    DshHeadless {
        #[serde(default)]
        executable: Option<String>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        timeout: Option<f64>,
        #[serde(default)]
        dsh_home: Option<String>,
        #[serde(default = "default_dsh_profile")]
        profile: String,
    },
    N8n {
        webhook_url: String,
        #[serde(default)]
        timeout: Option<f64>,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default = "default_n8n_retries")]
        max_retries: u32,
        #[serde(default = "default_n8n_backoff")]
        backoff: f64,
        #[serde(default)]
        retry_on_server_error: bool,
        #[serde(default)]
        payload_template: Option<serde_json::Value>,
        #[serde(default = "default_message_field")]
        message_field: String,
        #[serde(default = "default_true")]
        parse_json_input: bool,
        #[serde(default)]
        default_inputs: Option<serde_json::Value>,
        #[serde(default)]
        multimodal_mode: bool,
        #[serde(default = "default_n8n_file_field")]
        file_field: String,
        #[serde(default = "default_n8n_image_field")]
        image_field: String,
        #[serde(default = "default_true")]
        encode_files_base64: bool,
        #[serde(default)]
        fetch_file_urls: bool,
        #[serde(default = "default_n8n_max_file_bytes")]
        max_file_bytes: usize,
    },
    Ollama {
        #[serde(default = "default_ollama_model")]
        model: String,
        #[serde(default = "default_ollama_base_url")]
        base_url: String,
        #[serde(default)]
        system_prompt: Option<String>,
        #[serde(default)]
        temperature: Option<f64>,
        #[serde(default)]
        keep_alive: Option<String>,
        #[serde(default)]
        timeout: Option<f64>,
    },
    Command {
        executable: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        timeout: Option<f64>,
    },
}

/// CLI overrides applied on top of file/default values.
#[derive(Debug, Clone, Default)]
pub struct Overrides {
    pub cwd: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub timeout: Option<f64>,
    pub auth_token: Option<String>,
    pub push_notifications: Option<bool>,
    pub allow_private_push_urls: Option<bool>,
    pub expose_error_details: Option<bool>,
    pub log_level: Option<String>,
    pub verbosity: Option<Verbosity>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub skills: Option<Vec<SkillConfig>>,
    pub executable: Option<String>,
}

/// Validated, resolved server settings.
#[derive(Debug, Clone)]
pub struct ServerSettings {
    pub host: String,
    pub port: u16,
    pub timeout: f64,
    pub auth_token: Option<String>,
    pub auth_token_env: String,
    pub push_notifications: bool,
    pub allow_private_push_urls: bool,
    pub expose_error_details: bool,
    pub log_level: String,
    pub verbosity: Verbosity,
    pub allowed_hosts: Vec<String>,
}

/// Validated, resolved agent settings.
#[derive(Debug, Clone)]
pub struct AgentSettings {
    pub name: String,
    pub description: String,
    pub working_dir: std::path::PathBuf,
    pub skills: Vec<SkillConfig>,
}

impl Config {
    pub fn from_toml(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| format!("invalid configuration: {e}"))
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read configuration {}: {e}", path.display()))?;
        Self::from_toml(&text)
    }

    /// Validate the configuration and merge CLI overrides.
    pub fn resolve(
        &self,
        overrides: &Overrides,
    ) -> Result<(ServerSettings, AgentSettings), String> {
        let server = &self.server;
        let host = overrides
            .host
            .clone()
            .or_else(|| server.host.clone())
            .unwrap_or_else(|| DEFAULT_HOST.to_owned());
        if host.trim().is_empty() {
            return Err("server.host must not be empty".to_owned());
        }
        let port = overrides.port.or(server.port).unwrap_or(DEFAULT_PORT);
        let timeout = overrides
            .timeout
            .or(server.timeout)
            .unwrap_or(DEFAULT_TIMEOUT);
        if !(timeout.is_finite() && timeout > 0.0) {
            return Err("timeout must be greater than zero".to_owned());
        }
        let auth_token_env = server
            .auth_token_env
            .clone()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_AUTH_TOKEN_ENV.to_owned());

        let token = resolve_auth_token(
            overrides.auth_token.as_deref(),
            server.auth_token.as_deref(),
            &auth_token_env,
        )?;

        let log_level = overrides
            .log_level
            .clone()
            .or_else(|| server.log_level.clone())
            .unwrap_or_else(|| DEFAULT_LOG_LEVEL.to_owned());
        if log_level.trim().is_empty() {
            return Err("log_level must not be empty".to_owned());
        }
        let verbosity = match overrides.verbosity {
            Some(v) => v,
            None => match &server.verbosity {
                Some(v) => Verbosity::parse(v)?,
                None => Verbosity::Normal,
            },
        };

        let mut allowed_hosts = Vec::with_capacity(server.allowed_hosts.len());
        for raw in &server.allowed_hosts {
            let host = raw.trim();
            if host.is_empty() {
                return Err("server.allowed_hosts must not contain empty hostnames".to_owned());
            }
            if host.contains('/') || host.contains(':') || host.chars().any(char::is_whitespace) {
                return Err(format!(
                    "server.allowed_hosts entry {raw:?} must be a hostname without scheme, port, or path"
                ));
            }
            allowed_hosts.push(host.to_owned());
        }
        let server_settings = ServerSettings {
            host,
            port,
            timeout,
            auth_token: token,
            auth_token_env,
            push_notifications: overrides
                .push_notifications
                .or(server.push_notifications)
                .unwrap_or(false),
            allow_private_push_urls: overrides
                .allow_private_push_urls
                .or(server.allow_private_push_urls)
                .unwrap_or(false),
            expose_error_details: overrides
                .expose_error_details
                .or(server.expose_error_details)
                .unwrap_or(false),
            log_level,
            verbosity,
            allowed_hosts,
        };

        let cwd_raw = overrides
            .cwd
            .clone()
            .or_else(|| self.agent.working_dir.clone())
            .unwrap_or_else(|| ".".to_owned());
        let working_dir = resolve_working_dir(&cwd_raw)?;

        let skills = match &overrides.skills {
            Some(s) => s.clone(),
            None => self.agent.skills.clone(),
        };
        for skill in &skills {
            validate_skill(skill)?;
        }

        let name = overrides
            .name
            .clone()
            .or_else(|| self.agent.name.clone())
            .unwrap_or_default();
        let description = overrides
            .description
            .clone()
            .or_else(|| self.agent.description.clone())
            .unwrap_or_default();

        let agent_settings = AgentSettings {
            name,
            description,
            working_dir,
            skills,
        };
        Ok((server_settings, agent_settings))
    }
}

pub fn resolve_auth_token(
    flag: Option<&str>,
    config_token: Option<&str>,
    env_name: &str,
) -> Result<Option<String>, String> {
    let raw = if let Some(flag) = flag {
        let token = flag.trim();
        if token.is_empty() {
            return Err("token must not be empty".to_owned());
        }
        Some(token.to_owned())
    } else {
        let from_env = std::env::var(env_name)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        from_env.or_else(|| {
            config_token
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
    };
    match raw {
        None => Ok(None),
        Some(token) => {
            validate_auth_token(&token)?;
            Ok(Some(token))
        }
    }
}

pub fn validate_auth_token(token: &str) -> Result<(), String> {
    if token.is_empty() || token.trim().is_empty() {
        return Err("auth_token must not be empty; pass None to disable auth".to_owned());
    }
    if token != token.trim() {
        return Err("auth_token must not start or end with whitespace".to_owned());
    }
    if !token.chars().all(|c| (' '..='~').contains(&c)) {
        return Err("auth_token must be printable ASCII".to_owned());
    }
    Ok(())
}

pub fn resolve_working_dir(value: &str) -> Result<std::path::PathBuf, String> {
    let expanded = expand_tilde(value);
    let path = std::fs::canonicalize(&expanded).unwrap_or(expanded.clone());
    if !path.is_dir() {
        return Err(format!(
            "working directory does not exist or is not a directory: {}",
            path.display()
        ));
    }
    Ok(path)
}

pub fn expand_tilde(value: &str) -> std::path::PathBuf {
    if value == "~" {
        if let Some(home) = home_dir() {
            return home;
        }
    } else if let Some(rest) = value.strip_prefix("~/")
        && let Some(home) = home_dir()
    {
        return home.join(rest);
    }
    std::path::PathBuf::from(value)
}

pub fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
}

pub fn validate_skill(skill: &SkillConfig) -> Result<(), String> {
    if skill.id.trim().is_empty() {
        return Err("skill needs a non-empty string 'id'".to_owned());
    }
    if skill.name.trim().is_empty() {
        return Err("skill needs a non-empty string 'name'".to_owned());
    }
    if skill.description.trim().is_empty() {
        return Err("skill needs a non-empty string 'description'".to_owned());
    }
    if skill.tags.is_empty() || skill.tags.iter().any(|t| t.trim().is_empty()) {
        return Err("skill needs 'tags': a non-empty list of non-empty strings".to_owned());
    }
    Ok(())
}

/// Validate adapter-level settings that do not require a server.
pub fn validate_adapter_config(adapter: &AdapterConfig) -> Result<(), String> {
    match adapter {
        AdapterConfig::Claude {
            args,
            image_input,
            image_mime_types,
            ..
        } => {
            validate_cli_args(args)?;
            let policy = ImageInputPolicy::new(*image_input, image_mime_types.as_deref())?;
            if policy.enabled {
                for arg in args {
                    if matches!(
                        arg.split('=').next().unwrap_or(""),
                        "--input-format" | "--replay-user-messages"
                    ) {
                        return Err(
                            "image_input manages input format and forbids user replay".to_owned()
                        );
                    }
                }
            }
            Ok(())
        }
        AdapterConfig::Codex {
            args,
            image_input,
            image_mime_types,
            ..
        } => {
            validate_cli_args(args)?;
            let policy = ImageInputPolicy::new(*image_input, image_mime_types.as_deref())?;
            if policy.enabled {
                for arg in args {
                    let name = arg.split('=').next().unwrap_or("");
                    if matches!(name, "--image" | "--remote" | "--remote-auth-token-env")
                        || arg.starts_with("-i")
                        || matches!(arg.as_str(), "review" | "resume" | "fork")
                    {
                        return Err(
                            "Codex image input manages local image paths and requires local exec."
                                .to_owned(),
                        );
                    }
                }
            }
            Ok(())
        }
        AdapterConfig::Antigravity { args, .. } => validate_cli_args(args),
        AdapterConfig::Pi {
            args,
            image_input,
            image_mime_types,
            session_id,
            ..
        } => {
            validate_cli_args(args)?;
            validate_pi_session_id(session_id)?;
            let policy = ImageInputPolicy::new(*image_input, image_mime_types.as_deref())?;
            if policy.enabled {
                validate_pi_image_args(args)?;
            }
            Ok(())
        }
        AdapterConfig::Omp {
            args,
            image_input,
            image_mime_types,
            approval_mode,
            ..
        } => {
            validate_cli_args(args)?;
            if let Some(mode) = approval_mode
                && !["always-ask", "always-ask-cached", "write", "yolo"].contains(&mode.as_str())
            {
                return Err(format!(
                    "invalid approval mode {mode:?}; expected always-ask, always-ask-cached, write or yolo"
                ));
            }
            let policy = ImageInputPolicy::new(*image_input, image_mime_types.as_deref())?;
            if policy.enabled {
                validate_omp_image_args(args)?;
            }
            Ok(())
        }
        AdapterConfig::Openclaw { args, thinking, .. } => {
            validate_cli_args(args)?;
            if !["off", "minimal", "low", "medium", "high", "xhigh"].contains(&thinking.as_str()) {
                return Err(format!(
                    "Invalid thinking level: {thinking}. Valid values: off, minimal, low, medium, high, xhigh"
                ));
            }
            Ok(())
        }
        AdapterConfig::DshHeadless { args, .. } => validate_cli_args(args),
        AdapterConfig::N8n {
            webhook_url,
            backoff,
            ..
        } => {
            if webhook_url.trim().is_empty() {
                return Err("n8n webhook_url must not be empty".to_owned());
            }
            if !(backoff.is_finite() && *backoff >= 0.0) {
                return Err("n8n backoff must be non-negative".to_owned());
            }
            Ok(())
        }
        AdapterConfig::Ollama { base_url, .. } => {
            if base_url.trim().is_empty() {
                return Err("ollama base_url must not be empty".to_owned());
            }
            Ok(())
        }
        AdapterConfig::Command {
            executable, args, ..
        } => {
            if executable.trim().is_empty() {
                return Err("command executable must not be empty".to_owned());
            }
            validate_cli_args(args)
        }
    }
}

pub fn validate_cli_args(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "--") {
        return Err("cli_args must not contain '--'".to_owned());
    }
    Ok(())
}

pub fn validate_pi_session_id(session_id: &str) -> Result<(), String> {
    let valid = !session_id.is_empty()
        && session_id.len() <= 128
        && session_id
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && session_id
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !valid {
        return Err(format!("invalid pi session_id: {session_id:?}"));
    }
    Ok(())
}

pub fn validate_pi_image_args(args: &[String]) -> Result<(), String> {
    let has_no_extensions = args.iter().any(|a| a == "--no-extensions" || a == "-ne");
    if !has_no_extensions {
        return Err(
            "Pi image_input requires --no-extensions in cli_args so extensions cannot consume or replace image prompts."
                .to_owned(),
        );
    }
    for arg in args {
        let name = arg.split('=').next().unwrap_or("");
        if name == "-e" || name == "--extension" {
            return Err(
                "Pi image_input cannot be combined with extension loading flags.".to_owned(),
            );
        }
    }
    Ok(())
}

pub fn validate_omp_image_args(args: &[String]) -> Result<(), String> {
    if !args.iter().any(|a| a == "--no-extensions") {
        return Err("omp image_input requires --no-extensions in cli_args.".to_owned());
    }
    for arg in args {
        let name = arg.split('=').next().unwrap_or("");
        if matches!(
            name,
            "-e" | "--extension" | "--trusted-extension" | "--hook" | "--plugin-dir"
        ) {
            return Err(
                "omp image_input cannot be combined with extension loading flags.".to_owned(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal() -> &'static str {
        r#"
[server]
port = 9001
auth_token = "tok"

[agent]
name = "Test"
description = "desc"

[adapter]
type = "command"
executable = "echo"
args = ["hi"]
"#
    }

    #[test]
    fn parses_and_resolves_minimal() {
        let config = Config::from_toml(minimal()).unwrap();
        let (server, agent) = config.resolve(&Overrides::default()).unwrap();
        assert_eq!(server.port, 9001);
        assert_eq!(server.host, "127.0.0.1");
        assert_eq!(server.timeout, 600.0);
        assert_eq!(agent.name, "Test");
        assert!(agent.working_dir.is_dir());
    }

    #[test]
    fn rejects_unknown_fields_and_bad_values() {
        let err = Config::from_toml(
            "[server]\nbogus = 1\n[adapter]\ntype = \"command\"\nexecutable = \"x\"",
        )
        .unwrap_err();
        assert!(err.contains("unknown field"));
        let err = Config::from_toml("[adapter]\ntype = \"nope\"").unwrap_err();
        assert!(err.contains("unknown variant"));
        let config = Config::from_toml(
            "[server]\nport = 70000\n[adapter]\ntype = \"command\"\nexecutable = \"x\"",
        )
        .unwrap_err();
        assert!(config.contains("invalid") || config.contains("out of range"));
    }

    #[test]
    fn overrides_win_over_config() {
        let config = Config::from_toml(minimal()).unwrap();
        let overrides = Overrides {
            host: Some("0.0.0.0".to_owned()),
            port: Some(1234),
            timeout: Some(5.0),
            name: Some("Override".to_owned()),
            verbosity: Some(Verbosity::Quiet),
            ..Overrides::default()
        };
        let (server, agent) = config.resolve(&overrides).unwrap();
        assert_eq!(server.host, "0.0.0.0");
        assert_eq!(server.port, 1234);
        assert_eq!(server.timeout, 5.0);
        assert_eq!(server.verbosity, Verbosity::Quiet);
        assert_eq!(agent.name, "Override");
    }

    #[test]
    fn resolves_auth_token_precedence() {
        assert_eq!(
            resolve_auth_token(Some(" flag "), None, "A2A_TEST_NO_SUCH_ENV")
                .unwrap()
                .as_deref(),
            Some("flag")
        );
        assert_eq!(
            resolve_auth_token(None, Some(" cfg "), "A2A_TEST_NO_SUCH_ENV")
                .unwrap()
                .as_deref(),
            Some("cfg")
        );
        assert_eq!(
            resolve_auth_token(None, Some("   "), "A2A_TEST_NO_SUCH_ENV").unwrap(),
            None
        );
        assert_eq!(
            resolve_auth_token(Some("   "), None, "A2A_TEST_NO_SUCH_ENV").unwrap_err(),
            "token must not be empty"
        );
        assert_eq!(
            resolve_auth_token(Some("bad\u{7f}"), None, "A2A_TEST_NO_SUCH_ENV").unwrap_err(),
            "auth_token must be printable ASCII"
        );
    }

    #[test]
    fn validates_auth_token() {
        assert!(validate_auth_token("abc 123!").is_ok());
        assert_eq!(
            validate_auth_token("  ").unwrap_err(),
            "auth_token must not be empty; pass None to disable auth"
        );
        assert_eq!(
            validate_auth_token(" abc").unwrap_err(),
            "auth_token must not start or end with whitespace"
        );
        assert_eq!(
            validate_auth_token("tök").unwrap_err(),
            "auth_token must be printable ASCII"
        );
    }

    #[test]
    fn rejects_bad_server_values_and_resolves_all_adapters() {
        assert!(
            Config::from_toml("[server]\nport = 0\n[adapter]\ntype=\"command\"\nexecutable=\"x\"")
                .unwrap()
                .resolve(&Overrides::default())
                .is_ok()
        );
        let cfg = Config::from_toml(
            "[server]\ntimeout = 0\n[adapter]\ntype=\"command\"\nexecutable=\"x\"",
        )
        .unwrap();
        assert_eq!(
            cfg.resolve(&Overrides::default()).unwrap_err(),
            "timeout must be greater than zero"
        );
        let cfg = Config::from_toml(
            "[server]\nhost = \"  \"\n[adapter]\ntype=\"command\"\nexecutable=\"x\"",
        )
        .unwrap();
        assert_eq!(
            cfg.resolve(&Overrides::default()).unwrap_err(),
            "server.host must not be empty"
        );
        let cfg = Config::from_toml(
            "[server]\nverbosity = \"loud\"\n[adapter]\ntype=\"command\"\nexecutable=\"x\"",
        )
        .unwrap();
        assert!(
            cfg.resolve(&Overrides::default())
                .unwrap_err()
                .contains("invalid verbosity")
        );
        let cfg = Config::from_toml(
            "[server]\nlog_level = \" \"\n[adapter]\ntype=\"command\"\nexecutable=\"x\"",
        )
        .unwrap();
        assert_eq!(
            cfg.resolve(&Overrides::default()).unwrap_err(),
            "log_level must not be empty"
        );

        for body in [
            "type = \"claude\"\nexecutable = \"c\"",
            "type = \"codex\"\nexecutable = \"c\"",
            "type = \"antigravity\"\nexecutable = \"a\"",
            "type = \"pi\"\nexecutable = \"p\"",
            "type = \"omp\"\nexecutable = \"o\"",
            "type = \"openclaw\"\nexecutable = \"o\"",
            "type = \"dsh-headless\"\nexecutable = \"d\"",
            "type = \"n8n\"\nwebhook_url = \"http://localhost/x\"",
            "type = \"ollama\"",
            "type = \"command\"\nexecutable = \"e\"",
        ] {
            let toml = format!("[adapter]\n{body}\n");
            let cfg = Config::from_toml(&toml).unwrap();
            validate_adapter_config(&cfg.adapter).unwrap();
        }

        let cfg = Config::from_toml("[adapter]\ntype=\"n8n\"\nwebhook_url=\" \"").unwrap();
        assert!(
            validate_adapter_config(&cfg.adapter)
                .unwrap_err()
                .contains("webhook_url")
        );
        let cfg = Config::from_toml("[adapter]\ntype=\"ollama\"\nbase_url=\" \"").unwrap();
        assert!(
            validate_adapter_config(&cfg.adapter)
                .unwrap_err()
                .contains("base_url")
        );
        let cfg = Config::from_toml("[adapter]\ntype=\"command\"\nexecutable=\"\"").unwrap();
        assert!(
            validate_adapter_config(&cfg.adapter)
                .unwrap_err()
                .contains("executable")
        );
        let cfg = Config::from_toml("[adapter]\ntype=\"openclaw\"\nthinking=\"huge\"").unwrap();
        assert!(
            validate_adapter_config(&cfg.adapter)
                .unwrap_err()
                .contains("Invalid thinking level")
        );
        let cfg = Config::from_toml("[adapter]\ntype=\"omp\"\napproval_mode=\"x\"").unwrap();
        assert!(
            validate_adapter_config(&cfg.adapter)
                .unwrap_err()
                .contains("invalid approval mode")
        );
        let cfg = Config::from_toml("[adapter]\ntype=\"pi\"\nsession_id=\"-bad\"").unwrap();
        assert!(
            validate_adapter_config(&cfg.adapter)
                .unwrap_err()
                .contains("invalid pi session_id")
        );
        let cfg = Config::from_toml(
            "[adapter]\ntype=\"omp\"\nimage_input=true\nargs=[\"--no-extensions\", \"--hook\"]",
        )
        .unwrap();
        assert!(
            validate_adapter_config(&cfg.adapter)
                .unwrap_err()
                .contains("extension loading flags")
        );
        let cfg = Config::from_toml(
            "[adapter]\ntype=\"pi\"\nimage_input=true\nargs=[\"--no-extensions\", \"-e\", \"x\"]",
        )
        .unwrap();
        assert!(
            validate_adapter_config(&cfg.adapter)
                .unwrap_err()
                .contains("extension loading flags")
        );
        let cfg =
            Config::from_toml("[adapter]\ntype=\"claude\"\nimage_input=true\nimage_mime_types=[]")
                .unwrap();
        assert!(
            validate_adapter_config(&cfg.adapter)
                .unwrap_err()
                .contains("non-empty sequence")
        );
        let cfg = Config::from_toml("[agent]\nskills=[{id=\"a\", name=\"n\", description=\"d\", tags=[]}]\n[adapter]\ntype=\"command\"\nexecutable=\"x\"").unwrap();
        assert!(
            cfg.resolve(&Overrides::default())
                .unwrap_err()
                .contains("non-empty list")
        );
        assert!(expand_tilde("~").is_absolute() || home_dir().is_none());
        assert!(expand_tilde("~/x").to_string_lossy().ends_with("x"));
        assert_eq!(
            validate_skill(&SkillConfig {
                id: "a".into(),
                name: "".into(),
                description: "d".into(),
                tags: vec!["t".into()],
                examples: vec![]
            })
            .unwrap_err(),
            "skill needs a non-empty string 'name'"
        );
        assert_eq!(
            validate_skill(&SkillConfig {
                id: "a".into(),
                name: "n".into(),
                description: "".into(),
                tags: vec!["t".into()],
                examples: vec![]
            })
            .unwrap_err(),
            "skill needs a non-empty string 'description'"
        );
        assert_eq!(
            validate_skill(&SkillConfig {
                id: "".into(),
                name: "n".into(),
                description: "d".into(),
                tags: vec!["t".into()],
                examples: vec![]
            })
            .unwrap_err(),
            "skill needs a non-empty string 'id'"
        );
    }

    #[test]
    fn validates_adapters() {
        let err =
            Config::from_toml("[adapter]\ntype = \"command\"\nexecutable = \"x\"\nargs = [\"--\"]")
                .unwrap()
                .resolve(&Overrides::default())
                .err();
        assert!(err.is_none(), "resolve does not validate adapter");
        let config =
            Config::from_toml("[adapter]\ntype = \"command\"\nexecutable = \"x\"\nargs = [\"--\"]")
                .unwrap();
        assert_eq!(
            validate_adapter_config(&config.adapter).unwrap_err(),
            "cli_args must not contain '--'"
        );

        let pi = Config::from_toml(
            "[adapter]\ntype = \"pi\"\nimage_input = true\nargs = [\"-e\", \"foo\"]",
        )
        .unwrap();
        assert!(
            validate_adapter_config(&pi.adapter)
                .unwrap_err()
                .contains("--no-extensions")
        );

        let codex = Config::from_toml(
            "[adapter]\ntype = \"codex\"\nimage_input = true\nargs = [\"--image\", \"x\"]",
        )
        .unwrap();
        assert_eq!(
            validate_adapter_config(&codex.adapter).unwrap_err(),
            "Codex image input manages local image paths and requires local exec."
        );
    }

    #[test]
    fn allowed_hosts_parses_and_defaults_empty() {
        let cfg = Config::from_toml(
            "[server]\nallowed_hosts = [\"omp-a2a-dosuper.bombay-city.ts.net\", \"  proxy.internal  \"]\n[adapter]\ntype=\"command\"\nexecutable=\"x\"",
        )
        .unwrap();
        let (server, _) = cfg.resolve(&Overrides::default()).unwrap();
        assert_eq!(
            server.allowed_hosts,
            vec![
                "omp-a2a-dosuper.bombay-city.ts.net".to_owned(),
                "proxy.internal".to_owned()
            ]
        );
        let cfg = Config::from_toml("[adapter]\ntype=\"command\"\nexecutable=\"x\"").unwrap();
        let (server, _) = cfg.resolve(&Overrides::default()).unwrap();
        assert!(server.allowed_hosts.is_empty());
    }

    #[test]
    fn allowed_hosts_rejects_invalid() {
        for bad in [
            "",
            "   ",
            "https://h.example",
            "h.example:443",
            "h.example/path",
            "bad host",
        ] {
            let cfg = Config::from_toml(&format!(
                "[server]\nallowed_hosts = [\"{bad}\"]\n[adapter]\ntype=\"command\"\nexecutable=\"x\""
            ))
            .unwrap();
            let err = cfg.resolve(&Overrides::default()).unwrap_err();
            assert!(err.contains("server.allowed_hosts"), "{bad:?}: {err}");
            if bad.trim().is_empty() {
                assert!(err.contains("must not contain empty hostnames"), "{err}");
            }
        }
    }
}
