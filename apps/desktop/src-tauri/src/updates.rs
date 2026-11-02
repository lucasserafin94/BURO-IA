//! App updates: new versions published on GitHub Releases, signed with
//! BURO's updater key (minisign) and verified before anything is installed.
//! The only network call is the version check (and the download the person
//! starts); nothing is installed without a click.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};

/// Progress of a download the person started (`done` / `total` bytes).
pub const UPDATE_EVENT: &str = "buro://update";
/// A newer version was found by the check at launch.
pub const UPDATE_AVAILABLE_EVENT: &str = "buro://update-available";
/// Wait after launch, so the check never competes with the first message.
const LAUNCH_DELAY: std::time::Duration = std::time::Duration::from_secs(20);

/// The update found by the last check, kept for `install_update`.
#[derive(Default)]
pub struct PendingUpdate(Mutex<Option<Update>>);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    /// `None` when this is the latest version.
    pub version: Option<String>,
    pub notes: Option<String>,
    pub date: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub done: u64,
    pub total: Option<u64>,
    /// `downloading`, `installing` or `failed`.
    pub status: &'static str,
    pub error: Option<String>,
}

fn friendly(e: tauri_plugin_updater::Error) -> CommandError {
    let text = e.to_string();
    let lower = text.to_ascii_lowercase();
    if lower.contains("signature") {
        CommandError::new(
            "update_signature",
            "A atualização foi recusada: a assinatura não confere. Nada foi instalado.",
        )
    } else if lower.contains("network")
        || lower.contains("connect")
        || lower.contains("dns")
        || lower.contains("timed out")
        || lower.contains("request")
    {
        CommandError::new(
            "update_network",
            "Não consegui falar com o GitHub para procurar atualizações. Confira a internet e tente de novo.",
        )
    } else {
        tracing::warn!(error = %text, "update failed");
        CommandError::new(
            "update_failed",
            "Não foi possível procurar ou instalar a atualização.",
        )
    }
}

fn info(app: &AppHandle, update: Option<&Update>) -> UpdateInfo {
    UpdateInfo {
        current_version: app.package_info().version.to_string(),
        version: update.map(|u| u.version.clone()),
        notes: update.and_then(|u| u.body.clone()),
        date: update.and_then(|u| u.date.map(|d| d.to_string())),
    }
}

async fn check(app: &AppHandle) -> CmdResult<UpdateInfo> {
    let found = app
        .updater()
        .map_err(friendly)?
        .check()
        .await
        .map_err(friendly)?;
    let view = info(app, found.as_ref());
    if let Some(pending) = app.try_state::<PendingUpdate>() {
        if let Ok(mut slot) = pending.0.lock() {
            *slot = found;
        }
    }
    Ok(view)
}

/// "Procurar atualização" in Configurações → Geral.
#[tauri::command]
pub async fn check_update(app: AppHandle) -> CmdResult<UpdateInfo> {
    check(&app).await
}

/// Downloads, verifies and installs the update found by the last check, then
/// restarts BURO. Progress goes out as [`UPDATE_EVENT`].
#[tauri::command]
pub async fn install_update(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    let update = app
        .try_state::<PendingUpdate>()
        .and_then(|p| p.0.lock().ok().and_then(|mut s| s.take()))
        .ok_or_else(|| CommandError::invalid("Procure a atualização de novo antes de instalar."))?;
    // Nothing may be writing a reply when the app closes for the installer.
    if state
        .generations
        .lock()
        .map(|g| !g.is_empty())
        .unwrap_or(false)
    {
        if let Some(pending) = app.try_state::<PendingUpdate>() {
            if let Ok(mut slot) = pending.0.lock() {
                *slot = Some(update);
            }
        }
        return Err(CommandError::invalid(
            "Espere a resposta em andamento terminar (ou pare-a) antes de atualizar.",
        ));
    }
    let done = std::sync::atomic::AtomicU64::new(0);
    let emit = |p: UpdateProgress| {
        let _ = app.emit(UPDATE_EVENT, p);
    };
    let result = update
        .download_and_install(
            |chunk, total| {
                let now = done.fetch_add(chunk as u64, std::sync::atomic::Ordering::Relaxed)
                    + chunk as u64;
                emit(UpdateProgress {
                    done: now,
                    total,
                    status: "downloading",
                    error: None,
                });
            },
            || {
                emit(UpdateProgress {
                    done: done.load(std::sync::atomic::Ordering::Relaxed),
                    total: None,
                    status: "installing",
                    error: None,
                })
            },
        )
        .await;
    match result {
        Ok(()) => {
            tracing::info!(version = %update.version, "update installed; restarting");
            app.restart()
        }
        Err(e) => {
            let err = friendly(e);
            emit(UpdateProgress {
                done: 0,
                total: None,
                status: "failed",
                error: Some(err.message.clone()),
            });
            Err(err)
        }
    }
}

/// The check at launch, when the person keeps "Procurar atualizações" on.
/// Quiet on any failure: being offline is normal for a local-first app.
pub fn check_at_launch(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(LAUNCH_DELAY).await;
        let enabled = app
            .try_state::<AppState>()
            .and_then(|s| s.settings().ok())
            .is_some_and(|s| s.check_updates);
        if !enabled {
            return;
        }
        match check(&app).await {
            Ok(view) if view.version.is_some() => {
                tracing::info!(version = ?view.version, "update available");
                let _ = app.emit(UPDATE_AVAILABLE_EVENT, view);
            }
            Ok(_) => {}
            Err(e) => tracing::info!(code = e.code, "update check skipped"),
        }
    });
}
