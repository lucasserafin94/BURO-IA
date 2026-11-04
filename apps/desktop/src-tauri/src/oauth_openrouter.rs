//! "Conectar com OpenRouter": the official OAuth PKCE flow
//! (<https://openrouter.ai/docs/use-cases/oauth-pkce>).
//!
//! 1. A random verifier (32 bytes from the OS CSPRNG) and its S256
//!    challenge.
//! 2. A one-shot HTTP listener on the loopback interface, on a port the OS
//!    picks, that only answers `GET /buro/<random 128-bit nonce>`: another
//!    page or program on this computer cannot guess the path to inject a
//!    code. Requests are capped at 8 KB and 10 s each; the whole flow ends
//!    after 5 minutes or when the person cancels.
//! 3. The system browser opens `https://openrouter.ai/auth?…`; after the
//!    person authorizes, OpenRouter sends the browser back to the listener
//!    with `?code=…`.
//! 4. The code and the verifier are exchanged over HTTPS for a key, which is
//!    stored in the OS credential store like a key typed by hand.
//!
//! The code, the verifier and the key are never logged.

use crate::cloud::CloudStatus;
use crate::error::{CmdResult, CommandError};
use crate::settings::InternetAccess;
use crate::state::AppState;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use buro_runtime::CloudProvider;
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Semaphore};
use tokio_util::sync::CancellationToken;

/// Where OpenRouter asks the person to authorize BURO.
const AUTH_URL: &str = "https://openrouter.ai/auth";
/// Base of the code exchange (`POST /api/v1/auth/keys`).
const EXCHANGE_BASE: &str = "https://openrouter.ai";
/// Largest request head the listener reads.
const MAX_REQUEST_BYTES: usize = 8 * 1024;
/// How long one connection may take to send its request.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the person has to authorize in the browser.
const FLOW_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long the code exchange may take.
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);
/// Connections served at the same time (browsers open a few speculatively).
const MAX_CONNECTIONS: usize = 16;
/// Longest code accepted from the callback.
const MAX_CODE_LEN: usize = 2048;
/// Ports tried when another program already holds `[::1]` on the port the
/// OS gave for `127.0.0.1`.
const BIND_ATTEMPTS: usize = 8;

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
    #[error("Já existe uma conexão com o OpenRouter em andamento. Termine ou cancele a anterior.")]
    Busy,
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

impl From<OAuthError> for CommandError {
    fn from(e: OAuthError) -> Self {
        let code = match &e {
            OAuthError::Cancelled => "cancelled",
            OAuthError::TimedOut => "timeout",
            OAuthError::Refused(_) => "oauth_refused",
            OAuthError::InternetOff => "internet_off",
            OAuthError::Busy => "busy",
            OAuthError::Random | OAuthError::Listen(_) | OAuthError::Browser(_) => "internal",
            OAuthError::Network(_) | OAuthError::BadResponse => "network",
        };
        CommandError::new(code, e.to_string())
    }
}

// ---------------------------------------------------------------- PKCE

fn random_bytes<const N: usize>() -> Result<[u8; N], OAuthError> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|_| OAuthError::Random)?;
    Ok(b)
}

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

