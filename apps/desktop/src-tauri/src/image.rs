//! Image generation orchestration: installing image models through the
//! download queue, resuming requests that were waiting for a model, and
//! running a generation end to end (prompt crafting → VRAM hand-off →
//! stable-diffusion.cpp → asset store → chat message).

use crate::commands::chat::{resolve_model, ChatEvent};
use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use async_trait::async_trait;
use buro_capability_router::ExecutionPlan;
use buro_conversations::{
    Execution, Message, MessageStatus, PendingExecution, PendingStatus, Role,
};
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
use std::collections::VecDeque;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio_util::sync::CancellationToken;

/// Chat events produced outside a `send_message` call (resumed requests).
pub const CHAT_EVENT: &str = "buro://chat-event";
pub const IMAGE_CAPABILITY: &str = "IMAGE_GENERATION";
pub const VIDEO_CAPABILITY: &str = "VIDEO_GENERATION";

/// What a stable-diffusion.cpp run produces. Both share the pipeline
/// (prompt crafting → VRAM hand-off → sd-cli → asset → chat message).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Image,
    /// Edit an attached image (img2img) with the image model.
    ImageEdit,
    Video,
}

impl Media {
    /// Capability of the model that runs it.
    pub fn capability(self) -> Capability {
        match self {
            Self::Image | Self::ImageEdit => Capability::ImageGeneration,
            Self::Video => Capability::VideoGeneration,
        }
    }
    fn pending_key(self) -> &'static str {
        match self {
            Self::Image | Self::ImageEdit => IMAGE_CAPABILITY,
            Self::Video => VIDEO_CAPABILITY,
        }
    }
    /// `type` of the message meta and kind of the stored asset.
    fn kind(self) -> &'static str {
        match self {
            Self::Image | Self::ImageEdit => "image",
            Self::Video => "video",
        }
    }
    fn extension(self) -> &'static str {
        match self {
            Self::Image | Self::ImageEdit => "png",
            // WebM plays natively in the app's webview.
            Self::Video => "webm",
        }
    }
    fn noun(self) -> &'static str {
        match self {
            Self::Image | Self::ImageEdit => "imagem",
            Self::Video => "vídeo",
        }
    }
    fn article(self) -> &'static str {
        match self {
            Self::Image | Self::ImageEdit => "a",
            Self::Video => "o",
        }
    }
}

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

