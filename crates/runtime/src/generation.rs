//! Per-request cancellation for an in-flight generation.
//!
//! Stop affects only the request that is current when it is called. A
//! request that finishes removes its own token and leaves a newer request
//! for the same conversation running.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct Slot {
    id: u64,
    token: CancellationToken,
}

struct Inner {
    next: u64,
    by_key: HashMap<String, Slot>,
}

/// In-flight generations, keyed by conversation.
#[derive(Clone)]
pub struct GenerationRegistry {
    inner: Arc<Mutex<Inner>>,
}

/// Owns one request. Dropping it clears the registry entry only when this
/// request is still the current one.
pub struct GenerationGuard {
    registry: GenerationRegistry,
    key: String,
    id: u64,
    token: CancellationToken,
}

impl GenerationRegistry {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                next: 1,
                by_key: HashMap::new(),
            })),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Starts a request. A previous request for `key` is cancelled.
    pub fn start(&self, key: &str) -> GenerationGuard {
        let token = CancellationToken::new();
        let id = {
            let mut g = self.lock();
            let id = g.next;
            g.next = g.next.wrapping_add(1);
            if let Some(prev) = g.by_key.insert(
                key.to_string(),
                Slot {
                    id,
                    token: token.clone(),
                },
            ) {
                prev.token.cancel();
            }
            id
        };
        GenerationGuard {
            registry: self.clone(),
            key: key.to_string(),
            id,
            token,
        }
    }

    /// Cancels the request currently registered for `key`.
    ///
    /// Returns false when nothing is in flight, so a stop that arrives
    /// before the request is registered is not applied to a later one.
    pub fn cancel(&self, key: &str) -> bool {
        match self.lock().by_key.get(key) {
            Some(slot) => {
                slot.token.cancel();
                true
            }
            None => false,
        }
    }

    /// Cancels and drops the current registration. A request that is still
    /// unwinding will not remove a replacement started afterwards.
    pub fn cancel_and_detach(&self, key: &str) -> bool {
        match self.lock().by_key.remove(key) {
            Some(slot) => {
                slot.token.cancel();
                true
            }
            None => false,
        }
    }

    fn finish(&self, key: &str, id: u64) {
        let mut g = self.lock();
        if g.by_key.get(key).is_some_and(|slot| slot.id == id) {
            g.by_key.remove(key);
        }
    }
}

impl Default for GenerationRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl GenerationGuard {
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }
}

impl Drop for GenerationGuard {
    fn drop(&mut self) {
        self.registry.finish(&self.key, self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finish_does_not_remove_a_newer_request() {
        let reg = GenerationRegistry::new();
        let older = reg.start("c");
        let newer = reg.start("c");
        assert!(older.is_cancelled());
        assert!(!newer.is_cancelled());
        drop(older);
        assert!(
            reg.cancel("c"),
            "the newer request must still be cancellable"
        );
        assert!(newer.is_cancelled());
        drop(newer);
        assert!(!reg.cancel("c"));
    }

    #[test]
    fn cancel_does_not_cross_conversations() {
        let reg = GenerationRegistry::new();
        let a = reg.start("a");
        let b = reg.start("b");
        assert!(reg.cancel("a"));
        assert!(a.is_cancelled());
        assert!(!b.is_cancelled());
        drop(a);
        assert!(!reg.cancel("a"));
        assert!(reg.cancel("b"));
    }

    #[test]
    fn cancel_before_start_is_not_stored() {
        let reg = GenerationRegistry::new();
        assert!(!reg.cancel("c"));
        let g = reg.start("c");
        assert!(!g.is_cancelled());
    }

    #[test]
    fn detach_lets_the_old_guard_finish_safely() {
        let reg = GenerationRegistry::new();
        let old = reg.start("c");
        assert!(reg.cancel_and_detach("c"));
        assert!(old.is_cancelled());
        let newer = reg.start("c");
        drop(old);
        assert!(!newer.is_cancelled());
        assert!(reg.cancel("c"));
    }
}
