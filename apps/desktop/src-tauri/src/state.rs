use crate::error::{CmdResult, CommandError};
use crate::settings::{AppSettings, SETTINGS_KEY};
use buro_conversations::Store;
use buro_core::{Capability, RuntimeKind};
use buro_hardware::{HardwareProfile, HardwareProfiler};
use buro_image::SdCppEngine;
use buro_llama::LlamaEngine;
use buro_model_manager::DownloadManager;
use buro_model_registry::ModelRegistry;
use buro_runtime::{InstalledModel, RuntimeAdapter};
use buro_speech::WhisperEngine;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};
use tokio_util::sync::CancellationToken;

pub struct AppPaths {
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
    pub db_path: PathBuf,
    pub registry_cache: PathBuf,
}

/// Told about every saved change of the settings.
type SettingsListener = Box<dyn Fn(&AppSettings) + Send + Sync>;

pub struct AppState {
    pub paths: AppPaths,
    store: Arc<Mutex<Store>>,
    /// Held from reading the settings to saving them, so two changes at the
    /// same time never overwrite each other.
    settings_change: Mutex<()>,
    settings_listener: OnceLock<SettingsListener>,
    hardware: RwLock<Option<HardwareProfile>>,
    pub registry: Arc<RwLock<ModelRegistry>>,
    /// Image generation engine (stable-diffusion.cpp).
    pub image: Arc<SdCppEngine>,
    /// Speech-to-text engine (whisper.cpp).
    pub speech: Arc<WhisperEngine>,
    /// Text-to-speech engine (Piper natural voices).
    pub tts: Arc<buro_speech::PiperEngine>,
    /// BURO's own chat engine (llama.cpp): the only chat runtime. It is
    /// installed with the first model and runs as a hidden child process.
    pub llamacpp: Arc<LlamaEngine>,
    pub downloads: DownloadManager,
    /// Cancellation tokens of in-flight generations, by conversation id.
    pub generations: Mutex<HashMap<String, CancellationToken>>,
    /// Turns going on, from their first step to their last.
    pub turns: Arc<crate::turn::Turns>,
    /// BURO is closing: what fails from here on failed because of that.
    pub closing: AtomicBool,
    pub http: reqwest::Client,
    /// Install references of models that just finished installing; the
    /// resume worker resumes requests that were waiting for them.
    pub installed_tx: tokio::sync::mpsc::UnboundedSender<String>,
    /// Files picked in the composer, not yet bound to a message.
    pub staged: Mutex<HashMap<String, crate::attachments::StagedAttachment>>,
    /// Gate for every agent action.
    pub permissions: Mutex<buro_permissions::PermissionsEngine>,
    /// Approval cards waiting for the user's answer, by approval id.
    pub approvals: crate::agent::PendingApprovals,
    pub telegram: crate::telegram::TelegramRuntime,
    /// WhatsApp linked-device connector.
    pub whatsapp: crate::whatsapp::WhatsAppRuntime,
    /// Phone app access through the BURO Relay.
    pub remote: crate::remote::RemoteRuntime,
    /// The BURO browser window (agent tools, skills and the panel).
    pub browser: Arc<buro_browser::SharedBrowser>,
    /// Last native file drop, claimable once by the UI.
    pub dropped: crate::attachments::PendingDrop,
    /// MCP servers (catalog, the person's servers, their processes).
    pub mcp: crate::mcp::McpRuntime,
    /// Cached model lists of the cloud providers (opt-in).
    pub cloud: crate::cloud::CloudState,
    /// "Servidor local": the models for other apps on this computer (off by default).
    pub api_server: crate::api_server::ApiServerRuntime,
}

/// An installed model together with the runtime that serves it.
#[derive(Debug, Clone)]
pub struct RuntimeModel {
    pub runtime: RuntimeKind,
    pub model: InstalledModel,
}

