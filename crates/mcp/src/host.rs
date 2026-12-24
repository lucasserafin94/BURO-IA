//! Starts MCP servers and talks to them with the official Rust SDK (`rmcp`).
//!
//! - stdio servers are child processes with no console window, a short
//!   environment allowlist and, on Windows, their own job object with
//!   "kill on close": when BURO exits (even killed by the Task Manager) the
//!   server and everything it started die with it.
//! - HTTP servers only connect while BURO's internet is on; the bearer
//!   token or the login comes from the system vault through
//!   [`StartOptions`].
//! - Every call has a timeout and stops when the agent is cancelled.

use crate::catalog::{fill_args, Launch, SecretTarget};
use crate::config::ServerConfig;
use crate::login::{asks_to_sign_in, signed_client, LoginStore};
use crate::runtime::{python_link_failed, RuntimeKind, Runtimes};
use crate::{McpError, McpResult};
use rmcp::model::{CallToolRequestParams, CallToolResult, Tool as ToolDef};
use rmcp::service::RunningService;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use rmcp::{RoleClient, ServiceExt};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncBufReadExt;
use tokio_util::sync::CancellationToken;

/// Handshake and tool listing.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// Installing a package (first time: also the Python `uv` downloads).
const INSTALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
pub const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const STDERR_TAIL: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ServerState {
    Stopped,
    Installing,
    Starting,
    Running,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub state: ServerState,
    /// Error or progress line, in plain words.
    pub message: Option<String>,
    pub tools: usize,
    /// It answered that the person must sign in.
    pub needs_login: bool,
}

impl Default for ServerStatus {
    fn default() -> Self {
        Self {
            state: ServerState::Stopped,
            message: None,
            tools: 0,
            needs_login: false,
        }
    }
}

/// What the app passes when starting a server.
#[derive(Debug, Clone, Default)]
pub struct StartOptions {
    /// Values of the server's secrets (by `SecretSpec::key`), read from the
    /// system vault by the app. Never logged.
    pub secrets: HashMap<String, String>,
    /// Where the login by the browser is kept, for servers that have one.
    pub login: Option<LoginStore>,
    pub internet_on: bool,
}

struct Connection {
    service: RunningService<RoleClient, ()>,
    tools: Vec<ToolDef>,
    /// The person can sign in to it by the browser.
    can_login: bool,
}

pub struct McpHost {
    runtimes: Runtimes,
    conns: tokio::sync::RwLock<HashMap<String, Arc<Connection>>>,
    status: Mutex<HashMap<String, ServerStatus>>,
    stderr: Arc<Mutex<HashMap<String, String>>>,
    /// One start/stop/install at a time.
    lifecycle: tokio::sync::Mutex<()>,
}

impl McpHost {
    /// `root` is `<data>/mcp`.
    pub fn new(root: PathBuf) -> Self {
        Self {
            runtimes: Runtimes::new(root),
            conns: tokio::sync::RwLock::new(HashMap::new()),
            status: Mutex::new(HashMap::new()),
            stderr: Arc::new(Mutex::new(HashMap::new())),
            lifecycle: tokio::sync::Mutex::new(()),
        }
    }

    pub fn runtimes(&self) -> &Runtimes {
        &self.runtimes
    }

    pub fn status(&self, id: &str) -> ServerStatus {
        self.status
            .lock()
            .ok()
            .and_then(|s| s.get(id).cloned())
            .unwrap_or_default()
    }

    fn set_status(&self, id: &str, state: ServerState, message: Option<String>, tools: usize) {
        if let Ok(mut s) = self.status.lock() {
            s.insert(
                id.to_string(),
                ServerStatus {
                    state,
                    message,
                    tools,
                    needs_login: false,
                },
            );
        }
    }

    /// Marks a server the person must sign in to.
    fn set_needs_login(&self, id: &str) {
        self.set_status(
            id,
            ServerState::Failed,
            Some(McpError::LoginNeeded.to_string()),
            0,
        );
        if let Ok(mut s) = self.status.lock() {
            if let Some(s) = s.get_mut(id) {
                s.needs_login = true;
            }
        }
    }

    /// Shows "Conectando…" from the moment a start is asked for, before the
    /// task that does it runs.
    pub fn mark_starting(&self, id: &str) {
        self.set_status(id, ServerState::Starting, None, 0);
    }

