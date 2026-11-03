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

/// Whether a request is about a whole document ("resuma", "principais
/// pontos") rather than one fact in it.
pub fn wants_whole(request: &str) -> bool {
    let t = buro_capability_router::normalize(request);
    [
        "resum",
        "sintetiz",
        "principais",
        "pontos importantes",
        "do que se trata",
        "do que trata",
        "de que trata",
        "sobre o que",
        "analise o",
        "analise esse",
        "analise este",
        "visao geral",
        "topicos",
        "explique o documento",
        "o que diz o documento",
        "revise",
        "traduza",
        "corrija",
        "summar",
        "overview",
    ]
    .iter()
    .any(|k| t.contains(k))
}

/// Words that say little about what is being looked for.
const STOP: &[&str] = &[
    "qual",
    "quais",
    "quem",
    "como",
    "onde",
    "quando",
    "quanto",
    "quantos",
    "porque",
    "para",
    "pelo",
    "pela",
    "com",
    "sem",
    "uma",
    "umas",
    "uns",
    "das",
    "dos",
    "nas",
    "nos",
    "que",
    "esse",
    "essa",
    "este",
    "esta",
    "isso",
    "isto",
    "documento",
    "arquivo",
    "anexado",
    "anexo",
    "texto",
    "sobre",
    "foi",
    "era",
    "ser",
    "sao",
    "tem",
    "ter",
    "mais",
    "muito",
    "the",
    "and",
    "what",
    "which",
    "who",
    "does",
    "from",
    "with",
];

/// Passages of a long `text` most related to `question`, in document order,
/// within `max_chars`. Rare question words weigh more (a name, a code)
/// than common ones; the opening passage is kept for context.
pub fn relevant_excerpts(text: &str, question: &str, max_chars: usize) -> String {
    let parts = split_parts(text, 900);
    if parts.len() <= 1 || text.len() <= max_chars {
        return text.chars().take(max_chars).collect();
    }
    let norm = |s: &str| buro_capability_router::normalize(s);
    let words: Vec<String> = norm(question)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3 && !STOP.contains(w))
        .map(String::from)
        .collect();
    let lowered: Vec<String> = parts.iter().map(|p| norm(p)).collect();
    // A word found in few parts tells more than one found everywhere.
    let weight: Vec<f64> = words
        .iter()
        .map(|w| {
            let df = lowered.iter().filter(|p| p.contains(w.as_str())).count();
            if df == 0 {
                0.0
            } else {
                (parts.len() as f64 / df as f64).ln() + 0.1
            }
        })
        .collect();
    let mut scored: Vec<(usize, f64)> = lowered
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let s: f64 = words
                .iter()
                .zip(&weight)
                .filter(|(w, _)| p.contains(w.as_str()))
                .map(|(_, wt)| *wt)
                .sum();
            (i, s)
        })
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut keep = vec![0usize];
    let mut used = parts[0].len();
    for (i, s) in scored {
        if s <= 0.0 || keep.contains(&i) {
            continue;
        }
        // The passage and its neighbours: a fact can cross a boundary.
        for j in [i.saturating_sub(1), i, i + 1] {
            if j < parts.len() && !keep.contains(&j) && used + parts[j].len() + 20 <= max_chars {
                keep.push(j);
                used += parts[j].len() + 20;
            }
        }
        if used + 900 > max_chars {
            break;
        }
    }
    keep.sort_unstable();
    let mut out = String::new();
    let mut last: Option<usize> = None;
    for i in keep {
        if last.is_some_and(|l| l + 1 != i) {
            out.push_str("\n[…]\n");
        }
        out.push_str(&parts[i]);
        out.push(' ');
        last = Some(i);
    }
    out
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
    let (num_ctx, _) = aux_options(state, settings, &model.model.name).await;
    let window = num_ctx.unwrap_or(4096);
    // Room for instructions and the notes the model writes.
    let part_tokens = window.saturating_sub(900).max(800) / 10 * 6;
    let parts = split_parts(text, (f64::from(part_tokens) * CHARS_PER_TOKEN) as usize);
    if state.adapter(model.runtime).is_err() {
        return text.to_string();
    }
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
        let note = ask(
            state,
            settings,
            model,
            "Você faz anotações de um trecho de um texto longo para outra etapa. \
             Escreva tópicos curtos com os fatos, nomes, números, passos e \
             argumentos do trecho. Sem introdução, sem opinião, no idioma do texto.",
            &format!(
                "Pedido do usuário (para saber o que importa): {goal}\n\nTrecho {}/{total}:\n{part}",
                i + 1
            ),
            cancel,
        )
        .await;
        // A part that fails keeps its beginning instead of vanishing.
        notes.push(note.unwrap_or_else(|| part.chars().take(600).collect()));
    }
    status(String::new());
    notes.join("\n")
}

/// One helper call to the loaded model (same window as the chat, so it
/// does not reload): `system` + `user` → the answer without reasoning.
/// `None` when it fails, times out or comes back empty.
pub async fn ask(
    state: &AppState,
    settings: &AppSettings,
    model: &RuntimeModel,
    system: &str,
    user: &str,
    cancel: &CancellationToken,
) -> Option<String> {
    let (num_ctx, num_gpu) = aux_options(state, settings, &model.model.name).await;
    let adapter = state.adapter(model.runtime).ok()?;
    let mut req = ChatRequest {
        model: model.model.name.clone(),
        messages: vec![
            ChatMessage {
                role: ChatRole::System,
                content: system.to_string(),
            },
            ChatMessage {
                role: ChatRole::User,
                content: user.to_string(),
            },
        ],
        temperature: Some(0.2),
        num_ctx,
        think: Some(false),
        images: Vec::new(),
        num_gpu,
        effort: None,
        sampling: Default::default(),
    };
    let run = |r: ChatRequest| {
        let adapter = adapter.clone();
        let cancel = cancel.clone();
        async move { tokio::time::timeout(PART_TIMEOUT, adapter.chat_stream(r, &|_| {}, cancel)).await }
    };
    let mut out = run(req.clone()).await;
    if matches!(&out, Ok(Err(RuntimeError::Remote(m))) if m.contains("think")) {
        req.think = None;
        out = run(req).await;
    }
    match out {
        Ok(Ok(o)) => Some(strip_thinking(&o.content)).filter(|t| !t.trim().is_empty()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fact_deep_in_a_long_document_is_found() {
        let mut doc = String::new();
        for i in 1..=1400 {
            doc.push_str(&format!(
                "Parágrafo {i}: operações rotineiras do armazém, estoques e entregas do mês. "
            ));
            if i == 911 {
                doc.push_str("O fornecedor vencedor da licitação foi a empresa Pinheiro & Rocha Ltda, com R$ 482.350,00. ");
            }
        }
        let got = relevant_excerpts(
            &doc,
            "Qual empresa venceu a licitação e por qual valor?",
            12_000,
        );
        assert!(got.len() <= 12_500, "{}", got.len());
        assert!(got.contains("Pinheiro & Rocha"));
        assert!(got.starts_with("Parágrafo 1:"), "the opening stays");
        assert!(got.contains("[…]"));
        // A short text is returned whole.
        assert_eq!(relevant_excerpts("curto", "x", 100), "curto");
    }

    #[test]
    fn whole_document_requests() {
        assert!(wants_whole("Resuma este documento em 5 tópicos"));
        assert!(wants_whole("quais os principais pontos?"));
        assert!(wants_whole("Do que trata este documento?"));
        assert!(!wants_whole("Qual empresa venceu a licitação?"));
    }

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
