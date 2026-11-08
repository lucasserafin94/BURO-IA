//! Long-term memory: facts the user explicitly asks BURO to keep ("lembre
//! que…"). Stored locally, shown in Settings, given to every model as
//! context. Nothing is memorized without an explicit request.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_conversations::{is_degenerate_memory, memory_problem, Memory};
use tauri::State;

/// Most characters of memory given to a model.
const PROMPT_BUDGET_CHARS: usize = 4000;
/// Longest single memory: a fact, not a document. A pasted book used to be
/// stored whole and push every other memory out of the prompt.
pub const MAX_MEMORY_CHARS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryCommand {
    Remember(String),
    Forget(String),
}

const REMEMBER: &[&str] = &[
    "lembre-se de que ",
    "lembre-se que ",
    "lembre de que ",
    "lembre que ",
    "lembra que ",
    "guarde que ",
    "guarde na memória que ",
    "guarde na memoria que ",
    "memorize que ",
    "anote que ",
    "grave que ",
    "não esqueça que ",
    "nao esqueca que ",
    "remember that ",
];
const FORGET: &[&str] = &[
    "esqueça o que eu disse sobre ",
    "esqueca o que eu disse sobre ",
    "esqueça que ",
    "esqueca que ",
    "forget that ",
];

/// Recognizes an explicit memory request at the start of the message.
pub fn parse(text: &str) -> Option<MemoryCommand> {
    let original = text.trim();
    let lower = original.to_lowercase();
    // Allow "BURO, lembre que…".
    let (lower, skip) = match lower.strip_prefix("buro") {
        Some(rest) => {
            let rest_trim = rest.trim_start_matches([',', ' ', ':']);
            (
                rest_trim.to_string(),
                lower.chars().count() - rest_trim.chars().count(),
            )
        }
        None => (lower.clone(), 0),
    };
    let take = |prefix: &str| -> Option<String> {
        if !lower.starts_with(prefix) {
            return None;
        }
        let n = skip + prefix.chars().count();
        let rest: String = original.chars().skip(n).collect();
        let rest = rest.trim().trim_end_matches(['.', '!']).trim();
        // Too long for a fact: the model gets the message as a normal one.
        if rest.is_empty() || rest.chars().count() > MAX_MEMORY_CHARS {
            return None;
        }
        let mut c = rest.chars();
        let first = c.next()?;
        Some(first.to_uppercase().chain(c).collect())
    };
    REMEMBER
        .iter()
        .find_map(|p| take(p))
        .map(MemoryCommand::Remember)
        .or_else(|| {
            FORGET
                .iter()
                .find_map(|p| take(p))
                .map(MemoryCommand::Forget)
        })
}

/// Memory block for system prompts; empty when there is none.
pub fn prompt_section(state: &AppState) -> String {
    let Ok(items) = state.store().and_then(|s| Ok(s.list_memories()?)) else {
        return String::new();
    };
    section_for(&items)
}

/// The prompt block for these memories (oldest first).
fn section_for(items: &[Memory]) -> String {
    if items.is_empty() {
        return String::new();
    }
    // Newest first until the budget is used, then back in chronological order.
    let mut used = 0;
    let mut picked: Vec<&str> = Vec::new();
    for m in items.iter().rev() {
        // Junk saved before the checks ("xxxx…") never reaches the model.
        if is_degenerate_memory(&m.content) {
            continue;
        }
        // One oversized memory (saved before the limit) must not hide the rest.
        if used + m.content.len() + 3 > PROMPT_BUDGET_CHARS {
            continue;
        }
        used += m.content.len() + 3;
        picked.push(&m.content);
    }
    if picked.is_empty() {
        return String::new();
    }
    picked.reverse();
    format!(
        "\n\nMemória de longo prazo (fatos que o usuário pediu para você lembrar; use quando \
         for relevante, sem recitar a lista):\n- {}",
        picked.join("\n- ")
    )
}

#[tauri::command]
pub fn list_memories(state: State<'_, AppState>) -> CmdResult<Vec<Memory>> {
    Ok(state.store()?.list_memories()?)
}

#[tauri::command]
pub fn add_memory(state: State<'_, AppState>, content: String) -> CmdResult<Memory> {
    if let Some(problem) = memory_problem(&content) {
        return Err(CommandError::invalid(problem));
    }
    let store = state.store()?;
    let m = store.add_memory(content.trim(), None)?;
    let _ = store.audit("user", "memory.add", None, "allowed", None);
    Ok(m)
}

#[tauri::command]
pub fn delete_memory(state: State<'_, AppState>, id: String) -> CmdResult<bool> {
    let store = state.store()?;
    let removed = store.delete_memory(&id)?;
    let _ = store.audit("user", "memory.delete", None, "allowed", None);
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_document_is_not_a_memory() {
        let long = format!("lembre que {}", "a".repeat(MAX_MEMORY_CHARS + 1));
        assert_eq!(parse(&long), None);
        let fits = format!("lembre que {}", "a".repeat(MAX_MEMORY_CHARS));
        assert!(matches!(parse(&fits), Some(MemoryCommand::Remember(_))));
    }

    #[test]
    fn junk_saved_earlier_never_reaches_the_prompt() {
        let mem = |content: &str| Memory {
            id: content.chars().take(8).collect(),
            content: content.to_string(),
            source_conversation_id: None,
            created_at: chrono::Utc::now(),
        };
        let s = section_for(&[mem(&"x".repeat(600)), mem("Meu nome é Lucas")]);
        assert!(s.contains("- Meu nome é Lucas"), "{s}");
        assert!(!s.contains("xxxx"));
        assert_eq!(section_for(&[mem(&"x".repeat(600))]), "");
        assert_eq!(section_for(&[]), "");
    }

    #[test]
    fn junk_is_refused_with_a_portuguese_reason() {
        let why = memory_problem(&"x".repeat(400)).unwrap_or_default();
        assert!(why.contains("não parece um fato"), "{why}");
        assert!(memory_problem("").is_some_and(|w| w.contains("Escreva")));
        assert!(memory_problem(&"Moro em Curitiba. ".repeat(40))
            .is_some_and(|w| w.contains("caracteres")));
        assert_eq!(memory_problem("Meu nome é Lucas"), None);
        // Typed in the chat, it is still a request to remember (the turn
        // then explains why it was not kept).
        assert!(matches!(
            parse("lembre que xxxxxxxxxxxxxxxxxxxxxxxx"),
            Some(MemoryCommand::Remember(_))
        ));
    }

    #[test]
    fn recognizes_explicit_requests_only() {
        assert_eq!(
            parse("Lembre que meu nome é Lucas."),
            Some(MemoryCommand::Remember("Meu nome é Lucas".into()))
        );
        assert_eq!(
            parse("BURO, lembre-se de que eu uso Windows 11"),
            Some(MemoryCommand::Remember("Eu uso Windows 11".into()))
        );
        assert_eq!(
            parse("esqueça que eu moro em Curitiba"),
            Some(MemoryCommand::Forget("Eu moro em Curitiba".into()))
        );
        assert_eq!(parse("você lembra que dia é hoje?"), None);
        assert_eq!(parse("lembre que "), None);
        assert_eq!(parse("oi"), None);
    }
}
