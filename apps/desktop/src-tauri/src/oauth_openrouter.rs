//! "Conectar com OpenRouter": the official OAuth PKCE flow
//! (<https://openrouter.ai/docs/use-cases/oauth-pkce>).
//!
//! 1. A random verifier (32 bytes from the OS CSPRNG) and its S256
//!    challenge.
//! 2. The one-shot local listener of [`crate::loopback`].
//! 3. The system browser opens `https://openrouter.ai/auth?…`; after the
//!    person authorizes, OpenRouter sends the browser back to the listener
//!    with `?code=…`.
//! 4. The code and the verifier are exchanged over HTTPS for a key, which is
//!    stored in the OS credential store like a key typed by hand.
//!
//! The code, the verifier and the key are never logged.

use crate::cloud::CloudStatus;
use crate::error::{CmdResult, CommandError};
use crate::loopback::{random_bytes, FlowSlot, Listener, LoopbackError, FLOW_TIMEOUT};
use crate::settings::InternetAccess;
use crate::state::AppState;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use buro_runtime::CloudProvider;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Where OpenRouter asks the person to authorize BURO.
const AUTH_URL: &str = "https://openrouter.ai/auth";
/// Base of the code exchange (`POST /api/v1/auth/keys`).
const EXCHANGE_BASE: &str = "https://openrouter.ai";
/// How long the code exchange may take.
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("A conexão com o OpenRouter foi cancelada.")]
    Cancelled,
    #[error("Tempo esgotado: a autorização no navegador não chegou em 5 minutos. Tente de novo.")]
    TimedOut,
    #[error("O OpenRouter recusou a autorização{0}.")]
    Refused(String),
    #[error(
        "A internet está desligada. Ligue no botão do globo, abaixo da caixa de mensagem, para conectar com o OpenRouter."
    )]
    InternetOff,
    #[error("Não consegui gerar números aleatórios seguros neste computador.")]
    Random,
    #[error("Não consegui abrir a porta local que recebe a autorização: {0}")]
    Listen(std::io::Error),
    #[error("Não consegui abrir o navegador: {0}")]
    Browser(String),
    #[error("Não consegui falar com o OpenRouter: {0}")]
    Network(String),
    #[error("A resposta do OpenRouter não trouxe uma chave válida.")]
    BadResponse,
}

impl From<LoopbackError> for OAuthError {
    fn from(e: LoopbackError) -> Self {
        match e {
            LoopbackError::Cancelled => Self::Cancelled,
            LoopbackError::TimedOut => Self::TimedOut,
            LoopbackError::Refused(r) => Self::Refused(r),
            LoopbackError::Random => Self::Random,
            LoopbackError::Listen(e) => Self::Listen(e),
        }
    }
}

impl From<OAuthError> for CommandError {
    fn from(e: OAuthError) -> Self {
        let code = match &e {
            OAuthError::Cancelled => "cancelled",
            OAuthError::TimedOut => "timeout",
            OAuthError::Refused(_) => "oauth_refused",
            OAuthError::InternetOff => "internet_off",
            OAuthError::Random | OAuthError::Listen(_) | OAuthError::Browser(_) => "internal",
            OAuthError::Network(_) | OAuthError::BadResponse => "network",
        };
        CommandError::new(code, e.to_string())
    }
}

// ---------------------------------------------------------------- PKCE

/// The S256 challenge of a verifier: `base64url(sha256(verifier))`.
pub fn challenge_for(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()).as_slice())
}

/// A PKCE pair.
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    pub fn new() -> Result<Self, OAuthError> {
        // 32 bytes → 43 characters, the RFC 7636 minimum.
        let verifier = URL_SAFE_NO_PAD.encode(random_bytes::<32>()?);
        let challenge = challenge_for(&verifier);
        Ok(Self {
            verifier,
            challenge,
        })
    }
}

// ---------------------------------------------------------------- URLs

/// Percent-encodes everything outside RFC 3986's unreserved set.
fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The page that asks the person to authorize BURO.
pub fn auth_url(callback_url: &str, challenge: &str) -> String {
    format!(
        "{AUTH_URL}?callback_url={}&code_challenge={}&code_challenge_method=S256",
        encode_component(callback_url),
        encode_component(challenge)
    )
}

// ---------------------------------------------------------------- exchange

#[derive(serde::Deserialize)]
struct KeyResponse {
    key: String,
}

/// Exchanges the code for a key at `{base}/api/v1/auth/keys`. Production
/// uses `https://openrouter.ai` with `https_only`.
pub async fn exchange(
    base: &str,
    https_only: bool,
    code: &str,
    verifier: &str,
) -> Result<String, OAuthError> {
    let client = reqwest::Client::builder()
        .https_only(https_only)
        .timeout(EXCHANGE_TIMEOUT)
        .build()
        .map_err(|e| OAuthError::Network(e.without_url().to_string()))?;
    let res = client
        .post(format!("{}/api/v1/auth/keys", base.trim_end_matches('/')))
        .json(&serde_json::json!({
            "code": code,
            "code_verifier": verifier,
            "code_challenge_method": "S256",
        }))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                OAuthError::Network("o OpenRouter demorou demais para responder".into())
            } else {
                OAuthError::Network(e.without_url().to_string())
            }
        })?;
    let status = res.status();
    if status.is_client_error() {
        return Err(OAuthError::Refused(format!(
            " (código {})",
            status.as_u16()
        )));
    }
    if !status.is_success() {
        return Err(OAuthError::Network(format!(
            "o OpenRouter respondeu {}",
            status.as_u16()
        )));
    }
    let body: KeyResponse = res.json().await.map_err(|_| OAuthError::BadResponse)?;
    let key = body.key.trim().to_string();
    if key.is_empty() || key.len() > 400 || !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err(OAuthError::BadResponse);
    }
    Ok(key)
}

