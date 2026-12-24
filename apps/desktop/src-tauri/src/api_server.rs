//! "Servidor local": the chat models installed in BURO, for editors and
//! other apps on this computer, through an OpenAI-, Ollama- and
//! Anthropic-compatible API (`crates/api-server`). Off by default;
//! 127.0.0.1 only unless "Permitir acesso na rede local" is on (then the
//! key is mandatory). Installing and deleting models ([`crate::api_manage`])
//! has its own setting, also off by default.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use async_trait::async_trait;
use buro_api_server::{
    Backend, BackendError, Config, LoadOptions, LoadedModel, ModelInfo, PullStep, SpeechRequest,
    TranscribeRequest, Upstream,
};
use buro_core::{Capability, RuntimeKind};
use buro_runtime::RuntimeAdapter;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Manager, State};
use tokio_util::sync::CancellationToken;

const SETTING_KEY: &str = "api_server";
const KEY_SECRET: &str = "api-server-key";
/// In the data folder while the server listens: its address, for the
/// `buro` command (`crates/cli`). Never the key.
const ADDRESS_FILE: &str = "api-server.json";
/// Ollama's port: apps made for Ollama find BURO without changes.
pub const DEFAULT_PORT: u16 = 11434;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApiServerConfig {
    pub enabled: bool,
    pub port: u16,
    /// Clients must send `Authorization: Bearer <key>`.
    pub require_key: bool,
    /// "Permitir acesso na rede local": listens on 0.0.0.0. Always with
    /// the key (set together; [`apply`] enforces it too).
    pub lan: bool,
    /// "Permitir instalar e apagar modelos": `/api/pull` and `/api/delete`.
    pub manage: bool,
    /// "Respostas ao mesmo tempo" (1: one after the other).
    pub parallel: u32,
}

impl Default for ApiServerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            require_key: false,
            lan: false,
            manage: false,
            parallel: 1,
        }
    }
}

impl ApiServerConfig {
    /// The LAN option never runs without a key.
    fn needs_key(&self) -> bool {
        self.require_key || self.lan
    }
}

#[derive(Default)]
pub struct ApiServerRuntime {
    running: Mutex<Option<(u16, CancellationToken)>>,
    error: Mutex<Option<String>>,
    /// Other programs asking to delete a model.
    pub delete_asks: crate::api_manage::DeleteAsks,
    /// What the last request of each model asked with `keep_alive`.
    keeps: Mutex<HashMap<String, Keep>>,
}

/// A program wants its model freed this long after its last use.
struct Keep {
    since: Instant,
    after: Duration,
    timer: tauri::async_runtime::JoinHandle<()>,
}

/// Longest wait for the answers in progress before a program that wants
/// another model is told to come back later.
const BUSY_WAIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiServerStatus {
    pub enabled: bool,
    pub running: bool,
    pub port: u16,
    /// `http://127.0.0.1:<port>` while running.
    pub url: Option<String>,
    pub require_key: bool,
    /// Shown only when a key is required.
    pub key: Option<String>,
    pub error: Option<String>,
    /// "Permitir acesso na rede local" is on.
    pub lan: bool,
    /// `http://<this computer's LAN address>:<port>` while running with
    /// `lan` (empty when no local network address was found).
    pub lan_urls: Vec<String>,
    /// "Permitir instalar e apagar modelos" is on.
    pub manage: bool,
    /// "Respostas ao mesmo tempo".
    pub parallel: u32,
    /// How to run the `buro` command installed with BURO, ready to paste in
    /// a terminal. `None` when it is not there.
    pub cli: Option<String>,
}

/// The `buro` command next to this program.
fn cli_command() -> Option<String> {
    // An AppImage runs from a folder that is gone when BURO closes.
    if std::env::var_os("APPIMAGE").is_some() {
        return None;
    }
    let name = if cfg!(windows) { "buro.exe" } else { "buro" };
    let file = std::env::current_exe().ok()?.with_file_name(name);
    file.is_file().then(|| quoted(&file))
}

/// A program's path as a terminal takes it: PowerShell runs a quoted path
/// only after `&`.
fn quoted(file: &Path) -> String {
    let call = if cfg!(windows) { "& " } else { "" };
    format!("{call}\"{}\"", file.display())
}

