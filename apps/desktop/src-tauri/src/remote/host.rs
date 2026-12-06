//! Relay worker: one outbound WebSocket to the BURO Relay, one Noise
//! session per phone. Device commands are validated and turned into the
//! same calls the desktop window makes; nothing here runs shell commands
//! or touches files directly.

use super::{config, lock, HostCmd, PairedDevice, PendingPair, MAX_DEVICES};
use crate::commands::chat::{orchestrate, ChatEvent};
use crate::state::AppState;
use buro_conversations::{MessageStatus, Role};
use buro_remote_crypto::{Handshake, Identity, Session};
use buro_remote_protocol::pairing::{DeviceHandshake, HostHandshake};
use buro_remote_protocol::relay::{relay_auth_payload, PeerRole, RelayFrame};
use buro_remote_protocol::{self as rp, Envelope, Message, PairingState};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_util::sync::CancellationToken;

const MAX_TEXT_CHARS: usize = 20_000;
/// Same limits as files picked on the computer.
const MAX_UPLOAD_BYTES: u64 = 50 * 1024 * 1024;
const MAX_UPLOADS_PER_PHONE: usize = 10;

/// A file arriving from a phone in `UploadChunk`s.
pub struct Upload {
    path: std::path::PathBuf,
    name: String,
    total: u64,
    received: u64,
    /// Attachment id once the last chunk arrived.
    pub(super) staged: Option<String>,
    /// Arrival order, so the limit drops the oldest upload.
    started: std::time::Instant,
}

/// Upload to drop when a phone reaches the limit: the oldest unfinished one
/// (an abandoned send), else the oldest finished one. A HashMap has no
/// order, so without `started` the file just sent with the same message
/// could be dropped.
fn upload_to_evict(uploads: &HashMap<String, Upload>, peer: &str) -> Option<String> {
    let prefix = format!("{peer}/");
    uploads
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .min_by_key(|(_, u)| (u.staged.is_some(), u.started))
        .map(|(k, _)| k.clone())
}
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
        app: app.clone(),
        id,
        host_id,
        peers: HashMap::new(),
        out: Vec::new(),
    };
    let mut retry = 0u32;
    loop {
        if cancel.is_cancelled() {
            break;
        }
        let res = w.connect_once(&relay_url, &mut rx, &cancel).await;
        let rt = &app.state::<AppState>().remote;
        rt.connected.store(false, Ordering::Relaxed);
        lock(&rt.online).clear();
        *lock(&rt.pending) = None;
        w.peers.clear();
        match res {
            Ok(()) => retry = 0,
            Err(e) => {
                tracing::warn!(error = %e, "remote relay connection failed");
                rt.set_error(Some(format!("Sem conexão com o relay: {e}")));
            }
        }
        if cancel.is_cancelled() {
            break;
        }
        let delay = Duration::from_secs((1u64 << retry.min(5)).min(30));
        retry += 1;
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(delay) => {}
        }
    }
}

fn frame_text(f: &RelayFrame) -> Ws {
    Ws::Text(serde_json::to_string(f).unwrap_or_default())
}

