use crate::error::{CmdResult, CommandError};
use crate::settings::{AppSettings, SETTINGS_KEY};
use buro_conversations::Store;
use buro_core::{Capability, RuntimeKind};
use buro_hardware::{HardwareProfile, HardwareProfiler};
use buro_image::SdCppEngine;
use buro_llama::LlamaEngine;
use buro_model_manager::DownloadManager;
use buro_model_registry::ModelRegistry;
use buro_runtime::{InstalledModel, OllamaAdapter, RuntimeAdapter};
use buro_speech::WhisperEngine;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use tokio_util::sync::CancellationToken;

pub struct AppPaths {
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
    pub db_path: PathBuf,
    pub registry_cache: PathBuf,
}

pub struct AppState {
    pub paths: AppPaths,
    store: Mutex<Store>,
    hardware: RwLock<Option<HardwareProfile>>,
    pub registry: Arc<RwLock<ModelRegistry>>,
    /// Image generation engine (stable-diffusion.cpp).
    pub image: Arc<SdCppEngine>,
    /// Speech-to-text engine (whisper.cpp).
    pub speech: Arc<WhisperEngine>,
    pub ollama: Arc<OllamaAdapter>,
    /// BURO's own chat engine (llama.cpp), used when Ollama is absent.
    pub llamacpp: Arc<LlamaEngine>,
    pub downloads: DownloadManager,
    /// Cancellation tokens of in-flight generations, by conversation id.
    pub generations: Mutex<HashMap<String, CancellationToken>>,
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
    /// The BURO browser window (agent tools, skills and the panel).
    pub browser: Arc<buro_browser::SharedBrowser>,
    /// Last native file drop, claimable once by the UI.
    pub dropped: crate::attachments::PendingDrop,
}

/// An installed model together with the runtime that serves it.
#[derive(Debug, Clone)]
pub struct RuntimeModel {
    pub runtime: RuntimeKind,
    pub model: InstalledModel,
}

/// Capabilities BURO can execute end-to-end in this build. Others are routed
/// and reported, but marked as not implemented.
pub const IMPLEMENTED: [Capability; 12] = [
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
];

/// Reading files is allowed without asking (system and credential folders
/// stay blocked by the agent's path policy); everything else asks.
fn default_permissions() -> buro_permissions::PermissionsEngine {
    let mut p = buro_permissions::PermissionsEngine::new();
    let _ = p.grant(
        &buro_permissions::PermissionRequest {
            permission: buro_permissions::Permission::FilesystemRead,
            conversation_id: None,
            target: String::new(),
        },
        buro_permissions::GrantScope::Always,
    );
    p
}

