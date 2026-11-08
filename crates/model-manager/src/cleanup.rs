//! Automatic cleanup that never takes a model.
//!
//! BURO removes folders on its own only to replace an engine or a voice
//! runtime it downloads (staging folders, old versions, extracted archives).
//! A model is removed only when the person deletes that model. As a safety
//! net, these helpers refuse to remove anything that holds a model file:
//! a `.gguf`, `.safetensors` or `.bin` that is bigger than
//! [`BIG_MODEL_FILE`] or sits next to a `.verified` manifest. What they do
//! remove is logged (the path only, never contents).

use std::path::{Path, PathBuf};

/// Extensions of model weights.
pub const MODEL_EXTENSIONS: &[&str] = &["gguf", "safetensors", "bin"];
/// A weights file this big is a model, manifest or not.
pub const BIG_MODEL_FILE: u64 = 50 * 1024 * 1024;
/// The manifest a verified model download leaves next to its files.
pub const MANIFEST: &str = ".verified";

/// How deep [`find_model_file`] looks.
const MAX_DEPTH: u32 = 8;

/// Whether `path` (a file) is model weights that automatic cleanup must
/// keep.
pub fn is_protected_model_file(path: &Path) -> bool {
    let weights = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| MODEL_EXTENSIONS.iter().any(|m| e.eq_ignore_ascii_case(m)));
    if !weights {
        return false;
    }
    let big =
        std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() > BIG_MODEL_FILE);
    big || path.parent().is_some_and(|d| d.join(MANIFEST).is_file())
}

/// The first protected model file under `dir` (links and junctions are
/// not followed: removing a folder removes the link, not its target).
pub fn find_model_file(dir: &Path) -> Option<PathBuf> {
    find_in(dir, MAX_DEPTH)
}

fn find_in(dir: &Path, depth: u32) -> Option<PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let Ok(t) = e.file_type() else { continue };
        let p = e.path();
        if t.is_symlink() {
            continue;
        }
        if t.is_file() && is_protected_model_file(&p) {
            return Some(p);
        }
        if t.is_dir() && depth > 0 {
            if let Some(found) = find_in(&p, depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

/// Removes `dir` and everything in it, unless it holds a model file.
/// Returns whether it is gone. `why` says which cleanup asked (logged).
pub fn remove_dir_all_auto(dir: &Path, why: &str) -> bool {
    let is_link = std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink());
    if !is_link && !dir.is_dir() {
        return !dir.exists();
    }
    if !is_link {
        if let Some(model) = find_model_file(dir) {
            tracing::warn!(
                dir = %dir.display(),
                model = %model.display(),
                why,
                "automatic cleanup refused: the folder holds a model file"
            );
            return false;
        }
    }
    // A link goes alone (`remove_dir` on a junction removes the junction).
    let res = if is_link {
        std::fs::remove_dir(dir).or_else(|_| std::fs::remove_file(dir))
    } else {
        std::fs::remove_dir_all(dir)
    };
    match res {
        Ok(()) => {
            tracing::info!(dir = %dir.display(), why, "automatic cleanup removed a folder");
            true
        }
        Err(e) => {
            tracing::debug!(dir = %dir.display(), why, error = %e, "automatic cleanup could not remove a folder");
            false
        }
    }
}

/// Removes one file, unless it is a model file. Returns whether it is
/// gone.
pub fn remove_file_auto(path: &Path, why: &str) -> bool {
    if !path.exists() {
        return true;
    }
    if is_protected_model_file(path) {
        tracing::warn!(file = %path.display(), why, "automatic cleanup refused: model file");
        return false;
    }
    match std::fs::remove_file(path) {
        Ok(()) => {
            tracing::info!(file = %path.display(), why, "automatic cleanup removed a file");
            true
        }
        Err(e) => {
            tracing::debug!(file = %path.display(), why, error = %e, "automatic cleanup could not remove a file");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sparse(path: &Path, len: u64) {
        let f = std::fs::File::create(path).unwrap();
        f.set_len(len).unwrap();
    }

    #[test]
    fn small_weights_without_a_manifest_are_not_models() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("vocab.bin");
        std::fs::write(&small, b"x").unwrap();
        assert!(!is_protected_model_file(&small));
        let zip = dir.path().join("llama.zip");
        sparse(&zip, BIG_MODEL_FILE + 1);
        assert!(!is_protected_model_file(&zip), "only weights extensions");
    }

    #[test]
    fn big_weights_or_a_manifest_make_a_model() {
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("Model-Q4.GGUF");
        sparse(&big, BIG_MODEL_FILE + 1);
        assert!(is_protected_model_file(&big));
        let v = dir.path().join("v");
        std::fs::create_dir_all(&v).unwrap();
        let small = v.join("tiny.safetensors");
        std::fs::write(&small, b"x").unwrap();
        assert!(!is_protected_model_file(&small));
        std::fs::write(v.join(MANIFEST), b"{}").unwrap();
        assert!(is_protected_model_file(&small));
    }

    #[test]
    fn a_folder_with_a_model_is_never_removed() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join("runtime");
        let nested = runtime.join("a").join("b");
        std::fs::create_dir_all(&nested).unwrap();
        sparse(&nested.join("x.gguf"), BIG_MODEL_FILE + 1);
        assert!(!remove_dir_all_auto(&runtime, "test"));
        assert!(nested.join("x.gguf").is_file());
        assert!(!remove_file_auto(&nested.join("x.gguf"), "test"));
        assert!(nested.join("x.gguf").is_file());
    }

    #[test]
    fn engine_folders_and_archives_still_go() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("b1234.staging");
        std::fs::create_dir_all(staging.join("bin")).unwrap();
        std::fs::write(staging.join("bin").join("llama-server.exe"), b"x").unwrap();
        std::fs::write(staging.join("bin").join("ggml.bin"), b"x").unwrap();
        assert!(remove_dir_all_auto(&staging, "test"));
        assert!(!staging.exists());
        // Missing: nothing to do, and it is gone.
        assert!(remove_dir_all_auto(&staging, "test"));
        let zip = dir.path().join("llama.zip");
        std::fs::write(&zip, b"x").unwrap();
        assert!(remove_file_auto(&zip, "test"));
        assert!(!zip.exists());
        assert!(remove_file_auto(&zip, "test"));
    }
}
