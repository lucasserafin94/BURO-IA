//! Relay worker: one outbound WebSocket to the BURO Relay, one Noise
//! session per phone. Device commands are validated and turned into the
//! same calls the desktop window makes; nothing here runs shell commands
//! or touches files directly.

use super::link::{self, Endpoint};
use super::uploads::{Arrived, Chunk};
use super::{config, lock, HostCmd, PairedDevice, PendingPair, MAX_DEVICES};
use crate::commands::chat::{orchestrate, ChatEvent};
use crate::state::AppState;
use buro_conversations::{MessageStatus, Role};
use buro_remote_crypto::{Handshake, Identity, Session};
use buro_remote_protocol::pairing::{DeviceHandshake, HostHandshake};
use buro_remote_protocol::relay::RelayFrame;
use buro_remote_protocol::{self as rp, Envelope, Message, PairingState};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const MAX_TEXT_CHARS: usize = 20_000;
const RESUME_LIMIT: u32 = 2000;

enum Peer {
    /// Sent message 2, waiting for message 3.
    Handshaking(Box<Handshake>),
    /// New phone; the person must confirm the code here.
    Pending {
        session: Session,
        device: PairedDevice,
    },
    Ready {
        session: Session,
        device_id: String,
        hello: bool,
    },
}

struct Worker {
    app: AppHandle,
    id: Identity,
    host_id: String,
    peers: HashMap<String, Peer>,
    out: Vec<RelayFrame>,
    /// `client_turn_id`s being started (their files may still be converting).
    starting: Arc<Mutex<HashSet<String>>>,
    cancel: CancellationToken,
}

/// Marks a turn as being started until dropped.
struct Starting(Arc<Mutex<HashSet<String>>>, String);

impl Starting {
    /// `None` when the same turn is already on its way.
    fn begin(set: &Arc<Mutex<HashSet<String>>>, client_turn_id: &str) -> Option<Self> {
        lock(set)
            .insert(client_turn_id.to_string())
            .then(|| Self(set.clone(), client_turn_id.to_string()))
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        lock(&self.0).remove(&self.1);
    }
}

pub async fn run(
    app: AppHandle,
    id: Identity,
    relay_url: String,
    mut rx: mpsc::UnboundedReceiver<HostCmd>,
    cancel: CancellationToken,
) {
    let host_id = id.id("h_");
    let mut w = Worker {
        app,
        id,
        host_id,
        peers: HashMap::new(),
        out: Vec::new(),
        starting: Arc::default(),
        cancel: cancel.clone(),
    };
    link::run(
        &mut w,
        &relay_url,
        &mut rx,
        &cancel,
        &link::Timing::default(),
    )
    .await;
}

impl Endpoint for Worker {
    fn identity(&self) -> &Identity {
        &self.id
    }

    fn host_id(&self) -> &str {
        &self.host_id
    }

    fn on_ready(&mut self) {
        let rt = &self.state().remote;
        rt.connected.store(true, Ordering::Relaxed);
        rt.set_error(None);
    }

    fn on_lost(&mut self, error: Option<&str>) {
        // Turned off: `stop_worker` already cleared this, and by now it may
        // describe the worker that replaced this one.
        if !self.cancel.is_cancelled() {
            let rt = &self.state().remote;
            rt.connected.store(false, Ordering::Relaxed);
            lock(&rt.online).clear();
            *lock(&rt.pending) = None;
            if let Some(e) = error {
                tracing::warn!(error = %e, "remote relay connection failed");
                rt.set_error(Some(format!("Sem conexão com o relay: {e}")));
            }
        }
        self.peers.clear();
        // Encrypted for sessions that no longer exist.
        self.out.clear();
    }

    fn on_peer_close(&mut self, peer: &str) {
        self.drop_peer(peer);
    }

    fn on_data(&mut self, peer: &str, data: &str) {
        self.on_frame(peer, data);
    }

    fn on_cmd(&mut self, cmd: HostCmd) {
        self.on_host_cmd(cmd);
    }

    fn take_out(&mut self) -> Vec<RelayFrame> {
        std::mem::take(&mut self.out)
    }
}

