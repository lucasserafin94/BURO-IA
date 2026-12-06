use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_core::{Capability, RuntimeKind};
use buro_model_manager::{DownloadRequest, DownloadState, DownloadStatus, Puller, UpdateSink};
use buro_model_registry::{ModelDescriptor, TrustLevel};
use buro_recommendation::{recommend, top_pick, Preferences, Recommendation, RecommendationInput};
use buro_runtime::LoadedModel;
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

pub const DOWNLOAD_EVENT: &str = "buro://download";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledModelView {
    pub name: String,
    pub runtime: RuntimeKind,
    pub size: u64,
    pub display_name: String,
    pub model_id: Option<String>,
    pub description: Option<String>,
    pub capabilities: Vec<Capability>,
    pub quantization: Option<String>,
    pub parameter_size: Option<String>,
    pub curated: bool,
    /// The files belong to another program (the person's models folder):
    /// BURO uses them and never deletes them.
    pub linked: bool,
}

#[tauri::command]
pub async fn list_installed_models(
    state: State<'_, AppState>,
) -> CmdResult<Vec<InstalledModelView>> {
    let installed = state.installed_models().await;
    let reg = state
        .registry
        .read()
        .map_err(|_| CommandError::internal("registry lock"))?;
    Ok(installed
        .into_iter()
        .map(|rm| {
            let matched = reg.match_install_ref(&rm.model.name);
            InstalledModelView {
                display_name: matched
                    .map(|(m, _)| m.name.clone())
                    .unwrap_or_else(|| rm.model.name.clone()),
                model_id: matched.map(|(m, _)| m.id.clone()),
                description: matched.map(|(m, _)| m.description.clone()),
                capabilities: state.capabilities_of(&rm.model.name),
                curated: matched.is_some(),
                linked: rm.runtime == RuntimeKind::LlamaCpp
                    && state.llamacpp.is_linked(&rm.model.name),
                name: rm.model.name,
                runtime: rm.runtime,
                size: rm.model.size,
                quantization: rm.model.quantization,
                parameter_size: rm.model.parameter_size,
            }
        })
        .collect())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub descriptor: ModelDescriptor,
    pub recommendation: Recommendation,
    pub unverified: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecommendationsView {
    pub capability: Capability,
    pub top: Option<CatalogEntry>,
    pub others: Vec<CatalogEntry>,
    pub free_disk: Option<u64>,
}

/// Ranks the catalog for a capability on this machine. The first entry with
/// at least "Compatível" is the recommendation; the rest follow in order.
#[tauri::command]
pub async fn get_recommendations(
    state: State<'_, AppState>,
    capability: Option<Capability>,
) -> CmdResult<RecommendationsView> {
    recommendations_for(&state, capability.unwrap_or(Capability::Chat)).await
}

pub async fn recommendations_for(
    state: &AppState,
    capability: Capability,
) -> CmdResult<RecommendationsView> {
    let hardware = state.hardware(false).await?;
    let free_disk = if matches!(
        capability,
        Capability::ImageGeneration | Capability::VideoGeneration | Capability::SpeechToText
    ) {
        state.free_disk_at(&state.paths.data_dir).await
    } else {
        state.free_disk_for_models().await
    };
    let installed: Vec<String> = state
        .installed_models()
        .await
        .into_iter()
        .map(|m| m.model.name)
        .collect();
    let reg = state
        .registry
        .read()
        .map_err(|_| CommandError::internal("registry lock"))?;
    let recs = recommend(&RecommendationInput {
        hardware: &hardware,
        capability,
        models: reg.models(),
        installed: &installed,
        free_disk,
        available_runtimes: None,
        text_runtime: Some(RuntimeKind::LlamaCpp),
        preferences: Preferences::default(),
    });
    let top_id = top_pick(&recs).map(|r| r.model_id.clone());
    let to_entry = |r: Recommendation| {
        reg.get(&r.model_id).map(|d| CatalogEntry {
            unverified: d.trust_level == TrustLevel::Community,
            descriptor: d.clone(),
            recommendation: r,
        })
    };
    let mut top = None;
    let mut others = Vec::new();
    // Models BURO's engine cannot run (no GGUF in the catalog) are not offered.
    for r in recs.into_iter().filter(|r| {
        !r.reasons
            .contains(&buro_recommendation::ReasonCode::RuntimeUnavailable)
    }) {
        if Some(&r.model_id) == top_id.as_ref() && top.is_none() {
            top = to_entry(r);
        } else if let Some(e) = to_entry(r) {
            others.push(e);
        }
    }
    Ok(RecommendationsView {
        capability,
        top,
        others,
        free_disk,
    })
}

#[tauri::command]
pub async fn start_model_download(
    app: AppHandle,
    state: State<'_, AppState>,
    model_ref: String,
    model_id: Option<String>,
) -> CmdResult<DownloadState> {
    start_download(&app, &state, model_ref, model_id).await
}

/// Queues the installation of one model reference
/// (`llamacpp:<model>/<variant>`, `sdcpp:…` or `whisper:…`). Progress is broadcast as `buro://download`;
/// when an image model completes, waiting image requests are resumed.
pub async fn start_download(
    app: &AppHandle,
    state: &AppState,
    model_ref: String,
    model_id: Option<String>,
) -> CmdResult<DownloadState> {
    let model_ref = model_ref.trim().to_string();
    if model_ref.is_empty()
        || model_ref.len() > 200
        || model_ref
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(CommandError::invalid("Referência de modelo inválida."));
    }

    let is_image = crate::image::parse_sd_ref(&model_ref).is_some();
    let is_speech = crate::speech::parse_whisper_ref(&model_ref).is_some();
    let is_llama = buro_llama::parse_ref(&model_ref).is_some();
    let (puller, size_hint, free_disk): (Arc<dyn Puller>, Option<u64>, Option<u64>) = if is_llama {
        let catalog_size = {
            let reg = state
                .registry
                .read()
                .map_err(|_| CommandError::internal("registry lock"))?;
            reg.match_install_ref(&model_ref)
                .and_then(|(_, v)| v.runtime_refs.hugging_face.as_ref())
                .map(|hf| hf.total_size())
        }
        .ok_or_else(|| {
            CommandError::new(
                "model_not_found",
                format!("O modelo {model_ref} não está no catálogo."),
            )
        })?;
        let package = state.llama_package();
        let runtime_installed = state.llamacpp.runtime_installed();
        if package.is_none() && !runtime_installed {
            return Err(CommandError::new(
                "unsupported",
                "Ainda não há motor de conversa para esta plataforma.",
            ));
        }
        let runtime_size = if runtime_installed {
            0
        } else {
            package.map(|p| p.download_size()).unwrap_or(0)
        };
        let puller: Arc<dyn Puller> = Arc::new(buro_llama::LlamaPuller {
            engine: state.llamacpp.clone(),
            package,
        });
        (
            puller,
            Some(catalog_size + runtime_size),
            state.free_disk_at(state.llamacpp.root()).await,
        )
    } else if crate::tts::parse_piper_ref(&model_ref).is_some() {
        let catalog_size = {
            let reg = state
                .registry
                .read()
                .map_err(|_| CommandError::internal("registry lock"))?;
            reg.match_install_ref(&model_ref)
                .map(|(_, v)| v.download_size)
        }
        .ok_or_else(|| {
            CommandError::new(
                "model_not_found",
                format!("A voz {model_ref} não está no catálogo."),
            )
        })?;
        let asset = crate::tts::runtime_asset();
        let runtime_size = if state.tts.runtime_installed() {
            0
        } else {
            asset.map(|a| a.size).unwrap_or(0)
        };
        let puller: Arc<dyn Puller> = Arc::new(crate::tts::TtsPuller {
            engine: state.tts.clone(),
            registry: state.registry.clone(),
            asset,
        });
        (
            puller,
            Some(catalog_size + runtime_size),
            state.free_disk_at(&state.paths.data_dir).await,
        )
    } else if is_speech {
        let catalog_size = {
            let reg = state
                .registry
                .read()
                .map_err(|_| CommandError::internal("registry lock"))?;
            reg.match_install_ref(&model_ref)
                .map(|(_, v)| v.download_size)
        }
        .ok_or_else(|| {
            CommandError::new(
                "model_not_found",
                format!("O modelo {model_ref} não está no catálogo."),
            )
        })?;
        let asset = crate::speech::runtime_asset();
        let runtime_size = if state.speech.runtime_installed() {
            0
        } else {
            asset.map(|a| a.size).unwrap_or(0)
        };
        let puller: Arc<dyn Puller> = Arc::new(crate::speech::SpeechPuller {
            engine: state.speech.clone(),
            registry: state.registry.clone(),
            asset,
        });
        (
            puller,
            Some(catalog_size + runtime_size),
            state.free_disk_at(&state.paths.data_dir).await,
        )
    } else if is_image {
        let catalog_size = {
            let reg = state
                .registry
                .read()
                .map_err(|_| CommandError::internal("registry lock"))?;
            reg.match_install_ref(&model_ref)
                .map(|(_, v)| v.download_size)
        }
        .ok_or_else(|| {
            CommandError::new(
                "model_not_found",
                format!("O modelo {model_ref} não está no catálogo."),
            )
        })?;
        let profile = state.cached_hardware();
        let asset = crate::image::runtime_asset(profile.as_ref());
        let runtime_installed = state.image.runtime_installed();
        if asset.is_none() && !runtime_installed {
            return Err(CommandError::new(
                "unsupported",
                "Ainda não há motor de imagens para esta plataforma.",
            ));
        }
        let runtime_size = if runtime_installed {
            0
        } else {
            asset.map(|a| a.size).unwrap_or(0)
        };
        let puller: Arc<dyn Puller> = Arc::new(crate::image::ImagePuller {
            engine: state.image.clone(),
            registry: state.registry.clone(),
            asset,
        });
        (
            puller,
            Some(catalog_size + runtime_size),
            state.free_disk_at(&state.paths.data_dir).await,
        )
    } else {
        // Chat models run only on BURO's engine (`llamacpp:` references).
        return Err(CommandError::new(
            "unsupported",
            format!("O modelo {model_ref} não está disponível para o motor de IA do BURO."),
        ));
    };

    let sink_app = app.clone();
    let sink: UpdateSink = Arc::new(move |s: &DownloadState| {
        if let Err(e) = sink_app.emit(DOWNLOAD_EVENT, s) {
            tracing::warn!(error = %e, "failed to emit download event");
        }
        if s.status == DownloadStatus::Completed {
            use tauri::Manager;
            // The resume worker picks this up (see `resume::worker`).
            let _ = sink_app
                .state::<AppState>()
                .installed_tx
                .send(s.model_ref.clone());
        }
    });
    let st = state.downloads.start(
        puller,
        DownloadRequest {
            model_ref: model_ref.clone(),
            model_id,
            size_hint,
            free_disk,
        },
        sink,
    )?;
    if let Ok(store) = state.store() {
        let _ = store.audit("user", "model.download", Some(&model_ref), "allowed", None);
    }
    Ok(st)
}

