//! Controls under the message box: reasoning effort (or thinking on/off)
//! and fast mode, per conversation and per model.
//!
//! A control appears only when the model supports it: cloud models from
//! their card (provider metadata), local models from their GGUF chat
//! template (`enable_thinking` or `reasoning_effort`). The choice is saved
//! per conversation as a list of models, so a conversation with a team of
//! models (F13) keeps one entry per model; today there is one.

use crate::error::{CmdResult, CommandError};
use crate::settings::AppSettings;
use crate::state::AppState;
use buro_core::{Capability, RuntimeKind};
use buro_runtime::{
    effort_from_template, is_cloud_ref, parse_cloud_ref, CloudProvider, Effort, EffortControl,
    ModelControlSpec,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// What the person chose for one model in one conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelChoice {
    pub model: String,
    pub effort: Option<Effort>,
    #[serde(default)]
    pub fast: bool,
}

/// All choices of a conversation, one per model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConversationControls {
    pub models: Vec<ModelChoice>,
}

pub(crate) fn key(conversation_id: &str) -> String {
    format!("model_controls:{conversation_id}")
}

pub fn load(state: &AppState, conversation_id: &str) -> ConversationControls {
    state
        .store()
        .ok()
        .and_then(|s| s.get_setting(&key(conversation_id)).ok().flatten())
        .unwrap_or_default()
}

/// Local models' controls, read once per model from the GGUF template.
fn local_cache() -> &'static Mutex<HashMap<String, Option<EffortControl>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<EffortControl>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The chat template of an installed local model (largest `.gguf` that is
/// not a vision projector).
fn local_template(state: &AppState, model: &str) -> Option<String> {
    let dir = state.llamacpp.model_dir(model).ok()?;
    let file = std::fs::read_dir(&dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            n.ends_with(".gguf") && !n.contains("mmproj")
        })
        .max_by_key(|e| e.metadata().map(|m| m.len()).unwrap_or(0))?;
    buro_llama::gguf::read_metadata(&file.path())
        .ok()?
        .get("tokenizer.chat_template")?
        .as_str()
        .map(String::from)
}

async fn local_effort(state: &AppState, model: &str) -> Option<EffortControl> {
    if let Some(c) = local_cache().lock().ok()?.get(model) {
        return c.clone();
    }
    let template = tokio::task::block_in_place(|| local_template(state, model));
    let control = template.as_deref().and_then(effort_from_template);
    if let Ok(mut c) = local_cache().lock() {
        c.insert(model.to_string(), control.clone());
    }
    control
}

/// Fast mode exists on OpenRouter (fastest provider) and on the Claude
/// models with a paid fast mode.
fn fast_mode(model: &str, card: Option<&buro_runtime::CloudModelCard>) -> bool {
    match parse_cloud_ref(model) {
        Some((CloudProvider::OpenRouter, _)) => true,
        Some((CloudProvider::Anthropic, _)) => card.is_some_and(|c| c.fast_mode),
        _ => false,
    }
}

/// What can be set for a model.
pub async fn spec_for(state: &AppState, model: &str) -> ModelControlSpec {
    if is_cloud_ref(model) {
        let card = state.cloud.card(model);
        return ModelControlSpec {
            effort: card.as_ref().and_then(|c| c.effort.clone()),
            fast: fast_mode(model, card.as_ref()),
        };
    }
    ModelControlSpec {
        effort: local_effort(state, model).await,
        fast: false,
    }
}

/// The saved choice for a model in a conversation, dropped when the model
/// no longer accepts it.
pub async fn choice_for(
    state: &AppState,
    conversation_id: &str,
    model: &str,
) -> Option<ModelChoice> {
    let mut c = load(state, conversation_id)
        .models
        .into_iter()
        .find(|m| m.model == model)?;
    let spec = spec_for(state, model).await;
    if !c
        .effort
        .is_some_and(|e| spec.effort.as_ref().is_some_and(|s| s.accepts(e)))
    {
        c.effort = None;
    }
    c.fast &= spec.fast;
    Some(c)
}

/// Same lookup for code that cannot await (the cloud adapter builder):
/// cloud specs come from the cached card.
pub fn cloud_choice(state: &AppState, conversation_id: &str, model: &str) -> Option<ModelChoice> {
    let mut c = load(state, conversation_id)
        .models
        .into_iter()
        .find(|m| m.model == model)?;
    let card = state.cloud.card(model);
    let accepts = |e: Effort| {
        card.as_ref()
            .and_then(|c| c.effort.as_ref())
            .is_some_and(|s| s.accepts(e))
    };
    if !c.effort.is_some_and(accepts) {
        c.effort = None;
    }
    c.fast &= fast_mode(model, card.as_ref());
    Some(c)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelControlsEntry {
    /// The model these controls apply to (the one "Automático" would use
    /// when nothing was picked).
    pub model: String,
    pub display_name: String,
    pub cloud: bool,
    pub spec: ModelControlSpec,
    pub effort: Option<Effort>,
    pub fast: bool,
}

/// One entry per model of the conversation (one today).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelControlsView {
    pub models: Vec<ModelControlsEntry>,
}

