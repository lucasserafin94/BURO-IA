//! "Quer que eu gere…?": an image, an edit of a photo or a video (or the
//! model download one of them needs) never starts by itself. Whatever the
//! router or a model decided, and whatever "Autorizar tudo" or "Instalar
//! automaticamente" say, the request is parked (`PendingExecution`) behind a
//! card in the conversation. Its buttons run exactly what the card shows:
//! "Gerar" / "Baixar e gerar" make that kind with that prompt (no routing
//! again), "Só responder" answers the message as plain conversation. The
//! card works after a restart (the pending row and the card's meta are in
//! the database).
//!
//! Where nobody can press the card (Telegram, WhatsApp, the phone, a
//! scheduled task) nothing is generated: the message is answered as
//! conversation, and the card, posted after that answer, says to confirm on
//! the computer (its "Gerar" works there). On WhatsApp (the owner's
//! self-chat) and Telegram the card is also asked in the chat ("Responda
//! SIM ou NÃO"): the owner's "sim" within 10 minutes runs the same card
//! through the same checks ([`confirm_from_channel`]), audited. Guests never
//! get cards.
//!
//! Incident that led here: a long voice message *describing* the app ("o
//! BURO pode criar imagens, vídeos…") started a video by itself.

use crate::commands::chat::{ChatEvent, GenerationGuard, TurnOptions};
use crate::error::{CmdResult, CommandError};
use crate::image::Media;
use crate::settings::AppSettings;
use crate::state::AppState;
use crate::turn::{begin_if_idle, mark_background, TurnMark};
use buro_capability_router::{
    classify_scored, Classification, ExecutionPlan, Intent, HIGH_CONFIDENCE, MAX_PROMPT_CHARS,
};
use buro_conversations::{Message, MessageStatus, PendingStatus, Role, Store, StoreResult};
use buro_core::Capability;
use serde_json::{json, Value};
use std::future::Future;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, State};

/// `capability` of the parked request.
pub const PENDING_KEY: &str = "MEDIA_CONFIRM";

/// The media an intent makes.
pub fn media_of(intent: Intent) -> Option<Media> {
    match intent {
        Intent::ImageGeneration => Some(Media::Image),
        Intent::ImageEditing => Some(Media::ImageEdit),
        Intent::VideoGeneration => Some(Media::Video),
        _ => None,
    }
}

pub fn intent_of(media: Media) -> Intent {
    match media {
        Media::Image => Intent::ImageGeneration,
        Media::ImageEdit => Intent::ImageEditing,
        Media::Video => Intent::VideoGeneration,
    }
}

/// `kind` on the card (`MediaKind` in TS).
pub fn kind_name(media: Media) -> &'static str {
    match media {
        Media::Image => "image",
        Media::ImageEdit => "imageEdit",
        Media::Video => "video",
    }
}

pub fn kind_of(name: &str) -> Option<Media> {
    match name {
        "image" => Some(Media::Image),
        "imageEdit" => Some(Media::ImageEdit),
        "video" => Some(Media::Video),
        _ => None,
    }
}

/// What a turn does with its intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Not media, or a plain-answer turn: nothing to confirm.
    Run,
    /// A card asks on the desktop; nothing else happens in this turn.
    Card,
    /// Nobody can press a card here: answer as conversation, then post the
    /// card for the computer.
    RemoteCard,
}

/// The gate, for one turn. `desktop`: typed in the desktop's box
/// (`crate::delegate::is_desktop_turn`).
pub fn gate(intent: Intent, chat_only: bool, desktop: bool) -> Gate {
    if chat_only || media_of(intent).is_none() {
        Gate::Run
    } else if desktop {
        Gate::Card
    } else {
        Gate::RemoteCard
    }
}

/// The model to download before generating.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    /// Empty when no model is recommended for this computer (the install
    /// card then lists the choices).
    pub model_name: String,
    pub size: u64,
}

/// A Guru member that makes the image (its own model, a background job).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamImage {
    pub model: String,
    pub alias: String,
}

/// What a card offers.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub media: Media,
    pub prompt: String,
    /// A short direct request: the card says it plainly.
    pub direct: bool,
    pub download: Option<Download>,
    /// The turn was already answered as conversation (phone, Telegram,
    /// WhatsApp, a scheduled task, a Guru team): only "Gerar" is offered.
    pub remote: bool,
    pub team: Option<TeamImage>,
}

