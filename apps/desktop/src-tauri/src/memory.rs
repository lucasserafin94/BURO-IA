//! Memory connector: how a chat model is split between GPU memory (fast)
//! and system RAM (slower). BURO measures what fits, asks before spilling
//! into RAM (unless told not to), and applies the chosen split through the
//! engine's GPU-layer control (`-ngl` of llama.cpp). Without a chosen
//! split, llama.cpp's `--fit` places as many layers as the free VRAM holds.

use crate::commands::chat::ChatEvent;
use crate::error::{CmdResult, CommandError};
use crate::model_presets::LoadSettings;
use crate::settings::MemoryMode;
use crate::state::{AppState, RuntimeModel};
use buro_conversations::{Message, MessageStatus, Role};
use buro_core::RuntimeKind;
use buro_llama::prompt_cache::checkpoint_bytes;
use buro_llama::{LaunchSettings, LoadOverrides, PromptCache, Tuning, ALL_GPU_LAYERS};
use buro_runtime::{KvCacheType, LoadedModel, RuntimeAdapter};
use serde::Serialize;
use std::time::Duration;
use tauri::{AppHandle, State};
use tokio_util::sync::CancellationToken;

pub const MEMORY_CAPABILITY: &str = "MEMORY_SPLIT";
/// Longest wait for an answer in progress before applying a new split.
const SPLIT_WAIT: Duration = Duration::from_secs(120);
/// VRAM kept free for the desktop and the runtime's own buffers.
const VRAM_HEADROOM: f64 = 0.92;
/// Kept free on top of the VRAM the driver reports free right now.
const LIVE_VRAM_RESERVE: u64 = 512 * 1024 * 1024;
/// Context length the catalog's `memoryRequired` estimates assume.
const CATALOG_CONTEXT: u32 = 4096;
/// Kept free on the GPU when MoE experts go to RAM (staging buffers).
const MOE_MARGIN: u64 = 512 * 1024 * 1024;
/// GPU memory beyond weights and KV cache (compute buffers), measured
/// under 0.5 GB on 27B–35B models at 8k tokens; kept on the safe side.
const COMPUTE_RESERVE: u64 = 1 << 30;
/// Free VRAM needed on top of the plan for `-ub 1024` ([`Tuning::big_batch`]):
/// the output buffer grows with the vocabulary (Gemma 3: 262k tokens).
const BIG_BATCH_ROOM: u64 = 3 << 29;
/// Speculative decoding with the MTP head: its own context and buffers
/// (measured 0.9 GB on Qwen 3.8 27B).
const MTP_RESERVE: u64 = 1 << 30;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuStatus {
    pub name: String,
    pub total: u64,
    /// Live free VRAM when the driver reports it (NVIDIA), else `None`.
    pub free: Option<u64>,
    pub integrated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedSplit {
    pub name: String,
    pub size: u64,
    pub size_vram: u64,
    pub size_ram: u64,
    /// Share of the model running on the GPU(s), 0–100.
    pub gpu_percent: u8,
    /// User-chosen share for this model, if any.
    pub chosen_percent: Option<u8>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryStatus {
    pub gpus: Vec<GpuStatus>,
    /// VRAM of the one GPU chat models run on, as BURO budgets it.
    pub vram_total: u64,
    pub ram_total: u64,
    pub ram_available: u64,
    pub loaded: Vec<LoadedSplit>,
    pub mode: MemoryMode,
}

/// The one GPU the engine puts a chat model on. It never splits a model over
/// two cards (`buro_llama::pick_device` passes a single `--device`), so two
/// 24 GB cards hold a 24 GB model, not a 48 GB one. A CUDA build only sees
/// NVIDIA cards, whatever else is in the PC. An integrated GPU shares the RAM
/// and counts only when it is the only one.
pub fn engine_gpu(
    hw: &buro_hardware::HardwareProfile,
    cuda: bool,
) -> Option<&buro_hardware::GpuInfo> {
    let best = if cuda {
        hw.gpus
            .iter()
            .filter(|g| g.backends.contains(&buro_hardware::Backend::Cuda))
            .max_by_key(|g| (!g.integrated, g.vram_total.unwrap_or(0)))
            .or_else(|| hw.best_gpu())
    } else {
        hw.best_gpu()
    };
    best.filter(|g| !g.integrated || g.unified_memory && hw.gpus.len() == 1)
}

fn runs_on_cuda(state: &AppState) -> bool {
    state
        .llamacpp
        .installed_package()
        .is_some_and(|p| p.backend == buro_llama::LlamaBackend::Cuda)
}

/// Name of [`engine_gpu`] on this PC, as the drivers report it.
pub fn engine_gpu_name(state: &AppState) -> Option<String> {
    let hw = state.cached_hardware()?;
    engine_gpu(&hw, runs_on_cuda(state)).map(|g| g.model.clone())
}

/// Whether [`engine_gpu`] has no memory of its own (Apple Silicon, a PC with
/// only an integrated GPU): what a model takes there is RAM.
fn gpu_shares_ram(state: &AppState) -> bool {
    state
        .cached_hardware()
        .is_some_and(|h| engine_gpu(&h, runs_on_cuda(state)).is_some_and(|g| g.unified_memory))
}

/// VRAM models may use on [`engine_gpu`]; 0 without one.
fn static_budget_of(gpu: Option<&buro_hardware::GpuInfo>) -> u64 {
    let total = gpu.and_then(|g| g.vram_total).unwrap_or(0);
    (total as f64 * VRAM_HEADROOM) as u64
}

fn vram_budget(state: &AppState) -> u64 {
    state
        .cached_hardware()
        .map_or(0, |h| static_budget_of(engine_gpu(&h, runs_on_cuda(state))))
}

/// VRAM free right now on the GPU called `gpu`. Two equal cards have the same
/// name, and the driver and CUDA may number them differently: the fuller one
/// counts, so a plan never relies on memory the other card has. `None`
/// without a live reading of that GPU (only NVIDIA reports one).
pub fn free_on_gpu(live: &[buro_hardware::GpuMemory], gpu: Option<&str>) -> Option<u64> {
    let gpu = gpu?;
    live.iter()
        .filter(|g| g.name.eq_ignore_ascii_case(gpu))
        .map(|g| g.free)
        .min()
}

/// Memory to run a model at the catalog's context: the estimate from its
/// installed files when it is lower than the catalog's (else size + 20%).
/// [`plan_memory`] adds the rest of the context window, which llama.cpp
/// allocates up front.
fn base_bytes(state: &AppState, model: &RuntimeModel, kv_per_token: Option<u64>, mtp: bool) -> u64 {
    let catalog = state
        .registry
        .read()
        .ok()
        .and_then(|r| {
            r.match_install_ref(&model.model.name)
                .map(|(_, v)| v.memory_required)
        })
        .unwrap_or(model.model.size / 10 * 12);
    if model.model.size == 0 {
        return catalog;
    }
    catalog.min(files_estimate(model.model.size, kv_per_token, mtp))
}

/// The "Automático" context of a local llama.cpp model (see
/// [`pick_local_context`]), planned on the GPU's static budget, not what is
/// free right now, so it is the same every turn and the model is not
/// reloaded. A model split by hand, no GPU, or an unknown cache size keep
/// [`crate::context_auto::LOCAL_AUTO_FALLBACK`].
pub fn auto_context_local(
    state: &AppState,
    settings: &crate::settings::AppSettings,
    name: &str,
    model_max: Option<u32>,
    load: &LoadSettings,
) -> u32 {
    use crate::context_auto::{cached, LocalKey, LOCAL_AUTO_FALLBACK};
    let info = state.llamacpp.model_info(name).ok();
    let max = model_max
        .or_else(|| info.as_ref().and_then(|i| i.context_length))
        .unwrap_or(LOCAL_AUTO_FALLBACK);
    let fallback = LOCAL_AUTO_FALLBACK.min(max);
    let split_by_hand =
        settings.model_gpu_percent.contains_key(name) || load.gpu_layer_count().is_some();
    let budget = vram_budget(state).saturating_sub(LIVE_VRAM_RESERVE);
    let (Some(info), Some(size)) = (info, state.llamacpp.model_size(name)) else {
        return fallback;
    };
    let Some(kv) = info.kv_bytes_per_token.filter(|k| *k > 0) else {
        return fallback;
    };
    if split_by_hand || budget == 0 {
        return fallback;
    }
    let ram = match settings.memory_mode {
        MemoryMode::AllowRam => state.cached_hardware().map_or(0, |h| h.ram_available),
        _ => 0,
    };
    let cache = load.planned_cache();
    let key = LocalKey {
        max,
        budget,
        ram,
        size,
        cache,
    };
    cached(name, key, || {
        let model = RuntimeModel {
            runtime: RuntimeKind::LlamaCpp,
            model: buro_runtime::InstalledModel {
                name: name.to_string(),
                size,
                digest: None,
                family: None,
                parameter_size: None,
                quantization: None,
                modified_at: None,
            },
        };
        pick_local_context(&LocalAutoInputs {
            base: base_bytes(state, &model, Some(kv), info.mtp_layers > 0),
            kv_per_token: kv,
            budget,
            ram,
            expert_bytes: &info.expert_bytes,
            projector: state.llamacpp.projector_bytes(name),
            cache,
            max,
        })
    })
}

/// GPU memory the automatic context leaves free on top of the static
/// budget: other programs (the desktop, a browser) hold 1–2 GB, and the
/// load is planned again on what is free then.
const AUTO_VRAM_MARGIN: u64 = 3 << 29;
/// Largest automatic context when part of the model runs from RAM.
const AUTO_RAM_CONTEXT_CAP: u32 = 16_384;

/// What [`pick_local_context`] plans with.
#[derive(Debug, Clone)]
pub struct LocalAutoInputs<'a> {
    /// Memory at the catalog's context ([`base_bytes`]).
    pub base: u64,
    pub kv_per_token: u64,
    /// Static GPU budget, less the reserve kept free while it runs.
    pub budget: u64,
    /// RAM at detection when "usar memória RAM" is on, else 0.
    pub ram: u64,
    pub expert_bytes: &'a [u64],
    pub projector: u64,
    /// The cache the person forced, else `None` (f16).
    pub cache: Option<KvCacheType>,
    pub max: u32,
}

/// The largest window (see [`crate::context_auto::local_search`]) that
/// keeps the whole model on the GPU with its cache in f16 (or the one the
/// person forced: auto never trades cache precision for context), the
/// projector on the GPU, and [`AUTO_VRAM_MARGIN`] free, so the plan made on
/// the live budget at load time still fits. With "usar memória RAM" on, a
/// model that does not fit the GPU even at the smallest window counts half
/// the RAM, up to [`AUTO_RAM_CONTEXT_CAP`]: the RAM measured at detection
/// may not be free today. [`crate::context_auto::LOCAL_AUTO_FALLBACK`]
/// (capped by the maximum) when nothing fits.
pub fn pick_local_context(i: &LocalAutoInputs<'_>) -> u32 {
    use crate::context_auto::{local_search, LOCAL_AUTO_FALLBACK};
    let fallback = LOCAL_AUTO_FALLBACK.min(i.max);
    let budget = i.budget.saturating_sub(AUTO_VRAM_MARGIN);
    if budget == 0 {
        return fallback;
    }
    let cache = Some(i.cache.unwrap_or(KvCacheType::F16));
    let plan = |ctx: u32| {
        plan_memory_with(
            i.base,
            Some(i.kv_per_token),
            ctx,
            budget,
            i.expert_bytes,
            i.projector,
            cache,
        )
    };
    let on_gpu = local_search(i.max, |c| {
        let p = plan(c);
        p.tuning.whole_on_gpu && !p.tuning.projector_on_cpu
    });
    if let Some(c) = on_gpu {
        return c;
    }
    let ram = i.ram / 2;
    if ram == 0 {
        return fallback;
    }
    local_search(i.max.min(AUTO_RAM_CONTEXT_CAP), |c| {
        plan(c).total <= budget + ram
    })
    .unwrap_or(fallback)
}

/// Memory at [`CATALOG_CONTEXT`] from the installed files (weights and
/// vision projector), the f16 cache and the compute buffers. The catalog
/// rounds up a lot for some models (Qwen 3.6 35B: 28.7 GB listed, about
/// 22.6 GB measured): planning with it kept 15 layers of experts in RAM
/// instead of 3 and cut the speed in half.
pub fn files_estimate(size: u64, kv_per_token: Option<u64>, mtp: bool) -> u64 {
    size + COMPUTE_RESERVE
        + if mtp { MTP_RESERVE } else { 0 }
        + kv_per_token.unwrap_or(0) * u64::from(CATALOG_CONTEXT)
}

/// KV cache for the tokens of `num_ctx` beyond [`CATALOG_CONTEXT`], with
/// `kv_per_token` given for an f16 cache and stored as `cache`.
pub fn context_bytes(kv_per_token: Option<u64>, num_ctx: u32, cache: KvCacheType) -> u64 {
    cache.from_f16(kv_per_token.unwrap_or(0)) * u64::from(num_ctx.saturating_sub(CATALOG_CONTEXT))
}

/// How a model is laid out in memory and what that costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryPlan {
    pub tuning: Tuning,
    /// GPU memory the model needs with this plan.
    pub vram: u64,
    /// GPU plus system memory.
    pub total: u64,
}

