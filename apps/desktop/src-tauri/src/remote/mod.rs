//! BURO Remote host: the phone app talks to this computer through the BURO
//! Relay. The computer connects **outbound** to the relay (no open port),
//! every frame is end-to-end encrypted (Noise XX), and only paired devices
//! are served. Phones send requests; all inference and every action run
//! here, through `orchestrate`, the agent and the PermissionsEngine.
//!
//! - `bus`: chat events → protocol events, numbered per conversation in
//!   `conversation_events` so a phone resumes with `Resume { after_seq }`.
//! - `link`: the relay connection: retries, pings, dead-line detection.
//! - `host`: handshakes, sessions, device commands.
//! - `uploads`: files arriving from phones, finished off the relay loop.

pub(crate) mod audio;
pub mod bus;
mod calls;
mod host;
mod link;
mod push;
mod uploads;

use crate::commands::chat::ChatEvent;
use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_remote_crypto::Identity;
use buro_remote_protocol::pairing::PairingLink;
use buro_remote_protocol::IdempotencyCache;
use bus::{IssuedApproval, TurnMapper};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, State};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub const CONFIG_KEY: &str = "connections.remote";
const IDENTITY_SECRET: &str = "remote-host-identity";
const PAIRING_TTL: Duration = Duration::from_secs(5 * 60);
pub const MAX_DEVICES: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PairedDevice {
    pub device_id: String,
    pub name: String,
    /// Ed25519 (relay identity, approval signatures), base64.
    pub sign_key: String,
    /// Noise static key (X25519), base64.
    pub noise_key: String,
    pub paired_at: String,
    /// Scopes the person turned off for this phone (see `RemoteScope`).
    pub denied_scopes: Vec<String>,
    /// Expo push token, when the phone turned notifications on.
    pub push_token: Option<String>,
}

/// Non-secret state (the host keys are in the credential store).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteConfig {
    pub enabled: bool,
    pub relay_url: String,
    pub devices: Vec<PairedDevice>,
    /// The relay is the one BURO runs itself on the home network ("Usar em
    /// casa"), so phones on the same Wi-Fi need nothing else.
    pub home_relay: bool,
}

/// Ports of the relay BURO runs on the home network, first choice first.
/// Never a random one: paired phones remember the address, so it must stay
/// the same after a restart.
const HOME_RELAY_PORTS: std::ops::RangeInclusive<u16> = 8787..=8796;

/// The embedded relay while it runs: its URL and how to stop it.
struct HomeRelay {
    url: String,
    cancel: CancellationToken,
}

/// Port of a `ws://ip:port` URL.
fn url_port(url: &str) -> Option<u16> {
    url.rsplit(':').next()?.trim_end_matches('/').parse().ok()
}

/// This computer's private IPv4 on the local network: the address of the
/// route to the internet. UDP "connect" sends nothing.
fn lan_ip() -> Option<std::net::Ipv4Addr> {
    let s = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    s.connect(("8.8.8.8", 53)).ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if ip.is_private() => Some(ip),
        _ => None,
    }
}

/// Starts the embedded relay on the local network address and returns its
/// `ws://` URL; one already running there is kept (stopping it frees the port
/// only later, and a new one would land on another). It listens only on that
/// private address, never on all interfaces. `preferred` is the port phones
/// were paired with.
fn start_home_relay(state: &AppState, preferred: Option<u16>) -> CmdResult<String> {
    let ip = lan_ip().ok_or_else(|| {
        CommandError::invalid(
            "Este computador não está numa rede local (Wi-Fi ou cabo). Conecte-se à rede de casa e tente de novo.",
        )
    })?;
    let mut running = lock(&state.remote.home_relay);
    if let Some(r) = running.as_ref() {
        if r.url.starts_with(&format!("ws://{ip}:")) && !r.cancel.is_cancelled() {
            return Ok(r.url.clone());
        }
    }
    if let Some(prev) = running.take() {
        prev.cancel.cancel();
    }
    let listener = preferred
        .into_iter()
        .chain(HOME_RELAY_PORTS)
        .find_map(|p| std::net::TcpListener::bind((ip, p)).ok())
        .ok_or_else(|| {
            CommandError::invalid(
                "As portas 8787 a 8796 deste computador estão ocupadas por outro programa. Feche-o e tente de novo.",
            )
        })?;
    listener
        .set_nonblocking(true)
        .map_err(|e| CommandError::internal(e.to_string()))?;
    let port = listener
        .local_addr()
        .map_err(|e| CommandError::internal(e.to_string()))?
        .port();
    let cancel = CancellationToken::new();
    let url = format!("ws://{ip}:{port}");
    *running = Some(HomeRelay {
        url: url.clone(),
        cancel: cancel.clone(),
    });
    drop(running);
    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(listener) {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(error = %e, "home relay could not start");
                return;
            }
        };
        tokio::select! {
            _ = cancel.cancelled() => {}
            r = buro_relay::serve_on(listener) => {
                if let Err(e) = r {
                    tracing::warn!(error = %e, "home relay stopped");
                }
            }
        }
    });
    tracing::info!(%ip, port, "home relay listening");
    Ok(url)
}

