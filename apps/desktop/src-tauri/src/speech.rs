//! Voice input: installs whisper.cpp + a speech model on first use and
//! transcribes microphone recordings locally.

use crate::error::{CmdResult, CommandError};
use crate::state::{AppState, RuntimeModel};
use async_trait::async_trait;
use buro_core::{Capability, RuntimeKind};
use buro_model_manager::{DownloadState, Puller};
use buro_model_registry::{ModelRegistry, WhisperRef, WHISPER_REF_PREFIX};
use buro_recommendation::{recommend, top_pick, Preferences, RecommendationInput};
use buro_runtime::{InstalledModel, PullProgress, RuntimeError, RuntimeResult};
use buro_speech::{select_asset, WhisperAsset, WhisperEngine};
use serde::Serialize;
use std::sync::{Arc, RwLock};
use tauri::{AppHandle, State};
use tokio_util::sync::CancellationToken;

/// Largest recording accepted (≈ 25 min of 16 kHz mono PCM16).
const MAX_WAV_BYTES: usize = 48 * 1024 * 1024;

pub fn parse_whisper_ref(reference: &str) -> Option<(String, String)> {
    let rest = reference.strip_prefix(WHISPER_REF_PREFIX)?;
    let (m, v) = rest.split_once('/')?;
    (!m.is_empty() && !v.is_empty()).then(|| (m.to_string(), v.to_string()))
}

pub fn runtime_asset() -> Option<WhisperAsset> {
    select_asset(std::env::consts::OS, std::env::consts::ARCH)
}

fn resolve(
    registry: &RwLock<ModelRegistry>,
    reference: &str,
) -> RuntimeResult<(String, String, String, WhisperRef)> {
    let reg = registry
        .read()
        .map_err(|_| RuntimeError::Remote("registry lock".into()))?;
    let (m, v) = reg
        .match_install_ref(reference)
        .ok_or_else(|| RuntimeError::ModelNotFound(reference.to_string()))?;
    let w = v
        .runtime_refs
        .whisper_cpp
        .clone()
        .ok_or(RuntimeError::Unsupported("modelo sem arquivo de voz"))?;
    Ok((m.id.clone(), v.id.clone(), m.name.clone(), w))
}

pub struct SpeechPuller {
    pub engine: Arc<WhisperEngine>,
    pub registry: Arc<RwLock<ModelRegistry>>,
    pub asset: Option<WhisperAsset>,
    /// Absolute whisper-cli chosen by the user, if any.
    pub configured_binary: Option<std::path::PathBuf>,
}

fn configured_binary(state: &AppState) -> Option<std::path::PathBuf> {
    let raw = state.settings().ok()?.whisper_binary?;
    let raw = raw.trim();
    if raw.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(raw))
    }
}

