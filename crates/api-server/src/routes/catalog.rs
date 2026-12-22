//! What is installed and running: versions, model lists and details.

use crate::error::{parse, ApiError, Style};
use crate::guard::check;
use crate::{names, ModelInfo, Shared, OLLAMA_API_VERSION};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

pub(crate) async fn root(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err(e) = check(&headers, &ctx.cfg) {
        return (e.status, e.message).into_response();
    }
    "BURO está rodando (API compatível com Ollama e OpenAI)".into_response()
}

pub(crate) async fn version(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err(e) = check(&headers, &ctx.cfg) {
        return e.response(Style::Ollama);
    }
    axum::Json(json!({ "version": OLLAMA_API_VERSION })).into_response()
}

/// A stable 64-hex id per model (Ollama clients show its first 12 digits
/// and the `ollama` program fails without them).
pub(crate) fn digest(id: &str, size: u64) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(format!("{id}:{size}").as_bytes());
    h.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn ollama_details(m: &ModelInfo) -> Value {
    json!({
        "format": "gguf",
        "family": m.family,
        "families": [m.family],
        "parameter_size": m.parameter_size,
        "quantization_level": m.quantization,
    })
}

/// What a model can do, in Ollama's words.
fn capabilities(m: &ModelInfo) -> Vec<&'static str> {
    if m.embedding {
        return vec!["embedding"];
    }
    let mut caps = vec!["completion"];
    for (has, name) in [
        (m.tools, "tools"),
        (m.insert, "insert"),
        (m.vision, "vision"),
        (m.thinking, "thinking"),
    ] {
        if has {
            caps.push(name);
        }
    }
    caps
}

pub(crate) async fn tags(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err(e) = check(&headers, &ctx.cfg) {
        return e.response(Style::Ollama);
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
                "capabilities": capabilities(m),
            })
        })
        .collect();
    axum::Json(json!({ "models": models })).into_response()
}

/// What Ollama shows for a model kept loaded with no timer.
pub(crate) const NEVER_EXPIRES: &str = "2318-11-25T00:00:00Z";

/// Ollama's `/api/ps`: the models in memory now (chat and embeddings).
pub(crate) async fn ps(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err(e) = check(&headers, &ctx.cfg) {
        return e.response(Style::Ollama);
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

pub(crate) async fn show(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(e) = check(&headers, &ctx.cfg) {
        return e.response(Style::Ollama);
    }
    let req = match parse(&body) {
        Ok(v) => v,
        Err(e) => return e.response(Style::Ollama),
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
        return ApiError::new(
            StatusCode::NOT_FOUND,
            format!("o modelo \"{requested}\" não está instalado no BURO"),
        )
        .response(Style::Ollama);
    };
    let arch = m.architecture.as_ref().unwrap_or(&m.family);
    axum::Json(json!({
        "modelfile": "",
        "parameters": "",
        "template": "",
        "details": ollama_details(m),
        "model_info": {
            "general.architecture": arch,
            format!("{arch}.context_length"): m.context_length,
        },
        "capabilities": capabilities(m),
    }))
    .into_response()
}

pub(crate) async fn openai_models(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err(e) = check(&headers, &ctx.cfg) {
        return e.response(Style::OpenAi);
    }
    let models = ctx.backend.models().await;
    let data: Vec<Value> = models.iter().map(openai_entry).collect();
    axum::Json(json!({ "object": "list", "data": data })).into_response()
}

fn openai_entry(m: &ModelInfo) -> Value {
    json!({ "id": m.id, "object": "model", "created": 0, "owned_by": "buro" })
}

/// `GET /v1/models/{id}`: SDKs check a model with it before using it.
pub(crate) async fn openai_model(
    State(ctx): Shared,
    headers: HeaderMap,
    Path(requested): Path<String>,
) -> Response {
    if let Err(e) = check(&headers, &ctx.cfg) {
        return e.response(Style::OpenAi);
    }
    let models = ctx.backend.models().await;
    let ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
    match names::resolve(&requested, &ids).and_then(|id| models.iter().find(|m| m.id == id)) {
        Some(m) => axum::Json(openai_entry(m)).into_response(),
        None => ApiError::new(
            StatusCode::NOT_FOUND,
            format!("o modelo \"{requested}\" não está instalado no BURO"),
        )
        .response(Style::OpenAi),
    }
}

/// The API a path belongs to, by its error format.
fn style_of(path: &str) -> Style {
    if path.starts_with("/v1/messages") {
        Style::Anthropic
    } else if path.starts_with("/v1/") {
        Style::OpenAi
    } else {
        Style::Ollama
    }
}

/// A path BURO does not serve: JSON, as clients parse every error.
pub(crate) async fn unknown_route(
    State(ctx): Shared,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
) -> Response {
    let style = style_of(uri.path());
    if let Err(e) = check(&headers, &ctx.cfg) {
        return e.response(style);
    }
    ApiError {
        code: Some("unknown_url"),
        ..ApiError::new(
            StatusCode::NOT_FOUND,
            format!("a API do BURO não tem {method} {}", uri.path()),
        )
    }
    .response(style)
}

/// A path BURO serves, with another method.
pub(crate) async fn wrong_method(
    State(ctx): Shared,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
) -> Response {
    let style = style_of(uri.path());
    if let Err(e) = check(&headers, &ctx.cfg) {
        return e.response(style);
    }
    ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        format!("{} não aceita {method}", uri.path()),
    )
    .response(style)
}

pub(crate) async fn not_here(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err(e) = check(&headers, &ctx.cfg) {
        return e.response(Style::Ollama);
    }
    ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        "instale, apague e crie modelos pelo BURO (Descobrir → Modelos); a API só conversa",
    )
    .response(Style::Ollama)
}
