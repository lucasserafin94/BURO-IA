//! Searching inside files: `fs_grep`.

use crate::tools::{arg, default_root, spec, Intent, Tool, ToolContext, ToolOutput, SKIP_DIRS};
use async_trait::async_trait;
use buro_permissions::Permission;
use buro_runtime::ToolSpec;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Limits of one `fs_grep`.
#[derive(Debug, Clone, Copy)]
pub struct GrepLimits {
    /// Most files read.
    pub files: usize,
    /// Larger files are skipped.
    pub file_bytes: u64,
    /// Most bytes read in all.
    pub total_bytes: u64,
    /// Most matching lines returned.
    pub results: usize,
}

pub const GREP_LIMITS: GrepLimits = GrepLimits {
    files: 3_000,
    file_bytes: 2 * 1024 * 1024,
    total_bytes: 100 * 1024 * 1024,
    results: 100,
};

/// Extensions never read by `fs_grep`: binaries, media, archives and
/// documents (their text is not plain; `fs_read` reads documents).
const BINARY_EXTS: &[&str] = &[
    "exe",
    "dll",
    "so",
    "dylib",
    "bin",
    "msi",
    "iso",
    "img",
    "zip",
    "7z",
    "rar",
    "gz",
    "tgz",
    "bz2",
    "xz",
    "png",
    "jpg",
    "jpeg",
    "gif",
    "bmp",
    "webp",
    "ico",
    "tif",
    "tiff",
    "heic",
    "mp3",
    "wav",
    "flac",
    "ogg",
    "m4a",
    "mp4",
    "mkv",
    "avi",
    "mov",
    "webm",
    "pdf",
    "doc",
    "docx",
    "xls",
    "xlsx",
    "ppt",
    "pptx",
    "odt",
    "ods",
    "odp",
    "gguf",
    "safetensors",
    "onnx",
    "pt",
    "db",
    "sqlite",
    "class",
    "jar",
    "pyc",
    "o",
    "obj",
    "lib",
    "a",
    "woff",
    "woff2",
    "ttf",
    "otf",
];

const GREP_LINE_CHARS: usize = 200;

#[derive(Debug, Default)]
pub struct GrepReport {
    /// `caminho:linha: trecho`
    pub hits: Vec<String>,
    pub files_read: usize,
    pub files_with_hits: usize,
    pub skipped_binary: usize,
    /// Files only in the cloud (OneDrive): reading them would download them.
    pub skipped_cloud: usize,
    /// Why the search stopped early, if it did.
    pub stopped: Option<&'static str>,
}

/// The line, or about `GREP_LINE_CHARS` characters of it around the match.
fn snippet(line: &str, lower: &str, q: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= GREP_LINE_CHARS {
        return line.trim().to_string();
    }
    let at = lower
        .find(q)
        .map(|b| lower[..b].chars().count())
        .unwrap_or(0);
    let start = at.saturating_sub(60).min(chars.len());
    let end = (start + GREP_LINE_CHARS).min(chars.len());
    let mut s: String = chars[start..end].iter().collect();
    if start > 0 {
        s.insert(0, '…');
    }
    if end < chars.len() {
        s.push('…');
    }
    s.trim().to_string()
}

