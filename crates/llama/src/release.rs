//! Pinned `llama-server` builds. Bumping [`LLAMA_CPP_TAG`] means updating
//! every archive below with the names, sizes and sha256 digests reported by
//! the GitHub release API (`assets[].digest`).

use buro_hardware::{Backend, GpuVendor, HardwareProfile};

pub const LLAMA_CPP_TAG: &str = "b12007";
pub const GITHUB_DOWNLOAD: &str = "https://github.com/ggml-org/llama.cpp/releases/download";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlamaBackend {
    Cuda,
    Vulkan,
    Metal,
    Cpu,
}

impl LlamaBackend {
    pub fn label(self) -> &'static str {
        match self {
            LlamaBackend::Cuda => "CUDA",
            LlamaBackend::Vulkan => "Vulkan",
            LlamaBackend::Metal => "Metal",
            LlamaBackend::Cpu => "CPU",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Archive {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// One installable build: the `llama-server` archive plus, for CUDA, the
/// archive with the CUDA runtime libraries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Package {
    pub id: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub backend: LlamaBackend,
    pub archives: &'static [Archive],
}

impl Package {
    pub fn download_size(&self) -> u64 {
        self.archives.iter().map(|a| a.size).sum()
    }
}

const WIN_CPU: Archive = Archive {
    name: "llama-b12007-bin-win-cpu-x64.zip",
    size: 24_559_587,
    sha256: "b156a428ac4c78eea2e33ef2c42f4581127aba3206b73f94dc91a86ead600ca4",
};
const WIN_VULKAN: Archive = Archive {
    name: "llama-b12007-bin-win-vulkan-x64.zip",
    size: 37_500_631,
    sha256: "dbe1669bab2a37311de11eb2249c3a2b3965047d445ac2ab7a8aa675a9a604ee",
};
const WIN_CUDA12: Archive = Archive {
    name: "llama-b12007-bin-win-cuda-12.4-x64.zip",
    size: 279_930_139,
    sha256: "2402dbc93a9b5f808d396daf833e280c8866f7a1c5cc46f961397a5083d3484e",
};
const WIN_CUDART12: Archive = Archive {
    name: "cudart-llama-bin-win-cuda-12.4-x64.zip",
    size: 391_443_627,
    sha256: "8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6",
};
const WIN_CUDA13: Archive = Archive {
    name: "llama-b12007-bin-win-cuda-13.4-x64.zip",
    size: 165_141_674,
    sha256: "b0458a97e201a2d60ae046e7617286ced5dabbd0226847055102aea4fa737958",
};
const WIN_CUDART13: Archive = Archive {
    name: "cudart-llama-bin-win-cuda-13.4-x64.zip",
    size: 423_535_356,
    sha256: "738f8c251ac22b70c3ae6f83a10cf222725df0395246a2cf58f32bdb85fbe668",
};
const LINUX_CPU: Archive = Archive {
    name: "llama-b12007-bin-ubuntu-x64.tar.gz",
    size: 22_866_049,
    sha256: "039e97d24c8fb4e821aa4cac404dc9fc18c948e145d531f1a2cd87ecfd08ec4f",
};
const LINUX_VULKAN: Archive = Archive {
    name: "llama-b12007-bin-ubuntu-vulkan-x64.tar.gz",
    size: 35_656_252,
    sha256: "100cc0ca4a9e7cc1bb3dfc5682c85ba0ce47af1498def74a5cbfddf8a645954a",
};
const LINUX_CUDA12: Archive = Archive {
    name: "llama-b12007-bin-ubuntu-cuda-12.8-x64.tar.gz",
    size: 182_771_592,
    sha256: "bbd8c5903b3b2ec5da5ab59e45289389831682f52a8dcc1e785bab1810b0415c",
};
const LINUX_CUDART12: Archive = Archive {
    name: "cudart-llama-b12007-bin-ubuntu-cuda-12.8-x64.tar.gz",
    size: 594_372_372,
    sha256: "b86548a3bc89210c8f52c9a0a8aa47a5160e2d07d2f6138405dce606528b0f53",
};
const LINUX_CUDA13: Archive = Archive {
    name: "llama-b12007-bin-ubuntu-cuda-13.4-x64.tar.gz",
    size: 164_187_804,
    sha256: "cf732395e2cbe76002469d0807021314aecbed0ba3e883af142832ae511eb165",
};
const LINUX_CUDART13: Archive = Archive {
    name: "cudart-llama-b12007-bin-ubuntu-cuda-13.4-x64.tar.gz",
    size: 440_232_650,
    sha256: "25c51d6eb018c341f500bf0b236954d112dc8df77234fd036369a2e2acdf7933",
};
const MAC_ARM: Archive = Archive {
    name: "llama-b12007-bin-macos-arm64.tar.gz",
    size: 16_496_367,
    sha256: "2f735f1b9271151d5d6a4da5bb64a394584926cab192e5da76e5aa98b733a597",
};
const MAC_X64: Archive = Archive {
    name: "llama-b12007-bin-macos-x64.tar.gz",
    size: 12_240_542,
    sha256: "130426799041fd4f7843000f31621e7c6cca82e0d47072f50de1dedfd95c373e",
};

pub const PACKAGES: &[Package] = &[
    Package {
        id: "win-cuda13",
        os: "windows",
        arch: "x86_64",
        backend: LlamaBackend::Cuda,
        archives: &[WIN_CUDA13, WIN_CUDART13],
    },
    Package {
        id: "win-cuda12",
        os: "windows",
        arch: "x86_64",
        backend: LlamaBackend::Cuda,
        archives: &[WIN_CUDA12, WIN_CUDART12],
    },
    Package {
        id: "win-vulkan",
        os: "windows",
        arch: "x86_64",
        backend: LlamaBackend::Vulkan,
        archives: &[WIN_VULKAN],
    },
    Package {
        id: "win-cpu",
        os: "windows",
        arch: "x86_64",
        backend: LlamaBackend::Cpu,
        archives: &[WIN_CPU],
    },
    Package {
        id: "linux-cuda13",
        os: "linux",
        arch: "x86_64",
        backend: LlamaBackend::Cuda,
        archives: &[LINUX_CUDA13, LINUX_CUDART13],
    },
    Package {
        id: "linux-cuda12",
        os: "linux",
        arch: "x86_64",
        backend: LlamaBackend::Cuda,
        archives: &[LINUX_CUDA12, LINUX_CUDART12],
    },
    Package {
        id: "linux-vulkan",
        os: "linux",
        arch: "x86_64",
        backend: LlamaBackend::Vulkan,
        archives: &[LINUX_VULKAN],
    },
    Package {
        id: "linux-cpu",
        os: "linux",
        arch: "x86_64",
        backend: LlamaBackend::Cpu,
        archives: &[LINUX_CPU],
    },
    Package {
        id: "macos-metal",
        os: "macos",
        arch: "aarch64",
        backend: LlamaBackend::Metal,
        archives: &[MAC_ARM],
    },
    Package {
        id: "macos-cpu",
        os: "macos",
        arch: "x86_64",
        backend: LlamaBackend::Cpu,
        archives: &[MAC_X64],
    },
];

pub fn package_by_id(id: &str) -> Option<&'static Package> {
    PACKAGES.iter().find(|p| p.id == id)
}

fn find(os: &str, arch: &str, id_suffix: &str) -> Option<&'static Package> {
    PACKAGES
        .iter()
        .find(|p| p.os == os && p.arch == arch && p.id.ends_with(id_suffix))
}

