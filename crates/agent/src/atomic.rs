//! Saving a file without ever leaving it half written: the new content goes
//! to a temporary file in the same folder, reaches the disk, and only then
//! takes the place of the old one. A crash, a power cut or a full disk
//! leaves either the old file or the new one, never an empty one.

use std::fs::File;
use std::io::{Error, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("o arquivo está marcado como somente leitura")]
    ReadOnly,
    /// Windows refuses to replace a file another program keeps open.
    #[error("o arquivo está aberto em outro programa ou sem permissão de escrita ({0})")]
    Denied(#[source] Error),
    /// Someone else saved the file while the new version was being made.
    #[error("o arquivo mudou enquanto era editado; nada foi salvo")]
    Changed,
    #[error("{0}")]
    Io(#[from] Error),
}

impl From<SaveError> for Error {
    fn from(e: SaveError) -> Self {
        match e {
            SaveError::Io(e) => e,
            other => Error::other(other),
        }
    }
}

/// Times a rename is tried on Windows: an antivirus or an indexer keeps a
/// file open for a moment after it is written.
const RENAME_TRIES: u32 = if cfg!(windows) { 6 } else { 1 };

/// Puts `bytes` in `path` (new or existing). A link is followed: the file
/// it points to is replaced, not the link. A file keeps the name it has on
/// the disk, however `path` spells it.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<(), SaveError> {
    replace_with(path, None, |f| f.write_all(bytes))
}

/// Like [`replace`], refusing when `path` no longer holds `expected`.
pub fn replace_unchanged(path: &Path, expected: &[u8], bytes: &[u8]) -> Result<(), SaveError> {
    replace_with(path, Some(expected), |f| f.write_all(bytes))
}

/// Puts a copy of `from` in `path`.
pub fn replace_from(path: &Path, from: &Path) -> Result<(), SaveError> {
    let mut source = File::open(from)?;
    replace_with(path, None, |f| std::io::copy(&mut source, f).map(|_| ()))
}

/// The temporary file, removed unless it took the place of the target.
struct Temp(Option<PathBuf>);

impl Drop for Temp {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

pub(crate) fn replace_with(
    path: &Path,
    expected: Option<&[u8]>,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> Result<(), SaveError> {
    let is_link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    let target = match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(e) if is_link => return Err(e.into()),
        // Not there yet, or a disk that does not give the full name.
        Err(_) => path.to_path_buf(),
    };
    let old = match std::fs::metadata(&target) {
        Ok(m) => Some(m),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    // A rename does not look at the old file's own permission on every
    // system; writing over it would have been refused.
    if old.as_ref().is_some_and(|m| m.permissions().readonly()) {
        return Err(SaveError::ReadOnly);
    }
    let folder = target
        .parent()
        .ok_or_else(|| Error::from(ErrorKind::InvalidInput))?;
    let name = folder.join(format!(".buro-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    // A hidden or system file stays one.
    #[cfg(windows)]
    if let Some(m) = &old {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        const HIDDEN: u32 = 0x2;
        const SYSTEM: u32 = 0x4;
        options.attributes(m.file_attributes() & (HIDDEN | SYSTEM));
    }
    // Private until it has the old file's own permissions.
    #[cfg(unix)]
    if old.is_some() {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&name).map_err(denied)?;
    let mut temp = Temp(Some(name.clone()));
    let written = write(&mut file)
        .and_then(|()| match old {
            Some(m) => file.set_permissions(m.permissions()),
            None => Ok(()),
        })
        .and_then(|()| file.sync_all());
    // Closed before the rename and before the removal on an error.
    drop(file);
    written?;
    if let Some(expected) = expected {
        if std::fs::read(&target)? != expected {
            return Err(SaveError::Changed);
        }
    }
    let mut tries = 0;
    loop {
        match std::fs::rename(&name, &target) {
            Ok(()) => break,
            Err(e) => {
                tries += 1;
                if tries >= RENAME_TRIES || !in_use(&e) {
                    return Err(denied(e));
                }
                std::thread::sleep(Duration::from_millis(20 * u64::from(tries)));
            }
        }
    }
    temp.0 = None;
    // The rename itself must survive a power cut too.
    #[cfg(unix)]
    if let Ok(d) = File::open(folder) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// ERROR_ACCESS_DENIED or ERROR_SHARING_VIOLATION.
fn in_use(e: &Error) -> bool {
    e.kind() == ErrorKind::PermissionDenied || (cfg!(windows) && e.raw_os_error() == Some(32))
}

fn denied(e: Error) -> SaveError {
    if in_use(&e) {
        SaveError::Denied(e)
    } else {
        SaveError::Io(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_write_that_fails_halfway_leaves_the_original_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        std::fs::write(&p, "conteúdo importante").unwrap();
        let e = replace_with(&p, None, |f| {
            f.write_all(b"met")?;
            Err(Error::from(ErrorKind::StorageFull))
        });
        assert!(matches!(e, Err(SaveError::Io(_))), "{e:?}");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "conteúdo importante");
        assert_eq!(names(dir.path()), ["a.txt"], "no temporary file is left");
    }

    #[test]
    fn it_creates_and_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        replace(&p, b"um").unwrap();
        replace(&p, b"dois").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"dois");
        let q = dir.path().join("b.txt");
        replace_from(&q, &p).unwrap();
        assert_eq!(std::fs::read(&q).unwrap(), b"dois");
        assert_eq!(names(dir.path()), ["a.txt", "b.txt"]);
    }

    #[test]
    fn a_file_saved_by_someone_else_in_between_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        std::fs::write(&p, "da pessoa").unwrap();
        let e = replace_unchanged(&p, b"antigo", b"novo");
        assert!(matches!(e, Err(SaveError::Changed)), "{e:?}");
        assert_eq!(std::fs::read(&p).unwrap(), "da pessoa".as_bytes());
        assert_eq!(names(dir.path()), ["a.txt"]);
        replace_unchanged(&p, "da pessoa".as_bytes(), b"novo").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"novo");
    }

    #[test]
    fn a_read_only_file_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        std::fs::write(&p, "fixo").unwrap();
        let normal = std::fs::metadata(&p).unwrap().permissions();
        let mut ro = normal.clone();
        ro.set_readonly(true);
        std::fs::set_permissions(&p, ro).unwrap();
        let e = replace(&p, b"novo");
        std::fs::set_permissions(&p, normal).unwrap();
        assert!(matches!(e, Err(SaveError::ReadOnly)), "{e:?}");
        assert_eq!(std::fs::read(&p).unwrap(), b"fixo");
    }

