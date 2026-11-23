//! BURO's local model API. Editors and other apps on this computer use the
//! models installed in BURO the way they use Ollama or LM Studio:
//! OpenAI-compatible (`/v1/models`, `/v1/chat/completions`,
//! `/v1/completions`) and Ollama-compatible (`/api/tags`, `/api/chat`,
//! `/api/generate`, `/api/show`, `/api/version`, `/api/ps`) and
//! Anthropic-compatible (`/v1/messages`, `/v1/messages/count_tokens`).
//!
//! Only chat: no tools of BURO, files, terminal or agent are reachable
//! from here. The server listens on 127.0.0.1, refuses requests whose
//! `Host` is not local (DNS rebinding) and whose `Origin` is a web site, so
//! a page in the browser cannot use the models. A key can be required.
//! With [`Config::lan`] it listens on every interface; the key is then
//! mandatory and `Host` may also be a private IPv4 address or one of this
//! computer's names.

pub mod anthropic;
pub mod names;
pub mod ollama;
pub mod responses;

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use futures_util::StreamExt;
use ollama::{KeepAlive, Kind, StreamTranslator, Target};
use serde::Serialize;
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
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
    /// Kept until the answer has been sent: the model is not unloaded
    /// while a client is still reading it.
    pub hold: Option<Arc<dyn std::any::Any + Send + Sync>>,
}

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("{0}")]
    Unavailable(String),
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
    /// Models in memory now (`/api/ps`). Never loads anything.
    async fn loaded(&self) -> Vec<LoadedModel> {
        Vec::new()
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
            if is_lan_ipv4(ip) && !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    out
}

/// Private (RFC 1918) and link-local IPv4: addresses only a local network
/// reaches.
fn is_lan_ipv4(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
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
        .route("/v1/chat/completions", post(openai_chat))
        .route("/v1/completions", post(openai_completions))
        .route("/api/pull", post(not_here))
        .route("/api/push", post(not_here))
        .route("/api/delete", axum::routing::delete(not_here))
        .route("/api/create", post(not_here))
        .route("/api/copy", post(not_here))
        .route("/api/embed", post(ollama_embed))
        .route("/api/embeddings", post(ollama_embeddings_legacy))
        .route("/v1/embeddings", post(openai_embeddings))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(axum::middleware::from_fn_with_state(ctx.clone(), cors))
        .with_state(ctx)
}

// ------------------------------------------------------------ guard

/// The name part of a `Host` (or origin authority), without the port.
fn host_name(host: &str) -> String {
    let h = host.trim().to_ascii_lowercase();
    if let Some(rest) = h.strip_prefix('[') {
        rest.split(']').next().unwrap_or("").to_string()
    } else if h.matches(':').count() > 1 {
        // A bare IPv6 address, no port.
        h
    } else {
        h.rsplit_once(':').map_or(h.clone(), |(n, _)| n.to_string())
    }
}

fn is_local_host(host: &str) -> bool {
    matches!(host_name(host).as_str(), "localhost" | "127.0.0.1" | "::1")
}

/// `Host` values a request may carry. Wider than [`is_local_host`]:
/// containers reach the PC as `host.docker.internal` (Open WebUI in
/// Docker). `.internal` and `.localhost` names cannot be registered on the
/// internet, so DNS rebinding cannot use them. Origins stay strict.
fn host_allowed(host: &str) -> bool {
    if is_local_host(host) {
        return true;
    }
    let name = host_name(host);
    if name.ends_with(".localhost") || name.ends_with(".internal") {
        return true;
    }
    match name.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        Err(_) => false,
    }
}

/// `Host` values the LAN option adds: a private or link-local IPv4 literal,
/// or one of this computer's names. DNS rebinding needs a name the attacker
/// controls, and neither of these is one.
fn lan_host_allowed(host: &str, names: &[String]) -> bool {
    let name = host_name(host);
    match name.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => is_lan_ipv4(ip),
        Ok(IpAddr::V6(ip)) => ip.to_ipv4_mapped().is_some_and(is_lan_ipv4),
        Err(_) => !name.is_empty() && names.iter().any(|n| n.eq_ignore_ascii_case(&name)),
    }
}

/// Origins that are not web sites: local pages and desktop/editor apps.
fn origin_allowed(origin: &str) -> bool {
    let o = origin.trim().to_ascii_lowercase();
    let Some((scheme, rest)) = o.split_once("://") else {
        // "null" (sandboxed frames, file pages) could be any web page.
        return false;
    };
    if matches!(
        scheme,
        "app" | "tauri" | "file" | "vscode-webview" | "vscode-file"
    ) {
        return true;
    }
    matches!(scheme, "http" | "https") && is_local_host(rest.split('/').next().unwrap_or(""))
}

