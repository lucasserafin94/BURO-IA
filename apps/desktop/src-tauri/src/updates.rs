//! App updates: new versions published on GitHub Releases, signed with
//! BURO's updater key (minisign) and verified before anything is installed.
//! The only automatic network call is the version check at launch. Nothing
//! is installed without a click, unless the person turned on "Instalar
//! sozinho" (Configurações → Atualizações).

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use serde::Serialize;
use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};

/// Progress of a download the person started (`done` / `total` bytes).
pub const UPDATE_EVENT: &str = "buro://update";
/// A newer version was found by the check at launch.
pub const UPDATE_AVAILABLE_EVENT: &str = "buro://update-available";
/// Wait after launch, so the check never competes with the first message.
const LAUNCH_DELAY: Duration = Duration::from_secs(20);
/// How often an automatic update, already downloaded, looks whether BURO is
/// free.
const FREE_POLL: Duration = Duration::from_secs(5);
/// Longest wait for the open conversation's cache to be written to disk.
const SAVE_LIMIT: Duration = Duration::from_secs(5);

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
    // No `latest.json` on GitHub (no release published yet).
    let unpublished = matches!(e, tauri_plugin_updater::Error::ReleaseNotFound);
    let text = e.to_string();
    let lower = text.to_ascii_lowercase();
    if unpublished {
        CommandError::new(
            "update_unpublished",
            "Ainda não há uma versão do BURO publicada para baixar. Quando sair uma, ela aparece aqui.",
        )
    } else if lower.contains("signature") {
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
    install(&app, &state, update, By::Person).await
}

/// "Atualizar agora" (Configurações → Atualizações): looks for the latest
/// version and, when there is one, downloads, verifies and installs it and
/// restarts BURO. Returns the check when this is already the latest.
#[tauri::command]
pub async fn update_now(app: AppHandle, state: State<'_, AppState>) -> CmdResult<UpdateInfo> {
    let view = check(&app).await?;
    if view.version.is_none() {
        return Ok(view);
    }
    let update = app
        .try_state::<PendingUpdate>()
        .and_then(|p| p.0.lock().ok().and_then(|mut s| s.take()))
        .ok_or_else(|| CommandError::internal("atualização encontrada sumiu"))?;
    install(&app, &state, update, By::Person).await?;
    Ok(view)
}

/// Who asked for the update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    Person,
    /// "Instalar sozinho", at launch.
    Itself,
}

/// Whether an answer, a task or an image would be cut if the app closed for
/// the installer now.
fn busy(state: &AppState) -> bool {
    state.turns.any()
        || state.generations.lock().is_ok_and(|g| !g.is_empty())
        || crate::tasks::running()
}

/// The update, back to where "Atualizar" takes it from, and why not now.
fn not_now(app: &AppHandle, update: Update) -> CommandError {
    if let Some(pending) = app.try_state::<PendingUpdate>() {
        if let Ok(mut slot) = pending.0.lock() {
            *slot = Some(update);
        }
    }
    CommandError::invalid(
        "Espere a resposta ou a tarefa em andamento terminar (ou pare-a) antes de atualizar.",
    )
}

/// Whether BURO may close for the installer. Asked after the download, which
/// takes minutes: an answer or a task may have started in them. An automatic
/// update waits for it to end; the person who clicked hears about it.
async fn may_close<F: Future<Output = ()>>(
    by: By,
    busy: impl Fn() -> bool,
    save: impl Fn() -> F,
    poll: Duration,
) -> bool {
    loop {
        if !busy() {
            save().await;
            // Saving takes a moment: something may have started in it.
            if !busy() {
                return true;
            }
        }
        if by == By::Person {
            return false;
        }
        tokio::time::sleep(poll).await;
    }
}

