//! Resumes parked requests once the model they were waiting for is
//! installed. Runs as one long-lived task so installs never spawn work
//! that could recursively start more installs.
//!
//! A resumed request waits for the answer being written in its conversation,
//! which it would cancel. One that cannot run after all never stays on a card
//! that says it is running: it asks again, or says to send the message again.

use crate::image::Media;
use crate::media_confirm::{install_resume_of, park_in, Offer};
use crate::state::AppState;
use buro_conversations::{
    Message, MessageStatus, PendingExecution, PendingStatus, Role, Store, StoreError, StoreResult,
};
use buro_core::Capability;
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc::UnboundedReceiver;

/// What an install card says once its request is not waiting for it anymore.
const CARD_DONE: &str = "O modelo deste pedido terminou de instalar.";
/// The conversation stayed busy past the wait.
pub const STAYED_BUSY: &str =
    "O modelo já está instalado, mas esta conversa continuou ocupada e o \
                               pedido não foi feito. Envie a mensagem de novo.";
const CUT_BY_CLOSE: &str = "O modelo já está instalado, mas o BURO fechou antes de terminar o \
                            pedido. Envie a mensagem de novo.";

fn notify(app: &AppHandle, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        tracing::debug!(error = %e, "desktop notification failed");
    }
}

pub async fn worker(app: AppHandle, mut rx: UnboundedReceiver<String>) {
    while let Some(model_ref) = rx.recv().await {
        let caps = app.state::<AppState>().capabilities_of(&model_ref);
        let name = app
            .state::<AppState>()
            .registry
            .read()
            .ok()
            .and_then(|r| r.match_install_ref(&model_ref).map(|(m, _)| m.name.clone()))
            .unwrap_or_else(|| model_ref.clone());
        notify(
            &app,
            "BURO",
            &format!("{name} foi instalado e está pronto."),
        );
        tracing::info!(%model_ref, ?caps, "model installed; resuming waiting requests");
        // Agent work the person chose to run on this model once downloaded.
        crate::delegate::resume_downloaded(app.clone(), &model_ref).await;
        for media in [crate::image::Media::Image, crate::image::Media::Video] {
            if caps.contains(&media.capability()) {
                crate::image::resume_pending(app.clone(), media).await;
            }
        }
        crate::commands::chat::resume_chat_pending(app.clone(), &resumed_capabilities(&caps));
    }
}

