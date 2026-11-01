//! Model recommendation engine.
//!
//! Scores every variant of every model that offers the requested capability
//! against the real hardware profile. Fit is decided by memory placement
//! (GPU / hybrid / CPU), compute backend, disk space and runtime support —
//! never by parameter count alone.

use buro_core::{Capability, RuntimeKind};
use buro_hardware::{Backend, HardwareProfile};
use buro_model_registry::{same_install_ref, ModelDescriptor, ModelVariant};
use serde::Serialize;

/// Fraction of dedicated VRAM a runtime can realistically fill.
const DEDICATED_VRAM_USABLE: f64 = 0.95;
/// Fraction of system RAM that can host model weights without starving the OS.
const RAM_USABLE: f64 = 0.70;
/// Above this the machine would likely swap.
const RAM_HARD_LIMIT: f64 = 0.90;
/// Margin over the download size required on disk.
const DISK_MARGIN: f64 = 1.05;
/// Active parameter count (billions) still pleasant on CPU.
const CPU_FRIENDLY_ACTIVE_B: f64 = 4.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Rating {
    Incompatible,
    NotRecommended,
    Slow,
    Compatible,
    Good,
    Excellent,
}

impl Rating {
    fn base_score(self) -> f64 {
        match self {
            Rating::Excellent => 100.0,
            Rating::Good => 90.0,
            Rating::Compatible => 55.0,
            Rating::Slow => 30.0,
            Rating::NotRecommended => 10.0,
            Rating::Incompatible => 0.0,
        }
    }