/// Host and Origin only: what a CORS preflight, which never carries the
/// key, must pass.
fn check_place(headers: &HeaderMap, cfg: &Config) -> Result<(), (StatusCode, String)> {
    let text = |h: header::HeaderName| headers.get(h).and_then(|v| v.to_str().ok());
    if let Some(host) = text(header::HOST) {
        let lan = cfg.lan && lan_host_allowed(host, &cfg.host_names);
        if !host_allowed(host) && !lan {
            return Err((StatusCode::FORBIDDEN, "endereço não local recusado".into()));
        }
    }
    if let Some(origin) = text(header::ORIGIN) {
        if !origin_allowed(origin) {
            return Err((
                StatusCode::FORBIDDEN,
                "páginas da web não podem usar os modelos do BURO".into(),
            ));
        }
    }
    Ok(())
}

fn check(headers: &HeaderMap, cfg: &Config) -> Result<(), (StatusCode, String)> {
    check_place(headers, cfg)?;
    let text = |h: &str| headers.get(h).and_then(|v| v.to_str().ok());
    if let Some(key) = &cfg.api_key {
        // OpenAI and Ollama clients send a bearer token; Anthropic's send
        // `x-api-key`.
        let sent = text("authorization")
            .and_then(|a| a.strip_prefix("Bearer "))
            .or_else(|| text("x-api-key"))
            .unwrap_or("");
        if !constant_eq(sent.as_bytes(), key.as_bytes()) {
            return Err((
                StatusCode::UNAUTHORIZED,
                "chave da API do BURO ausente ou errada".into(),
            ));
        }
    }
    Ok(())
}

/// Headers a preflight may ask for when it does not list its own: the
/// OpenAI JS SDK sends `X-Stainless-*` from the browser.
const CORS_HEADERS: &str = "authorization, content-type, accept, user-agent, x-requested-with, \
x-stainless-lang, x-stainless-package-version, x-stainless-os, x-stainless-arch, \
x-stainless-runtime, x-stainless-runtime-version, x-stainless-retry-count, \
x-stainless-timeout, x-stainless-async, x-api-key, anthropic-version, anthropic-beta, \
anthropic-dangerous-direct-browser-access";

/// CORS for the origins [`origin_allowed`] lets in (Obsidian, Tauri and
/// VS Code webviews, local pages): without it their browsers drop every
/// answer, and the `OPTIONS` preflight would get 405 from the routes.
/// Refused origins never get CORS headers.
async fn cors(
    State(ctx): Shared,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .filter(|o| o.to_str().is_ok_and(origin_allowed))
        .cloned();
    let mut resp = if req.method() == axum::http::Method::OPTIONS {
        match check_place(req.headers(), &ctx.cfg) {
            Err((s, m)) => return (s, m).into_response(),
            Ok(()) => {
                let asked = req
                    .headers()
                    .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
                    .cloned()
                    .unwrap_or(HeaderValue::from_static(CORS_HEADERS));
                let mut r = StatusCode::NO_CONTENT.into_response();
                let h = r.headers_mut();
                h.insert(
                    header::ACCESS_CONTROL_ALLOW_METHODS,
                    HeaderValue::from_static("GET, HEAD, POST, DELETE, OPTIONS"),
                );
                h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, asked);
                h.insert(
                    header::ACCESS_CONTROL_MAX_AGE,
                    HeaderValue::from_static("600"),
                );
                r
            }
        }
    } else {
        next.run(req).await
    };
    if let Some(o) = origin {
        let h = resp.headers_mut();
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, o);
        h.append(header::VARY, HeaderValue::from_static("origin"));
    }
    resp
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ------------------------------------------------------------ errors

#[derive(Clone, Copy)]
enum Style {
    OpenAi,
    Ollama,
    Anthropic,
}

/// Anthropic's error `type` for a status.
fn anthropic_error_type(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 | 422 => "invalid_request_error",
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        413 => "request_too_large",
        429 => "rate_limit_error",
        529 => "overloaded_error",
        _ if status.is_client_error() => "invalid_request_error",
        _ => "api_error",
    }
}

fn error(style: Style, status: StatusCode, message: &str) -> Response {
    let body = match style {
        Style::Ollama => json!({ "error": message }),
        Style::Anthropic => json!({ "type": "error", "error": {
            "type": anthropic_error_type(status),
            "message": message,
        }}),
        Style::OpenAi => json!({ "error": {
            "message": message,
            "type": if status.is_client_error() { "invalid_request_error" } else { "server_error" },
            "code": status.as_u16(),
        }}),
    };
    (status, axum::Json(body)).into_response()
}

fn parse(body: &Bytes) -> Result<Value, (StatusCode, String)> {
    serde_json::from_slice(body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("JSON inválido: {e}")))
}

/// The installed id `requested` names, of any kind, without loading it.
async fn resolve_any(ctx: &Ctx, requested: &str) -> Result<String, (StatusCode, String)> {
    let ids: Vec<String> = ctx
        .backend
        .models()
        .await
        .into_iter()
        .map(|m| m.id)
        .collect();
    names::resolve(requested, &ids).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!("o modelo \"{requested}\" não está instalado no BURO"),
        )
    })
}

/// Smallest context a request may ask for: below it no chat fits.
const MIN_NUM_CTX: u32 = 512;

