//! When the model on duty struggles (a wrong sum, a loop, "está errado"),
//! BURO offers a stronger one that fits this computer: one already installed
//! ("Responder de novo com…"), or the best one to install. With "instalar
//! sozinho" on and the agent on "Autorizar tudo", it does it without asking.

use crate::settings::{AgentPermissions, AppSettings};
use crate::state::AppState;
use buro_core::Capability;
use buro_recommendation::Rating;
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

/// "Está errado", "errou", "não é isso": the person says the answer failed.
pub fn says_wrong(text: &str) -> bool {
    let t = buro_capability_router::normalize(text);
    if t.chars().count() > 160 {
        return false;
    }
    [
        "esta errad",
        "ta errad",
        "resposta errada",
        "voce errou",
        "errou",
        "nao e isso",
        "nao esta certo",
        "nao esta correto",
        "isso nao esta certo",
        "incorreto",
        "you are wrong",
        "that's wrong",
        "thats wrong",
    ]
    .iter()
    .any(|k| t.contains(k))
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

    #[test]
    fn the_person_saying_it_is_wrong() {
        assert!(says_wrong("Está errado, 3847 vezes 29 não dá isso"));
        assert!(says_wrong("você errou"));
        assert!(says_wrong("não é isso"));
        assert!(!says_wrong("qual é o certo?"));
        assert!(!says_wrong(
            &"conte uma história em que o herói errou o caminho ".repeat(5)
        ));
    }
}
