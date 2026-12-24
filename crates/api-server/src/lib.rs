//! BURO's local model API. Editors and other apps on this computer use the
//! models installed in BURO the way they use Ollama or LM Studio:
//! OpenAI-compatible (`/v1/models`, `/v1/chat/completions`,
//! `/v1/completions`) and Ollama-compatible (`/api/tags`, `/api/chat`,
//! `/api/generate`, `/api/show`, `/api/version`, `/api/ps`) and
//! Anthropic-compatible (`/v1/messages`, `/v1/messages/count_tokens`), with
//! OpenAI's audio routes (`/v1/audio/transcriptions`, `/v1/audio/speech`).
//!
//! No tools of BURO, files, terminal or agent are reachable from here.
//! Installing and deleting models (`/api/pull`, `/api/delete`) is off
//! until [`Config::manage`]. The server listens on 127.0.0.1, refuses requests whose
//! `Host` is not local (DNS rebinding) and whose `Origin` is a web site, so
//! a page in the browser cannot use the models. A key can be required.
//! With [`Config::lan`] it listens on every interface; the key is then
//! mandatory and `Host` may also be a private IPv4 address or one of this
//! computer's names.

pub mod anthropic;
mod engine;
mod error;
mod guard;
pub mod names;
pub mod ollama;
pub mod responses;
mod routes;
mod stream;
mod truncate;

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::routing::{get, post};
use axum::Router;
use routes::anthropic::{anthropic_count_tokens, anthropic_messages};
use routes::audio::{openai_speech, openai_transcriptions};
use routes::catalog::{
    not_here, openai_model, openai_models, ps, root, show, tags, unknown_route, version,
    wrong_method,
};
use routes::embeddings::{ollama_embed, ollama_embeddings_legacy, openai_embeddings};
use routes::manage::{delete, pull};
use routes::ollama::{ollama_chat, ollama_generate};
use routes::openai::{openai_chat, openai_completions, openai_responses};
use serde::Serialize;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Version reported on `/api/version`: the Ollama API level implemented.
pub const OLLAMA_API_VERSION: &str = "0.12.6";
/// Requests carry base64 images; 64 MB is plenty for several photos.
const MAX_BODY: usize = 64 * 1024 * 1024;

/// An installed model, as listed to clients.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ModelInfo {
    /// BURO id, e.g. `gemma3-12b/q4_k_m`.
    pub id: String,
    pub size: u64,
    pub family: String,
    pub quantization: String,
    pub parameter_size: String,
    pub context_length: u32,
    pub vision: bool,
    pub tools: bool,
    /// An embedding model (`/v1/embeddings`, `/api/embed`), not a chat one.
    pub embedding: bool,
    /// The chat template can turn thinking on or show it (`think`).
    pub thinking: bool,
    /// Completes between a prefix and a `suffix` (editors' autocomplete).
    pub insert: bool,
    /// The GGUF's `general.architecture`, when known.
    pub architecture: Option<String>,
    /// RFC 3339 time the model was installed, when known.
    pub modified_at: Option<String>,
}

/// Where a loaded model answers (BURO's `llama-server`).
#[derive(Debug, Clone)]
pub struct Upstream {
    pub endpoint: String,
    pub api_key: Option<String>,
    /// Name to put in `model` for the upstream server.
    pub model: String,
    /// The engine's slot for this request (`id_slot`), when it has several.
    pub slot: Option<u32>,
    /// Kept until the answer has been sent: the model is not unloaded
    /// while a client is still reading it.
    pub hold: Option<Arc<dyn std::any::Any + Send + Sync>>,
}

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("{0}")]
    Unavailable(String),
    /// Another model is answering; asking again later may work.
    #[error("{0}")]
    Busy(String),
    /// A setting, or the person, said no.
    #[error("{0}")]
    Refused(String),
    /// What was sent cannot be used (a damaged recording).
    #[error("{0}")]
    Invalid(String),
}

/// How the installation of a model is going (`/api/pull`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullStep {
    /// Accepted; no byte yet.
    Preparing,
    Downloading {
        total: u64,
        completed: u64,
    },
    Verifying,
}

/// What a request asks of the load, beyond BURO's settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadOptions {
    /// Context size the client asked for (`options.num_ctx`), already
    /// limited to the model's own maximum. `None`: BURO's setting.
    pub context: Option<u32>,
}

/// A model in memory now, for `/api/ps`.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedModel {
    /// BURO id, one of [`Backend::models`].
    pub id: String,
    /// Context it was loaded with (`None`: the model's maximum is shown).
    pub context_length: Option<u32>,
    /// Bytes in video memory, when known (`None`: the whole model).
    pub size_vram: Option<u64>,
    /// RFC 3339 time it will be freed if unused (`None`: not on a timer).
    pub expires_at: Option<String>,
}

