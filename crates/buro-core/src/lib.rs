#![forbid(unsafe_code)]

pub const APP_NAME: &str = "BURO AI";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    Chat,
    Reasoning,
    Coding,
    Tools,
    Vision,
    ImageGeneration,
    ImageEditing,
    SpeechToText,
    TextToSpeech,
    VideoGeneration,
    Embeddings,
    BrowserAgent,
    ComputerUse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuntimeKind {
    Ollama,
    LlamaCpp,
    Mlx,
    ComfyUi,
    WhisperCpp,
    TextToSpeech,
    BrowserAgent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuInfo {
    pub vendor: GpuVendor,
    pub model: String,
    pub memory_total_bytes: Option<u64>,
    pub memory_available_bytes: Option<u64>,
    pub backend_capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardwareProfile {
    pub os: String,
    pub architecture: String,
    pub cpu: String,
    pub cpu_threads: usize,
    pub ram_total_bytes: u64,
    pub ram_available_bytes: u64,
    pub gpus: Vec<GpuInfo>,
    pub storage_available_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelDescriptor {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub capabilities: Vec<Capability>,
    pub supported_runtimes: Vec<RuntimeKind>,
    pub download_size_bytes: Option<u64>,
    pub license: Option<String>,
}
