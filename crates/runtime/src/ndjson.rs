/// Incremental newline-delimited JSON splitter. Network chunks do not align
/// with line boundaries, so bytes are buffered until a full line arrives.
#[derive(Debug, Default)]
pub struct NdjsonDecoder {
    buf: Vec<u8>,
}

impl NdjsonDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds a chunk and returns every complete, non-empty line.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line).trim().to_string();
            if !text.is_empty() {
                lines.push(text);
            }
        }
        lines
    }

    /// Returns any trailing line without a final newline.
    pub fn finish(&mut self) -> Option<String> {
        let text = String::from_utf8_lossy(&self.buf).trim().to_string();
        self.buf.clear();
        (!text.is_empty()).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_across_chunks() {
        let mut d = NdjsonDecoder::new();
        assert!(d.push(b"{\"a\":").is_empty());
        assert_eq!(
            d.push(b"1}\n{\"b\":2}\n{\"c\""),
            vec!["{\"a\":1}", "{\"b\":2}"]
        );
        assert_eq!(d.push(b":3}"), Vec::<String>::new());
        assert_eq!(d.finish().as_deref(), Some("{\"c\":3}"));
    }

    #[test]
    fn handles_crlf_and_blank_lines() {
        let mut d = NdjsonDecoder::new();
        assert_eq!(
            d.push(b"{\"a\":1}\r\n\r\n{\"b\":2}\n"),
            vec!["{\"a\":1}", "{\"b\":2}"]
        );
        assert!(d.finish().is_none());
    }

    #[test]
    fn multibyte_utf8_split_mid_char() {
        let s = "{\"t\":\"ção\"}\n".as_bytes();
        let mut d = NdjsonDecoder::new();
        assert!(d.push(&s[..9]).is_empty());
        assert_eq!(d.push(&s[9..]), vec!["{\"t\":\"ção\"}"]);
    }
}
