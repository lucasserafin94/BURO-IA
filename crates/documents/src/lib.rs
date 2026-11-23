//! Work documents written by BURO: Word (`.docx`), Excel (`.xlsx`),
//! PowerPoint (`.pptx`) and PDF, from the Markdown a model writes.
//!
//! Everything is generated here, in Rust, with no Office or other program
//! installed: the Office formats are zip files of XML parts, and the PDF
//! uses the fonts every reader has (Helvetica, Courier). Nothing in the
//! files runs: no macros, no scripts, no external links.

mod docx;
mod formula;
pub mod markdown;
mod pdf;
mod pptx;
mod xlsx;

use std::io::{Cursor, Write};

pub use markdown::{Block, Run};
pub use xlsx::Sheet;

/// Largest Markdown accepted for one document.
pub const MAX_SOURCE_BYTES: usize = 2_000_000;
/// Most cells in one workbook.
pub const MAX_CELLS: usize = 500_000;

#[derive(Debug, thiserror::Error)]
pub enum DocError {
    #[error("formato não suportado: .{0} (use .docx, .xlsx, .pptx ou .pdf)")]
    Unsupported(String),
    #[error("conteúdo grande demais para um documento")]
    TooLarge,
    #[error("o documento ficou vazio: {0}")]
    Empty(&'static str),
    #[error("não foi possível montar o arquivo: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("não foi possível montar o arquivo: {0}")]
    Io(#[from] std::io::Error),
}

/// The formats BURO writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Word,
    Excel,
    PowerPoint,
    Pdf,
}

impl Kind {
    /// From a file extension (`docx`, `.XLSX`…).
    pub fn from_extension(ext: &str) -> Result<Self, DocError> {
        match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "docx" => Ok(Self::Word),
            "xlsx" => Ok(Self::Excel),
            "pptx" => Ok(Self::PowerPoint),
            "pdf" => Ok(Self::Pdf),
            other => Err(DocError::Unsupported(other.to_string())),
        }
    }

    /// The name people know ("documento do Word"…).
    pub fn label(self) -> &'static str {
        match self {
            Self::Word => "documento do Word",
            Self::Excel => "planilha do Excel",
            Self::PowerPoint => "apresentação do PowerPoint",
            Self::Pdf => "PDF",
        }
    }
}

/// What goes into a document.
#[derive(Debug, Clone, Default)]
pub struct Source {
    /// Shown in the file's properties (and as the PDF's title).
    pub title: Option<String>,
    /// Markdown. For a workbook, each table becomes a sheet.
    pub markdown: String,
    /// Sheets given directly (workbooks only); used instead of the tables.
    pub sheets: Vec<Sheet>,
}

/// Builds the file's bytes.
pub fn render(kind: Kind, src: &Source) -> Result<Vec<u8>, DocError> {
    if src.markdown.len() > MAX_SOURCE_BYTES {
        return Err(DocError::TooLarge);
    }
    let mut blocks = markdown::parse(&src.markdown);
    if kind != Kind::Excel {
        formula::calculate_tables(&mut blocks);
    }
    let title = src
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| first_heading(&blocks));
    match kind {
        Kind::Word => docx::write(&blocks, title.as_deref()),
        Kind::Pdf => Ok(pdf::write(&blocks, title.as_deref())),
        Kind::PowerPoint => pptx::write(&blocks, title.as_deref()),
        Kind::Excel => {
            let sheets = if src.sheets.is_empty() {
                xlsx::sheets_from_blocks(&blocks)
            } else {
                src.sheets.clone()
            };
            xlsx::write(&sheets, title.as_deref())
        }
    }
}

fn first_heading(blocks: &[Block]) -> Option<String> {
    blocks.iter().find_map(|b| match b {
        Block::Heading(_, r) => Some(markdown::plain_text(r)),
        _ => None,
    })
}

/// Text safe inside XML (also drops the control characters XML forbids).
pub(crate) fn xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

/// A zip of `(name, content)` parts, as the Office formats are.
pub(crate) fn package(parts: &[(String, String)]) -> Result<Vec<u8>, DocError> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, content) in parts {
        zip.start_file(name.as_str(), opts)?;
        zip.write_all(content.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

/// `docProps/core.xml`: title and author shown in the file's properties.
pub(crate) fn core_props(title: Option<&str>) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>{}</dc:title><dc:creator>BURO AI</dc:creator></cp:coreProperties>"#,
        xml(title.unwrap_or(""))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_come_from_the_extension() {
        assert_eq!(Kind::from_extension(".DOCX").ok(), Some(Kind::Word));
        assert_eq!(Kind::from_extension("pdf").ok(), Some(Kind::Pdf));
        assert!(Kind::from_extension("doc").is_err());
    }

    #[test]
    fn xml_text_is_escaped_and_clean() {
        assert_eq!(xml("a<b & \"c\"\u{1}"), "a&lt;b &amp; &quot;c&quot;");
    }

    #[test]
    fn every_format_renders_the_same_source() {
        let src = Source {
            title: None,
            markdown: "# Vendas 2026\n\nResumo **forte**.\n\n- Norte\n- Sul\n\n| Região | Total |\n|---|---|\n| Norte | 1200,50 |\n| Sul | =B2*2 |\n".into(),
            sheets: vec![],
        };
        for kind in [Kind::Word, Kind::Excel, Kind::PowerPoint, Kind::Pdf] {
            let bytes = render(kind, &src).unwrap_or_else(|e| panic!("{kind:?}: {e}"));
            assert!(bytes.len() > 300, "{kind:?}");
            if kind == Kind::Pdf {
                assert!(bytes.starts_with(b"%PDF-1.4"));
            } else {
                assert!(bytes.starts_with(b"PK"), "{kind:?} is a zip");
            }
        }
    }
}
