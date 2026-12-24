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
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use tokio::time::Instant;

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
    /// Something the API's clients accept at any moment and that says
    /// nothing. Reading a long prompt takes minutes, and clients give up on
    /// a connection that stays silent.
    fn keep_alive(&mut self, _out: &mut Vec<u8>) {}
    /// Errors this API's clients read inside the stream only.
    fn failed_inside(&self, _error: &ApiError) -> bool {
        false
    }
}

/// Silence after which [`Translator::keep_alive`] is sent.
pub(crate) const KEEP_ALIVE: Duration = Duration::from_secs(10);
/// How long a streamed answer waits for the engine before it begins anyway
/// (loading a model takes longer than some clients wait for the headers).
/// A failure within this time still has its own HTTP status.
const HEADERS_WAIT: Duration = Duration::from_secs(5);

/// What comes before an answer: the model is loaded and has accepted the
/// request.
pub(crate) type Job =
    Pin<Box<dyn Future<Output = Result<(reqwest::Response, Served), ApiError>> + Send>>;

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

/// The client's end of an answer.
struct Client {
    tx: Sender,
    /// Written by the translator, not sent yet.
    out: Vec<u8>,
    /// When something was last sent.
    last: Instant,
}

impl Client {
    fn new(tx: Sender) -> Self {
        Self {
            tx,
            out: Vec::new(),
            last: Instant::now(),
        }
    }

    /// Sends what the translator wrote. `false` when the client went away.
    async fn flush(&mut self) -> bool {
        if self.out.is_empty() {
            return !self.tx.is_closed();
        }
        self.last = Instant::now();
        let bytes = Bytes::from(std::mem::take(&mut self.out));
        self.tx.send(Ok(bytes)).await.is_ok()
    }

    /// Waits for `work`, keeping the connection alive. `None` when the
    /// client went away: watching it matters while nothing is sent, as when
    /// the model reasons and the client did not ask to see it.
    async fn wait<T>(
        &mut self,
        tr: &mut impl Translator,
        work: impl Future<Output = T>,
    ) -> Option<T> {
        let mut work = std::pin::pin!(work);
        loop {
            tokio::select! {
                done = &mut work => return Some(done),
                () = self.tx.closed() => return None,
                () = tokio::time::sleep_until(self.last + KEEP_ALIVE) => {
                    self.last = Instant::now();
                    tr.keep_alive(&mut self.out);
                    if !self.flush().await {
                        return None;
                    }
                }
            }
        }
    }
}

fn cut() -> ApiError {
    ApiError::engine("o motor do BURO parou no meio da resposta; ela está incompleta")
}

/// Moves the answer from the engine to the client, up to but not including
/// its ending.
async fn pump<E: std::fmt::Display>(
    values: &mut (impl Stream<Item = Result<Received, E>> + Unpin),
    tr: &mut impl Translator,
    client: &mut Client,
) -> End {
    let mut finished = Finished::default();
    loop {
        let Some(next) = client.wait(tr, values.next()).await else {
            return End::ClientGone;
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
        tr.chunk(&chunk, &mut client.out);
        if !client.flush().await {
            return End::ClientGone;
        }
    }
}

/// Streams the engine's answer to the client in its API's form.
pub(crate) fn respond(
    resp: reqwest::Response,
    served: Served,
    tr: impl Translator + 'static,
    content_type: &'static str,
) -> Response {
    stream(Box::pin(async { Ok((resp, served)) }), tr, content_type)
}

/// [`respond`] for a request the engine has not accepted yet: when that
/// takes long, the answer begins before it.
pub(crate) async fn respond_soon(
    mut job: Job,
    mut tr: impl Translator + 'static,
    content_type: &'static str,
) -> Result<Response, ApiError> {
    match tokio::time::timeout(HEADERS_WAIT, &mut job).await {
        Ok(Ok((resp, served))) => Ok(respond(resp, served, tr, content_type)),
        Ok(Err(e)) if tr.failed_inside(&e) => Ok(failed_answer(&mut tr, &e, content_type)),
        Ok(Err(e)) => Err(e),
        Err(_) => Ok(stream(job, tr, content_type)),
    }
}

fn stream(job: Job, mut tr: impl Translator + 'static, content_type: &'static str) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel(32);
    tokio::spawn(async move {
        let mut client = Client::new(tx);
        let mut serving = None;
        tr.start(&mut client.out);
        let end = if client.flush().await {
            match client.wait(&mut tr, job).await {
                Some(Ok((resp, served))) => {
                    serving = Some(served);
                    pump(&mut Box::pin(sse_values(resp)), &mut tr, &mut client).await
                }
                Some(Err(e)) => End::Failed(e),
                None => End::ClientGone,
            }
        } else {
            End::ClientGone
        };
        let error = match end {
            End::Complete => tr.finish(&mut client.out).err(),
            End::Failed(e) => Some(e),
            End::ClientGone => None,
        };
        if let Some(e) = error {
            if let Some(s) = &mut serving {
                s.failed();
            }
            client.out.clear();
            tr.failed(&e, &mut client.out);
        }
        client.flush().await;
        // The answer ends for the client before the model is released.
        drop(client);
        drop(serving);
    });
    channel_body(rx, content_type)
}

