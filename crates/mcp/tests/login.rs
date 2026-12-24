//! "Entrar pelo navegador" from end to end against a fake server on this
//! computer: discovery, registration, PKCE, the code, the renewal and the
//! end of a login, and then the MCP protocol with the token it gave. No real
//! service was used.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::extract::{Form, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use buro_mcp::login::{Login, LoginError, LoginStore, LoginVault};
use buro_mcp::{
    Launch, McpError, McpHost, SecretSpec, SecretTarget, ServerConfig, ServerState, StartOptions,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const REDIRECT: &str = "http://localhost:45454/buro/00112233445566778899aabbccddeeff";

#[derive(Default)]
struct Inner {
    base: String,
    /// `/mcp` answers without a login.
    open: bool,
    /// The sign-in page it publishes, instead of its own.
    page: Option<String>,
    publishes: bool,
    registers: bool,
    expires_in: u64,
    /// Code → its PKCE challenge.
    codes: HashMap<String, String>,
    access: HashSet<String>,
    refresh: HashSet<String>,
    issued: u32,
    renewed: u32,
}

type Shared = Arc<Mutex<Inner>>;

struct Fake {
    state: Shared,
    url: String,
}

async fn fake(set: impl FnOnce(&mut Inner)) -> Fake {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let mut inner = Inner {
        base: base.clone(),
        publishes: true,
        registers: true,
        expires_in: 3600,
        ..Inner::default()
    };
    set(&mut inner);
    let state: Shared = Arc::new(Mutex::new(inner));
    let app = Router::new()
        .route("/mcp", post(mcp))
        .route("/.well-known/oauth-protected-resource", get(resource))
        .route("/.well-known/oauth-authorization-server", get(metadata))
        .route("/register", post(register))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .with_state(state.clone());
    tokio::spawn(async move { axum::serve(l, app).await });
    Fake {
        state,
        url: format!("{base}/mcp"),
    }
}

async fn resource(State(s): State<Shared>) -> Response {
    let s = s.lock().unwrap();
    if !s.publishes {
        return StatusCode::NOT_FOUND.into_response();
    }
    Json(json!({
        "resource": format!("{}/mcp", s.base),
        "authorization_servers": [s.base],
    }))
    .into_response()
}

async fn metadata(State(s): State<Shared>) -> Response {
    let s = s.lock().unwrap();
    if !s.publishes {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut m = json!({
        "issuer": s.base,
        "authorization_endpoint": s.page.clone().unwrap_or(format!("{}/authorize", s.base)),
        "token_endpoint": format!("{}/token", s.base),
        "response_types_supported": ["code"],
        "code_challenge_methods_supported": ["S256"],
        "authorization_response_iss_parameter_supported": true,
    });
    if s.registers {
        m["registration_endpoint"] = json!(format!("{}/register", s.base));
    }
    Json(m).into_response()
}

async fn register(State(s): State<Shared>, Json(body): Json<Value>) -> Response {
    if !s.lock().unwrap().registers || !s.lock().unwrap().publishes {
        return StatusCode::NOT_FOUND.into_response();
    }
    assert_eq!(body["client_name"], "BURO");
    assert_eq!(body["redirect_uris"], json!([REDIRECT]));
    (
        StatusCode::CREATED,
        Json(json!({"client_id": "buro-1", "redirect_uris": body["redirect_uris"]})),
    )
        .into_response()
}

/// The person says yes at once.
async fn authorize(State(s): State<Shared>, Query(q): Query<HashMap<String, String>>) -> Response {
    let mut s = s.lock().unwrap();
    assert_eq!(q["client_id"], "buro-1");
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["redirect_uri"], REDIRECT);
    let code = format!("codigo-{}", s.codes.len());
    s.codes.insert(code.clone(), q["code_challenge"].clone());
    let back = format!("{REDIRECT}?code={code}&state={}&iss={}", q["state"], s.base);
    (StatusCode::FOUND, [(header::LOCATION, back)]).into_response()
}

async fn token(State(s): State<Shared>, Form(f): Form<HashMap<String, String>>) -> Response {
    let mut s = s.lock().unwrap();
    let ok = match f["grant_type"].as_str() {
        "authorization_code" => {
            let sent = URL_SAFE_NO_PAD.encode(Sha256::digest(f["code_verifier"].as_bytes()));
            s.codes.remove(&f["code"]).is_some_and(|c| c == sent)
        }
        "refresh_token" => {
            s.renewed += 1;
            s.refresh.remove(&f["refresh_token"])
        }
        _ => false,
    };
    if !ok {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_grant"})),
        )
            .into_response();
    }
    s.issued += 1;
    let (a, r) = (
        format!("acesso-{}", s.issued),
        format!("renova-{}", s.issued),
    );
    s.access.insert(a.clone());
    s.refresh.insert(r.clone());
    Json(json!({
        "access_token": a,
        "refresh_token": r,
        "token_type": "Bearer",
        "expires_in": s.expires_in,
    }))
    .into_response()
}

