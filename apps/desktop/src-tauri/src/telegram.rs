//! Telegram connector. BURO talks to the Bot API with outbound HTTPS long
//! polling only (no open port). The bot token lives in the OS credential
//! store. Only chats paired with a one-time code are served; each paired
//! chat is a BURO conversation, and agent approvals arrive as buttons.

use crate::commands::chat::{strip_thinking, ChatEvent};
use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_agent::{AgentEvent, ApprovalAnswer};
use buro_conversations::{MessageStatus, Role};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, State};
use tokio_util::sync::CancellationToken;

const SECRET_NAME: &str = "telegram-bot-token";
pub const CONFIG_KEY: &str = "connections.telegram";
const API: &str = "https://api.telegram.org";
const POLL_TIMEOUT_SECS: u64 = 50;
const PAIRING_TTL: Duration = Duration::from_secs(10 * 60);
/// Telegram's limit is 4096; leave room for HTML tags.
const CHUNK_CHARS: usize = 3500;
const MAX_INPUT_CHARS: usize = 8000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PairedChat {
    pub chat_id: i64,
    pub name: String,
    pub conversation_id: String,
    pub paired_at: String,
}

/// Non-secret connector state (the token is in the credential store).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TelegramConfig {
    pub enabled: bool,
    pub bot_username: Option<String>,
    pub chats: Vec<PairedChat>,
}

/// Runtime state kept in `AppState`.
#[derive(Default)]
pub struct TelegramRuntime {
    worker: std::sync::Mutex<Option<CancellationToken>>,
    pairing: std::sync::Mutex<Option<(String, Instant)>>,
    last_error: std::sync::Mutex<Option<String>>,
    /// One turn at a time per chat: messages sent in a burst used to run
    /// together and cancel each other ("A resposta foi interrompida.").
    turns: std::sync::Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>,
    /// "SIM/NÃO" questions waiting in paired chats.
    confirms: crate::channel_media::ParkedConfirms,
}

impl TelegramRuntime {
    fn turn_lock(&self, chat_id: i64) -> Arc<tokio::sync::Mutex<()>> {
        let mut turns = self.turns.lock().unwrap_or_else(|e| e.into_inner());
        turns.entry(chat_id).or_default().clone()
    }
}