    pub fn is_usable(self) -> bool {
        self >= Rating::Slow
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Placement {
    Gpu,
    Hybrid,
    Cpu,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReasonCode {
    FitsInGpu,
    PartialGpuOffload,
    CpuOnly,
    TightMemory,
    InsufficientMemory,
    InsufficientDisk,
    RuntimeUnavailable,
    AlreadyInstalled,
    MixtureOfExperts,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recommendation {
    pub model_id: String,
    pub model_name: String,
    pub variant_id: String,
    pub variant_label: String,
    pub ollama_ref: Option<String>,
    /// Reference passed to the installer (any runtime).
    pub install_ref: Option<String>,
    pub rating: Rating,
    pub placement: Placement,
    pub score: f64,
    pub download_size: u64,
    pub memory_required: u64,
    pub installed: bool,
    pub reasons: Vec<ReasonCode>,
}

#[derive(Debug, Clone, Default)]
pub struct Preferences {
    /// Extra weight on quality vs. speed, 0.0–1.0 (0.5 neutral).
    pub quality_bias: Option<f64>,
}

pub struct RecommendationInput<'a> {
    pub hardware: &'a HardwareProfile,
    pub capability: Capability,
    pub models: &'a [ModelDescriptor],
    /// Model references installed in any runtime (e.g. `qwen3:8b`).
    pub installed: &'a [String],
    /// Free bytes on the volume where models are stored, if known.
    pub free_disk: Option<u64>,
    /// Runtimes present on this machine. `None` means "not yet known /
    /// installable", so runtime support is not used to exclude models.
    pub available_runtimes: Option<&'a [RuntimeKind]>,
    /// Runtime that will run chat models. With llama.cpp, only variants
    /// with a pinned GGUF qualify and Vulkan GPUs count; `None` means Ollama.
    pub text_runtime: Option<RuntimeKind>,
    pub preferences: Preferences,
}

#[derive(Debug, Clone, Copy)]
struct MemoryBudget {
    gpu: f64,
    ram: f64,
    ram_hard: f64,
    unified: bool,
}

/// `vulkan`: whether the model's runtime can use Vulkan (stable-diffusion.cpp
/// and llama.cpp do; the Ollama builds BURO targets use CUDA / ROCm / Metal).
fn budget(hw: &HardwareProfile, vulkan: bool) -> MemoryBudget {
    let accelerated = hw
        .gpus
        .iter()
        .filter(|g| !g.integrated || g.unified_memory && g.backends.contains(&Backend::Metal))
        .filter(|g| {
            g.backends.iter().any(|b| {
                matches!(b, Backend::Cuda | Backend::Rocm | Backend::Metal)
                    || (vulkan && *b == Backend::Vulkan)
            })
        });
    let best = accelerated.max_by_key(|g| g.vram_total.unwrap_or(0));
    let (gpu, unified) = match best {
        Some(g) if g.unified_memory => (g.vram_total.unwrap_or(0) as f64, true),
        Some(g) => (
            g.vram_total.unwrap_or(0) as f64 * DEDICATED_VRAM_USABLE,
            false,
        ),
        None => (0.0, false),
    };
    MemoryBudget {
        gpu,
        ram: hw.ram_total as f64 * RAM_USABLE,
        ram_hard: hw.ram_total as f64 * RAM_HARD_LIMIT,
        unified,
    }
}

fn evaluate_variant(
    m: &ModelDescriptor,
    v: &ModelVariant,
    input: &RecommendationInput<'_>,
    b: MemoryBudget,
) -> Recommendation {
    let need = v.memory_required as f64;
    let active_b = m.active_parameters.unwrap_or(m.parameters) as f64 / 1e9;
    let mut reasons = Vec::new();
    if m.active_parameters.is_some() {
        reasons.push(ReasonCode::MixtureOfExperts);
    }

    let on_llamacpp = v.is_text() && input.text_runtime == Some(RuntimeKind::LlamaCpp);
    let install_ref = if on_llamacpp {
        v.install_ref_for(&m.id, RuntimeKind::LlamaCpp)
    } else {
        v.install_ref(&m.id)
    };
    // Installed under any runtime counts (a model already in Ollama).
    let installed = v
        .install_refs(&m.id)
        .iter()
        .any(|r| input.installed.iter().any(|i| same_install_ref(i, r)));

    let (mut rating, placement) = if b.gpu > 0.0 && need <= b.gpu {
        reasons.push(ReasonCode::FitsInGpu);
        if need / b.gpu <= 0.85 {
            (Rating::Excellent, Placement::Gpu)
        } else {
            reasons.push(ReasonCode::TightMemory);
            (Rating::Good, Placement::Gpu)
        }
    } else if b.gpu > 0.0 && !b.unified && need <= b.gpu + b.ram {
        reasons.push(ReasonCode::PartialGpuOffload);
        if b.gpu / need >= 0.6 {
            (Rating::Compatible, Placement::Hybrid)
        } else {
            (Rating::Slow, Placement::Hybrid)
        }
    } else if !b.unified && need <= b.ram {
        reasons.push(ReasonCode::CpuOnly);
        if active_b <= CPU_FRIENDLY_ACTIVE_B {
            (Rating::Compatible, Placement::Cpu)
        } else {
            (Rating::Slow, Placement::Cpu)
        }
    } else if need <= b.ram_hard {
        reasons.push(ReasonCode::TightMemory);
        (Rating::NotRecommended, Placement::Cpu)
    } else {
        reasons.push(ReasonCode::InsufficientMemory);
        (Rating::Incompatible, Placement::None)
    };

    if installed {
        reasons.push(ReasonCode::AlreadyInstalled);
    } else if let Some(free) = input.free_disk {
        if v.download_size as f64 * DISK_MARGIN > free as f64 {
            reasons.push(ReasonCode::InsufficientDisk);
            rating = Rating::Incompatible;
        }
    }

    if let Some(runtimes) = input.available_runtimes {
        if !m.supported_runtimes.iter().any(|r| runtimes.contains(r)) {
            reasons.push(ReasonCode::RuntimeUnavailable);
            rating = Rating::Incompatible;
        }
    }
    if on_llamacpp && install_ref.is_none() && !installed {
        // No GGUF in the catalog for this variant: llama.cpp cannot get it.
        reasons.push(ReasonCode::RuntimeUnavailable);
        rating = Rating::Incompatible;
    }

    let quality_weight = 4.0 + 4.0 * input.preferences.quality_bias.unwrap_or(0.5);
    let mut score = rating.base_score() + f64::from(m.quality) * quality_weight;
    if placement == Placement::Cpu || placement == Placement::Hybrid {
        // Slower token rate grows with active parameters off-GPU.
        score -= active_b * 3.0;
    }
    // Higher-precision weights only pay off when memory bandwidth is not the
    // bottleneck, i.e. fully on GPU.
    if placement == Placement::Gpu && v.quantization.to_ascii_uppercase().starts_with("Q8") {
        score += 4.0;
    }
    if installed {
        score += 10.0;
    }
    if rating == Rating::Incompatible {
        score = 0.0;
    }

    Recommendation {
        model_id: m.id.clone(),
        model_name: m.name.clone(),
        variant_id: v.id.clone(),
        variant_label: v.label.clone(),
        ollama_ref: v.runtime_refs.ollama.clone(),
        install_ref,
        rating,
        placement,
        score,
        download_size: v.download_size,
        memory_required: v.memory_required,
        installed,
        reasons,
    }
}

/// Returns one entry per model (its best variant), best first.
pub fn recommend(input: &RecommendationInput<'_>) -> Vec<Recommendation> {
    let b_default = budget(input.hardware, false);
    let b_vulkan = budget(input.hardware, true);
    let mut out: Vec<Recommendation> = input
        .models
        .iter()
        .filter(|m| m.has(input.capability))
        .filter_map(|m| {
            m.variants
                .iter()
                .map(|v| {
                    let vulkan = m.supported_runtimes.contains(&RuntimeKind::SdCpp)
                        || (v.is_text() && input.text_runtime == Some(RuntimeKind::LlamaCpp));
                    let b = if vulkan { b_vulkan } else { b_default };
                    evaluate_variant(m, v, input, b)
                })
                // On equal score, the lighter variant wins.
                .max_by(|a, b| {
                    a.score
                        .total_cmp(&b.score)
                        .then(b.memory_required.cmp(&a.memory_required))
                })
        })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(b.rating.cmp(&a.rating))
            .then(a.download_size.cmp(&b.download_size))
    });
    out
}

/// The single model BURO suggests first.
pub fn top_pick(recs: &[Recommendation]) -> Option<&Recommendation> {
    recs.iter().find(|r| r.rating >= Rating::Compatible)
}

#[cfg(test)]
mod tests {
    use super::*;
    use buro_hardware::{CpuInfo, GpuInfo, GpuVendor, OsFamily, OsInfo, StorageInfo};
    use buro_model_registry::{RegistryDocument, BUNDLED_REGISTRY};

