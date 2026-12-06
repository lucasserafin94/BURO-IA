//! The context window BURO picks per model.
//! - Cloud (always, whatever the app-wide setting says: that setting is
//!   for the models on this computer): the model's whole window (from its
//!   card, e.g. 1,000,000 tokens) less the answer it may write and a margin
//!   for BURO's rough token count; [`CLOUD_AUTO_FALLBACK`] when the card
//!   does not say. Cloud adapters never read `num_ctx` (it only sizes BURO's
//!   own trimming), so a large value costs no reload; resending a long
//!   history is made cheaper by the provider's prompt cache (Claude).
//! - Local llama.cpp, on "Automático": the largest window, from the model's maximum down in
//!   powers of two to [`LOCAL_AUTO_FLOOR`], whose memory plan fits the
//!   GPU's static budget with a margin and the f16 cache (never what is
//!   free right now, so the value is the same every turn and the model is
//!   not reloaded). Cached per model.
//! - Other runtimes: [`LOCAL_AUTO_FALLBACK`], capped by the model maximum.

use crate::model_presets::LoadSettings;
use crate::settings::AppSettings;
use crate::state::AppState;
use buro_runtime::KvCacheType;
use std::collections::HashMap;
use std::sync::Mutex;

/// Cloud model whose window is unknown.
pub const CLOUD_AUTO_FALLBACK: u32 = 128_000;
/// Local model whose window cannot be planned (and Ollama).
pub const LOCAL_AUTO_FALLBACK: u32 = 8192;
/// Smallest window the local search tries.
pub const LOCAL_AUTO_FLOOR: u32 = 4096;
/// Smallest window BURO ever uses.
const MIN_CONTEXT: u32 = 2048;
/// Answer room kept in a cloud window when the card does not give the
/// model's longest answer.
const CLOUD_OUTPUT_FALLBACK: u32 = 8192;
/// Share of the rest BURO fills: its token count (characters / 3.5)
/// undercounts code, numbers and non-Latin text.
const CLOUD_ESTIMATE_PERCENT: u64 = 85;

/// Window of a cloud model whose card says `card_context` and
/// `max_output`: all of it, except that the provider counts the prompt plus
/// the longest answer the request allows against the window, so that
/// answer (at most half the window) and a margin for the estimate stay free.
pub fn cloud_window(card_context: Option<u32>, max_output: Option<u32>) -> u32 {
    let window = card_context
        .filter(|c| *c > 0)
        .unwrap_or(CLOUD_AUTO_FALLBACK);
    let answer = max_output
        .filter(|o| *o > 0)
        .unwrap_or(CLOUD_OUTPUT_FALLBACK)
        .min(window / 2);
    let usable = u64::from(window - answer) * CLOUD_ESTIMATE_PERCENT / 100;
    u32::try_from(usable).unwrap_or(u32::MAX).max(MIN_CONTEXT)
}

/// The window of the cloud model `model` (before its own load override,
/// which still wins): the most the model takes, see [`cloud_window`].
pub fn cloud_context(state: &AppState, model: &str, model_max: Option<u32>) -> u32 {
    let max_output = state.cloud.card(model).and_then(|c| c.max_output_tokens);
    cloud_window(model_max, max_output)
}

/// Windows the local search tries, largest first: the model's maximum,
/// then each power of two below it down to [`LOCAL_AUTO_FLOOR`].
pub fn local_candidates(model_max: u32) -> Vec<u32> {
    let top = model_max.max(MIN_CONTEXT);
    let mut out = vec![top];
    if top <= LOCAL_AUTO_FLOOR {
        return out;
    }
    // The largest power of two strictly below the maximum.
    let mut c = 1u32 << (31 - (top - 1).leading_zeros());
    while c >= LOCAL_AUTO_FLOOR {
        out.push(c);
        c /= 2;
    }
    out
}

/// The largest candidate window for which `fits` holds, `None` when even
/// the smallest does not fit.
pub fn local_search(model_max: u32, fits: impl Fn(u32) -> bool) -> Option<u32> {
    local_candidates(model_max).into_iter().find(|c| fits(*c))
}

/// Everything the local search depends on: the cached value stays while
/// none of it changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalKey {
    pub max: u32,
    pub budget: u64,
    pub ram: u64,
    pub size: u64,
    pub cache: Option<KvCacheType>,
}

static LOCAL_CACHE: Mutex<Option<HashMap<String, (LocalKey, u32)>>> = Mutex::new(None);

/// The cached window of `model` for `key`, else `compute()` (then cached).
pub fn cached(model: &str, key: LocalKey, compute: impl FnOnce() -> u32) -> u32 {
    if let Ok(guard) = LOCAL_CACHE.lock() {
        if let Some((k, v)) = guard.as_ref().and_then(|m| m.get(model)) {
            if *k == key {
                return *v;
            }
        }
    }
    let v = compute();
    if let Ok(mut guard) = LOCAL_CACHE.lock() {
        guard
            .get_or_insert_with(HashMap::new)
            .insert(model.to_string(), (key, v));
    }
    v
}

