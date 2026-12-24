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
    /// The engine is answering with another model, and the wait is over.
    #[error("{0}")]
    Busy(String),
    /// A cloud provider needs an API key and none is saved.
    #[error("no API key for this provider")]
    MissingKey,
    /// The provider refused the key (401/403).
    #[error("the provider refused the API key")]
    KeyRejected,
    /// The account has no credit left at the provider (402).
    #[error("no credit left at the provider: {0}")]
    NoCredit(String),
    /// Too many requests (429).
    #[error("rate limited by the provider: {0}")]
    RateLimited(String),
    /// BURO's spending limit (per day or per conversation) was reached.
    #[error("spending limit reached")]
    SpendLimit,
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
    /// Reasoning effort chosen under the message box (`None`: model
    /// default). `Off`/`On` override `think`.
    #[serde(default)]
    pub effort: Option<crate::Effort>,
    /// Sampling the person set for the model (Configurações → Modelos →
    /// Ajustes); empty keeps the engine defaults.
    #[serde(default)]
    pub sampling: Sampling,
}

/// Generation settings beyond the temperature, like LM Studio's per-model
/// configuration. `None` keeps the engine default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Sampling {
    pub top_p: Option<f32>,
    pub top_k: Option<u32>,
    pub min_p: Option<f32>,
    pub repeat_penalty: Option<f32>,
    /// Longest answer, in tokens.
    pub max_tokens: Option<u32>,
    /// Same seed and settings, same answer.
    pub seed: Option<i64>,
}

/// What the engine itself measured. Integers, so outcomes stay comparable;
/// durations are in microseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EngineTimings {
    /// Prompt tokens read for this answer (without the cached ones).
    pub prompt_tokens: u64,
    pub prompt_us: u64,
    /// Tokens written.
    pub generated_tokens: u64,
    pub generation_us: u64,
    /// Prompt tokens reused from the engine's cache.
    pub cached_tokens: u64,
}

impl EngineTimings {
    /// Two steps of the same answer (an agent run) as one measure.
    pub fn plus(self, other: Self) -> Self {
        Self {
            prompt_tokens: self.prompt_tokens + other.prompt_tokens,
            prompt_us: self.prompt_us + other.prompt_us,
            generated_tokens: self.generated_tokens + other.generated_tokens,
            generation_us: self.generation_us + other.generation_us,
            cached_tokens: self.cached_tokens + other.cached_tokens,
        }
    }
}

/// How far the engine is in reading the prompt of an answer, before its
/// first word. Only what it really has to read: tokens reused from its
/// cache are left out, so 0 to `total` is the wait itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptProgress {
    pub read: u64,
    pub total: u64,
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
    /// Measured by the engine; `None` when it does not report timings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timings: Option<EngineTimings>,
    /// The number BURO's own engine gave this request, in the order it took
    /// them: tells whose text its cache holds now. `None`: another runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_request: Option<u64>,
}

/// A function the model may call (JSON-schema parameters).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    pub arguments: serde_json::Value,
}

/// Conversation turn in a tool-using exchange.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentMessage {
    /// `system`, `user`, `assistant` or `tool`.
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// For `tool` messages: which tool produced this result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// Base64 images for vision models (e.g. a page screenshot).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
}

