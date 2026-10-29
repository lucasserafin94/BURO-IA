//! Hardware profiler.
//!
//! Produces a [`HardwareProfile`] describing what this machine can actually
//! run: CPU, memory, storage, GPUs and the compute backends with real
//! evidence behind them. Detection is synchronous and may spawn short-lived
//! probe tools (`nvidia-smi`, `powershell`, `system_profiler`), so callers on
//! an async runtime should use `spawn_blocking`.

mod gpu;
mod types;

pub use gpu::{
    merge_windows, parse_macos_displays_json, parse_nvidia_smi_csv, parse_windows_adapters_json,
    NvidiaSmiGpu, WindowsAdapter,
};
pub use types::*;

use chrono::Utc;
use sysinfo::{Disks, System};

#[derive(Debug, Default)]
pub struct HardwareProfiler;

impl HardwareProfiler {
    pub fn new() -> Self {
        Self
    }

    pub fn detect(&self) -> HardwareProfile {
        let mut sys = System::new();
        sys.refresh_memory();
        sys.refresh_cpu_all();

        let ram_total = sys.total_memory();
        let ram_available = sys.available_memory();
        let brand = sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "Unknown CPU".to_string());

        let cpu = CpuInfo {
            brand,
            physical_cores: sys.physical_core_count(),
            threads: sys.cpus().len().max(1),
        };

        let mut gpus = gpu::detect_gpus(ram_total);
        for g in &mut gpus {
            g.backends.sort();
            g.backends.dedup();
        }

        let disks = Disks::new_with_refreshed_list();
        let mut storage: Vec<StorageInfo> = disks
            .list()
            .iter()
            .map(|d| StorageInfo {
                name: d.name().to_string_lossy().into_owned(),
                mount_point: d.mount_point().to_string_lossy().into_owned(),
                total: d.total_space(),
                available: d.available_space(),
                removable: d.is_removable(),
            })
            .filter(|s| s.total > 0)
            .collect();
        storage.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));
        storage.dedup_by(|a, b| a.mount_point == b.mount_point);

        let profile = HardwareProfile {
            os: os_info(),
            architecture: System::cpu_arch(),
            cpu,
            ram_total,
            ram_available,
            gpus,
            storage,
            detected_at: Utc::now(),
        };
        tracing::info!(
            os = ?profile.os.family,
            arch = %profile.architecture,
            ram_gib = profile.ram_total / (1024 * 1024 * 1024),
            gpus = profile.gpus.len(),
            "hardware profile detected"
        );
        profile
    }

    /// Fresh free-space numbers without re-probing GPUs.
    pub fn refresh_storage(profile: &mut HardwareProfile) {
        let disks = Disks::new_with_refreshed_list();
        for s in &mut profile.storage {
            if let Some(d) = disks
                .list()
                .iter()
                .find(|d| d.mount_point().to_string_lossy() == s.mount_point)
            {
                s.available = d.available_space();
            }
        }
    }
}

fn os_info() -> OsInfo {
    let family = if cfg!(windows) {
        OsFamily::Windows
    } else if cfg!(target_os = "macos") {
        OsFamily::MacOs
    } else if cfg!(target_os = "linux") {
        OsFamily::Linux
    } else {
        OsFamily::Other
    };
    OsInfo {
        family,
        name: System::name().unwrap_or_else(|| std::env::consts::OS.to_string()),
        version: System::os_version().unwrap_or_default(),
    }
}

/// Live memory of one GPU (bytes).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuMemory {
    pub name: String,
    pub total: u64,
    pub free: u64,
}

/// Current free VRAM per NVIDIA GPU (other vendors expose no portable
/// live counter; callers fall back to the profile).
pub fn live_gpu_memory() -> Vec<GpuMemory> {
    gpu::query_nvidia_live()
        .into_iter()
        .map(|g| GpuMemory {
            name: g.name,
            total: g.memory_total_mib * 1024 * 1024,
            free: g.memory_free_mib * 1024 * 1024,
        })
        .collect()
}

/// Current total / available system RAM (bytes).
pub fn live_ram() -> (u64, u64) {
    let mut sys = System::new();
    sys.refresh_memory();
    (sys.total_memory(), sys.available_memory())
}

/// Every machine can fall back to the CPU; this is kept out of `GpuInfo` so a
/// GPU never claims CPU as one of its backends.
pub fn cpu_backend_available() -> Backend {
    Backend::Cpu
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gib(n: u64) -> u64 {
        n * 1024 * 1024 * 1024
    }

    fn profile_with(gpus: Vec<GpuInfo>, ram: u64) -> HardwareProfile {
        HardwareProfile {
            os: OsInfo {
                family: OsFamily::Linux,
                name: "Test".into(),
                version: "1".into(),
            },
            architecture: "x86_64".into(),
            cpu: CpuInfo {
                brand: "Test CPU".into(),
                physical_cores: Some(8),
                threads: 16,
            },
            ram_total: ram,
            ram_available: ram / 2,
            gpus,
            storage: vec![
                StorageInfo {
                    name: "a".into(),
                    mount_point: "/".into(),
                    total: gib(500),
                    available: gib(100),
                    removable: false,
                },
                StorageInfo {
                    name: "b".into(),
                    mount_point: "/home".into(),
                    total: gib(1000),
                    available: gib(800),
                    removable: false,
                },
            ],
            detected_at: Utc::now(),
        }
    }

    fn gpu(vendor: GpuVendor, vram: u64, integrated: bool) -> GpuInfo {
        GpuInfo {
            vendor,
            model: "g".into(),
            vram_total: Some(vram),
            vram_available: None,
            driver: None,
            compute_capability: None,
            unified_memory: integrated,
            integrated,
            backends: vec![Backend::Vulkan],
        }
    }

    #[test]
    fn real_detection_does_not_panic_and_is_sane() {
        let p = HardwareProfiler::new().detect();
        assert!(p.ram_total > 0);
        assert!(p.cpu.threads >= 1);
        assert!(!p.architecture.is_empty());
        let json = serde_json::to_string(&p).unwrap();
        let back: HardwareProfile = serde_json::from_str(&json).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn best_gpu_prefers_discrete() {
        let p = profile_with(
            vec![
                gpu(GpuVendor::Intel, gib(16), true),
                gpu(GpuVendor::Nvidia, gib(8), false),
            ],
            gib(32),
        );
        assert_eq!(p.best_gpu().map(|g| g.vendor), Some(GpuVendor::Nvidia));
    }

    #[test]
    fn storage_for_path_uses_longest_prefix() {
        let p = profile_with(vec![], gib(16));
        assert_eq!(
            p.storage_for_path("/home/user/.ollama")
                .map(|s| s.name.as_str()),
            Some("b")
        );
        assert_eq!(
            p.storage_for_path("/var/lib").map(|s| s.name.as_str()),
            Some("a")
        );
    }

    #[test]
    fn tiers() {
        assert_eq!(
            profile_with(vec![gpu(GpuVendor::Nvidia, gib(24), false)], gib(64)).tier(),
            MachineTier::Excellent
        );
        assert_eq!(profile_with(vec![], gib(32)).tier(), MachineTier::Good);
        assert_eq!(profile_with(vec![], gib(16)).tier(), MachineTier::Basic);
        assert_eq!(profile_with(vec![], gib(8)).tier(), MachineTier::Limited);
    }
}
