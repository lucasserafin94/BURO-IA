//! "Servidor local": the chat models installed in BURO, for editors and
//! other apps on this computer, through an OpenAI- and Ollama-compatible
//! API (`crates/api-server`). Off by default; 127.0.0.1 only; chat only.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use async_trait::async_trait;
use buro_api_server::{Backend, BackendError, Config, ModelInfo, Upstream};
use buro_core::{Capability, RuntimeKind};
use buro_runtime::RuntimeAdapter;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, State};
use tokio_util::sync::CancellationToken;

const SETTING_KEY: &str = "api_server";
const KEY_SECRET: &str = "api-server-key";
/// Ollama's port: apps made for Ollama find BURO without changes.
pub const DEFAULT_PORT: u16 = 11434;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApiServerConfig {
    pub enabled: bool,
    pub port: u16,
    /// Clients must send `Authorization: Bearer <key>`.
    pub require_key: bool,
}

impl Default for ApiServerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            require_key: false,
        }
    }
}

#[derive(Default)]
pub struct ApiServerRuntime {
    running: Mutex<Option<(u16, CancellationToken)>>,
    error: Mutex<Option<String>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiServerStatus {
    pub enabled: bool,
    pub running: bool,
    pub port: u16,
    /// `http://127.0.0.1:<port>` while running.
    pub url: Option<String>,
    pub require_key: bool,
    /// Shown only when a key is required.
    pub key: Option<String>,
    pub error: Option<String>,
}

fn config(state: &AppState) -> ApiServerConfig {
    state
        .store()
        .ok()
        .and_then(|s| s.get_setting::<ApiServerConfig>(SETTING_KEY).ok().flatten())
        .unwrap_or_default()
}

fn key(create: bool) -> CmdResult<Option<String>> {
    if let Some(k) = crate::secrets::get(KEY_SECRET)? {
        return Ok(Some(k));
    }
    if !create {
        return Ok(None);
    }
    let k = format!("buro-{}", uuid::Uuid::new_v4().simple());
    crate::secrets::set(KEY_SECRET, &k)?;
    Ok(Some(k))
}

/// When the model folder was written (its install time).
fn installed_at(state: &AppState, id: &str) -> Option<String> {
    let dir = state.paths.data_dir.join("llama").join("models").join(id);
    let t = std::fs::metadata(dir).and_then(|m| m.modified()).ok()?;
    Some(chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339())
}

struct BuroBackend {
    app: AppHandle,
}

const PREFIX: &str = "llamacpp:";

#[async_trait]
impl Backend for BuroBackend {
    async fn models(&self) -> Vec<ModelInfo> {
        let state = self.app.state::<AppState>();
        let settings = state.settings().unwrap_or_default();
        let mut out: Vec<ModelInfo> = state
            .installed_models()
            .await
            .into_iter()
            .filter(|m| m.runtime == RuntimeKind::LlamaCpp)
            .filter_map(|m| {
                let caps = state.capabilities_of(&m.model.name);
                let embedding = caps.contains(&Capability::Embeddings);
                if !embedding && !caps.contains(&Capability::Chat) {
                    return None;
                }
                let id = m.model.name.strip_prefix(PREFIX)?.to_string();
                Some(ModelInfo {
                    family: m
                        .model
                        .family
                        .clone()
                        .unwrap_or_else(|| id.split('/').next().unwrap_or("").to_string()),
                    quantization: m.model.quantization.clone().unwrap_or_default(),
                    parameter_size: m.model.parameter_size.clone().unwrap_or_default(),
                    context_length: state
                        .model_max_context(&m.model.name)
                        .unwrap_or(settings.context_window),
                    vision: caps.contains(&Capability::Vision),
                    tools: caps.contains(&Capability::Tools),
                    embedding,
                    size: m.model.size,
                    modified_at: installed_at(&state, &id),
                    id,
                })
            })
            .collect();
        // The model chosen in BURO first: a bare family name picks it.
        if let Some(chosen) = settings
            .chat_model
            .as_deref()
            .and_then(|c| c.strip_prefix(PREFIX))
        {
            out.sort_by_key(|m| m.id != chosen);
        }
        out
    }

    async fn load(&self, id: &str) -> Result<Upstream, BackendError> {
        let state = self.app.state::<AppState>();
        let reference = format!("{PREFIX}{id}");
        let settings = state
            .settings()
            .map_err(|e| BackendError::Unavailable(e.message))?;
        let context = crate::commands::chat::effective_context(
            &settings,
            state.model_max_context(&reference),
        );
        let embedding = state
            .capabilities_of(&reference)
            .contains(&Capability::Embeddings);
        let gpu = crate::memory::gpu_layers_for(&state, &reference).await;
        let unavailable = |e: buro_runtime::RuntimeError| {
            BackendError::Unavailable(format!("não foi possível carregar {id}: {e}"))
        };
        let (api, held) = if embedding {
            // Its own small server: the chat model stays loaded.
            let api = state
                .llamacpp
                .ensure_embedding_server(&reference)
                .await
                .map_err(unavailable)?;
            (api, state.llamacpp.hold())
        } else {
            // The chat's memory plan (cache, experts in RAM, projector): the
            // chat reuses this server, and the defaults run a model larger
            // than the card slower.
            if let Some(model) = state
                .installed_models()
                .await
                .into_iter()
                .find(|m| m.model.name == reference)
            {
                crate::memory::apply_plan(&state, &model)
                    .await
                    .map_err(|e| BackendError::Unavailable(format!("{id}: {e}")))?;
            }
            // Held from the load on: another model cannot replace it
            // before this answer has been sent.
            state
                .llamacpp
                .ensure_server_held(&reference, gpu, Some(context))
                .await
                .map_err(unavailable)?
        };
        Ok(Upstream {
            endpoint: api.endpoint().to_string(),
            api_key: api.api_key().map(str::to_string),
            model: reference,
            hold: Some(Arc::new(held)),
        })
    }

