//! OpenAI's chat, completions and Responses APIs.

use crate::engine::{json_of, open, send, Served};
use crate::error::{parse, ApiError, Style};
use crate::guard::check;
use crate::ollama::{self, KeepAlive};
use crate::stream::{failed_answer, respond, Chunk, Translator};
use crate::{responses, unique_id, Ctx, Shared};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use std::sync::Arc;

pub(crate) async fn openai_chat(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    pass(&ctx, &headers, &body, "/v1/chat/completions")
        .await
        .unwrap_or_else(|e| e.response(Style::OpenAi))
}

pub(crate) async fn openai_completions(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    pass(&ctx, &headers, &body, "/v1/completions")
        .await
        .unwrap_or_else(|e| e.response(Style::OpenAi))
}

/// The engine's chunks as they are (it speaks the same API). Only the
/// ending is BURO's: `[DONE]` or an error.
struct PassThrough;

impl Translator for PassThrough {
    fn chunk(&mut self, chunk: &Chunk, out: &mut Vec<u8>) {
        data(&chunk.raw, out);
    }
    fn finish(&mut self, out: &mut Vec<u8>) -> Result<(), ApiError> {
        data("[DONE]", out);
        Ok(())
    }
    fn failed(&mut self, error: &ApiError, out: &mut Vec<u8>) {
        data(&error.body(Style::OpenAi).to_string(), out);
    }
}

fn data(text: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(b"data: ");
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(b"\n\n");
}

/// OpenAI requests go to llama-server as they are (it speaks the same
/// API); only the model name changes, and answers come back untouched.
async fn pass(
    ctx: &Arc<Ctx>,
    headers: &HeaderMap,
    body: &Bytes,
    path: &'static str,
) -> Result<Response, ApiError> {
    check(headers, &ctx.cfg)?;
    let mut req = parse(body)?;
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
    let stream = req.get("stream").and_then(Value::as_bool) == Some(true);
    let (id, up) = open(ctx, &requested, false, num_ctx).await?;
    let mut served = Served::new(ctx, path, id, &up, KeepAlive::Default);
    let resp = send(ctx, &up, path, &mut req)
        .await
        .inspect_err(|_| served.failed())?;
    if stream {
        return Ok(respond(resp, served, PassThrough, "text/event-stream"));
    }
    let answer = json_of(resp).await.inspect_err(|_| served.failed())?;
    Ok(axum::Json(answer).into_response())
}

impl Translator for responses::StreamTranslator {
    fn start(&mut self, out: &mut Vec<u8>) {
        write(&responses::StreamTranslator::start(self), out);
    }
    fn chunk(&mut self, chunk: &Chunk, out: &mut Vec<u8>) {
        write(&responses::StreamTranslator::chunk(self, &chunk.json), out);
    }
    fn finish(&mut self, out: &mut Vec<u8>) -> Result<(), ApiError> {
        write(&responses::StreamTranslator::finish(self), out);
        Ok(())
    }
    fn failed(&mut self, error: &ApiError, out: &mut Vec<u8>) {
        let code = error.code.unwrap_or("server_error");
        let e = responses::StreamTranslator::failed(self, code, &error.message);
        write(&[e], out);
    }
}

fn write(events: &[responses::Event], out: &mut Vec<u8>) {
    for e in events {
        out.extend_from_slice(responses::sse(e).as_bytes());
    }
}

/// OpenAI's Responses API (Codex): a whole `response`, or the Responses
/// SSE events with `stream: true`.
pub(crate) async fn openai_responses(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    create_response(&ctx, &headers, &body)
        .await
        .unwrap_or_else(|e| e.response(Style::OpenAi))
}

async fn create_response(
    ctx: &Arc<Ctx>,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, ApiError> {
    check(headers, &ctx.cfg)?;
    let req = parse(body)?;
    // Refused, not ignored: the model would answer without the
    // conversation the client believes it has.
    for field in ["previous_response_id", "conversation"] {
        if req.get(field).is_some_and(|v| !v.is_null()) {
            return Err(ApiError::unsupported(
                field,
                format!("o BURO não guarda respostas entre pedidos (\"{field}\"); envie a conversa inteira em \"input\""),
            ));
        }
    }
    let mut t = responses::request(&req).map_err(ApiError::bad_request)?;
    let (id, up) = open(ctx, &t.model, false, None).await?;
    let mut served = Served::new(ctx, "/v1/responses", id, &up, KeepAlive::Default);
    let resp_id = unique_id("resp").trim_start_matches("resp_").to_string();
    let mut tr = responses::StreamTranslator::new(&t.model, resp_id.clone());
    let resp = match send(ctx, &up, "/v1/chat/completions", &mut t.body).await {
        Ok(r) => r,
        Err(e) => {
            served.failed();
            // Codex compacts the conversation on this event's code and
            // gives up on a plain 400.
            if t.stream && e.overflow.is_some() {
                return Ok(failed_answer(&mut tr, &e, "text/event-stream"));
            }
            return Err(e);
        }
    };
    if t.stream {
        return Ok(respond(resp, served, tr, "text/event-stream"));
    }
    let answer = json_of(resp).await.inspect_err(|_| served.failed())?;
    Ok(axum::Json(responses::whole(&t.model, &resp_id, &answer)).into_response())
}
