//! WhatsApp connector (unofficial). BURO links to the person's WhatsApp as
//! a companion device (the multi-device protocol WhatsApp Web uses), via
//! the `whatsapp-rust` library compiled into the app: no sidecar, no open
//! port, outbound connections only. The session keys live in
//! `<data>/whatsapp/session.db`, never in the log or the settings.
//!
//! By default only the "message yourself" chat is served. The person can
//! widen it to an explicit list of numbers or to every one-to-one chat;
//! groups are never answered. Messages from contacts other than the owner
//! run as *guest* conversations: plain chat only (no agent, memory, tasks,
//! settings, internet or the owner's data). Every reply starts with
//! `[BURO]`, which is also how BURO recognises (and skips) its own messages.

use crate::commands::chat::ChatEvent;
use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_agent::AgentEvent;
use buro_conversations::{MessageStatus, Role};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, State};
use tokio_util::sync::CancellationToken;
use whatsapp_rust::prelude::*;

pub const CONFIG_KEY: &str = "connections.whatsapp";
/// Starts every message BURO sends, so its own messages are never answered.
pub const PREFIX: &str = "[BURO]";
const CHUNK_CHARS: usize = 3500;
const MAX_INPUT_CHARS: usize = 8000;
/// Older messages (queued while the PC was off) are not answered. Telegram
/// uses the same rule.
pub(crate) const MAX_AGE: Duration = Duration::from_secs(10 * 60);
const SENT_MEMORY: usize = 256;

/// Who BURO answers on WhatsApp.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WhatsAppScope {
    /// Only the "message yourself" chat.
    #[default]
    SelfOnly,
    /// The person and the numbers in the list.
    Allowlist,
    /// The person and every one-to-one chat (never groups).
    AllContacts,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AllowedContact {
    /// Digits only, with country code.
    pub number: String,
    pub name: String,
}

/// A WhatsApp chat BURO has answered, and its BURO conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WhatsAppChat {
    /// `self` or the contact's number.
    pub key: String,
    pub name: String,
    /// Where replies go (a WhatsApp JID).
    pub jid: String,
    pub conversation_id: String,
    /// A contact other than the owner: restricted, plain chat only.
    pub guest: bool,
}

/// Non-secret connector state (the session keys are in the data folder).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WhatsAppConfig {
    pub enabled: bool,
    pub scope: WhatsAppScope,
    pub allowed: Vec<AllowedContact>,
    pub chats: Vec<WhatsAppChat>,
    /// The linked account's number (digits).
    pub account: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    #[default]
    Off,
    Starting,
    /// Waiting for the QR code to be scanned.
    Qr,
    Connected,
    Reconnecting,
}

