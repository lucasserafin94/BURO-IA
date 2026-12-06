//! Model registry.
//!
//! The registry describes models independently of the runtime that executes
//! them. The CURATED catalog ships inside the binary (`registry/models.json`)
//! and can be refreshed from the official remote URL without an app update;
//! the last valid copy is cached on disk so BURO works fully offline.
//!
//! A remote catalog decides which files are downloaded and how image models
//! are run, so it is only trusted when it carries a valid minisign
//! (Ed25519) signature from the key embedded in [`OFFICIAL_REMOTE`]. While
//! no key is configured, remote updates are disabled (fail-closed) and only
//! the bundled catalog is used. See `docs/security.md`.

use buro_core::{Capability, RuntimeKind};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Catalog bundled at compile time. Always valid (enforced by a unit test).
pub const BUNDLED_REGISTRY: &str = include_str!("../../../registry/models.json");

/// Highest schema version this build understands.
pub const SUPPORTED_SCHEMA: u32 = 1;

/// Where signed catalog updates come from and the key that signs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteCatalog {
    /// HTTPS URL of `models.json`; the signature is fetched from
    /// `<url>.minisig`.
    pub url: &'static str,
    /// Minisign public key: the base64 line of `minisign.pub`
    /// (starts with `RW`).
    pub public_key: &'static str,
}

/// Official signed catalog. `None` disables remote updates and ignores any
/// cached catalog, so BURO runs on the bundled catalog only.
///
/// TODO(maintainer): generate the release key with `minisign -G`, then set
/// e.g. `Some(RemoteCatalog { url: "https://…/registry/v1/models.json",
/// public_key: "RW…" })`. Never commit the secret key. See
/// `docs/security.md` ("Catálogo remoto assinado").
pub const OFFICIAL_REMOTE: Option<RemoteCatalog> = None;

/// True when this build can fetch signed catalog updates.
pub fn remote_updates_enabled() -> bool {
    OFFICIAL_REMOTE.is_some()
}

/// Largest catalog (or signature) accepted from the network.
const MAX_REMOTE_BYTES: usize = 8 * 1024 * 1024;

/// stable-diffusion.cpp flags a catalog may add through `extraArgs`. Only
/// value-less switches that change where work runs; anything else (paths,
/// output files, arbitrary options) is dropped.
pub const ALLOWED_SD_EXTRA_ARGS: &[&str] = &[
    "--clip-on-cpu",
    "--vae-on-cpu",
    "--vae-tiling",
    "--diffusion-fa",
];

/// True when `arg` may be passed to sd-cli from a catalog.
pub fn is_allowed_sd_extra_arg(arg: &str) -> bool {
    ALLOWED_SD_EXTRA_ARGS.contains(&arg)
}

/// Flags that take a value, each with the only values accepted. Video
/// models (Wan 2.2) need these; paths, output files and free-form options
/// are never accepted.
fn valued_sd_arg_ok(flag: &str, value: &str) -> bool {
    let int_in = |lo: u32, hi: u32| value.parse::<u32>().is_ok_and(|n| (lo..=hi).contains(&n));
    match flag {
        "-M" | "--mode" => matches!(value, "vid_gen" | "img_gen"),
        "--video-frames" => int_in(1, 241),
        "--fps" => int_in(1, 60),
        "--flow-shift" => value
            .parse::<f32>()
            .is_ok_and(|f| f.is_finite() && (0.0..=20.0).contains(&f)),
        _ => false,
    }
}

