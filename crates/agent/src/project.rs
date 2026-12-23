//! Code projects: a conversation tied to a folder. Inside it the agent
//! reads, edits and creates files with paths relative to the folder, and
//! every file it changes is saved first in a checkpoint, so "Desfazer"
//! puts the folder back as it was before that answer.

use crate::check::CheckRun;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// The folder a conversation works in, and the checkpoint of the answer
/// being written.
pub struct Project {
    pub root: PathBuf,
    pub checkpoint: Checkpoint,
    /// What the last `project_check` ran, until its step is recorded.
    checks: Mutex<Vec<CheckRun>>,
}

impl Project {
    pub fn new(root: PathBuf, checkpoint_dir: PathBuf) -> Self {
        Self {
            root,
            checkpoint: Checkpoint::new(checkpoint_dir),
            checks: Mutex::default(),
        }
    }

    pub(crate) fn set_checks(&self, runs: Vec<CheckRun>) {
        if let Ok(mut c) = self.checks.lock() {
            *c = runs;
        }
    }

    pub(crate) fn take_checks(&self) -> Vec<CheckRun> {
        self.checks
            .lock()
            .map(|mut c| std::mem::take(&mut *c))
            .unwrap_or_default()
    }

    /// `input` inside the project: relative paths start at the folder; an
    /// absolute path counts only when it is inside it. `None` outside (or
    /// climbing out with `..`).
    pub fn resolve(&self, input: &str) -> Option<PathBuf> {
        let input = input.trim();
        if input.is_empty() || input.contains('\0') || input.starts_with('~') {
            return None;
        }
        let raw = Path::new(input);
        let joined = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            self.root.join(raw)
        };
        let mut out = PathBuf::new();
        for c in joined.components() {
            match c {
                Component::ParentDir => {
                    if !out.pop() {
                        return None;
                    }
                }
                Component::CurDir => {}
                other => out.push(other.as_os_str()),
            }
        }
        let root = normalized(&self.root);
        (lower(&out) == lower(&root) || lower(&out).starts_with(&format!("{}/", lower(&root))))
            .then_some(out)
    }

    /// `path` as shown to the model and the person: relative to the folder.
    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| path.display().to_string())
    }
}

fn normalized(p: &Path) -> PathBuf {
    p.components().collect()
}

fn lower(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/');
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_string()
    }
}

/// The same text for every way of writing the path of one file.
pub fn file_key(path: &Path) -> String {
    lower(&normalized(path))
}

/// Nanoseconds since 1970; 0 when it is not known.
fn nanos(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_nanos()).ok())
        .unwrap_or(0)
}

/// One file the answer changed: where its old version is kept, or that it
/// did not exist before.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    pub path: PathBuf,
    /// File in the checkpoint folder with the version before the answer.
    /// `None`: the answer created the file.
    pub backup: Option<PathBuf>,
    /// Fingerprint of what the answer left in a file outside a project, so
    /// "Desfazer" never takes away what the person wrote there later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// When the old version was kept, and when the answer last changed the
    /// file (nanoseconds since 1970). Two conversations can work in the same
    /// folder at the same time: what one changed after this answer kept its
    /// copy is not in that copy.
    #[serde(default)]
    pub kept_at: u64,
    #[serde(default)]
    pub changed_at: u64,
}

const MANIFEST: &str = "checkpoint.json";

/// The files one answer changed, saved before their first change.
pub struct Checkpoint {
    dir: PathBuf,
    saved: Mutex<Vec<SavedFile>>,
}

