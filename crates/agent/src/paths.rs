//! Filesystem policy for agent tools: where the agent may read, and the
//! smaller area where it may change things.

use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PathError {
    #[error("caminho inválido: {0}")]
    Invalid(String),
    #[error("área protegida do sistema: {0}")]
    Protected(String),
    #[error("fora da pasta do usuário: {0}")]
    OutsideHome(String),
}

/// Expands `~`, makes relative paths relative to `home`, and removes `.`
/// and `..` lexically (so `home/../x` cannot escape).
pub fn resolve(input: &str, home: &Path) -> Result<PathBuf, PathError> {
    let input = input.trim();
    if input.is_empty() || input.contains('\0') {
        return Err(PathError::Invalid(input.into()));
    }
    let raw = if input == "~" {
        home.to_path_buf()
    } else if let Some(rest) = input
        .strip_prefix("~/")
        .or_else(|| input.strip_prefix("~\\"))
    {
        let rest = Path::new(rest);
        known_folder_path(rest, home).unwrap_or_else(|| home.join(rest))
    } else {
        let p = PathBuf::from(input);
        if p.is_absolute() {
            // "C:\Users\ana\Documentos" from a model that guessed the name.
            relative_to(&p, home)
                .and_then(|rel| known_folder_path(&rel, home))
                .unwrap_or(p)
        } else {
            known_folder_path(&p, home).unwrap_or_else(|| home.join(p))
        }
    };
    let mut out = PathBuf::new();
    for c in raw.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return Err(PathError::Invalid(input.into()));
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    Ok(out)
}

/// The system folder a name refers to ("Documentos", "Área de Trabalho"),
/// in any language the user says it.
fn known_folder(name: &str) -> Option<PathBuf> {
    let n: String = name
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'â' | 'ã' => 'a',
            'é' | 'ê' => 'e',
            'í' => 'i',
            'ó' | 'ô' => 'o',
            'ú' => 'u',
            other => other,
        })
        .collect();
    match n.as_str() {
        "documentos" | "documents" | "meus documentos" | "my documents" => dirs::document_dir(),
        "downloads" | "transferencias" => dirs::download_dir(),
        "desktop" | "area de trabalho" => dirs::desktop_dir(),
        "imagens" | "pictures" | "fotos" => dirs::picture_dir(),
        "musicas" | "music" | "musica" => dirs::audio_dir(),
        "videos" | "video" => dirs::video_dir(),
        _ => None,
    }
}

/// The system folder a person names ("Downloads", "Área de Trabalho"),
/// wherever it is on this computer.
pub fn user_folder(name: &str) -> Option<PathBuf> {
    known_folder(name.trim())
}

/// `p` relative to `home`, ignoring case on Windows ("C:\Users\Ana\x").
fn relative_to(p: &Path, home: &Path) -> Option<PathBuf> {
    if let Ok(rel) = p.strip_prefix(home) {
        return Some(rel.to_path_buf());
    }
    if !cfg!(windows) {
        return None;
    }
    let h: Vec<_> = home.components().collect();
    let c: Vec<_> = p.components().collect();
    let same = |a: &Component, b: &Component| {
        a.as_os_str().to_string_lossy().to_lowercase()
            == b.as_os_str().to_string_lossy().to_lowercase()
    };
    if c.len() < h.len() || !h.iter().zip(&c).all(|(a, b)| same(a, b)) {
        return None;
    }
    Some(c[h.len()..].iter().map(|x| x.as_os_str()).collect())
}

/// "Documentos/notas.txt" → the real Documents folder (Windows may move it
/// into OneDrive, and its name on disk is English). Only used when the
/// literal folder does not exist and the real one is inside `home`.
fn known_folder_path(rel: &Path, home: &Path) -> Option<PathBuf> {
    let mut parts = rel.components();
    let first = parts.next()?.as_os_str().to_str()?;
    if home.join(first).exists() {
        return None;
    }
    let dir = known_folder(first)?;
    dir.starts_with(home).then(|| dir.join(parts.as_path()))
}

fn lower(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").to_ascii_lowercase()
}

