//! Models installed and deleted by other programs through the local server
//! (`/api/pull`, `/api/delete`), when "Permitir instalar e apagar modelos"
//! is on. An installation is the same download the window starts: catalog
//! or models the person added, only with the internet on. A deletion is
//! asked in the window every time, whatever the agent's permission mode.

use crate::error::CommandError;
use crate::settings::InternetAccess;
use crate::state::AppState;
use buro_api_server::{BackendError, PullStep};
use buro_core::{Capability, RuntimeKind};
use buro_model_manager::{DownloadManager, DownloadState, DownloadStatus};
use buro_permissions::{Decision, GrantScope, Permission, PermissionRequest};
use serde::Serialize;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::oneshot;

/// Carries every open request, each time one opens or ends.
pub const DELETE_ASKS_EVENT: &str = "buro://api-delete-asks";
/// No answer in this time is a no.
const ANSWER_TIME: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(250);
const PREFIX: &str = "llamacpp:";

/// Another program wants to delete a model: what the card shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteAsk {
    pub id: String,
    pub model: String,
    /// Bytes on disk.
    pub size: u64,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
enum NotAgreed {
    #[error("já há um pedido para apagar esse modelo esperando resposta no BURO")]
    AlreadyAsked,
    #[error("a pessoa recusou o pedido no BURO")]
    Denied,
    #[error("ninguém confirmou no BURO em 2 minutos; o modelo não foi apagado")]
    NoAnswer,
}

/// The requests waiting for the person.
#[derive(Default)]
pub struct DeleteAsks(Mutex<Vec<(DeleteAsk, oneshot::Sender<bool>)>>);

/// Closes a request however it ends, also when the program that asked goes
/// away: a card nobody waits for must not stay on the screen.
struct Open<'a, F: Fn()> {
    asks: &'a DeleteAsks,
    id: String,
    changed: F,
}

impl<F: Fn()> Drop for Open<'_, F> {
    fn drop(&mut self) {
        self.asks.lock().retain(|(a, _)| a.id != self.id);
        (self.changed)();
    }
}

impl DeleteAsks {
    fn lock(&self) -> MutexGuard<'_, Vec<(DeleteAsk, oneshot::Sender<bool>)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn list(&self) -> Vec<DeleteAsk> {
        self.lock().iter().map(|(a, _)| a.clone()).collect()
    }

    /// The person's answer. `false` when the request had already ended.
    fn answer(&self, id: &str, allow: bool) -> bool {
        let mut open = self.lock();
        let Some(i) = open.iter().position(|(a, _)| a.id == id) else {
            return false;
        };
        let (_, tx) = open.swap_remove(i);
        tx.send(allow).is_ok()
    }

    /// Shows the request (`changed` tells the window) and waits.
    async fn ask(&self, model: &str, size: u64, changed: impl Fn()) -> Result<(), NotAgreed> {
        let (tx, rx) = oneshot::channel();
        let id = uuid::Uuid::new_v4().to_string();
        {
            let mut open = self.lock();
            if open.iter().any(|(a, _)| a.model == model) {
                return Err(NotAgreed::AlreadyAsked);
            }
            let ask = DeleteAsk {
                id: id.clone(),
                model: model.to_string(),
                size,
            };
            open.push((ask, tx));
        }
        changed();
        let _open = Open {
            asks: self,
            id,
            changed,
        };
        match tokio::time::timeout(ANSWER_TIME, rx).await {
            Ok(Ok(true)) => Ok(()),
            Ok(_) => Err(NotAgreed::Denied),
            Err(_) => Err(NotAgreed::NoAnswer),
        }
    }
}

fn announce(app: &AppHandle) {
    let asks = app.state::<AppState>().api_server.delete_asks.list();
    if let Err(e) = app.emit(DELETE_ASKS_EVENT, asks) {
        tracing::warn!(error = %e, "failed to announce a request to delete a model");
    }
}

fn blocked<T>(_: T) -> BackendError {
    BackendError::Refused("apagar arquivos está bloqueado no BURO".into())
}

/// Asks in the window, then deletes. Only files BURO downloaded.
pub async fn delete(app: &AppHandle, id: &str) -> Result<(), BackendError> {
    let state = app.state::<AppState>();
    let reference = format!("{PREFIX}{id}");
    if state.llamacpp.is_linked(&reference) {
        return Err(BackendError::Refused(format!(
            "os arquivos de {id} são de outro programa e o BURO só os usa; apague pelo programa dono deles"
        )));
    }
    let request = PermissionRequest {
        permission: Permission::FilesystemDelete,
        conversation_id: None,
        target: reference.clone(),
    };
    // Asked even if the engine would allow it: a program is not the person.
    if state
        .permissions
        .lock()
        .map_err(blocked)?
        .evaluate(&request)
        == Decision::Deny
    {
        return Err(blocked(()));
    }
    let size = state
        .installed_models()
        .await
        .into_iter()
        .find(|m| m.model.name == reference)
        .map_or(0, |m| m.model.size);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
    }
    state
        .api_server
        .delete_asks
        .ask(id, size, || announce(app))
        .await
        .map_err(|e| BackendError::Refused(e.to_string()))?;
    {
        let mut permissions = state.permissions.lock().map_err(blocked)?;
        let granted = permissions.grant(&request, GrantScope::Once).is_ok()
            && permissions.evaluate(&request) == Decision::Allow;
        permissions.consume(&request);
        if !granted {
            return Err(blocked(()));
        }
    }
    let done =
        crate::commands::models::remove_model(&state, RuntimeKind::LlamaCpp, &reference).await;
    // The window's list of models is read again.
    announce(app);
    done.map_err(|e| BackendError::Unavailable(format!("{id}: {}", e.message)))
}

