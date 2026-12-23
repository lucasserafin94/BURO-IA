//! File attachments: staged on pick (copied into BURO's own storage), then
//! bound to the user message on send. Each kind is routed to the right
//! capability: text/code/PDF/Office documents become context, images go to
//! a vision model, audio is transcribed.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_capability_router::AttachmentKind;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::State;

const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_FILES: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileKind {
    Text,
    Code,
    Pdf,
    Image,
    Audio,
    Other,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::Text => "text",
            FileKind::Code => "code",
            FileKind::Pdf => "pdf",
            FileKind::Image => "image",
            FileKind::Audio => "audio",
            FileKind::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "text" => FileKind::Text,
            "code" => FileKind::Code,
            "pdf" => FileKind::Pdf,
            "image" => FileKind::Image,
            "audio" => FileKind::Audio,
            _ => FileKind::Other,
        }
    }

    pub fn router_kind(self) -> Option<AttachmentKind> {
        match self {
            FileKind::Image => Some(AttachmentKind::Image),
            FileKind::Audio => Some(AttachmentKind::Audio),
            FileKind::Text | FileKind::Code | FileKind::Pdf => Some(AttachmentKind::Document),
            FileKind::Other => None,
        }
    }
}

/// Classifies by extension; returns the kind and, for code, the fence
/// language used when the file is quoted to the model. Office documents
/// (Word, Excel, PowerPoint, OpenDocument) are `Text`: what reaches the
/// model is their extracted text (see `extract_text`).
pub fn classify(path: &Path) -> (FileKind, Option<&'static str>, Option<&'static str>) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let code = |lang: &'static str| (FileKind::Code, Some(lang), Some("text/plain"));
    match ext.as_str() {
        "txt" | "md" | "markdown" | "log" | "csv" | "tsv" | "ini" | "cfg" | "conf" | "srt" => {
            (FileKind::Text, None, Some("text/plain"))
        }
        // Gettext template (an old PowerPoint template with the same
        // extension is refused when attached, see `check_not_legacy_office`).
        "pot" | "po" => (FileKind::Text, None, Some("text/plain")),
        // Graphviz (same note for an old Word template).
        "dot" | "gv" => code("dot"),
        "json" => code("json"),
        "xml" => code("xml"),
        "yaml" | "yml" => code("yaml"),
        "toml" => code("toml"),
        "html" | "htm" => code("html"),
        "css" => code("css"),
        "js" | "mjs" | "cjs" => code("javascript"),
        "ts" => code("typescript"),
        "tsx" => code("tsx"),
        "jsx" => code("jsx"),
        "py" => code("python"),
        "rs" => code("rust"),
        "go" => code("go"),
        "java" => code("java"),
        "kt" => code("kotlin"),
        "c" | "h" => code("c"),
        "cpp" | "cc" | "hpp" => code("cpp"),
        "cs" => code("csharp"),
        "rb" => code("ruby"),
        "php" => code("php"),
        "swift" => code("swift"),
        "sql" => code("sql"),
        "sh" | "bash" => code("bash"),
        "ps1" => code("powershell"),
        "bat" | "cmd" => code("bat"),
        "lua" => code("lua"),
        "r" => code("r"),
        "dart" => code("dart"),
        "vue" => code("vue"),
        "svelte" => code("svelte"),
        "pdf" => (FileKind::Pdf, None, Some("application/pdf")),
        "png" => (FileKind::Image, None, Some("image/png")),
        "jpg" | "jpeg" => (FileKind::Image, None, Some("image/jpeg")),
        "webp" => (FileKind::Image, None, Some("image/webp")),
        "gif" => (FileKind::Image, None, Some("image/gif")),
        "bmp" => (FileKind::Image, None, Some("image/bmp")),
        "wav" => (FileKind::Audio, None, Some("audio/wav")),
        "mp3" => (FileKind::Audio, None, Some("audio/mpeg")),
        "flac" => (FileKind::Audio, None, Some("audio/flac")),
        "ogg" => (FileKind::Audio, None, Some("audio/ogg")),
        other => match crate::office::Format::from_ext(other) {
            Some(f) => (FileKind::Text, None, Some(f.mime())),
            None => (FileKind::Other, None, None),
        },
    }
}