fn grep_file(path: &Path, q: &str, limits: GrepLimits, r: &mut GrepReport, read_bytes: &mut u64) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if BINARY_EXTS.contains(&ext.as_str()) {
        r.skipped_binary += 1;
        return;
    }
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if crate::paths::is_cloud_only(&meta) {
        r.skipped_cloud += 1;
        return;
    }
    if meta.len() > limits.file_bytes {
        return;
    }
    if read_bytes.saturating_add(meta.len()) > limits.total_bytes {
        r.stopped = Some("limite de bytes lidos");
        return;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    *read_bytes += bytes.len() as u64;
    r.files_read += 1;
    if bytes.iter().take(8192).any(|b| *b == 0) {
        r.skipped_binary += 1;
        return;
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut found = false;
    for (n, line) in text.lines().enumerate() {
        let lower = line.to_lowercase();
        if lower.contains(q) {
            found = true;
            r.hits.push(format!(
                "{}:{}: {}",
                path.display(),
                n + 1,
                snippet(line, &lower, q)
            ));
            if r.hits.len() >= limits.results {
                r.stopped = Some("limite de resultados");
                break;
            }
        }
    }
    if found {
        r.files_with_hits += 1;
    }
}

/// Lines containing `query` (literal, case-insensitive) in the text files
/// under `root`, or in `root` itself when it is a file. Hidden and
/// protected entries, dependency folders and binaries are skipped.
pub fn grep_tree(
    root: &Path,
    query: &str,
    limits: GrepLimits,
    deadline: Instant,
    cancel: &CancellationToken,
) -> GrepReport {
    let q = query.to_lowercase();
    let mut r = GrepReport::default();
    let mut read_bytes = 0u64;
    if root.is_file() {
        grep_file(root, &q, limits, &mut r, &mut read_bytes);
        return r;
    }
    let mut stack = vec![(root.to_path_buf(), 0u32)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            if r.stopped.is_some() {
                return r;
            }
            if cancel.is_cancelled() {
                r.stopped = Some("cancelada");
                return r;
            }
            if Instant::now() > deadline {
                r.stopped = Some("limite de tempo");
                return r;
            }
            let name = e.file_name().to_string_lossy().to_lowercase();
            let path = e.path();
            if name.starts_with('.') || crate::paths::is_protected(&path) {
                continue;
            }
            let Ok(kind) = e.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth < 8 && !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push((path, depth + 1));
                }
            } else if kind.is_file() {
                if r.files_read >= limits.files {
                    r.stopped = Some("limite de arquivos lidos");
                    return r;
                }
                grep_file(&path, &q, limits, &mut r, &mut read_bytes);
            }
        }
    }
    r
}

fn grep_root(args: &Value, ctx: &ToolContext) -> Result<PathBuf, String> {
    ctx.readable(
        args.get("root")
            .and_then(Value::as_str)
            .unwrap_or(default_root(ctx)),
    )
    .map_err(|e| e.to_string())
}

pub struct FsGrep;
#[async_trait]
impl Tool for FsGrep {
    fn name(&self) -> &str {
        "fs_grep"
    }
    fn spec(&self) -> ToolSpec {
        spec(
            "fs_grep",
            "Procura um texto DENTRO do conteúdo dos arquivos de texto e de código de uma pasta \
             (padrão: pasta do usuário), sem diferenciar maiúsculas. Devolve arquivo, número da \
             linha e trecho. Não lê binários nem PDF/Office (para esses, use fs_read).",
            json!({"type":"object","properties":{"query":{"type":"string","description":"Texto exato a procurar"},"root":{"type":"string","description":"Pasta (ou arquivo) onde procurar"}},"required":["query"]}),
        )
    }
    /// The lines found were written by whoever made the files.
    fn untrusted_origin(&self, _args: &Value) -> Option<String> {
        Some("conteúdo de arquivos do computador".into())
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let q = arg(args, "query")?;
        let root = grep_root(args, ctx)?;
        if !root.exists() {
            return Err(format!("{} não existe", root.display()));
        }
        Ok(Intent {
            permission: Permission::FilesystemRead,
            target: root.display().to_string(),
            summary: format!(
                "Procurando o texto \"{q}\" dentro dos arquivos de {}",
                root.display()
            ),
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, cancel: &CancellationToken) -> ToolOutput {
        let q = arg(args, "query").unwrap_or("").to_string();
        let root = match grep_root(args, ctx) {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(e),
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        let cancel = cancel.clone();
        let r = tokio::task::spawn_blocking(move || {
            grep_tree(&root, &q, GREP_LIMITS, deadline, &cancel)
        })
        .await
        .unwrap_or_default();
        let mut head = format!(
            "{} ocorrência(s) em {} arquivo(s); {} arquivo(s) lido(s)",
            r.hits.len(),
            r.files_with_hits,
            r.files_read
        );
        if r.skipped_binary > 0 {
            head.push_str(&format!(", {} binário(s) ignorado(s)", r.skipped_binary));
        }
        if r.skipped_cloud > 0 {
            head.push_str(&format!(
                ", {} arquivo(s) só na nuvem ignorado(s)",
                r.skipped_cloud
            ));
        }
        if let Some(why) = r.stopped {
            head.push_str(&format!(" — a busca parou antes do fim ({why})"));
        }
        let body = if r.hits.is_empty() {
            format!("{head}\nnenhum resultado")
        } else {
            format!("{head}\n{}", r.hits.join("\n"))
        };
        ToolOutput::ok(format!("{} ocorrência(s)", r.hits.len()), body)
    }
}
