//! Voice notes and confirmations on the chat channels (WhatsApp, Telegram).
//!
//! - **Voice in.** A voice note (Ogg/Opus) is decoded in pure Rust
//!   (`buro_speech::voice_note`) to 16 kHz mono WAV and transcribed locally
//!   with the language set in Configurações → Áudio. Capped at
//!   [`MAX_VOICE_SECONDS`] / [`MAX_VOICE_BYTES`].
//! - **Always ready, scoped.** Small essential components (speech
//!   recognition, the natural voice) install by themselves for the *owner*
//!   the first time a channel needs them, through the normal download
//!   machinery (verified downloads, audit log), following the owner's
//!   "Instalar automaticamente" switch. Guests never install anything and
//!   never get voice (a short text says so), whatever is installed.
//! - **Voice out.** Voice in → voice reply; text in → text reply. See
//!   [`reply_mode`] for when the text goes too.
//! - **SIM/NÃO.** A media card parked by a channel turn is asked in the chat
//!   ([`crate::media_confirm::remote_question`]); the owner's *next* message,
//!   when it is a whole "sim"/"não" within [`CONFIRM_TTL`] and the card
//!   still waits, answers that same card. Any other message disarms it.
//!
//! Nothing here logs message text, audio or phone numbers.

use crate::state::AppState;
use buro_model_manager::DownloadStatus;
use buro_speech::voice_note::{self, VoiceNote};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::AppHandle;

/// Longest voice note transcribed (5 minutes).
pub const MAX_VOICE_SECONDS: u32 = 5 * 60;
/// Largest voice note downloaded.
pub const MAX_VOICE_BYTES: u64 = 16 * 1024 * 1024;
/// How long a "SIM/NÃO" question waits for its answer.
pub const CONFIRM_TTL: Duration = Duration::from_secs(10 * 60);
/// Longest wait for an install started from a chat.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// Answers longer than this (spoken) also go as text.
const SPOKEN_LIMIT: usize = 1200;

pub const TOO_LONG: &str =
    "Esse áudio é longo demais para mim (até 5 minutos). Mande em partes ou por texto.";
pub const NOT_UNDERSTOOD: &str = "Não consegui entender o áudio. Pode repetir ou escrever?";
pub const ONLY_TEXT_AND_VOICE: &str =
    "Por enquanto eu entendo mensagens de texto e áudios por aqui.";
/// What a guest gets for a voice note.
pub const GUEST_TEXT_ONLY: &str =
    "Por aqui eu só consigo responder mensagens de texto. Pode escrever?";
/// The reply when the wait for a download was stopped.
pub const STOPPED_WAITING: &str = "Parei de esperar o download. Ele continua na tela Modelos; \
     quando terminar, o pedido fica no cartão do BURO no computador.";

// ------------------------------------------------------------ installs

/// A component a channel may need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    /// Speech recognition (whisper): understands voice notes.
    Speech,
    /// The natural voice (Piper): answers with voice notes.
    Voice,
}

impl Component {
    fn label(self) -> &'static str {
        match self {
            Self::Speech => "o reconhecimento de voz",
            Self::Voice => "a voz natural",
        }
    }
}

/// What happens when a component is needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallPlan {
    Ready,
    /// The owner, with automatic installs on: install now and wait.
    Install,
    /// The owner turned automatic installs off.
    AutoInstallOff,
    /// No build for this computer.
    Unsupported,
    /// A guest (a WhatsApp contact other than the owner): never installs
    /// and never gets voice, even when it is installed.
    Guest,
}

/// Pure, so it is tested below.
pub fn install_plan(
    owner: bool,
    installed: bool,
    supported: bool,
    auto_install: bool,
) -> InstallPlan {
    if !owner {
        InstallPlan::Guest
    } else if installed {
        InstallPlan::Ready
    } else if !supported {
        InstallPlan::Unsupported
    } else if !auto_install {
        InstallPlan::AutoInstallOff
    } else {
        InstallPlan::Install
    }
}