/// Writes (or removes) [`ADDRESS_FILE`].
fn publish_address(data_dir: &Path, port: Option<u16>) {
    let file = data_dir.join(ADDRESS_FILE);
    let done = match port {
        Some(p) => std::fs::write(
            &file,
            serde_json::json!({ "url": format!("http://127.0.0.1:{p}") }).to_string(),
        ),
        None => match std::fs::remove_file(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
    };
    if let Err(e) = done {
        tracing::warn!(error = %e, "address of the local API server not saved");
    }
}

/// A host name label: letters, digits and `-`, lower case.
fn clean_name(n: &str) -> Option<String> {
    let n = n.trim().trim_end_matches('.').to_ascii_lowercase();
    (!n.is_empty()
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.'))
    .then_some(n)
}

/// What the system knows about this computer's names.
#[derive(Debug, Default)]
struct SystemNames {
    /// The DNS host name (on Windows not cut to 15 characters, unlike
    /// `COMPUTERNAME`).
    dns: Option<String>,
    /// `COMPUTERNAME` (NetBIOS) or `HOSTNAME`.
    short: Option<String>,
    /// DNS suffixes: the computer's own and the ones the router gave
    /// (`lan`, `home`).
    suffixes: Vec<String>,
}

#[cfg(windows)]
fn system_names() -> SystemNames {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    let short = std::env::var("COMPUTERNAME").ok();
    let params = winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters")
        .ok();
    let read = |k: &winreg::RegKey, v: &str| k.get_value::<String, _>(v).ok();
    let dns = params.as_ref().and_then(|k| read(k, "Hostname"));
    let mut suffixes: Vec<String> = Vec::new();
    if let Some(k) = &params {
        suffixes.extend(["Domain", "DhcpDomain"].iter().filter_map(|v| read(k, v)));
        if let Ok(ifaces) = k.open_subkey("Interfaces") {
            for i in ifaces.enum_keys().filter_map(Result::ok) {
                if let Ok(iface) = ifaces.open_subkey(&i) {
                    suffixes.extend(
                        ["Domain", "DhcpDomain"]
                            .iter()
                            .filter_map(|v| read(&iface, v)),
                    );
                }
            }
        }
    }
    SystemNames {
        dns,
        short,
        suffixes,
    }
}

#[cfg(not(windows))]
fn system_names() -> SystemNames {
    let dns = std::fs::read_to_string("/etc/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok());
    SystemNames {
        dns,
        short: std::env::var("HOSTNAME").ok(),
        suffixes: Vec::new(),
    }
}

/// Names other devices on the network may use for this computer, the one
/// to show first: the DNS name, with `.local` (mDNS) and each DNS suffix,
/// and the short Windows name.
fn names_from(sys: &SystemNames) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |n: String| {
        if !out.contains(&n) {
            out.push(n);
        }
    };
    let dns = sys.dns.as_deref().and_then(clean_name);
    let short = sys.short.as_deref().and_then(clean_name);
    for base in dns.iter().chain(short.iter()) {
        // Already a full name: only itself.
        if base.contains('.') {
            add(base.clone());
            continue;
        }
        add(base.clone());
        add(format!("{base}.local"));
        for suffix in sys.suffixes.iter().filter_map(|s| clean_name(s)) {
            add(format!("{base}.{suffix}"));
        }
    }
    out
}

fn host_names() -> Vec<String> {
    names_from(&system_names())
}

/// Addresses to give other devices on the network: the IPs and the
/// computer's DNS name, all accepted by the server's `Host` check.
fn lan_urls(port: u16) -> Vec<String> {
    let mut out: Vec<String> = buro_api_server::lan_addresses()
        .into_iter()
        .map(|ip| format!("http://{ip}:{port}"))
        .collect();
    if let Some(n) = host_names().into_iter().next() {
        out.push(format!("http://{n}:{port}"));
    }
    out
}

/// The context a load uses: what the client asked for (`num_ctx`), within
/// the model's maximum, or BURO's own setting (`default`).
fn context_for(default: u32, model_max: Option<u32>, requested: Option<u32>) -> u32 {
    /// Same floor as the chat's.
    const MIN: u32 = 2048;
    match requested {
        Some(c) => {
            let c = c.max(MIN);
            model_max.map_or(c, |m| c.min(m.max(MIN)))
        }
        None => default,
    }
}

fn config(state: &AppState) -> ApiServerConfig {
    state
        .store()
        .ok()
        .and_then(|s| s.get_setting::<ApiServerConfig>(SETTING_KEY).ok().flatten())
        .unwrap_or_default()
}

/// The running server's address on this computer and its key (when one
/// is required), or `None` when it is off.
pub fn connection(state: &AppState) -> CmdResult<Option<(String, Option<String>)>> {
    let port = state
        .api_server
        .running
        .lock()
        .ok()
        .and_then(|r| r.as_ref().map(|(p, _)| *p));
    let Some(port) = port else {
        return Ok(None);
    };
    let cfg = config(state);
    let key = if cfg.needs_key() { key(false)? } else { None };
    Ok(Some((format!("http://127.0.0.1:{port}"), key)))
}

fn key(create: bool) -> CmdResult<Option<String>> {
    if let Some(k) = crate::secrets::get(KEY_SECRET)? {
        return Ok(Some(k));
    }
    if !create {
        return Ok(None);
    }
    let k = format!("buro-{}", uuid::Uuid::new_v4().simple());
    crate::secrets::set(KEY_SECRET, &k)?;
    Ok(Some(k))
}

/// When the model file was written (its install time).
fn installed_at(state: &AppState, id: &str) -> Option<String> {
    let file = state.llamacpp.model_file(&format!("{PREFIX}{id}"))?;
    let t = std::fs::metadata(file).and_then(|m| m.modified()).ok()?;
    Some(chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339())
}

/// What only the model's file tells about it.
#[derive(Debug, Clone, Default, PartialEq)]
struct FileFacts {
    architecture: Option<String>,
    thinking: bool,
    insert: bool,
}

/// A file's path, size and time: another file in the same place is read
/// again.
type FileKey = (PathBuf, u64, Option<SystemTime>);

/// [`FileFacts`] of the installed models. Clients list the models often,
/// and reading a header takes a moment.
fn facts_cache() -> &'static Mutex<HashMap<FileKey, FileFacts>> {
    static CACHE: OnceLock<Mutex<HashMap<FileKey, FileFacts>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn facts_of(file: &Path) -> FileFacts {
    let Ok(meta) = std::fs::metadata(file) else {
        return FileFacts::default();
    };
    let key = (file.to_path_buf(), meta.len(), meta.modified().ok());
    if let Some(known) = facts_cache().lock().ok().and_then(|c| c.get(&key).cloned()) {
        return known;
    }
    let facts = match read_facts(file) {
        Ok(facts) => facts,
        Err(e) => {
            // Not remembered: the file may only be busy (an antivirus).
            tracing::debug!(error = %e, "model header not read");
            return FileFacts::default();
        }
    };
    if let Ok(mut c) = facts_cache().lock() {
        c.insert(key, facts.clone());
    }
    facts
}

fn read_facts(file: &Path) -> Result<FileFacts, buro_llama::gguf::GgufError> {
    let meta = buro_llama::gguf::read_metadata(file)?;
    let text = |k: &str| meta.get(k).and_then(|v| v.as_str());
    let template = text("tokenizer.chat_template").unwrap_or_default();
    Ok(FileFacts {
        architecture: text("general.architecture").map(str::to_string),
        // A switch in the template, or a template that always thinks.
        thinking: buro_runtime::effort_from_template(template).is_some()
            || template.contains("<think>"),
        insert: buro_llama::gguf::supports_infill(file)?,
    })
}

struct BuroBackend {
    app: AppHandle,
}

const PREFIX: &str = "llamacpp:";

#[async_trait]
impl Backend for BuroBackend {
    async fn models(&self) -> Vec<ModelInfo> {
        let state = self.app.state::<AppState>();
        let settings = state.settings().unwrap_or_default();
        let mut out: Vec<ModelInfo> = state
            .installed_models()
            .await
            .into_iter()
            .filter(|m| m.runtime == RuntimeKind::LlamaCpp)
            .filter_map(|m| {
                let caps = state.capabilities_of(&m.model.name);
                let embedding = caps.contains(&Capability::Embeddings);
                if !embedding && !caps.contains(&Capability::Chat) {
                    return None;
                }
                let id = m.model.name.strip_prefix(PREFIX)?.to_string();
                let facts = state
                    .llamacpp
                    .model_file(&m.model.name)
                    .map(|f| tokio::task::block_in_place(|| facts_of(&f)))
                    .unwrap_or_default();
                Some(ModelInfo {
                    family: m
                        .model
                        .family
                        .clone()
                        .unwrap_or_else(|| id.split('/').next().unwrap_or("").to_string()),
                    quantization: m.model.quantization.clone().unwrap_or_default(),
                    parameter_size: m.model.parameter_size.clone().unwrap_or_default(),
                    context_length: state.model_max_context(&m.model.name).unwrap_or_else(|| {
                        crate::model_presets::context_for(&state, &settings, &m.model.name)
                    }),
                    vision: caps.contains(&Capability::Vision),
                    tools: caps.contains(&Capability::Tools),
                    embedding,
                    thinking: facts.thinking,
                    insert: facts.insert,
                    architecture: facts.architecture,
                    size: m.model.size,
                    modified_at: installed_at(&state, &id),
                    id,
                })
            })
            .collect();
        // The model chosen in BURO first: a bare family name picks it.
        if let Some(chosen) = settings
            .chat_model
            .as_deref()
            .and_then(|c| c.strip_prefix(PREFIX))
        {
            out.sort_by_key(|m| m.id != chosen);
        }
        out
    }

    async fn load(&self, id: &str) -> Result<Upstream, BackendError> {
        self.load_with(id, &LoadOptions::default()).await
    }

    async fn load_with(&self, id: &str, opts: &LoadOptions) -> Result<Upstream, BackendError> {
        let state = self.app.state::<AppState>();
        let reference = format!("{PREFIX}{id}");
        let settings = state
            .settings()
            .map_err(|e| BackendError::Unavailable(e.message))?;
        let model_max = state.model_max_context(&reference);
        // The model's own load setting, unless the client asks for a
        // `num_ctx`: another one restarts the model with it, as Ollama does.
        let context = context_for(
            crate::model_presets::context_for(&state, &settings, &reference),
            model_max,
            opts.context,
        );
        let embedding = state
            .capabilities_of(&reference)
            .contains(&Capability::Embeddings);
        let gpu = crate::memory::gpu_layers_for(&state, &reference).await;
        let unavailable = |e: buro_runtime::RuntimeError| match e {
            buro_runtime::RuntimeError::Busy(m) => BackendError::Busy(m),
            e => BackendError::Unavailable(format!("não foi possível carregar {id}: {e}")),
        };
        let (api, held) = if embedding {
            // Its own small server: the chat model stays loaded.
            let api = state
                .llamacpp
                .ensure_embedding_server(&reference)
                .await
                .map_err(unavailable)?;
            (api, state.llamacpp.hold())
        } else {
            // The chat's memory plan (cache, experts in RAM, projector): the
            // chat reuses this server, and the defaults run a model larger
            // than the card slower.
            if let Some(model) = state
                .installed_models()
                .await
                .into_iter()
                .find(|m| m.model.name == reference)
            {
                crate::memory::apply_plan(&state, &model, context)
                    .await
                    .map_err(|e| BackendError::Unavailable(format!("{id}: {e}")))?;
            }
            // Held from the load on: another model cannot replace it
            // before this answer has been sent.
            state
                .llamacpp
                .ensure_server_for_app(&reference, gpu, Some(context), BUSY_WAIT)
                .await
                .map_err(unavailable)?
        };
        Ok(Upstream {
            endpoint: api.endpoint().to_string(),
            api_key: api.api_key().map(str::to_string),
            model: reference,
            slot: held.slot(),
            hold: Some(Arc::new(held)),
        })
    }

    async fn unload(&self, id: &str) -> Result<(), BackendError> {
        let state = self.app.state::<AppState>();
        // Stops its embedding server, or the chat server only when it holds
        // this model and no answer is in progress; never loads anything.
        state
            .llamacpp
            .unload_model(&format!("{PREFIX}{id}"))
            .await
            .map_err(|e| BackendError::Unavailable(format!("{id}: {e}")))
    }

    fn keep_for(&self, id: &str, after: Duration) {
        let state = self.app.state::<AppState>();
        let limit = idle_limit(&state);
        // The person's rule frees it by then.
        if limit.is_some_and(|l| l <= after) {
            return;
        }
        let reference = format!("{PREFIX}{id}");
        let (app, model) = (self.app.clone(), reference.clone());
        let timer = tauri::async_runtime::spawn(async move {
            tokio::time::sleep(after).await;
            let state = app.state::<AppState>();
            // Used again since then, by the chat or another program: that
            // use has its own rule.
            if state.llamacpp.free_if_idle(&model, after).await {
                let _ = state
                    .store()
                    .map(|s| s.audit("api", "model.unload_idle", Some(&model), "ok", None));
            }
        });
        let keep = Keep {
            since: Instant::now(),
            after,
            timer,
        };
        if let Ok(mut keeps) = state.api_server.keeps.lock() {
            if let Some(old) = keeps.insert(reference, keep) {
                old.timer.abort();
            }
        };
    }

    async fn loaded(&self) -> Vec<LoadedModel> {
        let state = self.app.state::<AppState>();
        let limit = idle_limit(&state);
        let idle = if state.llamacpp.busy() {
            Duration::ZERO
        } else {
            state.llamacpp.idle_for()
        };
        let expires_at = |reference: &str| {
            let asked = state
                .api_server
                .keeps
                .lock()
                .ok()
                .and_then(|k| k.get(reference).map(|k| (k.since.elapsed(), k.after)));
            let left = chrono::Duration::from_std(expires_in(limit, asked, idle)?).ok()?;
            Some(chrono::Utc::now().checked_add_signed(left)?.to_rfc3339())
        };
        let mut out = Vec::new();
        if let Some((reference, launch)) = state.llamacpp.current_model() {
            if let Some(id) = reference.strip_prefix(PREFIX) {
                out.push(LoadedModel {
                    expires_at: expires_at(&reference),
                    id: id.to_string(),
                    context_length: Some(launch.context),
                    // `-ngl 0`: all in RAM. Otherwise llama.cpp fits what the
                    // card holds; shown as the whole model.
                    size_vram: (launch.gpu_layers == Some(0)).then_some(0),
                });
            }
        }
        if let Some(reference) = state.llamacpp.embedding_model() {
            if let Some(id) = reference.strip_prefix(PREFIX) {
                out.push(LoadedModel {
                    expires_at: expires_at(&reference),
                    id: id.to_string(),
                    context_length: None,
                    size_vram: None,
                });
            }
        }
        out
    }

    async fn installable(&self) -> Vec<String> {
        crate::api_manage::installable(&self.app.state::<AppState>()).await
    }

    async fn pull(
        &self,
        id: &str,
        on_step: &(dyn Fn(PullStep) + Send + Sync),
    ) -> Result<(), BackendError> {
        crate::api_manage::pull(&self.app, id, on_step).await
    }

    async fn delete(&self, id: &str) -> Result<(), BackendError> {
        crate::api_manage::delete(&self.app, id).await
    }

    async fn transcribers(&self) -> Vec<String> {
        crate::api_audio::transcribers(&self.app.state::<AppState>())
    }

    async fn transcribe(&self, req: TranscribeRequest) -> Result<String, BackendError> {
        crate::api_audio::transcribe(&self.app.state::<AppState>(), req).await
    }

    async fn voices(&self) -> Vec<String> {
        crate::api_audio::voices(&self.app.state::<AppState>())
    }

    async fn speak(&self, req: SpeechRequest) -> Result<Vec<u8>, BackendError> {
        crate::api_audio::speak(&self.app.state::<AppState>(), req).await
    }

    fn record(&self, route: &str, model: &str, ok: bool) {
        let state = self.app.state::<AppState>();
        let decision = if ok { "allowed" } else { "failed" };
        if let Ok(store) = state.store() {
            let _ = store.audit("api", route, Some(model), decision, None);
        };
    }
}

/// "Liberar a placa depois de N minutos parado"; `None` when it is off.
fn idle_limit(state: &AppState) -> Option<Duration> {
    let minutes = state.settings().map_or(0, |s| s.free_gpu_after_minutes);
    (minutes > 0).then(|| Duration::from_secs(u64::from(minutes) * 60))
}

/// How long until a model unused for `idle` is freed: by the person's
/// `limit`, or by what its last request `asked` (how long ago, and for how
/// long) when nothing used the engine since.
fn expires_in(
    limit: Option<Duration>,
    asked: Option<(Duration, Duration)>,
    idle: Duration,
) -> Option<Duration> {
    /// Between the end of a use and its rule being written down.
    const SAME_USE: Duration = Duration::from_secs(1);
    let asked = asked
        .filter(|(ago, _)| idle + SAME_USE >= *ago)
        .map(|(_, after)| after);
    let after = match (limit, asked) {
        (Some(l), Some(a)) => l.min(a),
        (l, a) => l.or(a)?,
    };
    Some(after.saturating_sub(idle))
}

fn stop(state: &AppState) {
    if let Ok(mut r) = state.api_server.running.lock() {
        if let Some((_, token)) = r.take() {
            token.cancel();
        }
    }
}

fn set_error(state: &AppState, e: Option<String>) {
    if let Ok(mut g) = state.api_server.error.lock() {
        *g = e;
    }
}

/// Starts, restarts or stops the server to match the saved configuration.
pub async fn apply(app: &AppHandle) {
    let state = app.state::<AppState>();
    stop(&state);
    set_error(&state, None);
    publish_address(&state.paths.data_dir, None);
    let cfg = config(&state);
    state
        .llamacpp
        .set_parallel(if cfg.enabled { cfg.parallel } else { 1 });
    if !cfg.enabled {
        return;
    }
    let api_key = match key(cfg.needs_key()) {
        Ok(k) if cfg.needs_key() => k,
        Ok(_) => None,
        Err(e) => {
            set_error(&state, Some(e.message));
            return;
        }
    };
    if cfg.lan && api_key.is_none() {
        set_error(
            &state,
            Some("O acesso na rede local exige uma chave, e ela não pôde ser criada.".into()),
        );
        return;
    }
    // The server just stopped may still hold the port for a moment: a
    // change of key or port must not read as "port in use".
    let mut bound = buro_api_server::bind_on(cfg.port, cfg.lan).await;
    for _ in 0..10 {
        if bound.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        bound = buro_api_server::bind_on(cfg.port, cfg.lan).await;
    }
    let listener = match bound {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(port = cfg.port, error = %e, "local API server could not start");
            set_error(
                &state,
                Some(format!(
                    "A porta {} já está em uso (o Ollama ou o LM Studio estão abertos?). Feche o outro programa ou escolha outra porta.",
                    cfg.port
                )),
            );
            return;
        }
    };
    let token = CancellationToken::new();
    if let Ok(mut r) = state.api_server.running.lock() {
        *r = Some((cfg.port, token.clone()));
    }
    publish_address(&state.paths.data_dir, Some(cfg.port));
    tracing::info!(
        port = cfg.port,
        require_key = cfg.needs_key(),
        lan = cfg.lan,
        "local API server on"
    );
    let backend: Arc<dyn Backend> = Arc::new(BuroBackend { app: app.clone() });
    let app = app.clone();
    let server_cfg = Config {
        api_key,
        lan: cfg.lan,
        host_names: if cfg.lan { host_names() } else { Vec::new() },
        manage: cfg.manage,
    };
    tauri::async_runtime::spawn(async move {
        let mine = token.clone();
        let res = buro_api_server::serve(listener, backend, server_cfg, token).await;
        let state = app.state::<AppState>();
        if let Err(e) = res {
            tracing::warn!(error = %e, "local API server stopped");
            set_error(&state, Some(e.to_string()));
        }
        // Ended without being stopped: the screen must not say "Ligado".
        // (A stop or a restart cancels this token first and replaces it.)
        if !mine.is_cancelled() {
            if let Ok(mut r) = state.api_server.running.lock() {
                *r = None;
            }
        }
    });
}

pub fn start_if_configured(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { apply(&app).await });
}

