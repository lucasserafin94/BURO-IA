//! Image generation orchestration: installing image models through the
//! download queue, resuming requests that were waiting for a model, and
//! running a generation end to end (prompt crafting → VRAM hand-off →
//! stable-diffusion.cpp → asset store → chat message).

use crate::commands::chat::{resolve_model, ChatEvent};
use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use async_trait::async_trait;
use buro_capability_router::ExecutionPlan;
use buro_conversations::{Execution, Message, MessageStatus, PendingStatus, Role};
use buro_core::{Capability, RuntimeKind};
use buro_hardware::{Backend, HardwareProfile};
use buro_image::{select_asset, GenerateRequest, ImageBackend, ReleaseAsset, SdCppEngine};
use buro_model_manager::Puller;
use buro_model_registry::{ModelRegistry, SdCppRef, SD_CPP_REF_PREFIX};
use buro_recommendation::{recommend, Preferences, RecommendationInput};
use buro_runtime::{
    ChatMessage, ChatRequest, ChatRole, PullProgress, RuntimeAdapter, RuntimeError, RuntimeResult,
};
use serde::Serialize;
use serde_json::json;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio_util::sync::CancellationToken;

/// Chat events produced outside a `send_message` call (resumed requests).
pub const CHAT_EVENT: &str = "buro://chat-event";
pub const IMAGE_CAPABILITY: &str = "IMAGE_GENERATION";

/// Only one generation uses the GPU at a time.
static GPU_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatEventEnvelope {
    pub conversation_id: String,
    pub event: ChatEvent,
}

pub fn emit_global(app: &AppHandle, conversation_id: &str, event: ChatEvent) {
    let env = ChatEventEnvelope {
        conversation_id: conversation_id.to_string(),
        event,
    };
    if let Err(e) = app.emit(CHAT_EVENT, env) {
        tracing::warn!(error = %e, "failed to emit chat event");
    }
}

/// `sdcpp:<model>/<variant>` → (`model`, `variant`).
pub fn parse_sd_ref(reference: &str) -> Option<(String, String)> {
    let rest = reference.strip_prefix(SD_CPP_REF_PREFIX)?;
    let (m, v) = rest.split_once('/')?;
    (!m.is_empty() && !v.is_empty()).then(|| (m.to_string(), v.to_string()))
}

/// GPU build of stable-diffusion.cpp that fits this machine.
pub fn preferred_backend(profile: Option<&HardwareProfile>) -> ImageBackend {
    let Some(p) = profile else {
        return ImageBackend::Cpu;
    };
    if p.gpus.iter().any(|g| g.backends.contains(&Backend::Metal)) {
        ImageBackend::Metal
    } else if p
        .gpus
        .iter()
        .any(|g| !g.integrated && g.backends.contains(&Backend::Vulkan))
    {
        ImageBackend::Vulkan
    } else {
        ImageBackend::Cpu
    }
}

pub fn runtime_asset(profile: Option<&HardwareProfile>) -> Option<ReleaseAsset> {
    // `std::env::consts` uses the same names as the asset table.
    select_asset(
        std::env::consts::OS,
        std::env::consts::ARCH,
        preferred_backend(profile),
    )
    .map(|(_, a)| a)
}

fn resolve_spec(
    registry: &RwLock<ModelRegistry>,
    reference: &str,
) -> RuntimeResult<(String, String, String, SdCppRef, u64)> {
    let reg = registry
        .read()
        .map_err(|_| RuntimeError::Remote("registry lock".into()))?;
    let (m, v) = reg
        .match_install_ref(reference)
        .ok_or_else(|| RuntimeError::ModelNotFound(reference.to_string()))?;
    let sd = v
        .runtime_refs
        .sd_cpp
        .clone()
        .ok_or(RuntimeError::Unsupported("modelo sem arquivos de imagem"))?;
    Ok((
        m.id.clone(),
        v.id.clone(),
        m.name.clone(),
        sd,
        v.memory_required,
    ))
}

