use serde::{Deserialize, Serialize};

pub const SETTINGS_KEY: &str = "app_settings";

/// What to do when a chat model does not fit in GPU memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum MemoryMode {
    /// Ask once per model before spilling into system RAM.
    #[default]
    Ask,
    /// Use system RAM when needed, without asking.
    AllowRam,
    /// Never use system RAM for model weights.
    GpuOnly,
}

/// How much of the internet BURO may use. Off by default (local-first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum InternetAccess {
    #[default]
    Off,
    /// Search only (Wikipedia, and SearXNG when configured).
    Limited,
    /// Search and read the pages found.
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// User preferences. Persisted as one JSON document in the settings table.
/// Never put secrets here (they go to the OS credential store).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub onboarding_completed: bool,
    /// BURO picks model / runtime automatically.
    pub auto_mode: bool,
    /// Main chat model used when `auto_mode` is off.
    pub chat_model: Option<String>,
    pub theme: Theme,
    /// Show per-message execution details (model, tokens, latency).
    pub show_details: bool,
    /// HTTPS URL of a newer curated registry. `None` = offline catalog only.
    pub registry_url: Option<String>,
    /// Context window (tokens) requested from the runtime, capped by the
    /// model's maximum. Larger windows use more VRAM.
    pub context_window: u32,
    /// Install missing capabilities (e.g. an image model) without asking,
    /// using the recommended model for this hardware.
    pub auto_install: bool,
    /// Preferred image model install reference (`sdcpp:<model>/<variant>`).
    pub image_model: Option<String>,
    /// Preferred speech model install reference (`whisper:<model>/<variant>`).
    pub speech_model: Option<String>,
    pub internet: InternetAccess,
    /// Local SearXNG instance (JSON enabled), e.g. `http://localhost:8888`.
    pub searxng_url: Option<String>,
    pub memory_mode: MemoryMode,
    /// Share (5–100%) of each model kept on the GPU; the rest runs from RAM.
    pub model_gpu_percent: std::collections::BTreeMap<String, u8>,
}

pub const CONTEXT_WINDOW_RANGE: std::ops::RangeInclusive<u32> = 2048..=131_072;

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            onboarding_completed: false,
            auto_mode: true,
            chat_model: None,
            theme: Theme::System,
            show_details: false,
            registry_url: None,
            context_window: 8192,
            auto_install: false,
            image_model: None,
            speech_model: None,
            internet: InternetAccess::Off,
            searxng_url: None,
            memory_mode: MemoryMode::Ask,
            model_gpu_percent: std::collections::BTreeMap::new(),
        }
    }
}

impl AppSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !CONTEXT_WINDOW_RANGE.contains(&self.context_window) {
            return Err("A janela de contexto deve ficar entre 2.048 e 131.072 tokens.".into());
        }
        if let Some(url) = &self.registry_url {
            if !url.trim().is_empty() && !url.trim().to_ascii_lowercase().starts_with("https://") {
                return Err("A URL do catálogo precisa usar HTTPS.".into());
            }
        }
        if let Some(u) = self.searxng_url.as_deref().filter(|u| !u.trim().is_empty()) {
            let l = u.trim().to_ascii_lowercase();
            if !(l.starts_with("https://")
                || l.starts_with("http://localhost")
                || l.starts_with("http://127.0.0.1"))
            {
                return Err(
                    "O SearXNG precisa usar HTTPS ou rodar neste computador (localhost).".into(),
                );
            }
        }
        if let Some(m) = &self.chat_model {
            if m.len() > 200 || m.chars().any(char::is_control) {
                return Err("Nome de modelo inválido.".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_auto() {
        let s: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(s.auto_mode);
        assert!(!s.onboarding_completed);
        // Settings saved by 0.1.0 (no contextWindow) keep working.
        assert_eq!(s.context_window, 8192);
    }

    #[test]
    fn rejects_out_of_range_context() {
        let s = AppSettings {
            context_window: 100,
            ..Default::default()
        };
        assert!(s.validate().is_err());
    }

    #[test]
    fn rejects_http_registry() {
        let s = AppSettings {
            registry_url: Some("http://x".into()),
            ..Default::default()
        };
        assert!(s.validate().is_err());
    }
}
