//! Local retrieval for "chat with your documents".
//!
//! This crate does not talk to a model runtime and does not open file
//! dialogs. It chunks text, ranks vectors, escapes untrusted document text
//! before it is placed in a prompt, and reads PDF, TXT, Markdown and DOCX
//! bytes the host already copied into its own storage.

mod chunk;
mod extract;
mod prompt;
mod retrieve;

pub use chunk::{
    chunk_text, ChunkOptions, Chunked, TextChunk, DEFAULT_MAX_CHARS, DEFAULT_OVERLAP,
    MAX_CHUNKS_PER_DOCUMENT,
};
pub use extract::{
    docx_xml_to_text, extract_document, kind_from_path, DocKind, ExtractError, ExtractLimits,
    Extracted, MAX_EXTRACT_CHARS, MAX_FILE_BYTES,
};
pub use prompt::{
    build_document_context, count_tag, escape_document_text, PromptHit, CLOSE_TAG,
    MAX_CHUNK_IN_PROMPT, OPEN_TAG,
};
pub use retrieve::{cosine, decode_f32, encode_f32, top_k, ScoredHit};

/// How many chunks are injected into one answer.
pub const TOP_K: usize = 5;
/// Cosine floor. Weak neighbours stay out of the prompt.
pub const MIN_SCORE: f32 = 0.25;
/// Documents kept per conversation.
pub const MAX_DOCUMENTS_PER_CONVERSATION: usize = 20;
/// Files accepted from one dialog.
pub const MAX_FILES_PER_PICK: usize = 10;