    const GIB: u64 = 1024 * 1024 * 1024;

    fn hw(gpus: Vec<GpuInfo>, ram: u64) -> HardwareProfile {
        HardwareProfile {
            os: OsInfo {
                family: OsFamily::Windows,
                name: "Windows".into(),
                version: "11".into(),
            },
            architecture: "x86_64".into(),
            cpu: CpuInfo {
                brand: "CPU".into(),
                physical_cores: Some(8),
                threads: 16,
            },
            ram_total: ram,
            ram_available: ram / 2,
            gpus,
            storage: vec![StorageInfo {
                name: "C".into(),
                mount_point: "C:\\".into(),
                total: 1000 * GIB,
                available: 500 * GIB,
                removable: false,
            }],
            detected_at: chrono::Utc::now(),
        }
    }

    fn nvidia(vram: u64) -> GpuInfo {
        GpuInfo {
            vendor: GpuVendor::Nvidia,
            model: "RTX".into(),
            vram_total: Some(vram),
            vram_available: Some(vram),
            driver: Some("580".into()),
            compute_capability: Some("8.9".into()),
            unified_memory: false,
            integrated: false,
            backends: vec![Backend::Cuda, Backend::Vulkan],
        }
    }

    fn apple(ram: u64) -> GpuInfo {
        GpuInfo {
            vendor: GpuVendor::Apple,
            model: "Apple M3".into(),
            vram_total: Some(ram / 4 * 3),
            vram_available: None,
            driver: None,
            compute_capability: None,
            unified_memory: true,
            integrated: true,
            backends: vec![Backend::Metal],
        }
    }

    fn models() -> Vec<ModelDescriptor> {
        RegistryDocument::parse(BUNDLED_REGISTRY).unwrap().models
    }

    fn run(
        hw: &HardwareProfile,
        cap: Capability,
        free: Option<u64>,
        installed: &[String],
    ) -> Vec<Recommendation> {
        let models = models();
        recommend(&RecommendationInput {
            hardware: hw,
            capability: cap,
            models: &models,
            installed,
            free_disk: free,
            available_runtimes: None,
            text_runtime: None,
            preferences: Preferences::default(),
        })
    }

    #[test]
    fn big_gpu_gets_excellent_mid_size_model() {
        let h = hw(vec![nvidia(24 * GIB)], 64 * GIB);
        let recs = run(&h, Capability::Chat, Some(500 * GIB), &[]);
        let top = top_pick(&recs).unwrap();
        // Fully GPU-resident (Excellent or Good), and not a tiny model.
        assert!(top.rating >= Rating::Good, "{:?}", top.rating);
        assert_eq!(top.placement, Placement::Gpu);
        assert!(
            top.memory_required > 8 * GIB,
            "24 GB GPU should get more than a tiny model, got {}",
            top.model_id
        );
    }

    #[test]
    fn eight_gb_gpu_runs_8b_on_gpu() {
        let h = hw(vec![nvidia(8 * GIB)], 32 * GIB);
        let recs = run(&h, Capability::Chat, Some(500 * GIB), &[]);
        let q8b = recs.iter().find(|r| r.model_id == "qwen3-8b").unwrap();
        assert_eq!(q8b.placement, Placement::Gpu);
        assert!(q8b.rating >= Rating::Good);
        let q32 = recs.iter().find(|r| r.model_id == "qwen3-32b").unwrap();
        assert!(q32.rating <= Rating::Slow);
    }

