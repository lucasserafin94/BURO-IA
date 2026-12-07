//! Configurações → Avançado → Motor de IA: which llama.cpp build runs, a
//! newer release ("Atualizar o motor"), another variant (CUDA, Vulkan, CPU)
//! and "Voltar para a versão anterior". Every file is checked against the
//! sha256 GitHub publishes and a new build must start before it is used
//! (see `buro_llama::builds`).

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_llama::builds::{tag_number, Build};
use buro_llama::release::{Package, PACKAGES};
use buro_llama::LLAMA_CPP_TAG;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tokio_util::sync::CancellationToken;

/// Download progress of an engine change (`done` / `total` bytes).
pub const ENGINE_EVENT: &str = "buro://engine-progress";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantView {
    pub id: &'static str,
    /// "CUDA 13", "Vulkan", "CPU"…
    pub label: String,
    /// What it is good for, in a line.
    pub help: &'static str,
    /// Download of the pinned build of this variant.
    pub size: u64,
    pub current: bool,
    /// The one BURO picks for this machine's hardware.
    pub recommended: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineView {
    pub installed: bool,
    /// The llama.cpp release that runs (`b12007`, `b12668`…).
    pub tag: String,
    /// The release this BURO version ships with.
    pub pinned_tag: &'static str,
    pub variant: Option<&'static str>,
    /// The build before the last change ("Voltar para a anterior").
    pub previous: Option<String>,
    pub variants: Vec<VariantView>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineUpdateView {
    pub current: String,
    pub latest: String,
    /// Whether `latest` is newer than what runs.
    pub newer: bool,
    /// Download of the latest build of the variant in use.
    pub size: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineProgress {
    pub done: u64,
    pub total: u64,
}

/// The engine's own sentence, without the technical prefix of the error type.
fn plain(e: buro_runtime::RuntimeError) -> CommandError {
    match e {
        buro_runtime::RuntimeError::Remote(m) => {
            let mut c = m.chars();
            let first = c.next().map(|f| f.to_uppercase().to_string());
            CommandError::invalid(format!("{}{}.", first.unwrap_or_default(), c.as_str()))
        }
        other => other.into(),
    }
}

fn label(p: &Package) -> String {
    match p.id {
        id if id.ends_with("cuda13") => "CUDA 13".into(),
        id if id.ends_with("cuda12") => "CUDA 12".into(),
        _ => p.backend.label().to_string(),
    }
}

fn help(p: &Package) -> &'static str {
    match p.id {
        id if id.ends_with("cuda13") => "NVIDIA com driver 580 ou mais novo: o mais rápido",
        id if id.ends_with("cuda12") => "NVIDIA com driver mais antigo",
        id if id.ends_with("vulkan") => "qualquer placa (NVIDIA, AMD, Intel); download pequeno",
        id if id.ends_with("metal") => "Mac com chip Apple",
        _ => "sem placa de vídeo: só o processador",
    }
}

/// The variants that run on this computer (its system and processor).
fn here() -> Vec<&'static Package> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    PACKAGES
        .iter()
        .filter(|p| p.os == os && p.arch == arch)
        .collect()
}

fn variant(id: &str) -> CmdResult<&'static Package> {
    here()
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| CommandError::invalid("Essa variante do motor não roda neste computador."))
}

async fn view(state: &AppState) -> CmdResult<EngineView> {
    let engine = &state.llamacpp;
    let current = engine.installed_package().map(|p| p.id);
    let hw = state.hardware(false).await.ok();
    let recommended = buro_llama::package_for(hw.as_ref()).map(|p| p.id);
    Ok(EngineView {
        installed: engine.runtime_installed(),
        tag: engine.official_tag(),
        pinned_tag: LLAMA_CPP_TAG,
        variant: current,
        previous: engine
            .selection()
            .and_then(|s| s.previous)
            .map(|p| format!("{} ({})", p.tag, p.package)),
        variants: here()
            .into_iter()
            .map(|p| VariantView {
                id: p.id,
                label: label(p),
                help: help(p),
                size: p.download_size(),
                current: current == Some(p.id),
                recommended: recommended == Some(p.id),
            })
            .collect(),
    })
}