impl Offer {
    /// The card for a routed message.
    #[allow(clippy::too_many_arguments)]
    pub async fn for_request(
        state: &AppState,
        settings: &AppSettings,
        plan: &ExecutionPlan,
        media: Media,
        scored: &Classification,
        text: &str,
        local_only: bool,
        remote: bool,
    ) -> Self {
        let download = if cloud_route(settings, local_only, media) {
            None
        } else {
            download_needed(state, plan, media).await
        };
        Self {
            media,
            prompt: prompt_of(scored, text),
            direct: scored.confidence >= HIGH_CONFIDENCE,
            download,
            remote,
            team: None,
        }
    }

    /// A request parked by an install that started by itself before cards
    /// existed: the model is there now, only the generation is asked.
    pub fn legacy(media: Media, text: &str) -> Self {
        Self {
            media,
            prompt: prompt_of(&classify_scored(text, &[]), text),
            direct: false,
            download: None,
            remote: false,
            team: None,
        }
    }

    /// An image part of a Guru team (its plan or an `@menção`).
    pub fn for_team(task: &str, team: TeamImage) -> Self {
        Self {
            media: Media::Image,
            prompt: prompt_of(&classify_scored(task, &[]), task),
            direct: false,
            download: None,
            remote: true,
            team: Some(team),
        }
    }
}

/// The subject the router found, or the trimmed message.
pub fn prompt_of(scored: &Classification, text: &str) -> String {
    scored
        .extracted_prompt
        .clone()
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| crate::arbiter::cap(text.trim(), MAX_PROMPT_CHARS))
}

/// Images (and edits) go to the cloud image model when one is set up.
pub fn cloud_route(settings: &AppSettings, local_only: bool, media: Media) -> bool {
    media != Media::Video
        && settings.cloud.enabled
        && !local_only
        && settings.cloud.image_model.is_some()
}

fn media_missing(plan: &ExecutionPlan) -> bool {
    plan.missing.iter().any(|c| {
        matches!(
            c,
            Capability::ImageGeneration | Capability::ImageEditing | Capability::VideoGeneration
        )
    })
}

async fn download_needed(state: &AppState, plan: &ExecutionPlan, media: Media) -> Option<Download> {
    if !media_missing(plan) {
        return None;
    }
    let top = crate::commands::models::recommendations_for(state, media.capability())
        .await
        .ok()
        .and_then(|v| v.top);
    Some(match top {
        Some(e) => Download {
            model_name: e.descriptor.name.clone(),
            size: e.recommendation.download_size,
        },
        None => Download {
            model_name: String::new(),
            size: 0,
        },
    })
}

/// "5,2 GB", "800 MB".
pub fn size_text(bytes: u64) -> String {
    const GB: f64 = 1_000_000_000.0;
    if bytes as f64 >= GB {
        format!("{:.1} GB", bytes as f64 / GB).replace('.', ",")
    } else {
        format!("{} MB", (bytes as f64 / 1_000_000.0).round().max(1.0))
    }
}

fn clean(prompt: &str) -> String {
    prompt.replace('*', "").replace(['\n', '\r'], " ")
}

/// The card's text.
pub fn card_text(offer: &Offer) -> String {
    let p = clean(&offer.prompt);
    let what = match offer.media {
        Media::Image | Media::ImageEdit => "uma imagem de",
        Media::Video => "um vídeo de",
    };
    let mut text = match (offer.media, offer.direct) {
        (Media::ImageEdit, true) => format!("Vou editar a foto assim: **{p}**. Posso começar?"),
        (Media::ImageEdit, false) => format!("Quer que eu edite a foto assim: **{p}**?"),
        (_, true) => format!("Vou gerar {what}: **{p}**. Posso começar?"),
        (_, false) => format!("Quer que eu gere {what}: **{p}**?"),
    };
    if let Some(d) = &offer.download {
        let noun = match offer.media {
            Media::Video => "vídeo",
            _ => "imagem",
        };
        if d.model_name.is_empty() {
            text.push_str(&format!(" Para isso preciso baixar um modelo de {noun}."));
        } else if d.size > 0 {
            text.push_str(&format!(
                " Para isso preciso baixar o **{}** ({}).",
                d.model_name,
                size_text(d.size)
            ));
        } else {
            text.push_str(&format!(
                " Para isso preciso baixar o **{}**.",
                d.model_name
            ));
        }
    }
    text
}

/// The line for a turn from Telegram, WhatsApp, the phone or a scheduled
/// task (also the card's text on the computer).
pub fn remote_text(offer: &Offer) -> String {
    let what = match offer.media {
        Media::Image => "a imagem",
        Media::ImageEdit => "a edição da foto",
        Media::Video => "o vídeo",
    };
    format!(
        "Daqui eu não gero {what} (**{}**): imagens, edições de foto e vídeos só começam depois \
         de uma confirmação no computador. Para fazer, clique em **Gerar** no cartão desta \
         conversa, no BURO do computador.",
        clean(&offer.prompt)
    )
}