/// The reply when a component cannot be used (for [`Component::Speech`];
/// a missing voice falls back to text silently).
pub fn refusal_text(c: Component, plan: InstallPlan) -> Option<String> {
    let what = c.label();
    match plan {
        InstallPlan::Ready | InstallPlan::Install => None,
        InstallPlan::Guest => Some(GUEST_TEXT_ONLY.into()),
        InstallPlan::Unsupported => Some(format!(
            "Ainda não há {what} pronto para este computador. Por enquanto, mande por texto."
        )),
        InstallPlan::AutoInstallOff => Some(format!(
            "Para entender áudios preciso instalar {what}, mas a instalação automática está \
             desligada. Ligue \"Instalar automaticamente o que faltar\" em Configurações no BURO do \
             computador, ou mande por texto."
        )),
    }
}

/// An install about to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub component: Component,
    pub reference: String,
    pub size: u64,
}

impl Install {
    /// "Instalando o reconhecimento de voz (≈260 MB), já te respondo."
    pub fn notice_text(&self) -> String {
        let size = if self.size > 0 {
            format!(" (≈{})", crate::media_confirm::size_text(self.size))
        } else {
            String::new()
        };
        format!(
            "Instalando {}{size}, já te respondo.",
            self.component.label()
        )
    }
}

/// What to do before using `c`: `Ok(None)` ready, `Ok(Some(install))`
/// install first, `Err(plan)` cannot.
pub async fn prepare(
    state: &AppState,
    c: Component,
    owner: bool,
) -> Result<Option<Install>, InstallPlan> {
    let (installed, supported) = match c {
        Component::Speech => (
            crate::speech::is_ready(state),
            crate::speech::is_supported(state),
        ),
        Component::Voice => (crate::tts::is_ready(state), crate::tts::is_supported(state)),
    };
    let auto = state.settings().map(|s| s.auto_install).unwrap_or(false);
    match install_plan(owner, installed, supported, auto) {
        InstallPlan::Ready => Ok(None),
        InstallPlan::Install => {
            let offer = match c {
                Component::Speech => crate::speech::install_offer(state).await,
                Component::Voice => crate::tts::install_offer(state).await,
            };
            let (reference, _, size) = offer.ok_or(InstallPlan::Unsupported)?;
            Ok(Some(Install {
                component: c,
                reference,
                size,
            }))
        }
        other => Err(other),
    }
}

/// Installs through the normal download machinery and waits for it.
/// Errors are short Portuguese sentences for the chat.
pub async fn install(
    app: &AppHandle,
    state: &AppState,
    channel: &str,
    i: &Install,
) -> Result<(), String> {
    let model_id = match i.component {
        Component::Speech => crate::speech::parse_whisper_ref(&i.reference).map(|(m, _)| m),
        Component::Voice => crate::tts::parse_piper_ref(&i.reference).map(|(m, _)| m),
    };
    if let Ok(store) = state.store() {
        let _ = store.audit(
            channel,
            "component.auto_install",
            Some(&i.reference),
            "allowed",
            Some("pedido do dono por mensagem"),
        );
    }
    let d = crate::commands::models::start_download(app, state, i.reference.clone(), model_id)
        .await
        .map_err(|e| {
            format!(
                "Não consegui instalar {}: {}",
                i.component.label(),
                e.message
            )
        })?;
    wait_download(state, &d.id, None).await
}

/// Speech recognition ready for a voice note: installed now for the owner
/// when missing (saying so first through `say`). `Err` is the reply.
pub async fn ready_to_listen(
    app: &AppHandle,
    state: &AppState,
    channel: &str,
    owner: bool,
    say: &(dyn Fn(String) + Send + Sync),
) -> Result<(), String> {
    match prepare(state, Component::Speech, owner).await {
        Ok(None) => Ok(()),
        Ok(Some(i)) => {
            say(i.notice_text());
            install(app, state, channel, &i).await?;
            if crate::speech::is_ready(state) {
                Ok(())
            } else {
                Err(
                    "Instalei, mas o reconhecimento de voz ainda não respondeu. Tente de novo."
                        .into(),
                )
            }
        }
        Err(plan) => Err(refusal_text(Component::Speech, plan).unwrap_or_default()),
    }
}

