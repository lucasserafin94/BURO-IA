//! The engine: installs a pinned `llama-server`, keeps GGUF files under
//! BURO's own directory and runs one supervised `llama-server` process,
//! bound to 127.0.0.1 with a per-process API key, for the active model.

use crate::builds::{Build, ReleaseAsset, ReleaseCache, Selection};
use crate::gguf::{flavor_for_tensor_types, read_info, GgufInfo};
use crate::prompt_cache::{checkpoint_bytes, is_checked_build, PromptCache};
use crate::release::{
    package_by_id, Flavor, Package, GITHUB_DOWNLOAD, LLAMA_CPP_TAG, PRISM_DOWNLOAD,
};
use async_trait::async_trait;
use buro_core::RuntimeKind;
use buro_model_manager::archive::extract;
use buro_model_manager::http::download_file;
use buro_model_registry::{HuggingFaceRef, ModelRegistry, LLAMACPP_REF_PREFIX};
use buro_runtime::{
    ChatOutcome, ChatRequest, InstalledModel, KvCacheType, LlamaCppAdapter, LoadedModel,
    PromptProgress, PullProgress, RuntimeAdapter, RuntimeCapabilities, RuntimeError, RuntimeResult,
    RuntimeStatus, ToolChatOutcome, ToolChatRequest,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncBufReadExt;
use tokio_util::sync::CancellationToken;

/// Context window when the caller does not ask for one. `-c 0` would load
/// the model's maximum (often 128k tokens) and fill the GPU with KV cache.
pub const DEFAULT_CONTEXT: u32 = 8192;
/// Loading a large model from a slow disk can take minutes.
const READY_TIMEOUT: Duration = Duration::from_secs(300);
const HF_BASE: &str = "https://huggingface.co";
/// The newest llama.cpp releases (tag, files and their sha256): see
/// [`crate::builds::parse_releases`].
const LLAMA_RELEASE_API: &str =
    "https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=10";
/// Which engine build runs, under `runtime/` (see [`Selection`]).
const SELECTION_FILE: &str = "official.json";
/// GitHub's last answer about engine releases, under `runtime/`.
const RELEASES_FILE: &str = "latest-releases.json";
const RELEASES_FRESH_SECS: u64 = 3600;
/// Longest a new engine may take to answer `--version` before it is refused.
const SMOKE_TIMEOUT: Duration = Duration::from_secs(60);
const MANIFEST: &str = ".verified";
const STDERR_LINES: usize = 40;
const LOAD_TIMEOUT: &str = "o modelo não terminou de carregar em 5 minutos";
/// Start refused: the file uses tensor types this llama.cpp does not know.
pub const UNSUPPORTED_FORMAT: &str = "unsupported tensor format";
/// Prefix of a start that failed for lack of memory (see `failure_reason`).
const OUT_OF_MEMORY: &str = "out of memory";
/// `--cache-reuse`: smallest chunk of an earlier prompt reused by shifting
/// the KV cache, so a long conversation is not processed again each turn.
const CACHE_REUSE: u32 = 256;

fn err(e: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::Remote(e.to_string())
}

fn safe_component(s: &str) -> RuntimeResult<&str> {
    let ok = !s.is_empty()
        && s.len() <= 80
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && s != "."
        && s != "..";
    if ok {
        Ok(s)
    } else {
        Err(RuntimeError::Remote(format!("identificador inválido: {s}")))
    }
}

/// `llamacpp:<model>/<variant>` → (`model`, `variant`).
pub fn parse_ref(reference: &str) -> Option<(&str, &str)> {
    let rest = reference.strip_prefix(LLAMACPP_REF_PREFIX)?;
    let (m, v) = rest.split_once('/')?;
    (safe_component(m).is_ok() && safe_component(v).is_ok()).then_some((m, v))
}

fn file_name(repo_path: &str) -> &str {
    repo_path.rsplit('/').next().unwrap_or(repo_path)
}

/// Written next to the files once every one of them passed sha256.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    reference: String,
    file: String,
    #[serde(default)]
    mmproj: Option<String>,
    size: u64,
    #[serde(default)]
    quantization: Option<String>,
    #[serde(default)]
    family: Option<String>,
    /// The files are in this folder, which belongs to another program (LM
    /// Studio, Bionic…): used where they are, never changed or deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<PathBuf>,
}

/// Memory choices for a model, made by the desktop's memory connector from
/// the free VRAM (the engine does not know the budget).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tuning {
    /// KV cache type: q8_0 when the context does not fit in f16.
    pub cache: KvCacheType,
    /// `--n-cpu-moe`: expert weights of the first N layers stay in RAM, so
    /// a Mixture-of-Experts model larger than the VRAM keeps its attention
    /// and the other layers on the GPU.
    pub cpu_moe_layers: Option<u32>,
    /// `-ub 1024` (llama.cpp's default is 512): long prompts read 5–9%
    /// faster (Gemma 3 12B: 2843 → 3035 tok/s), at the cost of a bigger
    /// compute buffer, so only when the model fits with room to spare.
    pub big_batch: bool,
    /// `--no-mmproj-offload`: the vision projector stays in RAM so the
    /// model itself fits on the GPU (reading a picture gets slower).
    pub projector_on_cpu: bool,
    /// The plan puts the whole model on the GPU (enables the direct load).
    pub whole_on_gpu: bool,
    /// RAM for prompts already read. `None`: the engine sizes it at the start.
    pub prompt_cache: Option<PromptCache>,
}

impl Tuning {
    /// Without the cache and batch choices a build or GPU may not support.
    fn safe(self) -> Self {
        Self {
            cache: KvCacheType::F16,
            big_batch: false,
            prompt_cache: None,
            ..self
        }
    }

    /// Whether a server started with `self` serves a plan for `other`. The
    /// prompt cache does not count: its size follows the RAM free at each
    /// plan, and loading the model again for it would cost far more.
    fn same_load(self, other: Self) -> bool {
        let without = |t: Self| Self {
            prompt_cache: None,
            ..t
        };
        without(self) == without(other)
    }
}

/// `-ngl` for "all layers on the GPU" (llama.cpp caps it at the model's).
pub const ALL_GPU_LAYERS: u32 = 999;

/// Built-in chat templates of `llama-server` the person may pick instead of
/// the GGUF's own (`--chat-template NAME`). Only these names reach the
/// command line: never a path or template text from the interface.
pub const BUILTIN_CHAT_TEMPLATES: &[&str] = &[
    "chatml",
    "llama2",
    "llama2-sys",
    "llama3",
    "llama4",
    "mistral-v1",
    "mistral-v3",
    "mistral-v3-tekken",
    "mistral-v7",
    "phi3",
    "phi4",
    "gemma",
    "zephyr",
    "vicuna",
    "deepseek",
    "deepseek2",
    "deepseek3",
    "command-r",
    "chatglm4",
    "granite",
    "falcon3",
    "exaone3",
];

/// The allowlisted name for `name`, or `None` when it is not a built-in
/// template of `llama-server`.
pub fn builtin_chat_template(name: &str) -> Option<&'static str> {
    BUILTIN_CHAT_TEMPLATES.iter().copied().find(|t| *t == name)
}

/// Load settings the person chose for a model ("Ajustes" → Carregamento),
/// on top of the memory connector's plan. `None` = automatic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LoadOverrides {
    /// `-fa on` / `-fa off`.
    pub flash_attention: Option<bool>,
    /// A built-in template (see [`BUILTIN_CHAT_TEMPLATES`]) instead of the
    /// GGUF's. Runs with `--no-jinja` (Jinja is on by default and would
    /// read the name as template source), so the model loses tool calls.
    pub chat_template: Option<&'static str>,
    /// `-ngl` chosen by the person ([`ALL_GPU_LAYERS`] = all).
    pub gpu_layers: Option<u32>,
    /// KV cache type chosen by the person (replaces the plan's).
    pub kv_cache: Option<KvCacheType>,
}

impl LoadOverrides {
    /// Without flash attention forced on: the safe start must not pass
    /// `-fa on` again when that may be what failed. "Desligado" stays.
    fn safe(self) -> Self {
        Self {
            flash_attention: self.flash_attention.filter(|on| !on),
            ..self
        }
    }
}

/// How a server was started; a request with other settings restarts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaunchSettings {
    /// `-ngl`; `None` lets llama.cpp fit as many layers as the GPU holds.
    pub gpu_layers: Option<u32>,
    pub context: u32,
    pub tuning: Tuning,
    /// `-fa on`; `false` leaves it to llama.cpp (`auto`).
    pub flash_attention: bool,
    /// Speculative decoding with the model's own MTP head.
    pub mtp: bool,
    /// `--load-mode none`: read the file instead of memory-mapping it. On
    /// Windows with CUDA the model loads about twice as fast (Qwen 3.8 27B:
    /// 7.1 → 3.8 s; Gemma 3 12B: 3.5 → 2.2 s), the reason Ollama does it
    /// too. Only when the whole model goes to the GPU.
    pub direct_load: bool,
    /// The person's load settings for the model.
    pub overrides: LoadOverrides,
    /// `-np`: answers at the same time (see [`LlamaEngine::set_parallel`]).
    pub parallel: u32,
}

impl LaunchSettings {
    /// Plain settings: what BURO ran before choosing speed options.
    pub fn basic(gpu_layers: Option<u32>, context: u32) -> Self {
        Self {
            gpu_layers,
            context,
            tuning: Tuning::default(),
            flash_attention: false,
            mtp: false,
            direct_load: false,
            overrides: LoadOverrides::default(),
            parallel: 1,
        }
    }

    /// Whether a running server can answer a request that wants
    /// `gpu_layers` / `context` (`None` = no preference) with `tuning` and
    /// the person's `overrides`: a changed load setting reloads the model.
    pub fn serves(
        &self,
        gpu_layers: Option<u32>,
        context: Option<u32>,
        tuning: Tuning,
        overrides: LoadOverrides,
    ) -> bool {
        gpu_layers.is_none_or(|g| Some(g) == self.gpu_layers)
            && context.is_none_or(|c| c == self.context)
            && tuning.same_load(self.tuning)
            && overrides == self.overrides
    }

    /// Without the options a build or a GPU may not support (flash
    /// attention forced on, quantized cache, MTP, the prompt cache's size):
    /// the retry after a failed start. Layer placement stays, since it is what makes the model fit.
    fn conservative(self) -> Self {
        Self {
            tuning: self.tuning.safe(),
            flash_attention: false,
            mtp: false,
            direct_load: false,
            overrides: self.overrides.safe(),
            parallel: 1,
            ..self
        }
    }

    fn accelerated(&self) -> bool {
        *self != self.conservative()
    }

    /// The second try after a failed start, if one can help. Out of memory:
    /// only without the extras that cost memory, since the f16 cache and no
    /// flash attention of [`Self::conservative`] need more. A timeout or a
    /// format no build reads fails the same way again.
    fn retry_after(self, reason: &str) -> Option<Self> {
        if reason == LOAD_TIMEOUT || reason.starts_with(UNSUPPORTED_FORMAT) {
            return None;
        }
        if reason.starts_with(OUT_OF_MEMORY) {
            let lighter = Self {
                mtp: false,
                tuning: Tuning {
                    big_batch: false,
                    ..self.tuning
                },
                ..self
            };
            return (lighter != self).then_some(lighter);
        }
        self.accelerated().then(|| self.conservative())
    }

    /// One honest sentence on what is on, for the answer details.
    pub fn describe(&self) -> String {
        let mut on: Vec<String> = Vec::new();
        if self.flash_on() {
            on.push("flash attention".into());
        }
        if let Some(t) = self.overrides.chat_template {
            on.push(format!("modelo de conversa {t}"));
        }
        match self.tuning.cache {
            KvCacheType::F16 => {}
            KvCacheType::Q8_0 => on.push("memória do contexto em 8 bits".into()),
            KvCacheType::Q4_0 => on.push("memória do contexto em 4 bits".into()),
        }
        if self.mtp {
            on.push("previsão de vários tokens por vez (MTP)".into());
        }
        if self.tuning.big_batch {
            on.push("leitura em lotes de 1024 tokens".into());
        }
        if self.direct_load {
            on.push("carregamento direto do arquivo".into());
        }
        if self.tuning.projector_on_cpu {
            on.push("leitor de imagens na CPU".into());
        }
        if let Some(n) = self.tuning.cpu_moe_layers.filter(|n| *n > 0) {
            on.push(format!(
                "especialistas de {n} {} na memória RAM",
                if n == 1 { "camada" } else { "camadas" }
            ));
        }
        if self.parallel > 1 {
            on.push(format!("até {} respostas ao mesmo tempo", self.parallel));
        }
        let on = match on.as_slice() {
            [] => "Configuração padrão do llama.cpp.".into(),
            [one] => format!("Ligado: {one}."),
            [rest @ .., last] => format!("Ligado: {} e {last}.", rest.join(", ")),
        };
        match self.tuning.prompt_cache {
            Some(c) => format!("{on} {}", c.describe()),
            None => on,
        }
    }

    /// Whether flash attention is forced on (the person's choice first).
    fn flash_on(&self) -> bool {
        self.overrides
            .flash_attention
            .unwrap_or(self.flash_attention)
    }

    /// The `-fa` value: the person's choice, else on when BURO asks for it,
    /// else llama.cpp's `auto`.
    fn flash_arg(&self) -> &'static str {
        match self.overrides.flash_attention {
            Some(true) => "on",
            Some(false) => "off",
            None if self.flash_attention => "on",
            None => "auto",
        }
    }
}

struct Server {
    child: tokio::process::Child,
    model: String,
    settings: LaunchSettings,
    api: LlamaCppAdapter,
    weights: u64,
    started: Instant,
    /// Started with `--slot-save-path`: what a saved conversation needs to
    /// be read back (see [`LlamaEngine::slot_build`]).
    slots: Option<String>,
}

impl Server {
    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            model: self.model.clone(),
            settings: self.settings,
            weights: self.weights,
            endpoint: self.api.endpoint().to_string(),
            pid: self.child.id(),
        }
    }
}

struct EmbedServer {
    child: tokio::process::Child,
    model: String,
    api: LlamaCppAdapter,
}

/// Longest wait for other answers before switching models.
const SWITCH_WAIT: Duration = Duration::from_secs(600);

/// Most answers at the same time ([`LlamaEngine::set_parallel`]).
pub const MAX_PARALLEL: u32 = 4;

/// Physical batch with [`Tuning::big_batch`] (what Ollama uses too).
pub const BIG_UBATCH: u32 = 1024;

/// Most tokens per embedding input (the model's own limit when smaller):
/// a whole input must fit in one batch.
const EMBED_CONTEXT: u32 = 8192;

/// Who is using the server. llama-server cannot tell: its `/slots` answers
/// only after the running generation ends.
struct Usage {
    last: std::sync::Mutex<Instant>,
    in_flight: std::sync::atomic::AtomicUsize,
    /// Those for the chat server, which has one cache for all of them; the
    /// others (embeddings) run on a server of their own.
    in_flight_chat: std::sync::atomic::AtomicUsize,
    /// Requests of other programs in each slot. Slot 0 is BURO's own.
    slots: std::sync::Mutex<[usize; MAX_PARALLEL as usize]>,
}

impl Usage {
    fn touch(&self) {
        if let Ok(mut t) = self.last.lock() {
            *t = Instant::now();
        }
    }
    fn busy(&self) -> bool {
        self.in_flight.load(std::sync::atomic::Ordering::SeqCst) > 0
    }
    /// The least used of the slots other programs share: 1 to `parallel` - 1.
    fn take_slot(&self, parallel: u32) -> u32 {
        let Ok(mut slots) = self.slots.lock() else {
            return 1;
        };
        let last = parallel.min(MAX_PARALLEL) as usize;
        let slot = (1..last).min_by_key(|i| slots[*i]).unwrap_or(1);
        slots[slot] += 1;
        slot as u32
    }
    fn leave_slot(&self, slot: u32) {
        if let Ok(mut slots) = self.slots.lock() {
            if let Some(n) = slots.get_mut(slot as usize) {
                *n = n.saturating_sub(1);
            }
        }
    }
}

/// Keeps the model loaded while a request uses it (an answer streaming to
/// the chat or to another app); dropping it counts as the last use.
pub struct InUse {
    usage: Arc<Usage>,
    /// The request's number in [`LlamaEngine::slot_uses`]; `None` when it is
    /// not one for the chat server.
    request: Option<u64>,
    /// The slot of another program's request, when the server has several.
    slot: Option<u32>,
}

impl InUse {
    /// The slot the request must name (`id_slot`), so it does not replace
    /// the conversation of BURO's own chat.
    pub fn slot(&self) -> Option<u32> {
        self.slot
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        if let Some(slot) = self.slot {
            self.usage.leave_slot(slot);
        }
        if self.request.is_some() {
            self.usage
                .in_flight_chat
                .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
        self.usage
            .in_flight
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        self.usage.touch();
    }
}

/// The conversation in the server's KV cache and how many tokens it has.
#[derive(Debug, Clone)]
struct SlotOwner {
    file: String,
    tokens: u64,
    /// Number of the owner's last request in [`LlamaEngine::slot_uses`]: a
    /// different count means another request (the arbiter, the agent,
    /// another app) replaced the cache since, or waits to, and saving it
    /// would store that request under this conversation's name.
    uses: u64,
    /// The cache has more than the saved file: a turn ended since the last
    /// save or restore.
    dirty: bool,
    /// The last save of this turn failed (full disk, too slow). The idle
    /// check leaves it alone until another turn: it would write gigabytes
    /// again every time it runs.
    save_failed: bool,
}

impl SlotOwner {
    fn worth_saving(&self, uses: u64) -> bool {
        self.dirty && self.tokens >= MIN_SLOT_TOKENS && self.uses == uses
    }
}

/// Shorter conversations are read again faster than a file is written.
const MIN_SLOT_TOKENS: u64 = 1500;
/// Disk kept for saved conversations; the oldest files go first.
const SLOT_DISK_BUDGET: u64 = 4 * 1024 * 1024 * 1024;
const MAX_SLOT_FILES: usize = 24;
/// Longest wait for a conversation to be written before another takes its
/// place or the model leaves the memory (a few GB on a slow disk).
const SAVE_TIMEOUT: Duration = Duration::from_secs(20);
/// The same while BURO closes: the app gives the whole stop 5 seconds.
const CLOSING_SAVE_TIMEOUT: Duration = Duration::from_secs(3);
/// Extension while a file is being written. An interrupted save never leaves
/// a broken `.bin`, the only kind that is restored.
const PARTIAL_SLOT: &str = "part";

/// Keeps the newest saved conversations within [`SLOT_DISK_BUDGET`] and
/// [`MAX_SLOT_FILES`]; `keep` (just written) always stays.
fn evict_slot_files(dir: &Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    for path in slot_files_to_remove(&files, keep) {
        let _ = std::fs::remove_file(path);
    }
}

/// Removes what interrupted saves left. Only when no server is writing one.
fn remove_partial_slot_files(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.path().extension().is_some_and(|x| x == PARTIAL_SLOT) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Which of `files` (newest first) go: past the budget or the count.
fn slot_files_to_remove<'a>(
    files: &'a [(std::time::SystemTime, u64, PathBuf)],
    keep: &str,
) -> Vec<&'a PathBuf> {
    let mut used = 0u64;
    let mut kept = 0usize;
    let mut out = Vec::new();
    for (_, len, path) in files {
        let pinned = path.file_name().is_some_and(|n| n == keep);
        if pinned || (kept < MAX_SLOT_FILES && used + len <= SLOT_DISK_BUDGET) {
            used += len;
            kept += 1;
        } else {
            out.push(path);
        }
    }
    out
}