/// The card's meta (`confirmMedia`). It keeps what to make, so the buttons
/// never route the message again.
pub fn card_meta(pending_id: &str, offer: &Offer) -> Value {
    let mut meta = json!({
        "type": "confirmMedia",
        "pendingId": pending_id,
        "kind": kind_name(offer.media),
        "prompt": offer.prompt,
        "needsDownload": offer.download.as_ref().map(|d| json!({
            "modelName": d.model_name,
            "size": d.size,
        })),
        "status": "waiting",
    });
    if offer.remote {
        meta["remote"] = json!(true);
    }
    if let Some(t) = &offer.team {
        meta["team"] = json!({ "model": t.model, "alias": t.alias });
    }
    meta
}

/// What a card's "Gerar" runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Confirmed {
    pub media: Media,
    pub prompt: String,
    pub team: Option<TeamImage>,
}

/// The card's saved request (`None` for another kind of message).
pub fn confirmed_of(meta: &Value) -> Option<Confirmed> {
    if meta["type"].as_str() != Some("confirmMedia") {
        return None;
    }
    let media = kind_of(meta["kind"].as_str()?)?;
    let prompt = meta["prompt"].as_str()?.trim().to_string();
    if prompt.is_empty() {
        return None;
    }
    let team = match (
        meta["team"]["model"].as_str(),
        meta["team"]["alias"].as_str(),
    ) {
        (Some(model), Some(alias)) => Some(TeamImage {
            model: model.to_string(),
            alias: alias.to_string(),
        }),
        _ => None,
    };
    Some(Confirmed {
        media,
        prompt,
        team,
    })
}

/// A confirmed request that waited for its model ("Baixar e gerar"): the
/// install card's `mediaKind` and `prompt`.
pub fn install_resume_of(meta: &Value) -> Option<(Media, String)> {
    if meta["type"].as_str() != Some("installRequired") {
        return None;
    }
    let media = kind_of(meta["mediaKind"].as_str()?)?;
    let prompt = meta["prompt"].as_str()?.trim().to_string();
    (!prompt.is_empty()).then_some((media, prompt))
}

// ------------------------------------------------------------ deferred cards

type Deferred = Arc<Mutex<Vec<(Offer, Message)>>>;

tokio::task_local! {
    static DEFERRED: Deferred;
}

/// Runs a turn and returns the cards it deferred to after its answer.
pub async fn with_deferred<F: Future>(f: F) -> (F::Output, Vec<(Offer, Message)>) {
    let slot: Deferred = Arc::default();
    let out = DEFERRED.scope(slot.clone(), f).await;
    let items = slot
        .lock()
        .map(|mut v| std::mem::take(&mut *v))
        .unwrap_or_default();
    (out, items)
}

/// Posts this card after the turn's answer (see [`with_deferred`]).
pub fn defer(offer: Offer, user_message: &Message) {
    let queued = DEFERRED.try_with(|d| {
        if let Ok(mut v) = d.lock() {
            v.push((offer, user_message.clone()));
        }
    });
    if queued.is_err() {
        tracing::warn!("media card deferred outside a turn; not posted");
    }
}

// ------------------------------------------------------------ the card

/// Parks the request and stores its card (the caller emits it).
pub fn park(
    state: &AppState,
    cid: &str,
    user_message: &Message,
    offer: &Offer,
) -> CmdResult<Message> {
    let store = state.store()?;
    Ok(park_in(&store, cid, user_message, offer)?)
}

/// [`park`] at startup, before there is an [`AppState`].
pub fn park_in(
    store: &Store,
    cid: &str,
    user_message: &Message,
    offer: &Offer,
) -> StoreResult<Message> {
    let pending = store.add_pending(cid, &user_message.id, PENDING_KEY, &offer.prompt)?;
    let text = if offer.remote && offer.team.is_none() {
        remote_text(offer)
    } else {
        card_text(offer)
    };
    let notice = store.add_message_with_meta(
        cid,
        Role::Notice,
        &text,
        MessageStatus::Complete,
        Some(card_meta(&pending.id, offer)),
    )?;
    store.set_pending_notice(&pending.id, &notice.id)?;
    Ok(notice)
}

/// Why a click on the card (or on "Responder à mensagem") was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfirmError {
    #[error("Espere a resposta atual terminar (ou clique em Parar) e tente de novo.")]
    Busy,
    #[error("Esse pedido já foi atendido.")]
    Answered,
    #[error("Este cartão não diz o que gerar.")]
    NotACard,
    #[error("Escolha inválida.")]
    InvalidChoice,
    #[error("Mensagem não encontrada nesta conversa.")]
    NotFound,
}

