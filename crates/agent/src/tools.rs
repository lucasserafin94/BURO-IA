//! Built-in agent tools. Every tool declares the permission it needs for a
//! given call *before* it runs; the runner asks the PermissionsEngine (and,
//! when needed, the user) and only then calls `run`.

use crate::edit::shown;
use crate::paths::{readable, writable, PathError};
use async_trait::async_trait;
use buro_permissions::Permission;
use buro_runtime::ToolSpec;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub use crate::edit::{edit_text, FsEdit, FsWrite};
pub use crate::grep::{grep_tree, FsGrep, GrepLimits, GrepReport, GREP_LIMITS};
pub use crate::read::{FsRead, DOCUMENT_TIMEOUT};
pub use crate::shell::{
    decode_output, hides_payload, installs_software, launches_program, reads_screen_or_clipboard,
    shell_permission, simulates_input, ShellRun,
};

pub(crate) const MAX_TOOL_OUTPUT: usize = 12_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InternetLevel {
    Off,
    Limited,
    Full,
}

pub struct ToolContext {
    pub home: PathBuf,
    pub internet: InternetLevel,
    pub search: Vec<Box<dyn buro_web::SearchProvider>>,
    /// Move deleted files to the Recycle Bin / Trash (false in tests).
    pub use_trash: bool,
    /// Where tools save files they produce (screenshots).
    pub artifacts_dir: PathBuf,
    /// The model can look at images: screenshots are sent to it.
    pub vision: bool,
    /// The BURO browser window (None in tests).
    pub browser: Option<Browser>,
    /// The folder of a code project: relative paths start there, files in
    /// it may be changed and each change is saved in the answer's checkpoint.
    pub project: Option<Arc<crate::project::Project>>,
    /// What this answer has read and changed so far.
    pub files: crate::history::TurnFiles,
}

impl ToolContext {
    /// A path to read: inside the project when there is one (relative paths
    /// start at its folder), otherwise the usual rules from the home folder.
    pub fn readable(&self, input: &str) -> Result<PathBuf, PathError> {
        if let Some(p) = self.project.as_ref().and_then(|p| p.resolve(input)) {
            return Ok(p);
        }
        readable(input, &self.home)
    }

    /// A path to create, change or delete: anywhere inside the project, or
    /// inside the home folder as usual.
    pub fn writable(&self, input: &str) -> Result<PathBuf, PathError> {
        if let Some(p) = self.project.as_ref().and_then(|p| p.resolve(input)) {
            if crate::paths::is_protected(&p) {
                return Err(PathError::Protected(p.display().to_string()));
            }
            return Ok(p);
        }
        writable(input, &self.home)
    }

    /// Whether `path` is a file of the project (changes there are saved in
    /// the checkpoint and shown line by line).
    pub fn in_project(&self, path: &Path) -> bool {
        self.project
            .as_ref()
            .is_some_and(|p| p.resolve(&path.display().to_string()).is_some())
    }

    /// Saves `path` in the answer's checkpoint before it changes.
    pub fn checkpoint(&self, path: &Path) -> Result<(), String> {
        match &self.project {
            Some(p) if self.in_project(path) => p
                .checkpoint
                .save_before(path)
                .map_err(|e| format!("não foi possível guardar a versão anterior: {e}")),
            _ => Ok(()),
        }
    }

    /// Saves `path` before its text is replaced: in the project's
    /// checkpoint, or in the history of files outside one. `Some(note)`:
    /// a file outside a project changes without a copy of how it was.
    fn save_before(&self, path: &Path) -> Result<Option<String>, String> {
        if self.in_project(path) {
            return self.checkpoint(path).map(|()| None);
        }
        let existed = path.is_file();
        Ok(self
            .files
            .save_before(path)
            .filter(|_| existed)
            .map(|why| format!(" (sem cópia da versão anterior: {why}; não dá para desfazer)")))
    }

    /// Puts `bytes` in `path` with `write`, after keeping how it was. The
    /// note says when no copy was kept. A write that fails leaves no trace:
    /// there is nothing to undo.
    pub(crate) fn save(
        &self,
        path: &Path,
        bytes: &[u8],
        write: impl FnOnce() -> Result<(), crate::atomic::SaveError>,
    ) -> Result<String, String> {
        let failed = |e| format!("não foi possível salvar: {e}");
        if std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
            return Err(failed(crate::atomic::SaveError::ReadOnly));
        }
        let project = self.project.as_ref().filter(|_| self.in_project(path));
        let known = match project {
            Some(p) => p.checkpoint.has(path),
            None => self.files.knows(path),
        };
        let note = self.save_before(path)?.unwrap_or_default();
        if let Err(e) = write() {
            if !known {
                match project {
                    Some(p) => p.checkpoint.forget(path),
                    None => self.files.forget(path),
                }
            }
            return Err(failed(e));
        }
        self.wrote(path, bytes);
        Ok(note)
    }

    /// Records what the answer left in `path`.
    fn wrote(&self, path: &Path, bytes: &[u8]) {
        if self.in_project(path) {
            self.files.saw(path, bytes);
            self.changed(path);
        } else {
            self.files.wrote(path, bytes);
        }
    }

    /// Records that a project file has just been changed: "Desfazer" in
    /// another conversation must not take this answer's work away.
    fn changed(&self, path: &Path) {
        if let Some(p) = self.project.as_ref().filter(|_| self.in_project(path)) {
            p.checkpoint.record_change(path, None);
        }
    }
}

/// What a tool call will do, for the permission check and the approval UI.
#[derive(Debug, Clone, PartialEq)]
pub struct Intent {
    pub permission: Permission,
    pub target: String,
    /// User-facing sentence, e.g. "Excluir C:\…\a.zip (vai para a Lixeira)".
    pub summary: String,
}

/// A file a step changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileWritten {
    pub path: PathBuf,
    pub how: Wrote,
    /// [`fingerprint`](crate::history::fingerprint) of the file as the step
    /// left it: one that is different now was changed by something else.
    pub after: String,
}

/// How a step changed a file. `before` is the fingerprint of what it changed:
/// when that is not what an earlier step left, the file has text the agent
/// did not write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wrote {
    /// Created or replaced: all its text came from the agent.
    Whole,
    /// Text added at the end of a file that existed: the rest is not from
    /// this step.
    Added { before: String },
    /// Part of a file that existed was replaced.
    Edited { before: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutput {
    pub ok: bool,
    /// Short line for the activity card.
    pub summary: String,
    /// Full result for the model (truncated).
    pub content: String,
    /// Images the tool produced (shown to the user; sent to vision models).
    pub images: Vec<PathBuf>,
    /// Line-by-line changes to a project file (unified diff), for the card.
    pub diff: Option<String>,
    /// The program ran to its end and returned this code.
    pub exit_code: Option<i32>,
    /// The step failed, but how it failed is something to answer from: the
    /// command does not exist, or had written something when its time ended.
    pub evidence: bool,
    /// The file `fs_write`, `fs_edit` or `fs_document` saved.
    pub file: Option<FileWritten>,
}

impl ToolOutput {
    pub(crate) fn ok(summary: impl Into<String>, content: impl Into<String>) -> Self {
        Self::ok_limited(summary, truncate(content.into(), MAX_TOOL_OUTPUT))
    }
    /// For a tool that already keeps its content within its own limit and
    /// says in it what was left out.
    pub(crate) fn ok_limited(summary: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            ok: true,
            summary: summary.into(),
            content: content.into(),
            images: Vec::new(),
            diff: None,
            exit_code: None,
            evidence: false,
            file: None,
        }
    }
    pub(crate) fn err(summary: impl Into<String>) -> Self {
        let s = summary.into();
        Self {
            ok: false,
            content: format!("ERRO: {s}"),
            summary: s,
            images: Vec::new(),
            diff: None,
            exit_code: None,
            evidence: false,
            file: None,
        }
    }
}

pub(crate) fn truncate(mut s: String, max: usize) -> String {
    if s.chars().count() > max {
        s = s.chars().take(max).collect();
        s.push_str("\n[… saída truncada]");
    }
    s
}

pub(crate) fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("parâmetro obrigatório ausente: {key}"))
}

/// A text the call has to give, empty or not. One that is missing, or is an
/// object or a list, is an error: read as "", it would empty a file.
pub(crate) fn text_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    match args.get(key) {
        Some(Value::String(s)) => Ok(s),
        None | Some(Value::Null) => Err(format!("parâmetro obrigatório ausente: {key}")),
        Some(_) => Err(format!("o parâmetro {key} precisa ser texto")),
    }
}

