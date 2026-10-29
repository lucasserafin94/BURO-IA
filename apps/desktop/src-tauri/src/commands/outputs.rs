//! Files BURO produced. The frontend only ever passes an asset id; the path
//! comes from the database, so the UI cannot open arbitrary files.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_conversations::Asset;
use serde::Serialize;
use std::path::Path;
use tauri::State;
use tauri_plugin_opener::OpenerExt;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputView {
    #[serde(flatten)]
    pub asset: Asset,
    pub file_name: String,
    pub size: Option<u64>,
    /// False when the user moved or deleted the file outside BURO.
    pub exists: bool,
}

fn view(asset: Asset) -> OutputView {
    let p = Path::new(&asset.path);
    let meta = std::fs::metadata(p).ok();
    OutputView {
        file_name: p
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| asset.path.clone()),
        size: meta.as_ref().map(|m| m.len()),
        exists: meta.is_some_and(|m| m.is_file()),
        asset,
    }
}

#[tauri::command]
pub fn list_outputs(
    state: State<'_, AppState>,
    conversation_id: Option<String>,
) -> CmdResult<Vec<OutputView>> {
    let assets = state.store()?.list_assets(conversation_id.as_deref())?;
    Ok(assets.into_iter().map(view).collect())
}

fn existing_path(state: &AppState, id: &str) -> CmdResult<String> {
    let asset = state.store()?.get_asset(id)?;
    if !Path::new(&asset.path).is_file() {
        return Err(CommandError::new(
            "not_found",
            "O arquivo não existe mais nesse local.",
        ));
    }
    Ok(asset.path)
}

/// Opens the file with the system's default application.
#[tauri::command]
pub fn open_output(app: tauri::AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<()> {
    let path = existing_path(&state, &id)?;
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|e| CommandError::internal(e.to_string()))
}

/// Shows the file selected in the system file manager.
#[tauri::command]
pub fn reveal_output(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<()> {
    let path = existing_path(&state, &id)?;
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(|e| CommandError::internal(e.to_string()))
}