/// Runtime state kept in `AppState`.
#[derive(Default)]
pub struct WhatsAppRuntime {
    worker: std::sync::Mutex<Option<CancellationToken>>,
    phase: std::sync::Mutex<Phase>,
    qr: std::sync::Mutex<Option<(String, Instant, Duration)>>,
    client: std::sync::Mutex<Option<Arc<Client>>>,
    last_error: std::sync::Mutex<Option<String>>,
    /// Ids of messages BURO sent (a second guard against answering itself).
    sent: std::sync::Mutex<VecDeque<String>>,
    /// sha256 of the voice notes BURO sent: they carry no `[BURO]` prefix,
    /// so this is how its own audio in the self-chat is skipped.
    sent_audio: std::sync::Mutex<VecDeque<[u8; 32]>>,
    /// "SIM/NÃO" questions waiting in the owner's chat.
    confirms: crate::channel_media::ParkedConfirms,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsAppStatus {
    pub enabled: bool,
    pub phase: Phase,
    pub has_session: bool,
    pub account: Option<String>,
    /// QR code as rows of '0'/'1' (empty when there is none).
    pub qr: Vec<String>,
    pub qr_seconds_left: Option<u64>,
    pub scope: WhatsAppScope,
    pub allowed: Vec<AllowedContact>,
    pub chats: Vec<WhatsAppChat>,
    pub last_error: Option<String>,
}

// ----------------------------------------------------------------- routing

/// What BURO knows about an incoming message, for [`route`].
#[derive(Debug, Clone, Default)]
pub struct Inbound {
    pub is_group: bool,
    pub is_from_me: bool,
    /// The chat is a person (phone number or LID), not a group/broadcast.
    pub chat_is_user: bool,
    pub chat_user: String,
    /// The other person's phone number, when known.
    pub contact_number: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    SelfChat,
    Contact { number: String },
    Ignore(&'static str),
}

/// Decides whether a message is answered. Pure, so it is tested below.
pub fn route(m: &Inbound, own: &[String], cfg: &WhatsAppConfig) -> Route {
    if m.is_group || !m.chat_is_user {
        return Route::Ignore("group");
    }
    if m.text.trim_start().starts_with(PREFIX) {
        return Route::Ignore("own_reply");
    }
    let is_self = own.iter().any(|u| !u.is_empty() && *u == m.chat_user);
    if m.is_from_me {
        // The person writing to someone else from their phone.
        return if is_self {
            Route::SelfChat
        } else {
            Route::Ignore("outgoing")
        };
    }
    if is_self {
        return Route::Ignore("outgoing");
    }
    let Some(number) = m.contact_number.as_deref().map(digits) else {
        return Route::Ignore("unknown_number");
    };
    match cfg.scope {
        WhatsAppScope::SelfOnly => Route::Ignore("scope"),
        WhatsAppScope::Allowlist
            if !cfg.allowed.iter().any(|a| same_number(&a.number, &number)) =>
        {
            Route::Ignore("not_allowed")
        }
        _ => Route::Contact { number },
    }
}

pub fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// Equal numbers, also when one Brazilian mobile has the extra 9 and the
/// other does not (older WhatsApp accounts keep the 8-digit form).
pub fn same_number(a: &str, b: &str) -> bool {
    let (a, b) = (digits(a), digits(b));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let br = |long: &str, short: &str| {
        long.len() == 13
            && short.len() == 12
            && long.starts_with("55")
            && short.starts_with("55")
            && long.as_bytes()[4] == b'9'
            && format!("{}{}", &long[..4], &long[5..]) == short
    };
    br(&a, &b) || br(&b, &a)
}

/// Markdown → WhatsApp formatting: `**bold**` → `*bold*`, headings bold.
pub fn markdown_to_whatsapp(md: &str) -> String {
    let mut out = Vec::new();
    let mut in_code = false;
    for line in md.split('\n') {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            out.push("```".to_string());
            continue;
        }
        if in_code {
            out.push(line.to_string());
            continue;
        }
        let trimmed = line.trim_start();
        let body = if trimmed.starts_with('#') {
            let t = trimmed.trim_start_matches('#').trim();
            if t.is_empty() {
                String::new()
            } else {
                format!("*{}*", t.replace("**", ""))
            }
        } else {
            line.replace("**", "*")
        };
        out.push(body);
    }
    out.join("\n").trim().to_string()
}

fn mask(number: &str) -> String {
    let d = digits(number);
    if d.len() <= 4 {
        return d;
    }
    format!("…{}", &d[d.len() - 4..])
}

// ----------------------------------------------------------------- helpers

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn session_dir(state: &AppState) -> PathBuf {
    state.paths.data_dir.join("whatsapp")
}

fn config(state: &AppState) -> CmdResult<WhatsAppConfig> {
    Ok(state
        .store()?
        .get_setting::<WhatsAppConfig>(CONFIG_KEY)?
        .unwrap_or_default())
}

fn save_config(state: &AppState, c: &WhatsAppConfig) -> CmdResult<()> {
    state.store()?.set_setting(CONFIG_KEY, c)?;
    Ok(())
}

fn set_error(state: &AppState, e: Option<String>) {
    *lock(&state.whatsapp.last_error) = e;
}

fn set_phase(state: &AppState, p: Phase) {
    *lock(&state.whatsapp.phase) = p;
}

/// Audit without message content; numbers are masked.
fn audit(state: &AppState, action: &str, target: &str, decision: &str) {
    if let Ok(store) = state.store() {
        let _ = store.audit("whatsapp", action, Some(target), decision, None);
    }
}

/// Is this BURO conversation a WhatsApp contact other than the owner?
/// Such conversations get plain chat only (see `orchestrate`).
pub fn is_guest(state: &AppState, conversation_id: &str) -> bool {
    config(state)
        .map(|c| {
            c.chats
                .iter()
                .any(|ch| ch.guest && ch.conversation_id == conversation_id)
        })
        .unwrap_or(false)
}

fn remember_sent(state: &AppState, id: String) {
    let mut s = lock(&state.whatsapp.sent);
    s.push_back(id);
    while s.len() > SENT_MEMORY {
        s.pop_front();
    }
}

fn was_sent(state: &AppState, id: &str) -> bool {
    lock(&state.whatsapp.sent).iter().any(|x| x == id)
}

fn remember_sent_audio(state: &AppState, sha: [u8; 32]) {
    let mut s = lock(&state.whatsapp.sent_audio);
    s.push_back(sha);
    while s.len() > SENT_MEMORY {
        s.pop_front();
    }
}

/// Is this voice note one BURO sent? Pure, so it is tested below.
fn is_own_audio(sent: &VecDeque<[u8; 32]>, from_me: bool, sha: Option<&[u8]>) -> bool {
    from_me && sha.is_some_and(|h| sent.iter().any(|s| s.as_slice() == h))
}

// ------------------------------------------------------------------ worker

/// Starts the connector at launch when it is on and a session exists.
pub fn start_if_configured(app: &AppHandle) {
    let state = app.state::<AppState>();
    let enabled = config(&state).map(|c| c.enabled).unwrap_or(false);
    if enabled && session_dir(&state).join("session.db").exists() {
        start_worker(app);
    }
}

fn start_worker(app: &AppHandle) {
    let state = app.state::<AppState>();
    let cancel = CancellationToken::new();
    if let Some(prev) = lock(&state.whatsapp.worker).replace(cancel.clone()) {
        prev.cancel();
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        run_worker(app, cancel).await;
    });
}

fn stop_worker(state: &AppState) {
    if let Some(c) = lock(&state.whatsapp.worker).take() {
        c.cancel();
    }
}

fn worker_running(state: &AppState) -> bool {
    lock(&state.whatsapp.worker)
        .as_ref()
        .is_some_and(|c| !c.is_cancelled())
}

enum Exit {
    Stopped,
    LoggedOut,
    Ended,
}

async fn run_worker(app: AppHandle, cancel: CancellationToken) {
    let state = app.state::<AppState>();
    set_phase(&state, Phase::Starting);
    let dir = session_dir(&state);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        set_error(
            &state,
            Some(format!("Não consegui criar a pasta da sessão: {e}")),
        );
        set_phase(&state, Phase::Off);
        return;
    }
    let db = dir.join("session.db");
    let store = match SqliteStore::new(&db.to_string_lossy()).await {
        Ok(s) => s,
        Err(e) => {
            set_error(
                &state,
                Some(format!("Não consegui abrir a sessão do WhatsApp: {e}")),
            );
            set_phase(&state, Phase::Off);
            return;
        }
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(Arc<Event>, Arc<Client>)>();
    let bot = Bot::builder()
        .with_backend(store)
        .skip_history_sync()
        .with_device_props(
            whatsapp_rust::wacore::store::device::DevicePropsOverride::new().with_os("BURO"),
        )
        .on_event(move |ev, client| {
            let tx = tx.clone();
            async move {
                let _ = tx.send((ev, client));
            }
        })
        .build()
        .await;
    let bot = match bot {
        Ok(b) => b,
        Err(e) => {
            set_error(
                &state,
                Some(format!("Não consegui iniciar o WhatsApp: {e}")),
            );
            set_phase(&state, Phase::Off);
            return;
        }
    };
    let mut handle = bot.spawn();
    let client = handle.client();
    *lock(&state.whatsapp.client) = Some(client.clone());
    tracing::info!("whatsapp connector started");

    let mut exit = Exit::Ended;
    let mut finished = false;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => { exit = Exit::Stopped; break; }
            _ = &mut handle => { finished = true; break; }
            Some((ev, c)) = rx.recv() => {
                if let Some(e) = on_event(&app, &ev, c).await {
                    exit = e;
                    break;
                }
            }
        }
    }
    if !finished {
        client.disconnect().await;
        let _ = tokio::time::timeout(Duration::from_secs(10), &mut handle).await;
    }
    drop(handle);
    drop(client);
    *lock(&state.whatsapp.client) = None;
    *lock(&state.whatsapp.qr) = None;
    set_phase(&state, Phase::Off);
    match exit {
        Exit::LoggedOut => {
            // Unlinked on the phone: the keys are useless now.
            let _ = remove_session_files(&state).await;
            if let Ok(mut cfg) = config(&state) {
                cfg.enabled = false;
                cfg.account = None;
                let _ = save_config(&state, &cfg);
            }
            audit(&state, "whatsapp.logged_out", "", "allowed");
            set_error(
                &state,
                Some(
                    "O WhatsApp desconectou o BURO (aparelho removido no celular ou sessão encerrada). \
                     Ative de novo para gerar outro QR."
                        .into(),
                ),
            );
        }
        Exit::Ended => {
            if let Ok(mut cfg) = config(&state) {
                if cfg.account.is_none() {
                    // QR codes ran out without a scan.
                    cfg.enabled = false;
                    let _ = save_config(&state, &cfg);
                    set_error(
                        &state,
                        Some(
                            "O QR expirou sem ser lido. Clique em Conectar para gerar outro."
                                .into(),
                        ),
                    );
                }
            }
        }
        Exit::Stopped => {}
    }
    // Not running any more (a newer worker has its own token).
    cancel.cancel();
    tracing::info!("whatsapp connector stopped");
}