impl Worker {
    fn state(&self) -> tauri::State<'_, AppState> {
        self.app.state::<AppState>()
    }

    fn drop_peer(&mut self, peer: &str) {
        self.peers.remove(peer);
        let rt = &self.state().remote;
        lock(&rt.online).remove(peer);
        let mut pending = lock(&rt.pending);
        if pending.as_ref().is_some_and(|p| p.peer == peer) {
            *pending = None;
        }
    }

    /// Ends a broken session: the relay drops the phone, which reconnects
    /// and starts a fresh handshake.
    fn reset_peer(&mut self, peer: &str) {
        self.drop_peer(peer);
        self.out.push(RelayFrame::Kick {
            peer: peer.to_string(),
        });
    }

    fn send_raw(&mut self, peer: &str, frames: Vec<Vec<u8>>) {
        for f in frames {
            self.out.push(RelayFrame::Send {
                peer: Some(peer.to_string()),
                data: buro_remote_crypto::b64(&f),
            });
        }
    }

    fn envelope(&self, peer: &str, message: Message) -> Envelope {
        Envelope::new(peer, &self.host_id, message)
    }

    /// Encrypts and queues one envelope for a phone with a session.
    fn send_env(&mut self, peer: &str, env: Envelope) {
        let Ok(text) = env.encode() else { return };
        let frames = match self.peers.get_mut(peer) {
            Some(Peer::Ready { session, .. }) | Some(Peer::Pending { session, .. }) => {
                session.encrypt(text.as_bytes())
            }
            _ => return,
        };
        match frames {
            Ok(f) => self.send_raw(peer, f),
            Err(_) => self.reset_peer(peer),
        }
    }

    fn send_msg(&mut self, peer: &str, message: Message) {
        let env = self.envelope(peer, message);
        self.send_env(peer, env);
    }

    fn on_host_cmd(&mut self, cmd: HostCmd) {
        match cmd {
            HostCmd::Broadcast {
                conversation_id,
                seq,
                message,
            } => {
                let ready: Vec<String> = self
                    .peers
                    .iter()
                    .filter(|(_, p)| matches!(p, Peer::Ready { hello: true, .. }))
                    .map(|(k, _)| k.clone())
                    .collect();
                for peer in ready {
                    let mut env = self
                        .envelope(&peer, message.clone())
                        .in_conversation(&conversation_id, None);
                    env.seq = seq;
                    self.send_env(&peer, env);
                }
            }
            HostCmd::SendTo {
                peer,
                conversation_id,
                message,
            } => {
                let mut env = self.envelope(&peer, message);
                env.conversation_id = conversation_id;
                self.send_env(&peer, env);
            }
            HostCmd::Kick { peer } => {
                if self.peers.contains_key(&peer) {
                    self.send_msg(
                        &peer,
                        Message::PairingStatus {
                            state: PairingState::Unauthorized,
                            detail: Some("Este celular foi removido no computador.".into()),
                        },
                    );
                }
                self.drop_peer(&peer);
                self.out.push(RelayFrame::Kick { peer });
            }
            HostCmd::PairDecision { peer, accept } => {
                let Some(Peer::Pending { session, device }) = self.peers.remove(&peer) else {
                    return;
                };
                if accept {
                    lock(&self.state().remote.online).insert(device.device_id.clone());
                    self.peers.insert(
                        peer.clone(),
                        Peer::Ready {
                            session,
                            device_id: device.device_id,
                            hello: false,
                        },
                    );
                    self.send_msg(
                        &peer,
                        Message::PairingStatus {
                            state: PairingState::Accepted,
                            detail: None,
                        },
                    );
                } else {
                    self.peers
                        .insert(peer.clone(), Peer::Pending { session, device });
                    self.send_msg(
                        &peer,
                        Message::PairingStatus {
                            state: PairingState::Rejected,
                            detail: None,
                        },
                    );
                    self.peers.remove(&peer);
                }
            }
        }
    }

    fn on_frame(&mut self, peer: &str, data: &str) {
        let Ok(bytes) = buro_remote_crypto::unb64(data) else {
            return;
        };
        match self.peers.remove(peer) {
            None => self.on_message1(peer, &bytes),
            Some(Peer::Handshaking(hs)) => self.on_message3(peer, *hs, &bytes),
            Some(Peer::Pending {
                mut session,
                device,
            }) => {
                // Nothing is accepted before the person confirms; a fresh
                // message 1 (phone restarted) replaces the session.
                if session.decrypt(&bytes).is_err() {
                    self.on_message1(peer, &bytes);
                } else {
                    self.peers
                        .insert(peer.to_string(), Peer::Pending { session, device });
                }
            }
            Some(Peer::Ready {
                mut session,
                device_id,
                hello,
            }) => match session.decrypt(&bytes) {
                Ok(Some(plain)) => {
                    self.peers.insert(
                        peer.to_string(),
                        Peer::Ready {
                            session,
                            device_id,
                            hello,
                        },
                    );
                    self.on_envelope(peer, &plain);
                }
                Ok(None) => {
                    self.peers.insert(
                        peer.to_string(),
                        Peer::Ready {
                            session,
                            device_id,
                            hello,
                        },
                    );
                }
                Err(_) => {
                    lock(&self.state().remote.online).remove(peer);
                    self.on_message1(peer, &bytes);
                }
            },
        }
    }

    /// `-> e` from a phone: answer `<- e, ee, s, es` with who we are.
    fn on_message1(&mut self, peer: &str, bytes: &[u8]) {
        let Ok(mut hs) = self.id.responder() else {
            return;
        };
        if hs.read(bytes).is_err() {
            self.reset_peer(peer);
            return;
        }
        let payload = HostHandshake {
            host_id: self.host_id.clone(),
            host_name: super::host_name(),
        };
        let Ok(m2) = serde_json::to_vec(&payload)
            .map_err(|_| ())
            .and_then(|p| hs.write(&p).map_err(|_| ()))
        else {
            return;
        };
        self.send_raw(peer, vec![m2]);
        self.peers
            .insert(peer.to_string(), Peer::Handshaking(Box::new(hs)));
    }

    /// `-> s, se`: the phone's identity. Known phones resume; new ones need
    /// the QR token and the person's confirmation here.
    fn on_message3(&mut self, peer: &str, mut hs: Handshake, bytes: &[u8]) {
        let Ok(payload) = hs.read(bytes) else {
            self.reset_peer(peer);
            return;
        };
        let Ok(session) = hs.into_session() else {
            self.reset_peer(peer);
            return;
        };
        let noise_key = buro_remote_crypto::b64(&session.remote_static());
        let hello: Option<DeviceHandshake> = serde_json::from_slice(&payload).ok();
        let state = self.state();
        let rt = &state.remote;
        // The relay derived `peer` from the key the phone signed with; it
        // must be the same key the phone claims inside the encrypted channel.
        let key_matches = |sign_key: &str| {
            buro_remote_crypto::unb64(sign_key)
                .ok()
                .and_then(|k| <[u8; 32]>::try_from(k).ok())
                .is_some_and(|k| buro_remote_crypto::peer_id("d_", &k) == peer)
        };
        enum Decision {
            Known(String),
            New(PairedDevice),
            Deny,
        }
        let decision = match hello {
            Some(DeviceHandshake::Session { sign_key }) if key_matches(&sign_key) => config(&state)
                .ok()
                .and_then(|c| {
                    c.devices.into_iter().find(|d| {
                        d.device_id == peer && d.sign_key == sign_key && d.noise_key == noise_key
                    })
                })
                .map_or(Decision::Deny, |d| Decision::Known(d.device_id)),
            Some(DeviceHandshake::Pair {
                token,
                device_name,
                sign_key,
            }) if key_matches(&sign_key) => {
                let valid = {
                    let p = lock(&rt.pairing);
                    p.as_ref().is_some_and(|(t, at)| {
                        constant_eq(t.as_bytes(), token.as_bytes())
                            && at.elapsed() <= super::PAIRING_TTL
                    })
                };
                let room = config(&state)
                    .map(|c| c.devices.len() < MAX_DEVICES)
                    .unwrap_or(false);
                if valid && room && lock(&rt.pending).is_none() {
                    // One-time token: a second phone can't reuse it.
                    *lock(&rt.pairing) = None;
                    let name: String = device_name.trim().chars().take(60).collect();
                    Decision::New(PairedDevice {
                        device_id: peer.to_string(),
                        name: if name.is_empty() {
                            "Celular".into()
                        } else {
                            name
                        },
                        sign_key,
                        noise_key,
                        paired_at: chrono::Utc::now().to_rfc3339(),
                        denied_scopes: Vec::new(),
                        push_token: None,
                    })
                } else {
                    Decision::Deny
                }
            }
            _ => Decision::Deny,
        };
        let (next, st) = match decision {
            Decision::Known(device_id) => {
                lock(&rt.online).insert(device_id.clone());
                (
                    Peer::Ready {
                        session,
                        device_id,
                        hello: false,
                    },
                    PairingState::Accepted,
                )
            }
            Decision::New(device) => {
                *lock(&rt.pending) = Some(PendingPair {
                    peer: peer.to_string(),
                    device: device.clone(),
                    sas: session.sas(),
                });
                notify_pairing(&self.app, &device.name);
                (Peer::Pending { session, device }, PairingState::Waiting)
            }
            Decision::Deny => {
                if let Ok(s) = state.store() {
                    let _ = s.audit("remote", "handshake", Some(peer), "denied", None);
                }
                // Answered inside the encrypted channel, then forgotten.
                (
                    Peer::Ready {
                        session,
                        device_id: String::new(),
                        hello: false,
                    },
                    PairingState::Unauthorized,
                )
            }
        };
        self.peers.insert(peer.to_string(), next);
        let detail = (st == PairingState::Unauthorized).then(|| {
            "Código vencido ou celular não autorizado. Gere um novo QR no computador.".to_string()
        });
        self.send_msg(peer, Message::PairingStatus { state: st, detail });
        if st == PairingState::Unauthorized {
            self.peers.remove(peer);
        }
    }

    fn on_envelope(&mut self, peer: &str, plain: &[u8]) {
        let Ok(text) = std::str::from_utf8(plain) else {
            return;
        };
        let env = match Envelope::decode(text) {
            Ok(e) => e,
            Err(e) => {
                self.send_msg(
                    peer,
                    Message::Error {
                        code: "malformed".into(),
                        message: e.to_string(),
                        asset_id: None,
                    },
                );
                return;
            }
        };
        if env.device_id != peer || env.host_id != self.host_id || !env.message.is_device_command()
        {
            self.send_msg(
                peer,
                Message::Error {
                    code: "forbidden".into(),
                    message: "Mensagem não permitida.".into(),
                    asset_id: None,
                },
            );
            return;
        }
        let hello_done = matches!(self.peers.get(peer), Some(Peer::Ready { hello: true, .. }));
        match env.message {
            Message::Hello { versions, .. } => match rp::negotiate(&versions) {
                Some(version) => {
                    if let Some(Peer::Ready { hello, .. }) = self.peers.get_mut(peer) {
                        *hello = true;
                    }
                    let app = self.app.clone();
                    let peer = peer.to_string();
                    tauri::async_runtime::spawn(async move {
                        let host = host_info(&app).await;
                        app.state::<AppState>().remote.send(HostCmd::SendTo {
                            peer,
                            conversation_id: None,
                            message: Message::Welcome { version, host },
                        });
                    });
                }
                None => self.send_msg(
                    peer,
                    Message::VersionMismatch {
                        supported: rp::SUPPORTED_VERSIONS.to_vec(),
                    },
                ),
            },
            _ if !hello_done => self.send_msg(
                peer,
                Message::Error {
                    code: "hello_required".into(),
                    message: "Envie Hello primeiro.".into(),
                    asset_id: None,
                },
            ),
            Message::Ping => self.send_msg(peer, Message::Pong),
            Message::Ack { .. } => {}
            Message::ListConversations { query } => {
                let reply = list_conversations(&self.app, query.as_deref());
                self.send_msg(peer, reply);
            }
            Message::GetMessages { conversation_id } => {
                let reply = get_messages(&self.app, &conversation_id);
                let mut env = self.envelope(peer, reply);
                env.conversation_id = Some(conversation_id);
                self.send_env(peer, env);
            }
            Message::Resume {
                conversation_id,
                after_seq,
            } => {
                let events = self
                    .state()
                    .store()
                    .ok()
                    .and_then(|s| {
                        s.events_after(&conversation_id, after_seq, RESUME_LIMIT)
                            .ok()
                    })
                    .unwrap_or_default();
                let (events, replaced) = replay(events);
                for (seq, m) in events {
                    let env = self
                        .envelope(peer, m)
                        .in_conversation(&conversation_id, None)
                        .with_seq(seq);
                    self.send_env(peer, env);
                }
                if replaced {
                    let reply = get_messages(&self.app, &conversation_id);
                    let env = self
                        .envelope(peer, reply)
                        .in_conversation(&conversation_id, None);
                    self.send_env(peer, env);
                }
            }
            Message::TurnRequest {
                client_turn_id,
                conversation_id,
                text,
                attachments,
                model,
            } => {
                // A resent turn is answered as a duplicate; its uploads were
                // already handed to the message.
                let known = lock(&self.state().remote.turns)
                    .get(&client_turn_id)
                    .is_some();
                let starting = if known {
                    None
                } else {
                    let Some(s) = Starting::begin(&self.starting, &client_turn_id) else {
                        // Still waiting for its files: the first one answers.
                        return;
                    };
                    Some(s)
                };
                let files: Vec<(String, Option<Arrived>)> = if known {
                    Vec::new()
                } else {
                    let state = self.state();
                    attachments
                        .into_iter()
                        .map(|a| {
                            let file = state.remote.uploads.arrived(peer, &a.upload_id);
                            (a.name, file)
                        })
                        .collect()
                };
                let app = self.app.clone();
                let peer = peer.to_string();
                tauri::async_runtime::spawn(async move {
                    let _starting = starting;
                    // The last chunk came just before this message; the file
                    // may still be being written or converted.
                    let mut staged = Vec::with_capacity(files.len());
                    for (name, file) in files {
                        let attached = match file {
                            Some(f) => f.attached().await.ok(),
                            None => None,
                        };
                        let Some(id) = attached else {
                            app.state::<AppState>().remote.send(HostCmd::SendTo {
                                peer,
                                conversation_id: None,
                                message: Message::Error {
                                    code: "upload_missing".into(),
                                    message: format!(
                                        "O arquivo {name} não chegou inteiro. Envie de novo."
                                    ),
                                    asset_id: None,
                                },
                            });
                            return;
                        };
                        staged.push(id);
                    }
                    // Removed, or remote access turned off, during that wait.
                    if !config(&app.state::<AppState>()).is_ok_and(|c| may_start_turn(&c, &peer)) {
                        return;
                    }
                    remote_turn(
                        app,
                        peer,
                        client_turn_id,
                        conversation_id,
                        text,
                        staged,
                        model,
                    )
                    .await;
                });
            }
            Message::Call {
                call_id,
                method,
                args,
                user_verified,
            } => {
                let app = self.app.clone();
                let peer = peer.to_string();
                tauri::async_runtime::spawn(async move {
                    let res = super::calls::call(&app, &peer, method, &args, user_verified).await;
                    let message = match res {
                        Ok(result) => Message::CallResult {
                            call_id,
                            ok: true,
                            result: Some(result),
                            code: None,
                            error: None,
                        },
                        Err(e) => Message::CallResult {
                            call_id,
                            ok: false,
                            result: None,
                            code: Some(e.code.to_string()),
                            error: Some(e.message),
                        },
                    };
                    app.state::<AppState>().remote.send(HostCmd::SendTo {
                        peer,
                        conversation_id: None,
                        message,
                    });
                });
            }
            Message::CancelTurn { turn_id } => {
                let state = self.state();
                let cid = lock(&state.remote.turns)
                    .get(&turn_id)
                    .and_then(|v| v.split_once('|').map(|(_, c)| c.to_string()));
                if let Some(cid) = cid {
                    if let Some(t) = state
                        .generations
                        .lock()
                        .ok()
                        .and_then(|g| g.get(&cid).cloned())
                    {
                        t.cancel();
                    }
                }
            }
            Message::ApprovalResponse {
                approval_id,
                nonce,
                decision,
                signature,
                user_verified,
            } => {
                let reply = answer_approval(
                    &self.app,
                    peer,
                    &approval_id,
                    &nonce,
                    decision,
                    &signature,
                    user_verified,
                );
                if let Some(m) = reply {
                    self.send_msg(peer, m);
                }
            }
            Message::GetAsset {
                asset_id,
                offset,
                length,
            } => {
                let reply = asset_chunk(&self.app, &asset_id, offset, length);
                self.send_msg(peer, reply);
            }
            Message::InstallAndContinue { .. } => {
                self.send_msg(peer, not_implemented("Instalar modelos pelo celular"))
            }
            Message::UploadChunk {
                upload_id,
                name,
                total_size,
                offset,
                data,
                last,
                ..
            } => {
                let chunk = Chunk {
                    peer,
                    upload_id: &upload_id,
                    name: &name,
                    total: total_size,
                    offset,
                    data: &data,
                    last,
                };
                if let Err(e) = self.on_upload(chunk) {
                    self.send_msg(peer, upload_error(e));
                }
            }
            _ => {}
        }
    }

    /// Queues one chunk; the file is written, converted and attached outside
    /// this loop, like a file picked on the computer (same limits and kinds).
    fn on_upload(&self, chunk: Chunk<'_>) -> Result<(), String> {
        let state = self.state();
        let dir = state.paths.data_dir.join("remote-uploads");
        let app = self.app.clone();
        let finish = move |path: &Path, name: &str| attach_upload(&app, path, name);
        let app = self.app.clone();
        let peer = chunk.peer.to_string();
        let failed = move |e: String| {
            app.state::<AppState>().remote.send(HostCmd::SendTo {
                peer,
                conversation_id: None,
                message: upload_error(e),
            });
        };
        state.remote.uploads.accept(chunk, &dir, finish, failed)
    }
}

