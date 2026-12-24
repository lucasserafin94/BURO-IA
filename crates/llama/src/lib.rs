//! BURO's own chat engine, built on llama.cpp.
//!
//! - [`release`]: pinned `llama-server` builds (CUDA, Vulkan, Metal, CPU)
//!   chosen from the hardware profile and verified by sha256;
//! - [`LlamaEngine`]: GGUF models downloaded from Hugging Face (pinned in
//!   the catalog) and one supervised `llama-server` process on 127.0.0.1
//!   with a per-process API key. It implements
//!   [`buro_runtime::RuntimeAdapter`], so chat, tools and vision work as
//!   they do with Ollama;
//! - [`LlamaPuller`]: installs the engine and a model through the download
//!   queue.

pub mod builds;
mod engine;
pub mod gguf;
pub mod prompt_cache;
mod puller;
pub mod release;

pub use engine::{
    builtin_chat_template, parse_devices, parse_ref, pick_device, InUse, LaunchSettings,
    LlamaEngine, LoadOverrides, Tuning, ALL_GPU_LAYERS, BUILTIN_CHAT_TEMPLATES, DEFAULT_CONTEXT,
    MAX_PARALLEL, UNSUPPORTED_FORMAT,
};
pub use prompt_cache::PromptCache;
pub use puller::LlamaPuller;
pub use release::{select_package, Flavor, LlamaBackend, Package, LLAMA_CPP_TAG};

/// The build for this machine (`std::env::consts` names match the table).
pub fn package_for(hw: Option<&buro_hardware::HardwareProfile>) -> Option<&'static Package> {
    select_package(std::env::consts::OS, std::env::consts::ARCH, hw)
}
