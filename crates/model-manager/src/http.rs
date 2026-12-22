//! Verified HTTP downloads: resume via `Range`, streaming sha256, atomic
//! rename. Used for runtime binaries and model weights.

use buro_runtime::{RuntimeError, RuntimeResult};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

pub use reqwest::Client;

/// Longest silence accepted from the server, before its answer and between
/// two blocks of the body. A server that keeps the connection open without
/// sending anything would otherwise hold the download (and the queue) forever.
const IDLE_TIMEOUT: Duration = Duration::from_secs(45);

/// Told `(checked, total)` while a partial file is hashed before resuming.
pub(crate) type CheckReport = Arc<dyn Fn(u64, u64) + Send + Sync>;

tokio::task_local! {
    /// Set by the download queue around a pull. Every installer calls
    /// [`download_file`] with its own byte counter, which cannot name the
    /// phase, so the check of the partial file is reported here.
    static ON_CHECK: CheckReport;
}

/// Runs `fut` (a pull) telling `report` about the check of partial files.
pub(crate) async fn with_check_report<F: Future>(report: CheckReport, fut: F) -> F::Output {
    ON_CHECK.scope(report, fut).await
}

fn report_check(checked: u64, total: u64) {
    // No queue around this download (an engine update): nobody to tell.
    let _ = ON_CHECK.try_with(|report| report(checked, total));
}

/// HTTP client for model and runtime downloads (no overall timeout: files
/// can be many gigabytes; connection setup is bounded).
pub fn default_client() -> Client {
    Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .user_agent(concat!("BURO-AI/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_default()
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

/// Hashes what is already on the disk (the partial file of a resumed
/// download, so the whole file is verified at the end). Tens of gigabytes take minutes: progress is reported
/// and a cancel is obeyed between blocks.
async fn hash_part(
    path: &Path,
    size: u64,
    hasher: &mut Sha256,
    cancel: &CancellationToken,
) -> RuntimeResult<u64> {
    use tokio::io::AsyncReadExt;
    let mut f = tokio::fs::File::open(path).await.map_err(io)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    report_check(0, size);
    loop {
        let n = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(RuntimeError::Cancelled),
            n = f.read(&mut buf) => n.map_err(io)?,
        };
        if n == 0 {
            return Ok(done);
        }
        hasher.update(&buf[..n]);
        done += n as u64;
        report_check(done, size);
    }
}

fn silent_server() -> RuntimeError {
    RuntimeError::Interrupted("o servidor parou de enviar dados".into())
}

fn io(e: std::io::Error) -> RuntimeError {
    RuntimeError::Remote(format!("erro de disco: {e}"))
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
/// arrive. HTTPS is required except for loopback (tests). A server that goes
/// silent is an interruption, which the queue retries.
pub async fn download_file(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    expected_sha256: Option<&str>,
    on_progress: &(dyn Fn(u64, u64) + Send + Sync),
    cancel: &CancellationToken,
) -> RuntimeResult<()> {
    download_with_idle(
        client,
        url,
        dest,
        expected_size,
        expected_sha256,
        on_progress,
        cancel,
        IDLE_TIMEOUT,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn download_with_idle(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    expected_sha256: Option<&str>,
    on_progress: &(dyn Fn(u64, u64) + Send + Sync),
    cancel: &CancellationToken,
    idle: Duration,
) -> RuntimeResult<()> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://127.0.0.1")) {
        return Err(RuntimeError::Remote(format!(
            "download sem HTTPS recusado: {url}"
        )));
    }
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(io)?;
    }
    let part = part_path(dest);

    // An engine comes in several archives and keeps the finished ones until
    // all are here: a drop in the second must not download the first again.
    if let (Some(size), Some(expected)) = (expected_size, expected_sha256) {
        let whole = tokio::fs::metadata(dest)
            .await
            .is_ok_and(|m| m.is_file() && m.len() == size);
        if whole {
            let mut hasher = Sha256::new();
            hash_part(dest, size, &mut hasher, cancel).await?;
            if hex(&hasher.finalize()).eq_ignore_ascii_case(expected) {
                on_progress(size, size);
                return Ok(());
            }
        }
    }

    let mut hasher = Sha256::new();
    let mut have = match tokio::fs::metadata(&part).await {
        // A full partial file with a known sum only missed its last step
        // (the computer went off while saving): checked, not downloaded again.
        Ok(m)
            if expected_size
                .is_none_or(|s| m.len() < s || (m.len() == s && expected_sha256.is_some())) =>
        {
            hash_part(&part, m.len(), &mut hasher, cancel).await?
        }
        Ok(_) => {
            // Larger than expected, or full with no sum to check: restart.
            if !crate::cleanup::remove_file_auto(&part, "partial download restarted") {
                return Err(RuntimeError::Interrupted(
                    "não foi possível recomeçar o download".into(),
                ));
            }
            0
        }
        Err(_) => 0,
    };

    if let (Some(size), Some(expected)) = (expected_size, expected_sha256) {
        if have == size && have > 0 {
            if !hex(&hasher.finalize()).eq_ignore_ascii_case(expected) {
                crate::cleanup::remove_file_auto(
                    &part,
                    "full partial download that failed its check",
                );
                return Err(RuntimeError::Interrupted(
                    "o arquivo parcial estava corrompido, recomeçando".into(),
                ));
            }
            // Told only now: a damaged file is not progress, and counting it
            // would hide the progress of the download that replaces it.
            on_progress(have, size);
            let file = tokio::fs::OpenOptions::new()
                .write(true)
                .open(&part)
                .await
                .map_err(io)?;
            return save(file, &part, dest).await;
        }
    }

    let mut req = client.get(url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(RuntimeError::Cancelled),
        r = tokio::time::timeout(idle, req.send()) => r.map_err(|_| silent_server())??,
    };
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(RuntimeError::ModelNotFound(url.to_string()));
    }
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        crate::cleanup::remove_file_auto(&part, "partial download that cannot resume");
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
            _ = cancel.cancelled() => {
                file.flush().await.map_err(io)?;
                return Err(RuntimeError::Cancelled);
            }
            n = tokio::time::timeout(idle, stream.next()) => n,
        };
        match next {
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
            Err(_) => {
                file.flush().await.map_err(io)?;
                return Err(silent_server());
            }
        }
    }
    file.flush().await.map_err(io)?;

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
            drop(file);
            crate::cleanup::remove_file_auto(&part, "download that failed its check");
            return Err(RuntimeError::Remote(format!(
                "falha na verificação de integridade (sha256 esperado {expected}, obtido {got})"
            )));
        }
    }
    save(file, &part, dest).await
}

