//! Anthropic's Messages API.

use crate::engine::{json_of, open, send, Served};
use crate::error::{parse, ApiError, Style};
use crate::guard::check;
use crate::ollama::KeepAlive;
use crate::stream::{respond, Chunk, Translator};
use crate::{anthropic, unique_id, Ctx, Shared, Upstream};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use std::sync::Arc;

/// Checks and translates an Anthropic request.
fn translated(
    ctx: &Ctx,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<anthropic::Translated, ApiError> {
    check(headers, &ctx.cfg)?;
    anthropic::request(&parse(body)?).map_err(ApiError::bad_request)
}

impl Translator for anthropic::StreamTranslator {
    fn start(&mut self, out: &mut Vec<u8>) {
        write(&anthropic::StreamTranslator::start(self), out);
    }
    fn chunk(&mut self, chunk: &Chunk, out: &mut Vec<u8>) {
        write(&anthropic::StreamTranslator::chunk(self, &chunk.json), out);
    }
    fn finish(&mut self, out: &mut Vec<u8>) -> Result<(), ApiError> {
        let end = anthropic::StreamTranslator::finish(self).map_err(ApiError::engine)?;
        write(&end, out);
        Ok(())
    }
    fn failed(&mut self, error: &ApiError, out: &mut Vec<u8>) {
        write(&[("error", error.body(Style::Anthropic))], out);
    }
}

fn write(events: &[anthropic::Event], out: &mut Vec<u8>) {
    for e in events {
        out.extend_from_slice(anthropic::sse(e).as_bytes());
    }
}

/// Anthropic's Messages API (Claude Code, the Anthropic SDKs): whole
/// answers, or Anthropic's SSE events with `stream: true`.
pub(crate) async fn anthropic_messages(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    messages(&ctx, &headers, &body)
        .await
        .unwrap_or_else(|e| e.response(Style::Anthropic))
}

async fn messages(ctx: &Arc<Ctx>, headers: &HeaderMap, body: &Bytes) -> Result<Response, ApiError> {
    let mut t = translated(ctx, headers, body)?;
    let (id, up) = open(ctx, &t.model, false, None).await?;
    let mut served = Served::new(ctx, "/v1/messages", id, &up, KeepAlive::Default);
    let resp = send(ctx, &up, "/v1/chat/completions", &mut t.body)
        .await
        .inspect_err(|_| served.failed())?;
    let msg_id = unique_id("msg");
    if t.stream {
        let tr = anthropic::StreamTranslator::new(&t.model, msg_id, t.thinking);
        return Ok(respond(resp, served, tr, "text/event-stream"));
    }
    let answer = json_of(resp)
        .await
        .and_then(|v| anthropic::whole(&t.model, &msg_id, &v, t.thinking).map_err(ApiError::engine))
        .inspect_err(|_| served.failed())?;
    Ok(axum::Json(answer).into_response())
}

/// Anthropic's token count: the model's chat template applied by
/// llama-server (`/apply-template`), then tokenized (`/tokenize`). Loads
/// the model, as the next message would.
pub(crate) async fn anthropic_count_tokens(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let counted = async {
        let t = translated(&ctx, &headers, &body)?;
        let (id, up) = open(&ctx, &t.model, false, None).await?;
        let route = "/v1/messages/count_tokens";
        let mut served = Served::new(&ctx, route, id, &up, KeepAlive::Default);
        count_tokens(&ctx, &up, t.body)
            .await
            .inspect_err(|_| served.failed())
    }
    .await;
    match counted {
        Ok(n) => axum::Json(json!({ "input_tokens": n })).into_response(),
        Err(e) => e.response(Style::Anthropic),
    }
}

/// How many tokens a chat request takes with the model's template.
async fn count_tokens(ctx: &Ctx, up: &Upstream, mut body: Value) -> Result<u64, ApiError> {
    if let Some(o) = body.as_object_mut() {
        o.remove("stream");
        o.remove("stream_options");
    }
    let v = json_of(send(ctx, up, "/apply-template", &mut body).await?).await?;
    let prompt = v.get("prompt").and_then(Value::as_str).unwrap_or("");
    // The template already wrote BOS and the other special tokens (as text,
    // which /tokenize parses): adding them again counts one too many.
    let mut body = json!({ "content": prompt, "add_special": false });
    let v = json_of(send(ctx, up, "/tokenize", &mut body).await?).await?;
    let tokens = v.get("tokens").and_then(Value::as_array);
    Ok(tokens.map_or(0, |t| t.len() as u64))
}
