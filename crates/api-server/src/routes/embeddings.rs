//! Embeddings in OpenAI's and Ollama's forms.

use crate::engine::{open, send};
use crate::error::{error, parse, Style};
use crate::guard::check;
use crate::{Ctx, Shared};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

/// Embeddings of `inputs` from llama-server's OpenAI-style endpoint.
pub(crate) async fn embed(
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

pub(crate) async fn openai_embeddings(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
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

pub(crate) fn vectors(v: &Value) -> Vec<Value> {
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
pub(crate) async fn ollama_embed(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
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
pub(crate) async fn ollama_embeddings_legacy(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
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
