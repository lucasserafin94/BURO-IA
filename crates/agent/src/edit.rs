//! Writing and changing text files: `fs_write` and `fs_edit`.

use crate::history::fingerprint;
use crate::matching::{after_move, apply, apply_at, Edit, Found, Moved};
use crate::text::{decode, Encoding};
use crate::tools::{
    arg, int_arg, spec, text_arg, truncate, Intent, Tool, ToolContext, ToolOutput, MAX_TOOL_OUTPUT,
};
use crate::{FileWritten, Wrote};
use async_trait::async_trait;
use buro_permissions::Permission;
use buro_runtime::ToolSpec;
use serde_json::{json, Value};
use std::path::Path;
use tokio_util::sync::CancellationToken;

pub struct FsWrite;
#[async_trait]
impl Tool for FsWrite {
    fn name(&self) -> &str {
        "fs_write"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "fs_write",
            "Cria ou substitui um arquivo de texto dentro da pasta do usuário. Pede autorização.",
            json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"},"append":{"type":"boolean"}},"required":["path","content"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let p = ctx
            .writable(arg(args, "path")?)
            .map_err(|e| e.to_string())?;
        if p.is_dir() {
            return Err("o destino é uma pasta".into());
        }
        text_arg(args, "content")?;
        let verb = if args.get("append").and_then(|v| v.as_bool()) == Some(true) {
            "Acrescentar texto em"
        } else if p.exists() {
            "Substituir"
        } else {
            "Criar"
        };
        // A file the system runs by itself is a command run later: it takes
        // the terminal's permission (asked every time, never for the whole
        // conversation, not approved by "Autorizar edições").
        if crate::paths::is_autostart(&p, &ctx.home) {
            return Ok(Intent {
                permission: Permission::ShellExecute,
                target: p.display().to_string(),
                summary: format!(
                    "{verb} um arquivo que roda sozinho (ao entrar no sistema ou abrir o \
                     terminal): {}",
                    p.display()
                ),
            });
        }
        Ok(Intent {
            permission: Permission::FilesystemWrite,
            target: p.display().to_string(),
            summary: format!("{verb} {}", p.display()),
        })
    }
    /// The new text against the one there now.
    fn preview(&self, args: &Value, ctx: &ToolContext) -> Option<String> {
        let p = ctx.writable(arg(args, "path").ok()?).ok()?;
        if on_the_cloud(&p) {
            return None;
        }
        let append = args.get("append").and_then(Value::as_bool) == Some(true);
        let (bytes, before, _) = new_content(&p, args.get("content")?.as_str()?, append).ok()?;
        match before {
            Before::Text(before, _) => shown_diff(ctx, &p, &before, &decode(&bytes)?.text),
            Before::NotText | Before::Unread => None,
        }
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let Ok(p) = ctx.writable(arg(args, "path").unwrap_or("")) else {
            return ToolOutput::err("destino inválido");
        };
        // Never read as "": that would empty the file.
        let content = match text_arg(args, "content") {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(e),
        };
        if content.len() > 5_000_000 {
            return ToolOutput::err("conteúdo grande demais");
        }
        let append = args.get("append").and_then(|v| v.as_bool()) == Some(true);
        let new = if !append && !ctx.in_project(&p) && on_the_cloud(&p) {
            Ok((content.as_bytes().to_vec(), Before::Unread, Wrote::Whole))
        } else {
            new_content(&p, content, append)
        };
        let (bytes, before, how) = match new {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(e),
        };
        if let Some(parent) = p.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                return ToolOutput::err(format!("não foi possível criar a pasta: {e}"));
            }
        }
        // Kept first in the answer's checkpoint, or in the history of files
        // outside a project.
        let mut note = match ctx.save(&p, &bytes, || crate::atomic::replace(&p, &bytes)) {
            Ok(n) => n,
            Err(e) => return ToolOutput::err(e),
        };
        let mut diff = None;
        match before {
            Before::Text(before, encoding) => {
                if let Some(e) = encoding.label().filter(|_| !append) {
                    note.push_str(&format!(" (o original estava em {e}; agora está em UTF-8)"));
                }
                // The change to a project file is shown line by line.
                if ctx.in_project(&p) {
                    let after = decode(&bytes).map(|d| d.text).unwrap_or_default();
                    diff = shown_diff(ctx, &p, &before, &after);
                }
            }
            Before::NotText => note.push_str(
                " (o original era binário, grande demais ou de outra codificação: não dá para mostrar o \
                 que mudou)",
            ),
            // The note about the copy already says why.
            Before::Unread => {}
        }
        let mut out = ToolOutput::ok(
            format!("Salvou {}{note}", shown(ctx, &p)),
            format!("ok: {} bytes em {}{note}", content.len(), p.display()),
        );
        out.diff = diff;
        out.file = Some(FileWritten {
            path: p,
            how,
            after: fingerprint(&bytes),
        });
        out
    }
}

