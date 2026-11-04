//! Model download manager.
//!
//! Owns the queue of model installations: verifies disk space before
//! starting, runs one download at a time, aggregates per-layer progress into
//! a single percentage with speed / ETA, retries transient failures and
//! supports cancellation. Integrity is verified by the runtime (Ollama checks
//! the sha256 of every blob before writing the manifest) and surfaced as the
//! `Verifying` phase.

pub mod http;

use async_trait::async_trait;
use buro_runtime::{PullProgress, RuntimeAdapter, RuntimeError, RuntimeResult};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

const DISK_MARGIN: f64 = 1.05;
const MAX_ATTEMPTS: u32 = 3;
const EMIT_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("not enough disk space: need {required} bytes, {available} available")]
    InsufficientDisk { required: u64, available: u64 },
    #[error("download {0} not found")]
    NotFound(String),
    #[error("runtime cannot download models")]
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadStatus {
    Queued,
    Downloading,
    Verifying,
    Completed,
    Failed,
    Cancelled,
}

impl DownloadStatus {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            DownloadStatus::Completed | DownloadStatus::Failed | DownloadStatus::Cancelled
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadState {
    pub id: String,
    pub model_ref: String,
    pub model_id: Option<String>,
    pub status: DownloadStatus,
    /// Raw runtime phase text, for the details view.
    pub phase: String,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    pub bytes_per_second: f64,
    pub eta_seconds: Option<u64>,
    pub attempts: u32,
    pub error: Option<String>,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl DownloadState {
    pub fn progress(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.completed_bytes as f64 / self.total_bytes as f64).min(1.0)
        }
    }
}

pub type UpdateSink = Arc<dyn Fn(&DownloadState) + Send + Sync>;

