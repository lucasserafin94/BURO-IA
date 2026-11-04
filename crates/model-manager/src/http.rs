//! Verified HTTP downloads: resume via `Range`, streaming sha256, atomic
//! rename. Used for runtime binaries and model weights.

use buro_runtime::{RuntimeError, RuntimeResult};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::path::Path;
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

pub use reqwest::Client;

/// How long to wait for the TCP connection.
pub const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// How long a download may go without receiving a byte before it is treated
/// as stalled. There is no overall timeout: files can be many gigabytes.
pub const READ_STALL: std::time::Duration = std::time::Duration::from_secs(30);

/// HTTP client for model and runtime downloads.
pub fn default_client() -> Client {
    Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_STALL)
        .user_agent(concat!("BURO-AI/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_default()
}

/// Parses `raw` and accepts it only when `allow` accepts the URL.
///
/// The predicate sees the parsed URL, so a host check is exact
/// (`example.com` does not match `example.com.evil.com`) and includes the
/// port when the caller compares one.
pub fn url_if_origin(raw: &str, allow: impl Fn(&reqwest::Url) -> bool) -> bool {
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    url.host().is_some() && allow(&url)
}

/// Parsed host, compared case-insensitively. Not a string prefix.
pub fn host_is(url: &reqwest::Url, expected: &str) -> bool {
    url.host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case(expected))
}

pub fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

/// Hashes an existing file (used to continue verifying a resumed download).
async fn hash_file(path: &Path, hasher: &mut Sha256) -> std::io::Result<u64> {
    use tokio::io::AsyncReadExt;
    let mut f = tokio::fs::File::open(path).await?;
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            return Ok(total);
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
}

fn io(e: std::io::Error) -> RuntimeError {
    RuntimeError::Remote(format!("erro de disco: {e}"))
}

/// HTTPS to any host, or plain HTTP only to the loopback address itself.
fn download_url_allowed(url: &str) -> bool {
    url_if_origin(url, |u| match u.scheme() {
        "https" => true,
        "http" => host_is(u, "127.0.0.1"),
        _ => false,
    })
}

fn part_path(dest: &Path) -> std::path::PathBuf {
    let mut name = dest
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".part");
    dest.with_file_name(name)
}