#[tauri::command]
pub async fn engine_status(state: State<'_, AppState>) -> CmdResult<EngineView> {
    view(&state).await
}

/// "Procurar versão nova do motor": asks GitHub (only on this click).
#[tauri::command]
pub async fn check_engine_update(state: State<'_, AppState>) -> CmdResult<EngineUpdateView> {
    let engine = &state.llamacpp;
    let package = engine
        .installed_package()
        .ok_or_else(|| CommandError::invalid("O motor ainda não está instalado."))?;
    let build = engine.newest_build(package).await.map_err(plain)?;
    let current = engine.official_tag();
    Ok(EngineUpdateView {
        newer: tag_number(&build.tag) > tag_number(&current),
        current,
        size: build.download_size(),
        latest: build.tag,
    })
}

/// Installs `variant` of the newest release (`latest`) or of the release
/// this BURO ships with, and makes it the engine in use. Progress goes out
/// as [`ENGINE_EVENT`].
#[tauri::command]
pub async fn install_engine(
    app: AppHandle,
    state: State<'_, AppState>,
    variant_id: String,
    latest: bool,
) -> CmdResult<EngineView> {
    let package = variant(&variant_id)?;
    let engine = state.llamacpp.clone();
    let build = if latest {
        engine.newest_build(package).await.map_err(plain)?
    } else {
        Build::pinned(package)
    };
    let emit = |done: u64, total: u64| {
        let _ = app.emit(ENGINE_EVENT, EngineProgress { done, total });
    };
    engine
        .install_build(&build, &emit, &CancellationToken::new())
        .await
        .map_err(plain)?;
    let _ = state.store()?.audit(
        "user",
        "engine.install",
        Some(&format!("{} {}", build.tag, build.package.id)),
        "allowed",
        None,
    );
    view(&state).await
}

/// One of the programs BURO installs to work.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageView {
    pub name: &'static str,
    pub purpose: &'static str,
    pub version: String,
    pub installed: bool,
    /// True: updated here; false: the version comes with BURO.
    pub own_update: bool,
}

/// "Pacotes instalados": every engine BURO uses and its version.
#[tauri::command]
pub fn list_packages(state: State<'_, AppState>) -> Vec<PackageView> {
    let tools = |installed: bool, version: &str, name, purpose| PackageView {
        name,
        purpose,
        version: version.to_string(),
        installed,
        own_update: false,
    };
    vec![
        PackageView {
            name: "llama.cpp",
            purpose: "conversa, visão e agente",
            version: state.llamacpp.official_tag(),
            installed: state.llamacpp.runtime_installed(),
            own_update: true,
        },
        tools(
            state.speech.runtime_installed(),
            buro_speech::WHISPER_TAG,
            "whisper.cpp",
            "voz para texto",
        ),
        tools(
            state.tts.runtime_installed(),
            buro_speech::PIPER_TAG,
            "Piper",
            "voz das respostas",
        ),
        tools(
            state.image.runtime_installed(),
            buro_image::SD_CPP_TAG,
            "stable-diffusion.cpp",
            "imagens e vídeos",
        ),
    ]
}

/// "Voltar para a versão anterior".
#[tauri::command]
pub async fn rollback_engine(state: State<'_, AppState>) -> CmdResult<EngineView> {
    let sel = state.llamacpp.rollback_engine().await.map_err(plain)?;
    let _ = state.store()?.audit(
        "user",
        "engine.rollback",
        Some(&format!("{} {}", sel.tag, sel.package)),
        "allowed",
        None,
    );
    view(&state).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants_have_plain_names_and_only_this_machines_show() {
        let names: Vec<String> = here().iter().map(|p| label(p)).collect();
        if cfg!(all(windows, target_arch = "x86_64")) {
            assert_eq!(names, ["CUDA 13", "CUDA 12", "Vulkan", "CPU"]);
        }
        assert!(here().iter().all(|p| p.os == std::env::consts::OS));
        assert!(variant("nao-existe").is_err());
        let e = plain(buro_runtime::RuntimeError::Remote("o GitHub limita".into()));
        assert_eq!(e.message, "O GitHub limita.");
    }
}