/// A requested context limited to what the model supports.
fn clamp_context(requested: u32, model_max: u32) -> u32 {
    let c = requested.max(MIN_NUM_CTX);
    if model_max > 0 {
        c.min(model_max.max(MIN_NUM_CTX))
    } else {
        c
    }
}

/// Resolves and loads the requested model, of the kind the route needs,
/// with the context the client asked for (`num_ctx`, chat models only).
async fn open(
    ctx: &Ctx,
    requested: &str,
    embedding: bool,
    num_ctx: Option<u32>,
) -> Result<(String, Upstream), (StatusCode, String)> {
    let models = ctx.backend.models().await;
    let ids: Vec<String> = models
        .iter()
        .filter(|m| m.embedding == embedding)
        .map(|m| m.id.clone())
        .collect();
    let others: Vec<String> = models
        .iter()
        .filter(|m| m.embedding != embedding)
        .map(|m| m.id.clone())
        .collect();
    if names::resolve(requested, &ids).is_none() && names::resolve(requested, &others).is_some() {
        return Err((
            StatusCode::BAD_REQUEST,
            if embedding {
                format!("\"{requested}\" é um modelo de conversa; para embeddings use um modelo de embeddings (ex.: nomic-embed-text)")
            } else {
                format!("\"{requested}\" é um modelo de embeddings e não conversa; use-o em /v1/embeddings ou /api/embed")
            },
        ));
    }
    let id = names::resolve(requested, &ids).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!(
                "o modelo \"{requested}\" não está instalado no BURO; instalados: {}",
                if ids.is_empty() {
                    "nenhum".into()
                } else {
                    ids.join(", ")
                }
            ),
        )
    })?;
    let model_max = models
        .iter()
        .find(|m| m.id == id)
        .map_or(0, |m| m.context_length);
    let opts = LoadOptions {
        context: num_ctx
            .filter(|_| !embedding)
            .map(|c| clamp_context(c, model_max)),
    };
    let up = ctx
        .backend
        .load_with(&id, &opts)
        .await
        .map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e.to_string()))?;
    Ok((id, up))
}

/// `keep_alive: 0` on a request that was answered: frees the model once
/// the answer is out. Best effort: callers run it after the answer went
/// (in the streaming task, or spawned for a whole answer).
async fn unload_after(ctx: &Ctx, id: &str, keep: KeepAlive) {
    if keep != KeepAlive::Unload {
        return;
    }
    if let Err(e) = ctx.backend.unload(id).await {
        tracing::debug!(error = %e, "keep_alive 0: model not freed");
    }
}

/// The `data:` JSON values of an upstream SSE answer, until `[DONE]` or
/// the end. Dropping the stream drops the upstream response, and
/// llama-server stops generating.
fn sse_values(resp: reqwest::Response) -> impl futures_util::Stream<Item = Value> + Send {
    let bytes = resp.bytes_stream().boxed();
    futures_util::stream::unfold(
        (bytes, Vec::<u8>::new()),
        |(mut bytes, mut buf)| async move {
            loop {
                if let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = buf.drain(..=pos).collect();
                    let line = String::from_utf8_lossy(&line);
                    let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else {
                        continue;
                    };
                    if data == "[DONE]" {
                        return None;
                    }
                    if let Ok(v) = serde_json::from_str::<Value>(data) {
                        return Some((v, (bytes, buf)));
                    }
                    continue;
                }
                match bytes.next().await {
                    Some(Ok(chunk)) => buf.extend_from_slice(&chunk),
                    _ => return None,
                }
            }
        },
    )
}

/// A response body fed from a channel.
/// The next upstream value, or `None` at its end or as soon as the client
/// went away (`tx` closed). Watching `tx` matters while nothing is sent,
/// as when the model reasons and the client did not ask to see it: a
/// failed send would notice only at the first text.
async fn next_unless_gone<S>(
    values: &mut S,
    tx: &tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
) -> Option<Value>
where
    S: futures_util::Stream<Item = Value> + Unpin,
{
    tokio::select! {
        v = values.next() => v,
        () = tx.closed() => None,
    }
}

fn channel_body(
    rx: tokio::sync::mpsc::Receiver<Result<Bytes, std::io::Error>>,
    content_type: &'static str,
) -> Response {
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let mut out = Response::new(Body::from_stream(stream));
    out.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    out
}

async fn send(
    ctx: &Ctx,
    up: &Upstream,
    path: &str,
    mut body: Value,
) -> Result<reqwest::Response, (StatusCode, String)> {
    body["model"] = json!(up.model);
    let mut req = ctx.http.post(format!("{}{path}", up.endpoint)).json(&body);
    if let Some(k) = &up.api_key {
        req = req.bearer_auth(k);
    }
    let resp = req.send().await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            format!("o motor do BURO não respondeu: {e}"),
        )
    })?;
    if resp.status().is_success() {
        return Ok(resp);
    }
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let text = resp.text().await.unwrap_or_default();
    let message = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or(text);
    Err((status, message))
}

// ------------------------------------------------------------ handlers

async fn root(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return (s, m).into_response();
    }
    "BURO está rodando (API compatível com Ollama e OpenAI)".into_response()
}