    /// A start that ended without reaching the server.
    pub fn mark_failed(&self, id: &str, message: String) {
        self.set_status(id, ServerState::Failed, Some(message), 0);
    }

    fn server_dir(&self, id: &str) -> PathBuf {
        self.runtimes.root().join("servers").join(id)
    }

    /// Whether the package is in BURO's folder (HTTP and programs need no
    /// install).
    pub fn is_installed(&self, cfg: &ServerConfig) -> bool {
        match &cfg.launch {
            Launch::Npm {
                package, version, ..
            } => {
                self.runtimes.binary(RuntimeKind::Bun).is_some()
                    && npm_installed_version(&self.server_dir(&cfg.id), package).as_deref()
                        == Some(version.as_str())
            }
            Launch::Pypi { .. } => {
                let dir = self.server_dir(&cfg.id);
                std::fs::read_to_string(dir.join("installed.txt")).ok()
                    == Some(pypi_marker(&cfg.launch))
                    && venv_bin(&dir, "python").is_file()
            }
            Launch::Http { .. } | Launch::Exe { .. } => true,
        }
    }

    /// Downloads the runtime and installs the pinned package.
    pub async fn install(&self, cfg: &ServerConfig, cancel: &CancellationToken) -> McpResult<()> {
        let _guard = self.lifecycle.lock().await;
        if self.is_installed(cfg) {
            return Ok(());
        }
        self.set_status(&cfg.id, ServerState::Installing, None, 0);
        let res = self.install_inner(cfg, cancel).await;
        match &res {
            Ok(()) => self.set_status(&cfg.id, ServerState::Stopped, None, 0),
            Err(e) => self.set_status(&cfg.id, ServerState::Failed, Some(e.to_string()), 0),
        }
        res
    }

    async fn install_inner(&self, cfg: &ServerConfig, cancel: &CancellationToken) -> McpResult<()> {
        let dir = self.server_dir(&cfg.id);
        std::fs::create_dir_all(&dir)?;
        let progress = |kind: RuntimeKind| {
            let id = cfg.id.clone();
            move |done: u64, total: u64| {
                if let Some(pct) = (done * 100).checked_div(total) {
                    self.set_status(
                        &id,
                        ServerState::Installing,
                        Some(format!("Baixando {} ({pct}%)", kind.label())),
                        0,
                    );
                }
            }
        };
        match &cfg.launch {
            Launch::Npm {
                package, version, ..
            } => {
                let bun = self
                    .runtimes
                    .ensure(RuntimeKind::Bun, &progress(RuntimeKind::Bun), cancel)
                    .await?;
                self.set_status(
                    &cfg.id,
                    ServerState::Installing,
                    Some(format!("Instalando {package}@{version}")),
                    0,
                );
                std::fs::write(
                    dir.join("package.json"),
                    serde_json::to_vec_pretty(&serde_json::json!({
                        "name": format!("buro-mcp-{}", cfg.id),
                        "private": true
                    }))?,
                )?;
                // Dependencies' install scripts do not run (bun's default).
                run_to_end(
                    &bun,
                    &[
                        "add".into(),
                        "--exact".into(),
                        "--no-progress".into(),
                        format!("{package}@{version}"),
                    ],
                    &dir,
                    &self.runtimes.env(),
                    cancel,
                )
                .await?;
                if npm_installed_version(&dir, package).as_deref() != Some(version.as_str()) {
                    return Err(McpError::Install(format!(
                        "{package}@{version} não ficou instalado"
                    )));
                }
            }
            Launch::Pypi {
                package,
                version,
                python,
                exclude_newer,
                ..
            } => {
                let uv = self
                    .runtimes
                    .ensure(RuntimeKind::Uv, &progress(RuntimeKind::Uv), cancel)
                    .await?;
                self.set_status(
                    &cfg.id,
                    ServerState::Installing,
                    Some(format!("Preparando Python {python} e {package}=={version}")),
                    0,
                );
                // The folders exist first, so each goes to `uv` as the
                // disk has it.
                self.runtimes.prepare_dirs()?;
                let mut env = self.runtimes.env();
                // A fresh venv: an old one could keep newer dependencies.
                let venv = dir.join("venv");
                let _ = std::fs::remove_file(dir.join("installed.txt"));
                if venv.exists() {
                    std::fs::remove_dir_all(&venv)?;
                }
                let args = venv_args(python, &venv);
                let mut made = run_to_end(&uv, &args, &dir, &env, cancel).await;
                // The version link could not be made (the Python itself is
                // in place by then): broken links removed (the link only),
                // the folders resolved again now that everything exists, and
                // one more try asking for the exact version installed, which
                // needs no version link at all.
                if let Err(McpError::Install(msg)) = &made {
                    if python_link_failed(msg) {
                        self.runtimes.remove_stale_python_links();
                        if venv.exists() {
                            std::fs::remove_dir_all(&venv)?;
                        }
                        env = self.runtimes.env();
                        let exact = self.runtimes.installed_python(python);
                        let retry = venv_args(exact.as_deref().unwrap_or(python), &venv);
                        tracing::info!(
                            exact = exact.is_some(),
                            "Python version link failed; trying the venv again"
                        );
                        made = run_to_end(&uv, &retry, &dir, &env, cancel).await;
                    }
                }
                made.map_err(|e| python_error(e, python))?;
                let mut args = vec![
                    "pip".into(),
                    "install".into(),
                    "--python".into(),
                    venv_bin(&dir, "python").display().to_string(),
                ];
                if !exclude_newer.is_empty() {
                    args.push("--exclude-newer".into());
                    args.push(exclude_newer.clone());
                }
                args.push(format!("{package}=={version}"));
                run_to_end(&uv, &args, &dir, &env, cancel).await?;
                std::fs::write(dir.join("installed.txt"), pypi_marker(&cfg.launch))?;
            }
            Launch::Http { .. } | Launch::Exe { .. } => {}
        }
        Ok(())
    }

