//! BURO's local model API. Editors and other apps on this computer use the
//! models installed in BURO the way they use Ollama or LM Studio:
//! OpenAI-compatible (`/v1/models`, `/v1/chat/completions`,
//! `/v1/completions`) and Ollama-compatible (`/api/tags`, `/api/chat`,
//! `/api/generate`, `/api/show`, `/api/version`).
//!
//! Only chat: no tools of BURO, files, terminal or agent are reachable
//! from here. The server listens on 127.0.0.1 only, refuses requests whose
//! `Host` is not local (DNS rebinding) and whose `Origin` is a web site, so
//! a page in the browser cannot use the models. A key can be required.

pub mod names;
pub mod ollama;

use async_trait::async_trait;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use futures_util::StreamExt;
use ollama::{Kind, StreamTranslator, Target};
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

/// What the API needs from BURO.
#[async_trait]
pub trait Backend: Send + Sync {
    /// Installed chat models, the preferred variant of each family first.
    async fn models(&self) -> Vec<ModelInfo>;
    /// Loads `id` (one of [`Backend::models`]) with BURO's settings.
    async fn load(&self, id: &str) -> Result<Upstream, BackendError>;
    /// Frees `id` (chat or embedding) if it is loaded and no answer is in
    /// progress (`keep_alive: 0`, `ollama stop`). Never loads anything.
    async fn unload(&self, _id: &str) -> Result<(), BackendError> {
        Ok(())
    }
    /// One request served (for the audit log; never the content).
    fn record(&self, _route: &str, _model: &str, _ok: bool) {}
}

#[derive(Debug, Clone, Default)]
pub struct Config {
    /// When set, `Authorization: Bearer <key>` is required.
    pub api_key: Option<String>,
}

struct Ctx {
    backend: Arc<dyn Backend>,
    cfg: Config,
    http: reqwest::Client,
}

type Shared = State<Arc<Ctx>>;

/// Listens on 127.0.0.1 only.
pub async fn bind(port: u16) -> std::io::Result<tokio::net::TcpListener> {
    tokio::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await
}

/// Serves until `shutdown` is cancelled.
pub async fn serve(
    listener: tokio::net::TcpListener,
    backend: Arc<dyn Backend>,
    cfg: Config,
    shutdown: CancellationToken,
) -> std::io::Result<()> {
    axum::serve(listener, router(backend, cfg))
        .with_graceful_shutdown(async move { shutdown.cancelled().await })
        .await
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
        .route("/api/show", post(show))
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
        .layer(axum::middleware::from_fn(cors))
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
fn check_place(headers: &HeaderMap) -> Result<(), (StatusCode, String)> {
    let text = |h: header::HeaderName| headers.get(h).and_then(|v| v.to_str().ok());
    if let Some(host) = text(header::HOST) {
        if !host_allowed(host) {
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
    check_place(headers)?;
    let text = |h: header::HeaderName| headers.get(h).and_then(|v| v.to_str().ok());
    if let Some(key) = &cfg.api_key {
        let sent = text(header::AUTHORIZATION)
            .and_then(|a| a.strip_prefix("Bearer "))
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
x-stainless-timeout, x-stainless-async";

/// CORS for the origins [`origin_allowed`] lets in (Obsidian, Tauri and
/// VS Code webviews, local pages): without it their browsers drop every
/// answer, and the `OPTIONS` preflight would get 405 from the routes.
/// Refused origins never get CORS headers.
async fn cors(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .filter(|o| o.to_str().is_ok_and(origin_allowed))
        .cloned();
    let mut resp = if req.method() == axum::http::Method::OPTIONS {
        match check_place(req.headers()) {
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
}

fn error(style: Style, status: StatusCode, message: &str) -> Response {
    let body = match style {
        Style::Ollama => json!({ "error": message }),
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

/// Resolves and loads the requested model, of the kind the route needs.
async fn open(
    ctx: &Ctx,
    requested: &str,
    embedding: bool,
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
    let up = ctx
        .backend
        .load(&id)
        .await
        .map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e.to_string()))?;
    Ok((id, up))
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
    let req = match parse(&body) {
        Ok(v) => v,
        Err((s, m)) => return error(Style::OpenAi, s, &m),
    };
    let requested = req
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let (id, up) = match open(&ctx, &requested, false).await {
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
    let (id, up) = match open(&ctx, &t.model, false).await {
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
    if !t.stream {
        return match resp.json::<Value>().await {
            Ok(v) => axum::Json(ollama::whole_with(translator(), &v)).into_response(),
            Err(e) => error(Style::Ollama, StatusCode::BAD_GATEWAY, &e.to_string()),
        };
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(32);
    let hold = up.hold.clone();
    tokio::spawn(async move {
        let _in_use = hold;
        let mut tr = translator();
        let mut bytes = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::new();
        // Stops when the client goes away (send fails): dropping the
        // upstream response makes llama-server stop generating.
        'read: while let Some(chunk) = bytes.next().await {
            let Ok(chunk) = chunk else { break };
            buf.extend_from_slice(&chunk);
            while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line);
                let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else {
                    continue;
                };
                if data == "[DONE]" {
                    break 'read;
                }
                let Ok(v) = serde_json::from_str::<Value>(data) else {
                    continue;
                };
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
        }
        for l in tr.finish() {
            if tx.send(Ok(ndjson_line(&l))).await.is_err() {
                return;
            }
        }
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let mut out = Response::new(Body::from_stream(stream));
    out.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-ndjson"),
    );
    out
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
    let (id, up) = open(ctx, requested, true).await?;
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
    fn key_comparison() {
        assert!(constant_eq(b"abc", b"abc"));
        assert!(!constant_eq(b"abc", b"abd"));
        assert!(!constant_eq(b"abc", b"ab"));
    }
}