/// BURO's own data folder (database, MCP servers, sessions, keys), set by
/// the app. Off limits to the agent: a servers.json written there would
/// start any program on the next launch, without a terminal card.
static APP_DATA: OnceLock<PathBuf> = OnceLock::new();

/// Puts BURO's data folder off limits to the agent's file tools.
pub fn protect_app_data(dir: &Path) {
    let _ = APP_DATA.set(real_path(dir));
}

/// `p` as the file system sees it: short 8.3 names (`SSH~1`), symlinks
/// and junctions ("Application Data") resolved on the longest part that
/// exists, the rest (not created yet) kept as written. The protected areas
/// are checked on this path too, so another spelling cannot reach them.
pub fn real_path(p: &Path) -> PathBuf {
    let mut base = p.to_path_buf();
    let mut rest = Vec::new();
    loop {
        if let Ok(c) = std::fs::canonicalize(&base) {
            let mut out = strip_verbatim(c);
            out.extend(rest.iter().rev());
            return out;
        }
        match (base.file_name().map(|n| n.to_os_string()), base.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                base = parent.to_path_buf();
            }
            _ => return p.to_path_buf(),
        }
    }
}

/// `\\?\C:\x` → `C:\x`: the deny list and `inside` compare plain paths.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return p;
    }
    let Some(s) = p.to_str() else {
        return p;
    };
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(local) = s.strip_prefix(r"\\?\") {
        PathBuf::from(local)
    } else {
        p
    }
}

/// System and credential locations the agent never touches.
pub fn is_protected(p: &Path) -> bool {
    protected_with(p, APP_DATA.get().map(PathBuf::as_path))
}

const DENY_PREFIX: [&str; 11] = [
    "c:/windows",
    "c:/program files",
    "c:/programdata",
    "/etc",
    "/bin",
    "/sbin",
    "/usr",
    "/boot",
    "/system",
    "/library",
    "/private",
];

const DENY_PART: [&str; 21] = [
    "/.ssh",
    "/.gnupg",
    "/.aws",
    "/.azure",
    "/.kube",
    "/appdata/roaming/microsoft/credentials",
    "/appdata/roaming/microsoft/protect",
    "/appdata/local/microsoft/credentials",
    "/library/keychains",
    "/.password-store",
    "/.git-credentials",
    "/.netrc",
    "/.docker/config.json",
    "/.cargo/credentials",
    "/.config/gh",
    "/.buro-keys",
    // Browser profiles: saved passwords, cookies of logged-in sites.
    "/appdata/local/google/chrome/user data",
    "/appdata/local/microsoft/edge/user data",
    "/appdata/local/bravesoftware/brave-browser/user data",
    "/appdata/roaming/mozilla/firefox/profiles",
    "/appdata/roaming/opera software",
];

fn protected_with(p: &Path, app_data: Option<&Path>) -> bool {
    if app_data.is_some_and(|d| inside(p, d)) {
        return true;
    }
    let s = lower(p);
    let system = DENY_PREFIX
        .iter()
        .any(|d| s == *d || s.starts_with(&format!("{d}/")));
    (system && !in_user_temp(&s, user_temp())) || DENY_PART.iter().any(|d| s.contains(d))
}

/// The person's own temporary folder on macOS (`/var/folders/…/T`, really
/// `/private/var/folders/…/T`), both spellings, lowercase. It sits under
/// `/private` yet belongs to the person, like `AppData/Local/Temp` on
/// Windows and `/tmp` on Linux, which are not system areas either.
fn user_temp() -> &'static [String] {
    static TEMP: OnceLock<Vec<String>> = OnceLock::new();
    TEMP.get_or_init(|| {
        let t = std::env::temp_dir();
        [lower(&t), lower(&real_path(&t))]
            .into_iter()
            .map(|s| s.trim_end_matches('/').to_string())
            .filter(|s| is_macos_user_temp(s))
            .collect()
    })
}

/// `/var/folders/<a>/<b>/T` or `/private/var/folders/<a>/<b>/T`.
fn is_macos_user_temp(s: &str) -> bool {
    let rest = s
        .strip_prefix("/private/var/folders/")
        .or_else(|| s.strip_prefix("/var/folders/"));
    rest.is_some_and(|r| {
        let parts: Vec<&str> = r.split('/').collect();
        parts.len() == 3 && parts[2] == "t" && parts[..2].iter().all(|x| !x.is_empty())
    })
}

