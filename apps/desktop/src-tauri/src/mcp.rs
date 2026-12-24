//! MCP servers in the app: the signed catalog, the person's servers
//! (Configurações → Ferramentas), their permissions and the tools they add
//! to the agent. Starting, stopping and calling go through `buro-mcp`;
//! tokens live in the system vault; every tool call goes through the
//! PermissionsEngine like BURO's own tools.

use crate::error::{CmdResult, CommandError};
use crate::settings::InternetAccess;
use crate::state::AppState;
use buro_mcp::config::apply_permissions;
use buro_mcp::tool::classify_tools;
use buro_mcp::{
    Catalog, Launch, McpHost, McpStore, ParamKind, ServerConfig, ServerState, ServerStatus,
    StartOptions, ToolPolicy, ToolRisk,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, State};
use tokio_util::sync::CancellationToken;

pub struct McpRuntime {
    pub host: Arc<McpHost>,
    store: McpStore,
    servers: Mutex<Vec<ServerConfig>>,
    catalog: Result<Catalog, String>,
    /// When a request last tried again a server that had failed to start,
    /// and how many times in a row.
    retried: Mutex<HashMap<String, Retry>>,
    /// Servers to try again in the background, never on a request's path
    /// (the worker that starts them is set up at launch by
    /// [`start_enabled`]; without it there is no retry).
    retry_tx: Mutex<Option<tokio::sync::mpsc::UnboundedSender<String>>>,
}

impl McpRuntime {
    pub fn new(data_dir: &std::path::Path) -> Self {
        let root = data_dir.join("mcp");
        let store = McpStore::new(root.join("servers.json"));
        let servers = store.load().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "could not read MCP servers");
            Vec::new()
        });
        let catalog = Catalog::bundled().map_err(|e| {
            tracing::error!(error = %e, "MCP catalog refused");
            e.to_string()
        });
        Self {
            host: Arc::new(McpHost::new(root)),
            store,
            servers: Mutex::new(servers),
            catalog,
            retried: Mutex::new(HashMap::new()),
            retry_tx: Mutex::new(None),
        }
    }

    pub fn servers(&self) -> Vec<ServerConfig> {
        self.servers.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn get(&self, id: &str) -> CmdResult<ServerConfig> {
        self.servers()
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| CommandError::invalid("Servidor não encontrado."))
    }

    /// Changes one server, saves, and applies the permissions.
    fn update(
        &self,
        state: &AppState,
        id: &str,
        f: impl FnOnce(&mut ServerConfig) -> CmdResult<()>,
    ) -> CmdResult<()> {
        let mut all = self
            .servers
            .lock()
            .map_err(|_| CommandError::internal("mcp lock poisoned"))?;
        let s = all
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| CommandError::invalid("Servidor não encontrado."))?;
        f(s)?;
        self.store.save(&all).map_err(mcp_err)?;
        let snapshot = all.clone();
        drop(all);
        apply_to_engine(state, &snapshot);
        Ok(())
    }

    fn curated(&self, cfg: &ServerConfig) -> BTreeMap<String, ToolRisk> {
        match (&self.catalog, &cfg.catalog_id) {
            (Ok(c), Some(id)) => c.get(id).map(|e| e.tool_risk.clone()).unwrap_or_default(),
            _ => BTreeMap::new(),
        }
    }
}

fn mcp_err(e: buro_mcp::McpError) -> CommandError {
    CommandError::new("mcp", e.to_string())
}

/// Applies every server's choices to the PermissionsEngine.
pub fn apply_to_engine(state: &AppState, servers: &[ServerConfig]) {
    if let Ok(mut p) = state.permissions.lock() {
        apply_permissions(&mut p, servers);
    }
}

fn secret_name(server: &str, key: &str) -> String {
    format!("mcp:{server}:{key}")
}

fn read_secrets(cfg: &ServerConfig) -> HashMap<String, String> {
    cfg.secrets
        .iter()
        .filter_map(|s| {
            crate::secrets::get(&secret_name(&cfg.id, &s.key))
                .ok()
                .flatten()
                .map(|v| (s.key.clone(), v))
        })
        .collect()
}

