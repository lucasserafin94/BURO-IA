//! Text-to-speech with Piper: natural local voices. BURO installs a pinned
//! `piper` build on demand (verified by sha256) and a voice from the
//! catalog (ONNX model + JSON config, both pinned), and synthesizes WAV
//! files in a short-lived child process without a console window.

use buro_model_manager::archive::extract;
use buro_model_manager::http::download_file;
use buro_model_registry::PiperRef;
use buro_runtime::{PullProgress, RuntimeError, RuntimeResult};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

/// Pinned upstream release; update [`PIPER_ASSETS`] together with it. The
/// release predates GitHub's asset digests: sizes and sha256 were computed
/// from the official files.
pub const PIPER_TAG: &str = "2023.11.14-2";
const GITHUB_DOWNLOAD: &str = "https://github.com/rhasspy/piper/releases/download";
const HF_BASE: &str = "https://huggingface.co";
/// Longest text spoken at once (about 5 minutes of speech).
pub const MAX_SPOKEN_CHARS: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PiperAsset {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

const PIPER_ASSETS: &[(&str, &str, PiperAsset)] = &[
    (
        "windows",
        "x86_64",
        PiperAsset {
            name: "piper_windows_amd64.zip",
            size: 22_477_236,
            sha256: "f3c58906402b24f3a96d92145f58acba6d86c9b5db896d207f78dc80811efcea",
        },
    ),
    (
        "linux",
        "x86_64",
        PiperAsset {
            name: "piper_linux_x86_64.tar.gz",
            size: 26_460_462,
            sha256: "a50cb45f355b7af1f6d758c1b360717877ba0a398cc8cbe6d2a7a3a26e225992",
        },
    ),
    (
        "macos",
        "aarch64",
        PiperAsset {
            name: "piper_macos_aarch64.tar.gz",
            size: 19_146_957,
            sha256: "6b1eb03b3735946cb35216e063e7eebcc33a6bbf5dd96ec0217959bf1cdcb0cc",
        },
    ),
    (
        "macos",
        "x86_64",
        PiperAsset {
            name: "piper_macos_x64.tar.gz",
            size: 19_146_927,
            sha256: "ced85c0a3df13945b1e623b878a48fdc2854d5c485b4b67f62857cf551deaf8b",
        },
    ),
];

pub fn select_piper_asset(os: &str, arch: &str) -> Option<PiperAsset> {
    PIPER_ASSETS
        .iter()
        .find(|(o, a, _)| *o == os && *a == arch)
        .map(|(_, _, asset)| *asset)
}

/// Text as it should be spoken: no Markdown marks, code, links, emojis or
/// reasoning blocks.
pub fn speakable(text: &str) -> String {
    let mut s = text.to_string();
    // Reasoning blocks.
    while let Some(start) = s.find("<think>") {
        match s[start..].find("</think>") {
            Some(end) => s.replace_range(start..start + end + "</think>".len(), ""),
            None => s.truncate(start),
        }
    }
    let mut out = String::new();
    let mut in_code = false;
    for line in s.lines() {
        let l = line.trim();
        if l.starts_with("```") {
            if !in_code {
                out.push_str("Segue um trecho de código, que está na tela.\n");
            }
            in_code = !in_code;
            continue;
        }
        if in_code || l.chars().all(|c| matches!(c, '-' | '|' | ':' | ' ')) && !l.is_empty() {
            continue;
        }
        let l = l.trim_start_matches(['#', '>', '-', '*', '+', ' ']);
        out.push_str(l);
        out.push('\n');
    }
    let no_marks: String = out
        .chars()
        .filter(|c| !matches!(c, '*' | '_' | '`' | '#' | '|' | '[' | ']') && !is_emoji(*c))
        .collect();
    let mut cleaned = no_marks
        .split_whitespace()
        .filter(|w| !w.starts_with("http://") && !w.starts_with("https://"))
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.chars().count() > MAX_SPOKEN_CHARS {
        cleaned = cleaned.chars().take(MAX_SPOKEN_CHARS).collect();
        cleaned.push_str("… A resposta completa está na tela.");
    }
    cleaned
}

fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0xFE0F | 0x200D)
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

