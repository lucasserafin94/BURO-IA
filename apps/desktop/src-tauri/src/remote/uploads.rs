//! Files arriving from phones in `UploadChunk`s.
//!
//! The relay loop only checks each chunk and queues it: one task per file
//! writes them in order, then converts and attaches it. A long voice message
//! never holds the answers and approval cards of the other phones.

use buro_remote_protocol as rp;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, watch};

/// Same limits as files picked on the computer.
const MAX_UPLOAD_BYTES: u64 = 50 * 1024 * 1024;
const MAX_UPLOADS_PER_PHONE: usize = 10;

const OUT_OF_ORDER: &str = "Envio fora de ordem. Envie o arquivo de novo.";
const NOT_WRITTEN: &str = "Não foi possível gravar o arquivo no computador.";
const LOST: &str = "Envio perdido.";

/// Attachment id of a finished upload, or why it failed.
type Outcome = Result<String, String>;

struct Block {
    bytes: Vec<u8>,
    last: bool,
}

struct Upload {
    path: PathBuf,
    total: u64,
    received: u64,
    /// To the task that writes the file. Dropping it before the last chunk
    /// abandons the upload, and the task deletes what it wrote.
    blocks: mpsc::UnboundedSender<Block>,
    /// The last chunk arrived; the file may still be being converted.
    complete: bool,
    outcome: watch::Receiver<Option<Outcome>>,
    /// Arrival order, so the limit drops the oldest upload.
    started: std::time::Instant,
}

/// One `UploadChunk`, already decoded from its envelope.
pub(super) struct Chunk<'a> {
    pub peer: &'a str,
    pub upload_id: &'a str,
    pub name: &'a str,
    pub total: u64,
    pub offset: u64,
    /// Base64 bytes.
    pub data: &'a str,
    pub last: bool,
}

/// A file whose bytes all arrived.
pub(super) struct Arrived(watch::Receiver<Option<Outcome>>);

impl Arrived {
    /// The attachment id, once the file is written, converted and attached.
    pub(super) async fn attached(mut self) -> Outcome {
        match self.0.wait_for(Option::is_some).await {
            Ok(done) => done.clone().unwrap_or_else(|| Err(LOST.into())),
            Err(_) => Err(LOST.into()),
        }
    }
}

/// Uploads by `peer/upload_id`.
#[derive(Default)]
pub(super) struct Uploads(Mutex<HashMap<String, Upload>>);

fn key(peer: &str, upload_id: &str) -> String {
    format!("{peer}/{upload_id}")
}

/// Upload to drop when a phone reaches the limit: the oldest unfinished one
/// (an abandoned send), else the oldest finished one. A HashMap has no
/// order, so without `started` the file just sent with the same message
/// could be dropped.
fn upload_to_evict(uploads: &HashMap<String, Upload>, peer: &str) -> Option<String> {
    let prefix = format!("{peer}/");
    uploads
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .min_by_key(|(_, u)| (u.complete, u.started))
        .map(|(k, _)| k.clone())
}

impl Uploads {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Upload>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Checks one chunk and queues it for writing under `dir`. `finish` turns
    /// the complete file into an attachment (on a blocking thread) and
    /// `failed` hears about an error found after this call returned. An
    /// error, here or there, ends the upload.
    pub(super) fn accept(
        self: &Arc<Self>,
        chunk: Chunk<'_>,
        dir: &Path,
        finish: impl FnOnce(&Path, &str) -> Outcome + Send + 'static,
        failed: impl FnOnce(String) + Send + 'static,
    ) -> Result<(), String> {
        let key = key(chunk.peer, chunk.upload_id);
        let res = self.queue(&key, &chunk, dir, finish, failed);
        if res.is_err() {
            self.lock().remove(&key);
        }
        res
    }

