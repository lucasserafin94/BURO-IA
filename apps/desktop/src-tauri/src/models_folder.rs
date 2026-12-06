//! Configurações → Modelos → "Pasta dos modelos": where new chat models are
//! downloaded (BURO's own folder by default), and the models other programs
//! (LM Studio, Bionic…) already keep there.
//!
//! Those are used where they are, without a copy: BURO writes nothing next to
//! them and never deletes them. A model in several parts counts only when
//! every part is there; what is left out is listed with the reason.

use crate::custom_models as custom;
use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_model_registry::ModelDescriptor;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

const SETTING_KEY: &str = "models_folder";
/// Catalog ids of models found in the folder.
const ID_PREFIX: &str = "pasta-";
/// `<folder>/<publisher>/<model>/<file>`, and one level to spare.
const MAX_DEPTH: usize = 4;
const MAX_FILES: usize = 2000;
/// GGUF files that are not chat models (embeddings, encoders).
const NOT_CHAT: &[&str] = &["bert", "nomic-bert", "jina-bert", "t5encoder", "whisper"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedModel {
    /// Path inside the folder.
    pub file: String,
    pub reason: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsFolderView {
    pub folder: String,
    pub default_folder: String,
    pub is_default: bool,
    /// False when the disk is unplugged or the folder was moved.
    pub available: bool,
    pub free_bytes: Option<u64>,
    /// Models of other programs in use from the folder.
    pub found: usize,
    pub skipped: Vec<SkippedModel>,
}

/// A chat model in the folder, whole.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    /// The file to open (the first part of a split model).
    file: PathBuf,
    mmproj: Option<String>,
    size: u64,
}

fn is_projector(name: &str) -> bool {
    name.to_ascii_lowercase().contains("mmproj")
}

/// `x-00001-of-00003.gguf` → ("x", 1, 3).
fn part_of(name: &str) -> Option<(&str, u32, u32)> {
    let stem = name.get(..name.len().checked_sub(5)?)?;
    let (rest, total) = stem.rsplit_once("-of-")?;
    let (base, part) = rest.rsplit_once('-')?;
    if part.len() != 5 || total.len() != 5 {
        return None;
    }
    Some((base, part.parse().ok()?, total.parse().ok()?))
}

/// The models in one directory's files (name, size).
fn models_in(dir: &Path, files: &[(String, u64)]) -> (Vec<Found>, Vec<(PathBuf, String)>) {
    let (mut found, mut skipped) = (Vec::new(), Vec::new());
    // The projector that lets the model see: the most precise small one.
    let mmproj = files
        .iter()
        .filter(|(n, _)| is_projector(n))
        .min_by_key(|(n, size)| (!n.to_ascii_lowercase().contains("f16"), *size))
        .map(|(n, s)| (n.clone(), *s));
    let extra = mmproj.as_ref().map_or(0, |(_, s)| *s);
    let mut split_done: Vec<&str> = Vec::new();
    for (name, size) in files.iter().filter(|(n, _)| !is_projector(n)) {
        let (file, size) = match part_of(name) {
            None => (name.clone(), *size),
            Some((base, _, total)) => {
                if split_done.contains(&base) {
                    continue;
                }
                split_done.push(base);
                let parts: Vec<(u32, &String, u64)> = files
                    .iter()
                    .filter_map(|(n, s)| part_of(n).map(|(b, p, t)| (b, p, t, n, *s)))
                    .filter(|(b, _, t, _, _)| *b == base && *t == total)
                    .map(|(_, p, _, n, s)| (p, n, s))
                    .collect();
                let first = parts.iter().find(|(p, _, _)| *p == 1);
                match first {
                    Some((_, n, _)) if parts.len() == total as usize => {
                        ((*n).clone(), parts.iter().map(|(_, _, s)| s).sum())
                    }
                    _ => {
                        skipped.push((
                            dir.join(name),
                            format!("incompleto: {} de {total} partes baixadas", parts.len()),
                        ));
                        continue;
                    }
                }
            }
        };
        found.push(Found {
            file: dir.join(file),
            mmproj: mmproj.as_ref().map(|(n, _)| n.clone()),
            size: size + extra,
        });
    }
    (found, skipped)
}

/// Every chat model under `root` that is not BURO's own download.
fn scan(root: &Path) -> (Vec<Found>, Vec<(PathBuf, String)>) {
    let (mut found, mut skipped) = (Vec::new(), Vec::new());
    let mut seen = 0usize;
    let mut todo = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = todo.pop() {
        // BURO's own models are listed by the engine.
        if dir.join(".verified").is_file() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files = Vec::new();
        for e in entries.flatten() {
            seen += 1;
            if seen > MAX_FILES {
                break;
            }
            // Links are not followed: they could leave the folder or loop.
            let Ok(kind) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            if kind.is_dir() && depth < MAX_DEPTH {
                todo.push((e.path(), depth + 1));
            } else if kind.is_file() && name.to_ascii_lowercase().ends_with(".gguf") {
                files.push((name, e.metadata().map(|m| m.len()).unwrap_or(0)));
            }
        }
        files.sort();
        let (f, s) = models_in(&dir, &files);
        found.extend(f);
        skipped.extend(s);
    }
    found.sort_by(|a, b| a.file.cmp(&b.file));
    (found, skipped)
}

/// A stable id for a file of the folder (the same after a restart).
fn id_for(root: &Path, file: &Path) -> String {
    let inside = file
        .strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
        .to_lowercase();
    let hash: String = Sha256::digest(inside.as_bytes())
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect();
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let name: String = custom::slug(&stem).chars().take(58).collect();
    format!("{ID_PREFIX}{}-{hash}", name.trim_end_matches('-'))
}

/// What the catalog says about a model found in the folder, or why it
/// cannot be used.
fn describe(state: &AppState, id: &str, f: &Found) -> Result<ModelDescriptor, String> {
    let meta =
        buro_llama::gguf::read_metadata(&f.file).map_err(|e| format!("arquivo inválido: {e}"))?;
    let arch = buro_llama::gguf::info_from(&meta).architecture;
    if arch.is_empty() || NOT_CHAT.iter().any(|a| arch.starts_with(a)) {
        return Err("não é um modelo de conversa".into());
    }
    if state.llamacpp.knows_architecture(&arch) == Some(false) {
        return Err(format!(
            "o motor instalado ainda não roda o tipo \"{arch}\"; atualize em Avançado → Motor de IA"
        ));
    }
    custom::check_format(&meta).map_err(|e| e.message)?;
    let file = f
        .file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let whole = part_of(&file).map_or(file.clone(), |(base, _, _)| format!("{base}.gguf"));
    let quant = custom::quant_of(&whole);
    let name = whole.trim_end_matches(".gguf").replace('_', " ");
    let hf = serde_json::json!({
        "repo": "local/pasta", "file": file, "size": f.size, "sha256": "0".repeat(64)
    });
    custom::descriptor(
        &custom::NewModel {
            id,
            name: name.get(..80).unwrap_or(&name),
            provider: "Sua pasta",
            quantization: &quant,
            size: f.size,
            vision: f.mmproj.is_some(),
            tag: "da sua pasta de modelos",
        },
        &meta,
        hf,
    )
    .map_err(|e| e.message)
}

fn saved(state: &AppState) -> Option<PathBuf> {
    state
        .store()
        .ok()?
        .get_setting::<String>(SETTING_KEY)
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
}

/// Tells the engine the chosen folder (at launch, before models are listed).
pub fn apply(state: &AppState) {
    state.llamacpp.set_models_dir(saved(state));
}

/// Matches the catalog to what is in the folder now: new models join, the
/// ones whose files left are forgotten. An unplugged disk changes nothing.
fn sync(state: &AppState) -> CmdResult<Vec<SkippedModel>> {
    let folder = saved(state);
    if folder.as_ref().is_some_and(|f| !f.is_dir()) {
        return Ok(Vec::new());
    }
    let (found, mut left_out) = folder.as_deref().map(scan).unwrap_or_default();
    let known: HashMap<String, ModelDescriptor> = state
        .registry
        .read()
        .map_err(|_| CommandError::internal("registry lock"))?
        .custom()
        .iter()
        .filter(|m| m.id.starts_with(ID_PREFIX))
        .map(|m| (m.id.clone(), m.clone()))
        .collect();
    let mut now: Vec<ModelDescriptor> = Vec::new();
    let root = folder.clone().unwrap_or_default();
    for f in &found {
        let id = id_for(&root, &f.file);
        let reference = format!("llamacpp:{id}/gguf");
        let same = state.llamacpp.model_size(&reference) == Some(f.size)
            && state.llamacpp.model_file(&reference).as_deref() == Some(&f.file);
        let described = match known.get(&id).filter(|_| same) {
            Some(d) => Ok(d.clone()),
            None => describe(state, &id, f).and_then(|d| {
                state
                    .llamacpp
                    .link_model(&reference, &f.file, f.mmproj.as_deref(), f.size)
                    .map(|_| d)
                    .map_err(|e| e.to_string())
            }),
        };
        match described {
            Ok(d) => now.push(d),
            Err(reason) => left_out.push((f.file.clone(), reason)),
        }
    }
    for id in known.keys().filter(|id| !now.iter().any(|d| d.id == **id)) {
        let _ = state.llamacpp.unlink_model(&format!("llamacpp:{id}/gguf"));
    }
    custom::replace_prefixed(state, ID_PREFIX, now)?;
    Ok(left_out
        .into_iter()
        .map(|(p, reason)| SkippedModel {
            file: p.strip_prefix(&root).unwrap_or(&p).display().to_string(),
            reason,
        })
        .collect())
}

async fn refresh(app: &AppHandle) -> CmdResult<ModelsFolderView> {
    let worker = app.clone();
    let skipped = tauri::async_runtime::spawn_blocking(move || sync(&worker.state::<AppState>()))
        .await
        .map_err(|e| CommandError::internal(format!("pasta dos modelos: {e}")))??;
    let state = app.state::<AppState>();
    let folder = state.llamacpp.models_dir();
    let default = state.llamacpp.default_models_dir();
    let found = state
        .registry
        .read()
        .map_err(|_| CommandError::internal("registry lock"))?
        .custom()
        .iter()
        .filter(|m| m.id.starts_with(ID_PREFIX))
        .count();
    let is_default = folder == default;
    Ok(ModelsFolderView {
        available: is_default || folder.is_dir(),
        free_bytes: state.free_disk_at(&folder).await,
        folder: folder.display().to_string(),
        default_folder: default.display().to_string(),
        is_default,
        found,
        skipped,
    })
}

/// At launch: models added to the folder since the last time.
pub fn at_launch(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = refresh(&app).await {
            tracing::warn!(error = %e.message, "models folder");
        }
    });
}

