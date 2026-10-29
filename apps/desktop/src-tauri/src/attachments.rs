//! File attachments: staged on pick (copied into BURO's own storage), then
//! bound to the user message on send. Each kind is routed to the right
//! capability: text/code/PDF become context, images go to a vision model,
//! audio is transcribed.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_capability_router::AttachmentKind;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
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
/// language used when the file is quoted to the model.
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
        _ => (FileKind::Other, None, None),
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

/// Copies picked / dropped files into BURO's attachment store.
#[tauri::command]
pub fn attach_files(
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> CmdResult<Vec<StagedAttachment>> {
    if paths.len() > MAX_FILES {
        return Err(CommandError::invalid(format!(
            "Envie no máximo {MAX_FILES} arquivos por vez."
        )));
    }
    let mut out = Vec::new();
    for raw in paths {
        let src = PathBuf::from(&raw);
        if !src.is_absolute() || !src.is_file() {
            return Err(CommandError::invalid(format!(
                "Arquivo não encontrado: {raw}"
            )));
        }
        let size = std::fs::metadata(&src)?.len();
        if size > MAX_FILE_BYTES {
            return Err(CommandError::invalid(format!(
                "{} é grande demais (máximo 50 MB).",
                src.file_name()
                    .map(|n| n.to_string_lossy())
                    .unwrap_or_default()
            )));
        }
        let name = sanitize_name(
            &src.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        let (kind, _, mime) = classify(&src);
        let id = uuid::Uuid::new_v4().to_string();
        let dir = state.paths.data_dir.join("attachments").join(&id);
        std::fs::create_dir_all(&dir)?;
        let dest = dir.join(&name);
        std::fs::copy(&src, &dest)?;
        let staged = StagedAttachment {
            id: id.clone(),
            name,
            kind,
            size,
            path: dest,
            mime: mime.map(String::from),
        };
        if let Ok(mut s) = state.staged.lock() {
            s.insert(id, staged.clone());
        }
        out.push(staged);
    }
    Ok(out)
}

#[tauri::command]
pub fn remove_attachment(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    if let Some(a) = state.staged.lock().ok().and_then(|mut s| s.remove(&id)) {
        if let Some(dir) = a.path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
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
    let text = match p.kind {
        FileKind::Text | FileKind::Code => {
            let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
            String::from_utf8_lossy(&bytes).into_owned()
        }
        FileKind::Pdf => tokio::task::spawn_blocking(move || pdf_extract::extract_text(&path))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("não foi possível ler o PDF ({e})"))?,
        _ => return Err("tipo de arquivo sem texto".into()),
    };
    let mut t: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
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

/// Writes text the user chose to save (e.g. a code block) to a path picked
/// in the native save dialog.
#[tauri::command]
pub fn save_text_file(path: String, content: String) -> CmdResult<()> {
    let p = Path::new(&path);
    if !p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(CommandError::invalid("Destino inválido."));
    }
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if matches!(
        ext.as_str(),
        "exe" | "dll" | "msi" | "scr" | "com" | "lnk" | "sys"
    ) {
        return Err(CommandError::invalid(
            "Por segurança, o BURO não salva arquivos executáveis.",
        ));
    }
    if content.len() > 10 * 1024 * 1024 {
        return Err(CommandError::invalid("Conteúdo grande demais."));
    }
    std::fs::write(p, content)?;
    Ok(())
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

    #[test]
    fn refuses_executables() {
        let base = if cfg!(windows) { "C:\\x\\" } else { "/x/" };
        assert!(save_text_file(format!("{base}virus.exe"), "x".into()).is_err());
        assert!(save_text_file("relative.py".into(), "x".into()).is_err());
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
