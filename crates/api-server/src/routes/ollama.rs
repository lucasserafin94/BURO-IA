//! Ollama's `/api/chat` and `/api/generate`.

use crate::engine::{
    channel_body, next_unless_gone, open, resolve_any, send, sse_values, unload_after,
};
use crate::error::{error, parse, Style};
use crate::guard::check;
use crate::ollama::{self, KeepAlive, Kind, StreamTranslator, Target};
use crate::Shared;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(crate) async fn ollama_chat(state: Shared, headers: HeaderMap, body: Bytes) -> Response {
    ollama_pass(state, headers, body, Kind::Chat).await
}

pub(crate) async fn ollama_generate(state: Shared, headers: HeaderMap, body: Bytes) -> Response {
    ollama_pass(state, headers, body, Kind::Generate).await
}

pub(crate) fn ndjson_line(v: &Value) -> Bytes {
    let mut s = v.to_string();
    s.push('\n');
    Bytes::from(s)
}

pub(crate) async fn ollama_pass(
    State(ctx): Shared,
    headers: HeaderMap,
    body: Bytes,
    kind: Kind,
) -> Response {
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
    let (id, up) = match open(&ctx, &t.model, false, t.num_ctx).await {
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
    let keep = t.keep_alive;
    if !t.stream {
        let answer = match resp.json::<Value>().await {
            Ok(v) => axum::Json(ollama::whole_with(translator(), &v)).into_response(),
            Err(e) => error(Style::Ollama, StatusCode::BAD_GATEWAY, &e.to_string()),
        };
        // Released first: the model is not freed while a request holds it.
        drop(up);
        if keep == KeepAlive::Unload {
            // The client gets the answer without waiting for the engine to
            // stop.
            let ctx = ctx.clone();
            tokio::spawn(async move { unload_after(&ctx, &id, keep).await });
        }
        return answer;
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(32);
    let hold = up.hold.clone();
    drop(up);
    let ctx = ctx.clone();
    tokio::spawn(async move {
        let in_use = hold;
        let mut tr = translator();
        let mut values = Box::pin(sse_values(resp));
        let sent = async {
            // Stops when the client goes away.
            while let Some(v) = next_unless_gone(&mut values, &tx).await {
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
            for l in tr.finish() {
                if tx.send(Ok(ndjson_line(&l))).await.is_err() {
                    return;
                }
            }
        };
        sent.await;
        // The answer ends for the client before the model is freed.
        drop(tx);
        drop(values);
        drop(in_use);
        unload_after(&ctx, &id, keep).await;
    });
    channel_body(rx, "application/x-ndjson")
}