fn status_of(state: &AppState) -> CmdResult<ApiServerStatus> {
    let cfg = config(state);
    let running = state
        .api_server
        .running
        .lock()
        .ok()
        .and_then(|r| r.as_ref().map(|(p, _)| *p));
    Ok(ApiServerStatus {
        enabled: cfg.enabled,
        running: running.is_some(),
        port: cfg.port,
        url: running.map(|p| format!("http://127.0.0.1:{p}")),
        require_key: cfg.needs_key(),
        key: if cfg.needs_key() { key(false)? } else { None },
        error: state.api_server.error.lock().ok().and_then(|e| e.clone()),
        lan: cfg.lan,
        lan_urls: match running {
            Some(p) if cfg.lan => lan_urls(p),
            _ => Vec::new(),
        },
        manage: cfg.manage,
        parallel: cfg.parallel,
        cli: cli_command(),
    })
}

#[tauri::command]
pub fn api_server_status(state: State<'_, AppState>) -> CmdResult<ApiServerStatus> {
    status_of(&state)
}

#[tauri::command]
pub async fn set_api_server(
    app: AppHandle,
    enabled: bool,
    port: u16,
    require_key: bool,
) -> CmdResult<ApiServerStatus> {
    if port < 1024 {
        return Err(CommandError::invalid("Use uma porta entre 1024 e 65535."));
    }
    let state = app.state::<AppState>();
    let current = config(&state);
    if current.lan && !require_key {
        return Err(CommandError::invalid(
            "Com o acesso na rede local ligado a chave é obrigatória. Desligue o acesso na rede local primeiro.",
        ));
    }
    let cfg = ApiServerConfig {
        enabled,
        port,
        require_key,
        ..current
    };
    state.store()?.set_setting(SETTING_KEY, &cfg)?;
    let _ = state.store()?.audit(
        "user",
        "api.server",
        Some(&format!("porta {port}")),
        if enabled { "enabled" } else { "disabled" },
        None,
    );
    apply(&app).await;
    status_of(&state)
}

