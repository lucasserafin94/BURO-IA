//! stable-diffusion.cpp engine: installs a pinned `sd-cli` release, keeps
//! model files under BURO's own directory and runs generations as a child
//! process (so VRAM is released as soon as the image is done).

use buro_model_manager::http::download_file;
use buro_model_registry::{sanitize_sd_extra_args, SdCppRef};
use buro_runtime::{PullProgress, RuntimeError, RuntimeResult};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

/// Pinned upstream release. Bumping it means updating [`ASSETS`] with the
/// new names, sizes and sha256 digests from the GitHub release API.
pub const SD_CPP_TAG: &str = "master-1122-3b12781";
/// The Linux builds stay on this release: from master-1100 on they are
/// built on Ubuntu 26.04 and would not start on older Linux (glibc).
const SD_CPP_LINUX_TAG: &str = "master-1024-77b72a2";
const GITHUB_DOWNLOAD: &str = "https://github.com/leejet/stable-diffusion.cpp/releases/download";
const HF_BASE: &str = "https://huggingface.co";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageBackend {
    Vulkan,
    Metal,
    Cpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseAsset {
    /// The release that holds the file (see [`SD_CPP_LINUX_TAG`]).
    pub tag: &'static str,
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

const ASSETS: &[(&str, &str, ImageBackend, ReleaseAsset)] = &[
    (
        "windows",
        "x86_64",
        ImageBackend::Vulkan,
        ReleaseAsset {
            tag: SD_CPP_TAG,
            name: "sd-master-3b12781-bin-win-vulkan-x64.zip",
            size: 30_956_351,
            sha256: "efcc3785bcae2d1b2e70e1cee54fa163fa40e65185369f06ab8ff3e0c880b3aa",
        },
    ),
    (
        "windows",
        "x86_64",
        ImageBackend::Cpu,
        ReleaseAsset {
            tag: SD_CPP_TAG,
            name: "sd-master-3b12781-bin-win-cpu-x64.zip",
            size: 19_005_519,
            sha256: "8f77526a3e2768ed710ab0050c57dc4e1c6bac9ab163a63f899721e785def6aa",
        },
    ),
    (
        "linux",
        "x86_64",
        ImageBackend::Vulkan,
        ReleaseAsset {
            tag: SD_CPP_LINUX_TAG,
            name: "sd-master-77b72a2-bin-Linux-Ubuntu-24.04-x86_64-vulkan.zip",
            size: 37_649_874,
            sha256: "3833cb636e1ecef8a5445c8547e13d1771583158880fb20a70a602fdc4da0f2e",
        },
    ),
    (
        "linux",
        "x86_64",
        ImageBackend::Cpu,
        ReleaseAsset {
            tag: SD_CPP_LINUX_TAG,
            name: "sd-master-77b72a2-bin-Linux-Ubuntu-24.04-x86_64.zip",
            size: 27_325_752,
            sha256: "d44a17e278412bd45c1847a91d30a69146b9bb9144c91a61fa0e357d7e2466af",
        },
    ),
    (
        "macos",
        "aarch64",
        ImageBackend::Metal,
        ReleaseAsset {
            tag: SD_CPP_TAG,
            name: "sd-master-3b12781-bin-Darwin-macOS-26.7.2-arm64.zip",
            size: 39_644_163,
            sha256: "efb501ec271393e43b08d25eed37ab26c154134fa495501923a5c17417b8782a",
        },
    ),
];

/// Picks the release build for a platform. Falls back to the CPU build when
/// the preferred GPU build does not exist for that platform.
pub fn select_asset(
    os: &str,
    arch: &str,
    preferred: ImageBackend,
) -> Option<(ImageBackend, ReleaseAsset)> {
    let pick = |b: ImageBackend| {
        ASSETS
            .iter()
            .find(|(o, a, be, _)| *o == os && *a == arch && *be == b)
            .map(|(_, _, be, asset)| (*be, *asset))
    };
    pick(preferred)
        .or_else(|| pick(ImageBackend::Metal))
        .or_else(|| pick(ImageBackend::Cpu))
}

fn safe_component(s: &str) -> RuntimeResult<&str> {
    let ok = !s.is_empty()
        && s.len() <= 80
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && s != "."
        && s != "..";
    if ok {
        Ok(s)
    } else {
        Err(RuntimeError::Remote(format!("identificador inválido: {s}")))
    }
}

/// File name used locally for a repository path (`a/b/c.gguf` → `c.gguf`).
fn local_name(repo_path: &str) -> &str {
    repo_path.rsplit('/').next().unwrap_or(repo_path)
}

fn flag_for(role: &str) -> Option<&'static str> {
    Some(match role {
        "diffusionModel" => "--diffusion-model",
        "model" => "-m",
        "vae" => "--vae",
        "audioVae" => "--audio-vae",
        "llm" => "--llm",
        "clipL" => "--clip_l",
        "clipG" => "--clip_g",
        "t5xxl" => "--t5xxl",
        _ => return None,
    })
}

/// Output size for editing an image: keeps its aspect ratio with the long
/// side at `long_side`, both sides multiples of 64 (what the models expect).
pub fn edit_size(width: u32, height: u32, long_side: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (long_side, long_side);
    }
    let scale = f64::from(long_side) / f64::from(width.max(height));
    let round = |v: u32| (((f64::from(v) * scale) / 64.0).round() as u32).max(4) * 64;
    (round(width), round(height))
}

