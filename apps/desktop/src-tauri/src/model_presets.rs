//! "Ajustes" of each local model (Configurações → Modelos), like LM
//! Studio's per-model configuration: temperature, top-p/top-k/min-p,
//! repetition penalty, answer length, seed and the person's own system
//! instructions, plus how the model is loaded (context, GPU layers, KV
//! cache, flash attention, chat template). Empty fields keep the engine and
//! BURO defaults; the memory connector plans around the load settings.

use crate::error::{CmdResult, CommandError};
use crate::settings::AppSettings;
use crate::state::AppState;
use buro_llama::{builtin_chat_template, LoadOverrides, ALL_GPU_LAYERS, BUILTIN_CHAT_TEMPLATES};
use buro_runtime::{KvCacheType, RuntimeAdapter, Sampling};
use serde::{Deserialize, Serialize};
use tauri::State;

const KEY_PREFIX: &str = "model_preset:";
/// Longest instructions accepted (they go into every prompt).
pub const MAX_INSTRUCTIONS: usize = 4000;
/// Context lengths accepted for a load override (then clamped to the
/// model's maximum).
pub const LOAD_CONTEXT_RANGE: std::ops::RangeInclusive<u32> = 2048..=1_048_576;

/// "Todas" in the GPU layers field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AllLayers {
    #[serde(rename = "all")]
    All,
}

/// GPU layers chosen for a model: a number or `"all"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum GpuLayers {
    Count(u32),
    All(AllLayers),
}

/// KV cache types offered in the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KvCacheChoice {
    #[serde(rename = "f16")]
    F16,
    #[serde(rename = "q8_0")]
    Q8_0,
}

/// How a model is loaded (`None` = automatic, BURO's memory plan).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LoadSettings {
    /// Context window in tokens, clamped to the model's maximum.
    pub context_length: Option<u32>,
    pub gpu_layers: Option<GpuLayers>,
    pub kv_cache: Option<KvCacheChoice>,
    pub flash_attention: Option<bool>,
    /// One of [`BUILTIN_CHAT_TEMPLATES`]; `None` = the GGUF's template.
    pub chat_template: Option<String>,
}

impl LoadSettings {
    pub fn validate(&self) -> Result<(), String> {
        if self
            .context_length
            .is_some_and(|c| !LOAD_CONTEXT_RANGE.contains(&c))
        {
            return Err("O contexto vai de 2.048 a 1.048.576 tokens.".into());
        }
        if matches!(self.gpu_layers, Some(GpuLayers::Count(n)) if n > ALL_GPU_LAYERS) {
            return Err(format!(
                "As camadas na placa de vídeo vão de 0 a {ALL_GPU_LAYERS}."
            ));
        }
        if self
            .chat_template
            .as_deref()
            .is_some_and(|t| builtin_chat_template(t).is_none())
        {
            return Err("Modelo de conversa desconhecido.".into());
        }
        // llama.cpp refuses a quantized V cache without flash attention.
        if self.kv_cache == Some(KvCacheChoice::Q8_0) && self.flash_attention == Some(false) {
            return Err("A memória do contexto em 8 bits precisa do flash attention.".into());
        }
        Ok(())
    }

    /// `-ngl` asked for (`None` = automatic).
    pub fn gpu_layer_count(&self) -> Option<u32> {
        self.gpu_layers.map(|g| match g {
            GpuLayers::Count(n) => n,
            GpuLayers::All(_) => ALL_GPU_LAYERS,
        })
    }

    pub fn forced_cache(&self) -> Option<KvCacheType> {
        self.kv_cache.map(|c| match c {
            KvCacheChoice::F16 => KvCacheType::F16,
            KvCacheChoice::Q8_0 => KvCacheType::Q8_0,
        })
    }

    /// The cache type the memory plan must use: the person's, else f16 when
    /// flash attention is forced off (llama.cpp only quantizes the cache
    /// with it), else `None` (the plan chooses).
    pub fn planned_cache(&self) -> Option<KvCacheType> {
        self.forced_cache()
            .or_else(|| (self.flash_attention == Some(false)).then_some(KvCacheType::F16))
    }

    /// What the engine needs to start the model this way.
    pub fn engine_overrides(&self) -> LoadOverrides {
        LoadOverrides {
            flash_attention: self.flash_attention,
            chat_template: self
                .chat_template
                .as_deref()
                .and_then(builtin_chat_template),
            gpu_layers: self.gpu_layer_count(),
            kv_cache: self.forced_cache(),
        }
    }

    /// Whether a setting changes how much memory the model takes.
    pub fn affects_memory(&self) -> bool {
        self.context_length.is_some()
            || self.gpu_layers.is_some()
            || self.kv_cache.is_some()
            // Off keeps the cache in f16 (twice the 8-bit size).
            || self.flash_attention == Some(false)
    }