/// Handles one library event. Returns how the worker should end, if it should.
async fn on_event(app: &AppHandle, ev: &Event, client: Arc<Client>) -> Option<Exit> {
    let state = app.state::<AppState>();
    match ev {
        Event::PairingQrCode(qr) => {
            *lock(&state.whatsapp.qr) = Some((qr.code.clone(), Instant::now(), qr.timeout));
            set_phase(&state, Phase::Qr);
        }
        Event::PairSuccess(p) => {
            *lock(&state.whatsapp.qr) = None;
            if let Ok(mut cfg) = config(&state) {
                cfg.account = Some(p.id.user.to_string());
                let _ = save_config(&state, &cfg);
            }
            audit(&state, "whatsapp.pair", &mask(&p.id.user), "allowed");
        }
        Event::Connected(_) => {
            *lock(&state.whatsapp.qr) = None;
            set_phase(&state, Phase::Connected);
            set_error(&state, None);
            if let Some(pn) = client.pn() {
                if let Ok(mut cfg) = config(&state) {
                    if cfg.account.as_deref() != Some(pn.user.as_str()) {
                        cfg.account = Some(pn.user.to_string());
                        let _ = save_config(&state, &cfg);
                    }
                }
            }
        }
        Event::Disconnected(_) => {
            if *lock(&state.whatsapp.phase) == Phase::Connected {
                set_phase(&state, Phase::Reconnecting);
            }
        }
        Event::LoggedOut(_) => return Some(Exit::LoggedOut),
        Event::PairingQrCodesExhausted(_) => return Some(Exit::Ended),
        Event::TemporaryBan(b) => {
            set_error(
                &state,
                Some(format!(
                    "O WhatsApp restringiu esta conta temporariamente ({} min). Use um número dedicado ao BURO.",
                    b.expire.num_minutes()
                )),
            );
        }
        Event::ConnectFailure(f) => {
            set_error(
                &state,
                Some(format!("WhatsApp recusou a conexão: {:?}", f.reason)),
            );
        }
        Event::ClientOutdated(_) => {
            set_error(
                &state,
                Some("O WhatsApp exige uma versão mais nova do conector. Atualize o BURO.".into()),
            );
        }
        _ => {
            for m in ev.messages() {
                handle_message(app, &client, m).await;
            }
        }
    }
    None
}

