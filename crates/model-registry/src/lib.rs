//! Model registry.
//!
//! The registry describes models independently of the runtime that executes
//! them. The CURATED catalog ships inside the binary (`registry/models.json`)
//! and can be refreshed from a remote URL without an app update; the last
//! valid copy is cached on disk so BURO works fully offline.

use buro_core::{Capability, RuntimeKind};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Catalog bundled at compile time. Always valid (enforced by a unit test).
pub const BUNDLED_REGISTRY: &str = include_str!("../../../registry/models.json");

/// Highest schema version this build understands.
pub const SUPPORTED_SCHEMA: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("registry JSON is malformed: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("registry is invalid: {0}")]
    Invalid(String),
    #[error("registry schema {found} is newer than supported {supported}")]
    UnsupportedSchema { found: u32, supported: u32 },
    #[error("registry URL must use HTTPS: {0}")]
    InsecureUrl(String),
    #[error("network error while fetching registry: {0}")]
    Network(#[from] reqwest::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelSource {
    Curated,
    Community,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrustLevel {
    /// Metadata reviewed and the model exercised by BURO.
    Verified,
    /// Metadata reviewed by BURO, not exhaustively tested.
    Curated,
    /// Found on a provider; no BURO validation. The UI must warn.
    Community,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct License {
    pub id: String,
    pub name: String,
    pub url: Option<String>,
    pub commercial_use: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HuggingFaceRef {
    pub repo: String,
    pub file: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeRefs {
    /// Ollama model reference, e.g. `qwen3:8b`.
    pub ollama: Option<String>,
    /// GGUF file usable by llama.cpp.
    pub hugging_face: Option<HuggingFaceRef>,
    /// Multi-file image model run by stable-diffusion.cpp.
    #[serde(default)]
    pub sd_cpp: Option<SdCppRef>,
    /// Speech model run by whisper.cpp.
    #[serde(default)]
    pub whisper_cpp: Option<WhisperRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhisperRef {
    pub file: ModelFile,
}

/// One file of a multi-file model, pinned by size and sha256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFile {
    /// What the file is for: `diffusionModel`, `model`, `vae`, `llm`,
    /// `clipL`, `t5xxl`.
    pub role: String,
    /// Hugging Face repository.
    pub repo: String,
    /// Path inside the repository.
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// How to run an image model with stable-diffusion.cpp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdCppRef {
    pub files: Vec<ModelFile>,
    pub steps: u32,
    /// Passed verbatim to `--cfg-scale`.
    pub cfg_scale: String,
    pub width: u32,
    pub height: u32,
    pub sampler: Option<String>,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

pub const SD_CPP_REF_PREFIX: &str = "sdcpp:";
pub const WHISPER_REF_PREFIX: &str = "whisper:";

impl ModelVariant {
    /// Reference used to install / detect this variant: the Ollama tag, or
    /// `sdcpp:<model>/<variant>` for stable-diffusion.cpp models.
    pub fn install_ref(&self, model_id: &str) -> Option<String> {
        if let Some(o) = &self.runtime_refs.ollama {
            return Some(o.clone());
        }
        if self.runtime_refs.sd_cpp.is_some() {
            return Some(format!("{SD_CPP_REF_PREFIX}{model_id}/{}", self.id));
        }
        self.runtime_refs
            .whisper_cpp
            .as_ref()
            .map(|_| format!("{WHISPER_REF_PREFIX}{model_id}/{}", self.id))
    }
}

/// Compares install references: Ollama tags are case-insensitive and
/// `:latest` is implied; other references must match exactly.
pub fn same_install_ref(a: &str, b: &str) -> bool {
    let local = |r: &str| r.starts_with(SD_CPP_REF_PREFIX) || r.starts_with(WHISPER_REF_PREFIX);
    if local(a) || local(b) {
        a == b
    } else {
        normalize_ollama_ref(a) == normalize_ollama_ref(b)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelVariant {
    pub id: String,
    pub label: String,
    pub quantization: String,
    /// Bytes on disk.
    pub download_size: u64,
    /// Estimated memory (bytes) to run at the default context length,
    /// including KV cache and runtime overhead.
    pub memory_required: u64,
    pub runtime_refs: RuntimeRefs,
    #[serde(default)]
    pub default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareRequirements {
    /// Minimum total memory (VRAM + RAM) the smallest variant needs.
    pub min_memory: u64,
    pub gpu_recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDescriptor {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub source: ModelSource,
    pub family: String,
    pub version: String,
    /// Short user-facing description (pt-BR).
    pub description: String,
    pub capabilities: Vec<Capability>,
    pub variants: Vec<ModelVariant>,
    pub license: License,
    /// Total parameter count.
    pub parameters: u64,
    /// Active parameters per token for mixture-of-experts models.
    pub active_parameters: Option<u64>,
    pub context_length: u32,
    pub supported_runtimes: Vec<RuntimeKind>,
    pub hardware_requirements: HardwareRequirements,
    /// BURO editorial quality score, 1–10, relative within a capability.
    pub quality: u8,
    pub trust_level: TrustLevel,
    #[serde(default)]
    pub tags: Vec<String>,
    pub last_updated: String,
}

impl ModelDescriptor {
    pub fn has(&self, cap: Capability) -> bool {
        self.capabilities.contains(&cap)
    }

    pub fn default_variant(&self) -> Option<&ModelVariant> {
        self.variants
            .iter()
            .find(|v| v.default)
            .or_else(|| self.variants.first())
    }

    /// Finds the variant whose Ollama reference matches an installed model
    /// name. Ollama reports `name:latest` for untagged pulls.
    pub fn variant_for_ollama(&self, installed: &str) -> Option<&ModelVariant> {
        let wanted = normalize_ollama_ref(installed);
        self.variants.iter().find(|v| {
            v.runtime_refs
                .ollama
                .as_deref()
                .is_some_and(|r| normalize_ollama_ref(r) == wanted)
        })
    }
}

pub fn normalize_ollama_ref(r: &str) -> String {
    let r = r.trim().to_ascii_lowercase();
    if r.contains(':') {
        r
    } else {
        format!("{r}:latest")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryDocument {
    pub schema: u32,
    /// Monotonic catalog version; higher replaces lower.
    pub version: u64,
    pub updated_at: String,
    pub models: Vec<ModelDescriptor>,
}

impl RegistryDocument {
    pub fn parse(json: &str) -> Result<Self, RegistryError> {
        let doc: RegistryDocument = serde_json::from_str(json)?;
        doc.validate()?;
        Ok(doc)
    }

    pub fn validate(&self) -> Result<(), RegistryError> {
        if self.schema > SUPPORTED_SCHEMA {
            return Err(RegistryError::UnsupportedSchema {
                found: self.schema,
                supported: SUPPORTED_SCHEMA,
            });
        }
        let mut ids = HashSet::new();
        for m in &self.models {
            if m.id.trim().is_empty() {
                return Err(RegistryError::Invalid("model with empty id".into()));
            }
            if !ids.insert(m.id.as_str()) {
                return Err(RegistryError::Invalid(format!(
                    "duplicate model id `{}`",
                    m.id
                )));
            }
            if m.capabilities.is_empty() {
                return Err(RegistryError::Invalid(format!(
                    "`{}` has no capabilities",
                    m.id
                )));
            }
            if m.variants.is_empty() {
                return Err(RegistryError::Invalid(format!(
                    "`{}` has no variants",
                    m.id
                )));
            }
            if !(1..=10).contains(&m.quality) {
                return Err(RegistryError::Invalid(format!(
                    "`{}` quality out of range",
                    m.id
                )));
            }
            let mut vids = HashSet::new();
            for v in &m.variants {
                if !vids.insert(v.id.as_str()) {
                    return Err(RegistryError::Invalid(format!(
                        "`{}` has duplicate variant `{}`",
                        m.id, v.id
                    )));
                }
                if v.download_size == 0 || v.memory_required < v.download_size {
                    return Err(RegistryError::Invalid(format!(
                        "`{}/{}` has inconsistent sizes",
                        m.id, v.id
                    )));
                }
                if let Some(sd) = &v.runtime_refs.sd_cpp {
                    let bad_file = sd.files.iter().any(|f| {
                        f.size == 0
                            || f.sha256.len() != 64
                            || f.repo.is_empty()
                            || f.path.contains("..")
                    });
                    if sd.files.is_empty() || bad_file {
                        return Err(RegistryError::Invalid(format!(
                            "`{}/{}` has invalid model files",
                            m.id, v.id
                        )));
                    }
                }
                let has_ref = v.runtime_refs.ollama.is_some()
                    || v.runtime_refs.hugging_face.is_some()
                    || v.runtime_refs.sd_cpp.is_some()
                    || v.runtime_refs.whisper_cpp.is_some();
                if !has_ref {
                    return Err(RegistryError::Invalid(format!(
                        "`{}/{}` has no runtime reference",
                        m.id, v.id
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Where the active catalog came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CatalogOrigin {
    Bundled,
    Cached,
}

#[derive(Debug, Clone)]
pub struct ModelRegistry {
    doc: RegistryDocument,
    origin: CatalogOrigin,
    cache_path: Option<PathBuf>,
}

impl ModelRegistry {
    /// Loads the newest valid catalog among the bundled copy and the on-disk
    /// cache. A corrupt cache is ignored (and logged), never fatal.
    pub fn load(cache_path: Option<PathBuf>) -> Result<Self, RegistryError> {
        let bundled = RegistryDocument::parse(BUNDLED_REGISTRY)?;
        let cached = cache_path.as_deref().and_then(|p| match read_cache(p) {
            Ok(doc) => doc,
            Err(err) => {
                tracing::warn!(%err, path = %p.display(), "ignoring invalid registry cache");
                None
            }
        });
        let (doc, origin) = match cached {
            Some(c) if c.version > bundled.version => (c, CatalogOrigin::Cached),
            _ => (bundled, CatalogOrigin::Bundled),
        };
        Ok(Self {
            doc,
            origin,
            cache_path,
        })
    }

    pub fn from_document(doc: RegistryDocument) -> Self {
        Self {
            doc,
            origin: CatalogOrigin::Bundled,
            cache_path: None,
        }
    }

    pub fn models(&self) -> &[ModelDescriptor] {
        &self.doc.models
    }

    pub fn version(&self) -> u64 {
        self.doc.version
    }

    pub fn updated_at(&self) -> &str {
        &self.doc.updated_at
    }

    pub fn origin(&self) -> CatalogOrigin {
        self.origin
    }

    pub fn get(&self, id: &str) -> Option<&ModelDescriptor> {
        self.doc.models.iter().find(|m| m.id == id)
    }

    pub fn with_capability(&self, cap: Capability) -> impl Iterator<Item = &ModelDescriptor> {
        self.doc.models.iter().filter(move |m| m.has(cap))
    }

    /// Resolves an install reference (any runtime) to descriptor + variant.
    pub fn match_install_ref(&self, reference: &str) -> Option<(&ModelDescriptor, &ModelVariant)> {
        self.doc.models.iter().find_map(|m| {
            m.variants
                .iter()
                .find(|v| {
                    v.install_ref(&m.id)
                        .is_some_and(|r| same_install_ref(&r, reference))
                })
                .map(|v| (m, v))
        })
    }

    /// Resolves an installed Ollama model to its descriptor and variant.
    pub fn match_ollama(&self, installed: &str) -> Option<(&ModelDescriptor, &ModelVariant)> {
        self.doc
            .models
            .iter()
            .find_map(|m| m.variant_for_ollama(installed).map(|v| (m, v)))
    }

    /// Fetches a catalog from `url`, validates it and adopts it when newer.
    /// Returns `true` when the active catalog changed.
    pub async fn update_from_url(
        &mut self,
        client: &reqwest::Client,
        url: &str,
    ) -> Result<bool, RegistryError> {
        if !is_allowed_url(url) {
            return Err(RegistryError::InsecureUrl(url.to_string()));
        }
        let body = client
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let doc = RegistryDocument::parse(&body)?;
        if doc.version <= self.doc.version {
            return Ok(false);
        }
        if let Some(path) = &self.cache_path {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, &body)?;
            std::fs::rename(&tmp, path)?;
        }
        tracing::info!(
            from = self.doc.version,
            to = doc.version,
            "model registry updated"
        );
        self.doc = doc;
        self.origin = CatalogOrigin::Cached;
        Ok(true)
    }
}

/// HTTPS only; plain HTTP is accepted for loopback so tests and local
/// mirrors work.
fn is_allowed_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://")
        || lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://localhost")
}

fn read_cache(path: &Path) -> Result<Option<RegistryDocument>, RegistryError> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(Some(RegistryDocument::parse(&s)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_registry_is_valid() {
        let doc = RegistryDocument::parse(BUNDLED_REGISTRY).expect("bundled registry must parse");
        assert!(doc.models.len() >= 10);
        assert!(doc.models.iter().any(|m| m.has(Capability::Chat)));
        for m in &doc.models {
            assert!(m.default_variant().is_some(), "{} needs a variant", m.id);
            assert_eq!(
                m.source,
                ModelSource::Curated,
                "{} bundled must be curated",
                m.id
            );
        }
    }

    fn minimal(version: u64) -> String {
        format!(
            r#"{{"schema":1,"version":{version},"updatedAt":"2026-10-01","models":[{{
            "id":"x","name":"X","provider":"p","source":"curated","family":"f","version":"1",
            "description":"d","capabilities":["CHAT"],
            "variants":[{{"id":"q4","label":"Q4","quantization":"Q4_K_M","downloadSize":100,"memoryRequired":200,
              "runtimeRefs":{{"ollama":"x:1b"}},"default":true}}],
            "license":{{"id":"mit","name":"MIT","url":null,"commercialUse":true}},
            "parameters":1000,"activeParameters":null,"contextLength":4096,"supportedRuntimes":["ollama"],
            "hardwareRequirements":{{"minMemory":200,"gpuRecommended":false}},
            "quality":5,"trustLevel":"curated","tags":[],"lastUpdated":"2026-10-01"}}]}}"#
        )
    }

    #[test]
    fn rejects_duplicate_ids() {
        let mut doc = RegistryDocument::parse(&minimal(1)).unwrap();
        let dup = doc.models[0].clone();
        doc.models.push(dup);
        assert!(matches!(doc.validate(), Err(RegistryError::Invalid(_))));
    }

    #[test]
    fn rejects_future_schema() {
        let json = minimal(1).replacen("\"schema\":1", "\"schema\":99", 1);
        assert!(matches!(
            RegistryDocument::parse(&json),
            Err(RegistryError::UnsupportedSchema { .. })
        ));
    }

    #[test]
    fn rejects_inconsistent_sizes() {
        let json = minimal(1).replace("\"memoryRequired\":200", "\"memoryRequired\":50");
        assert!(RegistryDocument::parse(&json).is_err());
    }

    #[test]
    fn rejects_malformed_json() {
        assert!(matches!(
            RegistryDocument::parse("{"),
            Err(RegistryError::Parse(_))
        ));
    }

    #[test]
    fn ollama_ref_matching_handles_latest() {
        let doc = RegistryDocument::parse(&minimal(1)).unwrap();
        let m = &doc.models[0];
        assert!(m.variant_for_ollama("X:1B").is_some());
        assert!(m.variant_for_ollama("x").is_none());
        assert_eq!(normalize_ollama_ref("llama3"), "llama3:latest");
    }

    #[test]
    fn corrupt_cache_falls_back_to_bundled() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models.json");
        std::fs::write(&path, "not json").unwrap();
        let reg = ModelRegistry::load(Some(path)).unwrap();
        assert_eq!(reg.origin(), CatalogOrigin::Bundled);
    }

    #[test]
    fn newer_cache_wins() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models.json");
        std::fs::write(&path, minimal(u64::MAX)).unwrap();
        let reg = ModelRegistry::load(Some(path)).unwrap();
        assert_eq!(reg.origin(), CatalogOrigin::Cached);
        assert_eq!(reg.models().len(), 1);
    }

    #[tokio::test]
    async fn remote_update_adopts_newer_and_persists() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(minimal(u64::MAX)))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("registry").join("models.json");
        let mut reg = ModelRegistry::load(Some(cache.clone())).unwrap();
        let client = reqwest::Client::new();
        let changed = reg
            .update_from_url(&client, &format!("{}/v1/models.json", server.uri()))
            .await
            .unwrap();
        assert!(changed);
        assert!(cache.exists());
        // Second call: same version, no change.
        let again = reg
            .update_from_url(&client, &format!("{}/v1/models.json", server.uri()))
            .await
            .unwrap();
        assert!(!again);
    }

    #[tokio::test]
    async fn remote_update_rejects_plain_http() {
        let mut reg = ModelRegistry::load(None).unwrap();
        let err = reg
            .update_from_url(&reqwest::Client::new(), "http://example.com/models.json")
            .await
            .unwrap_err();
        assert!(matches!(err, RegistryError::InsecureUrl(_)));
    }
}
