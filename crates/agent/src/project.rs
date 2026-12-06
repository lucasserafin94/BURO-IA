//! Code projects: a conversation tied to a folder. Inside it the agent
//! reads, edits and creates files with paths relative to the folder, and
//! every file it changes is saved first in a checkpoint, so "Desfazer"
//! puts the folder back as it was before that answer.

use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

/// The folder a conversation works in, and the checkpoint of the answer
/// being written.
pub struct Project {
    pub root: PathBuf,
    pub checkpoint: Checkpoint,
}

impl Project {
    pub fn new(root: PathBuf, checkpoint_dir: PathBuf) -> Self {
        Self {
            root,
            checkpoint: Checkpoint::new(checkpoint_dir),
        }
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

/// One file the answer changed: where its old version is kept, or that it
/// did not exist before.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    pub path: PathBuf,
    /// File in the checkpoint folder with the version before the answer.
    /// `None`: the answer created the file.
    pub backup: Option<PathBuf>,
}

const MANIFEST: &str = "checkpoint.json";

/// The files one answer changed, saved before their first change.
pub struct Checkpoint {
    dir: PathBuf,
    saved: Mutex<Vec<SavedFile>>,
}

impl Checkpoint {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            saved: Mutex::new(Vec::new()),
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
        });
        std::fs::write(
            self.dir.join(MANIFEST),
            serde_json::to_vec_pretty(&*saved).map_err(std::io::Error::other)?,
        )
    }

    /// Files changed so far in this answer.
    pub fn files(&self) -> Vec<SavedFile> {
        self.saved.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

/// Puts back every file an answer changed (newest change first): old
/// versions are copied back and files it created are removed. Returns the
/// files restored.
pub fn restore(checkpoint_dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let text = std::fs::read(checkpoint_dir.join(MANIFEST))?;
    let saved: Vec<SavedFile> = serde_json::from_slice(&text).map_err(std::io::Error::other)?;
    let mut out = Vec::new();
    for s in saved.iter().rev() {
        match &s.backup {
            Some(b) => {
                if let Some(parent) = s.path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::copy(b, &s.path)?;
            }
            None => {
                if s.path.is_file() {
                    std::fs::remove_file(&s.path)?;
                }
            }
        }
        out.push(s.path.clone());
    }
    Ok(out)
}

/// Line-by-line changes between two versions of a file, as a unified diff
/// (`--- a` / `+++ b`, three lines of context). Empty when equal.
pub fn unified_diff(name: &str, before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }
    similar::TextDiff::from_lines(before, after)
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
        assert_eq!(restored.len(), 2);
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "antes");
        assert!(!new.exists());
    }

    #[test]
    fn diff_shows_changed_lines() {
        let d = unified_diff("a.rs", "um\ndois\ntrês\n", "um\nDOIS\ntrês\n");
        assert!(d.contains("--- a/a.rs") && d.contains("+++ b/a.rs"));
        assert!(d.contains("-dois") && d.contains("+DOIS"));
        assert!(unified_diff("a", "x", "x").is_empty());
    }
}
