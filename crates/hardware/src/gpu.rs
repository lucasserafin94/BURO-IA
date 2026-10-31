//! GPU detection. Every probe is split into a side-effecting part (running a
//! vendor tool / reading the OS) and a pure parser so the parsers can be unit
//! tested against captured output.

use crate::types::{Backend, GpuInfo, GpuVendor};
use std::process::Command;

const MIB: u64 = 1024 * 1024;

/// Runs a probe tool without flashing a console window on Windows.
pub(crate) fn run_tool(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    match cmd.output() {
        Ok(out) if out.status.success() => Some(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(out) => {
            tracing::debug!(program, status = ?out.status, "probe tool returned failure");
            None
        }
        Err(err) => {
            tracing::debug!(program, %err, "probe tool unavailable");
            None
        }
    }
}

// ---------------------------------------------------------------- NVIDIA

#[derive(Debug, Clone, PartialEq)]
pub struct NvidiaSmiGpu {
    pub name: String,
    pub memory_total_mib: u64,
    pub memory_free_mib: u64,
    pub driver: String,
    pub compute_capability: Option<String>,
}

/// Parses `nvidia-smi --query-gpu=name,memory.total,memory.free,driver_version,compute_cap
/// --format=csv,noheader,nounits`. The compute_cap column is optional because
/// older drivers do not support it.
pub fn parse_nvidia_smi_csv(output: &str) -> Vec<NvidiaSmiGpu> {
    output
        .lines()
        .filter_map(|line| {
            let cols: Vec<&str> = line.split(',').map(str::trim).collect();
            if cols.len() < 4 {
                return None;
            }
            Some(NvidiaSmiGpu {
                name: cols[0].to_string(),
                memory_total_mib: cols[1].parse().ok()?,
                memory_free_mib: cols[2].parse().unwrap_or(0),
                driver: cols[3].to_string(),
                compute_capability: cols
                    .get(4)
                    .filter(|c| !c.is_empty() && !c.contains("N/A"))
                    .map(|c| c.to_string()),
            })
        })
        .collect()
}

pub(crate) fn query_nvidia_live() -> Vec<NvidiaSmiGpu> {
    query_nvidia_smi()
}

fn query_nvidia_smi() -> Vec<NvidiaSmiGpu> {
    let base = "name,memory.total,memory.free,driver_version";
    let with_cc = format!("--query-gpu={base},compute_cap");
    let without_cc = format!("--query-gpu={base}");
    let fmt = "--format=csv,noheader,nounits";
    run_tool("nvidia-smi", &[&with_cc, fmt])
        .or_else(|| run_tool("nvidia-smi", &[&without_cc, fmt]))
        .map(|o| parse_nvidia_smi_csv(&o))
        .unwrap_or_default()
}

/// CUDA builds used by current runtimes require compute capability >= 5.0.
fn cuda_supported(cc: Option<&str>) -> bool {
    match cc
        .and_then(|c| c.split('.').next())
        .and_then(|m| m.parse::<u32>().ok())
    {
        Some(major) => major >= 5,
        // nvidia-smi answered but did not expose the column: driver is new
        // enough to talk to, assume a supported card.
        None => true,
    }
}

fn nvidia_to_gpu(n: &NvidiaSmiGpu, vulkan: bool) -> GpuInfo {
    let mut backends = Vec::new();
    if cuda_supported(n.compute_capability.as_deref()) {
        backends.push(Backend::Cuda);
    }
    if vulkan {
        backends.push(Backend::Vulkan);
    }
    if cfg!(windows) {
        backends.push(Backend::DirectMl);
    }
    GpuInfo {
        vendor: GpuVendor::Nvidia,
        model: n.name.clone(),
        vram_total: Some(n.memory_total_mib * MIB),
        vram_available: Some(n.memory_free_mib * MIB),
        driver: Some(n.driver.clone()),
        compute_capability: n.compute_capability.clone(),
        unified_memory: false,
        integrated: false,
        backends,
    }
}

// ---------------------------------------------------------------- Windows

#[derive(Debug, Clone, PartialEq)]
pub struct WindowsAdapter {
    pub name: String,
    pub provider: Option<String>,
    pub driver: Option<String>,
    pub vram: Option<u64>,
}

/// PowerShell probe that reads the display-adapter class key. Unlike
/// `Win32_VideoController.AdapterRAM` (a 32-bit field capped at 4 GB),
/// `HardwareInformation.qwMemorySize` reports the real dedicated VRAM.
#[cfg(windows)]
const WINDOWS_ADAPTER_SCRIPT: &str = r#"$ErrorActionPreference='SilentlyContinue'; Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0*' | Where-Object { $_.DriverDesc } | ForEach-Object { [pscustomobject]@{ name=$_.DriverDesc; provider=$_.ProviderName; driver=$_.DriverVersion; qw=$_.'HardwareInformation.qwMemorySize'; legacy=$_.'HardwareInformation.MemorySize' } } | ConvertTo-Json -Compress"#;

fn json_u64(v: &serde_json::Value) -> Option<u64> {
    match v {
        serde_json::Value::Number(n) => n.as_u64().or_else(|| n.as_i64().map(|i| i as u64)),
        // REG_BINARY values arrive as a little-endian byte array.
        serde_json::Value::Array(bytes) if !bytes.is_empty() && bytes.len() <= 8 => {
            let mut out: u64 = 0;
            for (i, b) in bytes.iter().enumerate() {
                out |= b.as_u64()? << (8 * i);
            }
            Some(out)
        }
        _ => None,
    }
}

fn is_virtual_adapter(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "basic display",
        "basic render",
        "remote display",
        "virtual",
        "parsec",
        "hyper-v",
        "vmware",
        "citrix",
        "displaylink",
        "idd",
    ]
    .iter()
    .any(|k| n.contains(k))
}