/// Decodes `%XX` and `+` (form encoding) in a query value.
fn decode_component(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = bytes.get(i + 1..i + 3)?;
                let hex = std::str::from_utf8(hex).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// The page that asks the person to authorize BURO.
pub fn auth_url(callback_url: &str, challenge: &str) -> String {
    format!(
        "{AUTH_URL}?callback_url={}&code_challenge={}&code_challenge_method=S256",
        encode_component(callback_url),
        encode_component(challenge)
    )
}

// ---------------------------------------------------------------- callback

/// What one request to the listener means.
#[derive(Debug, PartialEq, Eq)]
pub enum Callback {
    /// The browser came back with a code.
    Code(String),
    /// OpenRouter came back with an error (`?error=…`), or with no code.
    Denied(String),
    /// Right path, other method: answered 405, the flow keeps waiting.
    WrongMethod,
    /// Any other path (or garbage): answered 404, the flow keeps waiting.
    NotFound,
}

/// Compares without stopping at the first different byte.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Reads what the request line of `head` asks for. `path` is the secret
/// callback path (`/buro/<nonce>`).
pub fn parse_request(head: &[u8], path: &str) -> Callback {
    let Some(line) = head
        .split(|b| *b == b'\n')
        .next()
        .and_then(|l| std::str::from_utf8(l).ok())
    else {
        return Callback::NotFound;
    };
    let mut parts = line.trim_end_matches('\r').split(' ');
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Callback::NotFound;
    };
    if !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return Callback::NotFound;
    }
    let (req_path, query) = target.split_once('?').unwrap_or((target, ""));
    if !same(req_path.as_bytes(), path.as_bytes()) {
        return Callback::NotFound;
    }
    if method != "GET" {
        return Callback::WrongMethod;
    }
    let mut code = None;
    let mut error = None;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "code" => code = decode_component(v),
            "error" => error = decode_component(v).or_else(|| Some(String::new())),
            _ => {}
        }
    }
    if let Some(e) = error {
        // Only a short, plain reason is shown back to the person.
        let reason: String = e
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' '))
            .take(80)
            .collect();
        return Callback::Denied(reason);
    }
    match code {
        Some(c)
            if !c.is_empty()
                && c.len() <= MAX_CODE_LEN
                && c.chars().all(|ch| ch.is_ascii_graphic()) =>
        {
            Callback::Code(c)
        }
        _ => Callback::Denied(String::new()),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum HeadError {
    TooLarge,
    Closed,
}

/// Reads a request head (up to the blank line), at most
/// `MAX_REQUEST_BYTES`.
pub async fn read_head<R: AsyncRead + Unpin>(r: &mut R) -> Result<Vec<u8>, HeadError> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let n = r.read(&mut chunk).await.map_err(|_| HeadError::Closed)?;
        if n == 0 {
            return Err(HeadError::Closed);
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            return Ok(buf);
        }
        if buf.len() > MAX_REQUEST_BYTES {
            return Err(HeadError::TooLarge);
        }
    }
}

fn page(title: &str, text: &str) -> String {
    format!(
        "<!doctype html><html lang=\"pt-BR\"><head><meta charset=\"utf-8\"><title>BURO</title>\
         <style>body{{font-family:system-ui,sans-serif;display:flex;align-items:center;justify-content:center;\
         min-height:100vh;margin:0;background:#f6f6f4;color:#1d1d1b}}main{{text-align:center;padding:24px}}\
         @media (prefers-color-scheme:dark){{body{{background:#1b1b1a;color:#ececea}}}}</style></head>\
         <body><main><h1>{title}</h1><p>{text}</p></main></body></html>"
    )
}

