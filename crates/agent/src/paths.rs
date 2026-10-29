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
        home.join(rest)
    } else {
        let p = PathBuf::from(input);
        if p.is_absolute() {
            p
        } else {
            home.join(p)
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
