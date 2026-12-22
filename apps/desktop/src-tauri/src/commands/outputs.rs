//! Files BURO produced. The frontend only ever passes an asset id; the path
//! comes from the database, so the UI cannot open arbitrary files.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_conversations::Asset;
use serde::Serialize;
use std::path::Path;
use tauri::State;
use tauri_plugin_opener::OpenerExt;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputView {
    #[serde(flatten)]
    pub asset: Asset,
    pub file_name: String,
    pub size: Option<u64>,
    /// False when the user moved or deleted the file outside BURO.
    pub exists: bool,
}

fn view(asset: Asset) -> OutputView {
    let p = Path::new(&asset.path);
    let meta = std::fs::metadata(p).ok();
    OutputView {
        file_name: p
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| asset.path.clone()),
        size: meta.as_ref().map(|m| m.len()),
        exists: meta.is_some_and(|m| m.is_file()),
        asset,
    }
}

#[tauri::command]
pub fn list_outputs(
    state: State<'_, AppState>,
    conversation_id: Option<String>,
) -> CmdResult<Vec<OutputView>> {
    let assets = state.store()?.list_assets(conversation_id.as_deref())?;
    Ok(assets.into_iter().map(view).collect())
}

fn existing_path(state: &AppState, id: &str) -> CmdResult<String> {
    let asset = state.store()?.get_asset(id)?;
    if !Path::new(&asset.path).is_file() {
        return Err(CommandError::new(
            "not_found",
            "O arquivo não existe mais nesse local.",
        ));
    }
    Ok(asset.path)
}

fn extension(path: &str) -> Option<String> {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

/// Pictures, video and sound: what the phone offers to open on the computer.
fn is_media(path: &str) -> bool {
    matches!(
        extension(path).as_deref(),
        Some(
            "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "webm"
                | "mp4"
                | "wav"
                | "mp3"
                | "ogg"
                | "flac"
                | "m4a"
        )
    )
}

/// Types whose default action only shows the file. An allowlist, because
/// Windows runs far too many extensions (bat, cmd, js, vbs, hta, py, scr…)
/// and the code BURO saves from an answer may come from a prompt injection.
fn opens_safely(path: &str) -> bool {
    is_media(path)
        || matches!(
            extension(path).as_deref(),
            Some("pdf" | "txt" | "md" | "csv" | "json" | "html" | "htm" | "svg")
        )
}

/// Opens the file with the system's default application when that only
/// shows it; any other file (scripts, programs) opens as text, so a click
/// never runs model-written code outside the PermissionsEngine.
#[tauri::command]
pub fn open_output(app: tauri::AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<()> {
    let path = existing_path(&state, &id)?;
    let opener = app.opener();
    let res = if opens_safely(&path) {
        opener.open_path(path, None::<&str>)
    } else if cfg!(windows) {
        opener.open_path(path, Some("notepad.exe"))
    } else {
        opener.reveal_item_in_dir(path)
    };
    res.map_err(|e| CommandError::internal(e.to_string()))
}

/// The phone may only open media on the computer (the only kind its app
/// offers); any other file stays a choice made at the computer.
pub fn open_output_from_phone(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<()> {
    let path = existing_path(&state, &id)?;
    if !is_media(&path) {
        return Err(CommandError::invalid("Abra este arquivo no computador."));
    }
    open_output(app, state, id)
}

/// Longest web address that opens: beyond this it is no link a person reads.
const MAX_URL_LEN: usize = 2048;

/// Why a link from an answer was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    #[error("Este endereço é longo demais para abrir.")]
    TooLong,
    #[error("Este endereço não é válido.")]
    Invalid,
    #[error("Só links da internet (http e https) podem ser abertos.")]
    NotWeb,
    #[error("Este endereço leva um usuário ou senha embutido e não foi aberto.")]
    Credentials,
}

impl From<LinkError> for CommandError {
    fn from(e: LinkError) -> Self {
        CommandError::invalid(e.to_string())
    }
}

/// A web address that may leave BURO for the person's browser, and its
/// host. The address comes from a model or from a page it read, so only
/// http and https pass: any other scheme (`file:`, `ms-settings:`,
/// `javascript:`, a program's own) could act on the computer.
/// "https://banco.com@outro.site" shows one site and opens another: refused.
fn web_address(url: &str) -> Result<(reqwest::Url, String), LinkError> {
    if url.len() > MAX_URL_LEN {
        return Err(LinkError::TooLong);
    }
    // The parser drops tabs and line breaks silently: what opens would not
    // be what was shown.
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(LinkError::Invalid);
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| LinkError::Invalid)?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(LinkError::NotWeb);
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(LinkError::Credentials);
    }
    let host = parsed.host_str().ok_or(LinkError::Invalid)?.to_string();
    Ok((parsed, host))
}

