//! Text of documents on disk (PDF, Word, Excel, PowerPoint, OpenDocument)
//! for `fs_read`.
//!
//! The extractors live in the desktop app, next to the attachments that
//! already use them. The app registers them here once ([`set_reader`]); the
//! agent crate only knows which files are documents and how to ask for
//! their text. Without a registered reader (tests, other hosts) a document
//! is reported as not readable instead of being read as garbage.

use std::path::Path;
use std::sync::{Arc, OnceLock};

/// Text taken from a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentText {
    pub text: String,
    /// Part of the text was left out to stay within the limits.
    pub truncated: bool,
}

/// Reads the text of a document. Runs on a blocking thread.
pub trait DocumentReader: Send + Sync {
    /// About `max_chars` characters of the document at `path`. The error
    /// is a user-facing sentence in Portuguese.
    fn read(&self, path: &Path, max_chars: usize) -> Result<DocumentText, String>;
}

static READER: OnceLock<Arc<dyn DocumentReader>> = OnceLock::new();

/// Registers the reader used by `fs_read`. Only the first call counts.
pub fn set_reader(reader: Arc<dyn DocumentReader>) {
    let _ = READER.set(reader);
}

pub(crate) fn reader() -> Option<Arc<dyn DocumentReader>> {
    READER.get().cloned()
}

/// Largest document read from disk (as for attachments).
pub const MAX_DOCUMENT_BYTES: u64 = 50 * 1024 * 1024;

/// Extensions of the documents read through the [`DocumentReader`]: PDF,
/// Office (2007 and later) and OpenDocument.
const DOCUMENT_EXTS: &[&str] = &[
    "pdf", "docx", "docm", "dotx", "xlsx", "xlsm", "xltx", "pptx", "pptm", "potx", "ppsx", "odt",
    "ott", "ods", "ots", "odp", "otp",
];

/// Old binary Office formats, which are not read.
const LEGACY_EXTS: &[&str] = &["doc", "dot", "xls", "xlt", "ppt", "pps", "pot"];

fn ext(p: &Path) -> Option<String> {
    p.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

/// Whether `p` is a document whose text comes from the reader.
pub fn is_document(p: &Path) -> bool {
    ext(p).is_some_and(|e| DOCUMENT_EXTS.contains(&e.as_str()))
}

/// Whether `p` is an old binary Office file (`.doc`, `.xls`, `.ppt`).
pub fn is_legacy_office(p: &Path) -> bool {
    ext(p).is_some_and(|e| LEGACY_EXTS.contains(&e.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_are_recognised_by_extension() {
        for f in [
            "a.pdf", "b.DOCX", "c.xlsx", "d.pptx", "e.odt", "f.ods", "g.odp",
        ] {
            assert!(is_document(Path::new(f)), "{f}");
        }
        for f in ["a.txt", "b.rs", "c", "d.zip"] {
            assert!(!is_document(Path::new(f)), "{f}");
        }
        assert!(is_legacy_office(Path::new("velho.doc")));
        assert!(!is_legacy_office(Path::new("novo.docx")));
    }
}
