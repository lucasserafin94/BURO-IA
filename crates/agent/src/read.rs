//! Reading files: `fs_read`, a page of numbered lines at a time.

use crate::documents::DocumentText;
use crate::history::TurnFiles;
use crate::text::decode;
use crate::tools::{arg, int_arg, spec, Intent, Tool, ToolContext, ToolOutput};
use async_trait::async_trait;
use buro_permissions::Permission;
use buro_runtime::ToolSpec;
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Lines of a page when the model does not say, and the most it may ask.
const PAGE_LINES: usize = 250;
const MAX_PAGE_LINES: usize = 2_000;
/// Characters of a page: with the default number of lines, and when the
/// model asks for more of them.
const PAGE_CHARS: usize = 20_000;
const MAX_PAGE_CHARS: usize = 40_000;
/// Most read of one text file; the rest is reported as not read.
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Most text taken from a document, kept for its next pages.
const MAX_DOCUMENT_CHARS: usize = 1_000_000;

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
             (.docx), Excel (.xlsx), PowerPoint (.pptx) e OpenDocument (.odt, .ods, .odp). Devolve \
             até 250 linhas por vez, cada uma com o número dela e uma tabulação antes (o número \
             não faz parte do texto do arquivo); a primeira linha diz o total e como continuar. \
             Para ir direto a um ponto, use start_line.",
            json!({"type":"object","properties":{
                "path":{"type":"string"},
                "start_line":{"type":"integer","description":"Primeira linha a ler (padrão: 1)"},
                "max_lines":{"type":"integer","description":"Quantas linhas ler (padrão: 250; máximo: 2000)"}
            },"required":["path"]}),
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
            return read_document(
                reader,
                &p,
                Pages::of(args).within(ctx.files.page_limit()),
                &ctx.files,
                DOCUMENT_TIMEOUT,
                cancel,
            )
            .await;
        }
        let path = p.clone();
        let read = tokio::task::spawn_blocking(move || read_start(&path, MAX_FILE_BYTES))
            .await
            .unwrap_or_else(|_| Err(std::io::Error::other("a leitura falhou")));
        let (bytes, cut) = match read {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(format!("não foi possível ler {}: {e}", p.display())),
        };
        let Some(text) = decode(&bytes) else {
            return ToolOutput::err("o arquivo é binário");
        };
        if !cut {
            ctx.files.saw(&p, &bytes);
        }
        Pages::of(args)
            .within(ctx.files.page_limit())
            .output(&p, &text.text, cut)
    }
}

/// The first `max` bytes of a file, whole lines when it is larger, and
/// whether there was more.
fn read_start(path: &Path, max: u64) -> std::io::Result<(Vec<u8>, bool)> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    let cut = bytes.len() as u64 > max;
    if cut {
        bytes.pop();
        if let Some(end) = bytes.iter().rposition(|b| *b == b'\n') {
            bytes.truncate(end + 1);
        }
    }
    Ok((bytes, cut))
}

/// Which lines a call asks for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pages {
    start: usize,
    lines: usize,
    chars: usize,
}

impl Pages {
    pub(crate) fn of(args: &Value) -> Self {
        let lines = int_arg(args, &["max_lines", "limit"]).filter(|n| *n > 0);
        Self {
            start: int_arg(args, &["start_line", "offset"]).unwrap_or(1).max(1),
            lines: lines.unwrap_or(PAGE_LINES).min(MAX_PAGE_LINES),
            chars: if lines.is_some() {
                MAX_PAGE_CHARS
            } else {
                PAGE_CHARS
            },
        }
    }

    /// The same page, shorter when the model's window has no room for it: cut
    /// later, it would lose lines that its first line says are there.
    fn within(self, limit: Option<usize>) -> Self {
        Self {
            chars: limit.map_or(self.chars, |l| self.chars.min(l)),
            ..self
        }
    }

