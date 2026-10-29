//! Intent arbiter: when the rules classify a message as plain conversation
//! but it looks like it could be an action (typos, paraphrases), the loaded
//! chat model picks the intent from a closed list. Same `num_ctx`/GPU split
//! as chat, so it never forces a model reload. Fails open to conversation.

use crate::commands::chat::{effective_context, resolve_model, strip_thinking};
use crate::settings::AppSettings;
use crate::state::{AppState, RuntimeModel};
use buro_capability_router::Intent;
use buro_core::{Capability, RuntimeKind};
use buro_runtime::{ChatMessage, ChatRequest, ChatRole, RuntimeError};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const TIMEOUT: Duration = Duration::from_secs(12);

const PROMPT: &str = "Classify the user's request for a local AI assistant that can: chat, create \
images, create short videos, act on the user's computer (files, folders, terminal commands, \
installing or opening programs) and browse websites. Reply with exactly one word: \
CHAT (questions, explanations, writing text or code in the reply, talking ABOUT images/videos/files), \
IMAGE (wants a new picture/drawing/photo generated), VIDEO (wants a new video/animation generated), \
COMPUTER (wants something done on their computer), BROWSER (wants a website opened or used). \
When unsure, reply CHAT.";

/// Few-shot turns: measurably more reliable than examples in the prompt.
const EXAMPLES: &[(&str, &str)] = &[
    ("faz um desenho de um leão", "IMAGE"),
    ("anima um peixe nadando no mar", "VIDEO"),
    (
        "me mostra os documentos que eu baixei semana passada",
        "COMPUTER",
    ),
    ("o que é um arquivo PDF?", "CHAT"),
    ("entra no site do banco central", "BROWSER"),
];

/// Maps the model's reply to an intent.
pub fn parse_label(reply: &str) -> Option<Intent> {
    let first = reply
        .trim()
        .trim_matches(|c: char| !c.is_ascii_alphabetic())
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()?
        .to_ascii_uppercase();
    Some(match first.as_str() {
        "CHAT" => Intent::Conversation,
        "IMAGE" => Intent::ImageGeneration,
        "VIDEO" => Intent::VideoGeneration,
        "COMPUTER" => Intent::ComputerTask,
        "BROWSER" => Intent::BrowserTask,
        _ => return None,
    })
}

/// Asks the chat model which intent the message has. `None` when no model
/// answers in time or the answer is not a known label.
pub async fn arbitrate(
    state: &AppState,
    settings: &AppSettings,
    text: &str,
    installed: &[RuntimeModel],
) -> Option<Intent> {
    let model = resolve_model(state, Capability::Chat, settings, None, installed)?;
    if model.runtime != RuntimeKind::Ollama {
        return None;
    }
    let adapter = state.adapter(model.runtime).ok()?;
    let num_ctx = effective_context(settings, state.model_max_context(&model.model.name));
    let num_gpu = crate::memory::gpu_layers_for(state, &model.model.name).await;
    let mut req = ChatRequest {
        model: model.model.name.clone(),
        messages: std::iter::once(ChatMessage {
            role: ChatRole::System,
            content: PROMPT.into(),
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
            content: text.to_string(),
        }))
        .collect(),
        temperature: Some(0.0),
        num_ctx: Some(num_ctx),
        think: Some(false),
        images: Vec::new(),
        num_gpu,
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
    let intent = parse_label(&reply);
    tracing::info!(?intent, "intent arbiter decided");
    intent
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
        assert_eq!(parse_label("I think it's a video"), None);
        assert_eq!(parse_label(""), None);
    }
}
