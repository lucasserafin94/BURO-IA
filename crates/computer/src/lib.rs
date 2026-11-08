//! The computer itself, for the agent's computer tools: the clipboard's
//! text, a picture of the screen or of one window, the open windows and
//! keyboard input sent to them.
//!
//! This crate only talks to the system. What may be done, and when, is
//! decided elsewhere: every call reaches here from a tool that went through
//! the PermissionsEngine, and the input-safety checks (the window in front
//! is still the approved one, not a credential prompt, not BURO) live in
//! the desktop app's `computer` module, which calls these functions right
//! before each piece of input.
//!
//! Windows only. On other systems [`supported`] is false and every call
//! fails with [`ComputerError::Unsupported`] (the tools are not registered
//! there).

#[cfg(windows)]
mod win;

/// A top-level window, as listed to the model and matched by the tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    /// The window handle (opaque; valid while the window exists).
    pub handle: isize,
    /// The process that owns it.
    pub pid: u32,
    pub title: String,
    /// The program's file name (`notepad.exe`), empty when the system does
    /// not say (an elevated or protected process).
    pub process: String,
}

/// A captured image: `width × height` pixels, top row first, 4 bytes per
/// pixel in blue, green, red, unused order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bgra {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Minimize, maximize or restore (closing is [`close`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowCommand {
    Minimize,
    Maximize,
    Restore,
}

/// One keyboard shortcut: modifiers held while one key is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Windows virtual-key code.
    pub vk: u16,
    /// Arrows, Home, End, Page Up/Down, Insert and Delete are "extended"
    /// keys; without the flag some programs read the numeric keypad.
    pub extended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ComputerError {
    #[error("isso só funciona no Windows")]
    Unsupported,
    #[error("a área de transferência está em uso por outro programa; tente de novo")]
    ClipboardBusy,
    #[error("a área de transferência não tem texto")]
    NoText,
    #[error("a janela não existe mais")]
    WindowGone,
    #[error("a janela está minimizada; restaure-a antes")]
    Minimized,
    #[error("nada para capturar (tamanho zero)")]
    Empty,
    #[error("o Windows recusou a operação ({0})")]
    Api(&'static str),
}

pub type Result<T> = std::result::Result<T, ComputerError>;

/// Whether these functions work on this system.
pub fn supported() -> bool {
    cfg!(windows)
}

#[cfg(windows)]
pub use win::{
    capture_screen, capture_window, clipboard_text, close, focus, focused_is_password, foreground,
    runs_above_buro, send_combo, send_text, set_clipboard_text, show, windows,
};

#[cfg(not(windows))]
mod other {
    use super::*;

    pub fn windows() -> Vec<WindowInfo> {
        Vec::new()
    }
    pub fn foreground() -> Option<WindowInfo> {
        None
    }
    pub fn focus(_handle: isize) -> Result<()> {
        Err(ComputerError::Unsupported)
    }
    pub fn show(_handle: isize, _cmd: ShowCommand) -> Result<()> {
        Err(ComputerError::Unsupported)
    }
    pub fn close(_handle: isize) -> Result<()> {
        Err(ComputerError::Unsupported)
    }
    pub fn focused_is_password(_handle: isize) -> bool {
        false
    }
    pub fn runs_above_buro(_pid: u32) -> bool {
        false
    }
    pub fn send_text(_text: &str) -> Result<()> {
        Err(ComputerError::Unsupported)
    }
    pub fn send_combo(_combo: Combo) -> Result<()> {
        Err(ComputerError::Unsupported)
    }
    pub fn clipboard_text(_max_units: usize) -> Result<String> {
        Err(ComputerError::Unsupported)
    }
    pub fn set_clipboard_text(_text: &str) -> Result<()> {
        Err(ComputerError::Unsupported)
    }
    pub fn capture_screen() -> Result<Bgra> {
        Err(ComputerError::Unsupported)
    }
    pub fn capture_window(_handle: isize) -> Result<Bgra> {
        Err(ComputerError::Unsupported)
    }
}

#[cfg(not(windows))]
pub use other::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_only_on_windows() {
        assert_eq!(supported(), cfg!(windows));
        #[cfg(not(windows))]
        {
            assert!(windows().is_empty());
            assert_eq!(clipboard_text(10), Err(ComputerError::Unsupported));
        }
    }

    /// The real desktop: `cargo test -p buro-computer -- --ignored`.
    /// Lists the windows and reads the foreground one; nothing is typed,
    /// clicked or captured.
    #[test]
    #[ignore]
    fn real_windows_are_listed() {
        let list = windows();
        println!("{} janelas", list.len());
        assert!(list.iter().all(|w| !w.title.is_empty()));
        println!("em foco: {:?}", foreground().map(|w| w.process));
        // BURO's own process is never above itself.
        assert!(!runs_above_buro(std::process::id()));
        for w in list.iter().take(10) {
            println!("{}: acima do BURO = {}", w.process, runs_above_buro(w.pid));
        }
    }
}
