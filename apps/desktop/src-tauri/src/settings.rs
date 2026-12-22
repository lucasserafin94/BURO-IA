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

/// Who does the agent's work when the agent's model is in the cloud:
/// "Economize tokens" (the cloud model checks a local model's work).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DelegateAgents {
    /// Ask on a card each time a local model could do the work.
    #[default]
    Ask,
    /// Use an installed local model without asking (a download still asks).
    Local,
    /// Never: the cloud model does the work itself.
    Off,
}

/// Cloud models with the user's own key (OpenRouter, Ollama Cloud, any
/// compatible provider). Off by default; the keys live in the OS
/// credential store, never here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CloudSettings {
    /// Explicit opt-in to OpenAI image generation/editing; None keeps images local.
    pub image_model: Option<String>,
    /// Master switch. Turning it on means the person read that the
    /// conversation leaves the computer for the chosen provider.
    pub enabled: bool,
    /// "Automático" may answer with a cloud model when no local model can
    /// (missing, or lacking the needed capability).
    pub use_in_auto: bool,
    /// Spending limit per day, all conversations, in US cents.
    pub daily_limit_cents: u32,
    /// Spending limit per conversation, in US cents.
    pub conversation_limit_cents: u32,
    /// Address of "Outro provedor compatível" (OpenAI-compatible API root).
    pub custom_url: Option<String>,
    /// Cloud models shown in the model picker besides BURO's curated ones.
    pub pinned: Vec<String>,
    /// Agent work of a cloud model done by a local one, then checked.
    pub delegate_agents: DelegateAgents,
}

/// Largest spending limit accepted (US$ 1.000).
pub const MAX_LIMIT_CENTS: u32 = 100_000;

impl Default for CloudSettings {
    fn default() -> Self {
        Self {
            image_model: None,
            enabled: false,
            use_in_auto: false,
            daily_limit_cents: 100,
            conversation_limit_cents: 50,
            custom_url: None,
            pinned: Vec::new(),
            delegate_agents: DelegateAgents::Ask,
        }
    }
}

/// The model for each kind of work, when the person chose one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RoleModels {
    /// Understands images.
    pub vision: Option<String>,
    pub coding: Option<String>,
    pub reasoning: Option<String>,
    /// Acts on the computer (needs tools).
    pub agent: Option<String>,
    /// Does the agent's work for a cloud model, which checks it (local).
    pub subagent: Option<String>,
}

impl RoleModels {
    pub fn all(&self) -> impl Iterator<Item = &String> {
        [
            &self.vision,
            &self.coding,
            &self.reasoning,
            &self.agent,
            &self.subagent,
        ]
        .into_iter()
        .flatten()
    }

    /// The model chosen for a request's main capability.
    pub fn for_capability(&self, c: buro_core::Capability) -> Option<&str> {
        use buro_core::Capability;
        match c {
            Capability::Vision => self.vision.as_deref(),
            Capability::Coding => self.coding.as_deref(),
            Capability::Reasoning => self.reasoning.as_deref(),
            Capability::Tools => self.agent.as_deref(),
            _ => None,
        }
    }

    /// A removed model is nobody's choice any more.
    pub fn forget(&mut self, name: &str) {
        for m in [
            &mut self.vision,
            &mut self.coding,
            &mut self.reasoning,
            &mut self.agent,
            &mut self.subagent,
        ] {
            if m.as_deref() == Some(name) {
                *m = None;
            }
        }
    }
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
    /// A model for each kind of work (Configurações → Modelos → Funções).
    /// `None`: the main model, or BURO's choice. A model picked in the
    /// conversation wins over all of them.
    pub role_models: RoleModels,
    pub theme: Theme,
    /// Show per-message execution details (model, tokens, latency).
    pub show_details: bool,
    /// Context window (tokens) requested from the runtime, capped by the
    /// model's maximum. Larger windows use more VRAM. [`CONTEXT_AUTO`] (0)
    /// lets BURO pick per model (cloud: the model's window; local: the
    /// largest that fits the GPU).
    pub context_window: u32,
    /// The settings were saved after "Automático" became the default
    /// context, so a saved 8192 is the person's choice. Older documents lack
    /// it: their 8192 (the old default) becomes automatic once.
    #[serde(default)]
    pub context_migrated: bool,
    /// Install missing capabilities (e.g. an image model) without asking,
    /// using the recommended model for this hardware.
    pub auto_install: bool,
    /// "Sem censura": o modelo fala de qualquer assunto sem sermões, prompts de
    /// imagem/vídeo mantêm a intenção do pedido, e uma capacidade que falta não
    /// bloqueia a resposta. As regras de não inventar continuam valendo.
    pub uncensored_mode: bool,
    /// Teclado de voz: Ctrl+Alt+Espaço dictates into any program (off by
    /// default; it registers a global shortcut).
    pub voice_keyboard: bool,
    /// Looks for a new BURO version on GitHub at launch (nothing is installed
    /// without a click). The only automatic network call; off in Privacidade.
    pub check_updates: bool,
    /// "Instalar sozinho": a version found at launch is downloaded, its
    /// signature checked and installed without a click (BURO restarts). Off
    /// by default; only with "Procurar atualizações" on.
    pub install_updates: bool,
    /// Loads the chat model in the background when the app opens (only when
    /// it fits without asking), so the first message does not wait.
    pub preload_model: bool,
    /// Frees the GPU after this many minutes without any request (the
    /// conversation is saved and goes on when the next message comes); 0
    /// keeps the model loaded.
    pub free_gpu_after_minutes: u32,
    /// Preferred image model install reference (`sdcpp:<model>/<variant>`).
    pub image_model: Option<String>,
    /// Preferred speech model install reference (`whisper:<model>/<variant>`).
    pub speech_model: Option<String>,
    /// Language spoken to BURO (ISO 639-1 code, or `auto` to detect it).
    /// Used for the phone and audio attachments, and for the desktop
    /// microphone when the screen's language is unknown.
    pub speech_language: String,
    /// After a transcription, the loaded local model fixes technical names
    /// ("Cloud codo" → "Claude Code"). Off by default; never the cloud.
    pub speech_fix_names: bool,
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
    /// Cloud models (off by default).
    pub cloud: CloudSettings,
}