/// The catalog arguments that may reach sd-cli: allowlisted switches, and
/// allowlisted flags followed by a valid value. Everything else is dropped
/// (a flag with a bad value drops the value too).
pub fn sanitize_sd_extra_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if is_allowed_sd_extra_arg(a) {
            out.push(args[i].clone());
            i += 1;
        } else if let Some(v) = args.get(i + 1).filter(|v| valued_sd_arg_ok(a, v)) {
            out.push(args[i].clone());
            out.push(v.clone());
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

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
    #[error("remote catalog updates are disabled in this build (no signing key configured)")]
    RemoteDisabled,
    #[error("registry signature is missing or invalid: {0}")]
    BadSignature(String),
    #[error("registry download is too large")]
    TooLarge,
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

/// GGUF weights on Hugging Face, run by llama.cpp. Size and sha256 pin the
/// exact file: BURO refuses to download an unpinned one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HuggingFaceRef {
    pub repo: String,
    pub file: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
    /// Vision projector in the same repository (multimodal models).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mmproj: Option<HuggingFaceFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HuggingFaceFile {
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

impl HuggingFaceRef {
    /// True when every file is pinned by size and a well-formed sha256.
    pub fn is_pinned(&self) -> bool {
        let ok = |sha: &str| sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit());
        let path_ok = |f: &str| !f.is_empty() && !f.contains("..") && !f.contains('\\');
        self.size.is_some_and(|s| s > 0)
            && self.sha256.as_deref().is_some_and(ok)
            && path_ok(&self.file)
            && !self.repo.is_empty()
            && !self.repo.contains("..")
            && self
                .mmproj
                .as_ref()
                .is_none_or(|m| m.size > 0 && ok(&m.sha256) && path_ok(&m.file))
    }

    /// Bytes to download (weights + projector).
    pub fn total_size(&self) -> u64 {
        self.size.unwrap_or(0) + self.mmproj.as_ref().map(|m| m.size).unwrap_or(0)
    }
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
    /// Voice run by Piper (text-to-speech).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piper: Option<PiperRef>,
}

/// A Piper voice: the ONNX model and its JSON config, both pinned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PiperRef {
    pub model: ModelFile,
    pub config: ModelFile,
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
    /// What the file is for: `diffusionModel`, `model`, `vae`, `audioVae`, `llm`,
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
pub const LLAMACPP_REF_PREFIX: &str = "llamacpp:";
pub const PIPER_REF_PREFIX: &str = "piper:";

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
        if self.runtime_refs.whisper_cpp.is_some() {
            return Some(format!("{WHISPER_REF_PREFIX}{model_id}/{}", self.id));
        }
        if self.runtime_refs.piper.is_some() {
            return Some(format!("{PIPER_REF_PREFIX}{model_id}/{}", self.id));
        }
        self.llamacpp_ref(model_id)
    }

    /// `llamacpp:<model>/<variant>` when the variant has a GGUF on Hugging Face.
    pub fn llamacpp_ref(&self, model_id: &str) -> Option<String> {
        self.runtime_refs
            .hugging_face
            .as_ref()
            .map(|_| format!("{LLAMACPP_REF_PREFIX}{model_id}/{}", self.id))
    }

    /// True for chat models (Ollama tag or GGUF), as opposed to image or
    /// speech models.
    pub fn is_text(&self) -> bool {
        self.runtime_refs.ollama.is_some() || self.runtime_refs.hugging_face.is_some()
    }

    /// Install reference for a specific text runtime. Other runtimes keep
    /// their only reference.
    pub fn install_ref_for(&self, model_id: &str, runtime: RuntimeKind) -> Option<String> {
        match runtime {
            RuntimeKind::LlamaCpp if self.is_text() => self.llamacpp_ref(model_id),
            RuntimeKind::Ollama if self.is_text() => self.runtime_refs.ollama.clone(),
            _ => self.install_ref(model_id),
        }
    }

    /// Every reference this variant can be installed under.
    pub fn install_refs(&self, model_id: &str) -> Vec<String> {
        let mut v: Vec<String> = self.install_ref(model_id).into_iter().collect();
        if let Some(l) = self.llamacpp_ref(model_id) {
            if !v.contains(&l) {
                v.push(l);
            }
        }
        v
    }
}

