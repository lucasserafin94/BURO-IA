//! Cosine top-k over locally stored vectors. No database and no model:
//! callers pass the query vector and the candidate vectors.

#[derive(Debug, Clone, PartialEq)]
pub struct ScoredHit<T> {
    pub item: T,
    pub score: f32,
}

/// Cosine similarity in `[-1, 1]`. Mismatched lengths, empty vectors and
/// non-finite values score 0 so a bad embedding cannot outrank real hits.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (x, y) in a.iter().zip(b.iter()) {
        if !x.is_finite() || !y.is_finite() {
            return 0.0;
        }
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        return 0.0;
    }
    let score = dot / (na.sqrt() * nb.sqrt());
    if score.is_finite() {
        score
    } else {
        0.0
    }
}

/// Highest cosine scores first. Hits below `min_score` are dropped.
/// `k == 0` returns nothing.
pub fn top_k<T: Clone>(
    items: &[(T, Vec<f32>)],
    query: &[f32],
    k: usize,
    min_score: f32,
) -> Vec<ScoredHit<T>> {
    if k == 0 {
        return Vec::new();
    }
    let mut scored: Vec<ScoredHit<T>> = items
        .iter()
        .map(|(item, vector)| ScoredHit {
            item: item.clone(),
            score: cosine(query, vector),
        })
        .filter(|hit| hit.score >= min_score)
        .collect();
    scored.sort_by(|a, b| b.score.total_cmp(&a.score));
    scored.truncate(k);
    scored
}

/// Little-endian f32 bytes, the form stored in SQLite.
pub fn encode_f32(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

pub fn decode_f32(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.len() % 4 != 0 {
        return None;
    }
    Some(
        bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<(&'static str, Vec<f32>)> {
        vec![
            ("a", vec![1.0, 0.0, 0.0]),
            ("b", vec![0.0, 1.0, 0.0]),
            ("c", vec![0.9, 0.1, 0.0]),
        ]
    }

    #[test]
    fn identical_vector_ranks_first() {
        let hits = top_k(&items(), &[1.0, 0.0, 0.0], 2, 0.2);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].item, "a");
        assert!(hits[0].score > 0.99);
        assert_eq!(hits[1].item, "c");
        assert!(hits[1].score > hits.get(2).map(|h| h.score).unwrap_or(0.0));
    }

    #[test]
    fn orthogonal_and_zero_vectors_are_dropped() {
        let hits = top_k(&items(), &[0.0, 0.0, 1.0], 5, 0.2);
        assert!(hits.is_empty());
        assert_eq!(cosine(&[0.0, 0.0], &[1.0, 0.0]), 0.0);
        assert_eq!(cosine(&[1.0], &[1.0, 0.0]), 0.0);
        assert_eq!(cosine(&[f32::NAN], &[1.0]), 0.0);
    }

    #[test]
    fn top_k_respects_k_and_threshold() {
        let hits = top_k(&items(), &[1.0, 0.0, 0.0], 1, 0.0);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item, "a");
        assert!(top_k(&items(), &[1.0, 0.0, 0.0], 0, 0.0).is_empty());
        let strict = top_k(&items(), &[1.0, 0.0, 0.0], 5, 0.999);
        assert_eq!(strict.len(), 1);
        assert_eq!(strict[0].item, "a");
    }

    #[test]
    fn embedding_bytes_roundtrip() {
        let v = vec![0.25, -1.5, 42.0];
        let back = decode_f32(&encode_f32(&v)).unwrap();
        assert_eq!(back, v);
        assert!(decode_f32(&[1, 2, 3]).is_none());
    }
}