    fn queue(
        self: &Arc<Self>,
        key: &str,
        c: &Chunk<'_>,
        dir: &Path,
        finish: impl FnOnce(&Path, &str) -> Outcome + Send + 'static,
        failed: impl FnOnce(String) + Send + 'static,
    ) -> Result<(), String> {
        if c.total > MAX_UPLOAD_BYTES {
            return Err("Arquivo grande demais (máximo 50 MB).".into());
        }
        let bytes = buro_remote_crypto::unb64(c.data).map_err(|_| "Bloco inválido.".to_string())?;
        if bytes.len() > rp::ASSET_CHUNK_BYTES {
            return Err("Bloco grande demais.".into());
        }
        let mut uploads = self.lock();
        if !uploads.contains_key(key) {
            if c.offset != 0 {
                return Err(OUT_OF_ORDER.into());
            }
            let prefix = format!("{}/", c.peer);
            if uploads.keys().filter(|k| k.starts_with(&prefix)).count() >= MAX_UPLOADS_PER_PHONE {
                if let Some(k) = upload_to_evict(&uploads, c.peer) {
                    uploads.remove(&k);
                }
            }
            let name = crate::attachments::sanitize_name(c.name);
            let path = dir.join(format!("{}-{name}", uuid::Uuid::new_v4()));
            let (tx, rx) = mpsc::unbounded_channel();
            let (done, outcome) = watch::channel(None);
            uploads.insert(
                key.to_string(),
                Upload {
                    path: path.clone(),
                    total: c.total,
                    received: 0,
                    blocks: tx,
                    complete: false,
                    outcome,
                    started: std::time::Instant::now(),
                },
            );
            let this = self.clone();
            let key = key.to_string();
            tokio::spawn(async move {
                let Some(res) = receive(&path, &name, rx, finish).await else {
                    return;
                };
                if let Err(e) = &res {
                    this.forget_failed(&key, &path);
                    failed(e.clone());
                }
                let _ = done.send(Some(res));
            });
        }
        let Some(u) = uploads.get_mut(key) else {
            return Err(LOST.into());
        };
        let received = u.received + bytes.len() as u64;
        if u.complete || c.offset != u.received || received > u.total {
            return Err(OUT_OF_ORDER.into());
        }
        if c.last && received != u.total {
            return Err("O arquivo chegou incompleto.".into());
        }
        u.received = received;
        u.complete = c.last;
        let block = Block {
            bytes,
            last: c.last,
        };
        // The task ended: it could not write, and already said so.
        u.blocks.send(block).map_err(|_| NOT_WRITTEN.to_string())
    }

    /// Removes a failed upload, unless the phone already started it again
    /// with the same id.
    fn forget_failed(&self, key: &str, path: &Path) {
        let mut uploads = self.lock();
        if uploads.get(key).is_some_and(|u| u.path == path) {
            uploads.remove(key);
        }
    }

    /// The upload, when all its bytes arrived.
    pub(super) fn arrived(&self, peer: &str, upload_id: &str) -> Option<Arrived> {
        self.lock()
            .get(&key(peer, upload_id))
            .filter(|u| u.complete)
            .map(|u| Arrived(u.outcome.clone()))
    }

    /// Like [`Self::arrived`], freeing the phone's slot.
    pub(super) fn take(&self, peer: &str, upload_id: &str) -> Option<Arrived> {
        self.lock()
            .remove(&key(peer, upload_id))
            .filter(|u| u.complete)
            .map(|u| Arrived(u.outcome))
    }

    /// Frees the slots of files a message now owns.
    pub(super) fn release(&self, peer: &str, attachments: &[String]) {
        let prefix = format!("{peer}/");
        self.lock().retain(|k, u| {
            let owned = matches!(&*u.outcome.borrow(), Some(Ok(id)) if attachments.contains(id));
            !(k.starts_with(&prefix) && owned)
        });
    }
}

/// Writes the chunks in the order they were accepted and finishes the file.
/// `None` when the upload was abandoned.
async fn receive(
    path: &Path,
    name: &str,
    mut blocks: mpsc::UnboundedReceiver<Block>,
    finish: impl FnOnce(&Path, &str) -> Outcome + Send + 'static,
) -> Option<Outcome> {
    match write(path, &mut blocks).await {
        Ok(true) => {}
        Ok(false) => {
            let _ = tokio::fs::remove_file(path).await;
            return None;
        }
        Err(e) => {
            tracing::warn!(error = %e, "phone upload could not be written");
            let _ = tokio::fs::remove_file(path).await;
            return Some(Err(NOT_WRITTEN.into()));
        }
    }
    let (path, name) = (path.to_path_buf(), name.to_string());
    let done = tokio::task::spawn_blocking(move || {
        let res = finish(&path, &name);
        let _ = std::fs::remove_file(&path);
        res
    });
    Some(done.await.unwrap_or_else(|e| {
        tracing::warn!(error = %e, "phone upload could not be finished");
        Err("Não foi possível preparar o arquivo.".into())
    }))
}