/// Whether `s` (lowercase) is inside one of the `temps`.
fn in_user_temp(s: &str, temps: &[String]) -> bool {
    temps.iter().any(|t| s.starts_with(&format!("{t}/")))
}

/// Whether a protected area lies inside `p` and would stop being protected
/// if `p` were moved or renamed: BURO's data folder, a system root, or a
/// location protected by where it sits (`AppData/Roaming/Microsoft/Protect`
/// is protected; after moving `AppData/Roaming` to `~/r`, `~/r/Microsoft/
/// Protect` would not be). Moving or deleting `p` is refused then.
pub fn contains_protected(p: &Path) -> bool {
    contains_protected_with(p, APP_DATA.get().map(PathBuf::as_path))
}

fn contains_protected_with(p: &Path, app_data: Option<&Path>) -> bool {
    if protected_with(p, app_data) || app_data.is_some_and(|d| inside(d, p)) {
        return true;
    }
    if DENY_PREFIX.iter().any(|d| inside(Path::new(d), p)) {
        return true;
    }
    let s = lower(p);
    let tail: Vec<&str> = s.split('/').filter(|c| !c.is_empty()).collect();
    DENY_PART.iter().any(|d| {
        let parts: Vec<&str> = d.split('/').filter(|c| !c.is_empty()).collect();
        // The first `k` parts of the protected location are the last `k`
        // parts of `p`: the rest of it may be inside `p`.
        (1..parts.len()).any(|k| {
            tail.len() >= k
                && tail[tail.len() - k..] == parts[..k]
                && exists_ignoring_case(p, &parts[k..])
        })
    })
}

/// Whether `base/parts…` exists, comparing names without case (the deny
/// list is lowercase). The last part matches as a prefix, like the deny
/// list does (`/opera software` covers `Opera Software Stable`).
fn exists_ignoring_case(base: &Path, parts: &[&str]) -> bool {
    let Some((first, rest)) = parts.split_first() else {
        return true;
    };
    let Ok(rd) = std::fs::read_dir(base) else {
        return false;
    };
    rd.flatten().any(|e| {
        let name = e.file_name().to_string_lossy().to_lowercase();
        let hit = if rest.is_empty() {
            name.starts_with(first)
        } else {
            name == *first
        };
        hit && exists_ignoring_case(&e.path(), rest)
    })
}

