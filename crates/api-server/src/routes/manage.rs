//! Ollama's `/api/pull` and `/api/delete`: models installed and removed by
//! other apps. Refused until the person turns it on ([`Config::manage`]).
//!
//! [`Config::manage`]: crate::Config::manage

use crate::engine::resolve_any;
use crate::error::{parse, ApiError, Style};
use crate::guard::check;
use crate::ollama::model_of;
use crate::routes::catalog::digest;
use crate::stream::{channel_body, KEEP_ALIVE};
use crate::{names, Config, Ctx, PullStep, Shared};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// The person's choice, before anything else is told.
fn allowed(cfg: &Config) -> Result<(), ApiError> {
    if cfg.manage {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "instalar e apagar modelos pela API está desligado; ligue no BURO em Configurações → \
         Servidor local (API) → Permitir instalar e apagar modelos",
    ))
}

pub(crate) async fn pull(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    install(&ctx, &headers, &body)
        .await
        .unwrap_or_else(|e| e.response(Style::Ollama))
}

/// One line of a pull, with Ollama's fields.
#[derive(Serialize)]
struct Line<'a> {
    status: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    digest: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    completed: Option<u64>,
}

const MANIFEST: &str = "pulling manifest";
const VERIFYING: &str = "verifying sha256 digest";

fn bare(status: &str) -> String {
    text_of(&Line {
        status,
        digest: None,
        total: None,
        completed: None,
    })
}

fn text_of(line: &Line<'_>) -> String {
    serde_json::to_string(line).unwrap_or_default() + "\n"
}

/// The lines of one pull: what was said last, and whether bytes came.
struct Lines {
    /// Clients draw one bar per digest and cut its name out of it. This one
    /// names the download as a whole; the real sha256 of each file is
    /// checked by the engine.
    digest: String,
    last: String,
    downloading: bool,
}

impl Lines {
    fn new(id: &str) -> Self {
        Self {
            digest: format!("sha256:{}", digest(id, 0)),
            last: String::new(),
            downloading: false,
        }
    }

    /// The line for a step, unless it is what was just said.
    fn step(&mut self, step: PullStep) -> Option<String> {
        let line = match step {
            PullStep::Preparing => bare(MANIFEST),
            PullStep::Verifying => bare(VERIFYING),
            PullStep::Downloading { total, completed } => {
                self.downloading = true;
                text_of(&Line {
                    status: &format!("pulling {}", self.digest.get(7..19).unwrap_or_default()),
                    digest: Some(&self.digest),
                    total: Some(total),
                    // Ollama leaves a zero out.
                    completed: (completed > 0).then_some(completed),
                })
            }
        };
        (line != self.last).then(|| {
            self.last.clone_from(&line);
            line
        })
    }

    /// What follows the last byte.
    fn ending(&self) -> String {
        let mut out = String::new();
        if self.downloading && self.last != bare(VERIFYING) {
            out += &bare(VERIFYING);
        }
        out + &bare("writing manifest") + &bare("success")
    }
}

/// Runs the installation and says how it goes. It ends when `tx` closes:
/// the client that asked went away, and what was downloaded waits on disk
/// for the next time.
async fn run(ctx: Arc<Ctx>, id: String, tx: mpsc::Sender<Result<String, ApiError>>) {
    let lines = Mutex::new(Lines::new(&id));
    let report = |step: PullStep| {
        if let Some(line) = lines.lock().ok().and_then(|mut l| l.step(step)) {
            // A client that reads slowly only misses a step of the bar.
            let _ = tx.try_send(Ok(line));
        }
    };
    let result = {
        let mut work = ctx.backend.pull(&id, &report);
        loop {
            tokio::select! {
                r = &mut work => break Some(r),
                () = tx.closed() => break None,
                // Waiting for another download, or for the network to come
                // back: a connection that says nothing is given up on.
                () = tokio::time::sleep(KEEP_ALIVE) => {
                    let again = lines.lock().map(|l| l.last.clone()).unwrap_or_default();
                    if !again.is_empty() {
                        let _ = tx.try_send(Ok(again));
                    }
                }
            }
        }
    };
    ctx.backend
        .record("/api/pull", &id, matches!(result, Some(Ok(()))));
    let end = match result {
        Some(Ok(())) => Ok(lines.lock().map(|l| l.ending()).unwrap_or_default()),
        Some(Err(e)) => Err(e.into()),
        None => return,
    };
    let _ = tx.send(end).await;
}

