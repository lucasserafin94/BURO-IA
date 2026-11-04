use serde::{Deserialize, Serialize};
use std::path::Path;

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
    /// Absolute path to a user-installed `whisper-cli`. Empty uses the
    /// binary BURO installed. PATH is never searched.
    pub whisper_binary: Option<String>,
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
            context_window: 8192,
            auto_install: false,
            image_model: None,
            speech_model: None,
            whisper_binary: None,
            internet: InternetAccess::Off,
            searxng_url: None,
            memory_mode: MemoryMode::Ask,
            model_gpu_percent: std::collections::BTreeMap::new(),
        }
    }
}

/// HTTPS anywhere, or HTTP only when the parsed host is this machine.
fn searxng_url_allowed(raw: &str) -> bool {
    buro_model_manager::http::url_if_origin(raw, |url| match url.scheme() {
        "https" => true,
        "http" => {
            buro_model_manager::http::host_is(url, "localhost")
                || buro_model_manager::http::host_is(url, "127.0.0.1")
        }
        _ => false,
    })
}

impl AppSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !CONTEXT_WINDOW_RANGE.contains(&self.context_window) {
            return Err("A janela de contexto deve ficar entre 2.048 e 131.072 tokens.".into());
        }
        if let Some(u) = self.searxng_url.as_deref().filter(|u| !u.trim().is_empty()) {
            if !searxng_url_allowed(u.trim()) {
                return Err(
                    "O SearXNG precisa usar HTTPS ou rodar neste computador (localhost).".into(),
                );
            }
        }
        if let Some(raw) = self
            .whisper_binary
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            let path = Path::new(raw);
            if !path.is_absolute() {
                return Err("O caminho do whisper-cli precisa ser absoluto.".into());
            }
            if !path.is_file() {
                return Err("O whisper-cli indicado não foi encontrado.".into());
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

    fn with_searx(url: &str) -> AppSettings {
        AppSettings {
            searxng_url: Some(url.into()),
            ..Default::default()
        }
    }

    #[test]
    fn searxng_url_is_an_origin_allowlist() {
        for ok in [
            "http://localhost:8888",
            "https://searx.example",
            "http://127.0.0.1:8888",
            // A different HTTPS host is allowed; the prefix bug is the
            // `localhost.evil.com` / `127.0.0.1.evil.com` cases below.
            "https://example.com.evil.com",
        ] {
            assert!(with_searx(ok).validate().is_ok(), "{ok} must be accepted");
        }
        for bad in [
            "http://localhost.evil.com",
            "http://127.0.0.1.evil.com",
            "http://example.com",
            "file:///etc/passwd",
        ] {
            assert!(with_searx(bad).validate().is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn whisper_binary_must_be_an_existing_absolute_file() {
        let missing = AppSettings {
            whisper_binary: Some("/tmp/buro-whisper-does-not-exist".into()),
            ..Default::default()
        };
        assert!(missing.validate().is_err());
        let relative = AppSettings {
            whisper_binary: Some("whisper-cli".into()),
            ..Default::default()
        };
        assert!(relative.validate().is_err());
        let file = tempfile::NamedTempFile::new().unwrap();
        let ok = AppSettings {
            whisper_binary: Some(file.path().display().to_string()),
            ..Default::default()
        };
        assert!(ok.validate().is_ok());
        let empty = AppSettings {
            whisper_binary: Some("  ".into()),
            ..Default::default()
        };
        assert!(empty.validate().is_ok());
    }

    #[test]
    fn legacy_registry_url_is_ignored() {
        // 0.2.0 let the UI pick the catalog URL; that field is now ignored
        // (updates only come from the signed official catalog).
        let s: AppSettings =
            serde_json::from_str(r#"{"registryUrl":"https://evil.example/models.json"}"#).unwrap();
        assert_eq!(s, AppSettings::default());
        assert!(!serde_json::to_string(&s).unwrap().contains("registryUrl"));
    }
}