impl Worker {
    async fn connect_once(
        &mut self,
        relay_url: &str,
        rx: &mut mpsc::UnboundedReceiver<HostCmd>,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        let url = format!("{}/v1/ws", relay_url.trim_end_matches('/'));
        let (ws, _) = tokio::time::timeout(
            Duration::from_secs(15),
            tokio_tungstenite::connect_async(url.as_str()),
        )
        .await
        .map_err(|_| "tempo esgotado".to_string())?
        .map_err(|e| e.to_string())?;
        let (mut sink, mut stream) = ws.split();

        // Challenge → signed auth → ready.
        let challenge = tokio::time::timeout(Duration::from_secs(10), stream.next())
            .await
            .map_err(|_| "relay não respondeu".to_string())?;
        let nonce = match challenge {
            Some(Ok(Ws::Text(t))) => match serde_json::from_str::<RelayFrame>(&t) {
                Ok(RelayFrame::Challenge { nonce }) => nonce,
                _ => return Err("resposta inesperada do relay".into()),
            },
            _ => return Err("relay fechou a conexão".into()),
        };
        let auth = RelayFrame::Auth {
            role: PeerRole::Host,
            public_key: self.id.sign_public_b64(),
            signature: self
                .id
                .sign_b64(&relay_auth_payload(PeerRole::Host, &nonce)),
            host_id: None,
        };
        sink.send(frame_text(&auth))
            .await
            .map_err(|e| e.to_string())?;

        let rt_ok = |app: &AppHandle| {
            let rt = &app.state::<AppState>().remote;
            rt.connected.store(true, Ordering::Relaxed);
            rt.set_error(None);
        };
        let mut ping = tokio::time::interval(Duration::from_secs(25));
        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = sink.close().await;
                    return Ok(());
                }
                msg = stream.next() => {
                    let Some(msg) = msg else { return Err("relay fechou a conexão".into()) };
                    match msg.map_err(|e| e.to_string())? {
                        Ws::Text(t) => {
                            let Ok(f) = serde_json::from_str::<RelayFrame>(&t) else { continue };
                            match f {
                                RelayFrame::Ready { id } => {
                                    if id != self.host_id {
                                        return Err("relay devolveu outro id".into());
                                    }
                                    rt_ok(&self.app);
                                    tracing::info!("remote: connected to relay");
                                }
                                RelayFrame::PeerOpen { .. } => {}
                                RelayFrame::PeerClose { peer } => self.drop_peer(&peer),
                                RelayFrame::Data { peer: Some(peer), data } => {
                                    self.on_data(&peer, &data);
                                }
                                RelayFrame::Error { code, message } => {
                                    tracing::debug!(%code, %message, "relay error");
                                }
                                _ => {}
                            }
                        }
                        Ws::Close(_) => return Err("relay fechou a conexão".into()),
                        _ => {}
                    }
                }
                cmd = rx.recv() => {
                    let Some(cmd) = cmd else { return Ok(()) };
                    self.on_cmd(cmd);
                }
                _ = ping.tick() => {
                    sink.send(Ws::Ping(Vec::new())).await.map_err(|e| e.to_string())?;
                }
            }
            for f in self.out.drain(..) {
                sink.send(frame_text(&f)).await.map_err(|e| e.to_string())?;
            }
        }
    }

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

    fn on_cmd(&mut self, cmd: HostCmd) {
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
                    let env = self
                        .envelope(&peer, message.clone())
                        .in_conversation(&conversation_id, None)
                        .with_seq(seq);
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

    fn on_data(&mut self, peer: &str, data: &str) {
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
                for (seq, body) in events {
                    if let Ok(m) = serde_json::from_value::<Message>(body) {
                        let env = self
                            .envelope(peer, m)
                            .in_conversation(&conversation_id, None)
                            .with_seq(seq);
                        self.send_env(peer, env);
                    }
                }
            }
            Message::TurnRequest {
                client_turn_id,
                conversation_id,
                text,
                attachments,
                model,
            } => {
                let found: Result<Vec<String>, String> = {
                    let state = self.state();
                    // A resent turn is answered as a duplicate; its uploads
                    // were already handed to the message.
                    if lock(&state.remote.turns).get(&client_turn_id).is_some() {
                        Ok(Vec::new())
                    } else {
                        let uploads = lock(&state.remote.uploads);
                        attachments
                            .iter()
                            .map(|a| {
                                uploads
                                    .get(&format!("{peer}/{}", a.upload_id))
                                    .and_then(|u| u.staged.clone())
                                    .ok_or_else(|| a.name.clone())
                            })
                            .collect()
                    }
                };
                let staged = match found {
                    Ok(s) => s,
                    Err(name) => {
                        self.send_msg(
                            peer,
                            Message::Error {
                                code: "upload_missing".into(),
                                message: format!(
                                    "O arquivo {name} não chegou inteiro. Envie de novo."
                                ),
                                asset_id: None,
                            },
                        );
                        return;
                    }
                };
                let app = self.app.clone();
                let peer = peer.to_string();
                tauri::async_runtime::spawn(async move {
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
                if let Err(e) =
                    self.on_upload(peer, &upload_id, &name, total_size, offset, &data, last)
                {
                    lock(&self.state().remote.uploads).remove(&format!("{peer}/{upload_id}"));
                    self.send_msg(
                        peer,
                        Message::Error {
                            code: "upload".into(),
                            message: e,
                            asset_id: None,
                        },
                    );
                }
            }
            _ => {}
        }
    }
}