async fn install(ctx: &Arc<Ctx>, headers: &HeaderMap, body: &Bytes) -> Result<Response, ApiError> {
    check(headers, &ctx.cfg)?;
    allowed(&ctx.cfg)?;
    let req = parse(body)?;
    let requested = model_of(&req).map_err(ApiError::bad_request)?;
    let id = names::resolve(&requested, &ctx.backend.installable().await).ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            format!(
                "o modelo \"{requested}\" não está no catálogo do BURO; veja os nomes em \
                 Configurações → Modelos"
            ),
        )
    })?;
    let (tx, mut rx) = mpsc::channel(64);
    tokio::spawn(run(ctx.clone(), id, tx));
    if req.get("stream").and_then(Value::as_bool) == Some(false) {
        while let Some(said) = rx.recv().await {
            said?;
        }
        return Ok(axum::Json(json!({ "status": "success" })).into_response());
    }
    // A refusal comes before the first line, with its own HTTP status.
    let first = match rx.recv().await {
        Some(said) => said?,
        None => return Err(ApiError::engine("a instalação parou sem explicação")),
    };
    let (out, body) = mpsc::channel(1);
    tokio::spawn(async move {
        let mut next = Some(Ok(first));
        while let Some(said) = next {
            let line = said.unwrap_or_else(|e: ApiError| e.body(Style::Ollama).to_string() + "\n");
            if out.send(Ok(Bytes::from(line))).await.is_err() {
                return;
            }
            next = tokio::select! {
                said = rx.recv() => said,
                () = out.closed() => return,
            };
        }
    });
    Ok(channel_body(body, "application/x-ndjson"))
}

pub(crate) async fn delete(State(ctx): Shared, headers: HeaderMap, body: Bytes) -> Response {
    remove(&ctx, &headers, &body)
        .await
        .unwrap_or_else(|e| e.response(Style::Ollama))
}

async fn remove(ctx: &Ctx, headers: &HeaderMap, body: &Bytes) -> Result<Response, ApiError> {
    check(headers, &ctx.cfg)?;
    allowed(&ctx.cfg)?;
    let req = parse(body)?;
    let requested = model_of(&req).map_err(ApiError::bad_request)?;
    let id = resolve_any(ctx, &requested).await?;
    let done = ctx.backend.delete(&id).await;
    ctx.backend.record("/api/delete", &id, done.is_ok());
    done?;
    // Ollama's answer: 200 and nothing else.
    Ok(StatusCode::OK.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_is_said_once_and_the_ending_is_ollamas() {
        let mut l = Lines::new("qwen3-8b/q4_k_m");
        assert_eq!(
            l.step(PullStep::Preparing).unwrap(),
            "{\"status\":\"pulling manifest\"}\n"
        );
        assert_eq!(l.step(PullStep::Preparing), None);
        // Nothing to download: nothing was verified now.
        assert_eq!(
            l.ending(),
            "{\"status\":\"writing manifest\"}\n{\"status\":\"success\"}\n"
        );
        let bytes = PullStep::Downloading {
            total: 10,
            completed: 0,
        };
        let line = l.step(bytes).unwrap();
        assert!(!line.contains("completed"), "{line}");
        assert!(l
            .ending()
            .starts_with("{\"status\":\"verifying sha256 digest\"}\n"));
        l.step(PullStep::Verifying);
        assert!(!l.ending().contains("verifying"));
    }
}
