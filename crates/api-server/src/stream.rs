//! Streamed answers: one loop for the four APIs. It reads the engine's SSE,
//! hands each chunk to the API's translator and tells apart the three ways
//! an answer ends: complete, failed, or abandoned by the client. A failure
//! is always sent as the API's own error: an answer that was cut must never
//! look complete, or a coding tool applies half a file edit.

use crate::engine::Served;
use crate::error::ApiError;
use axum::body::{Body, Bytes};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{Stream, StreamExt};
use serde_json::Value;
use std::collections::BTreeSet;

/// Turns the engine's chunks into one API's bytes. Everything is appended
/// to `out`; leaving it empty sends nothing.
pub(crate) trait Translator: Send {
    /// Before the first chunk.
    fn start(&mut self, _out: &mut Vec<u8>) {}
    fn chunk(&mut self, chunk: &Chunk, out: &mut Vec<u8>);
    /// The answer is complete. `Err` when it cannot be used after all (a
    /// tool call whose arguments are not JSON).
    fn finish(&mut self, out: &mut Vec<u8>) -> Result<(), ApiError>;
    /// The API's own error, instead of an ending.
    fn failed(&mut self, error: &ApiError, out: &mut Vec<u8>);
}

/// One `data:` line of the engine.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chunk {
    pub raw: String,
    pub json: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Received {
    Chunk(Chunk),
    /// `data: [DONE]`.
    Done,
}

/// How an answer ended.
#[derive(Debug, PartialEq)]
pub(crate) enum End {
    Complete,
    Failed(ApiError),
    ClientGone,
}

type Sender = tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>;

/// The engine's SSE answer, until its connection ends (`None`) or breaks
/// (`Err`). Dropping the stream drops the connection, and llama-server
/// stops generating.
pub(crate) fn sse_values(
    resp: reqwest::Response,
) -> impl Stream<Item = Result<Received, reqwest::Error>> + Send {
    let bytes = resp.bytes_stream().boxed();
    futures_util::stream::unfold(
        (bytes, Vec::<u8>::new(), false),
        |(mut bytes, mut buf, mut ended)| async move {
            loop {
                if let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = buf.drain(..=pos).collect();
                    let line = String::from_utf8_lossy(&line);
                    let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else {
                        continue;
                    };
                    if data == "[DONE]" {
                        return Some((Ok(Received::Done), (bytes, buf, ended)));
                    }
                    if let Ok(json) = serde_json::from_str::<Value>(data) {
                        let raw = data.to_string();
                        let chunk = Received::Chunk(Chunk { raw, json });
                        return Some((Ok(chunk), (bytes, buf, ended)));
                    }
                    continue;
                }
                if ended {
                    return None;
                }
                match bytes.next().await {
                    Some(Ok(chunk)) => buf.extend_from_slice(&chunk),
                    Some(Err(e)) => return Some((Err(e), (bytes, Vec::new(), true))),
                    None => {
                        // A last line without its line break still counts.
                        ended = true;
                        buf.push(b'\n');
                    }
                }
            }
        },
    )
}

/// Whether the engine said the answer is over: every choice that began has
/// a `finish_reason`, or `/infill` sent `stop: true`.
#[derive(Default)]
struct Finished {
    open: BTreeSet<u64>,
    any: bool,
}

impl Finished {
    fn see(&mut self, chunk: &Value) {
        if chunk.get("stop").and_then(Value::as_bool) == Some(true) {
            self.any = true;
        }
        for c in chunk
            .get("choices")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let index = c.get("index").and_then(Value::as_u64).unwrap_or(0);
            if c.get("finish_reason").is_some_and(Value::is_string) {
                self.open.remove(&index);
                self.any = true;
            } else {
                self.open.insert(index);
            }
        }
    }

    fn yes(&self) -> bool {
        self.any && self.open.is_empty()
    }
}

/// Sends what the translator wrote. `false` when the client went away.
async fn flush(out: &mut Vec<u8>, tx: &Sender) -> bool {
    if out.is_empty() {
        return !tx.is_closed();
    }
    tx.send(Ok(Bytes::from(std::mem::take(out)))).await.is_ok()
}

fn cut() -> ApiError {
    ApiError::engine("o motor do BURO parou no meio da resposta; ela está incompleta")
}

