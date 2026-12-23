use std::fmt;

/// Error returned by an [`Agent`](crate::agent::Agent) implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentError {
    /// Safe to show to the A2A client.
    UserFacing(String),
    /// The run exceeded its timeout; safe to show to the client.
    Timeout(String),
    /// The run was cancelled.
    Cancelled(String),
    /// Unexpected failure; details are logged server-side only unless enabled.
    Internal(String),
    /// Protocol violation by the underlying agent process or service.
    Protocol(String),
}

impl AgentError {
    pub fn user_facing(message: impl Into<String>) -> Self {
        Self::UserFacing(message.into())
    }

    pub fn timeout(seconds: f64) -> Self {
        Self::Timeout(format!("Command timed out after {seconds} seconds"))
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }

    pub fn protocol(message: impl Into<String>) -> Self {
        Self::Protocol(message.into())
    }

    /// Whether the message may be shown to the A2A client even when error
    /// details are hidden.
    pub fn is_client_visible(&self) -> bool {
        matches!(self, Self::UserFacing(_) | Self::Timeout(_))
    }

    pub fn message(&self) -> &str {
        match self {
            Self::UserFacing(m)
            | Self::Timeout(m)
            | Self::Cancelled(m)
            | Self::Internal(m)
            | Self::Protocol(m) => m,
        }
    }
}

impl fmt::Display for AgentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for AgentError {}

/// Error from building a server, adapter or configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupError(pub String);

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SetupError {}

impl From<AgentError> for SetupError {
    fn from(value: AgentError) -> Self {
        Self(value.message().to_owned())
    }
}