/// Largest text file changed in memory.
const MAX_TEXT_BYTES: u64 = 20 * 1024 * 1024;

/// What a file had before `fs_write`.
enum Before {
    /// Empty when it did not exist.
    Text(String, Encoding),
    NotText,
    /// Only in the cloud: reading it would download it.
    Unread,
}

/// The bytes to save, what is there now, and how the file is written. Text is
/// added to an existing file in the encoding it already has.
fn new_content(p: &Path, content: &str, append: bool) -> Result<(Vec<u8>, Before, Wrote), String> {
    let fail = |e: std::io::Error| format!("não foi possível ler {}: {e}", p.display());
    let size = match std::fs::metadata(p) {
        Ok(m) => m.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((
                content.as_bytes().to_vec(),
                Before::Text(String::new(), Encoding::Utf8),
                Wrote::Whole,
            ))
        }
        Err(e) => return Err(fail(e)),
    };
    if size > MAX_TEXT_BYTES {
        return if append {
            Err(format!(
                "o arquivo é grande demais para acrescentar texto (máximo {} MB)",
                MAX_TEXT_BYTES / (1024 * 1024)
            ))
        } else {
            Ok((content.as_bytes().to_vec(), Before::NotText, Wrote::Whole))
        };
    }
    let old = std::fs::read(p).map_err(fail)?;
    let decoded = decode(&old);
    if !append {
        return Ok((
            content.as_bytes().to_vec(),
            decoded.map_or(Before::NotText, |d| Before::Text(d.text, d.encoding)),
            Wrote::Whole,
        ));
    }
    let Some(d) = decoded else {
        return Err("o arquivo é binário: não dá para acrescentar texto".into());
    };
    let bytes = if d.encoding == Encoding::BrokenUtf8 {
        [&old[..], content.as_bytes()].concat()
    } else {
        encode(d.encoding, &format!("{}{content}", d.text))?
    };
    let how = Wrote::Added {
        before: fingerprint(&old),
    };
    Ok((bytes, Before::Text(d.text, d.encoding), how))
}

fn encode(encoding: Encoding, text: &str) -> Result<Vec<u8>, String> {
    encoding.encode(text).ok_or_else(|| {
        format!(
            "o arquivo está em {}, que não tem algum dos caracteres do texto novo; nada foi \
             alterado: use só caracteres comuns ou reescreva o arquivo inteiro com fs_write \
             (ele passa a UTF-8)",
            encoding.label().unwrap_or("UTF-8")
        )
    })
}

/// A path as the person sees it: relative inside a project.
pub(crate) fn shown(ctx: &ToolContext, p: &Path) -> String {
    match &ctx.project {
        Some(proj) if ctx.in_project(p) => proj.relative(p),
        _ => p.display().to_string(),
    }
}

/// Reading a file only in the cloud would download it.
fn on_the_cloud(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| crate::paths::is_cloud_only(&m))
}

/// The change from `before` to `after`, for the card.
fn shown_diff(ctx: &ToolContext, p: &Path, before: &str, after: &str) -> Option<String> {
    let d = crate::project::unified_diff(&shown(ctx, p), before, after);
    (!d.is_empty()).then(|| truncate(d, MAX_TOOL_OUTPUT))
}