    /// The page of `text`, after a line saying which it is, of how many
    /// lines, and how to go on. `cut`: the file has more than `text`.
    fn output(self, p: &Path, text: &str, cut: bool) -> ToolOutput {
        let total = text.lines().count();
        let total_shown = format!("{}{}", if cut { "mais de " } else { "" }, thousands(total));
        if total == 0 {
            return ToolOutput::ok(format!("Leu {}", p.display()), "o arquivo está vazio");
        }
        if self.start > total {
            return ToolOutput::err(format!(
                "start_line={} passa do fim: o arquivo tem {total_shown} linha(s)",
                self.start
            ));
        }
        let mut body = String::new();
        let mut used = 0;
        let mut last = self.start - 1;
        let mut long_line = None;
        for (i, l) in text
            .lines()
            .enumerate()
            .skip(self.start - 1)
            .take(self.lines)
        {
            let row = format!("{}\t{l}\n", i + 1);
            let chars = row.chars().count();
            if used + chars > self.chars {
                // A line larger than a page by itself: its start.
                if used == 0 {
                    body = row.chars().take(self.chars).collect();
                    body.push('\n');
                    last = i + 1;
                    long_line = Some(l.chars().count());
                }
                break;
            }
            body.push_str(&row);
            used += chars;
            last = i + 1;
        }
        let mut head = format!(
            "linhas {}-{} de {total_shown}",
            thousands(self.start),
            thousands(last)
        );
        if last < total {
            head.push_str(&format!("; continue com start_line={}", last + 1));
        } else if cut {
            head.push_str(
                "; truncado aqui: o arquivo continua, mas é grande demais para ler o resto",
            );
        } else if self.start > 1 {
            head.push_str("; fim do arquivo");
        } else {
            head.push_str(" (arquivo inteiro)");
        }
        if let Some(chars) = long_line {
            head.push_str(&format!(
                ". A linha {last} foi cortada: ela tem {} caracteres",
                thousands(chars)
            ));
        }
        let which = if self.start == 1 && last == total && !cut {
            String::new()
        } else {
            format!(
                " (linhas {}-{} de {total_shown})",
                thousands(self.start),
                thousands(last)
            )
        };
        ToolOutput::ok_limited(
            format!("Leu {}{which}", p.display()),
            format!("{head}\n{}", body.trim_end_matches('\n')),
        )
    }
}

/// `1840` → `1.840`.
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// Longest a document's text extraction may take: a pathological PDF must
/// not hold the turn (the blocking thread is abandoned, the turn goes on).
pub const DOCUMENT_TIMEOUT: Duration = Duration::from_secs(30);

/// Text of a PDF or Office document, through the reader the app
/// registered, a page at a time. The text is taken once and kept for the
/// next pages. Gives up after `timeout` or when the turn is cancelled.
pub(crate) async fn read_document(
    reader: Arc<dyn crate::documents::DocumentReader>,
    p: &Path,
    pages: Pages,
    files: &TurnFiles,
    timeout: Duration,
    cancel: &CancellationToken,
) -> ToolOutput {
    let meta = match tokio::fs::metadata(p).await {
        Ok(m) if m.len() > crate::documents::MAX_DOCUMENT_BYTES => {
            return ToolOutput::err(format!(
                "o documento é grande demais (máximo {} MB)",
                crate::documents::MAX_DOCUMENT_BYTES / (1024 * 1024)
            ))
        }
        Ok(m) => m,
        Err(e) => return ToolOutput::err(format!("não foi possível ler {}: {e}", p.display())),
    };
    if let Some(doc) = files.document(p, &meta) {
        return pages.output(p, &doc.text, doc.truncated);
    }
    let path = p.to_path_buf();
    let task = tokio::task::spawn_blocking(move || {
        let doc = reader.read(&path, MAX_DOCUMENT_CHARS)?;
        Ok(match doc.text.char_indices().nth(MAX_DOCUMENT_CHARS) {
            Some((end, _)) => DocumentText {
                text: doc.text[..end].to_string(),
                truncated: true,
            },
            None => doc,
        })
    });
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
        Ok(doc) if doc.text.trim().is_empty() => ToolOutput::ok(
            format!("Leu {}", p.display()),
            "o documento não tem texto (pode ser só imagem, como um PDF escaneado)",
        ),
        Ok(doc) => {
            let doc = Arc::new(doc);
            files.keep_document(p, &meta, doc.clone());
            pages.output(p, &doc.text, doc.truncated)
        }
        Err(e) => ToolOutput::err(format!("não foi possível ler {}: {e}", p.display())),
    }
}
