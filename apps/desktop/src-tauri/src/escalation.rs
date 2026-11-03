//! When the model on duty struggles (a wrong sum, a loop, "está errado"),
//! BURO offers a stronger one that fits this computer: one already installed
//! ("Responder de novo com…"), or the best one to install. With "instalar
//! sozinho" on and the agent on "Autorizar tudo", it does it without asking.

use crate::settings::{AgentPermissions, AppSettings};
use crate::state::AppState;
use buro_conversations::Message;
use buro_core::Capability;
use buro_recommendation::Rating;
use buro_runtime::ChatRole;
use serde_json::{json, Value};

/// Why the answer needs a stronger model, shown on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Struggle {
    WrongSum,
    Loop,
    UserSaysWrong,
}

impl Struggle {
    fn reason(self) -> &'static str {
        match self {
            Self::WrongSum => "Este modelo errou uma conta.",
            Self::Loop => "Este modelo ficou se repetindo.",
            Self::UserSaysWrong => "Você disse que a resposta não está certa.",
        }
    }
}

/// Feedback that opens the message ("Errou, 3847 × 29 não dá isso").
const WRONG_OPENINGS: &[&str] = &[
    "errou",
    "errado",
    "esta errad",
    "ta errad",
    "incorreto",
    "nao e isso",
    "nao e bem isso",
    "nao esta certo",
    "nao esta correto",
    "wrong",
];

/// Feedback aimed at the answer anywhere in the message ("acho que você
/// errou"), never a loose "errou" ("o goleiro errou o pênalti").
const WRONG_ANYWHERE: &[&str] = &[
    "voce errou",
    "voce esta errad",
    "voce ta errad",
    "resposta errada",
    "resposta esta errada",
    "resposta incorreta",
    "isso esta errad",
    "isso ta errad",
    "isso nao esta certo",
    "isso esta incorreto",
    "you are wrong",
    "you're wrong",
    "that's wrong",
    "thats wrong",
];

/// `needle`, found at byte `i` of `t`, is whole words there.
fn word_at(t: &str, i: usize, needle: &str) -> bool {
    let before = !t[..i].ends_with(|c: char| c.is_alphanumeric());
    let after = !t[i + needle.len()..].starts_with(|c: char| c.is_alphanumeric());
    // "errad" is a stem: "errado", "errada".
    before && (after || needle.ends_with("errad"))
}

fn has_phrase(t: &str, needle: &str) -> bool {
    t.match_indices(needle).any(|(i, _)| word_at(t, i, needle))
}

/// "Está errado", "você errou", "não é isso": the person says the answer
/// failed. Only right after an answer (`after_answer`): with nothing to
/// judge, "por que o goleiro errou?" is just a question.
pub fn says_wrong(text: &str, after_answer: bool) -> bool {
    if !after_answer {
        return false;
    }
    let t = buro_capability_router::normalize(text);
    if t.chars().count() > 160 {
        return false;
    }
    let opening = t.trim_start_matches(|c: char| !c.is_alphanumeric());
    WRONG_OPENINGS
        .iter()
        .any(|k| opening.starts_with(k) && word_at(opening, 0, k))
        || WRONG_ANYWHERE.iter().any(|k| has_phrase(&t, k))
}

/// Whether the message `user_id` comes right after an answer of the model
/// (notices, failed answers and commands do not count).
pub fn follows_answer(history: &[Message], user_id: &str) -> bool {
    history
        .iter()
        .take_while(|m| m.id != user_id)
        .filter_map(crate::commands::chat::prompt_content)
        .last()
        .is_some_and(|(role, _)| role == ChatRole::Assistant)
}