impl Checkpoint {
    /// Goes on from what `dir` already keeps, when the same answer runs
    /// tools again.
    pub fn new(dir: PathBuf) -> Self {
        let saved = saved_files(&dir).unwrap_or_default();
        Self {
            dir,
            saved: Mutex::new(saved),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Keeps `path` as it is now, once per answer, before the agent changes
    /// it (a file that does not exist yet is remembered as new).
    pub fn save_before(&self, path: &Path) -> std::io::Result<()> {
        let mut saved = self
            .saved
            .lock()
            .map_err(|_| std::io::Error::other("checkpoint lock"))?;
        if saved.iter().any(|s| s.path == path) {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        // Before the copy: what someone writes during it counts as later.
        let now = nanos(SystemTime::now());
        let backup = if path.is_file() {
            let b = self.dir.join(format!("{}.bak", saved.len()));
            std::fs::copy(path, &b)?;
            Some(b)
        } else {
            None
        };
        saved.push(SavedFile {
            path: path.to_path_buf(),
            backup,
            after: None,
            kept_at: now,
            changed_at: now,
        });
        self.write_manifest(&saved)
    }

    fn write_manifest(&self, saved: &[SavedFile]) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(saved).map_err(std::io::Error::other)?;
        crate::atomic::replace(&self.dir.join(MANIFEST), &json)?;
        Ok(())
    }

    pub(crate) fn has(&self, path: &Path) -> bool {
        self.saved
            .lock()
            .is_ok_and(|s| s.iter().any(|s| s.path == path))
    }

    /// Takes back [`Self::save_before`]: the change was not made.
    pub(crate) fn forget(&self, path: &Path) {
        let Ok(mut saved) = self.saved.lock() else {
            return;
        };
        // Only the last one, so the names of the copies stay in order.
        let Some(s) = saved.pop_if(|s| s.path == path) else {
            return;
        };
        if let Some(b) = &s.backup {
            let _ = std::fs::remove_file(b);
        }
        if saved.is_empty() {
            let _ = std::fs::remove_file(self.dir.join(MANIFEST));
            // Only goes when nothing else is in it.
            let _ = std::fs::remove_dir(&self.dir);
        } else if let Err(e) = self.write_manifest(&saved) {
            tracing::warn!(error = %e, "checkpoint not updated");
        }
    }

    /// Records that the answer has just changed `path`, saved before, and
    /// what it left there (only for a file outside a project).
    pub(crate) fn record_change(&self, path: &Path, after: Option<String>) {
        let Ok(mut saved) = self.saved.lock() else {
            return;
        };
        let Some(s) = saved.iter_mut().find(|s| s.path == path) else {
            return;
        };
        if after.is_some() {
            s.after = after;
        }
        s.changed_at = nanos(SystemTime::now());
        if let Err(e) = self.write_manifest(&saved) {
            tracing::warn!(error = %e, "file history not updated");
        }
    }

    /// Files changed so far in this answer.
    pub fn files(&self) -> Vec<SavedFile> {
        self.saved.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

/// The files kept in a checkpoint folder.
pub fn saved_files(checkpoint_dir: &Path) -> std::io::Result<Vec<SavedFile>> {
    let manifest = checkpoint_dir.join(MANIFEST);
    let mut saved: Vec<SavedFile> =
        serde_json::from_slice(&std::fs::read(&manifest)?).map_err(std::io::Error::other)?;
    // Kept by a version without the times: the manifest's own is the closest.
    if saved.iter().any(|s| s.kept_at == 0) {
        let when = std::fs::metadata(&manifest)
            .and_then(|m| m.modified())
            .map_or(0, nanos);
        for s in saved.iter_mut().filter(|s| s.kept_at == 0) {
            s.kept_at = when;
            s.changed_at = when;
        }
    }
    Ok(saved)
}

/// What [`restore`] did.
#[derive(Debug, Default)]
pub struct Restored {
    pub files: Vec<PathBuf>,
    /// Changed after the answer by someone else (files outside a project), or
    /// by an answer of another conversation: left as they are.
    pub changed_later: Vec<PathBuf>,
}

/// Puts back every file an answer changed (newest change first): old
/// versions are copied back and files it created are removed. A file that
/// cannot be put back does not stop the others; the error names it, and
/// running it again is safe.
pub fn restore(checkpoint_dir: &Path) -> std::io::Result<Restored> {
    restore_except(checkpoint_dir, &|_| false)
}

/// Like [`restore`], leaving alone the files `taken` names: another
/// conversation changed them later, and its work would be lost.
pub fn restore_except(
    checkpoint_dir: &Path,
    taken: &dyn Fn(&SavedFile) -> bool,
) -> std::io::Result<Restored> {
    let saved = saved_files(checkpoint_dir)?;
    let mut out = Restored::default();
    let mut failed = Vec::new();
    for s in saved.iter().rev() {
        if taken(s) || someone_else_changed(s) {
            out.changed_later.push(s.path.clone());
            continue;
        }
        match put_back(s) {
            Ok(()) => out.files.push(s.path.clone()),
            Err(e) => failed.push(format!("{}: {e}", s.path.display())),
        }
    }
    if failed.is_empty() {
        Ok(out)
    } else {
        Err(std::io::Error::other(failed.join("; ")))
    }
}

fn put_back(s: &SavedFile) -> std::io::Result<()> {
    match &s.backup {
        Some(b) if same_content(&s.path, b) => {}
        Some(b) => {
            if let Some(parent) = s.path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            crate::atomic::replace_from(&s.path, b)?;
        }
        None if s.path.is_file() => std::fs::remove_file(&s.path)?,
        None => {}
    }
    Ok(())
}

/// Whether two files have the same bytes, read only when they may.
fn same_content(a: &Path, b: &Path) -> bool {
    let len = |p: &Path| std::fs::metadata(p).ok().map(|m| m.len());
    len(a).is_some()
        && len(a) == len(b)
        && matches!((std::fs::read(a), std::fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

/// Whether a file with a recorded result is no longer that result, nor
/// already the version before the answer (a first try that stopped midway).
fn someone_else_changed(s: &SavedFile) -> bool {
    let Some(after) = &s.after else {
        return false;
    };
    let Ok(now) = std::fs::read(&s.path) else {
        // Removed or moved away since: the old version can come back.
        return false;
    };
    let before = s.backup.as_ref().and_then(|b| std::fs::read(b).ok());
    crate::history::fingerprint(&now) != *after && before.as_ref() != Some(&now)
}

/// Longest a diff looks for the shortest set of changes; after it, a
/// coarser one is given.
pub(crate) const DIFF_TIME: std::time::Duration = std::time::Duration::from_secs(2);

/// Line-by-line changes between two versions of a file, as a unified diff
/// (`--- a` / `+++ b`, three lines of context). Empty when equal.
pub fn unified_diff(name: &str, before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }
    similar::TextDiff::configure()
        .timeout(DIFF_TIME)
        .diff_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{name}"), &format!("b/{name}"))
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let p = Project::new(dir.path().to_path_buf(), dir.path().join("cp"));
        assert_eq!(
            p.resolve("src/main.rs").unwrap(),
            dir.path().join("src").join("main.rs")
        );
        assert_eq!(p.resolve("./a/../b.txt").unwrap(), dir.path().join("b.txt"));
        assert!(p.resolve("../fora.txt").is_none());
        assert!(p.resolve("~/x").is_none());
        let outside = std::env::temp_dir().join("outro-lugar.txt");
        assert!(p.resolve(&outside.display().to_string()).is_none());
        assert_eq!(p.relative(&dir.path().join("src").join("a.rs")), "src/a.rs");
    }

    #[test]
    fn undo_puts_back_changed_files_and_removes_new_ones() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("a.txt");
        std::fs::write(&old, "antes").unwrap();
        let cp = Checkpoint::new(dir.path().join("cp"));
        cp.save_before(&old).unwrap();
        std::fs::write(&old, "depois").unwrap();
        // Saved only once per answer: the second change keeps the first copy.
        cp.save_before(&old).unwrap();
        std::fs::write(&old, "depois 2").unwrap();
        let new = dir.path().join("novo").join("b.txt");
        cp.save_before(&new).unwrap();
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, "criado").unwrap();
        assert_eq!(cp.files().len(), 2);

        let restored = restore(&dir.path().join("cp")).unwrap();
        assert_eq!(restored.files.len(), 2);
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "antes");
        assert!(!new.exists());
    }

    #[test]
    fn undo_goes_on_past_a_file_it_cannot_put_back() {
        let dir = tempfile::tempdir().unwrap();
        let cp = Checkpoint::new(dir.path().join("cp"));
        let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        for f in [&a, &b] {
            std::fs::write(f, "antes").unwrap();
            cp.save_before(f).unwrap();
            std::fs::write(f, "depois").unwrap();
        }
        // The newest one is put back first: its copy is gone.
        std::fs::remove_file(dir.path().join("cp").join("1.bak")).unwrap();
        let e = restore(&dir.path().join("cp")).unwrap_err().to_string();
        assert!(e.contains("b.txt") && !e.contains("a.txt"), "{e}");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "antes");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "depois", "untouched");
    }

