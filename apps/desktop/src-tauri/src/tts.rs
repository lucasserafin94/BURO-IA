//! Voice output: natural local voices (Piper). "Me mande um áudio" answers
//! with an audio message; "Ouvir" can use this voice instead of the
//! system's. The voice installs on first use like any model.

use crate::error::{CmdResult, CommandError};
use crate::speech::TempAudio;
use crate::state::{AppState, RuntimeModel};
use async_trait::async_trait;
use buro_core::{Capability, RuntimeKind};
use buro_model_manager::Puller;
use buro_model_registry::{ModelRegistry, PiperRef, PIPER_REF_PREFIX};
use buro_recommendation::{recommend, top_pick, Preferences, RecommendationInput};
use buro_runtime::{InstalledModel, PullProgress, RuntimeError, RuntimeResult};
use buro_speech::{select_piper_asset, speakable, PiperAsset, PiperEngine};
use serde::Serialize;
use std::sync::{Arc, RwLock};
use tauri::State;
use tokio_util::sync::CancellationToken;

pub fn parse_piper_ref(reference: &str) -> Option<(String, String)> {
    let rest = reference.strip_prefix(PIPER_REF_PREFIX)?;
    let (m, v) = rest.split_once('/')?;
    (!m.is_empty() && !v.is_empty()).then(|| (m.to_string(), v.to_string()))
}

pub fn runtime_asset() -> Option<PiperAsset> {
    select_piper_asset(std::env::consts::OS, std::env::consts::ARCH)
}

fn resolve(
    registry: &RwLock<ModelRegistry>,
    reference: &str,
) -> RuntimeResult<(String, String, PiperRef)> {
    let reg = registry
        .read()
        .map_err(|_| RuntimeError::Remote("registry lock".into()))?;
    let (m, v) = reg
        .match_install_ref(reference)
        .ok_or_else(|| RuntimeError::ModelNotFound(reference.to_string()))?;
    let p = v
        .runtime_refs
        .piper
        .clone()
        .ok_or(RuntimeError::Unsupported("modelo sem voz"))?;
    Ok((m.id.clone(), v.id.clone(), p))
}

pub struct TtsPuller {
    pub engine: Arc<PiperEngine>,
    pub registry: Arc<RwLock<ModelRegistry>>,
    pub asset: Option<PiperAsset>,
}