    #[cfg(windows)]
    #[test]
    fn a_hidden_file_stays_hidden() {
        use std::os::windows::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        std::fs::write(&p, "um").unwrap();
        let st = std::process::Command::new("attrib")
            .arg("+H")
            .arg(&p)
            .status()
            .unwrap();
        assert!(st.success());
        replace(&p, b"dois").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"dois");
        assert_ne!(std::fs::metadata(&p).unwrap().file_attributes() & 0x2, 0);
    }

    /// Typed as `readme.md`, the file is still `README.md` afterwards.
    #[cfg(windows)]
    #[test]
    fn a_file_keeps_the_name_it_has_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("README.md"), "um").unwrap();
        let typed = dir.path().join("readme.md");
        replace(&typed, b"dois").unwrap();
        assert_eq!(names(dir.path()), ["README.md"]);
        assert_eq!(std::fs::read(&typed).unwrap(), b"dois");
    }

    /// Attributes a program cannot set by hand (compressed, sparse, kept on
    /// the disk by OneDrive) do not stop the file from being saved.
    #[cfg(windows)]
    #[test]
    fn files_with_special_attributes_are_saved() {
        use std::os::windows::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        for (program, args) in [
            ("compact", &["/c"][..]),
            ("fsutil", &["sparse", "setflag"]),
            ("attrib", &["+P"]),
            ("attrib", &["+U"]),
            ("attrib", &["+I"]),
        ] {
            let p = dir.path().join("a.txt");
            std::fs::write(&p, "um").unwrap();
            let _ = std::process::Command::new(program)
                .args(args)
                .arg(&p)
                .output();
            let had = std::fs::metadata(&p).unwrap().file_attributes();
            replace(&p, b"dois").unwrap_or_else(|e| panic!("{program} {args:?} {had:#x}: {e}"));
            assert_eq!(std::fs::read(&p).unwrap(), b"dois");
            std::fs::remove_file(&p).unwrap();
        }
    }

    /// Word keeps the document open without letting anyone replace it.
    #[cfg(windows)]
    #[test]
    fn a_file_open_in_another_program_is_reported_and_kept() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        std::fs::write(&p, "aberto").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&p)
            .unwrap();
        let e = replace(&p, b"novo");
        assert!(matches!(e, Err(SaveError::Denied(_))), "{e:?}");
        drop(held);
        assert_eq!(std::fs::read(&p).unwrap(), b"aberto");
        assert_eq!(names(dir.path()), ["a.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_stays_a_link_and_the_mode_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("run.sh");
        std::fs::write(&p, "um").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        replace(&link, b"dois").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read(&p).unwrap(), b"dois");
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }
}