impl From<ConfirmError> for CommandError {
    fn from(e: ConfirmError) -> Self {
        let code = match e {
            ConfirmError::Busy => "busy",
            ConfirmError::Answered | ConfirmError::NotFound => "not_found",
            ConfirmError::NotACard | ConfirmError::InvalidChoice => "invalid_input",
        };
        CommandError::new(code, e.to_string())
    }
}

/// A button of the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// "Gerar" / "Baixar e gerar".
    Generate,
    /// "Só responder".
    Chat,
}

impl Choice {
    pub fn parse(s: &str) -> Result<Self, ConfirmError> {
        match s {
            "generate" => Ok(Self::Generate),
            "chat" => Ok(Self::Chat),
            _ => Err(ConfirmError::InvalidChoice),
        }
    }
    /// The card's status after the click.
    pub fn status(self) -> &'static str {
        match self {
            Self::Generate => "accepted",
            Self::Chat => "answered",
        }
    }
}

fn set_card_status(app: &AppHandle, state: &AppState, cid: &str, notice_id: &str, status: &str) {
    let Ok(store) = state.store() else {
        return;
    };
    let Ok(mut n) = store.get_message(cid, notice_id) else {
        return;
    };
    let mut meta = n.meta.take().unwrap_or_else(|| json!({}));
    meta["status"] = json!(status);
    if store.set_message_meta(notice_id, &meta).is_ok() {
        if let Ok(updated) = store.get_message(cid, notice_id) {
            crate::image::emit_everywhere(app, cid, ChatEvent::Notice { message: updated });
        }
    }
}

/// "Gerar" / "Baixar e gerar" (`generate`) or "Só responder" (`chat`).
#[tauri::command]
pub async fn resolve_media_confirm(
    app: AppHandle,
    state: State<'_, AppState>,
    pending_id: String,
    choice: String,
) -> CmdResult<()> {
    let choice = Choice::parse(&choice)?;
    let c = claim(&app, &state, &pending_id, choice)?;
    let action = match choice {
        Choice::Generate => Action::Generate(c.confirmed),
        Choice::Chat => Action::Chat,
    };
    spawn_job(
        &app,
        Some((c.pending_id, c.notice_id)),
        c.cid,
        c.user_message,
        action,
        c.turn,
    );
    Ok(())
}

/// A card taken for its job (marked running, its status shown).
struct Claimed {
    pending_id: String,
    notice_id: String,
    cid: String,
    user_message: Message,
    confirmed: Confirmed,
    /// Held until the job ends.
    turn: TurnMark,
}

/// The checks every answer to a card goes through, on the computer or by a
/// "SIM" on WhatsApp/Telegram.
fn claim(
    app: &AppHandle,
    state: &AppState,
    pending_id: &str,
    choice: Choice,
) -> CmdResult<Claimed> {
    let p = state
        .store()?
        .take_pending_by_id(pending_id)?
        .ok_or(ConfirmError::Answered)?;
    let back = |state: &AppState| -> CmdResult<()> {
        state
            .store()?
            .set_pending_status(&p.id, PendingStatus::Waiting)?;
        Ok(())
    };
    if p.capability != PENDING_KEY {
        back(state)?;
        return Err(ConfirmError::NotACard.into());
    }
    let cid = p.conversation_id.clone();
    let Some(turn) = begin_if_idle(state, &cid) else {
        back(state)?;
        return Err(ConfirmError::Busy.into());
    };
    let notice_id = p.notice_message_id.clone().unwrap_or_default();
    let meta = state
        .store()?
        .get_message(&cid, &notice_id)
        .ok()
        .and_then(|n| n.meta)
        .unwrap_or_default();
    let Some(confirmed) = confirmed_of(&meta) else {
        back(state)?;
        return Err(ConfirmError::NotACard.into());
    };
    let Ok(user_message) = state.store()?.get_message(&cid, &p.user_message_id) else {
        state
            .store()?
            .set_pending_status(&p.id, PendingStatus::Failed)?;
        return Err(ConfirmError::NotFound.into());
    };
    set_card_status(app, state, &cid, &notice_id, choice.status());
    // The chat goes on while a team's image is made.
    let turn = if choice == Choice::Generate && confirmed.team.is_some() {
        mark_background(state)
    } else {
        turn
    };
    Ok(Claimed {
        pending_id: p.id,
        notice_id,
        cid,
        user_message,
        confirmed,
        turn,
    })
}