/// The folder, read again ("Procurar de novo").
#[tauri::command]
pub async fn get_models_folder(app: AppHandle) -> CmdResult<ModelsFolderView> {
    refresh(&app).await
}

/// Why a folder cannot hold models, if so.
fn refuse(folder: &Path) -> Option<&'static str> {
    if folder.parent().is_none() {
        return Some("Escolha uma pasta, não o disco inteiro.");
    }
    if buro_agent::paths::is_protected(folder) {
        return Some("Essa pasta é do sistema. Escolha outra.");
    }
    let probe = folder.join(format!(".buro-teste-{}", std::process::id()));
    if std::fs::write(&probe, b"").is_err() {
        return Some("O BURO não consegue gravar nessa pasta. Escolha outra.");
    }
    let _ = std::fs::remove_file(&probe);
    None
}

/// "Escolher pasta…": the native dialog. `None` when cancelled.
#[tauri::command]
pub async fn choose_models_folder(app: AppHandle) -> CmdResult<Option<ModelsFolderView>> {
    let Some(folder) = crate::dialogs::pick_folder(&app).await? else {
        return Ok(None);
    };
    if let Some(why) = refuse(&folder) {
        return Err(CommandError::invalid(why));
    }
    save(&app, Some(&folder))?;
    refresh(&app).await.map(Some)
}

