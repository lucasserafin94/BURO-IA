//! Context compaction: when a conversation fills the model's window, the
//! old messages become a faithful summary (decisions, facts, names, numbers,
//! files, code, open requests) written by the conversation's model, and the
//! recent ones stay whole. The summary goes into the prompt in place of the
//! old messages; the messages themselves are never deleted, and the line
//! "Contexto compactado" in the conversation shows the summary and undoes it.
//!
//! Runs by itself near the end of the window (before the request goes to
//! the model), from the "Compactar agora" button, or from the chat
//! ("compacte a conversa"). Works with 8k windows and 3B models: a history
//! too long for one call is summarized in parts first (map-reduce, each
//! call sized for the summarizing model's window).
//!
//! Models of different sizes share a conversation: each one reads as much
//! of it as fits its own window ([`view`]). Claude (1M) after a local 16k
//! model reads the whole messages again, not the summary written for the
//! small one; the small one gets a summary sized for it.
//!
//! State is per model of the conversation (`member`): today one, the
//! conversation's model; a team of models (Guru) gets one entry each.

use crate::commands::chat::{
    estimate_tokens, prompt_content, resolve_model, ChatEvent, GenerationGuard, ANSWER_RESERVE,
};
use crate::error::{CmdResult, CommandError};
use crate::settings::AppSettings;
use crate::state::{AppState, RuntimeModel};
use buro_capability_router::normalize;
use buro_conversations::{Compaction, Message, MessageStatus, Role, Store, MAIN_MEMBER};
use buro_core::{Capability, RuntimeKind};
use buro_runtime::ChatRole;
use serde::Serialize;
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Instant;
use tauri::State;
use tokio_util::sync::CancellationToken;

/// Automatic compaction starts when the prompt passes this share of the window.
pub const AUTO_AT_PERCENT: u32 = 80;
/// Recent messages kept whole: share of the window (automatic / manual).
const KEEP_AUTO_PERCENT: u32 = 25;
const KEEP_MANUAL_PERCENT: u32 = 12;
/// The last exchange always stays whole.
const MIN_KEPT: usize = 2;
/// Fewer old messages than this is not worth a summary.
const MIN_COMPACTED: usize = 2;
/// Meta type of a chat command message ("compacte a conversa"); it is not
/// part of what the model reads.
pub const COMMAND_META: &str = "contextCommand";

/// Conversations being compacted right now (one compaction at a time each).
static BUSY: Mutex<Option<HashSet<String>>> = Mutex::new(None);

struct BusyGuard(String);

impl BusyGuard {
    fn take(conversation_id: &str) -> Option<Self> {
        let mut g = BUSY.lock().ok()?;
        g.get_or_insert_with(HashSet::new)
            .insert(conversation_id.to_string())
            .then(|| Self(conversation_id.to_string()))
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        if let Ok(mut g) = BUSY.lock() {
            if let Some(set) = g.as_mut() {
                set.remove(&self.0);
            }
        }
    }
}

// ------------------------------------------------------------------ prompt

/// What the model reads of a conversation: the active summary (as a system
/// prompt section) and the messages after it.
pub struct PromptView {
    pub section: String,
    pub recent: Vec<Message>,
    pub compaction: Option<Compaction>,
    /// The summary in use was written by a model with a much smaller
    /// window ([`undersized_for`]): automatic compaction writes one for
    /// this model, from the whole messages.
    pub undersized: bool,
}

/// Messages after the compacted part. A compaction that no longer matches
/// the list (its last message is gone) covers nothing.
pub fn after<'a>(messages: &'a [Message], c: Option<&Compaction>) -> &'a [Message] {
    match c.and_then(|c| messages.iter().position(|m| m.id == c.through_message_id)) {
        Some(i) => &messages[i + 1..],
        None => messages,
    }
}

/// The system-prompt section that stands in for the compacted messages.
pub fn prompt_section(summary: &str) -> String {
    format!(
        "\n\n## O que já foi dito nesta conversa\nAs primeiras mensagens desta conversa estão \
         resumidas abaixo, fielmente. Tudo o que está aqui foi dito pelo usuário ou por você nesta \
         mesma conversa: quando ele perguntar algo que está aqui, responda direto com o dado, sem \
         dizer que não tem a informação. As mensagens depois deste resumo estão inteiras.\n\n{summary}"
    )
}

/// Tokens the messages (and a summary) may take in a `window` that already
/// carries `system_tokens` of instructions, before automatic compaction
/// starts ([`AUTO_AT_PERCENT`], the answer's room kept free).
pub fn history_room(window: u32, system_tokens: u32) -> u32 {
    let at = u64::from(window) * u64::from(AUTO_AT_PERCENT) / 100;
    u32::try_from(at)
        .unwrap_or(u32::MAX)
        .saturating_sub(system_tokens.saturating_add(ANSWER_RESERVE))
}

/// What a model with `room` tokens for the conversation (see
/// [`history_room`]) reads of it. Each model of a conversation sees as much
/// of it as fits its own window, whatever model wrote the summaries:
/// - a summary the person asked for ("Compactar agora", "compacte a
///   conversa") always stands: it was their choice;
/// - otherwise, when the whole history fits, the messages themselves (a
///   summary written for a smaller model never cuts a larger one down);
/// - when it does not fit, the oldest summary of the chain whose text plus
///   the messages after it fit (the most messages whole), among the ones
///   not written for a much smaller window (`undersized`); else any that
///   fits; else the newest one (automatic compaction then writes one sized
///   for this model).
pub fn view(
    store: &Store,
    conversation_id: &str,
    messages: Vec<Message>,
    room: u32,
    undersized: &dyn Fn(&Compaction) -> bool,
) -> PromptView {
    let compactions = stack(store, conversation_id);
    match pick(&compactions, &messages, room, undersized) {
        Some(c) => {
            let recent = after(&messages, Some(&c)).to_vec();
            PromptView {
                section: prompt_section(&c.summary),
                recent,
                undersized: c.automatic && undersized(&c),
                compaction: Some(c),
            }
        }
        None => view_none(messages),
    }
}

/// The conversation's compactions in force, oldest first.
fn stack(store: &Store, conversation_id: &str) -> Vec<Compaction> {
    store
        .list_compactions(conversation_id)
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.member == MAIN_MEMBER && c.undone_at.is_none())
        .collect()
}

/// The compaction of `stack` (oldest first, none undone) that a model with
/// `room` tokens reads, see [`view`]; `None`: the whole messages.
pub fn pick(
    stack: &[Compaction],
    messages: &[Message],
    room: u32,
    undersized: &dyn Fn(&Compaction) -> bool,
) -> Option<Compaction> {
    let active = stack.last()?;
    // From the person's last own compaction on: an older summary would
    // bring back what they asked to condense.
    let own = stack.iter().rposition(|c| !c.automatic);
    if own.is_none() && tokens_of(messages) <= room {
        return None;
    }
    let from = &stack[own.unwrap_or(0)..];
    let fits = |c: &&Compaction| {
        // A compaction whose last message is gone covers nothing.
        messages.iter().any(|m| m.id == c.through_message_id)
            && estimate_tokens(&prompt_section(&c.summary))
                .saturating_add(tokens_of(after(messages, Some(c))))
                <= room
    };
    // A summary a much smaller model wrote is used only when none written
    // for this size fits: it would stand for far more than this model can
    // read whole.
    from.iter()
        .filter(|c| !(c.automatic && undersized(c)))
        .find(fits)
        .or_else(|| from.iter().find(fits))
        .unwrap_or(active)
        .clone()
        .into()
}

/// Whether a summary was written by a model whose window is a quarter or
/// less of `room` (the room of the model reading it now): Claude (1M)
/// should not read the history through a 16k model's summary.
pub fn undersized_for(state: &AppState, room: u32) -> impl Fn(&Compaction) -> bool + '_ {
    let settings = state.settings().ok();
    move |c: &Compaction| {
        c.model
            .as_deref()
            .zip(settings.as_ref())
            .is_some_and(|(m, s)| {
                crate::model_presets::context_for(state, s, m).saturating_mul(4) <= room
            })
    }
}

/// No compaction (a conversation not created yet).
pub fn view_none(messages: Vec<Message>) -> PromptView {
    PromptView {
        section: String::new(),
        recent: messages,
        compaction: None,
        undersized: false,
    }
}

/// Whether "Compactar agora" has old messages to summarize.
pub fn can_compact(recent: &[Message], window: u32) -> bool {
    cut_point(recent, window * KEEP_MANUAL_PERCENT / 100).is_some()
}

/// [`view`] from the app state (no summary when the store is unavailable).
pub fn for_prompt(
    state: &AppState,
    conversation_id: &str,
    messages: Vec<Message>,
    room: u32,
) -> PromptView {
    match state.store() {
        Ok(store) => view(
            &store,
            conversation_id,
            messages,
            room,
            &undersized_for(state, room),
        ),
        Err(_) => view_none(messages),
    }
}

fn tokens_of(messages: &[Message]) -> u32 {
    messages
        .iter()
        .filter_map(prompt_content)
        .map(|(_, c)| estimate_tokens(&c))
        .sum()
}

