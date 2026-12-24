//! Ollama's `/api/chat` and `/api/generate`.

use crate::engine::{json_of, open, resolve_any, send, Served};
use crate::error::{parse, ApiError, Style};
use crate::guard::check;
use crate::ollama::{self, KeepAlive, Kind, StreamTranslator, Target};
use crate::stream::{respond, Chunk, Translator};
use crate::truncate::send_trimmed;
use crate::{Ctx, Shared};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) async fn ollama_chat(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    pass(&ctx, &headers, &body, Kind::Chat)
        .await
        .unwrap_or_else(|e| e.response(Style::Ollama))
}

pub(crate) async fn ollama_generate(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    pass(&ctx, &headers, &body, Kind::Generate)
        .await
        .unwrap_or_else(|e| e.response(Style::Ollama))
}

impl Translator for StreamTranslator {
    fn chunk(&mut self, chunk: &Chunk, out: &mut Vec<u8>) {
        write(&StreamTranslator::chunk(self, &chunk.json), out);
    }
    fn finish(&mut self, out: &mut Vec<u8>) -> Result<(), ApiError> {
        let end = StreamTranslator::finish(self).map_err(ApiError::engine)?;
        write(&end, out);
        Ok(())
    }
    fn failed(&mut self, error: &ApiError, out: &mut Vec<u8>) {
        write(&[error.body(Style::Ollama)], out);
    }
}

fn write(lines: &[Value], out: &mut Vec<u8>) {
    for l in lines {
        out.extend_from_slice(l.to_string().as_bytes());
        out.push(b'\n');
    }
}

async fn pass(
    ctx: &Arc<Ctx>,
    headers: &HeaderMap,
    body: &Bytes,
    kind: Kind,
) -> Result<Response, ApiError> {
    let started = Instant::now();
    check(headers, &ctx.cfg)?;
    let req = parse(body)?;
    let (route, t) = match kind {
        Kind::Chat => ("/api/chat", ollama::chat_request(&req)),
        Kind::Generate => ("/api/generate", ollama::generate_request(&req)),
    };
    let mut t = t.map_err(ApiError::bad_request)?;
    if t.load_only && t.unload {
        // Checked before `open`, which would load the model it was asked
        // to free (and could push out the one BURO's chat is using).
        let id = resolve_any(ctx, &t.model).await?;
        let freed = ctx.backend.unload(&id).await;
        ctx.backend.record(route, &id, freed.is_ok());
        freed?;
        let tr = StreamTranslator::new(kind, &t.model).timed(started, Duration::ZERO);
        return Ok(axum::Json(tr.nothing_said("unload")).into_response());
    }
    let (id, up) = open(ctx, &t.model, false, t.num_ctx).await?;
    let tr = StreamTranslator::new(kind, &t.model).timed(started, started.elapsed());
    if t.load_only {
        ctx.backend.record(route, &id, true);
        drop(up);
        if let KeepAlive::For(after) = t.keep_alive {
            ctx.backend.keep_for(&id, after);
        }
        return Ok(axum::Json(tr.nothing_said("load")).into_response());
    }
    let mut served = Served::new(ctx, route, id, &up, t.keep_alive);
    let path = t.target.path();
    // Ollama's own rule: unless told not to, an older part of a chat leaves
    // rather than failing the request.
    let trim = kind == Kind::Chat && req.get("truncate") != Some(&Value::Bool(false));
    let sent = if trim {
        send_trimmed(ctx, &up, path, &mut t.body).await
    } else {
        send(ctx, &up, path, &mut t.body).await
    };
    // `served` alone holds the model from here.
    drop(up);
    let resp = sent.map_err(|mut e| {
        served.failed();
        // llama-server refuses /infill for models without FIM tokens.
        if t.target == Target::Infill && e.status == StatusCode::NOT_IMPLEMENTED {
            e.message = format!(
                "o modelo \"{}\" não suporta inserção (suffix): {}",
                t.model, e.message
            );
        }
        e
    })?;
    if t.stream {
        return Ok(respond(resp, served, tr, "application/x-ndjson"));
    }
    let answer = json_of(resp)
        .await
        .and_then(|v| ollama::whole_with(tr, &v).map_err(ApiError::engine))
        .inspect_err(|_| served.failed())?;
    // Dropping `served` frees the model (`keep_alive: 0`) on its own task:
    // the client does not wait for the engine to stop.
    Ok(axum::Json(answer).into_response())
}