async fn mcp(State(s): State<Shared>, headers: HeaderMap, Json(m): Json<Value>) -> Response {
    {
        let s = s.lock().unwrap();
        let signed = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|t| s.access.contains(t));
        if !s.open && !signed {
            let challenge = format!(
                "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
                s.base
            );
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, challenge)],
            )
                .into_response();
        }
    }
    let result = match m["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": m["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "falso", "version": "1"},
        }),
        "tools/list" => json!({"tools": [{
            "name": "ola", "description": "Diz olá", "inputSchema": {"type": "object"},
        }]}),
        "tools/call" => json!({"content": [{"type": "text", "text": "olá"}]}),
        _ => return StatusCode::ACCEPTED.into_response(),
    };
    Json(json!({"jsonrpc": "2.0", "id": m["id"], "result": result})).into_response()
}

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

/// As a server added by hand in Configurações → Ferramentas.
fn server(url: &str) -> ServerConfig {
    ServerConfig {
        id: "falso".into(),
        name: "Falso".into(),
        description: String::new(),
        catalog_id: None,
        launch: Launch::Http { url: url.into() },
        params: Vec::new(),
        values: BTreeMap::new(),
        secrets: vec![SecretSpec {
            key: "token".into(),
            label: "Token de acesso (opcional)".into(),
            help_url: String::new(),
            target: SecretTarget::Bearer,
        }],
        needs_internet: true,
        keywords: Vec::new(),
        enabled: true,
        allow_reads: false,
        tools: BTreeMap::new(),
    }
}

fn options(store: &LoginStore) -> StartOptions {
    StartOptions {
        secrets: HashMap::new(),
        login: Some(store.clone()),
        internet_on: true,
    }
}

/// What the browser does: opens the page and comes back.
async fn browser(page: &str) -> String {
    let c = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let r = c.get(page).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 302);
    r.headers()["location"].to_str().unwrap().to_string()
}

async fn sign_in(f: &Fake, store: &LoginStore) {
    let login = Login::begin(&f.url, REDIRECT, store.clone()).await.unwrap();
    let back = browser(login.page()).await;
    login.finish(&back).await.unwrap();
}

fn host() -> (tempfile::TempDir, McpHost) {
    let dir = tempfile::tempdir().unwrap();
    let host = McpHost::new(dir.path().to_path_buf());
    (dir, host)
}

async fn call(host: &McpHost) -> Result<(), McpError> {
    host.call(
        "falso",
        "ola",
        &json!({}),
        Duration::from_secs(20),
        &CancellationToken::new(),
    )
    .await
    .map(|_| ())
}

#[tokio::test]
async fn signs_in_connects_and_calls_a_tool() {
    let f = fake(|_| {}).await;
    let vault = Arc::new(Mem::default());
    let store = LoginStore::new(vault.clone(), f.url.as_str());
    let (_dir, host) = host();
    let cfg = server(&f.url);

    // Without a login it says what to do.
    let e = host.start(&cfg, options(&store)).await.unwrap_err();
    assert!(matches!(e, McpError::LoginNeeded), "{e}");
    let st = host.status("falso");
    assert!(st.needs_login && st.state == ServerState::Failed);

    sign_in(&f, &store).await;
    assert!(store.signed_in());
    let tools = host.start(&cfg, options(&store)).await.unwrap();
    assert_eq!(tools.len(), 1);
    assert!(!host.status("falso").needs_login);
    call(&host).await.unwrap();
    assert_eq!(f.state.lock().unwrap().renewed, 0);

    // Never with the internet off.
    let mut off = options(&store);
    off.internet_on = false;
    assert!(matches!(
        host.start(&cfg, off).await,
        Err(McpError::InternetOff)
    ));
}

