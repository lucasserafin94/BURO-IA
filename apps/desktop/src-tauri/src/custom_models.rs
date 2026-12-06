//! The person's own models, like LM Studio: any GGUF found on Hugging Face
//! or a `.gguf` already on this computer. They join a personal catalog
//! (`custom-models.json`, never the official one), always marked "não
//! verificado", with the file pinned by size + sha256 and its architecture
//! checked against BURO's engine before anything is downloaded.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_model_registry::ModelDescriptor;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, State};

const HF: &str = "https://huggingface.co";
/// Bytes read from the start of a remote GGUF: the metadata comes first.
const HEADER_BYTES: u64 = 512 * 1024;
const MAX_CUSTOM: usize = 200;

fn store_path(state: &AppState) -> PathBuf {
    state.paths.data_dir.join("custom-models.json")
}

/// The personal catalog saved on disk (empty when there is none).
pub fn load(data_dir: &Path) -> Vec<ModelDescriptor> {
    std::fs::read_to_string(data_dir.join("custom-models.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(state: &AppState, models: &[ModelDescriptor]) -> CmdResult<()> {
    let text = serde_json::to_string_pretty(models)?;
    std::fs::write(store_path(state), text)?;
    Ok(())
}

/// Adds (or replaces) one model in the personal catalog and the live one.
fn remember(state: &AppState, model: ModelDescriptor) -> CmdResult<()> {
    let mut reg = state
        .registry
        .write()
        .map_err(|_| CommandError::internal("registry lock"))?;
    let mut mine: Vec<ModelDescriptor> = reg.custom().to_vec();
    if reg.get(&model.id).is_some() && !mine.iter().any(|m| m.id == model.id) {
        return Err(CommandError::invalid(
            "Esse modelo já está no catálogo do BURO.",
        ));
    }
    mine.retain(|m| m.id != model.id);
    if mine.len() >= MAX_CUSTOM {
        return Err(CommandError::invalid(
            "O catálogo pessoal já tem 200 modelos.",
        ));
    }
    mine.push(model);
    reg.set_custom(mine.clone());
    drop(reg);
    save(state, &mine)
}

/// Replaces the models whose id starts with `prefix` (the ones found in
/// the person's folder); the rest of the personal catalog stays.
pub(crate) fn replace_prefixed(
    state: &AppState,
    prefix: &str,
    models: Vec<ModelDescriptor>,
) -> CmdResult<()> {
    let mut reg = state
        .registry
        .write()
        .map_err(|_| CommandError::internal("registry lock"))?;
    let before = reg.custom().to_vec();
    let mut mine: Vec<ModelDescriptor> = before
        .iter()
        .filter(|m| !m.id.starts_with(prefix))
        .cloned()
        .collect();
    mine.extend(models);
    mine.truncate(MAX_CUSTOM);
    let ids = |l: &[ModelDescriptor]| l.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
    let changed = ids(&before) != ids(&mine);
    reg.set_custom(mine.clone());
    drop(reg);
    if changed {
        save(state, &mine)?;
    }
    Ok(())
}

/// `owner/name` with the characters Hugging Face allows.
fn valid_repo(repo: &str) -> bool {
    let ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 96
            && s != "."
            && s != ".."
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    matches!(repo.split_once('/'), Some((a, b)) if ok(a) && ok(b))
}

/// A `.gguf` path inside a repository, never leaving it.
fn valid_file(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".gguf")
        && path.len() <= 200
        && !path.starts_with('/')
        && path.split('/').all(|p| {
            !p.is_empty()
                && p != ".."
                && p != "."
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
}

/// Lower-case id usable as a folder name (≤ 80 characters).
pub(crate) fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let s = out.trim_matches('-');
    s.chars()
        .take(76)
        .collect::<String>()
        .trim_end_matches('-')
        .to_string()
}

/// "Q4_K_M" from "Model-7B-Q4_K_M.gguf" (empty when unknown): the part of
/// the name from the last quantization marker to the end.
pub(crate) fn quant_of(file: &str) -> String {
    let stem = file.rsplit('/').next().unwrap_or(file);
    let stem = stem
        .strip_suffix(".gguf")
        .unwrap_or(stem)
        .to_ascii_uppercase();
    let starts = |i: usize| {
        let rest = &stem[i..];
        let digit_after = |n: usize| rest[n..].chars().next().is_some_and(|c| c.is_ascii_digit());
        (rest.starts_with('Q') && digit_after(1))
            || (rest.starts_with("IQ") && digit_after(2))
            || ["BF16", "F16", "F32", "MXFP4"]
                .iter()
                .any(|m| rest.starts_with(m))
    };
    (0..stem.len())
        .rev()
        .filter(|&i| stem.is_char_boundary(i))
        .find(|&i| (i == 0 || matches!(stem.as_bytes()[i - 1], b'-' | b'.' | b'_')) && starts(i))
        .map(|i| stem[i..].to_string())
        .unwrap_or_default()
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HfRepo {
    pub id: String,
    pub downloads: u64,
    pub likes: u64,
}

/// Searches Hugging Face for repositories with GGUF files, most downloaded first.
/// An empty query lists the most downloaded GGUF repositories.
#[tauri::command]
pub async fn hf_search(state: State<'_, AppState>, query: String) -> CmdResult<Vec<HfRepo>> {
    let q = query.trim();
    if q.chars().count() > 100 {
        return Err(CommandError::invalid(
            "Digite o nome de um modelo (até 100 caracteres).",
        ));
    }
    #[derive(Deserialize)]
    struct Raw {
        id: String,
        #[serde(default)]
        downloads: u64,
        #[serde(default)]
        likes: u64,
    }
    let mut req = state.http.get(format!("{HF}/api/models")).query(&[
        ("filter", "gguf"),
        ("sort", "downloads"),
        ("direction", "-1"),
        ("limit", "30"),
    ]);
    if !q.is_empty() {
        req = req.query(&[("search", q)]);
    }
    let raw: Vec<Raw> = req
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| CommandError::invalid(format!("Não consegui buscar no Hugging Face: {e}")))?
        .json()
        .await
        .map_err(|e| CommandError::internal(e.to_string()))?;
    Ok(raw
        .into_iter()
        .filter(|r| valid_repo(&r.id))
        .map(|r| HfRepo {
            id: r.id,
            downloads: r.downloads,
            likes: r.likes,
        })
        .collect())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HfFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub quantization: String,
    /// A vision projector, chosen together with a model file.
    pub mmproj: bool,
    /// "gpu" (fits in video memory), "ram" (needs RAM too) or "too_big".
    pub fit: &'static str,
}

#[derive(Deserialize)]
struct TreeEntry {
    path: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    lfs: Option<Lfs>,
}

#[derive(Deserialize)]
struct Lfs {
    oid: String,
    size: u64,
}

async fn tree(state: &AppState, repo: &str) -> CmdResult<Vec<TreeEntry>> {
    if !valid_repo(repo) {
        return Err(CommandError::invalid("Repositório inválido."));
    }
    state
        .http
        .get(format!("{HF}/api/models/{repo}/tree/main?recursive=true"))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| CommandError::invalid(format!("Não consegui abrir o repositório: {e}")))?
        .json()
        .await
        .map_err(|e| CommandError::internal(e.to_string()))
}

/// The GGUF files of a repository with size, quantization and how they fit.
#[tauri::command]
pub async fn hf_repo_files(state: State<'_, AppState>, repo: String) -> CmdResult<Vec<HfFile>> {
    let entries = tree(&state, &repo).await?;
    let hw = state.hardware(false).await?;
    let vram = hw
        .gpus
        .iter()
        .filter_map(|g| g.vram_total)
        .max()
        .unwrap_or(0);
    let ram = hw.ram_total;
    let mut files: Vec<HfFile> = entries
        .into_iter()
        .filter(|e| e.kind == "file" && valid_file(&e.path))
        // Split files ("-00001-of-00003") are not supported by one download.
        .filter(|e| !e.path.contains("-of-0"))
        .filter_map(|e| {
            let lfs = e.lfs?;
            let need = lfs.size + lfs.size / 4 + 500_000_000;
            let fit = if need <= vram {
                "gpu"
            } else if need <= vram + ram / 2 {
                "ram"
            } else {
                "too_big"
            };
            Some(HfFile {
                mmproj: e.path.to_ascii_lowercase().contains("mmproj"),
                quantization: quant_of(&e.path),
                path: e.path,
                size: lfs.size,
                sha256: lfs.oid,
                fit,
            })
        })
        .filter(|f| f.sha256.len() == 64)
        .collect();
    files.sort_by_key(|f| (f.mmproj, f.size));
    Ok(files)
}

/// Reads the metadata at the start of a remote GGUF.
async fn remote_metadata(
    state: &AppState,
    repo: &str,
    file: &str,
) -> CmdResult<serde_json::Map<String, serde_json::Value>> {
    let bytes = state
        .http
        .get(format!("{HF}/{repo}/resolve/main/{file}"))
        .header(
            reqwest::header::RANGE,
            format!("bytes=0-{}", HEADER_BYTES - 1),
        )
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| CommandError::invalid(format!("Não consegui ler o arquivo: {e}")))?
        .bytes()
        .await
        .map_err(|e| CommandError::internal(e.to_string()))?;
    let head = &bytes[..bytes.len().min(HEADER_BYTES as usize)];
    buro_llama::gguf::metadata_from_prefix(head)
        .map_err(|e| CommandError::invalid(format!("Arquivo GGUF inválido: {e}")))
}

