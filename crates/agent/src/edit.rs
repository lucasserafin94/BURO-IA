//! Writing and changing text files: `fs_write` and `fs_edit`.

use crate::tools::{arg, spec, truncate, Intent, Tool, ToolContext, ToolOutput, MAX_TOOL_OUTPUT};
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
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let Ok(p) = ctx.writable(arg(args, "path").unwrap_or("")) else {
            return ToolOutput::err("destino inválido");
        };
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if content.len() > 5_000_000 {
            return ToolOutput::err("conteúdo grande demais");
        }
        if let Some(parent) = p.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                return ToolOutput::err(format!("não foi possível criar a pasta: {e}"));
            }
        }
        let append = args.get("append").and_then(|v| v.as_bool()) == Some(true);
        // A project file: kept in the answer's checkpoint first, and the
        // change shown line by line.
        let before = ctx
            .in_project(&p)
            .then(|| std::fs::read_to_string(&p).unwrap_or_default());
        if let Err(e) = ctx.checkpoint(&p) {
            return ToolOutput::err(e);
        }
        let res = if append {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&p)
                .and_then(|mut f| f.write_all(content.as_bytes()))
        } else {
            std::fs::write(&p, content)
        };
        match res {
            Ok(()) => {
                let mut out = ToolOutput::ok(
                    format!("Salvou {}", shown(ctx, &p)),
                    format!("ok: {} bytes em {}", content.len(), p.display()),
                );
                out.diff = before.and_then(|b| project_diff(ctx, &p, &b));
                out
            }
            Err(e) => ToolOutput::err(format!("não foi possível salvar: {e}")),
        }
    }
}

/// A path as the person sees it: relative inside a project.
pub(crate) fn shown(ctx: &ToolContext, p: &Path) -> String {
    match &ctx.project {
        Some(proj) if ctx.in_project(p) => proj.relative(p),
        _ => p.display().to_string(),
    }
}

/// The change to a project file, from its text `before` to what is on disk.
fn project_diff(ctx: &ToolContext, p: &Path, before: &str) -> Option<String> {
    let after = std::fs::read_to_string(p).unwrap_or_default();
    let d = crate::project::unified_diff(&shown(ctx, p), before, &after);
    (!d.is_empty()).then(|| truncate(d, MAX_TOOL_OUTPUT))
}

/// Changes part of a text file: `old_text` (which must appear exactly once,
/// unless `replace_all`) becomes `new_text`. Small models change files far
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
             arquivo, incluindo espaços) por new_text. old_text precisa aparecer uma vez só; use \
             replace_all para trocar todas. Prefira esta ferramenta a reescrever o arquivo inteiro.",
            json!({"type":"object","properties":{
                "path":{"type":"string"},
                "old_text":{"type":"string"},
                "new_text":{"type":"string"},
                "replace_all":{"type":"boolean"}
            },"required":["path","old_text","new_text"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let p = ctx
            .writable(arg(args, "path")?)
            .map_err(|e| e.to_string())?;
        if !p.is_file() {
            return Err(format!("o arquivo não existe: {}", p.display()));
        }
        if args
            .get("old_text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
        {
            return Err("parâmetro obrigatório ausente: old_text".into());
        }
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
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let Ok(p) = ctx.writable(arg(args, "path").unwrap_or("")) else {
            return ToolOutput::err("destino inválido");
        };
        let old = args.get("old_text").and_then(Value::as_str).unwrap_or("");
        let new = args.get("new_text").and_then(Value::as_str).unwrap_or("");
        let all = args.get("replace_all").and_then(Value::as_bool) == Some(true);
        let before = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) => return ToolOutput::err(format!("não foi possível ler {}: {e}", p.display())),
        };
        let after = match edit_text(&before, old, new, all) {
            Ok(t) => t,
            Err(e) => return ToolOutput::err(e),
        };
        if let Err(e) = ctx.checkpoint(&p) {
            return ToolOutput::err(e);
        }
        if let Err(e) = std::fs::write(&p, &after) {
            return ToolOutput::err(format!("não foi possível salvar: {e}"));
        }
        let d = crate::project::unified_diff(&shown(ctx, &p), &before, &after);
        let mut out = ToolOutput::ok(
            format!("Editou {}", shown(ctx, &p)),
            if d.is_empty() {
                "ok: nada mudou".to_string()
            } else {
                format!("ok: {}\n{d}", p.display())
            },
        );
        out.diff = (!d.is_empty()).then(|| truncate(d, MAX_TOOL_OUTPUT));
        out
    }
}

/// `text` with `old` replaced by `new`: once (it must be there exactly once)
/// or everywhere. Windows line endings in the file are matched too.
pub fn edit_text(text: &str, old: &str, new: &str, all: bool) -> Result<String, String> {
    let (old, new) = if text.contains("\r\n") && !old.contains("\r\n") {
        (old.replace('\n', "\r\n"), new.replace('\n', "\r\n"))
    } else {
        (old.to_string(), new.to_string())
    };
    let count = text.matches(&old).count();
    match (count, all) {
        (0, _) => Err(
            "old_text não foi encontrado no arquivo: leia o arquivo de novo e copie o trecho \
             exatamente como está"
                .into(),
        ),
        (1, _) | (_, true) => Ok(text.replace(&old, &new)),
        (n, false) => Err(format!(
            "old_text aparece {n} vezes: inclua mais linhas ao redor para ficar único, ou use \
             replace_all"
        )),
    }
}