/// Waits for a download to finish. `cancel` ("Parar", `/parar`, a new
/// message in the conversation) stops the wait, not the download: it goes
/// on in the Modelos screen and the card stays on the computer.
pub async fn wait_download(
    state: &AppState,
    id: &str,
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> Result<(), String> {
    let started = Instant::now();
    loop {
        match state.downloads.get(id) {
            Some(d) if d.status == DownloadStatus::Completed => return Ok(()),
            Some(d) if d.status.is_terminal() => {
                return Err(match d.error {
                    Some(e) => format!("A instalação não terminou: {e}"),
                    None => "A instalação foi cancelada.".into(),
                })
            }
            Some(_) => {}
            None => return Err("A instalação não foi encontrada.".into()),
        }
        if started.elapsed() > INSTALL_TIMEOUT {
            return Err(
                "O download está demorando demais. Ele continua na tela Modelos; quando terminar, \
                 o pedido fica no cartão do BURO no computador."
                    .into(),
            );
        }
        let tick = tokio::time::sleep(Duration::from_secs(1));
        match cancel {
            Some(c) => tokio::select! {
                _ = c.cancelled() => return Err(STOPPED_WAITING.into()),
                _ = tick => {}
            },
            None => tick.await,
        }
    }
}

// ------------------------------------------------------------ voice in

/// Is a voice note within the limits (when the channel says its size and
/// length before downloading)?
pub fn within_limits(seconds: Option<u32>, bytes: Option<u64>) -> bool {
    seconds.is_none_or(|s| s <= MAX_VOICE_SECONDS) && bytes.is_none_or(|b| b <= MAX_VOICE_BYTES)
}

/// An in-memory download sink that refuses to grow past `max` bytes: the
/// declared size only refuses early, this is the real bound (a missing or
/// false `fileLength` never fills memory).
pub struct CappedBuffer {
    buf: std::io::Cursor<Vec<u8>>,
    max: u64,
}

impl CappedBuffer {
    pub fn new(max: u64) -> Self {
        Self {
            buf: std::io::Cursor::new(Vec::new()),
            max,
        }
    }

    pub fn into_inner(self) -> Vec<u8> {
        self.buf.into_inner()
    }

    /// Shortens the buffer (the download sink contract).
    pub fn truncate(&mut self, len: u64) {
        let len = usize::try_from(len).unwrap_or(usize::MAX);
        self.buf.get_mut().truncate(len);
    }
}

impl std::io::Write for CappedBuffer {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let end = self.buf.position().saturating_add(data.len() as u64);
        if end > self.max {
            return Err(std::io::Error::other("voice note over the size limit"));
        }
        self.buf.write(data)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for CappedBuffer {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.buf.seek(pos)
    }
}

/// Transcribes a voice note (Ogg/Opus; other formats through the phone
/// path's decoder). Errors are short sentences for the chat.
pub async fn transcribe(state: &AppState, bytes: Vec<u8>) -> Result<String, String> {
    if bytes.len() as u64 > MAX_VOICE_BYTES {
        return Err(TOO_LONG.into());
    }
    let tmp = state.paths.data_dir.join("tmp");
    std::fs::create_dir_all(&tmp).map_err(|_| NOT_UNDERSTOOD.to_string())?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let wav = tmp.join(format!("voz-{id}.wav"));
    let src = tmp.join(format!("voz-{id}.m4a"));
    let wav_for_task = wav.clone();
    let src_for_task = src.clone();
    let decoded = tokio::task::spawn_blocking(move || -> Result<(), String> {
        if voice_note::is_ogg(&bytes) {
            let out =
                voice_note::ogg_opus_to_wav16k(&bytes, MAX_VOICE_SECONDS).map_err(|e| match e {
                    voice_note::VoiceNoteError::TooLong(_) => TOO_LONG.to_string(),
                    other => other.to_string(),
                })?;
            std::fs::write(&wav_for_task, out).map_err(|e| e.to_string())
        } else {
            std::fs::write(&src_for_task, &bytes).map_err(|e| e.to_string())?;
            crate::remote::audio::to_wav(&src_for_task, &wav_for_task)
        }
    })
    .await
    .map_err(|_| NOT_UNDERSTOOD.to_string())
    .and_then(|r| r);
    let _ = std::fs::remove_file(&src);
    if let Err(e) = decoded {
        let _ = std::fs::remove_file(&wav);
        tracing::warn!("voice note decode failed");
        return Err(if e == TOO_LONG {
            e
        } else {
            NOT_UNDERSTOOD.into()
        });
    }
    let started = Instant::now();
    let text = crate::speech::transcribe_path(state, &wav).await;
    let _ = std::fs::remove_file(&wav);
    let text = text.map_err(|e| format!("Não consegui transcrever o áudio: {}", e.message))?;
    tracing::info!(
        ms = started.elapsed().as_millis() as u64,
        chars = text.len(),
        "voice note transcribed"
    );
    Ok(text.trim().to_string())
}

// ------------------------------------------------------------ voice out

/// How an answer goes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyMode {
    Text,
    /// A voice note only.
    Voice,
    /// A voice note and the full text: the answer has code, links or a
    /// table (which do not survive speech), or is long.
    VoiceAndText,
}