/// Picks the KV cache type and, for Mixture-of-Experts models, how many
/// layers keep their experts in RAM, so the model fits in `budget` bytes of
/// VRAM:
/// 1. everything fits with an f16 cache: nothing changes;
/// 2. otherwise the cache goes to q8_0 (half the memory, quality nearly
///    unchanged);
/// 3. still too big and MoE: the experts of the first N layers (`--n-cpu-moe`)
///    go to RAM, N as small as possible. Attention, the shared weights and
///    the cache stay on the GPU, so it stays fast: each token only reads a
///    few experts.
///
/// Dense models that still do not fit are split by layers as before.
/// `budget == 0` (no GPU) changes nothing.
#[cfg(test)]
pub fn plan_memory(
    base: u64,
    kv_per_token: Option<u64>,
    num_ctx: u32,
    budget: u64,
    expert_bytes: &[u64],
    projector: u64,
) -> MemoryPlan {
    plan_memory_with(
        base,
        kv_per_token,
        num_ctx,
        budget,
        expert_bytes,
        projector,
        None,
    )
}

/// [`plan_memory`] with the KV cache type the person chose for the model
/// (`forced_cache`): the cache step is skipped, the other steps (projector,
/// experts in RAM) still make it fit.
pub fn plan_memory_with(
    base: u64,
    kv_per_token: Option<u64>,
    num_ctx: u32,
    budget: u64,
    expert_bytes: &[u64],
    projector: u64,
    forced_cache: Option<KvCacheType>,
) -> MemoryPlan {
    let with = |cache| base + context_bytes(kv_per_token, num_ctx, cache);
    let roomy = |vram: u64| budget > 0 && vram + BIG_BATCH_ROOM <= budget;
    let first = forced_cache.unwrap_or(KvCacheType::F16);
    let f16 = with(first);
    if budget == 0 || f16 <= budget {
        return MemoryPlan {
            tuning: Tuning {
                cache: first,
                // The bigger compute buffer needs real room; never on CPU.
                big_batch: roomy(f16),
                whole_on_gpu: budget > 0,
                ..Tuning::default()
            },
            vram: f16,
            total: f16,
        };
    }
    // The vision projector goes first: only reading a picture gets slower
    // (Qwen 3.6 35B MoE: 111 → 141 tok/s with it in RAM).
    let projector = projector.min(f16);
    if projector > 0 && f16 - projector <= budget {
        let vram = f16 - projector;
        return MemoryPlan {
            tuning: Tuning {
                cache: first,
                projector_on_cpu: true,
                whole_on_gpu: true,
                big_batch: roomy(vram),
                ..Tuning::default()
            },
            vram,
            total: f16,
        };
    }
    let cache = forced_cache.unwrap_or(KvCacheType::Q8_0);
    let q8 = with(cache);
    let mut plan = MemoryPlan {
        tuning: Tuning {
            cache,
            projector_on_cpu: projector > 0,
            ..Tuning::default()
        },
        vram: q8.saturating_sub(projector),
        total: q8,
    };
    if plan.vram <= budget {
        plan.tuning.whole_on_gpu = true;
        return plan;
    }
    if !expert_bytes.iter().any(|b| *b > 0) {
        return plan;
    }
    // Experts in RAM need staging buffers on the GPU too.
    let overflow = plan.vram - budget + MOE_MARGIN;
    let (mut moved, mut layers) = (0u64, 0u32);
    for b in expert_bytes {
        if moved >= overflow {
            break;
        }
        moved += b;
        layers += 1;
    }
    plan.tuning.cpu_moe_layers = Some(layers);
    plan.vram = plan.vram.saturating_sub(moved);
    plan
}

/// RAM llama-server may keep prompts in with this plan: sized from what stays
/// free once the part of the model outside the GPU is loaded, so the two
/// together never pass `free_ram`. `gpu_layers`: the person's own split;
/// `budget` and `free_ram`: see [`ram_side`].
pub fn prompt_cache_for(
    plan: &MemoryPlan,
    budget: u64,
    gpu_layers: Option<u32>,
    total_layers: Option<u32>,
    free_ram: u64,
    kv_per_token: Option<u64>,
    num_ctx: u32,
) -> PromptCache {
    // A share that cannot be told counts as all in RAM.
    let on_gpu = override_vram(plan, gpu_layers, total_layers)
        .unwrap_or(0)
        .min(budget);
    let in_ram = plan.total.saturating_sub(on_gpu);
    let kv = kv_per_token.map(|kv| plan.tuning.cache.from_f16(kv));
    PromptCache::sized(
        free_ram.saturating_sub(in_ram),
        checkpoint_bytes(kv, num_ctx),
    )
}

/// What [`prompt_cache_for`] counts with: the VRAM that spares RAM, and the
/// RAM free once the loaded models go. On a GPU that shares the RAM
/// ([`gpu_shares_ram`]) a model takes all of its size from it.
fn ram_side(shared: bool, budget: u64, ram_available: u64, loaded: &[LoadedModel]) -> (u64, u64) {
    if shared {
        let held: u64 = loaded.iter().map(|m| m.size).sum();
        (0, ram_available + held)
    } else {
        (budget, ram_free(ram_available, loaded))
    }
}

/// GPU memory a load with `forced_layers` of `total_layers` on the GPU
/// takes (the plan's own estimate without them). `None` when the share
/// cannot be told (layer count unknown).
pub fn override_vram(
    plan: &MemoryPlan,
    forced_layers: Option<u32>,
    total_layers: Option<u32>,
) -> Option<u64> {
    match (forced_layers, total_layers) {
        (None, _) => Some(plan.vram),
        (Some(n), _) if n >= ALL_GPU_LAYERS => Some(plan.total),
        (Some(n), Some(t)) if t > 0 => {
            Some((u128::from(plan.total) * u128::from(n.min(t)) / u128::from(t)) as u64)
        }
        _ => None,
    }
}

/// The warning shown when the person's load settings likely do not fit
/// the GPU memory free now (`None` when they fit or there is no GPU). The
/// model is still loaded as asked: the person chose it.
pub fn override_warning(needed_vram: u64, budget: u64) -> Option<String> {
    (budget > 0 && needed_vram > budget).then(|| {
        format!(
            "Os ajustes de carregamento deste modelo (Configurações → Modelos) provavelmente não \
             cabem na placa de vídeo: pedem cerca de {} e há {} livres. O BURO carrega assim \
             mesmo, mas pode ficar lento ou falhar; se acontecer, volte os campos de carregamento \
             para \"Automático\".",
            format_gb(needed_vram),
            format_gb(budget)
        )
    })
}

/// Whether the running server already runs `name` as asked (context and
/// the person's load settings), so it keeps its memory choices. A changed
/// load setting gets a new plan and the model loads again.
pub fn keeps_running(
    running: Option<&(String, LaunchSettings)>,
    name: &str,
    num_ctx: u32,
    overrides: LoadOverrides,
) -> bool {
    running.is_some_and(|(m, s)| m == name && s.context == num_ctx && s.overrides == overrides)
}

/// VRAM a model can use right now on `gpu` ([`engine_gpu`]): what the driver
/// reports free there plus what the loaded model holds (it is replaced before
/// the answer), capped by the static budget. `None` without a live counter.
pub fn live_vram_budget(
    static_budget: u64,
    live: &[buro_hardware::GpuMemory],
    gpu: Option<&str>,
    loaded: &[LoadedModel],
) -> Option<u64> {
    let free = free_on_gpu(live, gpu)?;
    let held: u64 = loaded.iter().map(|m| m.size_vram).sum();
    Some(
        (free + held)
            .saturating_sub(LIVE_VRAM_RESERVE)
            .min(static_budget),
    )
}

/// RAM free for a model: available now plus what loaded models hold there.
pub fn ram_free(ram_available: u64, loaded: &[LoadedModel]) -> u64 {
    ram_available
        + loaded
            .iter()
            .map(|m| m.size.saturating_sub(m.size_vram))
            .sum::<u64>()
}

