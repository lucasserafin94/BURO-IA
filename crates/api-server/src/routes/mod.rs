//! The HTTP handlers, one file per API.

pub(crate) mod anthropic;
pub(crate) mod catalog;
pub(crate) mod embeddings;
pub(crate) mod ollama;
pub(crate) mod openai;

/// A fresh `msg_…` id for an Anthropic answer.
pub(crate) fn message_id() -> String {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let h = Sha256::digest(format!("{nanos}:{n}").as_bytes());
    let hex: String = h.iter().take(12).map(|b| format!("{b:02x}")).collect();
    format!("msg_{hex}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_ids_are_unique() {
        assert!(message_id().starts_with("msg_"));
        assert_ne!(message_id(), message_id());
    }
}
