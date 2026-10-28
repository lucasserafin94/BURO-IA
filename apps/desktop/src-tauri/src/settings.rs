use serde::{Deserialize, Serialize};

pub const SETTINGS_KEY: &str = "app_settings";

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
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            onboarding_completed: false,
            auto_mode: true,
            chat_model: None,
            theme: Theme::System,
            show_details: false,
            registry_url: None,
        }
    }
}

impl AppSettings {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(url) = &self.registry_url {
            if !url.trim().is_empty() && !url.trim().to_ascii_lowercase().starts_with("https://") {
                return Err("A URL do catálogo precisa usar HTTPS.".into());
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
