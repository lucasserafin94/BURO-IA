//! Speech for BURO: speech-to-text via whisper.cpp, and text-to-speech via
//! Piper ([`PiperEngine`]).
//!
//! BURO installs a pinned `whisper-cli` build on demand (verified by
//! sha256) and runs transcriptions as a short-lived child process. On
//! platforms without an official build (macOS), a `whisper-cli` already on
//! PATH (e.g. Homebrew `whisper-cpp`) is used.

mod names;
mod piper;
pub mod voice_note;
pub use names::{accept_correction, fix_names, VOCABULARY_PROMPT};
pub use piper::{
    select_piper_asset, speakable, PiperAsset, PiperEngine, MAX_SPOKEN_CHARS, PIPER_TAG,
};

use buro_model_manager::http::download_file;
use buro_model_registry::ModelFile;
use buro_runtime::{PullProgress, RuntimeError, RuntimeResult};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Pinned upstream release; update [`ASSETS`] together with it.
pub const WHISPER_TAG: &str = "b5907";
const GITHUB_DOWNLOAD: &str = "https://github.com/ggml-org/whisper.cpp/releases/download";
const HF_BASE: &str = "https://huggingface.co";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    TarGz,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WhisperAsset {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    pub kind: ArchiveKind,
}

const ASSETS: &[(&str, &str, WhisperAsset)] = &[
    (
        "windows",
        "x86_64",
        WhisperAsset {
            name: "whisper-bin-x64.zip",
            size: 9_168_428,
            sha256: "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
            kind: ArchiveKind::Zip,
        },
    ),
    (
        "windows",
        "aarch64",
        WhisperAsset {
            name: "whisper-bin-win-cpu-arm64.zip",
            size: 4_379_517,
            sha256: "4e522946827dcbc517d3cd7ee8d6cfe760e8143076924ac8513622694aa3ccfd",
            kind: ArchiveKind::Zip,
        },
    ),
    (
        "linux",
        "x86_64",
        WhisperAsset {
            name: "whisper-bin-ubuntu-x64.tar.gz",
            size: 10_413_708,
            sha256: "a6199027fe5b4239c84171d2bca4c0ff44ec86a515494d5a39b237b212d429bd",
            kind: ArchiveKind::TarGz,
        },
    ),
    (
        "linux",
        "aarch64",
        WhisperAsset {
            name: "whisper-bin-ubuntu-arm64.tar.gz",
            size: 4_623_550,
            sha256: "da2e86ac058e1db0281167355428665b82c0d92e4506d186a3894bec55ceefef",
            kind: ArchiveKind::TarGz,
        },
    ),
];

pub fn select_asset(os: &str, arch: &str) -> Option<WhisperAsset> {
    ASSETS
        .iter()
        .find(|(o, a, _)| *o == os && *a == arch)
        .map(|(_, _, asset)| *asset)
}