#[tokio::test]
async fn an_expiring_login_is_renewed_and_saved() {
    let f = fake(|s| s.expires_in = 1).await;
    let vault = Arc::new(Mem::default());
    let store = LoginStore::new(vault.clone(), f.url.as_str());
    sign_in(&f, &store).await;
    let first = vault.load().unwrap().unwrap();
    let (_dir, host) = host();
    host.start(&server(&f.url), options(&store)).await.unwrap();
    call(&host).await.unwrap();
    assert!(f.state.lock().unwrap().renewed > 0);
    assert_ne!(vault.load().unwrap().unwrap(), first);
}

#[tokio::test]
async fn a_revoked_login_asks_to_sign_in_again() {
    let f = fake(|_| {}).await;
    let store = LoginStore::new(Arc::new(Mem::default()), f.url.as_str());
    sign_in(&f, &store).await;
    let (_dir, host) = host();
    host.start(&server(&f.url), options(&store)).await.unwrap();
    {
        let mut s = f.state.lock().unwrap();
        s.access.clear();
        s.refresh.clear();
    }
    let e = call(&host).await.unwrap_err();
    assert!(matches!(e, McpError::LoginNeeded), "{e}");
    assert!(host.status("falso").needs_login);
    assert!(!host.is_running("falso").await);

    sign_in(&f, &store).await;
    host.start(&server(&f.url), options(&store)).await.unwrap();
    call(&host).await.unwrap();
}

#[tokio::test]
async fn an_answer_that_is_not_ours_saves_nothing() {
    let f = fake(|_| {}).await;
    let store = LoginStore::new(Arc::new(Mem::default()), f.url.as_str());
    let login = Login::begin(&f.url, REDIRECT, store.clone()).await.unwrap();
    let back = browser(login.page()).await;
    let issuer = format!("&iss={}", f.state.lock().unwrap().base);
    for forged in [
        format!("{REDIRECT}?code=codigo-0&state=outro{issuer}"),
        format!("{REDIRECT}?code=codigo-0"),
        back.replace(&issuer, "&iss=https://outro.exemplo"),
        back.replace(&issuer, ""),
    ] {
        assert!(
            matches!(login.finish(&forged).await, Err(LoginError::Refused)),
            "{forged}"
        );
        assert!(!store.signed_in());
    }
    // The real answer still works after them.
    login.finish(&back).await.unwrap();
    assert!(store.signed_in());
}

#[tokio::test]
async fn a_page_that_is_not_a_web_page_is_never_opened() {
    for page in [
        "file:///C:/Windows/System32/calc.exe",
        "ms-settings:privacy",
        "http://login.exemplo.com/authorize",
    ] {
        let f = fake(|s| s.page = Some(page.into())).await;
        let store = LoginStore::new(Arc::new(Mem::default()), f.url.as_str());
        let r = Login::begin(&f.url, REDIRECT, store).await;
        assert!(
            matches!(r, Err(LoginError::UnsafePage | LoginError::Unreachable)),
            "{page}"
        );
    }
}

#[tokio::test]
async fn servers_without_login_say_so() {
    let f = fake(|s| s.publishes = false).await;
    let store = LoginStore::new(Arc::new(Mem::default()), f.url.as_str());
    let r = Login::begin(&f.url, REDIRECT, store).await;
    assert!(matches!(r, Err(LoginError::NotOffered)));

    let f = fake(|s| s.registers = false).await;
    let store = LoginStore::new(Arc::new(Mem::default()), f.url.as_str());
    let r = Login::begin(&f.url, REDIRECT, store).await;
    assert!(matches!(r, Err(LoginError::NoRegistration)));
}

/// A server added by hand has an optional token: leaving it empty must not
/// stop it from connecting.
#[tokio::test]
async fn an_open_server_connects_without_a_token() {
    let f = fake(|s| s.open = true).await;
    let store = LoginStore::new(Arc::new(Mem::default()), f.url.as_str());
    let (_dir, host) = host();
    host.start(&server(&f.url), options(&store)).await.unwrap();
    call(&host).await.unwrap();
}