// ------------------------------------------------------------------ views

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCatalogItem {
    pub id: String,
    pub name: String,
    pub description: String,
    pub publisher: String,
    pub homepage: String,
    pub source: String,
    pub needs_internet: bool,
    pub needs_token: bool,
    pub added: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpSecretView {
    pub key: String,
    pub label: String,
    pub help_url: String,
    pub set: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpLoginView {
    pub signed_in: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpParamView {
    pub key: String,
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolView {
    pub name: String,
    pub description: String,
    pub risk: ToolRisk,
    pub policy: ToolPolicy,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub from_catalog: bool,
    pub source: String,
    pub needs_internet: bool,
    pub enabled: bool,
    pub allow_reads: bool,
    pub installed: bool,
    pub status: ServerStatus,
    pub params: Vec<McpParamView>,
    pub secrets: Vec<McpSecretView>,
    /// `None`: a server without login by the browser.
    pub login: Option<McpLoginView>,
    pub tools: Vec<McpToolView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOverview {
    pub catalog: Vec<McpCatalogItem>,
    pub catalog_error: Option<String>,
    pub servers: Vec<McpServerView>,
}

fn view(rt: &McpRuntime, cfg: &ServerConfig) -> McpServerView {
    McpServerView {
        id: cfg.id.clone(),
        name: cfg.name.clone(),
        description: cfg.description.clone(),
        from_catalog: cfg.catalog_id.is_some(),
        source: cfg.launch.describe(),
        needs_internet: cfg.needs_internet,
        enabled: cfg.enabled,
        allow_reads: cfg.allow_reads,
        installed: rt.host.is_installed(cfg),
        status: rt.host.status(&cfg.id),
        params: cfg
            .params
            .iter()
            .map(|p| McpParamView {
                key: p.key.clone(),
                label: p.label.clone(),
                value: cfg.values.get(&p.key).cloned().unwrap_or_default(),
            })
            .collect(),
        secrets: cfg
            .secrets
            .iter()
            .map(|s| McpSecretView {
                key: s.key.clone(),
                label: s.label.clone(),
                help_url: s.help_url.clone(),
                set: crate::secrets::get(&secret_name(&cfg.id, &s.key))
                    .ok()
                    .flatten()
                    .is_some_and(|v| !v.is_empty()),
            })
            .collect(),
        login: crate::mcp_login::store_for(cfg).map(|l| McpLoginView {
            signed_in: l.signed_in(),
        }),
        tools: cfg
            .tools
            .iter()
            .map(|(name, t)| McpToolView {
                name: name.clone(),
                description: t.description.clone(),
                risk: t.risk,
                policy: t.policy,
            })
            .collect(),
    }
}

pub fn overview(state: &AppState) -> McpOverview {
    let rt = &state.mcp;
    let servers = rt.servers();
    let (catalog, catalog_error) = match &rt.catalog {
        Ok(c) => (
            c.servers
                .iter()
                .map(|e| McpCatalogItem {
                    id: e.id.clone(),
                    name: e.name.clone(),
                    description: e.description.clone(),
                    publisher: e.publisher.clone(),
                    homepage: e.homepage.clone(),
                    source: e.launch.describe(),
                    needs_internet: e.needs_internet,
                    needs_token: !e.secrets.is_empty(),
                    added: servers
                        .iter()
                        .any(|s| s.catalog_id.as_deref() == Some(&e.id)),
                })
                .collect(),
            None,
        ),
        Err(e) => (Vec::new(), Some(e.clone())),
    };
    McpOverview {
        catalog,
        catalog_error,
        servers: servers.iter().map(|s| view(rt, s)).collect(),
    }
}

// --------------------------------------------------------------- lifecycle

/// Installs if needed, starts, and records the server's tools. A failure
/// starts the clock of the automatic retries ([`retry_due`]).
pub async fn start_server(state: &AppState, id: &str) -> CmdResult<()> {
    let started = start_server_now(state, id).await;
    if started.is_err() {
        state.mcp.note_failure(id, std::time::Instant::now());
    }
    started
}

async fn start_server_now(state: &AppState, id: &str) -> CmdResult<()> {
    let rt = &state.mcp;
    let cfg = rt.get(id)?;
    if !cfg.enabled {
        return Ok(());
    }
    rt.host
        .install(&cfg, &CancellationToken::new())
        .await
        .map_err(mcp_err)?;
    let internet_on = state.settings()?.internet != InternetAccess::Off;
    let defs = rt
        .host
        .start(
            &cfg,
            StartOptions {
                secrets: read_secrets(&cfg),
                login: crate::mcp_login::store_for(&cfg),
                internet_on,
            },
        )
        .await
        .map_err(mcp_err)?;
    let found = classify_tools(&defs, &rt.curated(&cfg));
    rt.update(state, id, |s| {
        s.update_tools(found);
        Ok(())
    })?;
    let _ = state.store().map(|st| {
        st.audit(
            "user",
            "mcp.start",
            Some(&format!("mcp:{id}")),
            "allowed",
            None,
        )
    });
    Ok(())
}

/// Starts a server in the background. An enabled one shows "Conectando…" at
/// once, so the screen that asked for it follows it to the end.
pub fn spawn_start(app: &AppHandle, id: String) {
    let app = app.clone();
    if let Some(state) = app.try_state::<AppState>() {
        if state.mcp.get(&id).is_ok_and(|s| s.enabled) {
            state.mcp.host.mark_starting(&id);
        }
    }
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        if let Err(e) = start_server(&state, &id).await {
            tracing::warn!(server = %id, error = %e.message, "MCP server did not start");
            // It failed before the host could say so.
            if state.mcp.host.status(&id).state == ServerState::Starting {
                state.mcp.host.mark_failed(&id, e.message);
            }
        }
    });
}

/// Whether an enabled server can start now: its tokens are saved and, if
/// it needs the internet, the internet is on.
fn can_start(s: &ServerConfig, internet_on: bool) -> bool {
    s.enabled
        && (internet_on || !s.needs_internet)
        && s.secrets.iter().all(|x| {
            x.is_optional()
                || crate::secrets::get(&secret_name(&s.id, &x.key))
                    .ok()
                    .flatten()
                    .is_some_and(|v| !v.is_empty())
        })
}

/// At launch: starts (installing first if needed: the person added them)
/// the enabled servers that can run now.
pub fn start_enabled(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    if let Ok(mut slot) = state.mcp.retry_tx.lock() {
        *slot = Some(tx);
    }
    let worker = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(id) = rx.recv().await {
            spawn_start(&worker, id);
        }
    });
    apply_to_engine(&state, &state.mcp.servers());
    let internet_on = state
        .settings()
        .map(|s| s.internet != InternetAccess::Off)
        .unwrap_or(false);
    for s in state.mcp.servers() {
        if can_start(&s, internet_on) {
            spawn_start(app, s.id.clone());
        }
    }
}

/// Longest a request waits for servers that are still connecting.
const STARTING_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// How long after a failure a request may try the server again (a slow
/// first download, a timeout, a network drop at launch); each automatic try
/// after that waits three times longer: 5, 15 and 45 minutes.
const RETRY_FAILED_EVERY: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Automatic tries after a failure. Past them the server stays "Falhou"
/// until the person starts it again (or BURO restarts): a failure that
/// keeps happening does not run an install every few minutes forever. A
/// start that works does not give the server a new set of tries, so one
/// that starts and soon fails again is still capped.
const MAX_AUTO_RETRIES: u32 = 3;

/// The automatic tries of a server that failed: when the clock started
/// (the failure, then each try) and how many tries were made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Retry {
    at: std::time::Instant,
    tries: u32,
}