/// A new key; apps using the old one stop working.
#[tauri::command]
pub async fn new_api_server_key(app: AppHandle) -> CmdResult<ApiServerStatus> {
    crate::secrets::delete(KEY_SECRET)?;
    key(true)?;
    apply(&app).await;
    status_of(&app.state::<AppState>())
}

/// "Permitir acesso na rede local". Turning it on also turns the key on
/// (creating one when there is none); turning it off keeps the key.
#[tauri::command]
pub async fn set_api_server_lan(app: AppHandle, enabled: bool) -> CmdResult<ApiServerStatus> {
    let state = app.state::<AppState>();
    let mut cfg = config(&state);
    if enabled {
        // Refused without a key: it is made before the option is saved.
        key(true)?;
        cfg.require_key = true;
    }
    cfg.lan = enabled;
    state.store()?.set_setting(SETTING_KEY, &cfg)?;
    let _ = state.store()?.audit(
        "user",
        "api.server.lan",
        Some(&format!("porta {}", cfg.port)),
        if enabled { "enabled" } else { "disabled" },
        None,
    );
    apply(&app).await;
    status_of(&state)
}

/// "Permitir instalar e apagar modelos".
#[tauri::command]
pub async fn set_api_server_manage(app: AppHandle, enabled: bool) -> CmdResult<ApiServerStatus> {
    let state = app.state::<AppState>();
    let cfg = ApiServerConfig {
        manage: enabled,
        ..config(&state)
    };
    state.store()?.set_setting(SETTING_KEY, &cfg)?;
    let _ = state.store()?.audit(
        "user",
        "api.server.manage",
        None,
        if enabled { "enabled" } else { "disabled" },
        None,
    );
    apply(&app).await;
    status_of(&state)
}

