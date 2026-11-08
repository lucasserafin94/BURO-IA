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
        let _ = buro_model_manager::cleanup::remove_dir_all_auto(&tmp, "MCP runtime staging");
        let (f, t) = (file.clone(), tmp.clone());
        tokio::task::spawn_blocking(move || buro_model_manager::archive::extract(&f, &t))
            .await
            .map_err(|e| McpError::Install(e.to_string()))?
            .map_err(|e| McpError::Install(e.to_string()))?;
        buro_model_manager::cleanup::replace_dir_auto(&tmp, &dir, "old MCP runtime")
            .map_err(|e| McpError::Install(e.to_string()))?;
        buro_model_manager::cleanup::remove_file_auto(&file, "MCP runtime archive");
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
        // Each folder as the disk has it, one separator style throughout:
        // `uv` links `cpython-3.12-…` to the Python it installs, and that
        // link must point at a folder that really exists (see
        // [`physical_dir`]).
        env.extend(
            leaf_dirs(&self.root, physical_dir)
                .into_iter()
                .map(|(k, p)| (k.to_string(), p.display().to_string())),
        );
        env.extend(
            [
                ("DO_NOT_TRACK", "1".into()),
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

/// The folders `bun` and `uv` write to, by variable, relative to the MCP
/// root.
const TOOL_DIRS: &[(&str, &str)] = &[
    ("BUN_INSTALL", "runtimes/bun-home"),
    ("BUN_INSTALL_CACHE_DIR", "cache/bun"),
    ("BUN_RUNTIME_TRANSPILER_CACHE_PATH", "cache/bun-transpiler"),
    ("UV_CACHE_DIR", "cache/uv"),
    ("UV_PYTHON_INSTALL_DIR", "runtimes/python"),
    ("UV_PYTHON_BIN_DIR", "runtimes/python-bin"),
    ("UV_TOOL_DIR", "runtimes/uv-tools"),
];

/// Each of [`TOOL_DIRS`] under `root`, resolved one by one: a folder made by
/// a packaged process can sit in the package's copy even when its parent
/// is on the real disk, so resolving only the root is not enough.
fn leaf_dirs(root: &Path, resolve: impl Fn(&Path) -> PathBuf) -> Vec<(&'static str, PathBuf)> {
    TOOL_DIRS
        .iter()
        .map(|(k, rel)| (*k, resolve(&join_parts(root, rel))))
        .collect()
}

impl Runtimes {
    /// Creates the folders `bun` and `uv` write to, so [`Self::env`] can
    /// give each one as the disk has it ([`physical_dir`] needs it to exist).
    pub fn prepare_dirs(&self) -> McpResult<()> {
        for (_, rel) in TOOL_DIRS {
            std::fs::create_dir_all(join_parts(&self.root, rel))?;
        }
        Ok(())
    }

    /// Folder where `uv` keeps the Pythons it downloads.
    pub fn python_dir(&self) -> PathBuf {
        physical_dir(&join_parts(&self.root, "runtimes/python"))
    }

    /// The exact version (`3.12.15`) of a Python `uv` already installed for
    /// `requested` (`3.12`), newest patch first. Asking `uv` for it skips the
    /// `cpython-3.12-…` version link entirely (it is only made for, and only
    /// needed by, a minor-version request).
    pub fn installed_python(&self, requested: &str) -> Option<String> {
        installed_patch(&self.python_dir(), requested)
    }

    /// Removes the version links (`cpython-3.12-…`, junctions or symlinks)
    /// whose target is gone, so `uv` makes them again; a real Python folder
    /// is never touched. Returns how many went.
    pub fn remove_stale_python_links(&self) -> usize {
        let mut removed = 0;
        for p in stale_links(&self.python_dir()) {
            // A junction (or directory symlink) goes with `remove_dir`,
            // which removes the link only, never what it pointed to.
            if std::fs::remove_dir(&p).is_ok() || std::fs::remove_file(&p).is_ok() {
                removed += 1;
            }
        }
        if removed > 0 {
            tracing::info!(removed, "removed broken Python version links");
        }
        removed
    }
}

/// `cpython-*` entries of `dir` that are links (junctions count) whose
/// target does not exist.
fn stale_links(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("cpython-"))
        .map(|e| e.path())
        .filter(|p| {
            std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
                && std::fs::metadata(p).is_err()
        })
        .collect();
    out.sort();
    out
}

/// The newest `cpython-<requested>.<patch>-…` real folder (not a link) in
/// `dir` holding a Python, as `<requested>.<patch>`. `requested` must be a
/// minor version (`3.12`); anything else gives `None`.
fn installed_patch(dir: &Path, requested: &str) -> Option<String> {
    let parts: Vec<&str> = requested.split('.').collect();
    if parts.len() != 2 || !parts.iter().all(|p| is_number(p)) {
        return None;
    }
    let prefix = format!("cpython-{requested}.");
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
        .filter(|e| {
            let p = e.path();
            p.join("python.exe").is_file() || p.join("bin").is_dir()
        })
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let patch = name.strip_prefix(&prefix)?.split('-').next()?.to_string();
            is_number(&patch)
                .then(|| patch.parse::<u32>().ok())
                .flatten()
        })
        .max()
        .map(|patch| format!("{requested}.{patch}"))
}

