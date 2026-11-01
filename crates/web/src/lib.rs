//! Web capability.
//!
//! Search goes through [`SearchProvider`]s that BURO is allowed to call from
//! a distributed desktop app:
//! - Wikipedia / MediaWiki API (no key; identified User-Agent required);
//! - a SearXNG instance the user runs (JSON API);
//! - the Brave Search API, with a key the user creates (official API, free
//!   tier): the general web, news and prices.
//!
//! Scraping search engines that forbid it (e.g. DuckDuckGo HTML) is
//! deliberately not supported. Fetched pages are reduced to plain text and
//! treated as untrusted data by the caller (prompt-injection boundary).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const USER_AGENT: &str = concat!(
    "BURO-AI/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/lucasserafin94/BURO-IA)"
);
const MAX_PAGE_BYTES: usize = 1_500_000;

#[derive(Debug, thiserror::Error)]
pub enum WebError {
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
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

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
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
        let resp: Resp = self
            .client
            .get(self.api(lang))
            .query(&[
                ("action", "query"),
                ("prop", "extracts"),
                ("explaintext", "1"),
                ("exintro", "1"),
                ("exlimit", "max"),
                ("redirects", "1"),
                ("format", "json"),
                ("titles", joined.as_str()),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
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
            let resp: Resp = self
                .client
                .get(self.api(lang))
                .query(&[
                    ("action", "query"),
                    ("list", "search"),
                    ("srsearch", query),
                    ("srlimit", limit_s.as_str()),
                    ("format", "json"),
                    ("utf8", "1"),
                ])
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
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
/// Brave Search API (`X-Subscription-Token`). Results in Portuguese
/// first; private / non-HTTP addresses are dropped like SearXNG's.
pub struct BraveProvider {
    client: reqwest::Client,
    key: String,
    base: String,
}

impl BraveProvider {
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            client: client(),
            key: key.into(),
            base: "https://api.search.brave.com".into(),
        }
    }

    /// Overrides the API host (tests).
    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into().trim_end_matches('/').to_string();
        self
    }
}

#[async_trait]
impl SearchProvider for BraveProvider {
    fn name(&self) -> &'static str {
        "Brave Search"
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchResult>, WebError> {
        #[derive(Deserialize)]
        struct Hit {
            title: String,
            url: String,
            #[serde(default)]
            description: String,
        }
        #[derive(Deserialize)]
        struct Web {
            #[serde(default)]
            results: Vec<Hit>,
        }
        #[derive(Deserialize)]
        struct Resp {
            web: Option<Web>,
        }
        let resp = self
            .client
            .get(format!("{}/res/v1/web/search", self.base))
            .header("X-Subscription-Token", &self.key)
            .header("Accept", "application/json")
            .query(&[
                ("q", query),
                ("count", &limit.min(20).to_string()),
                ("search_lang", "pt"),
                ("country", "BR"),
            ])
            .send()
            .await?;
        if matches!(resp.status().as_u16(), 401 | 403 | 422) {
            return Err(WebError::Protocol(
                "a chave do Brave Search foi recusada (confira em Configurações → Privacidade)"
                    .into(),
            ));
        }
        if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(WebError::Protocol(
                "o limite de buscas do Brave Search acabou por agora".into(),
            ));
        }
        let body: Resp = resp.error_for_status()?.json().await?;
        Ok(body
            .web
            .map(|w| w.results)
            .unwrap_or_default()
            .into_iter()
            .filter(|h| is_public_http_url(&h.url))
            .take(limit)
            .map(|h| SearchResult {
                title: collapse_ws(&strip_tags(&h.title)),
                url: h.url,
                snippet: collapse_ws(&strip_tags(&h.description)),
                source: "Brave Search".into(),
            })
            .collect())
    }
}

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

// ----------------------------------------------------------- query

/// Words of a request that are commands or filler, not what to search.
const NOT_SEARCH_TERMS: &[&str] = &[
    "pesquise",
    "pesquisa",
    "pesquisar",
    "procure",
    "procura",
    "procurar",
    "busque",
    "busca",
    "buscar",
    "google",
    "internet",
    "web",
    "na",
    "no",
    "nas",
    "nos",
    "em",
    "pra",
    "para",
    "mim",
    "me",
    "por",
    "favor",
    "diga",
    "fale",
    "sobre",
    "quero",
    "saber",
    "gostaria",
    "voce",
    "vc",
    "pode",
    "poderia",
    "consegue",
    "ai",
    "quem",
    "qual",
    "quais",
    "e",
    "foi",
    "o",
    "a",
    "os",
    "as",
    "um",
    "uma",
    "que",
    "search",
    "for",
    "please",
    "tell",
    "about",
    "look",
    "up",
    "who",
    "what",
    "is",
    "the",
    "me",
    "find",
];