/// The record after a failure: the clock starts at the first one seen;
/// a later failure (that of a retry) keeps the record as it is.
fn after_failure(last: Option<Retry>, now: std::time::Instant) -> Retry {
    last.unwrap_or(Retry { at: now, tries: 0 })
}

/// Whether a server that failed may be tried again now: the wait after
/// the failure (5 min) or after the last try (15, then 45 min) is over,
/// and never past [`MAX_AUTO_RETRIES`]. With no record (a process that
/// died after running, never seen failing to start) it is due.
fn retry_due(last: Option<Retry>, now: std::time::Instant) -> bool {
    let Some(r) = last else {
        return true;
    };
    if r.tries >= MAX_AUTO_RETRIES {
        return false;
    }
    let wait = RETRY_FAILED_EVERY.saturating_mul(3u32.saturating_pow(r.tries));
    now.saturating_duration_since(r.at) >= wait
}

/// The record after one more automatic try.
fn next_retry(last: Option<Retry>, now: std::time::Instant) -> Retry {
    Retry {
        at: now,
        tries: last.map_or(1, |r| r.tries.saturating_add(1)),
    }
}

impl McpRuntime {
    /// A start that failed: see [`after_failure`].
    fn note_failure(&self, id: &str, now: std::time::Instant) {
        let mut retried = self.retried.lock().unwrap_or_else(|e| e.into_inner());
        let next = after_failure(retried.get(id).copied(), now);
        retried.insert(id.to_string(), next);
    }

    /// The person (Conectar, ativar, salvar o token) starts the count of
    /// automatic tries over.
    pub fn forget_retries(&self, id: &str) {
        self.retried
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
    }
}

/// What a request does about one enabled server before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartNow {
    /// Nothing: running, connecting, installing, or it cannot start now.
    No,
    /// Start it and wait: it is installed and only stopped (or its process
    /// ended), so starting is quick and its tools serve this request.
    Wait,
    /// Try again in the background, without waiting: it failed before, and
    /// another try (an install, a handshake that hangs, a host that is
    /// down) can take minutes. This request goes on without it.
    Background,
}

/// The decision for one server: its state, whether its process is still
/// alive (for `Running`), whether it is installed, whether it can start
/// now ([`can_start`]) and whether a retry is due ([`retry_due`]).
fn start_now(
    state: ServerState,
    alive: bool,
    installed: bool,
    startable: bool,
    retry_is_due: bool,
) -> StartNow {
    if !startable {
        return StartNow::No;
    }
    match state {
        ServerState::Failed if retry_is_due => StartNow::Background,
        ServerState::Stopped if installed => StartNow::Wait,
        ServerState::Running if installed && !alive => StartNow::Wait,
        _ => StartNow::No,
    }
}

/// Before an agent run: starts enabled servers that stopped or could not
/// run before (the internet was turned on since), and tries again in the
/// background, at most every few minutes, those that failed (installing
/// first if the install failed). Failures are left in the server status;
/// the request goes on without them.
async fn ensure_running(state: &AppState) {
    let internet_on = state
        .settings()
        .map(|s| s.internet != InternetAccess::Off)
        .unwrap_or(false);
    // A server started with the app moments ago may still be connecting:
    // its tools are worth a short wait (an install is not: it can take
    // minutes, and the request goes on without that server).
    let starting = || {
        state
            .mcp
            .servers()
            .iter()
            .any(|s| s.enabled && state.mcp.host.status(&s.id).state == ServerState::Starting)
    };
    let deadline = std::time::Instant::now() + STARTING_WAIT;
    while starting() && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    for s in state.mcp.servers() {
        let status = state.mcp.host.status(&s.id);
        let st = status.state;
        let alive = st == ServerState::Running && state.mcp.host.is_running(&s.id).await;
        let now = std::time::Instant::now();
        // Only the person can sign in: trying again would not help.
        let due = st == ServerState::Failed && !status.needs_login && {
            let retried = state.mcp.retried.lock().unwrap_or_else(|e| e.into_inner());
            retry_due(retried.get(&s.id).copied(), now)
        };
        let installed = state.mcp.host.is_installed(&s);
        match start_now(st, alive, installed, can_start(&s, internet_on), due) {
            StartNow::No => {}
            StartNow::Wait => {
                if let Err(e) = start_server(state, &s.id).await {
                    tracing::warn!(server = %s.id, error = %e.message, "MCP server did not start");
                }
            }
            StartNow::Background => {
                // Only stamped when a try is really queued.
                let queued = state
                    .mcp
                    .retry_tx
                    .lock()
                    .ok()
                    .and_then(|tx| tx.as_ref().map(|tx| tx.send(s.id.clone()).is_ok()))
                    .unwrap_or(false);
                if queued {
                    let mut retried = state.mcp.retried.lock().unwrap_or_else(|e| e.into_inner());
                    let next = next_retry(retried.get(&s.id).copied(), now);
                    retried.insert(s.id.clone(), next);
                }
            }
        }
    }
}

