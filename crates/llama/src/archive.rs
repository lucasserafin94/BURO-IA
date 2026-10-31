//! Unpacks release archives (`.zip` on Windows, `.tar.gz` elsewhere),
//! refusing entries that would land outside the target directory.

use buro_runtime::{RuntimeError, RuntimeResult};
use std::path::{Component, Path, PathBuf};

fn err(e: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::Remote(format!("erro ao extrair: {e}"))
}

/// Relative path made only of normal components, or `None`.
fn enclosed(p: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

pub fn extract(archive: &Path, target: &Path) -> RuntimeResult<()> {
    std::fs::create_dir_all(target).map_err(err)?;
    let name = archive.to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".zip") {
        extract_zip(archive, target)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        extract_tar_gz(archive, target)
    } else {
        Err(err(format!("formato desconhecido: {}", archive.display())))
    }
}

fn extract_zip(path: &Path, target: &Path) -> RuntimeResult<()> {
    let file = std::fs::File::open(path).map_err(err)?;
    let mut zip = zip::ZipArchive::new(file).map_err(err)?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(err)?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(RuntimeError::Remote(format!(
                "entrada insegura no pacote: {}",
                entry.name().map(|n| n.into_owned()).unwrap_or_default()
            )));
        };
        let out = target.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(err)?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(err)?;
        }
        let mut w = std::fs::File::create(&out).map_err(err)?;
        std::io::copy(&mut entry, &mut w).map_err(err)?;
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

fn extract_tar_gz(path: &Path, target: &Path) -> RuntimeResult<()> {
    let file = std::fs::File::open(path).map_err(err)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    tar.set_preserve_permissions(true);
    for entry in tar.entries().map_err(err)? {
        let mut entry = entry.map_err(err)?;
        let raw = entry.path().map_err(err)?.into_owned();
        let rel = enclosed(&raw).ok_or_else(|| {
            RuntimeError::Remote(format!("entrada insegura no pacote: {}", raw.display()))
        })?;
        let kind = entry.header().entry_type();
        let out = target.join(&rel);
        if kind.is_dir() {
            std::fs::create_dir_all(&out).map_err(err)?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(err)?;
        }
        if kind.is_symlink() || kind.is_hard_link() {
            // Shared-library aliases (libfoo.so -> libfoo.so.1): the link
            // must stay inside the package.
            let Some(link) = entry.link_name().map_err(err)?.map(|l| l.into_owned()) else {
                continue;
            };
            let resolved = if kind.is_hard_link() {
                enclosed(&link)
            } else {
                enclosed(&rel.parent().unwrap_or(Path::new("")).join(&link))
            };
            let Some(resolved) = resolved else {
                return Err(RuntimeError::Remote(format!(
                    "link inseguro no pacote: {}",
                    raw.display()
                )));
            };
            let _ = std::fs::remove_file(&out);
            #[cfg(unix)]
            if kind.is_symlink() {
                std::os::unix::fs::symlink(&link, &out).map_err(err)?;
                continue;
            }
            // Without symlinks (or for hard links) copy the target when it
            // was already extracted; otherwise skip the alias.
            let src = target.join(resolved);
            if src.is_file() {
                std::fs::copy(&src, &out).map_err(err)?;
            }
            continue;
        }
        if kind.is_file() {
            entry.unpack(&out).map_err(err)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_escaping_paths() {
        assert!(enclosed(Path::new("../x")).is_none());
        assert!(enclosed(Path::new("/etc/passwd")).is_none());
        assert_eq!(enclosed(Path::new("./a/b")), Some(PathBuf::from("a/b")));
    }

    #[test]
    fn unpacks_tar_gz() {
        let dir = tempfile::tempdir().unwrap();
        let tgz = dir.path().join("p.tar.gz");
        {
            let f = std::fs::File::create(&tgz).unwrap();
            let gz = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
            let mut b = tar::Builder::new(gz);
            let data = b"bin";
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, "llama-b1/llama-server", &data[..])
                .unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        let out = dir.path().join("out");
        extract(&tgz, &out).unwrap();
        assert_eq!(
            std::fs::read(out.join("llama-b1/llama-server")).unwrap(),
            b"bin"
        );
    }
}