/// Clears the "loading" record however the load ends.
struct ClearOnDrop<'a>(&'a std::sync::Mutex<Option<Snapshot>>);

impl Drop for ClearOnDrop<'_> {
    fn drop(&mut self) {
        if let Ok(mut l) = self.0.lock() {
            *l = None;
        }
    }
}

#[derive(Clone)]
struct Snapshot {
    model: String,
    settings: LaunchSettings,
    weights: u64,
    endpoint: String,
    pid: Option<u32>,
}

/// BURO's own chat engine (llama.cpp).
pub struct LlamaEngine {
    root: PathBuf,
    registry: Arc<RwLock<ModelRegistry>>,
    client: buro_model_manager::http::Client,
    hf_base: String,
    gh_base: String,
    prism_base: String,
    server: tokio::sync::Mutex<Option<Server>>,
    /// A second, small server for embeddings (`--embeddings`), so search in
    /// documents does not take the chat model off the GPU.
    embed_server: tokio::sync::Mutex<Option<EmbedServer>>,
    /// The server being started, while `server` is locked for the load
    /// (minutes for a big model): status and memory checks must still see it.
    loading: std::sync::Mutex<Option<Snapshot>>,
    /// The server running, for status while `server` is locked by a load or
    /// a model switch.
    running: std::sync::Mutex<Option<Snapshot>>,
    /// Set by [`LlamaEngine::shutdown`]: loads and waits stop at once.
    shutting_down: std::sync::atomic::AtomicBool,
    /// Requests the chat server has taken (see [`SlotOwner::uses`]).
    slot_uses: std::sync::atomic::AtomicU64,
    /// [`Self::set_parallel`].
    parallel: std::sync::atomic::AtomicU32,
    /// Models whose start failed with the speed options and worked without
    /// them: later starts skip the try that fails.
    needs_safe: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Set by [`LlamaEngine::abort_loading`]; the load loop stops and kills
    /// the half-loaded server.
    abort_load: std::sync::atomic::AtomicBool,
    /// Whose conversation the server's KV cache holds now (see
    /// [`LlamaEngine::switch_conversation`]).
    slot_owner: std::sync::Mutex<Option<SlotOwner>>,
    /// One save at a time: a stop during the idle save waits for it and then
    /// finds nothing left to write.
    saving: tokio::sync::Mutex<()>,
    /// Name of the GPU to run on (from the hardware profile).
    gpu_hint: std::sync::Mutex<Option<String>>,
    /// Devices reported by `--list-devices`, read once.
    /// Read once per engine build (switching builds clears it).
    devices: tokio::sync::Mutex<Option<Vec<(String, String)>>>,
    /// Where the latest llama.cpp release is read (tests use a mock).
    release_api: String,
    /// Where new models go ("Pasta dos modelos"); `None`: `<root>/models`.
    models_dir: RwLock<Option<PathBuf>>,
    /// Run `--version` on a new build before using it (off only in tests,
    /// whose fake builds are not programs).
    smoke_test: bool,
    info: std::sync::Mutex<HashMap<String, GgufInfo>>,
    /// Memory choices per model (see [`Tuning`]).
    tuning: std::sync::Mutex<HashMap<String, Tuning>>,
    /// The person's load settings per model (see [`LoadOverrides`]).
    overrides: std::sync::Mutex<HashMap<String, LoadOverrides>>,
    stderr_tail: Arc<std::sync::Mutex<VecDeque<String>>>,
    /// Requests in flight and the last one (see [`LlamaEngine::unload_if_idle`]).
    usage: Arc<Usage>,
    /// Windows job object that kills `llama-server` when BURO exits for any
    /// reason (crash, Task Manager): the handle closes with the process.
    #[cfg(windows)]
    job: Option<win32job::Job>,
}

impl LlamaEngine {
    pub fn new(root: PathBuf, registry: Arc<RwLock<ModelRegistry>>) -> Self {
        Self {
            root,
            registry,
            client: buro_model_manager::http::default_client(),
            hf_base: HF_BASE.into(),
            gh_base: GITHUB_DOWNLOAD.into(),
            prism_base: PRISM_DOWNLOAD.into(),
            server: tokio::sync::Mutex::new(None),
            embed_server: tokio::sync::Mutex::new(None),
            loading: std::sync::Mutex::new(None),
            running: std::sync::Mutex::new(None),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
            slot_uses: std::sync::atomic::AtomicU64::new(0),
            parallel: std::sync::atomic::AtomicU32::new(1),
            needs_safe: std::sync::Mutex::new(std::collections::HashSet::new()),
            abort_load: std::sync::atomic::AtomicBool::new(false),
            slot_owner: std::sync::Mutex::new(None),
            saving: tokio::sync::Mutex::new(()),
            gpu_hint: std::sync::Mutex::new(None),
            devices: tokio::sync::Mutex::new(None),
            release_api: LLAMA_RELEASE_API.into(),
            models_dir: RwLock::new(None),
            smoke_test: true,
            info: std::sync::Mutex::new(HashMap::new()),
            tuning: std::sync::Mutex::new(HashMap::new()),
            overrides: std::sync::Mutex::new(HashMap::new()),
            stderr_tail: Arc::new(std::sync::Mutex::new(VecDeque::new())),
            usage: Arc::new(Usage {
                last: std::sync::Mutex::new(Instant::now()),
                in_flight: std::sync::atomic::AtomicUsize::new(0),
                in_flight_chat: std::sync::atomic::AtomicUsize::new(0),
                slots: std::sync::Mutex::default(),
            }),
            #[cfg(windows)]
            job: kill_on_close_job(),
        }
    }

    /// Skips running a new build before using it. Tests only: their fake
    /// builds are not programs.
    #[doc(hidden)]
    pub fn without_smoke_test(mut self) -> Self {
        self.smoke_test = false;
        self
    }

    /// Overrides where the latest llama.cpp release is read (tests).
    pub fn with_release_api(mut self, url: impl Into<String>) -> Self {
        self.release_api = url.into();
        self
    }

    /// Overrides download hosts (tests / mirrors).
    pub fn with_hosts(mut self, hf: impl Into<String>, github: impl Into<String>) -> Self {
        self.hf_base = hf.into();
        self.gh_base = github.into();
        self
    }

    /// GPU the server should run on when several are present (laptops list
    /// the integrated GPU too, and llama.cpp would split the model).
    pub fn set_gpu_hint(&self, name: Option<String>) {
        if let Ok(mut g) = self.gpu_hint.lock() {
            *g = name;
        }
    }

    /// Memory choices for `reference`'s next start (a running server with
    /// other choices is restarted on its next request).
    pub fn set_tuning(&self, reference: &str, tuning: Tuning) {
        if let Ok(mut t) = self.tuning.lock() {
            t.insert(reference.to_string(), tuning);
        }
    }

    /// The person's load settings for `reference` (a running server with
    /// other settings is restarted on its next request).
    pub fn set_overrides(&self, reference: &str, overrides: LoadOverrides) {
        if let Ok(mut o) = self.overrides.lock() {
            if overrides == LoadOverrides::default() {
                o.remove(reference);
            } else {
                o.insert(reference.to_string(), overrides);
            }
        }
    }

    pub fn overrides_for(&self, reference: &str) -> LoadOverrides {
        self.overrides
            .lock()
            .ok()
            .and_then(|o| o.get(reference).copied())
            .unwrap_or_default()
    }

    fn tuning_for(&self, reference: &str) -> Tuning {
        self.tuning
            .lock()
            .ok()
            .and_then(|t| t.get(reference).copied())
            .unwrap_or_default()
    }

    fn needs_safe(&self, reference: &str) -> bool {
        self.needs_safe.lock().is_ok_and(|n| n.contains(reference))
    }

    /// The load settings a start of `reference` uses: the person's, made
    /// safe for a model that only starts that way (as [`Self::launch_tuning`]),
    /// or the running safe server would never match the request.
    fn launch_overrides(&self, reference: &str) -> LoadOverrides {
        self.effective_overrides(reference, self.overrides_for(reference))
    }

    /// `overrides` as a start of `reference` would run them (without flash
    /// attention forced on for a model that only starts the safe way): what
    /// a running server of it is compared with.
    pub fn effective_overrides(&self, reference: &str, overrides: LoadOverrides) -> LoadOverrides {
        if self.needs_safe(reference) {
            overrides.safe()
        } else {
            overrides
        }
    }

    /// The tuning a start of `reference` uses: the memory connector's, made
    /// safe for a model that only starts that way.
    fn launch_tuning(&self, reference: &str) -> Tuning {
        let mut t = self.tuning_for(reference);
        let overrides = self.overrides_for(reference);
        if let Some(cache) = overrides.kv_cache {
            t.cache = cache;
        }
        // llama.cpp refuses a quantized V cache without flash attention.
        if overrides.flash_attention == Some(false) {
            t.cache = KvCacheType::F16;
        }
        if self.needs_safe(reference) {
            t.safe()
        } else {
            t
        }
    }

    fn set_running(&self, server: Option<&Server>) {
        if let Ok(mut r) = self.running.lock() {
            *r = server.map(Server::snapshot);
        }
    }

    fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// What the GGUF header says about an installed model (layers, KV
    /// cost, MoE experts, MTP head).
    /// Size of the model's vision projector file (0 without one).
    pub fn projector_bytes(&self, reference: &str) -> u64 {
        self.manifest(reference)
            .and_then(|(dir, m)| m.mmproj.map(|f| dir.join(f)))
            .and_then(|p| std::fs::metadata(p).ok())
            .map_or(0, |m| m.len())
    }

    pub fn model_info(&self, reference: &str) -> RuntimeResult<GgufInfo> {
        self.gguf_info(reference)
    }

