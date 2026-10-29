use crate::error::{CmdResult, CommandError};
use crate::settings::{AppSettings, SETTINGS_KEY};
use buro_conversations::Store;
use buro_core::{Capability, RuntimeKind};
use buro_hardware::{HardwareProfile, HardwareProfiler};
use buro_model_manager::DownloadManager;
use buro_model_registry::ModelRegistry;
use buro_runtime::{InstalledModel, LlamaCppAdapter, OllamaAdapter, RuntimeAdapter};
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
    pub registry: RwLock<ModelRegistry>,
    pub ollama: Arc<OllamaAdapter>,
    pub llamacpp: Arc<LlamaCppAdapter>,
    pub downloads: DownloadManager,
    /// Cancellation tokens of in-flight generations, by conversation id.
    pub generations: Mutex<HashMap<String, CancellationToken>>,
    pub http: reqwest::Client,
}

/// An installed model together with the runtime that serves it.
#[derive(Debug, Clone)]
pub struct RuntimeModel {
    pub runtime: RuntimeKind,
    pub model: InstalledModel,
}

/// Capabilities BURO can execute end-to-end in this build. Others are routed
/// and reported, but marked as not implemented.
pub const IMPLEMENTED: [Capability; 4] = [
    Capability::Chat,
    Capability::Reasoning,
    Capability::Coding,
    Capability::Tools,
];

impl AppState {
    pub fn new(paths: AppPaths, store: Store, registry: ModelRegistry) -> Self {
        let hardware = store
            .latest_hardware_profile::<HardwareProfile>()
            .ok()
            .flatten();
        Self {
            paths,
            store: Mutex::new(store),
            hardware: RwLock::new(hardware),
            registry: RwLock::new(registry),
            ollama: Arc::new(OllamaAdapter::from_env()),
            llamacpp: Arc::new(LlamaCppAdapter::from_env()),
            downloads: DownloadManager::new(),
            generations: Mutex::new(HashMap::new()),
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

    pub fn adapter(&self, kind: RuntimeKind) -> Arc<dyn RuntimeAdapter> {
        match kind {
            RuntimeKind::Ollama => self.ollama.clone(),
            RuntimeKind::LlamaCpp => self.llamacpp.clone(),
        }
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

    pub async fn free_disk_for_models(&self) -> Option<u64> {
        let profile = self.hardware(false).await.ok()?;
        let dir = Self::ollama_models_dir();
        profile
            .storage_for_path(&dir.to_string_lossy())
            .map(|s| s.available)
    }

    /// Lists models from every runtime that is currently reachable.
    pub async fn installed_models(&self) -> Vec<RuntimeModel> {
        let mut out = Vec::new();
        for kind in [RuntimeKind::Ollama, RuntimeKind::LlamaCpp] {
            let adapter = self.adapter(kind);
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
        out
    }

    /// Maximum context of an installed model, when the catalog knows it.
    pub fn model_max_context(&self, name: &str) -> Option<u32> {
        let reg = self.registry.read().ok()?;
        reg.match_ollama(name).map(|(m, _)| m.context_length)
    }

    /// Capabilities of an installed model: from the registry when known.
    /// Unknown models (pulled outside BURO) are assumed to be chat models,
    /// except obvious embedding models.
    pub fn capabilities_of(&self, name: &str) -> Vec<Capability> {
        if let Ok(reg) = self.registry.read() {
            if let Some((m, _)) = reg.match_ollama(name) {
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
        installed
            .iter()
            .flat_map(|m| self.capabilities_of(&m.model.name))
            .filter(|c| IMPLEMENTED.contains(c))
            .collect()
    }
}