    /// Removes the installed package (not the shared runtimes).
    pub async fn uninstall(&self, id: &str) -> McpResult<()> {
        self.stop(id).await;
        let _guard = self.lifecycle.lock().await;
        let dir = self.server_dir(id);
        if dir.exists() {
            std::fs::remove_dir_all(dir)?;
        }
        if let Ok(mut s) = self.status.lock() {
            s.remove(id);
        }
        Ok(())
    }

    /// Starts (or restarts) a server and returns its tools.
    pub async fn start(&self, cfg: &ServerConfig, opts: StartOptions) -> McpResult<Vec<ToolDef>> {
        self.stop(&cfg.id).await;
        let _guard = self.lifecycle.lock().await;
        self.set_status(&cfg.id, ServerState::Starting, None, 0);
        let res = self.start_inner(cfg, &opts).await;
        match &res {
            Ok(tools) => self.set_status(&cfg.id, ServerState::Running, None, tools.len()),
            Err(McpError::LoginNeeded) => self.set_needs_login(&cfg.id),
            Err(e) => {
                let tail = self.stderr_tail(&cfg.id);
                let msg = if tail.is_empty() {
                    e.to_string()
                } else {
                    format!("{e} — {tail}")
                };
                self.set_status(&cfg.id, ServerState::Failed, Some(msg), 0);
            }
        }
        res
    }