async fn install(app: &AppHandle, state: &AppState, update: Update, by: By) -> CmdResult<()> {
    if by == By::Person && busy(state) {
        return Err(not_now(app, update));
    }
    let done = std::sync::atomic::AtomicU64::new(0);
    let emit = |p: UpdateProgress| {
        let _ = app.emit(UPDATE_EVENT, p);
    };
    let failed = |err: CommandError| {
        emit(UpdateProgress {
            done: 0,
            total: None,
            status: "failed",
            error: Some(err.message.clone()),
        });
        err
    };
    let bytes = update
        .download(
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
            || {},
        )
        .await
        .map_err(|e| failed(friendly(e)))?;
    // On Windows the installer ends BURO at once, without the exit steps that
    // save the conversation's cache.
    let save = || async move {
        let saving = state.llamacpp.save_if_idle(Duration::ZERO);
        let _ = tokio::time::timeout(SAVE_LIMIT, saving).await;
    };
    if !may_close(by, || busy(state), save, FREE_POLL).await {
        return Err(failed(not_now(app, update)));
    }
    emit(UpdateProgress {
        done: done.load(std::sync::atomic::Ordering::Relaxed),
        total: None,
        status: "installing",
        error: None,
    });
    update.install(bytes).map_err(|e| failed(friendly(e)))?;
    tracing::info!(version = %update.version, "update installed; restarting");
    app.restart()
}

/// The check at launch, when the person keeps "Procurar atualizações" on.
/// With "Instalar sozinho" on, a version found is downloaded right away and
/// installed as soon as nothing is being answered.
/// Quiet on any failure: being offline is normal for a local-first app.
pub fn check_at_launch(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(LAUNCH_DELAY).await;
        let settings = app.try_state::<AppState>().and_then(|s| s.settings().ok());
        let Some(settings) = settings.filter(|s| s.check_updates) else {
            return;
        };
        match check(&app).await {
            Ok(view) if view.version.is_some() => {
                tracing::info!(version = ?view.version, "update available");
                let _ = app.emit(UPDATE_AVAILABLE_EVENT, view);
                if settings.install_updates {
                    let state = app.state::<AppState>();
                    // Not taken: the button of the banner works meanwhile.
                    let update = app
                        .try_state::<PendingUpdate>()
                        .and_then(|p| p.0.lock().ok().and_then(|s| s.clone()));
                    if let Some(update) = update {
                        if let Err(e) = install(&app, &state, update, By::Itself).await {
                            tracing::info!(code = e.code, "automatic update not installed");
                        }
                    }
                }
            }
            Ok(_) => {}
            Err(e) => tracing::info!(code = e.code, "update check skipped"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_published_release_is_explained_not_called_a_network_error() {
        let e = friendly(tauri_plugin_updater::Error::ReleaseNotFound);
        assert_eq!(e.code, "update_unpublished");
        assert!(e.message.contains("Ainda não há uma versão"));
    }

    fn state(dir: &std::path::Path) -> AppState {
        let paths = crate::state::AppPaths {
            data_dir: dir.join("data"),
            log_dir: dir.join("logs"),
            db_path: dir.join("buro.db"),
            registry_cache: dir.join("registry.json"),
        };
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        AppState::new(
            paths,
            buro_conversations::Store::open_in_memory().unwrap(),
            buro_model_registry::ModelRegistry::load(None).unwrap(),
            tx,
        )
    }

    #[tokio::test]
    async fn what_starts_during_the_download_is_not_cut_by_the_installer() {
        const POLL: Duration = Duration::from_millis(2);
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        assert!(may_close(By::Person, || busy(&st), || async {}, POLL).await);

        // A team dividing the request: no token yet.
        let answer = crate::turn::mark(&st, "c1");
        assert!(busy(&st));
        assert!(!may_close(By::Person, || busy(&st), || async {}, POLL).await);
        let ended = std::sync::atomic::AtomicBool::new(false);
        let (closes, ()) = tokio::join!(
            may_close(By::Itself, || busy(&st), || async {}, POLL),
            async {
                tokio::time::sleep(POLL * 10).await;
                ended.store(true, std::sync::atomic::Ordering::SeqCst);
                drop(answer);
            }
        );
        assert!(closes && ended.load(std::sync::atomic::Ordering::SeqCst));

        // An image of a team, beside the chat.
        let image = crate::turn::mark_background(&st);
        assert!(busy(&st));
        drop(image);

        // Something starts while the cache is being saved.
        let started = std::cell::Cell::new(false);
        let save = || async { started.set(true) };
        assert!(!may_close(By::Person, || started.get(), save, POLL).await);
    }
}