/// A OneDrive (or other cloud) file whose content is not on this computer:
/// reading it downloads it. Windows file attributes OFFLINE,
/// RECALL_ON_OPEN and RECALL_ON_DATA_ACCESS.
pub fn cloud_only_attributes(attributes: u32) -> bool {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x0004_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    attributes & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

/// Whether the file's content is only in the cloud (see
/// [`cloud_only_attributes`]). Always false outside Windows.
pub fn is_cloud_only(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        cloud_only_attributes(meta.file_attributes())
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// The user's main folders (Documents, Desktop, Downloads, …, also inside
/// OneDrive, and the OneDrive root). The agent may change what is inside
/// them, never remove the folder itself: one mistaken "apague a pasta
/// Documentos" would take everything.
pub fn is_main_folder(p: &Path, home: &Path) -> bool {
    const NAMES: [&str; 8] = [
        "documents",
        "desktop",
        "downloads",
        "pictures",
        "music",
        "videos",
        "onedrive",
        "favorites",
    ];
    let mut roots: Vec<PathBuf> = vec![home.to_path_buf()];
    roots.extend(
        [
            dirs::document_dir(),
            dirs::desktop_dir(),
            dirs::download_dir(),
            dirs::picture_dir(),
            dirs::audio_dir(),
            dirs::video_dir(),
        ]
        .into_iter()
        .flatten(),
    );
    for base in [home.to_path_buf(), home.join("OneDrive")] {
        roots.extend(NAMES.iter().map(|n| base.join(n)));
    }
    let target = lower(p);
    let target = target.trim_end_matches('/');
    roots
        .iter()
        .any(|r| lower(r).trim_end_matches('/') == target)
}

pub fn inside(p: &Path, root: &Path) -> bool {
    let (p, r) = (lower(p), lower(root));
    let r = r.trim_end_matches('/');
    p == r || p.starts_with(&format!("{r}/"))
}

/// Path the agent may read: the real path (see [`real_path`]), so the
/// check and the tool act on the same file.
pub fn readable(input: &str, home: &Path) -> Result<PathBuf, PathError> {
    let p = resolve(input, home)?;
    let real = real_path(&p);
    if is_protected(&p) || is_protected(&real) {
        return Err(PathError::Protected(p.display().to_string()));
    }
    Ok(real)
}

/// Path the agent may create, change or delete: inside the user's home
/// and outside protected areas.
pub fn writable(input: &str, home: &Path) -> Result<PathBuf, PathError> {
    let p = readable(input, home)?;
    let home = real_path(home);
    if !inside(&p, &home) {
        return Err(PathError::OutsideHome(p.display().to_string()));
    }
    if lower(&p) == lower(&home).trim_end_matches('/') {
        return Err(PathError::Invalid("a própria pasta do usuário".into()));
    }
    Ok(p)
}

/// Files the system runs by itself: at login (Startup folder, autostart)
/// or whenever a terminal opens (PowerShell profiles, `.bashrc`). Writing
/// one is running a program later, so it needs the terminal's permission.
pub fn is_autostart(p: &Path, home: &Path) -> bool {
    let s = lower(p);
    if s.contains("/start menu/programs/startup") || s.contains("/library/launchagents") {
        return true;
    }
    // The home as given and as it really is (links resolved: on macOS
    // `/home` is a link), as `p` may be in either form.
    let homes = [home.to_path_buf(), real_path(home)];
    let docs = homes
        .iter()
        .map(|h| h.join("Documents"))
        .chain(dirs::document_dir());
    let profiles = docs
        .flat_map(|d| [real_path(&d), d])
        .flat_map(|d| [d.join("WindowsPowerShell"), d.join("PowerShell")])
        .collect::<Vec<_>>();
    let shell_files = [
        ".bashrc",
        ".bash_profile",
        ".bash_login",
        ".profile",
        ".zshrc",
        ".zprofile",
        ".zshenv",
    ];
    profiles
        .into_iter()
        .chain(homes.iter().flat_map(|h| {
            [
                h.join(".config").join("autostart"),
                h.join(".config").join("systemd").join("user"),
            ]
        }))
        .any(|d| inside(p, &d))
        || homes
            .iter()
            .any(|h| shell_files.iter().any(|f| lower(p) == lower(&h.join(f))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_macos_user_temp_folder_is_not_a_system_area() {
        let temps = vec!["/private/var/folders/q2/p1t6/t".to_string()];
        assert!(in_user_temp(
            "/private/var/folders/q2/p1t6/t/.tmpab/a.txt",
            &temps
        ));
        // The rest of /private stays protected.
        assert!(!in_user_temp("/private/etc/hosts", &temps));
        assert!(!in_user_temp("/private/var/folders/q2/p1t6/c/x", &temps));
        assert!(is_macos_user_temp("/var/folders/q2/p1t6/t"));
        assert!(is_macos_user_temp("/private/var/folders/q2/p1t6/t"));
        assert!(!is_macos_user_temp("/private/var/folders/q2/t"));
        assert!(!is_macos_user_temp("/private/var/db/t"));
        // Credentials inside it are still refused (an .ssh folder is one).
        assert!(DENY_PART
            .iter()
            .any(|d| "/private/var/folders/q2/p1t6/t/x/.ssh/id".contains(d)));
    }

    fn home() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\Users\lucas")
        } else if cfg!(target_os = "macos") {
            // On macOS `/home` is a link into `/System`; homes are in /Users.
            PathBuf::from("/Users/lucas")
        } else {
            PathBuf::from("/home/lucas")
        }
    }

    #[test]
    fn resolves_relative_tilde_and_dots() {
        let h = home();
        assert_eq!(resolve("Documentos", &h).unwrap(), h.join("Documentos"));
        assert_eq!(resolve("~/a/./b", &h).unwrap(), h.join("a").join("b"));
        assert_eq!(resolve("a/../b", &h).unwrap(), h.join("b"));
        assert!(resolve("", &h).is_err());
    }

    #[test]
    fn main_folders_are_recognised() {
        let h = home();
        assert!(is_main_folder(&h.join("Documents"), &h));
        assert!(is_main_folder(&h.join("OneDrive").join("Documents"), &h));
        assert!(is_main_folder(&h.join("OneDrive"), &h));
        assert!(is_main_folder(&h.join("DOWNLOADS"), &h));
        assert!(!is_main_folder(&h.join("Documents").join("notas"), &h));
        assert!(!is_main_folder(&h.join("projetos"), &h));
    }

    #[test]
    fn cannot_escape_home_for_writes() {
        let h = home();
        assert!(writable("../../etc/passwd", &h).is_err());
        assert!(writable("~/projeto/a.txt", &h).is_ok());
        assert!(matches!(writable("~", &h), Err(PathError::Invalid(_))));
    }

    #[test]
    fn protects_system_and_credentials() {
        let h = home();
        assert!(is_protected(Path::new(r"C:\Windows\System32\drivers")));
        assert!(is_protected(&h.join(".ssh").join("id_ed25519")));
        assert!(!is_protected(&h.join("Documentos")));
        assert!(matches!(
            readable("~/.aws/credentials", &h),
            Err(PathError::Protected(_))
        ));
        assert!(is_protected(&h.join(".git-credentials")));
        assert!(is_protected(
            &h.join("AppData")
                .join("Local")
                .join("Google")
                .join("Chrome")
                .join("User Data")
                .join("Default")
        ));
    }

    /// Moving or deleting a folder that holds a protected area would leave
    /// that area where nothing protects it.
    #[test]
    fn folders_holding_protected_areas_are_recognised() {
        let dir = tempfile::tempdir().unwrap();
        let h = real_path(dir.path());
        // BURO's data folder inside the moved folder.
        let roaming = h.join("AppData").join("Roaming");
        let data = roaming.join("ai.buro.desktop");
        std::fs::create_dir_all(&data).unwrap();
        assert!(contains_protected_with(&roaming, Some(&data)));
        assert!(contains_protected_with(&h.join("AppData"), Some(&data)));
        assert!(!contains_protected_with(&h.join("projeto"), Some(&data)));
        // A location protected by where it sits (DPAPI keys, browser profile).
        let protect = roaming.join("Microsoft").join("Protect");
        std::fs::create_dir_all(&protect).unwrap();
        assert!(contains_protected_with(&roaming, None));
        assert!(contains_protected_with(&roaming.join("Microsoft"), None));
        assert!(contains_protected_with(&protect, None));
        let chrome = h
            .join("AppData")
            .join("Local")
            .join("Google")
            .join("Chrome");
        std::fs::create_dir_all(chrome.join("User Data").join("Default")).unwrap();
        assert!(contains_protected_with(&chrome, None));
        assert!(contains_protected_with(chrome.parent().unwrap(), None));
        // Without the protected part on disk, the folder is ordinary.
        let other = h.join("AppData").join("Local").join("Programs");
        std::fs::create_dir_all(&other).unwrap();
        assert!(!contains_protected_with(&other, None));
        let docker = h.join(".docker");
        std::fs::create_dir_all(&docker).unwrap();
        assert!(!contains_protected_with(&docker, None));
        std::fs::write(docker.join("config.json"), "{}").unwrap();
        assert!(contains_protected_with(&docker, None));
    }

    #[test]
    fn cloud_only_files_are_recognised_by_their_attributes() {
        assert!(cloud_only_attributes(0x0040_0000)); // RECALL_ON_DATA_ACCESS
        assert!(cloud_only_attributes(0x0004_0000 | 0x20)); // RECALL_ON_OPEN
        assert!(cloud_only_attributes(0x1000)); // OFFLINE
        assert!(!cloud_only_attributes(0x20)); // ARCHIVE: on disk
        assert!(!cloud_only_attributes(0x0008_0000)); // PINNED: kept on disk
    }

    /// BURO's own data folder: writing mcp/servers.json there would start a
    /// program on the next launch.
    #[test]
    fn buro_data_folder_is_protected() {
        let h = home();
        let data = h.join("AppData").join("Roaming").join("ai.buro.desktop");
        let servers = data.join("mcp").join("servers.json");
        assert!(protected_with(&servers, Some(&data)));
        assert!(protected_with(&data, Some(&data)));
        assert!(!protected_with(&h.join("projeto"), Some(&data)));
    }

    #[test]
    fn autostart_locations_are_recognised() {
        let h = home();
        let startup = h
            .join("AppData")
            .join("Roaming")
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Startup")
            .join("a.cmd");
        assert!(is_autostart(&startup, &h));
        let profile = h
            .join("Documents")
            .join("WindowsPowerShell")
            .join("Microsoft.PowerShell_profile.ps1");
        assert!(is_autostart(&profile, &h));
        assert!(is_autostart(&h.join(".bashrc"), &h));
        assert!(!is_autostart(&h.join("projeto").join(".bashrc"), &h));
        assert!(!is_autostart(&h.join("Documents").join("notas.txt"), &h));
    }

    /// Another name for a protected folder (a junction or symlink, like the
    /// 8.3 short name `SSH~1`) leads to the same place and is refused.
    #[test]
    fn links_to_protected_folders_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let h = dir.path();
        std::fs::create_dir(h.join(".ssh")).unwrap();
        std::fs::write(h.join(".ssh").join("id_ed25519"), "chave").unwrap();
        let link = h.join("chaves");
        if !link_dir(&h.join(".ssh"), &link) {
            eprintln!("skipped: could not create a link");
            return;
        }
        assert!(matches!(
            readable("~/chaves/id_ed25519", h),
            Err(PathError::Protected(_))
        ));
        assert!(matches!(
            writable("~/chaves/authorized_keys", h),
            Err(PathError::Protected(_))
        ));
        assert!(writable("~/outra/a.txt", h).is_ok());
    }

    /// A junction on Windows (no admin rights needed), a symlink elsewhere.
    fn link_dir(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
        #[cfg(not(unix))]
        {
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .is_ok_and(|o| o.status.success())
        }
    }

    /// This machine: when the volume keeps 8.3 names, `CARGO~1` is
    /// `.cargo` once resolved.
    #[test]
    fn short_names_resolve_to_the_real_folder() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        let short = home.join("CARGO~1");
        if !cfg!(windows) || !short.exists() {
            eprintln!("skipped: no 8.3 name for .cargo here");
            return;
        }
        assert!(lower(&real_path(&short.join("x.txt"))).ends_with("/.cargo/x.txt"));
    }
}

