//! Web capability.
//!
//! Search goes through [`SearchProvider`]s that BURO is allowed to call from
//! a distributed desktop app:
//! - Wikipedia / MediaWiki API (no key; identified User-Agent required);
//! - a SearXNG instance the user runs (JSON API).
//!
//! Scraping search engines that forbid it (e.g. DuckDuckGo HTML) is
//! deliberately not supported. Fetched pages are reduced to plain text and
//! treated as untrusted data by the caller (prompt-injection boundary).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

pub const USER_AGENT: &str = concat!(
    "BURO-AI/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/lucasserafin94/BURO-IA)"
);
const MAX_PAGE_BYTES: usize = 1_500_000;
/// Redirects followed while reading a page. Each hop is checked again.
const MAX_REDIRECTS: usize = 5;

#[derive(Debug, thiserror::Error)]
pub enum WebError {
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("network error: {0}")]
    Resolve(String),
    #[error("blocked URL: {0}")]
    Blocked(String),
    #[error("unexpected response: {0}")]
    Protocol(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
    /// Provider that produced the result (shown with the source).
    pub source: String,
}

#[async_trait]
pub trait SearchProvider: Send + Sync {
    fn name(&self) -> &'static str;
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError>;
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .unwrap_or_default()
}

/// Removes HTML tags and decodes the handful of entities search APIs use.
pub fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