/// Words that point a request at a server: its catalog keywords, its name
/// and the name of the folder or file chosen for it ("projetos", "loja").
fn server_words(s: &ServerConfig) -> Vec<String> {
    let mut kw = s.keywords.clone();
    kw.push(s.name.clone());
    for v in s.values.values() {
        if let Some(stem) = std::path::Path::new(v).file_stem() {
            let stem = stem.to_string_lossy().to_string();
            if stem.chars().count() >= 4 {
                kw.push(stem);
            }
        }
    }
    kw
}

/// Tools of the running servers for the agent, plus each server's words
/// for choosing tools ("mcp:<id>" → keywords).
pub async fn agent_tools(
    state: &AppState,
) -> (Vec<buro_mcp::McpTool>, HashMap<String, Vec<String>>) {
    ensure_running(state).await;
    let mut tools = Vec::new();
    let mut words = HashMap::new();
    for s in state.mcp.servers().into_iter().filter(|s| s.enabled) {
        let Some(defs) = state.mcp.host.tools(&s.id).await else {
            continue;
        };
        tools.extend(buro_mcp::tools_for(&state.mcp.host, &s, &defs));
        let kw = server_words(&s);
        words.insert(format!("mcp:{}", s.id), kw);
    }
    (tools, words)
}

/// For the prompt: the MCP servers whose tools this turn really offers
/// (`offered`), with the folder or file chosen for each, so small models
/// use the right paths. A server that is enabled but not running, or whose
/// tools were not picked for this request, is not announced: the model
/// would try tools it does not have. One that failed to start is named
/// as unavailable, without tools, so the model can say so instead of
/// guessing.
pub fn prompt_section(state: &AppState, offered: &[buro_agent::ToolInfo]) -> String {
    let servers = state.mcp.servers();
    let failed: Vec<String> = servers
        .iter()
        .filter(|s| s.enabled && state.mcp.host.status(&s.id).state == ServerState::Failed)
        .map(|s| s.id.clone())
        .collect();
    section_for(&servers, offered, &failed)
}

/// Words in a tool's name that mean it runs SQL.
const SQL_WORDS: &[&str] = &["sql", "postgres", "mysql", "mariadb", "duckdb"];

fn section_for(
    servers: &[ServerConfig],
    offered: &[buro_agent::ToolInfo],
    failed: &[String],
) -> String {
    let mcp: Vec<(&str, &str)> = offered
        .iter()
        .filter_map(|t| match &t.source {
            buro_agent::ToolSource::Mcp { server_id, .. } => {
                Some((server_id.as_str(), t.name.as_str()))
            }
            _ => None,
        })
        .collect();
    let lines: Vec<String> = servers
        .iter()
        .filter(|s| s.enabled && mcp.iter().any(|(id, _)| *id == s.id))
        .map(|s| {
            let chosen: Vec<String> = s
                .params
                .iter()
                .filter_map(|p| {
                    // Forward slashes: Windows accepts them, and small
                    // models copy `C:\t…` into JSON, where `\t` is a tab.
                    s.values
                        .get(&p.key)
                        .map(|v| format!("{}: {}", p.label.to_lowercase(), v.replace('\\', "/")))
                })
                .collect();
            let prefix = buro_mcp::tool::exposed_name(&s.id, "");
            if chosen.is_empty() {
                format!("- {} (ferramentas {prefix}*)", s.name)
            } else {
                format!(
                    "- {} (ferramentas {prefix}*); {}. Use caminhos completos dentro dele.",
                    s.name,
                    chosen.join("; ")
                )
            }
        })
        .collect();
    let down: Vec<&str> = servers
        .iter()
        .filter(|s| s.enabled && failed.contains(&s.id) && !mcp.iter().any(|(id, _)| *id == s.id))
        .map(|s| s.name.as_str())
        .collect();
    let down = if down.is_empty() {
        String::new()
    } else {
        format!(
            "\n\nServidores MCP com erro agora, sem ferramentas nesta conversa (o usuário vê o \
             motivo em Configurações → Ferramentas): {}.",
            down.join(", ")
        )
    };
    if lines.is_empty() {
        return down;
    }
    let sql = mcp.iter().any(|(_, name)| {
        let n = name.to_lowercase();
        SQL_WORDS.iter().any(|w| n.contains(w))
    });
    format!(
        "\n\nServidores MCP conectados pelo usuário (ferramentas mcp_*):\n{}\nPara pedidos sobre \
         eles, use as ferramentas deles (não fs_* nem shell_run). Use os nomes reais (tabelas, \
         arquivos) que as ferramentas mostrarem; se não souber, liste primeiro.{}{down}",
        lines.join("\n"),
        if sql {
            " Em SQL, escreva textos entre aspas simples ('São Paulo'), nunca aspas duplas."
        } else {
            ""
        }
    )
}