/// Parses `name<TAB>description` lines of `sd-cli --list-devices`.
pub fn parse_devices(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let (name, desc) = l.split_once('\t')?;
            let name = name.trim();
            let ok = !name.is_empty() && !name.contains(' ') && !name.contains(':');
            ok.then(|| (name.to_string(), desc.trim().to_string()))
        })
        .collect()
}

/// Picks the device for the dedicated GPU: the one whose description
/// matches the profiled GPU name, else the first GPU that is not an
/// integrated Intel/AMD adapter. `None` means CPU / let sd-cli decide.
pub fn pick_device(devices: &[(String, String)], gpu_name: Option<&str>) -> Option<String> {
    let gpus: Vec<&(String, String)> = devices
        .iter()
        .filter(|(n, _)| !n.eq_ignore_ascii_case("cpu"))
        .collect();
    if let Some(name) = gpu_name.map(str::to_ascii_lowercase) {
        if let Some((n, _)) = gpus.iter().find(|(_, d)| {
            d.to_ascii_lowercase().contains(&name) || name.contains(&d.to_ascii_lowercase())
        }) {
            return Some(n.clone());
        }
    }
    let integrated = |d: &str| {
        let d = d.to_ascii_lowercase();
        d == "intel(r) graphics"
            || d.contains("uhd")
            || d.contains("iris")
            || d.contains("radeon(tm) graphics")
    };
    gpus.iter()
        .find(|(_, d)| !integrated(d))
        .map(|(n, _)| n.clone())
}

/// Extracts `current/total` from an `sd-cli` progress bar line such as
/// `  |=====>     | 3/8 - 1.20s/it`.
pub fn parse_progress(line: &str) -> Option<(u32, u32)> {
    if !line.contains('|') {
        return None;
    }
    line.split_whitespace().find_map(|tok| {
        let (a, b) = tok.split_once('/')?;
        let cur = a.parse::<u32>().ok()?;
        let total = b.parse::<u32>().ok()?;
        (total > 0 && cur <= total).then_some((cur, total))
    })
}