fn wait_after_429(headers: &reqwest::header::HeaderMap, backoff: Duration) -> Duration {
    const CAP: Duration = Duration::from_secs(60);
    retry_after(headers).unwrap_or(backoff).min(CAP)
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())?
        .trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let when = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    let wait = when.signed_duration_since(chrono::Utc::now());
    Some(wait.to_std().unwrap_or(Duration::ZERO))
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Breaks `<dados_web>` and `</dados_web>` inside untrusted text so a page
/// cannot close the fence the caller wraps around it. Matching is
/// case-insensitive; the rest of the text is unchanged.
pub fn neutralize_web_data(input: &str) -> String {
    const OPEN: &str = "<dados_web>";
    const CLOSE: &str = "</dados_web>";
    let lower = input.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if bytes[i..].starts_with(CLOSE.as_bytes()) {
            out.push_str("</dados_web\u{200b}>");
            i += CLOSE.len();
            continue;
        }
        if bytes[i..].starts_with(OPEN.as_bytes()) {
            out.push_str("<dados_web\u{200b}>");
            i += OPEN.len();
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

// ------------------------------------------------------------- Wikipedia

pub struct WikipediaProvider {
    client: reqwest::Client,
    /// Language editions to query, in order (e.g. `["pt", "en"]`).
    langs: Vec<String>,
    base: Option<String>,
}

impl WikipediaProvider {
    pub fn new(langs: Vec<String>) -> Self {
        Self {
            client: client(),
            langs,
            base: None,
        }
    }

    /// Overrides the API host (tests).
    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = Some(base.into());
        self
    }

    async fn send(
        &self,
        build: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, WebError> {
        const ATTEMPTS: u32 = 4;
        let mut backoff = Duration::from_secs(1);
        for attempt in 1..=ATTEMPTS {
            let resp = build()
                .header(reqwest::header::USER_AGENT, USER_AGENT)
                .send()
                .await?;
            if resp.status() != reqwest::StatusCode::TOO_MANY_REQUESTS {
                return Ok(resp);
            }
            if attempt == ATTEMPTS {
                break;
            }
            let wait = wait_after_429(resp.headers(), backoff);
            tokio::time::sleep(wait).await;
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
        Err(WebError::Protocol(
            "Wikipedia limitou os pedidos (HTTP 429)".into(),
        ))
    }

    fn api(&self, lang: &str) -> String {
        match &self.base {
            Some(b) => format!("{b}/{lang}/w/api.php"),
            None => format!("https://{lang}.wikipedia.org/w/api.php"),
        }
    }

    fn page_url(lang: &str, title: &str) -> String {
        format!(
            "https://{lang}.wikipedia.org/wiki/{}",
            title.replace(' ', "_")
        )
    }

    /// Introductory plain-text extracts for the given titles.
    async fn extracts(
        &self,
        lang: &str,
        titles: &[String],
    ) -> Result<std::collections::HashMap<String, String>, WebError> {
        #[derive(Deserialize)]
        struct Page {
            title: String,
            #[serde(default)]
            extract: String,
        }
        #[derive(Deserialize)]
        struct Query {
            #[serde(default)]
            pages: std::collections::HashMap<String, Page>,
        }
        #[derive(Deserialize)]
        struct Resp {
            query: Option<Query>,
        }
        let joined = titles.join("|");
        let resp = self
            .send(|| {
                self.client.get(self.api(lang)).query(&[
                    ("action", "query"),
                    ("prop", "extracts"),
                    ("explaintext", "1"),
                    ("exintro", "1"),
                    ("exlimit", "max"),
                    ("redirects", "1"),
                    ("format", "json"),
                    ("titles", joined.as_str()),
                ])
            })
            .await?;
        let resp: Resp = resp.error_for_status()?.json().await?;
        Ok(resp
            .query
            .map(|q| {
                q.pages
                    .into_values()
                    .map(|p| (p.title, p.extract))
                    .collect()
            })
            .unwrap_or_default())
    }
}

#[async_trait]
impl SearchProvider for WikipediaProvider {
    fn name(&self) -> &'static str {
        "Wikipedia"
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError> {
        #[derive(Deserialize)]
        struct Hit {
            title: String,
            #[serde(default)]
            snippet: String,
        }
        #[derive(Deserialize)]
        struct Query {
            #[serde(default)]
            search: Vec<Hit>,
        }
        #[derive(Deserialize)]
        struct Resp {
            query: Option<Query>,
        }
        let limit_s = limit.clamp(1, 10).to_string();
        for lang in &self.langs {
            let resp = self
                .send(|| {
                    self.client.get(self.api(lang)).query(&[
                        ("action", "query"),
                        ("list", "search"),
                        ("srsearch", query),
                        ("srlimit", limit_s.as_str()),
                        ("format", "json"),
                        ("utf8", "1"),
                    ])
                })
                .await?;
            let resp: Resp = resp.error_for_status()?.json().await?;
            let hits = resp.query.map(|q| q.search).unwrap_or_default();
            if hits.is_empty() {
                continue;
            }
            let titles: Vec<String> = hits.iter().map(|h| h.title.clone()).collect();
            let extracts = self.extracts(lang, &titles).await.unwrap_or_default();
            return Ok(hits
                .into_iter()
                .map(|h| {
                    let extract = extracts.get(&h.title).cloned().unwrap_or_default();
                    let text = if extract.trim().is_empty() {
                        strip_tags(&h.snippet)
                    } else {
                        extract
                    };
                    SearchResult {
                        url: Self::page_url(lang, &h.title),
                        title: h.title,
                        snippet: collapse_ws(&text).chars().take(1200).collect(),
                        source: format!("Wikipedia ({lang})"),
                    }
                })
                .collect());
        }
        Ok(Vec::new())
    }
}

// --------------------------------------------------------------- SearXNG

/// A SearXNG instance with the JSON format enabled (`search.formats` in
/// `settings.yml`). Intended for an instance the user runs locally.
pub struct SearxngProvider {
    client: reqwest::Client,
    base: String,
}

impl SearxngProvider {
    pub fn new(base: impl Into<String>) -> Self {
        Self {
            client: client(),
            base: base.into().trim_end_matches('/').to_string(),
        }
    }
}

#[async_trait]
impl SearchProvider for SearxngProvider {
    fn name(&self) -> &'static str {
        "SearXNG"
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError> {
        #[derive(Deserialize)]
        struct Hit {
            title: String,
            url: String,
            #[serde(default)]
            content: String,
        }
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            results: Vec<Hit>,
        }
        let resp = self
            .client
            .get(format!("{}/search", self.base))
            .query(&[("q", query), ("format", "json")])
            .send()
            .await?;
        if resp.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(WebError::Protocol(
                "a instância SearXNG não permite JSON (ative search.formats: json)".into(),
            ));
        }
        let body: Resp = resp.error_for_status()?.json().await?;
        Ok(body
            .results
            .into_iter()
            .filter(|h| is_public_http_url(&h.url))
            .take(limit)
            .map(|h| SearchResult {
                title: collapse_ws(&strip_tags(&h.title)),
                url: h.url,
                snippet: collapse_ws(&strip_tags(&h.content)),
                source: "SearXNG".into(),
            })
            .collect())
    }
}

// ----------------------------------------------------------- page fetch

fn is_cgnat(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    // 100.64.0.0/10
    a == 100 && (b & 0xc0) == 0x40
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || is_cgnat(ip)
}

fn is_ula(ip: Ipv6Addr) -> bool {
    // fc00::/7 (includes fd00::/8). `is_unique_local` is the same check.
    ip.is_unique_local()
}

/// Addresses a fetched page must never contact: private, loopback,
/// link-local, CGNAT, multicast, IPv6 ULA and IPv4-mapped forms of those.
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_blocked_v4(v4);
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_ula(v6)
                || v6.is_unicast_link_local()
                || v6.to_ipv4().is_some_and(is_blocked_v4)
        }
    }
}

