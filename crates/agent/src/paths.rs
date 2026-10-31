//! Filesystem policy for agent tools: where the agent may read, and the
//! smaller area where it may change things.

use std::path::{Component, Path, PathBuf};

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

/// System and credential locations the agent never touches.
pub fn is_protected(p: &Path) -> bool {
    let s = lower(p);
    let deny_prefix = [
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
    let deny_part = [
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
    ];
    deny_prefix
        .iter()
        .any(|d| s == *d || s.starts_with(&format!("{d}/")))
        || deny_part.iter().any(|d| s.contains(d))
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

/// Path the agent may read.
pub fn readable(input: &str, home: &Path) -> Result<PathBuf, PathError> {
    let p = resolve(input, home)?;
    if is_protected(&p) {
        return Err(PathError::Protected(p.display().to_string()));
    }
    Ok(p)
}

/// Path the agent may create, change or delete: inside the user's home
/// and outside protected areas.
pub fn writable(input: &str, home: &Path) -> Result<PathBuf, PathError> {
    let p = readable(input, home)?;
    if !inside(&p, home) {
        return Err(PathError::OutsideHome(p.display().to_string()));
    }
    if lower(&p) == lower(home).trim_end_matches('/') {
        return Err(PathError::Invalid("a própria pasta do usuário".into()));
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\Users\lucas")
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
        let upper = home.display().to_string().to_uppercase();
        assert_eq!(
            resolve(&format!(r"{upper}\Documentos"), &home).unwrap(),
            docs
        );
        assert_eq!(known_folder("Área de Trabalho"), dirs::desktop_dir());
        assert_eq!(known_folder("planilhas"), None);
    }
}