    async fn unload(&self, id: &str) -> Result<(), BackendError> {
        let state = self.app.state::<AppState>();
        // Stops its embedding server, or the chat server only when it holds
        // this model and no answer is in progress; never loads anything.
        state
            .llamacpp
            .unload_model(&format!("{PREFIX}{id}"))
            .await
            .map_err(|e| BackendError::Unavailable(format!("{id}: {e}")))
    }

    fn record(&self, route: &str, model: &str, ok: bool) {
        let state = self.app.state::<AppState>();
        let decision = if ok { "allowed" } else { "failed" };
        if let Ok(store) = state.store() {
            let _ = store.audit("api", route, Some(model), decision, None);
        };
    }
}

fn stop(state: &AppState) {
    if let Ok(mut r) = state.api_server.running.lock() {
        if let Some((_, token)) = r.take() {
            token.cancel();
        }
    }
}

fn set_error(state: &AppState, e: Option<String>) {
    if let Ok(mut g) = state.api_server.error.lock() {
        *g = e;
    }
}

/// Starts, restarts or stops the server to match the saved configuration.
pub async fn apply(app: &AppHandle) {
    let state = app.state::<AppState>();
    stop(&state);
    set_error(&state, None);
    let cfg = config(&state);
    if !cfg.enabled {
        return;
    }
    let api_key = match key(cfg.require_key) {
        Ok(k) if cfg.require_key => k,
        Ok(_) => None,
        Err(e) => {
            set_error(&state, Some(e.message));
            return;
        }
    };
    // The server just stopped may still hold the port for a moment: a
    // change of key or port must not read as "port in use".
    let mut bound = buro_api_server::bind(cfg.port).await;
    for _ in 0..10 {
        if bound.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        bound = buro_api_server::bind(cfg.port).await;
    }
    let listener = match bound {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(port = cfg.port, error = %e, "local API server could not start");
            set_error(
                &state,
                Some(format!(
                    "A porta {} já está em uso (o Ollama ou o LM Studio estão abertos?). Feche o outro programa ou escolha outra porta.",
                    cfg.port
                )),
            );
            return;
        }
    };
    let token = CancellationToken::new();
    if let Ok(mut r) = state.api_server.running.lock() {
        *r = Some((cfg.port, token.clone()));
    }
    tracing::info!(
        port = cfg.port,
        require_key = cfg.require_key,
        "local API server on"
    );
    let backend: Arc<dyn Backend> = Arc::new(BuroBackend { app: app.clone() });
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mine = token.clone();
        let res = buro_api_server::serve(listener, backend, Config { api_key }, token).await;
        let state = app.state::<AppState>();
        if let Err(e) = res {
            tracing::warn!(error = %e, "local API server stopped");
            set_error(&state, Some(e.to_string()));
        }
        // Ended without being stopped: the screen must not say "Ligado".
        // (A stop or a restart cancels this token first and replaces it.)
        if !mine.is_cancelled() {
            if let Ok(mut r) = state.api_server.running.lock() {
                *r = None;
            }
        }
    });
}

pub fn start_if_configured(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { apply(&app).await });
}

fn status_of(state: &AppState) -> CmdResult<ApiServerStatus> {
    let cfg = config(state);
    let running = state
        .api_server
        .running
        .lock()
        .ok()
        .and_then(|r| r.as_ref().map(|(p, _)| *p));
    Ok(ApiServerStatus {
        enabled: cfg.enabled,
        running: running.is_some(),
        port: cfg.port,
        url: running.map(|p| format!("http://127.0.0.1:{p}")),
        require_key: cfg.require_key,
        key: if cfg.require_key { key(false)? } else { None },
        error: state.api_server.error.lock().ok().and_then(|e| e.clone()),
    })
}

#[tauri::command]
pub fn api_server_status(state: State<'_, AppState>) -> CmdResult<ApiServerStatus> {
    status_of(&state)
}

#[tauri::command]
pub async fn set_api_server(
    app: AppHandle,
    enabled: bool,
    port: u16,
    require_key: bool,
) -> CmdResult<ApiServerStatus> {
    if port < 1024 {
        return Err(CommandError::invalid("Use uma porta entre 1024 e 65535."));
    }
    let state = app.state::<AppState>();
    let cfg = ApiServerConfig {
        enabled,
        port,
        require_key,
    };
    state.store()?.set_setting(SETTING_KEY, &cfg)?;
    let _ = state.store()?.audit(
        "user",
        "api.server",
        Some(&format!("porta {port}")),
        if enabled { "enabled" } else { "disabled" },
        None,
    );
    apply(&app).await;
    status_of(&state)
}

/// A new key; apps using the old one stop working.
#[tauri::command]
pub async fn new_api_server_key(app: AppHandle) -> CmdResult<ApiServerStatus> {
    crate::secrets::delete(KEY_SECRET)?;
    key(true)?;
    apply(&app).await;
    status_of(&app.state::<AppState>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_on_ollamas_port() {
        let c = ApiServerConfig::default();
        assert!(!c.enabled);
        assert_eq!(c.port, 11434);
        assert!(!c.require_key);
        let old: ApiServerConfig = serde_json::from_str("{\"enabled\":true}").unwrap();
        assert_eq!(old.port, DEFAULT_PORT);
    }
}