fn stop_home_relay(state: &AppState) {
    if let Some(r) = lock(&state.remote.home_relay).take() {
        r.cancel.cancel();
    }
}

/// A device waiting for the person to confirm the code on this computer.
#[derive(Debug, Clone)]
pub struct PendingPair {
    pub peer: String,
    pub device: PairedDevice,
    pub sas: String,
}

/// Messages to the relay worker.
pub enum HostCmd {
    Broadcast {
        conversation_id: String,
        /// `None`: not an event of the conversation's log.
        seq: Option<u64>,
        message: buro_remote_protocol::Message,
    },
    SendTo {
        peer: String,
        conversation_id: Option<String>,
        message: buro_remote_protocol::Message,
    },
    Kick {
        peer: String,
    },
    PairDecision {
        peer: String,
        accept: bool,
    },
}

/// The entry in a conversation's log that stands for [`messages_replaced`],
/// for a phone that was not connected then. It is not a message of the
/// protocol: [`host`] answers it with the whole conversation.
const REPLACED: &str = "MessagesReplaced";

/// What the bus passes on to the phones, in order.
enum BusItem {
    Event(Box<ChatEvent>),
    /// See [`messages_replaced`].
    Replaced,
}

pub struct RemoteRuntime {
    worker: Mutex<Option<CancellationToken>>,
    relay_tx: Mutex<Option<mpsc::UnboundedSender<HostCmd>>>,
    bus_tx: Mutex<Option<mpsc::UnboundedSender<(String, BusItem)>>>,
    /// Events are recorded and sent only while remote access is on.
    active: AtomicBool,
    connected: AtomicBool,
    pairing: Mutex<Option<(String, Instant)>>,
    pending: Mutex<Option<PendingPair>>,
    online: Mutex<BTreeSet<String>>,
    last_error: Mutex<Option<String>>,
    approvals: Mutex<HashMap<String, (IssuedApproval, buro_remote_protocol::RiskLevel)>>,
    /// `client_turn_id` → (`turn_id`, conversation id).
    turns: Mutex<IdempotencyCache<String>>,
    /// Files being received from phones, by `peer/upload_id`.
    uploads: Arc<uploads::Uploads>,
    push: Mutex<push::PushState>,
    /// The embedded home-network relay, while it runs.
    home_relay: Mutex<Option<HomeRelay>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl RemoteRuntime {
    pub fn new() -> Self {
        Self {
            worker: Mutex::new(None),
            relay_tx: Mutex::new(None),
            bus_tx: Mutex::new(None),
            active: AtomicBool::new(false),
            connected: AtomicBool::new(false),
            pairing: Mutex::new(None),
            pending: Mutex::new(None),
            online: Mutex::new(BTreeSet::new()),
            last_error: Mutex::new(None),
            approvals: Mutex::new(HashMap::new()),
            turns: Mutex::new(IdempotencyCache::new(512)),
            uploads: Arc::default(),
            push: Mutex::new(push::PushState::default()),
            home_relay: Mutex::new(None),
        }
    }

    fn send(&self, cmd: HostCmd) {
        if let Some(tx) = lock(&self.relay_tx).as_ref() {
            let _ = tx.send(cmd);
        }
    }

    fn set_error(&self, e: Option<String>) {
        *lock(&self.last_error) = e;
    }
}

/// Records a chat event for paired phones (ordered, resumable) and sends it
/// to the connected ones. Cheap no-op while remote access is off.
pub fn publish(app: &AppHandle, conversation_id: &str, ev: &ChatEvent) {
    to_bus(app, conversation_id, || {
        BusItem::Event(Box::new(ev.clone()))
    });
}

/// Messages left the conversation or came back ("Regenerar", "Editar",
/// another version of an answer), which no event says: the connected phones
/// get the whole conversation again, as when they open it.
pub fn messages_replaced(app: &AppHandle, conversation_id: &str) {
    to_bus(app, conversation_id, || BusItem::Replaced);
}

fn to_bus(app: &AppHandle, conversation_id: &str, item: impl FnOnce() -> BusItem) {
    let state = app.state::<AppState>();
    if !state.remote.active.load(Ordering::Relaxed) {
        return;
    }
    let tx = lock(&state.remote.bus_tx).clone();
    if let Some(tx) = tx {
        let _ = tx.send((conversation_id.to_string(), item()));
    }
}

/// Numbers events in order (one task, so `seq` follows emission order)
/// and forwards them to the relay worker.
async fn bus_task(app: AppHandle, mut rx: mpsc::UnboundedReceiver<(String, BusItem)>) {
    let mut mappers: HashMap<String, TurnMapper> = HashMap::new();
    // Streamed text is sent in small batches, not token by token: a long
    // answer stays smooth on a phone (one event and one write per batch).
    let mut pending: Option<PendingDelta> = None;
    loop {
        let deadline = pending
            .as_ref()
            .map(|p| p.since + DELTA_FLUSH)
            .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(3600));
        tokio::select! {
            next = rx.recv() => {
                let Some((cid, item)) = next else {
                    flush(&app, &mut pending);
                    break;
                };
                let state = app.state::<AppState>();
                let ev = match item {
                    BusItem::Event(ev) => *ev,
                    BusItem::Replaced => {
                        flush(&app, &mut pending);
                        let mark = serde_json::json!({ "type": REPLACED });
                        let logged = state
                            .store()
                            .and_then(|s| Ok(s.append_event(&cid, REPLACED, None, &mark)?));
                        if let Err(e) = logged {
                            tracing::debug!(error = %e.message, "remote event not recorded");
                        }
                        state.remote.send(HostCmd::Broadcast {
                            message: host::get_messages(&app, &cid),
                            conversation_id: cid,
                            seq: None,
                        });
                        continue;
                    }
                };
                let mapper = mappers.entry(cid.clone()).or_default();
                let mut issue = |_: &str| IssuedApproval {
                    nonce: buro_remote_crypto::random_token().unwrap_or_default(),
                    expires_at: chrono::Utc::now() + chrono::Duration::seconds(bus::APPROVAL_TTL_SECS),
                };
                let asset = |asset_id: &str| -> Option<(String, u64)> {
                    let a = state.store().ok()?.get_asset(asset_id).ok()?;
                    let path = std::path::Path::new(&a.path);
                    let size = std::fs::metadata(path).ok()?.len();
                    let name = path.file_name()?.to_string_lossy().to_string();
                    Some((name, size))
                };
                for m in mapper.map(&ev, &mut issue, &asset) {
                    if let buro_remote_protocol::Message::MessageDelta { message_id, text } = &m {
                        match &mut pending {
                            Some(p) if p.cid == cid && p.message_id == *message_id => {
                                p.text.push_str(text);
                                if p.text.len() >= DELTA_MAX_BYTES {
                                    flush(&app, &mut pending);
                                }
                            }
                            _ => {
                                flush(&app, &mut pending);
                                pending = Some(PendingDelta {
                                    cid: cid.clone(),
                                    message_id: message_id.clone(),
                                    text: text.clone(),
                                    since: tokio::time::Instant::now(),
                                });
                            }
                        }
                        continue;
                    }
                    // Anything else keeps its order after the text before it.
                    flush(&app, &mut pending);
                    record_and_send(&app, &cid, m);
                }
                if matches!(ev, ChatEvent::Finished { .. } | ChatEvent::Failed { .. }) {
                    mappers.remove(&cid);
                }
            }
            _ = tokio::time::sleep_until(deadline), if pending.is_some() => {
                flush(&app, &mut pending);
            }
        }
    }
}

