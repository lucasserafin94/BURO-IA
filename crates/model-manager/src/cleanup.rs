//! Automatic cleanup that never takes a model.
//!
//! BURO removes folders on its own only to replace an engine or a voice
//! runtime it downloads (staging folders, old versions, extracted archives),
//! and files only to restart a download (`.part`), reset a manifest
//! (`.verified`) before a reinstall, or drop a downloaded archive. A model
//! is removed only when the person deletes that model. As a safety net,
//! these helpers refuse to remove anything that holds a model file: a
//! `.gguf`, `.safetensors` or `.bin` that is bigger than [`BIG_MODEL_FILE`]
//! or sits next to a `.verified` manifest. What they do remove is logged
//! (the path only, never contents). The llama.cpp conversation caches
//! (`slots/*.bin`, often bigger than 50 MB, outside the model folders) are
//! evicted by their own budget, not through these helpers.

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

/// An engine folder that could not be replaced.
#[derive(Debug, thiserror::Error)]
pub enum ReplaceError {
    /// The old folder holds a model file, so it is kept (and the new one
    /// is not put in its place).
    #[error(
        "a pasta {dir} tem um arquivo de modelo ({model}), e o BURO não apaga modelos sozinho. \
         Tire o modelo dessa pasta e tente de novo"
    )]
    HoldsModel { dir: String, model: String },
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Puts `staging` (a freshly unpacked engine) in place of `target`. The
/// old `target` goes through [`remove_dir_all_auto`]; when it holds a model
/// it is kept, the staging folder is removed (nothing is left behind) and
/// the error says why, instead of the rename failing with a vague message.
pub fn replace_dir_auto(staging: &Path, target: &Path, why: &str) -> Result<(), ReplaceError> {
    let is_link = std::fs::symlink_metadata(target).is_ok_and(|m| m.file_type().is_symlink());
    if !is_link && target.is_dir() {
        if let Some(model) = find_model_file(target) {
            tracing::warn!(
                dir = %target.display(),
                model = %model.display(),
                why,
                "engine not replaced: the old folder holds a model file"
            );
            remove_dir_all_auto(staging, "staging of an engine that was not replaced");
            return Err(ReplaceError::HoldsModel {
                dir: target.display().to_string(),
                model: model.display().to_string(),
            });
        }
    }
    remove_dir_all_auto(target, why);
    std::fs::rename(staging, target)?;
    Ok(())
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
    fn an_engine_folder_with_a_model_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("b1234");
        std::fs::create_dir_all(&target).unwrap();
        sparse(&target.join("modelo.gguf"), BIG_MODEL_FILE + 1);
        let staging = dir.path().join("b1234.staging");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("llama-server.exe"), b"x").unwrap();
        let e = replace_dir_auto(&staging, &target, "test").unwrap_err();
        assert!(matches!(e, ReplaceError::HoldsModel { .. }));
        let msg = e.to_string();
        assert!(msg.contains("não apaga modelos"), "{msg}");
        assert!(msg.contains("modelo.gguf"), "{msg}");
        // The model stays; the staging folder is not left behind.
        assert!(target.join("modelo.gguf").is_file());
        assert!(!staging.exists());
    }

    #[test]
    fn an_engine_folder_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("b1234");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("old.dll"), b"x").unwrap();
        let staging = dir.path().join("b1234.staging");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("llama-server.exe"), b"x").unwrap();
        replace_dir_auto(&staging, &target, "test").unwrap();
        assert!(target.join("llama-server.exe").is_file());
        assert!(!target.join("old.dll").exists());
        assert!(!staging.exists());
        // First install: no old folder.
        let fresh = dir.path().join("novo");
        let st2 = dir.path().join("novo.staging");
        std::fs::create_dir_all(&st2).unwrap();
        replace_dir_auto(&st2, &fresh, "test").unwrap();
        assert!(fresh.is_dir());
        // Nothing to put in place: an I/O error, not a panic.
        let e = replace_dir_auto(&dir.path().join("nada"), &dir.path().join("x"), "test");
        assert!(matches!(e, Err(ReplaceError::Io(_))));
    }

    #[test]
    fn partial_downloads_and_manifests_go_but_weights_with_a_manifest_stay() {
        let dir = tempfile::tempdir().unwrap();
        let v = dir.path().join("variant");
        std::fs::create_dir_all(&v).unwrap();
        let part = v.join("model.gguf.part");
        sparse(&part, BIG_MODEL_FILE + 1);
        let manifest = v.join(MANIFEST);
        std::fs::write(&manifest, b"{}").unwrap();
        let weights = v.join("model.gguf");
        std::fs::write(&weights, b"x").unwrap();
        // A partial download is not weights, whatever its size.
        assert!(remove_file_auto(&part, "test"));
        assert!(!remove_file_auto(&weights, "test"));
        assert!(remove_file_auto(&manifest, "test"));
        assert!(weights.is_file());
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
