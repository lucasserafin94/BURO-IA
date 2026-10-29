//! Image generation for BURO.
//!
//! The first engine is stable-diffusion.cpp: one small native binary per
//! platform (Vulkan / Metal / CPU) that BURO installs on demand, with model
//! weights pinned by sha256 in the curated registry. Generations run as a
//! child process, so GPU memory is returned to the system as soon as an
//! image is done and the chat model can be reloaded.

pub use buro_model_manager::http as download;
mod sdcpp;

pub use sdcpp::{
    edit_size, parse_devices, parse_progress, pick_device, select_asset, GenerateOutcome,
    GenerateRequest, ImageBackend, ReleaseAsset, SdCppEngine, SD_CPP_TAG,
};
