use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use a2a_protocol_server::RequestHandlerBuilder;
use a2a_protocol_server::dispatch::{CombinedDispatcher, DispatchConfig};
use a2a_protocol_server::serve::{Dispatcher, ServeConfig, Server, shutdown_signal};
use a2a_protocol_types::agent_card::AgentCard;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header;
use serde_json::Value;
use tokio::sync::oneshot;

use crate::agent::Agent;
use crate::auth;
use crate::card;
use crate::config::SkillConfig;
use crate::display::{self, ActivityDisplay, BackendInfo, CardSummary, Verbosity};
use crate::error::SetupError;
use crate::executor::AdapterExecutor;
use crate::push::{SafePushConfigStore, SafePushSender};
use crate::task_store::BoundedTaskStore;

/// Server configuration analogous to `serve_agent` arguments.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub timeout: f64,
    pub auth_token: Option<String>,
    pub push_notifications: bool,
    pub allow_private_push_urls: bool,
    pub expose_error_details: bool,
    pub log_level: String,
    pub verbosity: Verbosity,
    pub name: String,
    pub description: String,
    pub skills: Vec<SkillConfig>,
    pub auth_token_env: String,
    pub allowed_hosts: Vec<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_owned(),
            port: 9000,
            timeout: 600.0,
            auth_token: None,
            push_notifications: false,
            allow_private_push_urls: false,
            expose_error_details: false,
            log_level: "warning".to_owned(),
            verbosity: Verbosity::Normal,
            name: String::new(),
            description: String::new(),
            skills: Vec::new(),
            auth_token_env: "A2A_AUTH_TOKEN".to_owned(),
            allowed_hosts: Vec::new(),
        }
    }
}

/// A running server handle.
pub struct RunningServer {
    pub addr: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
    join: tokio::task::JoinHandle<()>,
    display: Option<Arc<ActivityDisplay>>,
}

impl RunningServer {
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Signal shutdown and wait for the server to stop.
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        let _ = self.join.await;
        if let Some(display) = &self.display {
            display.stopped();
        }
        display::clear();
    }

    /// Wait for Ctrl+C, then shut down.
    pub async fn wait_for_signal(mut self) {
        shutdown_signal().await;
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        let _ = self.join.await;
        if let Some(display) = &self.display {
            display.stopped();
        }
        display::clear();
    }
}

/// Dispatcher wrapper serving the legacy agent card paths and delegating the rest.
struct CardDispatcher {
    inner: CombinedDispatcher,
    card: Value,
}

impl Dispatcher for CardDispatcher {
    fn dispatch(
        &self,
        req: hyper::Request<Incoming>,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = a2a_protocol_server::serve::DispatchResponse>
                + Send
                + '_,
        >,
    > {
        let path = req.uri().path().to_owned();
        let method = req.method().clone();
        if (path == "/.well-known/agent-card.json" || path == "/.well-known/agent.json")
            && (method == hyper::Method::GET || method == hyper::Method::HEAD)
        {
            let body = serde_json::to_vec(&self.card).unwrap_or_default();
            let resp = hyper::Response::builder()
                .status(200)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::CACHE_CONTROL, "max-age=3600")
                .body(
                    Full::new(Bytes::from(if method == hyper::Method::HEAD {
                        Vec::new()
                    } else {
                        body
                    }))
                    .map_err(|never| match never {})
                    .boxed(),
                )
                .expect("valid response");
            return Box::pin(async move { resp });
        }
        Dispatcher::dispatch(&self.inner, req)
    }

    fn request_handler(&self) -> Option<&Arc<a2a_protocol_server::RequestHandler>> {
        Dispatcher::request_handler(&self.inner)
    }

    fn protocol_binding(&self) -> Option<&'static str> {
        Dispatcher::protocol_binding(&self.inner)
    }
}

/// Build the card and handler and bind the server.
pub async fn bind(
    agent: Arc<dyn Agent>,
    config: &ServerConfig,
) -> Result<RunningServer, SetupError> {
    let display = display::current();
    let card_summary = card_summary_for(config, &agent);
    let running = bind_inner(agent, config, display.clone()).await?;
    if let Some(d) = &display {
        d.ready(card_summary);
    }
    if config.auth_token.is_none() && !is_loopback_host(&config.host) {
        tracing::warn!(
            "Serving on {} without auth: anyone who can reach this port can run the agent. Set auth_token / --auth-token or bind 127.0.0.1.",
            config.host
        );
    }
    Ok(running)
}

fn resolve_skills(
    config: &ServerConfig,
    metadata: &crate::agent::AgentMetadata,
    name: &str,
    description: &str,
) -> Vec<SkillConfig> {
    if !config.skills.is_empty() {
        return config.skills.clone();
    }
    if !metadata.skills.is_empty() {
        return metadata
            .skills
            .iter()
            .map(|skill| SkillConfig {
                id: skill.id.clone(),
                name: skill.name.clone(),
                description: skill.description.clone(),
                tags: skill.tags.clone(),
                examples: skill.examples.clone(),
            })
            .collect();
    }
    let id = name.to_ascii_lowercase().replace(' ', "-");
    vec![SkillConfig {
        id: id.clone(),
        name: name.to_owned(),
        description: description.to_owned(),
        tags: vec![id],
        examples: Vec::new(),
    }]
}