/// What a request needs from the MCP servers, decided by rules before
/// routing.
pub enum McpRoute {
    /// Nothing points at a server.
    None,
    /// The request is about an enabled server (its name): the agent
    /// handles it.
    Agent(String),
    /// It is about a server that needs the internet, which is off.
    NeedsInternet(String),
}

pub fn route(state: &AppState, text: &str) -> McpRoute {
    let internet_on = state
        .settings()
        .map(|s| s.internet != InternetAccess::Off)
        .unwrap_or(false);
    let mut blocked = None;
    for s in state.mcp.servers().into_iter().filter(|s| s.enabled) {
        let kw = server_words(&s);
        let group = format!("mcp:{}", s.id);
        let c = [buro_capability_router::tools::ToolCandidate {
            name: "",
            description: "",
            group: &group,
            keywords: &kw,
        }];
        if buro_capability_router::tools::points_at(text, &c) {
            if s.needs_internet && !internet_on {
                blocked = Some(s.name.clone());
            } else {
                return McpRoute::Agent(s.name.clone());
            }
        }
    }
    blocked.map_or(McpRoute::None, McpRoute::NeedsInternet)
}

// ------------------------------------------------------------- commands

#[tauri::command]
pub fn mcp_overview(state: State<'_, AppState>) -> CmdResult<McpOverview> {
    Ok(overview(&state))
}

/// Adds a server from the catalog. Folders and files it needs are chosen
/// in the system dialog; then it is installed and started in the
/// background (the screen follows the status).
#[tauri::command]
pub async fn mcp_add_catalog(
    app: AppHandle,
    state: State<'_, AppState>,
    catalog_id: String,
) -> CmdResult<McpOverview> {
    let entry = match &state.mcp.catalog {
        Ok(c) => c
            .get(&catalog_id)
            .cloned()
            .ok_or_else(|| CommandError::invalid("Servidor fora do catálogo."))?,
        Err(e) => return Err(CommandError::new("mcp", e.clone())),
    };
    if state.mcp.servers().iter().any(|s| s.id == entry.id) {
        return Err(CommandError::invalid("Este servidor já foi adicionado."));
    }
    let mut values = BTreeMap::new();
    for p in &entry.params {
        let Some(path) = pick(&app, p.kind, &p.extensions).await? else {
            return Ok(overview(&state));
        };
        values.insert(p.key.clone(), path);
    }
    let cfg = ServerConfig::from_catalog(&entry, values);
    cfg.validate().map_err(mcp_err)?;
    add(&state, cfg.clone())?;
    // A server waiting for a token starts after the token is saved.
    if entry.secrets.is_empty() {
        spawn_start(&app, cfg.id);
    }
    Ok(overview(&state))
}

async fn pick(
    app: &AppHandle,
    kind: ParamKind,
    extensions: &[String],
) -> CmdResult<Option<String>> {
    let path = match kind {
        ParamKind::Folder => crate::dialogs::pick_folder(app).await?,
        ParamKind::File => {
            let ext: Vec<&str> = extensions.iter().map(String::as_str).collect();
            crate::dialogs::pick_file(app, "Arquivo", &ext).await?
        }
    };
    Ok(path.map(|p| p.display().to_string()))
}

fn add(state: &AppState, cfg: ServerConfig) -> CmdResult<()> {
    let mut all = state
        .mcp
        .servers
        .lock()
        .map_err(|_| CommandError::internal("mcp lock poisoned"))?;
    if all.iter().any(|s| s.id == cfg.id) {
        return Err(CommandError::invalid(
            "Já existe um servidor com esse nome.",
        ));
    }
    all.push(cfg);
    state.mcp.store.save(&all).map_err(mcp_err)?;
    let snapshot = all.clone();
    drop(all);
    apply_to_engine(state, &snapshot);
    Ok(())
}

/// A server added by hand ("para quem sabe o que está fazendo").
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualServer {
    pub name: String,
    /// `npm`, `pypi`, `http` or `exe`.
    pub kind: String,
    #[serde(default)]
    pub package: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub bin: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: String,
    /// Bearer token (HTTP) or env variable name that receives a token.
    #[serde(default)]
    pub token_env: String,
}

fn slug(name: &str) -> String {
    let s: String = buro_capability_router::normalize(name)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let mut s: String = s.chars().take(20).collect();
    while s.ends_with('-') {
        s.pop();
    }
    if s.is_empty() {
        "servidor".into()
    } else {
        s
    }
}

