//! Anthropic's Messages API.

use super::message_id;
use crate::engine::{channel_body, next_unless_gone, open, send, sse_values};
use crate::error::{error, parse, Style};
use crate::guard::check;
use crate::{anthropic, Ctx, Shared};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

/// Checks and translates an Anthropic request.
pub(crate) fn anthropic_request(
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
pub(crate) async fn anthropic_messages(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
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

/// Anthropic's token count: the model's chat template applied by
/// llama-server (`/apply-template`), then tokenized (`/tokenize`). Loads
/// the model, as the next message would.
pub(crate) async fn anthropic_count_tokens(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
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
