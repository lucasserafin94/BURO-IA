//! How much RAM `llama-server` may use to keep prompts it already read.
//!
//! Left alone it takes up to 8 GB for prompts of other conversations
//! (`--cache-ram`) plus 32 checkpoints of the current one
//! (`--ctx-checkpoints`). The memory fills as conversations change, long
//! after BURO said the model fits, so it is sized here from the RAM that
//! stays free once the model is loaded.

const MIB: u64 = 1024 * 1024;
/// Kept free for the system and other programs before any of this counts.
const RAM_RESERVE: u64 = 2 * 1024 * MIB;
/// Largest `--cache-ram`: llama.cpp's own default.
const MAX_RAM_MIB: u64 = 8192;
/// Below this no long conversation fits, so the cache stays off. The saved
/// file of a conversation is then the only way back to it.
const MIN_RAM_MIB: u64 = 512;
const RAM_STEP_MIB: u64 = 256;
/// llama.cpp's default number of checkpoints.
const MAX_CHECKPOINTS: u64 = 32;
/// Enough to go on from the last message: one at its start and the ones
/// llama-server makes near the end of the prompt.
const FEW_CHECKPOINTS: u64 = 4;
/// Tokens a checkpoint holds. Only models with a sliding window (or a
/// recurrent state) make them; the window is up to 1024 tokens, plus a batch.
const CHECKPOINT_TOKENS: u32 = 1536;
/// Size of a checkpoint when the model's cache cost is not known.
const UNKNOWN_CHECKPOINT: u64 = 256 * MIB;

/// First llama.cpp build these options (and saving conversations that have
/// pictures) were checked against.
const CHECKED_BUILD: u32 = 12_007;

/// `--cache-ram` and `--ctx-checkpoints` of a start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptCache {
    /// MiB for prompts of other conversations; 0 turns it off.
    pub ram_mib: u32,
    /// Checkpoints kept for the conversation in use.
    pub checkpoints: u32,
}

impl PromptCache {
    /// Sizes both for `free` bytes of RAM left once the model is loaded: a
    /// quarter each of what stays after [`RAM_RESERVE`], and never more than
    /// `free` together.
    pub fn sized(free: u64, checkpoint: u64) -> Self {
        let checkpoint = checkpoint.max(1);
        let share = free.saturating_sub(RAM_RESERVE) / 4;
        let ram_mib = match (share / MIB).min(MAX_RAM_MIB) {
            m if m < MIN_RAM_MIB => 0,
            m => m / RAM_STEP_MIB * RAM_STEP_MIB,
        };
        // Without any checkpoint a model with a sliding window reads the
        // whole conversation at every message: a few are worth it even when
        // memory is short.
        let few = (FEW_CHECKPOINTS * checkpoint).min(free / 2);
        let count = (share.max(few) / checkpoint).min(MAX_CHECKPOINTS);
        let checkpoints = if count == 0 && free >= checkpoint {
            1
        } else {
            count
        };
        Self {
            ram_mib: u32::try_from(ram_mib).unwrap_or(0),
            checkpoints: u32::try_from(checkpoints).unwrap_or(0),
        }
    }

    /// Most RAM this takes, with checkpoints of `checkpoint` bytes.
    pub fn bytes(&self, checkpoint: u64) -> u64 {
        u64::from(self.ram_mib) * MIB + u64::from(self.checkpoints) * checkpoint
    }

    /// Whether the RAM cache is large enough for `bytes` of a conversation
    /// (llama-server skips one that is larger).
    pub fn holds(&self, bytes: u64) -> bool {
        self.ram_mib > 0 && bytes <= u64::from(self.ram_mib) * MIB
    }

    /// For the answer details.
    pub fn describe(&self) -> String {
        if self.ram_mib == 0 {
            return "Conversas guardadas na RAM: não (pouca memória livre).".into();
        }
        let tenths = (u64::from(self.ram_mib) * 10 + 512) / 1024;
        format!(
            "Conversas guardadas na RAM: até {},{} GB.",
            tenths / 10,
            tenths % 10
        )
    }
}