pub fn parse_windows_adapters_json(json: &str) -> Vec<WindowsAdapter> {
    let value: serde_json::Value = match serde_json::from_str(json.trim()) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let items = match value {
        serde_json::Value::Array(a) => a,
        obj @ serde_json::Value::Object(_) => vec![obj],
        _ => return Vec::new(),
    };
    items
        .iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.trim().to_string();
            if name.is_empty() || is_virtual_adapter(&name) {
                return None;
            }
            let vram = item
                .get("qw")
                .and_then(json_u64)
                .or_else(|| item.get("legacy").and_then(json_u64))
                .filter(|v| *v > 0);
            Some(WindowsAdapter {
                name,
                provider: item
                    .get("provider")
                    .and_then(|p| p.as_str())
                    .map(String::from),
                driver: item
                    .get("driver")
                    .and_then(|p| p.as_str())
                    .map(String::from),
                vram,
            })
        })
        .collect()
}

fn adapter_vendor(a: &WindowsAdapter) -> GpuVendor {
    match GpuVendor::from_name(&a.name) {
        GpuVendor::Other => a
            .provider
            .as_deref()
            .map(GpuVendor::from_name)
            .unwrap_or(GpuVendor::Other),
        v => v,
    }
}

/// Integrated GPUs report a small "dedicated" aperture and share system RAM.
fn looks_integrated(vendor: GpuVendor, name: &str, vram: Option<u64>) -> bool {
    let n = name.to_ascii_lowercase();
    match vendor {
        GpuVendor::Intel => !n.contains("arc a") && !n.contains("arc b") && !n.contains("arc pro"),
        GpuVendor::Amd => {
            !(n.contains(" rx ") || n.contains("radeon pro") || n.contains("instinct"))
                && vram.unwrap_or(0) < 2 * 1024 * MIB
        }
        _ => false,
    }
}

// ---------------------------------------------------------------- macOS

#[derive(Debug, Clone, PartialEq)]
pub struct MacDisplay {
    pub model: String,
    pub vendor: String,
    pub vram_mib: Option<u64>,
}