fn local_name(repo_path: &str) -> &str {
    repo_path.rsplit('/').next().unwrap_or(repo_path)
}

fn binary_name() -> &'static str {
    if cfg!(windows) {
        "piper.exe"
    } else {
        "piper"
    }
}

fn find_in(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .find_map(|e| find_in(&e.path(), name, depth - 1))
}

pub struct PiperEngine {
    root: PathBuf,
    client: buro_model_manager::http::Client,
    hf_base: String,
    gh_base: String,
}

impl PiperEngine {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            client: buro_model_manager::http::default_client(),
            hf_base: HF_BASE.into(),
            gh_base: GITHUB_DOWNLOAD.into(),
        }
    }

    pub fn with_hosts(mut self, hf: impl Into<String>, github: impl Into<String>) -> Self {
        self.hf_base = hf.into();
        self.gh_base = github.into();
        self
    }

    fn runtime_dir(&self) -> PathBuf {
        self.root.join("runtime").join(PIPER_TAG)
    }

    pub fn binary(&self) -> Option<PathBuf> {
        find_in(&self.runtime_dir(), binary_name(), 2)
    }

    pub fn runtime_installed(&self) -> bool {
        self.binary().is_some()
    }

    pub async fn install_runtime(
        &self,
        asset: PiperAsset,
        on_progress: &(dyn Fn(u64, u64) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<()> {
        if self.runtime_installed() {
            return Ok(());
        }
        let archive = self.root.join("downloads").join(asset.name);
        let url = format!("{}/{PIPER_TAG}/{}", self.gh_base, asset.name);
        download_file(
            &self.client,
            &url,
            &archive,
            Some(asset.size),
            Some(asset.sha256),
            on_progress,
            cancel,
        )
        .await?;
        let target = self.runtime_dir();
        let staging = target.with_extension("staging");
        let (a, s) = (archive.clone(), staging.clone());
        tokio::task::spawn_blocking(move || {
            let _ = buro_model_manager::cleanup::remove_dir_all_auto(&s, "voice engine staging");
            extract(&a, &s)
        })
        .await
        .map_err(|e| RuntimeError::Remote(e.to_string()))??;
        buro_model_manager::cleanup::replace_dir_auto(&staging, &target, "old voice engine")
            .map_err(|e| RuntimeError::Remote(format!("erro ao instalar a voz: {e}")))?;
        buro_model_manager::cleanup::remove_file_auto(&archive, "voice engine archive");
        if !self.runtime_installed() {
            return Err(RuntimeError::Remote(
                "o pacote baixado não contém o piper".into(),
            ));
        }
        tracing::info!(tag = PIPER_TAG, asset = asset.name, "installed piper");
        Ok(())
    }

    fn voice_dir(&self, model_id: &str, variant_id: &str) -> RuntimeResult<PathBuf> {
        Ok(self
            .root
            .join("voices")
            .join(safe_component(model_id)?)
            .join(safe_component(variant_id)?))
    }

    pub fn voice_installed(&self, model_id: &str, variant_id: &str, spec: &PiperRef) -> bool {
        let Ok(dir) = self.voice_dir(model_id, variant_id) else {
            return false;
        };
        dir.join(".verified").is_file()
            && [&spec.model, &spec.config].iter().all(|f| {
                std::fs::metadata(dir.join(local_name(&f.path))).is_ok_and(|m| m.len() == f.size)
            })
    }

    /// Downloads the voice (model and config), verifying sha256.
    pub async fn install_voice(
        &self,
        model_id: &str,
        variant_id: &str,
        spec: &PiperRef,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<()> {
        let dir = self.voice_dir(model_id, variant_id)?;
        buro_model_manager::cleanup::remove_file_auto(
            &dir.join(".verified"),
            "manifest reset before installing a voice",
        );
        for f in [&spec.model, &spec.config] {
            let dest = dir.join(local_name(&f.path));
            if std::fs::metadata(&dest).is_ok_and(|m| m.len() == f.size) {
                continue;
            }
            let url = format!("{}/{}/resolve/main/{}", self.hf_base, f.repo, f.path);
            let status = format!("pulling {}", local_name(&f.path));
            let progress = |done: u64, _t: u64| {
                on_progress(PullProgress {
                    status: status.clone(),
                    digest: Some(f.path.clone()),
                    total: Some(f.size),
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
        std::fs::create_dir_all(&dir).map_err(|e| RuntimeError::Remote(e.to_string()))?;
        std::fs::write(dir.join(".verified"), PIPER_TAG)
            .map_err(|e| RuntimeError::Remote(e.to_string()))?;
        on_progress(PullProgress {
            status: "success".into(),
            digest: None,
            total: None,
            completed: None,
        });
        Ok(())
    }

    pub fn remove_voice(&self, model_id: &str, variant_id: &str) -> RuntimeResult<()> {
        let dir = self.voice_dir(model_id, variant_id)?;
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| RuntimeError::Remote(e.to_string()))?;
        }
        Ok(())
    }

    /// Speaks `text` (already cleaned with [`speakable`]) into a WAV file.
    /// `speed` 1 is the voice's own pace.
    pub async fn synthesize(
        &self,
        model_id: &str,
        variant_id: &str,
        spec: &PiperRef,
        text: &str,
        speed: f64,
        out: &Path,
    ) -> RuntimeResult<()> {
        let bin = self.binary().ok_or(RuntimeError::NotInstalled)?;
        if !self.voice_installed(model_id, variant_id, spec) {
            return Err(RuntimeError::ModelNotFound(format!(
                "{model_id}/{variant_id}"
            )));
        }
        if text.trim().is_empty() {
            return Err(RuntimeError::Remote("não há texto para falar".into()));
        }
        let dir = self.voice_dir(model_id, variant_id)?;
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| RuntimeError::Remote(e.to_string()))?;
        }
        let bin_dir = bin.parent().unwrap_or(Path::new(".")).to_path_buf();
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.arg("--model")
            .arg(dir.join(local_name(&spec.model.path)))
            .arg("--config")
            .arg(dir.join(local_name(&spec.config.path)))
            .arg("--output_file")
            .arg(out)
            .arg("--espeak_data")
            .arg(bin_dir.join("espeak-ng-data"));
        if speed.is_finite() && speed > 0.0 && speed != 1.0 {
            // How long each sound lasts.
            cmd.arg("--length_scale").arg(format!("{:.3}", 1.0 / speed));
        }
        cmd.current_dir(&bin_dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(target_os = "linux")]
        cmd.env("LD_LIBRARY_PATH", &bin_dir);
        #[cfg(target_os = "macos")]
        cmd.env("DYLD_LIBRARY_PATH", &bin_dir);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| RuntimeError::StartFailed(e.to_string()))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .await
                .map_err(|e| RuntimeError::Remote(e.to_string()))?;
            drop(stdin);
        }
        let output = tokio::time::timeout(Duration::from_secs(300), child.wait_with_output())
            .await
            .map_err(|_| RuntimeError::Remote("a voz demorou demais".into()))?
            .map_err(|e| RuntimeError::Remote(e.to_string()))?;
        if !output.status.success() || !out.is_file() {
            let err = String::from_utf8_lossy(&output.stderr);
            let last = err.lines().last().unwrap_or("falhou").to_string();
            return Err(RuntimeError::Remote(format!("a voz falhou: {last}")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speakable_text() {
        let t = "<think>pensando</think>## Título\n**Olá**, veja https://x.com 😊\n\n```py\nprint(1)\n```\n- item um\n| a | b |\n|---|---|";
        let s = speakable(t);
        assert_eq!(
            s,
            "Título Olá, veja Segue um trecho de código, que está na tela. item um a b"
        );
        let long = "a ".repeat(5000);
        assert!(speakable(&long).ends_with("A resposta completa está na tela."));
    }

    #[test]
    fn assets_are_pinned() {
        assert!(select_piper_asset("windows", "x86_64").is_some());
        assert!(select_piper_asset("macos", "aarch64").is_some());
        assert!(select_piper_asset("windows", "aarch64").is_none());
        for (_, _, a) in PIPER_ASSETS {
            assert_eq!(a.sha256.len(), 64);
        }
    }
}