    async fn start_inner(
        &self,
        cfg: &ServerConfig,
        opts: &StartOptions,
    ) -> McpResult<Vec<ToolDef>> {
        cfg.validate()?;
        if cfg.needs_internet && !opts.internet_on {
            return Err(McpError::InternetOff);
        }
        for s in cfg.secrets.iter().filter(|s| !s.is_optional()) {
            if opts.secrets.get(&s.key).is_none_or(|v| v.trim().is_empty()) {
                return Err(McpError::MissingSecret(s.label.clone()));
            }
        }
        if !self.is_installed(cfg) {
            return Err(McpError::Start("o servidor ainda não foi instalado".into()));
        }
        let service = match &cfg.launch {
            Launch::Http { url } => {
                if !opts.internet_on {
                    return Err(McpError::InternetOff);
                }
                let token = cfg
                    .secrets
                    .iter()
                    .find(|s| s.target == SecretTarget::Bearer)
                    .and_then(|s| opts.secrets.get(&s.key))
                    .map(|t| t.trim())
                    .filter(|t| !t.is_empty());
                let mut config = StreamableHttpClientTransportConfig::with_uri(url.as_str());
                // The login, when there is one; otherwise the token.
                let signed = match opts.login.clone().filter(|_| cfg.can_login()) {
                    Some(store) => signed_client(url, store)
                        .await
                        .map_err(|e| McpError::Start(e.to_string()))?,
                    None => None,
                };
                let started = match signed {
                    Some(client) => {
                        let t = StreamableHttpClientTransport::with_client(client, config);
                        timed(START_TIMEOUT, ().serve(t)).await?
                    }
                    None => {
                        if let Some(t) = token {
                            config = config.auth_header(t.to_string());
                        }
                        let t = StreamableHttpClientTransport::from_config(config);
                        timed(START_TIMEOUT, ().serve(t)).await?
                    }
                };
                started.map_err(|e| {
                    if !e.is_authorization_required() {
                        McpError::Start(e.to_string())
                    } else if cfg.can_login() {
                        McpError::LoginNeeded
                    } else {
                        McpError::Start("o servidor recusou o token".into())
                    }
                })?
            }
            _ => {
                let (program, args) = self.command_line(cfg)?;
                let mut env = self.runtimes.env();
                for s in &cfg.secrets {
                    if let (SecretTarget::Env { name }, Some(v)) =
                        (&s.target, opts.secrets.get(&s.key))
                    {
                        env.push((name.clone(), v.trim().to_string()));
                    }
                }
                let cwd = self.server_dir(&cfg.id);
                std::fs::create_dir_all(&cwd)?;
                let cmd = wrapped_command(&program, &args, &cwd, &env);
                let (transport, stderr) = TokioChildProcess::builder(cmd)
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .map_err(|e| McpError::Start(format!("{}: {e}", program.display())))?;
                if let Some(err) = stderr {
                    self.keep_stderr(&cfg.id, err);
                }
                timed(START_TIMEOUT, ().serve(transport))
                    .await?
                    .map_err(|e| McpError::Start(e.to_string()))?
            }
        };
        let tools = timed(START_TIMEOUT, service.peer().list_all_tools())
            .await?
            .map_err(|e| McpError::Start(e.to_string()))?;
        self.conns.write().await.insert(
            cfg.id.clone(),
            Arc::new(Connection {
                service,
                tools: tools.clone(),
                can_login: cfg.can_login(),
            }),
        );
        Ok(tools)
    }

    /// Program and arguments of a stdio server.
    fn command_line(&self, cfg: &ServerConfig) -> McpResult<(PathBuf, Vec<String>)> {
        let args = fill_args(cfg.launch.args(), &cfg.values)?;
        let dir = self.server_dir(&cfg.id);
        match &cfg.launch {
            Launch::Npm { package, bin, .. } => {
                let bun = self
                    .runtimes
                    .binary(RuntimeKind::Bun)
                    .ok_or_else(|| McpError::Start("bun não instalado".into()))?;
                let script = npm_bin_script(&dir, package, bin)?;
                let mut all = vec![script.display().to_string()];
                all.extend(args);
                Ok((bun, all))
            }
            Launch::Pypi { bin, .. } => {
                let exe = venv_bin(&dir, bin);
                if !exe.is_file() {
                    return Err(McpError::Start(format!("{bin} não encontrado no venv")));
                }
                Ok((exe, args))
            }
            Launch::Exe { path, .. } => Ok((PathBuf::from(path), args)),
            Launch::Http { .. } => Err(McpError::Invalid("servidor HTTP".into())),
        }
    }