/// The question that replaces the card on WhatsApp and Telegram, for the
/// owner: the reply "SIM" or "NÃO" answers the card (see
/// [`confirm_from_channel`]). `None` for another kind of message.
pub fn remote_question(meta: &Value) -> Option<String> {
    let c = confirmed_of(meta)?;
    let what = match c.media {
        Media::Image => "a imagem",
        Media::ImageEdit => "a edição da foto",
        Media::Video => "o vídeo",
    };
    let p = clean(&c.prompt);
    let d = &meta["needsDownload"];
    let name = d["modelName"].as_str().filter(|n| !n.trim().is_empty());
    let size = d["size"].as_u64().filter(|s| *s > 0);
    let lead = match (name, size) {
        (Some(n), Some(s)) => format!(
            "Quer que eu baixe o **{n}** ({}) e gere {what}: **{p}**?",
            size_text(s)
        ),
        (Some(n), None) => format!("Quer que eu baixe o **{n}** e gere {what}: **{p}**?"),
        (None, _) if !d.is_null() => {
            format!("Quer que eu baixe o modelo necessário e gere {what}: **{p}**?")
        }
        _ => format!("Quer que eu gere {what}: **{p}**?"),
    };
    Some(format!(
        "{lead} Responda **SIM** para confirmar ou **NÃO**. (Vale por 10 minutos.)"
    ))
}

