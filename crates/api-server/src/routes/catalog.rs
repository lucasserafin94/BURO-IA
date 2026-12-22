//! What is installed and running: versions, model lists and details.

use crate::error::{error, parse, Style};
use crate::guard::check;
use crate::{names, ModelInfo, Shared, OLLAMA_API_VERSION};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

pub(crate) async fn root(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return (s, m).into_response();
    }
    "BURO está rodando (API compatível com Ollama e OpenAI)".into_response()
}

pub(crate) async fn version(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::Ollama, s, &m);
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

pub(crate) async fn tags(State(ctx): Shared, headers: HeaderMap) -> Response {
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
pub(crate) const NEVER_EXPIRES: &str = "2318-11-25T00:00:00Z";

/// Ollama's `/api/ps`: the models in memory now (chat and embeddings).
pub(crate) async fn ps(State(ctx): Shared, headers: HeaderMap) -> Response {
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

pub(crate) async fn show(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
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

pub(crate) async fn openai_models(State(ctx): Shared, headers: HeaderMap) -> Response {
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

pub(crate) async fn not_here(State(ctx): Shared, headers: HeaderMap) -> Response {
    if let Err((s, m)) = check(&headers, &ctx.cfg) {
        return error(Style::Ollama, s, &m);
    }
    error(
        Style::Ollama,
        StatusCode::NOT_IMPLEMENTED,
        "instale, apague e crie modelos pelo BURO (Descobrir → Modelos); a API só conversa",
    )
}