    /// The time of the last change tells whether another conversation wrote
    /// after this one kept its copy, however the two took turns.
    #[test]
    fn a_checkpoint_says_when_a_file_was_kept_and_last_changed() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        std::fs::write(&p, "um").unwrap();
        let (a, b) = (dir.path().join("cp-a"), dir.path().join("cp-b"));
        let (first, second) = (Checkpoint::new(a.clone()), Checkpoint::new(b.clone()));
        first.save_before(&p).unwrap();
        second.save_before(&p).unwrap();
        let of = |dir: &Path| saved_files(dir).unwrap().remove(0);
        assert!(of(&a).changed_at < of(&b).kept_at);
        // The first one goes on working in the file.
        first.record_change(&p, None);
        assert!(of(&a).changed_at > of(&b).kept_at);
        assert!(of(&a).kept_at < of(&b).kept_at && of(&a).after.is_none());

        // An answer of an earlier version of the app has no times in it.
        let old = serde_json::json!([{ "path": p, "backup": null }]);
        std::fs::write(a.join(MANIFEST), old.to_string()).unwrap();
        assert!(of(&a).kept_at > 0 && of(&a).changed_at > 0);
        // Undone, except for what the caller says is taken.
        let r = restore_except(&a, &|s| s.path == p).unwrap();
        assert!(r.files.is_empty() && r.changed_later == [p.clone()]);
        assert!(p.exists());
    }

    #[test]
    fn diff_shows_changed_lines() {
        let d = unified_diff("a.rs", "um\ndois\ntrês\n", "um\nDOIS\ntrês\n");
        assert!(d.contains("--- a/a.rs") && d.contains("+++ b/a.rs"));
        assert!(d.contains("-dois") && d.contains("+DOIS"));
        assert!(unified_diff("a", "x", "x").is_empty());
    }
}