#[tauri::command]
pub fn cancel_download(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.downloads.cancel(&id)?;
    Ok(())
}

#[tauri::command]
pub fn list_downloads(state: State<'_, AppState>) -> CmdResult<Vec<DownloadState>> {
    Ok(state.downloads.list())
}

#[tauri::command]
pub fn clear_finished_downloads(state: State<'_, AppState>) -> CmdResult<()> {
    state.downloads.clear_finished();
    Ok(())
}

#[tauri::command]
pub async fn delete_model(
    state: State<'_, AppState>,
    runtime: RuntimeKind,
    name: String,
) -> CmdResult<()> {
    if runtime == RuntimeKind::Piper {
        let (m, v) = crate::tts::parse_piper_ref(&name)
            .ok_or_else(|| CommandError::invalid("Referência de modelo inválida."))?;
        state.tts.remove_voice(&m, &v)?;
    } else if runtime == RuntimeKind::WhisperCpp {
        let (m, v) = crate::speech::parse_whisper_ref(&name)
            .ok_or_else(|| CommandError::invalid("Referência de modelo inválida."))?;
        state.speech.remove_model(&m, &v)?;
    } else if runtime == RuntimeKind::SdCpp {
        let (m, v) = crate::image::parse_sd_ref(&name)
            .ok_or_else(|| CommandError::invalid("Referência de modelo inválida."))?;
        state.image.remove_model(&m, &v)?;
    } else {
        state.adapter(runtime)?.delete_model(&name).await?;
    }
    // Forget the selection if the user removed the chosen model.
    let mut s = state.settings()?;
    if s.role_models.all().any(|m| *m == name) {
        s.role_models.forget(&name);
        state.save_settings(&s)?;
    }
    if s.chat_model.as_deref() == Some(name.as_str()) {
        s.chat_model = None;
        state.save_settings(&s)?;
    }
    if s.speech_model.as_deref() == Some(name.as_str()) {
        s.speech_model = None;
        state.save_settings(&s)?;
    }
    if s.image_model.as_deref() == Some(name.as_str()) {
        s.image_model = None;
        state.save_settings(&s)?;
    }
    state
        .store()?
        .audit("user", "model.delete", Some(&name), "allowed", None)?;
    Ok(())
}

/// Chat model in memory (BURO's engine runs one at a time).
pub async fn loaded_text_models(state: &AppState) -> Vec<LoadedModel> {
    use buro_runtime::RuntimeAdapter;
    state.llamacpp.loaded_models().await.unwrap_or_default()
}

#[tauri::command]
pub async fn get_loaded_models(state: State<'_, AppState>) -> CmdResult<Vec<LoadedModel>> {
    Ok(loaded_text_models(&state).await)
}

#[tauri::command]
pub async fn unload_model(state: State<'_, AppState>, name: String) -> CmdResult<()> {
    Ok(buro_runtime::RuntimeAdapter::unload_model(state.llamacpp.as_ref(), &name).await?)
}