/// Compares install references: Ollama tags are case-insensitive and
/// `:latest` is implied; other references must match exactly.
pub fn same_install_ref(a: &str, b: &str) -> bool {
    let local = |r: &str| {
        r.starts_with(SD_CPP_REF_PREFIX)
            || r.starts_with(WHISPER_REF_PREFIX)
            || r.starts_with(LLAMACPP_REF_PREFIX)
            || r.starts_with(PIPER_REF_PREFIX)
    };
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
    /// Estimated memory (bytes) to run at 4096 tokens of context,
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

    /// Keeps only the `extraArgs` [`sanitize_sd_extra_args`] accepts. Applied
    /// to every catalog that does not ship inside the binary.
    pub fn sanitize_untrusted(&mut self) {
        for m in &mut self.models {
            for v in &mut m.variants {
                if let Some(sd) = &mut v.runtime_refs.sd_cpp {
                    let before = sd.extra_args.len();
                    sd.extra_args = sanitize_sd_extra_args(&sd.extra_args);
                    if sd.extra_args.len() != before {
                        tracing::warn!(model = %m.id, variant = %v.id, "dropped non-allowlisted sd-cli arguments from catalog");
                    }
                }
            }
        }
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
                if let Some(hf) = &v.runtime_refs.hugging_face {
                    // Unpinned entries are tolerated (llama.cpp refuses to
                    // download them); malformed ones are not.
                    let partial = hf.size.is_some() || hf.sha256.is_some() || hf.mmproj.is_some();
                    if partial && !hf.is_pinned() {
                        return Err(RegistryError::Invalid(format!(
                            "`{}/{}` has an invalid Hugging Face file",
                            m.id, v.id
                        )));
                    }
                }
                let has_ref = v.runtime_refs.ollama.is_some()
                    || v.runtime_refs.hugging_face.is_some()
                    || v.runtime_refs.sd_cpp.is_some()
                    || v.runtime_refs.whisper_cpp.is_some()
                    || v.runtime_refs.piper.is_some();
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
    /// Minisign public key that remote catalogs and the cache must be
    /// signed with. `None` = remote catalogs are never trusted.
    trusted_key: Option<String>,
    /// Models the person added (Hugging Face or a local file). Kept apart
    /// from the official catalog and appended again after every update.
    custom: Vec<ModelDescriptor>,
}

impl ModelRegistry {
    /// Loads the newest valid catalog among the bundled copy and the on-disk
    /// cache, trusting the key in [`OFFICIAL_REMOTE`]. A corrupt or unsigned
    /// cache is ignored (and logged), never fatal.
    pub fn load(cache_path: Option<PathBuf>) -> Result<Self, RegistryError> {
        Self::load_with_key(cache_path, OFFICIAL_REMOTE.map(|r| r.public_key))
    }

    /// Like [`ModelRegistry::load`] with an explicit trusted public key.
    /// Without a key the cache is never used.
    pub fn load_with_key(
        cache_path: Option<PathBuf>,
        trusted_key: Option<&str>,
    ) -> Result<Self, RegistryError> {
        let bundled = RegistryDocument::parse(BUNDLED_REGISTRY)?;
        let cached = match (cache_path.as_deref(), trusted_key) {
            (Some(p), Some(key)) => match read_cache(p, key) {
                Ok(doc) => doc,
                Err(err) => {
                    tracing::warn!(%err, path = %p.display(), "ignoring invalid registry cache");
                    None
                }
            },
            _ => None,
        };
        let (doc, origin) = match cached {
            Some(c) if c.version > bundled.version => (c, CatalogOrigin::Cached),
            _ => (bundled, CatalogOrigin::Bundled),
        };
        Ok(Self {
            doc,
            origin,
            cache_path,
            trusted_key: trusted_key.map(String::from),
            custom: Vec::new(),
        })
    }

    pub fn from_document(doc: RegistryDocument) -> Self {
        Self {
            doc,
            origin: CatalogOrigin::Bundled,
            cache_path: None,
            trusted_key: None,
            custom: Vec::new(),
        }
    }

    /// Replaces the person's own models. They are always `Community` (the UI
    /// warns) and never take the id of an official model.
    pub fn set_custom(&mut self, models: Vec<ModelDescriptor>) {
        let old: HashSet<String> = self.custom.iter().map(|m| m.id.clone()).collect();
        self.doc.models.retain(|m| !old.contains(&m.id));
        let official: HashSet<String> = self.doc.models.iter().map(|m| m.id.clone()).collect();
        self.custom = models
            .into_iter()
            .filter(|m| !official.contains(&m.id))
            .map(|mut m| {
                m.source = ModelSource::Community;
                m.trust_level = TrustLevel::Community;
                m
            })
            .collect();
        self.doc.models.extend(self.custom.iter().cloned());
    }

    pub fn custom(&self) -> &[ModelDescriptor] {
        &self.custom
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
                    v.install_refs(&m.id)
                        .iter()
                        .any(|r| same_install_ref(r, reference))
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

    /// Fetches the official signed catalog and adopts it when newer.
    /// Fails with [`RegistryError::RemoteDisabled`] when this build has no
    /// signing key configured.
    pub async fn update_official(
        &mut self,
        client: &reqwest::Client,
    ) -> Result<bool, RegistryError> {
        let remote = OFFICIAL_REMOTE.ok_or(RegistryError::RemoteDisabled)?;
        self.update_from_url(client, remote.url).await
    }

    /// Fetches a catalog from `url` plus its minisign signature from
    /// `<url>.minisig`, verifies it with the trusted key, validates it and
    /// adopts it when newer. Returns `true` when the active catalog changed.
    pub async fn update_from_url(
        &mut self,
        client: &reqwest::Client,
        url: &str,
    ) -> Result<bool, RegistryError> {
        let key = self
            .trusted_key
            .clone()
            .ok_or(RegistryError::RemoteDisabled)?;
        if !is_allowed_url(url) {
            return Err(RegistryError::InsecureUrl(url.to_string()));
        }
        let body = fetch_limited(client, url).await?;
        let sig = fetch_limited(client, &format!("{url}.minisig"))
            .await
            .map_err(|e| match e {
                RegistryError::Network(e) => {
                    RegistryError::BadSignature(format!("could not fetch signature ({e})"))
                }
                other => other,
            })?;
        let sig = String::from_utf8(sig)
            .map_err(|_| RegistryError::BadSignature("signature is not text".into()))?;
        verify_signature(&key, &body, &sig)?;
        let text = std::str::from_utf8(&body)
            .map_err(|_| RegistryError::Invalid("catalog is not UTF-8".into()))?;
        let mut doc = RegistryDocument::parse(text)?;
        doc.sanitize_untrusted();
        if doc.version <= self.doc.version {
            return Ok(false);
        }
        if let Some(path) = &self.cache_path {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            // Signature first: a cache without a valid signature is ignored.
            let sig_path = signature_path(path);
            let tmp_sig = sig_path.with_extension("minisig.tmp");
            std::fs::write(&tmp_sig, &sig)?;
            std::fs::rename(&tmp_sig, &sig_path)?;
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
        // The person's models survive a catalog update.
        let custom = std::mem::take(&mut self.custom);
        self.set_custom(custom);
        Ok(true)
    }
}

async fn fetch_limited(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, RegistryError> {
    let resp = client.get(url).send().await?.error_for_status()?;
    if resp
        .content_length()
        .is_some_and(|n| n > MAX_REMOTE_BYTES as u64)
    {
        return Err(RegistryError::TooLarge);
    }
    let bytes = resp.bytes().await?;
    if bytes.len() > MAX_REMOTE_BYTES {
        return Err(RegistryError::TooLarge);
    }
    Ok(bytes.to_vec())
}

/// Verifies a minisign signature (prehashed Ed25519; legacy signatures are
/// refused) of `body` against the base64 public key.
pub fn verify_signature(
    public_key: &str,
    body: &[u8],
    signature: &str,
) -> Result<(), RegistryError> {
    let pk = minisign_verify::PublicKey::from_base64(public_key.trim())
        .map_err(|e| RegistryError::BadSignature(format!("invalid public key ({e})")))?;
    let sig = minisign_verify::Signature::decode(signature)
        .map_err(|e| RegistryError::BadSignature(e.to_string()))?;
    pk.verify(body, &sig, false)
        .map_err(|e| RegistryError::BadSignature(e.to_string()))
}

fn signature_path(cache: &Path) -> PathBuf {
    let mut name = cache.as_os_str().to_os_string();
    name.push(".minisig");
    PathBuf::from(name)
}

/// HTTPS only; plain HTTP is accepted for loopback hosts so tests and local
/// mirrors work. The host is compared after parsing, so
/// `http://127.0.0.1.evil.com` is refused.
fn is_allowed_url(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else {
        return false;
    };
    match u.scheme() {
        "https" => u.host().is_some(),
        "http" => match u.host_str() {
            Some(h) if h.eq_ignore_ascii_case("localhost") => true,
            Some(h) => h
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback()),
            None => false,
        },
        _ => false,
    }
}

/// Reads the cache and its `.minisig`; only a correctly signed cache is
/// used. Missing cache = `Ok(None)`.
fn read_cache(path: &Path, key: &str) -> Result<Option<RegistryDocument>, RegistryError> {
    let body = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let sig = std::fs::read_to_string(signature_path(path))
        .map_err(|e| RegistryError::BadSignature(format!("cache signature unreadable ({e})")))?;
    verify_signature(key, &body, &sig)?;
    let text = std::str::from_utf8(&body)
        .map_err(|_| RegistryError::Invalid("catalog is not UTF-8".into()))?;
    let mut doc = RegistryDocument::parse(text)?;
    doc.sanitize_untrusted();
    Ok(Some(doc))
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

    #[test]
    fn custom_models_are_community_and_never_replace_official_ones() {
        let mut reg = ModelRegistry::from_document(
            RegistryDocument::parse(BUNDLED_REGISTRY).expect("bundled"),
        );
        let official = reg.models().len();
        let mut mine = reg.get("qwen3-4b").expect("qwen3-4b").clone();
        mine.id = "hf-meu-modelo".into();
        mine.trust_level = TrustLevel::Curated;
        let clash = reg.get("gemma3-4b").expect("gemma3-4b").clone();
        reg.set_custom(vec![mine, clash]);
        assert_eq!(
            reg.models().len(),
            official + 1,
            "an official id is not taken"
        );
        let m = reg.get("hf-meu-modelo").expect("added");
        assert_eq!(m.trust_level, TrustLevel::Community);
        assert_eq!(m.source, ModelSource::Community);
        assert!(reg
            .match_install_ref("llamacpp:hf-meu-modelo/q4_k_m")
            .is_some());
        reg.set_custom(Vec::new());
        assert_eq!(reg.models().len(), official, "removed again");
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
    fn llamacpp_refs_resolve_alongside_ollama_tags() {
        let json = minimal(1).replace(
            r#""runtimeRefs":{"ollama":"x:1b"}"#,
            &format!(
                r#""runtimeRefs":{{"ollama":"x:1b","huggingFace":{{"repo":"o/r","file":"x.gguf","size":10,"sha256":"{}"}}}}"#,
                "a".repeat(64)
            ),
        );
        let reg = ModelRegistry::from_document(RegistryDocument::parse(&json).unwrap());
        let v = &reg.models()[0].variants[0];
        assert_eq!(v.install_ref("x").as_deref(), Some("x:1b"));
        assert_eq!(
            v.install_ref_for("x", RuntimeKind::LlamaCpp).as_deref(),
            Some("llamacpp:x/q4")
        );
        assert_eq!(
            v.install_ref_for("x", RuntimeKind::Ollama).as_deref(),
            Some("x:1b")
        );
        assert!(reg.match_install_ref("llamacpp:x/q4").is_some());
        assert!(reg.match_install_ref("x:1b").is_some());
        assert!(!same_install_ref("llamacpp:x/q4", "LLAMACPP:X/Q4"));
        assert!(v.runtime_refs.hugging_face.as_ref().unwrap().is_pinned());
    }

    #[test]
    fn rejects_malformed_hugging_face_pins() {
        let json = minimal(1).replace(
            r#""runtimeRefs":{"ollama":"x:1b"}"#,
            r#""runtimeRefs":{"huggingFace":{"repo":"o/r","file":"../x.gguf","size":10,"sha256":"zz"}}"#,
        );
        assert!(RegistryDocument::parse(&json).is_err());
    }

    #[test]
    fn bundled_gguf_files_are_pinned() {
        let doc = RegistryDocument::parse(BUNDLED_REGISTRY).unwrap();
        let mut pinned = 0;
        for m in &doc.models {
            for v in &m.variants {
                if let Some(hf) = &v.runtime_refs.hugging_face {
                    assert!(hf.is_pinned(), "{}/{} is not pinned", m.id, v.id);
                    assert!(
                        m.supported_runtimes.contains(&RuntimeKind::LlamaCpp),
                        "{} has a GGUF but does not list llama.cpp",
                        m.id
                    );
                    pinned += 1;
                }
            }
        }
        assert!(pinned >= 20, "only {pinned} GGUF variants");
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

    /// Ephemeral minisign key generated per test run; nothing secret is
    /// stored in the repository.
    struct TestKey {
        public: String,
        secret: minisign::SecretKey,
    }

    fn test_key() -> TestKey {
        let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        TestKey {
            public: kp.pk.to_base64(),
            secret: kp.sk,
        }
    }

    fn sign(key: &TestKey, body: &str) -> String {
        minisign::sign(
            None,
            &key.secret,
            std::io::Cursor::new(body.as_bytes()),
            None,
            None,
        )
        .unwrap()
        .into_string()
    }

    fn write_cache(dir: &Path, body: &str, sig: Option<&str>) -> PathBuf {
        let path = dir.join("models.json");
        std::fs::write(&path, body).unwrap();
        if let Some(sig) = sig {
            std::fs::write(signature_path(&path), sig).unwrap();
        }
        path
    }

    /// Bundled catalog with a huge version and extra sd-cli arguments.
    fn remote_with_extra_args(args: &[&str]) -> String {
        let mut v: serde_json::Value = serde_json::from_str(BUNDLED_REGISTRY).unwrap();
        v["version"] = serde_json::json!(u64::MAX);
        for m in v["models"].as_array_mut().unwrap() {
            for var in m["variants"].as_array_mut().unwrap() {
                let sd = &mut var["runtimeRefs"]["sdCpp"];
                if sd.is_object() {
                    sd["extraArgs"] = serde_json::json!(args);
                }
            }
        }
        serde_json::to_string(&v).unwrap()
    }

    fn sd_args(reg: &ModelRegistry) -> Vec<String> {
        reg.models()
            .iter()
            .flat_map(|m| &m.variants)
            .filter_map(|v| v.runtime_refs.sd_cpp.as_ref())
            .flat_map(|sd| sd.extra_args.clone())
            .collect()
    }

    #[test]
    fn bundled_extra_args_are_allowlisted() {
        let doc = RegistryDocument::parse(BUNDLED_REGISTRY).unwrap();
        for m in &doc.models {
            for v in &m.variants {
                if let Some(sd) = &v.runtime_refs.sd_cpp {
                    assert_eq!(
                        sanitize_sd_extra_args(&sd.extra_args),
                        sd.extra_args,
                        "{}: catalog arguments not allowlisted",
                        m.id
                    );
                }
            }
        }
    }

    #[test]
    fn official_remote_is_disabled_until_a_key_is_configured() {
        // Fail-closed default: no key shipped in the repo.
        assert!(!remote_updates_enabled());
        assert!(OFFICIAL_REMOTE.is_none());
    }

    #[test]
    fn url_policy() {
        assert!(is_allowed_url("https://example.com/models.json"));
        assert!(is_allowed_url("http://127.0.0.1:8080/models.json"));
        assert!(is_allowed_url("http://localhost/models.json"));
        assert!(!is_allowed_url("http://example.com/models.json"));
        assert!(!is_allowed_url("http://127.0.0.1.evil.com/models.json"));
        assert!(!is_allowed_url("http://localhost.evil.com/models.json"));
        assert!(!is_allowed_url("file:///etc/passwd"));
        assert!(!is_allowed_url("not a url"));
    }

    #[test]
    fn corrupt_cache_falls_back_to_bundled() {
        let key = test_key();
        let dir = tempfile::tempdir().unwrap();
        let path = write_cache(dir.path(), "not json", Some(&sign(&key, "not json")));
        let reg = ModelRegistry::load_with_key(Some(path), Some(&key.public)).unwrap();
        assert_eq!(reg.origin(), CatalogOrigin::Bundled);
    }

    #[test]
    fn newer_signed_cache_wins() {
        let key = test_key();
        let dir = tempfile::tempdir().unwrap();
        let body = minimal(u64::MAX);
        let path = write_cache(dir.path(), &body, Some(&sign(&key, &body)));
        let reg = ModelRegistry::load_with_key(Some(path), Some(&key.public)).unwrap();
        assert_eq!(reg.origin(), CatalogOrigin::Cached);
        assert_eq!(reg.models().len(), 1);
    }

    #[test]
    fn unsigned_or_tampered_cache_is_ignored() {
        let key = test_key();
        let dir = tempfile::tempdir().unwrap();
        let body = minimal(u64::MAX);
        // Unsigned cache (e.g. written by 0.2.0).
        let path = write_cache(dir.path(), &body, None);
        let reg = ModelRegistry::load_with_key(Some(path.clone()), Some(&key.public)).unwrap();
        assert_eq!(reg.origin(), CatalogOrigin::Bundled);
        // Signature of different content.
        std::fs::write(signature_path(&path), sign(&key, &minimal(1))).unwrap();
        let reg = ModelRegistry::load_with_key(Some(path.clone()), Some(&key.public)).unwrap();
        assert_eq!(reg.origin(), CatalogOrigin::Bundled);
        // Valid signature but no key configured: the cache is never used.
        std::fs::write(signature_path(&path), sign(&key, &body)).unwrap();
        let reg = ModelRegistry::load_with_key(Some(path), None).unwrap();
        assert_eq!(reg.origin(), CatalogOrigin::Bundled);
    }

    #[test]
    fn signature_from_another_key_is_rejected() {
        let key = test_key();
        let other = test_key();
        let body = minimal(2);
        let err = verify_signature(&key.public, body.as_bytes(), &sign(&other, &body)).unwrap_err();
        assert!(matches!(err, RegistryError::BadSignature(_)));
        assert!(verify_signature(&key.public, body.as_bytes(), "garbage").is_err());
        assert!(verify_signature(&key.public, body.as_bytes(), &sign(&key, &body)).is_ok());
    }

    async fn serve(body: &str, sig: Option<&str>) -> wiremock::MockServer {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;
        let sig_resp = match sig {
            Some(sig) => ResponseTemplate::new(200).set_body_string(sig),
            None => ResponseTemplate::new(404),
        };
        Mock::given(method("GET"))
            .and(path("/v1/models.json.minisig"))
            .respond_with(sig_resp)
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn remote_update_adopts_newer_signed_and_persists() {
        let key = test_key();
        let body = minimal(u64::MAX);
        let server = serve(&body, Some(&sign(&key, &body))).await;
        let url = format!("{}/v1/models.json", server.uri());

        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("registry").join("models.json");
        let mut reg = ModelRegistry::load_with_key(Some(cache.clone()), Some(&key.public)).unwrap();
        let client = reqwest::Client::new();
        assert!(reg.update_from_url(&client, &url).await.unwrap());
        assert!(cache.exists());
        assert!(signature_path(&cache).exists());
        // Second call: same version, no change.
        assert!(!reg.update_from_url(&client, &url).await.unwrap());
        // The persisted cache verifies on the next start.
        let reloaded = ModelRegistry::load_with_key(Some(cache), Some(&key.public)).unwrap();
        assert_eq!(reloaded.origin(), CatalogOrigin::Cached);
    }

    #[tokio::test]
    async fn remote_update_rejects_missing_signature() {
        let key = test_key();
        let server = serve(&minimal(u64::MAX), None).await;
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("models.json");
        let mut reg = ModelRegistry::load_with_key(Some(cache.clone()), Some(&key.public)).unwrap();
        let err = reg
            .update_from_url(
                &reqwest::Client::new(),
                &format!("{}/v1/models.json", server.uri()),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, RegistryError::BadSignature(_)), "{err:?}");
        assert_eq!(reg.origin(), CatalogOrigin::Bundled);
        assert!(!cache.exists());
    }

    #[tokio::test]
    async fn remote_update_rejects_invalid_signature() {
        let key = test_key();
        let body = minimal(u64::MAX);
        // Signed by the right key, but the served body was tampered with.
        let sig = sign(&key, &body);
        let tampered = body.replace("\"name\":\"X\"", "\"name\":\"Evil\"");
        let server = serve(&tampered, Some(&sig)).await;
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("models.json");
        let mut reg = ModelRegistry::load_with_key(Some(cache.clone()), Some(&key.public)).unwrap();
        let err = reg
            .update_from_url(
                &reqwest::Client::new(),
                &format!("{}/v1/models.json", server.uri()),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, RegistryError::BadSignature(_)), "{err:?}");
        assert_eq!(reg.origin(), CatalogOrigin::Bundled);
        assert!(!cache.exists());
    }

    #[test]
    fn video_flags_need_valid_values() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let wan = v(&[
            "-M",
            "vid_gen",
            "--video-frames",
            "49",
            "--fps",
            "16",
            "--flow-shift",
            "5.0",
            "--vae-tiling",
        ]);
        assert_eq!(sanitize_sd_extra_args(&wan), wan);
        assert_eq!(
            sanitize_sd_extra_args(&v(&[
                "-M",
                "convert",
                "--fps",
                "9999",
                "--video-frames",
                r"C:\x",
                "--output",
                "a.png",
                "--vae-tiling"
            ])),
            v(&["--vae-tiling"])
        );
    }

    #[tokio::test]
    async fn remote_update_strips_non_allowlisted_extra_args() {
        let key = test_key();
        let body = remote_with_extra_args(&[
            "--clip-on-cpu",
            "--output",
            "C:\\Windows\\evil.png",
            "--lora-model-dir",
            "..",
        ]);
        let server = serve(&body, Some(&sign(&key, &body))).await;
        let mut reg = ModelRegistry::load_with_key(None, Some(&key.public)).unwrap();
        assert!(reg
            .update_from_url(
                &reqwest::Client::new(),
                &format!("{}/v1/models.json", server.uri())
            )
            .await
            .unwrap());
        let args = sd_args(&reg);
        assert!(!args.is_empty());
        assert!(args.iter().all(|a| a == "--clip-on-cpu"), "{args:?}");
    }

    #[tokio::test]
    async fn remote_update_is_disabled_without_key() {
        let mut reg = ModelRegistry::load_with_key(None, None).unwrap();
        let client = reqwest::Client::new();
        let err = reg
            .update_from_url(&client, "https://example.com/models.json")
            .await
            .unwrap_err();
        assert!(matches!(err, RegistryError::RemoteDisabled));
        let err = reg.update_official(&client).await.unwrap_err();
        assert!(matches!(err, RegistryError::RemoteDisabled));
    }

    #[tokio::test]
    async fn remote_update_rejects_plain_http() {
        let key = test_key();
        let mut reg = ModelRegistry::load_with_key(None, Some(&key.public)).unwrap();
        let err = reg
            .update_from_url(&reqwest::Client::new(), "http://example.com/models.json")
            .await
            .unwrap_err();
        assert!(matches!(err, RegistryError::InsecureUrl(_)));
    }
}