async fn handle_message(app: &AppHandle, client: &Arc<Client>, m: &InboundMessage) {
    let state = app.state::<AppState>();
    let info = &m.info;
    let age = chrono::Utc::now().signed_duration_since(info.timestamp);
    if age.num_seconds() > MAX_AGE.as_secs() as i64 || was_sent(&state, &info.id) {
        return;
    }
    let Ok(cfg) = config(&state) else { return };
    if !cfg.enabled {
        return;
    }
    let src = &info.source;
    let chat = &src.chat;
    let text = m
        .message
        .text_content()
        .or_else(|| m.message.get_caption())
        .unwrap_or_default()
        .to_string();
    // A voice note (or another audio).
    let audio = m
        .message
        .get_base_message()
        .audio_message
        .as_option()
        .cloned();
    if let Some(a) = &audio {
        if is_own_audio(
            &lock(&state.whatsapp.sent_audio),
            src.is_from_me,
            a.file_sha256.as_deref(),
        ) {
            return;
        }
    }
    // The other person's number: the chat itself, or the phone number
    // behind a LID chat.
    let contact_number = if src.is_from_me {
        None
    } else if chat.is_pn() {
        Some(chat.user.to_string())
    } else if let Some(alt) = src.sender_alt.as_ref().filter(|j| j.is_pn()) {
        Some(alt.user.to_string())
    } else if chat.is_lid() {
        client
            .get_lid_pn_entry(chat)
            .await
            .ok()
            .flatten()
            .map(|e| e.phone_number.to_string())
    } else {
        None
    };
    let own: Vec<String> = [client.pn(), client.lid()]
        .into_iter()
        .flatten()
        .map(|j| j.user.to_string())
        .collect();
    let inbound = Inbound {
        is_group: src.is_group,
        is_from_me: src.is_from_me,
        chat_is_user: chat.is_pn() || chat.is_lid(),
        chat_user: chat.user.to_string(),
        contact_number,
        text: text.clone(),
    };
    let (key, name, guest) = match route(&inbound, &own, &cfg) {
        Route::SelfChat => ("self".to_string(), "Você".to_string(), false),
        Route::Contact { number } => {
            let name = cfg
                .allowed
                .iter()
                .find(|a| same_number(&a.number, &number))
                .map(|a| a.name.clone())
                .filter(|n| !n.trim().is_empty())
                .or_else(|| Some(info.push_name.clone()).filter(|n| !n.trim().is_empty()))
                .unwrap_or_else(|| format!("+{number}"));
            (number, name, true)
        }
        Route::Ignore(reason) => {
            if matches!(reason, "scope" | "not_allowed" | "unknown_number") {
                let who = inbound
                    .contact_number
                    .as_deref()
                    .map(mask)
                    .unwrap_or_default();
                audit(
                    &state,
                    "whatsapp.message",
                    &who,
                    &format!("denied_{reason}"),
                );
            }
            return;
        }
    };
    let jid = chat.to_non_ad();
    let text = text.trim().to_string();
    let audio = audio.filter(|_| text.is_empty());
    if text.is_empty() && audio.is_none() {
        send_text(
            &state,
            client,
            &jid,
            crate::channel_media::ONLY_TEXT_AND_VOICE,
        )
        .await;
        return;
    }
    let link = WhatsAppChat {
        key: key.clone(),
        name,
        jid: jid.to_string(),
        conversation_id: cfg
            .chats
            .iter()
            .find(|c| c.key == key)
            .map(|c| c.conversation_id.clone())
            .unwrap_or_default(),
        guest,
    };
    if text == "/parar" || text == "/stop" {
        let token = lock(&state.generations).get(&link.conversation_id).cloned();
        if let Some(t) = token {
            t.cancel();
        }
        send_text(&state, client, &jid, "Parei.").await;
        return;
    }
    audit(
        &state,
        "whatsapp.message",
        if guest { "contato" } else { "self" },
        "allowed",
    );
    // The owner's "SIM/NÃO" to a question that replaced a media card (a
    // voice note is checked once transcribed). Any other text disarms it.
    let confirm = if guest || audio.is_some() {
        None
    } else {
        crate::channel_media::take_answer(&state, &state.whatsapp.confirms, &key, &text)
    };
    let app = app.clone();
    let client = client.clone();
    // Each message runs on its own task so events keep flowing.
    tauri::async_runtime::spawn(async move {
        if let Some((parked, reply)) = confirm {
            let yes = reply == crate::channel_media::Reply::Yes;
            let mut link = link;
            link.conversation_id = parked.conversation_id.clone();
            answer(app, client, jid, link, Turn::Confirm { parked, yes }).await;
        } else if let Some(a) = audio {
            voice_message(app, client, jid, link, a).await;
        } else {
            let text = text.chars().take(MAX_INPUT_CHARS).collect();
            answer(app, client, jid, link, Turn::Text(text)).await;
        }
    });
}

/// A voice note: speech recognition is made ready (installed now for the
/// owner when missing), the audio is transcribed and answered as a voice
/// turn.
async fn voice_message(
    app: AppHandle,
    client: Arc<Client>,
    jid: Jid,
    link: WhatsAppChat,
    a: whatsapp_rust::waproto::whatsapp::message::AudioMessage,
) {
    use crate::channel_media as cm;
    let state = app.state::<AppState>();
    if !cm::within_limits(a.seconds, a.file_length) {
        send_text(&state, &client, &jid, cm::TOO_LONG).await;
        return;
    }
    let say = {
        let app = app.clone();
        let client = client.clone();
        let jid = jid.clone();
        move |t: String| {
            let app = app.clone();
            let client = client.clone();
            let jid = jid.clone();
            tauri::async_runtime::spawn(async move {
                send_text(&app.state::<AppState>(), &client, &jid, &t).await;
            });
        }
    };
    if let Err(reply) = cm::ready_to_listen(&app, &state, "whatsapp", !link.guest, &say).await {
        send_text(&state, &client, &jid, &reply).await;
        return;
    }
    // Streamed into a capped buffer: the declared size (or its absence)
    // is the sender's word, this is the bound.
    let bytes = match client
        .download_to_writer(&a, cm::CappedBuffer::new(cm::MAX_VOICE_BYTES))
        .await
    {
        Ok(b) => b.into_inner(),
        Err(e) => {
            tracing::warn!(error = %e, "whatsapp voice note download failed");
            send_text(&state, &client, &jid, cm::NOT_UNDERSTOOD).await;
            return;
        }
    };
    let text = match cm::transcribe(&state, bytes).await {
        Ok(t) if !t.is_empty() => t,
        Ok(_) => {
            send_text(&state, &client, &jid, cm::NOT_UNDERSTOOD).await;
            return;
        }
        Err(reply) => {
            send_text(&state, &client, &jid, &reply).await;
            return;
        }
    };
    // "Sim" said out loud answers a waiting question too.
    let confirm = if link.guest {
        None
    } else {
        cm::take_answer(&state, &state.whatsapp.confirms, &link.key, &text)
    };
    if let Some((parked, reply)) = confirm {
        let mut link = link;
        link.conversation_id = parked.conversation_id.clone();
        let turn = Turn::Confirm {
            parked,
            yes: reply == cm::Reply::Yes,
        };
        answer(app, client, jid, link, turn).await;
        return;
    }
    let text = text.chars().take(MAX_INPUT_CHARS).collect();
    answer(app, client, jid, link, Turn::Voice(text)).await;
}

/// What a channel turn answers.
enum Turn {
    /// A text message: text reply.
    Text(String),
    /// A transcribed voice note: voice reply (see `channel_media::reply_mode`).
    Voice(String),
    /// The owner's "SIM" or "NÃO" to a parked media card.
    Confirm {
        parked: crate::channel_media::Parked,
        yes: bool,
    },
}

impl whatsapp_rust::download::DownloadWriter for crate::channel_media::CappedBuffer {
    fn truncate(&mut self, len: u64) -> std::io::Result<()> {
        crate::channel_media::CappedBuffer::truncate(self, len);
        Ok(())
    }
}