/// Stops the engine's server when it holds another model, so the active
/// model has the whole GPU (the engine runs one model at a time).
pub async fn keep_only(state: &AppState, model: &str) {
    // Not `active_model`: it waits for a load or a model switch (minutes).
    if let Some((active, _)) = state.llamacpp.current_model() {
        // Still answering someone (the chat, another app through the local
        // API): the next load waits for it instead of cutting it.
        if active != model
            && matches!(
                state
                    .llamacpp
                    .unload_when_free(&active, Duration::ZERO, &CancellationToken::new())
                    .await,
                Ok(true)
            )
        {
            tracing::info!(unloaded = %active, active = %model, "freed GPU for the active model");
        }
    }
}

/// Largest GPU share (%) that fits, given the budget.
pub fn fitting_percent(needed: u64, budget: u64) -> u8 {
    if needed == 0 || budget >= needed {
        return 100;
    }
    ((budget as f64 / needed as f64) * 100.0)
        .floor()
        .clamp(0.0, 100.0) as u8
}

/// Layers to put on the GPU for a percentage.
pub fn layers_for(percent: u8, total_layers: u32) -> u32 {
    ((total_layers as f64) * f64::from(percent) / 100.0).round() as u32
}

/// GPU layers the user chose for a model (`None` = runtime default): its
/// load setting first, else the share chosen in the memory panel.
pub async fn gpu_layers_for(state: &AppState, name: &str) -> Option<u32> {
    if let Some(n) = crate::model_presets::preset_for(state, name)
        .load
        .gpu_layer_count()
    {
        return Some(n);
    }
    let pct = state
        .settings()
        .ok()?
        .model_gpu_percent
        .get(name)
        .copied()?;
    let layers = state.llamacpp.layer_count(name).await.ok().flatten()?;
    Some(layers_for(pct, layers))
}

pub enum Decision {
    /// Run with this many GPU layers (`None` = runtime default).
    Run(Option<u32>),
    /// Run, telling the user first why it will be slower.
    RunWithNotice(Option<u32>, String),
    /// Ask the user first (card posted, request parked).
    Asked(Box<Message>),
    /// GPU-only mode and the model does not fit.
    Refused(String),
}

/// How to load `model` right after the app opens, without asking anything
/// (`Some(gpu layers)`), or `None` to leave it to the first message, which
/// may ask: only a split the person already chose, or a model that fits the
/// card as it is now (experts of a MoE model in RAM included, which the chat
/// also does without asking). Sets the same cache choices as [`decide`], so
/// the first message reuses the loaded server.
pub async fn preload_split(state: &AppState, model: &RuntimeModel) -> Option<Option<u32>> {
    if model.runtime != RuntimeKind::LlamaCpp {
        return None;
    }
    let settings = state.settings().ok()?;
    let name = &model.model.name;
    let layers = state.llamacpp.layer_count(name).await.ok().flatten();
    let static_budget = vram_budget(state);
    // No GPU: nothing to gain from loading into RAM ahead of time.
    if static_budget == 0 {
        return None;
    }
    let load = crate::model_presets::preset_for(state, name).load;
    crate::model_presets::sync_engine(state, name, &load);
    let num_ctx = crate::model_presets::context_for(state, &settings, name);
    let info = state.llamacpp.model_info(name).ok();
    let kv = info.as_ref().and_then(|i| i.kv_bytes_per_token);
    let loaded = state.llamacpp.loaded_models().await.unwrap_or_default();
    let live = tokio::task::spawn_blocking(buro_hardware::live_gpu_memory)
        .await
        .unwrap_or_default();
    let gpu = engine_gpu_name(state);
    let budget =
        live_vram_budget(static_budget, &live, gpu.as_deref(), &loaded).unwrap_or(static_budget);
    let experts = info
        .as_ref()
        .map(|i| i.expert_bytes.as_slice())
        .unwrap_or(&[]);
    let mtp = info.as_ref().is_some_and(|i| i.mtp_layers > 0);
    let base = base_bytes(state, model, kv, mtp);
    let chosen = settings.model_gpu_percent.get(name).copied();
    let forced = load.gpu_layer_count();
    let mut plan = plan_memory_with(
        base,
        kv,
        num_ctx,
        budget,
        if chosen.is_some() || forced.is_some() {
            &[]
        } else {
            experts
        },
        state.llamacpp.projector_bytes(name),
        load.planned_cache(),
    );
    let (own_vram, free_ram) = ram_side(
        gpu_shares_ram(state),
        budget,
        buro_hardware::live_ram().1,
        &loaded,
    );
    plan.tuning.prompt_cache = Some(prompt_cache_for(
        &plan,
        own_vram,
        forced.or_else(|| Some(layers_for(chosen?, layers?))),
        layers,
        free_ram,
        kv,
        num_ctx,
    ));
    // Load settings that may not fit wait for the first message, which
    // tells the person why.
    let split = match (forced, chosen) {
        (Some(n), _) => override_vram(&plan, Some(n), layers)
            .is_some_and(|v| override_warning(v, budget).is_none())
            .then_some(Some(n)),
        (None, Some(pct)) => Some(layers.map(|l| layers_for(pct, l))),
        (None, None) if fitting_percent(plan.vram, budget) >= 100 => Some(None),
        (None, None) => None,
    };
    if split.is_some() {
        state.llamacpp.set_tuning(name, plan.tuning);
    }
    split
}

/// What [`decide`] measures for a model before choosing.
struct Measured {
    num_ctx: u32,
    layers: Option<u32>,
    loaded: Vec<LoadedModel>,
    static_budget: u64,
    budget: u64,
    /// Layers with experts (MoE), for the notice.
    expert_layers: usize,
    /// GPU share the user chose for this model.
    chosen: Option<u8>,
    /// GPU layers of the model's load settings.
    forced_layers: Option<u32>,
    /// The model's load settings.
    load: LoadSettings,
    plan: MemoryPlan,
    /// The running server keeps serving this model as it is (same context
    /// and load settings): no load, so nothing to refuse or warn about. A
    /// loaded model whose settings changed loads again and is checked.
    reused: bool,
}

impl Measured {
    /// RAM the load needs: what does not go to the GPU. With GPU layers
    /// the person set, the GPU holds their share (all of it with 0 layers
    /// in RAM), not the whole budget.
    fn ram_needed(&self) -> u64 {
        let on_gpu = match self.forced_layers {
            Some(_) => override_vram(&self.plan, self.forced_layers, self.layers)
                .map_or(self.budget, |v| v.min(self.budget)),
            None => self.budget,
        };
        self.plan.total.saturating_sub(on_gpu)
    }

    /// Whether a load with these settings would not fit the GPU and the RAM
    /// together (not for a running model kept as it is).
    fn short_of_ram(&self, free_ram: u64) -> bool {
        !self.reused && self.ram_needed() > free_ram
    }
}

/// The decision a model with GPU layers the person set gets: run as asked,
/// with a warning when they likely do not fit (only before a load).
fn forced_layers_decision(m: &Measured, n: u32) -> Decision {
    let warning =
        override_vram(&m.plan, Some(n), m.layers).and_then(|v| override_warning(v, m.budget));
    match warning {
        Some(w) if !m.reused => Decision::RunWithNotice(Some(n), w),
        _ => Decision::Run(Some(n)),
    }
}

/// Measures the card and plans `model` on it with its load settings at
/// `context` (its own setting when `None`), and (`apply`) gives the engine
/// the plan's cache choices for its next start.
async fn measure_and_plan(
    state: &AppState,
    settings: &crate::settings::AppSettings,
    model: &RuntimeModel,
    apply: bool,
    context: Option<u32>,
) -> Measured {
    let name = &model.model.name;
    let load = crate::model_presets::preset_for(state, name).load;
    if apply {
        crate::model_presets::sync_engine(state, name, &load);
    }
    let layers = state.llamacpp.layer_count(name).await.ok().flatten();
    let num_ctx =
        context.unwrap_or_else(|| crate::model_presets::context_for(state, settings, name));
    let info = state.llamacpp.model_info(name).ok();
    let kv = info.as_ref().and_then(|i| i.kv_bytes_per_token);
    let loaded = state.llamacpp.loaded_models().await.unwrap_or_default();
    let static_budget = vram_budget(state);
    let live = tokio::task::spawn_blocking(buro_hardware::live_gpu_memory)
        .await
        .unwrap_or_default();
    let gpu = engine_gpu_name(state);
    let budget =
        live_vram_budget(static_budget, &live, gpu.as_deref(), &loaded).unwrap_or(static_budget);
    let experts = info
        .as_ref()
        .map(|i| i.expert_bytes.as_slice())
        .unwrap_or(&[]);
    let mtp = info.as_ref().is_some_and(|i| i.mtp_layers > 0);
    let base = base_bytes(state, model, kv, mtp);
    // A model the user split by hand keeps its layers; only the cache type
    // is chosen for it.
    let chosen = settings.model_gpu_percent.get(name).copied();
    let forced_layers = load.gpu_layer_count();
    let mut plan = plan_memory_with(
        base,
        kv,
        num_ctx,
        budget,
        if chosen.is_some() || forced_layers.is_some() {
            &[]
        } else {
            experts
        },
        state.llamacpp.projector_bytes(name),
        load.planned_cache(),
    );
    let (own_vram, free_ram) = ram_side(
        gpu_shares_ram(state),
        budget,
        buro_hardware::live_ram().1,
        &loaded,
    );
    plan.tuning.prompt_cache = Some(prompt_cache_for(
        &plan,
        own_vram,
        forced_layers.or_else(|| Some(layers_for(chosen?, layers?))),
        layers,
        free_ram,
        kv,
        num_ctx,
    ));
    // A server already running this model at this context, with these load
    // settings, keeps its choices: free VRAM moves with what it holds, and
    // a restart costs more than it saves.
    // Not `active_model`: it waits for a load in progress (minutes).
    let running = state.llamacpp.current_model();
    let overrides = state
        .llamacpp
        .effective_overrides(name, load.engine_overrides());
    let reused = keeps_running(running.as_ref(), name, num_ctx, overrides);
    if apply && !reused {
        state.llamacpp.set_tuning(name, plan.tuning);
    }
    Measured {
        num_ctx,
        layers,
        loaded,
        static_budget,
        budget,
        expert_layers: experts.iter().filter(|b| **b > 0).count(),
        chosen,
        forced_layers,
        load,
        plan,
        reused,
    }
}