/// "Respostas ao mesmo tempo": the model loads again with it at the next
/// request.
#[tauri::command]
pub async fn set_api_server_parallel(app: AppHandle, parallel: u32) -> CmdResult<ApiServerStatus> {
    if !(1..=buro_llama::MAX_PARALLEL).contains(&parallel) {
        return Err(CommandError::invalid("Escolha de 1 a 4 respostas."));
    }
    let state = app.state::<AppState>();
    let cfg = ApiServerConfig {
        parallel,
        ..config(&state)
    };
    state.store()?.set_setting(SETTING_KEY, &cfg)?;
    if cfg.enabled {
        state.llamacpp.set_parallel(parallel);
    }
    let _ = state.store()?.audit(
        "user",
        "api.server.parallel",
        Some(&parallel.to_string()),
        "allowed",
        None,
    );
    status_of(&state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shorter_rule_frees_the_model() {
        let min = |m: u64| Duration::from_secs(m * 60);
        let zero = Duration::ZERO;
        assert_eq!(expires_in(None, None, zero), None);
        assert_eq!(expires_in(Some(min(15)), None, min(5)), Some(min(10)));
        // Asked two minutes ago, and nothing used it since.
        let asked = Some((min(2), min(5)));
        assert_eq!(expires_in(Some(min(15)), asked, min(2)), Some(min(3)));
        assert_eq!(expires_in(None, asked, min(2)), Some(min(3)));
        assert_eq!(expires_in(Some(min(4)), asked, min(2)), Some(min(2)));
        // The chat used it a minute ago: the person's rule again.
        assert_eq!(expires_in(Some(min(15)), asked, min(1)), Some(min(14)));
        assert_eq!(expires_in(None, asked, min(1)), None);
        assert_eq!(expires_in(Some(min(1)), None, min(2)), Some(zero));
    }

    #[test]
    fn an_old_configuration_answers_one_at_a_time() {
        let c: ApiServerConfig = serde_json::from_str(r#"{"enabled":true,"port":11434}"#).unwrap();
        assert_eq!(c.parallel, 1);
    }

    #[test]
    fn the_address_file_has_the_address_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(ADDRESS_FILE);
        publish_address(dir.path(), None);
        publish_address(dir.path(), Some(11500));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "{\"url\":\"http://127.0.0.1:11500\"}"
        );
        publish_address(dir.path(), None);
        assert!(!file.exists());
    }

    #[test]
    fn the_command_is_ready_to_paste() {
        let shown = quoted(Path::new("/opt/BURO AI/buro"));
        assert!(shown.ends_with("\"/opt/BURO AI/buro\""), "{shown}");
        assert_eq!(shown.starts_with("& "), cfg!(windows));
    }

    #[test]
    fn off_by_default_on_ollamas_port() {
        let c = ApiServerConfig::default();
        assert!(!c.enabled);
        assert_eq!(c.port, 11434);
        assert!(!c.require_key);
        let old: ApiServerConfig = serde_json::from_str("{\"enabled\":true}").unwrap();
        assert_eq!(old.port, DEFAULT_PORT);
        assert!(!old.lan, "the LAN option is off for saved configurations");
        assert!(!c.manage && !old.manage, "installing is off until asked");
    }

    /// A GGUF header with text keys only.
    fn gguf(keys: &[(&str, &str)]) -> Vec<u8> {
        let mut b = b"GGUF".to_vec();
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(&(keys.len() as u64).to_le_bytes());
        for (k, v) in keys {
            b.extend_from_slice(&(k.len() as u64).to_le_bytes());
            b.extend_from_slice(k.as_bytes());
            b.extend_from_slice(&8u32.to_le_bytes());
            b.extend_from_slice(&(v.len() as u64).to_le_bytes());
            b.extend_from_slice(v.as_bytes());
        }
        b
    }

    #[test]
    fn what_a_model_can_do_comes_from_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("m.gguf");
        let arch = ("general.architecture", "qwen3");
        let template = "tokenizer.chat_template";
        std::fs::write(&file, gguf(&[arch, (template, "{{ messages }}")])).unwrap();
        let plain = facts_of(&file);
        assert_eq!(plain.architecture.as_deref(), Some("qwen3"));
        assert!(!plain.thinking && !plain.insert);
        // Another file in the same place is not answered from the cache.
        let hybrid = "{% if enable_thinking %}<think>{% endif %}";
        std::fs::write(&file, gguf(&[arch, (template, hybrid)])).unwrap();
        assert!(facts_of(&file).thinking);
        assert_eq!(
            facts_of(&dir.path().join("sumiu.gguf")),
            FileFacts::default()
        );
        // A file that could not be read is tried again on the next listing.
        let broken = dir.path().join("ocupado.gguf");
        std::fs::write(&broken, b"GG").unwrap();
        assert_eq!(facts_of(&broken), FileFacts::default());
        let cache = facts_cache().lock().unwrap();
        assert!(cache.keys().any(|k| k.0 == file));
        assert!(!cache.keys().any(|k| k.0 == broken));
    }

    #[test]
    fn the_lan_option_always_needs_the_key() {
        let mut c = ApiServerConfig::default();
        assert!(!c.needs_key());
        c.lan = true;
        assert!(c.needs_key(), "LAN without require_key still needs it");
    }

    #[test]
    fn lan_names_use_the_full_dns_name_and_the_routers_suffix() {
        let sys = SystemNames {
            dns: Some("Escritorio-Lucas-PC".into()),
            short: Some("ESCRITORIO-LUCA".into()),
            suffixes: vec!["lan".into(), String::new(), "lan".into()],
        };
        let names = names_from(&sys);
        assert_eq!(names[0], "escritorio-lucas-pc", "shown first");
        for n in [
            "escritorio-lucas-pc.local",
            "escritorio-lucas-pc.lan",
            "escritorio-luca",
            "escritorio-luca.local",
        ] {
            assert!(names.contains(&n.to_string()), "{n}: {names:?}");
        }
        assert_eq!(
            names
                .iter()
                .filter(|n| *n == "escritorio-lucas-pc.lan")
                .count(),
            1
        );
        // Odd characters are not names.
        let odd = SystemNames {
            dns: Some("pc com espaço".into()),
            ..SystemNames::default()
        };
        assert!(names_from(&odd).is_empty());
    }

    #[test]
    fn requested_contexts_stay_within_the_model() {
        assert_eq!(context_for(8192, Some(131_072), None), 8192);
        assert_eq!(context_for(8192, Some(131_072), Some(32_768)), 32_768);
        assert_eq!(context_for(8192, Some(16_384), Some(1_000_000)), 16_384);
        assert_eq!(context_for(8192, None, Some(100)), 2048);
    }
}
