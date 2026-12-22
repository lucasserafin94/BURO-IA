use crate::error::{CmdResult, CommandError};
use crate::settings::AppSettings;
use crate::state::AppState;
use buro_hardware::{HardwareProfile, MachineTier};
use buro_model_registry::CatalogOrigin;
use buro_runtime::RuntimeStatus;
use serde::Serialize;
use tauri::State;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareView {
    pub profile: HardwareProfile,
    pub tier: MachineTier,
}

#[tauri::command]
pub async fn get_hardware_profile(
    state: State<'_, AppState>,
    refresh: bool,
) -> CmdResult<HardwareView> {
    let profile = state.hardware(refresh).await?;
    Ok(HardwareView {
        tier: profile.tier(),
        profile,
    })
}

/// BURO's own chat engine: installed or not, running a model or idle.
#[tauri::command]
pub async fn get_runtime_status(state: State<'_, AppState>) -> CmdResult<Vec<RuntimeStatus>> {
    Ok(vec![
        buro_runtime::RuntimeAdapter::detect(state.llamacpp.as_ref()).await,
    ])
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: &'static str,
    pub data_dir: String,
    pub log_dir: String,
    pub db_path: String,
    pub models_dir: String,
    pub registry_version: u64,
    pub registry_updated_at: String,
    pub registry_origin: CatalogOrigin,
    pub registry_models: usize,
    /// True when this build has a signing key and can fetch signed catalog
    /// updates from the official URL.
    pub registry_remote_enabled: bool,
}

#[tauri::command]
pub fn get_app_info(state: State<'_, AppState>) -> CmdResult<AppInfo> {
    let reg = state
        .registry
        .read()
        .map_err(|_| CommandError::internal("registry lock"))?;
    Ok(AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        data_dir: state.paths.data_dir.display().to_string(),
        log_dir: state.paths.log_dir.display().to_string(),
        db_path: state.paths.db_path.display().to_string(),
        models_dir: state.llamacpp.models_dir().display().to_string(),
        registry_version: reg.version(),
        registry_updated_at: reg.updated_at().to_string(),
        registry_origin: reg.origin(),
        registry_models: reg.models().len(),
        registry_remote_enabled: buro_model_registry::remote_updates_enabled(),
    })
}

#[tauri::command]
pub async fn update_registry(state: State<'_, AppState>) -> CmdResult<bool> {
    // Only the official signed catalog is used; the URL and key are compiled
    // in, so the webview cannot redirect updates.
    // Fetch outside the lock, then swap.
    let mut reg = state
        .registry
        .read()
        .map_err(|_| CommandError::internal("registry lock"))?
        .clone();
    let changed = reg.update_official(&state.http).await?;
    if changed {
        *state
            .registry
            .write()
            .map_err(|_| CommandError::internal("registry lock"))? = reg;
    }
    Ok(changed)
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> CmdResult<AppSettings> {
    state.settings()
}

/// The settings changed, here or on a paired phone: carries all of them.
pub const SETTINGS_EVENT: &str = "buro://settings-changed";

/// Every saved change of the settings reaches the window from now on.
pub fn announce_settings(app: &tauri::AppHandle, state: &AppState) {
    use tauri::Emitter;
    let app = app.clone();
    state.on_settings_saved(move |s| {
        if let Err(e) = app.emit(SETTINGS_EVENT, s) {
            tracing::warn!(error = %e, "settings event");
        }
    });
}

/// [`AppState::change_settings`], and what a change needs outside the
/// settings: the voice keyboard's shortcut.
pub fn change_settings<E: From<CommandError>>(
    app: &tauri::AppHandle,
    state: &AppState,
    change: impl FnOnce(&AppSettings) -> Result<AppSettings, E>,
) -> Result<AppSettings, E> {
    let mut voice_before = false;
    let new = state.change_settings(|now| {
        voice_before = now.voice_keyboard;
        change(now)
    })?;
    if voice_before != new.voice_keyboard {
        crate::voice_keyboard::apply(app, new.voice_keyboard);
    }
    Ok(new)
}

/// Changes only the settings named in `patch`.
#[tauri::command]
pub fn patch_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    patch: serde_json::Map<String, serde_json::Value>,
) -> CmdResult<AppSettings> {
    change_settings(&app, &state, |now| {
        now.patched(&patch)
            .map_err(|e| CommandError::invalid(e.to_string()))
    })
}

/// Replaces all the settings. Being retired: a caller with an old copy
/// undoes changes made elsewhere, so new code uses [`patch_settings`].
#[tauri::command]
pub fn update_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    settings: AppSettings,
) -> CmdResult<AppSettings> {
    settings.validate().map_err(CommandError::invalid)?;
    change_settings(&app, &state, |_| Ok(settings))
}