/// Opens a link of an answer in the person's own browser, after they
/// confirmed it in the window (`ExternalLink.tsx`). It is their click, not
/// the agent's: nothing here is offered to a model, and BURO itself loads
/// nothing, so it also works with BURO's internet off. The audit log keeps
/// the site only, never the rest of the address (it may carry a search or a
/// token).
#[tauri::command]
pub fn open_external_url(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    url: String,
) -> CmdResult<()> {
    let checked = web_address(&url);
    let (target, decision) = match &checked {
        Ok((_, host)) => (Some(host.as_str()), "allow"),
        Err(_) => (None, "deny"),
    };
    state
        .store()?
        .audit("user", "link.open", target, decision, None)?;
    let (parsed, _) = checked?;
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|e| {
            tracing::warn!(error = %e, "could not open the browser");
            CommandError::new("open_failed", "Não consegui abrir o navegador.")
        })
}

/// Shows the file selected in the system file manager.
#[tauri::command]
pub fn reveal_output(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<()> {
    let path = existing_path(&state, &id)?;
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(|e| CommandError::internal(e.to_string()))
}

/// Largest asset returned inline to the UI.
const MAX_INLINE_BYTES: u64 = 40 * 1024 * 1024;

fn mime_for(path: &Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg") | Some("jpeg") => Some("image/jpeg"),
        Some("webp") => Some("image/webp"),
        Some("webm") => Some("video/webm"),
        Some("wav") => Some("audio/wav"),
        _ => None,
    }
}

/// Returns a generated image as a `data:` URL for display in the chat.
#[tauri::command]
pub fn get_asset_data(state: State<'_, AppState>, id: String) -> CmdResult<String> {
    use base64::Engine;
    let path = existing_path(&state, &id)?;
    let p = Path::new(&path);
    let mime =
        mime_for(p).ok_or_else(|| CommandError::invalid("Este arquivo não pode ser exibido."))?;
    let len = std::fs::metadata(p)?.len();
    if len > MAX_INLINE_BYTES {
        return Err(CommandError::invalid("Arquivo grande demais para exibir."));
    }
    let bytes = std::fs::read(p)?;
    Ok(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

/// How a file is shown in BURO's preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewKind {
    /// Paragraphs (Word, PDF, OpenDocument text, plain text and code).
    Text,
    /// "Planilha: nome" sections with rows of cells joined by " | ".
    Sheets,
    /// "Slide N:" sections.
    Slides,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputPreview {
    pub file_name: String,
    pub kind: PreviewKind,
    pub text: String,
    pub truncated: bool,
}

/// Most characters shown in a preview.
const PREVIEW_CHARS: usize = 200_000;
/// Largest plain-text file shown.
const PREVIEW_TEXT_BYTES: u64 = 2 * 1024 * 1024;

fn preview_kind(ext: &str) -> PreviewKind {
    match ext {
        "xlsx" | "xlsm" | "xltx" | "ods" | "ots" => PreviewKind::Sheets,
        "pptx" | "pptm" | "potx" | "ppsx" | "odp" | "otp" => PreviewKind::Slides,
        _ => PreviewKind::Text,
    }
}

/// Reads a preview of `path`: documents through the same extractors as
/// attachments, other files only when they are text.
fn read_preview(path: &Path) -> CmdResult<OutputPreview> {
    let file_name = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let kind = preview_kind(&ext);
    if buro_agent::documents::is_document(path) {
        use buro_agent::documents::DocumentReader;
        let d = crate::office::DocumentFiles
            .read(path, PREVIEW_CHARS)
            .map_err(CommandError::invalid)?;
        return Ok(OutputPreview {
            file_name,
            kind,
            text: d.text,
            truncated: d.truncated,
        });
    }
    let size = std::fs::metadata(path)?.len();
    if size > PREVIEW_TEXT_BYTES || is_media(&path.display().to_string()) {
        return Err(CommandError::invalid(
            "Esse arquivo não tem prévia no BURO. Use \"Abrir\".",
        ));
    }
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(bytes).map_err(|_| {
        CommandError::invalid("Esse arquivo não é texto. Use \"Abrir\" para vê-lo.")
    })?;
    let truncated = text.chars().count() > PREVIEW_CHARS;
    Ok(OutputPreview {
        file_name,
        kind: PreviewKind::Text,
        text: text.chars().take(PREVIEW_CHARS).collect(),
        truncated,
    })
}

/// The preview of an output (by asset id: the path comes from the
/// database). Read on a blocking thread: a big PDF takes a moment.
#[tauri::command]
pub async fn preview_output(state: State<'_, AppState>, id: String) -> CmdResult<OutputPreview> {
    let path = existing_path(&state, &id)?;
    tauri::async_runtime::spawn_blocking(move || read_preview(Path::new(&path)))
        .await
        .map_err(|e| CommandError::internal(format!("prévia: {e}")))?
}

/// Copies an asset to a location the user picks in the native save dialog
/// (opened here, so the UI never supplies a path). The copy keeps the
/// original extension. Returns `false` when the user cancels.
#[tauri::command]
pub async fn save_asset_copy(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
    suggested_name: Option<String>,
) -> CmdResult<bool> {
    let src = existing_path(&state, &id)?;
    let src_path = Path::new(&src);
    let ext = src_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| CommandError::invalid("Arquivo sem extensão."))?;
    let name = suggested_copy_name(suggested_name.as_deref(), src_path, &ext);
    let Some(dest) =
        crate::dialogs::save_path(&app, &name, &ext.to_ascii_uppercase(), &[&ext]).await?
    else {
        return Ok(false);
    };
    check_copy_destination(&dest, &ext)?;
    tokio::fs::copy(&src, &dest).await?;
    tracing::info!(asset = %id, "asset saved by user");
    Ok(true)
}

/// Sanitized file name for the save dialog, always with `ext`.
fn suggested_copy_name(suggested: Option<&str>, src: &Path, ext: &str) -> String {
    let base = suggested
        .map(crate::attachments::sanitize_name)
        .unwrap_or_else(|| {
            crate::attachments::sanitize_name(
                &src.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            )
        });
    let p = Path::new(&base);
    let same_ext = p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext));
    if same_ext {
        base
    } else {
        format!("{base}.{ext}")
    }
}