/// Text in → text. Voice in → voice, plus the text when it carries what
/// cannot be heard (code, links, tables) or is longer than a short answer.
pub fn reply_mode(voice_in: bool, answer: &str) -> ReplyMode {
    if !voice_in {
        return ReplyMode::Text;
    }
    let has_code = answer.contains("```") || answer.matches('`').count() >= 2;
    let has_link =
        answer.contains("http://") || answer.contains("https://") || answer.contains("www.");
    let has_table = answer.lines().any(|l| {
        let t = l.trim();
        t.starts_with('|') && t.matches('|').count() >= 2
    });
    let long = buro_speech::speakable(answer).chars().count() > SPOKEN_LIMIT;
    if has_code || has_link || has_table || long {
        ReplyMode::VoiceAndText
    } else {
        ReplyMode::Voice
    }
}

/// A WAV (Piper's output) as a voice note, written next to it as `.ogg`.
pub async fn voice_note_from_wav(wav: &Path) -> Result<(PathBuf, VoiceNote), String> {
    let wav = wav.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&wav).map_err(|e| e.to_string())?;
        let note = voice_note::wav_to_voice_note(&bytes).map_err(|e| e.to_string())?;
        let ogg = wav.with_extension("ogg");
        std::fs::write(&ogg, &note.ogg).map_err(|e| e.to_string())?;
        Ok((ogg, note))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Speaks `answer` with the natural voice (kept with the conversation, and
/// shown on the computer as an audio message) and returns the WAV.
pub async fn speak(
    app: &AppHandle,
    state: &AppState,
    conversation_id: &str,
    answer: &str,
) -> Result<PathBuf, String> {
    let asset_id = crate::tts::synthesize_to_asset(state, conversation_id, None, answer)
        .await
        .map_err(|e| e.message)?;
    let asset = state
        .store()
        .and_then(|s| Ok(s.get_asset(&asset_id)?))
        .map_err(|e| e.message)?;
    if let Ok(store) = state.store() {
        if let Ok(m) = store.add_message_with_meta(
            conversation_id,
            buro_conversations::Role::Notice,
            "Resposta em áudio",
            buro_conversations::MessageStatus::Complete,
            Some(serde_json::json!({ "type": "audio", "assetId": asset_id })),
        ) {
            crate::image::emit_global(
                app,
                conversation_id,
                crate::commands::chat::ChatEvent::Notice { message: m },
            );
        }
    }
    Ok(PathBuf::from(asset.path))
}

/// The WAV of an audio message ([`NoticeAction::Audio`]), e.g. the answer
/// to "me mande um áudio".
pub fn audio_asset_path(state: &AppState, id: &str) -> Option<PathBuf> {
    state
        .store()
        .ok()?
        .get_asset(id)
        .ok()
        .map(|a| PathBuf::from(a.path))
}

/// What a voice-in turn sends after the model's answer: the voice note
/// (or the text when the voice cannot be made) and the text when
/// [`reply_mode`] asks for it.
pub async fn voice_reply(
    app: &AppHandle,
    state: &AppState,
    channel: &str,
    conversation_id: &str,
    owner: bool,
    answer: &str,
    say: &(dyn Fn(String) + Send + Sync),
) -> VoiceReply {
    let mode = reply_mode(true, answer);
    let mut out = VoiceReply::default();
    let ready = match prepare(state, Component::Voice, owner).await {
        Ok(None) => true,
        Ok(Some(i)) => {
            say(i.notice_text());
            match install(app, state, channel, &i).await {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!(error = %e, "voice install from a chat failed");
                    false
                }
            }
        }
        Err(_) => false,
    };
    if ready {
        match speak(app, state, conversation_id, answer).await {
            Ok(wav) => out.wav = Some(wav),
            Err(e) => tracing::warn!(error = %e, "voice reply failed; sending text"),
        }
    }
    if out.wav.is_none() || mode == ReplyMode::VoiceAndText {
        out.text = Some(answer.to_string());
    }
    out
}