/// True once the last chunk is on the disk; false when the upload was dropped.
async fn write(path: &Path, blocks: &mut mpsc::UnboundedReceiver<Block>) -> std::io::Result<bool> {
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let mut file = tokio::fs::File::create(path).await?;
    while let Some(b) = blocks.recv().await {
        file.write_all(&b.bytes).await?;
        if b.last {
            file.flush().await?;
            return Ok(true);
        }
    }
    file.flush().await?;
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn upload(complete: bool, started: Instant) -> Upload {
        Upload {
            path: PathBuf::from("x"),
            total: 1,
            received: u64::from(complete),
            blocks: mpsc::unbounded_channel().0,
            complete,
            outcome: watch::channel(None).1,
            started,
        }
    }

    #[test]
    fn evicts_oldest_unfinished_upload_then_oldest() {
        let t = Instant::now();
        let at = |s| t + Duration::from_secs(s);
        let mut m = HashMap::new();
        for i in 0..9u64 {
            m.insert(format!("p/done-{i}"), upload(true, at(i + 10)));
        }
        m.insert("p/abandoned".into(), upload(false, at(5)));
        m.insert("other/old".into(), upload(false, at(0)));
        assert_eq!(upload_to_evict(&m, "p").as_deref(), Some("p/abandoned"));
        m.remove("p/abandoned");
        assert_eq!(upload_to_evict(&m, "p").as_deref(), Some("p/done-0"));
        assert_eq!(upload_to_evict(&m, "nobody"), None);
    }

    /// Sends one chunk of a 6-byte file; the "attachment id" is its content.
    fn send(
        up: &Arc<Uploads>,
        dir: &Path,
        id: &str,
        offset: u64,
        data: &str,
        last: bool,
    ) -> Result<(), String> {
        up.accept(
            Chunk {
                peer: "p",
                upload_id: id,
                name: "nota.txt",
                total: 6,
                offset,
                data: &buro_remote_crypto::b64(data.as_bytes()),
                last,
            },
            dir,
            |path, name| {
                assert_eq!(name, "nota.txt");
                std::fs::read_to_string(path).map_err(|e| e.to_string())
            },
            |_| {},
        )
    }

    fn files(dir: &Path) -> usize {
        std::fs::read_dir(dir).map_or(0, |d| d.count())
    }

    async fn until(what: &str, ok: impl Fn() -> bool) {
        for _ in 0..500 {
            if ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what}");
    }

    #[tokio::test]
    async fn chunks_are_written_in_order_and_the_slot_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let up = Arc::new(Uploads::default());
        send(&up, dir.path(), "a", 0, "ab", false).unwrap();
        send(&up, dir.path(), "a", 2, "cd", false).unwrap();
        assert!(up.arrived("p", "a").is_none(), "not complete yet");
        send(&up, dir.path(), "a", 4, "ef", true).unwrap();
        assert!(up.arrived("other", "a").is_none());
        let got = up.arrived("p", "a").unwrap().attached().await;
        assert_eq!(got.as_deref(), Ok("abcdef"));
        assert_eq!(files(dir.path()), 0, "the temporary file stays");
        up.release("p", &["someone else's".into()]);
        assert!(up.arrived("p", "a").is_some());
        up.release("p", &["abcdef".into()]);
        assert!(up.take("p", "a").is_none());
    }

    #[tokio::test]
    async fn out_of_order_and_incomplete_uploads_are_refused_and_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let up = Arc::new(Uploads::default());
        // The first chunk was lost.
        assert_eq!(
            send(&up, dir.path(), "a", 2, "cd", false).unwrap_err(),
            OUT_OF_ORDER
        );
        // A gap in the middle ends the upload, whatever comes next.
        send(&up, dir.path(), "b", 0, "ab", false).unwrap();
        assert_eq!(
            send(&up, dir.path(), "b", 4, "ef", true).unwrap_err(),
            OUT_OF_ORDER
        );
        assert_eq!(
            send(&up, dir.path(), "b", 2, "cd", false).unwrap_err(),
            OUT_OF_ORDER
        );
        // More or fewer bytes than announced.
        assert!(send(&up, dir.path(), "c", 0, "abcdefg", true).is_err());
        assert!(send(&up, dir.path(), "d", 0, "abc", true).is_err());
        // Nothing after the last one.
        send(&up, dir.path(), "e", 0, "abcdef", true).unwrap();
        assert!(send(&up, dir.path(), "e", 6, "", true).is_err());
        assert!(up.lock().is_empty());
        until("temporary files left behind", || files(dir.path()) == 0).await;
    }

    #[tokio::test]
    async fn a_failed_conversion_is_told_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let up = Arc::new(Uploads::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        up.accept(
            Chunk {
                peer: "p",
                upload_id: "a",
                name: "voz.m4a",
                total: 1,
                offset: 0,
                data: &buro_remote_crypto::b64(b"x"),
                last: true,
            },
            dir.path(),
            |_, _| Err("Formato de áudio não reconhecido.".into()),
            move |e| {
                let _ = tx.send(e);
            },
        )
        .unwrap();
        let arrived = up.arrived("p", "a").unwrap();
        assert_eq!(
            rx.recv().await.unwrap(),
            "Formato de áudio não reconhecido."
        );
        assert!(arrived.attached().await.is_err());
        assert!(up.arrived("p", "a").is_none());
    }
}