///  behaves as if Ollama were not installed
/// (tests of the first run on machines that have it).
pub fn ollama_disabled() -> bool {
    std::env::var("BURO_CHAT_RUNTIME").ok().as_deref() == Some("llamacpp")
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
        Self {
            image,
            speech,
            paths,
            store: Mutex::new(store),
            hardware: RwLock::new(hardware),
            registry,
            ollama: Arc::new(OllamaAdapter::from_env()),
            llamacpp,
            downloads: DownloadManager::new(),
            generations: Mutex::new(HashMap::new()),
            staged: Mutex::new(HashMap::new()),
            permissions: Mutex::new(default_permissions()),
            approvals: Default::default(),
            telegram: Default::default(),
            browser,
            dropped: crate::attachments::PendingDrop::default(),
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

    pub fn settings(&self) -> CmdResult<AppSettings> {
        Ok(self
            .store()?
            .get_setting::<AppSettings>(SETTINGS_KEY)?
            .unwrap_or_default())
    }

    pub fn save_settings(&self, s: &AppSettings) -> CmdResult<()> {
        self.store()?.set_setting(SETTINGS_KEY, s)?;
        Ok(())
    }

    /// Text runtime adapter. Image runtimes are not `RuntimeAdapter`s.
    pub fn adapter(&self, kind: RuntimeKind) -> CmdResult<Arc<dyn RuntimeAdapter>> {
        match kind {
            RuntimeKind::Ollama => Ok(self.ollama.clone()),
            RuntimeKind::LlamaCpp => Ok(self.llamacpp.clone()),
            RuntimeKind::SdCpp | RuntimeKind::WhisperCpp => Err(CommandError::new(
                "unsupported",
                "Operação não disponível para este motor.",
            )),
        }
    }

    /// Runtime that runs chat models: Ollama when it is installed (it may
    /// already hold the user's models), otherwise BURO's own llama.cpp
    /// engine. `BURO_CHAT_RUNTIME=llamacpp|ollama` forces one.
    pub async fn chat_runtime(&self) -> RuntimeKind {
        if ollama_disabled() {
            return RuntimeKind::LlamaCpp;
        }
        if std::env::var("BURO_CHAT_RUNTIME").ok().as_deref() == Some("ollama") {
            return RuntimeKind::Ollama;
        }
        if self.ollama.detect().await.installed {
            RuntimeKind::Ollama
        } else {
            RuntimeKind::LlamaCpp
        }
    }

    /// Text runtime serving an installed model, from its name.
    pub fn text_adapter_for(&self, name: &str) -> Arc<dyn RuntimeAdapter> {
        if buro_llama::parse_ref(name).is_some() {
            self.llamacpp.clone()
        } else {
            self.ollama.clone()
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

    /// Directory where Ollama stores model blobs.
    pub fn ollama_models_dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("OLLAMA_MODELS").filter(|d| !d.is_empty()) {
            return PathBuf::from(dir);
        }
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        home.join(".ollama").join("models")
    }

    /// Free bytes on the volume holding `path`.
    pub async fn free_disk_at(&self, path: &std::path::Path) -> Option<u64> {
        let profile = self.hardware(false).await.ok()?;
        profile
            .storage_for_path(&path.to_string_lossy())
            .map(|s| s.available)
    }

    pub async fn free_disk_for_models(&self) -> Option<u64> {
        if self.chat_runtime().await == RuntimeKind::LlamaCpp {
            return self.free_disk_at(self.llamacpp.root()).await;
        }
        let profile = self.hardware(false).await.ok()?;
        let dir = Self::ollama_models_dir();
        profile
            .storage_for_path(&dir.to_string_lossy())
            .map(|s| s.available)
    }

    /// Lists models from every runtime that is currently reachable.
    pub async fn installed_models(&self) -> Vec<RuntimeModel> {
        let mut out = Vec::new();
        for (kind, adapter) in [
            (
                RuntimeKind::Ollama,
                self.ollama.clone() as Arc<dyn RuntimeAdapter>,
            ),
            (
                RuntimeKind::LlamaCpp,
                self.llamacpp.clone() as Arc<dyn RuntimeAdapter>,
            ),
        ] {
            if kind == RuntimeKind::Ollama && ollama_disabled() {
                continue;
            }
            if !adapter.health_check().await {
                continue;
            }
            match adapter.list_models().await {
                Ok(models) => out.extend(models.into_iter().map(|model| RuntimeModel {
                    runtime: kind,
                    model,
                })),
                Err(e) => tracing::warn!(runtime = %kind, error = %e, "listing models failed"),
            }
        }
        out.extend(self.installed_image_models());
        out.extend(self.installed_speech_models());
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
        let reg = self.registry.read().ok()?;
        reg.match_install_ref(name).map(|(m, _)| m.context_length)
    }

    /// Capabilities of an installed model: from the registry when known.
    /// Unknown models (pulled outside BURO) are assumed to be chat models,
    /// except obvious embedding models.
    pub fn capabilities_of(&self, name: &str) -> Vec<Capability> {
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
        let mut caps: BTreeSet<Capability> = installed
            .iter()
            .flat_map(|m| self.capabilities_of(&m.model.name))
            .filter(|c| IMPLEMENTED.contains(c))
            .collect();
        // Every stable-diffusion.cpp image model can also edit (img2img).
        if caps.contains(&Capability::ImageGeneration) {
            caps.insert(Capability::ImageEditing);
        }
        caps
    }
}
