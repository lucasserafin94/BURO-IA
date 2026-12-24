//! "Entrar pelo navegador" for remote MCP servers: the OAuth 2.1 flow of the
//! MCP specification, done by the official SDK (`rmcp`), with what BURO adds
//! around it:
//!
//! - what the server grants is kept by the app through [`LoginVault`] (the
//!   system vault), never in `servers.json`, and is only ever used for the
//!   address it was granted for;
//! - the page the server asks to open must be `https://` (or this computer,
//!   for a server that also runs on this computer): a server cannot make BURO
//!   open a file or another program;
//! - errors never carry what the server wrote, the code or the tokens.

use rmcp::transport::auth::{
    AuthClient, AuthError, AuthorizationManager, AuthorizationRequest, AuthorizationSession,
    CredentialStore, StoredCredentials,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

/// Finding the sign-in page and registering BURO, and then each exchange.
const STEP_TIMEOUT: Duration = Duration::from_secs(60);
/// Redirects followed by a signed-in connection (same address only).
const MAX_REDIRECTS: usize = 5;

/// Where the app keeps one server's login (the system vault). Errors are
/// plain sentences, without the value.
pub trait LoginVault: Send + Sync {
    fn load(&self) -> Result<Option<String>, String>;
    fn save(&self, value: &str) -> Result<(), String>;
    fn clear(&self) -> Result<(), String>;
}

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error(
        "não encontrei login pelo navegador neste servidor. Se ele deu um token de acesso, cole \
         no campo do token"
    )]
    NotOffered,
    #[error(
        "este servidor não aceita que um programa novo se cadastre sozinho. Crie um token na \
         página dele e cole no campo do token"
    )]
    NoRegistration,
    #[error("o servidor não aceitou o cadastro do BURO")]
    RegistrationRefused,
    #[error("o servidor indicou uma página de login que não é segura (https), então não abri")]
    UnsafePage,
    #[error("o servidor recusou o login")]
    Refused,
    #[error("não consegui falar com o login deste servidor")]
    Unreachable,
    #[error("o servidor demorou demais para responder ao login")]
    Timeout,
    #[error("{0}")]
    Vault(String),
}

impl LoginError {
    fn from_auth(e: AuthError) -> Self {
        // The SDK's text can quote the server's answer: only the kind is
        // kept.
        match e {
            AuthError::CredentialStoreError(m) => Self::Vault(m),
            AuthError::NoAuthorizationSupport => Self::NotOffered,
            AuthError::RegistrationFailed(_) => Self::RegistrationRefused,
            AuthError::HttpError(_) => Self::Unreachable,
            _ => Self::Refused,
        }
    }
}

/// What is kept: the credentials with the address they were granted for.
#[derive(Serialize, Deserialize)]
struct Saved {
    url: String,
    credentials: StoredCredentials,
}

/// One server's login, as the SDK reads and saves it.
#[derive(Clone)]
pub struct LoginStore {
    vault: Arc<dyn LoginVault>,
    url: String,
}

impl std::fmt::Debug for LoginStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginStore").finish_non_exhaustive()
    }
}

impl LoginStore {
    pub fn new(vault: Arc<dyn LoginVault>, url: impl Into<String>) -> Self {
        Self {
            vault,
            url: url.into(),
        }
    }

    fn read(&self) -> Result<Option<StoredCredentials>, String> {
        let Some(text) = self.vault.load()? else {
            return Ok(None);
        };
        match serde_json::from_str::<Saved>(&text) {
            Ok(s) if s.url == self.url => Ok(Some(s.credentials)),
            // Granted for another address: never sent to this one.
            Ok(_) => Ok(None),
            Err(_) => {
                tracing::warn!("a saved MCP login could not be read; it asks to sign in again");
                Ok(None)
            }
        }
    }

    /// Whether there is a login to use with this address.
    pub fn signed_in(&self) -> bool {
        self.read()
            .ok()
            .flatten()
            .is_some_and(|c| c.token_response.is_some())
    }
}

