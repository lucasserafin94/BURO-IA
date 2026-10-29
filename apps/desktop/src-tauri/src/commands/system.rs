use crate::error::{CmdResult, CommandError};
use crate::settings::AppSettings;
use crate::state::AppState;
use buro_core::RuntimeKind;
use buro_hardware::{HardwareProfile, MachineTier};
use buro_model_registry::CatalogOrigin;
use buro_runtime::RuntimeStatus;
use serde::Serialize;
use tauri::State;
use tauri_plugin_opener::OpenerExt;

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

#[tauri::command]
pub async fn get_runtime_status(state: State<'_, AppState>) -> CmdResult<Vec<RuntimeStatus>> {
    let (a, b) = tokio::join!(state.ollama_status(), state.llamacpp_status());
    Ok(vec![a, b])
}

impl AppState {
    async fn ollama_status(&self) -> RuntimeStatus {
        buro_runtime::RuntimeAdapter::detect(self.ollama.as_ref()).await
    }
    async fn llamacpp_status(&self) -> RuntimeStatus {
        buro_runtime::RuntimeAdapter::detect(self.llamacpp.as_ref()).await
    }
}

#[tauri::command]
pub async fn start_runtime(
    state: State<'_, AppState>,
    kind: RuntimeKind,
) -> CmdResult<RuntimeStatus> {
    let adapter = state.adapter(kind)?;
    adapter.start().await?;
    Ok(adapter.detect().await)
}

/// Opens the runtime's official download page in the system browser. The
/// URL comes from the adapter, never from the frontend.
#[tauri::command]
pub async fn open_runtime_download(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    kind: RuntimeKind,
) -> CmdResult<()> {
    let url = state.adapter(kind)?.install_url();
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| CommandError::internal(e.to_string()))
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
        models_dir: AppState::ollama_models_dir().display().to_string(),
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

#[tauri::command]
pub fn update_settings(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> CmdResult<AppSettings> {
    settings.validate().map_err(CommandError::invalid)?;
    state.save_settings(&settings)?;
    Ok(settings)
}