fn response(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// The final result a connection hands to the flow (`None`: keep waiting).
type Outcome = Result<String, OAuthError>;

async fn serve(mut stream: TcpStream, path: Arc<str>) -> Option<Outcome> {
    let head = match tokio::time::timeout(READ_TIMEOUT, read_head(&mut stream)).await {
        Ok(Ok(h)) => h,
        Ok(Err(HeadError::TooLarge)) => {
            let _ = stream
                .write_all(&response(
                    "431 Request Header Fields Too Large",
                    &page("Pedido grande demais", ""),
                ))
                .await;
            return None;
        }
        Ok(Err(HeadError::Closed)) | Err(_) => return None,
    };
    let (status, body, outcome) = match parse_request(&head, &path) {
        Callback::Code(code) => (
            "200 OK",
            // Neutral: the exchange has not run yet and may still fail.
            page(
                "Autorização recebida",
                "Volte ao BURO para concluir a conexão.",
            ),
            Some(Ok(code)),
        ),
        Callback::Denied(reason) => (
            "200 OK",
            page(
                "Não foi possível conectar",
                "O OpenRouter não autorizou o BURO. Volte ao BURO e tente de novo.",
            ),
            Some(Err(OAuthError::Refused(if reason.is_empty() {
                String::new()
            } else {
                format!(" ({reason})")
            }))),
        ),
        Callback::WrongMethod => (
            "405 Method Not Allowed",
            page("Método não permitido", ""),
            None,
        ),
        Callback::NotFound => ("404 Not Found", page("Não encontrado", ""), None),
    };
    let _ = stream.write_all(&response(status, &body)).await;
    let _ = stream.shutdown().await;
    outcome
}

/// The loopback listener of one flow.
pub struct Listener {
    v4: TcpListener,
    /// The same port on `::1`: some browsers resolve `localhost` to IPv6
    /// first. `None` only when this computer has no IPv6 loopback.
    v6: Option<TcpListener>,
    port: u16,
    path: Arc<str>,
}

/// What a failed `[::1]` bind on the IPv4 port means.
#[derive(Debug, PartialEq, Eq)]
enum V6Bind {
    /// Someone else holds `[::1]:<port>`: a browser that tries IPv6 first
    /// would send the callback there. Try another port.
    Taken,
    /// No IPv6 loopback here (address family missing): IPv4 alone is safe,
    /// since nothing else can listen on `[::1]` either.
    Unavailable,
}

fn classify_v6_error(e: &std::io::Error) -> V6Bind {
    use std::io::ErrorKind;
    match e.kind() {
        // Windows reports a port held exclusively by another socket as
        // WSAEACCES (PermissionDenied).
        ErrorKind::AddrInUse | ErrorKind::PermissionDenied => V6Bind::Taken,
        _ => V6Bind::Unavailable,
    }
}

/// Why `Listener::pair` failed.
enum PairError {
    Taken(std::io::Error),
    Fatal(OAuthError),
}

impl Listener {
    /// Binds `127.0.0.1` and `[::1]` on the same OS-picked port. If another
    /// program holds `[::1]` on that port, picks another port (up to
    /// `BIND_ATTEMPTS` times) instead of leaving `localhost` half-owned.
    pub async fn bind() -> Result<Self, OAuthError> {
        let mut last = None;
        for _ in 0..BIND_ATTEMPTS {
            let v4 = TcpListener::bind(("127.0.0.1", 0))
                .await
                .map_err(OAuthError::Listen)?;
            match Self::pair(v4).await {
                Ok(l) => return Ok(l),
                Err(PairError::Taken(e)) => last = Some(e),
                Err(PairError::Fatal(e)) => return Err(e),
            }
        }
        Err(OAuthError::Listen(last.unwrap_or_else(|| {
            std::io::Error::from(std::io::ErrorKind::AddrInUse)
        })))
    }

    /// Adds the `[::1]` listener on `v4`'s port.
    async fn pair(v4: TcpListener) -> Result<Self, PairError> {
        let port = v4
            .local_addr()
            .map_err(|e| PairError::Fatal(OAuthError::Listen(e)))?
            .port();
        let v6 = match TcpListener::bind(("::1", port)).await {
            Ok(v6) => Some(v6),
            Err(e) if classify_v6_error(&e) == V6Bind::Taken => return Err(PairError::Taken(e)),
            Err(_) => None,
        };
        let nonce = random_bytes::<16>()
            .map_err(PairError::Fatal)?
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        Ok(Self {
            v4,
            v6,
            port,
            path: format!("/buro/{nonce}").into(),
        })
    }

    pub fn callback_url(&self) -> String {
        format!("http://localhost:{}{}", self.port, self.path)
    }

    async fn accept(&self) -> std::io::Result<TcpStream> {
        match &self.v6 {
            Some(v6) => tokio::select! {
                r = self.v4.accept() => r.map(|(s, _)| s),
                r = v6.accept() => r.map(|(s, _)| s),
            },
            None => self.v4.accept().await.map(|(s, _)| s),
        }
    }

    /// Waits for the browser to come back with a code.
    pub async fn wait(self, cancel: CancellationToken, timeout: Duration) -> Outcome {
        let (tx, mut rx) = mpsc::channel::<Outcome>(4);
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Err(OAuthError::Cancelled),
                _ = &mut deadline => return Err(OAuthError::TimedOut),
                Some(outcome) = rx.recv() => return outcome,
                accepted = self.accept() => {
                    let Ok(stream) = accepted else { continue };
                    let Ok(permit) = slots.clone().try_acquire_owned() else { continue };
                    let tx = tx.clone();
                    let path = self.path.clone();
                    tokio::spawn(async move {
                        if let Some(outcome) = serve(stream, path).await {
                            let _ = tx.send(outcome).await;
                        }
                        drop(permit);
                    });
                }
            }
        }
    }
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