pub const DEFAULT_SPEECH_LANGUAGE: &str = "pt";

/// Whether `l` is a language whisper takes: `auto`, or 2–3 lowercase letters.
pub fn valid_speech_language(l: &str) -> bool {
    l == "auto" || ((2..=3).contains(&l.len()) && l.chars().all(|c| c.is_ascii_lowercase()))
}

pub const CONTEXT_WINDOW_RANGE: std::ops::RangeInclusive<u32> = 2048..=131_072;

/// `context_window` value meaning "Automático".
pub const CONTEXT_AUTO: u32 = 0;

/// The default context before "Automático" existed.
const OLD_DEFAULT_CONTEXT: u32 = 8192;

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            onboarding_completed: false,
            auto_mode: true,
            chat_model: None,
            role_models: RoleModels::default(),
            theme: Theme::System,
            show_details: false,
            context_window: CONTEXT_AUTO,
            context_migrated: true,
            auto_install: true,
            // Off for a fresh install of the public app; the person turns it
            // on in Configurações → Geral (a saved choice is kept).
            uncensored_mode: false,
            voice_keyboard: false,
            check_updates: true,
            install_updates: false,
            preload_model: true,
            free_gpu_after_minutes: 15,
            image_model: None,
            speech_model: None,
            speech_language: DEFAULT_SPEECH_LANGUAGE.into(),
            speech_fix_names: false,
            internet: InternetAccess::Off,
            searxng_url: None,
            memory_mode: MemoryMode::Ask,
            agent_permissions: AgentPermissions::Ask,
            speak_mode: None,
            tts_voice: None,
            model_gpu_percent: std::collections::BTreeMap::new(),
            cloud: CloudSettings::default(),
        }
    }
}

/// Why a change to the settings was refused. Never carries the values.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SettingsPatchError {
    #[error("Configuração desconhecida: {0}")]
    UnknownKey(String),
    /// A value of the wrong type.
    #[error("Configurações inválidas.")]
    WrongType,
    #[error("{0}")]
    Invalid(String),
}

/// Settings that are groups: a patch changes only the fields it names.
const GROUPS: [&str; 2] = ["roleModels", "cloud"];