/// Streamed text waiting to be sent as one `MessageDelta`.
struct PendingDelta {
    cid: String,
    message_id: String,
    text: String,
    since: tokio::time::Instant,
}

impl PendingDelta {
    fn into_message(self) -> buro_remote_protocol::Message {
        buro_remote_protocol::Message::MessageDelta {
            message_id: self.message_id,
            text: self.text,
        }
    }
}

/// Sends the waiting streamed text, if any.
fn flush(app: &AppHandle, pending: &mut Option<PendingDelta>) {
    if let Some(p) = pending.take() {
        let cid = p.cid.clone();
        record_and_send(app, &cid, p.into_message());
    }
}

/// How long streamed text may wait before it is sent.
const DELTA_FLUSH: Duration = Duration::from_millis(120);
/// Sent at once beyond this size.
const DELTA_MAX_BYTES: usize = 4096;

/// Numbers one event in its conversation's log and sends it to phones.
fn record_and_send(app: &AppHandle, cid: &str, m: buro_remote_protocol::Message) {
    let state = app.state::<AppState>();
    let rt = &state.remote;
    if let buro_remote_protocol::Message::ApprovalRequired {
        approval_id,
        nonce,
        expires_at,
        risk,
        ..
    } = &m
    {
        lock(&rt.approvals).insert(
            approval_id.clone(),
            (
                IssuedApproval {
                    nonce: nonce.clone(),
                    expires_at: *expires_at,
                },
                *risk,
            ),
        );
    }
    let kind = bus::kind_of(&m);
    let mid = bus::message_id_of(&m).map(String::from);
    let Ok(body) = serde_json::to_value(&m) else {
        return;
    };
    let finished = matches!(
        m,
        buro_remote_protocol::Message::TurnCompleted { .. }
            | buro_remote_protocol::Message::TurnFailed { .. }
    );
    let seq = match state.store().and_then(|s| {
        let seq = s.append_event(cid, &kind, mid.as_deref(), &body)?;
        if let (true, Some(mid)) = (finished, mid.as_deref()) {
            s.compact_events(cid, mid)?;
        }
        Ok(seq)
    }) {
        Ok(seq) => seq,
        Err(e) => {
            // The conversation may have been deleted meanwhile.
            tracing::debug!(error = %e.message, "remote event not recorded");
            return;
        }
    };
    push::maybe_notify(app, cid, &m);
    rt.send(HostCmd::Broadcast {
        conversation_id: cid.to_string(),
        seq: Some(seq),
        message: m,
    });
}