/// The warning for `name`'s saved load settings with the memory free now
/// (the "Carregamento" form shows it), `None` when they likely fit.
pub async fn load_warning(state: &AppState, name: &str) -> Option<String> {
    let load = crate::model_presets::preset_for(state, name).load;
    if !load.affects_memory() {
        return None;
    }
    let installed = state.llamacpp.list_models().await.ok()?;
    let model = RuntimeModel {
        runtime: RuntimeKind::LlamaCpp,
        model: installed.into_iter().find(|m| m.name == name)?,
    };
    let settings = state.settings().ok()?;
    let m = measure_and_plan(state, &settings, &model, false, None).await;
    let free_ram = ram_free(buro_hardware::live_ram().1, &m.loaded);
    if m.short_of_ram(free_ram) {
        return Some(format!(
            "Com estes ajustes de carregamento o modelo precisa de cerca de {}, mais do que a \
             placa de vídeo ({} livres) e a memória RAM ({} livres) juntas: ele não vai \
             carregar. Diminua o contexto ou volte os campos para \"Automático\".",
            format_gb(m.plan.total),
            format_gb(m.budget),
            format_gb(free_ram)
        ));
    }
    override_vram(&m.plan, m.forced_layers, m.layers).and_then(|v| override_warning(v, m.budget))
}

/// For a load that cannot ask anything (the local API for other apps):
/// the same memory plan as the chat, at the context the client asked for,
/// so the server is not started with the defaults and then reused by the
/// chat. `Err` with the reason when the model does not fit in the memory
/// free now, or in the "GPU only" mode when it would need RAM.
pub async fn apply_plan(
    state: &AppState,
    model: &RuntimeModel,
    context: u32,
) -> Result<(), String> {
    if model.runtime != RuntimeKind::LlamaCpp {
        return Ok(());
    }
    let settings = state.settings().map_err(|e| e.message)?;
    let m = measure_and_plan(state, &settings, model, true, Some(context)).await;
    let free_ram = ram_free(buro_hardware::live_ram().1, &m.loaded);
    api_load_check(&m, free_ram, settings.memory_mode == MemoryMode::GpuOnly)
}

/// Whether a load for the local API may go ahead with plan `m`: the same
/// limits as [`decide`], without asking.
fn api_load_check(m: &Measured, free_ram: u64, gpu_only: bool) -> Result<(), String> {
    if m.short_of_ram(free_ram) {
        return Err(format!(
            "precisa de cerca de {:.1} GB com o contexto de {} mil tokens, mas agora há {:.1} GB              livres na placa de vídeo e {:.1} GB na memória RAM; peça um num_ctx menor",
            m.plan.total as f64 / 1e9,
            m.num_ctx / 1024,
            m.budget as f64 / 1e9,
            free_ram as f64 / 1e9
        ));
    }
    if gpu_only && !fits_the_card(m) {
        return Err(format!(
            "o modo \"só placa de vídeo\" está ligado e este modelo não cabe inteiro na placa              de vídeo com o contexto de {} mil tokens",
            m.num_ctx / 1024
        ));
    }
    Ok(())
}

/// How a model would load with the memory free right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitNow {
    /// Whole on the GPU.
    Gpu,
    /// GPU and RAM together.
    WithRam,
    /// Not even with the RAM (or "GPU only" is on and it needs RAM).
    No,
}

/// How `model` would load now, with the same plan [`decide`] uses, without
/// changing anything (no tuning is applied). Cloud models count as fitting.
pub async fn fit_now(state: &AppState, model: &RuntimeModel) -> FitNow {
    if model.runtime != RuntimeKind::LlamaCpp {
        return FitNow::Gpu;
    }
    let Ok(settings) = state.settings() else {
        return FitNow::No;
    };
    let m = measure_and_plan(state, &settings, model, false, None).await;
    let free_ram = ram_free(buro_hardware::live_ram().1, &m.loaded);
    fit_of(&m, free_ram, settings.memory_mode == MemoryMode::GpuOnly)
}

fn fit_of(m: &Measured, free_ram: u64, gpu_only: bool) -> FitNow {
    if m.short_of_ram(free_ram) {
        FitNow::No
    } else if fits_the_card(m) {
        FitNow::Gpu
    } else if gpu_only {
        FitNow::No
    } else {
        FitNow::WithRam
    }
}

/// Whether the plan runs the model on the GPU alone, as [`decide`] requires
/// in the "GPU only" mode. A split the user chose counts as fitting.
fn fits_the_card(m: &Measured) -> bool {
    m.chosen.is_some()
        || m.forced_layers.is_some()
        || m.static_budget == 0
        || (fitting_percent(m.plan.vram, m.budget) >= 100 && m.plan.tuning.cpu_moe_layers.is_none())
}

/// Decides how to load `model` for a turn.
pub async fn decide(
    state: &AppState,
    model: &RuntimeModel,
    conversation_id: &str,
    user_message: &Message,
) -> CmdResult<Decision> {
    if model.runtime != RuntimeKind::LlamaCpp {
        return Ok(Decision::Run(None));
    }
    let settings = state.settings()?;
    let measured = measure_and_plan(state, &settings, model, true, None).await;
    let free_ram = ram_free(buro_hardware::live_ram().1, &measured.loaded);
    let short_of_ram = measured.short_of_ram(free_ram);
    let Measured {
        num_ctx,
        layers,
        static_budget,
        budget,
        expert_layers,
        chosen,
        forced_layers,
        ref load,
        ref plan,
        reused,
        ..
    } = measured;
    // Kept running as it is: no load, so no refusal or notice. A loaded
    // model whose load settings changed loads again and is checked.
    let already_loaded = reused;
    let custom = load.affects_memory();
    let needed = plan.total;
    if short_of_ram && chosen.is_none() {
        let fix = if custom {
            "diminua o contexto ou volte os ajustes de carregamento para \"Automático\" em \
             Configurações → Modelos"
        } else {
            "diminua o contexto em Configurações → Avançado"
        };
        return Ok(Decision::Refused(format!(
            "O modelo precisa de cerca de {:.1} GB com o contexto de {} mil tokens, mas agora há \
             {:.1} GB livres na placa de vídeo e {:.1} GB na memória RAM. Feche programas pesados, \
             {fix} ou escolha um modelo menor.",
            needed as f64 / 1e9,
            num_ctx / 1024,
            budget as f64 / 1e9,
            free_ram as f64 / 1e9
        )));
    }
    // GPU layers the person set for this model: used as asked, with a
    // warning when they likely do not fit.
    if let Some(n) = forced_layers {
        return Ok(forced_layers_decision(&measured, n));
    }
    if let Some(pct) = chosen {
        return Ok(Decision::Run(layers.map(|l| layers_for(pct, l))));
    }

    let needed = plan.vram;
    let fit = fitting_percent(needed, budget);
    if let Some(n) = plan.tuning.cpu_moe_layers.filter(|_| fit >= 100) {
        // A MoE model larger than the GPU: its experts of `n` layers go to
        // RAM. Still quick (each token reads a few experts), so nothing to
        // choose; the user is told once, unless only the GPU may be used.
        let total_layers = expert_layers;
        let notice = format!(
            "Este modelo é maior que a placa de vídeo. Como ele é do tipo \"mistura de \
             especialistas\", o BURO deixa os especialistas de {n} das {total_layers} camadas na \
             memória RAM e todo o resto na placa: responde um pouco mais devagar do que se coubesse \
             inteiro, mas bem mais rápido do que dividir o modelo por camadas."
        );
        return Ok(match settings.memory_mode {
            MemoryMode::GpuOnly => Decision::Refused(format!(
                "Este modelo é maior que a placa de vídeo: precisaria deixar os especialistas de \
                 {n} das {total_layers} camadas na memória RAM. O modo \"só placa de vídeo\" está \
                 ligado, por isso o pedido não foi feito. Ative \"usar memória RAM\" em \
                 Configurações → Avançado ou escolha um modelo menor."
            )),
            _ if already_loaded => Decision::Run(None),
            _ => Decision::RunWithNotice(None, notice),
        });
    }
    // No GPU at all: the model runs on the CPU, nothing to ask.
    if static_budget == 0 || fit >= 100 {
        return Ok(Decision::Run(None));
    }
    // Fits when the GPU is idle: other programs are using it right now.
    // Not a reason to save a permanent split; llama.cpp fits what it can
    // and the user is told why it is slower.
    if fitting_percent(needed, static_budget) >= 100 {
        let busy = format!(
            "A placa de vídeo está com cerca de {:.1} GB ocupados por outros programas, então parte \
             do modelo vai para a memória RAM e as respostas ficam mais lentas. Feche jogos ou \
             programas pesados para voltar à velocidade normal.",
            static_budget.saturating_sub(budget) as f64 / 1e9
        );
        return Ok(match settings.memory_mode {
            MemoryMode::GpuOnly => Decision::Refused(format!(
                "{busy} (O modo \"só placa de vídeo\" está ligado, por isso o pedido não foi feito.)"
            )),
            _ if already_loaded => Decision::Run(None),
            _ => Decision::RunWithNotice(None, busy),
        });
    }
    match settings.memory_mode {
        MemoryMode::AllowRam => Ok(match override_warning(needed, budget) {
            // The person's context or cache does not fit: they are told.
            Some(w) if custom && !already_loaded => Decision::RunWithNotice(None, w),
            _ => Decision::Run(None),
        }),
        MemoryMode::GpuOnly => Ok(Decision::Refused(format!(
            "O modelo precisa de cerca de {:.1} GB, mas a placa de vídeo tem {:.1} GB livres para modelos. \
             Ative \"usar memória RAM\" em Configurações → Avançado ou escolha um modelo menor.",
            needed as f64 / 1e9,
            budget as f64 / 1e9
        ))),
        MemoryMode::Ask => {
            let store = state.store()?;
            let pending = store.add_pending(
                conversation_id,
                &user_message.id,
                MEMORY_CAPABILITY,
                &user_message.content,
            )?;
            let ram = buro_hardware::live_ram();
            let meta = split_meta(
                &pending.id,
                &model.model.name,
                needed,
                budget,
                ram.1,
                fit,
                crate::commands::chat::turn_options(),
            );
            let m = store.add_message_with_meta(
                conversation_id,
                Role::Notice,
                "Este modelo não cabe inteiro na placa de vídeo. Posso usar também a memória RAM \
                 — funciona, mas responde mais devagar.",
                MessageStatus::Complete,
                Some(meta),
            )?;
            store.set_pending_notice(&pending.id, &m.id)?;
            Ok(Decision::Asked(Box::new(m)))
        }
    }
}

