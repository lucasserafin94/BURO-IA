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
//!   "Instalar automaticamente" switch. Guests never install anything.
//! - **Voice out.** Voice in → voice reply; text in → text reply. See
//!   [`reply_mode`] for when the text goes too.
//! - **SIM/NÃO.** A media card parked by a channel turn is asked in the chat
//!   ([`crate::media_confirm::remote_question`]); the owner's next "sim"
//!   within [`CONFIRM_TTL`] answers that same card.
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
    /// A guest (a WhatsApp contact other than the owner): never installs.
    Guest,
}

/// Pure, so it is tested below.
pub fn install_plan(
    owner: bool,
    installed: bool,
    supported: bool,
    auto_install: bool,
) -> InstallPlan {
    if installed {
        InstallPlan::Ready
    } else if !owner {
        InstallPlan::Guest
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
        InstallPlan::Guest => Some("Por aqui eu só consigo responder mensagens de texto. Pode escrever?".into()),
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
    wait_download(state, &d.id).await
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

/// Waits for a download to finish.
pub async fn wait_download(state: &AppState, id: &str) -> Result<(), String> {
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
            return Err("A instalação está demorando demais; veja no BURO do computador.".into());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

// ------------------------------------------------------------ voice in

/// Is a voice note within the limits (when the channel says its size and
/// length before downloading)?
pub fn within_limits(seconds: Option<u32>, bytes: Option<u64>) -> bool {
    seconds.is_none_or(|s| s <= MAX_VOICE_SECONDS) && bytes.is_none_or(|b| b <= MAX_VOICE_BYTES)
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

/// The WAV of an audio message (`meta.type == "audio"`), e.g. the answer to
/// "me mande um áudio".
pub fn audio_asset_path(state: &AppState, meta: &serde_json::Value) -> Option<PathBuf> {
    if meta.get("type").and_then(|t| t.as_str()) != Some("audio") {
        return None;
    }
    let id = meta.get("assetId")?.as_str()?;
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
        "claro",
        "ok",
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
    at: Instant,
}

/// Questions waiting for "SIM/NÃO", one per chat (the latest wins).
#[derive(Default)]
pub struct ParkedConfirms(std::sync::Mutex<HashMap<String, Parked>>);

impl ParkedConfirms {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Parked>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn park(&self, chat: &str, pending_id: &str, conversation_id: &str, now: Instant) {
        self.map().insert(
            chat.to_string(),
            Parked {
                pending_id: pending_id.to_string(),
                conversation_id: conversation_id.to_string(),
                at: now,
            },
        );
    }

    /// The parked question this message answers, if it is a "SIM/NÃO"
    /// within [`CONFIRM_TTL`]. An expired question is forgotten; another
    /// message leaves the question waiting.
    pub fn answer(&self, chat: &str, text: &str, now: Instant) -> Option<(Parked, Reply)> {
        let mut map = self.map();
        let fresh = map
            .get(chat)
            .is_some_and(|p| now.saturating_duration_since(p.at) <= CONFIRM_TTL);
        if !fresh {
            map.remove(chat);
            return None;
        }
        let reply = parse_reply(text)?;
        map.remove(chat).map(|p| (p, reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_install_decision() {
        // Already installed: everyone uses it, nothing installs.
        assert_eq!(install_plan(true, true, true, true), InstallPlan::Ready);
        assert_eq!(install_plan(false, true, true, false), InstallPlan::Ready);
        // The owner, automatic installs on: install.
        assert_eq!(install_plan(true, false, true, true), InstallPlan::Install);
        // The owner's switch off: explain how to allow it, do not install.
        assert_eq!(
            install_plan(true, false, true, false),
            InstallPlan::AutoInstallOff
        );
        // Guests never install, whatever the settings.
        assert_eq!(install_plan(false, false, true, true), InstallPlan::Guest);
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
        let t0 = Instant::now();
        parked.park("self", "p1", "c1", t0);
        // Another message leaves the question waiting.
        assert_eq!(parked.answer("self", "e o tempo hoje?", t0), None);
        // Another chat does not answer it.
        assert_eq!(parked.answer("5511", "sim", t0), None);
        let (p, r) = parked
            .answer("self", "sim", t0 + Duration::from_secs(60))
            .unwrap();
        assert_eq!((p.pending_id.as_str(), r), ("p1", Reply::Yes));
        // Answered once.
        assert_eq!(parked.answer("self", "sim", t0), None);
        // Expired: forgotten.
        parked.park("self", "p2", "c1", t0);
        assert_eq!(
            parked.answer("self", "sim", t0 + CONFIRM_TTL + Duration::from_secs(1)),
            None
        );
        assert_eq!(parked.answer("self", "sim", t0), None);
    }
}