fn card_summary_for(config: &ServerConfig, agent: &Arc<dyn Agent>) -> CardSummary {
    let metadata = agent.metadata();
    let name = if config.name.is_empty() {
        metadata.name.clone()
    } else {
        config.name.clone()
    };
    let description = if config.description.is_empty() {
        metadata.description.clone()
    } else {
        config.description.clone()
    };
    let skills = resolve_skills(config, &metadata, &name, &description);
    CardSummary {
        name,
        description,
        skills: skills
            .iter()
            .map(|s| format!("{}: {}", s.id, s.name))
            .collect(),
    }
}

async fn bind_inner(
    agent: Arc<dyn Agent>,
    config: &ServerConfig,
    display: Option<Arc<ActivityDisplay>>,
) -> Result<RunningServer, SetupError> {
    let metadata = agent.metadata();
    let name = if config.name.is_empty() {
        metadata.name.clone()
    } else {
        config.name.clone()
    };
    let description = if config.description.is_empty() {
        metadata.description.clone()
    } else {
        config.description.clone()
    };
    let skills = resolve_skills(config, &metadata, &name, &description);
    let auth_enabled = config.auth_token.is_some();

    // Bind first so the card advertises the real port.
    let bind_addr = format!("{}:{}", config.host, config.port);
    let server = Server::bind(&bind_addr)
        .await
        .map_err(|e| SetupError(format!("cannot bind {bind_addr}: {e}")))?;
    let addr = server
        .local_addr()
        .map_err(|e| SetupError(format!("cannot read local address: {e}")))?;
    let mut serve_config = ServeConfig::default();
    if addr.ip().is_loopback() && !config.allowed_hosts.is_empty() {
        serve_config = serve_config.with_allowed_hosts(config.allowed_hosts.clone());
    }
    let server = server.with_config(serve_config);
    let card_host = if config.host == "0.0.0.0" || config.host == "127.0.0.1" || config.host == "::"
    {
        format!("localhost:{}", addr.port())
    } else {
        format!("{}:{}", config.host, addr.port())
    };
    let url = format!("http://{card_host}/");
    let agent_card: AgentCard = card::build_card(
        &metadata,
        &name,
        &description,
        &skills,
        &url,
        config.push_notifications,
        auth_enabled,
    );
    if let Err(why) = agent_card.validate() {
        return Err(SetupError(format!("agent card is not valid: {why}")));
    }
    let card_json = card::card_json(&agent_card, &url);

    let executor = AdapterExecutor::new(Arc::clone(&agent), config.expose_error_details);
    let task_store = BoundedTaskStore::new();
    let executor_timeout = Duration::try_from_secs_f64(config.timeout)
        .map_err(|_| SetupError(format!("invalid timeout: {}", config.timeout)))?;
    if executor_timeout.is_zero() {
        return Err(SetupError("timeout must be greater than zero".to_owned()));
    }
    let mut builder = RequestHandlerBuilder::new(executor)
        .with_agent_card(agent_card)
        .with_task_store(task_store)
        .with_executor_timeout(executor_timeout);
    if let Some(token) = &config.auth_token {
        builder = builder
            .with_interceptor(auth::bearer_interceptor(token))
            .share_tasks_across_callers();
    }
    if config.push_notifications {
        builder = builder
            .with_push_config_store(SafePushConfigStore::new(config.allow_private_push_urls))
            .with_push_sender(SafePushSender::new(config.allow_private_push_urls));
    }
    let handler = Arc::new(
        builder
            .build()
            .map_err(|e| SetupError(format!("cannot build request handler: {e}")))?,
    );

    let combined = CombinedDispatcher::with_config(handler, DispatchConfig::default());
    let dispatcher = CardDispatcher {
        inner: combined,
        card: card_json,
    };

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let join = tokio::spawn(async move {
        let shutdown = async move {
            let _ = shutdown_rx.await;
        };
        let report = server.serve_with_shutdown(dispatcher, shutdown).await;
        if let Some(why) = report.refused {
            tracing::error!(reason = %why, "server refused to start");
        }
    });

    Ok(RunningServer {
        addr,
        shutdown: Some(shutdown_tx),
        join,
        display,
    })
}

/// Serve an agent and wait for Ctrl+C.
pub async fn serve(agent: Arc<dyn Agent>, config: ServerConfig) -> Result<(), SetupError> {
    serve_with_shutdown(agent, config, shutdown_signal()).await
}

/// Serve an agent until `shutdown` resolves.
pub async fn serve_with_shutdown<F>(
    agent: Arc<dyn Agent>,
    config: ServerConfig,
    shutdown: F,
) -> Result<(), SetupError>
where
    F: std::future::Future<Output = ()> + Send,
{
    let display = Arc::new(ActivityDisplay::new(
        config.verbosity,
        BackendInfo {
            command: config.name.clone(),
            cwd: std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            timeout: config.timeout,
        },
    ));
    display::install(Arc::clone(&display));
    let running = bind(agent, &config).await?;
    shutdown.await;
    running.shutdown().await;
    Ok(())
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}