/// Search terms from a request, by rules: commands and filler go, content
/// words stay ("pesquise quem é o presidente atual do Brasil" → "presidente
/// atual do Brasil"). Asking a model to rewrite the query made small models
/// search from their own dated knowledge (a past president's name).
pub fn search_terms(text: &str) -> String {
    let fold = |w: &str| -> String {
        w.to_lowercase()
            .chars()
            .map(|c| match c {
                'á' | 'à' | 'â' | 'ã' => 'a',
                'é' | 'ê' => 'e',
                'í' => 'i',
                'ó' | 'ô' | 'õ' => 'o',
                'ú' => 'u',
                'ç' => 'c',
                other => other,
            })
            .collect()
    };
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || matches!(c, '?' | '!' | ',' | ';' | ':' | '"'))
        .map(|w| w.trim_matches('.'))
        .filter(|w| !w.is_empty())
        .collect();
    let kept: Vec<&str> = words
        .iter()
        .copied()
        .filter(|w| !NOT_SEARCH_TERMS.contains(&fold(w).as_str()))
        .collect();
    let q = if kept.is_empty() { words } else { kept }.join(" ");
    q.chars().take(200).collect()
}

// ----------------------------------------------------------- page fetch

/// Only http(s) URLs to public hosts. Loopback and private ranges are
/// refused so web content cannot be used to probe the user's network.
pub fn is_public_http_url(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else {
        return false;
    };
    if !matches!(u.scheme(), "http" | "https") {
        return false;
    }
    match u.host() {
        Some(url::Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            !(d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local"))
        }
        Some(url::Host::Ipv4(ip)) => {
            !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified())
        }
        Some(url::Host::Ipv6(ip)) => !(ip.is_loopback() || ip.is_unspecified()),
        None => false,
    }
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
pub async fn fetch_page_text(
    client: &reqwest::Client,
    url: &str,
    max_chars: usize,
) -> Result<String, WebError> {
    use futures_util::StreamExt;
    if !is_public_http_url(url) {
        return Err(WebError::Blocked(url.to_string()));
    }
    let resp = client.get(url).send().await?.error_for_status()?;
    if !is_public_http_url(resp.url().as_str()) {
        return Err(WebError::Blocked(resp.url().to_string()));
    }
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
    Ok(text.chars().take(max_chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn search_terms_keep_the_content() {
        assert_eq!(
            search_terms("pesquise quem é o presidente atual do Brasil"),
            "presidente atual do Brasil"
        );
        assert_eq!(
            search_terms("Qual a previsão do tempo em São Paulo amanhã?"),
            "previsão do tempo São Paulo amanhã"
        );
        assert_eq!(
            search_terms("procure na internet o preço do bitcoin hoje"),
            "preço do bitcoin hoje"
        );
        assert_eq!(search_terms("quem é?"), "quem é");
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

    #[test]
    fn blocks_private_and_non_http_urls() {
        assert!(is_public_http_url("https://pt.wikipedia.org/wiki/X"));
        assert!(!is_public_http_url("http://localhost:11434/api/tags"));
        assert!(!is_public_http_url("http://192.168.0.1/admin"));
        assert!(!is_public_http_url("http://127.0.0.1/"));
        assert!(!is_public_http_url("file:///etc/passwd"));
        assert!(!is_public_http_url("javascript:alert(1)"));
    }

    #[tokio::test]
    async fn wikipedia_search_with_extracts_and_language_fallback() {
        let s = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/pt/w/api.php"))
            .and(query_param("list", "search"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"query":{"search":[]}}"#))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/en/w/api.php"))
            .and(query_param("list", "search"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"query":{"search":[{"title":"GeForce 50 series","snippet":"<span>RTX</span> 5090"}]}}"#,
            ))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/en/w/api.php"))
            .and(query_param("prop", "extracts"))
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
    }

    #[tokio::test]
    async fn brave_sends_the_key_and_reports_a_bad_one() {
        use wiremock::matchers::header;
        let s = MockServer::start().await;
        Mock::given(path("/res/v1/web/search"))
            .and(header("X-Subscription-Token", "k1"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"web":{"results":[{"title":"Dólar <strong>hoje</strong>","url":"https://example.org/usd","description":"R$ 5,40"},
                                        {"title":"local","url":"http://10.0.0.1/","description":"x"}]}}"#,
            ))
            .mount(&s)
            .await;
        let r = BraveProvider::new("k1")
            .with_base(s.uri())
            .search("dólar", 5)
            .await
            .unwrap();
        assert_eq!(r.len(), 1, "private result must be filtered");
        assert_eq!(r[0].title, "Dólar hoje");
        assert_eq!(r[0].source, "Brave Search");
        let e = BraveProvider::new("errada")
            .with_base(s.uri())
            .search("q", 5)
            .await;
        assert!(e.is_err());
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
}