fn config(state: &AppState) -> CmdResult<RemoteConfig> {
    Ok(state
        .store()?
        .get_setting::<RemoteConfig>(CONFIG_KEY)?
        .unwrap_or_default())
}

fn save_config(state: &AppState, c: &RemoteConfig) -> CmdResult<()> {
    state.store()?.set_setting(CONFIG_KEY, c)?;
    Ok(())
}

fn audit(state: &AppState, action: &str, target: &str, decision: &str) {
    if let Ok(store) = state.store() {
        let _ = store.audit("remote", action, Some(target), decision, None);
    }
}

/// Name of this BURO's host keys in the credential store. Another BURO on
/// the same computer with its own data folder (`BURO_DATA_DIR`: tests, a
/// second profile) gets its own keys; sharing them made the relay replace
/// one host with the other and drop its phones. The default install keeps
/// the original name, so paired phones keep working.
fn identity_secret() -> String {
    identity_secret_for(
        std::env::var_os("BURO_DATA_DIR")
            .filter(|d| !d.is_empty())
            .map(|d| d.to_string_lossy().into_owned())
            .as_deref(),
    )
}

fn identity_secret_for(data_dir: Option<&str>) -> String {
    let Some(dir) = data_dir else {
        return IDENTITY_SECRET.to_string();
    };
    // FNV-1a: stable across builds (std's hasher is not guaranteed to be).
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in dir.trim_end_matches(['/', '\\']).to_lowercase().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{IDENTITY_SECRET}-{h:016x}")
}