#[tauri::command]
pub async fn get_memory_status(state: State<'_, AppState>) -> CmdResult<MemoryStatus> {
    let settings = state.settings()?;
    let live = tokio::task::spawn_blocking(buro_hardware::live_gpu_memory)
        .await
        .unwrap_or_default();
    let gpus: Vec<GpuStatus> = state
        .cached_hardware()
        .map(|h| {
            h.gpus
                .iter()
                .map(|g| GpuStatus {
                    free: live.iter().find(|l| l.name == g.model).map(|l| l.free),
                    name: g.model.clone(),
                    total: g.vram_total.unwrap_or(0),
                    integrated: g.integrated,
                })
                .collect()
        })
        .unwrap_or_default();
    let (ram_total, ram_available) = buro_hardware::live_ram();
    let loaded = crate::commands::models::loaded_text_models(&state).await;
    Ok(MemoryStatus {
        vram_total: vram_budget(&state),
        gpus,
        ram_total,
        ram_available,
        loaded: loaded
            .into_iter()
            .map(|m| LoadedSplit {
                gpu_percent: (m.size_vram * 100)
                    .checked_div(m.size)
                    .unwrap_or(0)
                    .min(100) as u8,
                chosen_percent: settings.model_gpu_percent.get(&m.name).copied(),
                size_ram: m.size.saturating_sub(m.size_vram),
                name: m.name,
                size: m.size,
                size_vram: m.size_vram,
            })
            .collect(),
        mode: settings.memory_mode,
    })
}

/// Sets (or clears) a model's GPU share and reloads it if it is loaded.
#[tauri::command]
pub async fn set_model_gpu_split(
    state: State<'_, AppState>,
    model: String,
    percent: Option<u8>,
) -> CmdResult<()> {
    if let Some(p) = percent {
        if !(5..=100).contains(&p) {
            return Err(CommandError::invalid(
                "A porcentagem deve ficar entre 5% e 100%.",
            ));
        }
    }
    let mut s = state.settings()?;
    match percent {
        Some(p) => {
            s.model_gpu_percent.insert(model.clone(), p);
        }
        None => {
            s.model_gpu_percent.remove(&model);
        }
    }
    state.save_settings(&s)?;
    // Apply now if loaded: unload, then load with the new split. An answer
    // in progress (the chat, another app) ends first instead of being cut.
    let loaded = crate::commands::models::loaded_text_models(&state).await;
    if loaded.iter().any(|m| m.name == model) {
        let adapter = state.llamacpp.clone();
        adapter
            .unload_when_free(&model, SPLIT_WAIT, &CancellationToken::new())
            .await?;
        let num_gpu = match percent {
            Some(p) => adapter.layer_count(&model).await?.map(|l| layers_for(p, l)),
            None => None,
        };
        let num_ctx = state
            .settings()
            .ok()
            .map(|s| crate::model_presets::context_for(&state, &s, &model));
        adapter.load_model_with(&model, num_gpu, num_ctx).await?;
    }
    state.store()?.audit(
        "user",
        "memory.split",
        Some(&model),
        "allowed",
        Some(&format!("{percent:?}")),
    )?;
    Ok(())
}

/// Meta of the "use RAM too?" card. `options`: how the parked turn ran (a
/// plain answer resumes as a plain answer, never routed again).
pub(crate) fn split_meta(
    pending_id: &str,
    model: &str,
    needed: u64,
    budget: u64,
    ram_available: u64,
    fit: u8,
    options: crate::commands::chat::TurnOptions,
) -> serde_json::Value {
    crate::commands::chat::with_turn_options(
        serde_json::json!({
            "type": "memorySplit",
            "pendingId": pending_id,
            "model": model,
            "neededBytes": needed,
            "vramBytes": budget,
            "ramAvailable": ram_available,
            "suggestedPercent": fit,
            "status": "waiting",
        }),
        options,
    )
}

/// "Não usar RAM": cancels the parked request and suggests a chat model
/// that fits entirely in VRAM.
#[tauri::command]
pub async fn decline_memory_split(
    app: AppHandle,
    state: State<'_, AppState>,
    pending_id: String,
    gpu_only_always: bool,
) -> CmdResult<()> {
    if gpu_only_always {
        let mut s = state.settings()?;
        s.memory_mode = MemoryMode::GpuOnly;
        state.save_settings(&s)?;
    }
    let p = state
        .store()?
        .take_pending_by_id(&pending_id)?
        .ok_or_else(|| CommandError::new("not_found", "Esse pedido já foi atendido."))?;
    let cid = p.conversation_id.clone();
    {
        let store = state.store()?;
        store.set_pending_status(&p.id, buro_conversations::PendingStatus::Cancelled)?;
        if let Some(notice_id) = &p.notice_message_id {
            if let Ok(mut n) = store.get_message(&cid, notice_id) {
                let mut meta = n.meta.take().unwrap_or_else(|| serde_json::json!({}));
                meta["status"] = serde_json::json!("declined");
                store.set_message_meta(notice_id, &meta)?;
                if let Ok(updated) = store.get_message(&cid, notice_id) {
                    crate::image::emit_global(&app, &cid, ChatEvent::Notice { message: updated });
                }
            }
        }
    }
    let suggestion = crate::commands::models::recommendations_for(&state, buro_core::Capability::Chat)
        .await
        .ok()
        .and_then(|v| v.top)
        .filter(|e| e.recommendation.placement == buro_recommendation::Placement::Gpu)
        .map(|e| {
            format!(
                "Ok, nada vai para a RAM. Para rodar só na placa de vídeo, escolha um modelo que caiba nela, \
                 como **{}** ({} de download) — em Configurações → Modelos ou no seletor de modelo no topo do chat.",
                e.descriptor.name,
                format_gb(e.recommendation.download_size)
            )
        })
        .unwrap_or_else(|| {
            "Ok, nada vai para a RAM. Escolha um modelo menor no seletor de modelo no topo do chat.".into()
        });
    let m = state
        .store()?
        .add_message(&cid, Role::Notice, &suggestion, MessageStatus::Complete)?;
    crate::image::emit_global(&app, &cid, ChatEvent::Notice { message: m });
    Ok(())
}

fn format_gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9).replace('.', ",")
}

/// Sets the memory mode from the side panel's connector switch.
#[tauri::command]
pub fn set_memory_mode(state: State<'_, AppState>, mode: MemoryMode) -> CmdResult<()> {
    let mut s = state.settings()?;
    s.memory_mode = mode;
    state.save_settings(&s)?;
    Ok(())
}

/// Answer to the "use RAM too?" card: saves the choice and runs the
/// parked request.
#[tauri::command]
pub async fn resolve_memory_split(
    app: AppHandle,
    state: State<'_, AppState>,
    pending_id: String,
    model: String,
    percent: u8,
    never_ask: bool,
) -> CmdResult<()> {
    if !(5..=100).contains(&percent) {
        return Err(CommandError::invalid(
            "A porcentagem deve ficar entre 5% e 100%.",
        ));
    }
    let p = state
        .store()?
        .take_pending_by_id(&pending_id)?
        .ok_or_else(|| CommandError::new("not_found", "Esse pedido já foi atendido."))?;
    let cid = p.conversation_id.clone();
    let notice = p
        .notice_message_id
        .as_ref()
        .and_then(|id| state.store().ok()?.get_message(&cid, id).ok());
    // The model the card asked about (the one picked for that message, maybe
    // by hand), not whatever the client sent nor the default model.
    let model = asked_model(notice.as_ref().and_then(|n| n.meta.as_ref()), model);
    // A plain answer ("Só responder", a Guru step) stays a plain answer.
    let options = notice
        .as_ref()
        .and_then(|n| n.meta.as_ref())
        .map(crate::commands::chat::resume_options)
        .unwrap_or_default();
    let mut s = state.settings()?;
    s.model_gpu_percent.insert(model.clone(), percent);
    if never_ask {
        s.memory_mode = MemoryMode::AllowRam;
    }
    state.save_settings(&s)?;
    if let Some(notice_id) = &p.notice_message_id {
        let store = state.store()?;
        if let Some(mut n) = notice {
            let mut meta = n.meta.take().unwrap_or_else(|| serde_json::json!({}));
            meta["status"] = serde_json::json!("resumed");
            meta["chosenPercent"] = serde_json::json!(percent);
            store.set_message_meta(notice_id, &meta)?;
            if let Ok(updated) = store.get_message(&cid, notice_id) {
                crate::image::emit_global(&app, &cid, ChatEvent::Notice { message: updated });
            }
        }
    }
    let user_message = state.store()?.get_message(&cid, &p.user_message_id)?;
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        use tauri::Manager;
        let state = app2.state::<AppState>();
        let emit_app = app2.clone();
        let emit_cid = cid.clone();
        let emit = move |ev: ChatEvent| crate::image::emit_global(&emit_app, &emit_cid, ev);
        // Resumed by a click in the desktop: the turn can show cards.
        let res = crate::delegate::desktop_turn(crate::commands::chat::orchestrate_with(
            options,
            &app2,
            &state,
            cid.clone(),
            user_message,
            Some(model),
            &emit,
        ))
        .await;
        let status = if res.is_ok() {
            buro_conversations::PendingStatus::Done
        } else {
            buro_conversations::PendingStatus::Failed
        };
        let _ = state.store().map(|s| s.set_pending_status(&p.id, status));
    });
    Ok(())
}

