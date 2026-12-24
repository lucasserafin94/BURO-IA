//! Secrets live in the OS credential store (Windows Credential Manager,
//! macOS Keychain, Linux kernel keyring), never in SQLite or logs.

use crate::error::{CmdResult, CommandError};

use std::sync::{Mutex, MutexGuard};

const SERVICE: &str = "ai.buro.desktop";

fn entry(name: &str) -> CmdResult<keyring::Entry> {
    keyring::Entry::new(SERVICE, name)
        .map_err(|e| CommandError::new("secrets", format!("Cofre de senhas indisponível: {e}")))
}

pub fn get(name: &str) -> CmdResult<Option<String>> {
    match entry(name)?.get_password() {
        Ok(v) => Ok(Some(v)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(CommandError::new(
            "secrets",
            format!("Não foi possível ler o cofre de senhas: {e}"),
        )),
    }
}

pub fn set(name: &str, value: &str) -> CmdResult<()> {
    entry(name)?.set_password(value).map_err(|e| {
        CommandError::new(
            "secrets",
            format!("Não foi possível guardar no cofre de senhas: {e}"),
        )
    })
}

pub fn delete(name: &str) -> CmdResult<()> {
    match entry(name)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(CommandError::new(
            "secrets",
            format!("Não foi possível apagar do cofre de senhas: {e}"),
        )),
    }
}

// ------------------------------------------------------------ long secrets

/// Largest part of a long secret. Windows keeps at most 2,560 bytes per
/// entry and the text is stored as UTF-16, so 1,280 units; the login of an
/// MCP server easily passes that.
const PART_UNITS: usize = 1200;
/// Start of the entry that says how many parts there are.
const HEAD: &str = "buro-partes";

/// One reader or writer of long secrets at a time: a reader never sees the
/// parts of two versions.
static LONG: Mutex<()> = Mutex::new(());

fn long_lock() -> MutexGuard<'static, ()> {
    LONG.lock().unwrap_or_else(|e| e.into_inner())
}

trait Vault {
    fn get(&self, name: &str) -> CmdResult<Option<String>>;
    fn set(&self, name: &str, value: &str) -> CmdResult<()>;
    fn delete(&self, name: &str) -> CmdResult<()>;
}

struct System;

impl Vault for System {
    fn get(&self, name: &str) -> CmdResult<Option<String>> {
        get(name)
    }
    fn set(&self, name: &str, value: &str) -> CmdResult<()> {
        set(name, value)
    }
    fn delete(&self, name: &str) -> CmdResult<()> {
        delete(name)
    }
}

/// Reads a secret saved by [`set_long`].
pub fn get_long(name: &str) -> CmdResult<Option<String>> {
    let _one = long_lock();
    read_parts(&System, name)
}

/// Saves a secret of any length, in as many entries as it needs.
pub fn set_long(name: &str, value: &str) -> CmdResult<()> {
    let _one = long_lock();
    write_parts(&System, name, value)
}

/// Deletes a secret saved by [`set_long`].
pub fn delete_long(name: &str) -> CmdResult<()> {
    let _one = long_lock();
    delete_parts(&System, name)
}

/// Which version is current and how many parts it has.
fn head(v: &dyn Vault, name: &str) -> CmdResult<Option<(u8, usize)>> {
    let Some(text) = v.get(name)? else {
        return Ok(None);
    };
    let mut it = text.split(':');
    let parsed = match (it.next(), it.next(), it.next(), it.next()) {
        (Some(HEAD), Some(version), Some(count), None) => {
            version.parse::<u8>().ok().zip(count.parse::<usize>().ok())
        }
        _ => None,
    };
    Ok(parsed)
}

fn part(name: &str, version: u8, i: usize) -> String {
    format!("{name}#{version}.{i}")
}

fn split(value: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut units = 0;
    for c in value.chars() {
        if units + c.len_utf16() > PART_UNITS {
            out.push(String::new());
            units = 0;
        }
        units += c.len_utf16();
        if let Some(last) = out.last_mut() {
            last.push(c);
        }
    }
    out
}