fn eligible(messages: &[Message]) -> usize {
    messages
        .iter()
        .filter(|m| prompt_content(m).is_some())
        .count()
}

/// How many leading `messages` to compact so the newest ones, up to
/// `keep_tokens`, stay whole (at least the last [`MIN_KEPT`]). The kept part
/// starts at a user message. `None` when too little would be compacted.
pub fn cut_point(messages: &[Message], keep_tokens: u32) -> Option<usize> {
    let mut kept = 0usize;
    let mut used = 0u32;
    let mut cut = messages.len();
    for (i, m) in messages.iter().enumerate().rev() {
        let Some((_, content)) = prompt_content(m) else {
            continue;
        };
        let t = estimate_tokens(&content);
        if kept >= MIN_KEPT && used + t > keep_tokens {
            break;
        }
        kept += 1;
        used += t;
        cut = i;
    }
    // Only notices or commands: nothing is kept, so nothing is old either.
    if kept == 0 {
        return None;
    }
    // An answer is not separated from its question.
    while cut > 0 && messages[cut].role != Role::User {
        cut -= 1;
    }
    (eligible(&messages[..cut]) >= MIN_COMPACTED).then_some(cut)
}

/// The messages as a transcript for the summarizer.
pub fn transcript(messages: &[Message]) -> String {
    let mut out = String::new();
    for m in messages {
        let Some((role, content)) = prompt_content(m) else {
            continue;
        };
        let who = if role == ChatRole::User {
            "Usuário"
        } else {
            "BURO"
        };
        let files = m
            .meta
            .as_ref()
            .filter(|v| v.get("type").and_then(|t| t.as_str()) == Some("attachments"))
            .and_then(|v| v.get("items")?.as_array().cloned())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|i| i.get("name")?.as_str().map(String::from))
                    .collect::<Vec<_>>()
            })
            .filter(|n| !n.is_empty())
            .map(|n| format!(" [anexou: {}]", n.join(", ")))
            .unwrap_or_default();
        out.push_str(&format!("{who}{files}: {}\n\n", content.trim()));
    }
    out
}

/// Transcript split in parts of at most `max_chars`, at message boundaries
/// when possible (a single huge message is split on whitespace).
pub fn transcript_parts(messages: &[Message], max_chars: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    for m in messages {
        let one = transcript(std::slice::from_ref(m));
        if one.is_empty() {
            continue;
        }
        if cur.len() + one.len() > max_chars && !cur.is_empty() {
            parts.push(std::mem::take(&mut cur));
        }
        if one.len() > max_chars {
            parts.extend(crate::longtext::split_parts(&one, max_chars));
        } else {
            cur.push_str(&one);
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur);
    }
    parts
}

// ------------------------------------------------------- exact details

fn trim_token(w: &str) -> &str {
    w.trim_matches(|c: char| {
        matches!(
            c,
            ',' | ';'
                | ':'
                | '!'
                | '?'
                | '('
                | ')'
                | '['
                | ']'
                | '"'
                | '\''
                | '`'
                | '*'
                | '«'
                | '»'
        )
    })
    .trim_end_matches('.')
}

fn is_path_or_url(w: &str) -> bool {
    let w = trim_token(w);
    if w.len() < 4 {
        return false;
    }
    if w.starts_with("http://") || w.starts_with("https://") {
        return true;
    }
    let drive = w.len() > 3 && w.as_bytes()[1] == b':' && matches!(w.as_bytes()[2], b'\\' | b'/');
    let has_sep = w.contains('/') || w.contains('\\');
    let file_ext = w.rsplit_once('.').is_some_and(|(a, e)| {
        !a.is_empty()
            && (1..=5).contains(&e.len())
            && e.chars().all(|c| c.is_ascii_alphanumeric())
            && e.chars().any(|c| c.is_ascii_alphabetic())
    });
    drive || w.starts_with("~/") || w.starts_with("./") || (has_sep && file_ext) || is_file_name(w)
}

/// Extensions of files people name in a conversation ("relatorio.pdf").
const FILE_EXTENSIONS: &[&str] = &[
    "xlsx", "xls", "csv", "docx", "doc", "odt", "pdf", "txt", "md", "pptx", "ppt", "json", "xml",
    "yaml", "yml", "toml", "html", "css", "js", "ts", "tsx", "py", "rs", "java", "go", "sql", "sh",
    "ps1", "bat", "exe", "msi", "zip", "rar", "7z", "png", "jpg", "jpeg", "gif", "svg", "mp3",
    "mp4", "wav", "mov", "log", "ini", "cfg",
];

/// A bare file name: `inventario.xlsx`, `main.rs`.
fn is_file_name(w: &str) -> bool {
    w.rsplit_once('.').is_some_and(|(stem, ext)| {
        stem.chars().any(|c| c.is_alphanumeric())
            && FILE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
    })
}

fn has_number(w: &str) -> bool {
    let w = trim_token(w);
    w.chars().filter(|c| c.is_ascii_digit()).count() >= 2
        || (w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(|c| c.is_alphabetic()))
}

/// Sentences of a text (on line breaks and ". ", "? ", "! ").
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut cur = String::new();
        let chars: Vec<char> = line.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            cur.push(c);
            if matches!(c, '.' | '?' | '!') && chars.get(i + 1).is_none_or(|n| n.is_whitespace()) {
                out.push(std::mem::take(&mut cur));
            }
        }
        out.push(cur);
    }
    out.into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Details the summary must not lose, copied literally when the model left
/// them out: paths and links, short code blocks, and the user's sentences
/// with numbers (values, dates, codes). Small models drop these first.
pub fn missing_details(messages: &[Message], summary: &str, max_chars: usize) -> Vec<String> {
    let have = normalize(summary);
    let present = |s: &str| have.contains(&normalize(trim_token(s)));
    let mut out: Vec<String> = Vec::new();
    let mut used = 0usize;
    let mut push = |item: String, out: &mut Vec<String>| {
        if used + item.len() > max_chars || out.contains(&item) {
            return;
        }
        used += item.len() + 3;
        out.push(item);
    };
    for m in messages {
        let Some((role, content)) = prompt_content(m) else {
            continue;
        };
        // The user's short code blocks, whole (the model judges the
        // answers' code: much of it is not worth keeping).
        let mut rest = if role == ChatRole::User {
            content.as_str()
        } else {
            ""
        };
        while let Some(start) = rest.find("```") {
            let after_fence = &rest[start + 3..];
            let Some(end) = after_fence.find("```") else {
                break;
            };
            let block = &rest[start..start + 3 + end + 3];
            let body = after_fence[..end]
                .split_once('\n')
                .map_or("", |(_, b)| b)
                .trim();
            if !body.is_empty() && body.len() <= 400 && !have.contains(&normalize(body)) {
                push(block.to_string(), &mut out);
            }
            rest = &after_fence[end + 3..];
        }
        for w in content.split_whitespace() {
            if is_path_or_url(w) && !present(w) {
                push(format!("`{}`", trim_token(w)), &mut out);
            }
        }
        if role == ChatRole::User {
            for s in sentences(&content) {
                if s.starts_with("```") || s.chars().count() > 260 {
                    continue;
                }
                let missing = s
                    .split_whitespace()
                    .any(|w| has_number(w) && !is_path_or_url(w) && !present(w));
                if missing {
                    push(format!("Usuário: \"{s}\""), &mut out);
                }
            }
        }
    }
    out
}

// --------------------------------------------------------------- summary

const SUMMARY_SYSTEM: &str = "Você resume uma conversa entre o usuário e o BURO (o assistente) \
para que ela continue sem as mensagens antigas. O resumo SUBSTITUI essas mensagens: o que não \
estiver nele será esquecido. Seja fiel: não invente, não opine, não generalize, não responda aos \
pedidos. Copie exatamente: nomes de pessoas, empresas, projetos e lugares; números, valores, \
datas, prazos e medidas; caminhos de arquivos, links e comandos; decisões tomadas, preferências \
e restrições do usuário; pedidos que ainda estão em aberto (só o que o usuário pediu e ainda não \
foi feito: sugestões e ofertas do BURO não são pedidos). Código: só o que o usuário pediu, \
escolheu ou ainda vai usar, cada trecho uma vez, em bloco de código; o resto das respostas do \
BURO vira uma linha sobre o que foi entregue. Assuntos sem dados para guardar (textos só para \
registro, conversa solta) viram uma linha cada. Escreva em tópicos curtos, no idioma da conversa, com estas seções (omita as \
vazias):\n## Assunto\n## Fatos e dados\n## Decisões e preferências\n## Arquivos, código e \
comandos\n## Pedidos em aberto\n## Onde a conversa parou";

const NOTES_SYSTEM: &str = "Você faz anotações fiéis de um trecho de uma conversa entre o usuário \
e o BURO (o assistente), para outra etapa montar um resumo. Escreva tópicos curtos com tudo o que \
pode ser preciso depois: fatos, nomes, números, valores, datas, caminhos de arquivos, links, \
comandos, trechos de código importantes, decisões, preferências e pedidos em aberto. Copie esses \
dados exatamente. Sem introdução, sem opinião, sem responder aos pedidos.";

