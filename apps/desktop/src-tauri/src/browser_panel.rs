//! The live browser panel: a view of the BURO browser window (frames as
//! JPEG) with the user's own clicks, typing and navigation. These are the
//! user's actions, so they need no agent permission; they are audited.

use crate::error::{CmdResult, CommandError};
use crate::settings::InternetAccess;
use crate::state::AppState;
use serde::Serialize;
use tauri::State;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserFrame {
    pub data_url: String,
    pub width: u32,
    pub height: u32,
    pub url: String,
    pub title: String,
    /// Shown in a window of its own too ("Abrir em janela").
    pub windowed: bool,
}

fn err(e: buro_browser::BrowserError) -> CommandError {
    CommandError::new("browser", e.to_string())
}

fn to_frame(f: buro_browser::Frame, windowed: bool) -> BrowserFrame {
    use base64::Engine;
    BrowserFrame {
        data_url: format!(
            "data:image/jpeg;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&f.jpeg)
        ),
        width: f.width,
        height: f.height,
        url: f.url,
        title: f.title,
        windowed,
    }
}

/// Current frame, or `None` when the window is closed.
#[tauri::command]
pub async fn browser_frame(state: State<'_, AppState>) -> CmdResult<Option<BrowserFrame>> {
    // Without waiting: a skill may be using the window for a while.
    match state.browser.frame_now().await {
        None => Ok(None),
        Some(Ok(f)) => Ok(Some(to_frame(f, state.browser.windowed()))),
        Some(Err(e)) => Err(err(e)),
    }
}

/// Address the panel goes to for what the user typed (a search when it is
/// not an address). Same limits as the agent's web: the internet switch,
/// and only public hosts, so neither the panel nor a paired phone can use
/// the computer to look at localhost or the local network.
fn go_target(input: &str, internet: InternetAccess) -> CmdResult<String> {
    let input = input.trim().to_string();
    if input.is_empty() {
        return Err(CommandError::invalid("Digite um endereço ou uma pesquisa."));
    }
    if internet == InternetAccess::Off {
        return Err(CommandError::invalid(
            "A internet está desligada. Ligue no botão do globo, abaixo da caixa de mensagem, para usar o navegador.",
        ));
    }
    let target = if input.contains("://") {
        input.clone()
    } else if input.contains('.') && !input.contains(' ') {
        format!("https://{input}")
    } else {
        format!(
            "https://www.google.com/search?q={}",
            input
                .split_whitespace()
                .map(urlencode)
                .collect::<Vec<_>>()
                .join("+")
        )
    };
    let lower = target.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err(CommandError::invalid("Só endereços http(s)."));
    }
    if !buro_web::is_public_http_url(&target) {
        return Err(CommandError::invalid(
            "Só endereços públicos: o navegador não abre este computador nem a rede local.",
        ));
    }
    Ok(target)
}

/// Opens the window if needed and goes to `url`.
#[tauri::command]
pub async fn browser_go(
    state: State<'_, AppState>,
    url: String,
) -> CmdResult<Option<BrowserFrame>> {
    let target = go_target(&url, state.settings()?.internet)?;
    let t = target.clone();
    state
        .browser
        .with(move |b| Box::pin(async move { b.navigate(&t).await }))
        .await
        .map_err(err)?;
    if let Ok(store) = state.store() {
        let _ = store.audit("user", "browser.open", Some(&target), "allowed", None);
    }
    browser_frame(state).await
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Click at a point of the page, in page (CSS) pixels.
#[tauri::command]
pub async fn browser_click(
    state: State<'_, AppState>,
    x: f64,
    y: f64,
) -> CmdResult<Option<BrowserFrame>> {
    if !(x.is_finite() && y.is_finite() && x >= 0.0 && y >= 0.0) {
        return Err(CommandError::invalid("Posição inválida."));
    }
    if let Some(Err(e)) = state
        .browser
        .if_open(move |b| Box::pin(async move { b.click_at(x, y).await }))
        .await
    {
        return Err(err(e));
    }
    browser_frame(state).await
}

/// Types text at the focused field, or presses a named key.
#[tauri::command]
pub async fn browser_input(
    state: State<'_, AppState>,
    text: Option<String>,
    key: Option<String>,
) -> CmdResult<Option<BrowserFrame>> {
    let r = state
        .browser
        .if_open(move |b| {
            Box::pin(async move {
                if let Some(t) = text.filter(|t| !t.is_empty()) {
                    b.insert_text(&t.chars().take(5000).collect::<String>())
                        .await?;
                }
                if let Some(k) = key {
                    b.press(&k).await?;
                }
                Ok(())
            })
        })
        .await;
    if let Some(Err(e)) = r {
        return Err(err(e));
    }
    browser_frame(state).await
}

/// `back`, `forward`, `reload`, `up` or `down`.
#[tauri::command]
pub async fn browser_nav(
    state: State<'_, AppState>,
    action: String,
) -> CmdResult<Option<BrowserFrame>> {
    let r = state
        .browser
        .if_open(move |b| {
            Box::pin(async move {
                match action.as_str() {
                    "back" => b.history(-1).await,
                    "forward" => b.history(1).await,
                    "reload" => b.reload().await,
                    "up" => b.scroll(-600.0).await,
                    _ => b.scroll(600.0).await,
                }
            })
        })
        .await;
    if let Some(Err(e)) = r {
        return Err(err(e));
    }
    browser_frame(state).await
}

/// Moves the BURO browser into a window of its own (a CAPTCHA, a login that
/// needs a real window) or back into the panel only.
#[tauri::command]
pub async fn browser_window(
    state: State<'_, AppState>,
    on: bool,
) -> CmdResult<Option<BrowserFrame>> {
    state.browser.set_windowed(on).await.map_err(err)?;
    browser_frame(state).await
}

#[tauri::command]
pub async fn browser_close(state: State<'_, AppState>) -> CmdResult<()> {
    state.browser.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urlencode_escapes() {
        assert_eq!(super::urlencode("preço é"), "pre%C3%A7o%20%C3%A9");
    }

    #[test]
    fn go_follows_internet_switch_and_public_hosts() {
        let on = InternetAccess::Limited;
        assert!(go_target("example.com", InternetAccess::Off).is_err());
        assert_eq!(
            go_target(" example.com ", on).ok().as_deref(),
            Some("https://example.com")
        );
        assert!(go_target("preço do pão", on)
            .is_ok_and(|t| t.starts_with("https://www.google.com/search?q=")));
        for local in [
            "http://127.0.0.1:8080",
            "http://192.168.0.1",
            "http://localhost:3000",
            "10.0.0.5",
            "file:///C:/x",
        ] {
            assert!(go_target(local, on).is_err(), "{local}");
        }
    }
}
