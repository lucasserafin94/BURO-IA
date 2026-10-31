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
        Some("wav") => Some("audio/wav"),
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

/// Copies an asset to a location the user picks in the native save dialog
/// (opened here, so the UI never supplies a path). The copy keeps the
/// original extension. Returns `false` when the user cancels.
#[tauri::command]
pub async fn save_asset_copy(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
    suggested_name: Option<String>,
) -> CmdResult<bool> {
    let src = existing_path(&state, &id)?;
    let src_path = Path::new(&src);
    let ext = src_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| CommandError::invalid("Arquivo sem extensão."))?;
    let name = suggested_copy_name(suggested_name.as_deref(), src_path, &ext);
    let Some(dest) =
        crate::dialogs::save_path(&app, &name, &ext.to_ascii_uppercase(), &[&ext]).await?
    else {
        return Ok(false);
    };
    check_copy_destination(&dest, &ext)?;
    tokio::fs::copy(&src, &dest).await?;
    tracing::info!(asset = %id, "asset saved by user");
    Ok(true)
}

/// Sanitized file name for the save dialog, always with `ext`.
fn suggested_copy_name(suggested: Option<&str>, src: &Path, ext: &str) -> String {
    let base = suggested
        .map(crate::attachments::sanitize_name)
        .unwrap_or_else(|| {
            crate::attachments::sanitize_name(
                &src.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            )
        });
    let p = Path::new(&base);
    let same_ext = p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext));
    if same_ext {
        base
    } else {
        format!("{base}.{ext}")
    }
}

fn check_copy_destination(dest: &Path, ext: &str) -> CmdResult<()> {
    if !dest.is_absolute()
        || dest
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(CommandError::invalid("Destino inválido."));
    }
    let same_ext = dest
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext));
    if !same_ext {
        return Err(CommandError::invalid(
            "Mantenha a mesma extensão do arquivo original.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_name_keeps_original_extension() {
        let src = Path::new("/data/out/a.png");
        assert_eq!(
            suggested_copy_name(Some("foto.png"), src, "png"),
            "foto.png"
        );
        assert_eq!(
            suggested_copy_name(Some("foto.bat"), src, "png"),
            "foto.bat.png"
        );
        assert_eq!(
            suggested_copy_name(Some("../../x"), src, "png"),
            "_.._x.png"
        );
        assert_eq!(suggested_copy_name(None, src, "png"), "a.png");
    }

    #[test]
    fn copy_destination_must_match_extension() {
        let base = if cfg!(windows) { "C:\\x\\" } else { "/x/" };
        assert!(check_copy_destination(Path::new(&format!("{base}a.png")), "png").is_ok());
        assert!(check_copy_destination(Path::new(&format!("{base}a.bat")), "png").is_err());
        assert!(check_copy_destination(Path::new("a.png"), "png").is_err());
    }
}