/// Summary size for a window: about 15%, between 500 and 3000 tokens.
pub fn summary_target(window: u32) -> u32 {
    (window * 15 / 100).clamp(500, 3000)
}

fn final_request(material: &str, target: u32, notes: bool) -> String {
    let words = target * 6 / 10;
    let mut s = String::new();
    s.push_str(if notes {
        "Anotações das mensagens seguintes, na ordem:\n"
    } else {
        "Mensagens a resumir, na ordem:\n"
    });
    s.push_str(material);
    s.push_str(&format!(
        "\n\nEscreva agora o resumo, com as seções pedidas, em até {words} palavras."
    ));
    s
}

const MERGE_SYSTEM: &str = "Você junta dois resumos da mesma conversa (o mais antigo primeiro) \
num só, para ela continuar sem as mensagens antigas. Nada pode se perder: mantenha TODOS os fatos, \
nomes, números, valores, datas, arquivos, links, decisões, preferências e pedidos em aberto dos \
dois, copiados exatamente; quando o mais novo corrige o mais antigo, fique com o mais novo. Tire só \
repetições. Use as mesmas seções:\n## Assunto\n## Fatos e dados\n## Decisões e preferências\n## \
Arquivos, código e comandos\n## Pedidos em aberto\n## Onde a conversa parou";

/// Lines of `source` carrying data (numbers, file names, names) whose data
/// is missing from `merged`: a merge that dropped them gets them back.
pub fn lost_lines(source: &str, merged: &str, max_chars: usize) -> Vec<String> {
    let have = normalize(merged);
    let mut out = Vec::new();
    let mut used = 0usize;
    for line in source.lines() {
        let line = line.trim().trim_start_matches(['-', '*', '•']).trim();
        if line.is_empty() || line.starts_with('#') || line.chars().count() > 300 {
            continue;
        }
        let lost = line.split_whitespace().enumerate().any(|(i, w)| {
            let t = trim_token(w).trim_matches('*');
            let name = i > 0
                && t.chars().count() >= 3
                && t.chars().next().is_some_and(char::is_uppercase)
                && t.chars().skip(1).all(|c| c.is_lowercase() || c == '-');
            (has_number(t) || is_path_or_url(t) || name) && !have.contains(&normalize(t))
        });
        if lost && used + line.len() <= max_chars {
            used += line.len() + 3;
            out.push(line.to_string());
        }
    }
    out
}

/// One call to the model that writes a summary: (system, user) → its
/// answer, `None` when it gave none. Boxed, so the several calls of a long
/// history stay off the turn's stack.
pub trait Asker: Sync {
    fn ask<'a>(&'a self, system: &'a str, user: &'a str) -> BoxFuture<'a, Option<String>>;
}

pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The conversation's model through its runtime.
struct ModelAsker<'a> {
    state: &'a AppState,
    settings: &'a AppSettings,
    model: &'a RuntimeModel,
    cancel: &'a CancellationToken,
}

impl Asker for ModelAsker<'_> {
    fn ask<'a>(&'a self, system: &'a str, user: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(crate::longtext::ask(
            self.state,
            self.settings,
            self.model,
            system,
            user,
            self.cancel,
        ))
    }
}

/// A cloud model summarizing its own conversation: one metered request per
/// call, under the spending limits (the adapter refuses what they do not
/// cover), without reasoning.
struct CloudAsker<'a> {
    adapter: std::sync::Arc<buro_runtime::CloudAdapter>,
    model: &'a str,
    window: u32,
    cancel: &'a CancellationToken,
}

/// How long one summary request to a cloud model may take.
const CLOUD_ASK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);
/// The largest request a cloud model gets for a summary: a 1M-token history
/// is summarized in parts of this size (each part is still read once, so
/// the cost is the same, and no single call runs for minutes).
const CLOUD_SUMMARY_WINDOW: u32 = 200_000;

impl Asker for CloudAsker<'_> {
    fn ask<'a>(&'a self, system: &'a str, user: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            use buro_runtime::RuntimeAdapter;
            let request = buro_runtime::ChatRequest {
                model: self.model.to_string(),
                messages: vec![
                    buro_runtime::ChatMessage {
                        role: ChatRole::System,
                        content: system.to_string(),
                    },
                    buro_runtime::ChatMessage {
                        role: ChatRole::User,
                        content: user.to_string(),
                    },
                ],
                temperature: None,
                num_ctx: Some(self.window),
                think: Some(false),
                images: Vec::new(),
                num_gpu: None,
                effort: None,
                sampling: Default::default(),
            };
            let out = tokio::time::timeout(
                CLOUD_ASK_TIMEOUT,
                self.adapter
                    .chat_stream(request, &|_| {}, self.cancel.clone()),
            )
            .await;
            match out {
                Ok(Ok(o)) if o.done_reason.as_deref() != Some("spend_limit") && !o.cancelled => {
                    Some(crate::commands::chat::strip_thinking(&o.content))
                        .filter(|t| !t.trim().is_empty())
                }
                _ => None,
            }
        })
    }
}

const SHRINK_SYSTEM: &str = "Você reescreve, mais curtas, anotações fiéis de uma conversa entre o \
usuário e o BURO (o assistente), para outra etapa montar um resumo. Tire repetições e palavras \
sobrando, mas mantenha TODOS os fatos, nomes, números, valores, datas, caminhos de arquivos, links, \
comandos, decisões, preferências e pedidos em aberto, copiados exatamente. Sem introdução.";

/// Characters of one part whose request (with `system` and an answer of
/// `answer` tokens) fits a `window`: 70% of what is left, never below 600
/// tokens' worth.
fn part_chars(window: u32, system: &str, answer: u32) -> usize {
    let tokens = window.saturating_sub(estimate_tokens(system) + answer + 400) / 10 * 7;
    (f64::from(tokens.max(600)) * 3.2) as usize
}

/// `text` brought down to `max_tokens` by the model in parts that each fit
/// its `window` (map-reduce: every round condenses each part, then joins
/// them; a few rounds at most, then whatever is left over is cut).
async fn shrink(
    asker: &dyn Asker,
    text: String,
    max_tokens: u32,
    window: u32,
    target: u32,
    status: &(dyn Fn(String) + Send + Sync),
    cancel: &CancellationToken,
) -> String {
    let mut current = text;
    for _ in 0..4 {
        if estimate_tokens(&current) <= max_tokens || cancel.is_cancelled() {
            return current;
        }
        let parts =
            crate::longtext::split_parts(&current, part_chars(window, SHRINK_SYSTEM, target));
        let total = parts.len();
        let mut out = Vec::with_capacity(total);
        for (i, part) in parts.iter().enumerate() {
            if cancel.is_cancelled() {
                break;
            }
            status(format!("Condensando as anotações ({}/{total})", i + 1));
            let user = format!("Anotações, parte {}/{total}:\n{part}", i + 1);
            let short = asker
                .ask(SHRINK_SYSTEM, &user)
                .await
                .map(|s| clean_summary(&s))
                .filter(|s| !s.is_empty() && s.len() < part.len());
            out.push(short.unwrap_or_else(|| part.clone()));
        }
        let next = out.join("\n");
        if next.len() >= current.len() {
            break;
        }
        current = next;
    }
    if estimate_tokens(&current) <= max_tokens {
        return current;
    }
    // Last resort: keep what fits rather than failing.
    current
        .chars()
        .take((f64::from(max_tokens.saturating_sub(10)) * 3.2) as usize)
        .collect()
}

/// The summary of `messages` and, when there is one, the earlier summary
/// it continues. The earlier one is never rewritten by the model (a model
/// asked to fold it in dropped it whole) unless the two together get too
/// long; then they are merged, and data lines the merge lost are copied back.
/// `window` is the summarizing model's: every call fits it, even when the
/// earlier summary was written by a model with a much larger one.
async fn summarize(
    asker: &dyn Asker,
    previous: Option<&str>,
    messages: &[Message],
    window: u32,
    status: &(dyn Fn(String) + Send + Sync),
    cancel: &CancellationToken,
) -> Option<String> {
    let new = Box::pin(summarize_messages(asker, messages, window, status, cancel)).await?;
    let Some(prev) = previous else {
        return Some(new);
    };
    let joined = format!("{prev}\n\n---\n**Depois disso:**\n\n{new}");
    let target = summary_target(window);
    if estimate_tokens(&joined) <= target * 2 {
        return Some(joined);
    }
    // The merge request must fit this model: an earlier summary written for
    // a larger window is condensed first.
    let room = window
        .saturating_sub(estimate_tokens(MERGE_SYSTEM) + target + 400)
        .saturating_sub(estimate_tokens(&new));
    let prev = if estimate_tokens(prev) > room {
        Box::pin(shrink(
            asker,
            prev.to_string(),
            room.max(400),
            window,
            target,
            status,
            cancel,
        ))
        .await
    } else {
        prev.to_string()
    };
    status("Juntando com o resumo anterior".into());
    let request = format!(
        "Resumo mais antigo:\n{prev}\n\nResumo mais novo:\n{new}\n\nEscreva agora o resumo \
         único, com as seções pedidas."
    );
    let merged = asker
        .ask(MERGE_SYSTEM, &request)
        .await
        .map(|m| clean_summary(&m))
        .filter(|m| !m.is_empty());
    let Some(mut merged) = merged else {
        return Some(format!("{prev}\n\n---\n**Depois disso:**\n\n{new}"));
    };
    let lost = lost_lines(&joined, &merged, target as usize * 35 / 10 / 2);
    if !lost.is_empty() {
        merged.push_str("\n\n## Detalhes exatos dos resumos anteriores (cópia literal)\n");
        for l in lost {
            merged.push_str(&format!("- {l}\n"));
        }
    }
    Some(merged)
}

