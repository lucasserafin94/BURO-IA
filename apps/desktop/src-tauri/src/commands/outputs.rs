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

/// Largest asset returned inline to the UI.
const MAX_INLINE_BYTES: u64 = 40 * 1024 * 1024;

fn mime_for(path: &Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg") | Some("jpeg") => Some("image/jpeg"),
        Some("webp") => Some("image/webp"),
        Some("webm") => Some("video/webm"),
        _ => None,
    }
}

/// Returns a generated image as a `data:` URL for display in the chat.
#[tauri::command]
pub fn get_asset_data(state: State<'_, AppState>, id: String) -> CmdResult<String> {
    use base64::Engine;
    let path = existing_path(&state, &id)?;
    let p = Path::new(&path);
    let mime =
        mime_for(p).ok_or_else(|| CommandError::invalid("Este arquivo não pode ser exibido."))?;
    let len = std::fs::metadata(p)?.len();
    if len > MAX_INLINE_BYTES {
        return Err(CommandError::invalid("Arquivo grande demais para exibir."));
    }
    let bytes = std::fs::read(p)?;
    Ok(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

/// Copies an asset to a location the user picked in the save dialog.
#[tauri::command]
pub fn save_asset_copy(state: State<'_, AppState>, id: String, dest: String) -> CmdResult<()> {
    let src = existing_path(&state, &id)?;
    let dest = Path::new(&dest);
    if !dest.is_absolute()
        || dest
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(CommandError::invalid("Destino inválido."));
    }
    let src_ext = Path::new(&src).extension().map(|e| e.to_ascii_lowercase());
    let dest_ext = dest.extension().map(|e| e.to_ascii_lowercase());
    if src_ext != dest_ext {
        return Err(CommandError::invalid(
            "Mantenha a mesma extensão do arquivo original.",
        ));
    }
    std::fs::copy(&src, dest)?;
    tracing::info!(asset = %id, "asset saved by user");
    Ok(())
}