/// Refuses a model whose architecture BURO's engine does not know.
fn check_architecture(state: &AppState, arch: &str) -> CmdResult<()> {
    match state.llamacpp.knows_architecture(arch) {
        Some(false) => Err(CommandError::invalid(format!(
            "O motor do BURO ainda não roda modelos do tipo \"{arch}\". Escolha outro modelo."
        ))),
        _ => Ok(()),
    }
}

/// Refuses, before the download, a file quantized with a fork's own format
/// that no build BURO knows loads. PrismML's (Ternary Bonsai PTQ1_0, PQ2_0)
/// is accepted: its build is installed with the model.
pub(crate) fn check_format(meta: &serde_json::Map<String, serde_json::Value>) -> CmdResult<()> {
    if buro_llama::gguf::flavor_for_file_type(meta).is_some() {
        Ok(())
    } else {
        Err(CommandError::invalid(
            "Este arquivo usa um formato de compressão de uma versão modificada do llama.cpp que \
             o BURO ainda não roda. Escolha outro arquivo do mesmo modelo (por exemplo Q4_K_M).",
        ))
    }
}

/// What is known about a model the person added.
pub(crate) struct NewModel<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub provider: &'a str,
    pub quantization: &'a str,
    /// Bytes to download (model plus vision projector).
    pub size: u64,
    pub vision: bool,
    /// Where it came from, shown in its description and tags.
    pub tag: &'a str,
}