/// This computer's keys, created on first use.
fn identity() -> CmdResult<Identity> {
    let bad = |_| {
        CommandError::new(
            "remote",
            "Chave do BURO Remote inválida no cofre de senhas.",
        )
    };
    let name = identity_secret();
    if let Some(s) = crate::secrets::get(&name)? {
        let bytes = buro_remote_crypto::unb64(&s).map_err(bad)?;
        return Identity::from_secret(&bytes).map_err(bad);
    }
    let id = Identity::generate().map_err(|e| {
        CommandError::new("remote", format!("Não foi possível criar as chaves: {e}"))
    })?;
    crate::secrets::set(&name, &buro_remote_crypto::b64(&id.to_secret()))?;
    Ok(id)
}

pub fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Computador".into())
}

fn valid_relay_url(url: &str) -> bool {
    let u = url.trim();
    (u.starts_with("wss://") || u.starts_with("ws://"))
        && u.len() < 300
        && !u.contains(char::is_whitespace)
}

// ------------------------------------------------------------------ worker

/// Starts the event bus, and the relay worker when remote access is on.
pub fn start(app: &AppHandle) {
    let state = app.state::<AppState>();
    // Half-received phone uploads from the last run; nothing refers to them.
    let _ = std::fs::remove_dir_all(state.paths.data_dir.join("remote-uploads"));
    let (tx, rx) = mpsc::unbounded_channel();
    *lock(&state.remote.bus_tx) = Some(tx);
    tauri::async_runtime::spawn(bus_task(app.clone(), rx));
    if let Ok(mut cfg) = config(&state) {
        if cfg.enabled && cfg.home_relay {
            match start_home_relay(&state, url_port(&cfg.relay_url)) {
                // A new address (another network, DHCP): phones paired at
                // the old one need to pair again.
                Ok(url) if url != cfg.relay_url => {
                    tracing::warn!(old = %cfg.relay_url, new = %url, "home relay address changed");
                    cfg.relay_url = url;
                    let _ = save_config(&state, &cfg);
                }
                Ok(_) => {}
                Err(e) => state.remote.set_error(Some(e.message)),
            }
        }
        if cfg.enabled {
            start_worker(app);
        }
    }
}

fn start_worker(app: &AppHandle) {
    let state = app.state::<AppState>();
    let cfg = match config(&state) {
        Ok(c) if c.enabled && valid_relay_url(&c.relay_url) => c,
        _ => return,
    };
    let id = match identity() {
        Ok(id) => id,
        Err(e) => {
            state.remote.set_error(Some(e.message));
            return;
        }
    };
    let cancel = CancellationToken::new();
    if let Some(prev) = lock(&state.remote.worker).replace(cancel.clone()) {
        prev.cancel();
    }
    let (tx, rx) = mpsc::unbounded_channel();
    *lock(&state.remote.relay_tx) = Some(tx);
    state.remote.active.store(true, Ordering::Relaxed);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        host::run(app, id, cfg.relay_url, rx, cancel).await;
    });
}

fn stop_worker(state: &AppState) {
    if let Some(c) = lock(&state.remote.worker).take() {
        c.cancel();
    }
    *lock(&state.remote.relay_tx) = None;
    state.remote.active.store(false, Ordering::Relaxed);
    state.remote.connected.store(false, Ordering::Relaxed);
    lock(&state.remote.online).clear();
    *lock(&state.remote.pending) = None;
}

