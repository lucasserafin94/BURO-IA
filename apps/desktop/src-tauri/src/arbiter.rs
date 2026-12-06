//! Intent arbiter: the loaded chat model picks the intent of a message
//! from a closed list, with a confidence. It runs when the rules classify a
//! message as plain conversation but it looks like it could be an action
//! (typos, paraphrases), and when the rules found a media request (image,
//! edit, video) they are not sure about: there its CHAT answer turns the
//! request back into conversation. It uses the model the answer will use,
//! only while it is already loaded with the chat's `num_ctx`/GPU split, so
//! it never forces a model reload and never calls the cloud. Fails open to
//! the rules' result.

use crate::commands::chat::{resolve_model, strip_thinking};
use crate::settings::AppSettings;
use crate::state::{AppState, RuntimeModel};
use buro_capability_router::{is_media, Classification, Intent, CHECK_BELOW, MAX_PROMPT_CHARS};
use buro_core::{Capability, RuntimeKind};
use buro_runtime::{ChatMessage, ChatRequest, ChatRole, RuntimeError};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const TIMEOUT: Duration = Duration::from_secs(12);
/// Longest text sent to the model (a long message is cut, not skipped).
pub const MAX_TEXT_CHARS: usize = 1200;

const PROMPT: &str = "Classify the user's request for a local AI assistant that can: chat, create \
images, edit an attached photo, create short videos, act on the user's computer (files, folders, \
terminal commands, installing or opening programs) and browse websites. Reply with only a JSON \
object: {\"intent\":\"CHAT|IMAGE|IMAGE_EDIT|VIDEO|COMPUTER|BROWSER\",\"confidence\":0.0-1.0,\
\"prompt\":\"what to create, when IMAGE, IMAGE_EDIT or VIDEO\"}. \
CHAT: questions, explanations, writing text or code in the reply, talking ABOUT images/videos/files \
or ABOUT the assistant and what it can do, and requests the user says NOT to do. \
IMAGE: wants a new picture generated now. IMAGE_EDIT: wants the attached photo changed. \
VIDEO: wants a new video/animation generated now. COMPUTER: wants something done on their \
computer. BROWSER: wants a website opened or used.";
/// How unsure answers end, when the rules saw no action at all.
const UNSURE_CHAT: &str = " When unsure, reply CHAT.";
/// The same, when the rules saw a media request: an unsure CHAT would turn a
/// real request into plain chat, so it says how sure it is instead.
const UNSURE_LOW: &str =
    " When unsure, still pick the closest intent and give a confidence below 0.5.";
/// Put before the text when the message came with a photo.
const PHOTO_HINT: &str = "[o usuário anexou uma foto]";

/// What the model is asked: the rules saw no action (`media_check` false:
/// unsure means CHAT), or they saw a media request they are not sure about.
pub fn system_prompt(media_check: bool) -> String {
    format!(
        "{PROMPT}{}",
        if media_check { UNSURE_LOW } else { UNSURE_CHAT }
    )
}

/// The user's text as sent: cut at [`MAX_TEXT_CHARS`], with a line saying a
/// photo is attached (an edit request is judged knowing there is a photo).
pub fn user_text(text: &str, photo_attached: bool) -> String {
    let text = cap(text, MAX_TEXT_CHARS);
    if photo_attached {
        format!("{PHOTO_HINT}\n{text}")
    } else {
        text
    }
}

/// Below this, the model's CHAT does not turn the rules' media request into
/// conversation (a one-word answer counts as [`ONE_WORD_CONFIDENCE`]): the
/// card asks the person instead.
const CHAT_DOWNGRADE: f32 = 0.8;

/// Few-shot turns: measurably more reliable than examples in the prompt.
const EXAMPLES: &[(&str, &str)] = &[
    (
        "faz um desenho de um leão",
        r#"{"intent":"IMAGE","confidence":0.9,"prompt":"um leão"}"#,
    ),
    (
        "anima um peixe nadando no mar",
        r#"{"intent":"VIDEO","confidence":0.85,"prompt":"um peixe nadando no mar"}"#,
    ),
    (
        "me mostra os documentos que eu baixei semana passada",
        r#"{"intent":"COMPUTER","confidence":0.85,"prompt":""}"#,
    ),
    (
        "o que é um arquivo PDF?",
        r#"{"intent":"CHAT","confidence":0.95,"prompt":""}"#,
    ),
    (
        "entra no site do banco central",
        r#"{"intent":"BROWSER","confidence":0.9,"prompt":""}"#,
    ),
    (
        "o BURO pode criar imagens e vídeos e rodar modelos locais; analise as limitações dele",
        r#"{"intent":"CHAT","confidence":0.95,"prompt":""}"#,
    ),
    (
        "não gere nenhum vídeo, só me explique como funciona",
        r#"{"intent":"CHAT","confidence":0.95,"prompt":""}"#,
    ),
    (
        "pode criar um vídeo de um gato pulando?",
        r#"{"intent":"VIDEO","confidence":0.8,"prompt":"um gato pulando"}"#,
    ),
];