fn display_name(state: &AppState, model: &str) -> String {
    if let Some(c) = state.cloud.card(model) {
        return c.display_name().to_string();
    }
    state
        .registry
        .read()
        .ok()
        .and_then(|r| r.match_install_ref(model).map(|(m, _)| m.name.clone()))
        .unwrap_or_else(|| model.to_string())
}

/// The model a message would use now (same rules as sending).
async fn resolve(state: &AppState, settings: &AppSettings, model: Option<&str>) -> Option<String> {
    let mut installed = state.installed_models().await;
    installed.extend(crate::cloud::chat_candidates(state, settings, model));
    crate::commands::chat::resolve_model(state, Capability::Chat, settings, model, &installed)
        .filter(|m| matches!(m.runtime, RuntimeKind::LlamaCpp | RuntimeKind::Cloud))
        .map(|m| m.model.name)
}

pub async fn view(
    state: &AppState,
    conversation_id: Option<&str>,
    model: Option<&str>,
) -> CmdResult<ModelControlsView> {
    let settings = state.settings()?;
    // A conversation with a team (Guru) and no model picked by hand: one
    // row per chat model of the team.
    let team: Vec<String> = match (conversation_id, model) {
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
    let models = if team.is_empty() {
        match resolve(state, &settings, model).await {
            Some(m) => vec![m],
            None => Vec::new(),
        }
    } else {
        team
    };
    let mut entries = Vec::with_capacity(models.len());
    for model in models {
        let spec = spec_for(state, &model).await;
        let choice = match conversation_id {
            Some(c) => choice_for(state, c, &model).await,
            None => None,
        };
        entries.push(ModelControlsEntry {
            display_name: display_name(state, &model),
            cloud: is_cloud_ref(&model),
            effort: choice.as_ref().and_then(|c| c.effort),
            fast: choice.is_some_and(|c| c.fast),
            spec,
            model,
        });
    }
    Ok(ModelControlsView { models: entries })
}

#[tauri::command]
pub async fn get_model_controls(
    state: tauri::State<'_, AppState>,
    conversation_id: Option<String>,
    model: Option<String>,
) -> CmdResult<ModelControlsView> {
    view(&state, conversation_id.as_deref(), model.as_deref()).await
}

/// Saves the choice for one model of a conversation. `effort: None` goes
/// back to the model's default.
pub async fn set(state: &AppState, conversation_id: &str, choice: ModelChoice) -> CmdResult<()> {
    state.store()?.get_conversation(conversation_id)?;
    let spec = spec_for(state, &choice.model).await;
    if let Some(e) = choice.effort {
        if !spec.effort.as_ref().is_some_and(|s| s.accepts(e)) {
            return Err(CommandError::invalid(
                "Este modelo não aceita esse nível de esforço.",
            ));
        }
    }
    if choice.fast && !spec.fast {
        return Err(CommandError::invalid("Este modelo não tem modo rápido."));
    }
    let mut all = load(state, conversation_id);
    all.models.retain(|m| m.model != choice.model);
    if choice.effort.is_some() || choice.fast {
        all.models.push(choice);
    }
    state.store()?.set_setting(&key(conversation_id), &all)?;
    Ok(())
}

#[tauri::command]
pub async fn set_model_controls(
    state: tauri::State<'_, AppState>,
    conversation_id: String,
    model: String,
    effort: Option<Effort>,
    fast: Option<bool>,
) -> CmdResult<ModelControlsView> {
    set(
        &state,
        &conversation_id,
        ModelChoice {
            model: model.clone(),
            effort,
            fast: fast.unwrap_or(false),
        },
    )
    .await?;
    view(&state, Some(&conversation_id), Some(&model)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_shape_is_a_list_of_models() {
        let c = ConversationControls {
            models: vec![ModelChoice {
                model: "cloud:openrouter/z-ai/glm-5.3".into(),
                effort: Some(Effort::High),
                fast: true,
            }],
        };
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"models":[{"model":"cloud:openrouter/z-ai/glm-5.3","effort":"high","fast":true}]})
        );
        let back: ConversationControls = serde_json::from_str("{}").unwrap();
        assert!(back.models.is_empty());
    }
}