/// Installs the image runtime (if needed) and the model files for one
/// `sdcpp:` reference, reporting progress like an Ollama pull.
pub struct ImagePuller {
    pub engine: Arc<SdCppEngine>,
    pub registry: Arc<RwLock<ModelRegistry>>,
    pub asset: Option<ReleaseAsset>,
}

#[async_trait]
impl Puller for ImagePuller {
    async fn pull(
        &self,
        reference: &str,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<()> {
        let (model_id, variant_id, _, spec, _) = resolve_spec(&self.registry, reference)?;
        if !self.engine.runtime_installed() {
            let asset = self.asset.ok_or(RuntimeError::Unsupported(
                "não há motor de imagens para esta plataforma",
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
            .install_model(&model_id, &variant_id, &spec, on_progress, &cancel)
            .await
    }
}

/// Picks the installed image model: the user's preference when installed,
/// otherwise the best hardware fit.
fn choose_image_model(state: &AppState) -> Option<String> {
    let installed: Vec<String> = state
        .installed_image_models()
        .into_iter()
        .map(|m| m.model.name)
        .collect();
    if installed.is_empty() {
        return None;
    }
    if let Ok(s) = state.settings() {
        if let Some(pref) = s.image_model.filter(|p| installed.contains(p)) {
            return Some(pref);
        }
    }
    let hw = state.cached_hardware()?;
    let reg = state.registry.read().ok()?;
    recommend(&RecommendationInput {
        hardware: &hw,
        capability: Capability::ImageGeneration,
        models: reg.models(),
        installed: &installed,
        free_disk: None,
        available_runtimes: None,
        preferences: Preferences::default(),
    })
    .into_iter()
    .filter(|r| r.installed)
    .find_map(|r| r.install_ref)
    .or_else(|| installed.first().cloned())
}

/// Turns the user's request into a detailed English image prompt with the
/// chat model. Falls back to the original text when no chat model answers.
async fn craft_prompt(state: &AppState, request: &str, cancel: &CancellationToken) -> String {
    let fallback = request.trim().to_string();
    let Ok(settings) = state.settings() else {
        return fallback;
    };
    let installed = state.installed_models().await;
    let Some(model) = resolve_model(state, Capability::Chat, &settings, None, &installed) else {
        return fallback;
    };
    let Ok(adapter) = state.adapter(model.runtime) else {
        return fallback;
    };
    let mut req = ChatRequest {
        model: model.model.name.clone(),
        messages: vec![
            ChatMessage {
                role: ChatRole::System,
                content: "You write prompts for an image generation model. Rewrite the user's \
                          request as one vivid, concrete English prompt (subject, setting, style, \
                          lighting, composition), at most 70 words. Keep any text the user wants \
                          written in the image in its original language, in quotes. Reply with \
                          the prompt only."
                    .into(),
            },
            ChatMessage {
                role: ChatRole::User,
                content: request.to_string(),
            },
        ],
        temperature: Some(0.6),
        num_ctx: Some(2048),
        think: Some(false),
        images: Vec::new(),
        num_gpu: None,
    };
    let run = |r: ChatRequest| {
        let adapter = adapter.clone();
        let cancel = cancel.clone();
        async move {
            tokio::time::timeout(
                Duration::from_secs(60),
                adapter.chat_stream(r, &|_| {}, cancel),
            )
            .await
        }
    };
    let mut out = run(req.clone()).await;
    // Models without a thinking mode may reject the `think` flag.
    if matches!(&out, Ok(Err(RuntimeError::Remote(m))) if m.contains("think")) {
        req.think = None;
        out = run(req).await;
    }
    match out {
        Ok(Ok(o)) => {
            let text = crate::commands::chat::strip_thinking(&o.content)
                .trim()
                .trim_matches('"')
                .to_string();
            if text.is_empty() || text.len() > 1200 {
                fallback
            } else {
                text
            }
        }
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "prompt crafting failed; using raw request");
            fallback
        }
        Err(_) => {
            tracing::warn!("prompt crafting timed out; using raw request");
            fallback
        }
    }
}

/// Frees GPU memory held by chat models when the image model would not fit
/// next to them. Returns the names of the unloaded models.
async fn make_room(state: &AppState, needed: u64) -> Vec<String> {
    let Some(total) = state
        .cached_hardware()
        .and_then(|h| h.best_gpu().and_then(|g| g.vram_total))
    else {
        return Vec::new();
    };
    if !state.ollama.health_check().await {
        return Vec::new();
    }
    let Ok(loaded) = state.ollama.loaded_models().await else {
        return Vec::new();
    };
    let used: u64 = loaded.iter().map(|m| m.size_vram).sum();
    if used == 0 || used + needed <= total / 100 * 95 {
        return Vec::new();
    }
    let mut freed = Vec::new();
    for m in loaded.iter().filter(|m| m.size_vram > 0) {
        match state.ollama.unload_model(&m.name).await {
            Ok(()) => freed.push(m.name.clone()),
            Err(e) => tracing::warn!(model = %m.name, error = %e, "unload failed"),
        }
    }
    if !freed.is_empty() {
        tracing::info!(
            ?freed,
            needed,
            "unloaded chat models to make room for image model"
        );
        // Give the driver a moment to release the memory.
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    freed
}

fn random_seed() -> i64 {
    let b = uuid::Uuid::new_v4().into_bytes();
    i64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], 0, 0])
}