/// A file name from the canvas title: letters, digits, spaces and dashes.
fn canvas_file_name(title: &str, ext: &str) -> String {
    let clean: String = title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let base: String = clean.chars().take(80).collect();
    let base = if base.is_empty() {
        "Canvas".to_string()
    } else {
        base
    };
    format!("{base}.{ext}")
}

/// The canvas text as a file the person picks: Word, PDF or Markdown. The
/// file becomes an output of the conversation. `None` when the person
/// cancels the dialog.
#[tauri::command]
pub async fn save_canvas(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    title: String,
    text: String,
    format: String,
) -> CmdResult<Option<String>> {
    if text.trim().is_empty() {
        return Err(CommandError::invalid("O Canvas está vazio."));
    }
    let (ext, label, kind) = match format.as_str() {
        "docx" => ("docx", "Word", Some(buro_documents::Kind::Word)),
        "pdf" => ("pdf", "PDF", Some(buro_documents::Kind::Pdf)),
        "md" => ("md", "Markdown", None),
        _ => return Err(CommandError::invalid("Formato desconhecido.")),
    };
    // The conversation must exist before the dialog opens.
    state.store()?.get_conversation(&conversation_id)?;
    let bytes = match kind {
        Some(kind) => {
            let src = buro_documents::Source {
                title: Some(title.clone()).filter(|t| !t.trim().is_empty()),
                markdown: text,
                sheets: Vec::new(),
            };
            tauri::async_runtime::spawn_blocking(move || buro_documents::render(kind, &src))
                .await
                .map_err(|e| CommandError::internal(format!("canvas: {e}")))?
                .map_err(|e| CommandError::invalid(e.to_string()))?
        }
        None => text.into_bytes(),
    };
    let name = canvas_file_name(&title, ext);
    let Some(dest) = crate::dialogs::save_path(&app, &name, label, &[ext]).await? else {
        return Ok(None);
    };
    check_copy_destination(&dest, ext)?;
    tokio::fs::write(&dest, &bytes).await?;
    let path = dest.display().to_string();
    state
        .store()?
        .add_asset(&conversation_id, None, "file", &path)?;
    tracing::info!(format = ext, "canvas saved by user");
    Ok(Some(path))
}

