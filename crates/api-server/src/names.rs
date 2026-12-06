//! Model names as other apps write them. BURO's own ids look like
//! `gemma3-12b/q4_k_m`; Ollama clients send `gemma3-12b:q4_k_m`,
//! `gemma3-12b:latest` or just `gemma3-12b`; BURO's internal reference
//! adds `llamacpp:` in front.

/// The installed id `requested` means, if any. Exact matches win; a bare
/// family name picks the first installed variant (the list is ordered by
/// preference).
pub fn resolve(requested: &str, installed: &[String]) -> Option<String> {
    let want = canonical(requested);
    if want.is_empty() {
        return None;
    }
    if let Some(id) = installed.iter().find(|id| canonical(id) == want) {
        return Some(id.clone());
    }
    if !want.contains('/') {
        return installed
            .iter()
            .find(|id| canonical(id).split('/').next() == Some(want.as_str()))
            .cloned();
    }
    None
}

/// Lowercase, no `llamacpp:` prefix, `:` between family and variant
/// turned into `/`, and Ollama's `:latest` dropped.
fn canonical(name: &str) -> String {
    let mut n = name.trim().to_ascii_lowercase();
    if let Some(rest) = n.strip_prefix("llamacpp:") {
        n = rest.to_string();
    }
    if let Some(rest) = n.strip_suffix(":latest") {
        n = rest.to_string();
    }
    if !n.contains('/') {
        if let Some((family, variant)) = n.split_once(':') {
            n = format!("{family}/{variant}");
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> Vec<String> {
        vec![
            "gemma3-12b/q4_k_m".into(),
            "qwen3-8b/q4_k_m".into(),
            "qwen3-8b/q8_0".into(),
        ]
    }

    #[test]
    fn accepts_the_names_clients_send() {
        let ids = ids();
        for name in [
            "gemma3-12b/q4_k_m",
            "llamacpp:gemma3-12b/q4_k_m",
            "gemma3-12b:q4_k_m",
            "GEMMA3-12B:Q4_K_M",
            "gemma3-12b",
            "gemma3-12b:latest",
        ] {
            assert_eq!(
                resolve(name, &ids).as_deref(),
                Some("gemma3-12b/q4_k_m"),
                "{name}"
            );
        }
        assert_eq!(
            resolve("qwen3-8b:q8_0", &ids).as_deref(),
            Some("qwen3-8b/q8_0")
        );
        // A bare family takes the first (preferred) variant.
        assert_eq!(
            resolve("qwen3-8b", &ids).as_deref(),
            Some("qwen3-8b/q4_k_m")
        );
    }

    #[test]
    fn unknown_names_resolve_to_nothing() {
        let ids = ids();
        for name in ["", "llama3", "gemma3-12b/q2_k", "../gemma3-12b", "gemma3"] {
            assert_eq!(resolve(name, &ids), None, "{name}");
        }
    }
}
