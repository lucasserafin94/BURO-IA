//! Text files in the encodings found on people's computers: UTF-8 (with or
//! without BOM), UTF-16 with BOM and Windows-1252. A file is always saved
//! back in the encoding it had.

use encoding_rs::WINDOWS_1252;
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1252,
    /// UTF-8 with some bytes that are not (a log cut in the middle of a
    /// character). They are shown as `�`, so it cannot be saved from its
    /// text.
    BrokenUtf8,
}

/// A text file: its text (without the BOM) and how it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decoded {
    pub text: String,
    pub encoding: Encoding,
}

/// Bytes looked at to tell a binary file.
const SNIFF: usize = 8192;
const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// The text in `bytes`; `None` for a binary file.
pub(crate) fn decode(bytes: &[u8]) -> Option<Decoded> {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16, encoding| {
        let (pairs, odd) = rest.as_chunks::<2>();
        if !odd.is_empty() {
            return None;
        }
        char::decode_utf16(pairs.iter().map(|p| unit(*p)))
            .collect::<Result<String, _>>()
            .ok()
            .map(|text| Decoded { text, encoding })
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, u16::from_le_bytes, Encoding::Utf16Le);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, u16::from_be_bytes, Encoding::Utf16Be);
    }
    if bytes.iter().take(SNIFF).any(|b| *b == 0) {
        return None;
    }
    if let Some(rest) = bytes.strip_prefix(BOM) {
        return Some(match std::str::from_utf8(rest) {
            Ok(t) => Decoded {
                text: t.to_string(),
                encoding: Encoding::Utf8Bom,
            },
            Err(_) => broken(rest),
        });
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => Some(Decoded {
            text: t.to_string(),
            encoding: Encoding::Utf8,
        }),
        Err(_) if mostly_utf8(bytes) => Some(broken(bytes)),
        // Every byte has a character here, and the same byte comes back.
        Err(_) => Some(Decoded {
            text: WINDOWS_1252
                .decode_without_bom_handling(bytes)
                .0
                .into_owned(),
            encoding: Encoding::Windows1252,
        }),
    }
}

fn broken(bytes: &[u8]) -> Decoded {
    Decoded {
        text: String::from_utf8_lossy(bytes).into_owned(),
        encoding: Encoding::BrokenUtf8,
    }
}

/// Whether bytes that are not all UTF-8 have more characters written in it
/// than broken ones. In Windows-1252 an accent alone is never one.
fn mostly_utf8(bytes: &[u8]) -> bool {
    let (mut good, mut bad) = (0, 0);
    for c in bytes.utf8_chunks() {
        good += c.valid().chars().filter(|c| !c.is_ascii()).count();
        bad += usize::from(!c.invalid().is_empty());
    }
    good > bad
}

impl Encoding {
    /// `text` as bytes of a file in this encoding; `None` when it has a
    /// character the encoding cannot hold.
    pub(crate) fn encode(self, text: &str) -> Option<Vec<u8>> {
        let with_bom = |bom: &[u8], units: &mut dyn Iterator<Item = [u8; 2]>| {
            let mut v = bom.to_vec();
            v.extend(units.flatten());
            v
        };
        Some(match self {
            Encoding::Utf8 => text.as_bytes().to_vec(),
            Encoding::Utf8Bom => [BOM, text.as_bytes()].concat(),
            Encoding::Utf16Le => with_bom(
                &[0xFF, 0xFE],
                &mut text.encode_utf16().map(u16::to_le_bytes),
            ),
            Encoding::Utf16Be => with_bom(
                &[0xFE, 0xFF],
                &mut text.encode_utf16().map(u16::to_be_bytes),
            ),
            Encoding::Windows1252 => match WINDOWS_1252.encode(text) {
                (_, _, true) => return None,
                (Cow::Borrowed(b), ..) => b.to_vec(),
                (Cow::Owned(b), ..) => b,
            },
            Encoding::BrokenUtf8 => return None,
        })
    }

    /// How the encoding is named to the model, when it is not plain UTF-8.
    pub(crate) fn label(self) -> Option<&'static str> {
        match self {
            Encoding::Utf8 | Encoding::Utf8Bom | Encoding::BrokenUtf8 => None,
            Encoding::Utf16Le | Encoding::Utf16Be => Some("UTF-16"),
            Encoding::Windows1252 => Some("Windows-1252"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_encoding_comes_back_byte_by_byte() {
        let utf16 = |bom: [u8; 2], f: fn(u16) -> [u8; 2]| {
            let mut v = bom.to_vec();
            v.extend("ação 😀\r\n".encode_utf16().flat_map(f));
            v
        };
        for (bytes, encoding, text) in [
            ("ação\n".as_bytes().to_vec(), Encoding::Utf8, "ação\n"),
            (
                b"\xEF\xBB\xBFa\xC3\xA7\xC3\xA3o".to_vec(),
                Encoding::Utf8Bom,
                "ação",
            ),
            (
                utf16([0xFF, 0xFE], u16::to_le_bytes),
                Encoding::Utf16Le,
                "ação 😀\r\n",
            ),
            (
                utf16([0xFE, 0xFF], u16::to_be_bytes),
                Encoding::Utf16Be,
                "ação 😀\r\n",
            ),
            (
                b"a\xE7\xE3o \x80 10".to_vec(),
                Encoding::Windows1252,
                "ação € 10",
            ),
        ] {
            let d = decode(&bytes).unwrap();
            assert_eq!((d.encoding, d.text.as_str()), (encoding, text));
            assert_eq!(encoding.encode(&d.text).unwrap(), bytes);
        }
        // All 256 bytes but NUL, the undefined ones included.
        let all: Vec<u8> = (1..=255).collect();
        let d = decode(&all).unwrap();
        assert_eq!(d.encoding, Encoding::Windows1252);
        assert_eq!(d.encoding.encode(&d.text).unwrap(), all);
    }

    #[test]
    fn binaries_are_not_text_and_missing_characters_are_refused() {
        assert!(decode(b"PK\x03\x04\0\0").is_none());
        assert!(decode(b"\xFF\xFEa").is_none(), "half a character");
        assert!(Encoding::Windows1252.encode("ação 😀").is_none());
        assert!(Encoding::Utf8.encode("😀").is_some());
    }
}