/// Writes the summary of `messages`. Too long for one call of the
/// summarizing model (`window`) → map-reduce: notes per part sized for that
/// window, condensed in parts until they fit one call, then the summary.
async fn summarize_messages(
    asker: &dyn Asker,
    messages: &[Message],
    window: u32,
    status: &(dyn Fn(String) + Send + Sync),
    cancel: &CancellationToken,
) -> Option<String> {
    let target = summary_target(window);
    let instructions = estimate_tokens(SUMMARY_SYSTEM) + 120;
    let room = window.saturating_sub(instructions + target + 300);
    let whole = transcript(messages);
    let summary = if estimate_tokens(&whole) <= room {
        status("Resumindo as mensagens antigas".into());
        asker
            .ask(SUMMARY_SYSTEM, &final_request(&whole, target, false))
            .await?
    } else {
        // Parts sized so each note call fits the window with its answer.
        let parts = transcript_parts(messages, part_chars(window, NOTES_SYSTEM, target));
        let total = parts.len();
        let mut notes = Vec::with_capacity(total);
        let mut answered = 0usize;
        for (i, part) in parts.iter().enumerate() {
            if cancel.is_cancelled() {
                return None;
            }
            status(format!("Resumindo em partes ({}/{total})", i + 1));
            let user = format!("Trecho {}/{total} da conversa:\n{part}", i + 1);
            let note = asker.ask(NOTES_SYSTEM, &user).await;
            answered += usize::from(note.is_some());
            // A part that fails keeps its beginning instead of vanishing.
            notes.push(note.unwrap_or_else(|| part.chars().take(800).collect()));
        }
        // The model answered none: fragments of the messages are not a
        // summary, and must not replace them.
        if answered == 0 {
            return None;
        }
        let notes = Box::pin(shrink(
            asker,
            notes.join("\n"),
            room.max(400),
            window,
            target,
            status,
            cancel,
        ))
        .await;
        if cancel.is_cancelled() {
            return None;
        }
        status("Juntando o resumo".into());
        asker
            .ask(SUMMARY_SYSTEM, &final_request(&notes, target, true))
            .await
            // The notes themselves are a faithful (longer) summary.
            .unwrap_or(notes)
    };
    let mut summary = clean_summary(&summary);
    let extra = missing_details(messages, &summary, (target as usize * 35 / 10) * 4 / 10);
    if !extra.is_empty() {
        summary.push_str("\n\n## Detalhes exatos citados (cópia literal)\n");
        for e in extra {
            summary.push_str(&format!("- {e}\n"));
        }
    }
    Some(summary)
}

/// What the model wrote, without the input it sometimes echoes after the
/// summary (small models copy "Mensagens a resumir: …" back).
pub fn clean_summary(text: &str) -> String {
    let mut out = text;
    for marker in [
        "Mensagens a resumir",
        "Anotações das mensagens seguintes",
        "Resumo anterior desta conversa",
        "Trecho 1/",
    ] {
        if let Some(i) = out.find(marker).filter(|&i| i > 0) {
            out = &out[..i];
        }
    }
    out.trim().to_string()
}

// ---------------------------------------------------------- compaction

/// Status of a compaction for the line in the conversation.
fn status_of(store: &Store, c: &Compaction) -> &'static str {
    if c.undone_at.is_some() {
        return "undone";
    }
    match store.active_compaction(&c.conversation_id, &c.member) {
        Ok(Some(a)) if a.id == c.id => "active",
        _ => "superseded",
    }
}

pub fn notice_text(c: &Compaction, status: &str) -> String {
    let n = c.message_count;
    let s = if n == 1 { "" } else { "s" };
    match status {
        "undone" => format!(
            "Compactação desfeita: as {n} mensagem{} voltam inteiras ao contexto.",
            if n == 1 { "" } else { "ns" }
        ),
        _ => format!(
            "Contexto compactado: {n} mensage{} resumida{s}{}.",
            if n == 1 { "m" } else { "ns" },
            if c.automatic {
                " (automático, a conversa estava perto do limite do modelo)"
            } else {
                ""
            }
        ),
    }
}

fn notice_meta(c: &Compaction, status: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "compaction",
        "status": status,
        "compactionId": c.id,
        "member": c.member,
        "model": c.model,
        "messageCount": c.message_count,
        "tokensBefore": c.tokens_before,
        "tokensAfter": c.tokens_after,
        "automatic": c.automatic,
        "summary": c.summary,
    })
}

/// Brings a compaction's line up to date (active, replaced, undone).
fn refresh_notice(store: &Store, c: &Compaction) -> CmdResult<Option<Message>> {
    let Some(id) = &c.notice_message_id else {
        return Ok(None);
    };
    let status = status_of(store, c);
    store.update_message(id, &notice_text(c, status), MessageStatus::Complete)?;
    store.set_message_meta(id, &notice_meta(c, status))?;
    Ok(Some(store.get_message(&c.conversation_id, id)?))
}

fn running_meta(progress: &str, automatic: bool) -> serde_json::Value {
    serde_json::json!({
        "type": "compaction",
        "status": "running",
        "progress": progress,
        "automatic": automatic,
    })
}

/// The compaction's line, now saying why it failed.
fn fail_notice(
    store: &Store,
    conversation_id: &str,
    notice_id: &str,
    why: &str,
    automatic: bool,
    emit: &(dyn Fn(ChatEvent) + Send + Sync),
) -> CmdResult<()> {
    store.update_message(notice_id, why, MessageStatus::Complete)?;
    store.set_message_meta(
        notice_id,
        &serde_json::json!({ "type": "compaction", "status": "failed", "automatic": automatic }),
    )?;
    emit(ChatEvent::Notice {
        message: store.get_message(conversation_id, notice_id)?,
    });
    Ok(())
}

pub enum Outcome {
    Done(Compaction),
    /// Nothing to compact, or it failed: the reason, for the person.
    Skipped(String),
}