/// Model named in a "use RAM too?" card, else `fallback`.
fn asked_model(meta: Option<&serde_json::Value>, fallback: String) -> String {
    meta.and_then(|m| m["model"].as_str())
        .filter(|m| !m.is_empty())
        .map_or(fallback, str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Static budget of a 12 GB card, as [`auto_context_local`] gives it.
    fn twelve_gb() -> u64 {
        (12_000_000_000f64 * VRAM_HEADROOM) as u64 - LIVE_VRAM_RESERVE
    }

    fn auto_inputs(base: u64, budget: u64, ram: u64) -> LocalAutoInputs<'static> {
        LocalAutoInputs {
            base,
            kv_per_token: 100_000,
            budget,
            ram,
            expert_bytes: &[],
            projector: 0,
            cache: None,
            max: 131_072,
        }
    }

    #[test]
    fn local_auto_keeps_a_margin_and_the_f16_cache() {
        let budget = twelve_gb();
        let i = auto_inputs(7_500_000_000, budget, 0);
        let ctx = pick_local_context(&i);
        assert_eq!(ctx, 16_384);
        // What decide() plans at load time, with 1 GB less free than the
        // static budget (the desktop and a browser): still whole on the GPU,
        // f16 cache, no notice.
        let live = plan_memory_with(i.base, Some(100_000), ctx, budget - GB, &[], 0, None);
        assert!(live.tuning.whole_on_gpu);
        assert_eq!(live.tuning.cache, KvCacheType::F16);
        // Without the margin the static budget takes 32768, which the live
        // budget then only fits with a q8 cache.
        let greedy = plan_memory_with(i.base, Some(100_000), 32_768, budget, &[], 0, None);
        assert_eq!(greedy.tuning.cache, KvCacheType::F16);
        let then = plan_memory_with(i.base, Some(100_000), 32_768, budget - GB, &[], 0, None);
        assert_eq!(then.tuning.cache, KvCacheType::Q8_0);
        // A cache the person forced is planned as it is.
        let q8 = pick_local_context(&LocalAutoInputs {
            cache: Some(KvCacheType::Q8_0),
            base: 8 * GB,
            ..i.clone()
        });
        assert_eq!(q8, 16_384);
        let f16 = pick_local_context(&auto_inputs(8 * GB, budget, 0));
        assert_eq!(f16, 8192);
        // A window that only fits with the vision projector (1 GB of the
        // base) in RAM is not taken either: 16384 would, 4096 keeps it on
        // the GPU.
        let vision = LocalAutoInputs {
            base: 8_500_000_000,
            projector: GB,
            ..i.clone()
        };
        let moved = plan_memory_with(
            vision.base,
            Some(100_000),
            16_384,
            budget - AUTO_VRAM_MARGIN,
            &[],
            GB,
            None,
        );
        assert!(moved.tuning.whole_on_gpu && moved.tuning.projector_on_cpu);
        assert_eq!(pick_local_context(&vision), 4096);
        // Everything fits: the model's maximum.
        let small = pick_local_context(&auto_inputs(GB, 100 * GB, 0));
        assert_eq!(small, 131_072);
    }

    #[test]
    fn local_auto_counts_only_part_of_the_ram() {
        // 14 GB of weights on the 12 GB card, "usar memória RAM" with 20 GB
        // free at detection.
        let budget = twelve_gb();
        let ctx = pick_local_context(&auto_inputs(14 * GB, budget, 20 * GB));
        assert_eq!(ctx, AUTO_RAM_CONTEXT_CAP);
        // RAM needed at load (live budget 1 GB lower) stays under what is
        // free even with 6 GB of it taken since detection.
        let plan = plan_memory_with(14 * GB, Some(100_000), ctx, budget - GB, &[], 0, None);
        assert!(plan.total - (budget - GB) <= 14 * GB);
        // Less RAM: a smaller window, within half of it.
        let tight = pick_local_context(&auto_inputs(14 * GB, budget, 12 * GB));
        assert_eq!(tight, 8192);
        let p = plan_memory_with(14 * GB, Some(100_000), tight, budget, &[], 0, None);
        assert!(p.total <= budget - AUTO_VRAM_MARGIN + 6 * GB);
        // Without RAM, or with no room even at 4096: the old default.
        assert_eq!(pick_local_context(&auto_inputs(14 * GB, budget, 0)), 8192);
        assert_eq!(
            pick_local_context(&auto_inputs(30 * GB, budget, 4 * GB)),
            8192
        );
        // No GPU budget left after the margin.
        assert_eq!(pick_local_context(&auto_inputs(GB, GB, 0)), 8192);
        // A model whose maximum is below the default.
        let short = LocalAutoInputs {
            max: 4096,
            ..auto_inputs(30 * GB, budget, 0)
        };
        assert_eq!(pick_local_context(&short), 4096);
    }

    #[test]
    fn the_resumed_request_runs_on_the_model_the_card_asked_about() {
        let meta = serde_json::json!({ "type": "memorySplit", "model": "llamacpp:big/q4" });
        assert_eq!(
            asked_model(Some(&meta), "llamacpp:other/q4".into()),
            "llamacpp:big/q4"
        );
        assert_eq!(asked_model(None, "llamacpp:x/q4".into()), "llamacpp:x/q4");
        let none = serde_json::json!({ "type": "memorySplit" });
        assert_eq!(
            asked_model(Some(&none), "llamacpp:x/q4".into()),
            "llamacpp:x/q4"
        );
    }

    #[test]
    fn a_plain_answer_parked_on_the_ram_card_resumes_as_a_plain_answer() {
        use crate::commands::chat::{resume_options, TurnOptions};
        // "Só responder" on the video card, then qwen3.8-27b does not fit
        // the GPU: "Usar RAM" must answer, not show the video card again.
        let meta = split_meta(
            "p1",
            "llamacpp:qwen3.8-27b/q4_k_m",
            17_000_000_000,
            11_000_000_000,
            30_000_000_000,
            64,
            TurnOptions {
                chat_only: true,
                ..Default::default()
            },
        );
        assert_eq!(meta["type"], "memorySplit");
        assert_eq!(meta["pendingId"], "p1");
        assert_eq!(meta["suggestedPercent"], 64);
        assert_eq!(
            asked_model(Some(&meta), "x".into()),
            "llamacpp:qwen3.8-27b/q4_k_m"
        );
        assert!(resume_options(&meta).chat_only);
        let routed = split_meta("p2", "m", 1, 1, 1, 50, TurnOptions::default());
        assert!(!resume_options(&routed).chat_only);
        // Cards stored before the flag existed route again, as before.
        assert!(!resume_options(&serde_json::json!({ "type": "memorySplit" })).chat_only);
    }

    fn measured(plan: MemoryPlan, budget: u64, chosen: Option<u8>) -> Measured {
        Measured {
            num_ctx: 8192,
            layers: Some(40),
            loaded: Vec::new(),
            static_budget: 24 * GB,
            budget,
            expert_layers: 40,
            chosen,
            forced_layers: None,
            load: LoadSettings::default(),
            plan,
            reused: false,
        }
    }

    #[test]
    fn fit_now_follows_the_memory_free_now() {
        // Whole on the card.
        let small = plan_memory(3 * GB, Some(KV_8B), 8192, 22 * GB, &[], 0);
        assert_eq!(
            fit_of(&measured(small, 22 * GB, None), 8 * GB, false),
            FitNow::Gpu
        );
        // 20 GB with only 2 GB free on the card: needs the RAM.
        let big = plan_memory(20 * GB, None, 8192, 2 * GB, &[], 0);
        let m = measured(big, 2 * GB, None);
        assert_eq!(fit_of(&m, 40 * GB, false), FitNow::WithRam);
        // "GPU only" refuses it, and so does a short RAM.
        assert_eq!(fit_of(&m, 40 * GB, true), FitNow::No);
        assert_eq!(fit_of(&m, 4 * GB, false), FitNow::No);
    }

    #[test]
    fn the_api_plans_at_the_context_the_client_asked_for() {
        // Fits at BURO's 8k context: the f16 cache, all on the card.
        let small = plan_memory(7 * GB, Some(KV_8B), 8192, 22 * GB, &[], 0);
        assert!(api_load_check(&measured(small, 22 * GB, None), 8 * GB, true).is_ok());
        // A client asks for 512k on the same model: planned at 512k, it needs
        // the RAM too, so "GPU only" refuses it.
        let ctx = 512 * 1024;
        let big = plan_memory(7 * GB, Some(KV_8B), ctx, 22 * GB, &[], 0);
        assert_eq!(big.tuning.cache, KvCacheType::Q8_0);
        let mut m = measured(big, 22 * GB, None);
        m.num_ctx = ctx;
        let err = api_load_check(&m, 64 * GB, true).unwrap_err();
        assert!(err.contains("512 mil tokens"), "{err}");
        assert!(api_load_check(&m, 64 * GB, false).is_ok());
        // Not even with the RAM: refused in every mode.
        let err = api_load_check(&m, GB, false).unwrap_err();
        assert!(err.contains("num_ctx menor"), "{err}");
        // Unless that server already runs it as it is.
        m.reused = true;
        assert!(api_load_check(&m, GB, false).is_ok());
    }

    #[test]
    fn a_loaded_model_whose_load_settings_changed_is_checked_again() {
        // 20 GB at a big context on a 16 GB card, 2 GB of RAM free.
        let big = plan_memory(20 * GB, None, 131_072, 16 * GB, &[], 0);
        let mut m = measured(big, 16 * GB, None);
        m.layers = Some(40);
        assert!(m.short_of_ram(2 * GB));
        // Kept running as it is: nothing to refuse.
        m.reused = true;
        assert!(!m.short_of_ram(2 * GB));
        // The notice for GPU layers that do not fit: only before a load.
        m.forced_layers = Some(ALL_GPU_LAYERS);
        assert!(matches!(
            forced_layers_decision(&m, ALL_GPU_LAYERS),
            Decision::Run(Some(ALL_GPU_LAYERS))
        ));
        m.reused = false;
        assert!(matches!(
            forced_layers_decision(&m, ALL_GPU_LAYERS),
            Decision::RunWithNotice(Some(ALL_GPU_LAYERS), _)
        ));
    }

    #[test]
    fn gpu_layers_the_person_set_move_the_rest_to_ram() {
        // 20 GB model, 16 GB card, 8 GB of RAM free.
        let plan = plan_memory(20 * GB, None, 8192, 16 * GB, &[], 0);
        let mut m = measured(plan, 16 * GB, None);
        m.layers = Some(40);
        assert!(!m.short_of_ram(8 * GB), "automatic: 4 GB in RAM");
        // CPU only: the whole model goes to RAM.
        m.forced_layers = Some(0);
        assert_eq!(m.ram_needed(), m.plan.total);
        assert!(m.short_of_ram(8 * GB));
        // Half the layers: half the model in RAM.
        m.forced_layers = Some(20);
        assert_eq!(m.ram_needed(), m.plan.total - m.plan.total / 2);
        assert!(m.short_of_ram(8 * GB));
        // All of them: the GPU holds what fits (the VRAM warning covers it).
        m.forced_layers = Some(ALL_GPU_LAYERS);
        assert!(!m.short_of_ram(8 * GB));
    }

    #[test]
    fn gpu_only_lets_the_api_load_only_what_fits_the_card() {
        let fits = plan_memory(7 * GB, Some(KV_8B), 8192, 22 * GB, &[], 0);
        assert!(fits_the_card(&measured(fits, 22 * GB, None)));
        // A MoE larger than the card: experts in RAM.
        let moe = plan_memory(30 * GB, Some(20_480), 4096, 21 * GB, &[GB; 40], 0);
        assert!(moe.tuning.cpu_moe_layers.is_some());
        assert!(!fits_the_card(&measured(moe, 21 * GB, None)));
        // A dense model split by layers.
        let dense = plan_memory(30 * GB, Some(20_480), 4096, 21 * GB, &[], 0);
        assert!(!fits_the_card(&measured(dense, 21 * GB, None)));
        // A split the user chose is what they asked for.
        assert!(fits_the_card(&measured(dense, 21 * GB, Some(60))));
    }

    #[test]
    fn the_prompt_cache_uses_only_the_ram_the_model_leaves() {
        const GIB: u64 = 1 << 30;
        let ck = checkpoint_bytes(Some(KV_8B), 8192);
        // Whole on a 24 GB card: the free RAM of 8, 16, 32 and 64 GB PCs.
        let fits = plan_memory(7 * GB, Some(KV_8B), 8192, 22 * GB, &[], 0);
        let of = |plan: &MemoryPlan, budget, layers, free| {
            prompt_cache_for(plan, budget, layers, Some(40), free, Some(KV_8B), 8192)
        };
        let sizes = [3, 9, 22, 50].map(|gib| of(&fits, 22 * GB, None, gib * GIB).ram_mib);
        assert_eq!(sizes, [0, 1792, 5120, 8192]);
        // A MoE model with 14 layers of experts in RAM leaves less.
        let moe = plan_memory(30 * GB, Some(KV_8B), 8192, 20 * GB, &[GB; 40], 0);
        let in_ram = moe.total - moe.vram;
        assert!(in_ram > 10 * GB);
        for gib in [16, 22, 50] {
            let free = gib * GIB;
            let c = of(&moe, 20 * GB, None, free);
            assert!(c.ram_mib < of(&fits, 22 * GB, None, free).ram_mib || gib == 50);
            assert!(in_ram + c.bytes(ck) <= free, "{gib} GiB: {c:?}");
        }
        // Everything on the CPU: 0 GPU layers, or no GPU at all.
        for (plan, budget, layers) in [
            (fits, 22 * GB, Some(0)),
            (plan_memory(7 * GB, Some(KV_8B), 8192, 0, &[], 0), 0, None),
        ] {
            let c = of(&plan, budget, layers, 9 * GIB);
            assert_eq!(c.ram_mib, 0);
            assert!(plan.total + c.bytes(ck) <= 9 * GIB);
        }
        // Not even room for the model: nothing on top of it.
        let none = of(&moe, 20 * GB, None, GIB);
        assert_eq!((none.ram_mib, none.checkpoints), (0, 0));
    }

    #[test]
    fn a_gpu_that_shares_the_ram_leaves_less_for_the_prompt_cache() {
        const GIB: u64 = 1 << 30;
        // A Mac with 14 GiB free, a model of about 10 GB whole on its GPU.
        let budget = 11 * GIB;
        let plan = plan_memory(9 * GB, Some(KV_8B), 8192, budget, &[], 0);
        assert!(plan.vram <= budget);
        let of = |shared, available, loaded: &[LoadedModel]| {
            let (own, free) = ram_side(shared, budget, available, loaded);
            let c = prompt_cache_for(&plan, own, None, Some(40), free, Some(KV_8B), 8192);
            (c, free)
        };
        let ck = checkpoint_bytes(Some(KV_8B), 8192);
        let (dedicated, _) = of(false, 14 * GIB, &[]);
        let (shared, free) = of(true, 14 * GIB, &[]);
        assert!(plan.total + dedicated.bytes(ck) > free);
        assert!(plan.total + shared.bytes(ck) <= free, "{shared:?}");
        assert!(shared.ram_mib < dedicated.ram_mib);
        // The model it replaces gives its memory back.
        assert_eq!(of(true, 4 * GIB, &[loaded(10 * GIB, 10 * GIB)]).0, shared);
        assert_eq!(
            ram_side(false, budget, 4 * GIB, &[loaded(10 * GIB, 7 * GIB)]),
            (budget, 7 * GIB)
        );
    }

    #[test]
    fn fitting_and_layers() {
        assert_eq!(fitting_percent(10, 20), 100);
        assert_eq!(fitting_percent(30_000, 22_000), 73);
        assert_eq!(fitting_percent(0, 0), 100);
        assert_eq!(layers_for(73, 49), 36);
        assert_eq!(layers_for(100, 49), 49);
        assert_eq!(layers_for(5, 10), 1);
    }

    const GB: u64 = 1_000_000_000;

    fn loaded(size: u64, size_vram: u64) -> LoadedModel {
        LoadedModel {
            name: "m".into(),
            size,
            size_vram,
            expires_at: None,
        }
    }

    #[test]
    fn context_beyond_the_catalog_estimate_is_added() {
        let f16 = KvCacheType::F16;
        assert_eq!(context_bytes(Some(128), 4096, f16), 0);
        assert_eq!(context_bytes(Some(128), 2048, f16), 0);
        assert_eq!(context_bytes(Some(128), 8192, f16), 524_288);
        assert_eq!(context_bytes(None, 32_768, f16), 0);
        // The real cache type: q8_0 is 34 bytes per 32 values.
        assert_eq!(context_bytes(Some(128), 8192, KvCacheType::Q8_0), 68 * 4096);
        assert_eq!(context_bytes(Some(128), 8192, KvCacheType::Q4_0), 36 * 4096);
    }

    /// Qwen3 8B: 144 KiB of f16 cache per token.
    const KV_8B: u64 = 147_456;

    #[test]
    fn a_model_that_fits_keeps_the_f16_cache() {
        let plan = plan_memory(7 * GB, Some(KV_8B), 8192, 22 * GB, &[], 0);
        // Room to spare: the bigger batch reads long prompts faster.
        assert_eq!(
            plan.tuning,
            Tuning {
                big_batch: true,
                whole_on_gpu: true,
                ..Tuning::default()
            }
        );
        // Just fits: no bigger buffers.
        let tight = plan_memory(
            7 * GB,
            Some(KV_8B),
            8192,
            7 * GB + KV_8B * 4096 + GB,
            &[],
            0,
        );
        assert!(!tight.tuning.big_batch && tight.tuning.whole_on_gpu);
        assert_eq!(plan.vram, 7 * GB + KV_8B * 4096);
        assert_eq!(plan.total, plan.vram);
        // No GPU: nothing to tune.
        let cpu = plan_memory(7 * GB, Some(KV_8B), 131_072, 0, &[GB; 4], 0);
        assert_eq!(cpu.tuning, Tuning::default());
    }

    #[test]
    fn the_vision_projector_leaves_the_gpu_first() {
        let proj = GB;
        // 21.5 GB of model + projector, 21 GB free: the projector goes to RAM
        // and the rest stays whole on the GPU, cache still f16.
        let plan = plan_memory(
            21 * GB + GB / 2,
            Some(20_480),
            4096,
            21 * GB,
            &[GB; 40],
            proj,
        );
        assert!(plan.tuning.projector_on_cpu && plan.tuning.whole_on_gpu);
        assert_eq!(plan.tuning.cache, KvCacheType::F16);
        assert_eq!(plan.tuning.cpu_moe_layers, None);
        assert_eq!(plan.vram, 21 * GB + GB / 2 - proj);
        assert_eq!(plan.total, 21 * GB + GB / 2);
        // Without a projector the same model needs the other steps.
        let none = plan_memory(21 * GB + GB / 2, Some(20_480), 4096, 21 * GB, &[GB; 40], 0);
        assert!(!none.tuning.projector_on_cpu);
        assert_eq!(none.tuning.cache, KvCacheType::Q8_0);
        // Still too big: projector in RAM and experts too.
        let big = plan_memory(30 * GB, Some(20_480), 4096, 21 * GB, &[GB; 40], proj);
        assert!(big.tuning.projector_on_cpu && !big.tuning.whole_on_gpu);
        assert!(big.tuning.cpu_moe_layers.is_some());
    }

    #[test]
    fn a_long_context_that_does_not_fit_in_f16_uses_q8() {
        // 128k tokens: 18.9 GB of f16 cache, 10 GB in q8_0.
        let plan = plan_memory(7 * GB, Some(KV_8B), 131_072, 22 * GB, &[], 0);
        assert_eq!(plan.tuning.cache, KvCacheType::Q8_0);
        assert_eq!(plan.tuning.cpu_moe_layers, None);
        let q8 = 7 * GB + 78_336 * (131_072 - 4096);
        assert_eq!(plan.vram, q8);
        assert!(plan.vram <= 22 * GB);
        // A dense model that still does not fit stays q8 and is split by
        // layers later.
        let big = plan_memory(30 * GB, Some(KV_8B), 8192, 22 * GB, &[], 0);
        assert_eq!(big.tuning.cache, KvCacheType::Q8_0);
        assert_eq!(big.tuning.cpu_moe_layers, None);
        assert!(big.vram > 22 * GB);
    }

    #[test]
    fn qwen36_moe_on_a_24gb_laptop_keeps_three_layers_of_experts_in_ram() {
        // Measured case (RTX 5090 Laptop, 22.8 GB free): model + vision
        // 22.61 GB, 40 layers of 0.47 GB of experts, 20 KiB of cache/token.
        let base = files_estimate(22_605_428_416, Some(20_480), false);
        let budget = 23_870_000_000 - LIVE_VRAM_RESERVE;
        let plan = plan_memory(base, Some(20_480), 8192, budget, &[469_762_048; 40], 0);
        assert_eq!(plan.tuning.cache, KvCacheType::Q8_0);
        // 3 layers: 90.6 tok/s; the catalog estimate gave 15 (55.8 tok/s).
        assert_eq!(plan.tuning.cpu_moe_layers, Some(3));
        assert!(plan.vram + MOE_MARGIN <= budget);
        // The MTP head reserves its draft context too.
        assert_eq!(
            files_estimate(10, None, true) - files_estimate(10, None, false),
            MTP_RESERVE
        );
    }

    #[test]
    fn a_moe_model_larger_than_the_gpu_keeps_some_experts_in_ram() {
        // 40 layers with 0.5 GB of experts each; 28.7 GB needed, 22 GB free.
        let experts = [GB / 2; 40];
        let plan = plan_memory(28_700_000_000, Some(20_480), 8192, 22 * GB, &experts, 0);
        assert_eq!(plan.tuning.cache, KvCacheType::Q8_0);
        let q8 = 28_700_000_000 + 10_880 * 4096;
        // 6.74 GB over + 0.54 GB margin: 15 layers (7.5 GB).
        assert_eq!(plan.tuning.cpu_moe_layers, Some(15));
        assert_eq!(plan.total, q8);
        assert_eq!(plan.vram, q8 - 15 * GB / 2);
        assert!(plan.vram + MOE_MARGIN <= 22 * GB);
        // Fewer layers when more VRAM is free; none move if it fits.
        let roomy = plan_memory(28_700_000_000, Some(20_480), 8192, 27 * GB, &experts, 0);
        assert_eq!(roomy.tuning.cpu_moe_layers, Some(5));
        let fits = plan_memory(20 * GB, Some(20_480), 8192, 22 * GB, &experts, 0);
        assert_eq!(fits.tuning.cpu_moe_layers, None);
        assert_eq!(fits.tuning.cache, KvCacheType::F16);
        // Even all the experts are not enough: all of them move.
        let huge = plan_memory(80 * GB, Some(20_480), 8192, 22 * GB, &experts, 0);
        assert_eq!(huge.tuning.cpu_moe_layers, Some(40));
        assert!(huge.vram > 22 * GB);
    }

    #[test]
    fn live_budget_counts_free_and_reclaimable_vram() {
        let gpu = |free| buro_hardware::GpuMemory {
            name: "g".into(),
            total: 24 * GB,
            free,
        };
        let g = Some("g");
        assert_eq!(live_vram_budget(22 * GB, &[], g, &[]), None);
        assert_eq!(
            live_vram_budget(22 * GB, &[gpu(14 * GB)], g, &[]),
            Some(14 * GB - LIVE_VRAM_RESERVE)
        );
        assert_eq!(
            live_vram_budget(22 * GB, &[gpu(4 * GB)], g, &[loaded(12 * GB, 10 * GB)]),
            Some(14 * GB - LIVE_VRAM_RESERVE)
        );
        assert_eq!(
            live_vram_budget(22 * GB, &[gpu(24 * GB)], g, &[]),
            Some(22 * GB)
        );
    }

    fn card(model: &str, vram: u64, integrated: bool) -> buro_hardware::GpuInfo {
        use buro_hardware::{Backend, GpuVendor};
        let vendor = GpuVendor::from_name(model);
        let mut backends = vec![Backend::Vulkan];
        if vendor == GpuVendor::Nvidia {
            backends.push(Backend::Cuda);
        }
        buro_hardware::GpuInfo {
            vendor,
            model: model.into(),
            vram_total: Some(vram),
            vram_available: None,
            driver: None,
            compute_capability: None,
            unified_memory: integrated,
            integrated,
            backends,
        }
    }

    /// Budget and GPU name for a PC with `gpus`.
    fn budget_of(gpus: Vec<buro_hardware::GpuInfo>, cuda: bool) -> (u64, Option<String>) {
        let mut hw = buro_hardware::HardwareProfile {
            detected_at: Default::default(),
            os: buro_hardware::OsInfo {
                family: buro_hardware::OsFamily::Windows,
                name: String::new(),
                version: String::new(),
            },
            architecture: String::new(),
            cpu: buro_hardware::CpuInfo {
                brand: String::new(),
                physical_cores: None,
                threads: 8,
            },
            ram_total: 32 * GB,
            ram_available: 20 * GB,
            gpus: Vec::new(),
            storage: Vec::new(),
        };
        hw.gpus = gpus;
        let gpu = engine_gpu(&hw, cuda);
        (static_budget_of(gpu), gpu.map(|g| g.model.clone()))
    }

    #[test]
    fn the_budget_is_the_one_card_the_engine_uses() {
        let of = |gb: u64| ((gb * GB) as f64 * VRAM_HEADROOM) as u64;
        let nv = |gb: u64| card("NVIDIA GeForce RTX 4090", gb * GB, false);
        let amd = |gb: u64| card("AMD Radeon RX 7900 XTX", gb * GB, false);
        let intel = || card("Intel(R) Graphics", 16 * GB, true);
        // One card.
        assert_eq!(budget_of(vec![nv(24)], true).0, of(24));
        // A laptop: the integrated GPU adds nothing, in any order.
        assert_eq!(budget_of(vec![intel(), nv(8)], true).0, of(8));
        assert_eq!(budget_of(vec![nv(8), intel()], false).0, of(8));
        // Two 24 GB cards: the engine runs on one of them, not on 48 GB.
        assert_eq!(budget_of(vec![nv(24), nv(24)], true).0, of(24));
        // Different cards: the one the engine is told to use.
        let small = card("NVIDIA GeForce RTX 3060", 12 * GB, false);
        let (budget, name) = budget_of(vec![small, nv(24)], true);
        assert_eq!(budget, of(24));
        assert_eq!(name.as_deref(), Some("NVIDIA GeForce RTX 4090"));
        // A CUDA build cannot use the bigger AMD card; Vulkan can.
        assert_eq!(budget_of(vec![amd(24), nv(8)], true).0, of(8));
        assert_eq!(budget_of(vec![amd(24), nv(8)], false).0, of(24));
        // Only an integrated GPU (shared memory), and none at all.
        assert_eq!(budget_of(vec![intel()], false).0, of(16));
        assert_eq!(budget_of(Vec::new(), false), (0, None));
    }

    #[test]
    fn a_model_for_two_cards_is_not_planned_whole_on_one() {
        // 30 GB on two 24 GB cards: planned as "fits" with the summed
        // budget, then the engine ran out of memory on the one it uses.
        let card = || card("NVIDIA GeForce RTX 4090", 24 * GB, false);
        let (budget, _) = budget_of(vec![card(), card()], true);
        let plan = plan_memory(30 * GB, None, 4096, budget, &[], 0);
        assert!(!plan.tuning.whole_on_gpu);
        assert!(fitting_percent(plan.vram, budget) < 100);
    }

    #[test]
    fn the_live_budget_reads_only_the_card_the_engine_uses() {
        let gpu = |name: &str, free| buro_hardware::GpuMemory {
            name: name.into(),
            total: 24 * GB,
            free,
        };
        let live = [gpu("RTX 3060", 11 * GB), gpu("RTX 4090", 6 * GB)];
        let budget = |live: &[_], name| live_vram_budget(22 * GB, live, name, &[]);
        assert_eq!(
            budget(&live, Some("RTX 4090")),
            Some(6 * GB - LIVE_VRAM_RESERVE)
        );
        // Two equal cards cannot be told apart by name: the fuller counts.
        let twins = [gpu("RTX 4090", 23 * GB), gpu("RTX 4090", 5 * GB)];
        assert_eq!(
            budget(&twins, Some("RTX 4090")),
            Some(5 * GB - LIVE_VRAM_RESERVE)
        );
        // No reading for that card: the static budget is used.
        assert_eq!(budget(&live, Some("Radeon RX 7900 XTX")), None);
        assert_eq!(budget(&live, None), None);
    }

    #[test]
    fn a_chosen_cache_type_is_kept_and_the_other_steps_still_apply() {
        // Fits in f16, but the person asked for q8_0: less memory, kept.
        let q8 = plan_memory_with(
            7 * GB,
            Some(KV_8B),
            8192,
            22 * GB,
            &[],
            0,
            Some(KvCacheType::Q8_0),
        );
        assert_eq!(q8.tuning.cache, KvCacheType::Q8_0);
        assert!(q8.tuning.whole_on_gpu);
        assert_eq!(q8.vram, 7 * GB + 78_336 * 4096);
        // 128k tokens in f16 does not fit: the plan would pick q8_0, but the
        // person's f16 stays and the estimate says it is too big.
        let f16 = plan_memory_with(
            7 * GB,
            Some(KV_8B),
            131_072,
            22 * GB,
            &[],
            0,
            Some(KvCacheType::F16),
        );
        assert_eq!(f16.tuning.cache, KvCacheType::F16);
        assert!(f16.vram > 22 * GB);
        assert!(override_warning(f16.vram, 22 * GB).is_some());
        // A MoE model still moves experts to RAM around the chosen cache.
        let moe = plan_memory_with(
            28_700_000_000,
            Some(20_480),
            8192,
            22 * GB,
            &[GB / 2; 40],
            0,
            Some(KvCacheType::F16),
        );
        assert_eq!(moe.tuning.cache, KvCacheType::F16);
        assert!(moe.tuning.cpu_moe_layers.is_some());
        // Without a choice it is the automatic plan.
        assert_eq!(
            plan_memory_with(7 * GB, Some(KV_8B), 131_072, 22 * GB, &[], 0, None),
            plan_memory(7 * GB, Some(KV_8B), 131_072, 22 * GB, &[], 0)
        );
    }

    #[test]
    fn chosen_gpu_layers_are_checked_against_the_free_vram() {
        let plan = plan_memory(20 * GB, Some(KV_8B), 8192, 10 * GB, &[], 0);
        // Half of 40 layers of a ~20.6 GB model: about 10.3 GB.
        let half = override_vram(&plan, Some(20), Some(40)).expect("estimate");
        assert_eq!(half, plan.total / 2);
        assert!(override_warning(half, 10 * GB).is_some());
        assert!(override_warning(half, 12 * GB).is_none());
        // "All" is the whole model.
        assert_eq!(
            override_vram(&plan, Some(ALL_GPU_LAYERS), None),
            Some(plan.total)
        );
        // More than the model has is all of it; unknown layer count: no guess.
        assert_eq!(override_vram(&plan, Some(80), Some(40)), Some(plan.total));
        assert_eq!(override_vram(&plan, Some(10), None), None);
        // No GPU: nothing to warn about.
        assert!(override_warning(50 * GB, 0).is_none());
        let w = override_warning(12 * GB, 10 * GB).expect("warning");
        assert!(w.contains("12,0 GB") && w.contains("10,0 GB") && w.contains("Automático"));
    }

    #[test]
    fn a_changed_load_setting_reloads_the_running_model() {
        let running = (
            "llamacpp:m/q4".to_string(),
            LaunchSettings::basic(None, 8192),
        );
        let none = LoadOverrides::default();
        assert!(keeps_running(Some(&running), "llamacpp:m/q4", 8192, none));
        assert!(!keeps_running(None, "llamacpp:m/q4", 8192, none));
        assert!(!keeps_running(Some(&running), "llamacpp:x/q4", 8192, none));
        // Another context (the override changed it): new plan.
        assert!(!keeps_running(
            Some(&running),
            "llamacpp:m/q4",
            16_384,
            none
        ));
        let cache = LoadOverrides {
            kv_cache: Some(KvCacheType::Q8_0),
            ..LoadOverrides::default()
        };
        assert!(!keeps_running(Some(&running), "llamacpp:m/q4", 8192, cache));
        let flash_off = LoadOverrides {
            flash_attention: Some(false),
            ..LoadOverrides::default()
        };
        let with_flash_off = (
            running.0.clone(),
            LaunchSettings {
                overrides: flash_off,
                ..running.1
            },
        );
        assert!(keeps_running(
            Some(&with_flash_off),
            "llamacpp:m/q4",
            8192,
            flash_off
        ));
        // Back to automatic: loads again without it.
        assert!(!keeps_running(
            Some(&with_flash_off),
            "llamacpp:m/q4",
            8192,
            none
        ));
    }

    #[test]
    fn gpu_only_accepts_the_layers_the_person_set() {
        let dense = plan_memory(30 * GB, Some(20_480), 4096, 21 * GB, &[], 0);
        let mut m = measured(dense, 21 * GB, None);
        assert!(!fits_the_card(&m));
        m.forced_layers = Some(20);
        assert!(fits_the_card(&m));
    }

    #[test]
    fn ram_held_by_loaded_models_is_free_for_the_next() {
        assert_eq!(ram_free(8 * GB, &[loaded(12 * GB, 10 * GB)]), 10 * GB);
        assert_eq!(ram_free(8 * GB, &[]), 8 * GB);
    }
}