/// The flow in progress (one at a time).
struct Flow {
    id: u64,
    token: CancellationToken,
    /// Past the point of no return: the key is being saved, so "Cancelar"
    /// no longer applies.
    committed: bool,
}

static FLOW: Mutex<Option<Flow>> = Mutex::new(None);
static NEXT_FLOW: AtomicU64 = AtomicU64::new(1);

/// Owns the flow slot; frees it when the flow ends, however it ends.
struct FlowGuard {
    id: u64,
    token: CancellationToken,
}

impl FlowGuard {
    /// Takes the slot. A previous flow (for example one left running when
    /// Configurações was closed) is cancelled and replaced, so the person is
    /// never stuck behind a flow they cannot see.
    fn acquire() -> Result<Self, OAuthError> {
        let mut slot = FLOW.lock().map_err(|_| OAuthError::Busy)?;
        if let Some(old) = slot.take() {
            old.token.cancel();
        }
        let id = NEXT_FLOW.fetch_add(1, Ordering::Relaxed);
        let token = CancellationToken::new();
        *slot = Some(Flow {
            id,
            token: token.clone(),
            committed: false,
        });
        Ok(Self { id, token })
    }

    /// The point of no return, right before the key is saved: fails with
    /// `Cancelled` if this flow was cancelled or replaced. Atomic with
    /// `cancel_flow`, so a cancel either stops the save or reports that it
    /// came too late.
    fn commit(&self) -> Result<(), OAuthError> {
        let mut slot = FLOW.lock().map_err(|_| OAuthError::Cancelled)?;
        match slot.as_mut() {
            Some(f) if f.id == self.id && !f.token.is_cancelled() => {
                f.committed = true;
                Ok(())
            }
            _ => Err(OAuthError::Cancelled),
        }
    }
}

impl Drop for FlowGuard {
    fn drop(&mut self) {
        if let Ok(mut slot) = FLOW.lock() {
            // A newer flow may have replaced this one: leave it alone.
            if slot.as_ref().is_some_and(|f| f.id == self.id) {
                *slot = None;
            }
        }
    }
}

