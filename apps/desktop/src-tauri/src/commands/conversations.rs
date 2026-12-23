use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_conversations::{
    export_conversation as render_export, Conversation, ExportFormat, Message, SearchHit,
};
use std::path::{Component, Path};
use tauri::State;

pub const DEFAULT_TITLE: &str = "Nova conversa";

#[tauri::command]
pub fn list_conversations(state: State<'_, AppState>) -> CmdResult<Vec<Conversation>> {
    Ok(state.store()?.list_conversations()?)
}

/// The conversations with `query` in the title or in a message, and where.
#[tauri::command]
pub fn search_conversations(
    state: State<'_, AppState>,
    query: String,
) -> CmdResult<Vec<SearchHit>> {
    Ok(state.store()?.search(&query)?)
}

#[tauri::command]
pub fn create_conversation(state: State<'_, AppState>) -> CmdResult<Conversation> {
    Ok(state.store()?.create_conversation(DEFAULT_TITLE)?)
}

#[tauri::command]
pub fn rename_conversation(state: State<'_, AppState>, id: String, title: String) -> CmdResult<()> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(CommandError::invalid(
            "O título deve ter entre 1 e 120 caracteres.",
        ));
    }
    Ok(state.store()?.rename_conversation(&id, title)?)
}

#[tauri::command]
pub fn delete_conversation(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    if let Some(t) = state
        .generations
        .lock()
        .ok()
        .and_then(|mut g| g.remove(&id))
    {
        t.cancel();
    }
    let store = state.store()?;
    // Read before the delete: the cascade takes the rows, not the files.
    let exists = store.get_conversation(&id).is_ok();
    let attachments = store.conversation_attachment_paths(&id)?;
    let assets = store.conversation_asset_paths(&id)?;
    store.delete_conversation(&id)?;
    // Only after the rows are gone, so a failed delete never leaves rows
    // pointing at removed files.
    if exists {
        crate::attachments::remove_conversation_files(
            &state.paths.data_dir,
            &id,
            &attachments,
            &assets,
        );
        crate::projects::forget_conversation(&state.paths.data_dir, &id);
    }
    state.llamacpp.forget_conversation(&id);
    store.audit("user", "conversation.delete", Some(&id), "allowed", None)?;
    Ok(())
}

#[tauri::command]
pub fn get_messages(state: State<'_, AppState>, id: String) -> CmdResult<Vec<Message>> {
    Ok(state.store()?.list_messages(&id)?)
}

/// Validates an export destination chosen in the native save dialog.
pub fn validate_export_path(path: &Path, format: ExportFormat) -> CmdResult<()> {
    if !path.is_absolute() {
        return Err(CommandError::invalid(
            "O caminho de exportação deve ser absoluto.",
        ));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(CommandError::invalid("Caminho de exportação inválido."));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let ok = match format {
        ExportFormat::Markdown => matches!(ext.as_deref(), Some("md") | Some("markdown")),
        ExportFormat::Json => ext.as_deref() == Some("json"),
        ExportFormat::Html => matches!(ext.as_deref(), Some("html") | Some("htm")),
    };
    if !ok {
        return Err(CommandError::invalid(format!(
            "Use a extensão .{}.",
            format.extension()
        )));
    }
    Ok(())
}

/// Exports a conversation to a file the user picks in the native save
/// dialog (opened here; the UI never supplies a path). Returns `false` when
/// the user cancels.
#[tauri::command]
pub async fn export_conversation(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
    format: ExportFormat,
) -> CmdResult<bool> {
    let (conv, messages) = {
        let store = state.store()?;
        (store.get_conversation(&id)?, store.list_messages(&id)?)
    };
    let ext = format.extension();
    let title: String = conv.title.chars().take(60).collect();
    let name = format!("{}.{ext}", crate::attachments::sanitize_name(&title));
    let filter = ext.to_ascii_uppercase();
    let Some(path) = crate::dialogs::save_path(&app, &name, &filter, &[ext]).await? else {
        return Ok(false);
    };
    validate_export_path(&path, format)?;
    let content = render_export(&conv, &messages, format)?;
    tokio::fs::write(&path, content).await?;
    let kind = format!("export.{ext}");
    state
        .store()?
        .add_asset(&id, None, &kind, &path.display().to_string())?;
    tracing::info!(conversation = %id, ?format, "conversation exported");
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_path_validation() {
        let base = if cfg!(windows) {
            "C:\\Users\\x\\"
        } else {
            "/home/x/"
        };
        assert!(
            validate_export_path(Path::new(&format!("{base}chat.md")), ExportFormat::Markdown)
                .is_ok()
        );
        assert!(validate_export_path(
            Path::new(&format!("{base}chat.exe")),
            ExportFormat::Markdown
        )
        .is_err());
        assert!(validate_export_path(Path::new("chat.md"), ExportFormat::Markdown).is_err());
        assert!(validate_export_path(
            Path::new(&format!("{base}..{}evil.json", std::path::MAIN_SEPARATOR)),
            ExportFormat::Json
        )
        .is_err());
        assert!(
            validate_export_path(Path::new(&format!("{base}c.HTML")), ExportFormat::Html).is_ok()
        );
    }
}