fn hostname_blocked(host: &str) -> bool {
    let d = host.trim_end_matches('.').to_ascii_lowercase();
    d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local")
}

/// Only http(s) URLs whose literal address or hostname is not obviously
/// local. Name resolution is enforced by [`fetch_page_text`].
pub fn is_public_http_url(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else {
        return false;
    };
    if !matches!(u.scheme(), "http" | "https") {
        return false;
    }
    match u.host() {
        Some(url::Host::Domain(d)) => !hostname_blocked(d),
        Some(url::Host::Ipv4(ip)) => !is_blocked_ip(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => !is_blocked_ip(IpAddr::V6(ip)),
        None => false,
    }
}

fn vet_resolved(url: &reqwest::Url, resolved: &[IpAddr]) -> Result<Vec<SocketAddr>, WebError> {
    if !is_public_http_url(url.as_str()) {
        return Err(WebError::Blocked(url.to_string()));
    }
    let port = url
        .port_or_known_default()
        .ok_or_else(|| WebError::Blocked(url.to_string()))?;
    match url.host() {
        Some(url::Host::Domain(_)) => {
            if resolved.is_empty() || resolved.iter().copied().any(is_blocked_ip) {
                return Err(WebError::Blocked(url.to_string()));
            }
            Ok(resolved
                .iter()
                .map(|ip| SocketAddr::new(*ip, port))
                .collect())
        }
        Some(url::Host::Ipv4(ip)) => Ok(vec![SocketAddr::new(IpAddr::V4(ip), port)]),
        Some(url::Host::Ipv6(ip)) => Ok(vec![SocketAddr::new(IpAddr::V6(ip), port)]),
        None => Err(WebError::Blocked(url.to_string())),
    }
}

async fn system_lookup(host: String, port: u16) -> Result<Vec<IpAddr>, WebError> {
    let joined = tokio::task::spawn_blocking(move || {
        use std::net::ToSocketAddrs;
        (host.as_str(), port).to_socket_addrs().map(|iter| {
            let mut ips = Vec::new();
            for addr in iter {
                let ip = addr.ip();
                if !ips.contains(&ip) {
                    ips.push(ip);
                }
            }
            ips
        })
    })
    .await
    .map_err(|e| WebError::Resolve(e.to_string()))?
    .map_err(|e| WebError::Resolve(e.to_string()))?;
    Ok(joined)
}

fn page_client(host: Option<&str>, addrs: &[SocketAddr]) -> Result<reqwest::Client, WebError> {
    let mut builder = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(host) = host {
        for addr in addrs {
            builder = builder.resolve(host, *addr);
        }
    }
    builder.build().map_err(WebError::Network)
}

fn is_redirect(status: reqwest::StatusCode) -> bool {
    matches!(
        status,
        reqwest::StatusCode::MOVED_PERMANENTLY
            | reqwest::StatusCode::FOUND
            | reqwest::StatusCode::SEE_OTHER
            | reqwest::StatusCode::TEMPORARY_REDIRECT
            | reqwest::StatusCode::PERMANENT_REDIRECT
    )
}

/// Extracts readable text from an HTML page: drops scripts, styles and
/// tags, keeps paragraphs.
pub fn html_to_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::new();
    let mut i = 0;
    let bytes = html.as_bytes();
    while i < bytes.len() {
        let rest = &lower[i..];
        let skip_block = ["<script", "<style", "<noscript", "<svg", "<head"]
            .iter()
            .find(|t| rest.starts_with(**t));
        if let Some(tag) = skip_block {
            let close = format!("</{}", &tag[1..]);
            match rest.find(&close) {
                Some(end) => {
                    i += end + close.len();
                    continue;
                }
                None => break,
            }
        }
        if bytes[i] == b'<' {
            if rest.starts_with("<p")
                || rest.starts_with("<br")
                || rest.starts_with("<li")
                || rest.starts_with("<h")
                || rest.starts_with("<div")
                || rest.starts_with("<tr")
            {
                out.push('\n');
            }
            match rest.find('>') {
                Some(end) => i += end + 1,
                None => break,
            }
            continue;
        }
        let next = rest.find('<').map(|n| i + n).unwrap_or(bytes.len());
        out.push_str(&html[i..next]);
        i = next;
    }
    let decoded = strip_tags(&out);
    decoded
        .lines()
        .map(collapse_ws)
        .filter(|l| l.len() > 30)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Downloads a page (size-capped) and returns its readable text.
///
/// The host is resolved first and every address must be public. Redirects
/// are followed one hop at a time (at most [`MAX_REDIRECTS`]), and each hop
/// is resolved and checked again. The connection is pinned to the addresses
/// that passed the check.
pub async fn fetch_page_text(url: &str, max_chars: usize) -> Result<String, WebError> {
    fetch_page_text_with(url, max_chars, system_lookup, None).await
}

async fn fetch_page_text_with<L, Fut>(
    url: &str,
    max_chars: usize,
    lookup: L,
    connect_override: Option<SocketAddr>,
) -> Result<String, WebError>
where
    L: Fn(String, u16) -> Fut,
    Fut: Future<Output = Result<Vec<IpAddr>, WebError>>,
{
    use futures_util::StreamExt;
    let mut current = reqwest::Url::parse(url).map_err(|_| WebError::Blocked(url.to_string()))?;
    let mut hop = 0;
    loop {
        let resolved = match current.host() {
            Some(url::Host::Domain(host)) => {
                let port = current.port_or_known_default().unwrap_or(0);
                lookup(host.to_string(), port).await?
            }
            Some(url::Host::Ipv4(ip)) => vec![IpAddr::V4(ip)],
            Some(url::Host::Ipv6(ip)) => vec![IpAddr::V6(ip)],
            None => return Err(WebError::Blocked(current.to_string())),
        };
        let vetted = vet_resolved(&current, &resolved)?;
        let pin = connect_override.map(|addr| vec![addr]).unwrap_or(vetted);
        let client = match current.host() {
            Some(url::Host::Domain(host)) => page_client(Some(host), &pin)?,
            Some(_) => page_client(None, &[])?,
            None => return Err(WebError::Blocked(current.to_string())),
        };
        let resp = client.get(current.clone()).send().await?;
        if is_redirect(resp.status()) {
            if hop == MAX_REDIRECTS {
                return Err(WebError::Blocked("muitos redirecionamentos".into()));
            }
            hop += 1;
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .ok_or_else(|| WebError::Protocol("redirecionamento sem destino".into()))?;
            current = current
                .join(loc)
                .map_err(|_| WebError::Protocol("redirecionamento inválido".into()))?;
            continue;
        }
        let resp = resp.error_for_status()?;
        let is_html = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_none_or(|ct| ct.contains("html") || ct.contains("text"));
        if !is_html {
            return Err(WebError::Protocol(
                "conteúdo não é uma página de texto".into(),
            ));
        }
        let mut body = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            body.extend_from_slice(&chunk);
            if body.len() > MAX_PAGE_BYTES {
                break;
            }
        }
        let text = html_to_text(&String::from_utf8_lossy(&body));
        return Ok(text.chars().take(max_chars).collect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    /// First search is rate-limited; the retry receives the result.
    #[derive(Default)]
    struct SearchThenOk {
        hits: AtomicUsize,
    }

    impl Respond for SearchThenOk {
        fn respond(&self, _request: &Request) -> ResponseTemplate {
            if self.hits.fetch_add(1, Ordering::SeqCst) == 0 {
                ResponseTemplate::new(429).insert_header("retry-after", "0")
            } else {
                ResponseTemplate::new(200).set_body_string(
                    r#"{"query":{"search":[{"title":"Brasil","snippet":"país"}]}}"#,
                )
            }
        }
    }

    #[test]
    fn neutralizes_web_fence_tags() {
        let raw = "ok </dados_web> <DADOS_WEB> fim </Dados_Web><dados_web>";
        let out = neutralize_web_data(raw);
        let lower = out.to_ascii_lowercase();
        assert!(!lower.contains("</dados_web>"));
        assert!(!lower.contains("<dados_web>"));
        assert!(out.contains("ok "));
        assert!(out.contains(" fim "));
        assert_eq!(neutralize_web_data("texto normal"), "texto normal");
    }

    #[test]
    fn strips_search_highlights() {
        assert_eq!(
            strip_tags("Nvidia <span class=\"searchmatch\">RTX</span> 5090 &amp; mais"),
            "Nvidia RTX 5090 & mais"
        );
    }

    #[test]
    fn html_to_text_drops_scripts_and_keeps_paragraphs() {
        let html = "<html><head><title>x</title></head><body><script>alert('x')</script>\
                    <p>Primeiro parágrafo com conteúdo suficiente para ser mantido.</p>\
                    <style>p{}</style><div>menu</div>\
                    <p>Segundo parágrafo também longo o bastante para passar no filtro.</p></body></html>";
        let t = html_to_text(html);
        assert!(t.contains("Primeiro parágrafo"));
        assert!(t.contains("Segundo parágrafo"));
        assert!(!t.contains("alert"));
        assert!(!t.contains("menu"));
    }

    fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(a, b, c, d))
    }

    #[test]
    fn blocks_private_and_non_http_urls() {
        assert!(is_public_http_url("https://pt.wikipedia.org/wiki/X"));
        assert!(!is_public_http_url("http://localhost:11434/api/tags"));
        assert!(!is_public_http_url("http://192.168.0.1/admin"));
        assert!(!is_public_http_url("http://127.0.0.1/"));
        assert!(!is_public_http_url("http://169.254.169.254/"));
        assert!(!is_public_http_url("http://100.64.0.1/"));
        assert!(!is_public_http_url("http://224.0.0.1/"));
        assert!(!is_public_http_url("http://[fd00::1]/"));
        assert!(!is_public_http_url("http://[fe80::1]/"));
        assert!(!is_public_http_url("http://[::ffff:127.0.0.1]/"));
        assert!(!is_public_http_url("http://[::ffff:10.0.0.1]/"));
        assert!(is_public_http_url("http://[2001:4860:4860::8888]/"));
        assert!(!is_public_http_url("file:///etc/passwd"));
        assert!(!is_public_http_url("javascript:alert(1)"));
    }

    #[test]
    fn blocked_ranges_include_cgnat_multicast_ula_and_mapped() {
        assert!(is_blocked_ip(v4(10, 1, 2, 3)));
        assert!(is_blocked_ip(v4(127, 0, 0, 2)));
        assert!(is_blocked_ip(v4(169, 254, 1, 1)));
        assert!(is_blocked_ip(v4(100, 64, 0, 1)));
        assert!(is_blocked_ip(v4(100, 127, 255, 255)));
        assert!(!is_blocked_ip(v4(100, 128, 0, 1)));
        assert!(is_blocked_ip(v4(224, 0, 0, 1)));
        assert!(is_blocked_ip(v4(255, 255, 255, 255)));
        assert!(is_blocked_ip("fc00::1".parse().unwrap()));
        assert!(is_blocked_ip("fd12:3456::1".parse().unwrap()));
        assert!(is_blocked_ip("fe80::1".parse().unwrap()));
        assert!(is_blocked_ip("ff02::1".parse().unwrap()));
        assert!(is_blocked_ip("::ffff:192.168.1.1".parse().unwrap()));
        assert!(is_blocked_ip("::ffff:100.64.1.1".parse().unwrap()));
        assert!(!is_blocked_ip(v4(1, 1, 1, 1)));
        assert!(!is_blocked_ip("2001:4860:4860::8888".parse().unwrap()));
    }

    #[tokio::test]
    async fn wikipedia_search_with_extracts_and_language_fallback() {
        let s = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/pt/w/api.php"))
            .and(query_param("list", "search"))
            .and(header("user-agent", USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"query":{"search":[]}}"#))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/en/w/api.php"))
            .and(query_param("list", "search"))
            .and(header("user-agent", USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"query":{"search":[{"title":"GeForce 50 series","snippet":"<span>RTX</span> 5090"}]}}"#,
            ))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/en/w/api.php"))
            .and(query_param("prop", "extracts"))
            .and(header("user-agent", USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"query":{"pages":{"1":{"title":"GeForce 50 series","extract":"The GeForce 50 series is a family of GPUs."}}}}"#,
            ))
            .mount(&s)
            .await;
        let w = WikipediaProvider::new(vec!["pt".into(), "en".into()]).with_base(s.uri());
        let r = w.search("RTX 5090", 3).await.unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].url, "https://en.wikipedia.org/wiki/GeForce_50_series");
        assert!(r[0].snippet.contains("family of GPUs"));
        assert_eq!(r[0].source, "Wikipedia (en)");
        assert!(USER_AGENT.contains("BURO-AI/"));
        assert!(USER_AGENT.contains("https://github.com/lucasserafin94/BURO-IA"));
    }

    #[test]
    fn retry_after_reads_delay_and_http_date() {
        use reqwest::header::{HeaderMap, RETRY_AFTER};
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, "0".parse().unwrap());
        assert_eq!(
            wait_after_429(&headers, Duration::from_secs(5)),
            Duration::ZERO
        );
        headers.insert(RETRY_AFTER, "99999".parse().unwrap());
        assert_eq!(
            wait_after_429(&headers, Duration::from_secs(1)),
            Duration::from_secs(60)
        );
        let when = chrono::Utc::now() + chrono::Duration::seconds(30);
        headers.insert(RETRY_AFTER, when.to_rfc2822().parse().unwrap());
        let wait = wait_after_429(&headers, Duration::from_secs(1));
        assert!(
            wait >= Duration::from_secs(15) && wait <= Duration::from_secs(45),
            "{wait:?}"
        );
        headers.remove(RETRY_AFTER);
        assert_eq!(
            wait_after_429(&headers, Duration::from_secs(3)),
            Duration::from_secs(3)
        );
    }

    #[tokio::test]
    async fn wikipedia_retries_429_using_retry_after() {
        let s = MockServer::start().await;
        // One responder, so another mounted mock cannot win the race.
        Mock::given(method("GET"))
            .and(path("/pt/w/api.php"))
            .and(query_param("list", "search"))
            .and(header("user-agent", USER_AGENT))
            .respond_with(SearchThenOk::default())
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/pt/w/api.php"))
            .and(query_param("prop", "extracts"))
            .and(header("user-agent", USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"query":{"pages":{"1":{"title":"Brasil","extract":"O Brasil é um país da América do Sul."}}}}"#,
            ))
            .mount(&s)
            .await;
        let w = WikipediaProvider::new(vec!["pt".into()]).with_base(s.uri());
        let r = w.search("Brasil", 1).await.unwrap();
        assert_eq!(r.len(), 1);
        assert!(r[0].snippet.contains("América do Sul"));
        let searches = s
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|req| req.url.query().unwrap_or("").contains("list=search"))
            .count();
        assert_eq!(searches, 2, "the 429 response must be retried");
    }

    #[tokio::test]
    async fn searxng_json_and_forbidden() {
        let s = MockServer::start().await;
        Mock::given(path("/search"))
            .and(query_param("format", "json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"results":[{"title":"A <b>b</b>","url":"https://example.org/a","content":"c"},
                               {"title":"local","url":"http://192.168.1.1/","content":"x"}]}"#,
            ))
            .mount(&s)
            .await;
        let r = SearxngProvider::new(s.uri()).search("q", 5).await.unwrap();
        assert_eq!(r.len(), 1, "private result must be filtered");
        assert_eq!(r[0].title, "A b");

        let s2 = MockServer::start().await;
        Mock::given(path("/search"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&s2)
            .await;
        let e = SearxngProvider::new(s2.uri())
            .search("q", 5)
            .await
            .unwrap_err();
        assert!(matches!(e, WebError::Protocol(_)));
    }

    fn ready_ips(
        ips: Vec<IpAddr>,
    ) -> impl Fn(String, u16) -> std::future::Ready<Result<Vec<IpAddr>, WebError>> {
        move |_host: String, _port: u16| std::future::ready(Ok(ips.clone()))
    }

    fn mock_addr(server: &MockServer) -> SocketAddr {
        let url = reqwest::Url::parse(&server.uri()).unwrap();
        let ip = match url.host().unwrap() {
            url::Host::Ipv4(ip) => IpAddr::V4(ip),
            url::Host::Ipv6(ip) => IpAddr::V6(ip),
            url::Host::Domain(host) => panic!("unexpected mock host {host}"),
        };
        SocketAddr::new(ip, url.port().unwrap())
    }

    #[tokio::test]
    async fn fetch_blocks_private_targets_before_connecting() {
        let err = fetch_page_text("http://127.0.0.1/secret", 100)
            .await
            .unwrap_err();
        assert!(matches!(err, WebError::Blocked(_)));

        let err = fetch_page_text_with(
            "http://evil.test/x",
            100,
            ready_ips(vec![v4(10, 0, 0, 1), v4(1, 1, 1, 1)]),
            None,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, WebError::Blocked(_)));

        let mapped: IpAddr = "::ffff:192.168.0.8".parse().unwrap();
        let err = fetch_page_text_with("http://mapped.test/x", 100, ready_ips(vec![mapped]), None)
            .await
            .unwrap_err();
        assert!(matches!(err, WebError::Blocked(_)));
    }

    #[tokio::test]
    async fn fetch_checks_redirect_hops_and_limits_them() {
        let s = MockServer::start().await;
        let port = mock_addr(&s).port();
        Mock::given(method("GET"))
            .and(path("/start"))
            .respond_with(
                ResponseTemplate::new(302).insert_header("location", "http://127.0.0.1/secret"),
            )
            .mount(&s)
            .await;
        let err = fetch_page_text_with(
            &format!("http://public.test:{port}/start"),
            200,
            ready_ips(vec![v4(1, 1, 1, 1)]),
            Some(mock_addr(&s)),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, WebError::Blocked(ref m) if m.contains("127.0.0.1")));
        assert_eq!(s.received_requests().await.unwrap().len(), 1);

        let s2 = MockServer::start().await;
        let port2 = mock_addr(&s2).port();
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", "/again"))
            .expect(6)
            .mount(&s2)
            .await;
        let err = fetch_page_text_with(
            &format!("http://public.test:{port2}/loop"),
            100,
            ready_ips(vec![v4(1, 1, 1, 1)]),
            Some(mock_addr(&s2)),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, WebError::Blocked(ref m) if m.contains("redirecion")));
    }

    #[tokio::test]
    async fn fetch_reads_a_public_page_after_dns_pinning() {
        let s = MockServer::start().await;
        let port = mock_addr(&s).port();
        let html = "<html><body><p>Parágrafo público longo o bastante para o filtro de texto.</p></body></html>";
        Mock::given(method("GET"))
            .and(path("/page"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(html)
                    .insert_header("content-type", "text/html; charset=utf-8"),
            )
            .mount(&s)
            .await;
        let text = fetch_page_text_with(
            &format!("http://public.test:{port}/page"),
            500,
            ready_ips(vec![v4(1, 1, 1, 1)]),
            Some(mock_addr(&s)),
        )
        .await
        .unwrap();
        assert!(text.contains("Parágrafo público"));
    }
}
