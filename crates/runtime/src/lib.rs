//! Runtime abstraction.
//!
//! The rest of BURO talks to inference engines exclusively through
//! [`RuntimeAdapter`]. Ollama is the first implementation, llama.cpp
//! (`llama-server`) the second; adding MLX, ComfyUI, whisper.cpp, … means
//! adding an adapter, not touching callers.

mod adapter;
mod generation;
mod llamacpp;
mod ndjson;
mod ollama;
mod process;

pub use adapter::*;
pub use generation::{GenerationGuard, GenerationRegistry};
pub use llamacpp::LlamaCppAdapter;
pub use ndjson::NdjsonDecoder;
pub use ollama::{parse_block_count, OllamaAdapter};
