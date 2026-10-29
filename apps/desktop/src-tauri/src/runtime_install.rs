//! One-click Ollama install on Windows. The official installer is
//! downloaded from ollama.com, runs only if Windows reports a valid
//! Authenticode signature from Ollama Inc., and installs silently for the
//! current user. Other systems keep the official download page.

use std::path::Path;
use std::time::Duration;

use futures_util::StreamExt;
use serde::Serialize;
use tauri::{Emitter, State};
use tokio::io::AsyncWriteExt;

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_runtime::{RuntimeAdapter, RuntimeStatus};

const INSTALLER_URL: &str = "https://ollama.com/download/OllamaSetup.exe";
const SIGNER: &str = "CN=Ollama Inc.";
pub const INSTALL_EVENT: &str = "buro://runtime-install";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallProgress {
    /// "downloading" | "verifying" | "installing" | "starting"
    pub stage: &'static str,
    pub received: u64,
    pub total: Option<u64>,
}

fn emit(app: &tauri::AppHandle, stage: &'static str, received: u64, total: Option<u64>) {
    let _ = app.emit(
        INSTALL_EVENT,
        InstallProgress {
            stage,
            received,
            total,
        },
    );
}

#[tauri::command]
pub async fn install_runtime(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<RuntimeStatus> {
    if !cfg!(windows) {
        return Err(CommandError::new(
            "not_supported",
            "A instalação automática do Ollama ainda só existe no Windows. Use o botão de download.",
        ));
    }
    let dir = state.paths.data_dir.join("downloads");
    std::fs::create_dir_all(&dir).map_err(|e| CommandError::internal(e.to_string()))?;
    let file = dir.join("OllamaSetup.exe");
    let res = install(&app, &state, &file).await;
    let _ = std::fs::remove_file(&file);
    if let Ok(store) = state.store() {
        let outcome = if res.is_ok() { "allowed" } else { "failed" };
        let _ = store.audit("user", "software.install", Some("Ollama"), outcome, None);
    }
    res
}

async fn install(
    app: &tauri::AppHandle,
    state: &AppState,
    file: &Path,
) -> CmdResult<RuntimeStatus> {
    download(app, file).await?;
    emit(app, "verifying", 0, None);
    verify_signature(file).await?;
    emit(app, "installing", 0, None);
    run_installer(file).await?;
    emit(app, "starting", 0, None);
    let ollama = state.ollama.as_ref();
    // The installer may start Ollama itself; give it a moment, then start
    // it ourselves if needed.
    for _ in 0..10 {
        if ollama.health_check().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    ollama.start().await?;
    Ok(ollama.detect().await)
}

async fn download(app: &tauri::AppHandle, file: &Path) -> CmdResult<()> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::limited(8))
        .build()
        .map_err(|e| CommandError::internal(e.to_string()))?;
    let resp = client
        .get(INSTALLER_URL)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| {
            CommandError::new(
                "network",
                format!(
                    "Não consegui baixar o Ollama. Verifique a internet e tente de novo. ({e})"
                ),
            )
        })?;
    let total = resp.content_length();
    let mut out = tokio::fs::File::create(file)
        .await
        .map_err(|e| CommandError::internal(e.to_string()))?;
    let mut stream = resp.bytes_stream();
    let mut received = 0u64;
    let mut last_emit = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| {
            CommandError::new(
                "network",
                format!("O download do Ollama foi interrompido: {e}"),
            )
        })?;
        out.write_all(&chunk)
            .await
            .map_err(|e| CommandError::internal(e.to_string()))?;
        received += chunk.len() as u64;
        if received - last_emit > 8 * 1024 * 1024 {
            last_emit = received;
            emit(app, "downloading", received, total);
        }
    }
    out.flush()
        .await
        .map_err(|e| CommandError::internal(e.to_string()))?;
    if total.is_some_and(|t| t != received) {
        return Err(CommandError::new(
            "network",
            "O download do Ollama veio incompleto. Tente de novo.",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn hidden(cmd: &mut tokio::process::Command) -> &mut tokio::process::Command {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW)
}

#[cfg(not(windows))]
fn hidden(cmd: &mut tokio::process::Command) -> &mut tokio::process::Command {
    cmd
}

/// Runs only what Windows says is signed by Ollama Inc. and untampered.
async fn verify_signature(file: &Path) -> CmdResult<()> {
    // The path goes in an environment variable: no quoting, no injection.
    let script = "$s = Get-AuthenticodeSignature -LiteralPath $env:BURO_SIGNED_FILE; \n                  \"$($s.Status)|$($s.SignerCertificate.Subject)\"";
    let mut cmd = tokio::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("BURO_SIGNED_FILE", file)
        .stdin(std::process::Stdio::null());
    let out = hidden(&mut cmd)
        .output()
        .await
        .map_err(|e| CommandError::internal(e.to_string()))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (status, subject) = text.trim().split_once('|').unwrap_or(("", ""));
    if status == "Valid" && subject.starts_with(SIGNER) {
        return Ok(());
    }
    tracing::error!(%status, %subject, "Ollama installer signature rejected");
    Err(CommandError::new(
        "signature",
        "O instalador baixado não tem a assinatura digital da Ollama, então não foi executado.",
    ))
}

async fn run_installer(file: &Path) -> CmdResult<()> {
    let mut cmd = tokio::process::Command::new(file);
    cmd.args(["/VERYSILENT", "/NORESTART", "/SUPPRESSMSGBOXES"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(Duration::from_secs(900), hidden(&mut cmd).status())
        .await
        .map_err(|_| CommandError::new("install", "A instalação do Ollama passou de 15 minutos."))?
        .map_err(|e| CommandError::internal(e.to_string()))?;
    if !status.success() {
        return Err(CommandError::new(
            "install",
            format!("O instalador do Ollama terminou com erro ({status})."),
        ));
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    /// Real check on this machine: the installed, signed ollama.exe passes;
    /// an unsigned file never does.
    #[tokio::test]
    async fn only_ollama_signed_files_pass() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("OllamaSetup.exe");
        std::fs::write(&fake, b"MZ not really an installer").unwrap();
        assert!(super::verify_signature(&fake).await.is_err());
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let real = std::path::PathBuf::from(local).join(r"Programs\Ollama\ollama.exe");
            if real.exists() {
                super::verify_signature(&real).await.unwrap();
            }
        }
    }
}