    #[test]
    fn cpu_only_prefers_small_models() {
        let h = hw(vec![], 16 * GIB);
        let recs = run(&h, Capability::Chat, Some(500 * GIB), &[]);
        let top = top_pick(&recs).unwrap();
        assert_eq!(top.placement, Placement::Cpu);
        // Small active parameter count keeps CPU generation usable.
        let models = models();
        let m = models.iter().find(|m| m.id == top.model_id).unwrap();
        assert!(
            m.active_parameters.unwrap_or(m.parameters) <= 4_500_000_000,
            "got {}",
            top.model_id
        );
        let big = recs.iter().find(|r| r.model_id == "qwen3-32b").unwrap();
        assert_eq!(big.rating, Rating::Incompatible);
    }

    #[test]
    fn parameters_alone_do_not_decide_moe_is_cheaper_on_cpu() {
        let h = hw(vec![], 64 * GIB);
        let recs = run(&h, Capability::Chat, Some(500 * GIB), &[]);
        let moe = recs.iter().find(|r| r.model_id == "qwen3-30b-a3b").unwrap();
        let dense = recs.iter().find(|r| r.model_id == "qwen3-32b").unwrap();
        assert!(moe.score > dense.score);
        assert!(moe.reasons.contains(&ReasonCode::MixtureOfExperts));
    }

    #[test]
    fn apple_unified_memory_counts_as_gpu() {
        let h = hw(vec![apple(24 * GIB)], 24 * GIB);
        let recs = run(&h, Capability::Chat, Some(500 * GIB), &[]);
        let top = top_pick(&recs).unwrap();
        assert_eq!(top.placement, Placement::Gpu);
        // 24 GB Mac: 18 GB GPU budget, so the 32B dense model must not be GPU-resident.
        let big = recs.iter().find(|r| r.model_id == "qwen3-32b").unwrap();
        assert_ne!(big.placement, Placement::Gpu);
    }

    #[test]
    fn insufficient_disk_is_incompatible() {
        let h = hw(vec![nvidia(24 * GIB)], 64 * GIB);
        let recs = run(&h, Capability::Chat, Some(3 * GIB), &[]);
        let q14 = recs.iter().find(|r| r.model_id == "qwen3-14b").unwrap();
        assert_eq!(q14.rating, Rating::Incompatible);
        assert!(q14.reasons.contains(&ReasonCode::InsufficientDisk));
        let top = top_pick(&recs).unwrap();
        assert!(top.download_size < 3 * GIB);
    }

    #[test]
    fn installed_models_are_flagged_and_preferred() {
        let h = hw(vec![nvidia(12 * GIB)], 32 * GIB);
        let installed = vec!["llama3.1:8b".to_string()];
        let recs = run(&h, Capability::Chat, Some(0), &installed);
        let l = recs.iter().find(|r| r.model_id == "llama3.1-8b").unwrap();
        assert!(l.installed);
        // Free disk 0 must not mark an installed model incompatible.
        assert_ne!(l.rating, Rating::Incompatible);
    }

    #[test]
    fn capability_filters_models() {
        let h = hw(vec![nvidia(24 * GIB)], 64 * GIB);
        let recs = run(&h, Capability::Vision, Some(500 * GIB), &[]);
        assert!(!recs.is_empty());
        let models = models();
        for r in &recs {
            let m = models.iter().find(|m| m.id == r.model_id).unwrap();
            assert!(m.has(Capability::Vision));
        }
        assert!(run(&h, Capability::VideoGeneration, None, &[])
            .iter()
            .all(|r| models
                .iter()
                .any(|m| m.id == r.model_id && m.has(Capability::VideoGeneration))));
        let voices = run(&h, Capability::TextToSpeech, Some(500 * GIB), &[]);
        assert!(!voices.is_empty());
        assert!(voices[0]
            .install_ref
            .as_deref()
            .is_some_and(|r| r.starts_with("piper:")));
    }

    #[test]
    fn missing_runtime_excludes() {
        let h = hw(vec![nvidia(24 * GIB)], 64 * GIB);
        let models = models();
        let runtimes: [RuntimeKind; 0] = [];
        let recs = recommend(&RecommendationInput {
            hardware: &h,
            capability: Capability::Chat,
            models: &models,
            installed: &[],
            free_disk: None,
            available_runtimes: Some(&runtimes),
            text_runtime: None,
            preferences: Preferences::default(),
        });
        assert!(recs.iter().all(|r| r.rating == Rating::Incompatible));
        assert!(top_pick(&recs).is_none());
    }