/// A positive whole number under the first of `keys` present, also when the
/// model wrote it as text.
pub(crate) fn int_arg(args: &Value, keys: &[&str]) -> Option<usize> {
    let v = keys.iter().find_map(|k| args.get(k))?;
    let n = v
        .as_u64()
        .or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))
        .or_else(|| v.as_str()?.trim().parse().ok())?;
    usize::try_from(n).ok()
}

/// Where a tool comes from. Everything outside BURO's own code (MCP
/// servers, skills) returns data that is wrapped as untrusted before the
/// model sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum ToolSource {
    BuiltIn,
    Mcp {
        server_id: String,
        server_name: String,
    },
    /// Text of a SKILL.md the person enabled: a guide to follow, written by
    /// someone else. After reading it no action is approved on its own.
    Skill {
        skill_id: String,
    },
}

impl ToolSource {
    /// Whether the tool's output may be given to the model as is.
    pub fn trusted_output(&self) -> bool {
        matches!(self, ToolSource::BuiltIn)
    }

    /// Short name for the untrusted-data markers and the activity card.
    pub fn label(&self) -> String {
        match self {
            ToolSource::BuiltIn => "BURO".into(),
            ToolSource::Mcp { server_name, .. } => format!("servidor MCP {server_name}"),
            ToolSource::Skill { skill_id } => format!("skill {skill_id}"),
        }
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn spec(&self) -> ToolSpec;
    fn source(&self) -> ToolSource {
        ToolSource::BuiltIn
    }
    /// Who wrote the output when it is not BURO (an MCP server, a web
    /// page): it is wrapped as untrusted data and checked for orders to the
    /// assistant before the model sees it. `None`: given as is.
    fn untrusted_origin(&self, _args: &Value) -> Option<String> {
        let s = self.source();
        (!s.trusted_output()).then(|| s.label())
    }
    /// Family used when choosing tools for a request ("files", "web",
    /// "mcp:sqlite"…): related tools are offered together.
    fn group(&self) -> String {
        builtin_group(self.name()).to_string()
    }
    /// Whether calling it again with the same arguments is a new action, not
    /// a repeat to skip: what it reads changes over time (the screen, the
    /// clipboard) or each call acts again (pressing Enter twice).
    fn repeatable(&self) -> bool {
        false
    }
    /// How the call is named to the model when the person denies it. `None`:
    /// the card's summary. A tool whose card shows something the model must
    /// not see (the clipboard's text) names the call here instead.
    fn denial_label(&self, _args: &Value) -> Option<String> {
        None
    }
    /// Validates arguments and states what the call needs. Errors are
    /// returned to the model without running anything.
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String>;
    /// What the call would change in a file, as a unified diff, for the
    /// approval card. `None`: nothing to show line by line.
    fn preview(&self, _args: &Value, _ctx: &ToolContext) -> Option<String> {
        None
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, cancel: &CancellationToken) -> ToolOutput;
}

pub(crate) fn spec(name: &str, description: &str, params: Value) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        parameters: params,
    }
}

// ------------------------------------------------------------- files