// ---------------------------------------------------------------- commands

static FLOW: FlowSlot = FlowSlot::new();

/// Checked again after the (up to 5 minutes) wait, right before the code
/// leaves for openrouter.ai: the internet switch or "Cancelar" may have
/// changed meanwhile.
fn may_exchange(internet: InternetAccess, cancel: &CancellationToken) -> Result<(), OAuthError> {
    if cancel.is_cancelled() {
        return Err(OAuthError::Cancelled);
    }
    if internet == InternetAccess::Off {
        return Err(OAuthError::InternetOff);
    }
    Ok(())
}

/// Connects OpenRouter with one click: opens the browser, waits for the
/// authorization, stores the key and refreshes the model list. With
/// `enable_cloud` (the person accepted the cloud notice in Configurações →
/// Nuvem), it also turns cloud models on.
#[tauri::command]
pub async fn openrouter_connect(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    enable_cloud: Option<bool>,
) -> CmdResult<CloudStatus> {
    use tauri_plugin_opener::OpenerExt;

    if state.settings()?.internet == InternetAccess::Off {
        return Err(OAuthError::InternetOff.into());
    }
    let guard = FLOW.acquire();
    let cancel = guard.token.clone();
    let pkce = Pkce::new()?;
    let listener = Listener::bind().await.map_err(OAuthError::from)?;
    let url = auth_url(&listener.callback_url(), &pkce.challenge);
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| OAuthError::Browser(e.to_string()))?;
    tracing::info!("openrouter connect: waiting for the browser");
    let reply = listener
        .wait(cancel.clone(), FLOW_TIMEOUT)
        .await
        .map_err(OAuthError::from)?;
    may_exchange(state.settings()?.internet, &cancel)?;
    let key = tokio::select! {
        _ = cancel.cancelled() => return Err(OAuthError::Cancelled.into()),
        k = exchange(EXCHANGE_BASE, true, &reply.code, &pkce.verifier) => k?,
    };
    guard.commit().map_err(OAuthError::from)?;
    crate::cloud::store_key(&state, CloudProvider::OpenRouter, Some(&key), "user")?;
    if enable_cloud.unwrap_or(false) {
        state.update_settings(|s| s.cloud.enabled = true)?;
    }
    if let Err(e) = crate::cloud::refresh_models(&state, CloudProvider::OpenRouter).await {
        // The key is saved; the list can be refreshed by hand.
        tracing::warn!(
            code = e.code,
            "openrouter connect: model list not refreshed"
        );
    }
    tracing::info!("openrouter connect: connected");
    crate::cloud::status(&state, &state.settings()?, None)
}

/// Cancels the flow in progress. Returns `false` when there was none or
/// when it was already saving the key (too late to cancel).
#[tauri::command]
pub fn openrouter_connect_cancel() -> CmdResult<bool> {
    Ok(FLOW.cancel())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc7636_appendix_b_vector() {
        assert_eq!(
            challenge_for("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn fresh_pairs_are_random_and_consistent() {
        let a = Pkce::new().unwrap();
        let b = Pkce::new().unwrap();
        assert_eq!(a.verifier.len(), 43);
        assert_ne!(a.verifier, b.verifier);
        assert_eq!(a.challenge, challenge_for(&a.verifier));
        assert!(a
            .verifier
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }

    #[test]
    fn auth_url_encodes_the_callback() {
        let u = auth_url("http://localhost:4567/buro/ab", "E9M-_x");
        assert_eq!(
            u,
            "https://openrouter.ai/auth?callback_url=http%3A%2F%2Flocalhost%3A4567%2Fburo%2Fab\
             &code_challenge=E9M-_x&code_challenge_method=S256"
        );
    }

    #[test]
    fn internet_and_cancel_are_checked_before_the_exchange() {
        let live = CancellationToken::new();
        assert!(may_exchange(InternetAccess::Full, &live).is_ok());
        assert!(may_exchange(InternetAccess::Limited, &live).is_ok());
        // Switched off while the browser tab was open.
        assert!(matches!(
            may_exchange(InternetAccess::Off, &live),
            Err(OAuthError::InternetOff)
        ));
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(matches!(
            may_exchange(InternetAccess::Full, &cancelled),
            Err(OAuthError::Cancelled)
        ));
    }

    #[tokio::test]
    async fn exchange_against_a_fake_server() {
        use wiremock::matchers::{body_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/auth/keys"))
            .and(body_json(serde_json::json!({
                "code": "the-code",
                "code_verifier": "the-verifier",
                "code_challenge_method": "S256",
            })))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"key": "sk-or-v1-abc"})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v1/auth/keys"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;

        let key = exchange(&server.uri(), false, "the-code", "the-verifier")
            .await
            .unwrap();
        assert_eq!(key, "sk-or-v1-abc");
        let err = exchange(&server.uri(), false, "other", "the-verifier")
            .await
            .unwrap_err();
        assert!(matches!(err, OAuthError::Refused(ref r) if r.contains("403")));
        // Production refuses plain HTTP.
        assert!(matches!(
            exchange(&server.uri(), true, "the-code", "the-verifier").await,
            Err(OAuthError::Network(_))
        ));
    }

    #[tokio::test]
    async fn exchange_rejects_a_bad_body() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"key": ""})))
            .mount(&server)
            .await;
        assert!(matches!(
            exchange(&server.uri(), false, "c", "v").await,
            Err(OAuthError::BadResponse)
        ));
    }
}
