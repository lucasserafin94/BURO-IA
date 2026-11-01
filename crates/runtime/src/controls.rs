//! Per-model controls shown under the message box: reasoning effort (or
//! thinking on/off) and, where the provider has it, a fast mode. A control
//! exists only when the model really supports it; the levels come from the
//! provider's own metadata or the model's chat template, never guessed.

use serde::{Deserialize, Serialize};

/// How hard a reasoning model thinks. `Off`/`On` are for models that only
/// switch thinking on or off; the others are named levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Off,
    On,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    /// Name used by OpenAI-style APIs (`reasoning_effort`, `reasoning.effort`).
    pub fn from_api(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "none" | "off" | "false" => Effort::Off,
            "on" | "true" => Effort::On,
            "minimal" => Effort::Minimal,
            "low" => Effort::Low,
            "medium" => Effort::Medium,
            "high" => Effort::High,
            "xhigh" => Effort::Xhigh,
            "max" => Effort::Max,
            _ => return None,
        })
    }

    /// The API name of a named level (`None` for on/off).
    pub fn level_name(self) -> Option<&'static str> {
        Some(match self {
            Effort::Minimal => "minimal",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Xhigh => "xhigh",
            Effort::Max => "max",
            Effort::Off | Effort::On => return None,
        })
    }
}

/// The effort levels a model accepts, lowest first (`Off` first when
/// thinking can be turned off), and the provider's default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffortControl {
    pub levels: Vec<Effort>,
    pub default: Option<Effort>,
}

impl EffortControl {
    /// Builds a control from levels; `None` when there is nothing to choose.
    pub fn new(mut levels: Vec<Effort>, default: Option<Effort>) -> Option<Self> {
        levels.sort();
        levels.dedup();
        if levels.len() < 2 {
            return None;
        }
        let default = default.filter(|d| levels.contains(d));
        Some(Self { levels, default })
    }

    pub fn on_off(default_on: Option<bool>) -> Self {
        Self {
            levels: vec![Effort::Off, Effort::On],
            default: default_on.map(|on| if on { Effort::On } else { Effort::Off }),
        }
    }

    /// From Ollama's `/api/show` `thinking` object: `values` mixes booleans
    /// (on/off) and model-defined level names.
    pub fn from_ollama(thinking: &serde_json::Value) -> Option<Self> {
        let parse = |v: &serde_json::Value| match v {
            serde_json::Value::Bool(b) => Some(if *b { Effort::On } else { Effort::Off }),
            serde_json::Value::String(s) => Effort::from_api(s),
            _ => None,
        };
        let mut levels: Vec<Effort> = thinking
            .get("values")?
            .as_array()?
            .iter()
            .filter_map(parse)
            .collect();
        // `[false, "low", "high"]`: named levels plus "off"; `true` adds nothing.
        if levels.iter().any(|l| l.level_name().is_some()) {
            levels.retain(|l| *l != Effort::On);
        }
        Self::new(levels, thinking.get("default").and_then(parse))
    }

    pub fn accepts(&self, e: Effort) -> bool {
        self.levels.contains(&e)
    }
}

/// What can be set for one model, and what is set now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelControlSpec {
    pub effort: Option<EffortControl>,
    /// The provider can route to its fastest servers (OpenRouter).
    pub fast: bool,
}

/// From a GGUF chat template: gpt-oss style templates read
/// `reasoning_effort`; Qwen3 style hybrid templates read `enable_thinking`.
pub fn effort_from_template(template: &str) -> Option<EffortControl> {
    if template.contains("reasoning_effort") {
        return EffortControl::new(
            vec![Effort::Low, Effort::Medium, Effort::High],
            Some(Effort::Medium),
        );
    }
    template
        .contains("enable_thinking")
        .then(|| EffortControl::on_off(Some(true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ollama_thinking_values() {
        let c = EffortControl::from_ollama(&json!({"values":[false,true],"default":true})).unwrap();
        assert_eq!(c.levels, vec![Effort::Off, Effort::On]);
        assert_eq!(c.default, Some(Effort::On));
        let c = EffortControl::from_ollama(
            &json!({"values":[false,"low","high","max"],"default":"low"}),
        )
        .unwrap();
        assert_eq!(
            c.levels,
            vec![Effort::Off, Effort::Low, Effort::High, Effort::Max]
        );
        assert_eq!(c.default, Some(Effort::Low));
        let c = EffortControl::from_ollama(
            &json!({"values":["low","medium","high"],"default":"medium"}),
        )
        .unwrap();
        assert!(!c.accepts(Effort::Off), "gpt-oss cannot turn thinking off");
        assert!(EffortControl::from_ollama(&json!({"values":["high"]})).is_none());
        assert!(EffortControl::from_ollama(&json!(null)).is_none());
    }

    #[test]
    fn templates() {
        let c = effort_from_template("{% if reasoning_effort %}").unwrap();
        assert_eq!(c.default, Some(Effort::Medium));
        let c = effort_from_template("{%- if enable_thinking is defined %}").unwrap();
        assert_eq!(c.levels, vec![Effort::Off, Effort::On]);
        assert!(effort_from_template("{{ messages }}").is_none());
    }

    #[test]
    fn wire_names() {
        assert_eq!(serde_json::to_string(&Effort::Xhigh).unwrap(), "\"xhigh\"");
        assert_eq!(Effort::from_api("none"), Some(Effort::Off));
        assert_eq!(Effort::High.level_name(), Some("high"));
        assert_eq!(Effort::On.level_name(), None);
    }
}