/// Runs one image request and posts the result into the conversation.
pub async fn run_image_generation(
    state: &AppState,
    conversation_id: &str,
    user_message: Message,
    plan: &ExecutionPlan,
    emit: &(dyn Fn(ChatEvent) + Send + Sync),
    cancel: CancellationToken,
) -> CmdResult<()> {
    let reference = choose_image_model(state)
        .ok_or_else(|| CommandError::new("no_model", "Nenhum modelo de imagem instalado."))?;
    let (model_id, variant_id, model_name, spec, memory) =
        resolve_spec(&state.registry, &reference)?;
    let request_text = user_message.content.clone();

    let assistant = state.store()?.add_message_with_meta(
        conversation_id,
        Role::Assistant,
        "",
        MessageStatus::Streaming,
        Some(json!({ "type": "image", "status": "generating", "model": model_name })),
    )?;
    emit(ChatEvent::Started {
        user_message,
        assistant_message_id: assistant.id.clone(),
        model: model_name.clone(),
        runtime: RuntimeKind::SdCpp,
        plan: plan.clone(),
    });
    let progress = |label: &str, current: Option<u32>, total: Option<u32>| {
        emit(ChatEvent::Progress {
            message_id: assistant.id.clone(),
            label: label.to_string(),
            current,
            total,
        })
    };

    let started = std::time::Instant::now();
    progress("Preparando o pedido", None, None);
    let prompt = craft_prompt(state, &request_text, &cancel).await;

    progress("Aguardando a placa de vídeo", None, None);
    let _gpu = GPU_LOCK.lock().await;
    let freed = make_room(state, memory).await;
    if !freed.is_empty() {
        progress("Memória da placa de vídeo liberada", None, None);
    }
    let gpu_budget = state
        .cached_hardware()
        .and_then(|h| h.best_gpu().and_then(|g| g.vram_total))
        .unwrap_or(0);
    let offload = memory > gpu_budget / 100 * 90;

    let out = state
        .paths
        .data_dir
        .join("assets")
        .join(conversation_id)
        .join(format!("{}.png", uuid::Uuid::new_v4()));
    let gpu_name = state
        .cached_hardware()
        .and_then(|h| h.best_gpu().map(|g| g.model.clone()));
    let device = buro_image::pick_device(&state.image.list_devices().await, gpu_name.as_deref());
    tracing::info!(?device, "image generation device");
    let req = GenerateRequest {
        prompt: prompt.clone(),
        negative_prompt: None,
        width: None,
        height: None,
        seed: random_seed(),
        offload_to_cpu: offload,
        device,
    };
    progress("Carregando o modelo de imagem", None, None);
    let on_step = |cur: u32, total: u32| progress("Gerando imagem", Some(cur), Some(total));
    let result = state
        .image
        .generate(&model_id, &variant_id, &spec, &req, &out, &on_step, &cancel)
        .await;
    drop(_gpu);
    let latency_ms = started.elapsed().as_millis() as i64;

    let store = state.store()?;
    let (status, error, meta) = match &result {
        Ok(o) => {
            let asset = store.add_asset(
                conversation_id,
                Some(&assistant.id),
                "image",
                &o.path.display().to_string(),
            )?;
            (
                MessageStatus::Complete,
                None,
                json!({
                    "type": "image",
                    "status": "done",
                    "assetId": asset.id,
                    "prompt": prompt,
                    "request": request_text,
                    "model": model_name,
                    "modelRef": reference,
                    "seed": o.seed,
                    "width": spec.width,
                    "height": spec.height,
                    "steps": spec.steps,
                    "durationMs": o.duration_ms,
                    "freedModels": freed,
                    "offloadToCpu": offload,
                }),
            )
        }
        Err(RuntimeError::Cancelled) => (
            MessageStatus::Cancelled,
            Some("cancelled".to_string()),
            json!({ "type": "image", "status": "cancelled", "model": model_name }),
        ),
        Err(e) => (
            MessageStatus::Error,
            Some(e.to_string()),
            json!({ "type": "image", "status": "failed", "model": model_name, "error": e.to_string() }),
        ),
    };
    let content = match status {
        MessageStatus::Complete => format!("Imagem criada: {request_text}"),
        MessageStatus::Cancelled => "Geração de imagem interrompida.".to_string(),
        _ => "Não foi possível criar a imagem.".to_string(),
    };
    store.update_message(&assistant.id, &content, status)?;
    store.set_message_meta(&assistant.id, &meta)?;
    store.record_execution(&Execution {
        id: uuid::Uuid::new_v4().to_string(),
        message_id: assistant.id.clone(),
        plan: serde_json::to_value(plan)?,
        model: Some(reference.clone()),
        runtime: Some(RuntimeKind::SdCpp.to_string()),
        locality: "LOCAL".into(),
        prompt_tokens: None,
        completion_tokens: None,
        latency_ms: Some(latency_ms),
        first_token_ms: None,
        error: error.clone(),
        created_at: chrono::Utc::now(),
    })?;
    let final_message = store.get_message(conversation_id, &assistant.id)?;
    drop(store);

    match result {
        Ok(_) | Err(RuntimeError::Cancelled) => emit(ChatEvent::Finished {
            message: final_message,
        }),
        Err(e) => {
            tracing::error!(error = %e, model = %reference, "image generation failed");
            emit(ChatEvent::Failed {
                code: "image_failed".into(),
                error: format!("Não foi possível criar a imagem: {e}"),
                message: Some(final_message),
            });
        }
    }
    Ok(())
}

