//! BURO Relay: routes end-to-end encrypted frames between a BURO computer
//! (host) and its paired phones (devices).
//!
//! - Both sides connect **outbound** to the relay; the computer opens no port.
//! - Every connection proves it holds an Ed25519 key (signed challenge);
//!   its id is derived from that key, so ids can't be impersonated.
//! - Payloads are Noise ciphertext. The relay sees ids, sizes and timing,
//!   never content, and stores nothing.
//! - Per-connection rate limits, frame size limit, device cap per host.

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use buro_remote_protocol::relay::{
    relay_auth_payload, PeerRole, RelayFrame, MAX_RELAY_FRAME_BYTES,
};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Notify};

#[derive(Debug, Clone)]
pub struct Config {
    pub max_connections: usize,
    pub max_devices_per_host: usize,
    pub auth_timeout: Duration,
    pub ping_interval: Duration,
    /// Sustained frames per second (device / host) and burst size.
    pub device_rate: (f64, f64),
    pub host_rate: (f64, f64),
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_connections: 5000,
            max_devices_per_host: 16,
            auth_timeout: Duration::from_secs(10),
            ping_interval: Duration::from_secs(20),
            device_rate: (60.0, 240.0),
            host_rate: (600.0, 2400.0),
        }
    }
}

const QUEUE: usize = 512;

struct Peer {
    conn: u64,
    tx: mpsc::Sender<RelayFrame>,
    kill: Arc<Notify>,
    /// For devices: the host they talk to.
    host_id: Option<String>,
}

impl Peer {
    /// Queues a frame; a peer that can't keep up is disconnected rather
    /// than silently losing frames (Noise needs every one, in order).
    fn push(&self, f: RelayFrame) {
        if self.tx.try_send(f).is_err() {
            self.kill.notify_one();
        }
    }
}

#[derive(Default)]
struct Inner {
    hosts: HashMap<String, Peer>,
    devices: HashMap<String, Peer>,
    connections: usize,
    next_conn: u64,
}

pub struct Relay {
    cfg: Config,
    inner: Mutex<Inner>,
}

type Shared = Arc<Relay>;