/// Sends text with the `[BURO]` prefix, split into readable chunks.
async fn send_text(state: &AppState, client: &Client, jid: &Jid, text: &str) {
    for chunk in crate::telegram::split_chunks(&markdown_to_whatsapp(text), CHUNK_CHARS) {
        match client
            .send_text(jid.clone(), format!("{PREFIX} {chunk}"))
            .await
        {
            Ok(r) => remember_sent(state, r.message_id),
            Err(e) => {
                tracing::warn!(error = %e, "whatsapp send failed");
                return;
            }
        }
    }
}

async fn send_file(
    state: &AppState,
    client: &Client,
    jid: &Jid,
    path: &std::path::Path,
    video: bool,
    caption: &str,
) -> Result<(), String> {
    use whatsapp_rust::download::MediaType;
    use whatsapp_rust::media;
    let bytes = tokio::fs::read(path).await.map_err(|e| e.to_string())?;
    let caption = Some(format!(
        "{PREFIX} {}",
        caption.chars().take(900).collect::<String>()
    ));
    let message = if video {
        // Generated videos are WebM, which WhatsApp does not play inline:
        // send them as a document.
        let up = client
            .upload(bytes, MediaType::Document, Default::default())
            .await
            .map_err(|e| e.to_string())?;
        media::document_message(
            up,
            media::DocumentOptions {
                mimetype: Some("video/webm".into()),
                file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()),
                caption,
                ..Default::default()
            },
        )
    } else {
        let mime = match path.extension().and_then(|e| e.to_str()) {
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("webp") => "image/webp",
            _ => "image/png",
        };
        let up = client
            .upload(bytes, MediaType::Image, Default::default())
            .await
            .map_err(|e| e.to_string())?;
        media::image_message(
            up,
            media::ImageOptions {
                caption,
                mimetype: Some(mime.into()),
                ..Default::default()
            },
        )
    };
    let r = client
        .send_message(jid.clone(), message)
        .await
        .map_err(|e| e.to_string())?;
    remember_sent(state, r.message_id);
    Ok(())
}

/// Sends a WAV (Piper's output) as a WhatsApp voice note (Ogg/Opus, ptt).
async fn send_voice(
    state: &AppState,
    client: &Client,
    jid: &Jid,
    wav: &std::path::Path,
) -> Result<(), String> {
    use whatsapp_rust::download::MediaType;
    use whatsapp_rust::media;
    let (ogg, note) = crate::channel_media::voice_note_from_wav(wav).await?;
    let _ = std::fs::remove_file(&ogg);
    let up = client
        .upload(note.ogg, MediaType::Audio, Default::default())
        .await
        .map_err(|e| e.to_string())?;
    // Remembered before sending: the self-chat echo may arrive first.
    remember_sent_audio(state, up.file_sha256);
    let message = media::audio_message(
        up,
        media::AudioOptions {
            mimetype: Some("audio/ogg; codecs=opus".into()),
            duration_seconds: Some(note.seconds),
            ptt: Some(true),
            waveform: Some(note.waveform),
            ..Default::default()
        },
    );
    let r = client
        .send_message(jid.clone(), message)
        .await
        .map_err(|e| e.to_string())?;
    remember_sent(state, r.message_id);
    Ok(())
}

enum Outgoing {
    Text(String),
    File {
        video: bool,
        path: PathBuf,
        caption: String,
    },
    /// A voice note from this WAV; `fallback` is sent if it cannot be.
    Voice {
        wav: PathBuf,
        fallback: Option<String>,
    },
}

fn conversation_for(state: &AppState, link: &WhatsAppChat) -> CmdResult<String> {
    if !link.conversation_id.is_empty()
        && state
            .store()?
            .get_conversation(&link.conversation_id)
            .is_ok()
    {
        return Ok(link.conversation_id.clone());
    }
    // New chat, or its conversation was deleted in the app.
    let conv = state
        .store()?
        .create_conversation(&format!("WhatsApp · {}", link.name))?;
    let mut cfg = config(state)?;
    cfg.chats.retain(|c| c.key != link.key);
    cfg.chats.push(WhatsAppChat {
        conversation_id: conv.id.clone(),
        ..link.clone()
    });
    save_config(state, &cfg)?;
    Ok(conv.id)
}