/// Compacts the old messages of a conversation for `chosen`. Posts the
/// line in the conversation (with progress while it runs).
#[allow(clippy::too_many_arguments)]
pub async fn compact(
    state: &AppState,
    settings: &AppSettings,
    chosen: &RuntimeModel,
    conversation_id: &str,
    automatic: bool,
    emit: &(dyn Fn(ChatEvent) + Send + Sync),
    cancel: &CancellationToken,
) -> CmdResult<Outcome> {
    let Some(_busy) = BusyGuard::take(conversation_id) else {
        return Ok(Outcome::Skipped(
            "Já estou compactando esta conversa.".into(),
        ));
    };
    let window =
        crate::cloud::turn_context(state, settings, &chosen.model.name, Some(conversation_id));
    let (messages, previous, active_before) = {
        let store = state.store()?;
        let messages = store.list_messages(conversation_id)?;
        // The summary this one continues: the newest not written for a
        // much smaller window than this model's (a 16k model's summary is
        // not where Claude's starts), from the person's own last one on.
        let compactions = stack(&store, conversation_id);
        let own = compactions.iter().rposition(|c| !c.automatic);
        let undersized = undersized_for(state, window * AUTO_AT_PERCENT / 100);
        let previous = compactions[own.unwrap_or(0)..]
            .iter()
            .rev()
            .find(|c| !(c.automatic && undersized(c)))
            .cloned();
        (messages, previous, compactions.last().cloned())
    };
    let recent = after(&messages, previous.as_ref());
    let keep = window
        * if automatic {
            KEEP_AUTO_PERCENT
        } else {
            KEEP_MANUAL_PERCENT
        }
        / 100;
    let Some(cut) = cut_point(recent, keep) else {
        return Ok(Outcome::Skipped(
            "Ainda não há mensagens antigas para compactar: as recentes ficam sempre inteiras."
                .into(),
        ));
    };
    let old = &recent[..cut];
    let through = old
        .last()
        .map(|m| m.id.clone())
        .ok_or_else(|| CommandError::internal("nothing to compact"))?;

    let notice = state.store()?.add_message_with_meta(
        conversation_id,
        Role::Notice,
        "Compactando o contexto…",
        MessageStatus::Streaming,
        Some(running_meta("", automatic)),
    )?;
    emit(ChatEvent::Notice {
        message: notice.clone(),
    });
    let notice_id = notice.id.clone();
    let progress = |label: String| {
        if label.is_empty() {
            return;
        }
        let Ok(store) = state.store() else {
            return;
        };
        let _ = store.set_message_meta(&notice_id, &running_meta(&label, automatic));
        if let Ok(m) = store.get_message(conversation_id, &notice_id) {
            emit(ChatEvent::Notice { message: m });
        }
    };
    // A cloud model writes its own summary through a metered adapter (the
    // local runtimes do not serve it); a local one through its runtime,
    // alone in memory.
    let cloud = if chosen.runtime == RuntimeKind::Cloud {
        match crate::cloud::adapter_for(state, settings, &chosen.model.name, conversation_id) {
            Ok(a) => Some(a),
            Err(e) => {
                let store = state.store()?;
                let why = format!(
                    "Não consegui compactar o contexto agora: {} As mensagens continuam inteiras.",
                    e.message
                );
                fail_notice(&store, conversation_id, &notice_id, &why, automatic, emit)?;
                return Ok(Outcome::Skipped(why));
            }
        }
    } else {
        crate::memory::keep_only(state, &chosen.model.name).await;
        None
    };
    let summary = match &cloud {
        Some(adapter) => {
            let asker = CloudAsker {
                adapter: adapter.clone(),
                model: &chosen.model.name,
                window: window.min(CLOUD_SUMMARY_WINDOW),
                cancel,
            };
            let summary = Box::pin(summarize(
                &asker,
                previous.as_ref().map(|p| p.summary.as_str()),
                old,
                window.min(CLOUD_SUMMARY_WINDOW),
                &progress,
                cancel,
            ))
            .await;
            // What the summary cost counts toward the limits, on its line.
            crate::cloud::record_usage(
                state,
                conversation_id,
                &notice_id,
                &chosen.model.name,
                &adapter.meter(),
            );
            summary
        }
        None => {
            let asker = ModelAsker {
                state,
                settings,
                model: chosen,
                cancel,
            };
            Box::pin(summarize(
                &asker,
                previous.as_ref().map(|p| p.summary.as_str()),
                old,
                window,
                &progress,
                cancel,
            ))
            .await
        }
    };
    let limited = cloud.as_ref().is_some_and(|a| a.meter().limited);
    let store = state.store()?;
    let Some(summary) = summary.filter(|s| !s.trim().is_empty() && !cancel.is_cancelled()) else {
        let why = if cancel.is_cancelled() {
            "Compactação cancelada. As mensagens continuam inteiras."
        } else if limited {
            "Não consegui compactar o contexto agora: o limite de gasto com modelos de nuvem não \
             cobre o resumo. As mensagens continuam inteiras; aumente o limite em Configurações → \
             Nuvem ou compacte com um modelo deste computador."
        } else {
            "Não consegui compactar o contexto agora: o modelo não respondeu. As mensagens \
             continuam inteiras."
        };
        fail_notice(&store, conversation_id, &notice_id, why, automatic, emit)?;
        return Ok(Outcome::Skipped(why.into()));
    };
    let count = eligible(old) as u32 + previous.as_ref().map_or(0, |p| p.message_count);
    let before = tokens_of(old) + previous.as_ref().map_or(0, |p| p.tokens_before);
    let c = store.add_compaction(
        conversation_id,
        MAIN_MEMBER,
        Some(&chosen.model.name),
        &through,
        count,
        &summary,
        before,
        estimate_tokens(&summary),
        automatic,
    )?;
    store.set_compaction_notice(&c.id, &notice_id)?;
    let c = store.get_compaction(&c.id)?;
    let _ = store.audit(
        "user",
        if automatic {
            "context.compact.auto"
        } else {
            "context.compact"
        },
        Some(conversation_id),
        "allowed",
        Some(&format!(
            "{count} mensagens, {before} → {} tokens",
            c.tokens_after
        )),
    );
    if let Some(m) = refresh_notice(&store, &c)? {
        emit(ChatEvent::Notice { message: m });
    }
    // The compaction it replaces now shows as replaced.
    if let Some(p) = &active_before {
        if let Some(m) = refresh_notice(&store, p)? {
            emit(ChatEvent::Notice { message: m });
        }
    }
    Ok(Outcome::Done(c))
}

/// After an undo, automatic compaction waits for a manual one: the person
/// asked for the whole messages back.
pub fn auto_paused(store: &Store, conversation_id: &str) -> bool {
    let all = store.list_compactions(conversation_id).unwrap_or_default();
    let last_undo = all
        .iter()
        .filter(|c| c.member == MAIN_MEMBER)
        .filter_map(|c| c.undone_at)
        .max();
    let last_made = all
        .iter()
        .filter(|c| c.member == MAIN_MEMBER && c.undone_at.is_none())
        .map(|c| c.created_at)
        .max();
    match (last_undo, last_made) {
        (Some(u), Some(m)) => u > m,
        (Some(_), None) => true,
        _ => false,
    }
}

/// Before a request: when the prompt (system + summary + messages) passes
/// [`AUTO_AT_PERCENT`] of the window, compacts first and tells the
/// conversation. Returns what the model reads. `cancel` is the turn's
/// token: "Parar" stops the summary too.
#[allow(clippy::too_many_arguments)]
pub async fn before_request(
    state: &AppState,
    settings: &AppSettings,
    chosen: &RuntimeModel,
    conversation_id: &str,
    messages: Vec<Message>,
    system_tokens: u32,
    emit: &(dyn Fn(ChatEvent) + Send + Sync),
    cancel: &CancellationToken,
) -> PromptView {
    // This model's own room: a summary written for a smaller model is not
    // used when the messages fit (see `view`). A paid cloud model: no
    // larger than the spending limits cover.
    let window =
        crate::cloud::turn_context(state, settings, &chosen.model.name, Some(conversation_id));
    let room = history_room(window, system_tokens);
    let v = for_prompt(state, conversation_id, messages, room);
    let used = estimate_tokens(&v.section).saturating_add(tokens_of(&v.recent));
    let paused = state
        .store()
        .map(|s| auto_paused(&s, conversation_id))
        .unwrap_or(true);
    // A failed attempt is not repeated on every turn (each one would post
    // a line, and a cloud model would pay for the parts it read).
    if (used <= room && !v.undersized)
        || paused
        || backing_off(conversation_id, &chosen.model.name, Instant::now())
    {
        return v;
    }
    tracing::info!(
        used,
        room,
        window,
        undersized = v.undersized,
        "context near the limit; compacting"
    );
    // Boxed: summarizing a long history in parts is a large future, and
    // the chat turn runs on a small stack.
    match Box::pin(compact(
        state,
        settings,
        chosen,
        conversation_id,
        true,
        emit,
        cancel,
    ))
    .await
    {
        Ok(Outcome::Done(_)) => {
            note_failure(conversation_id, &chosen.model.name, None);
            let messages = state
                .store()
                .and_then(|s| Ok(s.list_messages(conversation_id)?))
                .unwrap_or_default();
            for_prompt(state, conversation_id, messages, room)
        }
        Ok(Outcome::Skipped(_)) => {
            note_failure(conversation_id, &chosen.model.name, Some(Instant::now()));
            v
        }
        Err(e) => {
            tracing::warn!(error = %e.message, "automatic compaction failed");
            note_failure(conversation_id, &chosen.model.name, Some(Instant::now()));
            v
        }
    }
}

/// How long automatic compaction waits after an attempt that failed (or
/// found nothing to do) before trying again for the same model.
const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(10 * 60);

type Failures = std::collections::BTreeMap<(String, String), Instant>;
/// The last failed automatic compaction, per conversation and model.
static FAILED: Mutex<Failures> = Mutex::new(std::collections::BTreeMap::new());

/// Records (`Some`) or clears (`None`) a failed automatic compaction.
fn note_failure(conversation_id: &str, model: &str, at: Option<Instant>) {
    if let Ok(mut f) = FAILED.lock() {
        let key = (conversation_id.to_string(), model.to_string());
        match at {
            Some(t) => {
                f.insert(key, t);
            }
            None => {
                f.remove(&key);
            }
        }
    }
}

/// Whether automatic compaction still waits after a failure.
fn backing_off(conversation_id: &str, model: &str, now: Instant) -> bool {
    FAILED.lock().ok().is_some_and(|f| {
        f.get(&(conversation_id.to_string(), model.to_string()))
            .is_some_and(|t| now.saturating_duration_since(*t) < RETRY_AFTER)
    })
}

// ---------------------------------------------------------------- chat

/// "Compacte a conversa", "compactar o contexto": recognised by rules, so it
/// works with any model. Questions about it are not requests.
pub fn is_compact_request(text: &str) -> bool {
    let t = normalize(text);
    if t.chars().count() > 120 {
        return false;
    }
    let question = [
        "o que e",
        "o que significa",
        "como funciona",
        "por que",
        "porque",
        "explique",
    ]
    .iter()
    .any(|q| t.contains(q));
    let verb = t.contains("compact") || t.contains("compress");
    let object = ["conversa", "contexto", "historico", "chat", "mensagens"]
        .iter()
        .any(|o| t.contains(o));
    verb && object && !question
}