/// Keeps only safe characters of a file name.
pub fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '(' | ')') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_start_matches('.');
    if trimmed.is_empty() {
        "arquivo".into()
    } else {
        trimmed.chars().take(120).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedAttachment {
    pub id: String,
    pub name: String,
    pub kind: FileKind,
    pub size: u64,
    #[serde(skip)]
    pub path: PathBuf,
    #[serde(skip)]
    pub mime: Option<String>,
}

/// How long paths from a native drop stay claimable by the UI.
const DROP_TTL: Duration = Duration::from_secs(60);

/// Paths the user dropped on the window, recorded from the native Tauri
/// drop event (never from the webview).
#[derive(Debug, Default)]
pub struct PendingDrop {
    inner: Mutex<Option<(Instant, Vec<PathBuf>)>>,
}

impl PendingDrop {
    pub fn record(&self, paths: Vec<PathBuf>) {
        if let Ok(mut g) = self.inner.lock() {
            *g = Some((Instant::now(), paths));
        }
    }

    /// Takes the last drop once; stale drops are discarded.
    pub fn take(&self) -> Vec<PathBuf> {
        let taken = self.inner.lock().ok().and_then(|mut g| g.take());
        match taken {
            Some((at, paths)) if at.elapsed() <= DROP_TTL => paths,
            _ => Vec::new(),
        }
    }
}

/// Event sent to the UI after a native drop was recorded.
pub const FILES_DROPPED_EVENT: &str = "buro://files-dropped";

/// Called from the native webview drop handler.
pub fn on_native_drop(app: &tauri::AppHandle, paths: &[PathBuf]) {
    use tauri::{Emitter, Manager};
    if paths.is_empty() {
        return;
    }
    if let Some(state) = app.try_state::<AppState>() {
        state.dropped.record(paths.to_vec());
        let _ = app.emit(FILES_DROPPED_EVENT, paths.len());
    }
}

/// Opens the native file picker and stages the chosen files.
#[tauri::command]
pub async fn pick_attachments(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Vec<StagedAttachment>> {
    let Some(paths) = crate::dialogs::open_paths(&app).await? else {
        return Ok(Vec::new());
    };
    stage_all(&state, paths)
}

/// Stages the files of the last native drop. The webview cannot name
/// paths; it can only claim what the user actually dropped.
#[tauri::command]
pub fn attach_dropped_files(state: State<'_, AppState>) -> CmdResult<Vec<StagedAttachment>> {
    let paths = state.dropped.take();
    stage_all(&state, paths)
}

fn stage_all(state: &AppState, paths: Vec<PathBuf>) -> CmdResult<Vec<StagedAttachment>> {
    if paths.len() > MAX_FILES {
        return Err(CommandError::invalid(format!(
            "Envie no máximo {MAX_FILES} arquivos por vez."
        )));
    }
    let root = state.paths.data_dir.join("attachments");
    let mut out = Vec::new();
    for src in paths {
        let staged = match stage_file(&root, &src) {
            Ok(s) => s,
            Err(e) => {
                // Do not leave half of a batch staged.
                for s in &out {
                    discard(s);
                }
                return Err(e);
            }
        };
        out.push(staged);
    }
    if let Ok(mut s) = state.staged.lock() {
        for a in &out {
            s.insert(a.id.clone(), a.clone());
        }
    }
    Ok(out)
}

fn discard(a: &StagedAttachment) {
    if let Some(dir) = a.path.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Removes what a deleted conversation kept in BURO's folder: each
/// attachment's `attachments/<uuid>/`, its generated files and
/// `assets/<conversation>/`. The cascade only drops the rows. Paths are
/// canonicalized and must stay inside those folders, so a stored path or an
/// id like ".." never reaches anything else (exports saved elsewhere stay).
pub fn remove_conversation_files(
    data_dir: &Path,
    conversation_id: &str,
    attachments: &[String],
    assets: &[String],
) {
    remove_message_files(data_dir, attachments, assets);
    let Ok(root) = data_dir.join("assets").canonicalize() else {
        return;
    };
    let is_id = uuid::Uuid::parse_str(conversation_id).is_ok()
        && conversation_id
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '-');
    if is_id {
        if let Ok(dir) = root.join(conversation_id).canonicalize() {
            if dir.parent() == Some(root.as_path()) {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }
}

/// Removes the files of deleted messages ("Regenerar", "Editar"): each
/// attachment's `attachments/<uuid>/` and each generated file, with the
/// same confinement as [`remove_conversation_files`].
pub fn remove_message_files(data_dir: &Path, attachments: &[String], assets: &[String]) {
    if let Ok(root) = data_dir.join("attachments").canonicalize() {
        for p in attachments {
            let Some(dir) = Path::new(p).parent().and_then(|d| d.canonicalize().ok()) else {
                continue;
            };
            if dir.parent() == Some(root.as_path()) {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }
    let Ok(root) = data_dir.join("assets").canonicalize() else {
        return;
    };
    for p in assets {
        let Ok(file) = Path::new(p).canonicalize() else {
            continue;
        };
        if file != root && file.starts_with(&root) && file.is_file() {
            let _ = std::fs::remove_file(&file);
        }
    }
}

/// A copy picked but never sent (app closed with the draft) has no row and
/// nothing else removes it. Only folders older than `min_age`, so a draft
/// being written is safe.
fn sweep_abandoned(data_dir: &Path, referenced: &[PathBuf], min_age: Duration) {
    let Ok(root) = data_dir.join("attachments").canonicalize() else {
        return;
    };
    let keep: std::collections::HashSet<PathBuf> = referenced
        .iter()
        .filter_map(|p| p.parent()?.canonicalize().ok())
        .collect();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    for e in entries.flatten() {
        let Ok(dir) = e.path().canonicalize() else {
            continue;
        };
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= min_age);
        if dir.is_dir() && dir.parent() == Some(root.as_path()) && !keep.contains(&dir) && old {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// Once per start: drops attachment copies no message or draft uses. Not
/// while a damaged database is kept aside: its messages may be the only
/// ones that name these files, and the person was told nothing is erased.
/// That ends when its time is over (see
/// [`buro_conversations::backup::remove_expired_damaged`]).
pub fn sweep_on_start(state: &AppState) {
    buro_conversations::backup::remove_expired_damaged(&state.paths.db_path);
    sweep(state, Duration::from_secs(24 * 3600));
}

fn sweep(state: &AppState, min_age: Duration) {
    if buro_conversations::backup::damaged_dir(&state.paths.db_path).exists() {
        return;
    }
    let Ok(referenced) = state.store().and_then(|s| Ok(s.all_attachment_paths()?)) else {
        return;
    };
    let mut paths: Vec<PathBuf> = referenced.into_iter().map(PathBuf::from).collect();
    if let Ok(s) = state.staged.lock() {
        paths.extend(s.values().map(|a| a.path.clone()));
    }
    sweep_abandoned(&state.paths.data_dir, &paths, min_age);
}

fn display_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Copies one file into `root/<uuid>/<name>`. The size limit is enforced
/// while copying (not only from metadata), so a file that grows between
/// the check and the copy cannot exceed it.
pub fn stage_file(root: &Path, src: &Path) -> CmdResult<StagedAttachment> {
    use std::io::Read;
    let not_found =
        || CommandError::invalid(format!("Arquivo não encontrado: {}", display_name(src)));
    if !src.is_absolute() {
        return Err(not_found());
    }
    let file = std::fs::File::open(src).map_err(|_| not_found())?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(not_found());
    }
    let too_big = || {
        CommandError::invalid(format!(
            "{} é grande demais (máximo 50 MB).",
            display_name(src)
        ))
    };
    if meta.len() > MAX_FILE_BYTES {
        return Err(too_big());
    }
    check_not_legacy_office(src, src)?;
    let name = sanitize_name(&display_name(src));
    let (kind, _, mime) = classify(src);
    let id = uuid::Uuid::new_v4().to_string();
    let dir = root.join(&id);
    std::fs::create_dir_all(&dir)?;
    let dest = dir.join(&name);
    let copied = std::fs::File::create(&dest)
        .and_then(|mut out| std::io::copy(&mut file.take(MAX_FILE_BYTES + 1), &mut out));
    let size = match copied {
        Ok(n) if n <= MAX_FILE_BYTES => n,
        Ok(_) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(too_big());
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e.into());
        }
    };
    Ok(StagedAttachment {
        id,
        name,
        kind,
        size,
        path: dest,
        mime: mime.map(String::from),
    })
}

/// Old binary Office files (.doc, .xls, .ppt) are refused when attached,
/// with a message saying to save them in the current format. `name` gives
/// the extension; `content` is the file on disk. Only an actual OLE
/// compound file is refused, so a Graphviz `.dot` or a gettext `.pot`
/// (plain text with the same extensions) is still attached.
fn check_not_legacy_office(name: &Path, content: &Path) -> CmdResult<()> {
    let legacy_ext = lower_ext(name).is_some_and(|ext| crate::office::is_legacy_ext(&ext));
    if legacy_ext && starts_with_ole_magic(content) {
        return Err(CommandError::invalid(crate::office::legacy_message(
            &display_name(name),
        )));
    }
    Ok(())
}

/// True when the file begins with the OLE compound file signature.
fn starts_with_ole_magic(p: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0u8; 4];
    std::fs::File::open(p)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && magic == crate::office::OLE_MAGIC
}

/// Stages a file received from a paired phone (already on this disk),
/// with the same limits and kinds as a file picked on the computer.
pub fn stage_received(state: &AppState, src: &Path, name: &str) -> CmdResult<StagedAttachment> {
    let root = state.paths.data_dir.join("attachments");
    let mut staged = stage_file(&root, src)?;
    // The temp file has a random prefix; keep the phone's file name.
    let pretty = sanitize_name(name);
    if let Err(e) = check_not_legacy_office(Path::new(&pretty), &staged.path) {
        discard(&staged);
        return Err(e);
    }
    let dest = staged.path.with_file_name(&pretty);
    if std::fs::rename(&staged.path, &dest).is_ok() {
        staged.path = dest;
        staged.name = pretty;
        let (kind, _, mime) = classify(&staged.path);
        staged.kind = kind;
        staged.mime = mime.map(String::from);
    }
    if let Ok(mut s) = state.staged.lock() {
        s.insert(staged.id.clone(), staged.clone());
    }
    Ok(staged)
}

/// A long text pasted in the message box becomes a text file attachment
/// ("texto-colado.txt"), read like any other document, instead of a
/// message too long to send.
#[tauri::command]
pub fn attach_pasted_text(state: State<'_, AppState>, text: String) -> CmdResult<StagedAttachment> {
    if text.trim().is_empty() {
        return Err(CommandError::invalid("O texto colado está vazio."));
    }
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(CommandError::invalid(
            "O texto colado é grande demais (máximo 50 MB).",
        ));
    }
    let root = state.paths.data_dir.join("attachments");
    let id = uuid::Uuid::new_v4().to_string();
    let dir = root.join(&id);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("texto-colado.txt");
    if let Err(e) = std::fs::write(&path, text.as_bytes()) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e.into());
    }
    let (kind, _, mime) = classify(&path);
    let staged = StagedAttachment {
        id,
        name: "texto-colado.txt".into(),
        kind,
        size: text.len() as u64,
        path,
        mime: mime.map(String::from),
    };
    if let Ok(mut s) = state.staged.lock() {
        s.insert(staged.id.clone(), staged.clone());
    }
    Ok(staged)
}

#[tauri::command]
pub fn remove_attachment(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    if let Some(a) = state.staged.lock().ok().and_then(|mut s| s.remove(&id)) {
        discard(&a);
    }
    Ok(())
}

/// Moves staged attachments onto a stored message. Unknown ids fail so a
/// stale UI cannot silently drop files.
pub fn bind_to_message(
    state: &AppState,
    message_id: &str,
    ids: &[String],
) -> CmdResult<Vec<StagedAttachment>> {
    let mut staged = state
        .staged
        .lock()
        .map_err(|_| CommandError::internal("attachments lock"))?;
    let mut items = Vec::new();
    for id in ids {
        let a = staged.remove(id).ok_or_else(|| {
            CommandError::invalid("Um dos anexos não existe mais. Anexe de novo.")
        })?;
        items.push(a);
    }
    drop(staged);
    let store = state.store()?;
    for a in &items {
        store.add_attachment(
            message_id,
            a.kind.as_str(),
            &a.path.display().to_string(),
            a.mime.as_deref(),
            a.size,
        )?;
    }
    Ok(items)
}

/// An attachment ready for the model.
pub struct Prepared {
    pub name: String,
    pub kind: FileKind,
    pub path: PathBuf,
}

pub fn load_for_message(state: &AppState, message_id: &str) -> CmdResult<Vec<Prepared>> {
    Ok(state
        .store()?
        .list_attachments(message_id)?
        .into_iter()
        .map(|(kind, path, _)| {
            let p = PathBuf::from(path);
            Prepared {
                name: p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                kind: FileKind::parse(&kind),
                path: p,
            }
        })
        .collect())
}

/// Text of a document attachment, truncated to `max_chars`.
pub async fn extract_text(p: &Prepared, max_chars: usize) -> Result<String, String> {
    let path = p.path.clone();
    // `cut`: the text was already shortened while it was read.
    let (text, cut) = match p.kind {
        FileKind::Text | FileKind::Code => match crate::office::Format::from_path(&path) {
            Some(format) => {
                let doc = tokio::task::spawn_blocking(move || {
                    crate::office::extract(&path, format, max_chars)
                })
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| format!("não foi possível ler o documento ({e})"))?;
                (doc.text, doc.truncated)
            }
            None => {
                let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
                (String::from_utf8_lossy(&bytes).into_owned(), false)
            }
        },
        FileKind::Pdf => (
            tokio::task::spawn_blocking(move || pdf_extract::extract_text(&path))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| format!("não foi possível ler o PDF ({e})"))?,
            false,
        ),
        _ => return Err("tipo de arquivo sem texto".into()),
    };
    let mut t: String = text.chars().take(max_chars).collect();
    if cut || text.chars().count() > max_chars {
        t.push_str("\n[… arquivo truncado para caber no contexto]");
    }
    Ok(t)
}

