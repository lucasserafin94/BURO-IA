//! Portable runtimes for MCP servers: `bun` (npm packages) and `uv`
//! (PyPI packages, plus the Python it downloads). Pinned by version, size
//! and sha256, downloaded into `<data>/mcp/runtimes`, never installed on the
//! system: no PATH changes, no registry entries, caches inside BURO's
//! folder. Bumping a version means updating every archive below with the
//! sizes and digests from the GitHub release API (`assets[].digest`).

use crate::{McpError, McpResult};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

pub const BUN_VERSION: &str = "1.4.3";
pub const UV_VERSION: &str = "0.13.1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeKind {
    Bun,
    Uv,
}

impl RuntimeKind {
    pub fn label(self) -> &'static str {
        match self {
            RuntimeKind::Bun => "bun",
            RuntimeKind::Uv => "uv",
        }
    }

    fn version(self) -> &'static str {
        match self {
            RuntimeKind::Bun => BUN_VERSION,
            RuntimeKind::Uv => UV_VERSION,
        }
    }

    fn binary(self) -> &'static str {
        match (self, cfg!(windows)) {
            (RuntimeKind::Bun, true) => "bun.exe",
            (RuntimeKind::Bun, false) => "bun",
            (RuntimeKind::Uv, true) => "uv.exe",
            (RuntimeKind::Uv, false) => "uv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Archive {
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

const BUN_BASE: &str = "https://github.com/oven-sh/bun/releases/download/bun-v1.4.3/";
const UV_BASE: &str = "https://github.com/astral-sh/uv/releases/download/0.13.1/";

/// (os, arch) → archive. x64 uses bun's "baseline" build, which runs on
/// CPUs without AVX2.
const BUN: &[(&str, &str, Archive)] = &[
    (
        "windows",
        "x86_64",
        Archive {
            url: "bun-windows-x64-baseline.zip",
            size: 44_639_910,
            sha256: "d7a7d3eb216614544aab0cde2d8d9f2e4e87839bf5a30a1cd11d077f02d84e0c",
        },
    ),
    (
        "windows",
        "aarch64",
        Archive {
            url: "bun-windows-aarch64.zip",
            size: 39_940_383,
            sha256: "5e8f142ef722cbc9f67dc068a166e46ee72be8307b38cac7186589d2face668f",
        },
    ),
    (
        "linux",
        "x86_64",
        Archive {
            url: "bun-linux-x64-baseline.zip",
            size: 42_015_103,
            sha256: "1fc2edac843102909e3a1be1d8d9802cc6071cf074e67e88231f4ffe0f8b397b",
        },
    ),
    (
        "linux",
        "aarch64",
        Archive {
            url: "bun-linux-aarch64.zip",
            size: 41_786_424,
            sha256: "efa9813da5ed72423bf847f916e8d2c47c0d776add972354026a75e10da9aa21",
        },
    ),
    (
        "macos",
        "aarch64",
        Archive {
            url: "bun-darwin-aarch64.zip",
            size: 30_530_705,
            sha256: "80afd4c069b46a6fa8f3ec520bebc750a7843e4a8d5b9583d29ad436c00a3403",
        },
    ),
    (
        "macos",
        "x86_64",
        Archive {
            url: "bun-darwin-x64.zip",
            size: 33_229_351,
            sha256: "62660e6438eb872278877acca77e1152d5d031324df368d4a81b428211489d2d",
        },
    ),
];

const UV: &[(&str, &str, Archive)] = &[
    (
        "windows",
        "x86_64",
        Archive {
            url: "uv-x86_64-pc-windows-msvc.zip",
            size: 15_308_685,
            sha256: "3b2661a463a5baea7f5076ea2b25ab71d77f36a6c0d809e5350651792f80a672",
        },
    ),
    (
        "windows",
        "aarch64",
        Archive {
            url: "uv-aarch64-pc-windows-msvc.zip",
            size: 15_802_989,
            sha256: "ec7846a5939b4654afee24f2d82bf6fde71bd7a6952d7748f1135ab301dd0a49",
        },
    ),
    (
        "linux",
        "x86_64",
        Archive {
            url: "uv-x86_64-unknown-linux-gnu.tar.gz",
            size: 16_738_706,
            sha256: "eadd9d27c134ab5ac1ffd4473b97a741407f3ea238288f03121fc4deddf90220",
        },
    ),
    (
        "linux",
        "aarch64",
        Archive {
            url: "uv-aarch64-unknown-linux-gnu.tar.gz",
            size: 15_838_367,
            sha256: "9041c73c99fdc5892cf128140beb354eca9231d502068cc36e6cb53a8e59ad14",
        },
    ),
    (
        "macos",
        "aarch64",
        Archive {
            url: "uv-aarch64-apple-darwin.tar.gz",
            size: 14_280_170,
            sha256: "cfe454573412ff7380d15fc7dae5997ab53ffce72fce0a78e91ddbc84001acd2",
        },
    ),
    (
        "macos",
        "x86_64",
        Archive {
            url: "uv-x86_64-apple-darwin.tar.gz",
            size: 17_491_796,
            sha256: "bb7b805bdcf3d0bc8c74ceb94569e6b3e8aa35bd492acdbb9d46bf46d9d4ff6b",
        },
    ),
];

/// The archive for this computer, or `None` when there is no build for it.
pub fn archive_for(kind: RuntimeKind, os: &str, arch: &str) -> Option<(String, Archive)> {
    let (table, base) = match kind {
        RuntimeKind::Bun => (BUN, BUN_BASE),
        RuntimeKind::Uv => (UV, UV_BASE),
    };
    table
        .iter()
        .find(|(o, a, _)| *o == os && *a == arch)
        .map(|(_, _, a)| (format!("{base}{}", a.url), *a))
}

/// Where runtimes, caches and installed servers live.
#[derive(Debug, Clone)]
pub struct Runtimes {
    root: PathBuf,
}

impl Runtimes {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn dir(&self, kind: RuntimeKind) -> PathBuf {
        self.root
            .join("runtimes")
            .join(format!("{}-{}", kind.label(), kind.version()))
    }

    /// The runtime's executable, when installed.
    pub fn binary(&self, kind: RuntimeKind) -> Option<PathBuf> {
        find_file(&self.dir(kind), kind.binary(), 3)
    }

    /// Downloads and unpacks the runtime if missing (sha256 checked).
    pub async fn ensure(
        &self,
        kind: RuntimeKind,
        on_progress: &(dyn Fn(u64, u64) + Send + Sync),
        cancel: &CancellationToken,
    ) -> McpResult<PathBuf> {
        if let Some(b) = self.binary(kind) {
            return Ok(b);
        }
        let (url, archive) = archive_for(kind, std::env::consts::OS, std::env::consts::ARCH)
            .ok_or_else(|| {
                McpError::Install(format!(
                    "{} não tem versão para este sistema ({} {})",
                    kind.label(),
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ))
            })?;
        let downloads = self.root.join("downloads");
        let file = downloads.join(archive.url);
        buro_model_manager::http::download_file(
            &buro_model_manager::http::default_client(),
            &url,
            &file,
            Some(archive.size),
            Some(archive.sha256),
            on_progress,
            cancel,
        )
        .await
        .map_err(|e| McpError::Install(e.to_string()))?;
        let dir = self.dir(kind);
        let tmp = dir.with_extension("tmp");
        let _ = std::fs::remove_dir_all(&tmp);
        let (f, t) = (file.clone(), tmp.clone());
        tokio::task::spawn_blocking(move || buro_model_manager::archive::extract(&f, &t))
            .await
            .map_err(|e| McpError::Install(e.to_string()))?
            .map_err(|e| McpError::Install(e.to_string()))?;
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::rename(&tmp, &dir)?;
        let _ = std::fs::remove_file(&file);
        let bin = self.binary(kind).ok_or_else(|| {
            McpError::Install(format!("{} não encontrado no pacote", kind.binary()))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(bin)
    }

    /// Environment for every child process: a short allowlist from the
    /// system (no secrets of other programs leak into servers) plus the
    /// variables that keep `bun` and `uv` inside BURO's folder.
    pub fn env(&self) -> Vec<(String, String)> {
        const KEEP: &[&str] = &[
            "SystemRoot",
            "SYSTEMROOT",
            "SystemDrive",
            "windir",
            "TEMP",
            "TMP",
            "TMPDIR",
            "USERPROFILE",
            "HOMEDRIVE",
            "HOMEPATH",
            "HOME",
            "APPDATA",
            "LOCALAPPDATA",
            "PATHEXT",
            "COMSPEC",
            "LANG",
            "LC_ALL",
            "TZ",
            "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE",
        ];
        let mut env: Vec<(String, String)> = KEEP
            .iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
            .collect();
        let mut path: Vec<PathBuf> = [RuntimeKind::Bun, RuntimeKind::Uv]
            .iter()
            .filter_map(|k| self.binary(*k))
            .filter_map(|b| b.parent().map(Path::to_path_buf))
            .collect();
        if cfg!(windows) {
            if let Ok(root) = std::env::var("SystemRoot") {
                path.push(PathBuf::from(&root).join("System32"));
                path.push(PathBuf::from(root));
            }
        } else {
            path.extend(["/usr/bin", "/bin"].map(PathBuf::from));
        }
        if let Ok(p) = std::env::join_paths(path) {
            env.push(("PATH".into(), p.to_string_lossy().into_owned()));
        }
        let at = |p: &str| self.root.join(p).display().to_string();
        env.extend(
            [
                ("BUN_INSTALL", at("runtimes/bun-home")),
                ("BUN_INSTALL_CACHE_DIR", at("cache/bun")),
                (
                    "BUN_RUNTIME_TRANSPILER_CACHE_PATH",
                    at("cache/bun-transpiler"),
                ),
                ("DO_NOT_TRACK", "1".into()),
                ("UV_CACHE_DIR", at("cache/uv")),
                ("UV_PYTHON_INSTALL_DIR", at("runtimes/python")),
                ("UV_PYTHON_BIN_DIR", at("runtimes/python-bin")),
                ("UV_TOOL_DIR", at("runtimes/uv-tools")),
                ("UV_PYTHON_PREFERENCE", "only-managed".into()),
                ("UV_PYTHON_INSTALL_REGISTRY", "0".into()),
                ("UV_NO_CONFIG", "1".into()),
                ("UV_NO_MODIFY_PATH", "1".into()),
                ("PYTHONUTF8", "1".into()),
                ("PYTHONIOENCODING", "utf-8".into()),
                ("NO_COLOR", "1".into()),
            ]
            .map(|(k, v)| (k.to_string(), v)),
        );
        env
    }
}

/// First file called `name` under `dir`, at most `depth` levels down.
fn find_file(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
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
        .find_map(|e| find_file(&e.path(), name, depth - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_platform_has_pinned_archives() {
        for kind in [RuntimeKind::Bun, RuntimeKind::Uv] {
            for (os, arch) in [
                ("windows", "x86_64"),
                ("linux", "x86_64"),
                ("macos", "aarch64"),
            ] {
                let (url, a) = archive_for(kind, os, arch).unwrap();
                assert!(url.starts_with("https://github.com/"), "{url}");
                assert_eq!(a.sha256.len(), 64);
                assert!(a.size > 1_000_000);
            }
        }
        assert!(archive_for(RuntimeKind::Bun, "freebsd", "x86_64").is_none());
    }

    #[test]
    fn env_keeps_everything_inside_buro() {
        let r = Runtimes::new(PathBuf::from("/buro/mcp"));
        let env = r.env();
        let get = |k: &str| env.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
        assert!(get("UV_PYTHON_INSTALL_DIR").unwrap().contains("buro"));
        assert_eq!(get("UV_PYTHON_PREFERENCE").unwrap(), "only-managed");
        assert_eq!(get("UV_PYTHON_INSTALL_REGISTRY").unwrap(), "0");
        // Nothing from the parent beyond the allowlist.
        assert!(env
            .iter()
            .all(|(k, _)| !k.contains("TOKEN") && !k.contains("KEY")));
    }

    #[test]
    fn finds_nested_binary() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("bun-windows-x64-baseline");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("bun.exe"), b"x").unwrap();
        assert_eq!(
            find_file(dir.path(), "bun.exe", 2),
            Some(nested.join("bun.exe"))
        );
        assert_eq!(find_file(dir.path(), "uv.exe", 2), None);
    }
}