fn binary_name() -> &'static str {
    if cfg!(windows) {
        "whisper-cli.exe"
    } else {
        "whisper-cli"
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
        .filter(|e| e.path().is_dir())
        .find_map(|e| find_in(&e.path(), name, depth - 1))
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn safe_component(s: &str) -> RuntimeResult<&str> {
    let ok = !s.is_empty()
        && s.len() <= 80
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    ok.then_some(s)
        .ok_or_else(|| RuntimeError::Remote(format!("identificador inválido: {s}")))
}

fn local_name(repo_path: &str) -> &str {
    repo_path.rsplit('/').next().unwrap_or(repo_path)
}

/// Joins whisper-cli output lines into one transcript, dropping blank
/// lines, timestamps and the `[BLANK_AUDIO]` marker.
pub fn clean_transcript(stdout: &str) -> String {
    stdout
        .lines()
        .map(|l| {
            let l = l.trim();
            // "[00:00:00.000 --> 00:00:02.000]  text" when timestamps leak through.
            match l.strip_prefix('[').and_then(|r| r.split_once(']')) {
                Some((ts, rest)) if ts.contains("-->") => rest.trim(),
                _ => l,
            }
        })
        .filter(|l| !l.is_empty() && *l != "[BLANK_AUDIO]" && *l != "(silêncio)")
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

pub struct WhisperEngine {
    root: PathBuf,
    client: buro_model_manager::http::Client,
    hf_base: String,
    gh_base: String,
    /// Whether the binary last checked knows `--prompt` (an older
    /// whisper-cli on PATH may not, and it ignores unknown flags by
    /// printing its usage and exiting 0 with no text).
    prompt_support: std::sync::Mutex<Option<(PathBuf, bool)>>,
}

/// Whether whisper-cli's `--help` output lists the initial-prompt flag.
fn help_lists_prompt(help: &str) -> bool {
    help.lines()
        .any(|l| l.trim_start().starts_with("--prompt ") || l.contains(" --prompt "))
}

/// whisper-cli refused the arguments: it says so on stderr, prints its
/// usage, writes no text and still exits 0.
fn refused_arguments(stdout: &str, stderr: &str) -> bool {
    stdout.trim().is_empty() && (stderr.contains("error:") || stderr.contains("usage:"))
}

impl WhisperEngine {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            client: buro_model_manager::http::default_client(),
            hf_base: HF_BASE.into(),
            gh_base: GITHUB_DOWNLOAD.into(),
            prompt_support: std::sync::Mutex::new(None),
        }
    }

    pub fn with_hosts(mut self, hf: impl Into<String>, github: impl Into<String>) -> Self {
        self.hf_base = hf.into();
        self.gh_base = github.into();
        self
    }

    fn runtime_dir(&self) -> PathBuf {
        self.root.join("runtime").join(WHISPER_TAG)
    }

    /// BURO-installed `whisper-cli`, or one found on PATH.
    pub fn binary(&self) -> Option<PathBuf> {
        find_in(&self.runtime_dir(), binary_name(), 2).or_else(|| find_on_path(binary_name()))
    }

    pub fn runtime_installed(&self) -> bool {
        self.binary().is_some()
    }

    pub async fn install_runtime(
        &self,
        asset: WhisperAsset,
        on_progress: &(dyn Fn(u64, u64) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<()> {
        if find_in(&self.runtime_dir(), binary_name(), 2).is_some() {
            return Ok(());
        }
        let archive = self.root.join("downloads").join(asset.name);
        let url = format!("{}/{WHISPER_TAG}/{}", self.gh_base, asset.name);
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
        tokio::task::spawn_blocking(move || extract(&a, &s, asset.kind))
            .await
            .map_err(|e| RuntimeError::Remote(e.to_string()))??;
        buro_model_manager::cleanup::replace_dir_auto(&staging, &target, "old speech engine")
            .map_err(|e| RuntimeError::Remote(format!("erro ao instalar a voz: {e}")))?;
        buro_model_manager::cleanup::remove_file_auto(&archive, "speech engine archive");
        if find_in(&target, binary_name(), 2).is_none() {
            return Err(RuntimeError::Remote(
                "o pacote baixado não contém o whisper-cli".into(),
            ));
        }
        tracing::info!(
            tag = WHISPER_TAG,
            asset = asset.name,
            "installed whisper.cpp"
        );
        Ok(())
    }

    pub fn model_path(
        &self,
        model_id: &str,
        variant_id: &str,
        file: &ModelFile,
    ) -> RuntimeResult<PathBuf> {
        Ok(self
            .root
            .join("models")
            .join(safe_component(model_id)?)
            .join(safe_component(variant_id)?)
            .join(local_name(&file.path)))
    }

    pub fn model_installed(&self, model_id: &str, variant_id: &str, file: &ModelFile) -> bool {
        self.model_path(model_id, variant_id, file)
            .ok()
            .and_then(|p| {
                let verified = p.with_extension("verified");
                std::fs::metadata(&p)
                    .ok()
                    .map(|m| m.len() == file.size && verified.is_file())
            })
            .unwrap_or(false)
    }

    pub async fn install_model(
        &self,
        model_id: &str,
        variant_id: &str,
        file: &ModelFile,
        on_progress: &(dyn Fn(PullProgress) + Send + Sync),
        cancel: &CancellationToken,
    ) -> RuntimeResult<()> {
        let dest = self.model_path(model_id, variant_id, file)?;
        let url = format!("{}/{}/resolve/main/{}", self.hf_base, file.repo, file.path);
        let status = format!("pulling {}", local_name(&file.path));
        let progress = |done: u64, _t: u64| {
            on_progress(PullProgress {
                status: status.clone(),
                digest: Some(file.path.clone()),
                total: Some(file.size),
                completed: Some(done),
            })
        };
        if !std::fs::metadata(&dest).is_ok_and(|m| m.len() == file.size) {
            download_file(
                &self.client,
                &url,
                &dest,
                Some(file.size),
                Some(&file.sha256),
                &progress,
                cancel,
            )
            .await?;
        }
        std::fs::write(dest.with_extension("verified"), WHISPER_TAG)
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
        let dir = self
            .root
            .join("models")
            .join(safe_component(model_id)?)
            .join(safe_component(variant_id)?);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| RuntimeError::Remote(e.to_string()))?;
        }
        Ok(())
    }

    /// Whether `bin` accepts `--prompt`, asked once per binary (`--help`).
    async fn supports_prompt(&self, bin: &Path) -> bool {
        if let Some((p, ok)) = self.prompt_support.lock().ok().and_then(|g| g.clone()) {
            if p == bin {
                return ok;
            }
        }
        let mut cmd = tokio::process::Command::new(bin);
        cmd.arg("--help")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let out = match tokio::time::timeout(Duration::from_secs(15), cmd.output()).await {
            Ok(Ok(o)) => o,
            // Not cached: the next transcription asks again.
            _ => return false,
        };
        let help = format!(
            "{}
{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let ok = help_lists_prompt(&help);
        if !ok {
            tracing::warn!("whisper-cli without --prompt: technical names are not hinted");
        }
        if let Ok(mut g) = self.prompt_support.lock() {
            *g = Some((bin.to_path_buf(), ok));
        }
        ok
    }

    /// Transcribes a 16 kHz mono WAV file. `language` is an ISO code or
    /// `None` for auto-detection. The vocabulary prompt
    /// ([`VOCABULARY_PROMPT`]) is passed when the binary supports it, and
    /// the names it still gets wrong are fixed with [`fix_names`].
    pub async fn transcribe(
        &self,
        model: &Path,
        wav: &Path,
        language: Option<&str>,
        cancel: &CancellationToken,
    ) -> RuntimeResult<String> {
        self.transcribe_hinted(model, wav, language, None, cancel)
            .await
    }

    /// [`WhisperEngine::transcribe`], with words the recording may have
    /// after BURO's own vocabulary.
    pub async fn transcribe_hinted(
        &self,
        model: &Path,
        wav: &Path,
        language: Option<&str>,
        hint: Option<&str>,
        cancel: &CancellationToken,
    ) -> RuntimeResult<String> {
        let bin = self.binary().ok_or(RuntimeError::NotInstalled)?;
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 16))
            .unwrap_or(4);
        let prompt = self.supports_prompt(&bin).await;
        let mut cmd = tokio::process::Command::new(&bin);
        if prompt {
            cmd.arg("--prompt").arg(match hint {
                Some(hint) => format!("{VOCABULARY_PROMPT} {hint}"),
                None => VOCABULARY_PROMPT.to_string(),
            });
        }
        cmd.arg("-m")
            .arg(model)
            .arg("-f")
            .arg(wav)
            .args(["-l", language.unwrap_or("auto"), "-nt", "-np"])
            .args(["-t", &threads.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        if let Some(dir) = bin.parent() {
            cmd.current_dir(dir);
            if cfg!(target_os = "linux") {
                cmd.env("LD_LIBRARY_PATH", dir);
            }
        }
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let child = cmd
            .spawn()
            .map_err(|e| RuntimeError::StartFailed(e.to_string()))?;
        let out = tokio::select! {
            _ = cancel.cancelled() => return Err(RuntimeError::Cancelled),
            r = tokio::time::timeout(Duration::from_secs(600), child.wait_with_output()) => r,
        };
        let out = out
            .map_err(|_| RuntimeError::Remote("a transcrição demorou demais".into()))?
            .map_err(|e| RuntimeError::Remote(e.to_string()))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let tail: String = err.lines().rev().take(5).collect::<Vec<_>>().join(" | ");
            tracing::error!(status = %out.status, %tail, "whisper-cli failed");
            return Err(RuntimeError::Remote(format!(
                "a transcrição falhou ({})",
                out.status
            )));
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        if refused_arguments(&stdout, &String::from_utf8_lossy(&out.stderr)) {
            tracing::error!("whisper-cli refused its arguments");
            return Err(RuntimeError::Remote(
                "o motor de voz não aceitou o pedido de transcrição".into(),
            ));
        }
        Ok(fix_names(&clean_transcript(&stdout)))
    }
}

fn extract(archive: &Path, target: &Path, kind: ArchiveKind) -> RuntimeResult<()> {
    let err = |e: &dyn std::fmt::Display| RuntimeError::Remote(format!("erro ao extrair: {e}"));
    let _ = buro_model_manager::cleanup::remove_dir_all_auto(target, "speech engine extraction");
    std::fs::create_dir_all(target).map_err(|e| err(&e))?;
    let file = std::fs::File::open(archive).map_err(|e| err(&e))?;
    match kind {
        ArchiveKind::Zip => {
            let mut z = zip::ZipArchive::new(file).map_err(|e| err(&e))?;
            for i in 0..z.len() {
                let mut entry = z.by_index(i).map_err(|e| err(&e))?;
                // `enclosed_name` rejects absolute paths and `..` (zip-slip).
                let Some(rel) = entry.enclosed_name() else {
                    return Err(RuntimeError::Remote("entrada insegura no pacote".into()));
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
            }
        }
        ArchiveKind::TarGz => {
            let gz = flate2::read::GzDecoder::new(file);
            let mut a = tar::Archive::new(gz);
            a.set_preserve_permissions(true);
            for entry in a.entries().map_err(|e| err(&e))? {
                let mut entry = entry.map_err(|e| err(&e))?;
                // `unpack_in` refuses entries that would escape `target`.
                let inside = entry.unpack_in(target).map_err(|e| err(&e))?;
                if !inside {
                    return Err(RuntimeError::Remote("entrada insegura no pacote".into()));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_per_platform() {
        assert_eq!(
            select_asset("windows", "x86_64").unwrap().kind,
            ArchiveKind::Zip
        );
        assert_eq!(
            select_asset("linux", "aarch64").unwrap().kind,
            ArchiveKind::TarGz
        );
        assert!(select_asset("macos", "aarch64").is_none());
    }

    #[test]
    fn cleans_transcripts() {
        assert_eq!(
            clean_transcript("\n Olá, tudo bem?\n\n[BLANK_AUDIO]\n"),
            "Olá, tudo bem?"
        );
        assert_eq!(
            clean_transcript(
                "[00:00:00.000 --> 00:00:02.000]  Bom dia\n[00:00:02.000 --> 00:00:03.000] BURO"
            ),
            "Bom dia BURO"
        );
    }

    #[test]
    fn detects_the_prompt_flag_and_refused_arguments() {
        let b5454 = "  -np,       --no-prints         [false  ] do not print anything other than the results
             --prompt PROMPT        [       ] initial prompt (max n_text_ctx/2 tokens)
";
        assert!(help_lists_prompt(b5454));
        assert!(!help_lists_prompt(
            "  -np,       --no-prints  do not print
  --carry-initial-prompt
"
        ));
        assert!(refused_arguments(
            "",
            "error: unknown argument: --prompt

usage: whisper-cli [options] file0"
        ));
        // A silent recording: no text, only the file-reading log.
        assert!(!refused_arguments(
            "",
            "read_audio_data: reading audio data from 'a.wav' ..."
        ));
        assert!(!refused_arguments(" Olá", "error: something"));
    }

    #[test]
    fn rejects_unsafe_ids() {
        let e = WhisperEngine::new(PathBuf::from("/x"));
        let f = ModelFile {
            role: "model".into(),
            repo: "r".into(),
            path: "a/ggml-small.bin".into(),
            size: 1,
            sha256: "0".repeat(64),
        };
        assert!(e.model_path("..", "v", &f).is_err());
        assert!(e
            .model_path("whisper-small", "q8_0", &f)
            .unwrap()
            .ends_with("ggml-small.bin"));
    }

    #[test]
    fn extracts_tar_gz_and_blocks_traversal() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let tgz = dir.path().join("a.tar.gz");
        {
            let f = std::fs::File::create(&tgz).unwrap();
            let gz = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
            let mut b = tar::Builder::new(gz);
            let data = b"bin";
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, "pkg/whisper-cli", &data[..]).unwrap();
            b.into_inner().unwrap().finish().unwrap().flush().unwrap();
        }
        let out = dir.path().join("out");
        extract(&tgz, &out, ArchiveKind::TarGz).unwrap();
        assert!(out.join("pkg").join("whisper-cli").is_file());
    }
}
