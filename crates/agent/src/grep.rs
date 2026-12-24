//! Searching inside files: `fs_grep`.

use crate::globs::{FileGlob, Ignored};
use crate::tools::{
    arg, default_root, int_arg, spec, Intent, Tool, ToolContext, ToolOutput, MAX_TOOL_OUTPUT,
    SKIP_DIRS,
};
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
    /// The hits with the lines around them (`caminho-linha- trecho`), when
    /// asked for.
    pub around: Vec<String>,
    pub files_read: usize,
    pub files_with_hits: usize,
    pub skipped_binary: usize,
    /// Files and folders left out by a `.gitignore`.
    pub ignored: usize,
    /// Files only in the cloud (OneDrive): reading them would download them.
    pub skipped_cloud: usize,
    /// Why the search stopped early, if it did.
    pub stopped: Option<&'static str>,
}

/// Most lines shown before and after each hit.
const MAX_CONTEXT: usize = 5;

/// What to look for, and where.
#[derive(Debug, Clone)]
pub(crate) struct Search {
    what: What,
    glob: Option<FileGlob>,
    context: usize,
    include_ignored: bool,
}

#[derive(Debug, Clone)]
enum What {
    /// In lower case.
    Text(String),
    Pattern(regex::Regex),
}

impl Search {
    fn text(query: &str) -> Self {
        Self {
            what: What::Text(query.to_lowercase()),
            glob: None,
            context: 0,
            include_ignored: false,
        }
    }

    fn of(args: &Value) -> Result<Self, String> {
        let q = arg(args, "query")?;
        let flag = |k: &str| args.get(k).and_then(Value::as_bool) == Some(true);
        let mut s = Self::text(q);
        if flag("regex") {
            let r = regex::RegexBuilder::new(q)
                .case_insensitive(true)
                .size_limit(1 << 20)
                .build()
                .map_err(|e| format!("expressão regular inválida: {e}"))?;
            s.what = What::Pattern(r);
        }
        s.glob = args
            .get("glob")
            .and_then(Value::as_str)
            .filter(|g| !g.trim().is_empty())
            .map(FileGlob::new)
            .transpose()?;
        s.context = int_arg(args, &["context"]).unwrap_or(0).min(MAX_CONTEXT);
        s.include_ignored = flag("include_ignored");
        Ok(s)
    }

    /// Where in the line it is, in characters.
    fn find(&self, line: &str) -> Option<usize> {
        match &self.what {
            What::Text(q) => {
                let lower = line.to_lowercase();
                lower.find(q).map(|b| lower[..b].chars().count())
            }
            What::Pattern(r) => r.find(line).map(|m| line[..m.start()].chars().count()),
        }
    }
}

/// The line, or about `GREP_LINE_CHARS` characters of it from a little
/// before `at`.
fn snippet(line: &str, at: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= GREP_LINE_CHARS {
        return line.trim_end().to_string();
    }
    let start = at.saturating_sub(60).min(chars.len());
    let end = (start + GREP_LINE_CHARS).min(chars.len());
    let mut s: String = chars[start..end].iter().collect();
    if start > 0 {
        s.insert(0, '…');
    }
    if end < chars.len() {
        s.push('…');
    }
    s.trim_end().to_string()
}

fn grep_file(
    path: &Path,
    search: &Search,
    limits: GrepLimits,
    r: &mut GrepReport,
    read_bytes: &mut u64,
) {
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
    let Some(text) = crate::text::decode(&bytes) else {
        r.skipped_binary += 1;
        return;
    };
    let lines: Vec<&str> = text.text.lines().collect();
    let file = path.display();
    let mut found = false;
    // Lines already in `around`.
    let mut shown = 0;
    for (n, line) in lines.iter().enumerate() {
        let Some(at) = search.find(line) else {
            continue;
        };
        if search.context > 0 {
            let from = n.saturating_sub(search.context).max(shown);
            if !r.around.is_empty() && (!found || from > shown) {
                r.around.push("--".into());
            }
            // A hit inside the lines after the one before it.
            if n < shown {
                let i = r.around.len() - (shown - n);
                r.around[i] = format!("{file}:{}: {}", n + 1, snippet(line, at));
            }
            let to = (n + search.context + 1).min(lines.len());
            for (k, l) in lines.iter().enumerate().take(to).skip(from) {
                r.around.push(if k == n {
                    format!("{file}:{}: {}", k + 1, snippet(l, at))
                } else {
                    format!("{file}-{}- {}", k + 1, snippet(l, 0))
                });
            }
            shown = shown.max(to);
        }
        found = true;
        r.hits
            .push(format!("{file}:{}: {}", n + 1, snippet(line, at).trim()));
        if r.hits.len() >= limits.results {
            r.stopped = Some("limite de resultados");
            break;
        }
    }
    if found {
        r.files_with_hits += 1;
    }
}

