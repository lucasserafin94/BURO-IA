//! Shared domain vocabulary used by every BURO crate.
//!
//! Kept intentionally small: anything that is owned by a single subsystem
//! lives in that subsystem's crate.

use serde::{Deserialize, Serialize};
use std::fmt;

pub const KIB: u64 = 1024;
pub const MIB: u64 = 1024 * KIB;
pub const GIB: u64 = 1024 * MIB;

/// What a model (or tool pipeline) is able to do. This is the vocabulary the
/// capability router and the model registry share; it is deliberately not
/// tied to any runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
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
    Reranking,
    BrowserAgent,
    ComputerUse,
    WebSearch,
}

impl Capability {
    pub const ALL: [Capability; 15] = [
        Capability::Chat,
        Capability::Reasoning,
        Capability::Coding,
        Capability::Tools,
        Capability::Vision,
        Capability::ImageGeneration,
        Capability::ImageEditing,
        Capability::SpeechToText,
        Capability::TextToSpeech,
        Capability::VideoGeneration,
        Capability::Embeddings,
        Capability::Reranking,
        Capability::BrowserAgent,
        Capability::ComputerUse,
        Capability::WebSearch,
    ];

    /// Capabilities that are served by a text LLM and therefore executable
    /// through the chat pipeline.
    pub fn is_text_generation(self) -> bool {
        matches!(
            self,
            Capability::Chat | Capability::Reasoning | Capability::Coding | Capability::Tools
        )
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Capability::Chat => "CHAT",
            Capability::Reasoning => "REASONING",
            Capability::Coding => "CODING",
            Capability::Tools => "TOOLS",
            Capability::Vision => "VISION",
            Capability::ImageGeneration => "IMAGE_GENERATION",
            Capability::ImageEditing => "IMAGE_EDITING",
            Capability::SpeechToText => "SPEECH_TO_TEXT",
            Capability::TextToSpeech => "TEXT_TO_SPEECH",
            Capability::VideoGeneration => "VIDEO_GENERATION",
            Capability::Embeddings => "EMBEDDINGS",
            Capability::Reranking => "RERANKING",
            Capability::BrowserAgent => "BROWSER_AGENT",
            Capability::ComputerUse => "COMPUTER_USE",
            Capability::WebSearch => "WEB_SEARCH",
        };
        f.write_str(s)
    }
}

/// Runtimes BURO knows how to talk to. Adding a runtime means adding a
/// variant here and an adapter in `buro-runtime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuntimeKind {
    Ollama,
    LlamaCpp,
    /// stable-diffusion.cpp (`sd-cli`), used for image generation.
    SdCpp,
    /// whisper.cpp (`whisper-cli`), used for speech-to-text.
    WhisperCpp,
    /// Piper, used for text-to-speech (natural voices, local).
    Piper,
    /// A cloud provider reached with the user's own API key (OpenRouter,
    /// Ollama Cloud, any OpenAI-compatible service). Opt-in.
    Cloud,
}

impl fmt::Display for RuntimeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RuntimeKind::Ollama => "ollama",
            RuntimeKind::LlamaCpp => "llama.cpp",
            RuntimeKind::SdCpp => "stable-diffusion.cpp",
            RuntimeKind::WhisperCpp => "whisper.cpp",
            RuntimeKind::Piper => "piper",
            RuntimeKind::Cloud => "cloud",
        })
    }
}

/// Where a piece of work is executed. Every execution records this so the UI
/// can always tell the user whether anything left the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Locality {
    Local,
    Cloud,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_serializes_screaming_snake() {
        let json = serde_json::to_string(&Capability::ImageGeneration).unwrap();
        assert_eq!(json, "\"IMAGE_GENERATION\"");
        let back: Capability = serde_json::from_str("\"SPEECH_TO_TEXT\"").unwrap();
        assert_eq!(back, Capability::SpeechToText);
    }

    #[test]
    fn display_matches_serde() {
        for cap in Capability::ALL {
            let json = serde_json::to_string(&cap).unwrap();
            assert_eq!(json.trim_matches('"'), cap.to_string());
        }
    }
}
