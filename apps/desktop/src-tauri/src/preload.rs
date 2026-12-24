//! Loads the chat model in the background when the app opens, so the first
//! message does not wait for a cold load (often 30–60 s for a large model).
//! Only when nothing has to be asked: see [`crate::memory::preload_split`].

use crate::state::AppState;
use crate::state::RuntimeModel;
use buro_core::{Capability, RuntimeKind};
use buro_runtime::RuntimeAdapter;
use tauri::{AppHandle, Manager};

/// Gives the window and the engine install check time to settle first.
const LAUNCH_DELAY: std::time::Duration = std::time::Duration::from_secs(3);

/// The local chat model to have ready: the one of the latest local answer
/// if it is still installed, otherwise what automatic mode would pick.
pub fn pick(state: &AppState, installed: &[RuntimeModel]) -> Option<RuntimeModel> {
    let settings = state.settings().ok()?;
    let last = state
        .store()
        .ok()
        .and_then(|s| {
            s.last_model_for_runtime(&RuntimeKind::LlamaCpp.to_string())
                .ok()
        })
        .flatten();
    let explicit = last
        .as_deref()
        .filter(|name| installed.iter().any(|m| m.model.name == *name))
        .or_else(|| {
            (!settings.auto_mode)
                .then_some(settings.chat_model.as_deref())
                .flatten()
        });
    crate::commands::chat::resolve_model(state, Capability::Chat, &settings, explicit, installed)
        .filter(|m| m.runtime == RuntimeKind::LlamaCpp)
}

pub fn at_launch(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(LAUNCH_DELAY).await;
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let state = state.inner();
        // The engine learns each model's load settings (template, layers).
        crate::model_presets::sync_all(state).await;
        let Ok(settings) = state.settings() else {
            return;
        };
        if !settings.preload_model || !state.llamacpp.runtime_installed() {
            return;
        }
        // A message sent in the meantime is already loading what it needs.
        if state.llamacpp.current_model().is_some() {
            return;
        }
        let installed = state.installed_models().await;
        let Some(model) = pick(state, &installed) else {
            return;
        };
        let name = model.model.name.clone();
        let Some(num_gpu) = crate::memory::preload_split(state, &model).await else {
            tracing::info!(model = %name, "not preloading: the first message decides how to fit it");
            return;
        };
        let num_ctx = crate::model_presets::context_for(state, &settings, &name);
        let started = std::time::Instant::now();
        match state
            .llamacpp
            .load_model_with(&name, num_gpu, Some(num_ctx))
            .await
        {
            Ok(()) => tracing::info!(
                model = %name,
                ms = started.elapsed().as_millis() as u64,
                "chat model preloaded at launch"
            ),
            Err(e) => tracing::info!(model = %name, error = %e, "preload skipped"),
        }
    });
}

/// How often the idle check runs.
const IDLE_CHECK: std::time::Duration = std::time::Duration::from_secs(30);
/// Silence before the open conversation's cache is written to disk.
const SAVE_AFTER_IDLE: std::time::Duration = std::time::Duration::from_secs(60);

/// Frees the GPU when the chat model sat unused for
/// `free_gpu_after_minutes` (like Ollama's keep-alive): games and other
/// programs get the video memory back, and the next message reloads the
/// model and goes on with the saved conversation. That conversation is saved
/// after a minute of silence even when the GPU is never freed, so closing
/// BURO or a crash does not lose what the model already read.
pub fn free_gpu_when_idle(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(IDLE_CHECK).await;
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            state.llamacpp.save_if_idle(SAVE_AFTER_IDLE).await;
            let minutes = state
                .settings()
                .map(|s| s.free_gpu_after_minutes)
                .unwrap_or(0);
            if minutes == 0 {
                continue;
            }
            let idle = std::time::Duration::from_secs(u64::from(minutes) * 60);
            if let Some(model) = state.llamacpp.unload_if_idle(idle).await {
                let _ = state
                    .store()
                    .map(|s| s.audit("system", "model.unload_idle", Some(&model), "ok", None));
            }
        }
    });
}