#[async_trait]
impl Puller for TtsPuller {
    async fn pull(
        &self,
        reference: &str,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<()> {
        let (model_id, variant_id, spec) = resolve(&self.registry, reference)?;
        if !self.engine.runtime_installed() {
            let asset = self.asset.ok_or(RuntimeError::Unsupported(
                "não há voz natural para esta plataforma",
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
            .install_voice(&model_id, &variant_id, &spec, on_progress, &cancel)
            .await
    }
}

impl AppState {
    /// Voices present and verified, named by install reference.
    pub fn installed_tts_models(&self) -> Vec<RuntimeModel> {
        if !self.tts.runtime_installed() {
            return Vec::new();
        }
        let Ok(reg) = self.registry.read() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for m in reg.models() {
            for v in &m.variants {
                let (Some(p), Some(r)) = (&v.runtime_refs.piper, v.install_ref(&m.id)) else {
                    continue;
                };
                if self.tts.voice_installed(&m.id, &v.id, p) {
                    out.push(RuntimeModel {
                        runtime: RuntimeKind::Piper,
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

    /// The voice to speak with: the person's choice when installed, else
    /// the first installed one.
    fn voice(&self) -> Option<(String, String, PiperRef)> {
        let installed = self.installed_tts_models();
        let preferred = self.settings().ok().and_then(|s| s.tts_voice);
        let name = preferred
            .filter(|p| installed.iter().any(|m| &m.model.name == p))
            .or_else(|| installed.first().map(|m| m.model.name.clone()))?;
        resolve(&self.registry, &name).ok()
    }
}

/// Speaks `text` with the natural voice into a WAV kept with the
/// conversation's files. Returns the asset id.
pub async fn synthesize_to_asset(
    state: &AppState,
    conversation_id: &str,
    message_id: Option<&str>,
    text: &str,
) -> CmdResult<String> {
    let (model_id, variant_id, spec) = state.voice().ok_or_else(|| {
        CommandError::new("not_installed", "A voz natural ainda não está instalada.")
    })?;
    let spoken = speakable(text);
    if spoken.is_empty() {
        return Err(CommandError::invalid("Não há texto para falar."));
    }
    let out = state
        .paths
        .data_dir
        .join("assets")
        .join(conversation_id)
        .join(format!("voz-{}.wav", uuid::Uuid::new_v4().simple()));
    state
        .tts
        .synthesize(&model_id, &variant_id, &spec, &spoken, 1.0, &out)
        .await?;
    let asset = state.store()?.add_asset(
        conversation_id,
        message_id,
        "audio",
        &out.display().to_string(),
    )?;
    Ok(asset.id)
}

/// The voices other programs may use, the person's choice first.
pub(crate) fn voice_refs(state: &AppState) -> Vec<String> {
    let mut out: Vec<String> = state
        .installed_tts_models()
        .into_iter()
        .map(|m| m.model.name)
        .collect();
    if let Some(chosen) = state.settings().ok().and_then(|s| s.tts_voice) {
        out.sort_by_key(|r| *r != chosen);
    }
    out
}

/// Speaks `text` for another program: the WAV's bytes, nothing kept.
pub(crate) async fn synthesize_bytes(
    state: &AppState,
    reference: &str,
    text: &str,
    speed: f64,
) -> CmdResult<Vec<u8>> {
    let (model_id, variant_id, spec) = resolve(&state.registry, reference)?;
    let spoken = speakable(text);
    if spoken.is_empty() {
        return Err(CommandError::invalid("Não há texto para falar."));
    }
    let out = TempAudio::new(state, "wav")?;
    state
        .tts
        .synthesize(&model_id, &variant_id, &spec, &spoken, speed, out.path())
        .await?;
    Ok(tokio::fs::read(out.path()).await?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TtsStatus {
    /// A Piper build exists for this platform.
    pub supported: bool,
    pub ready: bool,
    pub recommended_ref: Option<String>,
    pub recommended_name: Option<String>,
    pub recommended_size: Option<u64>,
}

/// The recommended voice: install reference, name and voice size.
async fn recommended(state: &AppState) -> CmdResult<Option<(Option<String>, String, u64)>> {
    let hw = state.hardware(false).await.ok();
    let reg = state
        .registry
        .read()
        .map_err(|_| CommandError::internal("registry lock"))?;
    Ok(hw.and_then(|hw| {
        let recs = recommend(&RecommendationInput {
            hardware: &hw,
            capability: Capability::TextToSpeech,
            models: reg.models(),
            installed: &[],
            free_disk: None,
            available_runtimes: None,
            text_runtime: None,
            preferences: Preferences::default(),
        });
        top_pick(&recs).map(|r| (r.install_ref.clone(), r.model_name.clone(), r.download_size))
    }))
}

fn runtime_size(state: &AppState) -> u64 {
    if state.tts.runtime_installed() {
        0
    } else {
        runtime_asset().map(|a| a.size).unwrap_or(0)
    }
}

/// The natural voice is installed.
pub fn is_ready(state: &AppState) -> bool {
    state.voice().is_some()
}

/// A Piper build exists for this platform or one is installed.
pub fn is_supported(state: &AppState) -> bool {
    runtime_asset().is_some() || state.tts.runtime_installed()
}

/// What installing the natural voice takes: reference, name and size
/// (with the engine, when missing).
pub async fn install_offer(state: &AppState) -> Option<(String, String, u64)> {
    let (reference, name, size) = recommended(state).await.ok().flatten()?;
    Some((reference?, name, size + runtime_size(state)))
}

#[tauri::command]
pub async fn tts_status(state: State<'_, AppState>) -> CmdResult<TtsStatus> {
    let ready = state.voice().is_some();
    let rec = recommended(&state).await?;
    let runtime_size = runtime_size(&state);
    Ok(TtsStatus {
        supported: is_supported(&state),
        ready,
        recommended_ref: rec.as_ref().and_then(|r| r.0.clone()),
        recommended_name: rec.as_ref().map(|r| r.1.clone()),
        recommended_size: rec.map(|r| r.2 + runtime_size),
    })
}

/// "Ouvir" with the natural voice: speaks a message of the conversation.
#[tauri::command]
pub async fn speak_message(
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
) -> CmdResult<String> {
    let message = state.store()?.get_message(&conversation_id, &message_id)?;
    synthesize_to_asset(
        &state,
        &conversation_id,
        Some(&message_id),
        &message.content,
    )
    .await
}