fn is_number(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Whether a `uv` failure is the Python version link it could not make.
pub fn python_link_failed(message: &str) -> bool {
    message.contains("minor version link")
}

/// The folder as the disk really has it, when it exists.
///
/// A program started from inside a packaged (MSIX) app on Windows (BURO
/// opened by another app) has its writes under `%LOCALAPPDATA%` stored in
/// that package's private copy. Files read back fine through the usual
/// path, but a junction that `uv` makes points at the usual path, which
/// does not exist on disk: "Missing expected target directory for Python
/// minor version link". The final path of the opened folder is the real
/// one. Anywhere else it is the same folder.
pub fn physical_dir(p: &Path) -> PathBuf {
    match std::fs::canonicalize(p) {
        Ok(c) => strip_verbatim(&c),
        Err(_) => p.to_path_buf(),
    }
}

/// `\\?\C:\x` → `C:\x` and `\\?\UNC\srv\share` → `\\srv\share`: the plain
/// form every program accepts. Other forms stay as they are.
fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return PathBuf::from(rest);
        }
    }
    p.to_path_buf()
}

/// `base` joined with each part of a `/`-separated relative path, so the
/// result uses the system separator only.
fn join_parts(base: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .filter(|c| !c.is_empty())
        .fold(base.to_path_buf(), |acc, c| acc.join(c))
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
    fn paths_use_one_separator_style() {
        let base = PathBuf::from("root");
        let p = join_parts(&base, "runtimes/python");
        assert_eq!(p, base.join("runtimes").join("python"));
        if cfg!(windows) {
            let r = Runtimes::new(PathBuf::from(r"C:\nao-existe-buro\mcp"));
            let env = r.env();
            for k in ["UV_PYTHON_INSTALL_DIR", "UV_CACHE_DIR", "UV_TOOL_DIR"] {
                let v = &env.iter().find(|(a, _)| a == k).unwrap().1;
                assert!(!v.contains('/'), "{k}={v}");
            }
        }
    }

    #[test]
    fn verbatim_prefix_is_removed() {
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\C:\Users\x\mcp")),
            PathBuf::from(r"C:\Users\x\mcp")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\UNC\srv\share\mcp")),
            PathBuf::from(r"\\srv\share\mcp")
        );
        let guid = r"\\?\Volume{1}\mcp";
        assert_eq!(strip_verbatim(Path::new(guid)), PathBuf::from(guid));
        assert_eq!(
            strip_verbatim(Path::new("/home/x")),
            PathBuf::from("/home/x")
        );
    }

    #[test]
    fn physical_dir_of_an_existing_folder_is_absolute_and_plain() {
        let dir = tempfile::tempdir().unwrap();
        let p = physical_dir(dir.path());
        assert!(p.is_absolute());
        assert!(!p.display().to_string().starts_with(r"\\?\"));
        assert!(p.is_dir());
        // A folder that does not exist is left as given.
        let missing = dir.path().join("nao-existe");
        assert_eq!(physical_dir(&missing), missing);
    }

    #[test]
    fn only_broken_version_links_are_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let r = Runtimes::new(dir.path().join("root"));
        std::fs::create_dir_all(r.root().join("runtimes").join("python")).unwrap();
        let py = r.python_dir();
        let real = py.join("cpython-3.12.15-windows-x86_64-none");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("python.exe"), b"x").unwrap();
        let good = py.join("cpython-3.12-good");
        let broken = py.join("cpython-3.12-broken");
        let gone = dir.path().join("gone");
        std::fs::create_dir_all(&gone).unwrap();
        // Junctions (Windows) and symlinks (Unix) need no privilege: a
        // failure here is a broken test setup, not a reason to pass.
        assert!(make_dir_link(&real, &good), "could not make a junction");
        assert!(make_dir_link(&gone, &broken), "could not make a junction");
        std::fs::remove_dir(&gone).unwrap();
        assert_eq!(stale_links(&py), vec![broken.clone()]);
        // A real folder named like a link never counts.
        std::fs::create_dir_all(py.join("cpython-3.11-real")).unwrap();
        assert_eq!(stale_links(&py), vec![broken.clone()]);
        assert!(stale_links(&dir.path().join("nada")).is_empty());
        // Removing it takes the link only.
        assert_eq!(r.remove_stale_python_links(), 1);
        assert!(real.join("python.exe").is_file());
        assert!(good.join("python.exe").is_file());
        assert!(stale_links(&py).is_empty());
    }

    #[cfg(windows)]
    fn make_dir_link(target: &Path, link: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .is_ok_and(|o| o.status.success())
    }

    #[cfg(unix)]
    fn make_dir_link(target: &Path, link: &Path) -> bool {
        std::os::unix::fs::symlink(target, link).is_ok()
    }

    #[test]
    fn every_tool_folder_is_resolved_on_its_own() {
        let root = PathBuf::from("mcp-root");
        let seen = std::cell::RefCell::new(Vec::new());
        let dirs = leaf_dirs(&root, |p| {
            seen.borrow_mut().push(p.to_path_buf());
            PathBuf::from("fisico").join(p)
        });
        let seen = seen.into_inner();
        // One call per folder, with the folder itself (never the root alone).
        assert_eq!(seen.len(), TOOL_DIRS.len());
        assert!(!seen.contains(&root));
        let py = root.join("runtimes").join("python");
        assert!(seen.contains(&py));
        let (_, got) = dirs
            .iter()
            .find(|(k, _)| *k == "UV_PYTHON_INSTALL_DIR")
            .unwrap();
        assert_eq!(got, &PathBuf::from("fisico").join(&py));
        assert!(dirs.iter().any(|(k, _)| *k == "UV_CACHE_DIR"));
        assert!(dirs.iter().any(|(k, _)| *k == "UV_TOOL_DIR"));
    }

    #[test]
    fn prepared_folders_exist_and_env_points_at_them() {
        let dir = tempfile::tempdir().unwrap();
        let r = Runtimes::new(dir.path().join("mcp"));
        r.prepare_dirs().unwrap();
        let env = r.env();
        for (k, _) in TOOL_DIRS {
            let v = &env.iter().find(|(a, _)| a == k).unwrap().1;
            assert!(Path::new(v).is_dir(), "{k}={v}");
            assert!(!v.starts_with(r"\\?\"), "{k}={v}");
        }
        assert_eq!(
            r.python_dir(),
            physical_dir(&r.root().join("runtimes").join("python"))
        );
    }

    #[test]
    fn the_installed_patch_version_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let py = dir.path();
        assert_eq!(installed_patch(py, "3.12"), None);
        let mk = |name: &str| {
            let d = py.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("python.exe"), b"x").unwrap();
        };
        mk("cpython-3.12.9-windows-x86_64-none");
        mk("cpython-3.12.15-windows-x86_64-none");
        mk("cpython-3.13.1-windows-x86_64-none");
        // A partial folder (no Python inside) does not count.
        std::fs::create_dir_all(py.join("cpython-3.12.99-windows-x86_64-none")).unwrap();
        // Neither does the version link's own name.
        std::fs::create_dir_all(py.join("cpython-3.12-windows-x86_64-none")).unwrap();
        assert_eq!(installed_patch(py, "3.12").as_deref(), Some("3.12.15"));
        assert_eq!(installed_patch(py, "3.13").as_deref(), Some("3.13.1"));
        assert_eq!(installed_patch(py, "3.11"), None);
        // Only a minor version is completed.
        assert_eq!(installed_patch(py, "3.12.15"), None);
        assert_eq!(installed_patch(py, "3"), None);
        assert_eq!(installed_patch(py, "3.x"), None);
        assert_eq!(installed_patch(&py.join("nada"), "3.12"), None);
    }

    #[test]
    fn the_version_link_failure_is_recognised() {
        assert!(python_link_failed(
            r"error: Missing expected target directory for Python minor version link at `C:\x`"
        ));
        assert!(!python_link_failed("error: No solution found"));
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