fn upload_error(message: String) -> Message {
    Message::Error {
        code: "upload".into(),
        message,
        asset_id: None,
    }
}

/// Turns a received file into an attachment and returns its id. Voice
/// messages (AAC/M4A) become WAV for the speech engine.
fn attach_upload(app: &AppHandle, path: &Path, name: &str) -> Result<String, String> {
    let state = app.state::<AppState>();
    let stage = |src: &Path, name: &str| {
        crate::attachments::stage_received(&state, src, name)
            .map(|a| a.id)
            .map_err(|e| e.message)
    };
    if !super::audio::needs_conversion(name) {
        return stage(path, name);
    }
    let wav = path.with_extension("wav");
    let stem = Path::new(name)
        .file_stem()
        .map_or_else(|| "audio".into(), |s| s.to_string_lossy());
    let res = super::audio::to_wav(path, &wav).and_then(|()| stage(&wav, &format!("{stem}.wav")));
    let _ = std::fs::remove_file(&wav);
    res
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn not_implemented(what: &str) -> Message {
    Message::Error {
        code: "not_implemented".into(),
        message: format!("{what}: ainda não implementado."),
        asset_id: None,
    }
}

fn notify_pairing(app: &AppHandle, device_name: &str) {
    use tauri_plugin_notification::NotificationExt;
    let _ = app
        .notification()
        .builder()
        .title("BURO: novo celular")
        .body(format!(
            "{device_name} quer se conectar. Confira o código em Configurações → Conexões."
        ))
        .show();
}

async fn host_info(app: &AppHandle) -> rp::HostInfo {
    let state = app.state::<AppState>();
    let installed = state.installed_models().await;
    let caps = state.available_capabilities(&installed);
    rp::HostInfo {
        host_name: super::host_name(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        capabilities: caps.iter().map(|c| c.to_string()).collect(),
        active_turns: state
            .generations
            .lock()
            .map(|g| g.len() as u32)
            .unwrap_or(0),
    }
}

fn list_conversations(app: &AppHandle, query: Option<&str>) -> Message {
    let state = app.state::<AppState>();
    let res = state.store().and_then(|s| {
        let list = match query.map(str::trim).filter(|q| !q.is_empty()) {
            Some(q) => s.search_conversations(q)?,
            None => s.list_conversations()?,
        };
        let mut items = Vec::new();
        for c in list.into_iter().take(200) {
            items.push(rp::ConversationSummary {
                last_seq: s.last_event_seq(&c.id)?,
                id: c.id,
                title: c.title,
                updated_at: c.updated_at,
            });
        }
        Ok(items)
    });
    match res {
        Ok(items) => Message::ConversationList { items },
        Err(e) => Message::Error {
            code: e.code.into(),
            message: e.message,
            asset_id: None,
        },
    }
}

/// The events a phone missed, and whether messages also left the conversation
/// or came back meanwhile: then it needs the whole conversation after them.
fn replay(events: Vec<(u64, serde_json::Value)>) -> (Vec<(u64, Message)>, bool) {
    let mut replaced = false;
    let mut missed = Vec::new();
    for (seq, body) in events {
        if body["type"] == super::REPLACED {
            replaced = true;
        } else if let Ok(m) = serde_json::from_value(body) {
            missed.push((seq, m));
        }
    }
    (missed, replaced)
}

pub(super) fn get_messages(app: &AppHandle, conversation_id: &str) -> Message {
    let state = app.state::<AppState>();
    let res = state.store().and_then(|s| {
        let items = s
            .list_messages(conversation_id)?
            .iter()
            .filter(|m| m.role != Role::System)
            .map(super::bus::chat_message)
            .collect();
        Ok((items, s.last_event_seq(conversation_id)?))
    });
    match res {
        Ok((items, last_seq)) => Message::Messages {
            conversation_id: conversation_id.to_string(),
            items,
            last_seq,
        },
        Err(e) => Message::Error {
            code: e.code.into(),
            message: e.message,
            asset_id: None,
        },
    }
}

fn asset_chunk(app: &AppHandle, asset_id: &str, offset: u64, length: u64) -> Message {
    use std::io::{Read, Seek, SeekFrom};
    let state = app.state::<AppState>();
    let fail = |m: &str| Message::Error {
        code: "asset".into(),
        message: m.into(),
        asset_id: Some(asset_id.to_string()),
    };
    let Ok(asset) = state.store().and_then(|s| Ok(s.get_asset(asset_id)?)) else {
        return fail("Arquivo não encontrado.");
    };
    // Only files BURO made and recorded in its asset store (by id).
    let Ok(mut f) = std::fs::File::open(&asset.path) else {
        return fail("O arquivo não está mais no computador.");
    };
    let total = f.metadata().map(|m| m.len()).unwrap_or(0);
    let len = length.min(rp::ASSET_CHUNK_BYTES as u64);
    let mut buf = Vec::new();
    if offset > total
        || f.seek(SeekFrom::Start(offset)).is_err()
        || f.take(len).read_to_end(&mut buf).is_err()
    {
        return fail("Não foi possível ler o arquivo.");
    }
    let end = offset + buf.len() as u64;
    Message::AssetChunk {
        asset_id: asset_id.to_string(),
        offset,
        total_size: total,
        data: buro_remote_crypto::b64(&buf),
        last: end >= total,
    }
}

/// Checks an approval answer from a phone and hands it to the waiting
/// agent. The PermissionsEngine still decides what the action may do.
fn answer_approval(
    app: &AppHandle,
    peer: &str,
    approval_id: &str,
    nonce: &str,
    decision: rp::ApprovalDecision,
    signature: &str,
    user_verified: bool,
) -> Option<Message> {
    let state = app.state::<AppState>();
    let rt = &state.remote;
    let err = |code: &str, m: &str| {
        Some(Message::Error {
            code: code.into(),
            message: m.into(),
            asset_id: None,
        })
    };
    let Some(device) = config(&state)
        .ok()
        .and_then(|c| c.devices.into_iter().find(|d| d.device_id == peer))
    else {
        return err("forbidden", "Celular não autorizado.");
    };
    let issued = lock(&rt.approvals).get(approval_id).cloned();
    let Some((issued, risk)) = issued else {
        return err(
            "approval_gone",
            "Este pedido já não está esperando resposta.",
        );
    };
    if issued.expires_at < chrono::Utc::now() {
        lock(&rt.approvals).remove(approval_id);
        return err("approval_expired", "O pedido expirou.");
    }
    let payload = rp::approval_signing_payload(approval_id, nonce, decision);
    if issued.nonce != nonce || !buro_remote_crypto::verify(&device.sign_key, &payload, signature) {
        let _ = state.store().map(|s| {
            s.audit(
                "remote",
                "approval.signature",
                Some(approval_id),
                "denied",
                None,
            )
        });
        return err("approval_invalid", "Assinatura inválida.");
    }
    if decision.allows() && risk.requires_biometrics() && !user_verified {
        return err(
            "verification_required",
            "Esta ação exige confirmação com Face ID / biometria no celular.",
        );
    }
    // Single use: the nonce can't be replayed.
    lock(&rt.approvals).remove(approval_id);
    let answer = match decision {
        rp::ApprovalDecision::Allow => buro_agent::ApprovalAnswer::AllowOnce,
        // The agent itself refuses this for destructive actions.
        rp::ApprovalDecision::Conversation => buro_agent::ApprovalAnswer::AllowConversation,
        rp::ApprovalDecision::Deny => buro_agent::ApprovalAnswer::Deny,
    };
    let tx = state
        .approvals
        .lock()
        .ok()
        .and_then(|mut p| p.remove(approval_id));
    let delivered = tx.is_some_and(|tx| tx.send(answer).is_ok());
    let _ = state.store().map(|s| {
        s.audit(
            "remote",
            "approval",
            Some(&format!("{approval_id} via {}", device.name)),
            if decision.allows() {
                "allowed"
            } else {
                "denied"
            },
            None,
        )
    });
    if delivered {
        None
    } else {
        err(
            "approval_gone",
            "Este pedido já não está esperando resposta.",
        )
    }
}

/// Whether this phone is still paired and remote access is on.
fn may_start_turn(c: &super::RemoteConfig, peer: &str) -> bool {
    c.enabled && c.devices.iter().any(|d| d.device_id == peer)
}

/// A chat turn requested by a phone: the same path as the desktop window.
async fn remote_turn(
    app: AppHandle,
    peer: String,
    client_turn_id: String,
    conversation_id: Option<String>,
    text: String,
    attachments: Vec<String>,
    // Chosen on the phone, like the window's model picker; None = automatic.
    model: Option<String>,
) {
    let state = app.state::<AppState>();
    let rt = &state.remote;
    let reply = |message: Message, cid: Option<String>| {
        rt.send(HostCmd::SendTo {
            peer: peer.clone(),
            conversation_id: cid,
            message,
        });
    };
    let fail = |code: &str, m: &str| {
        reply(
            Message::Error {
                code: code.into(),
                message: m.into(),
                asset_id: None,
            },
            None,
        )
    };
    // Same id again (phone reconnected): report the existing turn.
    let previous = lock(&rt.turns).get(&client_turn_id);
    if let Some((turn_id, cid)) = previous.as_deref().and_then(|v| v.split_once('|')) {
        reply(
            Message::TurnAccepted {
                client_turn_id: client_turn_id.clone(),
                turn_id: turn_id.into(),
                conversation_id: cid.into(),
                duplicate: true,
            },
            Some(cid.into()),
        );
        return;
    }
    let mut text = text.trim().to_string();
    if text.is_empty() && !attachments.is_empty() {
        text = "Veja o que eu anexei.".to_string();
    }
    if text.is_empty() || text.chars().count() > MAX_TEXT_CHARS {
        fail("invalid_input", "Mensagem vazia ou longa demais.");
        return;
    }
    let created = state.store().and_then(|s| {
        let conv = match &conversation_id {
            Some(id) => s.get_conversation(id)?,
            None => s.create_conversation(crate::commands::conversations::DEFAULT_TITLE)?,
        };
        if conv.title == crate::commands::conversations::DEFAULT_TITLE {
            s.rename_conversation(&conv.id, &crate::commands::chat::derive_title(&text))?;
        }
        Ok(conv.id)
    });
    let cid = match created {
        Ok(c) => c,
        Err(e) => {
            fail(e.code, &e.message);
            return;
        }
    };
    // Taken here: a task never starts between this check and the answer.
    let Some(_turn) = crate::turn::begin_if_free(&state, &cid) else {
        fail("busy", "O BURO ainda está respondendo nesta conversa.");
        return;
    };
    let user_message = match state
        .store()
        .and_then(|s| Ok(s.add_message(&cid, Role::User, &text, MessageStatus::Complete)?))
    {
        Ok(m) => m,
        Err(e) => {
            fail(e.code, &e.message);
            return;
        }
    };
    // Files sent from the phone, bound like files picked on the computer.
    let user_message = if attachments.is_empty() {
        user_message
    } else {
        let bound = crate::attachments::bind_to_message(&state, &user_message.id, &attachments)
            .and_then(|items| {
                let store = state.store()?;
                store.set_message_meta(
                    &user_message.id,
                    &serde_json::json!({ "type": "attachments", "items": items }),
                )?;
                Ok(store.get_message(&cid, &user_message.id)?)
            });
        match bound {
            Ok(m) => {
                // The message owns the files now; free the phone's slots.
                rt.uploads.release(&peer, &attachments);
                m
            }
            Err(e) => {
                fail(e.code, &e.message);
                return;
            }
        }
    };
    lock(&rt.turns).insert(&client_turn_id, format!("{client_turn_id}|{cid}"));
    reply(
        Message::TurnAccepted {
            client_turn_id: client_turn_id.clone(),
            turn_id: client_turn_id.clone(),
            conversation_id: cid.clone(),
            duplicate: false,
        },
        Some(cid.clone()),
    );
    if let Ok(s) = state.store() {
        let _ = s.audit("remote", "turn", Some(&cid), "allowed", None);
    }
    // The desktop window shows the same conversation live.
    let app_for_emit = app.clone();
    let cid_for_emit = cid.clone();
    let events = crate::delta_batch::DeltaBatcher::new(move |ev| {
        crate::image::emit_global(&app_for_emit, &cid_for_emit, ev)
    });
    let send = |ev: ChatEvent| events.send(ev);
    let team_turn = if model.is_none() {
        crate::guru::run_turn(&app, &state, &cid, user_message.clone(), &send).await
    } else {
        None
    };
    let result = match team_turn {
        Some(r) => r,
        None => orchestrate(&app, &state, cid.clone(), user_message, model, &send).await,
    };
    // The last text goes before what is told below.
    drop(events);
    if let Err(e) = result {
        let ev = ChatEvent::Failed {
            code: e.code.into(),
            error: e.message,
            message: None,
        };
        crate::image::emit_everywhere(&app, &cid, ev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_removed_while_its_file_converts_starts_nothing() {
        let mut c = super::super::RemoteConfig {
            enabled: true,
            devices: vec![PairedDevice {
                device_id: "d_a".into(),
                ..PairedDevice::default()
            }],
            ..Default::default()
        };
        assert!(may_start_turn(&c, "d_a"));
        assert!(!may_start_turn(&c, "d_b"));
        c.enabled = false;
        assert!(!may_start_turn(&c, "d_a"));
    }

    #[test]
    fn a_phone_that_was_away_is_told_that_messages_were_replaced() {
        let delta = |text: &str| Message::MessageDelta {
            message_id: "a".into(),
            text: text.into(),
        };
        let log = |seq, m: &Message| (seq, serde_json::to_value(m).unwrap());
        let (one, two) = (delta("um"), delta("dois"));
        assert_eq!(
            replay(vec![log(1, &one), log(2, &two)]),
            (vec![(1, one.clone()), (2, two.clone())], false)
        );
        let mark = serde_json::json!({ "type": super::super::REPLACED });
        assert_eq!(
            replay(vec![log(1, &one), (2, mark), log(3, &two)]),
            (vec![(1, one), (3, two)], true)
        );
    }

    #[test]
    fn a_turn_waiting_for_its_files_is_started_once() {
        let set = Arc::default();
        let first = Starting::begin(&set, "t1").unwrap();
        assert!(Starting::begin(&set, "t1").is_none(), "resent meanwhile");
        assert!(Starting::begin(&set, "t2").is_some());
        // It failed (a file was missing): sending it again works.
        drop(first);
        assert!(Starting::begin(&set, "t1").is_some());
    }
}