/// An answer that failed before it began, told inside the stream (200):
/// for clients that read some errors only there.
fn failed_answer(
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
        fn keep_alive(&mut self, out: &mut Vec<u8>) {
            out.push(b'~');
        }
    }

    /// Hides everything, as when the client did not ask for the reasoning.
    struct Hidden;

    impl Translator for Hidden {
        fn chunk(&mut self, _: &Chunk, _: &mut Vec<u8>) {}
        fn finish(&mut self, _: &mut Vec<u8>) -> Result<(), ApiError> {
            Ok(())
        }
        fn failed(&mut self, _: &ApiError, _: &mut Vec<u8>) {}
        fn keep_alive(&mut self, out: &mut Vec<u8>) {
            out.push(b'~');
        }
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
        let mut items = futures_util::stream::iter(items);
        pump(&mut items, &mut Dots, &mut Client::new(tx)).await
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
        let mut client = Client::new(tx);
        let end = pump(&mut silent, &mut Dots, &mut client).await;
        assert_eq!(end, End::ClientGone);
    }

    #[tokio::test(start_paused = true)]
    async fn silence_is_filled_every_ten_seconds() {
        // The engine reads the prompt and says nothing.
        let (tx, mut rx) = tokio::sync::mpsc::channel(32);
        let began = Instant::now();
        tokio::spawn(async move {
            let mut silent = futures_util::stream::pending::<Item>();
            pump(&mut silent, &mut Dots, &mut Client::new(tx)).await
        });
        for n in 1..=3 {
            assert_eq!(rx.recv().await.unwrap().unwrap(), "~");
            assert_eq!(began.elapsed().as_secs(), n * 10);
        }

        // It talks all the time, but nothing of it reaches the client.
        let (tx, mut rx) = tokio::sync::mpsc::channel(32);
        let began = Instant::now();
        tokio::spawn(async move {
            let mut reasoning = Box::pin(futures_util::stream::unfold((), |()| async {
                tokio::time::sleep(Duration::from_secs(3)).await;
                Some((chunk(json!({ "choices": [] })), ()))
            }));
            pump(&mut reasoning, &mut Hidden, &mut Client::new(tx)).await
        });
        assert_eq!(rx.recv().await.unwrap().unwrap(), "~");
        assert_eq!(began.elapsed().as_secs(), 10);
    }

    async fn text_of(r: Response) -> String {
        let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    /// A load that takes `seconds` and fails.
    fn slow_failure(seconds: u64) -> Job {
        Box::pin(async move {
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            Err(ApiError::engine("sem memória"))
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_load_answers_early_and_fails_inside_the_stream() {
        let sse = "text/event-stream";
        let tr = || crate::anthropic::StreamTranslator::new("m", "msg_1", false);
        // Quick: the error has its own status.
        let e = respond_soon(slow_failure(1), tr(), sse).await.unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_GATEWAY);

        let began = Instant::now();
        let r = respond_soon(slow_failure(33), tr(), sse).await.unwrap();
        assert_eq!(
            (r.status(), began.elapsed()),
            (StatusCode::OK, HEADERS_WAIT)
        );
        let text = text_of(r).await;
        assert!(text.starts_with("event: message_start"), "{text}");
        let ping = "event: ping\ndata: {\"type\":\"ping\"}\n\n";
        // One belongs to the start; then the 15th and the 25th second.
        assert_eq!(text.matches(ping).count(), 3, "{text}");
        assert!(text.contains("event: error") && text.contains("sem memória"));
        assert!(!text.contains("message_stop"));

        // Codex counts only events, not comments.
        let tr = crate::responses::StreamTranslator::new("m", "x");
        let r = respond_soon(slow_failure(33), tr, sse).await.unwrap();
        let text = text_of(r).await;
        assert_eq!(text.matches("event: response.in_progress").count(), 3);
        assert!(text.contains("event: response.failed"));
        assert!(!text.contains("response.completed"));
    }
}