pub(crate) fn descriptor(
    n: &NewModel<'_>,
    meta: &serde_json::Map<String, serde_json::Value>,
    hf: serde_json::Value,
) -> CmdResult<ModelDescriptor> {
    let NewModel {
        id,
        name,
        provider,
        quantization,
        size,
        vision,
        tag,
    } = *n;
    let info = buro_llama::gguf::info_from(meta);
    let context = info.context_length.unwrap_or(8192).clamp(2048, 262_144);
    let params = meta
        .get("general.parameter_count")
        .and_then(|v| v.as_u64())
        .unwrap_or(size.saturating_mul(2));
    let memory = size + size / 4 + 500_000_000;
    let mut caps = vec!["CHAT"];
    if vision {
        caps.push("VISION");
    }
    let value = json!({
        "id": id,
        "name": name,
        "provider": provider,
        "source": "community",
        "family": info.architecture,
        "version": "",
        "description": format!("Adicionado por você ({tag}). Não verificado pelo BURO."),
        "capabilities": caps,
        "variants": [{
            "id": "gguf",
            "label": "Padrão",
            "quantization": if quantization.is_empty() { "GGUF" } else { quantization },
            "downloadSize": size.max(1),
            "memoryRequired": memory,
            "runtimeRefs": { "ollama": null, "huggingFace": hf, "sdCpp": null, "whisperCpp": null },
            "default": true
        }],
        "license": { "id": "unknown", "name": "Veja a página do modelo", "url": "https://huggingface.co", "commercialUse": false },
        "parameters": params,
        "activeParameters": null,
        "contextLength": context,
        "supportedRuntimes": ["llamaCpp"],
        "hardwareRequirements": { "minMemory": memory, "gpuRecommended": true },
        "quality": 5,
        "trustLevel": "community",
        "tags": [tag],
        "lastUpdated": chrono::Utc::now().format("%Y-%m-%d").to_string(),
    });
    serde_json::from_value(value).map_err(|e| CommandError::internal(e.to_string()))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomModelAdded {
    pub model_id: String,
    pub install_ref: String,
    pub name: String,
    pub architecture: String,
}

/// Adds a GGUF of a Hugging Face repository to the personal catalog, pinned
/// by size + sha256, after checking its architecture. The download is the
/// usual one (`start_model_download` with `installRef`).
#[tauri::command]
pub async fn add_hf_model(
    state: State<'_, AppState>,
    repo: String,
    file: String,
    mmproj: Option<String>,
) -> CmdResult<CustomModelAdded> {
    if !valid_file(&file) || mmproj.as_deref().is_some_and(|m| !valid_file(m)) {
        return Err(CommandError::invalid("Arquivo inválido."));
    }
    let entries = tree(&state, &repo).await?;
    let pin = |path: &str| {
        entries
            .iter()
            .find(|e| e.path == path)
            .and_then(|e| e.lfs.as_ref())
            .filter(|l| l.oid.len() == 64)
            .map(|l| (l.size, l.oid.clone()))
            .ok_or_else(|| CommandError::invalid(format!("{path} não está no repositório.")))
    };
    let (size, sha) = pin(&file)?;
    let mm = mmproj
        .as_deref()
        .map(|m| pin(m).map(|p| (m.to_string(), p)))
        .transpose()?;
    let meta = remote_metadata(&state, &repo, &file).await?;
    let arch = buro_llama::gguf::info_from(&meta).architecture;
    if arch.is_empty() {
        return Err(CommandError::invalid(
            "Não encontrei o tipo do modelo no arquivo.",
        ));
    }
    check_architecture(&state, &arch)?;
    check_format(&meta)?;
    let quant = quant_of(&file);
    let id = format!("hf-{}", slug(&format!("{repo}-{quant}")));
    let mut hf = json!({ "repo": repo, "file": file, "size": size, "sha256": sha });
    if let Some((path, (s, h))) = &mm {
        hf["mmproj"] = json!({ "file": path, "size": s, "sha256": h });
    }
    let total = size + mm.as_ref().map_or(0, |(_, (s, _))| *s);
    let (owner, short) = repo.split_once('/').unwrap_or(("", &repo));
    let name = meta
        .get("general.name")
        .and_then(|v| v.as_str())
        .filter(|n| !n.trim().is_empty() && n.len() <= 80)
        .map(String::from)
        .unwrap_or_else(|| short.trim_end_matches("-GGUF").to_string());
    let name = if quant.is_empty() {
        name
    } else {
        format!("{name} ({quant})")
    };
    let d = descriptor(
        &NewModel {
            id: &id,
            name: &name,
            provider: owner,
            quantization: &quant,
            size: total,
            vision: mm.is_some(),
            tag: "Hugging Face",
        },
        &meta,
        hf,
    )?;
    remember(&state, d)?;
    let _ = state.store().map(|s| {
        s.audit(
            "user",
            "model.custom_add",
            Some(&format!("{repo}/{file}")),
            "allowed",
            None,
        )
    });
    Ok(CustomModelAdded {
        install_ref: format!("llamacpp:{id}/gguf"),
        model_id: id,
        name,
        architecture: arch,
    })
}

/// Picks a `.gguf` on this computer and installs it as a model (a copy; the
/// original stays where it is).
#[tauri::command]
pub async fn import_local_gguf(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Option<CustomModelAdded>> {
    let Some(paths) = crate::dialogs::open_paths(&app).await? else {
        return Ok(None);
    };
    let src = paths
        .into_iter()
        .next()
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("gguf"))
        })
        .ok_or_else(|| CommandError::invalid("Escolha um arquivo .gguf."))?;
    let meta = buro_llama::gguf::read_metadata(&src)
        .map_err(|e| CommandError::invalid(format!("Arquivo GGUF inválido: {e}")))?;
    let arch = buro_llama::gguf::info_from(&meta).architecture;
    if arch.is_empty() || arch == "clip" {
        return Err(CommandError::invalid(
            "Esse arquivo não é um modelo de conversa (talvez seja um projetor de visão).",
        ));
    }
    check_architecture(&state, &arch)?;
    check_format(&meta)?;
    let file_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("modelo.gguf")
        .to_string();
    let quant = quant_of(&file_name);
    let id = format!("local-{}", slug(file_name.trim_end_matches(".gguf")));
    let reference = format!("llamacpp:{id}/gguf");
    let size = state.llamacpp.adopt_local(&reference, &src)?;
    let name = meta
        .get("general.name")
        .and_then(|v| v.as_str())
        .filter(|n| !n.trim().is_empty() && n.len() <= 80)
        .map(String::from)
        .unwrap_or_else(|| file_name.trim_end_matches(".gguf").to_string());
    // A local file has no source to download from again: the reference
    // points at the file itself, already verified on disk.
    let hf = json!({ "repo": "local/arquivo", "file": file_name, "size": size, "sha256": "0".repeat(64) });
    let d = descriptor(
        &NewModel {
            id: &id,
            name: &name,
            provider: "Arquivo local",
            quantization: &quant,
            size,
            vision: false,
            tag: "arquivo local",
        },
        &meta,
        hf,
    )?;
    remember(&state, d)?;
    let _ = state.installed_tx.send(reference.clone());
    let _ = state.store().map(|s| {
        s.audit(
            "user",
            "model.custom_import",
            Some(&file_name),
            "allowed",
            None,
        )
    });
    Ok(Some(CustomModelAdded {
        install_ref: reference,
        model_id: id,
        name,
        architecture: arch,
    }))
}