/// Gives a verified download its final name. The bytes are forced to the
/// disk first: a file with that name is trusted by its size, so after a
/// power cut a damaged one would never be downloaded again.
async fn save(file: tokio::fs::File, part: &Path, dest: &Path) -> RuntimeResult<()> {
    file.sync_all().await.map_err(io)?;
    drop(file);
    tokio::fs::rename(part, dest).await.map_err(io)
}

#[cfg(test)]
pub(crate) mod tests {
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

    /// Serves `body` by hand: each connection sends its headers and the next
    /// `step` bytes from the requested offset, then either goes silent with
    /// the socket open or drops it. Returns the URL and the ranges asked.
    pub(crate) async fn flaky_server(
        body: Vec<u8>,
        step: usize,
        silent: bool,
    ) -> (String, Arc<std::sync::Mutex<Vec<u64>>>) {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/f.bin", listener.local_addr().unwrap());
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = asked.clone();
        tokio::spawn(async move {
            let mut open = Vec::new();
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(s.read_u8().await.unwrap());
                }
                let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
                let from: usize = head
                    .split_once("range: bytes=")
                    .and_then(|(_, r)| r.split('-').next())
                    .map_or(0, |n| n.parse().unwrap());
                log.lock().unwrap().push(from as u64);
                let status = if from > 0 {
                    "206 Partial Content"
                } else {
                    "200 OK"
                };
                let to = (from + step).min(body.len());
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\n\r\n",
                    body.len() - from
                );
                s.write_all(head.as_bytes()).await.unwrap();
                s.write_all(&body[from..to]).await.unwrap();
                s.flush().await.unwrap();
                if silent && to < body.len() {
                    open.push(s);
                }
            }
        });
        (url, asked)
    }

    #[tokio::test]
    async fn a_silent_server_times_out_and_the_next_try_resumes() {
        let full = b"0123456789".to_vec();
        let (url, asked) = flaky_server(full.clone(), 6, true).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        let sum = sha(&full);
        let (client, never) = (reqwest::Client::new(), CancellationToken::new());
        let get = || {
            tokio::time::timeout(
                Duration::from_secs(10),
                download_with_idle(
                    &client,
                    &url,
                    &dest,
                    Some(10),
                    Some(&sum),
                    &|_, _| {},
                    &never,
                    Duration::from_millis(200),
                ),
            )
        };
        let err = get().await.expect("hung on a silent server").unwrap_err();
        assert!(matches!(err, RuntimeError::Interrupted(_)), "{err:?}");
        assert_eq!(std::fs::read(part_path(&dest)).unwrap(), &full[..6]);
        get().await.unwrap().unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), full);
        assert_eq!(*asked.lock().unwrap(), vec![0, 6]);
    }

    #[tokio::test]
    async fn a_server_that_never_answers_times_out() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/f.bin", listener.local_addr().unwrap());
        let dir = tempfile::tempdir().unwrap();
        let err = tokio::time::timeout(
            Duration::from_secs(10),
            download_with_idle(
                &reqwest::Client::new(),
                &url,
                &dir.path().join("f.bin"),
                Some(10),
                None,
                &|_, _| {},
                &CancellationToken::new(),
                Duration::from_millis(200),
            ),
        )
        .await
        .expect("hung on a server that never answers")
        .unwrap_err();
        assert!(err.is_transient(), "{err:?}");
    }

    #[tokio::test]
    async fn cancel_while_checking_the_partial_file_is_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        let size = 64u64 << 20;
        std::fs::File::create(part_path(&dest))
            .unwrap()
            .set_len(size)
            .unwrap();
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        // Cancelled from inside the check, after its first block.
        let report: CheckReport = Arc::new(move |done, total| {
            log.lock().unwrap().push((done, total));
            if done > 0 {
                stop.cancel();
            }
        });
        let err = with_check_report(
            report,
            download_file(
                &reqwest::Client::new(),
                "http://127.0.0.1:9/f.bin",
                &dest,
                Some(size * 2),
                None,
                &|_, _| {},
                &cancel,
            ),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, RuntimeError::Cancelled), "{err:?}");
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0], (0, size));
        assert_eq!(seen.len(), 2, "kept hashing after the cancel");
        // Kept: the next try resumes from it.
        assert!(part_path(&dest).exists());
    }

    #[tokio::test]
    async fn a_full_partial_file_is_checked_instead_of_downloaded_again() {
        let full = b"0123456789".to_vec();
        let (url, asked) = flaky_server(full.clone(), 10, false).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        std::fs::write(part_path(&dest), &full).unwrap();
        get(&url, &dest, Some(10), Some(&sha(&full))).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), full);
        assert!(asked.lock().unwrap().is_empty());

        // A damaged one starts over on the next try, which is not a failure.
        std::fs::remove_file(&dest).unwrap();
        std::fs::write(part_path(&dest), b"012345678X").unwrap();
        let err = get(&url, &dest, Some(10), Some(&sha(&full)))
            .await
            .unwrap_err();
        assert!(err.is_transient(), "{err:?}");
        get(&url, &dest, Some(10), Some(&sha(&full))).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), full);
        assert_eq!(*asked.lock().unwrap(), vec![0]);
    }

    #[tokio::test]
    async fn a_finished_file_is_checked_and_kept() {
        let full = b"0123456789".to_vec();
        let (url, asked) = flaky_server(full.clone(), 10, false).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");
        std::fs::write(&dest, &full).unwrap();
        get(&url, &dest, Some(10), Some(&sha(&full))).await.unwrap();
        assert!(asked.lock().unwrap().is_empty());
        // Same size, wrong bytes: replaced.
        std::fs::write(&dest, b"012345678X").unwrap();
        get(&url, &dest, Some(10), Some(&sha(&full))).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), full);
        assert_eq!(*asked.lock().unwrap(), vec![0]);
    }

    #[tokio::test]
    async fn refuses_plain_http() {
        let err = get("http://example.com/x", Path::new("x"), None, None)
            .await
            .unwrap_err();
        assert!(matches!(err, RuntimeError::Remote(_)));
    }
}