/// Handles the chat command: compacts and answers with the line.
pub async fn from_chat(
    state: &AppState,
    conversation_id: &str,
    user_message: &Message,
    model: Option<&str>,
    emit: &(dyn Fn(ChatEvent) + Send + Sync),
) -> CmdResult<()> {
    state.store()?.set_message_meta(
        &user_message.id,
        &serde_json::json!({ "type": COMMAND_META }),
    )?;
    let settings = state.settings()?;
    let installed = state.installed_models().await;
    let outcome = match resolve_model(state, Capability::Chat, &settings, model, &installed) {
        Some(chosen) => {
            // A turn of its own: "Parar" (and /parar on the phone) stops it.
            let generation = GenerationGuard::start(&state.generations, conversation_id);
            compact(
                state,
                &settings,
                &chosen,
                conversation_id,
                false,
                emit,
                generation.token(),
            )
            .await?
        }
        None => {
            Outcome::Skipped("Nenhum modelo de conversa instalado para escrever o resumo.".into())
        }
    };
    if let Outcome::Skipped(why) = outcome {
        let m = state.store()?.add_message(
            conversation_id,
            Role::Notice,
            &why,
            MessageStatus::Complete,
        )?;
        emit(ChatEvent::Notice { message: m });
    }
    Ok(())
}

// ------------------------------------------------------------- commands

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactResult {
    pub compacted: bool,
    /// Why nothing was compacted.
    pub message: Option<String>,
    pub compaction: Option<Compaction>,
}

/// "Compactar agora". `member` names one model of the conversation; `None`
/// compacts all of them ("Compactar todos").
#[tauri::command]
pub async fn compact_context(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    model: Option<String>,
    member: Option<String>,
) -> CmdResult<Vec<CompactResult>> {
    compact_now(
        &app,
        &state,
        &conversation_id,
        model.as_deref(),
        member.as_deref(),
    )
    .await
}

pub async fn compact_now(
    app: &tauri::AppHandle,
    state: &AppState,
    conversation_id: &str,
    model: Option<&str>,
    member: Option<&str>,
) -> CmdResult<Vec<CompactResult>> {
    state.store()?.get_conversation(conversation_id)?;
    // In a team (Guru) each model is listed by name; the summary is the
    // conversation's, written by the model the person clicked.
    let team_model = match member.filter(|m| *m != MAIN_MEMBER) {
        Some(m) => {
            let team = state.store()?.team(conversation_id)?;
            if !team.iter().any(|t| t.model == m) {
                return Err(CommandError::invalid("Modelo da conversa desconhecido."));
            }
            Some(m)
        }
        None => None,
    };
    let model = team_model.or(model);
    let settings = state.settings()?;
    let installed = state.installed_models().await;
    let chosen = resolve_model(state, Capability::Chat, &settings, model, &installed)
        .ok_or_else(|| CommandError::new("no_model", "Nenhum modelo de conversa disponível."))?;
    let emit = |ev: ChatEvent| crate::image::emit_everywhere(app, conversation_id, ev);
    // Not a turn: registering it would let the next message stop it, and
    // this click must not stop an answer that is streaming.
    let token = CancellationToken::new();
    let r = match compact(
        state,
        &settings,
        &chosen,
        conversation_id,
        false,
        &emit,
        &token,
    )
    .await?
    {
        Outcome::Done(c) => CompactResult {
            compacted: true,
            message: None,
            compaction: Some(c),
        },
        Outcome::Skipped(why) => CompactResult {
            compacted: false,
            message: Some(why),
            compaction: None,
        },
    };
    Ok(vec![r])
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactStart {
    pub started: bool,
    /// Why it did not start.
    pub message: Option<String>,
}

/// "Compactar agora" from the phone: it can take minutes with a small
/// model, longer than a remote call waits, so it runs in the background and
/// the phone follows the conversation's line.
pub async fn start_in_background(
    app: tauri::AppHandle,
    conversation_id: String,
    model: Option<String>,
) -> CmdResult<CompactStart> {
    use tauri::Manager;
    let state = app.state::<AppState>();
    let settings = state.settings()?;
    let installed = state.installed_models().await;
    let chosen = resolve_model(
        &state,
        Capability::Chat,
        &settings,
        model.as_deref(),
        &installed,
    )
    .ok_or_else(|| CommandError::new("no_model", "Nenhum modelo de conversa disponível."))?;
    let window = crate::model_presets::context_for(&state, &settings, &chosen.model.name);
    let ready = {
        let store = state.store()?;
        store.get_conversation(&conversation_id)?;
        // Room 0: from the newest compaction, as `compact` cuts.
        let v = view(
            &store,
            &conversation_id,
            store.list_messages(&conversation_id)?,
            0,
            &|_| false,
        );
        can_compact(&v.recent, window)
    };
    if !ready {
        return Ok(CompactStart {
            started: false,
            message: Some(
                "Ainda não há mensagens antigas para compactar: as recentes ficam sempre inteiras."
                    .into(),
            ),
        });
    }
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        match compact_now(&app, &state, &conversation_id, model.as_deref(), None).await {
            Ok(rs) => {
                for why in rs.into_iter().filter_map(|r| r.message) {
                    if let Ok(m) = state.store().and_then(|s| {
                        Ok(s.add_message(
                            &conversation_id,
                            Role::Notice,
                            &why,
                            MessageStatus::Complete,
                        )?)
                    }) {
                        crate::image::emit_everywhere(
                            &app,
                            &conversation_id,
                            ChatEvent::Notice { message: m },
                        );
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e.message, "remote compaction failed"),
        }
    });
    Ok(CompactStart {
        started: true,
        message: None,
    })
}

/// "Desfazer": the compacted messages go back whole into the prompt.
#[tauri::command]
pub fn undo_compaction(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    compaction_id: String,
) -> CmdResult<Compaction> {
    undo(&app, &state, &conversation_id, &compaction_id)
}

pub fn undo(
    app: &tauri::AppHandle,
    state: &AppState,
    conversation_id: &str,
    compaction_id: &str,
) -> CmdResult<Compaction> {
    let store = state.store()?;
    let current = store.get_compaction(compaction_id)?;
    if current.conversation_id != conversation_id {
        return Err(CommandError::invalid("Compactação de outra conversa."));
    }
    if status_of(&store, &current) == "superseded" {
        return Err(CommandError::invalid(
            "Esta compactação já foi substituída por uma mais nova; desfaça a mais nova primeiro.",
        ));
    }
    let c = store.undo_compaction(conversation_id, compaction_id)?;
    let _ = store.audit(
        "user",
        "context.compact.undo",
        Some(conversation_id),
        "allowed",
        None,
    );
    let mut changed = Vec::new();
    if let Some(m) = refresh_notice(&store, &c)? {
        changed.push(m);
    }
    // The one before it applies again.
    if let Some(prev) = store.active_compaction(conversation_id, &c.member)? {
        if let Some(m) = refresh_notice(&store, &prev)? {
            changed.push(m);
        }
    }
    drop(store);
    for m in changed {
        crate::image::emit_everywhere(app, conversation_id, ChatEvent::Notice { message: m });
    }
    Ok(c)
}

/// The context of every model of a conversation (one today: the
/// conversation's model; a team of models lists each one).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationContext {
    pub members: Vec<crate::commands::chat::ContextUsage>,
}

