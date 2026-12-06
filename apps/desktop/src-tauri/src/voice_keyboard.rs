//! Teclado de voz: Ctrl+Alt+Espaço in any program opens a small "Ouvindo…"
//! pill (always on top, never takes the focus) that records the microphone;
//! pressing it again transcribes locally (whisper.cpp) and BURO types the
//! text into the window that was in front. Off by default (Configurações →
//! Áudio). It never types into a password field or a Windows credential
//! prompt, and the typed text is never logged.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

/// The shortcut, in the global-shortcut plugin's notation.
pub const SHORTCUT: &str = "Ctrl+Alt+Space";
/// Start/stop sent to the pill window.
pub const VOICE_EVENT: &str = "buro://voice-keyboard";
const PILL: &str = "voice";
/// Longest dictation typed at once.
const MAX_CHARS: usize = 8000;

/// The window to type into, remembered when dictation starts.
#[derive(Default)]
pub struct VoiceKeyboard {
    target: Mutex<Option<buro_computer::WindowInfo>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSignal {
    /// `stop`: transcribe and type.
    pub state: &'static str,
}

/// Turns the shortcut on or off (at launch and when the setting changes).
pub fn apply(app: &AppHandle, enabled: bool) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    let gs = app.global_shortcut();
    let registered = gs.is_registered(SHORTCUT);
    let result = match (enabled, registered) {
        (true, false) => gs.register(SHORTCUT),
        (false, true) => gs.unregister(SHORTCUT),
        _ => Ok(()),
    };
    if let Err(e) = result {
        // Another program may own the shortcut.
        tracing::warn!(error = %e, "voice keyboard shortcut");
    }
}

/// The shortcut was pressed: start dictating, or stop and type.
pub fn toggle(app: &AppHandle) {
    if let Some(pill) = app.get_webview_window(PILL) {
        let _ = pill.emit(VOICE_EVENT, VoiceSignal { state: "stop" });
        return;
    }
    let target = buro_computer::foreground();
    if let Some(vk) = app.try_state::<VoiceKeyboard>() {
        if let Ok(mut t) = vk.target.lock() {
            *t = target;
        }
    }
    if let Err(e) = open_pill(app) {
        tracing::warn!(error = %e, "voice keyboard pill");
    }
}

fn open_pill(app: &AppHandle) -> tauri::Result<()> {
    let (w, h) = (300.0, 64.0);
    let mut b = WebviewWindowBuilder::new(app, PILL, WebviewUrl::App("index.html#voice".into()))
        .title("BURO: teclado de voz")
        .inner_size(w, h)
        .resizable(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false);
    // Bottom center of the main screen, above the taskbar.
    if let Ok(Some(m)) = app.primary_monitor() {
        let scale = m.scale_factor();
        let size = m.size().to_logical::<f64>(scale);
        let pos = m.position().to_logical::<f64>(scale);
        b = b.position(
            pos.x + (size.width - w) / 2.0,
            pos.y + size.height - h - 72.0,
        );
    }
    b.build().map(|_| ())
}

fn close_pill(app: &AppHandle) {
    if let Some(p) = app.get_webview_window(PILL) {
        let _ = p.close();
    }
}

/// Why the text must not be typed into `w` (a password field, a credential
/// prompt), if so.
fn refuse(w: &buro_computer::WindowInfo) -> Option<&'static str> {
    if crate::computer::is_credential_ui(&w.process) {
        return Some("a janela da frente pede uma senha do Windows");
    }
    if buro_computer::focused_is_password(w.handle) {
        return Some("o campo onde está o cursor é de senha");
    }
    None
}

/// The pill transcribed the dictation: type it where the person was.
#[tauri::command]
pub fn voice_keyboard_type(
    app: AppHandle,
    state: State<'_, AppState>,
    vk: State<'_, VoiceKeyboard>,
    text: String,
) -> CmdResult<()> {
    // On a refusal the pill stays open to show why, then cancels itself.
    let target = vk.target.lock().ok().and_then(|mut t| t.take());
    let text = text.trim();
    if text.is_empty() {
        close_pill(&app);
        return Ok(());
    }
    if text.chars().count() > MAX_CHARS {
        return Err(CommandError::invalid("Ditado longo demais."));
    }
    let front = buro_computer::foreground()
        .ok_or_else(|| CommandError::invalid("Nenhuma janela está recebendo o teclado agora."))?;
    // The person may have switched windows while talking: type only where
    // they were when the dictation started.
    if target.as_ref().is_some_and(|t| t.handle != front.handle) {
        return Err(CommandError::invalid(
            "A janela da frente mudou durante o ditado; nada foi digitado.",
        ));
    }
    if let Some(why) = refuse(&front) {
        return Err(CommandError::invalid(format!("Não digitei: {why}.")));
    }
    buro_computer::send_text(text)
        .map_err(|e| CommandError::internal(format!("não foi possível digitar: {e}")))?;
    close_pill(&app);
    // The text itself is never logged.
    let _ = state.store()?.audit(
        "user",
        "voice_keyboard.type",
        Some(&front.process),
        "allowed",
        Some(&format!("{} caracteres", text.chars().count())),
    );
    Ok(())
}

/// "×" or Esc on the pill: nothing is typed.
#[tauri::command]
pub fn voice_keyboard_cancel(app: AppHandle, vk: State<'_, VoiceKeyboard>) -> CmdResult<()> {
    if let Ok(mut t) = vk.target.lock() {
        *t = None;
    }
    close_pill(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_types_into_a_windows_credential_prompt() {
        let w = buro_computer::WindowInfo {
            handle: 0,
            pid: 1,
            title: "Segurança do Windows".into(),
            process: "CredentialUIBroker.exe".into(),
        };
        assert!(refuse(&w).is_some());
    }
}