/// The owner's "SIM" (`yes`) or "NÃO" on WhatsApp/Telegram to a parked
/// card. "SIM" runs exactly what the card shows, as its "Gerar" does on the
/// computer: the missing model downloads first (waited for here, so the
/// result reaches the chat), then the image or video is made and sent
/// through `send`. "NÃO" closes the card (the message was already answered
/// as conversation). Both are in the audit log.
///
/// `ack` gets "Certo, vou fazer." / "Tudo bem, não vou gerar." only once the
/// card was taken, so an error is never preceded by a promise.
pub async fn confirm_from_channel(
    app: &AppHandle,
    state: &AppState,
    channel: &str,
    pending_id: &str,
    yes: bool,
    ack: &(dyn Fn(&'static str) + Send + Sync),
    send: &(dyn Fn(ChatEvent) + Send + Sync),
) -> CmdResult<()> {
    if !yes {
        let p = state
            .store()?
            .take_pending_by_id(pending_id)?
            .ok_or(ConfirmError::Answered)?;
        if p.capability != PENDING_KEY {
            state
                .store()?
                .set_pending_status(&p.id, PendingStatus::Waiting)?;
            return Err(ConfirmError::NotACard.into());
        }
        state
            .store()?
            .set_pending_status(&p.id, PendingStatus::Done)?;
        if let Some(n) = &p.notice_message_id {
            set_card_status(app, state, &p.conversation_id, n, Choice::Chat.status());
        }
        remote_audit(state, channel, "media", "denied");
        ack("Tudo bem, não vou gerar.");
        return Ok(());
    }
    let c = claim(app, state, pending_id, Choice::Generate)?;
    remote_audit(state, channel, kind_name(c.confirmed.media), "allowed");
    ack("Certo, vou fazer.");
    let res = async {
        download_first(app, state, &c.cid, &c.confirmed, send).await?;
        run_confirmed(app, state, &c.cid, c.user_message, &c.confirmed, send).await
    }
    .await;
    let (status, card_status) = after_job(res.is_ok());
    let _ = state
        .store()
        .map(|s| s.set_pending_status(&c.pending_id, status));
    if let Some(card_status) = card_status {
        set_card_status(app, state, &c.cid, &c.notice_id, card_status);
    }
    res
}

/// A remote confirmation, without its content.
fn remote_audit(state: &AppState, channel: &str, kind: &str, decision: &str) {
    if let Ok(store) = state.store() {
        let _ = store.audit(
            channel,
            "media.confirm_remote",
            Some(kind),
            decision,
            Some("resposta SIM/NÃO do dono"),
        );
    }
}

/// The model a confirmed request still lacks, downloaded and waited for
/// (on the computer the install card resumes the request instead, which
/// would not reach the chat).
async fn download_first(
    app: &AppHandle,
    state: &AppState,
    cid: &str,
    c: &Confirmed,
    send: &(dyn Fn(ChatEvent) + Send + Sync),
) -> CmdResult<()> {
    if c.team.is_some() {
        return Ok(());
    }
    let settings = state.settings()?;
    let local_only = state.store()?.local_only(cid)?;
    if cloud_route(&settings, local_only, c.media) {
        return Ok(());
    }
    let available = state.available_capabilities(&state.installed_models().await);
    let plan = buro_capability_router::plan_intent(intent_of(c.media), &available);
    if !media_missing(&plan) {
        return Ok(());
    }
    // Without a recommendation, `run_confirmed` posts the list of choices.
    let Some(top) = crate::commands::models::recommendations_for(state, c.media.capability())
        .await
        .ok()
        .and_then(|v| v.top)
    else {
        return Ok(());
    };
    let Some(reference) = top.recommendation.install_ref.clone() else {
        return Ok(());
    };
    let d = crate::commands::models::start_download(
        app,
        state,
        reference,
        Some(top.descriptor.id.clone()),
    )
    .await?;
    let notice = state.store()?.add_message(
        cid,
        Role::Notice,
        &format!(
            "Baixando o **{}** ({}). Quando terminar, eu gero e te mando por aqui.",
            top.descriptor.name,
            size_text(top.recommendation.download_size)
        ),
        MessageStatus::Complete,
    )?;
    send(ChatEvent::Notice { message: notice });
    // The wait is this conversation's work: "Parar", `/parar` and a new
    // message stop it (the download goes on), and the card reads busy.
    let generation = GenerationGuard::start(&state.generations, cid);
    crate::channel_media::wait_download(state, &d.id, Some(generation.token()))
        .await
        .map_err(|m| CommandError::new("download_failed", m))
}

/// Does this card still wait for an answer (not answered on the computer,
/// not running)? The SIM/NÃO of a chat only answers a waiting card.
pub fn card_waiting(state: &AppState, cid: &str, notice_id: &str, pending_id: &str) -> bool {
    state
        .store()
        .ok()
        .and_then(|s| s.get_message(cid, notice_id).ok())
        .and_then(|m| m.meta)
        .is_some_and(|meta| meta["status"] == "waiting" && meta["pendingId"] == pending_id)
}

/// "Responder à mensagem" under a cancelled image or video: the message is
/// answered as plain conversation (nothing is generated).
#[tauri::command]
pub async fn answer_as_chat(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    user_message_id: String,
) -> CmdResult<()> {
    let Some(turn) = begin_if_idle(&state, &conversation_id) else {
        return Err(ConfirmError::Busy.into());
    };
    let user_message = state
        .store()?
        .get_message(&conversation_id, &user_message_id)
        .map_err(|_| ConfirmError::NotFound)?;
    if user_message.role != Role::User {
        return Err(ConfirmError::NotFound.into());
    }
    spawn_job(
        &app,
        None,
        conversation_id,
        user_message,
        Action::Chat,
        turn,
    );
    Ok(())
}

enum Action {
    Generate(Confirmed),
    Chat,
}

/// What happens to a card after its job: done, or back to its buttons when
/// the job failed (a missing key, no model, a refused prompt), so the request
/// can be tried again or answered.
pub fn after_job(ok: bool) -> (PendingStatus, Option<&'static str>) {
    if ok {
        (PendingStatus::Done, None)
    } else {
        (PendingStatus::Waiting, Some("waiting"))
    }
}

fn spawn_job(
    app: &AppHandle,
    card: Option<(String, String)>,
    cid: String,
    user_message: Message,
    action: Action,
    turn: TurnMark,
) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _turn = turn;
        let state = app.state::<AppState>();
        let res = match action {
            Action::Chat => answer_plain(&app, &state, &cid, user_message).await,
            Action::Generate(c) => {
                let emit_app = app.clone();
                let emit_cid = cid.clone();
                let send =
                    move |ev: ChatEvent| crate::image::emit_everywhere(&emit_app, &emit_cid, ev);
                run_confirmed(&app, &state, &cid, user_message, &c, &send).await
            }
        };
        if let Err(e) = &res {
            crate::image::emit_everywhere(
                &app,
                &cid,
                ChatEvent::Failed {
                    code: e.code.into(),
                    error: e.message.clone(),
                    message: None,
                },
            );
        }
        if let Some((id, notice_id)) = card {
            let (status, card_status) = after_job(res.is_ok());
            let _ = state.store().map(|s| s.set_pending_status(&id, status));
            if let Some(card_status) = card_status {
                set_card_status(&app, &state, &cid, &notice_id, card_status);
            }
        }
    });
}

/// The message answered as plain conversation, as typed in the desktop.
async fn answer_plain(
    app: &AppHandle,
    state: &AppState,
    cid: &str,
    user_message: Message,
) -> CmdResult<()> {
    let emit_app = app.clone();
    let emit_cid = cid.to_string();
    let events = crate::delta_batch::DeltaBatcher::new(move |ev| {
        crate::image::emit_global(&emit_app, &emit_cid, ev)
    });
    let emit = |ev: ChatEvent| events.send(ev);
    crate::delegate::desktop_turn(crate::commands::chat::orchestrate_with(
        TurnOptions {
            chat_only: true,
            ..Default::default()
        },
        app,
        state,
        cid.to_string(),
        user_message,
        None,
        &emit,
    ))
    .await
}