/// Lines containing `query` (literal, case-insensitive) in the text files
/// under `root`, or in `root` itself when it is a file. Hidden and
/// protected entries, dependency folders, binaries and what a `.gitignore`
/// leaves out are skipped.
pub fn grep_tree(
    root: &Path,
    query: &str,
    limits: GrepLimits,
    deadline: Instant,
    cancel: &CancellationToken,
) -> GrepReport {
    grep(root, &Search::text(query), limits, deadline, cancel)
}

fn grep(
    root: &Path,
    search: &Search,
    limits: GrepLimits,
    deadline: Instant,
    cancel: &CancellationToken,
) -> GrepReport {
    let mut r = GrepReport::default();
    let mut read_bytes = 0u64;
    if root.is_file() {
        grep_file(root, search, limits, &mut r, &mut read_bytes);
        return r;
    }
    let above = if search.include_ignored {
        Ignored::default()
    } else {
        Ignored::above(root)
    };
    let mut stack = vec![(root.to_path_buf(), 0u32, above)];
    while let Some((dir, depth, above)) = stack.pop() {
        let ignored = if search.include_ignored {
            above
        } else {
            above.entering(&dir)
        };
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
            // Dependency folders are never searched, so not counted.
            let dependency = kind.is_dir() && SKIP_DIRS.contains(&name.as_str());
            if !dependency && ignored.ignores(&path, kind.is_dir()) {
                r.ignored += 1;
                continue;
            }
            if kind.is_dir() {
                if depth < 8 && !dependency {
                    stack.push((path, depth + 1, ignored.clone()));
                }
            } else if kind.is_file() {
                if search
                    .glob
                    .as_ref()
                    .is_some_and(|g| !g.matches(&path, root))
                {
                    continue;
                }
                if r.files_read >= limits.files {
                    r.stopped = Some("limite de arquivos lidos");
                    return r;
                }
                grep_file(&path, search, limits, &mut r, &mut read_bytes);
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
             linha e trecho; para ver mais do arquivo, use fs_read com start_line. Pula o que o \
             .gitignore exclui. Não lê binários nem PDF/Office (para esses, use fs_read).",
            json!({"type":"object","properties":{"query":{"type":"string","description":"Texto exato a procurar (ou expressão regular, com regex)"},
                "root":{"type":"string","description":"Pasta (ou arquivo) onde procurar"},
                "regex":{"type":"boolean","description":"query é uma expressão regular"},
                "glob":{"type":"string","description":"Só arquivos com este nome ou caminho, ex.: *.rs, src/**/*.{ts,tsx}"},
                "context":{"type":"integer","description":"Linhas a mostrar antes e depois de cada ocorrência (até 5)"},
                "include_ignored":{"type":"boolean","description":"Procurar também no que o .gitignore exclui"}
            },"required":["query"]}),
        )
    }
    /// The lines found were written by whoever made the files.
    fn untrusted_origin(&self, _args: &Value) -> Option<String> {
        Some("conteúdo de arquivos do computador".into())
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let q = arg(args, "query")?;
        let search = Search::of(args)?;
        let root = grep_root(args, ctx)?;
        if !root.exists() {
            return Err(format!("{} não existe", root.display()));
        }
        Ok(Intent {
            permission: Permission::FilesystemRead,
            target: root.display().to_string(),
            summary: format!(
                "Procurando {} \"{q}\" dentro dos arquivos de {}",
                match search.what {
                    What::Text(_) => "o texto",
                    What::Pattern(_) => "o padrão",
                },
                root.display()
            ),
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, cancel: &CancellationToken) -> ToolOutput {
        let search = match Search::of(args) {
            Ok(s) => s,
            Err(e) => return ToolOutput::err(e),
        };
        let with_context = search.context > 0;
        let root = match grep_root(args, ctx) {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(e),
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        let cancel = cancel.clone();
        let r = tokio::task::spawn_blocking(move || {
            grep(&root, &search, GREP_LIMITS, deadline, &cancel)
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
        if r.ignored > 0 {
            head.push_str(&format!(
                ", {} item(ns) fora por causa do .gitignore",
                r.ignored
            ));
        }
        if let Some(why) = r.stopped {
            head.push_str(&format!(" — a busca parou antes do fim ({why})"));
        }
        let body = if r.hits.is_empty() {
            format!("{head}\nnenhum resultado")
        } else {
            let lines = if with_context { &r.around } else { &r.hits };
            format!("{head}\n{}", fit(lines))
        };
        ToolOutput::ok(format!("{} ocorrência(s)", r.hits.len()), body)
    }
}

/// The first lines that fit in a tool's output, and how many did not.
fn fit(lines: &[String]) -> String {
    let mut left = MAX_TOOL_OUTPUT - 600;
    let mut n = 0;
    for l in lines {
        let chars = l.chars().count() + 1;
        if chars > left {
            break;
        }
        left -= chars;
        n += 1;
    }
    let mut out = lines[..n].join("\n");
    if n < lines.len() {
        out.push_str(&format!(
            "\n[… mais {} linha(s) não mostrada(s): restrinja a busca com root, glob ou um texto \
             mais específico]",
            lines.len() - n
        ));
    }
    out
}