/// Chat and embedding models BURO's engine can install, the best variant of
/// each for this computer first.
pub async fn installable(state: &AppState) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for capability in [Capability::Chat, Capability::Embeddings] {
        if let Ok(r) = crate::commands::models::recommendations_for(state, capability).await {
            out.extend(r.top.iter().chain(&r.others).map(|e| {
                format!(
                    "{}/{}",
                    e.recommendation.model_id, e.recommendation.variant_id
                )
            }));
        }
    }
    let Ok(registry) = state.registry.read() else {
        return Vec::new();
    };
    let all: Vec<String> = registry
        .models()
        .iter()
        .filter(|m| m.has(Capability::Chat) || m.has(Capability::Embeddings))
        .flat_map(|m| m.variants.iter().filter_map(|v| v.llamacpp_ref(&m.id)))
        .filter_map(|r| r.strip_prefix(PREFIX).map(str::to_string))
        .collect();
    in_order(out, all)
}

/// `all`, with the ones in `first` before the others.
fn in_order(first: Vec<String>, all: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = first.into_iter().filter(|r| all.contains(r)).collect();
    for r in all {
        if !out.contains(&r) {
            out.push(r);
        }
    }
    out
}

/// Stops the download when the program that asked for it goes away, unless
/// the person had started it in the window.
struct StopWhenAbandoned<'a> {
    downloads: &'a DownloadManager,
    id: String,
    ours: bool,
}

impl Drop for StopWhenAbandoned<'_> {
    fn drop(&mut self) {
        if self.ours {
            let _ = self.downloads.cancel(&self.id);
        }
    }
}

/// What a download says now: a step to tell, or how it ended.
fn step_of(d: &DownloadState) -> Result<Option<PullStep>, Result<(), String>> {
    let bytes = || {
        (d.total_bytes > 0).then_some(PullStep::Downloading {
            total: d.total_bytes,
            completed: d.completed_bytes,
        })
    };
    match d.status {
        DownloadStatus::Queued => Ok(Some(PullStep::Preparing)),
        DownloadStatus::Downloading => Ok(bytes()),
        DownloadStatus::Verifying => Ok(Some(PullStep::Verifying)),
        DownloadStatus::Completed => Err(Ok(())),
        DownloadStatus::Cancelled => Err(Err("o download foi cancelado no BURO".into())),
        DownloadStatus::Failed => Err(Err(d
            .error
            .clone()
            .unwrap_or_else(|| "o download falhou".into()))),
    }
}

fn not_started(e: CommandError) -> BackendError {
    BackendError::Unavailable(if e.code == "insufficient_disk" {
        "não há espaço livre em disco para esse modelo".into()
    } else {
        e.message
    })
}