/// Runs a confirmed request: the cloud image model, the download of the
/// missing model (the request runs when it completes), or the local model.
pub async fn run_confirmed(
    app: &AppHandle,
    state: &AppState,
    cid: &str,
    user_message: Message,
    c: &Confirmed,
    send: &(dyn Fn(ChatEvent) + Send + Sync),
) -> CmdResult<()> {
    if let Some(team) = &c.team {
        return crate::guru::run_team_image(app, state, cid, &user_message, team, &c.prompt).await;
    }
    let settings = state.settings()?;
    let local_only = state.store()?.local_only(cid)?;
    let available = state.available_capabilities(&state.installed_models().await);
    let plan = buro_capability_router::plan_intent(intent_of(c.media), &available);
    if cloud_route(&settings, local_only, c.media) {
        return crate::cloud_image::run(state, cid, user_message, &c.prompt, &plan, send).await;
    }
    if media_missing(&plan) {
        let notice = crate::commands::chat::offer_install(
            app,
            state,
            cid,
            &user_message,
            &c.prompt,
            c.media.capability(),
            &settings,
            Some((c.media, &c.prompt)),
        )
        .await?;
        send(ChatEvent::Notice { message: notice });
        return Ok(());
    }
    let generation = GenerationGuard::start(&state.generations, cid);
    let init = crate::attachments::load_for_message(state, &user_message.id)?
        .into_iter()
        .find(|f| f.kind == crate::attachments::FileKind::Image)
        .map(|f| f.path);
    crate::image::run_media(
        state,
        c.media,
        init,
        cid,
        user_message,
        c.prompt.clone(),
        &plan,
        send,
        generation.token().clone(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(media: Media, direct: bool) -> Offer {
        Offer {
            media,
            prompt: "um gato pulando".into(),
            direct,
            download: None,
            remote: false,
            team: None,
        }
    }

    #[test]
    fn every_media_intent_waits_for_the_card() {
        for intent in [
            Intent::ImageGeneration,
            Intent::ImageEditing,
            Intent::VideoGeneration,
        ] {
            assert_eq!(gate(intent, false, true), Gate::Card, "{intent:?}");
            assert_eq!(gate(intent, false, false), Gate::RemoteCard, "{intent:?}");
            // A plain-answer turn ("Só responder", a Guru step) never asks.
            assert_eq!(gate(intent, true, true), Gate::Run, "{intent:?}");
        }
        for intent in [
            Intent::Conversation,
            Intent::ComputerTask,
            Intent::BrowserTask,
            Intent::Coding,
        ] {
            assert_eq!(gate(intent, false, true), Gate::Run, "{intent:?}");
        }
    }

    #[test]
    fn card_text_asks_or_says_it_plainly() {
        assert_eq!(
            card_text(&offer(Media::Video, false)),
            "Quer que eu gere um vídeo de: **um gato pulando**?"
        );
        assert_eq!(
            card_text(&offer(Media::Image, true)),
            "Vou gerar uma imagem de: **um gato pulando**. Posso começar?"
        );
        assert!(card_text(&offer(Media::ImageEdit, false)).starts_with("Quer que eu edite a foto"));
        let mut o = offer(Media::Video, false);
        o.download = Some(Download {
            model_name: "Wan 2.2".into(),
            size: 5_200_000_000,
        });
        assert_eq!(
            card_text(&o),
            "Quer que eu gere um vídeo de: **um gato pulando**? Para isso preciso baixar o **Wan 2.2** (5,2 GB)."
        );
        // A prompt cannot break the bold text.
        let mut o = offer(Media::Image, false);
        o.prompt = "um **gato**\nazul".into();
        assert_eq!(
            card_text(&o),
            "Quer que eu gere uma imagem de: **um gato azul**?"
        );
    }

    #[test]
    fn card_meta_keeps_what_to_make() {
        let mut o = offer(Media::Video, true);
        o.download = Some(Download {
            model_name: "Wan 2.2".into(),
            size: 42,
        });
        let m = card_meta("p1", &o);
        assert_eq!(m["type"], "confirmMedia");
        assert_eq!(m["pendingId"], "p1");
        assert_eq!(m["kind"], "video");
        assert_eq!(m["prompt"], "um gato pulando");
        assert_eq!(m["status"], "waiting");
        assert_eq!(m["needsDownload"]["modelName"], "Wan 2.2");
        assert_eq!(m["needsDownload"]["size"], 42);
        assert!(m.get("remote").is_none());
        let m = card_meta("p2", &offer(Media::ImageEdit, false));
        assert_eq!(m["kind"], "imageEdit");
        assert!(m["needsDownload"].is_null());
    }

    #[test]
    fn the_stored_kind_runs_without_routing_again() {
        // The prompt alone would route to an image; the card said video.
        let meta = json!({
            "type": "confirmMedia",
            "pendingId": "p1",
            "kind": "video",
            "prompt": "uma imagem de praia",
            "status": "waiting",
        });
        let c = confirmed_of(&meta).expect("a card");
        assert_eq!(c.media, Media::Video);
        assert_eq!(c.prompt, "uma imagem de praia");
        assert_eq!(c.team, None);
        assert_eq!(confirmed_of(&json!({ "type": "delegateLocal" })), None);
        assert_eq!(
            confirmed_of(&json!({ "type": "confirmMedia", "kind": "gif", "prompt": "x" })),
            None
        );
        // After "Baixar e gerar", the install card carries it.
        let install = json!({
            "type": "installRequired",
            "mediaKind": "imageEdit",
            "prompt": "céu azul",
        });
        assert_eq!(
            install_resume_of(&install),
            Some((Media::ImageEdit, "céu azul".to_string()))
        );
        assert_eq!(
            install_resume_of(&json!({ "type": "installRequired" })),
            None
        );
        // A Guru member's image keeps its model.
        let team = Offer::for_team(
            "crie uma imagem de um farol",
            TeamImage {
                model: "sdcpp:z/q4".into(),
                alias: "sd".into(),
            },
        );
        let c = confirmed_of(&card_meta("p3", &team)).expect("a card");
        assert_eq!(c.prompt, "um farol");
        assert_eq!(c.team.map(|t| t.alias).as_deref(), Some("sd"));
    }

    #[test]
    fn chats_ask_sim_or_nao_with_the_download() {
        let mut o = offer(Media::Video, true);
        o.remote = true;
        o.download = Some(Download {
            model_name: "Wan 2.2".into(),
            size: 5_200_000_000,
        });
        let q = remote_question(&card_meta("p1", &o)).expect("a card");
        assert_eq!(
            q,
            "Quer que eu baixe o **Wan 2.2** (5,2 GB) e gere o vídeo: **um gato pulando**? \
             Responda **SIM** para confirmar ou **NÃO**. (Vale por 10 minutos.)"
        );
        let q = remote_question(&card_meta("p2", &offer(Media::Image, false))).expect("a card");
        assert!(q.starts_with("Quer que eu gere a imagem: **um gato pulando**?"));
        assert_eq!(remote_question(&json!({ "type": "audio" })), None);
    }

    #[test]
    fn remote_turns_say_to_confirm_on_the_computer() {
        let mut o = offer(Media::Video, true);
        o.remote = true;
        let text = remote_text(&o);
        assert!(text.contains("**um gato pulando**"));
        assert!(text.contains("no BURO do computador"));
        let m = card_meta("p1", &o);
        assert_eq!(m["remote"], true);
    }

    #[test]
    fn choices_and_errors() {
        assert_eq!(Choice::parse("generate"), Ok(Choice::Generate));
        assert_eq!(Choice::parse("chat"), Ok(Choice::Chat));
        assert_eq!(Choice::parse("x"), Err(ConfirmError::InvalidChoice));
        assert_eq!(Choice::Generate.status(), "accepted");
        assert_eq!(Choice::Chat.status(), "answered");
        let e: CommandError = ConfirmError::Busy.into();
        assert_eq!(e.code, "busy");
        assert!(e.message.starts_with("Espere a resposta atual terminar"));
    }

    #[test]
    fn sizes_read_in_portuguese() {
        assert_eq!(size_text(5_200_000_000), "5,2 GB");
        assert_eq!(size_text(800_000_000), "800 MB");
    }

    #[test]
    fn prompts_fall_back_to_the_message() {
        let c = Classification {
            intent: Intent::VideoGeneration,
            confidence: 0.6,
            extracted_prompt: None,
        };
        assert_eq!(prompt_of(&c, "  anima isso  "), "anima isso");
    }

    #[test]
    fn a_failed_job_gives_the_card_its_buttons_back() {
        assert_eq!(after_job(true), (PendingStatus::Done, None));
        assert_eq!(after_job(false), (PendingStatus::Waiting, Some("waiting")));
    }
}