/// Resumes every request that was waiting for an image model. Called when
/// an image model finishes installing.
pub async fn resume_pending(app: AppHandle) {
    let state = app.state::<AppState>();
    let pending = match state
        .store()
        .and_then(|s| Ok(s.take_pending(IMAGE_CAPABILITY)?))
    {
        Ok(p) => p,
        Err(e) => {
            tracing::error!(error = %e.message, "could not read pending requests");
            return;
        }
    };
    for p in pending {
        tracing::info!(conversation = %p.conversation_id, "resuming image request after install");
        let cid = p.conversation_id.clone();
        let user_message = match state
            .store()
            .and_then(|s| Ok(s.get_message(&cid, &p.user_message_id)?))
        {
            Ok(m) => m,
            Err(_) => {
                let _ = state
                    .store()
                    .map(|s| s.set_pending_status(&p.id, PendingStatus::Failed));
                continue;
            }
        };
        if let Some(notice_id) = &p.notice_message_id {
            if let Ok(store) = state.store() {
                if let Ok(mut n) = store.get_message(&cid, notice_id) {
                    let mut meta = n.meta.take().unwrap_or_else(|| json!({}));
                    meta["status"] = json!("resumed");
                    let _ = store.set_message_meta(notice_id, &meta);
                    if let Ok(updated) = store.get_message(&cid, notice_id) {
                        emit_global(&app, &cid, ChatEvent::Notice { message: updated });
                    }
                }
            }
        }
        // Tell the user in the conversation before starting.
        if let Ok(store) = state.store() {
            if let Ok(m) = store.add_message(
                &cid,
                Role::Notice,
                "Pronto! O modelo de imagem terminou de instalar. **Criando sua imagem agora…**",
                MessageStatus::Complete,
            ) {
                emit_global(&app, &cid, ChatEvent::Notice { message: m });
            }
        }
        let plan = buro_capability_router::plan(&buro_capability_router::RouterInput {
            message: &p.text,
            attachments: &[],
            available: &state.available_capabilities(&state.installed_models().await),
        });
        let token = CancellationToken::new();
        if let Ok(mut g) = state.generations.lock() {
            g.insert(cid.clone(), token.clone());
        }
        let app_for_emit = app.clone();
        let cid_for_emit = cid.clone();
        let emit = move |ev: ChatEvent| emit_global(&app_for_emit, &cid_for_emit, ev);
        let res = run_image_generation(&state, &cid, user_message, &plan, &emit, token).await;
        if let Ok(mut g) = state.generations.lock() {
            g.remove(&cid);
        }
        let status = if res.is_ok() {
            PendingStatus::Done
        } else {
            PendingStatus::Failed
        };
        if let Err(e) = &res {
            tracing::error!(error = %e.message, "resumed image request failed");
            emit_global(
                &app,
                &cid,
                ChatEvent::Failed {
                    code: e.code.into(),
                    error: e.message.clone(),
                    message: None,
                },
            );
        }
        let _ = state.store().map(|s| s.set_pending_status(&p.id, status));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use buro_hardware::{CpuInfo, GpuInfo, GpuVendor, OsFamily, OsInfo};

    fn profile(gpus: Vec<GpuInfo>) -> HardwareProfile {
        HardwareProfile {
            os: OsInfo {
                family: OsFamily::Windows,
                name: "w".into(),
                version: "11".into(),
            },
            architecture: "x86_64".into(),
            cpu: CpuInfo {
                brand: "c".into(),
                physical_cores: Some(8),
                threads: 16,
            },
            ram_total: 1 << 36,
            ram_available: 1 << 35,
            gpus,
            storage: vec![],
            detected_at: chrono::Utc::now(),
        }
    }

    fn gpu(backends: Vec<Backend>, integrated: bool) -> GpuInfo {
        GpuInfo {
            vendor: GpuVendor::Nvidia,
            model: "g".into(),
            vram_total: Some(1 << 34),
            vram_available: None,
            driver: None,
            compute_capability: None,
            unified_memory: integrated,
            integrated,
            backends,
        }
    }

    #[test]
    fn backend_choice() {
        assert_eq!(preferred_backend(None), ImageBackend::Cpu);
        assert_eq!(
            preferred_backend(Some(&profile(vec![gpu(
                vec![Backend::Cuda, Backend::Vulkan],
                false
            )]))),
            ImageBackend::Vulkan
        );
        // An integrated GPU alone does not justify the Vulkan build.
        assert_eq!(
            preferred_backend(Some(&profile(vec![gpu(vec![Backend::Vulkan], true)]))),
            ImageBackend::Cpu
        );
        assert_eq!(
            preferred_backend(Some(&profile(vec![gpu(vec![Backend::Metal], true)]))),
            ImageBackend::Metal
        );
    }

    #[test]
    fn sd_refs() {
        assert_eq!(
            parse_sd_ref("sdcpp:z-image-turbo/q4_k"),
            Some(("z-image-turbo".into(), "q4_k".into()))
        );
        assert_eq!(parse_sd_ref("qwen3:8b"), None);
        assert_eq!(parse_sd_ref("sdcpp:/x"), None);
    }
}
