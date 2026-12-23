//! Who may use the API: this computer's own programs (and the local network
//! when it is on), never a web page, and with the key when one is required.

use crate::error::ApiError;
use crate::{Config, Shared};
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use std::net::{IpAddr, Ipv4Addr};

/// Private (RFC 1918) and link-local IPv4: addresses only a local network
/// reaches.
pub(crate) fn is_lan_ipv4(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

/// The name part of a `Host` (or origin authority), without the port.
pub(crate) fn host_name(host: &str) -> String {
    let h = host.trim().to_ascii_lowercase();
    if let Some(rest) = h.strip_prefix('[') {
        rest.split(']').next().unwrap_or("").to_string()
    } else if h.matches(':').count() > 1 {
        // A bare IPv6 address, no port.
        h
    } else {
        h.rsplit_once(':').map_or(h.clone(), |(n, _)| n.to_string())
    }
}

pub(crate) fn is_local_host(host: &str) -> bool {
    matches!(host_name(host).as_str(), "localhost" | "127.0.0.1" | "::1")
}

/// `Host` values a request may carry. Wider than [`is_local_host`]:
/// containers reach the PC as `host.docker.internal` (Open WebUI in
/// Docker). `.internal` and `.localhost` names cannot be registered on the
/// internet, so DNS rebinding cannot use them. Origins stay strict.
pub(crate) fn host_allowed(host: &str) -> bool {
    if is_local_host(host) {
        return true;
    }
    let name = host_name(host);
    if name.ends_with(".localhost") || name.ends_with(".internal") {
        return true;
    }
    match name.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        Err(_) => false,
    }
}

/// `Host` values the LAN option adds: a private or link-local IPv4 literal,
/// or one of this computer's names. DNS rebinding needs a name the attacker
/// controls, and neither of these is one.
pub(crate) fn lan_host_allowed(host: &str, names: &[String]) -> bool {
    let name = host_name(host);
    match name.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => is_lan_ipv4(ip),
        Ok(IpAddr::V6(ip)) => ip.to_ipv4_mapped().is_some_and(is_lan_ipv4),
        Err(_) => !name.is_empty() && names.iter().any(|n| n.eq_ignore_ascii_case(&name)),
    }
}

/// Origins that are not web sites: local pages and desktop/editor apps.
pub(crate) fn origin_allowed(origin: &str) -> bool {
    let o = origin.trim().to_ascii_lowercase();
    let Some((scheme, rest)) = o.split_once("://") else {
        // "null" (sandboxed frames, file pages) could be any web page.
        return false;
    };
    if matches!(
        scheme,
        "app" | "tauri" | "file" | "vscode-webview" | "vscode-file"
    ) {
        return true;
    }
    matches!(scheme, "http" | "https") && is_local_host(rest.split('/').next().unwrap_or(""))
}

/// Host and Origin only: what a CORS preflight, which never carries the
/// key, must pass.
pub(crate) fn check_place(headers: &HeaderMap, cfg: &Config) -> Result<(), (StatusCode, String)> {
    let text = |h: header::HeaderName| headers.get(h).and_then(|v| v.to_str().ok());
    if let Some(host) = text(header::HOST) {
        let lan = cfg.lan && lan_host_allowed(host, &cfg.host_names);
        if !host_allowed(host) && !lan {
            return Err((StatusCode::FORBIDDEN, "endereço não local recusado".into()));
        }
    }
    if let Some(origin) = text(header::ORIGIN) {
        if !origin_allowed(origin) {
            return Err((
                StatusCode::FORBIDDEN,
                "páginas da web não podem usar os modelos do BURO".into(),
            ));
        }
    }
    Ok(())
}

pub(crate) fn check(headers: &HeaderMap, cfg: &Config) -> Result<(), ApiError> {
    check_place(headers, cfg)?;
    let text = |h: &str| headers.get(h).and_then(|v| v.to_str().ok());
    if let Some(key) = &cfg.api_key {
        // OpenAI and Ollama clients send a bearer token; Anthropic's send
        // `x-api-key`.
        let sent = text("authorization")
            .and_then(|a| a.strip_prefix("Bearer "))
            .or_else(|| text("x-api-key"))
            .unwrap_or("");
        if !constant_eq(sent.as_bytes(), key.as_bytes()) {
            return Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "chave da API do BURO ausente ou errada",
            ));
        }
    }
    Ok(())
}

/// Headers a preflight may ask for when it does not list its own: the
/// OpenAI JS SDK sends `X-Stainless-*` from the browser.
pub(crate) const CORS_HEADERS: &str =
    "authorization, content-type, accept, user-agent, x-requested-with, \
x-stainless-lang, x-stainless-package-version, x-stainless-os, x-stainless-arch, \
x-stainless-runtime, x-stainless-runtime-version, x-stainless-retry-count, \
x-stainless-timeout, x-stainless-async, x-api-key, anthropic-version, anthropic-beta, \
anthropic-dangerous-direct-browser-access";