/// One item a voice turn sends after the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spoken {
    Text(String),
    /// A voice note from this WAV; `fallback` is sent if it cannot be.
    Voice {
        wav: PathBuf,
        fallback: Option<String>,
    },
}

/// The end of a voice-in turn: the held `answer` goes back as a voice note
/// (and as text when [`reply_mode`] says so). `already_spoken`: the chat
/// itself answered with audio ("me mande um áudio").
#[allow(clippy::too_many_arguments)]
pub async fn finish_voice_turn(
    app: &AppHandle,
    state: &AppState,
    channel: &str,
    conversation_id: &str,
    owner: bool,
    answer: &str,
    already_spoken: bool,
    out: &(dyn Fn(Spoken) + Send + Sync),
) {
    if answer.is_empty() {
        return;
    }
    if already_spoken {
        if reply_mode(true, answer) == ReplyMode::VoiceAndText {
            out(Spoken::Text(answer.to_string()));
        }
        return;
    }
    let say = |t: String| out(Spoken::Text(t));
    let reply = voice_reply(app, state, channel, conversation_id, owner, answer, &say).await;
    if let Some(wav) = reply.wav {
        let fallback = reply.text.is_none().then(|| answer.to_string());
        out(Spoken::Voice { wav, fallback });
    }
    if let Some(t) = reply.text {
        out(Spoken::Text(t));
    }
}

#[derive(Debug, Default)]
pub struct VoiceReply {
    pub wav: Option<PathBuf>,
    pub text: Option<String>,
}

// ------------------------------------------------------------ SIM / NÃO

/// The owner's answer to a "SIM/NÃO" question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    Yes,
    No,
}

