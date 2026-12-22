//! Reading files: `fs_read`.

use crate::tools::{arg, spec, truncate, Intent, Tool, ToolContext, ToolOutput, MAX_READ_CHARS};
use async_trait::async_trait;
use buro_permissions::Permission;
use buro_runtime::ToolSpec;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub struct FsRead;
#[async_trait]
impl Tool for FsRead {
    fn name(&self) -> &str {
        "fs_read"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "fs_read",
            "Lê um arquivo: texto e código (txt, md, csv, json…) ou documentos PDF, Word \
             (.docx), Excel (.xlsx), PowerPoint (.pptx) e OpenDocument (.odt, .ods, .odp).",
            json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        )
    }
    /// A document's text was written by whoever made the file: it is
    /// wrapped and checked like a web page.
    fn untrusted_origin(&self, args: &Value) -> Option<String> {
        let p = Path::new(args.get("path").and_then(Value::as_str)?);
        crate::documents::is_document(p).then(|| {
            format!(
                "documento {}",
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            )
        })
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let p = ctx
            .readable(arg(args, "path")?)
            .map_err(|e| e.to_string())?;
        if p.is_dir() {
            return Err(format!(
                "{} é uma pasta, não um arquivo; use fs_list para ver o conteúdo",
                p.display()
            ));
        }
        Ok(Intent {
            permission: Permission::FilesystemRead,
            target: p.display().to_string(),
            summary: format!("Lendo {}", p.display()),
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, cancel: &CancellationToken) -> ToolOutput {
        let raw = arg(args, "path").unwrap_or("");
        let Ok(p) = ctx.readable(raw) else {
            return ToolOutput::err("caminho inválido");
        };
        if p.is_dir() {
            return ToolOutput::err(format!(
                "{} é uma pasta, não um arquivo; use fs_list para ver o conteúdo",
                p.display()
            ));
        }
        // Whether the text is wrapped as untrusted is decided from the path
        // as written (`untrusted_origin`); a link or a spelling Windows
        // ignores ("a.pdf.") must not read a document unwrapped.
        if crate::documents::is_document(&p) != crate::documents::is_document(Path::new(raw)) {
            return ToolOutput::err(format!(
                "o caminho indicado leva a {}; para ler esse arquivo, use esse caminho",
                p.display()
            ));
        }
        if crate::documents::is_legacy_office(&p) {
            return ToolOutput::err(
                "o arquivo está no formato antigo do Office (.doc, .xls ou .ppt), que o BURO não \
                 lê; peça ao usuário para salvá-lo como .docx, .xlsx ou .pptx",
            );
        }
        if crate::documents::is_document(&p) {
            let Some(reader) = crate::documents::reader() else {
                return ToolOutput::err(
                    "ler este tipo de documento ainda não está disponível aqui",
                );
            };
            return read_document(reader, &p, DOCUMENT_TIMEOUT, cancel).await;
        }
        match tokio::fs::read(&p).await {
            Ok(bytes) if bytes.iter().take(4096).any(|b| *b == 0) => {
                ToolOutput::err("o arquivo é binário")
            }
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                ToolOutput::ok(
                    format!("Leu {}", p.display()),
                    truncate(text, MAX_READ_CHARS),
                )
            }
            Err(e) => ToolOutput::err(format!("não foi possível ler {}: {e}", p.display())),
        }
    }
}

/// Longest a document's text extraction may take: a pathological PDF must
/// not hold the turn (the blocking thread is abandoned, the turn goes on).
pub const DOCUMENT_TIMEOUT: Duration = Duration::from_secs(30);

/// Text of a PDF or Office document, through the reader the app
/// registered. Gives up after `timeout` or when the turn is cancelled.
pub(crate) async fn read_document(
    reader: Arc<dyn crate::documents::DocumentReader>,
    p: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
) -> ToolOutput {
    match tokio::fs::metadata(p).await {
        Ok(m) if m.len() > crate::documents::MAX_DOCUMENT_BYTES => {
            return ToolOutput::err(format!(
                "o documento é grande demais (máximo {} MB)",
                crate::documents::MAX_DOCUMENT_BYTES / (1024 * 1024)
            ))
        }
        Ok(_) => {}
        Err(e) => return ToolOutput::err(format!("não foi possível ler {}: {e}", p.display())),
    }
    let path = p.to_path_buf();
    let task = tokio::task::spawn_blocking(move || reader.read(&path, MAX_READ_CHARS));
    let read = tokio::select! {
        r = tokio::time::timeout(timeout, task) => match r {
            Ok(Ok(read)) => read,
            Ok(Err(_)) => Err("a leitura do documento falhou".into()),
            Err(_) => Err(format!(
                "a leitura passou de {} segundos e foi abandonada (o documento pode ser \
                 complexo demais)",
                timeout.as_secs()
            )),
        },
        () = cancel.cancelled() => return ToolOutput::err("leitura cancelada"),
    };
    match read {
        Ok(doc) => {
            let cut = doc.truncated || doc.text.chars().count() > MAX_READ_CHARS;
            let mut text: String = doc.text.chars().take(MAX_READ_CHARS).collect();
            if text.trim().is_empty() {
                text =
                    "o documento não tem texto (pode ser só imagem, como um PDF escaneado)".into();
            } else if cut {
                text.push_str("\n[… documento truncado]");
            }
            ToolOutput::ok(format!("Leu {}", p.display()), text)
        }
        Err(e) => ToolOutput::err(format!("não foi possível ler {}: {e}", p.display())),
    }
}