// ---------------------------------------------------------------- commands

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceView {
    pub device_id: String,
    pub name: String,
    pub paired_at: String,
    pub online: bool,
    pub scopes: Vec<RemoteScopeView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScopeView {
    pub scope: String,
    pub allowed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePairingView {
    pub link: String,
    /// QR modules, one string of `0`/`1` per row.
    pub qr: Vec<String>,
    pub seconds_left: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePendingView {
    pub device_name: String,
    pub sas: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatus {
    pub enabled: bool,
    pub relay_url: String,
    pub connected: bool,
    pub devices: Vec<RemoteDeviceView>,
    pub pairing: Option<RemotePairingView>,
    pub pending: Option<RemotePendingView>,
    pub last_error: Option<String>,
}

pub(crate) fn qr_rows(text: &str) -> Vec<String> {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else {
        return Vec::new();
    };
    let w = code.width();
    let colors = code.to_colors();
    colors
        .chunks(w)
        .map(|row| {
            row.iter()
                .map(|c| if *c == qrcode::Color::Dark { '1' } else { '0' })
                .collect()
        })
        .collect()
}

fn status(state: &AppState) -> CmdResult<RemoteStatus> {
    let cfg = config(state)?;
    let rt = &state.remote;
    let online = lock(&rt.online).clone();
    let pairing = {
        let mut p = lock(&rt.pairing);
        if p.as_ref().is_some_and(|(_, at)| at.elapsed() > PAIRING_TTL) {
            *p = None;
        }
        p.clone()
    };
    let pairing = match pairing {
        Some((token, at)) if cfg.enabled => {
            let id = identity()?;
            let link = PairingLink {
                v: 1,
                relay_url: cfg.relay_url.clone(),
                host_id: id.id("h_"),
                host_key: id.noise_public_b64(),
                token,
                host_name: host_name(),
            }
            .to_uri();
            Some(RemotePairingView {
                qr: qr_rows(&link),
                link,
                seconds_left: PAIRING_TTL.saturating_sub(at.elapsed()).as_secs(),
            })
        }
        _ => None,
    };
    Ok(RemoteStatus {
        enabled: cfg.enabled,
        relay_url: cfg.relay_url,
        connected: rt.connected.load(Ordering::Relaxed),
        devices: cfg
            .devices
            .iter()
            .map(|d| RemoteDeviceView {
                device_id: d.device_id.clone(),
                name: d.name.clone(),
                paired_at: d.paired_at.clone(),
                online: online.contains(&d.device_id),
                scopes: buro_remote_protocol::RemoteScope::ALL
                    .iter()
                    .map(|s| RemoteScopeView {
                        scope: s.as_str().to_string(),
                        allowed: calls::allowed(d, *s),
                    })
                    .collect(),
            })
            .collect(),
        pairing,
        pending: lock(&rt.pending).as_ref().map(|p| RemotePendingView {
            device_name: p.device.name.clone(),
            sas: p.sas.clone(),
        }),
        last_error: lock(&rt.last_error).clone(),
    })
}

#[tauri::command]
pub fn remote_status(state: State<'_, AppState>) -> CmdResult<RemoteStatus> {
    status(&state)
}

/// Turns remote access on (with this relay) or off.
#[tauri::command]
pub fn remote_configure(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
    relay_url: String,
) -> CmdResult<RemoteStatus> {
    let relay_url = relay_url.trim().trim_end_matches('/').to_string();
    if enabled && !valid_relay_url(&relay_url) {
        return Err(CommandError::invalid(
            "Endereço do relay inválido. Use wss://… (ou ws:// numa rede local de teste).",
        ));
    }
    let mut cfg = config(&state)?;
    cfg.enabled = enabled;
    if !relay_url.is_empty() && relay_url != cfg.relay_url {
        // An address typed by the person replaces the home relay.
        cfg.relay_url = relay_url;
        cfg.home_relay = false;
    }
    if !enabled || !cfg.home_relay {
        stop_home_relay(&state);
    }
    save_config(&state, &cfg)?;
    audit(
        &state,
        if enabled { "enable" } else { "disable" },
        &cfg.relay_url,
        "allowed",
    );
    stop_worker(&state);
    state.remote.set_error(None);
    if enabled {
        identity()?;
        start_worker(&app);
    }
    status(&state)
}

/// "Usar em casa": BURO runs the relay itself on the local network, so a
/// phone on the same Wi-Fi pairs with one click and no server.
#[tauri::command]
pub fn remote_enable_home(app: AppHandle, state: State<'_, AppState>) -> CmdResult<RemoteStatus> {
    identity()?;
    let mut cfg = config(&state)?;
    let preferred = cfg.home_relay.then(|| url_port(&cfg.relay_url)).flatten();
    let url = start_home_relay(&state, preferred)?;
    cfg.enabled = true;
    cfg.home_relay = true;
    cfg.relay_url = url.clone();
    save_config(&state, &cfg)?;
    audit(&state, "enable_home", &url, "allowed");
    stop_worker(&state);
    state.remote.set_error(None);
    start_worker(&app);
    status(&state)
}

/// Shows a QR code (one-time token, 5 minutes) for a phone to scan.
#[tauri::command]
pub fn remote_start_pairing(state: State<'_, AppState>) -> CmdResult<RemoteStatus> {
    let cfg = config(&state)?;
    if !cfg.enabled {
        return Err(CommandError::invalid(
            "Ative o acesso pelo celular primeiro.",
        ));
    }
    if cfg.devices.len() >= MAX_DEVICES {
        return Err(CommandError::invalid(format!(
            "Limite de {MAX_DEVICES} celulares. Remova um antes de parear outro."
        )));
    }
    let token =
        buro_remote_crypto::random_token().map_err(|e| CommandError::internal(e.to_string()))?;
    *lock(&state.remote.pairing) = Some((token, Instant::now()));
    audit(&state, "pairing.start", "qr", "allowed");
    status(&state)
}

/// Accepts or refuses the phone that is waiting (after comparing the code).
#[tauri::command]
pub fn remote_confirm_pairing(state: State<'_, AppState>, accept: bool) -> CmdResult<RemoteStatus> {
    let pending = lock(&state.remote.pending).take();
    let Some(p) = pending else {
        return Err(CommandError::invalid("Nenhum celular está esperando."));
    };
    if accept {
        let mut cfg = config(&state)?;
        cfg.devices.retain(|d| d.device_id != p.device.device_id);
        cfg.devices.push(p.device.clone());
        save_config(&state, &cfg)?;
        *lock(&state.remote.pairing) = None;
    }
    audit(
        &state,
        "pairing.confirm",
        &p.device.name,
        if accept { "allowed" } else { "denied" },
    );
    state.remote.send(HostCmd::PairDecision {
        peer: p.peer,
        accept,
    });
    status(&state)
}

/// Allows or blocks one group of app functions for one phone.
#[tauri::command]
pub fn remote_set_device_scope(
    state: State<'_, AppState>,
    device_id: String,
    scope: String,
    allowed: bool,
) -> CmdResult<RemoteStatus> {
    if !buro_remote_protocol::RemoteScope::ALL
        .iter()
        .any(|s| s.as_str() == scope)
    {
        return Err(CommandError::invalid("Permissão desconhecida."));
    }
    let mut cfg = config(&state)?;
    let Some(d) = cfg.devices.iter_mut().find(|d| d.device_id == device_id) else {
        return Err(CommandError::invalid("Celular não encontrado."));
    };
    d.denied_scopes.retain(|s| s != &scope);
    if !allowed {
        d.denied_scopes.push(scope.clone());
    }
    let name = d.name.clone();
    save_config(&state, &cfg)?;
    audit(
        &state,
        "device.scope",
        &format!("{name}: {scope}"),
        if allowed { "allowed" } else { "denied" },
    );
    status(&state)
}

/// Revokes a phone: forgotten here and disconnected from the relay now.
#[tauri::command]
pub fn remote_revoke_device(
    state: State<'_, AppState>,
    device_id: String,
) -> CmdResult<RemoteStatus> {
    let mut cfg = config(&state)?;
    let before = cfg.devices.len();
    cfg.devices.retain(|d| d.device_id != device_id);
    if cfg.devices.len() != before {
        save_config(&state, &cfg)?;
        audit(&state, "device.revoke", &device_id, "allowed");
        state.remote.send(HostCmd::Kick { peer: device_id });
    }
    status(&state)
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn each_data_folder_has_its_own_host_keys() {
        assert_eq!(identity_secret_for(None), IDENTITY_SECRET);
        let a = identity_secret_for(Some(r"C:\Users\x\buro-test"));
        let b = identity_secret_for(Some(r"C:\Users\x\Buro-Test\"));
        let c = identity_secret_for(Some(r"C:\Users\x\outra"));
        assert_eq!(a, b, "case and trailing separator do not matter");
        assert_ne!(a, c);
        assert!(a.starts_with("remote-host-identity-"));
    }

    #[test]
    fn home_relay_keeps_the_paired_port() {
        assert_eq!(url_port("ws://192.168.0.5:8790"), Some(8790));
        assert_eq!(url_port("ws://192.168.0.5:8787/"), Some(8787));
        assert_eq!(url_port("wss://relay.example.com"), None);
        assert_eq!(url_port(""), None);
    }
}
