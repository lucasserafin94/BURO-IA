//! Secrets live in the OS credential store (Windows Credential Manager,
//! macOS Keychain, Linux kernel keyring), never in SQLite or logs.

use crate::error::{CmdResult, CommandError};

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