async fn version(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::Ollama, s, &m);
    }
    axum::Json(json!({ "version": OLLAMA_API_VERSION })).into_response()
}

/// A stable 64-hex id per model (Ollama clients show its first 12 digits
/// and the `ollama` program fails without them).
fn digest(id: &str, size: u64) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(format!("{id}:{size}").as_bytes());
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn ollama_details(m: &ModelInfo) -> Value {
    json!({
        "format": "gguf",
        "family": m.family,
        "families": [m.family],
        "parameter_size": m.parameter_size,
        "quantization_level": m.quantization,
    })
}

async fn tags(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::Ollama, s, &m);
    }
    let models: Vec<Value> = ctx
        .backend
        .models()
        .await
        .iter()
        .map(|m| {
            let name = m.id.replacen('/', ":", 1);
            json!({
                "name": name,
                "model": name,
                "modified_at": m.modified_at.as_deref().unwrap_or("2026-01-01T00:00:00Z"),
                "size": m.size,
                "digest": digest(&m.id, m.size),
                "details": ollama_details(m),
            })
        })
        .collect();
    axum::Json(json!({ "models": models })).into_response()
}

/// What Ollama shows for a model kept loaded with no timer.
const NEVER_EXPIRES: &str = "2318-11-25T00:00:00Z";

/// Ollama's `/api/ps`: the models in memory now (chat and embeddings).
async fn ps(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::Ollama, s, &m);
    }
    let models = ctx.backend.models().await;
    let loaded: Vec<Value> = ctx
        .backend
        .loaded()
        .await
        .iter()
        .filter_map(|l| {
            let m = models.iter().find(|m| m.id == l.id)?;
            let name = m.id.replacen('/', ":", 1);
            Some(json!({
                "name": name,
                "model": name,
                "size": m.size,
                // The same digest as /api/tags: `ollama ps` prints 12 digits of it.
                "digest": digest(&m.id, m.size),
                "details": ollama_details(m),
                "expires_at": l.expires_at.as_deref().unwrap_or(NEVER_EXPIRES),
                "size_vram": l.size_vram.unwrap_or(m.size),
                "context_length": l.context_length.unwrap_or(m.context_length),
            }))
        })
        .collect();
    axum::Json(json!({ "models": loaded })).into_response()
}

async fn show(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::Ollama, s, &m);
    }
    let req = match parse(&body) {
        Ok(v) => v,
        Err((s, m)) => return error(Style::Ollama, s, &m),
    };
    let requested = req
        .get("model")
        .or_else(|| req.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let models = ctx.backend.models().await;
    let ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
    let Some(m) = names::resolve(requested, &ids).and_then(|id| models.iter().find(|m| m.id == id))
    else {
        return error(
            Style::Ollama,
            StatusCode::NOT_FOUND,
            &format!("o modelo \"{requested}\" não está instalado no BURO"),
        );
    };
    let mut caps = vec![if m.embedding {
        "embedding"
    } else {
        "completion"
    }];
    if m.tools {
        caps.push("tools");
    }
    if m.vision {
        caps.push("vision");
    }
    let arch = m.family.clone();
    axum::Json(json!({
        "modelfile": "",
        "parameters": "",
        "template": "",
        "details": ollama_details(m),
        "model_info": {
            "general.architecture": arch,
            format!("{arch}.context_length"): m.context_length,
        },
        "capabilities": caps,
    }))
    .into_response()
}

async fn openai_models(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::OpenAi, s, &m);
    }
    let data: Vec<Value> = ctx
        .backend
        .models()
        .await
        .iter()
        .map(|m| json!({ "id": m.id, "object": "model", "created": 0, "owned_by": "buro" }))
        .collect();
    axum::Json(json!({ "object": "list", "data": data })).into_response()
}

async fn openai_chat(state: Shared, headers: HeaderMap, body: Bytes) -> Response {
    openai_pass(state, headers, body, "/v1/chat/completions").await
}

async fn openai_completions(state: Shared, headers: HeaderMap, body: Bytes) -> Response {
    openai_pass(state, headers, body, "/v1/completions").await
}

/// OpenAI requests go to llama-server as they are (it speaks the same
/// API); only the model name changes. Streams pass through untouched.
async fn openai_pass(State(ctx): Shared, headers: HeaderMap, body: Bytes, path: &str) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::OpenAi, s, &m);
    }
    let mut req = match parse(&body) {
        Ok(v) => v,
        Err((s, m)) => return error(Style::OpenAi, s, &m),
    };
    let requested = req
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    // An extra some clients send (Ollama's `options.num_ctx`, or `num_ctx`):
    // the context to load the model with. Not for llama-server.
    let num_ctx = ollama::num_ctx(&req);
    if let Some(o) = req.as_object_mut() {
        o.remove("num_ctx");
        if let Some(opts) = o.get_mut("options").and_then(Value::as_object_mut) {
            opts.remove("num_ctx");
            if opts.is_empty() {
                o.remove("options");
            }
        }
    }
    let (id, up) = match open(&ctx, &requested, false, num_ctx).await {
        Ok(x) => x,
        Err((s, m)) => return error(Style::OpenAi, s, &m),
    };
    let resp = match send(&ctx, &up, path, req).await {
        Ok(r) => r,
        Err((s, m)) => {
            ctx.backend.record(path, &id, false);
            return error(Style::OpenAi, s, &m);
        }
    };
    ctx.backend.record(path, &id, true);
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| HeaderValue::from_bytes(v.as_bytes()).ok())
        .unwrap_or(HeaderValue::from_static("application/json"));
    let hold = up.hold.clone();
    let body = resp.bytes_stream().map(move |chunk| {
        let _in_use = &hold;
        chunk
    });
    let mut out = Response::new(Body::from_stream(body));
    out.headers_mut().insert(header::CONTENT_TYPE, content_type);
    out
}