    /// Keeps the last lines of the server's stderr, in memory only (for
    /// error messages; never logged: it may contain private data).
    fn keep_stderr(&self, id: &str, stderr: tokio::process::ChildStderr) {
        let store = self.stderr.clone();
        let id = id.to_string();
        if let Ok(mut s) = store.lock() {
            s.insert(id.clone(), String::new());
        }
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(mut s) = store.lock() {
                    let t = s.entry(id.clone()).or_default();
                    t.push_str(&line);
                    t.push('\n');
                    if t.len() > STDERR_TAIL {
                        let cut = t.len() - STDERR_TAIL;
                        let cut = (cut..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(0);
                        t.drain(..cut);
                    }
                }
            }
        });
    }

    fn stderr_tail(&self, id: &str) -> String {
        let t = self
            .stderr
            .lock()
            .ok()
            .and_then(|s| s.get(id).cloned())
            .unwrap_or_default();
        let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty()).collect();
        lines[lines.len().saturating_sub(3)..].join(" | ")
    }

    pub async fn stop(&self, id: &str) {
        let conn = self.conns.write().await.remove(id);
        if let Some(c) = conn {
            match Arc::try_unwrap(c) {
                Ok(c) => {
                    let _ = c.service.cancel().await;
                }
                // A call is in flight: dropping the last handle ends it.
                Err(c) => c.service.cancellation_token().cancel(),
            }
        }
        if self.status(id).state != ServerState::Failed {
            self.set_status(id, ServerState::Stopped, None, 0);
        }
    }

    pub async fn stop_all(&self) {
        let ids: Vec<String> = self.conns.read().await.keys().cloned().collect();
        for id in ids {
            self.stop(&id).await;
        }
    }

    pub async fn is_running(&self, id: &str) -> bool {
        self.conns
            .read()
            .await
            .get(id)
            .is_some_and(|c| !c.service.is_closed())
    }

    /// Tools of a connected server.
    pub async fn tools(&self, id: &str) -> Option<Vec<ToolDef>> {
        self.conns.read().await.get(id).map(|c| c.tools.clone())
    }

    /// Calls a tool. `args` must be a JSON object.
    pub async fn call(
        &self,
        id: &str,
        tool: &str,
        args: &serde_json::Value,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> McpResult<CallToolResult> {
        let conn = self
            .conns
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| McpError::NotRunning(id.to_string()))?;
        if conn.service.is_closed() {
            return Err(McpError::NotRunning(id.to_string()));
        }
        let mut params = CallToolRequestParams::new(tool.to_string());
        match args {
            serde_json::Value::Object(map) => params = params.with_arguments(map.clone()),
            serde_json::Value::Null => {}
            _ => {
                return Err(McpError::Invalid(
                    "os argumentos devem ser um objeto".into(),
                ))
            }
        }
        tokio::select! {
            _ = cancel.cancelled() => Err(McpError::Cancelled),
            r = tokio::time::timeout(timeout, conn.service.peer().call_tool(params)) => match r {
                Err(_) => Err(McpError::Timeout),
                Ok(Err(e)) if conn.can_login && asks_to_sign_in(&e) => {
                    // The login ended (revoked, or it could not be renewed).
                    self.conns.write().await.remove(id);
                    conn.service.cancellation_token().cancel();
                    self.set_needs_login(id);
                    Err(McpError::LoginNeeded)
                }
                Ok(Err(e)) => Err(McpError::Call(e.to_string())),
                Ok(Ok(res)) => Ok(res),
            },
        }
    }

    /// Connects over an already-open transport (tests, in-process servers).
    pub async fn connect<T, E, A>(&self, id: &str, transport: T) -> McpResult<Vec<ToolDef>>
    where
        T: rmcp::transport::IntoTransport<RoleClient, E, A>,
        E: std::error::Error + Send + Sync + 'static,
    {
        let service = ().serve(transport).await.map_err(|e| McpError::Start(e.to_string()))?;
        let tools = service
            .peer()
            .list_all_tools()
            .await
            .map_err(|e| McpError::Start(e.to_string()))?;
        self.conns.write().await.insert(
            id.to_string(),
            Arc::new(Connection {
                service,
                tools: tools.clone(),
                can_login: false,
            }),
        );
        self.set_status(id, ServerState::Running, None, tools.len());
        Ok(tools)
    }
}

async fn timed<F: std::future::Future>(d: Duration, f: F) -> McpResult<F::Output> {
    tokio::time::timeout(d, f)
        .await
        .map_err(|_| McpError::Start("o servidor não respondeu a tempo".into()))
}

/// What was installed: a change of version, Python or dependency date
/// means installing again.
fn pypi_marker(launch: &Launch) -> String {
    match launch {
        Launch::Pypi {
            package,
            version,
            python,
            exclude_newer,
            ..
        } => format!("{package}=={version} python {python} deps<={exclude_newer}"),
        _ => String::new(),
    }
}

/// `uv venv --python <version> <venv>`.
fn venv_args(python: &str, venv: &Path) -> Vec<String> {
    vec![
        "venv".into(),
        "--python".into(),
        python.to_string(),
        venv.display().to_string(),
    ]
}

/// A Python that could not be prepared, said plainly; `uv`'s own last
/// lines stay as the detail.
fn python_error(e: McpError, python: &str) -> McpError {
    match e {
        McpError::Install(msg) if python_link_failed(&msg) => McpError::Install(format!(
            "não foi possível preparar o Python {python} na pasta do BURO: o Windows não deixou \
             criar o atalho da versão. Tente instalar de novo; se continuar, abra o BURO pelo \
             menu Iniciar (não por dentro de outro aplicativo). Detalhe: {msg}"
        )),
        other => other,
    }
}

