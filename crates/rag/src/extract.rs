//! Reads text out of a file the user already picked. Callers enforce that
//! the path came from the native dialog and was copied into app storage.

use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Bytes copied from the user's file. The check is applied while reading,
/// not only from metadata.
pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Characters kept from the extracted text before chunking.
pub const MAX_EXTRACT_CHARS: usize = 1_500_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKind {
    Txt,
    Md,
    Pdf,
    Docx,
}

impl DocKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DocKind::Txt => "txt",
            DocKind::Md => "md",
            DocKind::Pdf => "pdf",
            DocKind::Docx => "docx",
        }
    }
}

pub fn kind_from_path(path: &Path) -> Option<DocKind> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())?;
    match ext.as_str() {
        "txt" => Some(DocKind::Txt),
        "md" | "markdown" => Some(DocKind::Md),
        "pdf" => Some(DocKind::Pdf),
        "docx" => Some(DocKind::Docx),
        _ => None,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error("unsupported document type")]
    Unsupported,
    #[error("file is larger than the limit")]
    TooLarge,
    #[error("could not read the file")]
    Io,
    #[error("could not read the pdf")]
    Pdf,
    #[error("could not read the document")]
    Docx,
    #[error("document has no text")]
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extracted {
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ExtractLimits {
    pub max_bytes: u64,
    pub max_chars: usize,
}

impl Default for ExtractLimits {
    fn default() -> Self {
        Self {
            max_bytes: MAX_FILE_BYTES,
            max_chars: MAX_EXTRACT_CHARS,
        }
    }
}

pub fn extract_document(path: &Path, limits: ExtractLimits) -> Result<Extracted, ExtractError> {
    let kind = kind_from_path(path).ok_or(ExtractError::Unsupported)?;
    let raw = match kind {
        DocKind::Txt | DocKind::Md => read_limited_text(path, limits.max_bytes)?,
        DocKind::Pdf => extract_pdf(path, limits.max_bytes)?,
        DocKind::Docx => extract_docx(path, limits.max_bytes)?,
    };
    let cleaned = clean_text(&raw);
    if cleaned.trim().is_empty() {
        return Err(ExtractError::Empty);
    }
    let count = cleaned.chars().count();
    let truncated = count > limits.max_chars;
    let text = if truncated {
        cleaned.chars().take(limits.max_chars).collect()
    } else {
        cleaned
    };
    Ok(Extracted { text, truncated })
}

fn clean_text(raw: &str) -> String {
    raw.chars().filter(|c| *c != '\0').collect()
}

fn read_limited_text(path: &Path, max_bytes: u64) -> Result<String, ExtractError> {
    let mut file = File::open(path).map_err(|_| ExtractError::Io)?;
    let mut limited = (&mut file).take(max_bytes.saturating_add(1));
    let mut buf = Vec::new();
    limited
        .read_to_end(&mut buf)
        .map_err(|_| ExtractError::Io)?;
    if buf.len() as u64 > max_bytes {
        return Err(ExtractError::TooLarge);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn extract_pdf(path: &Path, max_bytes: u64) -> Result<String, ExtractError> {
    let meta = std::fs::metadata(path).map_err(|_| ExtractError::Io)?;
    if !meta.is_file() || meta.len() > max_bytes {
        return Err(if meta.len() > max_bytes {
            ExtractError::TooLarge
        } else {
            ExtractError::Io
        });
    }
    pdf_extract::extract_text(path).map_err(|_| ExtractError::Pdf)
}

fn extract_docx(path: &Path, max_bytes: u64) -> Result<String, ExtractError> {
    let file = File::open(path).map_err(|_| ExtractError::Io)?;
    let meta = file.metadata().map_err(|_| ExtractError::Io)?;
    if meta.len() > max_bytes {
        return Err(ExtractError::TooLarge);
    }
    let mut archive = zip::ZipArchive::new(file).map_err(|_| ExtractError::Docx)?;
    let mut xml = archive
        .by_name("word/document.xml")
        .map_err(|_| ExtractError::Docx)?;
    let mut limited = (&mut xml).take(max_bytes.saturating_add(1));
    let mut buf = String::new();
    limited
        .read_to_string(&mut buf)
        .map_err(|_| ExtractError::Docx)?;
    if buf.len() as u64 > max_bytes {
        return Err(ExtractError::TooLarge);
    }
    Ok(docx_xml_to_text(&buf))
}

/// Pulls `w:t` runs out of a WordprocessingML document. Only this XML entry
/// is read; the archive is never extracted to disk.
pub fn docx_xml_to_text(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(start) = rest.find('<') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('>') else {
            break;
        };
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        let name = tag_name(tag);
        if name == "/w:p" || name == "w:br" || name == "w:cr" {
            out.push('\n');
        } else if name == "w:tab" {
            out.push('\t');
        } else if name == "w:t" {
            if let Some(close) = find_close(rest, "w:t") {
                out.push_str(&decode_xml_text(&rest[..close]));
                rest = &rest[close..];
            }
        }
    }
    out
}

fn tag_name(tag: &str) -> &str {
    let tag = tag.trim();
    let bare = tag.split_whitespace().next().unwrap_or("");
    bare.trim_end_matches('/')
}

fn find_close(rest: &str, name: &str) -> Option<usize> {
    let needle = format!("</{name}");
    rest.find(&needle)
}

fn decode_xml_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(end) = rest.find(';') else {
            out.push_str(rest);
            return out;
        };
        let entity = &rest[1..end];
        let ch = if let Some(num) = entity.strip_prefix('#') {
            let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                u32::from_str_radix(hex, 16).ok()
            } else {
                num.parse::<u32>().ok()
            };
            code.and_then(char::from_u32).unwrap_or('\u{FFFD}')
        } else {
            match entity {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => '\u{FFFD}',
            }
        };
        out.push(ch);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn classifies_supported_extensions() {
        assert_eq!(kind_from_path(Path::new("a.TXT")), Some(DocKind::Txt));
        assert_eq!(kind_from_path(Path::new("a.markdown")), Some(DocKind::Md));
        assert_eq!(kind_from_path(Path::new("a.pdf")), Some(DocKind::Pdf));
        assert_eq!(kind_from_path(Path::new("a.docx")), Some(DocKind::Docx));
        assert_eq!(kind_from_path(Path::new("a.exe")), None);
        assert_eq!(kind_from_path(Path::new("a")), None);
    }

    #[test]
    fn reads_text_and_rejects_oversize() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nota.txt");
        std::fs::write(&path, "olá documentos").unwrap();
        let got = extract_document(&path, ExtractLimits::default()).unwrap();
        assert_eq!(got.text, "olá documentos");
        assert!(!got.truncated);

        let limits = ExtractLimits {
            max_bytes: 4,
            max_chars: 100,
        };
        assert!(matches!(
            extract_document(&path, limits),
            Err(ExtractError::TooLarge)
        ));
    }

    #[test]
    fn truncates_extracted_characters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("longo.md");
        std::fs::write(&path, "á".repeat(50)).unwrap();
        let got = extract_document(
            &path,
            ExtractLimits {
                max_bytes: 10_000,
                max_chars: 10,
            },
        )
        .unwrap();
        assert_eq!(got.text.chars().count(), 10);
        assert!(got.truncated);
    }

    #[test]
    fn docx_keeps_paragraphs_and_entities() {
        let xml = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>Olá &amp; mundo</w:t></w:r></w:p>
    <w:p><w:r><w:t xml:space="preserve">Segunda</w:t></w:r></w:p>
  </w:body>
</w:document>"#;
        let text = docx_xml_to_text(xml);
        assert!(text.contains("Olá & mundo"), "{text}");
        assert!(text.contains("Segunda"), "{text}");
        assert!(text.contains('\n'));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nota.docx");
        write_docx(&path, xml);
        let got = extract_document(&path, ExtractLimits::default()).unwrap();
        assert!(got.text.contains("Olá & mundo"));
    }

    fn write_docx(path: &Path, xml: &str) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("word/document.xml", opts).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    #[test]
    fn corrupt_pdf_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ruim.pdf");
        std::fs::write(&path, b"%PDF-1.1 not a real file").unwrap();
        assert!(matches!(
            extract_document(&path, ExtractLimits::default()),
            Err(ExtractError::Pdf | ExtractError::Empty)
        ));
    }
}