/// Turns the install card of `p` into a plain line and returns it. Left as it
/// was, it would say "executando seu pedido" for good, with no button.
fn retire_card(store: &Store, p: &PendingExecution) -> StoreResult<Option<Message>> {
    let Some(id) = &p.notice_message_id else {
        return Ok(None);
    };
    store.update_message(id, CARD_DONE, MessageStatus::Complete)?;
    store.set_message_meta(id, &serde_json::json!({}))?;
    match store.get_message(&p.conversation_id, id) {
        Ok(m) => Ok(Some(m)),
        Err(StoreError::NotFound(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Closes a request that will not run by itself and says `why` at the end of
/// its conversation. Returns the messages that changed.
pub fn give_up(store: &Store, p: &PendingExecution, why: &str) -> StoreResult<Vec<Message>> {
    store.set_pending_status(&p.id, PendingStatus::Cancelled)?;
    let card = retire_card(store, p)?;
    let line = store.add_message(
        &p.conversation_id,
        Role::Notice,
        why,
        MessageStatus::Complete,
    )?;
    Ok(card.into_iter().chain([line]).collect())
}

/// Closes a media request that did not run: a new card, at the end of its
/// conversation, asks for the same again. Returns the messages that changed.
pub fn ask_again(
    store: &Store,
    p: &PendingExecution,
    user_message: &Message,
    media: Media,
    prompt: String,
) -> StoreResult<Vec<Message>> {
    let offer = Offer {
        prompt,
        ..Offer::legacy(media, &user_message.content)
    };
    let new = park_in(store, &p.conversation_id, user_message, &offer)?;
    store.set_pending_status(&p.id, PendingStatus::Done)?;
    let card = retire_card(store, p)?;
    Ok(card.into_iter().chain([new]).collect())
}

/// Requests BURO closed on after their model was installed. Nothing resumes
/// them at launch, and back in the queue they would run out of nowhere at the
/// next install, weeks later: the person decides. At startup, before
/// [`Store::recover_interrupted`] puts every cut request back in the queue.
pub fn settle_cut(store: &Store) -> StoreResult<()> {
    for p in store.running_pending()? {
        let message = |id: &str| store.get_message(&p.conversation_id, id).ok();
        let meta = p
            .notice_message_id
            .as_deref()
            .and_then(message)
            .and_then(|n| n.meta)
            .unwrap_or_default();
        if meta["type"] != "installRequired" {
            continue;
        }
        match (install_resume_of(&meta), message(&p.user_message_id)) {
            (Some((media, prompt)), Some(asked)) => {
                ask_again(store, &p, &asked, media, prompt)?;
            }
            _ => {
                give_up(store, &p, CUT_BY_CLOSE)?;
            }
        }
    }
    Ok(())
}

/// The parked capabilities a newly installed model with `caps` answers.
/// Chat follows [`crate::state::capabilities_available`]: any text model
/// counts as a chat model, so a request parked for "CHAT" while a model
/// tagged only for code or reasoning downloads resumes when it finishes.
pub fn resumed_capabilities(caps: &[Capability]) -> Vec<Capability> {
    let available = crate::state::capabilities_available(caps.iter().copied());
    [
        Capability::Chat,
        Capability::Vision,
        Capability::SpeechToText,
        Capability::TextToSpeech,
        Capability::Tools,
    ]
    .into_iter()
    .filter(|c| available.contains(c))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_or_reasoning_only_model_resumes_requests_waiting_for_chat() {
        assert_eq!(
            resumed_capabilities(&[Capability::Coding]),
            vec![Capability::Chat]
        );
        assert_eq!(
            resumed_capabilities(&[Capability::Reasoning]),
            vec![Capability::Chat]
        );
        assert_eq!(
            resumed_capabilities(&[Capability::Chat, Capability::Tools]),
            vec![Capability::Chat, Capability::Tools]
        );
        assert!(resumed_capabilities(&[Capability::ImageGeneration]).is_empty());
        assert!(resumed_capabilities(&[Capability::Embeddings]).is_empty());
    }

    /// A request with its install card, already taken to run.
    fn taken(
        s: &Store,
        capability: &str,
        text: &str,
        mut card: serde_json::Value,
    ) -> PendingExecution {
        let cid = s.create_conversation("t").unwrap().id;
        let m = s
            .add_message(&cid, Role::User, text, MessageStatus::Complete)
            .unwrap();
        let p = s.add_pending(&cid, &m.id, capability, text).unwrap();
        card["type"] = "installRequired".into();
        card["pendingId"] = p.id.clone().into();
        let notice = s
            .add_message_with_meta(
                &cid,
                Role::Notice,
                "Instalando…",
                MessageStatus::Complete,
                Some(card),
            )
            .unwrap();
        s.set_pending_notice(&p.id, &notice.id).unwrap();
        s.take_pending_by_id(&p.id).unwrap().expect("waiting")
    }

    #[test]
    fn an_image_cut_by_closing_asks_again_instead_of_saying_it_runs() {
        let s = Store::open_in_memory().unwrap();
        let p = taken(
            &s,
            crate::image::IMAGE_CAPABILITY,
            "faça um gato pulando",
            serde_json::json!({
                "status": "resumed", "autoInstall": true, "mediaKind": "image", "prompt": "um gato pulando"
            }),
        );
        settle_cut(&s).unwrap();
        s.recover_interrupted().unwrap();
        assert!(s
            .take_pending(crate::image::IMAGE_CAPABILITY)
            .unwrap()
            .is_empty());
        let messages = s.list_messages(&p.conversation_id).unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1].content, CARD_DONE);
        assert!(messages[1].meta.as_ref().unwrap()["type"].is_null());
        let card = messages[2].meta.as_ref().unwrap();
        assert_eq!(card["type"], "confirmMedia");
        assert_eq!(card["status"], "waiting");
        assert_eq!(card["prompt"], "um gato pulando");
        let again = card["pendingId"].as_str().unwrap();
        assert!(s.take_pending_by_id(again).unwrap().is_some());
    }

    #[test]
    fn a_message_cut_by_closing_is_asked_for_again_not_run_weeks_later() {
        let s = Store::open_in_memory().unwrap();
        let p = taken(
            &s,
            "VISION",
            "o que tem nesta foto?",
            serde_json::json!({ "status": "waiting", "autoInstall": true }),
        );
        // Still waiting for its download: not touched.
        let later = taken(&s, "VISION", "e nesta?", serde_json::json!({}));
        s.set_pending_status(&later.id, PendingStatus::Waiting)
            .unwrap();
        settle_cut(&s).unwrap();
        s.recover_interrupted().unwrap();
        let queue = s.take_pending("VISION").unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].id, later.id);
        let messages = s.list_messages(&p.conversation_id).unwrap();
        assert_eq!(messages.last().unwrap().content, CUT_BY_CLOSE);
        assert!(messages[1].meta.as_ref().unwrap()["type"].is_null());
    }

    /// The conversation stayed busy past the limit: the card offers the same
    /// request again.
    #[test]
    fn a_media_request_that_waited_too_long_asks_again() {
        let s = Store::open_in_memory().unwrap();
        let p = taken(
            &s,
            crate::image::IMAGE_CAPABILITY,
            "troque o fundo da foto",
            serde_json::json!({}),
        );
        let asked = s
            .get_message(&p.conversation_id, &p.user_message_id)
            .unwrap();
        let changed = ask_again(&s, &p, &asked, Media::ImageEdit, "fundo de praia".into()).unwrap();
        assert_eq!(changed.len(), 2, "the old card and the new one");
        assert_eq!(
            changed[1].content,
            "Quer que eu edite a foto assim: **fundo de praia**?"
        );
        let meta = changed[1].meta.as_ref().unwrap();
        assert_eq!(meta["type"], "confirmMedia");
        assert_eq!(meta["status"], "waiting");
        assert_eq!(meta["prompt"], "fundo de praia");
        assert!(s.running_pending().unwrap().is_empty());
        let id = meta["pendingId"].as_str().unwrap();
        assert!(s.take_pending_by_id(id).unwrap().is_some());
    }
}
