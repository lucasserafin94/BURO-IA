//! Native file dialogs opened by the backend.
//!
//! The webview never chooses a file-system path: commands that read or write
//! user files open the dialog here and only act on what the user picked. The
//! frontend can at most suggest a file name, which is sanitized.

use crate::error::{CmdResult, CommandError};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};

fn builder(app: &AppHandle) -> FileDialogBuilder<tauri::Wry> {
    let dialog = app.dialog().file();
    match app.get_webview_window("main") {
        Some(w) => dialog.set_parent(&w),
        None => dialog,
    }
}

fn to_path(p: FilePath) -> CmdResult<PathBuf> {
    p.into_path()
        .map_err(|_| CommandError::invalid("Local de arquivo não suportado."))
}

/// Asks where to save `file_name`. `None` when the user cancels.
pub async fn save_path(
    app: &AppHandle,
    file_name: &str,
    filter_name: &str,
    extensions: &[&str],
) -> CmdResult<Option<PathBuf>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = builder(app).set_file_name(file_name);
    if !extensions.is_empty() {
        dialog = dialog.add_filter(filter_name, extensions);
    }
    dialog.save_file(move |p| {
        let _ = tx.send(p);
    });
    let picked = rx
        .await
        .map_err(|_| CommandError::internal("save dialog closed"))?;
    picked.map(to_path).transpose()
}

/// Asks the user to pick one or more files. `None` when cancelled.
pub async fn open_paths(app: &AppHandle) -> CmdResult<Option<Vec<PathBuf>>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    builder(app).pick_files(move |p| {
        let _ = tx.send(p);
    });
    let picked = rx
        .await
        .map_err(|_| CommandError::internal("open dialog closed"))?;
    picked
        .map(|v| v.into_iter().map(to_path).collect::<CmdResult<Vec<_>>>())
        .transpose()
}

/// Asks the user to pick one folder. `None` when cancelled.
pub async fn pick_folder(app: &AppHandle) -> CmdResult<Option<PathBuf>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    builder(app).pick_folder(move |p| {
        let _ = tx.send(p);
    });
    let picked = rx
        .await
        .map_err(|_| CommandError::internal("folder dialog closed"))?;
    picked.map(to_path).transpose()
}

/// Asks the user to pick one file, optionally of the given extensions.
/// `None` when cancelled.
pub async fn pick_file(
    app: &AppHandle,
    filter_name: &str,
    extensions: &[&str],
) -> CmdResult<Option<PathBuf>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = builder(app);
    if !extensions.is_empty() {
        dialog = dialog.add_filter(filter_name, extensions);
    }
    dialog.pick_file(move |p| {
        let _ = tx.send(p);
    });
    let picked = rx
        .await
        .map_err(|_| CommandError::internal("open dialog closed"))?;
    picked.map(to_path).transpose()
}