/// Cancels the flow in progress. `false`: there was none, or it is already
/// saving the key.
fn cancel_flow() -> bool {
    match FLOW.lock() {
        Ok(slot) => match slot.as_ref() {
            Some(f) if !f.committed => {
                f.token.cancel();
                true
            }
            _ => false,
        },
        Err(_) => false,
    }
}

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
    let guard = FlowGuard::acquire()?;
    let cancel = guard.token.clone();
    let pkce = Pkce::new()?;
    let listener = Listener::bind().await?;
    let url = auth_url(&listener.callback_url(), &pkce.challenge);
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| OAuthError::Browser(e.to_string()))?;
    tracing::info!("openrouter connect: waiting for the browser");
    let code = listener.wait(cancel.clone(), FLOW_TIMEOUT).await?;
    may_exchange(state.settings()?.internet, &cancel)?;
    let key = tokio::select! {
        _ = cancel.cancelled() => return Err(OAuthError::Cancelled.into()),
        k = exchange(EXCHANGE_BASE, true, &code, &pkce.verifier) => k?,
    };
    guard.commit()?;
    crate::cloud::store_key(&state, CloudProvider::OpenRouter, Some(&key), "user")?;
    if enable_cloud.unwrap_or(false) {
        let mut settings = state.settings()?;
        if !settings.cloud.enabled {
            settings.cloud.enabled = true;
            state.save_settings(&settings)?;
        }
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
    Ok(cancel_flow())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = "/buro/00112233445566778899aabbccddeeff";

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

    fn req(line: &str) -> Vec<u8> {
        format!("{line}\r\nHost: localhost\r\n\r\n").into_bytes()
    }

    #[test]
    fn good_callback_gives_the_code() {
        let r = parse_request(
            &req(&format!("GET {PATH}?code=abc%2D123%2B HTTP/1.1")),
            PATH,
        );
        assert_eq!(r, Callback::Code("abc-123+".into()));
        let r = parse_request(&req(&format!("GET {PATH}?state=x&code=k9 HTTP/1.1")), PATH);
        assert_eq!(r, Callback::Code("k9".into()));
    }

    #[test]
    fn wrong_nonce_or_path_is_not_found() {
        let other = "/buro/00112233445566778899aabbccddeef0";
        assert_eq!(
            parse_request(&req(&format!("GET {other}?code=abc HTTP/1.1")), PATH),
            Callback::NotFound
        );
        assert_eq!(
            parse_request(&req("GET /favicon.ico HTTP/1.1"), PATH),
            Callback::NotFound
        );
        assert_eq!(
            parse_request(&req(&format!("GET {PATH}/x?code=abc HTTP/1.1")), PATH),
            Callback::NotFound
        );
        assert_eq!(parse_request(b"garbage", PATH), Callback::NotFound);
    }

    #[test]
    fn wrong_method_is_refused() {
        assert_eq!(
            parse_request(&req(&format!("POST {PATH}?code=abc HTTP/1.1")), PATH),
            Callback::WrongMethod
        );
    }

    #[test]
    fn missing_code_or_error_is_denied() {
        assert_eq!(
            parse_request(&req(&format!("GET {PATH} HTTP/1.1")), PATH),
            Callback::Denied(String::new())
        );
        assert_eq!(
            parse_request(&req(&format!("GET {PATH}?code= HTTP/1.1")), PATH),
            Callback::Denied(String::new())
        );
        assert_eq!(
            parse_request(
                &req(&format!(
                    "GET {PATH}?error=access_denied%3Cscript%3E&code=abc HTTP/1.1"
                )),
                PATH
            ),
            Callback::Denied("access_deniedscript".into())
        );
        let long = "a".repeat(MAX_CODE_LEN + 1);
        assert_eq!(
            parse_request(&req(&format!("GET {PATH}?code={long} HTTP/1.1")), PATH),
            Callback::Denied(String::new())
        );
    }

    #[tokio::test]
    async fn oversize_request_is_cut() {
        let (mut client, mut server) = tokio::io::duplex(64 * 1024);
        let big = format!("GET /{} HTTP/1.1\r\n", "a".repeat(MAX_REQUEST_BYTES + 10));
        client.write_all(big.as_bytes()).await.unwrap();
        assert_eq!(read_head(&mut server).await, Err(HeadError::TooLarge));

        let (mut client, mut server) = tokio::io::duplex(1024);
        client.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
        drop(client);
        assert_eq!(read_head(&mut server).await, Err(HeadError::Closed));
    }

    async fn get(port: u16, target: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn listener_end_to_end() {
        let l = Listener::bind().await.unwrap();
        let url = l.callback_url();
        assert!(url.starts_with("http://localhost:"));
        let path = l.path.to_string();
        assert_eq!(path.len(), "/buro/".len() + 32);
        let port = l.port;
        let cancel = CancellationToken::new();
        let task = tokio::spawn(l.wait(cancel, Duration::from_secs(10)));

        // A silent connection does not block the others.
        let _idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let r = get(port, "/buro/ffffffffffffffffffffffffffffffff?code=evil").await;
        assert!(r.starts_with("HTTP/1.1 404"), "{r}");
        let r = get(port, "/favicon.ico").await;
        assert!(r.starts_with("HTTP/1.1 404"), "{r}");
        let r = get(port, &format!("{path}?code=the-code")).await;
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        // Neutral wording: the exchange has not happened yet.
        assert!(r.contains("Autorização recebida"), "{r}");
        assert!(r.contains("Volte ao BURO para concluir"), "{r}");
        assert!(!r.contains("Conectado"), "{r}");
        assert_eq!(task.await.unwrap().unwrap(), "the-code");
    }

    #[tokio::test]
    async fn listener_reports_denial_cancel_and_timeout() {
        let l = Listener::bind().await.unwrap();
        let (port, path) = (l.port, l.path.to_string());
        let task = tokio::spawn(l.wait(CancellationToken::new(), Duration::from_secs(10)));
        let r = get(port, &format!("{path}?error=access_denied")).await;
        assert!(r.contains("Não foi possível conectar"), "{r}");
        assert!(matches!(
            task.await.unwrap(),
            Err(OAuthError::Refused(r)) if r.contains("access_denied")
        ));

        let l = Listener::bind().await.unwrap();
        let cancel = CancellationToken::new();
        let task = tokio::spawn(l.wait(cancel.clone(), Duration::from_secs(10)));
        cancel.cancel();
        assert!(matches!(task.await.unwrap(), Err(OAuthError::Cancelled)));

        let l = Listener::bind().await.unwrap();
        let r = l
            .wait(CancellationToken::new(), Duration::from_millis(50))
            .await;
        assert!(matches!(r, Err(OAuthError::TimedOut)));
    }

    // One test for the whole slot: it is a process-wide static.
    #[test]
    fn flow_slot_replace_cancel_and_commit() {
        // A new flow cancels and replaces the previous one (no Busy).
        let first = FlowGuard::acquire().unwrap();
        let second = FlowGuard::acquire().unwrap();
        assert!(first.token.is_cancelled());
        assert!(!second.token.is_cancelled());
        assert!(matches!(first.commit(), Err(OAuthError::Cancelled)));
        // The old flow ending does not free the new one's slot.
        drop(first);
        assert!(cancel_flow());
        assert!(second.token.is_cancelled());
        // Cancelled before the save: commit refuses.
        assert!(matches!(second.commit(), Err(OAuthError::Cancelled)));
        drop(second);
        assert!(!cancel_flow(), "no flow left");

        // Once committed, "Cancelar" reports that it is too late.
        let third = FlowGuard::acquire().unwrap();
        third.commit().unwrap();
        assert!(!cancel_flow());
        assert!(!third.token.is_cancelled());
        assert!(!openrouter_connect_cancel().unwrap());
        drop(third);
        assert!(FLOW.lock().unwrap().is_none());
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

    #[test]
    fn a_taken_v6_port_is_retried_not_ignored() {
        use std::io::{Error, ErrorKind};
        assert_eq!(
            classify_v6_error(&Error::from(ErrorKind::AddrInUse)),
            V6Bind::Taken
        );
        assert_eq!(
            classify_v6_error(&Error::from(ErrorKind::PermissionDenied)),
            V6Bind::Taken
        );
        assert_eq!(
            classify_v6_error(&Error::from(ErrorKind::AddrNotAvailable)),
            V6Bind::Unavailable
        );
        assert_eq!(
            classify_v6_error(&Error::from(ErrorKind::Unsupported)),
            V6Bind::Unavailable
        );
    }

    #[tokio::test]
    async fn pair_refuses_a_port_held_on_v6_by_someone_else() {
        // Needs an IPv6 loopback; without one there is nothing to hijack.
        let Ok(squatter) = TcpListener::bind(("::1", 0)).await else {
            return;
        };
        let port = squatter.local_addr().unwrap().port();
        let Ok(v4) = TcpListener::bind(("127.0.0.1", port)).await else {
            return;
        };
        assert!(matches!(Listener::pair(v4).await, Err(PairError::Taken(_))));
        // A normal bind owns both sides of `localhost`.
        let l = Listener::bind().await.unwrap();
        assert!(l.v6.is_some());
        assert_ne!(l.port, port);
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