#[cfg(test)]
mod known_folder_tests {
    use super::*;

    /// This machine: "Documentos" is the real Documents folder (on this PC,
    /// inside OneDrive), wherever Windows keeps it.
    #[test]
    fn spoken_folder_names_reach_the_real_folders() {
        let (Some(home), Some(docs)) = (dirs::home_dir(), dirs::document_dir()) else {
            return;
        };
        if !docs.starts_with(&home) || home.join("Documentos").exists() {
            eprintln!("skipped: Documents is outside home or Documentos exists");
            return;
        }
        assert_eq!(resolve("Documentos", &home).unwrap(), docs);
        assert_eq!(
            resolve("documentos/a.txt", &home).unwrap(),
            docs.join("a.txt")
        );
        assert_eq!(
            resolve(&home.join("Documentos").display().to_string(), &home).unwrap(),
            docs
        );
        assert_eq!(resolve("~/Documentos", &home).unwrap(), docs);
        // Any case and `\` separators: Windows paths.
        if cfg!(windows) {
            let upper = home.display().to_string().to_uppercase();
            assert_eq!(
                resolve(&format!(r"{upper}\Documentos"), &home).unwrap(),
                docs
            );
        }
        assert_eq!(known_folder("Área de Trabalho"), dirs::desktop_dir());
        assert_eq!(known_folder("planilhas"), None);
    }
}
