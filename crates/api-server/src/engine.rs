//! The way to the engine: which model a request means, loading it, and
//! talking to its `llama-server`.

use crate::ollama::KeepAlive;
use crate::{names, Ctx, LoadOptions, Upstream};
use axum::body::{Body, Bytes};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::Response;
use futures_util::StreamExt;
use serde_json::{json, Value};

/// The installed id `requested` names, of any kind, without loading it.
pub(crate) async fn resolve_any(
    ctx: &Ctx,
    requested: &str,
) -> Result<String, (StatusCode, String)> {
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
pub(crate) const MIN_NUM_CTX: u32 = 512;

/// A requested context limited to what the model supports.
pub(crate) fn clamp_context(requested: u32, model_max: u32) -> u32 {
    let c = requested.max(MIN_NUM_CTX);
    if model_max > 0 {
        c.min(model_max.max(MIN_NUM_CTX))
    } else {
        c
    }
}

/// Resolves and loads the requested model, of the kind the route needs,
/// with the context the client asked for (`num_ctx`, chat models only).
pub(crate) async fn open(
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
pub(crate) async fn unload_after(ctx: &Ctx, id: &str, keep: KeepAlive) {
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
pub(crate) fn sse_values(
    resp: reqwest::Response,
) -> impl futures_util::Stream<Item = Value> + Send {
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
pub(crate) async fn next_unless_gone<S>(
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

pub(crate) fn channel_body(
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

pub(crate) async fn send(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contexts_are_clamped_to_the_model() {
        assert_eq!(clamp_context(16_384, 131_072), 16_384);
        assert_eq!(clamp_context(1_000_000, 8192), 8192);
        assert_eq!(clamp_context(10, 8192), MIN_NUM_CTX);
        assert_eq!(clamp_context(4096, 0), 4096);
    }
}