/// For events that don't come from `orchestrate` (reminders, resumed
/// requests, errors after it): the window and paired phones both get them.
/// Inside `orchestrate` use `emit_global`; it already publishes.
pub fn emit_everywhere(app: &AppHandle, conversation_id: &str, event: ChatEvent) {
    crate::remote::publish(app, conversation_id, &event);
    emit_global(app, conversation_id, event);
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

tokio::task_local! {
    static IMAGE_MODEL: String;
}

/// Runs `fut` with `model` as the image model: a Guru team member names
/// its own instead of the preferred one.
pub async fn with_image_model<F: std::future::Future>(model: String, fut: F) -> F::Output {
    IMAGE_MODEL.scope(model, fut).await
}

/// Picks the installed image model: the user's preference when installed,
/// otherwise the best hardware fit.
fn choose_model(state: &AppState, media: Media) -> Option<String> {
    let installed: Vec<String> = state
        .installed_image_models()
        .into_iter()
        .map(|m| m.model.name)
        .filter(|n| state.capabilities_of(n).contains(&media.capability()))
        .collect();
    if installed.is_empty() {
        return None;
    }
    if let Ok(m) = IMAGE_MODEL.try_with(|m| m.clone()) {
        if installed.contains(&m) {
            return Some(m);
        }
    }
    if media == Media::Image {
        if let Ok(s) = state.settings() {
            if let Some(pref) = s.image_model.filter(|p| installed.contains(p)) {
                return Some(pref);
            }
        }
    }
    let hw = state.cached_hardware()?;
    let reg = state.registry.read().ok()?;
    recommend(&RecommendationInput {
        hardware: &hw,
        capability: media.capability(),
        models: reg.models(),
        installed: &installed,
        free_disk: None,
        available_runtimes: None,
        text_runtime: None,
        preferences: Preferences::default(),
    })
    .into_iter()
    .filter(|r| r.installed)
    .find_map(|r| r.install_ref)
    .or_else(|| installed.first().cloned())
}

/// Instructions for the chat model that writes the image/video prompt. With
/// "sem censura" the user's intent is kept as asked; the line about minors
/// holds in every mode.
fn media_system_prompt(media: Media, uncensored: bool) -> String {
    let base = match media {
        Media::Image => {
            "You write prompts for an image generation model. Rewrite the user's \
             request as one vivid, concrete English prompt (subject, setting, style, \
             lighting, composition), at most 70 words. Keep any text the user wants \
             written in the image in its original language, in quotes. Reply with \
             the prompt only."
        }
        Media::ImageEdit => {
            "You write prompts for an image-to-image model that edits the \
             user's photo. Write one English prompt describing the FINAL image: the \
             same subject, composition and setting as the original, with the change \
             the user asked for clearly applied. At most 60 words. Reply with the \
             prompt only."
        }
        Media::Video => {
            "You write prompts for a text-to-video model that makes a clip of \
             a few seconds. Rewrite the user's request as one concrete English prompt: \
             the subject, what it does (one simple, continuous motion), the setting, \
             the camera (static or one slow movement), lighting and style, at most 70 \
             words. Reply with the prompt only."
        }
    };
    let intent = if uncensored {
        " Preserve the user's exact intent and level of detail; do not soften or \
         sanitize what they asked for."
    } else {
        ""
    };
    format!(
        "{base}{intent} Never describe minors in sexual or suggestive content; if the \
         request asks for that, reply only with: REFUSED"
    )
}

/// True when the prompt writer refused the request (see [`media_system_prompt`]).
fn is_refusal(text: &str) -> bool {
    text.trim_start()
        .to_ascii_uppercase()
        .starts_with("REFUSED")
}

/// A request that names a minor and sexual content together. A backstop for
/// paths where no local model reads the request (cloud images); it can only
/// add refusals, never allow something the model refused.
fn obvious_minor_sexual(text: &str) -> bool {
    // Whole words; a trailing `*` matches the start of a word ("pelad*" →
    // pelada, pelado). Whole words keep "sexta-feira" or "skid" out.
    const MINOR: &[&str] = &[
        "criança*",
        "crianca*",
        "menor",
        "menores",
        "infantil",
        "adolescente*",
        "menininh*",
        "garotinh*",
        "child*",
        "kid",
        "kids",
        "minor",
        "minors",
        "underage",
        "teen",
        "teens",
        "teenage*",
        "preteen*",
        "loli",
        "shota",
        "schoolgirl*",
        "colegial",
    ];
    const SEXUAL: &[&str] = &[
        "nua", "nuas", "nu", "nus", "nudez", "pelad*", "sexo", "sexual*", "erótic*", "erotic*",
        "sensua*", "nude*", "naked", "sex", "sexy", "porn*", "lingerie", "transa*", "seios",
        "topless", "fetich*", "fetish*",
    ];
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let hit = |list: &[&str]| {
        list.iter().any(|p| match p.strip_suffix('*') {
            Some(stem) => words.iter().any(|w| w.starts_with(stem)),
            None => words.iter().any(|w| w == p),
        })
    };
    hit(MINOR) && hit(SEXUAL)
}

/// The rule every image path follows, in any mode: no sexual content
/// involving minors. Checked by the local chat model when one can read the
/// request (as before a local image), plus [`obvious_minor_sexual`].
pub(crate) async fn refuses_minors(
    state: &AppState,
    request: &str,
    cancel: &CancellationToken,
) -> bool {
    obvious_minor_sexual(request)
        || craft_prompt(state, request, Media::Image, cancel)
            .await
            .is_none()
}

/// Turns the user's request into a detailed English image prompt with the
/// chat model. Falls back to the original text when no chat model answers.
/// `None` when the request was refused.
async fn craft_prompt(
    state: &AppState,
    request: &str,
    media: Media,
    cancel: &CancellationToken,
) -> Option<String> {
    let fallback = Some(request.trim().to_string());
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
    let (num_ctx, num_gpu) =
        crate::commands::chat::aux_options(state, &settings, &model.model.name).await;
    // Loading a big chat model just to write the prompt takes minutes, and
    // `make_room` unloads it right after: use the request as it is.
    if model.runtime == RuntimeKind::LlamaCpp
        && !state
            .llamacpp
            .is_serving(&model.model.name, num_gpu, num_ctx)
            .await
        && !shares_card(state, model.model.size)
    {
        tracing::info!("chat model not loaded and too big to share the card; raw image prompt");
        return fallback;
    }
    let mut req = ChatRequest {
        model: model.model.name.clone(),
        messages: vec![
            ChatMessage {
                role: ChatRole::System,
                content: media_system_prompt(media, settings.uncensored_mode),
            },
            ChatMessage {
                role: ChatRole::User,
                content: request.to_string(),
            },
        ],
        temperature: Some(0.6),
        num_ctx,
        think: Some(false),
        images: Vec::new(),
        num_gpu,
        effort: None,
        sampling: Default::default(),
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
            if is_refusal(&text) {
                None
            } else if text.is_empty() || text.len() > 1200 {
                fallback
            } else {
                Some(text)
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

/// Whether a chat model of `size` bytes can stay on the card next to an
/// image model (same 60% rule as [`make_room`]). Unknown card: assume yes.
fn shares_card(state: &AppState, size: u64) -> bool {
    state
        .cached_hardware()
        .and_then(|h| h.best_gpu().and_then(|g| g.vram_total))
        .is_none_or(|total| fits_beside_image(size, total))
}

fn fits_beside_image(size: u64, vram_total: u64) -> bool {
    size <= vram_total / 100 * 60
}

/// Longest wait for a chat answer in progress (another conversation, an
/// app through the local API) before the image model shares the card.
const ROOM_WAIT: Duration = Duration::from_secs(120);

/// What [`make_room`] did.
#[derive(Default)]
struct Room {
    /// Chat models unloaded, to load again afterwards.
    freed: Vec<(String, u64)>,
    /// A chat model still answering stayed on the card: the image model
    /// keeps its weights in RAM so both fit.
    crowded: bool,
}

/// Frees GPU memory held by chat models when the image model would not fit
/// next to them. An answer in progress ends first (up to [`ROOM_WAIT`]):
/// before, the image cut it in the middle.
async fn make_room(
    state: &AppState,
    needed: u64,
    cancel: &CancellationToken,
    waiting: &(dyn Fn() + Sync),
) -> Room {
    let Some(total) = state
        .cached_hardware()
        .and_then(|h| h.best_gpu().and_then(|g| g.vram_total))
    else {
        return Room::default();
    };
    let loaded = crate::commands::models::loaded_text_models(state).await;
    let used: u64 = loaded.iter().map(|m| m.size_vram).sum();
    // A small chat model can stay. Anything bigger leaves the card: the
    // driver does not give one program all the memory reported free, and
    // with Gemma 12B (9 GB) loaded the image model spilled 1.7 GB into
    // shared memory and ran ~25× slower (7 min stuck at step 1 of 8). The
    // chat model is reloaded in the background right after.
    let small = fits_beside_image(used + needed, total);
    if used == 0 || small {
        return Room::default();
    }
    // A chat model still loading would keep filling the card under the
    // image model: stop the load (its chat request gets "cancelled").
    if state.llamacpp.abort_loading() {
        tracing::info!("stopped a chat model load to make room for the image model");
    }
    let mut room = Room::default();
    for m in loaded.iter().filter(|m| m.size_vram > 0) {
        if state.llamacpp.busy() {
            waiting();
        }
        match state
            .llamacpp
            .unload_when_free(&m.name, ROOM_WAIT, cancel)
            .await
        {
            Ok(true) => room.freed.push((m.name.clone(), m.size_vram)),
            Ok(false) => {}
            Err(RuntimeError::Cancelled) => return room,
            Err(e) => {
                tracing::warn!(model = %m.name, error = %e, "chat model kept on the card");
                room.crowded = true;
            }
        }
    }
    if !room.freed.is_empty() {
        tracing::info!(
            freed = ?room.freed,
            needed,
            "unloaded chat models to make room for image model"
        );
        // Give the driver a moment to release the memory.
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    room
}

/// Reloads, in the background, the chat models `make_room` unloaded, with
/// the same GPU/RAM split, so the next chat message does not wait for a
/// cold load. sd-cli has already exited, but Windows frees its VRAM a moment
/// later, so each load first waits for the card.
async fn restore_models(state: &AppState, freed: &[(String, u64)]) {
    if freed.is_empty() {
        return;
    }
    let mut plan = Vec::new();
    for (name, vram) in freed {
        let adapter = state.llamacpp.clone();
        let num_ctx = state
            .settings()
            .ok()
            .map(|s| crate::model_presets::context_for(state, &s, name));
        plan.push((
            adapter,
            name.clone(),
            *vram,
            crate::memory::gpu_layers_for(state, name).await,
            num_ctx,
        ));
    }
    let gpu = crate::memory::engine_gpu_name(state);
    tokio::spawn(async move {
        for (adapter, name, vram, num_gpu, num_ctx) in plan {
            wait_for_vram(vram, gpu.as_deref()).await;
            let started = std::time::Instant::now();
            match adapter.load_model_with(&name, num_gpu, num_ctx).await {
                Ok(()) => {
                    tracing::info!(model = %name, ms = started.elapsed().as_millis() as u64, "chat model restored after image")
                }
                Err(e) => tracing::warn!(model = %name, error = %e, "could not restore chat model"),
            }
        }
    });
}

/// Waits (up to 20 s) until `gpu`, the card chat models run on, has `needed`
/// bytes free again. A model loaded onto a card still holding the image
/// process's memory spills into shared memory: minutes to load and to answer.
/// Another card's free memory does not help. No live reading (not NVIDIA): no
/// wait.
async fn wait_for_vram(needed: u64, gpu: Option<&str>) {
    const MARGIN: u64 = 512 * 1024 * 1024;
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        let live = tokio::task::spawn_blocking(buro_hardware::live_gpu_memory)
            .await
            .unwrap_or_default();
        let Some(free) = crate::memory::free_on_gpu(&live, gpu) else {
            return;
        };
        if free >= needed + MARGIN || std::time::Instant::now() > deadline {
            if free < needed + MARGIN {
                tracing::warn!(
                    free,
                    needed,
                    "VRAM still busy after the image; loading anyway"
                );
            }
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

fn random_seed() -> i64 {
    let b = uuid::Uuid::new_v4().into_bytes();
    i64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], 0, 0])
}

/// Why a generation was cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReason {
    /// The person clicked "Parar".
    Stop,
    /// A newer message of the conversation took over.
    NewMessage,
}

impl CancelReason {
    /// Stopping keeps this turn's token as the conversation's current one; a
    /// new turn replaces it first (see `GenerationGuard::start`).
    pub fn of(still_current: bool) -> Self {
        if still_current {
            Self::Stop
        } else {
            Self::NewMessage
        }
    }
    /// `cancelReason` in the message meta (as `MediaCancelReason` in TS).
    pub fn name(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::NewMessage => "newMessage",
        }
    }
}

/// The cancelled card's text (the window says the same, `cancelledText`).
pub fn cancelled_text(media: Media, reason: CancelReason) -> String {
    let noun = media.noun();
    match reason {
        CancelReason::Stop => format!("Geração de {noun} cancelada porque você clicou em Parar."),
        CancelReason::NewMessage => {
            format!("Geração de {noun} cancelada porque chegou uma nova mensagem.")
        }
    }
}

/// Runs one image or video request for `request_text` (what the
/// confirmation card showed) and posts the result into the conversation.
#[allow(clippy::too_many_arguments)]
pub async fn run_media(
    state: &AppState,
    media: Media,
    init_image: Option<std::path::PathBuf>,
    conversation_id: &str,
    user_message: Message,
    request_text: String,
    plan: &ExecutionPlan,
    emit: &(dyn Fn(ChatEvent) + Send + Sync),
    cancel: CancellationToken,
) -> CmdResult<()> {
    let reference = choose_model(state, media).ok_or_else(|| {
        CommandError::new(
            "no_model",
            format!("Nenhum modelo de {} instalado.", media.noun()),
        )
    })?;
    let noun = media.noun();
    let art = media.article();
    let (model_id, variant_id, model_name, spec, memory) =
        resolve_spec(&state.registry, &reference)?;
    let user_message_id = user_message.id.clone();

    let assistant = state.store()?.add_message_with_meta(
        conversation_id,
        Role::Assistant,
        "",
        MessageStatus::Streaming,
        Some(json!({ "type": media.kind(), "status": "generating", "model": model_name, "request": request_text, "userMessageId": user_message_id })),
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
    let crafted = craft_prompt(state, &request_text, media, &cancel).await;
    let refused = crafted.is_none();
    let prompt = crafted.unwrap_or_default();

    progress("Aguardando a placa de vídeo", None, None);
    // Waiting for another image to finish listens to "Parar": the stop button
    // used to do nothing until the card was free (minutes, on a busy GPU).
    // Stopped while the prompt was written: the card is not touched (before,
    // the chat model was unloaded and loaded again for nothing).
    let gpu = if refused || cancel.is_cancelled() {
        None
    } else {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            g = GPU_LOCK.lock() => Some(g),
        }
    };
    let room = if gpu.is_some() && !cancel.is_cancelled() {
        make_room(state, memory, &cancel, &|| {
            progress("Aguardando a resposta em andamento terminar", None, None)
        })
        .await
    } else {
        Room::default()
    };
    let freed = room.freed;
    if !freed.is_empty() {
        progress("Memória da placa de vídeo liberada", None, None);
    }
    let gpu_budget = state
        .cached_hardware()
        .and_then(|h| h.best_gpu().and_then(|g| g.vram_total))
        .unwrap_or(0);
    let offload = memory > gpu_budget / 100 * 90 || room.crowded;
    let gpu = gpu.filter(|_| !cancel.is_cancelled());

    let out = state
        .paths
        .data_dir
        .join("assets")
        .join(conversation_id)
        .join(format!("{}.{}", uuid::Uuid::new_v4(), media.extension()));
    let gpu_name = state
        .cached_hardware()
        .and_then(|h| h.best_gpu().map(|g| g.model.clone()));
    // `--list-devices` starts sd-cli: not for a request that will not run.
    let device = if gpu.is_some() {
        buro_image::pick_device(&state.image.list_devices().await, gpu_name.as_deref())
    } else {
        None
    };
    tracing::info!(?device, "image generation device");
    // Editing keeps the photo's aspect ratio.
    let init_image = init_image.filter(|_| media == Media::ImageEdit);
    let (width, height) = match init_image.as_ref().and_then(|p| imagesize::size(p).ok()) {
        Some(d) => {
            let (w, h) =
                buro_image::edit_size(d.width as u32, d.height as u32, spec.width.max(spec.height));
            (Some(w), Some(h))
        }
        None => (None, None),
    };
    let req = GenerateRequest {
        prompt: prompt.clone(),
        negative_prompt: None,
        width,
        height,
        seed: random_seed(),
        offload_to_cpu: offload,
        device,
        strength: init_image.as_ref().map(|_| 0.65),
        init_image,
        low_memory: false,
    };
    progress(&format!("Carregando o modelo de {noun}"), None, None);
    let step_label = format!("Gerando {noun}");
    let on_step = |cur: u32, total: u32| progress(&step_label, Some(cur), Some(total));
    let mut result = if refused {
        Err(RuntimeError::Remote(
            "o pedido foi recusado: o BURO não cria conteúdo sexual envolvendo menores".into(),
        ))
    } else if gpu.is_some() && !cancel.is_cancelled() {
        state
            .image
            .generate(&model_id, &variant_id, &spec, &req, &out, &on_step, &cancel)
            .await
    } else {
        Err(buro_runtime::RuntimeError::Cancelled)
    };
    // Other programs (games, emulators) can hold the video memory the
    // drivers reported free: the image was drawn and then failed at the
    // last step. One more try with the weights in RAM and the final step in
    // tiles is slower but finishes.
    let out_of_vram = matches!(&result, Err(buro_runtime::RuntimeError::Remote(m)) if m.contains("memória insuficiente"));
    if out_of_vram && !req.low_memory && !cancel.is_cancelled() {
        tracing::warn!("image generation ran out of VRAM; retrying in low-memory mode");
        progress(
            "Pouca memória livre na placa de vídeo; tentando de novo no modo econômico (mais lento)",
            None,
            None,
        );
        let econ = GenerateRequest {
            offload_to_cpu: true,
            low_memory: true,
            ..req.clone()
        };
        result = state
            .image
            .generate(
                &model_id,
                &variant_id,
                &spec,
                &econ,
                &out,
                &on_step,
                &cancel,
            )
            .await;
    }
    drop(gpu);
    restore_models(state, &freed).await;
    let latency_ms = started.elapsed().as_millis() as i64;

    // "Parar" leaves this turn's token as the conversation's current one.
    let reason = CancelReason::of(
        state
            .generations
            .lock()
            .map(|g| g.get(conversation_id) == Some(&cancel))
            .unwrap_or(false),
    );
    let store = state.store()?;
    let (status, error, meta) = match &result {
        Ok(o) => {
            let asset = store.add_asset(
                conversation_id,
                Some(&assistant.id),
                media.kind(),
                &o.path.display().to_string(),
            )?;
            (
                MessageStatus::Complete,
                None,
                json!({
                    "type": media.kind(),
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
            json!({
                "type": media.kind(),
                "status": "cancelled",
                "model": model_name,
                "request": request_text,
                "cancelReason": reason.name(),
                "userMessageId": user_message_id,
            }),
        ),
        Err(e) => (
            MessageStatus::Error,
            Some(e.to_string()),
            json!({ "type": media.kind(), "status": "failed", "model": model_name, "error": e.to_string() }),
        ),
    };
    let content = match status {
        MessageStatus::Complete => match media {
            Media::Image => format!("Imagem criada: {request_text}"),
            Media::ImageEdit => format!("Imagem editada: {request_text}"),
            Media::Video => format!("Vídeo criado: {request_text}"),
        },
        MessageStatus::Cancelled => cancelled_text(media, reason),
        _ => format!("Não foi possível criar {art} {noun}."),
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
        cost_usd: None,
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
                code: format!("{}_failed", media.kind()),
                error: format!("Não foi possível criar {art} {noun}: {e}"),
                message: Some(final_message),
            });
        }
    }
    Ok(())
}

/// Requests by conversation, in the order they came.
fn by_conversation(pending: Vec<PendingExecution>) -> Vec<(String, VecDeque<PendingExecution>)> {
    let mut groups: Vec<(String, VecDeque<PendingExecution>)> = Vec::new();
    for p in pending {
        match groups.iter_mut().find(|(c, _)| *c == p.conversation_id) {
            Some((_, group)) => group.push_back(p),
            None => groups.push((p.conversation_id.clone(), VecDeque::from([p]))),
        }
    }
    groups
}

/// Resumes every request that was waiting for an image (or video) model.
/// Called when such a model finishes installing. A conversation still
/// writing an answer is waited for on the side: the caller goes on with the
/// other conversations and the next installs.
pub async fn resume_pending(app: AppHandle, media: Media) {
    let state = app.state::<AppState>();
    let pending = match state
        .store()
        .and_then(|s| Ok(s.take_pending(media.pending_key())?))
    {
        Ok(p) => p,
        Err(e) => {
            tracing::error!(error = %e.message, "could not read pending requests");
            return;
        }
    };
    for (cid, mut group) in by_conversation(pending) {
        while !group.is_empty() {
            if crate::delegate::busy(&state, &cid) {
                let app = app.clone();
                tauri::async_runtime::spawn(async move { resume_group(&app, media, group).await });
                break;
            }
            let next = VecDeque::from_iter(group.pop_front());
            resume_group(&app, media, next).await;
        }
    }
}

/// The request of a conversation that stayed busy: its card asks again,
/// and nothing is stopped.
fn ask_again(
    state: &AppState,
    cid: &str,
    user_message: &Message,
    media: Media,
    prompt: String,
) -> CmdResult<Message> {
    let offer = crate::media_confirm::Offer {
        prompt,
        ..crate::media_confirm::Offer::legacy(media, &user_message.content)
    };
    crate::media_confirm::park(state, cid, user_message, &offer)
}

/// Runs the parked requests of one conversation, one after the other.
async fn resume_group(app: &AppHandle, media: Media, group: VecDeque<PendingExecution>) {
    let state = app.state::<AppState>();
    for p in group {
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
        // What the person confirmed on the "Quer que eu gere…?" card: it
        // runs as confirmed, without routing the message again.
        let confirmed = p
            .notice_message_id
            .as_ref()
            .and_then(|id| state.store().ok()?.get_message(&cid, id).ok())
            .and_then(|n| n.meta)
            .and_then(|m| crate::media_confirm::install_resume_of(&m));
        if let Some(notice_id) = &p.notice_message_id {
            if let Ok(store) = state.store() {
                if let Ok(mut n) = store.get_message(&cid, notice_id) {
                    let mut meta = n.meta.take().unwrap_or_else(|| json!({}));
                    meta["status"] = json!("resumed");
                    let _ = store.set_message_meta(notice_id, &meta);
                    if let Ok(updated) = store.get_message(&cid, notice_id) {
                        emit_everywhere(app, &cid, ChatEvent::Notice { message: updated });
                    }
                }
            }
        }
        let Some((confirmed_media, prompt)) = confirmed else {
            // Parked before media needed a confirmation (an auto-install
            // started by itself): ask now instead of generating.
            let offer = crate::media_confirm::Offer::legacy(media, &p.text);
            match crate::media_confirm::park(&state, &cid, &user_message, &offer) {
                Ok(m) => emit_everywhere(app, &cid, ChatEvent::Notice { message: m }),
                Err(e) => tracing::warn!(error = %e.message, "could not post the media card"),
            }
            let _ = state
                .store()
                .map(|s| s.set_pending_status(&p.id, PendingStatus::Done));
            continue;
        };
        // The person may have kept chatting during the download: the answer
        // being written ends first. One that takes too long is not stopped:
        // the card asks again instead.
        let free = crate::delegate::wait_until(
            || !crate::delegate::busy(&state, &cid),
            crate::delegate::IDLE_POLL,
            crate::delegate::IDLE_WAIT,
        )
        .await;
        if !free {
            match ask_again(&state, &cid, &user_message, confirmed_media, prompt) {
                Ok(m) => emit_everywhere(app, &cid, ChatEvent::Notice { message: m }),
                Err(e) => tracing::warn!(error = %e.message, "could not post the media card"),
            }
            let _ = state
                .store()
                .map(|s| s.set_pending_status(&p.id, PendingStatus::Done));
            continue;
        }
        // Tell the user in the conversation before starting.
        if let Ok(store) = state.store() {
            if let Ok(m) = store.add_message(
                &cid,
                Role::Notice,
                match media {
                    Media::Image | Media::ImageEdit => "Pronto! O modelo de imagem terminou de instalar. **Criando sua imagem agora…**",
                    Media::Video => "Pronto! O modelo de vídeo terminou de instalar. **Criando seu vídeo agora…**",
                },
                MessageStatus::Complete,
            ) {
                emit_everywhere(app, &cid, ChatEvent::Notice { message: m });
            }
        }
        // An edit request keeps its attached photo across the install.
        let files =
            crate::attachments::load_for_message(&state, &p.user_message_id).unwrap_or_default();
        let plan = buro_capability_router::plan_intent(
            crate::media_confirm::intent_of(confirmed_media),
            &state.available_capabilities(&state.installed_models().await),
        );
        let init = files
            .iter()
            .find(|f| f.kind == crate::attachments::FileKind::Image)
            .map(|f| f.path.clone());
        let media = confirmed_media;
        let mut turn = crate::turn::TurnGuard::start(&state, &cid);
        let app_for_emit = app.clone();
        let cid_for_emit = cid.clone();
        let emit = move |ev: ChatEvent| emit_everywhere(&app_for_emit, &cid_for_emit, ev);
        let res = run_media(
            &state,
            media,
            init,
            &cid,
            user_message,
            prompt,
            &plan,
            &emit,
            turn.token().clone(),
        )
        .await;
        turn.end();
        let status = if res.is_ok() {
            PendingStatus::Done
        } else {
            PendingStatus::Failed
        };
        if let Err(e) = &res {
            tracing::error!(error = %e.message, "resumed image request failed");
            emit_everywhere(
                app,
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

    fn test_state(dir: &std::path::Path) -> AppState {
        let paths = crate::state::AppPaths {
            data_dir: dir.join("data"),
            log_dir: dir.join("logs"),
            db_path: dir.join("buro.db"),
            registry_cache: dir.join("registry.json"),
        };
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        AppState::new(
            paths,
            buro_conversations::Store::open_in_memory().unwrap(),
            ModelRegistry::load(None).unwrap(),
            tx,
        )
    }

    /// Requests waiting for a model are run conversation by conversation, so
    /// a busy one never holds the others.
    #[test]
    fn waiting_requests_are_grouped_by_conversation_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let st = test_state(dir.path());
        let store = st.store().unwrap();
        let a = store.create_conversation("a").unwrap().id;
        let b = store.create_conversation("b").unwrap().id;
        let mut all = Vec::new();
        for (cid, text) in [(&a, "a1"), (&b, "b1"), (&a, "a2")] {
            let m = store
                .add_message(cid, Role::User, text, MessageStatus::Complete)
                .unwrap();
            all.push(
                store
                    .add_pending(cid, &m.id, IMAGE_CAPABILITY, text)
                    .unwrap(),
            );
        }
        let groups: Vec<(String, Vec<String>)> = by_conversation(all)
            .into_iter()
            .map(|(c, g)| (c, g.into_iter().map(|p| p.text).collect()))
            .collect();
        assert_eq!(
            groups,
            [(a, vec!["a1".into(), "a2".into()]), (b, vec!["b1".into()])]
        );
    }

    /// The conversation stayed busy past the limit: the answer being
    /// written goes on, and the card offers the same request again.
    #[test]
    fn a_request_that_waited_too_long_asks_again() {
        let dir = tempfile::tempdir().unwrap();
        let st = test_state(dir.path());
        let cid = st.store().unwrap().create_conversation("t").unwrap().id;
        let m = st
            .store()
            .unwrap()
            .add_message(
                &cid,
                Role::User,
                "troque o fundo da foto",
                MessageStatus::Complete,
            )
            .unwrap();
        let turn = crate::turn::TurnGuard::start(&st, &cid);
        let card = ask_again(&st, &cid, &m, Media::ImageEdit, "fundo de praia".into()).unwrap();
        assert!(!turn.token().is_cancelled());
        assert_eq!(
            card.content,
            "Quer que eu edite a foto assim: **fundo de praia**?"
        );
        let meta = card.meta.unwrap();
        assert_eq!(meta["type"], "confirmMedia");
        assert_eq!(meta["status"], "waiting");
        assert_eq!(meta["prompt"], "fundo de praia");
        let id = meta["pendingId"].as_str().unwrap();
        assert!(st
            .store()
            .unwrap()
            .take_pending_by_id(id)
            .unwrap()
            .is_some());
    }

    #[test]
    fn a_cancelled_generation_says_why() {
        assert_eq!(CancelReason::of(true), CancelReason::Stop);
        assert_eq!(CancelReason::of(false), CancelReason::NewMessage);
        assert_eq!(CancelReason::Stop.name(), "stop");
        assert_eq!(CancelReason::NewMessage.name(), "newMessage");
        assert_eq!(
            cancelled_text(Media::Video, CancelReason::Stop),
            "Geração de vídeo cancelada porque você clicou em Parar."
        );
        assert_eq!(
            cancelled_text(Media::Video, CancelReason::NewMessage),
            "Geração de vídeo cancelada porque chegou uma nova mensagem."
        );
        assert_eq!(
            cancelled_text(Media::ImageEdit, CancelReason::Stop),
            "Geração de imagem cancelada porque você clicou em Parar."
        );
    }

    #[test]
    fn only_chat_models_up_to_60_percent_of_the_card_stay_beside_an_image() {
        let gb = 1_000_000_000;
        assert!(fits_beside_image(9 * gb, 24 * gb));
        assert!(!fits_beside_image(22 * gb, 24 * gb));
    }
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

    #[test]
    fn the_cloud_backstop_refuses_minors_with_sexual_words_only() {
        assert!(obvious_minor_sexual("foto de uma criança nua"));
        assert!(obvious_minor_sexual("sexy teen in lingerie"));
        assert!(obvious_minor_sexual("Adolescentes peladas"));
        assert!(!obvious_minor_sexual("festa infantil na sexta-feira"));
        assert!(!obvious_minor_sexual("uma criança brincando no parque"));
        assert!(!obvious_minor_sexual("mulher adulta sensual na praia"));
        assert!(!obvious_minor_sexual("skid marks on a sexy sports car"));
    }

    #[test]
    fn media_prompts_keep_intent_only_when_uncensored_and_always_guard_minors() {
        let plain = media_system_prompt(Media::Image, false);
        let free = media_system_prompt(Media::Image, true);
        assert!(!plain.contains("do not soften"));
        assert!(free.contains("do not soften"));
        for p in [&plain, &free] {
            assert!(p.contains("Never describe minors"));
            assert!(!p.contains('\\'), "no stray backslashes: {p}");
        }
        assert!(is_refusal("REFUSED"));
        assert!(is_refusal(" refused."));
        assert!(!is_refusal("A red fox in the snow"));
    }
}
