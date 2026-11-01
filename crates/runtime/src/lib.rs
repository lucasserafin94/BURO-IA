//! Runtime abstraction.
//!
//! The rest of BURO talks to inference engines exclusively through
//! [`RuntimeAdapter`]. Ollama is the first implementation, llama.cpp
//! (`llama-server`) the second; adding MLX, ComfyUI, whisper.cpp, … means
//! adding an adapter, not touching callers.

mod adapter;
mod llamacpp;
mod ndjson;
mod ollama;
mod process;

pub use adapter::*;
pub use llamacpp::{image_mime, openai_messages, LlamaCppAdapter};
pub use ndjson::NdjsonDecoder;
pub use ollama::{kv_bytes_from_info, parse_block_count, KvCacheType, OllamaAdapter};
