//! The project terminal: commands the person types under the chat run in
//! the project's folder (PowerShell on Windows, `sh` elsewhere), with their
//! output streamed line by line. Only the person runs commands here (the
//! agent has `shell_run`, behind its permission cards); every command goes
//! to the audit log. One command at a time per conversation; "Parar" ends it.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::State;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_util::sync::CancellationToken;

/// A command that runs longer is stopped (a dev server should run in a
/// terminal of its own).
const TIMEOUT: Duration = Duration::from_secs(30 * 60);
const MAX_COMMAND: usize = 4000;

static RUNNING: Mutex<Option<HashMap<String, CancellationToken>>> = Mutex::new(None);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "event", content = "data")]
pub enum TerminalEvent {
    /// One line of output (`stderr` for the error stream).
    Line { text: String, stderr: bool },
    /// The command ended (`code` is `None` when it was stopped).
    Exit { code: Option<i32>, stopped: bool },
}

fn register(conversation_id: &str) -> Option<CancellationToken> {
    let mut g = RUNNING.lock().ok()?;
    let map = g.get_or_insert_with(HashMap::new);
    if map.contains_key(conversation_id) {
        return None;
    }
    let t = CancellationToken::new();
    map.insert(conversation_id.to_string(), t.clone());
    Some(t)
}

fn unregister(conversation_id: &str) {
    if let Ok(mut g) = RUNNING.lock() {
        if let Some(map) = g.as_mut() {
            map.remove(conversation_id);
        }
    }
}

fn command(cmd: &str) -> tokio::process::Command {
    if cfg!(windows) {
        let mut c = tokio::process::Command::new("powershell.exe");
        let wrapped = format!(
            "chcp 65001 > $null; [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; {cmd}"
        );
        c.args(["-NoProfile", "-NonInteractive", "-Command", &wrapped]);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            c.creation_flags(CREATE_NO_WINDOW);
        }
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-c", cmd]);
        c
    }
}

/// Runs `command_text`, typed by the person, in the conversation's project
/// folder.
#[tauri::command]
pub async fn run_project_command(
    state: State<'_, AppState>,
    conversation_id: String,
    command_text: String,
    on_event: Channel<TerminalEvent>,
) -> CmdResult<()> {
    let cmd = command_text.trim().to_string();
    if cmd.is_empty() || cmd.len() > MAX_COMMAND || cmd.contains('\0') {
        return Err(CommandError::invalid("Comando vazio ou longo demais."));
    }
    let folder = state
        .store()?
        .project_folder(&conversation_id)?
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
        .ok_or_else(|| {
            CommandError::invalid("Abra uma pasta como projeto para usar o terminal.")
        })?;
    let token = register(&conversation_id).ok_or_else(|| {
        CommandError::invalid("Já tem um comando rodando nesta conversa. Pare-o antes.")
    })?;
    // Never logs the output: it can hold anything the project prints.
    let _ = state.store()?.audit(
        "user",
        "project.terminal",
        Some(&conversation_id),
        "allowed",
        Some(&cmd.chars().take(300).collect::<String>()),
    );
    let result = run(&cmd, &folder, &on_event, &token).await;
    unregister(&conversation_id);
    result
}

async fn run(
    cmd: &str,
    folder: &std::path::Path,
    on_event: &Channel<TerminalEvent>,
    token: &CancellationToken,
) -> CmdResult<()> {
    let mut c = command(cmd);
    c.current_dir(folder)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = c
        .spawn()
        .map_err(|e| CommandError::internal(format!("não foi possível executar: {e}")))?;
    let send = |text: String, stderr: bool| {
        let _ = on_event.send(TerminalEvent::Line { text, stderr });
    };
    let out = child.stdout.take().map(BufReader::new);
    let err = child.stderr.take().map(BufReader::new);
    let read = async {
        tokio::join!(pump(out, false, &send), pump(err, true, &send));
        child.wait().await
    };
    let status = tokio::select! {
        _ = token.cancelled() => None,
        r = tokio::time::timeout(TIMEOUT, read) => match r {
            Ok(Ok(s)) => Some(s),
            _ => None,
        },
    };
    let _ = on_event.send(match status {
        Some(s) => TerminalEvent::Exit {
            code: s.code(),
            stopped: false,
        },
        None => TerminalEvent::Exit {
            code: None,
            stopped: true,
        },
    });
    Ok(())
}

/// Sends each line of `r` (the output or the error stream) as it comes.
async fn pump<R: tokio::io::AsyncRead + Unpin>(
    r: Option<BufReader<R>>,
    stderr: bool,
    send: &impl Fn(String, bool),
) {
    let Some(mut r) = r else {
        return;
    };
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => send(
                String::from_utf8_lossy(&buf)
                    .trim_end_matches(['\r', '\n'])
                    .to_string(),
                stderr,
            ),
        }
    }
}

/// "Parar": ends the command running in the conversation's terminal.
#[tauri::command]
pub fn stop_project_command(conversation_id: String) -> CmdResult<bool> {
    let token = RUNNING
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(|m| m.get(&conversation_id).cloned()));
    Ok(token.map(|t| t.cancel()).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_command_at_a_time_per_conversation() {
        let a = register("conv-a").unwrap();
        assert!(register("conv-a").is_none());
        assert!(register("conv-b").is_some());
        unregister("conv-a");
        unregister("conv-b");
        assert!(register("conv-a").is_some());
        unregister("conv-a");
        drop(a);
    }
}
