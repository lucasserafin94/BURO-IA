//! "Entrar pelo navegador" for remote MCP servers (Configurações →
//! Ferramentas). The OAuth flow itself is in `buro_mcp::login`; here are the
//! browser, the local address it comes back to and the system vault.
//!
//! The page, the code and the tokens are never logged.

use crate::error::{CmdResult, CommandError};
use crate::loopback::{FlowSlot, Listener, LoopbackError, FLOW_TIMEOUT};
use crate::mcp::{overview, spawn_start, McpOverview};
use crate::settings::InternetAccess;
use crate::state::AppState;
use buro_mcp::login::{Login, LoginError, LoginStore, LoginVault};
use buro_mcp::{Launch, ServerConfig};
use std::sync::Arc;
use tauri::{AppHandle, State};

static FLOW: FlowSlot = FlowSlot::new();

/// One server's place in the system vault.
struct SystemVault {
    name: String,
}

fn vault_name(id: &str) -> String {
    format!("mcp-login:{id}")
}

impl LoginVault for SystemVault {
    fn load(&self) -> Result<Option<String>, String> {
        crate::secrets::get_long(&self.name).map_err(|e| e.message)
    }
    fn save(&self, value: &str) -> Result<(), String> {
        crate::secrets::set_long(&self.name, value).map_err(|e| e.message)
    }
    fn clear(&self) -> Result<(), String> {
        crate::secrets::delete_long(&self.name).map_err(|e| e.message)
    }
}

/// Where this server's login is kept; `None` for one that has no login by
/// the browser.
pub fn store_for(cfg: &ServerConfig) -> Option<LoginStore> {
    match &cfg.launch {
        Launch::Http { url } if cfg.can_login() => Some(LoginStore::new(
            Arc::new(SystemVault {
                name: vault_name(&cfg.id),
            }),
            url.as_str(),
        )),
        _ => None,
    }
}

/// Deletes a server's login from this computer.
pub fn forget(id: &str) -> CmdResult<()> {
    crate::secrets::delete_long(&vault_name(id))
}

/// The library's sentences start in lower case (they follow "o servidor não
/// iniciou: "); on their own they are whole sentences.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first: String = chars
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    format!("{first}{}.", chars.as_str().trim_end_matches('.'))
}

fn login_err(e: LoginError) -> CommandError {
    CommandError::new("mcp_login", sentence(&e.to_string()))
}

fn loopback_err(e: LoopbackError) -> CommandError {
    let code = match &e {
        LoopbackError::Cancelled => "cancelled",
        LoopbackError::TimedOut => "timeout",
        LoopbackError::Refused(_) => "oauth_refused",
        LoopbackError::Random | LoopbackError::Listen(_) => "internal",
    };
    CommandError::new(code, e.to_string())
}

fn check_internet(state: &AppState) -> CmdResult<()> {
    if state.settings()?.internet == InternetAccess::Off {
        return Err(CommandError::new(
            "internet_off",
            "A internet está desligada. Ligue no botão do globo, abaixo da caixa de mensagem, para entrar neste servidor.",
        ));
    }
    Ok(())
}

fn audit(state: &AppState, action: &str, id: &str) {
    let _ = state
        .store()
        .map(|st| st.audit("user", action, Some(&format!("mcp:{id}")), "allowed", None));
}

/// The server's address and login, as it is configured now.
fn target(state: &AppState, id: &str) -> CmdResult<(String, LoginStore)> {
    let cfg = state.mcp.get(id)?;
    match (&cfg.launch, store_for(&cfg)) {
        (Launch::Http { url }, Some(store)) => Ok((url.clone(), store)),
        _ => Err(CommandError::invalid(
            "Este servidor não usa login pelo navegador.",
        )),
    }
}

/// Opens the server's sign-in page in the browser, waits for the person,
/// saves the login in the system vault and connects.
#[tauri::command]
pub async fn mcp_login(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<McpOverview> {
    use tauri_plugin_opener::OpenerExt;

    check_internet(&state)?;
    let (url, store) = target(&state, &id)?;
    let guard = FLOW.acquire();
    let cancelled = || loopback_err(LoopbackError::Cancelled);
    let listener = Listener::bind().await.map_err(loopback_err)?;
    let callback = listener.callback_url();
    let login = tokio::select! {
        _ = guard.token.cancelled() => return Err(cancelled()),
        l = Login::begin(&url, &callback, store) => l.map_err(login_err)?,
    };
    app.opener()
        .open_url(login.page(), None::<&str>)
        .map_err(|_| CommandError::internal("Não consegui abrir o navegador."))?;
    tracing::info!(server = %id, "mcp login: waiting for the browser");
    let reply = listener
        .wait(guard.token.clone(), FLOW_TIMEOUT)
        .await
        .map_err(loopback_err)?;
    // Up to 5 minutes went by: the internet may be off now, and the server
    // may have been removed or replaced.
    check_internet(&state)?;
    let same = |state: &AppState| target(state, &id).is_ok_and(|(now, _)| now == url);
    if !same(&state) {
        return Err(cancelled());
    }
    let answer = format!("{callback}?{}", reply.query);
    tokio::select! {
        _ = guard.token.cancelled() => return Err(cancelled()),
        r = login.finish(&answer) => r.map_err(login_err)?,
    }
    if !same(&state) {
        forget(&id)?;
        return Err(cancelled());
    }
    audit(&state, "mcp.login", &id);
    tracing::info!(server = %id, "mcp login: signed in");
    if state.mcp.get(&id)?.enabled {
        state.mcp.forget_retries(&id);
        spawn_start(&app, id);
    }
    Ok(overview(&state))
}

/// Gives up the login in progress. `false`: there was none.
#[tauri::command]
pub fn mcp_login_cancel() -> CmdResult<bool> {
    Ok(FLOW.cancel())
}

/// "Sair": disconnects and deletes the login from this computer.
#[tauri::command]
pub async fn mcp_logout(state: State<'_, AppState>, id: String) -> CmdResult<McpOverview> {
    target(&state, &id)?;
    // First the connection, which could renew and save the login again.
    state.mcp.host.stop(&id).await;
    forget(&id)?;
    audit(&state, "mcp.logout", &id);
    Ok(overview(&state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_messages_become_sentences() {
        assert_eq!(sentence("o servidor recusou"), "O servidor recusou.");
        assert_eq!(sentence("é assim."), "É assim.");
        for e in [LoginError::NotOffered, LoginError::UnsafePage] {
            let s = login_err(e).message;
            assert!(s.ends_with('.') && !s.ends_with(".."), "{s}");
        }
    }

    #[test]
    fn a_login_never_shares_a_name_with_a_token() {
        // Tokens are `mcp:<server>:<field>`.
        assert!(!vault_name("a").starts_with("mcp:"));
    }
}