#[derive(Debug, Clone)]
pub struct GenerateRequest {
    pub prompt: String,
    pub negative_prompt: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub seed: i64,
    /// Keep weights in RAM and stream them to VRAM (low-VRAM machines).
    pub offload_to_cpu: bool,
    /// Backend device to run on (e.g. `Vulkan0`). `None` lets sd-cli pick,
    /// which on laptops can be the integrated GPU (it reports more
    /// "free" shared memory).
    pub device: Option<String>,
    /// Image to edit (img2img); the prompt describes the desired result.
    pub init_image: Option<std::path::PathBuf>,
    /// How much of the original is replaced (0 keeps it, 1 ignores it).
    pub strength: Option<f32>,
    /// Decode the image in tiles: the last step needs far less VRAM (used
    /// again after running out of video memory).
    pub low_memory: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GenerateOutcome {
    pub path: PathBuf,
    pub seed: i64,
    pub duration_ms: u64,
}

pub struct SdCppEngine {
    root: PathBuf,
    client: reqwest::Client,
    hf_base: String,
    gh_base: String,
}

impl SdCppEngine {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .user_agent(concat!("BURO-AI/", env!("CARGO_PKG_VERSION")))
                .build()
                .unwrap_or_default(),
            hf_base: HF_BASE.into(),
            gh_base: GITHUB_DOWNLOAD.into(),
        }
    }

    /// Overrides download hosts (tests / mirrors).
    pub fn with_hosts(mut self, hf: impl Into<String>, github: impl Into<String>) -> Self {
        self.hf_base = hf.into();
        self.gh_base = github.into();
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn runtime_dir(&self) -> PathBuf {
        self.root.join("runtime").join(SD_CPP_TAG)
    }

    /// Path of the installed `sd-cli`, if any.
    pub fn binary(&self) -> Option<PathBuf> {
        let name = if cfg!(windows) {
            "sd-cli.exe"
        } else {
            "sd-cli"
        };
        let dir = self.runtime_dir();
        let direct = dir.join(name);
        if direct.is_file() {
            return Some(direct);
        }
        // Some archives nest the binaries one directory deep.
        std::fs::read_dir(&dir)
            .ok()?
            .flatten()
            .map(|e| e.path().join(name))
            .find(|p| p.is_file())
    }

    pub fn runtime_installed(&self) -> bool {
        self.binary().is_some()
    }

    /// Downloads and unpacks the pinned `sd-cli` build (verified by sha256).
    pub async fn install_runtime(
        &self,
        asset: ReleaseAsset,
        on_progress: &(dyn Fn(u64, u64) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<()> {
        if self.runtime_installed() {
            return Ok(());
        }
        let zip_path = self.root.join("downloads").join(asset.name);
        let url = format!("{}/{}/{}", self.gh_base, asset.tag, asset.name);
        download_file(
            &self.client,
            &url,
            &zip_path,
            Some(asset.size),
            Some(asset.sha256),
            on_progress,
            cancel,
        )
        .await?;
        let target = self.runtime_dir();
        let staging = target.with_extension("staging");
        let zip_for_task = zip_path.clone();
        let staging_for_task = staging.clone();
        tokio::task::spawn_blocking(move || extract_zip(&zip_for_task, &staging_for_task))
            .await
            .map_err(|e| RuntimeError::Remote(e.to_string()))??;
        buro_model_manager::cleanup::replace_dir_auto(&staging, &target, "old image engine")
            .map_err(|e| RuntimeError::Remote(format!("erro ao instalar o motor: {e}")))?;
        buro_model_manager::cleanup::remove_file_auto(&zip_path, "image engine archive");
        if !self.runtime_installed() {
            return Err(RuntimeError::Remote(
                "o pacote baixado não contém o sd-cli".into(),
            ));
        }
        tracing::info!(
            tag = SD_CPP_TAG,
            asset = asset.name,
            "installed stable-diffusion.cpp"
        );
        Ok(())
    }

    pub fn model_dir(&self, model_id: &str, variant_id: &str) -> RuntimeResult<PathBuf> {
        Ok(self
            .root
            .join("models")
            .join(safe_component(model_id)?)
            .join(safe_component(variant_id)?))
    }

    /// True when every file is present with the pinned size and the
    /// verification marker was written after the last download.
    pub fn model_installed(&self, model_id: &str, variant_id: &str, spec: &SdCppRef) -> bool {
        let Ok(dir) = self.model_dir(model_id, variant_id) else {
            return false;
        };
        dir.join(".verified").is_file()
            && spec.files.iter().all(|f| {
                std::fs::metadata(dir.join(local_name(&f.path))).is_ok_and(|m| m.len() == f.size)
            })
    }

    /// Downloads every missing file of a model, verifying sha256.
    pub async fn install_model(
        &self,
        model_id: &str,
        variant_id: &str,
        spec: &SdCppRef,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<()> {
        let dir = self.model_dir(model_id, variant_id)?;
        buro_model_manager::cleanup::remove_file_auto(
            &dir.join(".verified"),
            "manifest reset before installing a model",
        );
        for f in &spec.files {
            let dest = dir.join(local_name(&f.path));
            if std::fs::metadata(&dest).is_ok_and(|m| m.len() == f.size) {
                on_progress(PullProgress {
                    status: format!("pulling {}", local_name(&f.path)),
                    digest: Some(f.path.clone()),
                    total: Some(f.size),
                    completed: Some(f.size),
                });
                continue;
            }
            let url = format!("{}/{}/resolve/main/{}", self.hf_base, f.repo, f.path);
            let status = format!("pulling {}", local_name(&f.path));
            let path = f.path.clone();
            let size = f.size;
            let progress = |done: u64, _total: u64| {
                on_progress(PullProgress {
                    status: status.clone(),
                    digest: Some(path.clone()),
                    total: Some(size),
                    completed: Some(done),
                })
            };
            download_file(
                &self.client,
                &url,
                &dest,
                Some(f.size),
                Some(&f.sha256),
                &progress,
                cancel,
            )
            .await?;
        }
        on_progress(PullProgress {
            status: "verifying sha256 digest".into(),
            digest: None,
            total: None,
            completed: None,
        });
        std::fs::create_dir_all(&dir).map_err(|e| RuntimeError::Remote(e.to_string()))?;
        std::fs::write(dir.join(".verified"), SD_CPP_TAG)
            .map_err(|e| RuntimeError::Remote(e.to_string()))?;
        on_progress(PullProgress {
            status: "success".into(),
            digest: None,
            total: None,
            completed: None,
        });
        Ok(())
    }

    pub fn remove_model(&self, model_id: &str, variant_id: &str) -> RuntimeResult<()> {
        let dir = self.model_dir(model_id, variant_id)?;
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| RuntimeError::Remote(e.to_string()))?;
        }
        Ok(())
    }

    /// Devices reported by `sd-cli --list-devices` as (name, description).
    pub async fn list_devices(&self) -> Vec<(String, String)> {
        let Some(bin) = self.binary() else {
            return Vec::new();
        };
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.arg("--list-devices")
            .current_dir(bin.parent().unwrap_or(Path::new(".")))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        match tokio::time::timeout(Duration::from_secs(20), cmd.output()).await {
            Ok(Ok(out)) => parse_devices(&String::from_utf8_lossy(&out.stdout)),
            _ => Vec::new(),
        }
    }

    /// Builds the `sd-cli` argument list (exposed for tests).
    pub fn build_args(
        &self,
        model_dir: &Path,
        spec: &SdCppRef,
        req: &GenerateRequest,
        out: &Path,
    ) -> RuntimeResult<Vec<String>> {
        let mut args = Vec::new();
        for f in &spec.files {
            let flag = flag_for(&f.role).ok_or_else(|| {
                RuntimeError::Remote(format!("papel de arquivo desconhecido: {}", f.role))
            })?;
            args.push(flag.to_string());
            args.push(model_dir.join(local_name(&f.path)).display().to_string());
        }
        args.extend([
            "-p".into(),
            req.prompt.clone(),
            "--cfg-scale".into(),
            spec.cfg_scale.clone(),
            "--steps".into(),
            spec.steps.to_string(),
            "-W".into(),
            req.width.unwrap_or(spec.width).to_string(),
            "-H".into(),
            req.height.unwrap_or(spec.height).to_string(),
            "-s".into(),
            req.seed.to_string(),
            "-o".into(),
            out.display().to_string(),
        ]);
        if let Some(n) = req
            .negative_prompt
            .as_ref()
            .filter(|n| !n.trim().is_empty())
        {
            args.push("-n".into());
            args.push(n.clone());
        }
        if let Some(s) = &spec.sampler {
            args.push("--sampling-method".into());
            args.push(s.clone());
        }
        if req.offload_to_cpu {
            args.push("--offload-to-cpu".into());
        }
        if req.low_memory && !spec.extra_args.iter().any(|a| a == "--vae-tiling") {
            args.push("--vae-tiling".into());
        }
        if let Some(d) = &req.device {
            args.push("--backend".into());
            args.push(d.clone());
        }
        if let Some(init) = &req.init_image {
            args.push("-i".into());
            args.push(init.display().to_string());
            args.push("--strength".into());
            args.push(format!(
                "{:.2}",
                req.strength.unwrap_or(0.65).clamp(0.05, 1.0)
            ));
        }
        // Defense in depth: the registry already strips unknown flags from
        // remote catalogs; never pass anything outside the allowlist.
        let extra = sanitize_sd_extra_args(&spec.extra_args);
        if extra.len() != spec.extra_args.len() {
            tracing::warn!("ignoring non-allowlisted sd-cli arguments");
        }
        args.extend(extra);
        Ok(args)
    }

    /// Runs one generation. `on_step(current, total)` reports sampling
    /// progress; `on_phase` reports a short status (loading, sampling…).
    #[allow(clippy::too_many_arguments)]
    pub async fn generate(
        &self,
        model_id: &str,
        variant_id: &str,
        spec: &SdCppRef,
        req: &GenerateRequest,
        out: &Path,
        on_step: &(dyn Fn(u32, u32) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<GenerateOutcome> {
        let bin = self.binary().ok_or(RuntimeError::NotInstalled)?;
        if !self.model_installed(model_id, variant_id, spec) {
            return Err(RuntimeError::ModelNotFound(format!(
                "{model_id}/{variant_id}"
            )));
        }
        let dir = self.model_dir(model_id, variant_id)?;
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| RuntimeError::Remote(e.to_string()))?;
        }
        let args = self.build_args(&dir, spec, req, out)?;
        let started = Instant::now();

        let mut cmd = tokio::process::Command::new(&bin);
        cmd.args(&args)
            .current_dir(bin.parent().unwrap_or(Path::new(".")))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| RuntimeError::StartFailed(e.to_string()))?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let tail = std::sync::Mutex::new(std::collections::VecDeque::<String>::new());
        let steps = spec.steps;
        let handle_line = |line: &str| {
            let line = line.trim();
            if line.is_empty() {
                return;
            }
            if let Some((cur, total)) = parse_progress(line) {
                if total == steps {
                    on_step(cur, total);
                }
                return;
            }
            if let Ok(mut t) = tail.lock() {
                if t.len() >= 12 {
                    t.pop_front();
                }
                t.push_back(line.to_string());
            }
        };

        let read_out = read_lines(stdout, &handle_line);
        let read_err = read_lines(stderr, &handle_line);
        let status = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(RuntimeError::Cancelled);
            }
            (_, _, status) = async { tokio::join!(read_out, read_err, child.wait()) } => status,
        };
        let status = status.map_err(|e| RuntimeError::Remote(e.to_string()))?;
        if !status.success() || !out.is_file() {
            let detail = tail
                .lock()
                .map(|t| t.iter().cloned().collect::<Vec<_>>().join("\n"))
                .unwrap_or_default();
            tracing::error!(%status, %detail, "sd-cli failed");
            let lower = detail.to_ascii_lowercase();
            return Err(RuntimeError::Remote(
                if lower.contains("out of memory") || lower.contains("outofdevicememory") {
                    "memória insuficiente na placa de vídeo".to_string()
                } else {
                    format!("o gerador de imagens falhou ({status})")
                },
            ));
        }
        Ok(GenerateOutcome {
            path: out.to_path_buf(),
            seed: req.seed,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }
}