#[tauri::command]
pub async fn mcp_add_manual(
    app: AppHandle,
    state: State<'_, AppState>,
    server: ManualServer,
) -> CmdResult<McpOverview> {
    let name = server.name.trim().to_string();
    let mut id = slug(&name);
    let existing = state.mcp.servers();
    let mut n = 2;
    while existing.iter().any(|s| s.id == id)
        || state
            .mcp
            .catalog
            .as_ref()
            .is_ok_and(|c| c.get(&id).is_some())
    {
        id = format!("{}-{n}", slug(&name));
        n += 1;
    }
    let args: Vec<String> = server
        .args
        .iter()
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect();
    if args.iter().any(|a| a.contains('{')) {
        return Err(CommandError::invalid(
            "Os argumentos não podem ter chaves { }.",
        ));
    }
    let launch = match server.kind.as_str() {
        "npm" => Launch::Npm {
            package: server.package.trim().into(),
            version: server.version.trim().into(),
            bin: if server.bin.trim().is_empty() {
                server
                    .package
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            } else {
                server.bin.trim().into()
            },
            args,
        },
        "pypi" => Launch::Pypi {
            package: server.package.trim().into(),
            version: server.version.trim().into(),
            bin: if server.bin.trim().is_empty() {
                server.package.trim().into()
            } else {
                server.bin.trim().into()
            },
            args,
            python: "3.12".into(),
            // Dependencies as they are today, every time it is installed.
            exclude_newer: chrono::Utc::now().format("%Y-%m-%dT00:00:00Z").to_string(),
        },
        "http" => Launch::Http {
            url: server.url.trim().into(),
        },
        "exe" => {
            let Some(path) = crate::dialogs::pick_file(&app, "Programa", &[]).await? else {
                return Ok(overview(&state));
            };
            Launch::Exe {
                path: path.display().to_string(),
                args,
            }
        }
        _ => return Err(CommandError::invalid("Tipo de servidor inválido.")),
    };
    let needs_internet = launch.is_http();
    let token_env = server.token_env.trim();
    let secrets = if launch.is_http() {
        vec![buro_mcp::SecretSpec {
            key: "token".into(),
            label: "Token de acesso (opcional)".into(),
            help_url: String::new(),
            target: buro_mcp::SecretTarget::Bearer,
        }]
    } else if !token_env.is_empty() {
        if !token_env
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        {
            return Err(CommandError::invalid(
                "O nome da variável do token deve ter só letras maiúsculas, números e _.",
            ));
        }
        vec![buro_mcp::SecretSpec {
            key: "token".into(),
            label: format!("Token ({token_env})"),
            help_url: String::new(),
            target: buro_mcp::SecretTarget::Env {
                name: token_env.into(),
            },
        }]
    } else {
        Vec::new()
    };
    let cfg = ServerConfig {
        id: id.clone(),
        name,
        description: "Adicionado manualmente".into(),
        catalog_id: None,
        launch,
        params: Vec::new(),
        values: BTreeMap::new(),
        secrets,
        // Manual servers: the internet only when they are remote. A local
        // server that reaches the internet on its own is the person's call.
        needs_internet,
        keywords: Vec::new(),
        enabled: true,
        allow_reads: false,
        tools: BTreeMap::new(),
    };
    cfg.validate().map_err(mcp_err)?;
    add(&state, cfg)?;
    let _ = state.store().map(|st| {
        st.audit(
            "user",
            "mcp.add_manual",
            Some(&format!("mcp:{id}")),
            "allowed",
            None,
        )
    });
    if needs_internet || server.token_env.trim().is_empty() {
        spawn_start(&app, id);
    }
    Ok(overview(&state))
}

/// Starts (installs first if needed) in the background.
#[tauri::command]
pub fn mcp_start(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<McpOverview> {
    state.mcp.get(&id)?;
    state.mcp.forget_retries(&id);
    spawn_start(&app, id);
    Ok(overview(&state))
}

#[tauri::command]
pub async fn mcp_stop(state: State<'_, AppState>, id: String) -> CmdResult<McpOverview> {
    state.mcp.host.stop(&id).await;
    Ok(overview(&state))
}

#[tauri::command]
pub async fn mcp_set_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> CmdResult<McpOverview> {
    state.mcp.update(&state, &id, |s| {
        s.enabled = enabled;
        Ok(())
    })?;
    if enabled {
        state.mcp.forget_retries(&id);
        spawn_start(&app, id);
    } else {
        state.mcp.host.stop(&id).await;
    }
    Ok(overview(&state))
}

/// "Liberar leituras": tools that only read run without asking.
#[tauri::command]
pub fn mcp_set_allow_reads(
    state: State<'_, AppState>,
    id: String,
    allow: bool,
) -> CmdResult<McpOverview> {
    state.mcp.update(&state, &id, |s| {
        s.allow_reads = allow;
        Ok(())
    })?;
    let _ = state.store().map(|st| {
        st.audit(
            "user",
            "mcp.allow_reads",
            Some(&format!("mcp:{id}")),
            if allow { "allowed" } else { "revoked" },
            None,
        )
    });
    Ok(overview(&state))
}

#[tauri::command]
pub fn mcp_set_tool_policy(
    state: State<'_, AppState>,
    id: String,
    tool: String,
    policy: ToolPolicy,
) -> CmdResult<McpOverview> {
    state.mcp.update(&state, &id, |s| {
        s.set_policy(&tool, policy).map_err(mcp_err)
    })?;
    let _ = state.store().map(|st| {
        st.audit(
            "user",
            "mcp.tool_policy",
            Some(&format!("mcp:{id}/{tool}")),
            match policy {
                ToolPolicy::Ask => "ask",
                ToolPolicy::Allow => "allowed",
                ToolPolicy::Off => "blocked",
            },
            None,
        )
    });
    Ok(overview(&state))
}

/// Saves a token in the system vault and (re)starts the server.
#[tauri::command]
pub fn mcp_set_secret(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    key: String,
    value: String,
) -> CmdResult<McpOverview> {
    let cfg = state.mcp.get(&id)?;
    if !cfg.secrets.iter().any(|s| s.key == key) {
        return Err(CommandError::invalid("Campo desconhecido."));
    }
    let value = value.trim();
    if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
        return Err(CommandError::invalid("Token inválido."));
    }
    crate::secrets::set(&secret_name(&id, &key), value)?;
    if cfg.enabled {
        state.mcp.forget_retries(&id);
        spawn_start(&app, id);
    }
    Ok(overview(&state))
}

