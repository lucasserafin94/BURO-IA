//! The way to the engine: which model a request means, loading it, and
//! talking to its `llama-server`.

use crate::error::ApiError;
use crate::ollama::KeepAlive;
use crate::stream::Job;
use crate::{names, Ctx, LoadOptions, Upstream};
use axum::http::StatusCode;
use serde_json::{json, Value};
use std::sync::Arc;

/// The installed id `requested` names, of any kind, without loading it.
pub(crate) async fn resolve_any(ctx: &Ctx, requested: &str) -> Result<String, ApiError> {
    let ids: Vec<String> = ctx
        .backend
        .models()
        .await
        .into_iter()
        .map(|m| m.id)
        .collect();
    names::resolve(requested, &ids).ok_or_else(|| {
        ApiError::new(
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
) -> Result<(String, Upstream), ApiError> {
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
        return Err(ApiError::bad_request(if embedding {
            format!("\"{requested}\" é um modelo de conversa; para embeddings use um modelo de embeddings (ex.: nomic-embed-text)")
        } else {
            format!("\"{requested}\" é um modelo de embeddings e não conversa; use-o em /v1/embeddings ou /api/embed")
        }));
    }
    let id = names::resolve(requested, &ids).ok_or_else(|| {
        ApiError::new(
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
    let up = ctx.backend.load_with(&id, &opts).await?;
    Ok((id, up))
}

/// A request a model is answering. Dropped when the answer is over, however
/// it ended (complete, failed, or the client left): only then the audit
/// record is written, the model is released and, with `keep_alive: 0`,
/// freed.
pub(crate) struct Served {
    ctx: Arc<Ctx>,
    route: &'static str,
    id: String,
    keep: KeepAlive,
    /// The model is not freed while a request holds it.
    hold: Option<Arc<dyn std::any::Any + Send + Sync>>,
    ok: bool,
}

impl Served {
    pub fn new(
        ctx: &Arc<Ctx>,
        route: &'static str,
        id: String,
        up: &Upstream,
        keep: KeepAlive,
    ) -> Self {
        Self {
            ctx: ctx.clone(),
            route,
            id,
            keep,
            hold: up.hold.clone(),
            ok: true,
        }
    }

    /// The engine failed. A client that left is not a failure.
    pub fn failed(&mut self) {
        self.ok = false;
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        self.hold = None;
        self.ctx.backend.record(self.route, &self.id, self.ok);
        match self.keep {
            KeepAlive::Unload => {}
            KeepAlive::For(after) => return self.ctx.backend.keep_for(&self.id, after),
            KeepAlive::Default | KeepAlive::Forever => return,
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (ctx, id) = (self.ctx.clone(), std::mem::take(&mut self.id));
        runtime.spawn(async move {
            if let Err(e) = ctx.backend.unload(&id).await {
                tracing::debug!(error = %e, "keep_alive 0: model not freed");
            }
        });
    }
}

/// Posts to the engine (`model` in `body` becomes its own name). `Err` when
/// it refused or did not answer.
pub(crate) async fn send(
    ctx: &Ctx,
    up: &Upstream,
    path: &str,
    body: &mut Value,
) -> Result<reqwest::Response, ApiError> {
    body["model"] = json!(up.model);
    if let Some(slot) = up.slot {
        body["id_slot"] = json!(slot);
    }
    let mut req = ctx.http.post(format!("{}{path}", up.endpoint)).json(body);
    if let Some(k) = &up.api_key {
        req = req.bearer_auth(k);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| ApiError::engine(format!("o motor do BURO não respondeu: {e}")))?;
    if resp.status().is_success() {
        return Ok(resp);
    }
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let text = resp.text().await.unwrap_or_default();
    let error = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.get("error").filter(|e| e.is_object()).cloned())
        .unwrap_or_else(|| json!({ "message": text }));
    Err(ApiError::from_engine(status, &error))
}

/// llama-server's chat route, behind every chat API.
pub(crate) const CHAT: &str = "/v1/chat/completions";

/// Loads `model` and sends it `body`, for a chat API without options of
/// its own.
pub(crate) fn job(
    ctx: &Arc<Ctx>,
    route: &'static str,
    model: String,
    num_ctx: Option<u32>,
    path: &'static str,
    mut body: Value,
) -> Job {
    let ctx = ctx.clone();
    Box::pin(async move {
        let (id, up) = open(&ctx, &model, false, num_ctx).await?;
        let mut served = Served::new(&ctx, route, id, &up, KeepAlive::Default);
        let resp = send(&ctx, &up, path, &mut body)
            .await
            .inspect_err(|_| served.failed())?;
        Ok((resp, served))
    })
}

/// The engine's whole (non-streamed) answer.
pub(crate) async fn json_of(resp: reqwest::Response) -> Result<Value, ApiError> {
    resp.json().await.map_err(|e| {
        tracing::debug!(error = %e, "engine answer cut or not JSON");
        ApiError::engine("a resposta do motor do BURO veio incompleta")
    })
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