#[async_trait]
impl Puller for SpeechPuller {
    async fn pull(
        &self,
        reference: &str,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<()> {
        let (model_id, variant_id, _, w) = resolve(&self.registry, reference)?;
        if self
            .engine
            .resolve_binary(self.configured_binary.as_deref())
            .is_err()
        {
            let asset = self.asset.ok_or(RuntimeError::Unsupported(
                "não há motor de voz pronto para esta plataforma (instale o whisper-cpp)",
            ))?;
            let progress = |done: u64, total: u64| {
                on_progress(PullProgress {
                    status: "pulling runtime".into(),
                    digest: Some("runtime".into()),
                    total: Some(total),
                    completed: Some(done),
                })
            };
            self.engine
                .install_runtime(asset, &progress, &cancel)
                .await?;
        }
        self.engine
            .install_model(&model_id, &variant_id, &w.file, on_progress, &cancel)
            .await
    }
}

impl AppState {
    /// Speech models present and verified, named by install reference.
    pub fn installed_speech_models(&self) -> Vec<RuntimeModel> {
        if self
            .speech
            .resolve_binary(configured_binary(self).as_deref())
            .is_err()
        {
            return Vec::new();
        }
        let Ok(reg) = self.registry.read() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for m in reg.models() {
            for v in &m.variants {
                let (Some(w), Some(r)) = (&v.runtime_refs.whisper_cpp, v.install_ref(&m.id)) else {
                    continue;
                };
                if self.speech.model_installed(&m.id, &v.id, &w.file) {
                    out.push(RuntimeModel {
                        runtime: RuntimeKind::WhisperCpp,
                        model: InstalledModel {
                            name: r,
                            size: v.download_size,
                            digest: None,
                            family: Some(m.family.clone()),
                            parameter_size: None,
                            quantization: Some(v.quantization.clone()),
                            modified_at: None,
                        },
                    });
                }
            }
        }
        out
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechStatus {
    /// A whisper build exists for this platform, or the user pointed at one.
    pub supported: bool,
    pub ready: bool,
    pub installed_ref: Option<String>,
    pub recommended_ref: Option<String>,
    pub recommended_name: Option<String>,
    pub recommended_size: Option<u64>,
}

async fn recommended(state: &AppState) -> Option<(String, String, u64)> {
    let hw = state.hardware(false).await.ok()?;
    let reg = state.registry.read().ok()?;
    let recs = recommend(&RecommendationInput {
        hardware: &hw,
        capability: Capability::SpeechToText,
        models: reg.models(),
        installed: &[],
        free_disk: None,
        available_runtimes: None,
        preferences: Preferences::default(),
    });
    let top = top_pick(&recs)?;
    Some((
        top.install_ref.clone()?,
        top.model_name.clone(),
        top.download_size,
    ))
}

fn chosen_model(state: &AppState) -> Option<String> {
    let installed: Vec<String> = state
        .installed_speech_models()
        .into_iter()
        .map(|m| m.model.name)
        .collect();
    let pref = state.settings().ok().and_then(|s| s.speech_model);
    pref.filter(|p| installed.contains(p))
        .or_else(|| installed.into_iter().next())
}

#[tauri::command]
pub async fn get_speech_status(state: State<'_, AppState>) -> CmdResult<SpeechStatus> {
    let installed_ref = chosen_model(&state);
    let rec = recommended(&state).await;
    let have_binary = state
        .speech
        .resolve_binary(configured_binary(&state).as_deref())
        .is_ok();
    Ok(SpeechStatus {
        supported: runtime_asset().is_some() || have_binary,
        ready: installed_ref.is_some(),
        installed_ref,
        recommended_ref: rec.as_ref().map(|r| r.0.clone()),
        recommended_name: rec.as_ref().map(|r| r.1.clone()),
        recommended_size: rec.map(|r| r.2),
    })
}

/// Starts installing the recommended speech model (and the runtime) if
/// nothing is installed yet. Returns the download, or `None` when ready.
#[tauri::command]
pub async fn prepare_speech(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Option<DownloadState>> {
    if chosen_model(&state).is_some() {
        return Ok(None);
    }
    if runtime_asset().is_none()
        && state
            .speech
            .resolve_binary(configured_binary(&state).as_deref())
            .is_err()
    {
        return Err(CommandError::new(
            "unsupported",
            "Não há motor de voz pronto para este sistema. Informe o caminho absoluto do whisper-cli nas configurações de áudio.",
        ));
    }
    let (reference, _, _) = recommended(&state)
        .await
        .ok_or_else(|| CommandError::new("no_model", "Nenhum modelo de voz compatível."))?;
    let model_id = parse_whisper_ref(&reference).map(|(m, _)| m);
    let d = crate::commands::models::start_download(&app, &state, reference, model_id).await?;
    Ok(Some(d))
}

/// Transcribes an audio file (WAV/MP3/FLAC/OGG) with the local model.
pub async fn transcribe_path(state: &AppState, path: &std::path::Path) -> CmdResult<String> {
    let reference = chosen_model(state).ok_or_else(|| {
        CommandError::new("no_model", "O sistema de voz ainda não está instalado.")
    })?;
    let (model_id, variant_id, _, w) = resolve(&state.registry, &reference)?;
    let model = state.speech.model_path(&model_id, &variant_id, &w.file)?;
    Ok(state
        .speech
        .transcribe(
            &model,
            path,
            None,
            &CancellationToken::new(),
            configured_binary(state).as_deref(),
        )
        .await?)
}

/// Transcribes a 16 kHz mono WAV recording (base64) with the local model.
#[tauri::command]
pub async fn transcribe_audio(
    state: State<'_, AppState>,
    wav_base64: String,
    language: Option<String>,
) -> CmdResult<String> {
    use base64::Engine;
    let reference = chosen_model(&state).ok_or_else(|| {
        CommandError::new("no_model", "O sistema de voz ainda não está instalado.")
    })?;
    let (model_id, variant_id, _, w) = resolve(&state.registry, &reference)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(wav_base64.as_bytes())
        .map_err(|_| CommandError::invalid("Áudio inválido."))?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(CommandError::invalid("O áudio precisa estar em WAV."));
    }
    if bytes.len() > MAX_WAV_BYTES {
        return Err(CommandError::invalid("Gravação longa demais."));
    }
    let language = language
        .filter(|l| l.len() <= 5 && l.chars().all(|c| c.is_ascii_alphabetic()))
        .map(|l| l.to_ascii_lowercase());
    let tmp = state.paths.data_dir.join("tmp");
    std::fs::create_dir_all(&tmp)?;
    let wav = tmp.join(format!("{}.wav", uuid::Uuid::new_v4()));
    std::fs::write(&wav, &bytes)?;
    let model = state.speech.model_path(&model_id, &variant_id, &w.file)?;
    let started = std::time::Instant::now();
    let res = state
        .speech
        .transcribe(
            &model,
            &wav,
            language.as_deref(),
            &CancellationToken::new(),
            configured_binary(&state).as_deref(),
        )
        .await;
    let _ = std::fs::remove_file(&wav);
    let text = res?;
    tracing::info!(
        ms = started.elapsed().as_millis() as u64,
        chars = text.len(),
        "transcribed recording"
    );
    if let Ok(store) = state.store() {
        let _ = store.audit(
            "user",
            "microphone",
            None,
            "allowed",
            Some("transcrição local"),
        );
    }
    Ok(text)
}