#[tauri::command]
pub async fn mcp_remove(state: State<'_, AppState>, id: String) -> CmdResult<McpOverview> {
    let cfg = state.mcp.get(&id)?;
    state.mcp.host.uninstall(&id).await.map_err(mcp_err)?;
    for s in &cfg.secrets {
        let _ = crate::secrets::delete(&secret_name(&id, &s.key));
    }
    if cfg.can_login() {
        if let Err(e) = crate::mcp_login::forget(&id) {
            tracing::warn!(server = %id, error = %e.message, "could not delete the MCP login");
        }
    }
    {
        let mut all = state
            .mcp
            .servers
            .lock()
            .map_err(|_| CommandError::internal("mcp lock poisoned"))?;
        all.retain(|s| s.id != id);
        state.mcp.store.save(&all).map_err(mcp_err)?;
        let snapshot = all.clone();
        drop(all);
        apply_to_engine(&state, &snapshot);
    }
    let _ = state.store().map(|st| {
        st.audit(
            "user",
            "mcp.remove",
            Some(&format!("mcp:{id}")),
            "allowed",
            None,
        )
    });
    Ok(overview(&state))
}

// ------------------------------------------------------------- phone

/// What the phone shows: the servers and whether they are connected.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub state: ServerState,
    pub message: Option<String>,
    pub needs_internet: bool,
    pub tools: Vec<McpToolView>,
}