async fn ollama_chat(state: Shared, headers: HeaderMap, body: Bytes) -> Response {
    ollama_pass(state, headers, body, Kind::Chat).await
}

async fn ollama_generate(state: Shared, headers: HeaderMap, body: Bytes) -> Response {
    ollama_pass(state, headers, body, Kind::Generate).await
}

fn ndjson_line(v: &Value) -> Bytes {
    let mut s = v.to_string();
    s.push('\n');
    Bytes::from(s)
}

async fn ollama_pass(State(ctx): Shared, headers: HeaderMap, body: Bytes, kind: Kind) -> Response {
    let started = Instant::now();
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::Ollama, s, &m);
    }
    let req = match parse(&body) {
        Ok(v) => v,
        Err((s, m)) => return error(Style::Ollama, s, &m),
    };
    let translated = match kind {
        Kind::Chat => ollama::chat_request(&req),
        Kind::Generate => ollama::generate_request(&req),
    };
    let t = match translated {
        Ok(t) => t,
        Err(m) => return error(Style::Ollama, StatusCode::BAD_REQUEST, &m),
    };
    let route = match kind {
        Kind::Chat => "/api/chat",
        Kind::Generate => "/api/generate",
    };
    if t.load_only && t.unload {
        // Checked before `open`, which would load the model it was asked
        // to free (and could push out the one BURO's chat is using).
        let id = match resolve_any(&ctx, &t.model).await {
            Ok(id) => id,
            Err((s, m)) => return error(Style::Ollama, s, &m),
        };
        let freed = ctx.backend.unload(&id).await;
        ctx.backend.record(route, &id, freed.is_ok());
        if let Err(e) = freed {
            return error(
                Style::Ollama,
                StatusCode::SERVICE_UNAVAILABLE,
                &e.to_string(),
            );
        }
        let mut s = StreamTranslator::new(kind, &t.model).timed(started, Duration::ZERO);
        let mut last = s.finish().pop().unwrap_or_default();
        last["done_reason"] = json!("unload");
        return axum::Json(last).into_response();
    }
    let (id, up) = match open(&ctx, &t.model, false, t.num_ctx).await {
        Ok(x) => x,
        Err((s, m)) => return error(Style::Ollama, s, &m),
    };
    let loaded_in = started.elapsed();
    let model = t.model.clone();
    let translator = move || StreamTranslator::new(kind, model).timed(started, loaded_in);
    if t.load_only {
        let mut last = translator().finish().pop().unwrap_or_default();
        last["done_reason"] = json!("load");
        return axum::Json(last).into_response();
    }
    let resp = match send(&ctx, &up, t.target.path(), t.body).await {
        Ok(r) => r,
        Err((s, m)) => {
            ctx.backend.record(route, &id, false);
            // llama-server refuses /infill for models without FIM tokens.
            let m = if t.target == Target::Infill && s == StatusCode::NOT_IMPLEMENTED {
                format!(
                    "o modelo \"{}\" não suporta inserção (suffix): {m}",
                    t.model
                )
            } else {
                m
            };
            return error(Style::Ollama, s, &m);
        }
    };
    ctx.backend.record(route, &id, true);
    let keep = t.keep_alive;
    if !t.stream {
        let answer = match resp.json::<Value>().await {
            Ok(v) => axum::Json(ollama::whole_with(translator(), &v)).into_response(),
            Err(e) => error(Style::Ollama, StatusCode::BAD_GATEWAY, &e.to_string()),
        };
        // Released first: the model is not freed while a request holds it.
        drop(up);
        if keep == KeepAlive::Unload {
            // The client gets the answer without waiting for the engine to
            // stop.
            let ctx = ctx.clone();
            tokio::spawn(async move { unload_after(&ctx, &id, keep).await });
        }
        return answer;
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(32);
    let hold = up.hold.clone();
    drop(up);
    let ctx = ctx.clone();
    tokio::spawn(async move {
        let in_use = hold;
        let mut tr = translator();
        let mut values = Box::pin(sse_values(resp));
        let sent = async {
            // Stops when the client goes away.
            while let Some(v) = next_unless_gone(&mut values, &tx).await {
                if let Some(e) = v.get("error") {
                    let msg = e
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("erro no motor");
                    let _ = tx.send(Ok(ndjson_line(&json!({ "error": msg })))).await;
                    return;
                }
                for l in tr.chunk(&v) {
                    if tx.send(Ok(ndjson_line(&l))).await.is_err() {
                        return;
                    }
                }
            }
            for l in tr.finish() {
                if tx.send(Ok(ndjson_line(&l))).await.is_err() {
                    return;
                }
            }
        };
        sent.await;
        // The answer ends for the client before the model is freed.
        drop(tx);
        drop(values);
        drop(in_use);
        unload_after(&ctx, &id, keep).await;
    });
    channel_body(rx, "application/x-ndjson")
}