/// First number of a driver version (`581.57` → 581).
fn driver_major(driver: Option<&str>) -> Option<u32> {
    driver?
        .trim()
        .split(|c: char| !c.is_ascii_digit())
        .find(|s| !s.is_empty())?
        .parse()
        .ok()
}

/// Picks the build for this machine:
/// - NVIDIA with a working driver → CUDA (13.x from driver 580, the only
///   one with Blackwell kernels; 12.x for older drivers on pre-Blackwell
///   cards), otherwise Vulkan;
/// - a dedicated GPU with Vulkan (AMD, Intel Arc, NVIDIA) → Vulkan;
/// - Apple Silicon → Metal; anything else → CPU.
pub fn select_package(
    os: &str,
    arch: &str,
    hw: Option<&HardwareProfile>,
) -> Option<&'static Package> {
    if os == "macos" {
        return find(os, arch, "metal").or_else(|| find(os, arch, "cpu"));
    }
    let gpus = hw.map(|h| h.gpus.as_slice()).unwrap_or_default();
    let nvidia = gpus.iter().find(|g| {
        g.vendor == GpuVendor::Nvidia && !g.integrated && g.backends.contains(&Backend::Cuda)
    });
    if let Some(g) = nvidia {
        let blackwell = g
            .compute_capability
            .as_deref()
            .and_then(|c| c.split('.').next()?.parse::<u32>().ok())
            .is_some_and(|major| major >= 10);
        match driver_major(g.driver.as_deref()) {
            Some(d) if d >= 580 => {
                if let Some(p) = find(os, arch, "cuda13") {
                    return Some(p);
                }
            }
            Some(_) if !blackwell => {
                if let Some(p) = find(os, arch, "cuda12") {
                    return Some(p);
                }
            }
            _ => {}
        }
    }
    let vulkan = gpus
        .iter()
        .any(|g| !g.integrated && g.backends.contains(&Backend::Vulkan));
    if vulkan {
        if let Some(p) = find(os, arch, "vulkan") {
            return Some(p);
        }
    }
    find(os, arch, "cpu")
}