/// "sim", "s", "pode", "confirmo"… → Yes; "não", "n", "cancela"… → No.
/// Only a whole short reply counts: "não, quero um gato azul" is a new
/// message, not an answer.
///
/// Everyday acknowledgements ("ok", "claro") are not a "sim": the question
/// asks for SIM, and "ok" answers many other things.
pub fn parse_reply(text: &str) -> Option<Reply> {
    let t: String = text
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    const YES: &[&str] = &[
        "sim",
        "s",
        "pode",
        "confirmo",
        "confirmar",
        "confirma",
        "pode sim",
        "sim pode",
        "pode gerar",
        "sim por favor",
        "yes",
    ];
    const NO: &[&str] = &[
        "não",
        "nao",
        "n",
        "não quero",
        "nao quero",
        "cancela",
        "cancelar",
        "no",
        "agora não",
        "agora nao",
    ];
    if YES.contains(&t.as_str()) {
        Some(Reply::Yes)
    } else if NO.contains(&t.as_str()) {
        Some(Reply::No)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parked {
    pub pending_id: String,
    pub conversation_id: String,
    /// The card's message, to check it still waits.
    pub notice_id: String,
    at: Instant,
}

/// Questions waiting for "SIM/NÃO", one per chat (the latest wins).
#[derive(Default)]
pub struct ParkedConfirms(std::sync::Mutex<HashMap<String, Parked>>);

impl ParkedConfirms {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Parked>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn park(
        &self,
        chat: &str,
        pending_id: &str,
        conversation_id: &str,
        notice_id: &str,
        now: Instant,
    ) {
        self.map().insert(
            chat.to_string(),
            Parked {
                pending_id: pending_id.to_string(),
                conversation_id: conversation_id.to_string(),
                notice_id: notice_id.to_string(),
                at: now,
            },
        );
    }

    /// The parked question this message answers. Only the *next* message of
    /// that chat can answer it, and only when it is a whole "SIM/NÃO",
    /// within [`CONFIRM_TTL`], while `still_waiting` says the card was not
    /// answered elsewhere (the computer). Whatever the message, the question
    /// is taken out: an unrelated message ("e o tempo hoje?") disarms it, so
    /// a later "sim" meant for something else never starts a download.
    pub fn answer(
        &self,
        chat: &str,
        text: &str,
        now: Instant,
        still_waiting: impl FnOnce(&Parked) -> bool,
    ) -> Option<(Parked, Reply)> {
        let p = self.map().remove(chat)?;
        if now.saturating_duration_since(p.at) > CONFIRM_TTL {
            return None;
        }
        let reply = parse_reply(text)?;
        still_waiting(&p).then_some((p, reply))
    }

    /// Puts a question back (its card was busy: the owner can say "sim"
    /// again once the current answer ends). A newer question wins.
    pub fn restore(&self, chat: &str, p: Parked) {
        self.map().entry(chat.to_string()).or_insert(p);
    }
}

/// What a channel does with a notice of the turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeAction {
    /// A media card for the owner: asked in the chat as SIM/NÃO and parked.
    Ask {
        question: String,
        pending_id: String,
    },
    /// An audio answer ("me mande um áudio"), for the owner: sent as a
    /// voice note.
    Audio { asset_id: String },
    /// Anything else: the usual notice filter decides.
    Other,
}

/// Pure, so the owner/guest rules are tested below: guests never get the
/// SIM/NÃO question (no costly actions) nor voice notes.
pub fn notice_action(owner: bool, meta: &serde_json::Value) -> NoticeAction {
    if !owner {
        return NoticeAction::Other;
    }
    if meta["status"] == "waiting" {
        if let (Some(question), Some(pid)) = (
            crate::media_confirm::remote_question(meta),
            meta["pendingId"].as_str(),
        ) {
            return NoticeAction::Ask {
                question,
                pending_id: pid.to_string(),
            };
        }
    }
    if meta["type"] == "audio" {
        if let Some(id) = meta["assetId"].as_str() {
            return NoticeAction::Audio {
                asset_id: id.to_string(),
            };
        }
    }
    NoticeAction::Other
}

/// Is this answer held to be sent as a voice note at the end of the turn?
/// Only a complete answer of a voice-in turn: text in → text out, and a
/// cut answer goes as text right away.
pub fn hold_for_voice(voice_in: bool, status: buro_conversations::MessageStatus) -> bool {
    voice_in && status == buro_conversations::MessageStatus::Complete
}

/// A chat's message, checked against a question parked in that chat: the
/// owner's "sim"/"não" (see [`ParkedConfirms::answer`]) while the card
/// still waits in the store.
pub fn take_answer(
    state: &AppState,
    confirms: &ParkedConfirms,
    chat: &str,
    text: &str,
) -> Option<(Parked, Reply)> {
    confirms.answer(chat, text, Instant::now(), |p| {
        crate::media_confirm::card_waiting(state, &p.conversation_id, &p.notice_id, &p.pending_id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_install_decision() {
        // Already installed: the owner uses it, nothing installs.
        assert_eq!(install_plan(true, true, true, true), InstallPlan::Ready);
        assert_eq!(install_plan(true, true, true, false), InstallPlan::Ready);
        // The owner, automatic installs on: install.
        assert_eq!(install_plan(true, false, true, true), InstallPlan::Install);
        // The owner's switch off: explain how to allow it, do not install.
        assert_eq!(
            install_plan(true, false, true, false),
            InstallPlan::AutoInstallOff
        );
        // Guests never install, whatever the settings, and get no voice
        // even when it is installed (the same text either way).
        assert_eq!(install_plan(false, false, true, true), InstallPlan::Guest);
        assert_eq!(install_plan(false, true, true, true), InstallPlan::Guest);
        assert_eq!(
            install_plan(true, false, false, true),
            InstallPlan::Unsupported
        );
        let off = refusal_text(Component::Speech, InstallPlan::AutoInstallOff).unwrap();
        assert!(off.contains("Instalar automaticamente"));
        assert!(refusal_text(Component::Speech, InstallPlan::Guest)
            .unwrap()
            .contains("texto"));
        assert_eq!(refusal_text(Component::Speech, InstallPlan::Install), None);
    }

    #[test]
    fn install_notice_says_what_and_how_big() {
        let i = Install {
            component: Component::Speech,
            reference: "whisper:x/y".into(),
            size: 260_000_000,
        };
        assert_eq!(
            i.notice_text(),
            "Instalando o reconhecimento de voz (≈260 MB), já te respondo."
        );
    }

    #[test]
    fn reply_modality_rule() {
        // Text in → text out, always.
        assert_eq!(reply_mode(false, "Bom dia!"), ReplyMode::Text);
        assert_eq!(reply_mode(false, "```\ncode\n```"), ReplyMode::Text);
        // Voice in, short plain answer → voice only.
        assert_eq!(reply_mode(true, "Bom dia! Tudo certo."), ReplyMode::Voice);
        // Code, links, tables or a long answer → voice and text.
        assert_eq!(
            reply_mode(true, "Rode `cargo test` assim."),
            ReplyMode::VoiceAndText
        );
        assert_eq!(
            reply_mode(true, "Veja em https://example.com"),
            ReplyMode::VoiceAndText
        );
        assert_eq!(
            reply_mode(true, "| a | b |\n|---|---|\n| 1 | 2 |"),
            ReplyMode::VoiceAndText
        );
        assert_eq!(
            reply_mode(true, &"palavra ".repeat(300)),
            ReplyMode::VoiceAndText
        );
    }

    #[test]
    fn limits() {
        assert!(within_limits(Some(60), Some(1_000_000)));
        assert!(within_limits(None, None));
        assert!(!within_limits(Some(301), None));
        assert!(!within_limits(None, Some(MAX_VOICE_BYTES + 1)));
    }

    #[test]
    fn sim_nao_parser() {
        for y in [
            "sim",
            "SIM",
            "s",
            "Pode",
            "confirmo",
            "sim!",
            " sim, pode ",
            "Sim por favor.",
        ] {
            assert_eq!(parse_reply(y), Some(Reply::Yes), "{y}");
        }
        for n in ["não", "NAO", "n", "Não.", "cancela"] {
            assert_eq!(parse_reply(n), Some(Reply::No), "{n}");
        }
        for other in [
            "ok",
            "claro",
            "não, quero um gato azul",
            "sim e faz um vídeo também",
            "",
            "talvez",
        ] {
            assert_eq!(parse_reply(other), None, "{other}");
        }
    }

    #[test]
    fn a_question_waits_ten_minutes_in_its_chat() {
        let parked = ParkedConfirms::default();
        let waiting = |_: &Parked| true;
        let t0 = Instant::now();
        parked.park("self", "p1", "c1", "n1", t0);
        // Another chat does not answer it.
        assert_eq!(parked.answer("5511", "sim", t0, waiting), None);
        let (p, r) = parked
            .answer("self", "sim", t0 + Duration::from_secs(60), waiting)
            .unwrap();
        assert_eq!((p.pending_id.as_str(), r), ("p1", Reply::Yes));
        assert_eq!(p.notice_id, "n1");
        // Answered once.
        assert_eq!(parked.answer("self", "sim", t0, waiting), None);
        // Expired: forgotten.
        parked.park("self", "p2", "c1", "n2", t0);
        assert_eq!(
            parked.answer(
                "self",
                "sim",
                t0 + CONFIRM_TTL + Duration::from_secs(1),
                waiting
            ),
            None
        );
        assert_eq!(parked.answer("self", "sim", t0, waiting), None);
    }

    #[test]
    fn another_message_disarms_the_question() {
        let parked = ParkedConfirms::default();
        let waiting = |_: &Parked| true;
        let t0 = Instant::now();
        parked.park("self", "p1", "c1", "n1", t0);
        // The owner moves on…
        assert_eq!(parked.answer("self", "e o tempo hoje?", t0, waiting), None);
        // …so a later "sim" (to another question) starts nothing.
        assert_eq!(
            parked.answer("self", "sim", t0 + Duration::from_secs(180), waiting),
            None
        );
    }

    #[test]
    fn a_card_answered_on_the_computer_is_not_confirmed_by_chat() {
        let parked = ParkedConfirms::default();
        let t0 = Instant::now();
        parked.park("self", "p1", "c1", "n1", t0);
        // "Só responder" was pressed on the desktop: "sim" is a new message.
        assert_eq!(parked.answer("self", "sim", t0, |_| false), None);
        // And it is forgotten.
        assert_eq!(parked.answer("self", "sim", t0, |_| true), None);
        // A busy card goes back and can be answered again.
        parked.park("self", "p2", "c1", "n2", t0);
        let (p, _) = parked.answer("self", "sim", t0, |_| true).unwrap();
        parked.restore("self", p);
        assert!(parked.answer("self", "sim", t0, |_| true).is_some());
    }

    #[test]
    fn notices_for_owner_and_guest() {
        let card = serde_json::json!({
            "type": "confirmMedia",
            "status": "waiting",
            "pendingId": "p1",
            "kind": "image",
            "prompt": "um gato",
        });
        let audio = serde_json::json!({ "type": "audio", "assetId": "a1" });
        // Guests never get the SIM/NÃO question nor voice notes.
        assert_eq!(notice_action(false, &card), NoticeAction::Other);
        assert_eq!(notice_action(false, &audio), NoticeAction::Other);
        // The owner gets the audio as a voice note…
        assert_eq!(
            notice_action(true, &audio),
            NoticeAction::Audio {
                asset_id: "a1".into()
            }
        );
        // …and a waiting card as a question, only while it waits.
        assert_eq!(
            notice_action(true, &card),
            NoticeAction::Ask {
                question: crate::media_confirm::remote_question(&card).unwrap(),
                pending_id: "p1".into()
            }
        );
        let mut done = card.clone();
        done["status"] = "accepted".into();
        assert_eq!(notice_action(true, &done), NoticeAction::Other);
        assert_eq!(
            notice_action(true, &serde_json::json!({})),
            NoticeAction::Other
        );
    }

    #[test]
    fn only_complete_voice_answers_are_held() {
        use buro_conversations::MessageStatus as S;
        // Text in → text out, sent at once.
        assert!(!hold_for_voice(false, S::Complete));
        // Voice in → held for the voice note.
        assert!(hold_for_voice(true, S::Complete));
        // A cut answer goes as text right away.
        assert!(!hold_for_voice(true, S::Cancelled));
    }

    #[test]
    fn capped_buffer_refuses_to_grow() {
        use std::io::{Seek, Write};
        let mut b = CappedBuffer::new(4);
        b.write_all(b"abcd").unwrap();
        assert!(b.write_all(b"e").is_err());
        b.truncate(0);
        b.rewind().unwrap();
        b.write_all(b"xy").unwrap();
        assert_eq!(b.into_inner(), b"xy");
    }
}
