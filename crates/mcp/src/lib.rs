//! BURO's MCP host.
//!
//! - [`catalog`]: curated servers, pinned versions, signed with minisign.
//! - [`runtime`]: portable `bun` and `uv` downloaded into BURO's folder
//!   (pinned version + sha256); nothing is installed on the system.
//! - [`host`]: starts servers (stdio children tied to a job object that dies
//!   with BURO, or HTTP only while the internet is on), lists and calls
//!   their tools.
//! - [`login`]: "Entrar pelo navegador" for remote servers (OAuth).
//! - [`tool`]: each server tool as a `buro_agent::Tool`, so it goes through
//!   the same registry, PermissionsEngine and approval cards as BURO's own
//!   tools, and its output is untrusted data.
//! - [`config`]: the person's servers and per-server / per-tool permissions.

pub mod catalog;
pub mod config;
pub mod host;
pub mod login;
pub mod risk;
pub mod runtime;
pub mod tool;

pub use catalog::{Catalog, CatalogEntry, Launch, ParamKind, ParamSpec, SecretSpec, SecretTarget};
pub use config::{McpStore, ServerConfig, ToolPolicy, ToolPrefs};
pub use host::{McpHost, ServerState, ServerStatus, StartOptions};
pub use risk::ToolRisk;
pub use tool::{tools_for, McpTool};

#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error("{0}")]
    Invalid(String),
    #[error("o servidor {0} não está conectado")]
    NotRunning(String),
    #[error("este servidor usa a internet, que está desligada no BURO")]
    InternetOff,
    #[error("falta configurar: {0}")]
    MissingSecret(String),
    #[error(
        "este servidor pede que você entre na sua conta: use Entrar pelo navegador ou cole um \
         token, em Configurações → Ferramentas"
    )]
    LoginNeeded,
    #[error("falha ao instalar: {0}")]
    Install(String),
    #[error("o servidor não iniciou: {0}")]
    Start(String),
    #[error("a ferramenta falhou: {0}")]
    Call(String),
    #[error("a ferramenta demorou demais e foi interrompida")]
    Timeout,
    #[error("cancelado")]
    Cancelled,
    #[error("catálogo inválido: {0}")]
    Catalog(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type McpResult<T> = Result<T, McpError>;