async fn not_here(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::Ollama, s, &m);
    }
    error(
        Style::Ollama,
        StatusCode::NOT_IMPLEMENTED,
        "instale, apague e crie modelos pelo BURO (Descobrir → Modelos); a API só conversa",
    )
}

/// Embeddings of `inputs` from llama-server's OpenAI-style endpoint.
async fn embed(
    ctx: &Ctx,
    requested: &str,
    inputs: Value,
    route: &str,
) -> Result<(Value, String), (StatusCode, String)> {
    let (id, up) = open(ctx, requested, true, None).await?;
    let resp = send(ctx, &up, "/v1/embeddings", json!({ "input": inputs })).await;
    ctx.backend.record(route, &id, resp.is_ok());
    let v: Value = resp?
        .json()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok((v, id))
}

async fn openai_embeddings(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::OpenAi, s, &m);
    }
    let req = match parse(&body) {
        Ok(v) => v,
        Err((s, m)) => return error(Style::OpenAi, s, &m),
    };
    let model = req.get("model").and_then(Value::as_str).unwrap_or("");
    let input = req.get("input").cloned().unwrap_or(Value::Null);
    match embed(&ctx, model, input, "/v1/embeddings").await {
        Ok((mut v, id)) => {
            v["model"] = json!(id);
            axum::Json(v).into_response()
        }
        Err((s, m)) => error(Style::OpenAi, s, &m),
    }
}

fn vectors(v: &Value) -> Vec<Value> {
    let mut data = v
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    data.sort_by_key(|d| d.get("index").and_then(Value::as_u64).unwrap_or(0));
    data.into_iter()
        .map(|d| d.get("embedding").cloned().unwrap_or_default())
        .collect()
}

/// Ollama's `/api/embed`: `input` is a text or a list of texts.
async fn ollama_embed(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::Ollama, s, &m);
    }
    let req = match parse(&body) {
        Ok(v) => v,
        Err((s, m)) => return error(Style::Ollama, s, &m),
    };
    let model = req
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let input = req.get("input").cloned().unwrap_or(Value::Null);
    let started = std::time::Instant::now();
    match embed(&ctx, &model, input, "/api/embed").await {
        Ok((v, _)) => axum::Json(json!({
            "model": model,
            "embeddings": vectors(&v),
            "total_duration": started.elapsed().as_nanos() as u64,
            "prompt_eval_count": v.pointer("/usage/prompt_tokens").cloned().unwrap_or(json!(0)),
        }))
        .into_response(),
        Err((s, m)) => error(Style::Ollama, s, &m),
    }
}

/// The older `/api/embeddings`: one `prompt`, one `embedding`.
async fn ollama_embeddings_legacy(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::Ollama, s, &m);
    }
    let req = match parse(&body) {
        Ok(v) => v,
        Err((s, m)) => return error(Style::Ollama, s, &m),
    };
    let model = req
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let prompt = req.get("prompt").cloned().unwrap_or(json!(""));
    match embed(&ctx, &model, prompt, "/api/embeddings").await {
        Ok((v, _)) => axum::Json(json!({
            "embedding": vectors(&v).into_iter().next().unwrap_or_default(),
        }))
        .into_response(),
        Err((s, m)) => error(Style::Ollama, s, &m),
    }
}

/// A fresh `msg_…` id for an Anthropic answer.
fn message_id() -> String {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let h = Sha256::digest(format!("{nanos}:{n}").as_bytes());
    let hex: String = h.iter().take(12).map(|b| format!("{b:02x}")).collect();
    format!("msg_{hex}")
}