fn venv_bin(server_dir: &Path, name: &str) -> PathBuf {
    let venv = server_dir.join("venv");
    if cfg!(windows) {
        venv.join("Scripts").join(format!("{name}.exe"))
    } else {
        venv.join("bin").join(name)
    }
}

fn npm_package_json(server_dir: &Path, package: &str) -> Option<serde_json::Value> {
    let mut p = server_dir.join("node_modules");
    for part in package.split('/') {
        p.push(part);
    }
    let text = std::fs::read_to_string(p.join("package.json")).ok()?;
    serde_json::from_str(&text).ok()
}

fn npm_installed_version(server_dir: &Path, package: &str) -> Option<String> {
    npm_package_json(server_dir, package)?
        .get("version")?
        .as_str()
        .map(str::to_string)
}

/// The script of the package's `bin`, which must stay inside the package.
fn npm_bin_script(server_dir: &Path, package: &str, bin: &str) -> McpResult<PathBuf> {
    let pj = npm_package_json(server_dir, package)
        .ok_or_else(|| McpError::Start(format!("{package} não está instalado")))?;
    let rel = match pj.get("bin") {
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(serde_json::Value::Object(m)) => m
            .get(bin)
            .or_else(|| (m.len() == 1).then(|| m.values().next()).flatten())
            .and_then(|v| v.as_str())
            .map(str::to_string),
        _ => None,
    }
    .ok_or_else(|| McpError::Start(format!("{package} não tem o comando {bin}")))?;
    if rel.contains("..") || Path::new(&rel).is_absolute() {
        return Err(McpError::Start("caminho do comando inválido".into()));
    }
    let mut p = server_dir.join("node_modules");
    for part in package.split('/') {
        p.push(part);
    }
    Ok(p.join(rel))
}

/// A child process with no window, the given environment only, and its
/// lifetime tied to BURO's.
fn wrapped_command(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
) -> process_wrap::tokio::CommandWrap {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let mut wrap = process_wrap::tokio::CommandWrap::from(cmd);
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        wrap.wrap(process_wrap::tokio::CreationFlags(CREATE_NO_WINDOW));
        wrap.wrap(process_wrap::tokio::JobObject);
    }
    #[cfg(unix)]
    wrap.wrap(process_wrap::tokio::ProcessGroup::leader());
    wrap.wrap(process_wrap::tokio::KillOnDrop);
    wrap
}

/// Runs an install step to the end; on failure, the last lines of its
/// output become the error.
async fn run_to_end(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
    cancel: &CancellationToken,
) -> McpResult<()> {
    let mut wrap = wrapped_command(program, args, cwd, env);
    wrap.command_mut()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = wrap
        .spawn()
        .map_err(|e| McpError::Install(format!("{}: {e}", program.display())))?;
    // Dropping the future on cancel or timeout drops the child, which the
    // job object (or process group) kills with everything it started.
    let output = tokio::select! {
        _ = cancel.cancelled() => return Err(McpError::Cancelled),
        r = tokio::time::timeout(INSTALL_TIMEOUT, Box::into_pin(child.wait_with_output())) => match r {
            Err(_) => return Err(McpError::Install("a instalação demorou demais".into())),
            Ok(o) => o?,
        },
    };
    let status = output.status;
    let out = format!(
        "{}
{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if status.success() {
        Ok(())
    } else {
        let tail: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
        Err(McpError::Install(
            tail[tail.len().saturating_sub(4)..].join(" | "),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn venv_is_made_with_the_pinned_python() {
        let venv = PathBuf::from("srv").join("time").join("venv");
        assert_eq!(
            venv_args("3.12", &venv),
            vec![
                "venv".to_string(),
                "--python".into(),
                "3.12".into(),
                venv.display().to_string()
            ]
        );
    }

    #[test]
    fn a_python_link_failure_is_explained_in_portuguese() {
        let raw = McpError::Install(
            "error: Missing expected target directory for Python minor version link at `x`".into(),
        );
        let msg = python_error(raw, "3.12").to_string();
        assert!(
            msg.contains("não foi possível preparar o Python 3.12"),
            "{msg}"
        );
        assert!(msg.contains("minor version link"), "{msg}");
        // Anything else is left as it was.
        let other = python_error(McpError::Install("No solution found".into()), "3.12");
        assert_eq!(other.to_string(), "falha ao instalar: No solution found");
        assert!(matches!(
            python_error(McpError::Cancelled, "3.12"),
            McpError::Cancelled
        ));
    }
}