    #[test]
    fn image_models_use_vulkan_gpus() {
        // AMD/Intel discrete cards without CUDA/ROCm still run
        // stable-diffusion.cpp through Vulkan.
        let mut g = nvidia(16 * GIB);
        g.vendor = GpuVendor::Amd;
        g.backends = vec![Backend::Vulkan];
        let h = hw(vec![g], 32 * GIB);
        let recs = run(&h, Capability::ImageGeneration, Some(500 * GIB), &[]);
        let top = top_pick(&recs).unwrap();
        assert_eq!(top.placement, Placement::Gpu);
        assert!(top.install_ref.as_deref().unwrap().starts_with("sdcpp:"));
        // The same card is CPU-only for chat models (no CUDA/ROCm).
        let chat = run(&h, Capability::Chat, Some(500 * GIB), &[]);
        assert_eq!(top_pick(&chat).unwrap().placement, Placement::Cpu);
    }

    #[test]
    fn installed_image_model_is_detected_by_install_ref() {
        let h = hw(vec![nvidia(24 * GIB)], 64 * GIB);
        let installed = vec!["sdcpp:z-image-turbo/q4_k".to_string()];
        let recs = run(&h, Capability::ImageGeneration, Some(500 * GIB), &installed);
        let z = recs.iter().find(|r| r.model_id == "z-image-turbo").unwrap();
        assert!(z.installed);
        assert_eq!(z.variant_id, "q4_k");
    }

    fn run_llamacpp(h: &HardwareProfile, cap: Capability) -> Vec<Recommendation> {
        let models = models();
        recommend(&RecommendationInput {
            hardware: h,
            capability: cap,
            models: &models,
            installed: &[],
            free_disk: Some(500 * GIB),
            available_runtimes: None,
            text_runtime: Some(RuntimeKind::LlamaCpp),
            preferences: Preferences::default(),
        })
    }

    #[test]
    fn llamacpp_chat_uses_vulkan_gpus_and_gguf_refs() {
        // The AMD card that is CPU-only for Ollama runs chat on the GPU
        // through llama.cpp's Vulkan build.
        let mut g = nvidia(16 * GIB);
        g.vendor = GpuVendor::Amd;
        g.backends = vec![Backend::Vulkan];
        let h = hw(vec![g], 32 * GIB);
        let recs = run_llamacpp(&h, Capability::Chat);
        let top = top_pick(&recs).unwrap();
        assert_eq!(top.placement, Placement::Gpu);
        assert!(
            top.install_ref.as_deref().unwrap().starts_with("llamacpp:"),
            "{:?}",
            top.install_ref
        );
        // Every chat model in the catalog has a GGUF for BURO's engine.
        assert!(recs
            .iter()
            .all(|r| !r.reasons.contains(&ReasonCode::RuntimeUnavailable)));
        // A model with no file for it (only an Ollama tag) cannot be installed.
        let emb = run_llamacpp(&h, Capability::Embeddings);
        let ollama_only = emb
            .iter()
            .find(|r| r.model_id == "nomic-embed-text")
            .unwrap();
        assert_eq!(ollama_only.rating, Rating::Incompatible);
        assert!(ollama_only
            .reasons
            .contains(&ReasonCode::RuntimeUnavailable));
        // Image models keep their own reference.
        let img = run_llamacpp(&h, Capability::ImageGeneration);
        assert!(img[0].install_ref.as_deref().unwrap().starts_with("sdcpp:"));
    }

    #[test]
    fn llamacpp_install_is_recognised_as_installed() {
        let h = hw(vec![nvidia(12 * GIB)], 32 * GIB);
        let models = models();
        let installed = vec!["llamacpp:qwen3-8b/q4_k_m".to_string()];
        let recs = recommend(&RecommendationInput {
            hardware: &h,
            capability: Capability::Chat,
            models: &models,
            installed: &installed,
            free_disk: Some(0),
            available_runtimes: None,
            text_runtime: None,
            preferences: Preferences::default(),
        });
        let q = recs.iter().find(|r| r.model_id == "qwen3-8b").unwrap();
        assert!(q.installed);
        assert_eq!(q.variant_id, "q4_k_m");
    }

    #[test]
    fn results_are_sorted() {
        let h = hw(vec![nvidia(16 * GIB)], 32 * GIB);
        let recs = run(&h, Capability::Chat, Some(500 * GIB), &[]);
        for w in recs.windows(2) {
            assert!(w[0].score >= w[1].score);
        }
    }
}