async fn answer(app: AppHandle, client: Arc<Client>, jid: Jid, link: WhatsAppChat, turn: Turn) {
    let state = app.state::<AppState>();
    let conversation_id = match conversation_for(&state, &link) {
        Ok(c) => c,
        Err(e) => {
            send_text(&state, &client, &jid, &format!("Erro: {}", e.message)).await;
            return;
        }
    };
    let (text, voice_in) = match &turn {
        Turn::Text(t) => (Some(t.clone()), false),
        Turn::Voice(t) => (Some(t.clone()), true),
        Turn::Confirm { .. } => (None, false),
    };
    let user_message = match text {
        Some(text) => match state.store().and_then(|s| {
            Ok(s.add_message(&conversation_id, Role::User, &text, MessageStatus::Complete)?)
        }) {
            Ok(m) => Some(m),
            Err(e) => {
                send_text(&state, &client, &jid, &format!("Erro: {}", e.message)).await;
                return;
            }
        },
        None => None,
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Outgoing>();
    let done = CancellationToken::new();
    // "digitando…" while BURO works.
    let typing = {
        let client = client.clone();
        let jid = jid.clone();
        let done = done.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                let _ = client.chatstate().send_composing(&jid).await;
                tokio::select! {
                    _ = done.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(8)) => {}
                }
            }
            let _ = client.chatstate().send_paused(&jid).await;
        })
    };
    let sender = {
        let app = app.clone();
        let client = client.clone();
        let jid = jid.clone();
        tauri::async_runtime::spawn(async move {
            let state = app.state::<AppState>();
            while let Some(item) = rx.recv().await {
                match item {
                    Outgoing::Text(t) => send_text(&state, &client, &jid, &t).await,
                    Outgoing::File {
                        video,
                        path,
                        caption,
                    } => {
                        if let Err(e) =
                            send_file(&state, &client, &jid, &path, video, &caption).await
                        {
                            tracing::warn!(error = %e, "whatsapp media send failed");
                            send_text(
                                &state,
                                &client,
                                &jid,
                                "Gerei o arquivo, mas não consegui enviá-lo por aqui. Ele está no BURO do computador.",
                            )
                            .await;
                        }
                    }
                    Outgoing::Voice { wav, fallback } => {
                        if let Err(e) = send_voice(&state, &client, &jid, &wav).await {
                            tracing::warn!(error = %e, "whatsapp voice note send failed");
                            if let Some(t) = fallback {
                                send_text(&state, &client, &jid, &t).await;
                            }
                        }
                    }
                }
            }
        })
    };

    let app_for_emit = app.clone();
    let cid = conversation_id.clone();
    let (window, window_cid) = (app.clone(), conversation_id.clone());
    let events = crate::delta_batch::DeltaBatcher::new(move |ev| {
        crate::image::emit_global(&window, &window_cid, ev)
    });
    let notices = crate::telegram::NoticeFilter::default();
    // A voice turn holds the answer to send it as a voice note at the end.
    let held: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let spoken = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tx_after = tx.clone();
    let (held_in, spoken_in) = (held.clone(), spoken.clone());
    let chat_key = link.key.clone();
    let owner = !link.guest;
    let send = move |ev: ChatEvent| {
        // Mirror everything to the desktop window.
        events.send(ev.clone());
        let state = app_for_emit.state::<AppState>();
        match ev {
            ChatEvent::Notice { message } => {
                use crate::channel_media::{audio_asset_path, notice_action, NoticeAction};
                let meta = message.meta.clone().unwrap_or(Value::Null);
                match notice_action(owner, &meta) {
                    // A media card: the owner answers it here with SIM/NÃO.
                    NoticeAction::Ask {
                        question,
                        pending_id,
                    } => {
                        state.whatsapp.confirms.park(
                            &chat_key,
                            &pending_id,
                            &cid,
                            &message.id,
                            Instant::now(),
                        );
                        let _ = tx.send(Outgoing::Text(question));
                    }
                    // "Me mande um áudio": the answer's audio as a voice note.
                    NoticeAction::Audio { asset_id } => match audio_asset_path(&state, &asset_id) {
                        Some(wav) => {
                            spoken_in.store(true, std::sync::atomic::Ordering::Relaxed);
                            let _ = tx.send(Outgoing::Voice {
                                wav,
                                fallback: None,
                            });
                        }
                        None => {
                            if notices.should_send(&message) {
                                let _ = tx.send(Outgoing::Text(message.content));
                            }
                        }
                    },
                    NoticeAction::Other => {
                        if notices.should_send(&message) {
                            let _ = tx.send(Outgoing::Text(message.content));
                        }
                    }
                }
            }
            // Approvals are answered on the PC or the BURO phone app, never
            // here: a WhatsApp message is easy to spoof or send by mistake.
            ChatEvent::Agent {
                event: AgentEvent::ApprovalRequired(a),
                ..
            } => {
                let _ = tx.send(Outgoing::Text(format!(
                    "Preciso da sua autorização para continuar: {}. Autorize ou negue no BURO do computador \
                     ou no app BURO do celular.",
                    a.summary
                )));
            }
            ChatEvent::Finished { message }
            | ChatEvent::Failed {
                message: Some(message),
                ..
            } => {
                let meta = message.meta.clone().unwrap_or(Value::Null);
                let kind = meta.get("type").and_then(Value::as_str).unwrap_or("");
                let asset = meta
                    .get("assetId")
                    .and_then(Value::as_str)
                    .and_then(|id| state.store().ok()?.get_asset(id).ok());
                match (kind, asset) {
                    ("image" | "video", Some(a)) => {
                        let _ = tx.send(Outgoing::File {
                            video: kind == "video",
                            path: a.path.into(),
                            caption: message.content.clone(),
                        });
                    }
                    _ => {
                        if let Some(body) = crate::telegram::reply_text(&message) {
                            if !crate::telegram::was_cut(&message)
                                && crate::channel_media::hold_for_voice(voice_in, message.status)
                            {
                                if let Ok(mut h) = held_in.lock() {
                                    h.push(body);
                                }
                            } else {
                                let _ = tx.send(Outgoing::Text(body));
                            }
                        }
                    }
                }
            }
            ChatEvent::Failed {
                error,
                message: None,
                ..
            } => {
                let _ = tx.send(Outgoing::Text(format!("Não deu certo: {error}")));
            }
            _ => {}
        }
    };
    let res = match (turn, user_message) {
        (Turn::Confirm { parked, yes }, _) => {
            // Made here, not above: one still alive at the end keeps
            // `sender` waiting forever.
            let tx_ack = tx_after.clone();
            let ack = move |t: &'static str| {
                let _ = tx_ack.send(Outgoing::Text(t.into()));
            };
            let r = crate::media_confirm::confirm_from_channel(
                &app,
                &state,
                "whatsapp",
                &parked.pending_id,
                yes,
                &ack,
                &send,
            )
            .await;
            // Busy (an answer is being written): "sim" works again later.
            if matches!(&r, Err(e) if e.code == "busy") {
                state.whatsapp.confirms.restore(&link.key, parked);
            }
            r
        }
        (turn, Some(user_message)) => {
            let options = crate::commands::chat::TurnOptions {
                spoken_reply: matches!(turn, Turn::Voice(_)),
                ..Default::default()
            };
            crate::commands::chat::orchestrate_with(
                options,
                &app,
                &state,
                conversation_id.clone(),
                user_message,
                None,
                &send,
            )
            .await
        }
        (_, None) => Ok(()),
    };
    // The window gets the last text before what is told below.
    drop(send);
    // Voice in → voice out (and the text when it has code, links, tables).
    if voice_in {
        let answer_text = held.lock().map(|h| h.join("\n\n")).unwrap_or_default();
        let out = |s: crate::channel_media::Spoken| {
            let _ = tx_after.send(match s {
                crate::channel_media::Spoken::Text(t) => Outgoing::Text(t),
                crate::channel_media::Spoken::Voice { wav, fallback } => {
                    Outgoing::Voice { wav, fallback }
                }
            });
        };
        crate::channel_media::finish_voice_turn(
            &app,
            &state,
            "whatsapp",
            &conversation_id,
            !link.guest,
            &answer_text,
            spoken.load(std::sync::atomic::Ordering::Relaxed),
            &out,
        )
        .await;
    }
    drop(tx_after);
    if let Err(e) = res {
        crate::image::emit_everywhere(
            &app,
            &conversation_id,
            ChatEvent::Failed {
                code: e.code.into(),
                error: e.message.clone(),
                message: None,
            },
        );
        send_text(
            &state,
            &client,
            &jid,
            &format!("Não deu certo: {}", e.message),
        )
        .await;
    }
    done.cancel();
    let _ = typing.await;
    let _ = sender.await;
}