/// Reads a child pipe and splits on `\n` *and* `\r` (progress bars redraw
/// with carriage returns).
async fn read_lines<R: tokio::io::AsyncRead + Unpin>(
    pipe: Option<R>,
    on_line: &(dyn Fn(&str) + Send + Sync),
) {
    let Some(mut pipe) = pipe else { return };
    let mut buf = [0u8; 4096];
    let mut acc: Vec<u8> = Vec::new();
    loop {
        match pipe.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                for &b in &buf[..n] {
                    if b == b'\n' || b == b'\r' {
                        on_line(&String::from_utf8_lossy(&acc));
                        acc.clear();
                    } else {
                        acc.push(b);
                    }
                }
            }
        }
    }
    if !acc.is_empty() {
        on_line(&String::from_utf8_lossy(&acc));
    }
}

/// Extracts a zip archive, refusing entries that escape the target
/// directory (zip-slip).
fn extract_zip(zip_path: &Path, target: &Path) -> RuntimeResult<()> {
    let err = |e: &dyn std::fmt::Display| RuntimeError::Remote(format!("erro ao extrair: {e}"));
    let _ = buro_model_manager::cleanup::remove_dir_all_auto(target, "image engine extraction");
    std::fs::create_dir_all(target).map_err(|e| err(&e))?;
    let file = std::fs::File::open(zip_path).map_err(|e| err(&e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| err(&e))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| err(&e))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(RuntimeError::Remote(format!(
                "entrada insegura no pacote: {}",
                entry.name().map(|n| n.into_owned()).unwrap_or_default()
            )));
        };
        let out = target.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| err(&e))?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| err(&e))?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| err(&e))?;
        std::io::copy(&mut entry, &mut w).map_err(|e| err(&e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(mode) = entry.unix_mode() {
                let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use buro_model_registry::ModelFile;

    fn spec() -> SdCppRef {
        SdCppRef {
            files: vec![
                ModelFile {
                    role: "diffusionModel".into(),
                    repo: "org/repo".into(),
                    path: "dit.gguf".into(),
                    size: 3,
                    sha256: "x".repeat(64),
                },
                ModelFile {
                    role: "vae".into(),
                    repo: "org/repo".into(),
                    path: "split/vae/ae.safetensors".into(),
                    size: 2,
                    sha256: "y".repeat(64),
                },
            ],
            steps: 8,
            cfg_scale: "1.0".into(),
            width: 1024,
            height: 1024,
            sampler: Some("euler".into()),
            extra_args: vec!["--clip-on-cpu".into()],
        }
    }

    #[test]
    fn selects_assets_per_platform() {
        let (b, a) = select_asset("windows", "x86_64", ImageBackend::Vulkan).unwrap();
        assert_eq!(b, ImageBackend::Vulkan);
        assert!(a.name.contains("win-vulkan"));
        let (b, _) = select_asset("linux", "x86_64", ImageBackend::Metal).unwrap();
        assert_eq!(b, ImageBackend::Cpu);
        let (b, _) = select_asset("macos", "aarch64", ImageBackend::Vulkan).unwrap();
        assert_eq!(b, ImageBackend::Metal);
        assert!(select_asset("windows", "aarch64", ImageBackend::Vulkan).is_none());
    }

    #[test]
    fn parses_progress_bars() {
        assert_eq!(
            parse_progress("  |=====>     | 3/8 - 1.20s/it"),
            Some((3, 8))
        );
        assert_eq!(parse_progress("[INFO] loading 3/8 files"), None);
        assert_eq!(parse_progress("|====| 9/8"), None);
    }

    #[test]
    fn builds_cli_arguments() {
        let e = SdCppEngine::new(PathBuf::from("/buro"));
        let req = GenerateRequest {
            prompt: "a dog".into(),
            negative_prompt: None,
            width: None,
            height: Some(768),
            seed: 7,
            offload_to_cpu: true,
            device: None,
            init_image: None,
            strength: None,
            low_memory: false,
        };
        let args = e
            .build_args(Path::new("/m"), &spec(), &req, Path::new("/out.png"))
            .unwrap();
        let joined = args.join(" ");
        assert!(joined.contains("--diffusion-model"));
        assert!(joined.contains("ae.safetensors"));
        assert!(!joined.contains("split/vae"));
        assert!(joined.contains("-W 1024 -H 768 -s 7"));
        assert!(joined.contains("--sampling-method euler"));
        assert!(joined.ends_with("--offload-to-cpu --clip-on-cpu"));
        assert!(!joined.contains("--vae-tiling"));
        let econ = GenerateRequest {
            low_memory: true,
            ..req
        };
        let args = e
            .build_args(Path::new("/m"), &spec(), &econ, Path::new("/out.png"))
            .unwrap();
        assert_eq!(args.iter().filter(|a| *a == "--vae-tiling").count(), 1);
    }

    #[test]
    fn build_args_ignores_non_allowlisted_extra_args() {
        let e = SdCppEngine::new(PathBuf::from("/buro"));
        let mut s = spec();
        s.extra_args = vec![
            "--clip-on-cpu".into(),
            "-o".into(),
            "/etc/evil".into(),
            "--lora-model-dir".into(),
            "/tmp".into(),
        ];
        let req = GenerateRequest {
            prompt: "a cat".into(),
            negative_prompt: None,
            width: None,
            height: None,
            seed: 1,
            offload_to_cpu: false,
            device: None,
            init_image: None,
            strength: None,
            low_memory: false,
        };
        let args = e
            .build_args(Path::new("/m"), &s, &req, Path::new("/out.png"))
            .unwrap();
        assert!(args.iter().any(|a| a == "--clip-on-cpu"));
        assert!(!args
            .iter()
            .any(|a| a == "/etc/evil" || a == "--lora-model-dir"));
        assert_eq!(args.iter().filter(|a| *a == "-o").count(), 1);
    }

    #[test]
    fn picks_dedicated_gpu_over_integrated() {
        let out = "Vulkan0\tNVIDIA GeForce RTX 5090 Laptop GPU\nVulkan1\tIntel(R) Graphics\nCPU\tIntel(R) Core(TM) Ultra 9 290HX Plus\n";
        let devs = parse_devices(out);
        assert_eq!(devs.len(), 3);
        assert_eq!(
            pick_device(&devs, Some("NVIDIA GeForce RTX 5090 Laptop GPU")).as_deref(),
            Some("Vulkan0")
        );
        // Order reversed and no profile name: still skips the iGPU.
        let rev = vec![devs[1].clone(), devs[0].clone(), devs[2].clone()];
        assert_eq!(pick_device(&rev, None).as_deref(), Some("Vulkan0"));
        assert_eq!(pick_device(&[devs[2].clone()], None), None);
        assert!(parse_devices("load_backend: loaded Vulkan backend from x").is_empty());
    }

    #[test]
    fn rejects_unsafe_ids() {
        let e = SdCppEngine::new(PathBuf::from("/buro"));
        assert!(e.model_dir("../etc", "x").is_err());
        assert!(e.model_dir("z-image", "q4_k").is_ok());
    }

    #[tokio::test]
    async fn installs_model_files_and_marks_verified() {
        use buro_model_manager::http::hex;
        use sha2::{Digest, Sha256};
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let s = MockServer::start().await;
        Mock::given(path("/org/repo/resolve/main/dit.gguf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"abc".to_vec()))
            .mount(&s)
            .await;
        Mock::given(path("/org/repo/resolve/main/split/vae/ae.safetensors"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"de".to_vec()))
            .mount(&s)
            .await;
        let mut sp = spec();
        sp.files[0].sha256 = hex(&Sha256::digest(b"abc"));
        sp.files[1].sha256 = hex(&Sha256::digest(b"de"));
        let dir = tempfile::tempdir().unwrap();
        let e = SdCppEngine::new(dir.path().to_path_buf()).with_hosts(s.uri(), s.uri());
        assert!(!e.model_installed("m", "v", &sp));
        let seen = std::sync::Mutex::new(Vec::new());
        e.install_model(
            "m",
            "v",
            &sp,
            &|p| seen.lock().unwrap().push(p.status),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(e.model_installed("m", "v", &sp));
        assert_eq!(
            seen.lock().unwrap().last().map(String::as_str),
            Some("success")
        );
        e.remove_model("m", "v").unwrap();
        assert!(!e.model_installed("m", "v", &sp));
    }

    #[test]
    fn ltx_catalog_entry_passes_audio_vae_and_gemma_encoder() {
        let doc =
            buro_model_registry::RegistryDocument::parse(buro_model_registry::BUNDLED_REGISTRY)
                .unwrap();
        let m = doc.models.iter().find(|m| m.id == "ltx-2.5-22b").unwrap();
        let spec = m.variants[0].runtime_refs.sd_cpp.clone().unwrap();
        let e = SdCppEngine::new(std::path::PathBuf::from("root"));
        let req = GenerateRequest {
            prompt: "p".into(),
            negative_prompt: None,
            width: None,
            height: None,
            seed: 1,
            offload_to_cpu: true,
            device: None,
            init_image: None,
            strength: None,
            low_memory: false,
        };
        let a = e
            .build_args(
                std::path::Path::new("m"),
                &spec,
                &req,
                std::path::Path::new("o.webm"),
            )
            .unwrap()
            .join(" ");
        assert!(a.contains("--audio-vae"), "{a}");
        assert!(a.contains("--llm"), "{a}");
        assert!(a.contains("-M vid_gen --video-frames 97 --fps 24"), "{a}");
    }

    #[test]
    fn edit_size_keeps_aspect_in_multiples_of_64() {
        assert_eq!(edit_size(1024, 1024, 1024), (1024, 1024));
        assert_eq!(edit_size(4000, 3000, 1024), (1024, 768));
        assert_eq!(edit_size(1080, 1920, 1024), (576, 1024));
        assert_eq!(edit_size(0, 10, 1024), (1024, 1024));
    }

    #[test]
    fn init_image_adds_img2img_args() {
        let e = SdCppEngine::new(std::path::PathBuf::from("root"));
        let spec = buro_model_registry::SdCppRef {
            files: vec![],
            steps: 8,
            cfg_scale: "1.0".into(),
            width: 1024,
            height: 1024,
            sampler: None,
            extra_args: vec![],
        };
        let req = GenerateRequest {
            prompt: "p".into(),
            negative_prompt: None,
            width: None,
            height: None,
            seed: 1,
            offload_to_cpu: false,
            device: None,
            init_image: Some("in.png".into()),
            strength: Some(0.6),
            low_memory: false,
        };
        let a = e
            .build_args(
                std::path::Path::new("m"),
                &spec,
                &req,
                std::path::Path::new("o.png"),
            )
            .unwrap();
        let i = a.iter().position(|x| x == "-i").unwrap();
        assert_eq!(a[i + 1], "in.png");
        assert_eq!(
            a[a.iter().position(|x| x == "--strength").unwrap() + 1],
            "0.60"
        );
    }
}