/// The formats of a recording BURO reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioKind {
    Wav,
    Mp3,
    Flac,
    /// Ogg with Vorbis.
    Ogg,
    /// Ogg with Opus (voice messages).
    OggOpus,
}

/// `/v1/audio/transcriptions`.
#[derive(Debug, Clone)]
pub struct TranscribeRequest {
    /// One of [`Backend::transcribers`].
    pub model: String,
    pub audio: Bytes,
    pub kind: AudioKind,
    /// ISO code; `None` detects it.
    pub language: Option<String>,
    /// Names and words the recording may have.
    pub prompt: Option<String>,
}

/// The formats BURO makes a voice in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechFormat {
    Wav,
    /// 24 kHz, 16 bits, mono, no header.
    Pcm,
    /// Ogg/Opus.
    Opus,
}

/// `/v1/audio/speech`.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeechRequest {
    /// One of [`Backend::voices`].
    pub voice: String,
    pub input: String,
    /// 1 is the voice's own pace; 2 is twice as fast.
    pub speed: f64,
    pub format: SpeechFormat,
}

/// What the API needs from BURO.
#[async_trait]
pub trait Backend: Send + Sync {
    /// Installed chat models, the preferred variant of each family first.
    async fn models(&self) -> Vec<ModelInfo>;
    /// Loads `id` (one of [`Backend::models`]) with BURO's settings.
    async fn load(&self, id: &str) -> Result<Upstream, BackendError>;
    /// [`Backend::load`] with what the request asked for (`num_ctx`).
    /// The default ignores the options.
    async fn load_with(&self, id: &str, _opts: &LoadOptions) -> Result<Upstream, BackendError> {
        self.load(id).await
    }
    /// Frees `id` (chat or embedding) if it is loaded and no answer is in
    /// progress (`keep_alive: 0`, `ollama stop`). Never loads anything.
    async fn unload(&self, _id: &str) -> Result<(), BackendError> {
        Ok(())
    }
    /// The client wants `id` freed `after` this long without use
    /// (`keep_alive`). Called when its answer is over; the person's own
    /// setting may free it sooner.
    fn keep_for(&self, _id: &str, _after: std::time::Duration) {}
    /// Models in memory now (`/api/ps`). Never loads anything.
    async fn loaded(&self) -> Vec<LoadedModel> {
        Vec::new()
    }
    /// What `/api/pull` may install: ids of the catalog and of models the
    /// person added, for each family the best variant for this computer
    /// first.
    async fn installable(&self) -> Vec<String> {
        Vec::new()
    }
    /// Installs `id` (one of [`Backend::installable`]). A refusal comes
    /// before the first `on_step`. Dropping the future stops the download.
    async fn pull(
        &self,
        _id: &str,
        _on_step: &(dyn Fn(PullStep) + Send + Sync),
    ) -> Result<(), BackendError> {
        Err(BackendError::Unavailable(
            "este servidor não instala modelos".into(),
        ))
    }
    /// Deletes `id` (one of [`Backend::models`]) after the person agrees,
    /// asked every time. Files of other programs are never deleted.
    async fn delete(&self, _id: &str) -> Result<(), BackendError> {
        Err(BackendError::Unavailable(
            "este servidor não apaga modelos".into(),
        ))
    }
    /// Installed speech recognition models, the person's choice first.
    async fn transcribers(&self) -> Vec<String> {
        Vec::new()
    }
    /// The words of a recording. Dropping the future stops the engine.
    async fn transcribe(&self, _req: TranscribeRequest) -> Result<String, BackendError> {
        Err(BackendError::Unavailable(
            "este servidor não transcreve áudio".into(),
        ))
    }
    /// Installed voices, the person's choice first.
    async fn voices(&self) -> Vec<String> {
        Vec::new()
    }
    /// The audio of a text. Dropping the future stops the engine.
    async fn speak(&self, _req: SpeechRequest) -> Result<Vec<u8>, BackendError> {
        Err(BackendError::Unavailable(
            "este servidor não gera voz".into(),
        ))
    }
    /// One request served (for the audit log; never the content).
    fn record(&self, _route: &str, _model: &str, _ok: bool) {}
}