/// The model's answer: an intent, how sure it is and what to create.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub intent: Intent,
    pub confidence: f32,
    pub prompt: Option<String>,
}

/// Confidence of a one-word answer (no number given): not enough to raise
/// an ambiguous media request.
const ONE_WORD_CONFIDENCE: f32 = 0.7;

fn intent_of_label(label: &str) -> Option<Intent> {
    Some(match label.trim().to_ascii_uppercase().as_str() {
        "CHAT" => Intent::Conversation,
        "IMAGE" => Intent::ImageGeneration,
        "IMAGE_EDIT" | "EDIT" => Intent::ImageEditing,
        "VIDEO" => Intent::VideoGeneration,
        "COMPUTER" => Intent::ComputerTask,
        "BROWSER" => Intent::BrowserTask,
        _ => return None,
    })
}

/// Maps a one-word reply ("VIDEO", "**chat**") to an intent.
pub fn parse_label(reply: &str) -> Option<Intent> {
    let first = reply
        .trim()
        .trim_matches(|c: char| !c.is_ascii_alphabetic())
        .split(|c: char| !c.is_ascii_alphabetic() && c != '_')
        .next()?;
    intent_of_label(first)
}

/// Parses the model's reply: a JSON object (also inside a code fence or
/// with text around it), or a single label as a fallback.
pub fn parse_reply(reply: &str) -> Option<Verdict> {
    let json = match (reply.find('{'), reply.rfind('}')) {
        (Some(a), Some(b)) if a < b => {
            serde_json::from_str::<serde_json::Value>(&reply[a..=b]).ok()
        }
        _ => None,
    };
    if let Some(v) = json {
        let intent = intent_of_label(v.get("intent")?.as_str()?)?;
        let confidence = v
            .get("confidence")
            .and_then(serde_json::Value::as_f64)
            .map(|c| c.clamp(0.0, 1.0) as f32)
            .unwrap_or(ONE_WORD_CONFIDENCE);
        let prompt = v
            .get("prompt")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty() && is_media(intent))
            .map(|p| cap(p, MAX_PROMPT_CHARS));
        return Some(Verdict {
            intent,
            confidence,
            prompt,
        });
    }
    // Only a reply that is a label, not a sentence that mentions one.
    if reply.split_whitespace().count() > 2 {
        return None;
    }
    parse_label(reply).map(|intent| Verdict {
        intent,
        confidence: ONE_WORD_CONFIDENCE,
        prompt: None,
    })
}

/// Caps `s` at `max` chars.
pub fn cap(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => s[..i].to_string(),
        None => s.to_string(),
    }
}

/// Whether the rules' media request is checked by the model.
pub fn needs_media_check(c: &Classification) -> bool {
    is_media(c.intent) && c.confidence < CHECK_BELOW
}

/// The rules' media request after the model's check: a sure CHAT turns it
/// into conversation; a sure media answer raises the confidence (the
/// rules' kind stays: they saw the words and the attachments). Anything
/// else (no answer, an unsure one, another action) keeps the rules' result,
/// so the card asks.
pub fn combine(rules: &Classification, verdict: Option<&Verdict>) -> Classification {
    let Some(v) = verdict else {
        return rules.clone();
    };
    if v.intent == Intent::Conversation && v.confidence >= CHAT_DOWNGRADE {
        return Classification {
            intent: Intent::Conversation,
            confidence: v.confidence,
            extracted_prompt: None,
        };
    }
    if is_media(v.intent) && v.confidence >= CHECK_BELOW {
        return Classification {
            intent: rules.intent,
            confidence: rules.confidence.max(v.confidence),
            extracted_prompt: rules.extracted_prompt.clone().or_else(|| v.prompt.clone()),
        };
    }
    rules.clone()
}