/// Size of one checkpoint, on the safe side, for a cache of `kv_per_token`
/// bytes (as it is stored) and a window of `context` tokens.
pub fn checkpoint_bytes(kv_per_token: Option<u64>, context: u32) -> u64 {
    match kv_per_token.filter(|k| *k > 0) {
        Some(kv) => kv * u64::from(context.min(CHECKPOINT_TOKENS)),
        None => UNKNOWN_CHECKPOINT,
    }
}

/// Whether the llama.cpp build `tag` (`b12007`, `prism-b12128-d7b2896`) is
/// one BURO checked these options against, or newer.
pub fn is_checked_build(tag: &str) -> bool {
    tag.split('-')
        .find_map(|p| p.strip_prefix('b')?.parse::<u32>().ok())
        .is_some_and(|n| n >= CHECKED_BUILD)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * MIB;
    /// Qwen3 8B: 144 KiB of cache per token.
    const KV_8B: u64 = 147_456;

    #[test]
    fn the_cache_follows_the_ram_left_by_the_model() {
        let ck = checkpoint_bytes(Some(KV_8B), 8192);
        assert_eq!(ck, 216 * MIB);
        // PC, RAM free on it, RAM the model takes, expected flags.
        let table = [
            ("8 GB", 3, 0, 0, 4),
            ("16 GB", 9, 0, 1792, 8),
            ("32 GB", 22, 0, 5120, 23),
            ("64 GB", 50, 0, 8192, 32),
            // 12 GB of a MoE model's experts in RAM.
            ("16 GB with a MoE", 13, 12, 0, 2),
            ("32 GB with a MoE", 22, 12, 2048, 9),
            ("64 GB with a MoE", 50, 12, 8192, 32),
        ];
        for (pc, free, model, ram_mib, checkpoints) in table {
            let left = (free - model) * GIB;
            let c = PromptCache::sized(left, ck);
            assert_eq!((c.ram_mib, c.checkpoints), (ram_mib, checkpoints), "{pc}");
        }
    }

    #[test]
    fn it_never_takes_more_than_what_is_free() {
        for ck in [
            1,
            10 * MIB,
            checkpoint_bytes(Some(KV_8B), 8192),
            UNKNOWN_CHECKPOINT,
            2 * GIB,
        ] {
            for free in (0..=64 * GIB).step_by(128 * 1024 * 1024) {
                let c = PromptCache::sized(free, ck);
                assert!(c.bytes(ck) <= free, "{c:?} of {free} with {ck}");
                assert!(u64::from(c.ram_mib) <= MAX_RAM_MIB);
                assert!(u64::from(c.checkpoints) <= MAX_CHECKPOINTS);
            }
        }
    }

    #[test]
    fn a_short_window_makes_smaller_checkpoints() {
        assert_eq!(checkpoint_bytes(Some(100), 1000), 100_000);
        assert_eq!(checkpoint_bytes(None, 8192), UNKNOWN_CHECKPOINT);
        assert_eq!(checkpoint_bytes(Some(0), 8192), UNKNOWN_CHECKPOINT);
    }

    #[test]
    fn a_conversation_larger_than_the_cache_is_not_in_it() {
        let c = PromptCache {
            ram_mib: 1024,
            checkpoints: 4,
        };
        assert!(c.holds(GIB));
        assert!(!c.holds(GIB + 1));
        let off = PromptCache { ram_mib: 0, ..c };
        assert!(!off.holds(0));
    }

    #[test]
    fn builds_are_told_by_their_number() {
        assert!(is_checked_build(crate::LLAMA_CPP_TAG));
        assert!(is_checked_build(crate::release::PRISM_TAG));
        assert!(is_checked_build("b12100"));
        assert!(!is_checked_build("b12006"));
        assert!(!is_checked_build("b6000"));
        for unknown in ["", "master", "b", "12007", "prism"] {
            assert!(!is_checked_build(unknown), "{unknown}");
        }
    }

    #[test]
    fn the_sentence_gives_the_size() {
        let c = |ram_mib| PromptCache {
            ram_mib,
            checkpoints: 4,
        };
        assert_eq!(
            c(1792).describe(),
            "Conversas guardadas na RAM: até 1,8 GB."
        );
        assert_eq!(
            c(8192).describe(),
            "Conversas guardadas na RAM: até 8,0 GB."
        );
        assert!(c(0).describe().contains("pouca memória livre"));
    }
}