/// Checks and translates an Anthropic request.
fn anthropic_request(
    ctx: &Ctx,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<anthropic::Translated, (StatusCode, String)> {
    check(headers, &ctx.cfg)?;
    let req = parse(body)?;
    anthropic::request(&req).map_err(|m| (StatusCode::BAD_REQUEST, m))
}

/// Anthropic's Messages API (Claude Code, the Anthropic SDKs): whole
/// answers, or Anthropic's SSE events with `stream: true`.
async fn anthropic_messages(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    const ROUTE: &str = "/v1/messages";
    let t = match anthropic_request(&ctx, &headers, &body) {
        Ok(t) => t,
        Err((s, m)) => return error(Style::Anthropic, s, &m),
    };
    let (id, up) = match open(&ctx, &t.model, false, None).await {
        Ok(x) => x,
        Err((s, m)) => return error(Style::Anthropic, s, &m),
    };
    let resp = match send(&ctx, &up, "/v1/chat/completions", t.body).await {
        Ok(r) => r,
        Err((s, m)) => {
            ctx.backend.record(ROUTE, &id, false);
            return error(Style::Anthropic, s, &m);
        }
    };
    ctx.backend.record(ROUTE, &id, true);
    let msg_id = message_id();
    if !t.stream {
        return match resp.json::<Value>().await {
            Ok(v) => {
                axum::Json(anthropic::whole(&t.model, &msg_id, &v, t.thinking)).into_response()
            }
            Err(e) => error(Style::Anthropic, StatusCode::BAD_GATEWAY, &e.to_string()),
        };
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(32);
    let hold = up.hold.clone();
    let mut tr = anthropic::StreamTranslator::new(&t.model, msg_id, t.thinking);
    tokio::spawn(async move {
        let _in_use = hold;
        let event = |e: &anthropic::Event| Ok(Bytes::from(anthropic::sse(e)));
        for e in tr.start() {
            if tx.send(event(&e)).await.is_err() {
                return;
            }
        }
        let mut values = Box::pin(sse_values(resp));
        // Stops when the client goes away, even while nothing is sent.
        while let Some(v) = next_unless_gone(&mut values, &tx).await {
            if let Some(e) = v.get("error") {
                let message = e
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("erro no motor");
                let err = (
                    "error",
                    json!({ "type": "error", "error": { "type": "api_error", "message": message } }),
                );
                let _ = tx.send(event(&err)).await;
                return;
            }
            for e in tr.chunk(&v) {
                if tx.send(event(&e)).await.is_err() {
                    return;
                }
            }
        }
        for e in tr.finish() {
            if tx.send(event(&e)).await.is_err() {
                return;
            }
        }
    });
    channel_body(rx, "text/event-stream")
}

/// OpenAI's Responses API (Codex): a whole `response`, or the Responses
/// SSE events with `stream: true`.
async fn openai_responses(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    const ROUTE: &str = "/v1/responses";
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::OpenAi, s, &m);
    }
    let t = match parse(&body)
        .and_then(|req| responses::request(&req).map_err(|m| (StatusCode::BAD_REQUEST, m)))
    {
        Ok(t) => t,
        Err((s, m)) => return error(Style::OpenAi, s, &m),
    };
    let (id, up) = match open(&ctx, &t.model, false, None).await {
        Ok(x) => x,
        Err((s, m)) => return error(Style::OpenAi, s, &m),
    };
    let resp = match send(&ctx, &up, "/v1/chat/completions", t.body).await {
        Ok(r) => r,
        Err((s, m)) => {
            ctx.backend.record(ROUTE, &id, false);
            return error(Style::OpenAi, s, &m);
        }
    };
    ctx.backend.record(ROUTE, &id, true);
    let resp_id = message_id().trim_start_matches("msg_").to_string();
    if !t.stream {
        return match resp.json::<Value>().await {
            Ok(v) => axum::Json(responses::whole(&t.model, &resp_id, &v)).into_response(),
            Err(e) => error(Style::OpenAi, StatusCode::BAD_GATEWAY, &e.to_string()),
        };
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(32);
    let hold = up.hold.clone();
    let mut tr = responses::StreamTranslator::new(&t.model, resp_id);
    tokio::spawn(async move {
        let _in_use = hold;
        let event = |e: &responses::Event| Ok(Bytes::from(responses::sse(e)));
        for e in tr.start() {
            if tx.send(event(&e)).await.is_err() {
                return;
            }
        }
        let mut values = Box::pin(sse_values(resp));
        // Stops when the client goes away, even while nothing is sent.
        while let Some(v) = next_unless_gone(&mut values, &tx).await {
            if let Some(e) = v.get("error") {
                let message = e
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("erro no motor");
                let _ = tx.send(event(&tr.failed(message))).await;
                return;
            }
            for e in tr.chunk(&v) {
                if tx.send(event(&e)).await.is_err() {
                    return;
                }
            }
        }
        for e in tr.finish() {
            if tx.send(event(&e)).await.is_err() {
                return;
            }
        }
    });
    channel_body(rx, "text/event-stream")
}

/// Anthropic's token count: the model's chat template applied by
/// llama-server (`/apply-template`), then tokenized (`/tokenize`). Loads
/// the model, as the next message would.
async fn anthropic_count_tokens(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    const ROUTE: &str = "/v1/messages/count_tokens";
    let t = match anthropic_request(&ctx, &headers, &body) {
        Ok(t) => t,
        Err((s, m)) => return error(Style::Anthropic, s, &m),
    };
    let (id, up) = match open(&ctx, &t.model, false, None).await {
        Ok(x) => x,
        Err((s, m)) => return error(Style::Anthropic, s, &m),
    };
    let counted = async {
        let mut body = t.body;
        if let Some(o) = body.as_object_mut() {
            o.remove("stream");
            o.remove("stream_options");
        }
        let v: Value = send(&ctx, &up, "/apply-template", body)
            .await?
            .json()
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
        let prompt = v.get("prompt").and_then(Value::as_str).unwrap_or("");
        let v: Value = send(
            &ctx,
            &up,
            "/tokenize",
            // The template already wrote BOS and the other special tokens
            // (as text, which /tokenize parses): adding them again counts
            // one too many.
            json!({ "content": prompt, "add_special": false }),
        )
        .await?
        .json()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
        Ok::<usize, (StatusCode, String)>(
            v.get("tokens")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
        )
    }
    .await;
    ctx.backend.record(ROUTE, &id, counted.is_ok());
    match counted {
        Ok(n) => axum::Json(json!({ "input_tokens": n })).into_response(),
        Err((s, m)) => error(Style::Anthropic, s, &m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_hosts_and_non_web_origins_pass() {
        for h in [
            "localhost:11434",
            "127.0.0.1:11434",
            "[::1]:11434",
            "LOCALHOST",
            "127.0.0.1",
        ] {
            assert!(is_local_host(h), "{h}");
        }
        for h in [
            "evil.com",
            "127.0.0.1.evil.com:11434",
            "192.168.0.5:11434",
            "[::2]:1",
        ] {
            assert!(!is_local_host(h), "{h}");
        }
        for o in [
            "http://localhost:3000",
            "https://127.0.0.1",
            "vscode-webview://abc",
            "app://obsidian.md",
            "tauri://localhost",
        ] {
            assert!(origin_allowed(o), "{o}");
        }
        for o in [
            "https://evil.com",
            "null",
            "http://localhost.evil.com",
            "chrome-extension://x",
        ] {
            assert!(!origin_allowed(o), "{o}");
        }
    }

    #[test]
    fn containers_and_loopback_names_pass_the_host_check_only() {
        for h in [
            "host.docker.internal:11434",
            "gateway.docker.internal",
            "buro.localhost:11434",
            "127.0.0.2:11434",
            "[::ffff:127.0.0.1]:11434",
            "::1",
            "localhost:11434",
        ] {
            assert!(host_allowed(h), "{h}");
        }
        for h in [
            "evil.com",
            "127.0.0.1.evil.com:11434",
            "internal.evil.com",
            "localhost.evil.com",
            "192.168.0.5:11434",
            "[::2]:1",
        ] {
            assert!(!host_allowed(h), "{h}");
        }
        // A web page cannot pass as one of those names.
        for o in ["http://host.docker.internal", "http://x.localhost:3000"] {
            assert!(!origin_allowed(o), "{o}");
        }
    }

    #[test]
    fn lan_mode_adds_private_addresses_and_own_names_only() {
        let names = vec!["meu-pc".to_string(), "meu-pc.local".to_string()];
        for h in [
            "192.168.0.5:11434",
            "10.1.2.3",
            "172.20.0.9:8080",
            "169.254.10.1:11434",
            "MEU-PC:11434",
            "meu-pc.local",
            "[::ffff:192.168.0.5]:11434",
        ] {
            assert!(lan_host_allowed(h, &names), "{h}");
        }
        for h in [
            "8.8.8.8:11434",
            "172.32.0.1",
            "evil.com",
            "meu-pc.evil.com",
            "192.168.0.5.evil.com",
            "[fe80::1]:11434",
            "",
        ] {
            assert!(!lan_host_allowed(h, &names), "{h}");
        }
        let headers = |host: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, HeaderValue::from_str(host).unwrap());
            h
        };
        let off = Config::default();
        assert!(check_place(&headers("192.168.0.5:11434"), &off).is_err());
        let on = Config {
            api_key: Some("k".into()),
            lan: true,
            host_names: names,
        };
        assert!(check_place(&headers("192.168.0.5:11434"), &on).is_ok());
        assert!(check_place(&headers("evil.com"), &on).is_err());
        // Web pages stay out, even from the local network.
        let mut h = headers("192.168.0.5:11434");
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://192.168.0.7"),
        );
        assert!(check_place(&h, &on).is_err());
    }

    #[test]
    fn contexts_are_clamped_to_the_model() {
        assert_eq!(clamp_context(16_384, 131_072), 16_384);
        assert_eq!(clamp_context(1_000_000, 8192), 8192);
        assert_eq!(clamp_context(10, 8192), MIN_NUM_CTX);
        assert_eq!(clamp_context(4096, 0), 4096);
    }

    #[test]
    fn anthropic_error_types() {
        assert_eq!(
            anthropic_error_type(StatusCode::BAD_REQUEST),
            "invalid_request_error"
        );
        assert_eq!(
            anthropic_error_type(StatusCode::UNAUTHORIZED),
            "authentication_error"
        );
        assert_eq!(
            anthropic_error_type(StatusCode::NOT_FOUND),
            "not_found_error"
        );
        assert_eq!(
            anthropic_error_type(StatusCode::SERVICE_UNAVAILABLE),
            "api_error"
        );
        assert!(message_id().starts_with("msg_"));
        assert_ne!(message_id(), message_id());
    }

    #[test]
    fn key_comparison() {
        assert!(constant_eq(b"abc", b"abc"));
        assert!(!constant_eq(b"abc", b"abd"));
        assert!(!constant_eq(b"abc", b"ab"));
    }
}