/// "Usar a pasta padrão": models already downloaded elsewhere stay there.
#[tauri::command]
pub async fn reset_models_folder(app: AppHandle) -> CmdResult<ModelsFolderView> {
    save(&app, None)?;
    refresh(&app).await
}

fn save(app: &AppHandle, folder: Option<&Path>) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let text = folder.map(|f| f.display().to_string()).unwrap_or_default();
    {
        let store = state.store()?;
        store.set_setting(SETTING_KEY, &text)?;
        store.audit("user", "models.folder", Some(&text), "allowed", None)?;
    }
    apply(&state);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, rel: &str, bytes: usize) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![0u8; bytes]).unwrap();
    }

    /// The layout LM Studio and Bionic use, with what goes wrong in it.
    #[test]
    fn whole_models_are_found_and_the_rest_explained() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        put(r, "unsloth/Bolt-GGUF/Bolt-Q4_K_XL.gguf", 10);
        put(r, "unsloth/Bolt-GGUF/mmproj-F16.gguf", 3);
        put(r, "a/Split-GGUF/Split-Q4-00001-of-00002.gguf", 5);
        put(r, "a/Split-GGUF/Split-Q4-00002-of-00002.gguf", 6);
        put(r, "b/Half-GGUF/Half-Q4-00002-of-00002.gguf", 6);
        put(r, "Qwen/X-GGUF/downloading_x.gguf.part", 6);
        put(r, "meu-modelo/q4/Meu.gguf", 6);
        put(r, "meu-modelo/q4/.verified", 1);
        let (found, skipped) = scan(r);
        let names: Vec<(String, u64, bool)> = found
            .iter()
            .map(|f| {
                (
                    f.file.file_name().unwrap().to_string_lossy().into_owned(),
                    f.size,
                    f.mmproj.is_some(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("Split-Q4-00001-of-00002.gguf".to_string(), 11, false),
                ("Bolt-Q4_K_XL.gguf".to_string(), 13, true),
            ]
        );
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].1, "incompleto: 1 de 2 partes baixadas");
    }

    #[test]
    fn ids_are_stable_and_tell_publishers_apart() {
        let r = Path::new("/m");
        let a = id_for(r, Path::new("/m/a/X-GGUF/X-Q4_K_M.gguf"));
        assert_eq!(a, id_for(r, Path::new("/m/a/X-GGUF/X-Q4_K_M.gguf")));
        assert_ne!(a, id_for(r, Path::new("/m/b/X-GGUF/X-Q4_K_M.gguf")));
        assert!(a.starts_with("pasta-x-q4-k-m-"), "{a}");
        assert!(id_for(r, &r.join(format!("{}.gguf", "y".repeat(200)))).len() <= 80);
    }

    #[test]
    fn a_whole_disk_is_not_a_models_folder() {
        let disk = if cfg!(windows) { "G:\\" } else { "/" };
        assert!(refuse(Path::new(disk)).is_some());
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(refuse(dir.path()), None);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// A real folder: `BURO_MODELS_DIR=G:/modelos cargo test -p buro-desktop
    /// real_folder -- --ignored --nocapture`. Only reads.
    #[test]
    #[ignore = "reads a real models folder"]
    fn real_folder() {
        let root = PathBuf::from(std::env::var("BURO_MODELS_DIR").unwrap());
        let (found, skipped) = scan(&root);
        for f in &found {
            let meta = buro_llama::gguf::read_metadata(&f.file).unwrap();
            let info = buro_llama::gguf::info_from(&meta);
            println!(
                "USA {} | {} | {:.1} GB | visão: {} | formato ok: {}",
                id_for(&root, &f.file),
                info.architecture,
                f.size as f64 / 1e9,
                f.mmproj.is_some(),
                custom::check_format(&meta).is_ok()
            );
        }
        for (p, why) in &skipped {
            println!("FORA {} | {why}", p.display());
        }
        assert!(!found.is_empty());
    }
}