/// Whether the arbiter may ask `runtime` now. A local model that is not
/// loaded (or still loading) would be loaded just to classify, and the
/// timeout would drop that load half way.
fn ready(runtime: RuntimeKind, loading: bool, serving: bool) -> bool {
    runtime != RuntimeKind::LlamaCpp || (!loading && serving)
}

/// Asks the chat model which intent the message has. `explicit` is the
/// model picked for this message, the one that will answer. `None` when no
/// model answers in time, the model is not loaded, or the answer is not
/// understood. The text is cut at [`MAX_TEXT_CHARS`]. `media_check`: the
/// rules saw a media request (see [`system_prompt`]).
pub async fn arbitrate(
    state: &AppState,
    settings: &AppSettings,
    text: &str,
    explicit: Option<&str>,
    installed: &[RuntimeModel],
    photo_attached: bool,
    media_check: bool,
) -> Option<Verdict> {
    let model = resolve_model(state, Capability::Chat, settings, explicit, installed)?;
    // A cloud model has no adapter here: no local model is loaded for it.
    let adapter = state.adapter(model.runtime).ok()?;
    let (num_ctx, num_gpu) =
        crate::commands::chat::aux_options(state, settings, &model.model.name).await;
    let loading = state.llamacpp.loading_model().is_some();
    let serving = model.runtime == RuntimeKind::LlamaCpp
        && state
            .llamacpp
            .is_serving(&model.model.name, num_gpu, num_ctx)
            .await;
    if !ready(model.runtime, loading, serving) {
        tracing::info!("intent arbiter skipped: model not loaded");
        return None;
    }
    let mut req = ChatRequest {
        model: model.model.name.clone(),
        messages: std::iter::once(ChatMessage {
            role: ChatRole::System,
            content: system_prompt(media_check),
        })
        .chain(EXAMPLES.iter().flat_map(|(u, a)| {
            [
                ChatMessage {
                    role: ChatRole::User,
                    content: (*u).into(),
                },
                ChatMessage {
                    role: ChatRole::Assistant,
                    content: (*a).into(),
                },
            ]
        }))
        .chain(std::iter::once(ChatMessage {
            role: ChatRole::User,
            content: user_text(text, photo_attached),
        }))
        .collect(),
        temperature: Some(0.0),
        num_ctx,
        think: Some(false),
        images: Vec::new(),
        num_gpu,
        effort: None,
        sampling: Default::default(),
    };
    let run = |r: ChatRequest| {
        let adapter = adapter.clone();
        async move {
            tokio::time::timeout(
                TIMEOUT,
                adapter.chat_stream(r, &|_| {}, CancellationToken::new()),
            )
            .await
        }
    };
    let mut out = run(req.clone()).await;
    if matches!(&out, Ok(Err(RuntimeError::Remote(m))) if m.contains("think")) {
        req.think = None;
        out = run(req).await;
    }
    let reply = match out {
        Ok(Ok(o)) => strip_thinking(&o.content),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "intent arbiter failed");
            return None;
        }
        Err(_) => {
            tracing::warn!("intent arbiter timed out");
            return None;
        }
    };
    let verdict = parse_reply(&reply);
    tracing::info!(
        intent = ?verdict.as_ref().map(|v| v.intent),
        confidence = verdict.as_ref().map(|v| v.confidence),
        "intent arbiter decided"
    );
    verdict
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_parsed_strictly() {
        assert_eq!(parse_label("VIDEO"), Some(Intent::VideoGeneration));
        assert_eq!(parse_label(" image."), Some(Intent::ImageGeneration));
        assert_eq!(parse_label("**COMPUTER**"), Some(Intent::ComputerTask));
        assert_eq!(parse_label("Chat"), Some(Intent::Conversation));
        assert_eq!(parse_label("IMAGE_EDIT"), Some(Intent::ImageEditing));
        assert_eq!(parse_label("I think it's a video"), None);
        assert_eq!(parse_label(""), None);
    }

    fn v(intent: Intent, confidence: f32, prompt: Option<&str>) -> Verdict {
        Verdict {
            intent,
            confidence,
            prompt: prompt.map(str::to_string),
        }
    }

    #[test]
    fn json_replies_are_parsed() {
        assert_eq!(
            parse_reply(r#"{"intent":"VIDEO","confidence":0.92,"prompt":"um gato pulando"}"#),
            Some(v(Intent::VideoGeneration, 0.92, Some("um gato pulando")))
        );
        // In a code fence, with text around it.
        assert_eq!(
            parse_reply(
                "```json\n{\"intent\": \"chat\", \"confidence\": 0.9, \"prompt\": \"\"}\n```"
            ),
            Some(v(Intent::Conversation, 0.9, None))
        );
        assert_eq!(
            parse_reply(
                r#"Aqui está: {"intent":"IMAGE_EDIT","confidence":1.7,"prompt":"céu azul"} pronto"#
            ),
            Some(v(Intent::ImageEditing, 1.0, Some("céu azul")))
        );
        // A prompt only for media; no confidence → the one-word value.
        assert_eq!(
            parse_reply(r#"{"intent":"COMPUTER","prompt":"listar"}"#),
            Some(v(Intent::ComputerTask, ONE_WORD_CONFIDENCE, None))
        );
    }

    #[test]
    fn one_word_replies_and_garbage() {
        assert_eq!(
            parse_reply("VIDEO"),
            Some(v(Intent::VideoGeneration, ONE_WORD_CONFIDENCE, None))
        );
        assert_eq!(
            parse_reply("**chat**"),
            Some(v(Intent::Conversation, ONE_WORD_CONFIDENCE, None))
        );
        assert_eq!(parse_reply("I think it's a video"), None);
        assert_eq!(parse_reply(r#"{"intent":"DANCE","confidence":0.9}"#), None);
        assert_eq!(parse_reply("{not json}"), None);
        assert_eq!(parse_reply(""), None);
    }

    fn rules(intent: Intent, confidence: f32) -> Classification {
        Classification {
            intent,
            confidence,
            extracted_prompt: Some("um gato".into()),
        }
    }

    #[test]
    fn the_check_goes_both_ways() {
        let ask = rules(Intent::VideoGeneration, 0.7);
        assert!(needs_media_check(&ask));
        assert!(!needs_media_check(&rules(Intent::VideoGeneration, 0.92)));
        assert!(!needs_media_check(&rules(Intent::ComputerTask, 0.5)));
        // A sure CHAT downgrades.
        let c = combine(&ask, Some(&v(Intent::Conversation, 0.9, None)));
        assert_eq!(c.intent, Intent::Conversation);
        // An unsure one (or a bare "CHAT") does not: the card asks.
        assert_eq!(
            combine(&ask, Some(&v(Intent::Conversation, 0.4, None))),
            ask
        );
        let bare = parse_reply("CHAT");
        assert_eq!(combine(&ask, bare.as_ref()), ask);
        // A sure media answer raises the confidence; the rules' kind and
        // prompt stay.
        let c = combine(&ask, Some(&v(Intent::ImageGeneration, 0.95, Some("x"))));
        assert_eq!(c.intent, Intent::VideoGeneration);
        assert!((c.confidence - 0.95).abs() < f32::EPSILON);
        assert_eq!(c.extracted_prompt.as_deref(), Some("um gato"));
        // Unsure, another action or no answer: the rules' result.
        assert_eq!(
            combine(&ask, Some(&v(Intent::VideoGeneration, 0.5, None))),
            ask
        );
        assert_eq!(
            combine(&ask, Some(&v(Intent::ComputerTask, 0.99, None))),
            ask
        );
        assert_eq!(combine(&ask, None), ask);
    }

    #[test]
    fn the_media_check_knows_about_the_photo_and_is_not_told_to_say_chat() {
        assert!(system_prompt(false).ends_with("When unsure, reply CHAT."));
        assert!(!system_prompt(true).contains("reply CHAT"));
        assert_eq!(
            user_text("pode deixar o céu mais azul?", true),
            "[o usuário anexou uma foto]\npode deixar o céu mais azul?"
        );
        assert_eq!(user_text("oi", false), "oi");
    }

    #[test]
    fn long_text_is_cut_not_skipped() {
        let long = "á".repeat(MAX_TEXT_CHARS + 50);
        assert_eq!(cap(&long, MAX_TEXT_CHARS).chars().count(), MAX_TEXT_CHARS);
        assert_eq!(cap("curto", MAX_TEXT_CHARS), "curto");
    }

    #[test]
    fn a_local_model_is_asked_only_while_loaded() {
        assert!(ready(RuntimeKind::LlamaCpp, false, true));
        assert!(!ready(RuntimeKind::LlamaCpp, false, false));
        assert!(!ready(RuntimeKind::LlamaCpp, true, true));
    }
}