pub fn image_base64(p: &Prepared) -> Result<String, String> {
    use base64::Engine;
    let meta = std::fs::metadata(&p.path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_IMAGE_BYTES {
        return Err("imagem grande demais (máximo 20 MB)".into());
    }
    let bytes = std::fs::read(&p.path).map_err(|e| e.to_string())?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Extensions `save_text_file` may write: plain text, data and source
/// code. Anything else (including Windows script types such as `.bat`,
/// `.cmd`, `.ps1`, `.vbs`, `.hta`, `.reg`) is refused.
pub const TEXT_SAVE_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "log", "csv", "tsv", "json", "jsonl", "xml", "yaml", "yml", "toml",
    "ini", "cfg", "conf", "srt", "html", "htm", "css", "scss", "js", "mjs", "cjs", "ts", "tsx",
    "jsx", "py", "rs", "go", "java", "kt", "c", "h", "cpp", "cc", "hpp", "cs", "rb", "php",
    "swift", "sql", "sh", "bash", "lua", "r", "dart", "vue", "svelte", "tex", "diff", "patch",
];

/// Extension-less file names `save_text_file` may write.
pub const TEXT_SAVE_NAMES: &[&str] = &["dockerfile", "makefile"];

const MAX_SAVE_BYTES: usize = 10 * 1024 * 1024;

fn lower_ext(p: &Path) -> Option<String> {
    p.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

/// True when `name` (file name only) is an allowed text file name.
pub fn is_allowed_text_name(name: &Path) -> bool {
    match lower_ext(name) {
        Some(ext) => TEXT_SAVE_EXTENSIONS.contains(&ext.as_str()),
        None => name
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| TEXT_SAVE_NAMES.contains(&n.to_ascii_lowercase().as_str())),
    }
}

/// Validates the destination picked in the save dialog.
pub fn check_text_destination(p: &Path) -> CmdResult<()> {
    if !p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(CommandError::invalid("Destino inválido."));
    }
    if !is_allowed_text_name(p) {
        return Err(CommandError::invalid(
            "Por segurança, o BURO só salva arquivos de texto ou código (ex.: .txt, .md, .json, .py).",
        ));
    }
    Ok(())
}