/// Capabilities BURO can execute end-to-end in this build. Others are routed
/// and reported, but marked as not implemented.
pub const IMPLEMENTED: [Capability; 13] = [
    Capability::Chat,
    Capability::Reasoning,
    Capability::Coding,
    Capability::Tools,
    Capability::Vision,
    Capability::ImageGeneration,
    Capability::ImageEditing,
    Capability::VideoGeneration,
    Capability::ComputerUse,
    Capability::BrowserAgent,
    Capability::WebSearch,
    Capability::SpeechToText,
    Capability::TextToSpeech,
];

/// Reading files, and terminal commands that only read (a strict allowlist,
/// `buro_agent::shell_read`), are allowed without asking in every mode
/// (system and credential folders stay blocked by the agent's path policy);
/// everything else asks.
fn default_permissions() -> buro_permissions::PermissionsEngine {
    let mut p = buro_permissions::PermissionsEngine::new();
    for permission in [
        buro_permissions::Permission::FilesystemRead,
        buro_permissions::Permission::ShellRead,
    ] {
        let _ = p.grant(
            &buro_permissions::PermissionRequest {
                permission,
                conversation_id: None,
                target: String::new(),
            },
            buro_permissions::GrantScope::Always,
        );
    }
    p
}

impl AppState {
    pub fn new(
        paths: AppPaths,
        store: Store,
        registry: ModelRegistry,
        installed_tx: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Self {
        let hardware = store
            .latest_hardware_profile::<HardwareProfile>()
            .ok()
            .flatten();
        let image = Arc::new(SdCppEngine::new(paths.data_dir.join("image")));
        let speech = Arc::new(WhisperEngine::new(paths.data_dir.join("speech")));
        let tts = Arc::new(buro_speech::PiperEngine::new(paths.data_dir.join("tts")));
        let cloud = crate::cloud::CloudState::new(paths.data_dir.join("cloud"));
        let browser = Arc::new(buro_browser::SharedBrowser::new(
            paths.data_dir.join("browser-profile"),
        ));
        let registry = Arc::new(RwLock::new(registry));
        let llamacpp = Arc::new(LlamaEngine::new(
            paths.data_dir.join("llama"),
            registry.clone(),
        ));
        llamacpp.set_gpu_hint(
            hardware
                .as_ref()
                .and_then(|h| h.best_gpu().map(|g| g.model.clone())),
        );
        let mcp = crate::mcp::McpRuntime::new(&paths.data_dir);
        Self {
            mcp,
            image,
            speech,
            tts,
            paths,
            store: Arc::new(Mutex::new(store)),
            settings_change: Mutex::new(()),
            settings_listener: OnceLock::new(),
            hardware: RwLock::new(hardware),
            registry,
            llamacpp,
            downloads: DownloadManager::new(),
            generations: Mutex::new(HashMap::new()),
            turns: Default::default(),
            closing: AtomicBool::new(false),
            staged: Mutex::new(HashMap::new()),
            permissions: Mutex::new(default_permissions()),
            approvals: Default::default(),
            telegram: Default::default(),
            whatsapp: Default::default(),
            remote: crate::remote::RemoteRuntime::new(),
            browser,
            dropped: crate::attachments::PendingDrop::default(),
            cloud,
            api_server: Default::default(),
            installed_tx,
            http: reqwest::Client::builder()
                .user_agent(concat!("BURO-AI/", env!("CARGO_PKG_VERSION")))
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn store(&self) -> CmdResult<MutexGuard<'_, Store>> {
        self.store
            .lock()
            .map_err(|_| CommandError::internal("database lock poisoned"))
    }

    /// The database, for a tool that outlives the borrow of the state.
    pub fn store_handle(&self) -> Arc<Mutex<Store>> {
        self.store.clone()
    }

    pub fn settings(&self) -> CmdResult<AppSettings> {
        Ok(self
            .store()?
            .get_setting::<AppSettings>(SETTINGS_KEY)?
            .unwrap_or_default()
            .migrate_context())
    }

    /// Sets who hears about saved settings (the window). Only the first
    /// call counts.
    pub fn on_settings_saved(&self, listener: impl Fn(&AppSettings) + Send + Sync + 'static) {
        let _ = self.settings_listener.set(Box::new(listener));
    }

    /// Reads, changes and saves the settings in one step: the only way to
    /// save them. `change` gets the settings as they are now, and nothing is
    /// saved when it refuses. It must not use the store or the settings of
    /// this state (both would wait for this same call).
    pub fn change_settings<E: From<CommandError>>(
        &self,
        change: impl FnOnce(&AppSettings) -> Result<AppSettings, E>,
    ) -> Result<AppSettings, E> {
        // The lock guards no data of its own: a panic elsewhere left nothing
        // half-written.
        let _changing = self
            .settings_change
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // What is saved now is the person's choice (a context of 8192 is no
        // longer the old default).
        let new = AppSettings {
            context_migrated: true,
            ..change(&self.settings()?)?
        };
        self.store()?
            .set_setting(SETTINGS_KEY, &new)
            .map_err(CommandError::from)?;
        // Still inside the lock: the window hears the changes in order.
        if let Some(listener) = self.settings_listener.get() {
            listener(&new);
        }
        Ok(new)
    }

    /// [`Self::change_settings`] for a change that cannot be refused.
    pub fn update_settings(&self, change: impl FnOnce(&mut AppSettings)) -> CmdResult<AppSettings> {
        self.change_settings(|now| {
            let mut new = now.clone();
            change(&mut new);
            Ok(new)
        })
    }

    /// Text runtime adapter. BURO runs chat only on its own engine; image
    /// and speech engines are not `RuntimeAdapter`s.
    pub fn adapter(&self, kind: RuntimeKind) -> CmdResult<Arc<dyn RuntimeAdapter>> {
        match kind {
            RuntimeKind::LlamaCpp => Ok(self.llamacpp.clone()),
            // Cloud adapters carry a key and a spending budget per request:
            // `crate::cloud::adapter_for` builds them. Helper calls (intent,
            // condensing) never go to the cloud through here.
            RuntimeKind::Cloud => Err(CommandError::new(
                "unsupported",
                "Modelos de nuvem não fazem tarefas auxiliares.",
            )),
            RuntimeKind::Ollama
            | RuntimeKind::SdCpp
            | RuntimeKind::WhisperCpp
            | RuntimeKind::Piper => Err(CommandError::new(
                "unsupported",
                "Operação não disponível para este motor.",
            )),
        }
    }

    /// llama.cpp build for this machine.
    pub fn llama_package(&self) -> Option<&'static buro_llama::Package> {
        buro_llama::package_for(self.cached_hardware().as_ref())
    }

    pub fn cached_hardware(&self) -> Option<HardwareProfile> {
        self.hardware.read().ok().and_then(|h| h.clone())
    }

    /// Returns the persisted profile, detecting (and persisting) it when
    /// missing or when `refresh` is requested.
    pub async fn hardware(&self, refresh: bool) -> CmdResult<HardwareProfile> {
        if !refresh {
            if let Some(mut p) = self.cached_hardware() {
                HardwareProfiler::refresh_storage(&mut p);
                return Ok(p);
            }
        }
        let profile = tokio::task::spawn_blocking(|| HardwareProfiler::new().detect())
            .await
            .map_err(|e| CommandError::internal(e.to_string()))?;
        self.store()?.save_hardware_profile(&profile)?;
        self.llamacpp
            .set_gpu_hint(profile.best_gpu().map(|g| g.model.clone()));
        if let Ok(mut w) = self.hardware.write() {
            *w = Some(profile.clone());
        }
        Ok(profile)
    }

    /// Free bytes on the volume holding `path`.
    pub async fn free_disk_at(&self, path: &std::path::Path) -> Option<u64> {
        let profile = self.hardware(false).await.ok()?;
        profile
            .storage_for_path(&path.to_string_lossy())
            .map(|s| s.available)
    }

    pub async fn free_disk_for_models(&self) -> Option<u64> {
        self.free_disk_at(&self.llamacpp.models_dir()).await
    }

    /// Installed models: chat models of BURO's engine (usable once the
    /// engine is installed), then image and speech models.
    pub async fn installed_models(&self) -> Vec<RuntimeModel> {
        let mut out = Vec::new();
        if self.llamacpp.runtime_installed() {
            match self.llamacpp.list_models().await {
                Ok(models) => out.extend(models.into_iter().map(|model| RuntimeModel {
                    runtime: RuntimeKind::LlamaCpp,
                    model,
                })),
                Err(e) => tracing::warn!(error = %e, "listing chat models failed"),
            }
        }
        out.extend(self.installed_image_models());
        out.extend(self.installed_speech_models());
        out.extend(self.installed_tts_models());
        out
    }

    /// Short description of installs in progress, for the chat model.
    pub fn background_activity(&self) -> String {
        let active: Vec<String> = self
            .downloads
            .list()
            .into_iter()
            .filter(|d| !d.status.is_terminal())
            .map(|d| {
                let name = self
                    .registry
                    .read()
                    .ok()
                    .and_then(|r| {
                        r.match_install_ref(&d.model_ref)
                            .map(|(m, _)| m.name.clone())
                    })
                    .unwrap_or_else(|| d.model_ref.clone());
                let pct = (d.completed_bytes * 100)
                    .checked_div(d.total_bytes)
                    .unwrap_or(0);
                format!("instalando o modelo {name} ({pct}% concluído)")
            })
            .collect();
        if active.is_empty() {
            return String::new();
        }
        format!(
            "{}. Pedidos que dependem dele (por exemplo, uma imagem pedida pelo usuário) serão \
             feitos automaticamente assim que a instalação terminar; o usuário pode continuar \
             conversando normalmente enquanto isso.",
            active.join("; ")
        )
    }

    /// Image models whose files are present and verified, reported with
    /// their install reference (`sdcpp:<model>/<variant>`) as the name.
    pub fn installed_image_models(&self) -> Vec<RuntimeModel> {
        if !self.image.runtime_installed() {
            return Vec::new();
        }
        let Ok(reg) = self.registry.read() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for m in reg.models() {
            for v in &m.variants {
                let (Some(sd), Some(r)) = (&v.runtime_refs.sd_cpp, v.install_ref(&m.id)) else {
                    continue;
                };
                if self.image.model_installed(&m.id, &v.id, sd) {
                    out.push(RuntimeModel {
                        runtime: RuntimeKind::SdCpp,
                        model: InstalledModel {
                            name: r,
                            size: v.download_size,
                            digest: None,
                            family: Some(m.family.clone()),
                            parameter_size: None,
                            quantization: Some(v.quantization.clone()),
                            modified_at: None,
                        },
                    });
                }
            }
        }
        out
    }

    /// Maximum context of an installed model, when the catalog knows it.
    pub fn model_max_context(&self, name: &str) -> Option<u32> {
        if buro_runtime::is_cloud_ref(name) {
            return self.cloud.card(name)?.context_length;
        }
        let reg = self.registry.read().ok()?;
        reg.match_install_ref(name).map(|(m, _)| m.context_length)
    }

    /// Capabilities of an installed model: from the registry when known.
    /// Unknown models (pulled outside BURO) are assumed to be chat models,
    /// except obvious embedding models.
    pub fn capabilities_of(&self, name: &str) -> Vec<Capability> {
        if buro_runtime::is_cloud_ref(name) {
            return self
                .cloud
                .card(name)
                .map(|c| crate::cloud::capabilities(&c))
                .unwrap_or_else(|| vec![Capability::Chat]);
        }
        if let Ok(reg) = self.registry.read() {
            if let Some((m, _)) = reg.match_install_ref(name) {
                return m.capabilities.clone();
            }
        }
        let n = name.to_ascii_lowercase();
        if n.contains("embed") || n.contains("bge-") || n.contains("rerank") {
            vec![Capability::Embeddings]
        } else {
            vec![Capability::Chat]
        }
    }

    /// Capabilities executable right now (installed ∩ implemented).
    pub fn available_capabilities(&self, installed: &[RuntimeModel]) -> BTreeSet<Capability> {
        capabilities_available(
            installed
                .iter()
                .flat_map(|m| self.capabilities_of(&m.model.name)),
        )
    }
}

/// [`AppState::available_capabilities`] from the models' capabilities.
pub fn capabilities_available(all: impl Iterator<Item = Capability>) -> BTreeSet<Capability> {
    let mut caps: BTreeSet<Capability> = all.filter(|c| IMPLEMENTED.contains(c)).collect();
    // Every stable-diffusion.cpp image model can also edit (img2img).
    if caps.contains(&Capability::ImageGeneration) {
        caps.insert(Capability::ImageEditing);
    }
    // Any text model can converse (it is what `select_model` answers
    // with): a model listed only for code or reasoning never makes the
    // router ask to install a chat model.
    if caps.iter().any(|c| c.is_text_generation()) {
        caps.insert(Capability::Chat);
    }
    caps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{AgentPermissions, InternetAccess, Theme};
    use serde_json::json;

    fn state(dir: &std::path::Path) -> AppState {
        let paths = AppPaths {
            data_dir: dir.join("data"),
            log_dir: dir.join("logs"),
            db_path: dir.join("buro.db"),
            registry_cache: dir.join("registry.json"),
        };
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        AppState::new(
            paths,
            Store::open_in_memory().unwrap(),
            ModelRegistry::load(None).unwrap(),
            tx,
        )
    }

    fn patch(st: &AppState, patch: serde_json::Value) -> CmdResult<AppSettings> {
        st.change_settings(|now| {
            now.patched(patch.as_object().unwrap())
                .map_err(|e| CommandError::invalid(e.to_string()))
        })
    }

    #[test]
    fn two_changes_at_the_same_time_keep_both() {
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        let (reading, has_read) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                st.change_settings::<CommandError>(|now| {
                    // The other change starts after this one read the settings.
                    reading.send(()).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(80));
                    Ok(AppSettings {
                        internet: InternetAccess::Full,
                        ..now.clone()
                    })
                })
                .unwrap();
            });
            has_read.recv().unwrap();
            patch(&st, json!({ "theme": "dark" })).unwrap();
        });
        let saved = st.settings().unwrap();
        assert_eq!(saved.internet, InternetAccess::Full);
        assert_eq!(saved.theme, Theme::Dark);
    }

    #[test]
    fn a_removed_model_stays_forgotten_after_the_next_change() {
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        let model = "llamacpp:gemma3-12b/q4_k_m";
        patch(
            &st,
            json!({ "autoMode": false, "chatModel": model, "roleModels": { "coding": model, "vision": "outro" } }),
        )
        .unwrap();
        st.update_settings(|s| s.forget_model(model)).unwrap();
        // The composer's internet button, right after.
        let saved = patch(&st, json!({ "internet": "full" })).unwrap();
        assert_eq!(saved.chat_model, None);
        assert_eq!(saved.role_models.coding, None);
        assert_eq!(saved.role_models.vision.as_deref(), Some("outro"));
        assert_eq!(saved.internet, InternetAccess::Full);
        assert_eq!(st.settings().unwrap(), saved);
    }

    #[test]
    fn a_refused_change_saves_and_announces_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        let heard = Arc::new(Mutex::new(Vec::new()));
        let log = heard.clone();
        st.on_settings_saved(move |s| log.lock().unwrap().push(s.agent_permissions));
        assert!(patch(&st, json!({ "theme": "dark", "nope": 1 })).is_err());
        assert!(patch(&st, json!({ "theme": "dark", "contextWindow": 3 })).is_err());
        assert_eq!(st.settings().unwrap(), AppSettings::default());
        assert!(heard.lock().unwrap().is_empty());
        patch(&st, json!({ "agentPermissions": "allowEdits" })).unwrap();
        st.update_settings(|s| s.agent_permissions = AgentPermissions::Ask)
            .unwrap();
        assert_eq!(
            *heard.lock().unwrap(),
            [AgentPermissions::AllowEdits, AgentPermissions::Ask]
        );
    }
}