#[cfg(test)]
mod tests {
    use super::*;
    use buro_hardware::{CpuInfo, GpuInfo, OsFamily, OsInfo};

    fn hw(gpus: Vec<GpuInfo>) -> HardwareProfile {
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
            ram_total: 32 << 30,
            ram_available: 16 << 30,
            gpus,
            storage: Vec::new(),
            detected_at: chrono::Utc::now(),
        }
    }

    fn gpu(
        vendor: GpuVendor,
        backends: Vec<Backend>,
        driver: Option<&str>,
        cc: Option<&str>,
    ) -> GpuInfo {
        GpuInfo {
            vendor,
            model: "GPU".into(),
            vram_total: Some(8 << 30),
            vram_available: None,
            driver: driver.map(String::from),
            compute_capability: cc.map(String::from),
            unified_memory: false,
            integrated: false,
            backends,
        }
    }

    fn pick(gpus: Vec<GpuInfo>) -> &'static str {
        select_package("windows", "x86_64", Some(&hw(gpus)))
            .map(|p| p.id)
            .unwrap_or("none")
    }

    #[test]
    fn nvidia_gets_cuda_matching_its_driver() {
        let cuda = vec![Backend::Cuda, Backend::Vulkan];
        assert_eq!(
            pick(vec![gpu(
                GpuVendor::Nvidia,
                cuda.clone(),
                Some("581.57"),
                Some("12.0")
            )]),
            "win-cuda13"
        );
        assert_eq!(
            pick(vec![gpu(
                GpuVendor::Nvidia,
                cuda.clone(),
                Some("552.22"),
                Some("8.9")
            )]),
            "win-cuda12"
        );
        // Blackwell on an old driver: no CUDA build runs it, Vulkan does.
        assert_eq!(
            pick(vec![gpu(
                GpuVendor::Nvidia,
                cuda.clone(),
                Some("560.1"),
                Some("12.0")
            )]),
            "win-vulkan"
        );
        // Unknown driver: the small, safe Vulkan build.
        assert_eq!(
            pick(vec![gpu(GpuVendor::Nvidia, cuda, None, Some("8.6"))]),
            "win-vulkan"
        );
    }

    #[test]
    fn amd_and_intel_use_vulkan_and_igpus_do_not() {
        assert_eq!(
            pick(vec![gpu(GpuVendor::Amd, vec![Backend::Vulkan], None, None)]),
            "win-vulkan"
        );
        assert_eq!(
            pick(vec![gpu(
                GpuVendor::Intel,
                vec![Backend::Vulkan],
                None,
                None
            )]),
            "win-vulkan"
        );
        let mut igpu = gpu(GpuVendor::Intel, vec![Backend::Vulkan], None, None);
        igpu.integrated = true;
        assert_eq!(pick(vec![igpu]), "win-cpu");
        assert_eq!(pick(vec![]), "win-cpu");
    }

    #[test]
    fn mac_uses_metal_on_apple_silicon() {
        assert_eq!(
            select_package("macos", "aarch64", None).map(|p| p.id),
            Some("macos-metal")
        );
        assert_eq!(
            select_package("macos", "x86_64", None).map(|p| p.id),
            Some("macos-cpu")
        );
        assert!(select_package("freebsd", "x86_64", None).is_none());
    }

    #[test]
    fn archives_are_pinned() {
        for p in PACKAGES {
            assert!(!p.archives.is_empty());
            for a in p.archives {
                assert_eq!(a.sha256.len(), 64, "{}", a.name);
                assert!(a.size > 0);
                assert!(a.name.ends_with(".zip") || a.name.ends_with(".tar.gz"));
            }
        }
    }
}
