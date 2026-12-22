//! Runtime abstraction.
//!
//! The rest of BURO talks to inference engines exclusively through
//! [`RuntimeAdapter`]. Ollama is the first implementation, llama.cpp
//! (`llama-server`) the second, cloud providers (`CloudAdapter`, opt-in,
//! with the user's own key) the third; adding MLX, ComfyUI, whisper.cpp, … means
//! adding an adapter, not touching callers.

mod adapter;
mod cloud;
mod cloud_catalog;
mod cloud_images;
mod cloud_native;
mod cloud_usage;
mod controls;
mod llamacpp;
mod ndjson;
mod ollama;
mod process;
mod tool_args;

pub use adapter::*;
pub use cloud::{
    api_model, cloud_ref, is_cloud_ref, parse_cloud_ref, Cache, CloudAdapter, CloudProvider,
    Dialect, Meter, Pricing, CACHE_READ_FACTOR, CACHE_WRITE_FACTOR, CLOUD_REF_PREFIX,
};
pub use cloud_catalog::{
    apply_curated, apply_known, curated_families, known_models, size_label, tokens_label, usd,
    CloudModelCard, CuratedNotes, KnownModel, Modalities, ModelRole, Tier,
};
pub use cloud_images::OpenAiImages;
pub use cloud_native::{anthropic_cache_prefix, CachePrefix, TURN_CONTEXT_LABEL};
pub use cloud_usage::{ProviderUsage, UsageBar, UsageUnit};
pub use controls::{effort_from_template, Effort, EffortControl, ModelControlSpec};
pub use llamacpp::{image_mime, openai_messages, LlamaCppAdapter};
pub use ndjson::NdjsonDecoder;
pub use ollama::{kv_bytes_from_info, parse_block_count, KvCacheType, OllamaAdapter};
