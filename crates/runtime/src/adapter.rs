use async_trait::async_trait;
use buro_core::RuntimeKind;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("runtime is not installed")]
    NotInstalled,
    #[error("runtime is not running")]
    NotRunning,
    #[error("runtime failed to start: {0}")]
    StartFailed(String),
    #[error("model not found: {0}")]
    ModelNotFound(String),
    #[error("operation not supported by this runtime: {0}")]
    Unsupported(&'static str),
    #[error("operation cancelled")]
    Cancelled,
    #[error("runtime returned an error: {0}")]
    Remote(String),
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("malformed runtime response: {0}")]
    Protocol(String),
    #[error("transfer interrupted: {0}")]
    Interrupted(String),
}

impl RuntimeError {
    /// Errors worth retrying (connection resets, timeouts, 5xx).
    pub fn is_transient(&self) -> bool {
        match self {
            RuntimeError::Network(e) => {
                e.is_timeout()
                    || e.is_connect()
                    || e.is_request()
                    || e.is_body()
                    || e.status().is_some_and(|s| s.is_server_error())
            }
            RuntimeError::Interrupted(_) => true,
            _ => false,
        }
    }
}

pub type RuntimeResult<T> = Result<T, RuntimeError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatus {
    pub kind: RuntimeKind,
    pub installed: bool,
    pub running: bool,
    pub version: Option<String>,
    pub executable: Option<String>,
    pub endpoint: String,
    /// True when BURO itself started the server process.
    pub managed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeCapabilities {
    pub can_pull: bool,
    pub can_delete: bool,
    pub can_stream_chat: bool,
    pub can_report_memory: bool,
    pub can_unload: bool,
    /// Local embedding endpoint (`/api/embed` or `/v1/embeddings`).
    pub can_embed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledModel {
    /// Runtime-specific reference used to address the model (`qwen3:8b`).
    pub name: String,
    pub size: u64,
    pub digest: Option<String>,
    pub family: Option<String>,
    pub parameter_size: Option<String>,
    pub quantization: Option<String>,
    pub modified_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedModel {
    pub name: String,
    /// Total bytes in memory.
    pub size: u64,
    /// Bytes resident in VRAM.
    pub size_vram: u64,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullProgress {
    pub status: String,
    pub digest: Option<String>,
    pub total: Option<u64>,
    pub completed: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub temperature: Option<f32>,
    /// Context window to request; `None` uses the runtime default.
    pub num_ctx: Option<u32>,
    /// Ask reasoning models to think (`Some(true)`) or answer directly
    /// (`Some(false)`); `None` keeps the model default.
    pub think: Option<bool>,
    /// Base64 images attached to the last user message (vision models).
    #[serde(default)]
    pub images: Vec<String>,
    /// Layers to place on the GPU(s); the rest runs from system RAM.
    /// `None` lets the runtime decide (Ollama fits as many as possible).
    #[serde(default)]
    pub num_gpu: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatOutcome {
    pub content: String,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub load_duration_ms: Option<u64>,
    pub total_duration_ms: Option<u64>,
    pub done_reason: Option<String>,
    pub cancelled: bool,
}

/// Contract every inference runtime implements. Methods that a runtime
/// cannot honour return [`RuntimeError::Unsupported`]; callers consult
/// [`RuntimeAdapter::capabilities`] before offering the action in the UI.
#[async_trait]
pub trait RuntimeAdapter: Send + Sync {
    fn kind(&self) -> RuntimeKind;
    fn capabilities(&self) -> RuntimeCapabilities;

    /// Locates the runtime and checks whether its server answers.
    async fn detect(&self) -> RuntimeStatus;
    /// Installation is guided (official download page) rather than silent;
    /// installing system software requires explicit user action.
    fn install_url(&self) -> &'static str;
    async fn start(&self) -> RuntimeResult<()>;
    async fn stop(&self) -> RuntimeResult<()>;
    async fn health_check(&self) -> bool;

    async fn list_models(&self) -> RuntimeResult<Vec<InstalledModel>>;
    async fn loaded_models(&self) -> RuntimeResult<Vec<LoadedModel>>;
    async fn pull_model(
        &self,
        model: &str,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<()>;
    async fn delete_model(&self, model: &str) -> RuntimeResult<()>;
    async fn load_model(&self, model: &str) -> RuntimeResult<()>;
    /// Loads a model with an explicit number of GPU layers.
    async fn load_model_with(&self, model: &str, num_gpu: Option<u32>) -> RuntimeResult<()> {
        let _ = num_gpu;
        self.load_model(model).await
    }
    /// Number of offloadable layers (transformer blocks + output), if known.
    async fn layer_count(&self, _model: &str) -> RuntimeResult<Option<u32>> {
        Ok(None)
    }
    async fn unload_model(&self, model: &str) -> RuntimeResult<()>;

    /// Streams a chat completion. `on_delta` receives text fragments in
    /// order. On cancellation the partial content is returned with
    /// `cancelled = true` rather than an error, so it can be persisted.
    async fn chat_stream(
        &self,
        request: ChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ChatOutcome>;

    /// Embeds `input` with a local model. The default refuses; adapters that
    /// expose an embedding endpoint override it. One vector per input, in
    /// the same order. Cancellation returns [`RuntimeError::Cancelled`].
    async fn embed(
        &self,
        _model: &str,
        _input: &[String],
        _cancel: CancellationToken,
    ) -> RuntimeResult<Vec<Vec<f32>>> {
        Err(RuntimeError::Unsupported("embeddings"))
    }
}

pub(crate) fn validate_embeddings(
    vectors: &[Vec<f32>],
    expected: usize,
) -> RuntimeResult<Vec<Vec<f32>>> {
    if vectors.len() != expected {
        return Err(RuntimeError::Protocol("embedding count mismatch".into()));
    }
    if expected == 0 {
        return Ok(Vec::new());
    }
    let dim = vectors[0].len();
    if dim == 0
        || vectors
            .iter()
            .any(|v| v.len() != dim || v.iter().any(|x| !x.is_finite()))
    {
        return Err(RuntimeError::Protocol("invalid embedding".into()));
    }
    Ok(vectors.to_vec())
}