/// The window BURO uses for `model` when the setting is "Automático"
/// (before the model's own load override, which still wins).
pub fn auto_context(
    state: &AppState,
    settings: &AppSettings,
    model: &str,
    model_max: Option<u32>,
    load: &LoadSettings,
) -> u32 {
    if buro_runtime::is_cloud_ref(model) {
        cloud_context(state, model, model_max)
    } else if buro_llama::parse_ref(model).is_some() {
        crate::memory::auto_context_local(state, settings, model, model_max, load)
    } else {
        crate::commands::chat::effective_context(settings, model_max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::chat::effective_context;
    use crate::settings::CONTEXT_AUTO;

    #[test]
    fn cloud_uses_the_whole_model_window() {
        // Claude (200k, answers up to 64k): the answer and the margin stay
        // free.
        assert_eq!(cloud_window(Some(200_000), Some(64_000)), 115_600);
        // Claude with 1M: no ceiling any more, the model's whole window.
        assert_eq!(cloud_window(Some(1_000_000), Some(64_000)), 795_600);
        // Gemini (1M).
        assert_eq!(cloud_window(Some(1_048_576), Some(65_536)), 835_584);
        // GPT-4o on OpenRouter (128k, 16k answers): a 120k-token document
        // no longer goes whole; it is condensed like before.
        let gpt = cloud_window(Some(128_000), Some(16_384));
        assert_eq!(gpt, 94_873);
        assert!(gpt + 16_384 < 128_000);
        // Answer size unknown: 8k kept free.
        assert_eq!(cloud_window(Some(32_768), None), 20_889);
        // An answer as long as the window keeps half of it.
        assert_eq!(cloud_window(Some(32_768), Some(32_768)), 13_926);
        // Window unknown: the fallback, with the same reserve.
        assert_eq!(cloud_window(None, None), 101_836);
        assert_eq!(cloud_window(Some(0), None), 101_836);
        // Every value leaves the answer room inside the window.
        for (w, o) in [(4096, 4096), (200_000, 128_000), (2_000_000, 8192)] {
            let v = cloud_window(Some(w), Some(o));
            assert!(v >= MIN_CONTEXT);
            assert!(v + o.min(w / 2) <= w);
        }
    }

    #[test]
    fn candidates_go_down_in_powers_of_two() {
        assert_eq!(
            local_candidates(131_072),
            vec![131_072, 65_536, 32_768, 16_384, 8192, 4096]
        );
        // Qwen3: 40960, then the powers of two below it.
        assert_eq!(
            local_candidates(40_960),
            vec![40_960, 32_768, 16_384, 8192, 4096]
        );
        assert_eq!(local_candidates(4096), vec![4096]);
        assert_eq!(local_candidates(2048), vec![2048]);
    }

    #[test]
    fn local_search_takes_the_largest_window_that_fits() {
        // A fake plan: 6 GB of weights, 100 kB of cache per token, 10 GB of
        // GPU.
        let plan = |ctx: u32| 6_000_000_000u64 + 100_000 * u64::from(ctx);
        let fits = |ctx: u32| plan(ctx) <= 10_000_000_000;
        assert_eq!(local_search(131_072, fits), Some(32_768));
        // Everything fits: the model's maximum.
        assert_eq!(local_search(40_960, |_| true), Some(40_960));
        // Nothing fits: the caller falls back.
        assert_eq!(local_search(131_072, |_| false), None);
    }

    #[test]
    fn the_cache_keeps_the_value_until_an_input_changes() {
        let key = LocalKey {
            max: 131_072,
            budget: 10,
            ram: 0,
            size: 1,
            cache: None,
        };
        let model = "llamacpp:test-cache/q4";
        assert_eq!(cached(model, key.clone(), || 32_768), 32_768);
        // Same inputs: no new plan.
        assert_eq!(cached(model, key.clone(), || unreachable!()), 32_768);
        // A different budget plans again.
        let other = LocalKey { budget: 20, ..key };
        assert_eq!(cached(model, other, || 65_536), 65_536);
    }

    #[test]
    fn other_runtimes_keep_the_old_default_under_auto() {
        let s = AppSettings {
            context_window: CONTEXT_AUTO,
            ..Default::default()
        };
        assert_eq!(effective_context(&s, Some(131_072)), LOCAL_AUTO_FALLBACK);
        assert_eq!(effective_context(&s, Some(4096)), 4096);
        assert_eq!(effective_context(&s, None), LOCAL_AUTO_FALLBACK);
    }
}