impl AgentMessage {
    pub fn new(role: &str, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
            tool_calls: Vec::new(),
            tool_name: None,
            images: Vec::new(),
        }
    }

    pub fn tool_result(tool: &str, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: content.into(),
            tool_calls: Vec::new(),
            tool_name: Some(tool.into()),
            images: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolChatRequest {
    pub model: String,
    pub messages: Vec<AgentMessage>,
    pub tools: Vec<ToolSpec>,
    pub num_ctx: Option<u32>,
    pub num_gpu: Option<u32>,
    /// Temperature the person set for the model (`None`: engine default).
    /// Cloud adapters send it where the provider takes it.
    #[serde(default)]
    pub temperature: Option<f32>,
    /// Reasoning effort for this request; `None` keeps the adapter's.
    #[serde(default)]
    pub effort: Option<crate::Effort>,
    /// Sampling the person set for the model (cloud adapters honour
    /// `max_tokens`, like plain chat).
    #[serde(default)]
    pub sampling: Sampling,
    /// Stream the model's reasoning as `<think>…</think>` text, as plain
    /// chat does (agent steps keep it hidden).
    #[serde(default)]
    pub show_reasoning: bool,
    /// The answer must be a tool call (`tool_choice: "required"`): BURO's
    /// engine and OpenAI-style providers. The other adapters let the model
    /// choose, as always.
    #[serde(default)]
    pub require_tool: bool,
}

impl ChatRequest {
    /// The same conversation as tool-calling turns: turns normalized as the
    /// chat path does (context in the middle folded into the next user
    /// turn) and the images on the last user turn.
    pub fn agent_messages(&self) -> Vec<AgentMessage> {
        let turns = crate::llamacpp::normalize_turns(&self.messages);
        let last_user = turns.iter().rposition(|m| m.role == ChatRole::User);
        turns
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let role = match m.role {
                    ChatRole::System => "system",
                    ChatRole::User => "user",
                    ChatRole::Assistant => "assistant",
                };
                let mut a = AgentMessage::new(role, m.content.clone());
                if Some(i) == last_user {
                    a.images = self.images.clone();
                }
                a
            })
            .collect()
    }
}

impl ToolChatRequest {
    /// A plain chat request with tools on offer: the same messages, images,
    /// effort (or `think`), temperature and sampling, reasoning shown.
    pub fn from_chat(request: &ChatRequest, tools: Vec<ToolSpec>) -> Self {
        Self {
            model: request.model.clone(),
            messages: request.agent_messages(),
            tools,
            num_ctx: request.num_ctx,
            num_gpu: request.num_gpu,
            temperature: request.temperature,
            effort: request.effort.or(match request.think {
                Some(true) => Some(crate::Effort::On),
                Some(false) => Some(crate::Effort::Off),
                None => None,
            }),
            sampling: request.sampling.clone(),
            show_reasoning: true,
            require_tool: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolChatOutcome {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub cancelled: bool,
    /// Why the model stopped ("stop", "tool_calls", "length"…).
    #[serde(default)]
    pub finish_reason: Option<String>,
    /// Calls whose arguments could not be read: the index in `tool_calls`
    /// and the raw text. They must never run as if they had no arguments.
    #[serde(default)]
    pub call_errors: Vec<(usize, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timings: Option<EngineTimings>,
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
    /// Loads a model with an explicit number of GPU layers and context
    /// window. Pass the same values chat requests use, or the runtime
    /// reloads the model on the next message.
    async fn load_model_with(
        &self,
        model: &str,
        num_gpu: Option<u32>,
        num_ctx: Option<u32>,
    ) -> RuntimeResult<()> {
        let _ = (num_gpu, num_ctx);
        self.load_model(model).await
    }
    /// Number of offloadable layers (transformer blocks + output), if known.
    async fn layer_count(&self, _model: &str) -> RuntimeResult<Option<u32>> {
        Ok(None)
    }
    /// Bytes of KV cache one token of context costs (f16 cache), if known.
    /// Used to budget memory for a context window.
    async fn kv_bytes_per_token(&self, _model: &str) -> RuntimeResult<Option<u64>> {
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

    /// [`RuntimeAdapter::chat_stream`] that also tells how much of the
    /// prompt was read. A runtime that does not report it never calls
    /// `on_prompt`.
    async fn chat_stream_with_progress(
        &self,
        request: ChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        _on_prompt: &(dyn Fn(PromptProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ChatOutcome> {
        self.chat_stream(request, on_delta, cancel).await
    }

    /// One model step with function calling. Text deltas stream through
    /// `on_delta`; requested tool calls are returned, not executed.
    async fn chat_tools(
        &self,
        _request: ToolChatRequest,
        _on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        _cancel: CancellationToken,
    ) -> RuntimeResult<ToolChatOutcome> {
        Err(RuntimeError::Unsupported("tool calling"))
    }

    /// Capabilities the runtime reports for an installed model
    /// (e.g. `completion`, `tools`, `vision`, `thinking`).
    async fn model_capabilities(&self, _model: &str) -> RuntimeResult<Vec<String>> {
        Ok(Vec::new())
    }
}
