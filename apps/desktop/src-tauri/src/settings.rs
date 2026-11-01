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

/// How much the agent may do without asking. Policy blocks (system folders,
/// credentials, the user's main folders) apply in every mode, and
/// installing software or paying always asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum AgentPermissions {
    /// Every action that changes something asks first.
    #[default]
    Ask,
    /// Creating and editing files and using sites run without asking;
    /// deleting and terminal commands still ask.
    AllowEdits,
    /// Everything runs without asking, deleting and commands included.
    AllowAll,
}

impl AgentPermissions {
    /// Highest risk approved without asking in this mode.
    pub fn auto_up_to(self) -> Option<buro_permissions::RiskLevel> {
        use buro_permissions::RiskLevel;
        match self {
            AgentPermissions::Ask => None,
            AgentPermissions::AllowEdits => Some(RiskLevel::Write),
            AgentPermissions::AllowAll => Some(RiskLevel::Destructive),
        }
    }
}

/// Voice used by "Ouvir".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeakMode {
    /// The operating system's voices (Web Speech), nothing to install.
    System,
    /// BURO's natural voice (Piper), installed on first use.
    Neural,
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
    /// "Sem censura": o modelo fala de qualquer assunto sem sermões, prompts de
    /// imagem/vídeo mantêm a intenção do pedido, e uma capacidade que falta não
    /// bloqueia a resposta. As regras de não inventar continuam valendo.
    pub uncensored_mode: bool,
    /// Preferred image model install reference (`sdcpp:<model>/<variant>`).
    pub image_model: Option<String>,
    /// Preferred speech model install reference (`whisper:<model>/<variant>`).
    pub speech_model: Option<String>,
    pub internet: InternetAccess,
    /// Local SearXNG instance (JSON enabled), e.g. `http://localhost:8888`.
    pub searxng_url: Option<String>,
    pub memory_mode: MemoryMode,
    /// What the agent may do without asking.
    pub agent_permissions: AgentPermissions,
    /// "Ouvir": the system voice or BURO's natural voice; `None` until
    /// the person chooses (asked on the first click).
    pub speak_mode: Option<SpeakMode>,
    /// Preferred natural voice install reference (`piper:<model>/<variant>`).
    pub tts_voice: Option<String>,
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
            auto_install: true,
            // The owner wants the app uncensored out of the box; the toggle
            // in Configurações → Geral turns it back on/off.
            uncensored_mode: true,
            image_model: None,
            speech_model: None,
            internet: InternetAccess::Off,
            searxng_url: None,
            memory_mode: MemoryMode::Ask,
            agent_permissions: AgentPermissions::Ask,
            speak_mode: None,
            tts_voice: None,
            model_gpu_percent: std::collections::BTreeMap::new(),
        }
    }
}

impl AppSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !CONTEXT_WINDOW_RANGE.contains(&self.context_window) {
            return Err("A janela de contexto deve ficar entre 2.048 e 131.072 tokens.".into());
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
        // Model references name folders under BURO's data: never a path.
        for m in [&self.chat_model, &self.speech_model, &self.image_model]
            .into_iter()
            .flatten()
        {
            if m.len() > 200
                || m.chars().any(|c| c.is_control() || c == '\\')
                || m.split(['/', ':']).any(|part| part == "..")
            {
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
    fn permission_modes() {
        use buro_permissions::RiskLevel;
        let s: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.agent_permissions, AgentPermissions::Ask);
        let s: AppSettings = serde_json::from_str(r#"{"agentPermissions":"allowEdits"}"#).unwrap();
        assert_eq!(s.agent_permissions.auto_up_to(), Some(RiskLevel::Write));
        assert_eq!(
            AgentPermissions::AllowAll.auto_up_to(),
            Some(RiskLevel::Destructive)
        );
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
    fn model_references_are_never_paths() {
        for bad in ["../../evil", "llamacpp:../x", "llamacpp:a/..", r"piper:a\b"] {
            let s = AppSettings {
                chat_model: Some(bad.into()),
                ..Default::default()
            };
            assert!(s.validate().is_err(), "{bad}");
        }
        let ok = AppSettings {
            chat_model: Some("llamacpp:gemma3-12b/q4_k_m".into()),
            ..Default::default()
        };
        assert!(ok.validate().is_ok());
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