fn read_parts(v: &dyn Vault, name: &str) -> CmdResult<Option<String>> {
    let Some((version, count)) = head(v, name)? else {
        return Ok(None);
    };
    let mut out = String::new();
    for i in 0..count {
        match v.get(&part(name, version, i))? {
            Some(p) => out.push_str(&p),
            // Someone took a part out of the vault: it is as if it was gone.
            None => return Ok(None),
        }
    }
    Ok(Some(out))
}

/// The new version is complete before the entry that names it changes, so a
/// failure half way leaves the old one as it was.
fn write_parts(v: &dyn Vault, name: &str, value: &str) -> CmdResult<()> {
    let old = head(v, name)?;
    let version = old.map_or(0, |(version, _)| if version == 0 { 1 } else { 0 });
    let parts = split(value);
    let written = parts
        .iter()
        .enumerate()
        .try_for_each(|(i, p)| v.set(&part(name, version, i), p))
        .and_then(|()| v.set(name, &format!("{HEAD}:{version}:{}", parts.len())));
    let (drop_version, drop_count) = match (&written, old) {
        (Ok(()), Some(old)) => old,
        (Ok(()), None) => return Ok(()),
        (Err(_), _) => (version, parts.len()),
    };
    for i in 0..drop_count {
        let _ = v.delete(&part(name, drop_version, i));
    }
    written
}

/// The entry that names the parts goes last: if one cannot be deleted,
/// deleting again finds it.
fn delete_parts(v: &dyn Vault, name: &str) -> CmdResult<()> {
    if let Some((version, count)) = head(v, name)? {
        for i in 0..count {
            v.delete(&part(name, version, i))?;
        }
    }
    v.delete(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    /// A vault with the limit of the Windows one, that can stop accepting.
    #[derive(Default)]
    struct Fake {
        entries: RefCell<BTreeMap<String, String>>,
        accepts: Cell<Option<usize>>,
    }

    impl Vault for Fake {
        fn get(&self, name: &str) -> CmdResult<Option<String>> {
            Ok(self.entries.borrow().get(name).cloned())
        }
        fn set(&self, name: &str, value: &str) -> CmdResult<()> {
            if let Some(left) = self.accepts.get() {
                if left == 0 {
                    return Err(CommandError::new("secrets", "cheio"));
                }
                self.accepts.set(Some(left - 1));
            }
            assert!(value.encode_utf16().count() * 2 <= 2560);
            self.entries.borrow_mut().insert(name.into(), value.into());
            Ok(())
        }
        fn delete(&self, name: &str) -> CmdResult<()> {
            self.entries.borrow_mut().remove(name);
            Ok(())
        }
    }

    #[test]
    fn a_long_secret_comes_back_whole_and_leaves_nothing_behind() {
        let v = Fake::default();
        assert_eq!(read_parts(&v, "x").unwrap(), None);
        for value in [
            "é🙂a".repeat(2000),
            "curto".to_string(),
            String::new(),
            "b".repeat(PART_UNITS * 3),
        ] {
            write_parts(&v, "x", &value).unwrap();
            assert_eq!(read_parts(&v, "x").unwrap().as_deref(), Some(&*value));
            // Only the current version stays.
            assert_eq!(v.entries.borrow().len(), split(&value).len() + 1);
        }
        delete_parts(&v, "x").unwrap();
        assert!(v.entries.borrow().is_empty());
        delete_parts(&v, "x").unwrap();
    }

    #[test]
    fn a_failure_half_way_keeps_the_old_secret() {
        let v = Fake::default();
        let old = "a".repeat(3000);
        write_parts(&v, "x", &old).unwrap();
        let before = v.entries.borrow().clone();
        for accepted in 0..=4 {
            v.accepts.set(Some(accepted));
            assert!(write_parts(&v, "x", &"b".repeat(4000)).is_err());
            assert_eq!(*v.entries.borrow(), before);
        }
    }

    #[test]
    fn a_missing_part_is_no_secret() {
        let v = Fake::default();
        write_parts(&v, "x", &"a".repeat(3000)).unwrap();
        v.entries.borrow_mut().remove(&part("x", 0, 1));
        assert_eq!(read_parts(&v, "x").unwrap(), None);
    }
}