impl AppSettings {
    /// These settings with only the keys of `patch` changed, validated.
    pub fn patched(
        &self,
        patch: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Self, SettingsPatchError> {
        use serde_json::Value;
        let mut doc = serde_json::to_value(self).map_err(|_| SettingsPatchError::WrongType)?;
        for (key, value) in patch {
            let slot = doc
                .get_mut(key)
                .ok_or_else(|| SettingsPatchError::UnknownKey(key.clone()))?;
            match (slot, value) {
                (Value::Object(group), Value::Object(fields)) if GROUPS.contains(&key.as_str()) => {
                    for (field, value) in fields {
                        *group.get_mut(field).ok_or_else(|| {
                            SettingsPatchError::UnknownKey(format!("{key}.{field}"))
                        })? = value.clone();
                    }
                }
                (slot, value) => *slot = value.clone(),
            }
        }
        let new: Self = serde_json::from_value(doc).map_err(|_| SettingsPatchError::WrongType)?;
        new.validate().map_err(SettingsPatchError::Invalid)?;
        Ok(new)
    }

    /// A removed model is not chosen for anything any more.
    pub fn forget_model(&mut self, name: &str) {
        self.role_models.forget(name);
        for m in [
            &mut self.chat_model,
            &mut self.speech_model,
            &mut self.image_model,
        ] {
            if m.as_deref() == Some(name) {
                *m = None;
            }
        }
    }

    /// Whether the context window is "Automático".
    pub fn context_auto(&self) -> bool {
        self.context_window == CONTEXT_AUTO
    }

    /// A document saved before "Automático" existed: the old default (8192)
    /// becomes automatic, a value the person picked is kept. Marks the
    /// settings as migrated, so a later explicit 8192 stays.
    pub fn migrate_context(mut self) -> Self {
        if !self.context_migrated && self.context_window == OLD_DEFAULT_CONTEXT {
            self.context_window = CONTEXT_AUTO;
        }
        self.context_migrated = true;
        self
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.free_gpu_after_minutes > 24 * 60 {
            return Err("Libere a placa de vídeo em até 24 horas (ou nunca).".into());
        }
        if !self.context_auto() && !CONTEXT_WINDOW_RANGE.contains(&self.context_window) {
            return Err("A janela de contexto deve ficar entre 2.048 e 131.072 tokens.".into());
        }
        if !valid_speech_language(&self.speech_language) {
            return Err("Idioma da fala inválido.".into());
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
        let c = &self.cloud;
        if c.image_model.as_ref().is_some_and(|s| {
            s.trim().is_empty() || s.len() > 200 || s.chars().any(char::is_control)
        }) {
            return Err("Identificador do modelo de imagem inválido.".into());
        }
        if c.daily_limit_cents > MAX_LIMIT_CENTS || c.conversation_limit_cents > MAX_LIMIT_CENTS {
            return Err("O limite de gasto vai até US$ 1.000.".into());
        }
        if let Some(u) = c.custom_url.as_deref().filter(|u| !u.trim().is_empty()) {
            let l = u.trim().to_ascii_lowercase();
            if u.len() > 300
                || !(l.starts_with("https://")
                    || l.starts_with("http://localhost")
                    || l.starts_with("http://127.0.0.1"))
            {
                return Err(
                    "O endereço do provedor precisa usar HTTPS (ou rodar neste computador).".into(),
                );
            }
        }
        if c.pinned.len() > 200
            || c.pinned
                .iter()
                .any(|r| r.len() > 200 || !buro_runtime::is_cloud_ref(r))
        {
            return Err("Lista de modelos de nuvem inválida.".into());
        }
        // Model references name folders under BURO's data: never a path.
        for m in [&self.chat_model, &self.speech_model, &self.image_model]
            .into_iter()
            .flatten()
            .chain(self.role_models.all())
        {
            if m.len() > 200
                || m.chars().any(|c| c.is_control() || c == '\\')
                || m.split(['/', ':']).any(|part| part == "..")
            {
                return Err("Nome de modelo inválido.".into());
            }
        }
        // The cloud model saves by handing the work to this computer.
        if self
            .role_models
            .subagent
            .as_deref()
            .is_some_and(buro_runtime::is_cloud_ref)
        {
            return Err("O subagente é um modelo deste computador.".into());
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
        // Settings saved by 0.1.0 (no contextWindow) keep working, now on
        // the automatic context.
        assert!(s.context_auto());
        assert!(AppSettings::default().context_auto());
        assert!(AppSettings::default().validate().is_ok());
    }

    #[test]
    fn old_default_context_becomes_auto_once() {
        // Saved before "Automático": the old default 8192 becomes automatic.
        let old: AppSettings = serde_json::from_str(r#"{"contextWindow":8192}"#).unwrap();
        assert!(!old.context_migrated);
        let m = old.migrate_context();
        assert!(m.context_auto() && m.context_migrated);
        // A value the person picked is kept.
        let picked: AppSettings = serde_json::from_str(r#"{"contextWindow":32768}"#).unwrap();
        assert_eq!(picked.migrate_context().context_window, 32_768);
        // After the migration, choosing 8192 on purpose stays 8192.
        let chosen: AppSettings =
            serde_json::from_str(r#"{"contextWindow":8192,"contextMigrated":true}"#).unwrap();
        assert_eq!(chosen.migrate_context().context_window, 8192);
        // No contextWindow at all: automatic.
        let none: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(none.migrate_context().context_auto());
        // A document saved now keeps an explicit 8192 when read back.
        let saved = serde_json::to_string(&AppSettings {
            context_window: 8192,
            ..Default::default()
        })
        .unwrap();
        let back: AppSettings = serde_json::from_str(&saved).unwrap();
        assert_eq!(back.migrate_context().context_window, 8192);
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
    fn speech_language_defaults_to_portuguese_and_is_validated() {
        let s: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.speech_language, "pt");
        assert!(!s.speech_fix_names);
        for ok in ["pt", "en", "auto", "yue"] {
            let s = AppSettings {
                speech_language: ok.into(),
                ..Default::default()
            };
            assert!(s.validate().is_ok(), "{ok}");
        }
        for bad in ["", "PT", "pt-BR", "x", "../a", "auto2"] {
            let s = AppSettings {
                speech_language: bad.into(),
                ..Default::default()
            };
            assert!(s.validate().is_err(), "{bad}");
        }
    }

    #[test]
    fn rejects_out_of_range_context() {
        let s = AppSettings {
            context_window: 100,
            ..Default::default()
        };
        assert!(s.validate().is_err());
        let big = AppSettings {
            context_window: 262_144,
            ..Default::default()
        };
        assert!(big.validate().is_err());
        let auto = AppSettings {
            context_window: CONTEXT_AUTO,
            ..Default::default()
        };
        assert!(auto.validate().is_ok());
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
    fn cloud_is_off_by_default_and_validated() {
        let s: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!s.cloud.enabled && !s.cloud.use_in_auto);
        assert_eq!(s.cloud.daily_limit_cents, 100);
        assert_eq!(s.cloud.delegate_agents, DelegateAgents::Ask);
        let local: CloudSettings = serde_json::from_str(r#"{"delegateAgents":"local"}"#).unwrap();
        assert_eq!(local.delegate_agents, DelegateAgents::Local);
        let mut s = AppSettings::default();
        s.cloud.custom_url = Some("http://example.com/v1".into());
        assert!(s.validate().is_err(), "plain http to another host");
        s.cloud.custom_url = Some("https://api.example.com/v1".into());
        assert!(s.validate().is_ok());
        s.cloud.pinned = vec!["../x".into()];
        assert!(s.validate().is_err());
        s.cloud.pinned = vec!["cloud:openrouter/z-ai/glm-5.3".into()];
        s.chat_model = Some("cloud:openrouter/z-ai/glm-5.3".into());
        assert!(s.validate().is_ok());
        s.cloud.daily_limit_cents = MAX_LIMIT_CENTS + 1;
        assert!(s.validate().is_err());
    }

    #[test]
    fn a_patch_changes_only_what_it_names() {
        let patch = |s: &AppSettings, v: serde_json::Value| s.patched(v.as_object().unwrap());
        let mut now = AppSettings {
            theme: Theme::Dark,
            ..Default::default()
        };
        now.cloud.enabled = true;
        now.role_models.vision = Some("ve".into());
        now.model_gpu_percent.insert("a".into(), 50);
        let new = patch(
            &now,
            serde_json::json!({
                "internet": "limited",
                "cloud": { "delegateAgents": "off" },
                "roleModels": { "coding": "codigo" },
            }),
        )
        .unwrap();
        let mut expected = now.clone();
        expected.internet = InternetAccess::Limited;
        expected.cloud.delegate_agents = DelegateAgents::Off;
        expected.role_models.coding = Some("codigo".into());
        assert_eq!(new, expected);
        // A choice can be cleared.
        let new = patch(
            &now,
            serde_json::json!({ "roleModels": { "vision": null } }),
        )
        .unwrap();
        assert_eq!(new.role_models.vision, None);

        for (bad, why) in [
            (
                serde_json::json!({ "agentPermission": "ask" }),
                SettingsPatchError::UnknownKey("agentPermission".into()),
            ),
            (
                serde_json::json!({ "cloud": { "apiKey": "x" } }),
                SettingsPatchError::UnknownKey("cloud.apiKey".into()),
            ),
            (
                serde_json::json!({ "internet": "tudo" }),
                SettingsPatchError::WrongType,
            ),
            (
                serde_json::json!({ "cloud": null }),
                SettingsPatchError::WrongType,
            ),
        ] {
            assert_eq!(patch(&now, bad), Err(why));
        }
        assert!(matches!(
            patch(&now, serde_json::json!({ "chatModel": "../x" })),
            Err(SettingsPatchError::Invalid(_))
        ));
    }

    #[test]
    fn legacy_registry_url_is_ignored() {
        // 0.2.0 let the UI pick the catalog URL; that field is now ignored
        // (updates only come from the signed official catalog).
        let s: AppSettings =
            serde_json::from_str(r#"{"registryUrl":"https://evil.example/models.json"}"#).unwrap();
        // (An old document is read through the context migration.)
        let s = s.migrate_context();
        assert_eq!(s, AppSettings::default());
        assert!(!serde_json::to_string(&s).unwrap().contains("registryUrl"));
    }
}
