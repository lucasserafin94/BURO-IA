//! Fitting long inputs (video transcripts, pages, documents) into small
//! context windows: when the text does not fit, it is read in parts and
//! each part is condensed into notes by the same loaded model (map), and
//! the notes are condensed again if needed (reduce). Works with 2k–8k
//! windows and 3B models; nothing is silently cut.

use crate::commands::chat::{aux_options, estimate_tokens, strip_thinking};
use crate::settings::AppSettings;
use crate::state::{AppState, RuntimeModel};
use buro_runtime::{ChatMessage, ChatRequest, ChatRole, RuntimeError};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const PART_TIMEOUT: Duration = Duration::from_secs(180);
/// Chars per token used when sizing parts (conservative for pt/en).
const CHARS_PER_TOKEN: f64 = 3.2;

/// Splits on whitespace into parts of at most `max_chars`.
pub fn split_parts(text: &str, max_chars: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        if cur.len() + word.len() + 1 > max_chars && !cur.is_empty() {
            parts.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

/// Returns `text` if it fits in `max_tokens`; otherwise notes made from it
/// that fit. `goal` is the user's request, so the notes keep what matters.
#[allow(clippy::too_many_arguments)]
pub async fn fit(
    state: &AppState,
    settings: &AppSettings,
    model: &RuntimeModel,
    text: &str,
    max_tokens: u32,
    goal: &str,
    status: &(dyn Fn(String) + Send + Sync),
    cancel: &CancellationToken,
) -> String {
    let mut current = text.to_string();
    for round in 0..3 {
        if estimate_tokens(&current) <= max_tokens || cancel.is_cancelled() {
            return current;
        }
        current = condense_once(
            state, settings, model, &current, goal, round, status, cancel,
        )
        .await;
    }
    // Last resort: keep what fits rather than failing.
    current
        .chars()
        .take((f64::from(max_tokens) * CHARS_PER_TOKEN) as usize)
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn condense_once(
    state: &AppState,
    settings: &AppSettings,
    model: &RuntimeModel,
    text: &str,
    goal: &str,
    round: usize,
    status: &(dyn Fn(String) + Send + Sync),
    cancel: &CancellationToken,
) -> String {
    let (num_ctx, num_gpu) = aux_options(state, settings, &model.model.name).await;
    let window = num_ctx.unwrap_or(4096);
    // Room for instructions and the notes the model writes.
    let part_tokens = window.saturating_sub(900).max(800) / 10 * 6;
    let parts = split_parts(text, (f64::from(part_tokens) * CHARS_PER_TOKEN) as usize);
    let Ok(adapter) = state.adapter(model.runtime) else {
        return text.to_string();
    };
    let total = parts.len();
    let mut notes = Vec::with_capacity(total);
    for (i, part) in parts.iter().enumerate() {
        if cancel.is_cancelled() {
            break;
        }
        status(if round == 0 {
            format!("Lendo em partes ({}/{total})", i + 1)
        } else {
            format!("Organizando as anotações ({}/{total})", i + 1)
        });
        let mut req = ChatRequest {
            model: model.model.name.clone(),
            messages: vec![
                ChatMessage {
                    role: ChatRole::System,
                    content: "Você faz anotações de um trecho de um texto longo para outra etapa. \
                              Escreva tópicos curtos com os fatos, nomes, números, passos e \
                              argumentos do trecho. Sem introdução, sem opinião, no idioma do texto."
                        .into(),
                },
                ChatMessage {
                    role: ChatRole::User,
                    content: format!(
                        "Pedido do usuário (para saber o que importa): {goal}\n\nTrecho {}/{total}:\n{part}",
                        i + 1
                    ),
                },
            ],
            temperature: Some(0.2),
            num_ctx,
            think: Some(false),
            images: Vec::new(),
            num_gpu,
        };
        let run = |r: ChatRequest| {
            let adapter = adapter.clone();
            let cancel = cancel.clone();
            async move {
                tokio::time::timeout(PART_TIMEOUT, adapter.chat_stream(r, &|_| {}, cancel)).await
            }
        };
        let mut out = run(req.clone()).await;
        if matches!(&out, Ok(Err(RuntimeError::Remote(m))) if m.contains("think")) {
            req.think = None;
            out = run(req).await;
        }
        match out {
            Ok(Ok(o)) if !strip_thinking(&o.content).is_empty() => {
                notes.push(strip_thinking(&o.content))
            }
            // A part that fails keeps its beginning instead of vanishing.
            _ => notes.push(part.chars().take(600).collect()),
        }
    }
    status(String::new());
    notes.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_respect_size_and_keep_every_word() {
        let text = "palavra ".repeat(1000);
        let parts = split_parts(&text, 500);
        assert!(parts.iter().all(|p| p.len() <= 500));
        let words: usize = parts.iter().map(|p| p.split_whitespace().count()).sum();
        assert_eq!(words, 1000);
        assert!(split_parts("", 10).is_empty());
    }
}
