//! Voice input: installs whisper.cpp + a speech model on first use and
//! transcribes microphone recordings locally.

use crate::error::{CmdResult, CommandError};
use crate::settings::{valid_speech_language, AppSettings};
use crate::state::{AppState, RuntimeModel};
use async_trait::async_trait;
use buro_conversations::Message;
use buro_core::{Capability, RuntimeKind};
use buro_model_manager::{DownloadState, Puller};
use buro_model_registry::{ModelRegistry, WhisperRef, WHISPER_REF_PREFIX};
use buro_recommendation::{recommend, top_pick, Preferences, RecommendationInput};
use buro_runtime::{ChatMessage, ChatRequest, ChatRole};
use buro_runtime::{InstalledModel, PullProgress, RuntimeError, RuntimeResult};
use buro_speech::{accept_correction, select_asset, WhisperAsset, WhisperEngine};
use serde::Serialize;
use std::sync::{Arc, RwLock};
use tauri::{AppHandle, State};
use tokio_util::sync::CancellationToken;

/// Largest recording accepted (≈ 25 min of 16 kHz mono PCM16).
const MAX_WAV_BYTES: usize = 48 * 1024 * 1024;
/// Longest transcript the model corrects (longer ones keep the table's fix).
const MAX_FIX_CHARS: usize = 1500;
/// Longest transcript kept with an audio attachment for the person to read.
const MAX_SHOWN_TRANSCRIPT_CHARS: usize = 50_000;
const FIX_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const FIX_PROMPT: &str = "Você corrige transcrições de voz em português. Corrija SOMENTE nomes \
técnicos escritos errado, por exemplo: Claude, Claude Code, BURO, BURO IA, API, LLM, LLMs, ChatGPT, \
Ollama, skill, plugin, limitações. Não mude mais nada: mantenha as outras palavras, a pontuação e a \
ordem, não responda ao texto e não traduza. Responda só com o texto corrigido.";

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
        if !self.engine.runtime_installed() {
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
        if !self.speech.runtime_installed() {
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
    /// A whisper build exists for this platform or one is on PATH.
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
        text_runtime: None,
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
    status(&state).await
}

/// A speech model is installed and ready to transcribe.
pub fn is_ready(state: &AppState) -> bool {
    chosen_model(state).is_some()
}

/// A whisper build exists for this platform or one is installed.
pub fn is_supported(state: &AppState) -> bool {
    runtime_asset().is_some() || state.speech.runtime_installed()
}

/// What installing speech recognition takes: the recommended model's
/// reference, name and download size (with the engine, when missing).
pub async fn install_offer(state: &AppState) -> Option<(String, String, u64)> {
    let (reference, name, size) = recommended(state).await?;
    let runtime = if state.speech.runtime_installed() {
        0
    } else {
        runtime_asset().map(|a| a.size).unwrap_or(0)
    };
    Some((reference, name, size + runtime))
}

async fn status(state: &AppState) -> CmdResult<SpeechStatus> {
    let installed_ref = chosen_model(state);
    let rec = recommended(state).await;
    Ok(SpeechStatus {
        supported: is_supported(state),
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
    if runtime_asset().is_none() && !state.speech.runtime_installed() {
        return Err(CommandError::new(
            "unsupported",
            "Não há motor de voz pronto para este sistema. No macOS, instale com: brew install whisper-cpp",
        ));
    }
    let (reference, _, _) = recommended(&state)
        .await
        .ok_or_else(|| CommandError::new("no_model", "Nenhum modelo de voz compatível."))?;
    let model_id = parse_whisper_ref(&reference).map(|(m, _)| m);
    let d = crate::commands::models::start_download(&app, &state, reference, model_id).await?;
    Ok(Some(d))
}

/// The language set in Configurações → Áudio; `None` means auto-detect.
fn setting_language(settings: &AppSettings) -> Option<String> {
    let l = settings.speech_language.as_str();
    (valid_speech_language(l) && l != "auto").then(|| l.to_string())
}

/// The loaded local chat model fixes technical names in `text`, when the
/// person turned it on. Never loads a model, never calls the cloud; any
/// failure, or a correction that changed more than names, keeps `text`.
async fn fix_with_model(state: &AppState, settings: &AppSettings, text: String) -> String {
    if !settings.speech_fix_names || text.trim().is_empty() || text.chars().count() > MAX_FIX_CHARS
    {
        return text;
    }
    let installed = state.installed_models().await;
    let Some(model) =
        crate::commands::chat::resolve_model(state, Capability::Chat, settings, None, &installed)
    else {
        return text;
    };
    if model.runtime != RuntimeKind::LlamaCpp {
        return text;
    }
    let Ok(adapter) = state.adapter(model.runtime) else {
        return text;
    };
    let (num_ctx, num_gpu) =
        crate::commands::chat::aux_options(state, settings, &model.model.name).await;
    let serving = state.llamacpp.loading_model().is_none()
        && state
            .llamacpp
            .is_serving(&model.model.name, num_gpu, num_ctx)
            .await;
    if !serving {
        tracing::info!("transcript name fix skipped: model not loaded");
        return text;
    }
    let mut req = ChatRequest {
        model: model.model.name.clone(),
        messages: vec![
            ChatMessage {
                role: ChatRole::System,
                content: FIX_PROMPT.into(),
            },
            ChatMessage {
                role: ChatRole::User,
                content: text.clone(),
            },
        ],
        temperature: Some(0.0),
        num_ctx,
        think: Some(false),
        images: Vec::new(),
        num_gpu,
        effort: None,
        sampling: Default::default(),
    };
    let run = |r: ChatRequest| {
        let adapter = adapter.clone();
        async move {
            tokio::time::timeout(
                FIX_TIMEOUT,
                adapter.chat_stream(r, &|_| {}, CancellationToken::new()),
            )
            .await
        }
    };
    let mut out = run(req.clone()).await;
    if matches!(&out, Ok(Err(RuntimeError::Remote(m))) if m.contains("think")) {
        req.think = None;
        out = run(req).await;
    }
    let fixed = match out {
        Ok(Ok(o)) => crate::commands::chat::strip_thinking(&o.content),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "transcript name fix failed");
            return text;
        }
        Err(_) => {
            tracing::warn!("transcript name fix timed out");
            return text;
        }
    };
    let fixed = fixed.trim().trim_matches('"').trim().to_string();
    if accept_correction(&text, &fixed) {
        tracing::info!(changed = fixed != text, "transcript name fix applied");
        fixed
    } else {
        tracing::info!("transcript name fix refused: it changed more than names");
        text
    }
}

/// Transcribes an audio file (WAV/MP3/FLAC/OGG) with the local model, in
/// the language set in Configurações → Áudio (the phone, attachments).
pub async fn transcribe_path(state: &AppState, path: &std::path::Path) -> CmdResult<String> {
    let reference = chosen_model(state).ok_or_else(|| {
        CommandError::new("no_model", "O sistema de voz ainda não está instalado.")
    })?;
    let (model_id, variant_id, _, w) = resolve(&state.registry, &reference)?;
    let model = state.speech.model_path(&model_id, &variant_id, &w.file)?;
    let settings = state.settings()?;
    let language = setting_language(&settings);
    let text = state
        .speech
        .transcribe(&model, path, language.as_deref(), &CancellationToken::new())
        .await?;
    Ok(fix_with_model(state, &settings, text).await)
}

/// An audio file for one use, deleted even when the work is abandoned.
pub(crate) struct TempAudio(std::path::PathBuf);

impl TempAudio {
    pub(crate) fn new(state: &AppState, extension: &str) -> std::io::Result<Self> {
        let dir = state.paths.data_dir.join("tmp");
        std::fs::create_dir_all(&dir)?;
        Ok(Self(
            dir.join(format!("{}.{extension}", uuid::Uuid::new_v4())),
        ))
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempAudio {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The speech models other programs may use, the person's choice first.
pub(crate) fn model_refs(state: &AppState) -> Vec<String> {
    let mut out: Vec<String> = state
        .installed_speech_models()
        .into_iter()
        .map(|m| m.model.name)
        .collect();
    if let Some(chosen) = state.settings().ok().and_then(|s| s.speech_model) {
        out.sort_by_key(|r| *r != chosen);
    }
    out
}

/// Transcribes a recording sent by another program. No chat model corrects
/// it: it could take the video memory from the one in use.
pub(crate) async fn transcribe_bytes(
    state: &AppState,
    reference: &str,
    (bytes, extension): (&[u8], &str),
    language: Option<&str>,
    hint: Option<&str>,
) -> CmdResult<String> {
    let (model_id, variant_id, _, w) = resolve(&state.registry, reference)?;
    let model = state.speech.model_path(&model_id, &variant_id, &w.file)?;
    let file = TempAudio::new(state, extension)?;
    tokio::fs::write(file.path(), bytes).await?;
    Ok(state
        .speech
        .transcribe_hinted(
            &model,
            file.path(),
            language,
            hint,
            &CancellationToken::new(),
        )
        .await?)
}

/// Keeps the transcript of the `index`-th of `count` attachments of a user
/// message in its meta, so the person can read what the model was given.
/// Returns the updated message (for the screen), or `None` when unchanged.
pub fn record_transcript(
    state: &AppState,
    conversation_id: &str,
    message_id: &str,
    (index, count): (usize, usize),
    text: &str,
) -> Option<Message> {
    let store = state.store().ok()?;
    let message = store.get_message(conversation_id, message_id).ok()?;
    let mut meta = message.meta?;
    if meta.get("type").and_then(|t| t.as_str()) != Some("attachments") {
        return None;
    }
    let items = meta.get_mut("items")?.as_array_mut()?;
    // Items and files are stored in the same order; a mismatch is left alone.
    if items.len() != count {
        return None;
    }
    let mut shown: String = text.chars().take(MAX_SHOWN_TRANSCRIPT_CHARS).collect();
    if text.chars().count() > MAX_SHOWN_TRANSCRIPT_CHARS {
        shown.push('…');
    }
    items
        .get_mut(index)?
        .as_object_mut()?
        .insert("transcript".into(), serde_json::Value::String(shown));
    store.set_message_meta(message_id, &meta).ok()?;
    store.get_message(conversation_id, message_id).ok()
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
    let settings = state.settings()?;
    // The screen's language; without one, the language set in Áudio.
    let language = language
        .filter(|l| l.len() <= 5 && l.chars().all(|c| c.is_ascii_alphabetic()))
        .map(|l| l.to_ascii_lowercase())
        .or_else(|| setting_language(&settings));
    let tmp = state.paths.data_dir.join("tmp");
    std::fs::create_dir_all(&tmp)?;
    let wav = tmp.join(format!("{}.wav", uuid::Uuid::new_v4()));
    std::fs::write(&wav, &bytes)?;
    let model = state.speech.model_path(&model_id, &variant_id, &w.file)?;
    let started = std::time::Instant::now();
    let res = state
        .speech
        .transcribe(&model, &wav, language.as_deref(), &CancellationToken::new())
        .await;
    let _ = std::fs::remove_file(&wav);
    let text = fix_with_model(&state, &settings, res?).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_language_auto_means_detect() {
        let mut s = AppSettings::default();
        assert_eq!(setting_language(&s).as_deref(), Some("pt"));
        s.speech_language = "auto".into();
        assert_eq!(setting_language(&s), None);
        s.speech_language = "EN-us".into();
        assert_eq!(setting_language(&s), None);
    }
}