/// Downloads `url` to `dest`, verifying size and sha256 when given.
///
/// A `<dest>.part` file is kept on interruption so the next attempt resumes
/// with an HTTP range request. `on_progress(done, total)` is called as bytes
/// arrive. HTTPS is required except for loopback (tests).
pub async fn download_file(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    expected_sha256: Option<&str>,
    on_progress: &(dyn Fn(u64, u64) + Send + Sync),
    cancel: &CancellationToken,
) -> RuntimeResult<()> {
    download_file_inner(
        client,
        url,
        dest,
        expected_size,
        expected_sha256,
        on_progress,
        cancel,
        READ_STALL,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn download_file_inner(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    expected_sha256: Option<&str>,
    on_progress: &(dyn Fn(u64, u64) + Send + Sync),
    cancel: &CancellationToken,
    stall: std::time::Duration,
) -> RuntimeResult<()> {
    if !download_url_allowed(url) {
        return Err(RuntimeError::Remote(format!(
            "download sem HTTPS recusado: {url}"
        )));
    }
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(io)?;
    }
    let part = part_path(dest);

    let mut hasher = Sha256::new();
    let mut have = match tokio::fs::metadata(&part).await {
        Ok(m) if expected_size.is_none_or(|s| m.len() < s) => {
            hash_file(&part, &mut hasher).await.map_err(io)?
        }
        Ok(_) => {
            // Same size or larger than expected but never verified: restart.
            tokio::fs::remove_file(&part).await.map_err(io)?;
            0
        }
        Err(_) => 0,
    };

    let mut req = client.get(url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(RuntimeError::Cancelled),
        r = tokio::time::timeout(stall, req.send()) => r,
    };
    let resp = match resp {
        Ok(Ok(resp)) => resp,
        Ok(Err(err)) => return Err(err.into()),
        Err(_) => {
            return Err(RuntimeError::Interrupted(
                "download parado: nenhum dado recebido".into(),
            ));
        }
    };
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(RuntimeError::ModelNotFound(url.to_string()));
    }
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(RuntimeError::Interrupted(
            "retomada inválida, reiniciando".into(),
        ));
    }
    let resp = resp.error_for_status()?;
    let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT;
    if have > 0 && !resumed {
        // Server ignored the range: restart from zero.
        have = 0;
        hasher = Sha256::new();
    }
    let total = expected_size
        .or_else(|| resp.content_length().map(|l| l + have))
        .unwrap_or(0);

    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed)
        .truncate(!resumed)
        .open(&part)
        .await
        .map_err(io)?;
    on_progress(have, total);

    let mut stream = resp.bytes_stream();
    loop {
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                file.flush().await.map_err(io)?;
                return Err(RuntimeError::Cancelled);
            }
            n = tokio::time::timeout(stall, stream.next()) => n,
        };
        match next {
            Err(_) => {
                file.flush().await.map_err(io)?;
                return Err(RuntimeError::Interrupted(
                    "download parado: nenhum dado recebido".into(),
                ));
            }
            Ok(Some(Ok(chunk))) => {
                hasher.update(&chunk);
                file.write_all(&chunk).await.map_err(io)?;
                have += chunk.len() as u64;
                on_progress(have, total);
            }
            Ok(Some(Err(e))) => {
                file.flush().await.map_err(io)?;
                return Err(RuntimeError::Interrupted(e.to_string()));
            }
            Ok(None) => break,
        }
    }
    file.flush().await.map_err(io)?;
    drop(file);

    if let Some(size) = expected_size {
        if have != size {
            return Err(RuntimeError::Interrupted(format!(
                "tamanho incompleto: {have} de {size} bytes"
            )));
        }
    }
    if let Some(expected) = expected_sha256 {
        let got = hex(&hasher.finalize());
        if !got.eq_ignore_ascii_case(expected) {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(RuntimeError::Remote(format!(
                "falha na verificação de integridade (sha256 esperado {expected}, obtido {got})"
            )));
        }
    }
    tokio::fs::rename(&part, dest).await.map_err(io)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn sha(data: &[u8]) -> String {
        hex(&Sha256::digest(data))
    }

    async fn get(
        url: &str,
        dest: &Path,
        size: Option<u64>,
        sum: Option<&str>,
    ) -> RuntimeResult<()> {
        download_file(
            &reqwest::Client::new(),
            url,
            dest,
            size,
            sum,
            &|_, _| {},
            &CancellationToken::new(),
        )
        .await
    }

    #[tokio::test]
    async fn downloads_and_verifies() {
        let s = MockServer::start().await;
        let body = b"hello buro".to_vec();
        Mock::given(method("GET"))
            .and(path("/f.bin"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
            .mount(&s)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        get(
            &format!("{}/f.bin", s.uri()),
            &dest,
            Some(body.len() as u64),
            Some(&sha(&body)),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
    }

    #[tokio::test]
    async fn rejects_bad_checksum_and_removes_partial() {
        let s = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"tampered".to_vec()))
            .mount(&s)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        let err = get(
            &format!("{}/f.bin", s.uri()),
            &dest,
            None,
            Some(&sha(b"original")),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, RuntimeError::Remote(ref m) if m.contains("integridade")));
        assert!(!dest.exists());
        assert!(!dir.path().join("f.bin.part").exists());
    }

    #[tokio::test]
    async fn resumes_with_range() {
        let s = MockServer::start().await;
        let full = b"0123456789".to_vec();
        Mock::given(method("GET"))
            .and(header("range", "bytes=4-"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(full[4..].to_vec()))
            .mount(&s)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        std::fs::write(dir.path().join("f.bin.part"), &full[..4]).unwrap();
        get(
            &format!("{}/f.bin", s.uri()),
            &dest,
            Some(10),
            Some(&sha(&full)),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), full);
    }

    #[tokio::test]
    async fn incomplete_transfer_is_transient() {
        let s = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"0123".to_vec()))
            .mount(&s)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let err = get(
            &format!("{}/f.bin", s.uri()),
            &dir.path().join("f.bin"),
            Some(10),
            None,
        )
        .await
        .unwrap_err();
        assert!(err.is_transient());
    }

    #[tokio::test]
    async fn refuses_plain_http() {
        let err = get("http://example.com/x", Path::new("x"), None, None)
            .await
            .unwrap_err();
        assert!(matches!(err, RuntimeError::Remote(_)));
    }

    #[test]
    fn origin_allowlist_compares_parsed_host_and_port() {
        let pinned = |raw: &str| {
            url_if_origin(raw, |u| {
                u.scheme() == "https"
                    && host_is(u, "example.com")
                    && u.port_or_known_default() == Some(443)
            })
        };
        assert!(pinned("https://example.com/models.json"));
        assert!(pinned("https://EXAMPLE.COM/a"));
        assert!(!pinned("https://example.com.evil.com/"));
        assert!(!pinned("https://example.com.evil.com:443/"));
        assert!(!pinned("https://evil.com/example.com"));
        assert!(!pinned("https://example.com:8443/a"));
        assert!(!pinned("https://example.com@evil.com/"));
        assert!(!pinned("not a url"));

        assert!(download_url_allowed("https://example.com/w.bin"));
        assert!(download_url_allowed("http://127.0.0.1:9/f.bin"));
        assert!(!download_url_allowed("http://127.0.0.1.evil.com/f.bin"));
        assert!(!download_url_allowed("http://localhost/f.bin"));
        assert!(!download_url_allowed("http://example.com/f.bin"));
        assert!(!download_url_allowed("file:///etc/passwd"));
    }

    #[tokio::test]
    async fn stall_keeps_the_partial_for_resume() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf);
            sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\nConnection: close\r\n\r\n")
                .unwrap();
            sock.write_all(b"0123").unwrap();
            sock.flush().unwrap();
            std::thread::sleep(std::time::Duration::from_secs(5));
        });
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        let err = download_file_inner(
            &reqwest::Client::new(),
            &format!("http://{addr}/f.bin"),
            &dest,
            Some(20),
            None,
            &|_, _| {},
            &CancellationToken::new(),
            std::time::Duration::from_millis(500),
        )
        .await
        .unwrap_err();
        assert!(err.is_transient(), "{err}");
        assert_eq!(
            std::fs::read(dir.path().join("f.bin.part")).unwrap(),
            b"0123"
        );
        assert!(!dest.exists());
    }
}
