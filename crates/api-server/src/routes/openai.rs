//! OpenAI's chat, completions and Responses APIs.

use super::message_id;
use crate::engine::{channel_body, next_unless_gone, open, send, sse_values};
use crate::error::{error, parse, Style};
use crate::guard::check;
use crate::{ollama, responses, Shared};
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use serde_json::Value;

pub(crate) async fn openai_chat(state: Shared, headers: HeaderMap, body: Bytes) -> Response {
    openai_pass(state, headers, body, "/v1/chat/completions").await
}

pub(crate) async fn openai_completions(state: Shared, headers: HeaderMap, body: Bytes) -> Response {
    openai_pass(state, headers, body, "/v1/completions").await
}

/// OpenAI requests go to llama-server as they are (it speaks the same
/// API); only the model name changes. Streams pass through untouched.
pub(crate) async fn openai_pass(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
    path: &str,
) -> Response {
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

/// OpenAI's Responses API (Codex): a whole `response`, or the Responses
/// SSE events with `stream: true`.
pub(crate) async fn openai_responses(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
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