/// Removes a model from the personal catalog (and its files).
#[tauri::command]
pub async fn remove_custom_model(state: State<'_, AppState>, model_id: String) -> CmdResult<()> {
    let reference = format!("llamacpp:{model_id}/gguf");
    {
        let mut reg = state
            .registry
            .write()
            .map_err(|_| CommandError::internal("registry lock"))?;
        let mut mine = reg.custom().to_vec();
        let before = mine.len();
        mine.retain(|m| m.id != model_id);
        if mine.len() == before {
            return Err(CommandError::invalid("Esse modelo não é seu."));
        }
        reg.set_custom(mine.clone());
        drop(reg);
        save(&state, &mine)?;
    }
    use buro_runtime::RuntimeAdapter;
    let _ = state.llamacpp.delete_model(&reference).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_and_file_names_cannot_leave_the_repository() {
        assert!(valid_repo("unsloth/Qwen3-4B-GGUF"));
        assert!(!valid_repo("../etc"));
        assert!(!valid_repo("a/b/c"));
        assert!(!valid_repo("a/.."));
        assert!(valid_file("Qwen3-4B-Q4_K_M.gguf"));
        assert!(valid_file("BF16/model-BF16.gguf"));
        assert!(!valid_file("../../x.gguf"));
        assert!(!valid_file("/abs.gguf"));
        assert!(!valid_file("model.bin"));
        assert!(!valid_file("a\\b.gguf"));
    }

    #[test]
    fn ids_and_quantizations() {
        assert_eq!(
            slug("unsloth/Qwen3-4B-GGUF-Q4_K_M"),
            "unsloth-qwen3-4b-gguf-q4-k-m"
        );
        assert!(slug(&"x".repeat(300)).len() <= 76);
        assert_eq!(quant_of("Qwen3-4B-Q4_K_M.gguf"), "Q4_K_M");
        assert_eq!(quant_of("WizardLM-2-7B.Q8_0.gguf"), "Q8_0");
        assert_eq!(quant_of("gpt-oss-20b-MXFP4.gguf"), "MXFP4");
        assert_eq!(quant_of("model-f16.gguf"), "F16");
        assert_eq!(quant_of("weird.gguf"), "");
    }
}