pub fn summaries(state: &AppState) -> Vec<McpServerSummary> {
    state
        .mcp
        .servers()
        .into_iter()
        .map(|s| {
            let st = state.mcp.host.status(&s.id);
            McpServerSummary {
                id: s.id.clone(),
                name: s.name.clone(),
                description: s.description.clone(),
                enabled: s.enabled,
                state: st.state,
                message: st.message,
                needs_internet: s.needs_internet,
                tools: view(&state.mcp, &s).tools,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slug("Meu Servidor Ótimo!"), "meu-servidor-otimo");
        assert_eq!(slug("!!!"), "servidor");
        assert!(slug(&"a".repeat(80)).len() <= 20);
        assert!(buro_mcp::config::valid_id(&slug(
            "Banco de dados (empresa) 2"
        )));
    }

    fn server(id: &str, values: &[(&str, &str)]) -> ServerConfig {
        let catalog = Catalog::bundled().expect("bundled catalog");
        let entry = catalog.get(id).expect("catalog entry");
        ServerConfig::from_catalog(
            entry,
            values
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
    }

    fn tool(server_id: &str, name: &str) -> buro_agent::ToolInfo {
        buro_agent::ToolInfo {
            name: buro_mcp::tool::exposed_name(server_id, name),
            description: String::new(),
            group: format!("mcp:{server_id}"),
            source: buro_agent::ToolSource::Mcp {
                server_id: server_id.into(),
                server_name: server_id.into(),
            },
        }
    }

    fn builtin(name: &str) -> buro_agent::ToolInfo {
        buro_agent::ToolInfo {
            name: name.into(),
            description: String::new(),
            group: "fs".into(),
            source: buro_agent::ToolSource::BuiltIn,
        }
    }

    #[test]
    fn prompt_names_only_servers_whose_tools_are_offered() {
        let servers = vec![
            server("time", &[]),
            server("github", &[]),
            server("sqlite", &[("database", "C:\\dados\\loja.db")]),
        ];
        // Enabled servers but none running: nothing is announced.
        let none = section_for(&servers, &[builtin("fs_read")], &[]);
        assert_eq!(none, "");
        // Only the time server's tools are offered.
        let time = section_for(
            &servers,
            &[builtin("fs_read"), tool("time", "get_current_time")],
            &[],
        );
        assert!(time.contains("mcp_time_"), "{time}");
        assert!(!time.contains("mcp_github_") && !time.contains("mcp_sqlite_"));
        // No database tool: no SQL rule.
        assert!(!time.contains("SQL"));
        // A database tool on offer: its file (forward slashes) and the SQL rule.
        let db = section_for(&servers, &[tool("sqlite", "read_query")], &[]);
        assert!(db.contains("mcp_sqlite_") && db.contains("C:/dados/loja.db"));
        assert!(db.contains("SQL"));
        assert!(!db.contains("mcp_time_"));
    }

    #[test]
    fn disabled_servers_are_never_announced() {
        let mut s = server("time", &[]);
        s.enabled = false;
        assert_eq!(
            section_for(&[s], &[tool("time", "get_current_time")], &[]),
            ""
        );
    }

    #[test]
    fn a_failed_server_is_named_as_unavailable_without_tools() {
        let servers = vec![server("time", &[]), server("sqlite", &[])];
        let failed = vec!["time".to_string()];
        let only_down = section_for(&servers, &[builtin("fs_read")], &failed);
        assert!(only_down.contains("com erro"), "{only_down}");
        assert!(!only_down.contains("mcp_"), "{only_down}");
        // Next to a server that runs: that one keeps its tools.
        let both = section_for(&servers, &[tool("sqlite", "read_query")], &failed);
        assert!(
            both.contains("mcp_sqlite_") && both.contains("com erro"),
            "{both}"
        );
        assert!(!both.contains("mcp_time_"), "{both}");
        // Disabled: not named at all.
        let mut off = server("time", &[]);
        off.enabled = false;
        assert_eq!(section_for(&[off], &[], &failed), "");
    }

    /// A server that failed is only ever retried in the background, so it
    /// never delays a request; one that only stopped is started and waited
    /// for; nothing starts without its token or the internet it needs.
    #[test]
    fn start_decision_never_waits_on_a_failed_server() {
        use ServerState::*;
        for installed in [true, false] {
            for alive in [true, false] {
                assert_eq!(
                    start_now(Failed, alive, installed, true, true),
                    StartNow::Background
                );
                assert_eq!(
                    start_now(Failed, alive, installed, true, false),
                    StartNow::No
                );
                for due in [true, false] {
                    // Never waited for.
                    assert_ne!(
                        start_now(Failed, alive, installed, true, due),
                        StartNow::Wait
                    );
                    for st in [Stopped, Installing, Starting, Running, Failed] {
                        // No token, or no internet for a remote server.
                        assert_eq!(start_now(st, alive, installed, false, due), StartNow::No);
                        // Not installed: never an install on the request's path.
                        if !installed {
                            assert_ne!(start_now(st, alive, false, true, due), StartNow::Wait);
                        }
                    }
                }
            }
        }
        // Stopped and installed: started now (quick), not an install.
        assert_eq!(start_now(Stopped, false, true, true, false), StartNow::Wait);
        assert_eq!(start_now(Stopped, false, false, true, false), StartNow::No);
        // A process that ended under a Running state is restarted.
        assert_eq!(start_now(Running, false, true, true, false), StartNow::Wait);
        assert_eq!(start_now(Running, true, true, true, false), StartNow::No);
        // Installing or connecting: left alone.
        assert_eq!(
            start_now(Installing, false, false, true, true),
            StartNow::No
        );
        assert_eq!(start_now(Starting, false, true, true, true), StartNow::No);
    }

    #[test]
    fn a_failed_server_is_retried_after_5_15_and_45_minutes() {
        let t0 = std::time::Instant::now();
        let min = std::time::Duration::from_secs(60);
        // The failure starts the clock: not tried again on the next request.
        let failed = after_failure(None, t0);
        assert_eq!(failed.tries, 0);
        assert!(!retry_due(Some(failed), t0));
        assert!(!retry_due(Some(failed), t0 + min * 4));
        assert!(retry_due(Some(failed), t0 + min * 5));
        // First try at +5 min; its failure keeps the record.
        let t1 = t0 + min * 5;
        let first = next_retry(Some(failed), t1);
        assert_eq!(first.tries, 1);
        assert_eq!(after_failure(Some(first), t1 + min), first);
        assert!(!retry_due(Some(first), t1 + min * 14));
        assert!(retry_due(Some(first), t1 + min * 15));
        let t2 = t1 + min * 15;
        let second = next_retry(Some(first), t2);
        assert!(!retry_due(Some(second), t2 + min * 44));
        assert!(retry_due(Some(second), t2 + min * 45));
        let t3 = t2 + min * 45;
        let third = next_retry(Some(second), t3);
        assert_eq!(third.tries, MAX_AUTO_RETRIES);
        // The third try was the last one.
        assert!(!retry_due(Some(third), t3 + min * 1000));
    }

    /// A failure that keeps happening (the install that cannot finish) is
    /// not tried again forever: after the cap, only the person restarts it.
    #[test]
    fn automatic_retries_stop_after_the_cap() {
        let now = std::time::Instant::now();
        let mut r = Some(after_failure(None, now));
        for _ in 0..MAX_AUTO_RETRIES {
            r = Some(next_retry(r, now));
        }
        let day = std::time::Duration::from_secs(24 * 3600);
        assert!(!retry_due(r, now + day * 30));
        // A server that started in between and failed again keeps its count
        // (a failure never resets it).
        assert_eq!(Some(after_failure(r, now + day)), r);
        // Forgotten (the person starts it): due again after the wait.
        let fresh = after_failure(None, now);
        assert!(retry_due(Some(fresh), now + RETRY_FAILED_EVERY));
    }
}