/// Installs a model of [`installable`], saying how it goes.
pub async fn pull(
    app: &AppHandle,
    id: &str,
    on_step: &(dyn Fn(PullStep) + Send + Sync),
) -> Result<(), BackendError> {
    let state = app.state::<AppState>();
    let reference = format!("{PREFIX}{id}");
    if state.llamacpp.model_installed(&reference) && state.llamacpp.runtime_installed() {
        on_step(PullStep::Preparing);
        return Ok(());
    }
    let internet = state.settings().map(|s| s.internet).unwrap_or_default();
    if internet == InternetAccess::Off {
        return Err(BackendError::Refused(
            "a internet está desligada no BURO; ligue em Configurações → Privacidade → Acesso à \
             internet para baixar modelos pela API"
                .into(),
        ));
    }
    let model_id = id.split('/').next().map(str::to_string);
    let ours = state.downloads.active_for(&reference).is_none();
    let download =
        crate::commands::models::start_download(app, &state, reference.clone(), model_id)
            .await
            .map_err(not_started)?;
    let _stop = StopWhenAbandoned {
        downloads: &state.downloads,
        id: download.id.clone(),
        ours,
    };
    on_step(PullStep::Preparing);
    loop {
        let Some(now) = state.downloads.get(&download.id) else {
            // The person cleared the finished downloads between two looks.
            return if state.llamacpp.model_installed(&reference) {
                Ok(())
            } else {
                Err(BackendError::Unavailable(
                    "o download terminou sem instalar".into(),
                ))
            };
        };
        match step_of(&now) {
            Ok(Some(step)) => on_step(step),
            Ok(None) => {}
            Err(end) => return end.map_err(BackendError::Unavailable),
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Requests open when the window (re)loads.
#[tauri::command]
pub fn list_api_delete_asks(state: State<'_, AppState>) -> Vec<DeleteAsk> {
    state.api_server.delete_asks.list()
}

/// The person's answer on the card. `false`: the request had already ended.
#[tauri::command]
pub fn answer_api_delete(state: State<'_, AppState>, id: String, allow: bool) -> bool {
    state.api_server.delete_asks.answer(&id, allow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// Asks on its own task; counts how often the window was told.
    fn ask(
        asks: &Arc<DeleteAsks>,
        told: &Arc<AtomicUsize>,
    ) -> tokio::task::JoinHandle<Result<(), NotAgreed>> {
        let (asks, told) = (asks.clone(), told.clone());
        tokio::spawn(async move {
            asks.ask("qwen3-8b/q4_k_m", 5, || {
                told.fetch_add(1, Ordering::SeqCst);
            })
            .await
        })
    }

    async fn first(asks: &DeleteAsks) -> DeleteAsk {
        loop {
            if let Some(a) = asks.list().first() {
                return a.clone();
            }
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn only_the_persons_yes_deletes() {
        let (asks, told) = (Arc::<DeleteAsks>::default(), Arc::<AtomicUsize>::default());
        for allow in [true, false] {
            let waiting = ask(&asks, &told);
            let shown = first(&asks).await;
            assert_eq!((shown.model.as_str(), shown.size), ("qwen3-8b/q4_k_m", 5));
            // One card per model, however many times a program insists.
            let again = ask(&asks, &told).await.unwrap();
            assert_eq!(again, Err(NotAgreed::AlreadyAsked));
            assert!(asks.answer(&shown.id, allow));
            assert!(!asks.answer(&shown.id, true), "answered once");
            let expected = if allow {
                Ok(())
            } else {
                Err(NotAgreed::Denied)
            };
            assert_eq!(waiting.await.unwrap(), expected);
            assert!(asks.list().is_empty());
        }
        assert_eq!(told.load(Ordering::SeqCst), 4, "opened and closed, twice");
    }

    #[tokio::test(start_paused = true)]
    async fn silence_is_a_no_after_two_minutes() {
        let (asks, told) = (Arc::<DeleteAsks>::default(), Arc::<AtomicUsize>::default());
        let started = tokio::time::Instant::now();
        let waiting = ask(&asks, &told);
        let shown = first(&asks).await;
        assert_eq!(waiting.await.unwrap(), Err(NotAgreed::NoAnswer));
        assert_eq!(started.elapsed().as_secs(), 120);
        assert!(!asks.answer(&shown.id, true), "too late");
    }

    #[tokio::test]
    async fn a_program_that_leaves_takes_its_card_away() {
        let (asks, told) = (Arc::<DeleteAsks>::default(), Arc::<AtomicUsize>::default());
        let waiting = ask(&asks, &told);
        first(&asks).await;
        waiting.abort();
        let _ = waiting.await;
        assert!(asks.list().is_empty());
        assert_eq!(told.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_best_variant_answers_for_its_family() {
        let list = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let out = in_order(list(&["b/q8", "fora/q4"]), list(&["a/q4", "b/q4", "b/q8"]));
        assert_eq!(out, ["b/q8", "a/q4", "b/q4"]);
    }

    #[test]
    fn a_download_becomes_steps_and_an_end() {
        let now = chrono::Utc::now();
        let mut d = DownloadState {
            id: "1".into(),
            model_ref: "llamacpp:a/q4".into(),
            model_id: None,
            status: DownloadStatus::Queued,
            phase: "queued".into(),
            total_bytes: 100,
            completed_bytes: 40,
            bytes_per_second: 0.0,
            eta_seconds: None,
            attempts: 1,
            error: None,
            started_at: now,
            updated_at: now,
        };
        assert_eq!(step_of(&d), Ok(Some(PullStep::Preparing)));
        d.status = DownloadStatus::Downloading;
        let bytes = PullStep::Downloading {
            total: 100,
            completed: 40,
        };
        assert_eq!(step_of(&d), Ok(Some(bytes)));
        d.status = DownloadStatus::Verifying;
        assert_eq!(step_of(&d), Ok(Some(PullStep::Verifying)));
        d.status = DownloadStatus::Completed;
        assert_eq!(step_of(&d), Err(Ok(())));
        d.status = DownloadStatus::Failed;
        d.error = Some("a conexão caiu".into());
        assert_eq!(step_of(&d), Err(Err("a conexão caiu".into())));
        d.status = DownloadStatus::Cancelled;
        assert!(matches!(step_of(&d), Err(Err(_))));
    }
}