    /// Size of an installed model's files (as listed), `None` when it is
    /// not installed.
    pub fn model_size(&self, reference: &str) -> Option<u64> {
        self.manifest(reference).map(|(_, m)| m.size)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn runtime_dir(&self) -> PathBuf {
        self.runtime_dir_for(Flavor::Official)
    }

    fn runtime_dir_for(&self, flavor: Flavor) -> PathBuf {
        if flavor == Flavor::Official {
            if let Some(sel) = self.selection() {
                return self.root.join("runtime").join(sel.dir);
            }
        }
        self.root.join("runtime").join(flavor.tag())
    }

    /// The build chosen in Configurações → Avançado (a newer release or
    /// another variant), when its folder still holds an engine. Without one
    /// BURO runs the pinned build in `runtime/<tag>`.
    pub fn selection(&self) -> Option<Selection> {
        let text = std::fs::read_to_string(self.root.join("runtime").join(SELECTION_FILE)).ok()?;
        let sel: Selection = serde_json::from_str(&text).ok()?;
        safe_component(&sel.dir).ok()?;
        find_file(&self.root.join("runtime").join(&sel.dir), server_name(), 3)?;
        Some(sel)
    }

    /// The llama.cpp release that runs (`b12007`, or a newer one).
    pub fn official_tag(&self) -> String {
        self.selection()
            .map(|s| s.tag)
            .unwrap_or_else(|| LLAMA_CPP_TAG.to_string())
    }

    /// The release a model of `flavor` runs on.
    fn build_tag(&self, flavor: Flavor) -> String {
        match flavor {
            Flavor::Official => self.official_tag(),
            fork => fork.tag().to_string(),
        }
    }

    /// The prompt cache of a start: the plan's, or one sized here when no
    /// plan was made. `None` on a build whose options were not checked.
    fn prompt_cache_for(&self, reference: &str, settings: &LaunchSettings) -> Option<PromptCache> {
        let flavor = self.flavor_for(reference)?;
        if !is_checked_build(&self.build_tag(flavor)) {
            return None;
        }
        settings.tuning.prompt_cache.or_else(|| {
            // Not planned: count the whole model in RAM unless it is known
            // to be on the GPU.
            let in_ram = if settings.tuning.whole_on_gpu {
                0
            } else {
                self.model_size(reference).unwrap_or(0)
            };
            let kv = self
                .gguf_info(reference)
                .ok()
                .and_then(|i| i.kv_bytes_per_token)
                .map(|kv| settings.tuning.cache.from_f16(kv));
            Some(PromptCache::sized(
                buro_hardware::live_ram().1.saturating_sub(in_ram),
                checkpoint_bytes(kv, settings.context),
            ))
        })
    }

    /// What runs now, as a selection (the pinned build has none saved).
    fn current_selection(&self) -> Option<Selection> {
        if let Some(s) = self.selection() {
            return Some(s);
        }
        let package = self.installed_package()?;
        Some(Selection {
            tag: LLAMA_CPP_TAG.to_string(),
            package: package.id.to_string(),
            dir: LLAMA_CPP_TAG.to_string(),
            previous: None,
        })
    }

    /// The newest llama.cpp releases on GitHub, newest first (with the sha256
    /// GitHub publishes). Only when the person asks. GitHub answers 60
    /// questions an hour per internet connection, shared with every other
    /// program on it: the answer is kept for an hour, and used for longer
    /// when that limit is reached.
    pub async fn releases(&self) -> RuntimeResult<Vec<(String, Vec<ReleaseAsset>)>> {
        let file = self.root.join("runtime").join(RELEASES_FILE);
        let kept: Option<ReleaseCache> = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .filter(|c: &ReleaseCache| !c.releases.is_empty());
        let now = unix_now();
        if let Some(c) = &kept {
            if now.saturating_sub(c.fetched_at) < RELEASES_FRESH_SECS && c.fetched_at <= now {
                return Ok(c.releases.clone());
            }
        }
        let resp = self
            .client
            .get(&self.release_api)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| {
                tracing::info!(error = %e, "engine releases");
                err("não consegui falar com o GitHub; confira a internet")
            })?;
        let status = resp.status().as_u16();
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
        };
        if matches!(status, 403 | 429) {
            let wait = header("retry-after")
                .or_else(|| header("x-ratelimit-reset").map(|t| t.saturating_sub(now)))
                .unwrap_or(3600);
            return match kept {
                Some(c) => Ok(c.releases),
                None => Err(err(format!(
                    "o GitHub limita as consultas por hora de cada internet, e a sua chegou ao \
                     limite agora. Tente de novo em {} min",
                    wait.div_ceil(60).clamp(1, 60)
                ))),
            };
        }
        if !resp.status().is_success() {
            return Err(err(format!("o GitHub respondeu {}", resp.status())));
        }
        let v: serde_json::Value = resp.json().await.map_err(err)?;
        let releases = crate::builds::parse_releases(&v);
        if releases.is_empty() {
            return Err(err(
                "o GitHub não mostrou nenhuma versão do motor com arquivos",
            ));
        }
        let cache = ReleaseCache {
            fetched_at: now,
            releases,
        };
        if let Ok(text) = serde_json::to_vec(&cache) {
            let _ = std::fs::create_dir_all(self.root.join("runtime"));
            let _ = std::fs::write(&file, text);
        }
        Ok(cache.releases)
    }

    /// The newest build of a variant whose files are all published.
    pub async fn newest_build(&self, package: &'static Package) -> RuntimeResult<Build> {
        crate::builds::newest_build(package, &self.releases().await?).map_err(err)
    }

    /// Installs an engine build (a newer release or another variant), checks
    /// that it runs and makes it the one in use. The build in use before is
    /// kept for [`Self::rollback_engine`]; older ones are removed. Refused
    /// while a reply is being written. The next message starts the new one.
    pub async fn install_build(
        &self,
        build: &Build,
        on_progress: &(dyn Fn(u64, u64) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<()> {
        if self.busy() {
            return Err(err(
                "o motor está respondendo agora; tente de novo quando a resposta terminar",
            ));
        }
        let dir = build.dir_name();
        safe_component(&dir)?;
        let total = build.download_size();
        let mut done_before = 0u64;
        let mut files = Vec::new();
        for a in &build.archives {
            safe_component(&a.name)?;
            let dest = self.root.join("downloads").join(&a.name);
            let url = format!("{}/{}/{}", self.gh_base, build.tag, a.name);
            let progress = |done: u64, _t: u64| on_progress(done_before + done, total);
            download_file(
                &self.client,
                &url,
                &dest,
                Some(a.size),
                Some(&a.sha256),
                &progress,
                cancel,
            )
            .await?;
            done_before += a.size;
            files.push(dest);
        }
        let runtime = self.root.join("runtime");
        let target = runtime.join(&dir);
        let staging = target.with_extension("staging");
        let staging_task = staging.clone();
        let files_task = files.clone();
        tokio::task::spawn_blocking(move || -> RuntimeResult<()> {
            let _ = buro_model_manager::cleanup::remove_dir_all_auto(
                &staging_task,
                "llama.cpp engine staging",
            );
            for (i, f) in files_task.iter().enumerate() {
                let into = if i == 0 {
                    staging_task.clone()
                } else {
                    find_file(&staging_task, server_name(), 3)
                        .and_then(|p| p.parent().map(Path::to_path_buf))
                        .unwrap_or_else(|| staging_task.clone())
                };
                extract(f, &into)?;
            }
            Ok(())
        })
        .await
        .map_err(err)??;
        for f in &files {
            buro_model_manager::cleanup::remove_file_auto(f, "llama.cpp engine archive");
        }
        let bin = find_file(&staging, server_name(), 3)
            .ok_or_else(|| err("o pacote baixado não contém o llama-server"))?;
        // A build that does not even start is never put in use.
        let checked = if self.smoke_test {
            smoke_test(&bin).await
        } else {
            Ok(())
        };
        if let Err(e) = checked {
            let _ = buro_model_manager::cleanup::remove_dir_all_auto(
                &staging,
                "llama.cpp engine that did not start",
            );
            return Err(e);
        }
        std::fs::write(staging.join(".package"), build.package.id).map_err(err)?;
        let previous = self.current_selection().filter(|p| p.dir != dir);
        // The server running the old build stops; the next message starts
        // the new one.
        // The saved files belong to the build that wrote them.
        self.discard_server().await;
        self.stop_embedding_server().await;
        buro_model_manager::cleanup::replace_dir_auto(&staging, &target, "old llama.cpp engine")
            .map_err(|e| err(format!("erro ao instalar o motor: {e}")))?;
        let sel = Selection {
            tag: build.tag.clone(),
            package: build.package.id.to_string(),
            dir: dir.clone(),
            previous: previous.map(|mut p| {
                p.previous = None;
                Box::new(p)
            }),
        };
        self.save_selection(&sel)?;
        tracing::info!(tag = %build.tag, package = build.package.id, "engine build in use");
        Ok(())
    }

    /// "Voltar para a versão anterior": the build in use before the last
    /// change runs again (the current one becomes the way back).
    pub async fn rollback_engine(&self) -> RuntimeResult<Selection> {
        if self.busy() {
            return Err(err(
                "o motor está respondendo agora; tente de novo quando a resposta terminar",
            ));
        }
        let current = self
            .current_selection()
            .ok_or_else(|| err("nenhum motor instalado"))?;
        let previous = current
            .previous
            .clone()
            .ok_or_else(|| err("não há versão anterior guardada"))?;
        find_file(
            &self.root.join("runtime").join(&previous.dir),
            server_name(),
            3,
        )
        .ok_or_else(|| err("a versão anterior não está mais no disco"))?;
        self.discard_server().await;
        self.stop_embedding_server().await;
        let sel = Selection {
            previous: Some(Box::new(Selection {
                previous: None,
                ..current
            })),
            ..*previous
        };
        self.save_selection(&sel)?;
        Ok(sel)
    }

    /// Saves the build in use, forgets what the old one reported and
    /// removes builds that are neither in use nor the way back (forks a
    /// model needs stay).
    fn save_selection(&self, sel: &Selection) -> RuntimeResult<()> {
        let runtime = self.root.join("runtime");
        std::fs::create_dir_all(&runtime).map_err(err)?;
        let text = serde_json::to_vec_pretty(sel).map_err(err)?;
        std::fs::write(runtime.join(SELECTION_FILE), text).map_err(err)?;
        if let Ok(mut d) = self.devices.try_lock() {
            *d = None;
        }
        let keep: Vec<String> = std::iter::once(sel.dir.clone())
            .chain(sel.previous.as_ref().map(|p| p.dir.clone()))
            .collect();
        if let Ok(entries) = std::fs::read_dir(&runtime) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let is_build = e.path().is_dir()
                    && name.starts_with('b')
                    && !name.ends_with(".staging")
                    && name[1..].chars().next().is_some_and(|c| c.is_ascii_digit());
                if is_build && !keep.contains(&name) {
                    let _ = buro_model_manager::cleanup::remove_dir_all_auto(
                        &e.path(),
                        "llama.cpp engine no longer used",
                    );
                }
            }
        }
        Ok(())
    }

    /// Path of the installed official `llama-server`, if any.
    pub fn binary(&self) -> Option<PathBuf> {
        self.binary_for(Flavor::Official)
    }

    pub fn binary_for(&self, flavor: Flavor) -> Option<PathBuf> {
        find_file(&self.runtime_dir_for(flavor), server_name(), 3)
    }

    /// Build a model needs, from the tensor types in its file (`None`: a
    /// format no build BURO knows loads).
    pub fn flavor_for(&self, reference: &str) -> Option<Flavor> {
        match self.gguf_info(reference) {
            Ok(i) => flavor_for_tensor_types(&i.unknown_tensor_types),
            Err(_) => Some(Flavor::Official),
        }
    }

    /// The fork build a model needs and that is not installed yet: the
    /// counterpart of the official build on this machine.
    pub fn missing_engine(&self, reference: &str) -> Option<(Flavor, &'static Package)> {
        let flavor = self.flavor_for(reference)?;
        if flavor == Flavor::Official || self.binary_for(flavor).is_some() {
            return None;
        }
        let id = self.installed_package()?.id;
        Some((flavor, flavor.package(id)?))
    }

    pub fn runtime_installed(&self) -> bool {
        self.binary().is_some()
    }

    /// Whether the installed build knows a GGUF architecture (`qwen3`,
    /// `gemma4`, …): its name is in the llama library. `None` until the
    /// engine is installed.
    pub fn knows_architecture(&self, arch: &str) -> Option<bool> {
        if arch.is_empty()
            || !arch
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Some(false);
        }
        let bin = self.binary()?;
        let dir = bin.parent()?;
        let needle = format!("\0{arch}\0");
        let libs: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.contains("llama") && !n.ends_with(".gguf"))
            })
            .collect();
        Some(libs.iter().any(|p| {
            std::fs::read(p).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
        }))
    }

    /// Makes a GGUF already on disk an installed model: copied into the
    /// model folder (the original is left alone) with its manifest.
    pub fn adopt_local(&self, reference: &str, src: &Path) -> RuntimeResult<u64> {
        let dir = self.model_dir(reference)?;
        std::fs::create_dir_all(&dir).map_err(err)?;
        buro_model_manager::cleanup::remove_file_auto(
            &dir.join(MANIFEST),
            "manifest reset before adopting a model",
        );
        let name = src
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| n.to_ascii_lowercase().ends_with(".gguf"))
            .ok_or_else(|| err("o arquivo não é .gguf"))?;
        let dest = dir.join(name);
        let size = std::fs::copy(src, &dest).map_err(err)?;
        let manifest = Manifest {
            reference: reference.to_string(),
            file: name.to_string(),
            mmproj: None,
            size,
            quantization: None,
            family: None,
            folder: None,
        };
        std::fs::write(
            dir.join(MANIFEST),
            serde_json::to_vec_pretty(&manifest).map_err(err)?,
        )
        .map_err(err)?;
        if let Ok(mut c) = self.info.lock() {
            c.remove(reference);
        }
        tracing::info!(%reference, size, "adopted a local GGUF");
        Ok(size)
    }

    /// The build installed (`win-cuda13`, `linux-vulkan`, …).
    pub fn installed_package(&self) -> Option<&'static Package> {
        let id = std::fs::read_to_string(self.runtime_dir().join(".package")).ok()?;
        package_by_id(id.trim())
    }

    /// Downloads and unpacks a pinned build (every archive verified by
    /// sha256). `on_progress(done, total)` covers all archives.
    pub async fn install_runtime(
        &self,
        package: &Package,
        on_progress: &(dyn Fn(u64, u64) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<()> {
        self.install_runtime_for(Flavor::Official, package, on_progress, cancel)
            .await
    }

    /// [`Self::install_runtime`] for a given build (the official one or a
    /// fork a model needs), each in its own folder.
    pub async fn install_runtime_for(
        &self,
        flavor: Flavor,
        package: &Package,
        on_progress: &(dyn Fn(u64, u64) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<()> {
        if self.binary_for(flavor).is_some() {
            return Ok(());
        }
        let base = match flavor {
            Flavor::Official => &self.gh_base,
            Flavor::Prism => &self.prism_base,
        };
        let total = package.download_size();
        let mut done_before = 0u64;
        let mut files = Vec::new();
        for a in package.archives {
            let dest = self.root.join("downloads").join(a.name);
            let url = format!("{base}/{}/{}", flavor.tag(), a.name);
            let progress = |done: u64, _t: u64| on_progress(done_before + done, total);
            download_file(
                &self.client,
                &url,
                &dest,
                Some(a.size),
                Some(a.sha256),
                &progress,
                cancel,
            )
            .await?;
            done_before += a.size;
            files.push(dest);
        }
        let target = self.runtime_dir_for(flavor);
        let staging = target.with_extension("staging");
        let staging_task = staging.clone();
        let files_task = files.clone();
        tokio::task::spawn_blocking(move || -> RuntimeResult<()> {
            let _ = buro_model_manager::cleanup::remove_dir_all_auto(
                &staging_task,
                "llama.cpp engine staging",
            );
            for (i, f) in files_task.iter().enumerate() {
                // Extra archives (CUDA runtime DLLs) go next to the binary.
                let into = if i == 0 {
                    staging_task.clone()
                } else {
                    find_file(&staging_task, server_name(), 3)
                        .and_then(|p| p.parent().map(Path::to_path_buf))
                        .unwrap_or_else(|| staging_task.clone())
                };
                extract(f, &into)?;
            }
            Ok(())
        })
        .await
        .map_err(err)??;
        std::fs::write(staging.join(".package"), package.id).map_err(err)?;
        buro_model_manager::cleanup::replace_dir_auto(&staging, &target, "old llama.cpp engine")
            .map_err(|e| RuntimeError::Remote(format!("erro ao instalar o motor: {e}")))?;
        for f in files {
            buro_model_manager::cleanup::remove_file_auto(&f, "llama.cpp engine archive");
        }
        if self.binary_for(flavor).is_none() {
            return Err(RuntimeError::Remote(
                "o pacote baixado não contém o llama-server".into(),
            ));
        }
        tracing::info!(
            tag = flavor.tag(),
            package = package.id,
            "installed llama.cpp"
        );
        Ok(())
    }

    pub fn model_dir(&self, reference: &str) -> RuntimeResult<PathBuf> {
        let (m, v) = parse_ref(reference)
            .ok_or_else(|| RuntimeError::ModelNotFound(reference.to_string()))?;
        let dirs: Vec<PathBuf> = self
            .model_roots()
            .into_iter()
            .map(|r| r.join(m).join(v))
            .collect();
        // Where it is installed, else where its download stopped, else the
        // chosen folder.
        Ok(dirs
            .iter()
            .find(|d| d.join(MANIFEST).is_file())
            .or_else(|| dirs.iter().find(|d| d.is_dir()))
            .or(dirs.first())
            .cloned()
            .unwrap_or_default())
    }

    /// The folder of a model's files and what is installed there.
    fn manifest(&self, reference: &str) -> Option<(PathBuf, Manifest)> {
        let dir = self.model_dir(reference).ok()?;
        let text = std::fs::read_to_string(dir.join(MANIFEST)).ok()?;
        let m: Manifest = serde_json::from_str(&text).ok()?;
        let files = m.folder.clone().unwrap_or(dir);
        (m.reference == reference && files.join(&m.file).is_file()).then_some((files, m))
    }

    /// BURO's own folder for models (the default).
    pub fn default_models_dir(&self) -> PathBuf {
        self.root.join("models")
    }

    /// Where new models are downloaded to.
    pub fn models_dir(&self) -> PathBuf {
        self.models_dir
            .read()
            .ok()
            .and_then(|d| d.clone())
            .unwrap_or_else(|| self.default_models_dir())
    }

    /// Chooses where new models go (`None`: the default). Models already
    /// installed in the default folder keep working from there.
    pub fn set_models_dir(&self, dir: Option<PathBuf>) {
        if let Ok(mut d) = self.models_dir.write() {
            *d = dir;
        }
    }

    /// The chosen folder first, then the default one.
    fn model_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.models_dir()];
        let default = self.default_models_dir();
        if !roots.contains(&default) {
            roots.push(default);
        }
        roots
    }

    /// The GGUF file of an installed model.
    pub fn model_file(&self, reference: &str) -> Option<PathBuf> {
        self.manifest(reference).map(|(dir, m)| dir.join(m.file))
    }

    /// Whether the model's files belong to another program (see
    /// [`Self::link_model`]).
    pub fn is_linked(&self, reference: &str) -> bool {
        self.manifest(reference)
            .is_some_and(|(_, m)| m.folder.is_some())
    }

    /// Makes a GGUF of another program an installed model, used where it
    /// is: only a note about it is written, in BURO's own folder.
    pub fn link_model(
        &self,
        reference: &str,
        file: &Path,
        mmproj: Option<&str>,
        size: u64,
    ) -> RuntimeResult<()> {
        let (m, v) = parse_ref(reference)
            .ok_or_else(|| RuntimeError::ModelNotFound(reference.to_string()))?;
        let (Some(folder), Some(name)) = (file.parent(), file.file_name().and_then(|n| n.to_str()))
        else {
            return Err(err("arquivo de modelo inválido"));
        };
        let dir = self.default_models_dir().join(m).join(v);
        std::fs::create_dir_all(&dir).map_err(err)?;
        let manifest = Manifest {
            reference: reference.to_string(),
            file: name.to_string(),
            mmproj: mmproj.map(String::from),
            size,
            quantization: None,
            family: None,
            folder: Some(folder.to_path_buf()),
        };
        std::fs::write(
            dir.join(MANIFEST),
            serde_json::to_vec_pretty(&manifest).map_err(err)?,
        )
        .map_err(err)?;
        if let Ok(mut c) = self.info.lock() {
            c.remove(reference);
        }
        Ok(())
    }

    /// Forgets a linked model: removes BURO's note, never the files.
    pub fn unlink_model(&self, reference: &str) -> RuntimeResult<()> {
        let (m, v) = parse_ref(reference)
            .ok_or_else(|| RuntimeError::ModelNotFound(reference.to_string()))?;
        let dir = self.default_models_dir().join(m).join(v);
        let linked = std::fs::read_to_string(dir.join(MANIFEST))
            .ok()
            .and_then(|t| serde_json::from_str::<Manifest>(&t).ok())
            .is_some_and(|m| m.folder.is_some());
        if linked {
            std::fs::remove_file(dir.join(MANIFEST)).map_err(err)?;
            // Only when empty: nothing but the note is ever removed here.
            let _ = std::fs::remove_dir(&dir);
            let _ = dir.parent().map(std::fs::remove_dir);
        }
        if let Ok(mut c) = self.info.lock() {
            c.remove(reference);
        }
        Ok(())
    }

    pub fn model_installed(&self, reference: &str) -> bool {
        self.manifest(reference).is_some()
    }

    /// Files a model install downloads, as (repository path, size), for
    /// announcing the full download size up front.
    pub fn model_files(&self, reference: &str) -> Vec<(String, u64)> {
        let Ok((hf, _, _)) = self.catalog_entry(reference) else {
            return Vec::new();
        };
        let mut v = vec![(hf.file.clone(), hf.size.unwrap_or(0))];
        if let Some(m) = &hf.mmproj {
            v.push((m.file.clone(), m.size));
        }
        v
    }

    fn catalog_entry(
        &self,
        reference: &str,
    ) -> RuntimeResult<(HuggingFaceRef, Option<String>, String)> {
        let reg = self.registry.read().map_err(|_| err("registry lock"))?;
        let (m, v) = reg
            .match_install_ref(reference)
            .ok_or_else(|| RuntimeError::ModelNotFound(reference.to_string()))?;
        let hf = v
            .runtime_refs
            .hugging_face
            .clone()
            .ok_or(RuntimeError::Unsupported("modelo sem arquivo GGUF"))?;
        if !hf.is_pinned() {
            return Err(RuntimeError::Remote(format!(
                "o arquivo de {reference} não tem tamanho e sha256 fixados no catálogo"
            )));
        }
        Ok((hf, Some(v.quantization.clone()), m.family.clone()))
    }

    /// Downloads the GGUF (and vision projector) of a catalog model from
    /// Hugging Face, verifying size and sha256. Resumes partial files.
    pub async fn install_model(
        &self,
        reference: &str,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<()> {
        let (hf, quantization, family) = self.catalog_entry(reference)?;
        let dir = self.model_dir(reference)?;
        buro_model_manager::cleanup::remove_file_auto(
            &dir.join(MANIFEST),
            "manifest reset before installing a model",
        );
        let mut files = vec![(
            hf.file.clone(),
            hf.size.unwrap_or(0),
            hf.sha256.clone().unwrap_or_default(),
        )];
        if let Some(mm) = &hf.mmproj {
            files.push((mm.file.clone(), mm.size, mm.sha256.clone()));
        }
        for (path, size, sha) in &files {
            let dest = dir.join(file_name(path));
            let status = format!("pulling {}", file_name(path));
            if std::fs::metadata(&dest).is_ok_and(|m| m.len() == *size) {
                on_progress(PullProgress {
                    status,
                    digest: Some(path.clone()),
                    total: Some(*size),
                    completed: Some(*size),
                });
                continue;
            }
            let url = format!("{}/{}/resolve/main/{path}", self.hf_base, hf.repo);
            let progress = |done: u64, _t: u64| {
                on_progress(PullProgress {
                    status: status.clone(),
                    digest: Some(path.clone()),
                    total: Some(*size),
                    completed: Some(done),
                })
            };
            download_file(
                &self.client,
                &url,
                &dest,
                Some(*size),
                Some(sha),
                &progress,
                cancel,
            )
            .await?;
        }
        on_progress(PullProgress {
            status: "verifying sha256 digest".into(),
            digest: None,
            total: None,
            completed: None,
        });
        let manifest = Manifest {
            reference: reference.to_string(),
            file: file_name(&hf.file).to_string(),
            mmproj: hf.mmproj.as_ref().map(|m| file_name(&m.file).to_string()),
            size: hf.total_size(),
            quantization,
            family: Some(family),
            folder: None,
        };
        std::fs::write(
            dir.join(MANIFEST),
            serde_json::to_vec_pretty(&manifest).map_err(err)?,
        )
        .map_err(err)?;
        on_progress(PullProgress {
            status: "success".into(),
            digest: None,
            total: None,
            completed: None,
        });
        tracing::info!(%reference, "installed GGUF model");
        Ok(())
    }

    fn installed(&self) -> Vec<Manifest> {
        let mut out: Vec<Manifest> = Vec::new();
        let folders = self
            .model_roots()
            .into_iter()
            .filter_map(|r| std::fs::read_dir(r).ok())
            .flatten()
            .flatten();
        for m in folders {
            let Ok(variants) = std::fs::read_dir(m.path()) else {
                continue;
            };
            for v in variants.flatten() {
                let Ok(text) = std::fs::read_to_string(v.path().join(MANIFEST)) else {
                    continue;
                };
                if let Ok(man) = serde_json::from_str::<Manifest>(&text) {
                    if self.manifest(&man.reference).is_some()
                        && !out.iter().any(|o| o.reference == man.reference)
                    {
                        out.push(man);
                    }
                }
            }
        }
        out.sort_by(|a, b| a.reference.cmp(&b.reference));
        out
    }

    fn gguf_info(&self, reference: &str) -> RuntimeResult<GgufInfo> {
        if let Some(i) = self
            .info
            .lock()
            .ok()
            .and_then(|c| c.get(reference).cloned())
        {
            return Ok(i);
        }
        let (dir, m) = self
            .manifest(reference)
            .ok_or_else(|| RuntimeError::ModelNotFound(reference.to_string()))?;
        let info =
            read_info(&dir.join(&m.file)).map_err(|e| RuntimeError::Protocol(e.to_string()))?;
        if let Ok(mut c) = self.info.lock() {
            c.insert(reference.to_string(), info.clone());
        }
        Ok(info)
    }

    async fn list_devices(&self, bin: &Path) -> Vec<(String, String)> {
        let mut cache = self.devices.lock().await;
        if let Some(d) = cache.as_ref() {
            return d.clone();
        }
        let mut cmd = tokio::process::Command::new(bin);
        cmd.arg("--list-devices");
        hidden(&mut cmd, bin);
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let found = match tokio::time::timeout(Duration::from_secs(20), cmd.output()).await {
            Ok(Ok(out)) => {
                let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                parse_devices(&text)
            }
            _ => Vec::new(),
        };
        *cache = Some(found.clone());
        found
    }

    /// Arguments for `llama-server` (exposed for tests).
    pub fn server_args(
        reference: &str,
        model: &Path,
        mmproj: Option<&Path>,
        port: u16,
        api_key: &str,
        settings: LaunchSettings,
        device: Option<&str>,
    ) -> Vec<String> {
        let mut a: Vec<String> = vec![
            "-m".into(),
            model.display().to_string(),
            "--host".into(),
            "127.0.0.1".into(),
            "--port".into(),
            port.to_string(),
            "--api-key".into(),
            api_key.into(),
            "-a".into(),
            reference.into(),
            "-c".into(),
            settings.context.to_string(),
            "-np".into(),
            settings.parallel.to_string(),
            "--no-webui".into(),
            "-fa".into(),
            settings.flash_arg().into(),
        ];
        if settings.parallel > 1 {
            // One context for all, or each would get a part of it. By
            // default a new request would then clear the slots at rest,
            // and with them the conversation BURO saves.
            a.push("--kv-unified".into());
            a.push("--no-cache-idle-slots".into());
        }
        match settings.overrides.chat_template {
            // Only allowlisted names: never a path or text from the UI.
            // Jinja is on by default in llama-server: with it, the name
            // would be read as Jinja source (the prompt becomes the word).
            // `--no-jinja` first makes it pick the built-in template.
            Some(t) if builtin_chat_template(t).is_some() => {
                a.push("--no-jinja".into());
                a.push("--chat-template".into());
                a.push(t.into());
            }
            _ => a.push("--jinja".into()),
        }
        // llama-server turns it off for multimodal models (it says so).
        if mmproj.is_none() {
            a.push("--cache-reuse".into());
            a.push(CACHE_REUSE.to_string());
        }
        if settings.tuning.cache != KvCacheType::F16 {
            for flag in ["-ctk", "-ctv"] {
                a.push(flag.into());
                a.push(settings.tuning.cache.arg().into());
            }
        }
        if let Some(c) = settings.tuning.prompt_cache {
            a.push("--cache-ram".into());
            a.push(c.ram_mib.to_string());
            a.push("--ctx-checkpoints".into());
            a.push(c.checkpoints.to_string());
        }
        if settings.direct_load {
            a.push("--load-mode".into());
            a.push("none".into());
        }
        if settings.tuning.big_batch {
            a.push("-ub".into());
            a.push(BIG_UBATCH.to_string());
        }
        if let Some(n) = settings.tuning.cpu_moe_layers.filter(|n| *n > 0) {
            a.push("--n-cpu-moe".into());
            a.push(n.to_string());
        }
        if settings.mtp {
            a.push("--spec-type".into());
            a.push("draft-mtp".into());
        }
        if let Some(mm) = mmproj {
            a.push("--mmproj".into());
            a.push(mm.display().to_string());
            if settings.tuning.projector_on_cpu {
                a.push("--no-mmproj-offload".into());
            }
        }
        if let Some(n) = settings.gpu_layers {
            a.push("-ngl".into());
            a.push(n.to_string());
        }
        if let Some(d) = device {
            a.push("--device".into());
            a.push(d.into());
        }
        a
    }

    /// Returns a client for a server running `reference` with compatible
    /// settings, starting (or restarting) `llama-server` when needed. A
    /// server that crashed is started again here.
    pub async fn ensure_server(
        &self,
        reference: &str,
        gpu_layers: Option<u32>,
        context: Option<u32>,
    ) -> RuntimeResult<LlamaCppAdapter> {
        self.ensure_server_held(reference, gpu_layers, context)
            .await
            .map(|(api, _)| api)
    }

    /// [`Self::ensure_server`], plus a guard that keeps this server (and
    /// its model) until dropped. Taken under the same lock that loads it, so
    /// no other model can replace it in between. A server still answering
    /// someone else (the chat, another app through the local API) is not
    /// replaced until those answers end: before, a request for another
    /// model cut the answer in the middle.
    pub async fn ensure_server_held(
        &self,
        reference: &str,
        gpu_layers: Option<u32>,
        context: Option<u32>,
    ) -> RuntimeResult<(LlamaCppAdapter, InUse)> {
        self.ensure_held(reference, gpu_layers, context, SWITCH_WAIT, false)
            .await
    }

    /// [`Self::ensure_server_held`] for a request of another program: gives
    /// up with [`RuntimeError::Busy`] after `wait`, and with several slots
    /// uses one of its own ([`InUse::slot`]).
    pub async fn ensure_server_for_app(
        &self,
        reference: &str,
        gpu_layers: Option<u32>,
        context: Option<u32>,
        wait: Duration,
    ) -> RuntimeResult<(LlamaCppAdapter, InUse)> {
        self.ensure_held(reference, gpu_layers, context, wait, true)
            .await
    }

    async fn ensure_held(
        &self,
        reference: &str,
        gpu_layers: Option<u32>,
        context: Option<u32>,
        wait: Duration,
        other_app: bool,
    ) -> RuntimeResult<(LlamaCppAdapter, InUse)> {
        self.touch();
        let deadline = Instant::now() + wait;
        let mut waited = false;
        let (mut guard, tuning) = loop {
            if self.is_shutting_down() {
                return Err(RuntimeError::Cancelled);
            }
            let tuning = self.launch_tuning(reference);
            let overrides = self.launch_overrides(reference);
            let mut guard = self.server.lock().await;
            if let Some(s) = guard.as_mut() {
                if s.model == reference
                    && s.settings.serves(
                        gpu_layers.or(overrides.gpu_layers),
                        context,
                        tuning,
                        overrides,
                    )
                    && s.settings.parallel == self.parallel_for(reference)
                {
                    if s.alive() {
                        let held = self.hold_for(other_app, s.settings.parallel);
                        return Ok((s.api.clone(), held));
                    }
                    tracing::warn!(model = %reference, "llama-server exited; restarting");
                }
            }
            if !(guard.as_mut().is_some_and(Server::alive) && self.usage.busy()) {
                break (guard, tuning);
            }
            // Waits without the lock: status, the memory checks and the
            // end of the very answer being waited on all need it.
            drop(guard);
            if !waited {
                tracing::info!(model = %reference, "waiting for the answers in progress before switching models");
                waited = true;
            }
            if Instant::now() > deadline {
                return Err(RuntimeError::Busy(
                    "o motor está respondendo outro pedido com outro modelo; tente de novo daqui a pouco"
                        .into(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        let overrides = self.launch_overrides(reference);
        // A restart for changed load settings starts from them, not from
        // the layers the old server had.
        let keep = guard
            .as_ref()
            .filter(|s| s.model == reference && s.settings.overrides == overrides)
            .map(|s| s.settings);
        self.stop_held(&mut guard, SAVE_TIMEOUT).await;
        if self.is_shutting_down() {
            return Err(RuntimeError::Cancelled);
        }
        let mtp = self.gguf_info(reference).is_ok_and(|i| i.mtp_layers > 0);
        let gpu_layers = gpu_layers
            .or(overrides.gpu_layers)
            .or(keep.and_then(|k| k.gpu_layers));
        let cuda = self
            .installed_package()
            .is_some_and(|p| p.backend == crate::release::LlamaBackend::Cuda);
        let mut settings = LaunchSettings {
            gpu_layers,
            context: context
                .or(keep.map(|k| k.context))
                .unwrap_or(DEFAULT_CONTEXT),
            tuning,
            flash_attention: true,
            mtp,
            // Only when the plan fits the whole model: with layers spilling
            // to RAM it was slower (Qwen 3.6 35B: 46.8 tok/s against 137).
            direct_load: cfg!(windows)
                && cuda
                && gpu_layers.is_none_or(|n| n >= ALL_GPU_LAYERS)
                && tuning.whole_on_gpu,
            overrides,
            parallel: self.parallel_for(reference),
        };
        settings.tuning.prompt_cache = self.prompt_cache_for(reference, &settings);
        let settings = if self.needs_safe(reference) {
            settings.conservative()
        } else {
            settings
        };
        let server = match self.spawn(reference, settings).await {
            Err(RuntimeError::StartFailed(reason)) => {
                let Some(retry) = settings.retry_after(&reason) else {
                    return Err(RuntimeError::StartFailed(reason));
                };
                tracing::warn!(model = %reference, %reason, "llama-server failed to start; retrying with lighter options");
                let server = self.spawn(reference, retry).await?;
                // Not memory: this build or GPU does not take the options,
                // so every later start of the model goes without them.
                if !reason.starts_with(OUT_OF_MEMORY) {
                    if let Ok(mut n) = self.needs_safe.lock() {
                        n.insert(reference.to_string());
                    }
                }
                // Remembered, or the next request would not match the
                // running server and load the model again every message.
                self.set_tuning(reference, retry.tuning);
                server
            }
            other => other?,
        };
        let api = server.api.clone();
        let held = self.hold_for(other_app, server.settings.parallel);
        self.set_running(Some(&server));
        *guard = Some(server);
        Ok((api, held))
    }

    /// Whether [`Self::ensure_server`] with these arguments would reuse the
    /// running server, i.e. no model has to be loaded into memory first.
    /// False while a load is in progress (does not wait for it).
    pub async fn is_serving(
        &self,
        reference: &str,
        gpu_layers: Option<u32>,
        context: Option<u32>,
    ) -> bool {
        let tuning = self.launch_tuning(reference);
        let overrides = self.launch_overrides(reference);
        let Ok(mut guard) = self.server.try_lock() else {
            return false;
        };
        guard.as_mut().is_some_and(|s| {
            s.model == reference
                && s.settings.serves(
                    gpu_layers.or(overrides.gpu_layers),
                    context,
                    tuning,
                    overrides,
                )
                && s.settings.parallel == self.parallel_for(reference)
                && s.alive()
        })
    }

    async fn spawn(&self, reference: &str, settings: LaunchSettings) -> RuntimeResult<Server> {
        // A fork's own quantization runs on that fork's build; one no build
        // loads would exit at once with a generic "model loading error".
        let Some(flavor) = self.flavor_for(reference) else {
            let types = self
                .gguf_info(reference)
                .map(|i| i.unknown_tensor_types)
                .unwrap_or_default();
            return Err(RuntimeError::StartFailed(format!(
                "{UNSUPPORTED_FORMAT} (tensor types {types:?})"
            )));
        };
        let bin = self.binary_for(flavor).ok_or(RuntimeError::NotInstalled)?;
        let (dir, man) = self
            .manifest(reference)
            .ok_or_else(|| RuntimeError::ModelNotFound(reference.to_string()))?;
        let port = free_port()?;
        let key = uuid::Uuid::new_v4().simple().to_string();
        let hint = self.gpu_hint.lock().ok().and_then(|g| g.clone());
        let devices = self.list_devices(&bin).await;
        let device = pick_device(&devices, hint.as_deref());
        let mut args = Self::server_args(
            reference,
            &dir.join(&man.file),
            man.mmproj.as_ref().map(|m| dir.join(m)).as_deref(),
            port,
            &key,
            settings,
            device.as_deref(),
        );
        // Saved conversations ("já lido").
        let slots = self
            .slot_build(flavor, man.mmproj.as_ref().map(|m| dir.join(m)).as_deref())
            .filter(|_| std::fs::create_dir_all(self.slot_dir()).is_ok());
        if slots.is_some() {
            remove_partial_slot_files(&self.slot_dir());
            args.push("--slot-save-path".into());
            args.push(self.slot_dir().display().to_string());
        }
        if let Ok(mut o) = self.slot_owner.lock() {
            *o = None;
        }
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.args(&args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        hidden(&mut cmd, &bin);
        let mut child = cmd
            .spawn()
            .map_err(|e| RuntimeError::StartFailed(e.to_string()))?;
        #[cfg(windows)]
        if let (Some(job), Some(handle)) = (&self.job, child.raw_handle()) {
            if let Err(e) = job.assign_process(handle as isize) {
                tracing::warn!(error = %e, "llama-server not tied to BURO's lifetime");
            }
        }
        // Keep the end of the log in memory for error messages only.
        if let Ok(mut t) = self.stderr_tail.lock() {
            t.clear();
        }
        if let Some(stderr) = child.stderr.take() {
            let tail = self.stderr_tail.clone();
            tokio::spawn(async move {
                let mut lines = tokio::io::BufReader::new(stderr).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    if let Ok(mut t) = tail.lock() {
                        if t.len() == STDERR_LINES {
                            t.pop_front();
                        }
                        t.push_back(l);
                    }
                }
            });
        }
        tracing::info!(model = %reference, port, ?settings, device = ?device, ?flavor, "starting llama-server");
        let api = LlamaCppAdapter::new(format!("http://127.0.0.1:{port}")).with_api_key(key);
        let api = if settings.parallel > 1 {
            api.with_slot(0)
        } else {
            api
        };
        let mut server = Server {
            child,
            model: reference.to_string(),
            settings,
            api,
            weights: man.size,
            started: Instant::now(),
            slots,
        };
        if let Ok(mut l) = self.loading.lock() {
            *l = Some(Snapshot {
                model: server.model.clone(),
                settings,
                weights: server.weights,
                endpoint: server.api.endpoint().to_string(),
                pid: server.child.id(),
            });
        }
        let _loading = ClearOnDrop(&self.loading);
        self.abort_load
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            if self
                .abort_load
                .swap(false, std::sync::atomic::Ordering::SeqCst)
                || self.is_shutting_down()
            {
                let _ = server.child.kill().await;
                tracing::info!(model = %reference, "llama-server load aborted");
                return Err(RuntimeError::Cancelled);
            }
            if !server.alive() {
                return Err(RuntimeError::StartFailed(self.failure_reason()));
            }
            if server.api.is_ready().await {
                tracing::info!(
                    model = %reference,
                    secs = server.started.elapsed().as_secs_f32(),
                    "llama-server ready"
                );
                return Ok(server);
            }
            if Instant::now() > deadline {
                let _ = server.child.kill().await;
                return Err(RuntimeError::StartFailed(LOAD_TIMEOUT.into()));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// Short reason from the server log (out of memory, bad file, …).
    fn failure_reason(&self) -> String {
        let tail: Vec<String> = self
            .stderr_tail
            .lock()
            .map(|t| t.iter().cloned().collect())
            .unwrap_or_default();
        let important = tail
            .iter()
            .rev()
            .find(|l| {
                let l = l.to_ascii_lowercase();
                l.contains("error") || l.contains("failed") || l.contains("out of memory")
            })
            .or(tail.last())
            .cloned()
            .unwrap_or_else(|| "o llama-server encerrou ao iniciar".into());
        if important.to_ascii_lowercase().contains("memory") {
            format!("{OUT_OF_MEMORY}: {important}")
        } else {
            important
        }
    }

    fn slot_dir(&self) -> PathBuf {
        self.root.join("slots")
    }

    /// The llama.cpp release and the vision projector a saved conversation
    /// belongs to. The cache of a conversation with pictures has what this
    /// very projector made of them. `None` when such conversations cannot be
    /// saved: llama-server writes the pictures' place in the cache only since
    /// a recent build, and the fork was not checked.
    fn slot_build(&self, flavor: Flavor, projector: Option<&Path>) -> Option<String> {
        let tag = self.build_tag(flavor);
        let Some(projector) = projector else {
            return Some(tag);
        };
        if flavor != Flavor::Official || !is_checked_build(&tag) {
            return None;
        }
        let meta = std::fs::metadata(projector).ok()?;
        let modified = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        let name = projector.file_name()?.to_string_lossy();
        Some(format!("{tag}|{name}:{}:{modified}", meta.len()))
    }

    /// File of a conversation's saved KV cache for the running server: the
    /// model, `build` ([`Self::slot_build`]) and cache settings are in the
    /// name, so a file is only ever restored into a server that can read it.
    fn slot_file_name(
        conversation: &str,
        model: &str,
        settings: &LaunchSettings,
        build: &str,
    ) -> Option<String> {
        if conversation.is_empty()
            || !conversation
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return None;
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in format!(
            "{model}|{build}|{}|{:?}{}",
            settings.context,
            settings.tuning.cache,
            settings
                .overrides
                .chat_template
                .map(|t| format!("|{t}"))
                .unwrap_or_default()
        )
        .bytes()
        {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        Some(format!("{conversation}-{h:016x}.bin"))
    }

    /// Before a turn of `conversation` on `reference`: when the server's KV
    /// cache holds another conversation, saves that one (if it was long
    /// enough to be worth a file) and restores this one's file if there is
    /// one, so a long conversation is not read again from the start.
    /// Returns the tokens restored. Never fails the turn: any error just
    /// means the prompt is processed as usual. It waits while the server
    /// answers someone else, and may be dropped meanwhile.
    pub async fn switch_conversation(&self, reference: &str, conversation: &str) -> Option<u64> {
        let (api, file, settings) = {
            let guard = self.server.try_lock().ok()?;
            let s = guard.as_ref()?;
            if s.model != reference {
                return None;
            }
            let build = s.slots.as_deref()?;
            let file = Self::slot_file_name(conversation, &s.model, &s.settings, build)?;
            (s.api.clone(), file, s.settings)
        };
        let previous = self.slot_owner.lock().ok()?.clone();
        let uses = self.slot_uses.load(std::sync::atomic::Ordering::SeqCst);
        if let Some(p) = previous.filter(|p| p.file == file) {
            // Nothing else used the cache since this conversation's last
            // turn, or llama-server kept a newer copy of it in RAM than the
            // saved file. Without that copy (little RAM) the file is the
            // only way back.
            if p.uses == uses || self.kept_in_ram(reference, &settings, p.tokens) {
                return None;
            }
        }
        self.save_conversation(&api, SAVE_TIMEOUT).await;
        let mut restored = None;
        if self.slot_dir().join(&file).is_file() {
            // Nobody's until the restore ends. "Parar" drops this wait, and
            // the server may load the file all the same: the slot would hold
            // this conversation under the name of the one before.
            if let Ok(mut o) = self.slot_owner.lock() {
                *o = None;
            }
            match api.slot_file("restore", &file).await {
                Ok(n) => {
                    tracing::info!(tokens = n, "restored a conversation's cache");
                    restored = Some(n);
                }
                Err(e) => {
                    tracing::info!(error = %e, "stale conversation cache removed");
                    let _ = std::fs::remove_file(self.slot_dir().join(&file));
                }
            }
        }
        if let Ok(mut o) = self.slot_owner.lock() {
            *o = Some(SlotOwner {
                file,
                tokens: restored.unwrap_or(0),
                uses,
                dirty: false,
                save_failed: false,
            });
        }
        restored
    }

    /// Whether llama-server's RAM cache has room for a conversation of
    /// `tokens`, so it kept it when another request took the slot.
    fn kept_in_ram(&self, reference: &str, settings: &LaunchSettings, tokens: u64) -> bool {
        // Without the option llama-server keeps up to 8 GB.
        let Some(cache) = settings.tuning.prompt_cache else {
            return true;
        };
        let kv = self
            .gguf_info(reference)
            .ok()
            .and_then(|i| i.kv_bytes_per_token)
            .map_or(0, |kv| settings.tuning.cache.from_f16(kv));
        cache.holds(kv.saturating_mul(tokens))
    }

    /// Writes the conversation in the server's cache to its file when a turn
    /// ended since the last save. Every place that replaces that cache or
    /// stops the server comes here first. Written under another name and
    /// renamed at the end; gives up after `timeout`, sooner when BURO starts
    /// to close. Returns whether the conversation was saved.
    async fn save_conversation(&self, api: &LlamaCppAdapter, timeout: Duration) -> bool {
        let current = || {
            let uses = self.slot_uses.load(std::sync::atomic::Ordering::SeqCst);
            let owner = self.slot_owner.lock().ok()?.clone()?;
            owner.worth_saving(uses).then_some(owner)
        };
        if current().is_none() {
            return false;
        }
        let mut late = std::pin::pin!(self.save_time_over(timeout));
        let _one = tokio::select! {
            one = self.saving.lock() => one,
            () = &mut late => return false,
        };
        // Saved while this waited.
        let Some(owner) = current() else {
            return false;
        };
        let file = self.slot_dir().join(&owner.file);
        let partial = file.with_extension(PARTIAL_SLOT);
        let Some(name) = partial.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let started = Instant::now();
        let saved = tokio::select! {
            r = api.slot_file("save", name) => match r {
                // A full context shared with other programs may have
                // emptied it: the file of before is worth more.
                Ok(0) => Err("the cache is empty".to_string()),
                r => r.map_err(|e| e.to_string()),
            },
            () = &mut late => Err("took too long".to_string()),
        };
        let result = saved.and_then(|tokens| {
            // Not when another request took the slot or the conversation was
            // deleted meanwhile: the file may hold something else. Checked
            // and renamed under the lock a deletion takes first.
            let uses = self.slot_uses.load(std::sync::atomic::Ordering::SeqCst);
            let mut o = self.slot_owner.lock().map_err(|e| e.to_string())?;
            let o = o
                .as_mut()
                .filter(|o| {
                    o.worth_saving(uses) && o.file == owner.file && o.tokens == owner.tokens
                })
                .ok_or("the cache changed meanwhile")?;
            std::fs::rename(&partial, &file).map_err(|e| e.to_string())?;
            o.dirty = false;
            Ok(tokens)
        });
        match result {
            Ok(tokens) => {
                tracing::info!(
                    tokens,
                    ms = started.elapsed().as_millis() as u64,
                    "saved the conversation cache"
                );
                evict_slot_files(&self.slot_dir(), &owner.file);
                true
            }
            Err(reason) => {
                tracing::info!(%reason, "could not save the conversation cache");
                let _ = std::fs::remove_file(&partial);
                if let Ok(mut o) = self.slot_owner.lock() {
                    if let Some(o) = o.as_mut().filter(|o| o.file == owner.file) {
                        o.save_failed = true;
                    }
                }
                false
            }
        }
    }

    /// Ends after `timeout`, or [`CLOSING_SAVE_TIMEOUT`] after BURO starts to
    /// close: a save already running (a model switch) holds the lock the exit
    /// needs, and a server left behind would keep the GPU.
    async fn save_time_over(&self, timeout: Duration) {
        let mut end = tokio::time::Instant::now() + timeout;
        let mut closing = false;
        loop {
            let now = tokio::time::Instant::now();
            if !closing && self.is_shutting_down() {
                closing = true;
                end = end.min(now + CLOSING_SAVE_TIMEOUT);
            }
            if now >= end {
                return;
            }
            tokio::time::sleep_until(end.min(now + Duration::from_millis(100))).await;
        }
    }

    /// Saves the conversation in the cache once nothing used the engine for
    /// `idle`, so a crash or a power cut does not lose it and the next stop
    /// has nothing to wait for. Not after each answer: a long conversation
    /// is a file of gigabytes.
    pub async fn save_if_idle(&self, idle: Duration) -> bool {
        if self.usage.busy() || self.idle_for() < idle {
            return false;
        }
        let failed = |o: &SlotOwner| o.save_failed;
        if self
            .slot_owner
            .lock()
            .is_ok_and(|o| o.as_ref().is_some_and(failed))
        {
            return false;
        }
        let api = {
            let Ok(guard) = self.server.try_lock() else {
                return false;
            };
            match guard.as_ref() {
                Some(s) if s.slots.is_some() => s.api.clone(),
                _ => return false,
            }
        };
        self.save_conversation(&api, SAVE_TIMEOUT).await
    }

    /// A deleted conversation: its saved cache files go too.
    pub fn forget_conversation(&self, conversation: &str) {
        if conversation.is_empty()
            || !conversation
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return;
        }
        let prefix = format!("{conversation}-");
        // First, so a save that ends now discards its file instead of
        // leaving one after the others are gone.
        if let Ok(mut o) = self.slot_owner.lock() {
            if o.as_ref().is_some_and(|x| x.file.starts_with(&prefix)) {
                *o = None;
            }
        }
        if let Ok(entries) = std::fs::read_dir(self.slot_dir()) {
            for e in entries.flatten() {
                let name = e.file_name();
                let name = name.to_string_lossy();
                // Exactly "<id>-<16 hex>.bin" (or still being written):
                // another id that only starts with this one is left alone.
                let ours = name
                    .strip_prefix(&prefix)
                    .and_then(|rest| {
                        rest.strip_suffix(".bin")
                            .or_else(|| rest.strip_suffix(PARTIAL_SLOT)?.strip_suffix('.'))
                    })
                    .is_some_and(|h| h.len() == 16 && h.chars().all(|c| c.is_ascii_hexdigit()));
                if ours {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    /// After a turn: how many tokens the conversation now has in the cache,
    /// and the number of the turn's own last request
    /// ([`ChatOutcome::engine_request`]). Not the count as it is now: the
    /// server answers one request at a time, so another app's may have been
    /// waiting behind this turn and take the cache next. `None` (the turn
    /// failed, or used tools): what is in the cache is not known well enough
    /// to be saved.
    pub fn note_conversation_tokens(&self, tokens: u64, request: Option<u64>) {
        let others = self
            .usage
            .in_flight_chat
            .load(std::sync::atomic::Ordering::SeqCst);
        let (tokens, uses) = if others > 0 {
            // Another request still waits for the server: the cache is about
            // to be its own. No count is ever this one.
            (tokens, u64::MAX)
        } else {
            match request {
                Some(n) => (tokens, n),
                None => (0, self.slot_uses.load(std::sync::atomic::Ordering::SeqCst)),
            }
        };
        if let Ok(mut o) = self.slot_owner.lock() {
            if let Some(owner) = o.as_mut() {
                owner.tokens = tokens;
                owner.uses = uses;
                owner.dirty = true;
                owner.save_failed = false;
            }
        }
    }

    /// Model the server runs or is loading, without waiting for a load to
    /// finish (unlike [`Self::active_model`]).
    pub fn current_model(&self) -> Option<(String, LaunchSettings)> {
        self.peek().map(|s| (s.model, s.settings))
    }

    /// Model being loaded right now, if any (does not wait for the load).
    pub fn loading_model(&self) -> Option<String> {
        self.loading
            .lock()
            .ok()
            .and_then(|l| l.as_ref().map(|s| s.model.clone()))
    }

    /// Stops a model load in progress (the request waiting on it gets
    /// [`RuntimeError::Cancelled`]). Returns whether one was running.
    pub fn abort_loading(&self) -> bool {
        let loading = self.loading.lock().map(|l| l.is_some()).unwrap_or(false);
        if loading {
            self.abort_load
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        loading
    }

    fn touch(&self) {
        self.usage.touch();
    }

    /// Time since the last use of the engine.
    pub fn idle_for(&self) -> Duration {
        self.usage
            .last
            .lock()
            .map(|t| t.elapsed())
            .unwrap_or_default()
    }

    /// A request is using the server right now.
    pub fn busy(&self) -> bool {
        self.usage.busy()
    }

    /// Answers at the same time ("Respostas ao mesmo tempo", 1 to
    /// [`MAX_PARALLEL`]): BURO's own requests keep the first slot, with the
    /// conversation in its cache, and other programs share the others. They
    /// all share one context. The next request loads the model again with it.
    pub fn set_parallel(&self, parallel: u32) {
        self.parallel.store(
            parallel.clamp(1, MAX_PARALLEL),
            std::sync::atomic::Ordering::SeqCst,
        );
    }

    fn parallel_for(&self, reference: &str) -> u32 {
        // Or the server started without it would never match a request.
        if self.needs_safe(reference) {
            return 1;
        }
        self.parallel.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn hold_for(&self, other_app: bool, parallel: u32) -> InUse {
        if !other_app || parallel < 2 {
            return self.hold_server();
        }
        let mut held = self.hold();
        held.slot = Some(self.usage.take_slot(parallel));
        held
    }

    /// [`Self::hold`] for a request to the chat server, which may replace
    /// the conversation in its cache.
    fn hold_server(&self) -> InUse {
        let before = self
            .slot_uses
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.usage
            .in_flight_chat
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut held = self.hold();
        held.request = Some(before + 1);
        held
    }

    /// Marks the server as in use until the returned guard is dropped.
    pub fn hold(&self) -> InUse {
        self.usage
            .in_flight
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.touch();
        InUse {
            usage: self.usage.clone(),
            request: None,
            slot: None,
        }
    }

    /// Frees the GPU when nothing asked for the model for `idle` and no
    /// request holds it ([`LlamaEngine::hold`]; an answer streaming to
    /// another app counts). The
    /// conversation in its cache is saved first, so the next message goes on
    /// from where it was. Returns the model unloaded.
    pub async fn unload_if_idle(&self, idle: Duration) -> Option<String> {
        if self.usage.busy() || self.idle_for() < idle {
            return None;
        }
        let embed = self.stop_embedding_server().await;
        self.free_chat_if_idle(idle, None).await.or(embed)
    }

    /// Frees `reference` alone (chat or embedding) when nothing used the
    /// engine for `idle`: a program asked for less time than the person.
    pub async fn free_if_idle(&self, reference: &str, idle: Duration) -> bool {
        if self.usage.busy() || self.idle_for() < idle {
            return false;
        }
        if self.embedding_model().as_deref() == Some(reference) {
            self.stop_embedding_server_for(reference).await;
            return true;
        }
        self.free_chat_if_idle(idle, Some(reference))
            .await
            .is_some()
    }

    async fn free_chat_if_idle(&self, idle: Duration, only: Option<&str>) -> Option<String> {
        let (api, model) = {
            let g = self.server.try_lock().ok()?;
            let s = g.as_ref()?;
            if only.is_some_and(|m| m != s.model) {
                return None;
            }
            (s.api.clone(), s.model.clone())
        };
        self.save_conversation(&api, SAVE_TIMEOUT).await;
        // A request that came in meanwhile keeps the model.
        let mut guard = self.server.lock().await;
        if self.usage.busy()
            || self.idle_for() < idle
            || guard.as_ref().is_none_or(|s| s.model != model)
        {
            return None;
        }
        self.kill_held(&mut guard).await;
        tracing::info!(%model, idle_secs = idle.as_secs(), "freed the GPU after the model sat idle");
        Some(model)
    }

    /// A server answering `/v1/embeddings` for `reference` (an embedding
    /// model), started when needed next to the chat server.
    pub async fn ensure_embedding_server(&self, reference: &str) -> RuntimeResult<LlamaCppAdapter> {
        self.touch();
        if self.is_shutting_down() {
            return Err(RuntimeError::Cancelled);
        }
        let mut guard = self.embed_server.lock().await;
        if let Some(s) = guard.as_mut() {
            if s.model == reference && matches!(s.child.try_wait(), Ok(None)) {
                return Ok(s.api.clone());
            }
        }
        if let Some(mut old) = guard.take() {
            let _ = old.child.kill().await;
        }
        let flavor = self
            .flavor_for(reference)
            .ok_or_else(|| RuntimeError::StartFailed(UNSUPPORTED_FORMAT.to_string()))?;
        let bin = self.binary_for(flavor).ok_or(RuntimeError::NotInstalled)?;
        let (dir, man) = self
            .manifest(reference)
            .ok_or_else(|| RuntimeError::ModelNotFound(reference.to_string()))?;
        let port = free_port()?;
        let key = uuid::Uuid::new_v4().simple().to_string();
        let hint = self.gpu_hint.lock().ok().and_then(|g| g.clone());
        let device = pick_device(&self.list_devices(&bin).await, hint.as_deref());
        let context = self
            .gguf_info(reference)
            .ok()
            .and_then(|i| i.context_length)
            .map_or(EMBED_CONTEXT, |c| c.clamp(256, EMBED_CONTEXT));
        let mut args = Self::embedding_args(reference, &dir.join(&man.file), port, &key, context);
        if let Some(d) = device {
            args.push("--device".into());
            args.push(d);
        }
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.args(&args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        hidden(&mut cmd, &bin);
        let mut child = cmd
            .spawn()
            .map_err(|e| RuntimeError::StartFailed(e.to_string()))?;
        #[cfg(windows)]
        if let (Some(job), Some(handle)) = (&self.job, child.raw_handle()) {
            if let Err(e) = job.assign_process(handle as isize) {
                tracing::warn!(error = %e, "embedding server not tied to BURO's lifetime");
            }
        }
        tracing::info!(model = %reference, port, "starting embedding server");
        let api = LlamaCppAdapter::new(format!("http://127.0.0.1:{port}")).with_api_key(key);
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            if self.is_shutting_down() {
                let _ = child.kill().await;
                return Err(RuntimeError::Cancelled);
            }
            if !matches!(child.try_wait(), Ok(None)) {
                return Err(RuntimeError::StartFailed(
                    "o modelo de embeddings não iniciou".into(),
                ));
            }
            if api.is_ready().await {
                break;
            }
            if Instant::now() > deadline {
                let _ = child.kill().await;
                return Err(RuntimeError::StartFailed(
                    "o modelo de embeddings demorou demais para carregar".into(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        *guard = Some(EmbedServer {
            child,
            model: reference.to_string(),
            api: api.clone(),
        });
        Ok(api)
    }

    /// Arguments of the embedding server (exposed for tests).
    pub fn embedding_args(
        reference: &str,
        model: &Path,
        port: u16,
        api_key: &str,
        context: u32,
    ) -> Vec<String> {
        [
            "-m",
            &model.display().to_string(),
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--api-key",
            api_key,
            "-a",
            reference,
            "--embeddings",
            "-c",
            &context.to_string(),
            // A whole input goes in one batch.
            "-b",
            &context.to_string(),
            "-ub",
            &context.to_string(),
            "-np",
            "1",
            "--no-webui",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    /// Model the embedding server runs, if one is up. Does not wait: `None`
    /// while it is being started or stopped.
    pub fn embedding_model(&self) -> Option<String> {
        self.embed_server
            .try_lock()
            .ok()
            .and_then(|g| g.as_ref().map(|s| s.model.clone()))
    }

    /// Stops the embedding server; returns the model it ran.
    pub async fn stop_embedding_server(&self) -> Option<String> {
        let mut s = self.embed_server.lock().await.take()?;
        let _ = s.child.kill().await;
        Some(s.model)
    }

    /// Stops the embedding server when it runs `reference`.
    async fn stop_embedding_server_for(&self, reference: &str) {
        let mut guard = self.embed_server.lock().await;
        if guard.as_ref().is_some_and(|s| s.model == reference) {
            if let Some(mut s) = guard.take() {
                let _ = s.child.kill().await;
            }
        }
    }

    /// Stops the server (frees all GPU memory it held), keeping the
    /// conversation in its cache for later.
    pub async fn stop_server(&self) {
        let mut guard = self.server.lock().await;
        self.stop_held(&mut guard, SAVE_TIMEOUT).await;
    }

    /// Stops the server without saving anything: its model or its build is
    /// about to go, and a saved cache only fits the two that made it.
    async fn discard_server(&self) {
        let mut guard = self.server.lock().await;
        self.kill_held(&mut guard).await;
    }

    /// Saves the conversation in the cache, then stops the server. The
    /// caller holds the lock: no request can start in between.
    async fn stop_held(&self, server: &mut Option<Server>, save: Duration) {
        if let Some(s) = server.as_mut() {
            if s.slots.is_some() && s.alive() {
                self.save_conversation(&s.api, save).await;
            }
        }
        self.kill_held(server).await;
    }

    async fn kill_held(&self, server: &mut Option<Server>) {
        if let Ok(mut o) = self.slot_owner.lock() {
            *o = None;
        }
        if let Some(mut s) = server.take() {
            self.set_running(None);
            let _ = s.child.kill().await;
            // Windows does not delete a file the server was still writing.
            remove_partial_slot_files(&self.slot_dir());
            tracing::info!(model = %s.model, "stopped llama-server");
        }
    }

    /// Stops the server running `reference` once no request holds it, so an
    /// answer streaming to the chat or to another app is not cut. Waits up
    /// to `wait` (zero: not at all) and gives up when `cancel` fires.
    /// `Ok(false)`: the server was not running this model.
    pub async fn unload_when_free(
        &self,
        reference: &str,
        wait: Duration,
        cancel: &CancellationToken,
    ) -> RuntimeResult<bool> {
        let deadline = Instant::now() + wait;
        loop {
            {
                // Checked and killed under the lock: a request that reuses
                // the server takes its hold under the same lock.
                let mut guard = self.server.lock().await;
                if guard.as_ref().is_none_or(|s| s.model != reference) {
                    return Ok(false);
                }
                if !self.usage.busy() {
                    self.stop_held(&mut guard, SAVE_TIMEOUT).await;
                    return Ok(true);
                }
            }
            if Instant::now() >= deadline {
                return Err(RuntimeError::Remote(
                    "o modelo está respondendo agora; tente de novo quando a resposta terminar"
                        .into(),
                ));
            }
            tokio::select! {
                _ = cancel.cancelled() => return Err(RuntimeError::Cancelled),
                _ = tokio::time::sleep(Duration::from_millis(200)) => {}
            }
        }
    }

    /// BURO is closing: a load or a wait for another answer stops at once
    /// (both hold the lock the stop needs), then both servers stop. The
    /// conversation in the cache gets [`CLOSING_SAVE_TIMEOUT`] to be saved.
    pub async fn shutdown(&self) {
        self.shutting_down
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.abort_load
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.stop_embedding_server().await;
        let mut guard = self.server.lock().await;
        self.stop_held(&mut guard, CLOSING_SAVE_TIMEOUT).await;
    }

    /// Process id of the running server (diagnostics and tests).
    pub async fn server_pid(&self) -> Option<u32> {
        self.peek().and_then(|p| p.pid)
    }

    /// The running server, without waiting: while a model is loading the
    /// lock is held for up to minutes, and status queries must not hang.
    /// A model still loading is reported too: it is already taking memory.
    fn peek(&self) -> Option<Snapshot> {
        let Ok(mut g) = self.server.try_lock() else {
            return self
                .loading
                .lock()
                .ok()
                .and_then(|l| l.clone())
                .or_else(|| self.running.lock().ok().and_then(|r| r.clone()));
        };
        let s = g.as_mut()?;
        s.alive().then(|| s.snapshot())
    }

    /// Model the server is running, if it is alive.
    pub async fn active_model(&self) -> Option<(String, LaunchSettings)> {
        let mut g = self.server.lock().await;
        let s = g.as_mut()?;
        s.alive().then(|| (s.model.clone(), s.settings))
    }

    /// Runs `f` against the server, restarting it once if it was found
    /// dead before the request reached it. Returns the request's number
    /// too (see [`InUse::request`]).
    async fn with_server<T, F, Fut>(
        &self,
        model: &str,
        gpu_layers: Option<u32>,
        context: Option<u32>,
        f: F,
    ) -> RuntimeResult<(T, Option<u64>)>
    where
        F: Fn(LlamaCppAdapter) -> Fut,
        Fut: std::future::Future<Output = RuntimeResult<T>>,
    {
        let (api, held) = self.ensure_server_held(model, gpu_layers, context).await?;
        match f(api).await {
            Err(RuntimeError::NotRunning) => {
                tracing::warn!(%model, "llama-server unreachable; restarting once");
                // Its own hold would make the restart wait for itself.
                drop(held);
                let (api, held) = self.ensure_server_held(model, gpu_layers, context).await?;
                Ok((f(api).await?, held.request))
            }
            other => Ok((other?, held.request)),
        }
    }
}

#[cfg(windows)]
fn kill_on_close_job() -> Option<win32job::Job> {
    let mut info = win32job::ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    match win32job::Job::create_with_limit_info(&info) {
        Ok(job) => Some(job),
        Err(e) => {
            tracing::warn!(error = %e, "could not create the job object for llama-server");
            None
        }
    }
}

/// Whether a Jinja chat template renders tool definitions and calls.
pub fn template_supports_tools(template: &str) -> bool {
    template.contains("tools") && template.contains("tool_call")
}

fn server_name() -> &'static str {
    if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    }
}

/// Configures a command to run without a console window, from the binary's
/// directory (where its shared libraries are).
fn hidden(cmd: &mut tokio::process::Command, bin: &Path) {
    let dir = bin.parent().unwrap_or(Path::new("."));
    cmd.current_dir(dir)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(target_os = "linux")]
    cmd.env("LD_LIBRARY_PATH", dir);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A new engine must answer `--version` before it is used: an archive that
/// does not run on this machine (missing driver, wrong CPU) is refused.
async fn smoke_test(bin: &Path) -> RuntimeResult<()> {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.arg("--version");
    hidden(&mut cmd, bin);
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    match tokio::time::timeout(SMOKE_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => Ok(()),
        Ok(Ok(out)) => {
            let text = String::from_utf8_lossy(&out.stderr);
            let last = text.lines().last().unwrap_or("").trim();
            Err(err(format!(
                "o motor novo não abriu neste computador ({}); nada mudou",
                if last.is_empty() {
                    "sem mensagem"
                } else {
                    last
                }
            )))
        }
        Ok(Err(e)) => Err(err(format!(
            "o motor novo não abriu neste computador ({e}); nada mudou"
        ))),
        Err(_) => Err(err("o motor novo não respondeu; nada mudou")),
    }
}

fn free_port() -> RuntimeResult<u16> {
    let l = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| RuntimeError::StartFailed(format!("sem porta livre: {e}")))?;
    l.local_addr()
        .map(|a| a.port())
        .map_err(|e| RuntimeError::StartFailed(e.to_string()))
}

/// Finds `name` under `dir`, at most `depth` levels down.
fn find_file(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .find_map(|e| find_file(&e.path(), name, depth - 1))
}

/// Parses `--list-devices` lines like
/// `  Vulkan0: NVIDIA GeForce RTX 5090 Laptop GPU (24137 MiB, 23369 MiB free)`.
pub fn parse_devices(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let (name, desc) = l.trim().split_once(": ")?;
            let ok = !name.is_empty()
                && !name.contains(' ')
                && name.chars().last().is_some_and(|c| c.is_ascii_digit());
            let desc = desc.split(" (").next().unwrap_or(desc).trim();
            ok.then(|| (name.to_string(), desc.to_string()))
        })
        .collect()
}

/// With several GPUs, the one matching the profiled GPU, else the first
/// that is not an integrated Intel/AMD adapter. `None` with one device (or
/// none), so llama.cpp keeps its default.
pub fn pick_device(devices: &[(String, String)], gpu_name: Option<&str>) -> Option<String> {
    if devices.len() < 2 {
        return None;
    }
    if let Some(name) = gpu_name.map(str::to_ascii_lowercase) {
        // The exact name first: "RTX 3060" is also part of "RTX 3060 Ti",
        // another card with another amount of memory.
        let exact = devices.iter().find(|(_, d)| d.eq_ignore_ascii_case(&name));
        let close = || {
            devices.iter().find(|(_, d)| {
                let d = d.to_ascii_lowercase();
                d.contains(&name) || name.contains(&d)
            })
        };
        if let Some((n, _)) = exact.or_else(close) {
            return Some(n.clone());
        }
    }
    let integrated = |d: &str| {
        let d = d.to_ascii_lowercase();
        d == "intel(r) graphics"
            || d.contains("uhd")
            || d.contains("iris")
            || d.contains("radeon(tm) graphics")
    };
    devices
        .iter()
        .find(|(_, d)| !integrated(d))
        .map(|(n, _)| n.clone())
}

#[async_trait]
impl RuntimeAdapter for LlamaEngine {
    fn kind(&self) -> RuntimeKind {
        RuntimeKind::LlamaCpp
    }

    fn capabilities(&self) -> RuntimeCapabilities {
        RuntimeCapabilities {
            can_pull: true,
            can_delete: true,
            can_stream_chat: true,
            can_report_memory: true,
            can_unload: true,
        }
    }

    async fn detect(&self) -> RuntimeStatus {
        let running = self.peek();
        let endpoint = running.as_ref().map(|s| s.endpoint.clone());
        RuntimeStatus {
            kind: RuntimeKind::LlamaCpp,
            installed: self.runtime_installed(),
            running: running.is_some(),
            version: self
                .runtime_installed()
                .then(|| match self.installed_package() {
                    Some(p) => format!("{} ({})", self.official_tag(), p.backend.label()),
                    None => self.official_tag(),
                }),
            executable: self.binary().map(|p| p.display().to_string()),
            endpoint: endpoint.unwrap_or_else(|| "http://127.0.0.1".into()),
            managed: true,
        }
    }

    fn install_url(&self) -> &'static str {
        "https://github.com/ggml-org/llama.cpp/releases"
    }

    /// The server starts with the first message (it needs a model); this
    /// only checks that the engine is installed.
    async fn start(&self) -> RuntimeResult<()> {
        if self.runtime_installed() {
            Ok(())
        } else {
            Err(RuntimeError::NotInstalled)
        }
    }

    async fn stop(&self) -> RuntimeResult<()> {
        let _ = self.stop_embedding_server().await;
        self.stop_server().await;
        Ok(())
    }

    /// True when the engine can serve: installed models are started on
    /// demand, so "healthy" means "installed".
    async fn health_check(&self) -> bool {
        self.runtime_installed()
    }

    async fn list_models(&self) -> RuntimeResult<Vec<InstalledModel>> {
        Ok(self
            .installed()
            .into_iter()
            .map(|m| InstalledModel {
                name: m.reference,
                size: m.size,
                digest: None,
                family: m.family,
                parameter_size: None,
                quantization: m.quantization,
                modified_at: None,
            })
            .collect())
    }

    async fn loaded_models(&self) -> RuntimeResult<Vec<LoadedModel>> {
        let Some(Snapshot {
            model,
            settings,
            weights,
            ..
        }) = self.peek()
        else {
            return Ok(Vec::new());
        };
        let info = self.gguf_info(&model).ok();
        let kv = settings.tuning.cache.from_f16(
            info.as_ref()
                .and_then(|i| i.kv_bytes_per_token)
                .unwrap_or(0),
        ) * u64::from(settings.context);
        let size = weights + kv;
        let experts_in_ram: u64 = match (&info, settings.tuning.cpu_moe_layers) {
            (Some(i), Some(n)) => i.expert_bytes.iter().take(n as usize).sum(),
            _ => 0,
        };
        let on_cpu = self
            .installed_package()
            .is_some_and(|p| p.backend == crate::release::LlamaBackend::Cpu);
        let layers = info.as_ref().and_then(GgufInfo::offloadable_layers);
        let size_vram = match (on_cpu, settings.gpu_layers, layers) {
            (true, _, _) => 0,
            (false, Some(n), Some(total)) if total > 0 => {
                size / u64::from(total) * u64::from(n.min(total))
            }
            // llama.cpp fits what the GPU holds; BURO only lets that happen
            // for models that fit (see the desktop memory connector).
            _ => size.saturating_sub(experts_in_ram),
        };
        Ok(vec![LoadedModel {
            name: model,
            size,
            size_vram,
            expires_at: None,
        }])
    }

    /// Downloads the model's files. The `llama-server` build is installed
    /// separately ([`LlamaEngine::install_runtime`]) because choosing it
    /// needs the hardware profile.
    async fn pull_model(
        &self,
        model: &str,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<()> {
        self.install_model(model, on_progress, &cancel).await
    }

    async fn delete_model(&self, model: &str) -> RuntimeResult<()> {
        if self.is_linked(model) {
            return Err(err(
                "esse modelo está na sua pasta e é usado por outros programas; o BURO não apaga \
                 arquivos dela",
            ));
        }
        if self.active_model().await.is_some_and(|(m, _)| m == model) {
            self.discard_server().await;
        }
        // Windows does not delete a file the embedding server has open.
        self.stop_embedding_server_for(model).await;
        let dir = self.model_dir(model)?;
        if !dir.exists() {
            return Err(RuntimeError::ModelNotFound(model.to_string()));
        }
        std::fs::remove_dir_all(&dir).map_err(err)?;
        if let Ok(mut c) = self.info.lock() {
            c.remove(model);
        }
        Ok(())
    }

    async fn load_model(&self, model: &str) -> RuntimeResult<()> {
        self.ensure_server(model, None, None).await.map(|_| ())
    }

    async fn load_model_with(
        &self,
        model: &str,
        num_gpu: Option<u32>,
        num_ctx: Option<u32>,
    ) -> RuntimeResult<()> {
        self.ensure_server(model, num_gpu, num_ctx)
            .await
            .map(|_| ())
    }

    async fn layer_count(&self, model: &str) -> RuntimeResult<Option<u32>> {
        Ok(self.gguf_info(model)?.offloadable_layers())
    }

    async fn kv_bytes_per_token(&self, model: &str) -> RuntimeResult<Option<u64>> {
        Ok(self.gguf_info(model)?.kv_bytes_per_token)
    }

    /// Refuses while the model is answering (the chat, another app): the
    /// answer would be cut in the middle.
    async fn unload_model(&self, model: &str) -> RuntimeResult<()> {
        self.stop_embedding_server_for(model).await;
        self.unload_when_free(model, Duration::ZERO, &CancellationToken::new())
            .await
            .map(|_| ())
    }

    async fn chat_stream(
        &self,
        request: ChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ChatOutcome> {
        let (model, gpu, ctx) = (request.model.clone(), request.num_gpu, request.num_ctx);
        let (out, engine_request) = self
            .with_server(&model, gpu, ctx, |api| {
                let (request, cancel) = (request.clone(), cancel.clone());
                async move { api.chat_stream(request, on_delta, cancel).await }
            })
            .await?;
        Ok(ChatOutcome {
            engine_request,
            ..out
        })
    }

    async fn chat_stream_with_progress(
        &self,
        request: ChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        on_prompt: &(dyn Fn(PromptProgress) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ChatOutcome> {
        let (model, gpu, ctx) = (request.model.clone(), request.num_gpu, request.num_ctx);
        let (out, engine_request) = self
            .with_server(&model, gpu, ctx, |api| {
                let (request, cancel) = (request.clone(), cancel.clone());
                async move { api.stream_chat(request, on_delta, on_prompt, cancel).await }
            })
            .await?;
        Ok(ChatOutcome {
            engine_request,
            ..out
        })
    }

    async fn chat_tools(
        &self,
        request: ToolChatRequest,
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ToolChatOutcome> {
        let (model, gpu, ctx) = (request.model.clone(), request.num_gpu, request.num_ctx);
        self.with_server(&model, gpu, ctx, |api| {
            let (request, cancel) = (request.clone(), cancel.clone());
            async move { api.stream_tools(request, on_delta, cancel).await }
        })
        .await
        .map(|(out, _)| out)
    }

    /// `tools` only for models that really call functions: the catalog
    /// says so, or (models outside it) the GGUF chat template handles tools.
    /// A model without it answers a tool request by inventing the result.
    async fn model_capabilities(&self, model: &str) -> RuntimeResult<Vec<String>> {
        let (dir, m) = self
            .manifest(model)
            .ok_or_else(|| RuntimeError::ModelNotFound(model.to_string()))?;
        let catalog = self.registry.read().ok().and_then(|r| {
            r.match_install_ref(model)
                .map(|(d, _)| d.has(buro_core::Capability::Tools))
        });
        let tools = match catalog {
            Some(t) => t,
            None => crate::gguf::read_metadata(&dir.join(&m.file))
                .ok()
                .and_then(|meta| {
                    meta.get("tokenizer.chat_template")
                        .and_then(|t| t.as_str())
                        .map(template_supports_tools)
                })
                .unwrap_or(false),
        };
        let mut caps = vec!["completion".to_string()];
        // A built-in template runs without `--jinja`: no tool calls.
        if tools && self.overrides_for(model).chat_template.is_none() {
            caps.push("tools".into());
        }
        if m.mmproj.is_some() {
            caps.push("vision".into());
        }
        Ok(caps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_gguf_is_adopted_as_an_installed_model() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("Meu-Modelo-Q4_K_M.gguf");
        std::fs::write(&src, crate::gguf::tests::qwen3_8b()).unwrap();
        let reg = Arc::new(RwLock::new(ModelRegistry::from_document(
            buro_model_registry::RegistryDocument::parse(buro_model_registry::BUNDLED_REGISTRY)
                .unwrap(),
        )));
        let engine = LlamaEngine::new(dir.path().join("llama"), reg);
        let r = "llamacpp:local-meu-modelo-q4-k-m/gguf";
        let size = engine.adopt_local(r, &src).unwrap();
        assert_eq!(size, std::fs::metadata(&src).unwrap().len());
        assert!(engine.model_installed(r));
        assert!(src.exists(), "the original stays where it was");
        assert!(engine.adopt_local(r, &dir.path().join("x.bin")).is_err());
        // Without the engine installed, the architecture can't be judged yet.
        assert_eq!(engine.knows_architecture("qwen3"), None);
        assert_eq!(engine.knows_architecture("../x"), Some(false));
    }

    #[test]
    fn tool_templates() {
        assert!(template_supports_tools(
            "{% if tools %}...{% for tool_call in message.tool_calls %}"
        ));
        // Gemma 3: no tool section at all.
        assert!(!template_supports_tools(
            "{{ bos_token }}{% for message in messages %}<start_of_turn>"
        ));
    }

    #[test]
    fn references() {
        assert_eq!(
            parse_ref("llamacpp:qwen3-8b/q4_k_m"),
            Some(("qwen3-8b", "q4_k_m"))
        );
        assert_eq!(parse_ref("llamacpp:../x/q4"), None);
        assert_eq!(parse_ref("qwen3:8b"), None);
        assert_eq!(parse_ref("llamacpp:x"), None);
    }

    #[test]
    fn saved_conversation_files_are_tied_to_the_server_that_reads_them() {
        let s = LaunchSettings::basic(None, 8192);
        let a = LlamaEngine::slot_file_name("c-1", "llamacpp:x/q4", &s, "b1").unwrap();
        assert!(a.starts_with("c-1-") && a.ends_with(".bin"));
        // Another model, build or window size: another file.
        assert_ne!(
            a,
            LlamaEngine::slot_file_name("c-1", "llamacpp:y/q4", &s, "b1").unwrap()
        );
        assert_ne!(
            a,
            LlamaEngine::slot_file_name("c-1", "llamacpp:x/q4", &s, "b2").unwrap()
        );
        let wider = LaunchSettings::basic(None, 16384);
        assert_ne!(
            a,
            LlamaEngine::slot_file_name("c-1", "llamacpp:x/q4", &wider, "b1").unwrap()
        );
        // Ids that could leave the folder are refused.
        assert!(LlamaEngine::slot_file_name("../x", "m", &s, "b1").is_none());
        assert!(LlamaEngine::slot_file_name("", "m", &s, "b1").is_none());
    }

    #[test]
    fn conversations_with_pictures_are_tied_to_the_projector_that_read_them() {
        let (dir, engine) = engine();
        let text = engine.slot_build(Flavor::Official, None).unwrap();
        assert_eq!(text, LLAMA_CPP_TAG);
        let projector = dir.path().join("mmproj.gguf");
        std::fs::write(&projector, b"one").unwrap();
        let first = engine
            .slot_build(Flavor::Official, Some(&projector))
            .unwrap();
        let s = LaunchSettings::basic(None, 8192);
        let file = |build: &str| LlamaEngine::slot_file_name("c", M, &s, build).unwrap();
        assert_ne!(file(&first), file(&text));
        assert_eq!(
            engine.slot_build(Flavor::Official, Some(&projector)),
            Some(first.clone())
        );
        // Another projector for the same model: the old file is not read.
        std::fs::write(&projector, b"another").unwrap();
        let second = engine
            .slot_build(Flavor::Official, Some(&projector))
            .unwrap();
        assert_ne!(file(&first), file(&second));
        // Not on the fork, nor without the file.
        assert_eq!(engine.slot_build(Flavor::Prism, Some(&projector)), None);
        assert!(engine.slot_build(Flavor::Prism, None).is_some());
        let gone = dir.path().join("gone.gguf");
        assert_eq!(engine.slot_build(Flavor::Official, Some(&gone)), None);
        // Nor on a build from before it could.
        select_build(&engine, "b12006");
        assert_eq!(engine.slot_build(Flavor::Official, Some(&projector)), None);
        // A newer build: its own files, not the pinned one's.
        select_build(&engine, "b12100");
        assert_eq!(
            engine.slot_build(Flavor::Official, None).as_deref(),
            Some("b12100")
        );
        let newer = engine.slot_build(Flavor::Official, Some(&projector));
        assert!(newer.is_some_and(|n| n.starts_with("b12100|mmproj.gguf:7:")));
    }

    #[test]
    fn saved_conversations_keep_the_newest_within_the_budget() {
        let t = std::time::SystemTime::UNIX_EPOCH;
        let gb = 1024 * 1024 * 1024;
        let files: Vec<_> = (0..4)
            .map(|i| (t, 2 * gb, PathBuf::from(format!("f{i}.bin"))))
            .collect();
        // 4 GB budget: the two newest stay.
        let gone = slot_files_to_remove(&files, "none");
        assert_eq!(gone, vec![&files[2].2, &files[3].2]);
        // The file just written is never removed, even past the budget.
        let gone = slot_files_to_remove(&files, "f3.bin");
        assert!(!gone.contains(&&files[3].2));
    }

    #[test]
    fn server_is_local_with_key_and_one_slot() {
        let a = LlamaEngine::server_args(
            "llamacpp:x/q4",
            Path::new("m.gguf"),
            Some(Path::new("mm.gguf")),
            5000,
            "k",
            LaunchSettings::basic(Some(20), 8192),
            Some("Vulkan0"),
        );
        let joined = a.join(" ");
        assert!(joined.contains("--host 127.0.0.1 --port 5000"));
        assert!(joined.contains("--api-key k"));
        assert!(joined.contains("-c 8192 -np 1"));
        assert!(joined.contains("--mmproj mm.gguf"));
        assert!(!joined.contains("--no-mmproj-offload"));
        let cpu = LaunchSettings {
            tuning: Tuning {
                projector_on_cpu: true,
                ..Tuning::default()
            },
            ..LaunchSettings::basic(None, 8192)
        };
        let with = LlamaEngine::server_args(
            "llamacpp:x/q4",
            Path::new("m.gguf"),
            Some(Path::new("mm.gguf")),
            5000,
            "k",
            cpu,
            None,
        );
        assert!(with
            .join(" ")
            .contains("--mmproj mm.gguf --no-mmproj-offload"));
        assert!(joined.contains("-ngl 20"));
        assert!(joined.contains("--device Vulkan0"));
        // Multimodal: llama-server would turn cache reuse off anyway.
        assert!(!joined.contains("--cache-reuse"));
        let auto = LlamaEngine::server_args(
            "llamacpp:x/q4",
            Path::new("m.gguf"),
            None,
            5000,
            "k",
            LaunchSettings::basic(None, 4096),
            None,
        );
        assert!(!auto
            .iter()
            .any(|x| x == "-ngl" || x == "--mmproj" || x == "--device"));
        let joined = auto.join(" ");
        assert!(joined.contains("-fa auto"));
        assert!(joined.contains("--cache-reuse 256"));
        assert!(!auto
            .iter()
            .any(|x| x == "-ctk" || x == "--n-cpu-moe" || x == "--spec-type"));
    }

    fn args(settings: LaunchSettings) -> String {
        LlamaEngine::server_args(
            "llamacpp:x/q4",
            Path::new("m.gguf"),
            None,
            5000,
            "k",
            settings,
            None,
        )
        .join(" ")
    }

    #[test]
    fn speed_options_become_server_flags() {
        let fast = LaunchSettings {
            tuning: Tuning {
                cache: KvCacheType::Q8_0,
                cpu_moe_layers: Some(12),
                big_batch: false,
                ..Tuning::default()
            },
            flash_attention: true,
            mtp: true,
            ..LaunchSettings::basic(None, 32_768)
        };
        let a = args(fast);
        assert!(a.contains("-fa on"));
        assert!(a.contains("-ctk q8_0 -ctv q8_0"));
        assert!(a.contains("--n-cpu-moe 12"));
        assert!(a.contains("--spec-type draft-mtp"));
        assert!(a.contains("-c 32768"));
        assert!(!a.contains("-ub"));
        let roomy = LaunchSettings {
            tuning: Tuning {
                big_batch: true,
                ..Tuning::default()
            },
            ..LaunchSettings::basic(None, 8192)
        };
        assert!(args(roomy).contains("-ub 1024"));
        assert!(!roomy.conservative().tuning.big_batch, "the retry drops it");
        assert!(!args(roomy).contains("--load-mode"));
        let direct = LaunchSettings {
            direct_load: true,
            ..roomy
        };
        assert!(args(direct).contains("--load-mode none"));
        assert!(!direct.conservative().direct_load);
        // No experts in RAM: no flag.
        let none = LaunchSettings {
            tuning: Tuning {
                cpu_moe_layers: Some(0),
                ..Tuning::default()
            },
            ..LaunchSettings::basic(None, 8192)
        };
        assert!(!args(none).contains("--n-cpu-moe"));
    }

    fn with_cache(ram_mib: u32, checkpoints: u32) -> LaunchSettings {
        LaunchSettings {
            tuning: Tuning {
                prompt_cache: Some(PromptCache {
                    ram_mib,
                    checkpoints,
                }),
                ..Tuning::default()
            },
            ..LaunchSettings::basic(None, 8192)
        }
    }

    #[test]
    fn the_prompt_cache_is_always_given_a_size() {
        assert!(args(with_cache(1792, 8)).contains("--cache-ram 1792 --ctx-checkpoints 8"));
        // Off is said too: left out, llama-server takes up to 8 GB.
        assert!(args(with_cache(0, 4)).contains("--cache-ram 0 --ctx-checkpoints 4"));
        // The retry after a failed start goes without them.
        let s = with_cache(1792, 8);
        let retry = s
            .retry_after("error: invalid argument: --cache-ram")
            .unwrap();
        assert!(!args(retry).contains("--cache-ram"));
        assert!(!args(retry).contains("--ctx-checkpoints"));
        assert!(s
            .describe()
            .ends_with("Conversas guardadas na RAM: até 1,8 GB."));
    }

    #[test]
    fn another_size_of_prompt_cache_does_not_reload_the_model() {
        let running = with_cache(1792, 8);
        let now = with_cache(512, 4).tuning;
        assert!(running.serves(None, Some(8192), now, LoadOverrides::default()));
        assert!(running.serves(
            None,
            Some(8192),
            Tuning::default(),
            LoadOverrides::default()
        ));
        let q8 = Tuning {
            cache: KvCacheType::Q8_0,
            ..now
        };
        assert!(!running.serves(None, Some(8192), q8, LoadOverrides::default()));
    }

    /// Makes `tag` the installed engine build in use.
    fn select_build(engine: &LlamaEngine, tag: &str) {
        let runtime = engine.root.join("runtime");
        std::fs::create_dir_all(runtime.join(tag)).unwrap();
        std::fs::write(runtime.join(tag).join(server_name()), b"x").unwrap();
        let selection = serde_json::json!({ "tag": tag, "package": "win-cpu", "dir": tag });
        std::fs::write(runtime.join(SELECTION_FILE), selection.to_string()).unwrap();
        assert_eq!(engine.official_tag(), tag);
    }

    #[test]
    fn a_start_without_a_plan_still_sizes_the_prompt_cache() {
        let (_dir, engine) = engine();
        let r = "llamacpp:m/v";
        let basic = LaunchSettings::basic(None, 8192);
        assert!(engine.prompt_cache_for(r, &basic).is_some());
        // The plan's size is used as it is.
        let planned = with_cache(2048, 9);
        assert_eq!(
            engine.prompt_cache_for(r, &planned),
            planned.tuning.prompt_cache
        );
        // A build from before the options were checked gets none of them.
        select_build(&engine, "b6000");
        assert_eq!(engine.prompt_cache_for(r, &planned), None);
    }

    #[test]
    fn load_overrides_become_server_flags() {
        let base = LaunchSettings::basic(None, 8192);
        assert!(args(base).contains("--jinja"));
        assert!(!args(base).contains("--chat-template"));
        let off = LaunchSettings {
            flash_attention: true,
            overrides: LoadOverrides {
                flash_attention: Some(false),
                ..LoadOverrides::default()
            },
            ..base
        };
        assert!(args(off).contains("-fa off"));
        let on = LaunchSettings {
            overrides: LoadOverrides {
                flash_attention: Some(true),
                ..LoadOverrides::default()
            },
            ..base
        };
        assert!(args(on).contains("-fa on"));
        // A built-in template replaces the GGUF's Jinja template.
        let chatml = LaunchSettings {
            overrides: LoadOverrides {
                chat_template: builtin_chat_template("chatml"),
                ..LoadOverrides::default()
            },
            ..base
        };
        let a = args(chatml);
        assert!(a.contains("--no-jinja --chat-template chatml"));
        assert!(!a.contains(" --jinja"));
        // Any built-in name, not only chatml (the one llama.cpp special-
        // cases): `--no-jinja` before `--chat-template`, or Jinja (on by
        // default) would read "llama3" as template source.
        let llama3 = LaunchSettings {
            overrides: LoadOverrides {
                chat_template: builtin_chat_template("llama3"),
                ..LoadOverrides::default()
            },
            ..base
        };
        let a = args(llama3);
        let no_jinja = a.find("--no-jinja");
        let template = a.find("--chat-template llama3");
        assert!(no_jinja.is_some() && template.is_some());
        assert!(no_jinja < template);
        assert!(!a.contains(" --jinja"));
        // Changing a load setting is a different server.
        assert!(base.serves(
            None,
            Some(8192),
            Tuning::default(),
            LoadOverrides::default()
        ));
        assert!(!base.serves(None, Some(8192), Tuning::default(), chatml.overrides));
        assert!(!chatml.serves(
            None,
            Some(8192),
            Tuning::default(),
            LoadOverrides::default()
        ));
        assert!(chatml.describe().contains("modelo de conversa chatml"));
    }

    #[test]
    fn only_allowlisted_chat_templates_are_accepted() {
        assert_eq!(builtin_chat_template("llama3"), Some("llama3"));
        for bad in [
            "",
            "LLAMA3",
            "../t.jinja",
            "C:\\t.jinja",
            "/etc/passwd",
            "chatml --jinja",
            "{{ messages }}",
        ] {
            assert_eq!(builtin_chat_template(bad), None, "{bad}");
        }
        assert!(BUILTIN_CHAT_TEMPLATES
            .iter()
            .all(|t| t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')));
    }

    #[test]
    fn a_failed_start_retries_without_the_risky_options() {
        let fast = LaunchSettings {
            tuning: Tuning {
                cache: KvCacheType::Q8_0,
                cpu_moe_layers: Some(4),
                big_batch: false,
                ..Tuning::default()
            },
            flash_attention: true,
            mtp: true,
            ..LaunchSettings::basic(Some(30), 8192)
        };
        let safe = fast.conservative();
        assert!(fast.accelerated());
        assert!(!safe.accelerated());
        assert_eq!(safe.tuning.cache, KvCacheType::F16);
        assert!(!safe.flash_attention && !safe.mtp);
        // What makes the model fit stays.
        assert_eq!(safe.tuning.cpu_moe_layers, Some(4));
        assert_eq!(safe.gpu_layers, Some(30));
        assert!(!LaunchSettings::basic(None, 8192).accelerated());
    }

    #[test]
    fn the_safe_start_drops_flash_attention_the_person_forced_on() {
        let forced = LaunchSettings {
            overrides: LoadOverrides {
                flash_attention: Some(true),
                ..LoadOverrides::default()
            },
            ..LaunchSettings::basic(None, 8192)
        };
        // BURO's own flag is off, yet the retry still has something to drop.
        assert!(forced.accelerated());
        let safe = forced.conservative();
        assert!(!args(safe).contains("-fa on"));
        assert_eq!(forced.retry_after("bad flag"), Some(safe));
        // "Desligado" is already safe and stays.
        let off = LaunchSettings {
            overrides: LoadOverrides {
                flash_attention: Some(false),
                ..LoadOverrides::default()
            },
            ..LaunchSettings::basic(None, 8192)
        };
        assert!(args(off.conservative()).contains("-fa off"));
    }

    #[test]
    fn flash_attention_forced_off_keeps_the_cache_in_f16() {
        let (_dir, engine) = engine();
        let r = "llamacpp:m/v";
        engine.set_tuning(
            r,
            Tuning {
                cache: KvCacheType::Q8_0,
                ..Tuning::default()
            },
        );
        engine.set_overrides(
            r,
            LoadOverrides {
                flash_attention: Some(false),
                kv_cache: Some(KvCacheType::Q8_0),
                ..LoadOverrides::default()
            },
        );
        assert_eq!(engine.launch_tuning(r).cache, KvCacheType::F16);
    }

    #[test]
    fn a_safe_model_matches_its_running_server_with_forced_flash() {
        let (_dir, engine) = engine();
        let r = "llamacpp:m/v";
        let forced = LoadOverrides {
            flash_attention: Some(true),
            ..LoadOverrides::default()
        };
        engine.set_overrides(r, forced);
        assert_eq!(engine.launch_overrides(r), forced);
        engine.needs_safe.lock().unwrap().insert(r.to_string());
        let o = engine.launch_overrides(r);
        assert_eq!(o.flash_attention, None);
        // What the safe start ran with serves the next request.
        let running = LaunchSettings {
            tuning: engine.launch_tuning(r),
            overrides: forced,
            ..LaunchSettings::basic(None, 8192)
        }
        .conservative();
        assert!(running.serves(None, Some(8192), engine.launch_tuning(r), o));
    }

    #[test]
    fn out_of_memory_retries_only_without_the_extras_that_cost_memory() {
        let fast = LaunchSettings {
            tuning: Tuning {
                cache: KvCacheType::Q8_0,
                big_batch: true,
                ..Tuning::default()
            },
            flash_attention: true,
            mtp: true,
            ..LaunchSettings::basic(None, 8192)
        };
        let oom = format!("{OUT_OF_MEMORY}: cudaMalloc failed");
        let lighter = fast.retry_after(&oom).unwrap();
        // The q8 cache and flash attention save memory: they stay.
        assert_eq!(lighter.tuning.cache, KvCacheType::Q8_0);
        assert!(lighter.flash_attention);
        assert!(!lighter.mtp && !lighter.tuning.big_batch);
        // Nothing left to drop: the same start would fail again.
        assert_eq!(lighter.retry_after(&oom), None);
        // Other failures: the conservative start, once.
        assert_eq!(fast.retry_after("bad flag"), Some(fast.conservative()));
        assert_eq!(fast.conservative().retry_after("bad flag"), None);
        assert_eq!(fast.retry_after(LOAD_TIMEOUT), None);
    }

    fn engine() -> (tempfile::TempDir, LlamaEngine) {
        let dir = tempfile::tempdir().unwrap();
        let reg = Arc::new(RwLock::new(ModelRegistry::from_document(
            buro_model_registry::RegistryDocument::parse(buro_model_registry::BUNDLED_REGISTRY)
                .unwrap(),
        )));
        let engine = LlamaEngine::new(dir.path().join("llama"), reg);
        (dir, engine)
    }

    #[test]
    fn a_model_that_needed_the_safe_start_keeps_it() {
        let (_dir, engine) = engine();
        let r = "llamacpp:m/v";
        let q8 = Tuning {
            cache: KvCacheType::Q8_0,
            big_batch: true,
            ..Tuning::default()
        };
        engine.set_tuning(r, q8);
        assert_eq!(engine.launch_tuning(r), q8);
        engine.needs_safe.lock().unwrap().insert(r.to_string());
        // The memory connector sets its plan again before each cold load;
        // the start still skips what failed before.
        engine.set_tuning(r, q8);
        assert_eq!(engine.launch_tuning(r), q8.safe());
    }

    #[test]
    fn a_cache_used_by_another_request_is_not_saved_under_the_owner() {
        let owner = SlotOwner {
            file: "p.bin".into(),
            tokens: 5000,
            uses: 7,
            dirty: true,
            save_failed: false,
        };
        assert!(owner.worth_saving(7));
        // Nothing new since the last save.
        let clean = SlotOwner {
            dirty: false,
            ..owner.clone()
        };
        assert!(!clean.worth_saving(7));
        // The arbiter, the agent or another app used the slot since.
        assert!(!owner.worth_saving(8));
        let short = SlotOwner {
            tokens: MIN_SLOT_TOKENS - 1,
            ..owner
        };
        assert!(!short.worth_saving(7));
    }

    /// A llama-server that saves by writing the file asked for, `delay`
    /// after the request, and counts what it was asked.
    struct FakeSlots {
        dir: PathBuf,
        delay: Duration,
        restore: u16,
    }

    impl wiremock::Respond for FakeSlots {
        fn respond(&self, r: &wiremock::Request) -> wiremock::ResponseTemplate {
            let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            let name = body["filename"].as_str().unwrap().to_string();
            if r.url.query() == Some("action=restore") {
                assert!(name.ends_with(".bin"));
                return wiremock::ResponseTemplate::new(self.restore)
                    .set_body_json(serde_json::json!({ "n_restored": 4000 }));
            }
            std::fs::write(self.dir.join(name), b"cache").unwrap();
            wiremock::ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "n_saved": 4000 }))
                .set_delay(self.delay)
        }
    }

    const M: &str = "llamacpp:m/v";

    /// Something alive to stand for the server process.
    fn idle_process() -> tokio::process::Child {
        let mut c = if cfg!(windows) {
            let mut c = tokio::process::Command::new("ping");
            c.args(["-n", "60", "127.0.0.1"]);
            c
        } else {
            let mut c = tokio::process::Command::new("sleep");
            c.arg("60");
            c
        };
        c.stdout(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    }

    /// An engine "running" `M` on a fake server, and the names of the files
    /// it was asked to save.
    async fn running(
        delay: Duration,
        restore: u16,
    ) -> (tempfile::TempDir, LlamaEngine, wiremock::MockServer) {
        let (dir, engine) = engine();
        std::fs::create_dir_all(engine.slot_dir()).unwrap();
        let mock = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/slots/0"))
            .respond_with(FakeSlots {
                dir: engine.slot_dir(),
                delay,
                restore,
            })
            .mount(&mock)
            .await;
        start_fake(&engine, &mock, LaunchSettings::basic(None, 8192)).await;
        (dir, engine, mock)
    }

    async fn start_fake(
        engine: &LlamaEngine,
        mock: &wiremock::MockServer,
        settings: LaunchSettings,
    ) {
        *engine.server.lock().await = Some(Server {
            child: idle_process(),
            model: M.into(),
            settings,
            api: LlamaCppAdapter::new(mock.uri()),
            weights: 1,
            started: Instant::now(),
            slots: Some(LLAMA_CPP_TAG.into()),
        });
    }

    /// A turn of `conversation` that left `tokens` in the cache.
    async fn turn(engine: &LlamaEngine, conversation: &str, tokens: u64) {
        engine.switch_conversation(M, conversation).await;
        let answer = engine.hold_server();
        let request = answer.request;
        drop(answer);
        engine.note_conversation_tokens(tokens, request);
    }

    async fn asked(mock: &wiremock::MockServer, action: &str) -> usize {
        let query = format!("action={action}");
        mock.received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.query() == Some(query.as_str()))
            .count()
    }

    /// Names in the slots folder.
    fn files(engine: &LlamaEngine) -> Vec<String> {
        std::fs::read_dir(engine.slot_dir())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect()
    }

    fn only_the_saved_file(engine: &LlamaEngine, conversation: &str) {
        let f = files(engine);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(
            f[0].starts_with(&format!("{conversation}-")) && f[0].ends_with(".bin"),
            "{f:?}"
        );
    }

    #[tokio::test]
    async fn every_planned_stop_saves_the_conversation_once() {
        for stop in ["close", "stop", "unload", "another model", "idle"] {
            let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
            turn(&engine, "c1", 5000).await;
            match stop {
                "close" => engine.shutdown().await,
                "stop" => engine.stop_server().await,
                "unload" => {
                    let done = engine
                        .unload_when_free(M, Duration::ZERO, &CancellationToken::new())
                        .await;
                    assert!(matches!(done, Ok(true)));
                }
                "another model" => {
                    // No engine installed here: it fails after the old one
                    // is gone.
                    let r = engine.ensure_server("llamacpp:other/v", None, None).await;
                    assert!(matches!(r, Err(RuntimeError::NotInstalled)));
                }
                _ => {
                    let freed = engine.unload_if_idle(Duration::ZERO).await;
                    assert_eq!(freed.as_deref(), Some(M));
                }
            }
            assert_eq!(asked(&mock, "save").await, 1, "{stop}");
            only_the_saved_file(&engine, "c1");
            assert!(engine.server.lock().await.is_none(), "{stop}");
        }
    }

    #[tokio::test]
    async fn nothing_new_is_nothing_to_save() {
        // Too short, no conversation at all, or the cache now belongs to
        // another request.
        for case in ["short", "none", "used by another"] {
            let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
            match case {
                "short" => turn(&engine, "c1", MIN_SLOT_TOKENS - 1).await,
                "none" => {}
                _ => {
                    turn(&engine, "c1", 5000).await;
                    drop(engine.hold_server());
                }
            }
            engine.shutdown().await;
            assert_eq!(asked(&mock, "save").await, 0, "{case}");
            assert!(files(&engine).is_empty());
        }
        // Saved while idle: the stop has nothing left to do.
        let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
        turn(&engine, "c1", 5000).await;
        assert!(engine.save_if_idle(Duration::ZERO).await);
        assert!(!engine.save_if_idle(Duration::ZERO).await);
        engine.shutdown().await;
        assert_eq!(asked(&mock, "save").await, 1);
        only_the_saved_file(&engine, "c1");
    }

    #[tokio::test]
    async fn the_idle_save_waits_for_silence_and_starts_over_with_a_new_turn() {
        let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
        turn(&engine, "c1", 5000).await;
        assert!(!engine.save_if_idle(Duration::from_secs(60)).await);
        let answering = engine.hold_server();
        assert!(!engine.save_if_idle(Duration::ZERO).await);
        let request = answering.request;
        drop(answering);
        assert_eq!(asked(&mock, "save").await, 0);
        engine.note_conversation_tokens(6000, request);
        assert!(engine.save_if_idle(Duration::ZERO).await);
        // One more turn: there is something new again.
        turn(&engine, "c1", 7000).await;
        assert!(engine.save_if_idle(Duration::ZERO).await);
        assert_eq!(asked(&mock, "save").await, 2);
        only_the_saved_file(&engine, "c1");
    }

    #[tokio::test]
    async fn a_request_that_waited_behind_the_answer_is_not_saved_as_the_conversation() {
        // Another app's request: the server gets to it after the answer.
        for case in [
            "taken after, still running",
            "taken after, already over",
            "taken before, still running",
        ] {
            let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
            engine.switch_conversation(M, "c1").await;
            let first = engine.hold_server();
            let second = engine.hold_server();
            let (answer, other) = if case.starts_with("taken after") {
                (first, second)
            } else {
                (second, first)
            };
            let request = answer.request;
            drop(answer);
            let other = (!case.ends_with("over")).then_some(other);
            engine.note_conversation_tokens(5000, request);
            drop(other);
            assert!(!engine.save_if_idle(Duration::ZERO).await, "{case}");
            assert_eq!(asked(&mock, "save").await, 0, "{case}");
            assert!(files(&engine).is_empty(), "{case}");
            // The conversation's next turn has the cache for itself again.
            turn(&engine, "c1", 6000).await;
            assert!(engine.save_if_idle(Duration::ZERO).await, "{case}");
            only_the_saved_file(&engine, "c1");
        }
    }

    #[tokio::test]
    async fn an_embedding_in_progress_does_not_cost_the_save() {
        // Another app indexes its files, on the embedding server: the
        // conversation is still alone in the chat server's cache.
        let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
        let embedding = engine.hold();
        turn(&engine, "c1", 5000).await;
        drop(embedding);
        assert!(engine.save_if_idle(Duration::ZERO).await);
        assert_eq!(asked(&mock, "save").await, 1);
        only_the_saved_file(&engine, "c1");
    }

    #[tokio::test]
    async fn a_turn_that_cannot_tell_its_last_request_is_not_saved() {
        let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
        engine.switch_conversation(M, "c1").await;
        drop(engine.hold_server());
        engine.note_conversation_tokens(5000, None);
        engine.stop_server().await;
        assert_eq!(asked(&mock, "save").await, 0);
        assert!(files(&engine).is_empty());
    }

    #[test]
    fn several_answers_share_one_context() {
        let args = |s: LaunchSettings| {
            LlamaEngine::server_args("llamacpp:m/v", Path::new("m.gguf"), None, 1, "k", s, None)
                .join(" ")
        };
        let one = LaunchSettings::basic(None, 8192);
        assert!(args(one).contains("-np 1 "));
        assert!(!args(one).contains("--kv-unified"));
        let three = LaunchSettings { parallel: 3, ..one };
        let a = args(three);
        assert!(a.contains("-c 8192 -np 3 "), "{a}");
        assert!(a.contains("--kv-unified --no-cache-idle-slots"), "{a}");
        // A build that refuses the options answers one at a time.
        assert_eq!(three.retry_after("unknown argument"), Some(one));
    }

    #[tokio::test]
    async fn other_programs_leave_the_conversation_in_its_slot() {
        let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
        let wait = Duration::ZERO;
        let ask = || engine.ensure_server_for_app(M, None, None, wait);
        // One slot: everybody uses it.
        assert_eq!(ask().await.unwrap().1.slot(), None);

        engine.set_parallel(3);
        let settings = LaunchSettings {
            parallel: 3,
            ..LaunchSettings::basic(None, 8192)
        };
        start_fake(&engine, &mock, settings).await;
        turn(&engine, "c1", 5000).await;
        let (_, first) = ask().await.unwrap();
        let (_, second) = ask().await.unwrap();
        let (_, third) = ask().await.unwrap();
        assert_eq!(
            [first.slot(), second.slot(), third.slot()],
            [Some(1), Some(2), Some(1)]
        );
        // BURO's own chat keeps the first.
        let (_, own) = engine.ensure_server_held(M, None, None).await.unwrap();
        assert_eq!(own.slot(), None);
        drop((own, second));
        assert_eq!(ask().await.unwrap().1.slot(), Some(2));
        drop((first, third));

        // The other programs did not count as a use of the conversation.
        turn(&engine, "c1", 6000).await;
        drop(ask().await.unwrap());
        assert!(engine.save_if_idle(Duration::ZERO).await);
        assert_eq!(files(&engine).len(), 1);
    }

    #[tokio::test]
    async fn another_model_is_told_to_wait() {
        let (_dir, engine, _mock) = running(Duration::ZERO, 200).await;
        let _answer = engine.hold_server();
        let r = engine
            .ensure_server_for_app("llamacpp:outro/v", None, None, Duration::ZERO)
            .await;
        assert!(matches!(r, Err(RuntimeError::Busy(_))));
    }

    #[tokio::test]
    async fn a_model_is_freed_after_the_time_asked() {
        let (_dir, engine, _mock) = running(Duration::ZERO, 200).await;
        let zero = Duration::ZERO;
        assert!(!engine.free_if_idle(M, Duration::from_secs(60)).await);
        assert!(!engine.free_if_idle("llamacpp:outro/v", zero).await);
        let answer = engine.hold_server();
        assert!(!engine.free_if_idle(M, zero).await);
        drop(answer);
        assert!(engine.current_model().is_some());
        assert!(engine.free_if_idle(M, zero).await);
        assert!(engine.current_model().is_none());
    }

    #[tokio::test]
    async fn every_answer_tells_its_number() {
        let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_raw("data: [DONE]\n\n", "text/event-stream"),
            )
            .mount(&mock)
            .await;
        let request = ChatRequest {
            model: M.into(),
            messages: Vec::new(),
            temperature: None,
            num_ctx: None,
            think: None,
            images: Vec::new(),
            num_gpu: None,
            effort: None,
            sampling: buro_runtime::Sampling::default(),
        };
        let stop = CancellationToken::new;
        let first = engine.chat_stream(request.clone(), &|_| {}, stop()).await;
        assert_eq!(first.unwrap().engine_request, Some(1));
        // Another app's request in between.
        drop(engine.hold_server());
        let second = engine
            .chat_stream_with_progress(request, &|_| {}, &|_| {}, stop())
            .await;
        assert_eq!(second.unwrap().engine_request, Some(3));
    }

    #[tokio::test]
    async fn a_restore_dropped_half_way_leaves_the_slot_to_nobody() {
        use wiremock::matchers::{path, query_param};
        let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
        turn(&engine, "c2", 5000).await;
        turn(&engine, "c1", 5000).await;
        only_the_saved_file(&engine, "c2");
        // Back to c2 with c1 not saved, while the server answers another
        // app: the restore waits for it.
        mock.reset().await;
        for (action, answer) in [
            ("save", wiremock::ResponseTemplate::new(500)),
            (
                "restore",
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "n_restored": 4000 }))
                    .set_delay(Duration::from_secs(60)),
            ),
        ] {
            wiremock::Mock::given(path("/slots/0"))
                .and(query_param("action", action))
                .respond_with(answer)
                .mount(&mock)
                .await;
        }
        tokio::select! {
            _ = engine.switch_conversation(M, "c2") => panic!("the restore takes a minute"),
            () = async {
                while asked(&mock, "restore").await == 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            } => {}
        }
        assert!(engine.slot_owner.lock().unwrap().is_none());
        // The slot may hold c2 by now: nothing is written as c1.
        let tried = asked(&mock, "save").await;
        engine.stop_server().await;
        assert_eq!(asked(&mock, "save").await, tried);
        only_the_saved_file(&engine, "c2");
    }

    #[tokio::test]
    async fn a_slow_disk_does_not_hold_the_exit() {
        let (_dir, engine, _mock) = running(Duration::from_secs(60), 200).await;
        turn(&engine, "c1", 5000).await;
        let started = Instant::now();
        engine.shutdown().await;
        // The app waits 5 s for everything, the end of the process included
        // (a second or more on a busy PC). The save asked for would take 60.
        assert!(CLOSING_SAVE_TIMEOUT <= Duration::from_secs(3));
        assert!(started.elapsed() < Duration::from_secs(20));
        // What was half written is not a saved conversation.
        assert!(files(&engine).is_empty());
        assert!(engine.server.lock().await.is_none());
    }

    #[tokio::test]
    async fn closing_cuts_short_a_save_already_running() {
        let (_dir, engine, _mock) = running(Duration::from_secs(60), 200).await;
        turn(&engine, "c1", 5000).await;
        let started = Instant::now();
        // A model switch is saving (it may take 20 s) when BURO closes.
        let ((), ()) = tokio::join!(engine.stop_server(), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            engine.shutdown().await;
        });
        assert!(started.elapsed() < Duration::from_secs(15));
        assert!(engine.server.lock().await.is_none());
    }

    #[tokio::test]
    async fn an_idle_save_that_fails_waits_for_the_next_turn() {
        let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
        mock.reset().await;
        wiremock::Mock::given(wiremock::matchers::path("/slots/0"))
            .respond_with(wiremock::ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        turn(&engine, "c1", 5000).await;
        for _ in 0..3 {
            assert!(!engine.save_if_idle(Duration::ZERO).await);
        }
        assert_eq!(asked(&mock, "save").await, 1);
        turn(&engine, "c1", 6000).await;
        assert!(!engine.save_if_idle(Duration::ZERO).await);
        assert_eq!(asked(&mock, "save").await, 2);
        // The stop is the last chance: it tries once more.
        engine.stop_server().await;
        assert_eq!(asked(&mock, "save").await, 3);
    }

    #[tokio::test]
    async fn a_stop_leaves_no_partial_file() {
        let (_dir, engine, _mock) = running(Duration::ZERO, 200).await;
        // Still open in the server when the save gave up.
        std::fs::write(engine.slot_dir().join("c1-0.part"), b"x").unwrap();
        engine.stop_server().await;
        assert!(files(&engine).is_empty());
    }

    #[tokio::test]
    async fn a_request_or_a_deletion_during_the_save_discards_it() {
        for deleted in [false, true] {
            let (_dir, engine, _mock) = running(Duration::from_millis(400), 200).await;
            turn(&engine, "c1", 5000).await;
            let (saved, ()) = tokio::join!(engine.save_if_idle(Duration::ZERO), async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if deleted {
                    engine.forget_conversation("c1");
                } else {
                    drop(engine.hold_server());
                }
            });
            assert!(!saved);
            assert!(files(&engine).is_empty());
        }
    }

    #[tokio::test]
    async fn switching_saves_the_old_conversation_and_restores_the_new_one() {
        let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
        turn(&engine, "c1", 5000).await;
        assert_eq!(engine.switch_conversation(M, "c2").await, None);
        assert_eq!(asked(&mock, "save").await, 1);
        assert_eq!(engine.switch_conversation(M, "c1").await, Some(4000));
        // Restored and not used yet: the file already has all of it.
        engine.stop_server().await;
        assert_eq!(asked(&mock, "save").await, 1);
    }

    #[tokio::test]
    async fn a_conversation_pushed_out_comes_back_from_disk_only_without_a_ram_copy() {
        for (ram_mib, expected) in [(8192, None), (0, Some(4000))] {
            let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
            start_fake(&engine, &mock, with_cache(ram_mib, 4)).await;
            turn(&engine, "c1", 5000).await;
            assert!(engine.save_if_idle(Duration::ZERO).await);
            // Still in the slot: proven, nothing to read.
            assert_eq!(engine.switch_conversation(M, "c1").await, None);
            // A title or the router used the slot in between.
            drop(engine.hold_server());
            assert_eq!(engine.switch_conversation(M, "c1").await, expected);
        }
    }

    #[tokio::test]
    async fn a_file_the_server_refuses_is_removed() {
        let (_dir, engine, _mock) = running(Duration::ZERO, 400).await;
        turn(&engine, "c1", 5000).await;
        engine.switch_conversation(M, "c2").await;
        only_the_saved_file(&engine, "c1");
        assert_eq!(engine.switch_conversation(M, "c1").await, None);
        assert!(files(&engine).is_empty());
    }

    #[tokio::test]
    async fn a_model_being_deleted_is_not_saved() {
        let (_dir, engine, mock) = running(Duration::ZERO, 200).await;
        turn(&engine, "c1", 5000).await;
        let _ = engine.delete_model(M).await;
        assert!(engine.server.lock().await.is_none());
        assert_eq!(asked(&mock, "save").await, 0);
    }

    #[test]
    fn leftovers_of_interrupted_saves_go_and_saved_files_stay() {
        let dir = tempfile::tempdir().unwrap();
        for f in ["a.bin", "a.part", "b.part"] {
            std::fs::write(dir.path().join(f), b"x").unwrap();
        }
        remove_partial_slot_files(dir.path());
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].file_name(), "a.bin");
    }

    #[tokio::test]
    async fn closing_stops_loads_and_waits_at_once() {
        let (_dir, engine) = engine();
        engine.shutdown().await;
        assert!(matches!(
            engine.ensure_server_held("llamacpp:m/v", None, None).await,
            Err(RuntimeError::Cancelled)
        ));
        assert!(matches!(
            engine.ensure_embedding_server("llamacpp:e/v").await,
            Err(RuntimeError::Cancelled)
        ));
    }

    #[tokio::test]
    async fn unloading_a_model_not_running_does_nothing() {
        let (_dir, engine) = engine();
        let free = engine
            .unload_when_free("llamacpp:m/v", Duration::ZERO, &CancellationToken::new())
            .await;
        assert!(matches!(free, Ok(false)));
        assert!(engine.unload_model("llamacpp:m/v").await.is_ok());
    }

    #[test]
    fn the_sentence_says_what_is_on() {
        assert_eq!(
            LaunchSettings::basic(None, 8192).describe(),
            "Configuração padrão do llama.cpp."
        );
        let fa = LaunchSettings {
            flash_attention: true,
            ..LaunchSettings::basic(None, 8192)
        };
        assert_eq!(fa.describe(), "Ligado: flash attention.");
        let all = LaunchSettings {
            tuning: Tuning {
                cache: KvCacheType::Q8_0,
                cpu_moe_layers: Some(1),
                big_batch: false,
                ..Tuning::default()
            },
            mtp: true,
            ..fa
        };
        assert_eq!(
            all.describe(),
            "Ligado: flash attention, memória do contexto em 8 bits, previsão de vários \
             tokens por vez (MTP) e especialistas de 1 camada na memória RAM."
        );
    }

    #[test]
    fn settings_reuse() {
        let s = LaunchSettings::basic(Some(10), 8192);
        let t = Tuning::default();
        assert!(s.serves(None, None, t, LoadOverrides::default()));
        assert!(s.serves(Some(10), Some(8192), t, LoadOverrides::default()));
        assert!(!s.serves(Some(11), None, t, LoadOverrides::default()));
        assert!(!s.serves(None, Some(4096), t, LoadOverrides::default()));
        // New memory choices (e.g. a compressed cache) restart the server.
        let q8 = Tuning {
            cache: KvCacheType::Q8_0,
            ..t
        };
        assert!(!s.serves(None, None, q8, LoadOverrides::default()));
    }

    #[test]
    fn devices_skip_the_integrated_gpu() {
        let out = "ggml_vulkan: Found 2 Vulkan devices:\nAvailable devices:\n  Vulkan0: NVIDIA GeForce RTX 5090 Laptop GPU (24137 MiB, 23369 MiB free)\n  Vulkan1: Intel(R) Graphics (37047 MiB, 37047 MiB free)\n";
        let d = parse_devices(out);
        assert_eq!(d.len(), 2);
        assert_eq!(d[1], ("Vulkan1".into(), "Intel(R) Graphics".into()));
        assert_eq!(pick_device(&d, None).as_deref(), Some("Vulkan0"));
        assert_eq!(
            pick_device(&d, Some("NVIDIA GeForce RTX 5090 Laptop GPU")).as_deref(),
            Some("Vulkan0")
        );
        assert_eq!(pick_device(&d[..1], None), None);
        // The same name inside a longer one is another card.
        let d = parse_devices(
            "  CUDA0: NVIDIA GeForce RTX 3060 Ti (8192 MiB, 8000 MiB free)\n  \
             CUDA1: NVIDIA GeForce RTX 3060 (12288 MiB, 12000 MiB free)\n",
        );
        assert_eq!(
            pick_device(&d, Some("NVIDIA GeForce RTX 3060")).as_deref(),
            Some("CUDA1")
        );
    }
}