#[tauri::command]
pub async fn get_conversation_context(
    state: State<'_, AppState>,
    conversation_id: Option<String>,
    model: Option<String>,
) -> CmdResult<ConversationContext> {
    // A team (Guru) with no model picked by hand: one entry per chat model,
    // each with its own window. The compacted summary is the conversation's
    // and every model reads it.
    let team: Vec<String> = match (&conversation_id, &model) {
        (Some(c), None) => state
            .store()?
            .team(c)?
            .into_iter()
            .map(|m| m.model)
            .filter(|m| {
                state
                    .capabilities_of(m)
                    .contains(&buro_core::Capability::Chat)
            })
            .collect(),
        _ => Vec::new(),
    };
    if team.is_empty() {
        return Ok(ConversationContext {
            members: vec![
                crate::commands::chat::get_context_usage(state, conversation_id, model).await?,
            ],
        });
    }
    let mut members = Vec::with_capacity(team.len());
    for m in team {
        let mut usage = crate::commands::chat::get_context_usage(
            state.clone(),
            conversation_id.clone(),
            Some(m.clone()),
        )
        .await?;
        usage.member = m;
        members.push(usage);
    }
    Ok(ConversationContext { members })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn msg(id: &str, role: Role, content: &str) -> Message {
        Message {
            id: id.into(),
            conversation_id: "c".into(),
            role,
            content: content.into(),
            status: MessageStatus::Complete,
            created_at: Utc::now(),
            execution: None,
            meta: None,
        }
    }

    fn talk(n: usize, words: usize) -> Vec<Message> {
        (0..n)
            .map(|i| {
                let role = if i % 2 == 0 {
                    Role::User
                } else {
                    Role::Assistant
                };
                msg(
                    &format!("m{i}"),
                    role,
                    &format!("mensagem {i} {}", "palavra ".repeat(words)),
                )
            })
            .collect()
    }

    #[test]
    fn recent_messages_stay_whole_and_the_cut_is_at_a_question() {
        let msgs = talk(20, 100);
        let per = estimate_tokens(&msgs[0].content);
        let cut = cut_point(&msgs, per * 5).unwrap();
        // About 5 fit; the kept part starts at a user message.
        assert!(
            (4..=6).contains(&(msgs.len() - cut)),
            "{}",
            msgs.len() - cut
        );
        assert_eq!(msgs[cut].role, Role::User);
        // The last exchange stays even when it alone passes the budget.
        let cut = cut_point(&msgs, 1).unwrap();
        assert_eq!(msgs.len() - cut, 2);
        // Too little before it: nothing to compact.
        assert!(cut_point(&talk(3, 10), 1).is_none());
        assert!(cut_point(&talk(4, 10), 1).is_some());
        assert!(cut_point(&talk(20, 10), 1_000_000).is_none());
    }

    #[test]
    fn a_conversation_with_nothing_for_the_prompt_has_no_cut() {
        // "Compacte a conversa" as the first message used to index past the end.
        let mut cmd = msg("x", Role::User, "compacte a conversa");
        cmd.meta = Some(serde_json::json!({ "type": COMMAND_META }));
        assert!(cut_point(&[cmd.clone()], 1).is_none());
        assert!(!can_compact(&[cmd], 8192));
        let notices = vec![
            msg("n1", Role::Notice, "Aviso"),
            msg("n2", Role::Notice, "Outro aviso"),
        ];
        assert!(cut_point(&notices, 1).is_none());
        assert!(cut_point(&[msg("e", Role::User, "")], 1).is_none());
        assert!(cut_point(&[], 1).is_none());
    }

    #[test]
    fn notices_errors_and_commands_are_not_part_of_the_prompt() {
        let mut cmd = msg("x", Role::User, "compacte a conversa");
        cmd.meta = Some(serde_json::json!({ "type": COMMAND_META }));
        let mut failed = msg("f", Role::Assistant, "erro");
        failed.status = MessageStatus::Error;
        let msgs = vec![
            msg("a", Role::User, "Meu nome é Ana"),
            msg("n", Role::Notice, "Contexto compactado"),
            failed,
            cmd,
            msg("b", Role::Assistant, "<think>hum</think>Olá, Ana"),
        ];
        let t = transcript(&msgs);
        assert_eq!(t, "Usuário: Meu nome é Ana\n\nBURO: Olá, Ana\n\n");
        assert_eq!(eligible(&msgs), 2);
    }

    #[test]
    fn the_prompt_uses_the_summary_and_the_messages_after_it() {
        let store = Store::open_in_memory().unwrap();
        let c = store.create_conversation("c").unwrap();
        for i in 0..6 {
            let role = if i % 2 == 0 {
                Role::User
            } else {
                Role::Assistant
            };
            store
                .add_message(&c.id, role, &format!("m{i}"), MessageStatus::Complete)
                .unwrap();
        }
        let msgs = store.list_messages(&c.id).unwrap();
        let v = view(&store, &c.id, msgs.clone(), 0, &|_| false);
        assert!(v.section.is_empty() && v.recent.len() == 6);
        let comp = store
            .add_compaction(
                &c.id,
                MAIN_MEMBER,
                None,
                &msgs[3].id,
                4,
                "O projeto se chama Atlas.",
                40,
                8,
                false,
            )
            .unwrap();
        let v = view(&store, &c.id, msgs.clone(), 0, &|_| false);
        assert!(v.section.contains("Atlas"));
        assert_eq!(
            v.recent
                .iter()
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>(),
            ["m4", "m5"]
        );
        assert!(!auto_paused(&store, &c.id));
        store.undo_compaction(&c.id, &comp.id).unwrap();
        let v = view(&store, &c.id, msgs, 0, &|_| false);
        assert!(v.section.is_empty() && v.recent.len() == 6);
        // After an undo the automatic one waits for a manual compaction.
        assert!(auto_paused(&store, &c.id));
    }

    #[test]
    fn exact_details_the_summary_dropped_are_copied() {
        let msgs = vec![
            msg(
                "a",
                Role::User,
                "O orçamento é R$ 48.350,00 e o prazo é 15/03. Salve em C:\\Projetos\\atlas\\plano.docx por favor.\nObrigado!",
            ),
            msg(
                "b",
                Role::Assistant,
                "Combinado. Veja https://exemplo.com/doc e rode:\n```bash\nnpm run lint\n```",
            ),
            msg("c", Role::User, "Vou usar este:\n```bash\nnpm run build\n```"),
        ];
        let summary = "## Fatos e dados\n- Prazo: 15/03";
        let got = missing_details(&msgs, summary, 2000);
        assert!(got.iter().any(|g| g.contains("48.350,00")), "{got:?}");
        assert!(got
            .iter()
            .any(|g| g.contains("C:\\Projetos\\atlas\\plano.docx")));
        assert!(got.iter().any(|g| g.contains("https://exemplo.com/doc")));
        assert!(got.iter().any(|g| g.contains("npm run build")));
        assert!(!got.iter().any(|g| g.contains("Obrigado")));
        // The answers' code is the model's call.
        assert!(!got.iter().any(|g| g.contains("npm run lint")));
        // Everything present: nothing added.
        let full = "R$ 48.350,00, prazo 15/03, C:\\Projetos\\atlas\\plano.docx, \
                    https://exemplo.com/doc, npm run build";
        assert!(missing_details(&msgs, full, 2000).is_empty());
        // The budget is respected.
        assert!(missing_details(&msgs, "", 10).is_empty());
    }

    #[test]
    fn bare_file_names_count_and_echoed_input_is_cut() {
        let msgs = vec![msg(
            "a",
            Role::User,
            "A planilha se chama inventario-lumen.xlsx e quem cuida dela é o Rodrigo.",
        )];
        let got = missing_details(&msgs, "Responsável: Rodrigo", 2000);
        assert!(
            got.iter().any(|g| g.contains("inventario-lumen.xlsx")),
            "{got:?}"
        );
        assert!(missing_details(&msgs, "planilha inventario-lumen.xlsx", 2000).is_empty());
        // Abbreviations and decimals are not files.
        assert!(!is_file_name("Sr.Silva") && !is_file_name("3.5") && !is_file_name("Curitiba"));

        let echoed =
            "## Fatos e dados\n- Rodrigo\n\nMensagens a resumir:\n\nUsuário: Só para registro…";
        assert_eq!(clean_summary(echoed), "## Fatos e dados\n- Rodrigo");
        assert_eq!(clean_summary("  ok  "), "ok");
    }

    #[test]
    fn a_merge_that_drops_data_gets_it_back() {
        let old = "## Fatos e dados\n- Endereço: Rua das Acácias, 742\n\
                   - Responsável: Beatriz Okamoto\n- Planilha: inventario-lumen.xlsx\n\
                   ## Pedidos em aberto\n- Escolher o fornecedor de internet";
        let merged =
            "## Fatos e dados\n- Endereço: Rua das Acácias, 742\n## Pedidos em aberto\n- nenhum";
        let lost = lost_lines(old, merged, 2000);
        assert!(
            lost.iter().any(|l| l.contains("Beatriz Okamoto")),
            "{lost:?}"
        );
        assert!(lost.iter().any(|l| l.contains("inventario-lumen.xlsx")));
        assert!(!lost.iter().any(|l| l.contains("Acácias")));
        assert!(lost_lines(old, old, 2000).is_empty());
    }

    #[test]
    fn parts_split_at_message_boundaries() {
        let msgs = talk(10, 50);
        let one = transcript(&msgs[..1]).len();
        let parts = transcript_parts(&msgs, one * 3 + 10);
        assert_eq!(parts.len(), 4);
        assert!(parts.iter().all(|p| p.len() <= one * 3 + 10));
        assert!(parts[0].starts_with("Usuário: mensagem 0"));
        // A message larger than a part is split on whitespace.
        let big = vec![msg("g", Role::User, &"x ".repeat(5000))];
        assert!(transcript_parts(&big, 1000).len() >= 10);
    }

    #[test]
    fn summary_size_follows_the_window() {
        assert_eq!(summary_target(2048), 500);
        assert_eq!(summary_target(8192), 1228);
        assert_eq!(summary_target(131_072), 3000);
    }

    #[test]
    fn compact_requests_in_the_chat() {
        assert!(is_compact_request("compacte a conversa"));
        assert!(is_compact_request("Pode compactar o contexto?"));
        assert!(is_compact_request("compactar histórico"));
        assert!(!is_compact_request("o que é compactar o contexto?"));
        assert!(!is_compact_request("resuma a conversa"));
        assert!(!is_compact_request("compacte esta pasta em zip"));
    }

    /// A conversation of `n` messages of about `words` words each, stored.
    fn stored(n: usize, words: usize) -> (Store, String, Vec<Message>) {
        let store = Store::open_in_memory().unwrap();
        let c = store.create_conversation("c").unwrap();
        for i in 0..n {
            let role = if i % 2 == 0 {
                Role::User
            } else {
                Role::Assistant
            };
            store
                .add_message(
                    &c.id,
                    role,
                    &format!("mensagem {i} {}", "palavra ".repeat(words)),
                    MessageStatus::Complete,
                )
                .unwrap();
        }
        let msgs = store.list_messages(&c.id).unwrap();
        (store, c.id, msgs)
    }

    fn auto_compaction(store: &Store, id: &str, through: &Message, summary: &str) -> Compaction {
        store
            .add_compaction(
                id,
                MAIN_MEMBER,
                Some("llamacpp:pequeno/q4"),
                &through.id,
                2,
                summary,
                1000,
                estimate_tokens(summary),
                true,
            )
            .unwrap()
    }

    #[test]
    fn the_whole_history_goes_when_it_fits_the_model() {
        // 40 messages of ~100 tokens: about 4k tokens in all.
        let (store, id, msgs) = stored(40, 60);
        let total = tokens_of(&msgs);
        // A small local model compacted automatically.
        auto_compaction(&store, &id, &msgs[29], "Resumo do modelo pequeno.");
        // Claude (1M): the raw messages, the summary ignored.
        let big = history_room(795_600, 3000);
        let v = view(&store, &id, msgs.clone(), big, &|_| false);
        assert!(v.section.is_empty() && v.compaction.is_none());
        assert_eq!(v.recent.len(), 40);
        assert!(total <= big);
        // The small model (8k) does not fit them: summary + recent, within
        // its room.
        let small = history_room(4096, 300);
        assert!(total > small);
        let v = view(&store, &id, msgs.clone(), small, &|_| false);
        assert!(v.section.contains("Resumo do modelo pequeno"));
        assert_eq!(v.recent.len(), 10);
        assert!(estimate_tokens(&v.section) + tokens_of(&v.recent) <= small);
        // Back to Claude: the whole history again.
        let v = view(&store, &id, msgs, big, &|_| false);
        assert!(v.section.is_empty() && v.recent.len() == 40);
    }

    #[test]
    fn a_larger_model_gets_the_oldest_summary_that_fits() {
        let (store, id, msgs) = stored(60, 60);
        // Claude's compaction kept 40 messages whole; the small model's,
        // after it, keeps 6.
        auto_compaction(&store, &id, &msgs[19], "Resumo do Claude.");
        auto_compaction(
            &store,
            &id,
            &msgs[53],
            "Resumo do Claude.\nResumo do pequeno.",
        );
        let all = tokens_of(&msgs);
        let forty = tokens_of(&msgs[20..]);
        // A room between 40 messages and the whole history: Claude's
        // summary and its 40 messages, not the small model's 6.
        let room = forty + 400;
        assert!(all > room);
        let v = view(&store, &id, msgs.clone(), room, &|_| false);
        assert_eq!(v.recent.len(), 40);
        assert_eq!(v.section, prompt_section("Resumo do Claude."));
        // A tiny room: the newest, smallest view.
        let v = view(&store, &id, msgs, 10, &|_| false);
        assert_eq!(v.recent.len(), 6);
    }

    #[test]
    fn a_summary_the_person_asked_for_always_stands() {
        let (store, id, msgs) = stored(20, 10);
        store
            .add_compaction(
                &id,
                MAIN_MEMBER,
                None,
                &msgs[13].id,
                14,
                "Resumo pedido.",
                400,
                10,
                false,
            )
            .unwrap();
        let v = view(&store, &id, msgs.clone(), u32::MAX, &|_| false);
        assert!(v.section.contains("Resumo pedido"));
        assert_eq!(v.recent.len(), 6);
        // An automatic one after it does not bring the older messages back.
        auto_compaction(&store, &id, &msgs[15], "Resumo pedido. E mais.");
        let v = view(&store, &id, msgs, u32::MAX, &|_| false);
        assert!(v.section.contains("Resumo pedido"));
        assert!(v.recent.len() <= 6);
    }

    /// A summarizing model with a small window: records every request and
    /// answers with short notes.
    struct FakeModel {
        window: u32,
        calls: Mutex<Vec<(String, u32)>>,
    }

    impl Asker for FakeModel {
        fn ask<'a>(&'a self, system: &'a str, user: &'a str) -> BoxFuture<'a, Option<String>> {
            Box::pin(async move {
                let tokens = estimate_tokens(system) + estimate_tokens(user);
                if let Ok(mut c) = self.calls.lock() {
                    c.push((system.chars().take(20).collect(), tokens));
                }
                // A request larger than the window fails, as an engine
                // refuses it.
                if tokens > self.window {
                    return None;
                }
                let head: String = user.chars().take(120).collect();
                Some(format!("- anotado: {head}"))
            })
        }
    }

    #[tokio::test]
    async fn a_history_larger_than_the_summarizer_is_summarized_in_parts() {
        // ~60k tokens of conversation, a summarizer with a 4k window.
        let msgs = talk(300, 120);
        assert!(tokens_of(&msgs) > 40_000);
        let model = FakeModel {
            window: 4096,
            calls: Mutex::new(Vec::new()),
        };
        let cancel = CancellationToken::new();
        let summary = summarize(&model, None, &msgs, 4096, &|_| {}, &cancel)
            .await
            .unwrap();
        assert!(!summary.is_empty());
        let calls = model.calls.lock().unwrap().clone();
        // Many note calls, then the final summary, every one within the
        // summarizer's window.
        assert!(calls.len() > 10, "{}", calls.len());
        assert!(
            calls.iter().all(|(_, t)| *t <= 4096),
            "{:?}",
            calls.iter().map(|c| c.1).max()
        );
        assert!(calls.last().unwrap().0.starts_with("Você resume"));
        // A summary written by a larger model, merged by the small one: the
        // merge request fits too.
        let big_previous = "- fato antigo importante 123\n".repeat(1500);
        let model = FakeModel {
            window: 4096,
            calls: Mutex::new(Vec::new()),
        };
        let merged = summarize(
            &model,
            Some(&big_previous),
            &msgs[..4],
            4096,
            &|_| {},
            &cancel,
        )
        .await
        .unwrap();
        assert!(!merged.is_empty());
        let calls = model.calls.lock().unwrap().clone();
        assert!(calls.iter().all(|(_, t)| *t <= 4096));
        assert!(calls.iter().any(|(s, _)| s.starts_with("Você junta")));
    }

    #[test]
    fn a_large_model_does_not_settle_for_a_small_models_summary() {
        let (store, id, msgs) = stored(60, 60);
        // The small local model compacted through message 29.
        auto_compaction(&store, &id, &msgs[29], "Resumo do modelo pequeno.");
        let small_wrote = |c: &Compaction| c.model.as_deref() == Some("llamacpp:pequeno/q4");
        // Claude's room: more than the small summary and the 30 messages
        // after it, less than the whole history.
        let room = tokens_of(&msgs[30..]) + 400;
        assert!(tokens_of(&msgs) > room);
        // Only the small one fits: it is read, flagged so automatic
        // compaction writes one for this model.
        let v = view(&store, &id, msgs.clone(), room, &small_wrote);
        assert_eq!(v.section, prompt_section("Resumo do modelo pequeno."));
        assert!(v.undersized);
        // The same summary for a model of its own size: nothing to redo.
        let v = view(&store, &id, msgs.clone(), room, &|_| false);
        assert!(!v.undersized);
        // Claude's own summary (through 39) is preferred over the small
        // one, though the small one keeps more messages whole.
        store
            .add_compaction(
                &id,
                MAIN_MEMBER,
                Some("cloud:anthropic/claude-opus-5-5"),
                &msgs[39].id,
                40,
                "Resumo do Claude.",
                4000,
                10,
                true,
            )
            .unwrap();
        let v = view(&store, &id, msgs.clone(), room, &small_wrote);
        assert_eq!(v.section, prompt_section("Resumo do Claude."));
        assert_eq!(v.recent.len(), 20);
        assert!(!v.undersized);
        // The whole history fits: the messages, no summary at all.
        let v = view(&store, &id, msgs, u32::MAX, &small_wrote);
        assert!(v.section.is_empty() && v.recent.len() == 60 && !v.undersized);
    }

    #[test]
    fn a_failed_automatic_compaction_waits_before_trying_again() {
        let now = Instant::now();
        let (conv, model) = ("conv-backoff", "cloud:anthropic/claude-opus-5-5");
        assert!(!backing_off(conv, model, now));
        note_failure(conv, model, Some(now));
        assert!(backing_off(conv, model, now));
        assert!(backing_off(conv, model, now + RETRY_AFTER / 2));
        assert!(!backing_off(conv, model, now + RETRY_AFTER));
        // Another model of the conversation tries at once.
        assert!(!backing_off(conv, "llamacpp:qwen3/q4", now));
        note_failure(conv, model, None);
        assert!(!backing_off(conv, model, now));
    }

    /// A model that never answers.
    struct Silent;

    impl Asker for Silent {
        fn ask<'a>(&'a self, _: &'a str, _: &'a str) -> BoxFuture<'a, Option<String>> {
            Box::pin(async { None })
        }
    }

    #[tokio::test]
    async fn fragments_are_not_a_summary_when_the_model_never_answered() {
        // Too long for one call: the parts path, every call failing.
        let msgs = talk(300, 120);
        let cancel = CancellationToken::new();
        assert!(summarize(&Silent, None, &msgs, 4096, &|_| {}, &cancel)
            .await
            .is_none());
        // Short enough for one call: none either.
        assert!(
            summarize(&Silent, None, &msgs[..4], 131_072, &|_| {}, &cancel)
                .await
                .is_none()
        );
    }
}