/// A stronger chat model for this computer than `current`: the best one
/// already installed, else the best to install. `None` when `current` is
/// already the strongest that fits.
pub async fn stronger_model(state: &AppState, current: &str, reasoning: bool) -> Option<Value> {
    let current_quality = {
        let reg = state.registry.read().ok()?;
        reg.match_install_ref(current)
            .map(|(m, _)| m.quality)
            .unwrap_or(0)
    };
    let cap = if reasoning {
        Capability::Reasoning
    } else {
        Capability::Chat
    };
    let view = crate::commands::models::recommendations_for(state, cap)
        .await
        .ok()?;
    let fits = |r: Rating| matches!(r, Rating::Excellent | Rating::Good | Rating::Compatible);
    let mut options: Vec<_> = view
        .top
        .into_iter()
        .chain(view.others)
        .filter(|e| {
            e.descriptor.quality >= current_quality.saturating_add(2)
                && fits(e.recommendation.rating)
                && e.recommendation
                    .install_ref
                    .as_deref()
                    .is_some_and(|r| r != current)
        })
        .collect();
    // Installed first (an answer in seconds), then quality, then fit.
    options.sort_by(|a, b| {
        b.recommendation
            .installed
            .cmp(&a.recommendation.installed)
            .then(b.descriptor.quality.cmp(&a.descriptor.quality))
            .then(b.recommendation.rating.cmp(&a.recommendation.rating))
    });
    let best = options.into_iter().next()?;
    Some(json!({
        "modelRef": best.recommendation.install_ref,
        "modelId": best.descriptor.id,
        "modelName": best.descriptor.name,
        "installed": best.recommendation.installed,
        "downloadSize": best.recommendation.download_size,
    }))
}

/// The notice meta for a struggle, or `None` when nothing stronger fits.
pub async fn offer(
    state: &AppState,
    settings: &AppSettings,
    current: &str,
    struggle: Struggle,
    retry: &str,
    reasoning: bool,
) -> Option<(String, Value)> {
    let mut meta = stronger_model(state, current, reasoning).await?;
    let auto = settings.auto_install && settings.agent_permissions == AgentPermissions::AllowAll;
    let name = meta["modelName"]
        .as_str()
        .unwrap_or("um modelo mais forte")
        .to_string();
    let installed = meta["installed"].as_bool().unwrap_or(false);
    meta["type"] = json!("escalate");
    meta["retry"] = json!(retry);
    meta["auto"] = json!(auto);
    let text = match (installed, auto) {
        (true, true) => format!("{} Vou responder de novo com o {name}, que é mais forte.", struggle.reason()),
        (true, false) => format!("{} O {name}, já instalado, é mais forte.", struggle.reason()),
        (false, true) => format!(
            "{} Vou instalar o {name}, que é mais forte e cabe neste computador, e responder de novo.",
            struggle.reason()
        ),
        (false, false) => format!(
            "{} O {name} é mais forte e cabe neste computador.",
            struggle.reason()
        ),
    };
    Some((text, meta))
}

#[cfg(test)]
mod tests {
    use super::*;

    use buro_conversations::{MessageStatus, Role};

    fn msg(id: &str, role: Role, status: MessageStatus) -> Message {
        Message {
            id: id.into(),
            conversation_id: "c".into(),
            role,
            content: "texto".into(),
            status,
            created_at: chrono::Utc::now(),
            execution: None,
            meta: None,
        }
    }

    #[test]
    fn the_person_saying_it_is_wrong() {
        assert!(says_wrong("Está errado, 3847 vezes 29 não dá isso", true));
        assert!(says_wrong("você errou", true));
        assert!(says_wrong("Errou!", true));
        assert!(says_wrong("não é isso", true));
        assert!(says_wrong("Acho que a resposta está errada", true));
        assert!(!says_wrong("qual é o certo?", true));
        assert!(!says_wrong(
            "conte uma história em que o herói errou o caminho",
            true
        ));
        assert!(!says_wrong(
            "Por que o goleiro errou o pênalti ontem?",
            true
        ));
        assert!(!says_wrong("Qual é o uso incorreto da crase?", true));
        assert!(!says_wrong("O que é incorreto nesta frase?", true));
        assert!(!says_wrong("errouxyz", true));
        // Nothing answered yet: nothing to be wrong.
        assert!(!says_wrong("você errou", false));
    }

    #[test]
    fn only_a_message_right_after_an_answer_judges_it() {
        let c = MessageStatus::Complete;
        let history = vec![
            msg("u1", Role::User, c),
            msg("a1", Role::Assistant, c),
            msg("n", Role::Notice, c),
            msg("u2", Role::User, c),
        ];
        assert!(follows_answer(&history, "u2"));
        assert!(!follows_answer(&history, "u1"));
        let failed = vec![
            msg("u1", Role::User, c),
            msg("a1", Role::Assistant, MessageStatus::Error),
            msg("u2", Role::User, c),
        ];
        assert!(!follows_answer(&failed, "u2"));
    }
}