/// Telegram keeps undelivered updates for 24 h: what was sent while the PC
/// was off arrives all at once on start.
fn is_stale(date: i64, now: i64) -> bool {
    date > 0 && now.saturating_sub(date) > crate::whatsapp::MAX_AGE.as_secs() as i64
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramStatus {
    pub configured: bool,
    pub enabled: bool,
    pub running: bool,
    pub bot_username: Option<String>,
    pub chats: Vec<PairedChat>,
    pub pairing_code: Option<String>,
    pub pairing_seconds_left: Option<u64>,
    pub last_error: Option<String>,
}

// ------------------------------------------------------------------ Bot API

#[derive(Debug, Deserialize)]
struct Envelope<T> {
    ok: bool,
    result: Option<T>,
    description: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Update {
    pub update_id: i64,
    pub message: Option<TgMessage>,
    pub callback_query: Option<CallbackQuery>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TgMessage {
    pub message_id: i64,
    pub chat: Chat,
    pub from: Option<User>,
    pub text: Option<String>,
    pub caption: Option<String>,
    /// A voice note (Ogg/Opus).
    #[serde(default)]
    pub voice: Option<Voice>,
    /// Unix time; 0 for an inaccessible message in a callback.
    #[serde(default)]
    pub date: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Voice {
    pub file_id: String,
    /// Seconds.
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub file_size: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
struct TgFile {
    file_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Chat {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub first_name: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct User {
    pub first_name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CallbackQuery {
    pub id: String,
    pub message: Option<TgMessage>,
    pub data: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Me {
    username: Option<String>,
}

#[derive(Clone)]
struct Bot {
    http: reqwest::Client,
    token: String,
}

impl Bot {
    fn new(token: String) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("BURO-AI/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(POLL_TIMEOUT_SECS + 20))
            .build()
            .unwrap_or_default();
        Self { http, token }
    }

    fn url(&self, method: &str) -> String {
        format!("{API}/bot{}/{method}", self.token)
    }

    /// Calls a JSON method. Errors never contain the token (URLs are
    /// stripped from reqwest errors).
    async fn call<T: for<'de> Deserialize<'de>>(
        &self,
        method: &str,
        body: Value,
    ) -> Result<T, String> {
        let resp = self
            .http
            .post(self.url(method))
            .json(&body)
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        let env: Envelope<T> = resp.json().await.map_err(|e| e.without_url().to_string())?;
        match (env.ok, env.result) {
            (true, Some(r)) => Ok(r),
            _ => Err(env.description.unwrap_or_else(|| "erro do Telegram".into())),
        }
    }

    async fn send_file(
        &self,
        method: &str,
        field: &str,
        chat_id: i64,
        path: &std::path::Path,
        caption: &str,
    ) -> Result<(), String> {
        let bytes = tokio::fs::read(path).await.map_err(|e| e.to_string())?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "arquivo".into());
        let form = reqwest::multipart::Form::new()
            .text("chat_id", chat_id.to_string())
            .text("caption", truncate_chars(caption, 1000))
            .part(
                field.to_string(),
                reqwest::multipart::Part::bytes(bytes).file_name(name),
            );
        let resp = self
            .http
            .post(self.url(method))
            .multipart(form)
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        let env: Envelope<Value> = resp.json().await.map_err(|e| e.without_url().to_string())?;
        if env.ok {
            Ok(())
        } else {
            Err(env.description.unwrap_or_default())
        }
    }

    /// Downloads a file the bot received (voice notes), at most `max` bytes.
    async fn download(&self, file_id: &str, max: u64) -> Result<Vec<u8>, String> {
        let f: TgFile = self.call("getFile", json!({ "file_id": file_id })).await?;
        let path = f
            .file_path
            .ok_or_else(|| "arquivo indisponível".to_string())?;
        let url = format!("{API}/file/bot{}/{path}", self.token);
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status().as_u16()));
        }
        if resp.content_length().is_some_and(|n| n > max) {
            return Err("arquivo grande demais".into());
        }
        // Read in chunks and stop at `max`: a missing or false length never
        // fills memory.
        let mut resp = resp;
        let mut bytes = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| e.without_url().to_string())?
        {
            if (bytes.len() + chunk.len()) as u64 > max {
                return Err("arquivo grande demais".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    /// Sends text as Telegram HTML, falling back to plain text if the
    /// markup is rejected. Long texts are split.
    async fn send_text(
        &self,
        chat_id: i64,
        text: &str,
        keyboard: Option<Value>,
    ) -> Result<i64, String> {
        let chunks = split_chunks(text, CHUNK_CHARS);
        let last = chunks.len().saturating_sub(1);
        let mut last_id = 0;
        for (i, chunk) in chunks.iter().enumerate() {
            let mut body = json!({
                "chat_id": chat_id,
                "text": markdown_to_html(chunk),
                "parse_mode": "HTML",
                "link_preview_options": { "is_disabled": true },
            });
            if i == last {
                if let Some(k) = &keyboard {
                    body["reply_markup"] = k.clone();
                }
            }
            let sent: Result<TgMessage, String> = self.call("sendMessage", body.clone()).await;
            let sent = match sent {
                Ok(m) => m,
                Err(_) => {
                    body["text"] = json!(chunk);
                    if let Some(o) = body.as_object_mut() {
                        o.remove("parse_mode");
                    }
                    self.call("sendMessage", body).await?
                }
            };
            last_id = sent.message_id;
        }
        Ok(last_id)
    }
}

// ----------------------------------------------------------------- helpers

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Splits on paragraph/line boundaries into chunks of at most `max` chars.
pub fn split_chunks(text: &str, max: usize) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() {
        return vec!["(sem texto)".into()];
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    for line in text.split_inclusive('\n') {
        if cur.chars().count() + line.chars().count() > max && !cur.is_empty() {
            out.push(std::mem::take(&mut cur).trim_end().to_string());
        }
        if line.chars().count() > max {
            let chars: Vec<char> = line.chars().collect();
            for piece in chars.chunks(max) {
                out.push(piece.iter().collect());
            }
        } else {
            cur.push_str(line);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim_end().to_string());
    }
    out
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Minimal Markdown → Telegram HTML: code blocks, inline code, bold,
/// headings. Everything else is escaped text.
pub fn markdown_to_html(md: &str) -> String {
    let mut out = String::new();
    let mut in_code = false;
    for line in md.split('\n') {
        if line.trim_start().starts_with("```") {
            out.push_str(if in_code { "</pre>\n" } else { "<pre>" });
            in_code = !in_code;
            continue;
        }
        if in_code {
            out.push_str(&escape_html(line));
            out.push('\n');
            continue;
        }
        let trimmed = line.trim_start();
        let heading = trimmed.starts_with('#');
        let body = if heading {
            trimmed.trim_start_matches('#').trim()
        } else {
            line
        };
        let mut html = String::new();
        let parts: Vec<&str> = body.split('`').collect();
        for (i, part) in parts.iter().enumerate() {
            if i % 2 == 1 && i < parts.len() - 1 {
                html.push_str(&format!("<code>{}</code>", escape_html(part)));
            } else {
                let esc = escape_html(part);
                let bolds: Vec<&str> = esc.split("**").collect();
                for (j, b) in bolds.iter().enumerate() {
                    if j % 2 == 1 && j < bolds.len() - 1 {
                        html.push_str(&format!("<b>{b}</b>"));
                    } else {
                        if j > 0 && j == bolds.len() - 1 && bolds.len().is_multiple_of(2) {
                            html.push_str("**");
                        }
                        html.push_str(b);
                    }
                }
            }
        }
        if heading {
            html = format!("<b>{html}</b>");
        }
        out.push_str(&html);
        out.push('\n');
    }
    if in_code {
        out.push_str("</pre>");
    }
    out.trim_end().to_string()
}

/// The size limit (or the model's window) ended this answer.
pub(crate) fn was_cut(message: &buro_conversations::Message) -> bool {
    message
        .execution
        .as_ref()
        .is_some_and(|e| e.plan["stopReason"] == "length")
}

/// What a chat gets for a finished message: its text, plus what the window
/// says next to it. Without that, a cut answer looks complete here, and one
/// that was only reasoning looks like no answer. `None`: nothing to say.
pub(crate) fn reply_text(message: &buro_conversations::Message) -> Option<String> {
    let mut body = strip_thinking(&message.content);
    let cut = was_cut(message);
    if !body.is_empty() {
        if cut {
            let fences = body
                .lines()
                .filter(|l| l.trim_start().starts_with("```"))
                .count();
            // Cut inside a code block: the note stays out of the code.
            if !fences.is_multiple_of(2) {
                body.push_str("\n```");
            }
            body.push_str(
                "\n\n(A resposta foi cortada pelo limite de tamanho. Peça para continuar.)",
            );
        }
        return Some(body);
    }
    let why = if message.status != MessageStatus::Complete {
        "A resposta foi interrompida."
    } else if cut {
        "O modelo usou todo o espaço da resposta pensando e não escreveu nada. Tente de novo com \
         um pedido mais curto."
    } else if !message.content.trim().is_empty() {
        "O modelo pensou, mas terminou sem escrever uma resposta. Tente de novo."
    } else {
        return None;
    };
    Some(why.into())
}

/// `/start 123456` → `123456`.
pub fn pairing_code_in(text: &str) -> Option<String> {
    let t = text.trim();
    let rest = t.strip_prefix("/start").unwrap_or(t).trim();
    let code: String = rest.chars().filter(|c| !c.is_whitespace()).collect();
    (code.len() == 6 && code.chars().all(|c| c.is_ascii_digit())).then_some(code)
}

fn new_code() -> String {
    let b = uuid::Uuid::new_v4().into_bytes();
    let n = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) % 1_000_000;
    format!("{n:06}")
}

fn chat_name(m: &TgMessage) -> String {
    m.chat
        .title
        .clone()
        .or_else(|| m.chat.first_name.clone())
        .or_else(|| m.from.as_ref().map(|u| u.first_name.clone()))
        .unwrap_or_else(|| format!("chat {}", m.chat.id))
}

fn config(state: &AppState) -> CmdResult<TelegramConfig> {
    Ok(state
        .store()?
        .get_setting::<TelegramConfig>(CONFIG_KEY)?
        .unwrap_or_default())
}

fn save_config(state: &AppState, c: &TelegramConfig) -> CmdResult<()> {
    state.store()?.set_setting(CONFIG_KEY, c)?;
    Ok(())
}

fn set_error(state: &AppState, e: Option<String>) {
    if let Ok(mut l) = state.telegram.last_error.lock() {
        *l = e;
    }
}

fn audit(state: &AppState, action: &str, target: &str, decision: &str) {
    if let Ok(store) = state.store() {
        let _ = store.audit("telegram", action, Some(target), decision, None);
    }
}

// ------------------------------------------------------------------ worker

/// Starts the polling worker when enabled and a token is stored.
pub fn start_if_configured(app: &AppHandle) {
    let state = app.state::<AppState>();
    let enabled = config(&state).map(|c| c.enabled).unwrap_or(false);
    if !enabled {
        return;
    }
    match crate::secrets::get(SECRET_NAME) {
        Ok(Some(token)) => start_worker(app, token),
        Ok(None) => {}
        Err(e) => set_error(&state, Some(e.message)),
    }
}

fn start_worker(app: &AppHandle, token: String) {
    let state = app.state::<AppState>();
    let cancel = CancellationToken::new();
    if let Ok(mut w) = state.telegram.worker.lock() {
        if let Some(prev) = w.replace(cancel.clone()) {
            prev.cancel();
        }
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        poll_loop(app, Bot::new(token), cancel).await;
    });
}

fn stop_worker(state: &AppState) {
    if let Ok(mut w) = state.telegram.worker.lock() {
        if let Some(c) = w.take() {
            c.cancel();
        }
    }
}

async fn poll_loop(app: AppHandle, bot: Bot, cancel: CancellationToken) {
    tracing::info!("telegram connector started");
    let mut offset: i64 = 0;
    let mut backoff = Duration::from_secs(2);
    loop {
        let updates: Result<Vec<Update>, String> = tokio::select! {
            _ = cancel.cancelled() => break,
            r = bot.call("getUpdates", json!({
                "offset": offset,
                "timeout": POLL_TIMEOUT_SECS,
                "allowed_updates": ["message", "callback_query"],
            })) => r,
        };
        let state = app.state::<AppState>();
        match updates {
            Ok(list) => {
                set_error(&state, None);
                backoff = Duration::from_secs(2);
                // Chats already told, in this batch, that old messages were skipped.
                let mut told_stale = HashSet::new();
                for u in list {
                    offset = offset.max(u.update_id + 1);
                    if let Some(q) = u.callback_query {
                        handle_callback(&app, &bot, q).await;
                    } else if let Some(m) = u.message {
                        handle_message(&app, &bot, m, &mut told_stale).await;
                    }
                }
            }
            Err(e) => {
                // A token revoked in @BotFather is permanent: stop polling.
                let unauthorized = e.to_ascii_lowercase().contains("unauthorized");
                tracing::warn!(error = %e, "telegram polling failed");
                set_error(&state, Some(format!("Telegram: {e}")));
                if unauthorized {
                    break;
                }
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        }
    }
    tracing::info!("telegram connector stopped");
}

async fn handle_message(app: &AppHandle, bot: &Bot, m: TgMessage, told_stale: &mut HashSet<i64>) {
    let state = app.state::<AppState>();
    let Ok(cfg) = config(&state) else { return };
    let chat_id = m.chat.id;
    let text = m
        .text
        .clone()
        .or_else(|| m.caption.clone())
        .unwrap_or_default();

    let Some(paired) = cfg.chats.iter().find(|c| c.chat_id == chat_id).cloned() else {
        // Pairing: only private chats, only with the current one-time code.
        let code = pairing_code_in(&text);
        let valid = state
            .telegram
            .pairing
            .lock()
            .ok()
            .and_then(|p| p.clone())
            .filter(|(c, at)| at.elapsed() < PAIRING_TTL && Some(c) == code.as_ref())
            .is_some();
        if valid && m.chat.kind == "private" {
            if let Ok(mut p) = state.telegram.pairing.lock() {
                *p = None;
            }
            let name = chat_name(&m);
            let conv = match state
                .store()
                .and_then(|s| Ok(s.create_conversation(&format!("Telegram · {name}"))?))
            {
                Ok(c) => c,
                Err(e) => {
                    tracing::error!(error = %e.message, "telegram: could not create conversation");
                    return;
                }
            };
            let mut cfg = cfg;
            cfg.chats.push(PairedChat {
                chat_id,
                name: name.clone(),
                conversation_id: conv.id,
                paired_at: chrono::Utc::now().to_rfc3339(),
            });
            let _ = save_config(&state, &cfg);
            audit(&state, "telegram.pair", &name, "allowed");
            let _ = bot
                .send_text(
                    chat_id,
                    "Conectado ao **BURO**. Pode conversar por aqui: tudo roda no seu computador. \
                     Ações no computador pedem sua autorização com botões.",
                    None,
                )
                .await;
        } else {
            audit(
                &state,
                "telegram.message",
                &chat_id.to_string(),
                "denied_unpaired",
            );
            let _ = bot
                .send_text(
                    chat_id,
                    "Este bot é privado. Para conectar, gere um código no BURO em \
                     Configurações → Conexões e envie aqui.",
                    None,
                )
                .await;
        }
        return;
    };

    if is_stale(m.date, chrono::Utc::now().timestamp()) {
        if told_stale.insert(chat_id) {
            let _ = bot
                .send_text(
                    chat_id,
                    "Recebi mensagens enviadas com o computador desligado e não vou executá-las. \
                     Mande de novo o que ainda precisa.",
                    None,
                )
                .await;
        }
        return;
    }

    let text = text.trim().to_string();
    let voice = m.voice.clone().filter(|_| text.is_empty());
    if text.is_empty() && voice.is_none() {
        let _ = bot
            .send_text(chat_id, crate::channel_media::ONLY_TEXT_AND_VOICE, None)
            .await;
        return;
    }
    if text == "/start" {
        let _ = bot
            .send_text(chat_id, "Já estamos conectados. É só escrever.", None)
            .await;
        return;
    }
    if text == "/parar" || text == "/stop" {
        let token = state
            .generations
            .lock()
            .ok()
            .and_then(|g| g.get(&paired.conversation_id).cloned());
        if let Some(t) = token {
            t.cancel();
        }
        let _ = bot.send_text(chat_id, "Parei.", None).await;
        return;
    }
    audit(&state, "telegram.message", &paired.name, "allowed");
    let app = app.clone();
    let bot = bot.clone();
    // Each message runs on its own task so the poller keeps reading
    // (approval buttons must be handled while the agent waits), but a chat
    // answers its messages in order.
    let turn = state.telegram.turn_lock(chat_id);
    let is_voice = voice.is_some();
    tauri::async_runtime::spawn(async move {
        let turn_guard = turn.lock().await;
        let state = app.state::<AppState>();
        let text = match voice {
            Some(v) => match listen(&app, &bot, chat_id, &v).await {
                Some(t) => t,
                None => return,
            },
            None => text,
        };
        // A paired chat is the owner: "SIM/NÃO" answers a parked media card
        // that still waits. Any other message disarms the question.
        let confirm = crate::channel_media::take_answer(
            &state,
            &state.telegram.confirms,
            &chat_id.to_string(),
            &text,
        );
        let turn = match confirm {
            Some((parked, reply)) => {
                // The confirmed job may wait for a multi-GB download: the
                // chat's next messages must not queue behind it (they stop
                // the wait instead, like "/parar"; the download goes on).
                drop(turn_guard);
                Turn::Confirm {
                    parked,
                    yes: reply == crate::channel_media::Reply::Yes,
                }
            }
            None if is_voice => Turn::Voice(truncate_chars(&text, MAX_INPUT_CHARS)),
            None => Turn::Text(truncate_chars(&text, MAX_INPUT_CHARS)),
        };
        answer(app, bot, paired, turn).await;
    });
}

/// What a chat turn answers (see `crate::whatsapp`).
enum Turn {
    Text(String),
    /// A transcribed voice note: voice reply.
    Voice(String),
    /// "SIM" or "NÃO" to a parked media card.
    Confirm {
        parked: crate::channel_media::Parked,
        yes: bool,
    },
}

/// Transcribes a voice note (installing speech recognition first when
/// missing: every paired chat is the owner). `None` when it was answered.
async fn listen(app: &AppHandle, bot: &Bot, chat_id: i64, v: &Voice) -> Option<String> {
    use crate::channel_media as cm;
    let state = app.state::<AppState>();
    if !cm::within_limits(v.duration, v.file_size) {
        let _ = bot.send_text(chat_id, cm::TOO_LONG, None).await;
        return None;
    }
    let say = {
        let bot = bot.clone();
        move |t: String| {
            let bot = bot.clone();
            tauri::async_runtime::spawn(async move {
                let _ = bot.send_text(chat_id, &t, None).await;
            });
        }
    };
    if let Err(reply) = cm::ready_to_listen(app, &state, "telegram", true, &say).await {
        let _ = bot.send_text(chat_id, &reply, None).await;
        return None;
    }
    let bytes = match bot.download(&v.file_id, cm::MAX_VOICE_BYTES).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "telegram voice note download failed");
            let _ = bot.send_text(chat_id, cm::NOT_UNDERSTOOD, None).await;
            return None;
        }
    };
    match cm::transcribe(&state, bytes).await {
        Ok(t) if !t.is_empty() => Some(t),
        Ok(_) => {
            let _ = bot.send_text(chat_id, cm::NOT_UNDERSTOOD, None).await;
            None
        }
        Err(reply) => {
            let _ = bot.send_text(chat_id, &reply, None).await;
            None
        }
    }
}

/// Chat connectors cannot edit a sent message. A compaction line is
/// re-emitted at every step (and the previous one as "superseded"), so each
/// re-emission used to arrive as a new message: send "running" once per
/// line, the final state, and never the replaced one.
#[derive(Default)]
pub(crate) struct NoticeFilter {
    running: std::sync::Mutex<std::collections::HashSet<String>>,
}

impl NoticeFilter {
    pub(crate) fn should_send(&self, message: &buro_conversations::Message) -> bool {
        let meta = message.meta.as_ref();
        let field = |k: &str| meta.and_then(|m| m.get(k)).and_then(Value::as_str);
        if field("type") != Some("compaction") {
            return true;
        }
        match field("status") {
            Some("running") => self
                .running
                .lock()
                .map(|mut r| r.insert(message.id.clone()))
                .unwrap_or(false),
            Some("superseded") => false,
            _ => true,
        }
    }
}

/// Outgoing items, sent in order by one task.
enum Outgoing {
    Text(String),
    Approval {
        id: String,
        summary: String,
        target: String,
        can_conversation: bool,
    },
    File {
        video: bool,
        path: std::path::PathBuf,
        caption: String,
    },
    /// A voice note (`sendVoice`) from this WAV; `fallback` is sent if it
    /// cannot be.
    Voice {
        wav: std::path::PathBuf,
        fallback: Option<String>,
    },
}

/// Sends a WAV (Piper's output) as a Telegram voice note (Ogg/Opus).
async fn send_voice(bot: &Bot, chat_id: i64, wav: &std::path::Path) -> Result<(), String> {
    let (ogg, _) = crate::channel_media::voice_note_from_wav(wav).await?;
    let r = bot.send_file("sendVoice", "voice", chat_id, &ogg, "").await;
    let _ = std::fs::remove_file(&ogg);
    r
}

async fn answer(app: AppHandle, bot: Bot, paired: PairedChat, turn: Turn) {
    let state = app.state::<AppState>();
    // The conversation may have been deleted in the app: start a new one.
    let conversation_id = match state
        .store()
        .and_then(|s| Ok(s.get_conversation(&paired.conversation_id)?))
    {
        Ok(c) => c.id,
        Err(_) => match state
            .store()
            .and_then(|s| Ok(s.create_conversation(&format!("Telegram · {}", paired.name))?))
        {
            Ok(c) => {
                if let Ok(mut cfg) = config(&state) {
                    for ch in cfg
                        .chats
                        .iter_mut()
                        .filter(|ch| ch.chat_id == paired.chat_id)
                    {
                        ch.conversation_id = c.id.clone();
                    }
                    let _ = save_config(&state, &cfg);
                }
                c.id
            }
            Err(e) => {
                let _ = bot
                    .send_text(paired.chat_id, &format!("Erro: {}", e.message), None)
                    .await;
                return;
            }
        },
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
                let _ = bot
                    .send_text(paired.chat_id, &format!("Erro: {}", e.message), None)
                    .await;
                return;
            }
        },
        None => None,
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Outgoing>();
    let done = CancellationToken::new();
    // Typing indicator while BURO works (Telegram shows it for ~5 s).
    let typing = {
        let bot = bot.clone();
        let done = done.clone();
        let chat_id = paired.chat_id;
        tauri::async_runtime::spawn(async move {
            loop {
                let _: Result<bool, String> = bot
                    .call(
                        "sendChatAction",
                        json!({"chat_id": chat_id, "action": "typing"}),
                    )
                    .await;
                tokio::select! {
                    _ = done.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(4)) => {}
                }
            }
        })
    };
    let sender = {
        let bot = bot.clone();
        let chat_id = paired.chat_id;
        tauri::async_runtime::spawn(async move {
            while let Some(item) = rx.recv().await {
                let r = match item {
                    Outgoing::Text(t) => bot.send_text(chat_id, &t, None).await.map(|_| ()),
                    Outgoing::Approval {
                        id,
                        summary,
                        target,
                        can_conversation,
                    } => {
                        let mut row = vec![
                            json!({"text": "Autorizar", "callback_data": format!("ap:{id}:once")}),
                        ];
                        if can_conversation {
                            row.push(json!({"text": "Nesta conversa", "callback_data": format!("ap:{id}:conv")}));
                        }
                        row.push(
                            json!({"text": "Negar", "callback_data": format!("ap:{id}:deny")}),
                        );
                        bot.send_text(
                            chat_id,
                            &format!("**Posso fazer isto?**\n{summary}\n`{target}`"),
                            Some(json!({ "inline_keyboard": [row] })),
                        )
                        .await
                        .map(|_| ())
                    }
                    Outgoing::File {
                        video,
                        path,
                        caption,
                    } => {
                        let (method, field) = if video {
                            ("sendVideo", "video")
                        } else {
                            ("sendPhoto", "photo")
                        };
                        bot.send_file(method, field, chat_id, &path, &caption).await
                    }
                    Outgoing::Voice { wav, fallback } => {
                        match send_voice(&bot, chat_id, &wav).await {
                            Err(e) if fallback.is_some() => {
                                tracing::warn!(error = %e, "telegram voice note send failed");
                                let t = fallback.unwrap_or_default();
                                bot.send_text(chat_id, &t, None).await.map(|_| ())
                            }
                            r => r,
                        }
                    }
                };
                if let Err(e) = r {
                    tracing::warn!(error = %e, "telegram send failed");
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
    let notices = NoticeFilter::default();
    // A voice turn holds the answer to send it as a voice note at the end.
    let held: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let spoken = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tx_after = tx.clone();
    let (held_in, spoken_in) = (held.clone(), spoken.clone());
    let chat_key = paired.chat_id.to_string();
    let send = move |ev: ChatEvent| {
        // Mirror everything to the desktop window.
        events.send(ev.clone());
        let state = app_for_emit.state::<AppState>();
        match ev {
            ChatEvent::Notice { message } => {
                use crate::channel_media::{audio_asset_path, notice_action, NoticeAction};
                let meta = message.meta.clone().unwrap_or(Value::Null);
                // A paired chat is the owner.
                match notice_action(true, &meta) {
                    // A media card: answered here with SIM/NÃO.
                    NoticeAction::Ask {
                        question,
                        pending_id,
                    } => {
                        state.telegram.confirms.park(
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
            ChatEvent::Agent {
                event: AgentEvent::ApprovalRequired(a),
                ..
            } => {
                let _ = tx.send(Outgoing::Approval {
                    id: a.approval_id,
                    summary: a.summary,
                    target: a.target,
                    can_conversation: a.can_allow_conversation,
                });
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
                        if let Some(body) = reply_text(&message) {
                            if !was_cut(&message)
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
            // `sender` waiting forever, and this chat's next messages too.
            let tx_ack = tx_after.clone();
            let ack = move |t: &'static str| {
                let _ = tx_ack.send(Outgoing::Text(t.into()));
            };
            let r = crate::media_confirm::confirm_from_channel(
                &app,
                &state,
                "telegram",
                &parked.pending_id,
                yes,
                &ack,
                &send,
            )
            .await;
            // Busy (an answer is being written): "sim" works again later.
            if matches!(&r, Err(e) if e.code == "busy") {
                state
                    .telegram
                    .confirms
                    .restore(&paired.chat_id.to_string(), parked);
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
            "telegram",
            &conversation_id,
            true,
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
            &paired.conversation_id,
            ChatEvent::Failed {
                code: e.code.into(),
                error: e.message.clone(),
                message: None,
            },
        );
        let _ = bot
            .send_text(
                paired.chat_id,
                &format!("Não deu certo: {}", e.message),
                None,
            )
            .await;
    }
    done.cancel();
    let _ = typing.await;
    let _ = sender.await;
}

async fn handle_callback(app: &AppHandle, bot: &Bot, q: CallbackQuery) {
    let state = app.state::<AppState>();
    let chat_id = q.message.as_ref().map(|m| m.chat.id);
    let paired = config(&state)
        .map(|c| c.chats.iter().any(|ch| Some(ch.chat_id) == chat_id))
        .unwrap_or(false);
    let data = q.data.clone().unwrap_or_default();
    let mut reply = "Este pedido já não está esperando resposta.";
    if paired {
        if let Some((id, choice)) = data.strip_prefix("ap:").and_then(|r| r.rsplit_once(':')) {
            let answer = match choice {
                "once" => ApprovalAnswer::AllowOnce,
                "conv" => ApprovalAnswer::AllowConversation,
                _ => ApprovalAnswer::Deny,
            };
            let tx = state.approvals.lock().ok().and_then(|mut p| p.remove(id));
            if let Some(tx) = tx {
                if tx.send(answer).is_ok() {
                    reply = if answer == ApprovalAnswer::Deny {
                        "Negado."
                    } else {
                        "Autorizado."
                    };
                }
            }
        }
    } else {
        reply = "Chat não autorizado.";
    }
    let _: Result<bool, String> = bot
        .call(
            "answerCallbackQuery",
            json!({"callback_query_id": q.id, "text": reply}),
        )
        .await;
    if let Some(m) = q.message {
        // Remove the buttons and note the decision.
        let _: Result<Value, String> = bot
            .call(
                "editMessageReplyMarkup",
                json!({"chat_id": m.chat.id, "message_id": m.message_id, "reply_markup": {"inline_keyboard": []}}),
            )
            .await;
        let _ = bot.send_text(m.chat.id, reply, None).await;
    }
}

/// Sends text to the Telegram chat paired with `conversation_id`, if any
/// (used by scheduled tasks). Silently does nothing otherwise.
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
    let Ok(Some(token)) = crate::secrets::get(SECRET_NAME) else {
        return;
    };
    if let Err(e) = Bot::new(token).send_text(chat.chat_id, text, None).await {
        tracing::warn!(error = %e, "telegram: task delivery failed");
    }
}

// ---------------------------------------------------------------- commands

#[tauri::command]
pub fn telegram_status(state: State<'_, AppState>) -> CmdResult<TelegramStatus> {
    let cfg = config(&state)?;
    let running = state
        .telegram
        .worker
        .lock()
        .ok()
        .map(|w| w.as_ref().is_some_and(|c| !c.is_cancelled()))
        .unwrap_or(false);
    let pairing = state
        .telegram
        .pairing
        .lock()
        .ok()
        .and_then(|p| p.clone())
        .filter(|(_, at)| at.elapsed() < PAIRING_TTL);
    Ok(TelegramStatus {
        configured: crate::secrets::get(SECRET_NAME)?.is_some(),
        enabled: cfg.enabled,
        running,
        bot_username: cfg.bot_username,
        chats: cfg.chats,
        pairing_seconds_left: pairing
            .as_ref()
            .map(|(_, at)| PAIRING_TTL.saturating_sub(at.elapsed()).as_secs()),
        pairing_code: pairing.map(|(c, _)| c),
        last_error: state
            .telegram
            .last_error
            .lock()
            .ok()
            .and_then(|e| e.clone()),
    })
}

/// Validates the token with `getMe`, stores it in the credential store and
/// starts the connector.
#[tauri::command]
pub async fn telegram_connect(
    app: AppHandle,
    state: State<'_, AppState>,
    token: String,
) -> CmdResult<TelegramStatus> {
    let token = token.trim().to_string();
    let looks_valid = token.split_once(':').is_some_and(|(id, secret)| {
        !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) && secret.len() >= 30
    });
    if !looks_valid {
        return Err(CommandError::invalid(
            "Token inválido. Copie o token inteiro que o @BotFather enviou (números:letras).",
        ));
    }
    let me: Me = Bot::new(token.clone())
        .call("getMe", json!({}))
        .await
        .map_err(|e| CommandError::new("telegram", format!("O Telegram recusou o token: {e}")))?;
    crate::secrets::set(SECRET_NAME, &token)?;
    let mut cfg = config(&state)?;
    cfg.enabled = true;
    cfg.bot_username = me.username;
    save_config(&state, &cfg)?;
    audit(
        &state,
        "telegram.connect",
        cfg.bot_username.as_deref().unwrap_or(""),
        "allowed",
    );
    set_error(&state, None);
    start_worker(&app, token);
    telegram_status(state)
}

#[tauri::command]
pub fn telegram_set_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> CmdResult<TelegramStatus> {
    let mut cfg = config(&state)?;
    cfg.enabled = enabled;
    save_config(&state, &cfg)?;
    if enabled {
        start_if_configured(&app);
    } else {
        stop_worker(&state);
    }
    telegram_status(state)
}

/// Removes the token and every paired chat.
#[tauri::command]
pub fn telegram_disconnect(state: State<'_, AppState>) -> CmdResult<TelegramStatus> {
    stop_worker(&state);
    crate::secrets::delete(SECRET_NAME)?;
    save_config(&state, &TelegramConfig::default())?;
    audit(&state, "telegram.disconnect", "", "allowed");
    telegram_status(state)
}

/// One-time pairing code, valid for 10 minutes.
#[tauri::command]
pub fn telegram_start_pairing(state: State<'_, AppState>) -> CmdResult<TelegramStatus> {
    if let Ok(mut p) = state.telegram.pairing.lock() {
        *p = Some((new_code(), Instant::now()));
    }
    telegram_status(state)
}

#[tauri::command]
pub fn telegram_remove_chat(state: State<'_, AppState>, chat_id: i64) -> CmdResult<TelegramStatus> {
    let mut cfg = config(&state)?;
    cfg.chats.retain(|c| c.chat_id != chat_id);
    save_config(&state, &cfg)?;
    audit(&state, "telegram.unpair", &chat_id.to_string(), "allowed");
    telegram_status(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_codes_are_six_digits() {
        assert_eq!(pairing_code_in("/start 123456"), Some("123456".into()));
        assert_eq!(pairing_code_in("123 456"), Some("123456".into()));
        assert_eq!(pairing_code_in("/start"), None);
        assert_eq!(pairing_code_in("12345a"), None);
        let c = new_code();
        assert_eq!(c.len(), 6);
        assert!(c.chars().all(|x| x.is_ascii_digit()));
    }

    #[test]
    fn voice_notes_parse() {
        let u: Update = serde_json::from_value(json!({
            "update_id": 1,
            "message": {
                "message_id": 2,
                "chat": { "id": 3, "type": "private" },
                "voice": { "file_id": "abc", "duration": 4, "mime_type": "audio/ogg", "file_size": 5000 },
                "date": 0
            }
        }))
        .unwrap();
        let v = u.message.unwrap().voice.unwrap();
        assert_eq!(v.file_id, "abc");
        assert_eq!((v.duration, v.file_size), (Some(4), Some(5000)));
        assert!(crate::channel_media::within_limits(v.duration, v.file_size));
    }

    #[test]
    fn markdown_becomes_safe_telegram_html() {
        assert_eq!(markdown_to_html("**oi** <b>"), "<b>oi</b> &lt;b&gt;");
        assert_eq!(markdown_to_html("use `a<b`"), "use <code>a&lt;b</code>");
        assert_eq!(markdown_to_html("## Título"), "<b>Título</b>");
        assert_eq!(markdown_to_html("```\nx < y\n```"), "<pre>x &lt; y\n</pre>");
        assert_eq!(markdown_to_html("2 ** 3"), "2 ** 3");
    }

    #[test]
    fn long_text_is_split_on_lines() {
        let text = format!("{}\n{}", "a".repeat(30), "b".repeat(30));
        let chunks = split_chunks(&text, 40);
        assert_eq!(chunks, vec!["a".repeat(30), "b".repeat(30)]);
        assert_eq!(split_chunks(&"x".repeat(90), 40).len(), 3);
        assert_eq!(split_chunks("  ", 40), vec!["(sem texto)".to_string()]);
    }

    #[test]
    fn updates_parse() {
        let u: Update = serde_json::from_str(
            r#"{"update_id":7,"message":{"message_id":1,"chat":{"id":42,"type":"private","first_name":"Lu"},"from":{"first_name":"Lu"},"date":1700000000,"text":"oi"}}"#,
        )
        .unwrap();
        let m = u.message.unwrap();
        assert_eq!(m.chat.id, 42);
        assert_eq!(m.date, 1_700_000_000);
        assert_eq!(chat_name(&m), "Lu");
    }

    #[test]
    fn messages_from_while_the_pc_was_off_are_stale() {
        let now = 1_700_000_000;
        assert!(!is_stale(now - 60, now));
        assert!(is_stale(now - 3 * 3600, now));
        // No date (inaccessible message): never dropped for age.
        assert!(!is_stale(0, now));
    }

    fn notice(id: &str, meta: Option<Value>) -> buro_conversations::Message {
        buro_conversations::Message {
            id: id.into(),
            conversation_id: "c".into(),
            role: Role::Notice,
            content: "x".into(),
            status: MessageStatus::Complete,
            created_at: chrono::Utc::now(),
            execution: None,
            meta,
        }
    }

    /// A finished answer; `stop` is why it ended (`stopReason` of its plan).
    fn answered(content: &str, stop: Option<&str>) -> buro_conversations::Message {
        buro_conversations::Message {
            role: Role::Assistant,
            content: content.into(),
            execution: Some(buro_conversations::Execution {
                id: "e".into(),
                message_id: "a".into(),
                plan: match stop {
                    Some(reason) => json!({ "stopReason": reason }),
                    None => json!({}),
                },
                model: None,
                runtime: None,
                locality: "LOCAL".into(),
                prompt_tokens: None,
                completion_tokens: None,
                latency_ms: None,
                first_token_ms: None,
                error: None,
                created_at: chrono::Utc::now(),
                cost_usd: None,
            }),
            ..notice("a", None)
        }
    }

    #[test]
    fn a_cut_answer_says_so_in_the_chat() {
        const NOTE: &str = "(A resposta foi cortada pelo limite de tamanho. Peça para continuar.)";
        let text = reply_text(&answered("<think>x</think>Era uma vez", Some("length")));
        assert_eq!(text, Some(format!("Era uma vez\n\n{NOTE}")));
        // Cut inside a code block: the note is not part of the code.
        let text = reply_text(&answered("Veja:\n```py\nprint(1)", Some("length")));
        assert_eq!(text, Some(format!("Veja:\n```py\nprint(1)\n```\n\n{NOTE}")));
        // A whole answer has no note.
        for whole in [answered("Pronto.", None), notice("n", None)] {
            assert_eq!(reply_text(&whole), Some(whole.content.clone()));
            assert!(!was_cut(&whole));
        }
    }

    #[test]
    fn an_answer_that_was_only_reasoning_is_not_silence() {
        let cut = reply_text(&answered("<think>hum…</think>", Some("length"))).unwrap();
        assert!(cut.contains("usou todo o espaço"), "{cut}");
        // The reasoning of a tool step is hidden: no text at all.
        assert_eq!(reply_text(&answered("", Some("length"))), Some(cut));
        let ended = reply_text(&answered("<think>hum…</think>", None)).unwrap();
        assert!(ended.contains("sem escrever uma resposta"), "{ended}");
        let stopped = buro_conversations::Message {
            status: MessageStatus::Cancelled,
            ..answered("", None)
        };
        assert_eq!(
            reply_text(&stopped).as_deref(),
            Some("A resposta foi interrompida.")
        );
        // An empty message (a card says the rest) stays out of the chat.
        assert_eq!(reply_text(&answered("", None)), None);
    }

    #[test]
    fn a_compaction_line_reaches_the_chat_once_running_and_once_done() {
        let f = NoticeFilter::default();
        let running = || Some(json!({ "type": "compaction", "status": "running" }));
        assert!(f.should_send(&notice("n1", running())));
        assert!(!f.should_send(&notice("n1", running())), "progress step");
        assert!(f.should_send(&notice(
            "n1",
            Some(json!({ "type": "compaction", "status": "active" }))
        )));
        assert!(!f.should_send(&notice(
            "old",
            Some(json!({ "type": "compaction", "status": "superseded" }))
        )));
        assert!(f.should_send(&notice("n2", running())), "a new compaction");
        assert!(f.should_send(&notice("t", None)));
        assert!(f.should_send(&notice("t", None)), "other notices always go");
    }
}