/// Anything that can install a model by reference: a runtime's own pull
/// (Ollama) or BURO's file downloader (stable-diffusion.cpp models).
#[async_trait]
pub trait Puller: Send + Sync {
    fn can_pull(&self) -> bool {
        true
    }
    async fn pull(
        &self,
        reference: &str,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<()>;
}

/// Adapts a [`RuntimeAdapter`] to [`Puller`].
pub struct RuntimePuller(pub Arc<dyn RuntimeAdapter>);

#[async_trait]
impl Puller for RuntimePuller {
    fn can_pull(&self) -> bool {
        self.0.capabilities().can_pull
    }
    async fn pull(
        &self,
        reference: &str,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<()> {
        self.0.pull_model(reference, on_progress, cancel).await
    }
}

struct Entry {
    state: DownloadState,
    token: CancellationToken,
}

#[derive(Clone)]
pub struct DownloadManager {
    entries: Arc<Mutex<HashMap<String, Entry>>>,
    queue: Arc<Semaphore>,
}

impl Default for DownloadManager {
    fn default() -> Self {
        Self::new()
    }
}

pub struct DownloadRequest {
    pub model_ref: String,
    pub model_id: Option<String>,
    /// Expected download size, if known.
    pub size_hint: Option<u64>,
    /// Free space on the models volume, if known.
    pub free_disk: Option<u64>,
}

impl DownloadManager {
    pub fn new() -> Self {
        Self {
            entries: Arc::new(Mutex::new(HashMap::new())),
            queue: Arc::new(Semaphore::new(1)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        // A poisoned lock only means a panic happened while holding it; the
        // map itself is still structurally valid.
        self.entries.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn list(&self) -> Vec<DownloadState> {
        let mut v: Vec<_> = self.lock().values().map(|e| e.state.clone()).collect();
        v.sort_by_key(|s| s.started_at);
        v
    }

    pub fn get(&self, id: &str) -> Option<DownloadState> {
        self.lock().get(id).map(|e| e.state.clone())
    }

    pub fn active_for(&self, model_ref: &str) -> Option<DownloadState> {
        self.lock()
            .values()
            .find(|e| e.state.model_ref == model_ref && !e.state.status.is_terminal())
            .map(|e| e.state.clone())
    }

    pub fn cancel(&self, id: &str) -> Result<(), DownloadError> {
        let map = self.lock();
        let e = map
            .get(id)
            .ok_or_else(|| DownloadError::NotFound(id.to_string()))?;
        e.token.cancel();
        Ok(())
    }

    /// Removes finished entries from the list.
    pub fn clear_finished(&self) {
        self.lock().retain(|_, e| !e.state.status.is_terminal());
    }

    pub fn start(
        &self,
        adapter: Arc<dyn Puller>,
        req: DownloadRequest,
        sink: UpdateSink,
    ) -> Result<DownloadState, DownloadError> {
        if !adapter.can_pull() {
            return Err(DownloadError::Unsupported);
        }
        if let Some(existing) = self.active_for(&req.model_ref) {
            return Ok(existing);
        }
        if let (Some(size), Some(free)) = (req.size_hint, req.free_disk) {
            let required = (size as f64 * DISK_MARGIN) as u64;
            if required > free {
                return Err(DownloadError::InsufficientDisk {
                    required,
                    available: free,
                });
            }
        }

        let now = Utc::now();
        let state = DownloadState {
            id: uuid::Uuid::new_v4().to_string(),
            model_ref: req.model_ref.clone(),
            model_id: req.model_id,
            status: DownloadStatus::Queued,
            phase: "queued".into(),
            total_bytes: req.size_hint.unwrap_or(0),
            completed_bytes: 0,
            bytes_per_second: 0.0,
            eta_seconds: None,
            attempts: 0,
            error: None,
            started_at: now,
            updated_at: now,
        };
        let token = CancellationToken::new();
        self.lock().insert(
            state.id.clone(),
            Entry {
                state: state.clone(),
                token: token.clone(),
            },
        );
        sink(&state);

        let mgr = self.clone();
        let id = state.id.clone();
        tokio::spawn(async move {
            mgr.run(adapter, id, req.model_ref, token, sink).await;
        });
        Ok(state)
    }

    fn update(&self, id: &str, sink: &UpdateSink, f: impl FnOnce(&mut DownloadState)) {
        let snapshot = {
            let mut map = self.lock();
            let Some(e) = map.get_mut(id) else { return };
            f(&mut e.state);
            e.state.updated_at = Utc::now();
            e.state.clone()
        };
        sink(&snapshot);
    }

    async fn run(
        &self,
        adapter: Arc<dyn Puller>,
        id: String,
        model_ref: String,
        token: CancellationToken,
        sink: UpdateSink,
    ) {
        let permit = tokio::select! {
            _ = token.cancelled() => None,
            p = self.queue.clone().acquire_owned() => p.ok(),
        };
        if permit.is_none() {
            self.update(&id, &sink, |s| {
                s.status = DownloadStatus::Cancelled;
                s.phase = "cancelled".into();
            });
            return;
        }

        let mut attempt = 0;
        let result = loop {
            attempt += 1;
            self.update(&id, &sink, |s| {
                s.attempts = attempt;
                s.status = DownloadStatus::Downloading;
                s.error = None;
            });
            let tracker = Mutex::new(Tracker::new());
            let on_progress = |p: PullProgress| {
                let mut t = tracker.lock().unwrap_or_else(|e| e.into_inner());
                let changed_phase = t.observe(&p);
                if !changed_phase && t.last_emit.elapsed() < EMIT_INTERVAL {
                    return;
                }
                t.last_emit = Instant::now();
                let (total, done, speed) = (t.total(), t.completed(), t.speed);
                let status = phase_status(&p.status);
                drop(t);
                self.update(&id, &sink, |s| {
                    s.phase = p.status.clone();
                    if total > 0 {
                        s.total_bytes = total;
                        s.completed_bytes = done;
                    }
                    s.bytes_per_second = speed;
                    s.eta_seconds = (speed > 1.0 && total > done)
                        .then(|| ((total - done) as f64 / speed).ceil() as u64);
                    if let Some(st) = status {
                        s.status = st;
                    }
                });
            };
            match adapter.pull(&model_ref, &on_progress, token.clone()).await {
                Ok(()) => break Ok(()),
                Err(RuntimeError::Cancelled) => break Err(RuntimeError::Cancelled),
                Err(e) if e.is_transient() && attempt < MAX_ATTEMPTS => {
                    tracing::warn!(%model_ref, attempt, error = %e, "download interrupted, retrying");
                    // The runtime resumes from already downloaded blobs.
                    tokio::select! {
                        _ = token.cancelled() => break Err(RuntimeError::Cancelled),
                        _ = tokio::time::sleep(backoff(attempt)) => {}
                    }
                }
                Err(e) => break Err(e),
            }
        };
        drop(permit);

        match result {
            Ok(()) => {
                tracing::info!(%model_ref, "model download completed");
                self.update(&id, &sink, |s| {
                    s.status = DownloadStatus::Completed;
                    s.phase = "success".into();
                    s.completed_bytes = s.total_bytes;
                    s.eta_seconds = None;
                    s.bytes_per_second = 0.0;
                });
            }
            Err(RuntimeError::Cancelled) => {
                tracing::info!(%model_ref, "model download cancelled");
                self.update(&id, &sink, |s| {
                    s.status = DownloadStatus::Cancelled;
                    s.phase = "cancelled".into();
                    s.bytes_per_second = 0.0;
                    s.eta_seconds = None;
                });
            }
            Err(e) => {
                tracing::error!(%model_ref, error = %e, "model download failed");
                self.update(&id, &sink, |s| {
                    s.status = DownloadStatus::Failed;
                    s.error = Some(e.to_string());
                    s.bytes_per_second = 0.0;
                    s.eta_seconds = None;
                });
            }
        }
    }
}

fn backoff(attempt: u32) -> Duration {
    if cfg!(test) {
        Duration::from_millis(10)
    } else {
        Duration::from_secs(2u64.pow(attempt.min(4)))
    }
}

fn phase_status(phase: &str) -> Option<DownloadStatus> {
    if phase.starts_with("verifying") {
        Some(DownloadStatus::Verifying)
    } else if phase.starts_with("pulling") || phase.starts_with("downloading") {
        Some(DownloadStatus::Downloading)
    } else {
        None
    }
}

/// Aggregates per-layer progress and computes a smoothed transfer rate.
struct Tracker {
    layers: HashMap<String, (u64, u64)>,
    phase: String,
    last_sample: Option<(Instant, u64)>,
    speed: f64,
    last_emit: Instant,
}

impl Tracker {
    fn new() -> Self {
        Self {
            layers: HashMap::new(),
            phase: String::new(),
            last_sample: None,
            speed: 0.0,
            last_emit: Instant::now() - EMIT_INTERVAL,
        }
    }

    fn total(&self) -> u64 {
        self.layers.values().map(|(t, _)| *t).sum()
    }

    fn completed(&self) -> u64 {
        self.layers.values().map(|(_, c)| *c).sum()
    }

    /// Returns true when the phase changed.
    fn observe(&mut self, p: &PullProgress) -> bool {
        if let (Some(d), Some(t)) = (&p.digest, p.total) {
            let entry = self.layers.entry(d.clone()).or_insert((t, 0));
            entry.0 = t;
            if let Some(c) = p.completed {
                entry.1 = c.min(t);
            }
        }
        let done = self.completed();
        let now = Instant::now();
        match self.last_sample {
            Some((at, prev)) => {
                let dt = now.duration_since(at).as_secs_f64();
                if dt >= 0.25 {
                    let inst = done.saturating_sub(prev) as f64 / dt;
                    self.speed = if self.speed == 0.0 {
                        inst
                    } else {
                        0.7 * self.speed + 0.3 * inst
                    };
                    self.last_sample = Some((now, done));
                }
            }
            None => self.last_sample = Some((now, done)),
        }
        let phase_key = phase_status(&p.status)
            .map(|s| format!("{s:?}"))
            .unwrap_or_else(|| p.status.clone());
        let changed = phase_key != self.phase;
        self.phase = phase_key;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use buro_core::RuntimeKind;
    use buro_runtime::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct FakeRuntime {
        fail_first: u32,
        calls: AtomicU32,
        hang: bool,
        hard_error: bool,
    }

    impl FakeRuntime {
        fn ok() -> Self {
            Self {
                fail_first: 0,
                calls: AtomicU32::new(0),
                hang: false,
                hard_error: false,
            }
        }
    }

    #[async_trait]
    impl RuntimeAdapter for FakeRuntime {
        fn kind(&self) -> RuntimeKind {
            RuntimeKind::Ollama
        }
        fn capabilities(&self) -> RuntimeCapabilities {
            RuntimeCapabilities {
                can_pull: true,
                can_delete: true,
                can_stream_chat: true,
                can_report_memory: false,
                can_unload: false,
                can_embed: false,
            }
        }
        async fn detect(&self) -> RuntimeStatus {
            unimplemented!()
        }
        fn install_url(&self) -> &'static str {
            ""
        }
        async fn start(&self) -> RuntimeResult<()> {
            Ok(())
        }
        async fn stop(&self) -> RuntimeResult<()> {
            Ok(())
        }
        async fn health_check(&self) -> bool {
            true
        }
        async fn list_models(&self) -> RuntimeResult<Vec<InstalledModel>> {
            Ok(vec![])
        }
        async fn loaded_models(&self) -> RuntimeResult<Vec<LoadedModel>> {
            Ok(vec![])
        }
        async fn pull_model(
            &self,
            _model: &str,
            on_progress: &(dyn Fn(PullProgress) + Send + Sync),
            cancel: CancellationToken,
        ) -> RuntimeResult<()> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            if self.hard_error {
                return Err(RuntimeError::ModelNotFound("x".into()));
            }
            let pp = |status: &str, completed: Option<u64>| PullProgress {
                status: status.into(),
                digest: completed.map(|_| "sha256:a".into()),
                total: completed.map(|_| 1000),
                completed,
            };
            on_progress(pp("pulling manifest", None));
            on_progress(pp("pulling a", Some(400)));
            if n < self.fail_first {
                return Err(RuntimeError::Interrupted("reset".into()));
            }
            if self.hang {
                cancel.cancelled().await;
                return Err(RuntimeError::Cancelled);
            }
            on_progress(pp("pulling a", Some(1000)));
            on_progress(pp("verifying sha256 digest", None));
            on_progress(pp("success", None));
            Ok(())
        }
        async fn delete_model(&self, _m: &str) -> RuntimeResult<()> {
            Ok(())
        }
        async fn load_model(&self, _m: &str) -> RuntimeResult<()> {
            Ok(())
        }
        async fn unload_model(&self, _m: &str) -> RuntimeResult<()> {
            Ok(())
        }
        async fn chat_stream(
            &self,
            _r: ChatRequest,
            _d: &(dyn for<'a> Fn(&'a str) + Send + Sync),
            _c: CancellationToken,
        ) -> RuntimeResult<ChatOutcome> {
            unimplemented!()
        }
    }

    fn puller(rt: Arc<FakeRuntime>) -> Arc<dyn Puller> {
        Arc::new(RuntimePuller(rt))
    }

    fn req(model: &str) -> DownloadRequest {
        DownloadRequest {
            model_ref: model.into(),
            model_id: None,
            size_hint: Some(1000),
            free_disk: Some(10_000),
        }
    }

    async fn wait_terminal(m: &DownloadManager, id: &str) -> DownloadState {
        for _ in 0..200 {
            if let Some(s) = m.get(id) {
                if s.status.is_terminal() {
                    return s;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("download did not finish");
    }

    fn sink() -> (UpdateSink, Arc<Mutex<Vec<DownloadState>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        (
            Arc::new(move |s: &DownloadState| s2.lock().unwrap().push(s.clone())),
            seen,
        )
    }

    #[tokio::test]
    async fn completes_and_reports_progress() {
        let m = DownloadManager::new();
        let (sink, seen) = sink();
        let st = m
            .start(puller(Arc::new(FakeRuntime::ok())), req("a:1b"), sink)
            .unwrap();
        let done = wait_terminal(&m, &st.id).await;
        assert_eq!(done.status, DownloadStatus::Completed);
        assert_eq!(done.completed_bytes, 1000);
        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|s| s.status == DownloadStatus::Verifying));
        assert_eq!(seen.first().unwrap().status, DownloadStatus::Queued);
    }

    #[tokio::test]
    async fn rejects_when_disk_insufficient() {
        let m = DownloadManager::new();
        let (sink, _) = sink();
        let err = m
            .start(
                puller(Arc::new(FakeRuntime::ok())),
                DownloadRequest {
                    model_ref: "big:30b".into(),
                    model_id: None,
                    size_hint: Some(30_000),
                    free_disk: Some(10_000),
                },
                sink,
            )
            .unwrap_err();
        assert!(matches!(err, DownloadError::InsufficientDisk { .. }));
        assert!(m.list().is_empty());
    }

    #[tokio::test]
    async fn retries_transient_failures() {
        let m = DownloadManager::new();
        let (sink, _) = sink();
        let rt = Arc::new(FakeRuntime {
            fail_first: 2,
            ..FakeRuntime::ok()
        });
        let st = m.start(puller(rt.clone()), req("a:1b"), sink).unwrap();
        let done = wait_terminal(&m, &st.id).await;
        assert_eq!(done.status, DownloadStatus::Completed);
        assert_eq!(done.attempts, 3);
        assert_eq!(rt.calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn gives_up_after_max_attempts() {
        let m = DownloadManager::new();
        let (sink, _) = sink();
        let rt = Arc::new(FakeRuntime {
            fail_first: 10,
            ..FakeRuntime::ok()
        });
        let st = m.start(puller(rt), req("a:1b"), sink).unwrap();
        let done = wait_terminal(&m, &st.id).await;
        assert_eq!(done.status, DownloadStatus::Failed);
        assert!(done.error.is_some());
    }

    #[tokio::test]
    async fn hard_errors_are_not_retried() {
        let m = DownloadManager::new();
        let (sink, _) = sink();
        let rt = Arc::new(FakeRuntime {
            hard_error: true,
            ..FakeRuntime::ok()
        });
        let st = m.start(puller(rt.clone()), req("a:1b"), sink).unwrap();
        assert_eq!(
            wait_terminal(&m, &st.id).await.status,
            DownloadStatus::Failed
        );
        assert_eq!(rt.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cancel_stops_download() {
        let m = DownloadManager::new();
        let (sink, _) = sink();
        let rt = Arc::new(FakeRuntime {
            hang: true,
            ..FakeRuntime::ok()
        });
        let st = m.start(puller(rt), req("a:1b"), sink).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        m.cancel(&st.id).unwrap();
        assert_eq!(
            wait_terminal(&m, &st.id).await.status,
            DownloadStatus::Cancelled
        );
    }

    #[tokio::test]
    async fn duplicate_start_returns_active() {
        let m = DownloadManager::new();
        let (sink, _) = sink();
        let rt = Arc::new(FakeRuntime {
            hang: true,
            ..FakeRuntime::ok()
        });
        let a = m
            .start(puller(rt.clone()), req("a:1b"), sink.clone())
            .unwrap();
        let b = m.start(puller(rt), req("a:1b"), sink).unwrap();
        assert_eq!(a.id, b.id);
        m.cancel(&a.id).unwrap();
    }

    #[tokio::test]
    async fn queue_runs_one_at_a_time() {
        let m = DownloadManager::new();
        let (sink, _) = sink();
        let hang = Arc::new(FakeRuntime {
            hang: true,
            ..FakeRuntime::ok()
        });
        let first = m.start(puller(hang), req("a:1b"), sink.clone()).unwrap();
        let second = m
            .start(puller(Arc::new(FakeRuntime::ok())), req("b:1b"), sink)
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(m.get(&second.id).unwrap().status, DownloadStatus::Queued);
        m.cancel(&first.id).unwrap();
        assert_eq!(
            wait_terminal(&m, &second.id).await.status,
            DownloadStatus::Completed
        );
    }
}
