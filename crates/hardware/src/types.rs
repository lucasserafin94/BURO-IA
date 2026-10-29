use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OsFamily {
    Windows,
    Linux,
    MacOs,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OsInfo {
    pub family: OsFamily,
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuInfo {
    pub brand: String,
    pub physical_cores: Option<usize>,
    pub threads: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Other,
}

impl GpuVendor {
    /// Best-effort vendor detection from a free-form adapter or provider name.
    pub fn from_name(name: &str) -> GpuVendor {
        let n = name.to_ascii_lowercase();
        if n.contains("nvidia")
            || n.contains("geforce")
            || n.contains("quadro")
            || n.contains("rtx")
        {
            GpuVendor::Nvidia
        } else if n.contains("amd") || n.contains("radeon") || n.contains("advanced micro") {
            GpuVendor::Amd
        } else if n.contains("intel") || n.contains("arc ") || n.ends_with(" arc") {
            GpuVendor::Intel
        } else if n.contains("apple") {
            GpuVendor::Apple
        } else {
            GpuVendor::Other
        }
    }

    /// PCI vendor ids used by sysfs (`/sys/class/drm/*/device/vendor`).
    pub fn from_pci_id(id: &str) -> GpuVendor {
        match id.trim().to_ascii_lowercase().as_str() {
            "0x10de" => GpuVendor::Nvidia,
            "0x1002" | "0x1022" => GpuVendor::Amd,
            "0x8086" => GpuVendor::Intel,
            "0x106b" => GpuVendor::Apple,
            _ => GpuVendor::Other,
        }
    }
}

/// A compute backend that can actually be used on this machine. Backends are
/// only reported when there is evidence for them (driver tool responded,
/// loader library present, platform guarantees it), never from the marketing
/// name alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Backend {
    Cuda,
    Rocm,
    Vulkan,
    Metal,
    DirectMl,
    Cpu,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub vendor: GpuVendor,
    pub model: String,
    /// Dedicated VRAM in bytes, or the GPU-usable share of unified memory.
    pub vram_total: Option<u64>,
    pub vram_available: Option<u64>,
    pub driver: Option<String>,
    /// NVIDIA compute capability, e.g. "8.9".
    pub compute_capability: Option<String>,
    pub unified_memory: bool,
    pub integrated: bool,
    pub backends: Vec<Backend>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageInfo {
    pub name: String,
    pub mount_point: String,
    pub total: u64,
    pub available: u64,
    pub removable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareProfile {
    pub os: OsInfo,
    pub architecture: String,
    pub cpu: CpuInfo,
    pub ram_total: u64,
    pub ram_available: u64,
    pub gpus: Vec<GpuInfo>,
    pub storage: Vec<StorageInfo>,
    pub detected_at: DateTime<Utc>,
}

impl HardwareProfile {
    /// GPU with the most usable memory for model weights, if any.
    pub fn best_gpu(&self) -> Option<&GpuInfo> {
        self.gpus
            .iter()
            .filter(|g| g.backends.iter().any(|b| *b != Backend::Cpu))
            .max_by_key(|g| (!g.integrated as u8, g.vram_total.unwrap_or(0)))
    }

    /// The storage volume containing `path` (longest mount-point prefix).
    pub fn storage_for_path(&self, path: &str) -> Option<&StorageInfo> {
        let norm = normalize_path(path);
        self.storage
            .iter()
            .filter(|s| norm.starts_with(&normalize_path(&s.mount_point)))
            .max_by_key(|s| s.mount_point.len())
    }
}

fn normalize_path(p: &str) -> String {
    p.replace('\\', "/").to_ascii_lowercase()
}

/// User-facing summary tier used on the onboarding hardware card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MachineTier {
    Excellent,
    Good,
    Basic,
    Limited,
}

impl HardwareProfile {
    pub fn tier(&self) -> MachineTier {
        const GIB: u64 = 1024 * 1024 * 1024;
        let accel = self.best_gpu().and_then(|g| g.vram_total).unwrap_or(0);
        if accel >= 16 * GIB {
            MachineTier::Excellent
        } else if accel >= 8 * GIB || self.ram_total >= 32 * GIB {
            MachineTier::Good
        } else if accel >= 4 * GIB || self.ram_total >= 12 * GIB {
            MachineTier::Basic
        } else {
            MachineTier::Limited
        }
    }
}