/// Writes text the user chose to save (e.g. a code block). The backend opens
/// the native save dialog; the UI only suggests a file name. Returns `false`
/// when the user cancels.
#[tauri::command]
pub async fn save_text_file(
    app: tauri::AppHandle,
    suggested_name: String,
    content: String,
) -> CmdResult<bool> {
    if content.len() > MAX_SAVE_BYTES {
        return Err(CommandError::invalid("Conteúdo grande demais."));
    }
    let name = sanitize_name(&suggested_name);
    if !is_allowed_text_name(Path::new(&name)) {
        return Err(CommandError::invalid(
            "Por segurança, o BURO só salva arquivos de texto ou código (ex.: .txt, .md, .json, .py).",
        ));
    }
    let ext = lower_ext(Path::new(&name));
    let exts: Vec<&str> = ext.as_deref().into_iter().collect();
    let Some(dest) = crate::dialogs::save_path(&app, &name, "Texto", &exts).await? else {
        return Ok(false);
    };
    check_text_destination(&dest)?;
    tokio::fs::write(&dest, content).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_by_extension() {
        assert_eq!(classify(Path::new("a.PY")).0, FileKind::Code);
        assert_eq!(classify(Path::new("a.py")).1, Some("python"));
        assert_eq!(classify(Path::new("r.pdf")).0, FileKind::Pdf);
        assert_eq!(classify(Path::new("f.jpeg")).0, FileKind::Image);
        assert_eq!(classify(Path::new("v.mp3")).0, FileKind::Audio);
        assert_eq!(classify(Path::new("x.bin")).0, FileKind::Other);
        assert_eq!(FileKind::Pdf.router_kind(), Some(AttachmentKind::Document));
        for office in ["a.docx", "b.XLSX", "c.pptx", "d.odt", "e.ods", "f.odp"] {
            assert_eq!(classify(Path::new(office)).0, FileKind::Text, "{office}");
        }
        assert!(classify(Path::new("a.docx"))
            .2
            .is_some_and(|m| m.contains("wordprocessingml")));
    }

    #[test]
    fn legacy_office_files_are_refused_with_a_clear_message() {
        let src_dir = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        for name in ["velho.doc", "contas.XLS", "aula.ppt"] {
            let src = src_dir.path().join(name);
            std::fs::write(&src, [0xD0, 0xCF, 0x11, 0xE0]).unwrap();
            let err = stage_file(root.path(), &src).unwrap_err().to_string();
            assert!(err.contains("formato antigo"), "{err}");
        }
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn text_files_with_old_office_extensions_are_still_attached() {
        let src_dir = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let dot = src_dir.path().join("graph.dot");
        std::fs::write(&dot, "digraph G { a -> b }").unwrap();
        let pot = src_dir.path().join("messages.pot");
        std::fs::write(&pot, "msgid \"\"\nmsgstr \"\"\n").unwrap();
        let tiny = src_dir.path().join("vazio.doc");
        std::fs::write(&tiny, "ab").unwrap();
        let a = stage_file(root.path(), &dot).unwrap();
        assert_eq!(a.kind, FileKind::Code);
        let b = stage_file(root.path(), &pot).unwrap();
        assert_eq!(b.kind, FileKind::Text);
        let c = stage_file(root.path(), &tiny).unwrap();
        assert_eq!(c.kind, FileKind::Other);
        // A real old Word template (OLE) is still refused.
        let ole = src_dir.path().join("modelo.dot");
        std::fs::write(&ole, [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1]).unwrap();
        let err = stage_file(root.path(), &ole).unwrap_err().to_string();
        assert!(err.contains("formato antigo"), "{err}");
    }

    #[tokio::test]
    async fn office_documents_reach_the_model_as_text() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relatorio.docx");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        w.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        w.write_all(
            br#"<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>Meta do trimestre</w:t></w:r></w:p></w:body></w:document>"#,
        )
        .unwrap();
        w.finish().unwrap();
        let p = Prepared {
            name: "relatorio.docx".into(),
            kind: classify(&path).0,
            path: path.clone(),
        };
        assert_eq!(extract_text(&p, 1000).await.unwrap(), "Meta do trimestre");
        assert!(extract_text(&p, 4).await.unwrap().contains("truncado"));

        // A broken document gives a message, not a crash.
        std::fs::write(&path, "não é zip").unwrap();
        let err = extract_text(&p, 1000).await.unwrap_err();
        assert!(err.contains("não foi possível ler o documento"), "{err}");
    }

    #[test]
    fn deleting_a_conversation_removes_only_its_own_files() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let conv = "0b4f6a7e-1c2d-4e5f-8a9b-0c1d2e3f4a5b";
        let mine = data.join("attachments").join("a1");
        let other = data.join("attachments").join("a2");
        let conv_dir = data.join("assets").join(conv);
        for d in [&mine, &other, &conv_dir] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(mine.join("x.pdf"), "x").unwrap();
        std::fs::write(other.join("y.pdf"), "y").unwrap();
        std::fs::write(conv_dir.join("voz.wav"), "v").unwrap();
        let cloud = data.join("assets").join("c.png");
        std::fs::write(&cloud, "c").unwrap();
        let export = tmp.path().join("conversa.md");
        std::fs::write(&export, "e").unwrap();
        let s = |p: PathBuf| p.display().to_string();

        remove_conversation_files(
            &data,
            conv,
            &[s(mine.join("x.pdf"))],
            &[s(cloud.clone()), s(export.clone()), s(data.join("assets"))],
        );
        assert!(!mine.exists());
        assert!(other.exists(), "another conversation's attachment");
        assert!(!cloud.exists());
        assert!(!conv_dir.exists());
        assert!(export.exists(), "a file the user saved elsewhere");

        // An id that is not one never removes the assets folder itself.
        remove_conversation_files(&data, "..", &[], &[]);
        remove_conversation_files(&data, "", &[], &[]);
        assert!(data.join("assets").exists());
        // An attachment path at the root never removes the root.
        remove_conversation_files(&data, conv, &[s(data.join("attachments"))], &[]);
        assert!(other.exists());
    }

    #[test]
    fn abandoned_attachment_copies_are_swept() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let used = data.join("attachments").join("used");
        let left = data.join("attachments").join("left");
        for d in [&used, &left] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("f.txt"), "x").unwrap();
        }
        // Too recent: a draft may still be using it.
        sweep_abandoned(data, &[used.join("f.txt")], Duration::from_secs(3600));
        assert!(left.exists());
        sweep_abandoned(data, &[used.join("f.txt")], Duration::ZERO);
        assert!(used.exists());
        assert!(!left.exists());
    }

    #[test]
    fn a_database_kept_aside_keeps_its_attachments() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let paths = crate::state::AppPaths {
            db_path: data.join("buro.db"),
            registry_cache: data.join("registry.json"),
            log_dir: data.join("logs"),
            data_dir: data.to_path_buf(),
        };
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        // Empty, as after "Começar vazio": it names no attachment at all.
        let state = AppState::new(
            paths,
            buro_conversations::Store::open_in_memory().unwrap(),
            buro_model_registry::ModelRegistry::load(None).unwrap(),
            tx,
        );
        let old = data.join("attachments").join("old");
        std::fs::create_dir_all(&old).unwrap();
        let aside = buro_conversations::backup::damaged_dir(&state.paths.db_path);
        std::fs::create_dir_all(&aside).unwrap();
        sweep(&state, Duration::ZERO);
        assert!(old.exists());
        // Months later, with a sound copy made since, a start lets it go.
        std::fs::create_dir_all(aside.join("20250101T000000000Z")).unwrap();
        let copies = buro_conversations::backup::dir(&state.paths.db_path);
        std::fs::create_dir_all(&copies).unwrap();
        std::fs::write(copies.join("buro-diaria-v10-20250301T000000000Z.db"), "x").unwrap();
        sweep_on_start(&state);
        assert!(!aside.exists());
        sweep(&state, Duration::ZERO);
        assert!(!old.exists());
    }

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(
            sanitize_name("relatório final (v2).pdf"),
            "relatório final (v2).pdf"
        );
        assert_eq!(sanitize_name("..."), "arquivo");
        assert_eq!(sanitize_name("a<b>c|d.txt"), "a_b_c_d.txt");
    }

    fn abs(name: &str) -> PathBuf {
        let base = if cfg!(windows) { "C:\\x\\" } else { "/x/" };
        PathBuf::from(format!("{base}{name}"))
    }

    #[test]
    fn text_destination_uses_allowlist() {
        for ok in [
            "a.txt",
            "notas.MD",
            "dados.json",
            "t.csv",
            "p.html",
            "m.py",
            "Dockerfile",
        ] {
            assert!(check_text_destination(&abs(ok)).is_ok(), "{ok}");
        }
        for bad in [
            "virus.exe",
            "a.bat",
            "a.cmd",
            "a.ps1",
            "a.vbs",
            "a.hta",
            "a.reg",
            "a.lnk",
            "a.scr",
            "a.dll",
            "a.msi",
            "a.jar",
            "a.wsf",
            "semextensao",
        ] {
            assert!(check_text_destination(&abs(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn text_destination_rejects_relative_and_parent_paths() {
        assert!(check_text_destination(Path::new("relative.py")).is_err());
        let mut up = abs("pasta");
        up.push("..");
        up.push("a.txt");
        assert!(check_text_destination(&up).is_err());
    }

    #[test]
    fn stages_a_copy_and_rejects_bad_sources() {
        let src_dir = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let src = src_dir.path().join("nota.txt");
        std::fs::write(&src, "conteúdo").unwrap();
        let a = stage_file(root.path(), &src).unwrap();
        assert_eq!(a.kind, FileKind::Text);
        assert_eq!(a.size, "conteúdo".len() as u64);
        assert!(a.path.starts_with(root.path()));
        assert_eq!(std::fs::read_to_string(&a.path).unwrap(), "conteúdo");
        // Relative paths, directories and missing files are refused.
        assert!(stage_file(root.path(), Path::new("nota.txt")).is_err());
        assert!(stage_file(root.path(), src_dir.path()).is_err());
        assert!(stage_file(root.path(), &src_dir.path().join("nao-existe.txt")).is_err());
    }

    #[test]
    fn staging_refuses_oversized_files() {
        let src_dir = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let src = src_dir.path().join("grande.bin");
        let f = std::fs::File::create(&src).unwrap();
        f.set_len(MAX_FILE_BYTES + 1).unwrap();
        assert!(stage_file(root.path(), &src).is_err());
        // Nothing is left behind in the attachment store.
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn pending_drop_is_taken_once() {
        let d = PendingDrop::default();
        assert!(d.take().is_empty());
        d.record(vec![abs("a.txt")]);
        assert_eq!(d.take(), vec![abs("a.txt")]);
        assert!(d.take().is_empty());
    }

    #[tokio::test]
    async fn extracts_and_truncates_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "olá mundo ".repeat(100)).unwrap();
        let p = Prepared {
            name: "a.txt".into(),
            kind: FileKind::Text,
            path,
        };
        let t = extract_text(&p, 50).await.unwrap();
        assert!(t.starts_with("olá mundo"));
        assert!(t.contains("truncado"));
    }
}