pub struct FsList;
#[async_trait]
impl Tool for FsList {
    fn name(&self) -> &str {
        "fs_list"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "fs_list",
            "Lista arquivos e pastas de um diretório. Use ~ para a pasta do usuário.",
            json!({"type":"object","properties":{"path":{"type":"string","description":"Diretório, ex.: ~/Documentos"}},"required":["path"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let p = ctx
            .readable(arg(args, "path")?)
            .map_err(|e| e.to_string())?;
        if p.is_file() {
            return Err(format!(
                "{} é um arquivo, não uma pasta; use fs_read para ler o arquivo",
                p.display()
            ));
        }
        Ok(Intent {
            permission: Permission::FilesystemRead,
            target: p.display().to_string(),
            summary: format!("Listando {}", p.display()),
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let Ok(p) = ctx.readable(arg(args, "path").unwrap_or("~")) else {
            return ToolOutput::err("caminho inválido");
        };
        if p.is_file() {
            return ToolOutput::err(format!(
                "{} é um arquivo, não uma pasta; use fs_read para ler o arquivo",
                p.display()
            ));
        }
        let rd = match std::fs::read_dir(&p) {
            Ok(r) => r,
            Err(e) => {
                return ToolOutput::err(format!("não foi possível abrir {}: {e}", p.display()))
            }
        };
        let mut lines = Vec::new();
        for e in rd.flatten().take(300) {
            let meta = e.metadata().ok();
            let kind = if meta.as_ref().is_some_and(|m| m.is_dir()) {
                "pasta"
            } else {
                "arquivo"
            };
            let size = meta
                .filter(|m| m.is_file())
                .map(|m| format!(" ({} bytes)", m.len()))
                .unwrap_or_default();
            lines.push(format!("{kind}: {}{size}", e.file_name().to_string_lossy()));
        }
        lines.sort();
        ToolOutput::ok(
            format!(
                "{} {} em {}",
                lines.len(),
                if lines.len() == 1 { "item" } else { "itens" },
                p.display()
            ),
            lines.join("\n"),
        )
    }
}

pub struct FsSearch;
pub(crate) const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    "appdata",
    "$recycle.bin",
    ".cache",
    "library",
];

fn search_names(root: &Path, query: &str, max: usize, deadline: Instant) -> Vec<PathBuf> {
    let q = query.to_lowercase();
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0u32)];
    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= max || Instant::now() > deadline {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_lowercase();
            let path = e.path();
            if name.contains(&q) && !crate::paths::is_protected(&path) {
                out.push(path.clone());
                if out.len() >= max {
                    break;
                }
            }
            if e.file_type().is_ok_and(|t| t.is_dir())
                && depth < 6
                && !SKIP_DIRS.contains(&name.as_str())
                && !name.starts_with('.')
            {
                stack.push((path, depth + 1));
            }
        }
    }
    out
}

#[async_trait]
impl Tool for FsSearch {
    fn name(&self) -> &str {
        "fs_search"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "fs_search",
            "Procura arquivos/pastas cujo nome contém um texto, a partir de uma pasta (padrão: pasta do usuário).",
            json!({"type":"object","properties":{"query":{"type":"string"},"root":{"type":"string"}},"required":["query"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let q = arg(args, "query")?;
        let root = ctx
            .readable(
                args.get("root")
                    .and_then(|v| v.as_str())
                    .unwrap_or(default_root(ctx)),
            )
            .map_err(|e| e.to_string())?;
        Ok(Intent {
            permission: Permission::FilesystemRead,
            target: root.display().to_string(),
            summary: format!("Procurando \"{q}\" em {}", root.display()),
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let q = arg(args, "query").unwrap_or("").to_string();
        let Ok(root) = ctx.readable(
            args.get("root")
                .and_then(|v| v.as_str())
                .unwrap_or(default_root(ctx)),
        ) else {
            return ToolOutput::err("pasta inválida");
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        let found = tokio::task::spawn_blocking(move || search_names(&root, &q, 50, deadline))
            .await
            .unwrap_or_default();
        let list: Vec<String> = found.iter().map(|p| p.display().to_string()).collect();
        ToolOutput::ok(
            format!("{} resultado(s)", list.len()),
            if list.is_empty() {
                "nenhum resultado".into()
            } else {
                list.join("\n")
            },
        )
    }
}

pub struct FsDelete;
#[async_trait]
impl Tool for FsDelete {
    fn name(&self) -> &str {
        "fs_delete"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "fs_delete",
            "Exclui um arquivo ou pasta (vai para a Lixeira). Sempre pede autorização.",
            json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let p = ctx
            .writable(arg(args, "path")?)
            .map_err(|e| e.to_string())?;
        if !p.exists() {
            return Err(format!("{} não existe", p.display()));
        }
        if crate::paths::is_main_folder(&p, &ctx.home) {
            return Err(format!(
                "{} é uma pasta principal do usuário e não pode ser excluída inteira. \
                 Exclua só os arquivos ou subpastas que o usuário indicar.",
                p.display()
            ));
        }
        protected_inside(&p, "excluída")?;
        Ok(Intent {
            permission: Permission::FilesystemDelete,
            target: p.display().to_string(),
            summary: format!("Excluir {} (vai para a Lixeira)", p.display()),
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let Ok(p) = ctx.writable(arg(args, "path").unwrap_or("")) else {
            return ToolOutput::err("destino inválido");
        };
        if let Err(e) = protected_inside(&p, "excluída") {
            return ToolOutput::err(e);
        }
        // A project file can be brought back with "Desfazer".
        if p.is_file() {
            if let Err(e) = ctx.checkpoint(&p) {
                return ToolOutput::err(e);
            }
        }
        let res = if ctx.use_trash {
            trash::delete(&p).map_err(|e| e.to_string())
        } else if p.is_dir() {
            std::fs::remove_dir_all(&p).map_err(|e| e.to_string())
        } else {
            std::fs::remove_file(&p).map_err(|e| e.to_string())
        };
        match res {
            Ok(()) => {
                ctx.changed(&p);
                ToolOutput::ok(
                    format!("Excluiu {}", p.display()),
                    format!("ok: {} foi para a Lixeira", p.display()),
                )
            }
            Err(e) => ToolOutput::err(format!("não foi possível excluir: {e}")),
        }
    }
}

/// Permission and card line for creating or changing `dest`. A file the
/// system runs by itself (Startup folder, shell profiles) is a command run
/// later: it takes the terminal's permission, as in `fs_write`.
fn write_intent(dest: &Path, ctx: &ToolContext, target: String, summary: String) -> Intent {
    if crate::paths::is_autostart(dest, &ctx.home) {
        return Intent {
            permission: Permission::ShellExecute,
            target,
            summary: format!(
                "{summary} — num lugar que roda sozinho (ao entrar no sistema ou abrir o terminal)"
            ),
        };
    }
    Intent {
        permission: Permission::FilesystemWrite,
        target,
        summary,
    }
}

/// Same file or folder on disk: both exist and are the same entry
/// (`a.txt` and `A.txt` on Windows). On a case-sensitive disk (Linux)
/// they are two different files.
fn same_path(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ma.dev() == mb.dev() && ma.ino() == mb.ino()
    }
    #[cfg(not(unix))]
    {
        let _ = (ma, mb);
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        }
    }
}

/// Refuses moving or deleting a folder that holds a protected area: once
/// moved, the area would sit where nothing protects it.
fn protected_inside(p: &Path, verb: &str) -> Result<(), String> {
    if crate::paths::contains_protected(p) {
        return Err(format!(
            "{} contém uma área protegida (dados do BURO, do sistema, chaves, senhas ou perfis \
             de navegador) e não pode ser {verb} inteira. Use só as subpastas que o usuário \
             indicar.",
            p.display()
        ));
    }
    Ok(())
}

fn flag(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool) == Some(true)
}

/// Most files and bytes one `fs_copy` (or a move between disks) copies.
pub const MAX_COPY_FILES: usize = 2_000;
pub const MAX_COPY_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct CopyLimits {
    pub files: usize,
    pub bytes: u64,
}

pub const COPY_LIMITS: CopyLimits = CopyLimits {
    files: MAX_COPY_FILES,
    bytes: MAX_COPY_BYTES,
};

fn too_big(limits: CopyLimits) -> String {
    format!(
        "grande demais para copiar de uma vez (máximo {} arquivos e {} MB); copie as \
         subpastas separadamente",
        limits.files,
        limits.bytes / (1024 * 1024)
    )
}

/// Entries a copy leaves out: links and junctions, protected areas, and
/// files whose content is only in the cloud (copying them would download
/// them).
fn skipped_by_copy(p: &Path, meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
        || crate::paths::is_protected(p)
        || (meta.is_file() && crate::paths::is_cloud_only(meta))
}

/// Files and bytes under `p`, refusing past the limits. Entries a copy
/// leaves out are not counted.
pub fn measure(p: &Path, limits: CopyLimits) -> Result<(usize, u64), String> {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut stack = vec![p.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let meta = std::fs::symlink_metadata(&cur).map_err(|e| e.to_string())?;
        if skipped_by_copy(&cur, &meta) {
            continue;
        }
        if meta.is_dir() {
            let rd = std::fs::read_dir(&cur).map_err(|e| e.to_string())?;
            stack.extend(rd.flatten().map(|e| e.path()));
        } else {
            files += 1;
            bytes = bytes.saturating_add(meta.len());
            if files > limits.files || bytes > limits.bytes {
                return Err(too_big(limits));
            }
        }
    }
    Ok((files, bytes))
}

/// What a copy did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CopyStats {
    pub files: usize,
    pub bytes: u64,
    /// Entries left out (see [`skipped_by_copy`]).
    pub skipped: usize,
}

fn copy_tree(src: &Path, dst: &Path, limits: CopyLimits) -> Result<CopyStats, String> {
    let mut st = CopyStats::default();
    let mut stack = vec![(src.to_path_buf(), dst.to_path_buf())];
    while let Some((from, to)) = stack.pop() {
        let meta = std::fs::symlink_metadata(&from).map_err(|e| e.to_string())?;
        if skipped_by_copy(&from, &meta) {
            st.skipped += 1;
            continue;
        }
        if meta.is_dir() {
            std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
            let rd = std::fs::read_dir(&from).map_err(|e| e.to_string())?;
            for e in rd.flatten() {
                stack.push((e.path(), to.join(e.file_name())));
            }
        } else {
            st.files += 1;
            st.bytes = st.bytes.saturating_add(meta.len());
            if st.files > limits.files || st.bytes > limits.bytes {
                return Err(too_big(limits));
            }
            std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
        }
    }
    Ok(st)
}

fn remove_any(p: &Path) -> std::io::Result<()> {
    if p.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

/// Copies `src` (file or folder) to `dst`, which does not exist yet, within
/// the limits. Entries a copy leaves out are skipped and counted. On an
/// error the partial copy is removed (it is BURO's own, just made).
pub(crate) fn copy_fresh(src: &Path, dst: &Path, limits: CopyLimits) -> Result<CopyStats, String> {
    copy_tree(src, dst, limits).map_err(|e| {
        if dst.exists() && remove_any(dst).is_err() {
            format!("{e} (a cópia parcial ficou em {})", dst.display())
        } else {
            format!("{e} (nada foi copiado)")
        }
    })
}

/// A rename that failed because the destination is on another disk. Any
/// other failure (a file open in another program, no access) is reported
/// as is: copying and removing the source then could lose what the copy
/// left out.
pub(crate) fn crosses_devices(e: &std::io::Error) -> bool {
    // ERROR_NOT_SAME_DEVICE on Windows, EXDEV elsewhere.
    const NOT_SAME_DEVICE: i32 = if cfg!(windows) { 17 } else { 18 };
    e.kind() == std::io::ErrorKind::CrossesDevices || e.raw_os_error() == Some(NOT_SAME_DEVICE)
}

/// Moves `from` to `to` on another disk: copies, and only when nothing was
/// left out removes the original (to the Recycle Bin when `use_trash`).
/// Otherwise the copy is removed and the original stays untouched.
pub(crate) fn move_by_copy(
    from: &Path,
    to: &Path,
    limits: CopyLimits,
    use_trash: bool,
) -> Result<CopyStats, String> {
    let st = copy_fresh(from, to, limits)?;
    if st.skipped > 0 {
        let _ = remove_any(to);
        return Err(format!(
            "{} item(ns) da origem não podem ser copiados para outro disco (atalhos ou links, \
             áreas protegidas ou arquivos que estão só na nuvem); nada foi movido nem apagado",
            st.skipped
        ));
    }
    let removed = if use_trash {
        trash::delete(from).map_err(|e| e.to_string())
    } else {
        remove_any(from).map_err(|e| e.to_string())
    };
    removed.map_err(|e| {
        format!(
            "a cópia ficou em {}, mas a origem não pôde ir para a Lixeira: {e}",
            to.display()
        )
    })?;
    Ok(st)
}

/// " (3 arquivos, 1.2 MB)" for a folder, "" for a file.
fn folder_size(p: &Path) -> String {
    if !p.is_dir() {
        return String::new();
    }
    match measure(p, COPY_LIMITS) {
        Ok((files, bytes)) => format!(
            " ({files} arquivo{}, {:.1} MB)",
            if files == 1 { "" } else { "s" },
            bytes as f64 / 1_048_576.0
        ),
        Err(_) => format!(
            " (mais de {} arquivos ou {} MB)",
            COPY_LIMITS.files,
            COPY_LIMITS.bytes / (1024 * 1024)
        ),
    }
}

/// Source and destination of a move or copy, checked: the destination
/// (and a moved source) inside the user's folders, never a folder into
/// itself, never over a folder, never over a file unless `overwrite`.
#[derive(Debug)]
struct Transfer {
    from: PathBuf,
    to: PathBuf,
    overwrite: bool,
    /// Only the case of the name changes (`a.txt` → `A.txt`).
    case_only: bool,
}

fn transfer(args: &Value, ctx: &ToolContext, copy: bool) -> Result<Transfer, String> {
    let raw_from = arg(args, "from")?;
    // A copy only reads the source; a move removes it from where it was.
    let from = if copy {
        ctx.readable(raw_from)
    } else {
        ctx.writable(raw_from)
    }
    .map_err(|e| e.to_string())?;
    if !from.exists() {
        return Err(format!("{} não existe", from.display()));
    }
    if !copy && crate::paths::is_main_folder(&from, &ctx.home) {
        return Err(format!(
            "{} é uma pasta principal do usuário e não pode ser movida nem renomeada. Mova só \
             os arquivos ou subpastas que o usuário indicar.",
            from.display()
        ));
    }
    if !copy {
        protected_inside(&from, "movida nem renomeada")?;
    }
    let raw_to = arg(args, "to")?;
    let mut to = ctx.writable(raw_to).map_err(|e| e.to_string())?;
    let mut case_only = false;
    if same_path(&from, &to) {
        // Renaming only the case: the real path hides the new spelling.
        let name = crate::paths::resolve(raw_to, &ctx.home)
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_os_string()));
        let same_name_but_case = |n: &std::ffi::OsStr| {
            from.file_name().is_some_and(|f| {
                f != n && f.to_string_lossy().to_lowercase() == n.to_string_lossy().to_lowercase()
            })
        };
        match (name, from.parent()) {
            (Some(n), Some(parent)) if !copy && same_name_but_case(&n) => {
                to = parent.join(n);
                case_only = true;
            }
            _ => return Err("a origem e o destino são o mesmo".into()),
        }
    } else if to.is_dir() {
        // "Mova a.txt para a pasta Projetos": into the folder.
        let Some(name) = from.file_name() else {
            return Err("origem inválida".into());
        };
        let inner = to.join(name);
        to = ctx
            .writable(&inner.display().to_string())
            .map_err(|e| e.to_string())?;
        if same_path(&from, &to) {
            return Err(format!("{} já está nessa pasta", from.display()));
        }
    }
    if from.is_dir() && !case_only && crate::paths::inside(&to, &from) {
        return Err("não é possível colocar uma pasta dentro dela mesma".into());
    }
    let overwrite = flag(args, "overwrite");
    if to.exists() && !case_only {
        if to.is_dir() || from.is_dir() {
            return Err(format!(
                "{} já existe e o BURO não substitui pastas. Escolha outro nome.",
                to.display()
            ));
        }
        if !overwrite {
            return Err(format!(
                "{} já existe. Escolha outro nome ou, se o usuário pediu para substituir, chame \
                 de novo com overwrite: true.",
                to.display()
            ));
        }
    }
    Ok(Transfer {
        from,
        to,
        overwrite,
        case_only,
    })
}

/// Before replacing `to`: the old file goes to the Recycle Bin.
fn clear_target(t: &Transfer, ctx: &ToolContext) -> Result<(), String> {
    if t.case_only || !t.overwrite || !t.to.exists() {
        return Ok(());
    }
    if ctx.use_trash {
        trash::delete(&t.to).map_err(|e| e.to_string())
    } else {
        std::fs::remove_file(&t.to).map_err(|e| e.to_string())
    }
}

fn make_parent(p: &Path) -> Result<(), String> {
    match p.parent() {
        Some(parent) => std::fs::create_dir_all(parent)
            .map_err(|e| format!("não foi possível criar a pasta de destino: {e}")),
        None => Ok(()),
    }
}

const REPLACING: &str = " (substituindo o arquivo que já existe, que vai para a Lixeira)";

pub struct FsMove;
#[async_trait]
impl Tool for FsMove {
    fn name(&self) -> &str {
        "fs_move"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "fs_move",
            "Move ou renomeia um arquivo ou pasta dentro das pastas do usuário. Se \"to\" for uma \
             pasta que já existe, o item vai para dentro dela. Nunca substitui o que já existe, \
             a menos que overwrite seja true (o arquivo antigo vai para a Lixeira). Pede \
             autorização.",
            json!({"type":"object","properties":{"from":{"type":"string","description":"Arquivo ou pasta de origem"},"to":{"type":"string","description":"Novo caminho ou pasta de destino"},"overwrite":{"type":"boolean","description":"Substituir um arquivo que já existe no destino"}},"required":["from","to"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let t = transfer(args, ctx, false)?;
        let verb = if t.from.parent() == t.to.parent() {
            "Renomear"
        } else {
            "Mover"
        };
        let replace = if t.overwrite && !t.case_only && t.to.exists() {
            REPLACING
        } else {
            ""
        };
        let size = folder_size(&t.from);
        Ok(write_intent(
            &t.to,
            ctx,
            format!("{} → {}", t.from.display(), t.to.display()),
            format!(
                "{verb} {}{size} para {}{replace}",
                t.from.display(),
                t.to.display()
            ),
        ))
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let t = match transfer(args, ctx, false) {
            Ok(t) => t,
            Err(e) => return ToolOutput::err(e),
        };
        // Both ends of a move inside a project come back with "Desfazer".
        for f in [&t.from, &t.to] {
            if f.is_file() || !f.exists() {
                if let Err(e) = ctx.checkpoint(f) {
                    return ToolOutput::err(e);
                }
            }
        }
        if let Err(e) = clear_target(&t, ctx).and_then(|()| make_parent(&t.to)) {
            return ToolOutput::err(format!("não foi possível mover: {e}"));
        }
        let moved = match std::fs::rename(&t.from, &t.to) {
            Ok(()) => Ok(()),
            // Another disk: copy, then the original goes to the Recycle Bin.
            Err(e) if !t.case_only && crosses_devices(&e) => {
                let (from, to, trash) = (t.from.clone(), t.to.clone(), ctx.use_trash);
                tokio::task::spawn_blocking(move || move_by_copy(&from, &to, COPY_LIMITS, trash))
                    .await
                    .unwrap_or_else(|_| Err("a cópia foi interrompida".into()))
                    .map(|_| ())
            }
            Err(e) => Err(e.to_string()),
        };
        match moved {
            Ok(()) => {
                ctx.changed(&t.from);
                ctx.changed(&t.to);
                ToolOutput::ok(
                    format!("Moveu para {}", t.to.display()),
                    format!("ok: {} → {}", t.from.display(), t.to.display()),
                )
            }
            Err(e) => ToolOutput::err(format!("não foi possível mover: {e}")),
        }
    }
}

pub struct FsCopy;
#[async_trait]
impl Tool for FsCopy {
    fn name(&self) -> &str {
        "fs_copy"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "fs_copy",
            "Copia um arquivo ou pasta para dentro das pastas do usuário (até 2000 arquivos e \
             1 GB por vez). Se \"to\" for uma pasta que já existe, a cópia vai para dentro dela. \
             Nunca substitui o que já existe, a menos que overwrite seja true. Pede autorização.",
            json!({"type":"object","properties":{"from":{"type":"string","description":"Arquivo ou pasta de origem"},"to":{"type":"string","description":"Caminho da cópia ou pasta de destino"},"overwrite":{"type":"boolean","description":"Substituir um arquivo que já existe no destino"}},"required":["from","to"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let t = transfer(args, ctx, true)?;
        measure(&t.from, COPY_LIMITS)?;
        let what = folder_size(&t.from);
        let replace = if t.overwrite && t.to.exists() {
            REPLACING
        } else {
            ""
        };
        Ok(write_intent(
            &t.to,
            ctx,
            format!("{} → {}", t.from.display(), t.to.display()),
            format!(
                "Copiar {}{what} para {}{replace}",
                t.from.display(),
                t.to.display()
            ),
        ))
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let t = match transfer(args, ctx, true) {
            Ok(t) => t,
            Err(e) => return ToolOutput::err(e),
        };
        if t.to.is_file() || !t.to.exists() {
            if let Err(e) = ctx.checkpoint(&t.to) {
                return ToolOutput::err(e);
            }
        }
        let (from, to) = (t.from.clone(), t.to.clone());
        if let Err(e) = measure(&from, COPY_LIMITS) {
            return ToolOutput::err(format!("não foi possível copiar: {e}"));
        }
        if let Err(e) = clear_target(&t, ctx).and_then(|()| make_parent(&to)) {
            return ToolOutput::err(format!("não foi possível copiar: {e}"));
        }
        let r = tokio::task::spawn_blocking(move || copy_fresh(&from, &to, COPY_LIMITS))
            .await
            .unwrap_or_else(|_| Err("a cópia foi interrompida".into()));
        if r.is_ok() {
            ctx.changed(&t.to);
        }
        match r {
            Ok(st) => ToolOutput::ok(
                format!("Copiou para {}", t.to.display()),
                format!(
                    "ok: {} → {} ({} arquivo(s), {} bytes){}",
                    t.from.display(),
                    t.to.display(),
                    st.files,
                    st.bytes,
                    if st.skipped > 0 {
                        format!(
                            "; {} item(ns) não copiado(s): atalhos ou links, áreas protegidas \
                             ou arquivos que estão só na nuvem",
                            st.skipped
                        )
                    } else {
                        String::new()
                    }
                ),
            ),
            Err(e) => ToolOutput::err(format!("não foi possível copiar: {e}")),
        }
    }
}

pub struct FsMkdir;
#[async_trait]
impl Tool for FsMkdir {
    fn name(&self) -> &str {
        "fs_mkdir"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "fs_mkdir",
            "Cria uma pasta (e as pastas intermediárias que faltarem) dentro das pastas do \
             usuário. Pede autorização.",
            json!({"type":"object","properties":{"path":{"type":"string","description":"Pasta a criar, ex.: ~/Documentos/Projetos/2026"}},"required":["path"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let p = ctx
            .writable(arg(args, "path")?)
            .map_err(|e| e.to_string())?;
        if p.is_dir() {
            return Err(format!("a pasta {} já existe", p.display()));
        }
        if p.exists() {
            return Err(format!("já existe um arquivo chamado {}", p.display()));
        }
        Ok(write_intent(
            &p,
            ctx,
            p.display().to_string(),
            format!("Criar a pasta {}", p.display()),
        ))
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let Ok(p) = ctx.writable(arg(args, "path").unwrap_or("")) else {
            return ToolOutput::err("destino inválido");
        };
        match std::fs::create_dir_all(&p) {
            Ok(()) => ToolOutput::ok(
                format!("Criou a pasta {}", p.display()),
                format!("ok: pasta {} criada", p.display()),
            ),
            Err(e) => ToolOutput::err(format!("não foi possível criar a pasta: {e}")),
        }
    }
}

/// Where a search starts when the model gives no folder: the project, or
/// the home folder.
pub(crate) fn default_root(ctx: &ToolContext) -> &'static str {
    if ctx.project.is_some() {
        "."
    } else {
        "~"
    }
}

// ---------------------------------------------------------- programs

/// Installs can take long (download + installer); the user can press Stop.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(60);

/// A winget package id ("Mozilla.Firefox", "VideoLAN.VLC", "7zip.7zip").
fn valid_package_id(id: &str) -> bool {
    (3..=100).contains(&id.len())
        && id.contains('.')
        && !id.starts_with(['.', '-'])
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

/// winget's console output without progress bars and spinners.
fn clean_winget(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .lines()
        // A progress bar redraws itself after '\r': keep the last state.
        .map(|l| l.rsplit('\r').next().unwrap_or("").trim_end())
        .filter(|l| {
            let t = l.trim();
            !t.is_empty()
                && !t.starts_with(['█', '▒'])
                && !t.chars().all(|c| matches!(c, '-' | '\\' | '|' | '/' | ' '))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Runs `winget` with `args`: its exit code and cleaned output.
async fn winget(
    args: &[&str],
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<(i32, String), String> {
    let mut c = tokio::process::Command::new("winget");
    c.args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    let out = tokio::select! {
        _ = cancel.cancelled() => return Err("cancelado".into()),
        r = tokio::time::timeout(timeout, c.output()) => r,
    };
    match out {
        Err(_) => Err(format!(
            "o winget passou de {} minutos e foi interrompido",
            timeout.as_secs() / 60
        )),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Err(
            "o Windows deste PC não tem o winget (Instalador de Aplicativos da Microsoft Store)"
                .into(),
        ),
        Ok(Err(e)) => Err(format!("não foi possível executar o winget: {e}")),
        Ok(Ok(o)) => {
            let mut text = clean_winget(&o.stdout);
            let err = clean_winget(&o.stderr);
            if !err.is_empty() {
                text.push('\n');
                text.push_str(&err);
            }
            Ok((o.status.code().unwrap_or(-1), text))
        }
    }
}

fn windows_only() -> Result<(), String> {
    if cfg!(windows) {
        Ok(())
    } else {
        Err("instalar programas pelo BURO por enquanto só funciona no Windows".into())
    }
}

pub struct AppSearch;
#[async_trait]
impl Tool for AppSearch {
    fn name(&self) -> &str {
        "app_search"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "app_search",
            "Procura um programa no catálogo oficial do Windows (winget) e devolve nome, ID e \
             versão. Use antes de app_install para achar o ID exato.",
            json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        windows_only()?;
        if ctx.internet == InternetLevel::Off {
            return Err("a internet está desligada nas configurações do BURO".into());
        }
        let q = arg(args, "query")?;
        if q.len() > 100 || q.chars().any(char::is_control) {
            return Err("nome de programa inválido".into());
        }
        Ok(Intent {
            permission: Permission::NetworkInternet,
            target: q.into(),
            summary: format!("Procurando o programa \"{q}\""),
        })
    }
    async fn run(
        &self,
        args: &Value,
        _ctx: &ToolContext,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        let q = arg(args, "query").unwrap_or("");
        let run = winget(
            &[
                "search",
                q,
                "--source",
                "winget",
                "--count",
                "10",
                "--accept-source-agreements",
                "--disable-interactivity",
            ],
            SEARCH_TIMEOUT,
            cancel,
        )
        .await;
        match run {
            Err(e) => ToolOutput::err(e),
            Ok((0, text)) => ToolOutput::ok(
                format!("Programas encontrados para \"{q}\""),
                format!(
                    "Resultado do catálogo winget (a coluna ID é o que app_install recebe):\n{text}"
                ),
            ),
            Ok((_, text)) => ToolOutput::err(format!(
                "nenhum programa encontrado para \"{q}\" no catálogo winget. {}",
                text.lines().last().unwrap_or("")
            )),
        }
    }
}

pub struct AppInstall;
#[async_trait]
impl Tool for AppInstall {
    fn name(&self) -> &str {
        "app_install"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "app_install",
            "Instala um programa do catálogo oficial do Windows (winget) pelo ID exato achado com \
             app_search. Sempre pede autorização ao usuário. Pode levar vários minutos.",
            json!({"type":"object","properties":{"id":{"type":"string","description":"ID winget, ex.: VideoLAN.VLC"}},"required":["id"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        windows_only()?;
        if ctx.internet == InternetLevel::Off {
            return Err(
                "instalar precisa de internet, que está desligada nas configurações".into(),
            );
        }
        let id = arg(args, "id")?.trim();
        if !valid_package_id(id) {
            return Err(format!(
                "\"{id}\" não é um ID do winget; use app_search para achar o ID exato"
            ));
        }
        Ok(Intent {
            permission: Permission::SoftwareInstall,
            target: id.into(),
            summary: format!(
                "Instalar o programa {id} do catálogo oficial do Windows (winget). \
                 O Windows pode pedir confirmação de administrador."
            ),
        })
    }
    async fn run(
        &self,
        args: &Value,
        _ctx: &ToolContext,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        let id = arg(args, "id").unwrap_or("").trim().to_string();
        let install = winget(
            &[
                "install",
                "--id",
                &id,
                "--exact",
                "--source",
                "winget",
                "--silent",
                "--accept-package-agreements",
                "--accept-source-agreements",
                "--disable-interactivity",
            ],
            INSTALL_TIMEOUT,
            cancel,
        )
        .await;
        let (code, text) = match install {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(e),
        };
        // Whatever winget said, check that the program is really there.
        let listed = winget(
            &[
                "list",
                "--id",
                &id,
                "--exact",
                "--accept-source-agreements",
                "--disable-interactivity",
            ],
            SEARCH_TIMEOUT,
            cancel,
        )
        .await
        .is_ok_and(|(c, t)| c == 0 && t.to_lowercase().contains(&id.to_lowercase()));
        let tail: String = text
            .lines()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        if listed {
            ToolOutput::ok(
                format!("{id} está instalado"),
                format!("CONFIRMADO: {id} aparece entre os programas instalados.\nSaída do winget:\n{tail}"),
            )
        } else {
            ToolOutput::err(format!(
                "a instalação de {id} não se confirmou (código {code}). Saída do winget: {tail}"
            ))
        }
    }
}

// ----------------------------------------------------------------- web

pub struct WebSearch;
#[async_trait]
impl Tool for WebSearch {
    fn name(&self) -> &str {
        "web_search"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "web_search",
            "Pesquisa na internet e devolve títulos, links e trechos.",
            json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}),
        )
    }
    fn untrusted_origin(&self, _args: &Value) -> Option<String> {
        Some("pesquisa na web".into())
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        if ctx.internet == InternetLevel::Off {
            return Err("a internet está desligada nas configurações do BURO".into());
        }
        let q = arg(args, "query")?;
        Ok(Intent {
            permission: Permission::NetworkInternet,
            target: q.into(),
            summary: format!("Pesquisando \"{q}\""),
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let q = arg(args, "query").unwrap_or("");
        let mut lines = Vec::new();
        for p in &ctx.search {
            match p.search(q, 5).await {
                Ok(r) => lines.extend(
                    r.into_iter()
                        .map(|r| format!("- {} — {}\n  {}", r.title, r.url, r.snippet)),
                ),
                Err(e) => lines.push(format!("({}: {e})", p.name())),
            }
        }
        ToolOutput::ok(
            format!("{} resultado(s) para \"{q}\"", lines.len()),
            lines.join("\n"),
        )
    }
}

pub struct WebFetch;
#[async_trait]
impl Tool for WebFetch {
    fn name(&self) -> &str {
        "web_fetch"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "web_fetch",
            "Abre uma página da web e devolve o texto dela.",
            json!({"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}),
        )
    }
    fn untrusted_origin(&self, args: &Value) -> Option<String> {
        Some(format!("página {}", arg(args, "url").unwrap_or("")))
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        if ctx.internet != InternetLevel::Full {
            return Err("abrir páginas exige o acesso à internet \"Total\"".into());
        }
        let url = arg(args, "url")?;
        if !buro_web::is_public_http_url(url) {
            return Err("só endereços públicos http(s)".into());
        }
        Ok(Intent {
            permission: Permission::BrowserNavigate,
            target: url.into(),
            summary: format!("Abrindo {url}"),
        })
    }
    async fn run(&self, args: &Value, _ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let url = arg(args, "url").unwrap_or("");
        match buro_web::fetch_page_text(&buro_web::client(), url, 8000).await {
            // Wrapped (and checked for orders) by the runner.
            Ok(t) => ToolOutput::ok(format!("Leu {url}"), t),
            Err(e) => ToolOutput::err(format!("não foi possível abrir: {e}")),
        }
    }
}

/// The shared BURO browser window, when the app provides one.
pub type Browser = std::sync::Arc<buro_browser::SharedBrowser>;

fn need_browser(ctx: &ToolContext) -> Result<(), String> {
    if ctx.internet != InternetLevel::Full {
        return Err("usar o navegador exige o acesso à internet \"Total\" (botão do globo)".into());
    }
    if ctx.browser.is_none() || buro_browser::find_browser().is_none() {
        return Err("nenhum navegador Edge ou Chrome disponível".into());
    }
    Ok(())
}

/// What the page tools return is written by the site.
const BROWSER_PAGE: &str = "página aberta no navegador";

/// Interactive elements of the last page the agent read, as `[n] tag
/// label`. There is one BURO browser, shared by every run, so one list:
/// the approval card says what `[n]` is, and clicks on a buy button are
/// recognised.
static PAGE_ELEMENTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn remember_elements(elements: Vec<String>) {
    if let Ok(mut e) = PAGE_ELEMENTS.lock() {
        *e = elements;
    }
}

/// `tag label` of element `[n]` in `elements` (control tokens removed:
/// the label is the page's text).
fn element_in(elements: &[String], n: u32) -> Option<String> {
    let prefix = format!("[{n}] ");
    elements
        .iter()
        .find_map(|e| e.strip_prefix(&prefix))
        .map(crate::untrusted::neutralize)
}

fn page_element(n: u32) -> Result<String, String> {
    PAGE_ELEMENTS
        .lock()
        .ok()
        .and_then(|e| element_in(&e, n))
        .ok_or_else(|| {
            format!("o elemento [{n}] não está na última leitura da página; leia de novo com browser_read")
        })
}

/// Whether an element buys, pays or takes card data. Such a click needs
/// the payments permission, which BURO keeps blocked.
pub fn looks_like_payment(element: &str) -> bool {
    let folded: String = element
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' => 'a',
            'é' | 'ê' => 'e',
            'í' => 'i',
            'ó' | 'ô' | 'õ' => 'o',
            'ú' => 'u',
            'ç' => 'c',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        })
        .collect();
    let words: Vec<&str> = folded.split_whitespace().collect();
    let joined = format!(" {} ", words.join(" "));
    const WORDS: &[&str] = &[
        "comprar",
        "compre",
        "pagar",
        "pague",
        "pagamento",
        "checkout",
        "assinar",
        "buy",
        "purchase",
        "pay",
        "cvv",
        "cvc",
        "cardnumber",
    ];
    const PHRASES: &[&str] = &[
        "finalizar compra",
        "finalizar pedido",
        "fechar pedido",
        "concluir compra",
        "confirmar compra",
        "confirmar pedido",
        "place order",
        "numero do cartao",
        "card number",
        "cc number",
        "cc csc",
        "codigo de seguranca",
    ];
    words.iter().any(|w| WORDS.contains(w))
        || PHRASES.iter().any(|p| joined.contains(&format!(" {p} ")))
}

/// browser_click: the card names what is clicked.
fn click_intent(n: u32, element: &str) -> Intent {
    Intent {
        permission: if looks_like_payment(element) {
            Permission::Payments
        } else {
            Permission::BrowserInput
        },
        target: format!("[{n}] {element}"),
        summary: format!("Clicar em [{n}] {element}"),
    }
}

/// browser_type: the typed text is shown on the card only (never in the
/// audit target, which is kept and reaches the phone); passwords not even
/// there.
fn type_intent(n: u32, element: &str, text: &str) -> Intent {
    let count = text.chars().count();
    let shown: String = if element.starts_with("input:password") {
        "•".repeat(count.min(12))
    } else {
        text.chars().take(80).collect()
    };
    Intent {
        permission: if looks_like_payment(element) {
            Permission::Payments
        } else {
            Permission::BrowserInput
        },
        target: format!("[{n}] {element} ({count} caracteres)"),
        summary: format!("Digitar \"{shown}\" em [{n}] {element}"),
    }
}

/// After an action: the page as text for the model plus a screenshot.
async fn page_result(ctx: &ToolContext, summary: String) -> ToolOutput {
    let Some(browser) = ctx.browser.clone() else {
        return ToolOutput::err("navegador indisponível");
    };
    // The refs of the page before this action no longer apply.
    remember_elements(Vec::new());
    let r = browser
        .if_open(|b| {
            Box::pin(async move {
                let snap = b.snapshot().await?;
                let frame = b.frame().await.ok();
                Ok((snap, frame))
            })
        })
        .await;
    match r {
        Some(Ok((snap, frame))) => {
            remember_elements(snap.elements.clone());
            let mut o = ToolOutput::ok(summary, snap.for_model());
            if let Some(f) = frame {
                if std::fs::create_dir_all(&ctx.artifacts_dir).is_ok() {
                    let path = ctx
                        .artifacts_dir
                        .join(format!("pagina-{}.jpg", uuid::Uuid::new_v4()));
                    if std::fs::write(&path, &f.jpeg).is_ok() {
                        o.images.push(path);
                    }
                }
            }
            o
        }
        Some(Err(e)) => ToolOutput::err(e.to_string()),
        None => ToolOutput::err("o navegador está fechado; use browser_open"),
    }
}

fn arg_ref(args: &Value) -> Result<u32, String> {
    args.get("ref")
        .and_then(|v| {
            v.as_u64().or_else(|| {
                v.as_str()
                    .and_then(|s| s.trim_matches(['[', ']']).parse().ok())
            })
        })
        .map(|n| n as u32)
        .filter(|n| *n > 0)
        .ok_or_else(|| "parâmetro obrigatório ausente: ref (número do elemento)".to_string())
}

pub struct BrowserOpen;
#[async_trait]
impl Tool for BrowserOpen {
    fn name(&self) -> &str {
        "browser_open"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "browser_open",
            "Abre um endereço no navegador do BURO (o usuário acompanha no painel Navegador do app) e devolve o texto \
             da página com os elementos numerados para clicar ou digitar. Use para qualquer site.",
            json!({"type":"object","properties":{"url":{"type":"string","description":"endereço completo, ex.: https://www.youtube.com"}},"required":["url"]}),
        )
    }
    fn untrusted_origin(&self, _args: &Value) -> Option<String> {
        Some(BROWSER_PAGE.into())
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        need_browser(ctx)?;
        let mut url = arg(args, "url")?.trim().to_string();
        if !url.contains("://") {
            url = format!("https://{url}");
        }
        if !buro_web::is_public_http_url(&url) {
            return Err("só endereços públicos http(s)".into());
        }
        Ok(Intent {
            permission: Permission::BrowserNavigate,
            target: url.clone(),
            summary: format!("Abrindo {url} no navegador"),
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let mut url = arg(args, "url").unwrap_or("").trim().to_string();
        if !url.contains("://") {
            url = format!("https://{url}");
        }
        let Some(browser) = ctx.browser.clone() else {
            return ToolOutput::err("navegador indisponível");
        };
        let u = url.clone();
        if let Err(e) = browser
            .with(move |b| Box::pin(async move { b.navigate(&u).await }))
            .await
        {
            return ToolOutput::err(e.to_string());
        }
        page_result(ctx, format!("Abriu {url}")).await
    }
}

pub struct BrowserRead;
#[async_trait]
impl Tool for BrowserRead {
    fn name(&self) -> &str {
        "browser_read"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "browser_read",
            "Lê de novo a página aberta no navegador do BURO (texto e elementos numerados).",
            json!({"type":"object","properties":{}}),
        )
    }
    fn untrusted_origin(&self, _args: &Value) -> Option<String> {
        Some(BROWSER_PAGE.into())
    }
    fn intent(&self, _args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        need_browser(ctx)?;
        Ok(Intent {
            permission: Permission::BrowserNavigate,
            target: "página atual".into(),
            summary: "Lendo a página".into(),
        })
    }
    async fn run(&self, _args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        page_result(ctx, "Leu a página".into()).await
    }
}

pub struct BrowserClick;
#[async_trait]
impl Tool for BrowserClick {
    fn name(&self) -> &str {
        "browser_click"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "browser_click",
            "Clica no elemento [ref] da última leitura da página (link, botão, aba…).",
            json!({"type":"object","properties":{"ref":{"type":"integer"}},"required":["ref"]}),
        )
    }
    fn untrusted_origin(&self, _args: &Value) -> Option<String> {
        Some(BROWSER_PAGE.into())
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        need_browser(ctx)?;
        let n = arg_ref(args)?;
        Ok(click_intent(n, &page_element(n)?))
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let Ok(n) = arg_ref(args) else {
            return ToolOutput::err("ref inválido");
        };
        let Some(browser) = ctx.browser.clone() else {
            return ToolOutput::err("navegador indisponível");
        };
        match browser
            .if_open(move |b| Box::pin(async move { b.click(n).await }))
            .await
        {
            Some(Ok(())) => page_result(ctx, format!("Clicou em [{n}]")).await,
            Some(Err(e)) => ToolOutput::err(e.to_string()),
            None => ToolOutput::err("o navegador está fechado; use browser_open"),
        }
    }
}

pub struct BrowserType;
#[async_trait]
impl Tool for BrowserType {
    fn name(&self) -> &str {
        "browser_type"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "browser_type",
            "Digita um texto no campo [ref] da página (substitui o conteúdo). submit=true aperta Enter depois \
             (por exemplo para pesquisar).",
            json!({"type":"object","properties":{"ref":{"type":"integer"},"text":{"type":"string"},"submit":{"type":"boolean"}},"required":["ref","text"]}),
        )
    }
    fn untrusted_origin(&self, _args: &Value) -> Option<String> {
        Some(BROWSER_PAGE.into())
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        need_browser(ctx)?;
        let n = arg_ref(args)?;
        let text = args.get("text").and_then(Value::as_str).unwrap_or_default();
        if text.chars().count() > 2000 {
            return Err("texto longo demais (máximo 2.000 caracteres)".into());
        }
        Ok(type_intent(n, &page_element(n)?, text))
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let Ok(n) = arg_ref(args) else {
            return ToolOutput::err("ref inválido");
        };
        let text = args
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let submit = args.get("submit").and_then(Value::as_bool).unwrap_or(false);
        let Some(browser) = ctx.browser.clone() else {
            return ToolOutput::err("navegador indisponível");
        };
        match browser
            .if_open(move |b| Box::pin(async move { b.type_into(n, &text, submit).await }))
            .await
        {
            Some(Ok(())) => page_result(ctx, format!("Digitou no campo [{n}]")).await,
            Some(Err(e)) => ToolOutput::err(e.to_string()),
            None => ToolOutput::err("o navegador está fechado; use browser_open"),
        }
    }
}

pub struct BrowserScroll;
#[async_trait]
impl Tool for BrowserScroll {
    fn name(&self) -> &str {
        "browser_scroll"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "browser_scroll",
            "Rola a página: direction \"down\" (padrão), \"up\" ou \"back\" (voltar à página anterior).",
            json!({"type":"object","properties":{"direction":{"type":"string","enum":["down","up","back"]}}}),
        )
    }
    fn untrusted_origin(&self, _args: &Value) -> Option<String> {
        Some(BROWSER_PAGE.into())
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        need_browser(ctx)?;
        let d = args
            .get("direction")
            .and_then(Value::as_str)
            .unwrap_or("down");
        Ok(Intent {
            permission: Permission::BrowserNavigate,
            target: "página atual".into(),
            summary: match d {
                "up" => "Rolando a página para cima".into(),
                "back" => "Voltando à página anterior".into(),
                _ => "Rolando a página para baixo".into(),
            },
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let d = args
            .get("direction")
            .and_then(Value::as_str)
            .unwrap_or("down")
            .to_string();
        let Some(browser) = ctx.browser.clone() else {
            return ToolOutput::err("navegador indisponível");
        };
        let r = browser
            .if_open(move |b| {
                Box::pin(async move {
                    match d.as_str() {
                        "up" => b.scroll(-700.0).await,
                        "back" => b.history(-1).await,
                        _ => b.scroll(700.0).await,
                    }
                })
            })
            .await;
        match r {
            Some(Ok(())) => page_result(ctx, "Rolou a página".into()).await,
            Some(Err(e)) => ToolOutput::err(e.to_string()),
            None => ToolOutput::err("o navegador está fechado; use browser_open"),
        }
    }
}

// ---------------------------------------------------------- documents

/// Makes a Word, Excel, PowerPoint or PDF file from Markdown (see
/// `buro-documents`): nothing has to be installed and nothing in the file
/// runs.
pub struct FsDocument;

/// Where a document named without a folder goes: the Documents folder
/// (inside a project, the project folder).
fn document_target(ctx: &ToolContext, input: &str) -> Result<PathBuf, String> {
    let bare = !input.contains(['/', '\\']) && !input.starts_with('~');
    let input = if bare && ctx.project.is_none() {
        ctx.home.join("Documents").join(input).display().to_string()
    } else {
        input.to_string()
    };
    let p = ctx.writable(&input).map_err(|e| e.to_string())?;
    if p.is_dir() {
        return Err("o destino é uma pasta".into());
    }
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default();
    buro_documents::Kind::from_extension(ext).map_err(|e| e.to_string())?;
    Ok(p)
}

/// The document's Markdown: "" only for a workbook with `sheets` in its
/// place (the other formats leave them out). Anything that is not text is an
/// error, never an empty document.
fn document_text(args: &Value, kind: buro_documents::Kind) -> Result<&str, String> {
    let absent = args.get("content").is_none_or(Value::is_null);
    let sheets = args.get("sheets").is_some_and(Value::is_array);
    if absent && sheets && kind == buro_documents::Kind::Excel {
        return Ok("");
    }
    text_arg(args, "content")
}

/// `sheets: [{name, rows: [[…]]}]` given directly for a workbook.
fn sheets_arg(args: &Value) -> Vec<buro_documents::Sheet> {
    let cell = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    args.get("sheets")
        .and_then(Value::as_array)
        .map(|sheets| {
            sheets
                .iter()
                .map(|s| buro_documents::Sheet {
                    name: s
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    rows: s
                        .get("rows")
                        .and_then(Value::as_array)
                        .map(|rows| {
                            rows.iter()
                                .map(|r| {
                                    r.as_array()
                                        .map(|c| c.iter().map(cell).collect())
                                        .unwrap_or_default()
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

#[async_trait]
impl Tool for FsDocument {
    fn name(&self) -> &str {
        "fs_document"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "fs_document",
            "Cria um documento de verdade: Word (.docx), Excel (.xlsx), PowerPoint (.pptx) ou              PDF (.pdf), escolhido pela extensão do path. Escreva o conteúdo em Markdown:              # títulos, parágrafos, listas (- ou 1.), tabelas (| a | b |), **negrito**.              Planilha: cada tabela vira uma aba (nomeada pelo título acima dela); números como              1.234,56, R$ 10,00 e 12% viram números, e fórmulas como =SOMA(B2:B5) funcionam.              Apresentação: um # título vira a capa e cada ## vira um slide com seus tópicos.              Só o nome do arquivo (sem pasta) salva em Documentos. Pede autorização.",
            json!({"type":"object","properties":{
                "path":{"type":"string","description":"ex.: relatorio.docx, Documentos/vendas.xlsx"},
                "content":{"type":"string","description":"o documento em Markdown"},
                "title":{"type":"string"},
                "sheets":{"type":"array","description":"opcional, só planilhas: [{name, rows:[[...]]}] em vez de tabelas no content","items":{"type":"object"}}
            },"required":["path"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let p = document_target(ctx, arg(args, "path")?)?;
        let kind = buro_documents::Kind::from_extension(
            p.extension().and_then(|e| e.to_str()).unwrap_or_default(),
        )
        .map_err(|e| e.to_string())?;
        document_text(args, kind)?;
        let verb = if p.exists() { "Substituir" } else { "Criar" };
        Ok(Intent {
            permission: Permission::FilesystemWrite,
            target: p.display().to_string(),
            summary: format!("{verb} {} {}", kind.label(), p.display()),
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        let p = match document_target(ctx, arg(args, "path").unwrap_or("")) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        let Ok(kind) = buro_documents::Kind::from_extension(
            p.extension().and_then(|e| e.to_str()).unwrap_or_default(),
        ) else {
            return ToolOutput::err("formato não suportado");
        };
        let markdown = match document_text(args, kind) {
            Ok(t) => t.to_string(),
            Err(e) => return ToolOutput::err(e),
        };
        let src = buro_documents::Source {
            title: args
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_string),
            markdown,
            sheets: sheets_arg(args),
        };
        let bytes =
            match tokio::task::spawn_blocking(move || buro_documents::render(kind, &src)).await {
                Ok(Ok(b)) => b,
                Ok(Err(e)) => return ToolOutput::err(e.to_string()),
                Err(_) => return ToolOutput::err("não foi possível montar o documento"),
            };
        if let Some(parent) = p.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                return ToolOutput::err(format!("não foi possível criar a pasta: {e}"));
            }
        }
        match ctx.save(&p, &bytes, || crate::atomic::replace(&p, &bytes)) {
            Ok(note) => ToolOutput {
                file: Some(FileWritten {
                    path: p.clone(),
                    how: Wrote::Whole,
                    after: crate::history::fingerprint(&bytes),
                }),
                ..ToolOutput::ok(
                    format!("Criou {} {}{note}", kind.label(), shown(ctx, &p)),
                    format!("ok: {} bytes em {}{note}", bytes.len(), p.display()),
                )
            },
            Err(e) => ToolOutput::err(e),
        }
    }
}

fn builtin_group(name: &str) -> &'static str {
    match name.split('_').next().unwrap_or_default() {
        "fs" => "files",
        "shell" => "shell",
        "app" => "apps",
        "web" => "web",
        "browser" => "browser",
        _ => "other",
    }
}

/// Whether a built-in tool can work at the internet access set in BURO:
/// searching and installing need the internet on, reading pages and the
/// browser need "Total". Other tools (and MCP servers' tools, whatever
/// their names) do not depend on it here.
pub fn usable_at(tool: &ToolInfo, internet: InternetLevel) -> bool {
    if tool.source != ToolSource::BuiltIn {
        return true;
    }
    match tool.name.as_str() {
        "web_search" | "app_search" | "app_install" => internet != InternetLevel::Off,
        "web_fetch" => internet == InternetLevel::Full,
        n if builtin_group(n) == "browser" => internet == InternetLevel::Full,
        _ => true,
    }
}

/// The built-in tool set.
pub fn default_tools() -> ToolRegistry {
    let mut r = ToolRegistry::default();
    let builtins: [Arc<dyn Tool>; 21] = [
        Arc::new(FsList),
        Arc::new(FsRead),
        Arc::new(FsSearch),
        Arc::new(FsGrep),
        Arc::new(FsWrite),
        Arc::new(FsEdit),
        Arc::new(FsDocument),
        Arc::new(FsMkdir),
        Arc::new(FsMove),
        Arc::new(FsCopy),
        Arc::new(FsDelete),
        Arc::new(ShellRun),
        Arc::new(AppSearch),
        Arc::new(AppInstall),
        Arc::new(WebSearch),
        Arc::new(WebFetch),
        Arc::new(BrowserOpen),
        Arc::new(BrowserRead),
        Arc::new(BrowserClick),
        Arc::new(BrowserType),
        Arc::new(BrowserScroll),
    ];
    for t in builtins {
        r.tools.push(t);
    }
    r
}

/// What the router needs to know about a tool to choose it for a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    pub group: String,
    pub source: ToolSource,
}

/// The single list of tools the agent can use: built-in tools, tools of
/// connected MCP servers and, later, skills. Every one of them runs through
/// the same path (intent → PermissionsEngine → approval → run), whatever
/// its origin.
#[derive(Clone, Default)]
pub struct ToolRegistry {
    tools: Vec<Arc<dyn Tool>>,
    /// Tools that exist but were not chosen for this request ([`Self::only`]).
    hidden: Vec<Arc<dyn Tool>>,
}

impl ToolRegistry {
    /// Adds a tool. Names are unique: a second tool with the same name is
    /// refused, so an external server can never shadow a built-in tool.
    pub fn register(&mut self, tool: Arc<dyn Tool>) -> Result<(), String> {
        let name = tool.name().to_string();
        if !valid_tool_name(&name) {
            return Err(format!("nome de ferramenta inválido: {name}"));
        }
        if self.get(&name).is_some() || self.hidden.iter().any(|t| t.name() == name) {
            return Err(format!("já existe uma ferramenta chamada {name}"));
        }
        self.tools.push(tool);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&Arc<dyn Tool>> {
        self.tools.iter().find(|t| t.name() == name)
    }

    pub fn len(&self) -> usize {
        self.tools.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<dyn Tool>> {
        self.tools.iter()
    }

    /// Function definitions for the model.
    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools.iter().map(|t| t.spec()).collect()
    }

    pub fn infos(&self) -> Vec<ToolInfo> {
        self.tools.iter().map(info).collect()
    }

    /// The tools named in `names`, in registry order. Only these are
    /// offered to the model; a call to any other tool is refused. The rest
    /// is kept aside, for a model that asks for one by name
    /// ([`Self::reveal`]).
    pub fn only(&self, names: &[String]) -> ToolRegistry {
        let (tools, rest): (Vec<_>, Vec<_>) = self
            .tools
            .iter()
            .cloned()
            .partition(|t| names.iter().any(|n| n == t.name()));
        ToolRegistry {
            tools,
            hidden: rest
                .into_iter()
                .chain(self.hidden.iter().cloned())
                .collect(),
        }
    }

    /// Puts a tool kept aside by [`Self::only`] on offer. It gains nothing
    /// else: its calls go through the same permission check. `None`: no such
    /// tool. `Some(false)`: it does not work at this internet access.
    pub fn reveal(&mut self, name: &str, internet: InternetLevel) -> Option<bool> {
        let i = self.hidden.iter().position(|t| t.name() == name)?;
        if !usable_at(&info(&self.hidden[i]), internet) {
            return Some(false);
        }
        let tool = self.hidden.remove(i);
        self.tools.push(tool);
        Some(true)
    }
}

fn info(t: &Arc<dyn Tool>) -> ToolInfo {
    ToolInfo {
        name: t.name().to_string(),
        description: t.spec().description,
        group: t.group(),
        source: t.source(),
    }
}

/// Function names every runtime accepts (OpenAI-style).
pub fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[cfg(test)]
mod browser_intent_tests {
    use super::*;

    fn page() -> Vec<String> {
        [
            "[1] a Ler mais",
            "[2] button Finalizar compra",
            "[3] input:password Senha",
            "[4] input:email E-mail",
            "[5] button Excluir conta",
            "[6] a PayPal: saiba mais",
        ]
        .map(String::from)
        .to_vec()
    }

    /// The card says what is clicked, not just "[5]".
    #[test]
    fn click_names_the_element() {
        let el = element_in(&page(), 5).unwrap();
        let i = click_intent(5, &el);
        assert_eq!(i.permission, Permission::BrowserInput);
        assert!(i.summary.contains("Excluir conta"), "{}", i.summary);
        assert!(element_in(&page(), 9).is_none());
        assert!(element_in(&page(), 1).is_some_and(|e| e == "a Ler mais"));
    }

    /// Buying is never a plain click: it needs the payments permission,
    /// which BURO keeps blocked.
    #[test]
    fn buy_buttons_and_card_fields_need_the_payments_permission() {
        let el = element_in(&page(), 2).unwrap();
        assert_eq!(click_intent(2, &el).permission, Permission::Payments);
        for e in [
            "button Comprar agora",
            "button Pagar com Pix",
            "input:text Número do cartão",
            "input:text cc-number",
            "button Place order",
            "button Checkout",
        ] {
            assert!(looks_like_payment(e), "{e}");
        }
        for e in ["a PayPal: saiba mais", "button Pesquisar", "a Ler mais"] {
            assert!(!looks_like_payment(e), "{e}");
        }
    }

    /// What is typed never goes to the audit target (kept, shown on the
    /// phone); a password is not shown on the card either.
    #[test]
    fn typed_text_stays_out_of_the_audit() {
        let el = element_in(&page(), 4).unwrap();
        let i = type_intent(4, &el, "ana@exemplo.com");
        assert!(!i.target.contains("ana@exemplo"), "{}", i.target);
        assert!(i.target.contains("15 caracteres"), "{}", i.target);
        assert!(i.summary.contains("ana@exemplo.com"));
        let el = element_in(&page(), 3).unwrap();
        let i = type_intent(3, &el, "MinhaSenha#2026");
        assert!(!i.target.contains("MinhaSenha"));
        assert!(!i.summary.contains("MinhaSenha"), "{}", i.summary);
    }
}