/// Changes part of a text file: `old_text` (which must appear exactly once,
/// unless `replace_all`) becomes `new_text`, and any more `edits` with it, all
/// or none. Small models change files far
/// more reliably this way than by rewriting them, and the card shows only
/// the lines that changed.
pub struct FsEdit;
#[async_trait]
impl Tool for FsEdit {
    fn name(&self) -> &str {
        "fs_edit"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "fs_edit",
            "Altera um trecho de um arquivo de texto: troca old_text (copiado exatamente do \
             arquivo, incluindo espaços, sem o número de linha do fs_read) por new_text. old_text \
             precisa aparecer uma vez só; se aparecer mais, indique a linha com near_line ou use \
             replace_all para trocar todas. Para várias trocas no mesmo arquivo, ponha as outras \
             em edits: ou todas são feitas, ou nenhuma. Prefira esta ferramenta a reescrever o \
             arquivo inteiro.",
            json!({"type":"object","properties":{
                "path":{"type":"string"},
                "old_text":{"type":"string"},
                "new_text":{"type":"string"},
                "replace_all":{"type":"boolean"},
                "near_line":{"type":"integer","description":"Linha perto do trecho certo, quando old_text se repete"},
                "edits":{"type":"array","description":"Outras trocas no mesmo arquivo, feitas junto","items":{
                    "type":"object",
                    "properties":{
                        "old_text":{"type":"string"},
                        "new_text":{"type":"string"},
                        "replace_all":{"type":"boolean"},
                        "near_line":{"type":"integer"}
                    },
                    "required":["old_text","new_text"]
                }}
            },"required":["path"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let p = ctx
            .writable(arg(args, "path")?)
            .map_err(|e| e.to_string())?;
        if !p.is_file() {
            return Err(format!("o arquivo não existe: {}", p.display()));
        }
        edits_of(args)?;
        if crate::paths::is_autostart(&p, &ctx.home) {
            return Ok(Intent {
                permission: Permission::ShellExecute,
                target: p.display().to_string(),
                summary: format!(
                    "Alterar um arquivo que roda sozinho (ao entrar no sistema ou abrir o \
                     terminal): {}",
                    p.display()
                ),
            });
        }
        Ok(Intent {
            permission: Permission::FilesystemWrite,
            target: p.display().to_string(),
            summary: format!("Editar {}", shown(ctx, &p)),
        })
    }
    /// The file as it would be, with the indentation it would get.
    fn preview(&self, args: &Value, ctx: &ToolContext) -> Option<String> {
        let p = ctx.writable(arg(args, "path").ok()?).ok()?;
        if on_the_cloud(&p) {
            return None;
        }
        let old = read_text(&p).ok()?;
        let (after, _) = edit_all(&old.text, &edits_of(args).ok()?, strict_indent(&p)).ok()?;
        // What the person approves is a change to this version.
        if !ctx.files.changed_since_seen(&p, &old.bytes) {
            ctx.files.saw(&p, &old.bytes);
        }
        shown_diff(ctx, &p, &old.text, &after)
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let Ok(p) = ctx.writable(arg(args, "path").unwrap_or("")) else {
            return ToolOutput::err("destino inválido");
        };
        let edits = match edits_of(args) {
            Ok(e) => e,
            Err(e) => return ToolOutput::err(e),
        };
        let old = match read_text(&p) {
            Ok(o) => o,
            Err(e) => return ToolOutput::err(e),
        };
        let changed = ctx.files.changed_since_seen(&p, &old.bytes);
        let made = edit_all(&old.text, &edits, strict_indent(&p));
        if changed {
            // Told once, with how the place is now; the next try goes by the
            // unique match alone.
            ctx.files.saw(&p, &old.bytes);
            return ToolOutput::err(format!(
                "o arquivo mudou desde a leitura (outro programa ou comando o alterou); nada foi \
                 alterado por esta edição. {}",
                match made {
                    Ok(_) =>
                        "O trecho de old_text ainda está lá: repita a edição se ela ainda fizer \
                         sentido, ou leia o arquivo de novo antes"
                            .to_string(),
                    Err(e) => e,
                }
            ));
        }
        let (after, reindented) = match made {
            Ok(m) => m,
            Err(e) => return ToolOutput::err(e),
        };
        if after == old.text {
            return ToolOutput::ok(
                format!("Editou {} (nada mudou)", shown(ctx, &p)),
                "ok: nada mudou",
            );
        }
        let bytes = match encode(old.encoding, &after) {
            Ok(b) => b,
            Err(e) => return ToolOutput::err(e),
        };
        let mut note = match ctx.save(&p, &bytes, || {
            crate::atomic::replace_unchanged(&p, &old.bytes, &bytes)
        }) {
            Ok(n) => n,
            Err(e) => return ToolOutput::err(e),
        };
        if reindented {
            note.push_str(REINDENTED);
        }
        let mut out = ToolOutput::ok(
            format!("Editou {}{note}", shown(ctx, &p)),
            format!(
                "ok: {}{note}\nComo ficou (número da linha antes do texto):\n{}",
                p.display(),
                around_changes(&old.text, &after)
            ),
        );
        out.diff = shown_diff(ctx, &p, &old.text, &after);
        out.file = Some(FileWritten {
            path: p,
            how: Wrote::Edited {
                before: fingerprint(&old.bytes),
            },
            after: fingerprint(&bytes),
        });
        out
    }
}

const REINDENTED: &str = " (com a indentação ajustada à do arquivo)";

/// The replacements a call asks for: the main one, then `edits`. A missing
/// `new_text` (forgotten, or under a name the tool does not have) is an
/// error, never "erase it": erasing is asked for with an empty text.
fn edits_of(args: &Value) -> Result<Vec<Edit>, String> {
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let one = |v: &Value| -> Result<Edit, String> {
        let new = text_arg(v, "new_text")
            .map_err(|e| format!("{e} (use \"\" para apagar o trecho)"))?;
        Ok(Edit {
            old: text(v, "old_text"),
            new: new.to_string(),
            all: v.get("replace_all").and_then(Value::as_bool) == Some(true),
            near_line: int_arg(v, &["near_line"]),
        })
    };
    let more = match args.get("edits") {
        None | Some(Value::Null) => &[][..],
        Some(Value::Array(a)) => a,
        Some(_) => return Err("edits precisa ser uma lista de {old_text, new_text}".into()),
    };
    let mut out = Vec::new();
    if !text(args, "old_text").is_empty() {
        out.push(one(args)?);
    } else if more.is_empty() || !text(args, "new_text").is_empty() {
        return Err("parâmetro obrigatório ausente: old_text".into());
    }
    for item in more {
        let edit = one(item)?;
        if edit.old.is_empty() {
            return Err("um item de edits está sem old_text".into());
        }
        out.push(edit);
    }
    Ok(out)
}

/// `text` with every edit, one after the other, and whether any was given
/// the file's indentation.
fn edit_all(text: &str, edits: &[Edit], strict: bool) -> Result<(String, bool), String> {
    let mut now = text.to_string();
    let mut reindented = false;
    // Lines each edit so far added (or took), and from which line on.
    let mut moved: Vec<Moved> = Vec::new();
    for (i, e) in edits.iter().enumerate() {
        let e = Edit {
            near_line: e
                .near_line
                .map(|n| moved.iter().fold(n, |n, places| after_move(n, places))),
            ..e.clone()
        };
        let (next, found, places) = apply_at(&now, &e, strict).map_err(|m| {
            if edits.len() == 1 {
                m
            } else {
                format!(
                    "troca {} de {} (nenhuma foi feita): {m}",
                    i + 1,
                    edits.len()
                )
            }
        })?;
        now = next;
        moved.push(places);
        reindented |= found == Found::Indentation;
    }
    Ok((now, reindented))
}

/// Languages where the indentation is part of the program.
fn strict_indent(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["py", "pyi", "pyw", "yaml", "yml"]
            .iter()
            .any(|s| e.eq_ignore_ascii_case(s))
    })
}

struct TextFile {
    bytes: Vec<u8>,
    text: String,
    encoding: Encoding,
}

fn read_text(p: &Path) -> Result<TextFile, String> {
    let fail = |e: std::io::Error| format!("não foi possível ler {}: {e}", p.display());
    if std::fs::metadata(p).map_err(fail)?.len() > MAX_TEXT_BYTES {
        return Err(format!(
            "o arquivo é grande demais para editar (máximo {} MB)",
            MAX_TEXT_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(p).map_err(fail)?;
    let d = decode(&bytes).ok_or("o arquivo é binário")?;
    if d.encoding == Encoding::BrokenUtf8 {
        return Err(
            "o arquivo tem caracteres danificados, que se perderiam na edição; nada foi alterado: \
             altere-o por um comando no terminal ou reescreva-o inteiro com fs_write"
                .into(),
        );
    }
    Ok(TextFile {
        bytes,
        text: d.text,
        encoding: d.encoding,
    })
}

/// The changed places of `after`, with a few lines around them, numbered.
fn around_changes(before: &str, after: &str) -> String {
    const AROUND: usize = 5;
    const CHARS: usize = 6_000;
    let diff = similar::TextDiff::configure()
        .timeout(crate::project::DIFF_TIME)
        .diff_lines(before, after);
    let lines: Vec<&str> = after.lines().collect();
    let mut out = String::new();
    let groups = diff.grouped_ops(AROUND);
    for (i, ops) in groups.iter().enumerate() {
        let start = ops.first().map_or(0, |o| o.new_range().start);
        let end = ops.last().map_or(0, |o| o.new_range().end);
        if i > 0 {
            out.push_str("…\n");
        }
        for (n, l) in lines.iter().enumerate().take(end).skip(start) {
            out.push_str(&format!("{}\t{l}\n", n + 1));
        }
        if out.chars().count() > CHARS {
            let rest = groups.len() - i - 1;
            out = truncate(out, CHARS);
            if rest > 0 {
                out.push_str(&format!("\n[… e mais {rest} trecho(s) alterado(s)]"));
            }
            break;
        }
    }
    out
}

/// `text` with `old` replaced by `new`: once (it must be there exactly once)
/// or everywhere. Windows line endings in the file are matched too.
pub fn edit_text(text: &str, old: &str, new: &str, all: bool) -> Result<String, String> {
    let edit = Edit {
        old: old.into(),
        new: new.into(),
        all,
        near_line: None,
    };
    apply(text, &edit, false).map(|(t, _)| t)
}
