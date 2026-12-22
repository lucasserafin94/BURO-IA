//! One BURO per data folder.
//!
//! A second process on the same database would cancel the answers the first
//! one is writing, run its tasks again and open the same WhatsApp session.
//! The single-instance plugin only brings the open window to the front; this
//! lock is what protects the data, whatever way the second one was started.

use std::fs::{File, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

const FILE: &str = "buro.lock";
const RETRY: Duration = Duration::from_millis(200);

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("another BURO is using this data folder")]
    Held,
    #[error("could not lock the data folder: {0}")]
    Io(#[from] std::io::Error),
}

/// Held for the life of the process. The system releases it even after a
/// crash, and child processes (the engines) do not inherit it.
#[derive(Debug)]
pub struct InstanceLock {
    /// `None` on a disk that has no file locks (some network folders).
    _file: Option<File>,
}

/// Locks `data_dir`, waiting up to `wait` for a BURO that is closing (it
/// stops its engine for some seconds after the window is gone) or restarting
/// after an update.
pub fn acquire(data_dir: &Path, wait: Duration) -> Result<InstanceLock, LockError> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data_dir.join(FILE))?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(InstanceLock { _file: Some(file) }),
            Err(TryLockError::WouldBlock) if started.elapsed() < wait => {
                std::thread::sleep(RETRY);
            }
            Err(TryLockError::WouldBlock) => return Err(LockError::Held),
            Err(TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::Unsupported => {
                tracing::warn!("this disk has no file locks; BURO runs without its own");
                return Ok(InstanceLock { _file: None });
            }
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_per_folder() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let first = acquire(a.path(), Duration::ZERO).unwrap();
        assert!(matches!(
            acquire(a.path(), Duration::ZERO),
            Err(LockError::Held)
        ));
        let _other = acquire(b.path(), Duration::ZERO).expect("another folder is free");
        drop(first);
        acquire(a.path(), Duration::ZERO).expect("released with the first");
    }

    #[test]
    fn waits_for_one_that_is_closing() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire(dir.path(), Duration::ZERO).unwrap();
        let closing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(first);
        });
        acquire(dir.path(), Duration::from_secs(20)).expect("taken after the wait");
        closing.join().unwrap();
    }

    #[test]
    fn a_missing_folder_is_not_another_buro() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            acquire(&dir.path().join("nada"), Duration::ZERO),
            Err(LockError::Io(_))
        ));
    }
}