/// Parses `system_profiler SPDisplaysDataType -json`.
pub fn parse_macos_displays_json(json: &str) -> Vec<MacDisplay> {
    let value: serde_json::Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    value
        .get("SPDisplaysDataType")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|d| {
                    let model = d.get("sppci_model")?.as_str()?.to_string();
                    let vendor = d
                        .get("spdisplays_vendor")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let vram_mib = d
                        .get("spdisplays_vram")
                        .or_else(|| d.get("spdisplays_vram_shared"))
                        .and_then(|v| v.as_str())
                        .and_then(parse_mac_vram);
                    Some(MacDisplay {
                        model,
                        vendor,
                        vram_mib,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_mac_vram(s: &str) -> Option<u64> {
    let mut parts = s.split_whitespace();
    let n: u64 = parts.next()?.parse().ok()?;
    match parts.next().map(|u| u.to_ascii_uppercase()) {
        Some(u) if u.starts_with("GB") => Some(n * 1024),
        _ => Some(n),
    }
}

// ---------------------------------------------------------------- backends

fn vulkan_loader_present() -> bool {
    #[cfg(windows)]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        std::path::Path::new(&root)
            .join("System32")
            .join("vulkan-1.dll")
            .exists()
    }
    #[cfg(target_os = "linux")]
    {
        [
            "/usr/lib/x86_64-linux-gnu/libvulkan.so.1",
            "/usr/lib/aarch64-linux-gnu/libvulkan.so.1",
            "/usr/lib64/libvulkan.so.1",
            "/usr/lib/libvulkan.so.1",
        ]
        .iter()
        .any(|p| std::path::Path::new(p).exists())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
fn rocm_present() -> bool {
    std::path::Path::new("/dev/kfd").exists()
        && (std::path::Path::new("/opt/rocm").exists() || run_tool("rocminfo", &[]).is_some())
}

// ---------------------------------------------------------------- detect

/// Detects GPUs for the current platform. `ram_total` is needed to size
/// unified memory on Apple Silicon.
pub fn detect_gpus(ram_total: u64) -> Vec<GpuInfo> {
    let vulkan = vulkan_loader_present();
    let nvidia: Vec<GpuInfo> = query_nvidia_smi()
        .iter()
        .map(|n| nvidia_to_gpu(n, vulkan))
        .collect();

    #[cfg(windows)]
    {
        let _ = ram_total;
        let adapters = run_tool(
            "powershell.exe",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                WINDOWS_ADAPTER_SCRIPT,
            ],
        )
        .map(|o| parse_windows_adapters_json(&o))
        .unwrap_or_default();
        merge_windows(nvidia, adapters, vulkan)
    }

    #[cfg(target_os = "linux")]
    {
        let _ = ram_total;
        let mut gpus = nvidia;
        gpus.extend(detect_linux_sysfs(vulkan, !gpus.is_empty()));
        gpus
    }

    #[cfg(target_os = "macos")]
    {
        let _ = (nvidia, vulkan);
        let displays = run_tool("system_profiler", &["SPDisplaysDataType", "-json"])
            .map(|o| parse_macos_displays_json(&o))
            .unwrap_or_default();
        macos_gpus(displays, ram_total, cfg!(target_arch = "aarch64"))
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (ram_total, vulkan);
        nvidia
    }
}

/// NVIDIA data from nvidia-smi is authoritative (it reports free VRAM);
/// other adapters come from the registry.
pub fn merge_windows(
    nvidia: Vec<GpuInfo>,
    adapters: Vec<WindowsAdapter>,
    vulkan: bool,
) -> Vec<GpuInfo> {
    let mut gpus = nvidia;
    for a in adapters {
        let vendor = adapter_vendor(&a);
        if vendor == GpuVendor::Nvidia && gpus.iter().any(|g| g.vendor == GpuVendor::Nvidia) {
            continue;
        }
        let integrated = looks_integrated(vendor, &a.name, a.vram);
        let mut backends = Vec::new();
        if vulkan && vendor != GpuVendor::Other {
            backends.push(Backend::Vulkan);
        }
        backends.push(Backend::DirectMl);
        gpus.push(GpuInfo {
            vendor,
            model: a.name,
            vram_total: a.vram,
            vram_available: None,
            driver: a.driver,
            compute_capability: None,
            unified_memory: integrated,
            integrated,
            backends,
        });
    }
    gpus
}

#[cfg(target_os = "linux")]
fn detect_linux_sysfs(vulkan: bool, have_nvidia: bool) -> Vec<GpuInfo> {
    use std::fs;
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return out;
    };
    let rocm = rocm_present();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let dev = entry.path().join("device");
        let vendor = fs::read_to_string(dev.join("vendor"))
            .map(|v| GpuVendor::from_pci_id(&v))
            .unwrap_or(GpuVendor::Other);
        if vendor == GpuVendor::Nvidia && have_nvidia {
            continue;
        }
        let read_u64 = |f: &str| {
            fs::read_to_string(dev.join(f))
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok())
        };
        let vram_total = read_u64("mem_info_vram_total");
        let vram_used = read_u64("mem_info_vram_used");
        let model = fs::read_to_string(dev.join("product_name"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| format!("{vendor:?} GPU"));
        let integrated = vram_total.unwrap_or(0) < 2 * 1024 * MIB;
        let mut backends = Vec::new();
        if vendor == GpuVendor::Amd && rocm && !integrated {
            backends.push(Backend::Rocm);
        }
        if vulkan && vendor != GpuVendor::Other {
            backends.push(Backend::Vulkan);
        }
        out.push(GpuInfo {
            vendor,
            model,
            vram_total,
            vram_available: vram_total.zip(vram_used).map(|(t, u)| t.saturating_sub(u)),
            driver: None,
            compute_capability: None,
            unified_memory: integrated,
            integrated,
            backends,
        });
    }
    out
}

/// Unified memory macOS lets the GPU wire (Metal's
/// `recommendedMaxWorkingSetSize`): about two thirds up to 36 GB, three
/// quarters above.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn apple_gpu_limit(ram_total: u64) -> u64 {
    if ram_total <= 36 * 1024 * MIB {
        ram_total / 3 * 2
    } else {
        ram_total / 4 * 3
    }
}

/// On Apple Silicon the GPU shares system memory, up to [`apple_gpu_limit`].
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn macos_gpus(displays: Vec<MacDisplay>, ram_total: u64, apple_silicon: bool) -> Vec<GpuInfo> {
    if apple_silicon {
        let model = displays
            .iter()
            .find(|d| d.model.to_ascii_lowercase().contains("apple"))
            .map(|d| d.model.clone())
            .unwrap_or_else(|| "Apple Silicon GPU".to_string());
        return vec![GpuInfo {
            vendor: GpuVendor::Apple,
            model,
            vram_total: Some(apple_gpu_limit(ram_total)),
            vram_available: None,
            driver: None,
            compute_capability: None,
            unified_memory: true,
            integrated: true,
            backends: vec![Backend::Metal],
        }];
    }
    displays
        .into_iter()
        .map(|d| {
            let vendor = GpuVendor::from_name(&format!("{} {}", d.vendor, d.model));
            GpuInfo {
                vendor,
                model: d.model,
                vram_total: d.vram_mib.map(|m| m * MIB),
                vram_available: None,
                driver: None,
                compute_capability: None,
                unified_memory: false,
                integrated: vendor == GpuVendor::Intel,
                backends: vec![Backend::Metal],
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nvidia_smi_with_compute_cap() {
        let out = "NVIDIA GeForce RTX 4090, 24564, 22000, 560.94, 8.9\n";
        let gpus = parse_nvidia_smi_csv(out);
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].name, "NVIDIA GeForce RTX 4090");
        assert_eq!(gpus[0].memory_total_mib, 24564);
        assert_eq!(gpus[0].memory_free_mib, 22000);
        assert_eq!(gpus[0].compute_capability.as_deref(), Some("8.9"));
    }

    #[test]
    fn parses_multi_gpu_without_compute_cap() {
        let out = "Tesla K80, 11441, 11000, 470.1\nNVIDIA RTX A6000, 49140, 48000, 550.1\n";
        let gpus = parse_nvidia_smi_csv(out);
        assert_eq!(gpus.len(), 2);
        assert!(gpus[0].compute_capability.is_none());
    }

    #[test]
    fn old_cuda_cards_do_not_get_cuda_backend() {
        let g = NvidiaSmiGpu {
            name: "Tesla K80".into(),
            memory_total_mib: 11441,
            memory_free_mib: 0,
            driver: "470".into(),
            compute_capability: Some("3.7".into()),
        };
        let info = nvidia_to_gpu(&g, true);
        assert!(!info.backends.contains(&Backend::Cuda));
        assert!(info.backends.contains(&Backend::Vulkan));
    }

    #[test]
    fn ignores_garbage_lines() {
        assert!(parse_nvidia_smi_csv("No devices were found\n").is_empty());
    }

    #[test]
    fn parses_windows_registry_adapters() {
        let json = r#"[{"name":"AMD Radeon RX 7900 XTX","provider":"Advanced Micro Devices, Inc.","driver":"31.0.24027.1012","qw":25753026560,"legacy":null},
                      {"name":"Microsoft Basic Display Adapter","provider":"Microsoft","driver":"10.0","qw":null,"legacy":0},
                      {"name":"Intel(R) UHD Graphics 770","provider":"Intel Corporation","driver":"31.0.101.4502","qw":null,"legacy":[0,0,0,8]}]"#;
        let adapters = parse_windows_adapters_json(json);
        assert_eq!(adapters.len(), 2);
        assert_eq!(adapters[0].vram, Some(25_753_026_560));
        assert_eq!(adapters[1].vram, Some(0x0800_0000));
    }

    #[test]
    fn parses_single_windows_adapter_object() {
        let json = r#"{"name":"NVIDIA GeForce RTX 3060","provider":"NVIDIA","driver":"32.0","qw":12884901888}"#;
        let adapters = parse_windows_adapters_json(json);
        assert_eq!(adapters.len(), 1);
    }

    #[test]
    fn windows_merge_prefers_nvidia_smi_and_flags_integrated() {
        let nv = vec![nvidia_to_gpu(
            &NvidiaSmiGpu {
                name: "NVIDIA GeForce RTX 5090 Laptop GPU".into(),
                memory_total_mib: 24463,
                memory_free_mib: 23000,
                driver: "580".into(),
                compute_capability: Some("12.0".into()),
            },
            true,
        )];
        let adapters = vec![
            WindowsAdapter {
                name: "NVIDIA GeForce RTX 5090 Laptop GPU".into(),
                provider: Some("NVIDIA".into()),
                driver: None,
                vram: Some(4 * 1024 * MIB),
            },
            WindowsAdapter {
                name: "Intel(R) Graphics".into(),
                provider: Some("Intel Corporation".into()),
                driver: None,
                vram: Some(128 * MIB),
            },
        ];
        let gpus = merge_windows(nv, adapters, true);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[0].vendor, GpuVendor::Nvidia);
        assert!(gpus[0].backends.contains(&Backend::Cuda));
        assert_eq!(gpus[1].vendor, GpuVendor::Intel);
        assert!(gpus[1].integrated);
    }

    #[test]
    fn apple_silicon_uses_unified_memory() {
        let json = r#"{"SPDisplaysDataType":[{"sppci_model":"Apple M3 Max","spdisplays_vendor":"sppci_vendor_Apple","sppci_cores":"40"}]}"#;
        let displays = parse_macos_displays_json(json);
        let gpus = macos_gpus(displays, 64 * 1024 * MIB, true);
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].model, "Apple M3 Max");
        assert!(gpus[0].unified_memory);
        assert_eq!(gpus[0].vram_total, Some(48 * 1024 * MIB));
        assert_eq!(gpus[0].backends, vec![Backend::Metal]);
        // Smaller Macs: macOS gives the GPU about two thirds.
        let gpus = macos_gpus(Vec::new(), 18 * 1024 * MIB, true);
        assert_eq!(gpus[0].vram_total, Some(12 * 1024 * MIB));
    }

    #[test]
    fn intel_mac_parses_vram_units() {
        let json = r#"{"SPDisplaysDataType":[{"sppci_model":"AMD Radeon Pro 5500M","spdisplays_vendor":"AMD (0x1002)","spdisplays_vram":"8 GB"}]}"#;
        let gpus = macos_gpus(parse_macos_displays_json(json), 0, false);
        assert_eq!(gpus[0].vendor, GpuVendor::Amd);
        assert_eq!(gpus[0].vram_total, Some(8 * 1024 * MIB));
    }

    #[test]
    fn vendor_from_pci_id() {
        assert_eq!(GpuVendor::from_pci_id("0x10de\n"), GpuVendor::Nvidia);
        assert_eq!(GpuVendor::from_pci_id("0x1002"), GpuVendor::Amd);
        assert_eq!(GpuVendor::from_pci_id("0x8086"), GpuVendor::Intel);
    }
}
