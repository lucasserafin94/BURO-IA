//! What one answer knows about the files it touches: which version of each
//! file the model has seen, the text already taken from documents, and, for
//! files outside a project, a copy of each one before its first change.

use crate::documents::DocumentText;
use crate::project::Checkpoint;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// A file's content, for telling whether it changed.
pub fn fingerprint(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Limits of the copies kept of files outside a project.
#[derive(Debug, Clone, Copy)]
pub struct HistoryLimits {
    /// Larger files are changed without a copy (and the answer says so).
    pub file_bytes: u64,
    /// Most bytes of all answers; the oldest ones leave first.
    pub total_bytes: u64,
    /// Older copies are removed.
    pub age: Duration,
}

pub const HISTORY_LIMITS: HistoryLimits = HistoryLimits {
    file_bytes: 50 * 1024 * 1024,
    total_bytes: 1024 * 1024 * 1024,
    age: Duration::from_secs(30 * 24 * 60 * 60),
};

/// The copies of one answer, in `<root>/<conversation>/<message>`.
pub struct FileHistory {
    root: PathBuf,
    checkpoint: Checkpoint,
    limits: HistoryLimits,
    /// Files changed without a copy: a later, smaller version of them is
    /// not "how it was before the answer".
    skipped: Mutex<HashSet<PathBuf>>,
}

/// Held while a copy is made or old ones are removed, so an answer in one
/// conversation never removes a copy another is still making.
static CHANGING: Mutex<()> = Mutex::new(());

impl FileHistory {
    /// Removes the copies past the age limit, for when no answer does it.
    pub fn remove_expired(root: &Path) {
        let _changing = CHANGING.lock();
        let limits = HistoryLimits {
            total_bytes: u64::MAX,
            ..HISTORY_LIMITS
        };
        make_room(root, Path::new(""), limits, SystemTime::now());
    }

    pub fn new(root: PathBuf, conversation_id: &str, message_id: &str) -> Self {
        let dir = root.join(conversation_id).join(message_id);
        Self {
            root,
            checkpoint: Checkpoint::new(dir),
            limits: HISTORY_LIMITS,
            skipped: Mutex::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_limits(mut self, limits: HistoryLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Keeps `path` as it is now. `Some(why)`: it was not kept, and
    /// "Desfazer" will not bring it back.
    fn save_before(&self, path: &Path) -> Option<String> {
        let Ok(mut skipped) = self.skipped.lock() else {
            return Some("o histórico está indisponível".into());
        };
        let why = if skipped.contains(path) {
            Some("ele já tinha sido alterado sem cópia nesta resposta".to_string())
        } else if self.checkpoint.has(path) {
            None
        } else {
            self.keep(path)
        };
        if why.is_some() {
            skipped.insert(path.to_path_buf());
        }
        why
    }

    /// Whether `path` was already changed in this answer.
    fn knows(&self, path: &Path) -> bool {
        self.checkpoint.has(path) || self.skipped.lock().is_ok_and(|s| s.contains(path))
    }

    /// Takes back [`Self::save_before`]: the change was not made.
    fn forget(&self, path: &Path) {
        if let Ok(mut s) = self.skipped.lock() {
            s.remove(path);
        }
        self.checkpoint.forget(path);
    }

    fn keep(&self, path: &Path) -> Option<String> {
        let _changing = CHANGING.lock();
        let size = match std::fs::metadata(path) {
            Ok(m) if crate::paths::is_cloud_only(&m) => {
                return Some("o arquivo está só na nuvem".into())
            }
            Ok(m) => m.len(),
            // Not there yet: "Desfazer" removes it.
            Err(_) => 0,
        };
        if size > self.limits.file_bytes {
            return Some(format!(
                "o arquivo passa de {} MB",
                self.limits.file_bytes / (1024 * 1024)
            ));
        }
        let kept = make_room(
            &self.root,
            self.checkpoint.dir(),
            self.limits,
            SystemTime::now(),
        );
        if kept.saturating_add(size) > self.limits.total_bytes {
            return Some("o espaço das cópias acabou".into());
        }
        self.checkpoint
            .save_before(path)
            .err()
            .map(|e| format!("a cópia falhou: {e}"))
    }
}

/// Removes the copies past the age limit, then the oldest answers until the
/// rest takes at most half of what may be used (so it does not run again on
/// the next file). `current`, the answer being written, always stays.
/// Returns the bytes still used.
fn make_room(root: &Path, current: &Path, limits: HistoryLimits, now: SystemTime) -> u64 {
    let folders = |p: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(p)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| e.path())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut answers: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for dir in folders(root).iter().flat_map(|c| folders(c)) {
        let mut newest = SystemTime::UNIX_EPOCH;
        let mut bytes = 0u64;
        for m in std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.metadata().ok())
        {
            bytes = bytes.saturating_add(m.len());
            newest = newest.max(m.modified().unwrap_or(SystemTime::UNIX_EPOCH));
        }
        answers.push((newest, bytes, dir));
    }
    answers.sort();
    let mut used: u64 = answers.iter().map(|a| a.1).sum();
    let full = used.saturating_add(limits.file_bytes) > limits.total_bytes;
    for (when, bytes, dir) in answers {
        let old = now.duration_since(when).is_ok_and(|age| age > limits.age);
        if dir == current || !(old || (full && used > limits.total_bytes / 2)) {
            continue;
        }
        if std::fs::remove_dir_all(&dir).is_ok() {
            used = used.saturating_sub(bytes);
            // Only goes when it was the conversation's last answer.
            if let Some(conversation) = dir.parent() {
                let _ = std::fs::remove_dir(conversation);
            }
        }
    }
    used
}

/// Documents whose text is kept for the next page.
const DOCUMENTS_KEPT: usize = 3;

type DocumentKey = (PathBuf, u64, Option<SystemTime>);

/// The files of the answer being written. One per turn.
#[derive(Default)]
pub struct TurnFiles {
    /// Content of each file when the model last read or wrote it.
    seen: Mutex<HashMap<PathBuf, String>>,
    documents: Mutex<Vec<(DocumentKey, Arc<DocumentText>)>>,
    history: Option<FileHistory>,
    /// Most characters of one page of a file (0: the reader's own limit).
    page_chars: AtomicUsize,
}

impl TurnFiles {
    pub fn new(history: Option<FileHistory>) -> Self {
        Self {
            history,
            ..Self::default()
        }
    }

    /// Pages of files stay within `chars` from now on, so one fits whole in
    /// the model's window.
    pub(crate) fn limit_pages(&self, chars: Option<usize>) {
        self.page_chars.store(chars.unwrap_or(0), Ordering::Relaxed);
    }

    pub(crate) fn page_limit(&self) -> Option<usize> {
        Some(self.page_chars.load(Ordering::Relaxed)).filter(|n| *n > 0)
    }

    /// The model now knows `path` as `bytes`.
    pub(crate) fn saw(&self, path: &Path, bytes: &[u8]) {
        if let Ok(mut s) = self.seen.lock() {
            s.insert(crate::paths::real_path(path), fingerprint(bytes));
        }
    }

    /// Whether `path` was read or written in this turn and `bytes`, what it
    /// has now, is something else.
    pub(crate) fn changed_since_seen(&self, path: &Path, bytes: &[u8]) -> bool {
        self.seen.lock().is_ok_and(|s| {
            s.get(&crate::paths::real_path(path))
                .is_some_and(|f| *f != fingerprint(bytes))
        })
    }

    /// Keeps a file outside a project before its first change. `Some(why)`:
    /// it was not kept.
    pub(crate) fn save_before(&self, path: &Path) -> Option<String> {
        self.history.as_ref()?.save_before(path)
    }

    pub(crate) fn knows(&self, path: &Path) -> bool {
        self.history.as_ref().is_some_and(|h| h.knows(path))
    }

    /// Takes back [`Self::save_before`]: the change was not made.
    pub(crate) fn forget(&self, path: &Path) {
        if let Some(h) = &self.history {
            h.forget(path);
        }
    }

    /// Records what the answer left in a file outside a project.
    pub(crate) fn wrote(&self, path: &Path, bytes: &[u8]) {
        self.saw(path, bytes);
        if let Some(h) = &self.history {
            h.checkpoint.record_change(path, Some(fingerprint(bytes)));
        }
    }

    fn document_key(path: &Path, meta: &std::fs::Metadata) -> DocumentKey {
        (path.to_path_buf(), meta.len(), meta.modified().ok())
    }

    pub(crate) fn document(
        &self,
        path: &Path,
        meta: &std::fs::Metadata,
    ) -> Option<Arc<DocumentText>> {
        let key = Self::document_key(path, meta);
        let docs = self.documents.lock().ok()?;
        docs.iter().find(|(k, _)| *k == key).map(|(_, d)| d.clone())
    }

    pub(crate) fn keep_document(
        &self,
        path: &Path,
        meta: &std::fs::Metadata,
        text: Arc<DocumentText>,
    ) {
        if let Ok(mut docs) = self.documents.lock() {
            if docs.len() >= DOCUMENTS_KEPT {
                docs.remove(0);
            }
            docs.push((Self::document_key(path, meta), text));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn limits(file_bytes: u64, total_bytes: u64) -> HistoryLimits {
        HistoryLimits {
            file_bytes,
            total_bytes,
            age: 30 * DAY,
        }
    }

    /// An answer's folder with `bytes` in it, last changed `age` ago.
    fn answer(root: &Path, conversation: &str, message: &str, bytes: usize, age: Duration) {
        let dir = root.join(conversation).join(message);
        std::fs::create_dir_all(&dir).unwrap();
        let f = std::fs::File::create(dir.join("0.bak")).unwrap();
        std::io::Write::write_all(&mut &f, &vec![b'x'; bytes]).unwrap();
        f.set_modified(SystemTime::now() - age).unwrap();
    }

    #[test]
    fn old_copies_leave_and_the_oldest_leave_first_when_full() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        answer(root, "c1", "velha", 10, 31 * DAY);
        answer(root, "c2", "m1", 100, 3 * DAY);
        answer(root, "c2", "m2", 100, 2 * DAY);
        answer(root, "c2", "m3", 100, DAY);
        let now = SystemTime::now();
        let current = root.join("c2").join("m1");
        // With room, only the expired one leaves (and its empty folder).
        let used = make_room(root, &current, limits(10, 1_000), now);
        assert_eq!(used, 300);
        assert!(!root.join("c1").exists());
        // At the start of the app: by age alone.
        answer(root, "c3", "velha", 10, 31 * DAY);
        FileHistory::remove_expired(root);
        assert!(!root.join("c3").exists() && root.join("c2").join("m3").exists());
        // Full: from the oldest, never the answer being written.
        let used = make_room(root, &current, limits(50, 320), now);
        assert_eq!(used, 100);
        assert!(current.exists());
        assert!(!root.join("c2").join("m2").exists());
        assert!(!root.join("c2").join("m3").exists());
    }

    #[test]
    fn a_file_over_the_limit_is_reported_and_stays_uncopied() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("grande.txt");
        std::fs::write(&p, "x".repeat(2 * 1024 * 1024)).unwrap();
        let h = FileHistory::new(dir.path().join("h"), "c", "m")
            .with_limits(limits(1024 * 1024, 10 * 1024 * 1024));
        assert!(h.save_before(&p).unwrap().contains("1 MB"));
        // Smaller now, but this is no longer the version before the answer.
        std::fs::write(&p, "x").unwrap();
        assert!(h.save_before(&p).is_some());
        assert!(h.checkpoint.files().is_empty());
    }
}