/// Sends text to the WhatsApp chat linked to `conversation_id`, if any and
/// connected (used by scheduled tasks). Silently does nothing otherwise.
pub async fn send_to_conversation(app: &AppHandle, conversation_id: &str, text: &str) {
    let state = app.state::<AppState>();
    let Ok(cfg) = config(&state) else { return };
    if !cfg.enabled {
        return;
    }
    let Some(chat) = cfg
        .chats
        .iter()
        .find(|c| c.conversation_id == conversation_id)
    else {
        return;
    };
    let Ok(jid) = chat.jid.parse::<Jid>() else {
        return;
    };
    let client = lock(&state.whatsapp.client).clone();
    if let Some(client) = client.filter(|c| c.is_connected()) {
        send_text(&state, &client, &jid, text).await;
    }
}

async fn remove_session_files(state: &AppState) -> std::io::Result<()> {
    let dir = session_dir(state);
    if !dir.exists() {
        return Ok(());
    }
    // The store's connections close a moment after the worker ends.
    let mut last = Ok(());
    for _ in 0..20 {
        last = std::fs::remove_dir_all(&dir);
        if last.is_ok() || !dir.exists() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    last
}

// ---------------------------------------------------------------- commands

#[tauri::command]
pub fn whatsapp_status(state: State<'_, AppState>) -> CmdResult<WhatsAppStatus> {
    status(&state)
}

fn status(state: &AppState) -> CmdResult<WhatsAppStatus> {
    let cfg = config(state)?;
    let qr = lock(&state.whatsapp.qr)
        .clone()
        .filter(|(_, at, ttl)| at.elapsed() < *ttl);
    let running = worker_running(state);
    Ok(WhatsAppStatus {
        enabled: cfg.enabled,
        phase: if running {
            *lock(&state.whatsapp.phase)
        } else {
            Phase::Off
        },
        has_session: session_dir(state).join("session.db").exists() && cfg.account.is_some(),
        account: cfg.account,
        qr_seconds_left: qr
            .as_ref()
            .map(|(_, at, ttl)| ttl.saturating_sub(at.elapsed()).as_secs()),
        qr: qr
            .map(|(code, _, _)| crate::remote::qr_rows(&code))
            .unwrap_or_default(),
        scope: cfg.scope,
        allowed: cfg.allowed,
        chats: cfg.chats,
        last_error: lock(&state.whatsapp.last_error).clone(),
    })
}

/// On: connects (showing a QR code when there is no session yet).
/// Off: disconnects and keeps the session for later.
#[tauri::command]
pub fn whatsapp_set_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> CmdResult<WhatsAppStatus> {
    let mut cfg = config(&state)?;
    cfg.enabled = enabled;
    save_config(&state, &cfg)?;
    if enabled {
        set_error(&state, None);
        if !worker_running(&state) {
            start_worker(&app);
        }
        audit(&state, "whatsapp.enable", "", "allowed");
    } else {
        stop_worker(&state);
        audit(&state, "whatsapp.disable", "", "allowed");
    }
    status(&state)
}

/// Unlinks BURO from the phone (when connected) and deletes the session
/// keys and the list of chats. The scope and the allowed numbers stay.
#[tauri::command]
pub async fn whatsapp_forget(state: State<'_, AppState>) -> CmdResult<WhatsAppStatus> {
    let client = lock(&state.whatsapp.client).clone();
    if let Some(c) = client.filter(|c| c.is_connected()) {
        let _ = tokio::time::timeout(Duration::from_secs(10), c.logout()).await;
    }
    stop_worker(&state);
    // Wait for the worker to let go of the session database.
    for _ in 0..40 {
        if lock(&state.whatsapp.client).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    remove_session_files(&state).await.map_err(|e| {
        CommandError::new(
            "whatsapp",
            format!("Não consegui apagar a sessão do WhatsApp: {e}"),
        )
    })?;
    let mut cfg = config(&state)?;
    cfg.enabled = false;
    cfg.account = None;
    cfg.chats.clear();
    save_config(&state, &cfg)?;
    set_error(&state, None);
    audit(&state, "whatsapp.forget", "", "allowed");
    status(&state)
}

#[tauri::command]
pub fn whatsapp_set_scope(
    state: State<'_, AppState>,
    scope: WhatsAppScope,
) -> CmdResult<WhatsAppStatus> {
    let mut cfg = config(&state)?;
    cfg.scope = scope;
    save_config(&state, &cfg)?;
    audit(&state, "whatsapp.scope", &format!("{scope:?}"), "allowed");
    status(&state)
}

#[tauri::command]
pub fn whatsapp_add_contact(
    state: State<'_, AppState>,
    number: String,
    name: String,
) -> CmdResult<WhatsAppStatus> {
    let number = digits(&number);
    if !(8..=15).contains(&number.len()) {
        return Err(CommandError::invalid(
            "Número inválido. Use o número completo com o código do país, por exemplo +55 11 91234-5678.",
        ));
    }
    let mut cfg = config(&state)?;
    cfg.allowed.retain(|a| !same_number(&a.number, &number));
    cfg.allowed.push(AllowedContact {
        number: number.clone(),
        name: name.trim().chars().take(60).collect(),
    });
    save_config(&state, &cfg)?;
    audit(&state, "whatsapp.allow", &mask(&number), "allowed");
    status(&state)
}

#[tauri::command]
pub fn whatsapp_remove_contact(
    state: State<'_, AppState>,
    number: String,
) -> CmdResult<WhatsAppStatus> {
    let mut cfg = config(&state)?;
    cfg.allowed.retain(|a| !same_number(&a.number, &number));
    save_config(&state, &cfg)?;
    audit(&state, "whatsapp.disallow", &mask(&number), "allowed");
    status(&state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own() -> Vec<String> {
        vec!["5511912345678".into(), "100000012345678".into()]
    }

    fn msg(from_me: bool, chat: &str, number: Option<&str>, text: &str) -> Inbound {
        Inbound {
            is_group: false,
            is_from_me: from_me,
            chat_is_user: true,
            chat_user: chat.into(),
            contact_number: number.map(Into::into),
            text: text.into(),
        }
    }

    #[test]
    fn self_chat_is_answered_by_default() {
        let cfg = WhatsAppConfig::default();
        assert_eq!(
            route(&msg(true, "5511912345678", None, "olá"), &own(), &cfg),
            Route::SelfChat
        );
        // Self-chat addressed by LID.
        assert_eq!(
            route(&msg(true, "100000012345678", None, "olá"), &own(), &cfg),
            Route::SelfChat
        );
    }

    #[test]
    fn own_replies_and_outgoing_messages_are_ignored() {
        let cfg = WhatsAppConfig::default();
        assert_eq!(
            route(
                &msg(true, "5511912345678", None, "[BURO] Oi!"),
                &own(),
                &cfg
            ),
            Route::Ignore("own_reply")
        );
        // The person talking to a friend from their phone.
        assert_eq!(
            route(&msg(true, "5521988887777", None, "oi"), &own(), &cfg),
            Route::Ignore("outgoing")
        );
    }

    #[test]
    fn other_contacts_are_ignored_by_default() {
        let cfg = WhatsAppConfig::default();
        assert_eq!(
            route(
                &msg(false, "5521988887777", Some("5521988887777"), "oi"),
                &own(),
                &cfg
            ),
            Route::Ignore("scope")
        );
    }

    #[test]
    fn allowlist_and_all_contacts() {
        let mut cfg = WhatsAppConfig {
            scope: WhatsAppScope::Allowlist,
            allowed: vec![AllowedContact {
                number: "+55 21 98888-7777".into(),
                name: "Ana".into(),
            }],
            ..Default::default()
        };
        let ana = msg(false, "200000000000001", Some("552188887777"), "oi");
        assert_eq!(
            route(&ana, &own(), &cfg),
            Route::Contact {
                number: "552188887777".into()
            }
        );
        let bob = msg(false, "5531977776666", Some("5531977776666"), "oi");
        assert_eq!(route(&bob, &own(), &cfg), Route::Ignore("not_allowed"));
        cfg.scope = WhatsAppScope::AllContacts;
        assert!(matches!(route(&bob, &own(), &cfg), Route::Contact { .. }));
        let unknown = msg(false, "200000000000002", None, "oi");
        assert_eq!(
            route(&unknown, &own(), &cfg),
            Route::Ignore("unknown_number")
        );
    }

    #[test]
    fn voice_notes_route_like_text() {
        // A voice note has no text: the owner's self-chat is served…
        let cfg = WhatsAppConfig {
            scope: WhatsAppScope::Allowlist,
            allowed: vec![AllowedContact {
                number: "5521988887777".into(),
                name: "Ana".into(),
            }],
            ..Default::default()
        };
        assert_eq!(
            route(&msg(true, "5511912345678", None, ""), &own(), &cfg),
            Route::SelfChat
        );
        // …an allowed contact is a guest (`Route::Contact`: no installs)…
        assert_eq!(
            route(
                &msg(false, "5521988887777", Some("5521988887777"), ""),
                &own(),
                &cfg
            ),
            Route::Contact {
                number: "5521988887777".into()
            }
        );
        // …and anyone else is ignored, as for text.
        assert_eq!(
            route(
                &msg(false, "5531977776666", Some("5531977776666"), ""),
                &own(),
                &cfg
            ),
            Route::Ignore("not_allowed")
        );
    }

    #[test]
    fn own_voice_notes_are_skipped() {
        let mut sent = VecDeque::new();
        sent.push_back([7u8; 32]);
        // BURO's own voice note echoed in the self-chat.
        assert!(is_own_audio(&sent, true, Some(&[7u8; 32])));
        // The owner's voice note (another hash) is answered.
        assert!(!is_own_audio(&sent, true, Some(&[8u8; 32])));
        assert!(!is_own_audio(&sent, true, None));
        // A contact's message is never "ours".
        assert!(!is_own_audio(&sent, false, Some(&[7u8; 32])));
    }

    #[test]
    fn groups_are_never_answered() {
        let cfg = WhatsAppConfig {
            scope: WhatsAppScope::AllContacts,
            ..Default::default()
        };
        let mut g = msg(false, "120363000000000000", Some("5531977776666"), "oi");
        g.is_group = true;
        assert_eq!(route(&g, &own(), &cfg), Route::Ignore("group"));
        let mut b = msg(true, "status", None, "oi");
        b.chat_is_user = false;
        assert_eq!(route(&b, &own(), &cfg), Route::Ignore("group"));
    }

    #[test]
    fn brazilian_ninth_digit_matches() {
        assert!(same_number("+55 (21) 98888-7777", "552188887777"));
        assert!(same_number("552188887777", "5521988887777"));
        assert!(!same_number("5521988887777", "5521988887776"));
        assert!(!same_number("", ""));
        assert!(same_number("14155550100", "+1 415 555 0100"));
    }

    #[test]
    fn markdown_becomes_whatsapp() {
        assert_eq!(
            markdown_to_whatsapp("## Título\n**oi** e `x`"),
            "*Título*\n*oi* e `x`"
        );
        assert_eq!(markdown_to_whatsapp("```\n**a**\n```"), "```\n**a**\n```");
        assert_eq!(mask("5511912345678"), "…5678");
    }

    #[test]
    fn config_defaults_are_safe() {
        let c: WhatsAppConfig = serde_json::from_str("{}").unwrap();
        assert!(!c.enabled);
        assert_eq!(c.scope, WhatsAppScope::SelfOnly);
        assert_eq!(
            serde_json::to_value(WhatsAppScope::AllContacts).unwrap(),
            serde_json::json!("allContacts")
        );
    }
}