#[async_trait::async_trait]
impl CredentialStore for LoginStore {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        self.read().map_err(AuthError::CredentialStoreError)
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let text = serde_json::to_string(&Saved {
            url: self.url.clone(),
            credentials,
        })
        .map_err(|_| AuthError::CredentialStoreError("login inválido".into()))?;
        self.vault
            .save(&text)
            .map_err(AuthError::CredentialStoreError)
    }

    async fn clear(&self) -> Result<(), AuthError> {
        self.vault.clear().map_err(AuthError::CredentialStoreError)
    }
}

fn is_loopback(url: &reqwest::Url) -> bool {
    match url.host_str() {
        Some("localhost") => true,
        Some(h) => h
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    }
}

/// Whether an address the server named may be opened or receive the code:
/// `https://`, or plain HTTP on this computer for a server on this computer.
fn is_safe(endpoint: &str, server: &str) -> bool {
    let (Ok(e), Ok(s)) = (reqwest::Url::parse(endpoint), reqwest::Url::parse(server)) else {
        return false;
    };
    match e.scheme() {
        "https" => e.host_str().is_some(),
        "http" => is_loopback(&e) && is_loopback(&s),
        _ => false,
    }
}

async fn timed<T>(f: impl std::future::Future<Output = T>) -> Result<T, LoginError> {
    tokio::time::timeout(STEP_TIMEOUT, f)
        .await
        .map_err(|_| LoginError::Timeout)
}

/// A login waiting for the person in the browser.
pub struct Login {
    session: AuthorizationSession,
}

impl Login {
    /// Finds the server's sign-in page and registers BURO there. `redirect`
    /// is the loopback address the browser comes back to.
    pub async fn begin(url: &str, redirect: &str, store: LoginStore) -> Result<Self, LoginError> {
        timed(Self::begin_inner(url, redirect, store)).await?
    }

    async fn begin_inner(url: &str, redirect: &str, store: LoginStore) -> Result<Self, LoginError> {
        let mut manager = AuthorizationManager::new(url)
            .await
            .map_err(LoginError::from_auth)?;
        manager.set_credential_store(store);
        let found = manager
            .resolve_metadata()
            .await
            .map_err(|_| LoginError::Unreachable)?;
        // Not published: the addresses are the SDK's guess for old servers.
        let published = found.source.is_discovered();
        let m = &found.metadata;
        if !is_safe(&m.authorization_endpoint, url)
            || !is_safe(&m.token_endpoint, url)
            || m.registration_endpoint
                .as_deref()
                .is_some_and(|r| !is_safe(r, url))
        {
            return Err(LoginError::UnsafePage);
        }
        if m.registration_endpoint.is_none() {
            return Err(LoginError::NoRegistration);
        }
        manager.set_metadata(found.metadata);
        let request = AuthorizationRequest::new(redirect)
            .with_client_name("BURO")
            .with_initial_scope_selection();
        let session =
            AuthorizationSession::new(manager, request)
                .await
                .map_err(|(_, e)| match e {
                    AuthError::RegistrationFailed(_) if !published => LoginError::NotOffered,
                    e => LoginError::from_auth(e),
                })?;
        if !is_safe(session.get_authorization_url(), url) {
            return Err(LoginError::UnsafePage);
        }
        Ok(Self { session })
    }

    /// The page to open in the browser.
    pub fn page(&self) -> &str {
        self.session.get_authorization_url()
    }

    /// Finishes with the address the browser came back to: checks that the
    /// answer belongs to this login, exchanges the code and saves the result
    /// in the vault.
    pub async fn finish(&self, callback: &str) -> Result<(), LoginError> {
        timed(self.session.handle_callback_url(callback))
            .await?
            .map(|_| ())
            .map_err(LoginError::from_auth)
    }
}