fn check_copy_destination(dest: &Path, ext: &str) -> CmdResult<()> {
    if !dest.is_absolute()
        || dest
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(CommandError::invalid("Destino inválido."));
    }
    let same_ext = dest
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext));
    if !same_ext {
        return Err(CommandError::invalid(
            "Mantenha a mesma extensão do arquivo original.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_never_open_with_the_default_app() {
        for p in [
            "/a/codigo-1.bat",
            "/a/x.hta",
            "/a/run.JS",
            "/a/limpar.vbs",
            "/a/a.py",
            "/a/a.exe",
            "/a/a.scr",
            "/a/semextensao",
        ] {
            assert!(!opens_safely(p), "{p}");
            assert!(!is_media(p), "{p}");
        }
        assert!(opens_safely("/a/foto.PNG"));
        assert!(opens_safely("/a/nota.md"));
        assert!(!is_media("/a/nota.md"));
        assert!(is_media("/a/voz.wav"));
    }

    #[test]
    fn only_plain_web_addresses_leave_buro() {
        for (url, host) in [
            (
                "https://pt.wikipedia.org/wiki/Gato?a=1#topo",
                "pt.wikipedia.org",
            ),
            ("http://localhost:3000/", "localhost"),
            ("HTTPS://Exemplo.COM", "exemplo.com"),
            // A look-alike name shows its real form.
            ("https://аpple.com/", "xn--pple-43d.com"),
        ] {
            assert_eq!(web_address(url).map(|(_, h)| h), Ok(host.into()), "{url}");
        }
        let long = format!("https://a.com/{}", "x".repeat(MAX_URL_LEN));
        for (url, why) in [
            ("file:///C:/Windows/System32/calc.exe", LinkError::NotWeb),
            ("javascript:alert(1)", LinkError::NotWeb),
            ("data:text/html,<b>oi</b>", LinkError::NotWeb),
            ("ms-settings:privacy", LinkError::NotWeb),
            ("mailto:a@b.com", LinkError::NotWeb),
            ("ftp://a.com/x", LinkError::NotWeb),
            ("https://banco.com@outro.site/", LinkError::Credentials),
            ("https://u:s@a.com/", LinkError::Credentials),
            ("https://a.com/\n--flag", LinkError::Invalid),
            (" https://a.com", LinkError::Invalid),
            ("https://a.com/a b", LinkError::Invalid),
            ("C:\\Windows\\notepad.exe", LinkError::NotWeb),
            ("\\\\servidor\\pasta", LinkError::Invalid),
            ("/etc/passwd", LinkError::Invalid),
            ("www.exemplo.com", LinkError::Invalid),
            ("https://", LinkError::Invalid),
            ("", LinkError::Invalid),
            (long.as_str(), LinkError::TooLong),
        ] {
            assert_eq!(web_address(url).map(|(_, h)| h), Err(why), "{url}");
        }
    }

    #[test]
    fn copy_name_keeps_original_extension() {
        let src = Path::new("/data/out/a.png");
        assert_eq!(
            suggested_copy_name(Some("foto.png"), src, "png"),
            "foto.png"
        );
        assert_eq!(
            suggested_copy_name(Some("foto.bat"), src, "png"),
            "foto.bat.png"
        );
        assert_eq!(
            suggested_copy_name(Some("../../x"), src, "png"),
            "_.._x.png"
        );
        assert_eq!(suggested_copy_name(None, src, "png"), "a.png");
    }

    #[test]
    fn copy_destination_must_match_extension() {
        let base = if cfg!(windows) { "C:\\x\\" } else { "/x/" };
        assert!(check_copy_destination(Path::new(&format!("{base}a.png")), "png").is_ok());
        assert!(check_copy_destination(Path::new(&format!("{base}a.bat")), "png").is_err());
        assert!(check_copy_destination(Path::new("a.png"), "png").is_err());
    }

    #[test]
    fn documents_made_by_buro_have_a_preview() {
        let dir = tempfile::tempdir().unwrap();
        let src = buro_documents::Source {
            markdown: "## Vendas

| Mês | Total |
|---|---|
| Jan | 10 |
| Fev | 20 |
| Soma | =SOMA(B2:B3) |
"
            .into(),
            ..Default::default()
        };
        let x = dir.path().join("v.xlsx");
        std::fs::write(
            &x,
            buro_documents::render(buro_documents::Kind::Excel, &src).unwrap(),
        )
        .unwrap();
        let p = read_preview(&x).unwrap();
        assert_eq!(p.kind, PreviewKind::Sheets);
        assert!(p.text.contains("Planilha: Vendas"), "{}", p.text);
        // The formula's value is in the file, so the preview shows it.
        assert!(p.text.contains("Soma | 30"), "{}", p.text);

        let d = dir.path().join("r.docx");
        let src = buro_documents::Source {
            markdown: "# Relatório

Texto com acentuação."
                .into(),
            ..Default::default()
        };
        std::fs::write(
            &d,
            buro_documents::render(buro_documents::Kind::Word, &src).unwrap(),
        )
        .unwrap();
        let p = read_preview(&d).unwrap();
        assert_eq!(p.kind, PreviewKind::Text);
        assert!(p.text.contains("Texto com acentuação."), "{}", p.text);

        let t = dir.path().join("a.png");
        std::fs::write(&t, [0x89, b'P', b'N', b'G']).unwrap();
        assert!(read_preview(&t).is_err());
    }

    #[test]
    fn canvas_file_names_are_safe() {
        assert_eq!(
            canvas_file_name("Plano: 2027/Q1?", "docx"),
            "Plano 2027 Q1.docx"
        );
        assert_eq!(canvas_file_name("  ", "pdf"), "Canvas.pdf");
        assert_eq!(canvas_file_name(&"a".repeat(200), "md").len(), 83);
    }
}