impl Worker {
    /// Appends one chunk; the last one stages the file like a file picked
    /// on the computer (same size limits and kinds).
    #[allow(clippy::too_many_arguments)]
    fn on_upload(
        &mut self,
        peer: &str,
        upload_id: &str,
        name: &str,
        total: u64,
        offset: u64,
        data: &str,
        last: bool,
    ) -> Result<(), String> {
        use std::io::Write;
        if total > MAX_UPLOAD_BYTES {
            return Err("Arquivo grande demais (máximo 50 MB).".into());
        }
        let bytes = buro_remote_crypto::unb64(data).map_err(|_| "Bloco inválido.".to_string())?;
        if bytes.len() > rp::ASSET_CHUNK_BYTES {
            return Err("Bloco grande demais.".into());
        }
        let key = format!("{peer}/{upload_id}");
        let state = self.state();
        let mut uploads = lock(&state.remote.uploads);
        if !uploads.contains_key(&key) {
            if offset != 0 {
                return Err("Envio fora de ordem. Envie o arquivo de novo.".into());
            }
            let mine = uploads
                .keys()
                .filter(|k| k.starts_with(&format!("{peer}/")))
                .count();
            if mine >= MAX_UPLOADS_PER_PHONE {
                if let Some(k) = upload_to_evict(&uploads, peer) {
                    if let Some(u) = uploads.remove(&k) {
                        let _ = std::fs::remove_file(&u.path);
                    }
                }
            }
            let dir = state.paths.data_dir.join("remote-uploads");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let safe = crate::attachments::sanitize_name(name);
            let path = dir.join(format!("{}-{safe}", uuid::Uuid::new_v4()));
            uploads.insert(
                key.clone(),
                Upload {
                    path,
                    name: safe,
                    total,
                    received: 0,
                    staged: None,
                    started: std::time::Instant::now(),
                },
            );
        }
        let Some(u) = uploads.get_mut(&key) else {
            return Err("Envio perdido.".into());
        };
        if u.staged.is_some() || offset != u.received || u.received + bytes.len() as u64 > u.total {
            return Err("Envio fora de ordem. Envie o arquivo de novo.".into());
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&u.path)
            .map_err(|e| e.to_string())?;
        f.write_all(&bytes).map_err(|e| e.to_string())?;
        u.received += bytes.len() as u64;
        if last {
            if u.received != u.total {
                return Err("O arquivo chegou incompleto.".into());
            }
            // Voice messages (AAC/M4A) become WAV for the speech engine.
            let (src, name) = if super::audio::needs_conversion(&u.name) {
                let wav = u.path.with_extension("wav");
                let converted = super::audio::to_wav(&u.path, &wav);
                let _ = std::fs::remove_file(&u.path);
                converted?;
                let stem = std::path::Path::new(&u.name)
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "audio".into());
                (wav, format!("{stem}.wav"))
            } else {
                (u.path.clone(), u.name.clone())
            };
            let staged =
                crate::attachments::stage_received(&state, &src, &name).map_err(|e| e.message)?;
            let _ = std::fs::remove_file(&src);
            u.staged = Some(staged.id);
        }
        Ok(())
    }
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

fn get_messages(app: &AppHandle, conversation_id: &str) -> Message {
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
    if state
        .generations
        .lock()
        .map(|g| g.contains_key(&cid))
        .unwrap_or(false)
    {
        fail("busy", "O BURO ainda está respondendo nesta conversa.");
        return;
    }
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
                let prefix = format!("{peer}/");
                lock(&rt.uploads).retain(|k, u| {
                    !(k.starts_with(&prefix)
                        && u.staged.as_ref().is_some_and(|s| attachments.contains(s)))
                });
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
    let send = move |ev: ChatEvent| crate::image::emit_global(&app_for_emit, &cid_for_emit, ev);
    let team_turn = if model.is_none() {
        crate::guru::run_turn(&app, &state, &cid, user_message.clone(), &send).await
    } else {
        None
    };
    let result = match team_turn {
        Some(r) => r,
        None => orchestrate(&app, &state, cid.clone(), user_message, model, &send).await,
    };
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
    use std::time::{Duration, Instant};

    fn upload(staged: bool, started: Instant) -> Upload {
        Upload {
            path: std::path::PathBuf::from("x"),
            name: "x".into(),
            total: 1,
            received: u64::from(staged),
            staged: staged.then(|| "s".to_string()),
            started,
        }
    }

    #[test]
    fn evicts_oldest_unfinished_upload_then_oldest() {
        let t = Instant::now();
        let at = |s| t + Duration::from_secs(s);
        let mut m = HashMap::new();
        for i in 0..9u64 {
            m.insert(format!("p/done-{i}"), upload(true, at(i + 10)));
        }
        m.insert("p/abandoned".into(), upload(false, at(5)));
        m.insert("other/old".into(), upload(false, at(0)));
        assert_eq!(upload_to_evict(&m, "p").as_deref(), Some("p/abandoned"));
        m.remove("p/abandoned");
        assert_eq!(upload_to_evict(&m, "p").as_deref(), Some("p/done-0"));
        assert_eq!(upload_to_evict(&m, "nobody"), None);
    }
}