/// Moves the answer from the engine to the client, up to but not including
/// its ending.
async fn pump<E: std::fmt::Display>(
    values: &mut (impl Stream<Item = Result<Received, E>> + Unpin),
    tr: &mut impl Translator,
    tx: &Sender,
) -> End {
    let mut out = Vec::new();
    let mut finished = Finished::default();
    loop {
        // Watching `tx` matters while nothing is sent, as when the model
        // reasons and the client did not ask to see it: a failed send would
        // notice only at the first text.
        let next = tokio::select! {
            v = values.next() => v,
            () = tx.closed() => return End::ClientGone,
        };
        let chunk = match next {
            Some(Ok(Received::Chunk(c))) => c,
            Some(Ok(Received::Done)) => return End::Complete,
            // Not every engine route sends `[DONE]` (`/infill` does not).
            None | Some(Err(_)) if finished.yes() => return End::Complete,
            None => return End::Failed(cut()),
            Some(Err(e)) => {
                tracing::debug!(error = %e, "engine connection broke");
                return End::Failed(cut());
            }
        };
        if let Some(e) = chunk.json.get("error").filter(|e| !e.is_null()) {
            return End::Failed(ApiError::from_engine(StatusCode::BAD_GATEWAY, e));
        }
        finished.see(&chunk.json);
        tr.chunk(&chunk, &mut out);
        if !flush(&mut out, tx).await {
            return End::ClientGone;
        }
    }
}

/// Streams the engine's answer to the client in its API's form.
pub(crate) fn respond(
    resp: reqwest::Response,
    mut served: Served,
    mut tr: impl Translator + 'static,
    content_type: &'static str,
) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel(32);
    tokio::spawn(async move {
        let mut values = Box::pin(sse_values(resp));
        let mut out = Vec::new();
        tr.start(&mut out);
        let end = if flush(&mut out, &tx).await {
            pump(&mut values, &mut tr, &tx).await
        } else {
            End::ClientGone
        };
        let error = match end {
            End::Complete => tr.finish(&mut out).err(),
            End::Failed(e) => Some(e),
            End::ClientGone => None,
        };
        if let Some(e) = error {
            served.failed();
            out.clear();
            tr.failed(&e, &mut out);
        }
        flush(&mut out, &tx).await;
        // The answer ends for the client before the model is released.
        drop(tx);
        drop(values);
        drop(served);
    });
    channel_body(rx, content_type)
}

/// An answer that failed before it began, told inside the stream (200):
/// for clients that read some errors only there.
pub(crate) fn failed_answer(
    tr: &mut impl Translator,
    error: &ApiError,
    content_type: &'static str,
) -> Response {
    let mut out = Vec::new();
    tr.start(&mut out);
    tr.failed(error, &mut out);
    ([(header::CONTENT_TYPE, content_type)], out).into_response()
}

/// A response body fed from a channel.
fn channel_body(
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Writes one byte per chunk.
    struct Dots;

    impl Translator for Dots {
        fn chunk(&mut self, _: &Chunk, out: &mut Vec<u8>) {
            out.push(b'.');
        }
        fn finish(&mut self, _: &mut Vec<u8>) -> Result<(), ApiError> {
            Ok(())
        }
        fn failed(&mut self, _: &ApiError, _: &mut Vec<u8>) {}
    }

    type Item = Result<Received, &'static str>;

    fn chunk(json: Value) -> Item {
        Ok(Received::Chunk(Chunk {
            raw: json.to_string(),
            json,
        }))
    }

    async fn end_of(items: Vec<Item>) -> End {
        let (tx, _rx) = tokio::sync::mpsc::channel(32);
        pump(&mut futures_util::stream::iter(items), &mut Dots, &tx).await
    }

    #[tokio::test]
    async fn an_answer_is_complete_only_when_the_engine_said_so() {
        let text = |i: u64| {
            chunk(
                json!({ "choices": [{ "index": i, "delta": { "content": "a" }, "finish_reason": null }] }),
            )
        };
        let stop = |i: u64| {
            chunk(json!({ "choices": [{ "index": i, "delta": {}, "finish_reason": "stop" }] }))
        };
        let infill = |stop: bool| chunk(json!({ "content": "x", "stop": stop }));
        for complete in [
            vec![text(0), Ok(Received::Done)],
            // No `[DONE]`, but the model finished.
            vec![text(0), stop(0)],
            vec![text(0), stop(0), Err("reset")],
            vec![infill(false), infill(true)],
        ] {
            assert_eq!(end_of(complete).await, End::Complete);
        }
        for broken in [
            vec![],
            vec![text(0)],
            vec![text(0), Err("reset")],
            vec![infill(false)],
            // One of two choices still open.
            vec![text(0), text(1), stop(0)],
        ] {
            assert_eq!(end_of(broken).await, End::Failed(cut()));
        }
        let error = chunk(json!({ "error": { "message": "sem memória" } }));
        let End::Failed(e) = end_of(vec![text(0), error]).await else {
            panic!("an engine error is a failure");
        };
        assert_eq!(e.message, "sem memória");
    }

    #[tokio::test]
    async fn a_client_that_left_is_not_a_failure() {
        let (tx, rx) = tokio::sync::mpsc::channel(32);
        drop(rx);
        let mut silent = futures_util::stream::pending::<Item>();
        assert_eq!(pump(&mut silent, &mut Dots, &tx).await, End::ClientGone);
    }
}