/// CORS for the origins [`origin_allowed`] lets in (Obsidian, Tauri and
/// VS Code webviews, local pages): without it their browsers drop every
/// answer, and the `OPTIONS` preflight would get 405 from the routes.
/// Refused origins never get CORS headers.
pub(crate) async fn cors(
    State(ctx): Shared,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .filter(|o| o.to_str().is_ok_and(origin_allowed))
        .cloned();
    let mut resp = if req.method() == axum::http::Method::OPTIONS {
        match check_place(req.headers(), &ctx.cfg) {
            Err((s, m)) => return (s, m).into_response(),
            Ok(()) => {
                let asked = req
                    .headers()
                    .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
                    .cloned()
                    .unwrap_or(HeaderValue::from_static(CORS_HEADERS));
                let mut r = StatusCode::NO_CONTENT.into_response();
                let h = r.headers_mut();
                h.insert(
                    header::ACCESS_CONTROL_ALLOW_METHODS,
                    HeaderValue::from_static("GET, HEAD, POST, DELETE, OPTIONS"),
                );
                h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, asked);
                h.insert(
                    header::ACCESS_CONTROL_MAX_AGE,
                    HeaderValue::from_static("600"),
                );
                r
            }
        }
    } else {
        next.run(req).await
    };
    if let Some(o) = origin {
        let h = resp.headers_mut();
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, o);
        h.append(header::VARY, HeaderValue::from_static("origin"));
    }
    resp
}

pub(crate) fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_hosts_and_non_web_origins_pass() {
        for h in [
            "localhost:11434",
            "127.0.0.1:11434",
            "[::1]:11434",
            "LOCALHOST",
            "127.0.0.1",
        ] {
            assert!(is_local_host(h), "{h}");
        }
        for h in [
            "evil.com",
            "127.0.0.1.evil.com:11434",
            "192.168.0.5:11434",
            "[::2]:1",
        ] {
            assert!(!is_local_host(h), "{h}");
        }
        for o in [
            "http://localhost:3000",
            "https://127.0.0.1",
            "vscode-webview://abc",
            "app://obsidian.md",
            "tauri://localhost",
        ] {
            assert!(origin_allowed(o), "{o}");
        }
        for o in [
            "https://evil.com",
            "null",
            "http://localhost.evil.com",
            "chrome-extension://x",
        ] {
            assert!(!origin_allowed(o), "{o}");
        }
    }

    #[test]
    fn containers_and_loopback_names_pass_the_host_check_only() {
        for h in [
            "host.docker.internal:11434",
            "gateway.docker.internal",
            "buro.localhost:11434",
            "127.0.0.2:11434",
            "[::ffff:127.0.0.1]:11434",
            "::1",
            "localhost:11434",
        ] {
            assert!(host_allowed(h), "{h}");
        }
        for h in [
            "evil.com",
            "127.0.0.1.evil.com:11434",
            "internal.evil.com",
            "localhost.evil.com",
            "192.168.0.5:11434",
            "[::2]:1",
        ] {
            assert!(!host_allowed(h), "{h}");
        }
        // A web page cannot pass as one of those names.
        for o in ["http://host.docker.internal", "http://x.localhost:3000"] {
            assert!(!origin_allowed(o), "{o}");
        }
    }

    #[test]
    fn lan_mode_adds_private_addresses_and_own_names_only() {
        let names = vec!["meu-pc".to_string(), "meu-pc.local".to_string()];
        for h in [
            "192.168.0.5:11434",
            "10.1.2.3",
            "172.20.0.9:8080",
            "169.254.10.1:11434",
            "MEU-PC:11434",
            "meu-pc.local",
            "[::ffff:192.168.0.5]:11434",
        ] {
            assert!(lan_host_allowed(h, &names), "{h}");
        }
        for h in [
            "8.8.8.8:11434",
            "172.32.0.1",
            "evil.com",
            "meu-pc.evil.com",
            "192.168.0.5.evil.com",
            "[fe80::1]:11434",
            "",
        ] {
            assert!(!lan_host_allowed(h, &names), "{h}");
        }
        let headers = |host: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, HeaderValue::from_str(host).unwrap());
            h
        };
        let off = Config::default();
        assert!(check_place(&headers("192.168.0.5:11434"), &off).is_err());
        let on = Config {
            api_key: Some("k".into()),
            lan: true,
            host_names: names,
            ..Config::default()
        };
        assert!(check_place(&headers("192.168.0.5:11434"), &on).is_ok());
        assert!(check_place(&headers("evil.com"), &on).is_err());
        // Web pages stay out, even from the local network.
        let mut h = headers("192.168.0.5:11434");
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://192.168.0.7"),
        );
        assert!(check_place(&h, &on).is_err());
    }

    #[test]
    fn key_comparison() {
        assert!(constant_eq(b"abc", b"abc"));
        assert!(!constant_eq(b"abc", b"abd"));
        assert!(!constant_eq(b"abc", b"ab"));
    }
}