#[derive(Debug, Clone, Default)]
pub struct Config {
    /// When set, `Authorization: Bearer <key>` (or `x-api-key: <key>`) is
    /// required.
    pub api_key: Option<String>,
    /// "Permitir acesso na rede local": listen on every interface (see
    /// [`bind_on`]) and accept private IPv4 addresses and `host_names` in
    /// `Host`. [`serve`] refuses it without `api_key`.
    pub lan: bool,
    /// This computer's names (`meu-pc`, `meu-pc.local`), accepted in `Host`
    /// when `lan` is on.
    pub host_names: Vec<String>,
    /// "Permitir instalar e apagar modelos": `/api/pull` and
    /// `/api/delete` answer 403 without it.
    pub manage: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("o acesso na rede local exige uma chave da API")]
    LanWithoutKey,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

struct Ctx {
    backend: Arc<dyn Backend>,
    cfg: Config,
    http: reqwest::Client,
}

type Shared = State<Arc<Ctx>>;

/// Listens on 127.0.0.1 only.
pub async fn bind(port: u16) -> std::io::Result<tokio::net::TcpListener> {
    bind_on(port, false).await
}

/// Listens on 127.0.0.1, or on every interface (0.0.0.0) when `lan`.
pub async fn bind_on(port: u16, lan: bool) -> std::io::Result<tokio::net::TcpListener> {
    let ip = if lan {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    tokio::net::TcpListener::bind(SocketAddr::from((ip, port))).await
}

/// This computer's private IPv4 addresses on the local network, best
/// effort: the source address the system picks towards a few private and
/// public targets (a UDP `connect` sends no packet).
pub fn lan_addresses() -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = Vec::new();
    for probe in ["192.168.0.1:9", "10.0.0.1:9", "172.16.0.1:9", "8.8.8.8:53"] {
        let Ok(sock) = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
            continue;
        };
        if sock.connect(probe).is_err() {
            continue;
        }
        if let Ok(SocketAddr::V4(a)) = sock.local_addr() {
            let ip = *a.ip();
            if guard::is_lan_ipv4(ip) && !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    out
}

/// Serves until `shutdown` is cancelled. With [`Config::lan`] and no key,
/// refuses to start.
pub async fn serve(
    listener: tokio::net::TcpListener,
    backend: Arc<dyn Backend>,
    cfg: Config,
    shutdown: CancellationToken,
) -> Result<(), ServeError> {
    if cfg.lan && cfg.api_key.as_deref().is_none_or(|k| k.trim().is_empty()) {
        return Err(ServeError::LanWithoutKey);
    }
    axum::serve(listener, router(backend, cfg))
        .with_graceful_shutdown(async move { shutdown.cancelled().await })
        .await?;
    Ok(())
}

pub fn router(backend: Arc<dyn Backend>, cfg: Config) -> Router {
    let ctx = Arc::new(Ctx {
        backend,
        cfg,
        http: reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default(),
    });
    Router::new()
        .route("/", get(root).head(root))
        .route("/api/version", get(version))
        .route("/api/tags", get(tags))
        .route("/api/ps", get(ps))
        .route("/api/show", post(show))
        .route("/v1/messages", post(anthropic_messages))
        .route("/v1/responses", post(openai_responses))
        .route("/v1/messages/count_tokens", post(anthropic_count_tokens))
        .route("/api/chat", post(ollama_chat))
        .route("/api/generate", post(ollama_generate))
        .route("/v1/models", get(openai_models))
        // BURO's ids have a slash (`gemma3-12b/q4_k_m`).
        .route("/v1/models/{*id}", get(openai_model))
        .route("/v1/chat/completions", post(openai_chat))
        .route("/v1/completions", post(openai_completions))
        .route("/api/pull", post(pull))
        .route("/api/push", post(not_here))
        .route("/api/delete", axum::routing::delete(delete))
        .route("/api/create", post(not_here))
        .route("/api/copy", post(not_here))
        .route("/api/embed", post(ollama_embed))
        .route("/api/embeddings", post(ollama_embeddings_legacy))
        .route("/v1/embeddings", post(openai_embeddings))
        .route("/v1/audio/transcriptions", post(openai_transcriptions))
        .route("/v1/audio/speech", post(openai_speech))
        .fallback(unknown_route)
        .method_not_allowed_fallback(wrong_method)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(axum::middleware::from_fn_with_state(
            ctx.clone(),
            guard::cors,
        ))
        .with_state(ctx)
}

/// A fresh `<prefix>_…` id, never repeated.
fn unique_id(prefix: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let h = Sha256::digest(format!("{nanos}:{n}").as_bytes());
    let hex: String = h.iter().take(12).map(|b| format!("{b:02x}")).collect();
    format!("{prefix}_{hex}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique() {
        assert!(unique_id("msg").starts_with("msg_"));
        assert_ne!(unique_id("msg"), unique_id("msg"));
    }
}
