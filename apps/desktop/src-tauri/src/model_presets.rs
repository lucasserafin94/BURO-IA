//! "Ajustes" of each local model (Configurações → Modelos), like LM
//! Studio's per-model configuration: temperature, top-p/top-k/min-p,
//! repetition penalty, answer length, seed and the person's own system
//! instructions. Empty fields keep the engine and BURO defaults.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_runtime::Sampling;
use serde::{Deserialize, Serialize};
use tauri::State;

const KEY_PREFIX: &str = "model_preset:";
/// Longest instructions accepted (they go into every prompt).
pub const MAX_INSTRUCTIONS: usize = 4000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelPreset {
    pub temperature: Option<f32>,
    pub sampling: Sampling,
    /// Added to BURO's system prompt for this model.
    pub instructions: Option<String>,
}

impl ModelPreset {
    pub fn validate(&self) -> Result<(), String> {
        let within = |v: Option<f32>, lo: f32, hi: f32| {
            v.is_none_or(|x| x.is_finite() && (lo..=hi).contains(&x))
        };
        if !within(self.temperature, 0.0, 2.0) {
            return Err("A temperatura vai de 0 a 2.".into());
        }
        let s = &self.sampling;
        if !within(s.top_p, 0.0, 1.0) || !within(s.min_p, 0.0, 1.0) {
            return Err("Top-p e min-p vão de 0 a 1.".into());
        }
        if s.top_k.is_some_and(|k| k > 1000) {
            return Err("Top-k vai de 0 a 1000.".into());
        }
        if !within(s.repeat_penalty, 0.5, 2.0) {
            return Err("A penalidade de repetição vai de 0,5 a 2.".into());
        }
        if s.max_tokens.is_some_and(|n| n == 0 || n > 131_072) {
            return Err("O tamanho máximo da resposta vai de 1 a 131.072 tokens.".into());
        }
        if self
            .instructions
            .as_deref()
            .is_some_and(|t| t.chars().count() > MAX_INSTRUCTIONS)
        {
            return Err(format!(
                "As instruções podem ter até {MAX_INSTRUCTIONS} caracteres."
            ));
        }
        Ok(())
    }

    /// Whitespace-only instructions are none.
    fn cleaned(mut self) -> Self {
        self.instructions = self
            .instructions
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        self
    }
}

fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 200
        && !model.contains("..")
        && !model.chars().any(char::is_control)
}

/// The preset of `model` (empty when none was saved).
pub fn preset_for(state: &AppState, model: &str) -> ModelPreset {
    state
        .store()
        .ok()
        .and_then(|s| {
            s.get_setting::<ModelPreset>(&format!("{KEY_PREFIX}{model}"))
                .ok()
                .flatten()
        })
        .unwrap_or_default()
}

#[tauri::command]
pub fn get_model_preset(state: State<'_, AppState>, model: String) -> CmdResult<ModelPreset> {
    if !valid_model(&model) {
        return Err(CommandError::invalid("Modelo inválido."));
    }
    Ok(preset_for(&state, &model))
}

#[tauri::command]
pub fn set_model_preset(
    state: State<'_, AppState>,
    model: String,
    preset: ModelPreset,
) -> CmdResult<ModelPreset> {
    if !valid_model(&model) {
        return Err(CommandError::invalid("Modelo inválido."));
    }
    preset.validate().map_err(CommandError::invalid)?;
    let preset = preset.cleaned();
    state
        .store()?
        .set_setting(&format!("{KEY_PREFIX}{model}"), &preset)?;
    Ok(preset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_of_range_settings_are_refused() {
        assert!(ModelPreset::default().validate().is_ok());
        let ok = ModelPreset {
            temperature: Some(0.2),
            sampling: Sampling {
                top_p: Some(0.9),
                top_k: Some(40),
                repeat_penalty: Some(1.1),
                max_tokens: Some(512),
                ..Sampling::default()
            },
            instructions: Some("Responda sempre em tópicos.".into()),
        };
        assert!(ok.validate().is_ok());
        for bad in [
            ModelPreset {
                temperature: Some(3.0),
                ..ModelPreset::default()
            },
            ModelPreset {
                temperature: Some(f32::NAN),
                ..ModelPreset::default()
            },
            ModelPreset {
                sampling: Sampling {
                    top_p: Some(1.5),
                    ..Sampling::default()
                },
                ..ModelPreset::default()
            },
            ModelPreset {
                sampling: Sampling {
                    max_tokens: Some(0),
                    ..Sampling::default()
                },
                ..ModelPreset::default()
            },
            ModelPreset {
                instructions: Some("x".repeat(MAX_INSTRUCTIONS + 1)),
                ..ModelPreset::default()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        assert!(
            !valid_model("../x") && !valid_model("") && valid_model("llamacpp:qwen3-8b/q4_k_m")
        );
        let blank = ModelPreset {
            instructions: Some("  ".into()),
            ..ModelPreset::default()
        };
        assert_eq!(blank.cleaned().instructions, None);
    }
}