impl Relay {
    pub fn new(cfg: Config) -> Shared {
        Arc::new(Self {
            cfg,
            inner: Mutex::new(Inner::default()),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A poisoned lock only means another task panicked mid-update;
        // the maps stay structurally valid.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts connected hosts and devices (for `/health`).
    pub fn counts(&self) -> (usize, usize) {
        let g = self.lock();
        (g.hosts.len(), g.devices.len())
    }
}

/// Serves a fresh relay on `listener` (BURO desktop embeds one for phones
/// on the same network).
pub async fn serve_on(listener: tokio::net::TcpListener) -> std::io::Result<()> {
    axum::serve(listener, router(Relay::new(Config::default()))).await
}

pub fn router(relay: Shared) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/ws", get(upgrade))
        .with_state(relay)
}

async fn health(State(relay): State<Shared>) -> impl IntoResponse {
    let (h, d) = relay.counts();
    format!("ok hosts={h} devices={d}")
}

async fn upgrade(ws: WebSocketUpgrade, State(relay): State<Shared>) -> impl IntoResponse {
    ws.max_message_size(MAX_RELAY_FRAME_BYTES)
        .max_frame_size(MAX_RELAY_FRAME_BYTES)
        .on_upgrade(move |socket| connection(socket, relay))
}

fn text(f: &RelayFrame) -> WsMessage {
    WsMessage::Text(serde_json::to_string(f).unwrap_or_default().into())
}

fn error(code: &str, message: &str) -> RelayFrame {
    RelayFrame::Error {
        code: code.into(),
        message: message.into(),
    }
}

struct Bucket {
    tokens: f64,
    rate: f64,
    burst: f64,
    at: Instant,
}

impl Bucket {
    fn new((rate, burst): (f64, f64)) -> Self {
        Self {
            tokens: burst,
            rate,
            burst,
            at: Instant::now(),
        }
    }

    fn take(&mut self) -> bool {
        let now = Instant::now();
        self.tokens =
            (self.tokens + now.duration_since(self.at).as_secs_f64() * self.rate).min(self.burst);
        self.at = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

struct Authed {
    role: PeerRole,
    id: String,
    host_id: Option<String>,
}

async fn authenticate(socket: &mut WebSocket, relay: &Relay) -> Option<Authed> {
    let nonce = buro_remote_crypto::random_token().ok()?;
    socket
        .send(text(&RelayFrame::Challenge {
            nonce: nonce.clone(),
        }))
        .await
        .ok()?;
    let msg = tokio::time::timeout(relay.cfg.auth_timeout, socket.next())
        .await
        .ok()??
        .ok()?;
    let WsMessage::Text(t) = msg else {
        return None;
    };
    let Ok(RelayFrame::Auth {
        role,
        public_key,
        signature,
        host_id,
    }) = serde_json::from_str::<RelayFrame>(t.as_str())
    else {
        return None;
    };
    if !buro_remote_crypto::verify(&public_key, &relay_auth_payload(role, &nonce), &signature) {
        let _ = socket
            .send(text(&error("auth_failed", "assinatura inválida")))
            .await;
        return None;
    }
    let key: [u8; 32] = buro_remote_crypto::unb64(&public_key)
        .ok()?
        .try_into()
        .ok()?;
    let id = buro_remote_crypto::peer_id(role.id_prefix(), &key);
    let host_id = match role {
        PeerRole::Host => None,
        PeerRole::Device => {
            let h = host_id.filter(|h| h.starts_with("h_") && h.len() <= 64)?;
            Some(h)
        }
    };
    Some(Authed { role, id, host_id })
}

async fn connection(mut socket: WebSocket, relay: Shared) {
    let full = {
        let mut g = relay.lock();
        let full = g.connections >= relay.cfg.max_connections;
        if !full {
            g.connections += 1;
        }
        full
    };
    if full {
        let _ = socket.send(text(&error("busy", "relay cheio"))).await;
        return;
    }
    if let Some(a) = authenticate(&mut socket, &relay).await {
        serve(socket, &relay, a).await;
    }
    relay.lock().connections -= 1;
}

/// Registers the peer and returns its connection number, or `None` when
/// the host already has too many devices.
fn register(
    relay: &Relay,
    a: &Authed,
    tx: mpsc::Sender<RelayFrame>,
    kill: Arc<Notify>,
) -> Option<u64> {
    let mut g = relay.lock();
    g.next_conn += 1;
    let conn = g.next_conn;
    let peer = Peer {
        conn,
        tx,
        kill,
        host_id: a.host_id.clone(),
    };
    match a.role {
        PeerRole::Host => {
            if let Some(old) = g.hosts.insert(a.id.clone(), peer) {
                old.kill.notify_one();
            }
            let devices: Vec<String> = g
                .devices
                .iter()
                .filter(|(_, d)| d.host_id.as_deref() == Some(a.id.as_str()))
                .map(|(id, _)| id.clone())
                .collect();
            for d in devices {
                if let Some(dev) = g.devices.get(&d) {
                    dev.push(RelayFrame::HostStatus { online: true });
                }
                if let Some(h) = g.hosts.get(&a.id) {
                    h.push(RelayFrame::PeerOpen { peer: d });
                }
            }
        }
        PeerRole::Device => {
            let host_id = a.host_id.clone().unwrap_or_default();
            let same_host = g
                .devices
                .iter()
                .filter(|(id, d)| *id != &a.id && d.host_id.as_deref() == Some(host_id.as_str()))
                .count();
            if same_host >= relay.cfg.max_devices_per_host {
                return None;
            }
            if let Some(old) = g.devices.insert(a.id.clone(), peer) {
                old.kill.notify_one();
            }
            let online = g.hosts.contains_key(&host_id);
            if let Some(h) = g.hosts.get(&host_id) {
                h.push(RelayFrame::PeerOpen { peer: a.id.clone() });
            }
            if let Some(d) = g.devices.get(&a.id) {
                d.push(RelayFrame::HostStatus { online });
            }
        }
    }
    Some(conn)
}

fn unregister(relay: &Relay, a: &Authed, conn: u64) {
    let mut g = relay.lock();
    match a.role {
        PeerRole::Host => {
            if g.hosts.get(&a.id).map(|p| p.conn) == Some(conn) {
                g.hosts.remove(&a.id);
                for d in g.devices.values() {
                    if d.host_id.as_deref() == Some(a.id.as_str()) {
                        d.push(RelayFrame::HostStatus { online: false });
                    }
                }
            }
        }
        PeerRole::Device => {
            if g.devices.get(&a.id).map(|p| p.conn) == Some(conn) {
                g.devices.remove(&a.id);
                if let Some(h) = a.host_id.as_ref().and_then(|h| g.hosts.get(h)) {
                    h.push(RelayFrame::PeerClose { peer: a.id.clone() });
                }
            }
        }
    }
}

/// Routes one frame from an authenticated peer. Returns a frame for the
/// sender itself (errors), if any.
fn route(relay: &Relay, a: &Authed, f: RelayFrame) -> Option<RelayFrame> {
    let g = relay.lock();
    match (a.role, f) {
        (PeerRole::Device, RelayFrame::Send { data, .. }) => {
            let host = a.host_id.as_ref().and_then(|h| g.hosts.get(h));
            match host {
                Some(h) => {
                    h.push(RelayFrame::Data {
                        peer: Some(a.id.clone()),
                        data,
                    });
                    None
                }
                None => Some(error("host_offline", "o computador está desconectado")),
            }
        }
        (
            PeerRole::Host,
            RelayFrame::Send {
                peer: Some(peer),
                data,
            },
        ) => match g.devices.get(&peer) {
            Some(d) if d.host_id.as_deref() == Some(a.id.as_str()) => {
                d.push(RelayFrame::Data { peer: None, data });
                None
            }
            _ => Some(error("peer_offline", &peer)),
        },
        (PeerRole::Host, RelayFrame::Kick { peer }) => {
            if let Some(d) = g.devices.get(&peer) {
                if d.host_id.as_deref() == Some(a.id.as_str()) {
                    // The device's loop closes after delivering this frame.
                    d.push(error("revoked", "acesso revogado pelo computador"));
                }
            }
            None
        }
        _ => Some(error("bad_frame", "frame não permitido")),
    }
}

async fn serve(socket: WebSocket, relay: &Relay, a: Authed) {
    let (tx, mut rx) = mpsc::channel::<RelayFrame>(QUEUE);
    let kill = Arc::new(Notify::new());
    let (mut sink, mut stream) = socket.split();
    let Some(conn) = register(relay, &a, tx.clone(), kill.clone()) else {
        let _ = sink
            .send(text(&error(
                "too_many_devices",
                "muitos aparelhos para este computador",
            )))
            .await;
        return;
    };
    tracing::info!(role = a.role.as_str(), id = %a.id, "peer connected");
    let _ = sink
        .send(text(&RelayFrame::Ready { id: a.id.clone() }))
        .await;
    let mut bucket = Bucket::new(match a.role {
        PeerRole::Host => relay.cfg.host_rate,
        PeerRole::Device => relay.cfg.device_rate,
    });
    let mut ping = tokio::time::interval(relay.cfg.ping_interval);
    ping.tick().await;
    loop {
        tokio::select! {
            msg = stream.next() => {
                let Some(Ok(msg)) = msg else { break };
                match msg {
                    WsMessage::Text(t) => {
                        if !bucket.take() {
                            let _ = sink.send(text(&error("rate_limited", "muitas mensagens"))).await;
                            break;
                        }
                        let reply = match serde_json::from_str::<RelayFrame>(t.as_str()) {
                            Ok(f) => route(relay, &a, f),
                            Err(_) => Some(error("bad_frame", "frame inválido")),
                        };
                        if let Some(r) = reply {
                            if sink.send(text(&r)).await.is_err() { break; }
                        }
                    }
                    WsMessage::Close(_) => break,
                    WsMessage::Binary(_) => {
                        let _ = sink.send(text(&error("bad_frame", "use texto"))).await;
                        break;
                    }
                    _ => {}
                }
            }
            out = rx.recv() => {
                let Some(f) = out else { break };
                let revoked = matches!(&f, RelayFrame::Error { code, .. } if code == "revoked");
                if sink.send(text(&f)).await.is_err() || revoked { break; }
            }
            _ = kill.notified() => break,
            _ = ping.tick() => {
                if sink.send(WsMessage::Ping(Vec::new().into())).await.is_err() { break; }
            }
        }
    }
    unregister(relay, &a, conn);
    let _ = sink.close().await;
    tracing::info!(role = a.role.as_str(), id = %a.id, "peer disconnected");
}