    /// The context window: the override clamped to the model's maximum,
    /// else `automatic` (the app-wide setting).
    pub fn context(&self, automatic: u32, model_max: Option<u32>) -> u32 {
        match self.context_length {
            Some(c) => {
                let c = c.max(*LOAD_CONTEXT_RANGE.start());
                model_max.map_or(c, |m| c.min(m.max(*LOAD_CONTEXT_RANGE.start())))
            }
            None => automatic,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelPreset {
    pub temperature: Option<f32>,
    pub sampling: Sampling,
    /// Added to BURO's system prompt for this model.
    pub instructions: Option<String>,
    /// How the model is loaded ("Carregamento").
    pub load: LoadSettings,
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
        self.load.validate()
    }

    /// Whitespace-only instructions are none; the context fits the model.
    fn cleaned(mut self, model_max: Option<u32>) -> Self {
        self.instructions = self
            .instructions
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        if let (Some(c), Some(max)) = (self.load.context_length, model_max) {
            self.load.context_length = Some(c.min(max.max(*LOAD_CONTEXT_RANGE.start())));
        }
        self
    }
}

/// Whether saving `new` over `old` changes how the model is loaded, so a
/// server running it must load it again (the engine compares the launch
/// settings on the next request).
pub fn load_changed(old: &ModelPreset, new: &ModelPreset) -> bool {
    old.load != new.load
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

/// Context window for `model`: its load override (clamped to the model's
/// maximum); else, for a cloud model, the most the model takes (the
/// app-wide setting is for the models on this computer); else the app-wide
/// setting ("Automático": BURO's pick for this model, see
/// [`crate::context_auto`]).
pub fn context_for(state: &AppState, settings: &AppSettings, model: &str) -> u32 {
    let max = state.model_max_context(model);
    let load = preset_for(state, model).load;
    let automatic = if buro_runtime::is_cloud_ref(model) {
        crate::context_auto::cloud_context(state, model, max)
    } else if settings.context_auto() {
        crate::context_auto::auto_context(state, settings, model, max, &load)
    } else {
        crate::commands::chat::effective_context(settings, max)
    };
    load.context(automatic, max)
}

/// Gives the engine the person's load settings for `model`.
pub fn sync_engine(state: &AppState, model: &str, load: &LoadSettings) {
    state.llamacpp.set_overrides(model, load.engine_overrides());
}

/// At launch: the engine learns every saved load setting, so a model with
/// a built-in template is not offered tools before its first answer.
pub async fn sync_all(state: &AppState) {
    if !state.llamacpp.runtime_installed() {
        return;
    }
    let Ok(models) = state.llamacpp.list_models().await else {
        return;
    };
    for m in models {
        let preset = preset_for(state, &m.name);
        sync_engine(state, &m.name, &preset.load);
    }
}

/// What the "Carregamento" form needs for a model.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelLoadInfo {
    /// Largest context the model takes, when known.
    pub max_context: Option<u32>,
    /// Layers of the model (GPU layers field), when known.
    pub layers: Option<u32>,
    /// Built-in templates that can replace the GGUF's.
    pub templates: Vec<String>,
    /// The saved load settings likely do not fit the memory free now.
    pub warning: Option<String>,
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
    let preset = preset.cleaned(state.model_max_context(&model));
    let old = preset_for(&state, &model);
    state
        .store()?
        .set_setting(&format!("{KEY_PREFIX}{model}"), &preset)?;
    // A running server with other settings reloads on its next request.
    sync_engine(&state, &model, &preset.load);
    if load_changed(&old, &preset) {
        tracing::info!(%model, "model load settings changed");
    }
    Ok(preset)
}

#[tauri::command]
pub async fn get_model_load_info(
    state: State<'_, AppState>,
    model: String,
) -> CmdResult<ModelLoadInfo> {
    if !valid_model(&model) {
        return Err(CommandError::invalid("Modelo inválido."));
    }
    let layers = state.llamacpp.layer_count(&model).await.ok().flatten();
    Ok(ModelLoadInfo {
        max_context: state.model_max_context(&model),
        layers,
        templates: BUILTIN_CHAT_TEMPLATES
            .iter()
            .map(|t| (*t).to_string())
            .collect(),
        warning: crate::memory::load_warning(&state, &model).await,
    })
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
            load: LoadSettings::default(),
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
        assert_eq!(blank.cleaned(None).instructions, None);
    }

    fn with_load(load: LoadSettings) -> ModelPreset {
        ModelPreset {
            load,
            ..ModelPreset::default()
        }
    }

    #[test]
    fn load_settings_are_validated() {
        let ok = LoadSettings {
            context_length: Some(32_768),
            gpu_layers: Some(GpuLayers::Count(20)),
            kv_cache: Some(KvCacheChoice::Q8_0),
            flash_attention: Some(true),
            chat_template: Some("chatml".into()),
        };
        assert!(with_load(ok).validate().is_ok());
        let f16_off = LoadSettings {
            kv_cache: Some(KvCacheChoice::F16),
            flash_attention: Some(false),
            ..LoadSettings::default()
        };
        assert!(with_load(f16_off).validate().is_ok());
        for bad in [
            LoadSettings {
                context_length: Some(100),
                ..LoadSettings::default()
            },
            LoadSettings {
                context_length: Some(4_000_000),
                ..LoadSettings::default()
            },
            LoadSettings {
                gpu_layers: Some(GpuLayers::Count(5000)),
                ..LoadSettings::default()
            },
            // Only built-in names: never a path or template text.
            LoadSettings {
                chat_template: Some("C:\\modelos\\t.jinja".into()),
                ..LoadSettings::default()
            },
            LoadSettings {
                chat_template: Some("{{ messages }}".into()),
                ..LoadSettings::default()
            },
            // llama.cpp would refuse to start: the 8-bit cache needs flash.
            LoadSettings {
                kv_cache: Some(KvCacheChoice::Q8_0),
                flash_attention: Some(false),
                ..LoadSettings::default()
            },
        ] {
            assert!(with_load(bad.clone()).validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_context_override_is_clamped_to_the_model() {
        let auto = LoadSettings::default();
        assert_eq!(auto.context(8192, Some(32_768)), 8192);
        let big = LoadSettings {
            context_length: Some(262_144),
            ..LoadSettings::default()
        };
        assert_eq!(big.context(8192, Some(32_768)), 32_768);
        assert_eq!(big.context(8192, None), 262_144);
        // Saved already clamped.
        assert_eq!(
            with_load(big).cleaned(Some(40_960)).load.context_length,
            Some(40_960)
        );
    }

    #[test]
    fn load_settings_become_engine_overrides() {
        let all = LoadSettings {
            gpu_layers: Some(GpuLayers::All(AllLayers::All)),
            kv_cache: Some(KvCacheChoice::F16),
            flash_attention: Some(true),
            chat_template: Some("llama3".into()),
            ..LoadSettings::default()
        };
        let o = all.engine_overrides();
        assert_eq!(o.gpu_layers, Some(ALL_GPU_LAYERS));
        assert_eq!(o.kv_cache, Some(KvCacheType::F16));
        assert_eq!(o.flash_attention, Some(true));
        assert_eq!(o.chat_template, Some("llama3"));
        assert!(all.affects_memory());
        assert_eq!(
            LoadSettings::default().engine_overrides(),
            LoadOverrides::default()
        );
        let flash_on = LoadSettings {
            flash_attention: Some(true),
            ..LoadSettings::default()
        };
        assert!(!flash_on.affects_memory());
        assert_eq!(flash_on.planned_cache(), None);
        // Flash off: the plan may not pick the 8-bit cache by itself.
        let flash_off = LoadSettings {
            flash_attention: Some(false),
            ..LoadSettings::default()
        };
        assert!(flash_off.affects_memory());
        assert_eq!(flash_off.planned_cache(), Some(KvCacheType::F16));
        assert_eq!(all.planned_cache(), Some(KvCacheType::F16));
    }

    #[test]
    fn the_json_shape_matches_the_interface() {
        let json = serde_json::json!({
            "temperature": null,
            "sampling": {},
            "instructions": null,
            "load": {
                "contextLength": 16384,
                "gpuLayers": "all",
                "kvCache": "q8_0",
                "flashAttention": null,
                "chatTemplate": null
            }
        });
        let p: ModelPreset = serde_json::from_value(json).expect("preset");
        assert_eq!(p.load.gpu_layers, Some(GpuLayers::All(AllLayers::All)));
        assert_eq!(p.load.kv_cache, Some(KvCacheChoice::Q8_0));
        let n: LoadSettings =
            serde_json::from_value(serde_json::json!({ "gpuLayers": 12 })).expect("layers");
        assert_eq!(n.gpu_layers, Some(GpuLayers::Count(12)));
        assert_eq!(
            serde_json::to_value(GpuLayers::All(AllLayers::All)).expect("json"),
            serde_json::json!("all")
        );
        // Presets saved before the load settings still read.
        let old: ModelPreset =
            serde_json::from_value(serde_json::json!({ "temperature": 0.5 })).expect("old");
        assert_eq!(old.load, LoadSettings::default());
    }

    #[test]
    fn only_a_load_change_reloads_the_model() {
        let base = ModelPreset::default();
        let warmer = ModelPreset {
            temperature: Some(1.0),
            ..ModelPreset::default()
        };
        assert!(!load_changed(&base, &warmer));
        let flash = with_load(LoadSettings {
            flash_attention: Some(false),
            ..LoadSettings::default()
        });
        assert!(load_changed(&base, &flash));
        assert!(load_changed(&flash, &base));
        assert!(!load_changed(&flash, &flash.clone()));
    }
}
