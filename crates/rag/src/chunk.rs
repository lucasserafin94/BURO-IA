//! Character-window chunking with a preference for paragraph and sentence
//! breaks, plus a fixed overlap so a fact that sits on a boundary still
//! appears in two neighbouring chunks.

use serde::{Deserialize, Serialize};

/// Hard cap so one file cannot fill the database.
pub const MAX_CHUNKS_PER_DOCUMENT: usize = 400;
pub const DEFAULT_MAX_CHARS: usize = 1_200;
pub const DEFAULT_OVERLAP: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkOptions {
    pub max_chars: usize,
    pub overlap: usize,
}

impl Default for ChunkOptions {
    fn default() -> Self {
        Self {
            max_chars: DEFAULT_MAX_CHARS,
            overlap: DEFAULT_OVERLAP,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextChunk {
    /// Zero-based position in the document.
    pub ordinal: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunked {
    pub chunks: Vec<TextChunk>,
    /// True when [`MAX_CHUNKS_PER_DOCUMENT`] stopped the walk early.
    pub truncated: bool,
}

/// Splits `text` into overlapping chunks. Empty input yields no chunks.
pub fn chunk_text(text: &str, options: ChunkOptions) -> Chunked {
    let max_chars = options.max_chars.max(1);
    let overlap = options.overlap.min(max_chars.saturating_sub(1));
    let chars: Vec<char> = text.chars().collect();
    let mut start = 0usize;
    while start < chars.len() && chars[start].is_whitespace() {
        start += 1;
    }
    if start >= chars.len() {
        return Chunked {
            chunks: Vec::new(),
            truncated: false,
        };
    }

    let mut chunks = Vec::new();
    let mut truncated = false;
    while start < chars.len() {
        if chunks.len() >= MAX_CHUNKS_PER_DOCUMENT {
            truncated = true;
            break;
        }
        let hard_end = (start + max_chars).min(chars.len());
        let mut end = if hard_end == chars.len() {
            chars.len()
        } else {
            find_break(&chars, start, hard_end)
        };
        if end <= start {
            end = (start + 1).min(chars.len());
        }
        let piece: String = chars[start..end].iter().collect();
        let piece = piece.trim().to_string();
        if !piece.is_empty() {
            let ordinal = chunks.len() as u32;
            chunks.push(TextChunk {
                ordinal,
                text: piece,
            });
        }
        if end >= chars.len() {
            break;
        }
        let mut next = end.saturating_sub(overlap);
        if next <= start {
            next = end;
        }
        while next < chars.len() && chars[next].is_whitespace() && next < end {
            next += 1;
        }
        if next <= start {
            next = end;
        }
        start = next;
    }

    Chunked { chunks, truncated }
}

/// Prefers a paragraph break, then a line break, then a sentence end, as
/// long as the break keeps at least 60% of the window.
fn find_break(chars: &[char], start: usize, hard_end: usize) -> usize {
    let span = hard_end.saturating_sub(start);
    let min = start + (span * 3 / 5);
    if let Some(at) = rfind_pair(chars, start, hard_end, min, '\n', '\n') {
        return at;
    }
    if let Some(at) = rfind_char(chars, hard_end, min, |c| c == '\n') {
        return at;
    }
    if let Some(at) = rfind_char(chars, hard_end, min, |c| {
        matches!(c, '.' | '!' | '?' | '。')
    }) {
        return at;
    }
    hard_end
}

fn rfind_char(
    chars: &[char],
    hard_end: usize,
    min: usize,
    pred: impl Fn(char) -> bool,
) -> Option<usize> {
    let mut i = hard_end;
    while i > min {
        if pred(chars[i - 1]) {
            return Some(i);
        }
        i -= 1;
    }
    None
}

fn rfind_pair(
    chars: &[char],
    start: usize,
    hard_end: usize,
    min: usize,
    a: char,
    b: char,
) -> Option<usize> {
    let mut i = hard_end;
    while i > min.max(start + 2) {
        if chars[i - 1] == b && chars[i - 2] == a {
            return Some(i);
        }
        i -= 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_whitespace_yield_nothing() {
        assert!(chunk_text("", ChunkOptions::default()).chunks.is_empty());
        assert!(chunk_text(" \n\t ", ChunkOptions::default())
            .chunks
            .is_empty());
    }

    #[test]
    fn short_text_is_one_chunk() {
        let c = chunk_text("Olá, mundo.", ChunkOptions::default());
        assert_eq!(c.chunks.len(), 1);
        assert_eq!(c.chunks[0].ordinal, 0);
        assert_eq!(c.chunks[0].text, "Olá, mundo.");
        assert!(!c.truncated);
    }

    #[test]
    fn overlap_repeats_the_boundary() {
        let text = format!("{}MARCADOR{}", "A".repeat(500), "B".repeat(2_000));
        let opts = ChunkOptions {
            max_chars: 800,
            overlap: 120,
        };
        let c = chunk_text(&text, opts);
        assert!(c.chunks.len() >= 3, "got {}", c.chunks.len());
        assert!(c.chunks.iter().any(|ch| ch.text.contains("MARCADOR")));
        for pair in c.chunks.windows(2) {
            let prev = &pair[0].text;
            let next = &pair[1].text;
            let tail: String = prev
                .chars()
                .rev()
                .take(80)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            assert!(
                next.contains(&tail),
                "chunk {} does not overlap chunk {}",
                pair[1].ordinal,
                pair[0].ordinal
            );
            assert!(prev.chars().count() <= 800);
            assert!(next.chars().count() <= 800);
        }
    }

    #[test]
    fn prefers_paragraph_breaks() {
        let para = "p".repeat(700);
        let text = format!("{para}\n\n{para}\n\n{para}");
        let c = chunk_text(
            &text,
            ChunkOptions {
                max_chars: 900,
                overlap: 40,
            },
        );
        assert!(c.chunks.len() >= 3);
        assert!(
            c.chunks[0].text.chars().all(|ch| ch == 'p'),
            "first chunk should stop on the paragraph boundary: {:?}",
            c.chunks[0].text.chars().rev().take(8).collect::<String>()
        );
    }

    #[test]
    fn respects_the_chunk_cap() {
        let text = "x".repeat(DEFAULT_MAX_CHARS * (MAX_CHUNKS_PER_DOCUMENT + 5));
        let c = chunk_text(&text, ChunkOptions::default());
        assert_eq!(c.chunks.len(), MAX_CHUNKS_PER_DOCUMENT);
        assert!(c.truncated);
        assert!(c
            .chunks
            .iter()
            .all(|ch| ch.text.chars().count() <= DEFAULT_MAX_CHARS));
    }
}
