use std::collections::{BTreeMap, HashMap, VecDeque};

/// Delivers sequenced events in order exactly once: duplicates and events
/// at or below the last delivered `seq` are dropped, gaps are buffered
/// until filled (the caller asks the host to `Resume` when a gap persists).
#[derive(Debug, Clone)]
pub struct ReorderBuffer<T> {
    last: u64,
    pending: BTreeMap<u64, T>,
    max_pending: usize,
}

impl<T> ReorderBuffer<T> {
    /// `last_delivered` is the last `seq` already stored (0 = none).
    pub fn new(last_delivered: u64, max_pending: usize) -> Self {
        Self {
            last: last_delivered,
            pending: BTreeMap::new(),
            max_pending,
        }
    }

    pub fn last_delivered(&self) -> u64 {
        self.last
    }

    /// True when events are waiting for a missing `seq`.
    pub fn has_gap(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Offers one event; returns every event now deliverable, in order.
    pub fn push(&mut self, seq: u64, item: T) -> Vec<(u64, T)> {
        if seq <= self.last || self.pending.contains_key(&seq) {
            return Vec::new();
        }
        if self.pending.len() >= self.max_pending {
            // Too far behind: drop the farthest so memory stays bounded;
            // the gap is recovered with `Resume`.
            if let Some((&far, _)) = self.pending.iter().next_back() {
                if seq > far {
                    return Vec::new();
                }
                self.pending.remove(&far);
            }
        }
        self.pending.insert(seq, item);
        let mut out = Vec::new();
        while let Some(item) = self.pending.remove(&(self.last + 1)) {
            self.last += 1;
            out.push((self.last, item));
        }
        out
    }
}

/// Bounded memory of recently seen ids with their stored result, so a
/// retried command returns the original answer instead of running again.
#[derive(Debug, Clone)]
pub struct IdempotencyCache<V> {
    map: HashMap<String, V>,
    order: VecDeque<String>,
    capacity: usize,
}

impl<V: Clone> IdempotencyCache<V> {
    pub fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn get(&self, id: &str) -> Option<V> {
        self.map.get(id).cloned()
    }

    /// Stores the result for `id`; returns the existing one if present.
    pub fn insert(&mut self, id: &str, value: V) -> Option<V> {
        if let Some(v) = self.map.get(id) {
            return Some(v.clone());
        }
        if self.order.len() >= self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.order.push_back(id.to_string());
        self.map.insert(id.to_string(), value);
        None
    }
}