/// An HTTP client that signs each request with the saved login and renews it
/// when it expires. `None`: there is no login to use.
pub(crate) async fn signed_client(
    url: &str,
    store: LoginStore,
) -> Result<Option<AuthClient<reqwest::Client>>, LoginError> {
    if !store.signed_in() {
        return Ok(None);
    }
    let mut manager = AuthorizationManager::new(url)
        .await
        .map_err(LoginError::from_auth)?;
    manager.set_credential_store(store);
    let found = timed(manager.resolve_metadata())
        .await?
        .map_err(|_| LoginError::Unreachable)?;
    // The renewal token goes to this address.
    if !is_safe(&found.metadata.token_endpoint, url) {
        return Err(LoginError::UnsafePage);
    }
    manager.set_metadata(found.metadata);
    if !timed(manager.initialize_from_store())
        .await?
        .map_err(LoginError::from_auth)?
    {
        return Ok(None);
    }
    let client = reqwest::Client::builder()
        // As the SDK's own client: a kept-alive connection whose last answer
        // was not read to the end stalls the next request.
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let same = attempt
                .previous()
                .first()
                .is_some_and(|first| first.origin() == attempt.url().origin());
            let keeps_body = matches!(attempt.status().as_u16(), 307 | 308);
            if same && keeps_body && attempt.previous().len() <= MAX_REDIRECTS {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| LoginError::Unreachable)?;
    Ok(Some(AuthClient::new(client, manager)))
}

/// Whether a failure of a connected server means "sign in again".
pub(crate) fn asks_to_sign_in(e: &rmcp::ServiceError) -> bool {
    use rmcp::transport::streamable_http_client::AuthRequiredError;
    let rmcp::ServiceError::TransportSend(e) = e else {
        return false;
    };
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e.error.as_ref());
    while let Some(e) = cur {
        if e.is::<AuthRequiredError>()
            || matches!(
                e.downcast_ref::<AuthError>(),
                Some(AuthError::AuthorizationRequired)
            )
        {
            return true;
        }
        cur = e.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Mem(Mutex<Option<String>>);

    impl LoginVault for Mem {
        fn load(&self) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, value: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(value.into());
            Ok(())
        }
        fn clear(&self) -> Result<(), String> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }

    fn credentials() -> StoredCredentials {
        serde_json::from_value(serde_json::json!({
            "client_id": "buro-1",
            "token_response": {"access_token": "segredo", "token_type": "bearer"},
        }))
        .unwrap()
    }

    #[test]
    fn only_secure_pages_are_opened() {
        let far = "https://mcp.exemplo.com/mcp";
        let here = "http://127.0.0.1:9000/mcp";
        assert!(is_safe("https://login.exemplo.com/authorize", far));
        assert!(!is_safe("http://login.exemplo.com/authorize", far));
        assert!(!is_safe("file:///C:/Windows/System32/calc.exe", far));
        assert!(!is_safe("ms-settings:privacy", far));
        assert!(!is_safe("javascript:alert(1)", far));
        assert!(!is_safe("não é um endereço", far));
        // A server far away cannot point at a program on this computer.
        assert!(!is_safe("http://127.0.0.1:631/admin", far));
        assert!(is_safe("http://localhost:9000/authorize", here));
        assert!(is_safe("http://[::1]:9000/authorize", here));
        assert!(!is_safe("http://127.0.0.1.exemplo.com/authorize", here));
    }

    #[tokio::test]
    async fn a_login_is_only_used_with_its_own_address() {
        let vault = Arc::new(Mem::default());
        let a = LoginStore::new(vault.clone(), "https://a.exemplo/mcp");
        assert!(!a.signed_in());
        a.save(credentials()).await.unwrap();
        assert!(a.signed_in());
        let b = LoginStore::new(vault.clone(), "https://b.exemplo/mcp");
        assert!(!b.signed_in());
        assert!(b.load().await.unwrap().is_none());
        // Nothing of the login shows up when it is printed.
        assert!(!format!("{a:?}").contains("segredo"));
        a.clear().await.unwrap();
        assert!(!a.signed_in());
    }

    #[test]
    fn a_damaged_login_asks_to_sign_in_again() {
        let vault = Arc::new(Mem(Mutex::new(Some("{quebrado".into()))));
        assert!(!LoginStore::new(vault, "https://a.exemplo/mcp").signed_in());
    }

    #[test]
    fn errors_do_not_quote_the_server() {
        for e in [
            AuthError::TokenExchangeFailed("token=segredo".into()),
            AuthError::RegistrationFailed("segredo".into()),
            AuthError::InternalError("segredo".into()),
        ] {
            assert!(!LoginError::from_auth(e).to_string().contains("segredo"));
        }
    }
}
