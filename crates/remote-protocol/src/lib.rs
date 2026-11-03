//! BURO Remote Protocol, version 1.
//!
//! Messages between the Desktop host and a paired Mobile device. Every
//! frame is an [`Envelope`]; on the wire it travels inside an end-to-end
//! encrypted session (see `docs/remote/PROPOSAL.md`), so the relay only
//! routes opaque ciphertext.
//!
//! Design rules:
//! - **Versioned**: `v` on every envelope, negotiated in `Hello`/`Welcome`.
//! - **Idempotent**: commands carry a client-generated id; the host replays
//!   the original result instead of executing twice.
//! - **Resumable**: host events carry a per-conversation `seq`; a device
//!   resumes with `Resume { after_seq }`.
//! - **No raw shell**: there is no command that executes arbitrary code on
//!   the host. Everything is a `TurnRequest` that goes through the router,
//!   agents and the permissions engine.

pub mod calls;
mod order;
pub mod pairing;
pub mod relay;

pub use calls::{RemoteMethod, RemoteScope};
pub use order::{IdempotencyCache, ReorderBuffer};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u16 = 1;
/// Versions this build can speak, newest first.
pub const SUPPORTED_VERSIONS: &[u16] = &[1];
/// Largest encoded envelope accepted (asset data travels in chunks).
pub const MAX_ENVELOPE_BYTES: usize = 512 * 1024;
/// Asset chunk size (before base64).
pub const ASSET_CHUNK_BYTES: usize = 256 * 1024;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ProtocolError {
    #[error("malformed message: {0}")]
    Malformed(String),
    #[error("message too large ({0} bytes)")]
    TooLarge(usize),
    #[error("unsupported protocol version {0}")]
    UnsupportedVersion(u16),
}

/// Picks the highest version both sides support.
pub fn negotiate(client_versions: &[u16]) -> Option<u16> {
    SUPPORTED_VERSIONS
        .iter()
        .copied()
        .find(|v| client_versions.contains(v))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    /// Protocol version of this message.
    pub v: u16,
    pub message_id: String,
    pub device_id: String,
    pub host_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// Per-conversation sequence number of host events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    pub ts: DateTime<Utc>,
    #[serde(flatten)]
    pub message: Message,
}

impl Envelope {
    pub fn new(device_id: &str, host_id: &str, message: Message) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            message_id: uuid::Uuid::new_v4().to_string(),
            device_id: device_id.into(),
            host_id: host_id.into(),
            conversation_id: None,
            turn_id: None,
            seq: None,
            ts: Utc::now(),
            message,
        }
    }

    pub fn in_conversation(mut self, conversation_id: &str, turn_id: Option<&str>) -> Self {
        self.conversation_id = Some(conversation_id.into());
        self.turn_id = turn_id.map(String::from);
        self
    }

    pub fn with_seq(mut self, seq: u64) -> Self {
        self.seq = Some(seq);
        self
    }

    pub fn encode(&self) -> Result<String, ProtocolError> {
        let s = serde_json::to_string(self).map_err(|e| ProtocolError::Malformed(e.to_string()))?;
        if s.len() > MAX_ENVELOPE_BYTES {
            return Err(ProtocolError::TooLarge(s.len()));
        }
        Ok(s)
    }

    pub fn decode(s: &str) -> Result<Self, ProtocolError> {
        if s.len() > MAX_ENVELOPE_BYTES {
            return Err(ProtocolError::TooLarge(s.len()));
        }
        let env: Envelope =
            serde_json::from_str(s).map_err(|e| ProtocolError::Malformed(e.to_string()))?;
        if !SUPPORTED_VERSIONS.contains(&env.v) {
            return Err(ProtocolError::UnsupportedVersion(env.v));
        }
        Ok(env)
    }
}

// ------------------------------------------------------------------ shared

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationSummary {
    pub id: String,
    pub title: String,
    pub updated_at: DateTime<Utc>,
    /// Highest event sequence number in this conversation.
    pub last_seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    Notice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageStatus {
    Complete,
    Streaming,
    Error,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub role: Role,
    pub content: String,
    pub status: MessageStatus,
    pub created_at: DateTime<Utc>,
    /// Structured payload (image, install card, sources, attachments).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<serde_json::Value>,
    /// How the answer was made (model, tokens, time), as in the window's details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentKind {
    Text,
    Code,
    Pdf,
    Image,
    Audio,
    Video,
    Other,
}

/// A file uploaded to the host earlier with `UploadChunk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRef {
    pub upload_id: String,
    pub name: String,
    pub kind: AttachmentKind,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RiskLevel {
    ReadOnly,
    SafeAction,
    Write,
    Destructive,
    Privileged,
}

impl RiskLevel {
    /// Device-side user verification (Face ID) required before approving.
    pub fn requires_biometrics(self) -> bool {
        self >= RiskLevel::Destructive
    }
}

/// Where a device stands with the host after the encrypted handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PairingState {
    /// The person must confirm the 6-digit code on the computer.
    Waiting,
    Accepted,
    Rejected,
    /// Unknown or revoked device.
    Unauthorized,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalDecision {
    Allow,
    /// Allow this kind of action for the rest of the conversation.
    Conversation,
    Deny,
}

impl ApprovalDecision {
    pub fn allows(self) -> bool {
        self != ApprovalDecision::Deny
    }
}

/// What a paired device sees about the host. No technical internals.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInfo {
    pub host_name: String,
    pub app_version: String,
    /// High-level capabilities ready right now (e.g. `CHAT`, `IMAGE_GENERATION`).
    pub capabilities: Vec<String>,
    pub active_turns: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallOption {
    pub install_ref: String,
    pub model_name: String,
    pub rating: String,
    pub download_size: u64,
    pub recommended: bool,
}

/// One operational step of an agent turn. Never contains private model
/// reasoning — only what the agent is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolKind {
    Browser,
    Computer,
    Terminal,
    Filesystem,
    Http,
    Search,
    Mcp,
    Other,
}

// ---------------------------------------------------------------- messages

/// Every message type, both directions. Adjacently tagged so the wire form
/// is `{ "type": "...", "payload": { ... } }` next to the envelope fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all_fields = "camelCase")]
pub enum Message {
    // ---- device → host ------------------------------------------------
    Hello {
        versions: Vec<u16>,
        device_name: String,
        app_version: String,
    },
    /// Ask for every event of a conversation after `after_seq`.
    Resume {
        conversation_id: String,
        after_seq: u64,
    },
    ListConversations {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
    },
    GetMessages {
        conversation_id: String,
    },
    /// `client_turn_id` makes the request idempotent across reconnects.
    TurnRequest {
        client_turn_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation_id: Option<String>,
        text: String,
        #[serde(default)]
        attachments: Vec<AttachmentRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    CancelTurn {
        turn_id: String,
    },
    /// Signed by the device key over `(approval_id, nonce, decision)`.
    ApprovalResponse {
        approval_id: String,
        nonce: String,
        decision: ApprovalDecision,
        signature: String,
        /// The device verified the user (Face ID) before signing.
        user_verified: bool,
    },
    InstallAndContinue {
        pending_id: String,
        install_ref: String,
        #[serde(default)]
        always_auto: bool,
    },
    UploadChunk {
        upload_id: String,
        name: String,
        kind: AttachmentKind,
        total_size: u64,
        offset: u64,
        /// Base64 bytes.
        data: String,
        last: bool,
    },
    GetAsset {
        asset_id: String,
        offset: u64,
        length: u64,
    },
    /// Highest `seq` the device has stored for a conversation.
    Ack {
        conversation_id: String,
        seq: u64,
    },
    Ping,
    /// Calls one app function (see [`RemoteMethod`]); answered by `CallResult`.
    Call {
        call_id: String,
        method: RemoteMethod,
        #[serde(default)]
        args: serde_json::Value,
        /// The phone confirmed the person (Face ID / biometrics).
        #[serde(default)]
        user_verified: bool,
    },

    // ---- host → device ------------------------------------------------
    Welcome {
        version: u16,
        host: HostInfo,
    },
    VersionMismatch {
        supported: Vec<u16>,
    },
    HostPresence {
        online: bool,
        host: HostInfo,
    },
    ConversationList {
        items: Vec<ConversationSummary>,
    },
    Messages {
        conversation_id: String,
        items: Vec<ChatMessage>,
        last_seq: u64,
    },
    ConversationUpdated {
        conversation: ConversationSummary,
    },
    /// Reply to `TurnRequest`; `duplicate` when it was already accepted.
    TurnAccepted {
        client_turn_id: String,
        turn_id: String,
        conversation_id: String,
        duplicate: bool,
    },
    TurnStarted {
        user_message: ChatMessage,
        assistant_message_id: String,
        /// Friendly name of what is working on it ("Qwen 3.8", "Z-Image").
        worker: String,
    },
    MessageDelta {
        message_id: String,
        text: String,
    },
    ProgressUpdated {
        message_id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total: Option<u32>,
    },
    ToolStarted {
        step_id: String,
        tool: ToolKind,
        /// Short user-facing summary ("Abrindo página da NVIDIA…").
        summary: String,
    },
    ToolProgress {
        step_id: String,
        summary: String,
    },
    ToolCompleted {
        step_id: String,
        ok: bool,
        summary: String,
    },
    BrowserScreenshot {
        step_id: String,
        asset_id: String,
        /// Small preview (base64 JPEG/WebP), full size via `GetAsset`.
        thumbnail: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    ComputerScreenshot {
        step_id: String,
        asset_id: String,
        thumbnail: String,
    },
    TerminalOutput {
        step_id: String,
        /// Redacted, size-capped excerpt.
        text: String,
    },
    FileChanged {
        step_id: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<String>,
    },
    DownloadStarted {
        download_id: String,
        name: String,
        total_bytes: u64,
    },
    DownloadProgress {
        download_id: String,
        completed_bytes: u64,
        total_bytes: u64,
    },
    DownloadCompleted {
        download_id: String,
        ok: bool,
    },
    InstallRequired {
        pending_id: String,
        capability: String,
        message: ChatMessage,
        options: Vec<InstallOption>,
    },
    ApprovalRequired {
        approval_id: String,
        nonce: String,
        action: String,
        target: String,
        risk: RiskLevel,
        /// What the agent wants to do, in plain words.
        #[serde(default)]
        summary: String,
        /// "Allow for this conversation" may be offered (never for
        /// destructive or privileged actions).
        #[serde(default)]
        can_allow_conversation: bool,
        /// Who provides the tool: "BURO" or e.g. "servidor MCP SQLite".
        #[serde(default)]
        origin: String,
        /// A tool result earlier in this request tried to give the assistant
        /// orders; the card warns about it.
        #[serde(default)]
        after_injection: bool,
        expires_at: DateTime<Utc>,
    },
    AssetCreated {
        asset_id: String,
        message_id: String,
        kind: AttachmentKind,
        name: String,
        size: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thumbnail: Option<String>,
    },
    AssetChunk {
        asset_id: String,
        offset: u64,
        total_size: u64,
        data: String,
        last: bool,
    },
    TurnCompleted {
        message: ChatMessage,
    },
    TurnFailed {
        code: String,
        error: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<ChatMessage>,
    },
    Error {
        code: String,
        message: String,
        /// Set when a `GetAsset` failed, so the phone stops waiting for it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asset_id: Option<String>,
    },
    Pong,
    /// First message after the handshake; `Accepted` lets the device `Hello`.
    PairingStatus {
        state: PairingState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// An approval was answered (here or on the computer) or expired.
    ApprovalResolved {
        approval_id: String,
        allowed: bool,
    },
    /// The streamed text of a message was discarded (the agent called a tool).
    MessageReset {
        message_id: String,
    },
    CallResult {
        call_id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<serde_json::Value>,
        /// `permission_denied`, `verification_required`, `invalid`…
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

impl Message {
    /// Messages a device may send. Hosts reject anything else from a device.
    pub fn is_device_command(&self) -> bool {
        matches!(
            self,
            Message::Hello { .. }
                | Message::Resume { .. }
                | Message::ListConversations { .. }
                | Message::GetMessages { .. }
                | Message::TurnRequest { .. }
                | Message::CancelTurn { .. }
                | Message::ApprovalResponse { .. }
                | Message::InstallAndContinue { .. }
                | Message::UploadChunk { .. }
                | Message::GetAsset { .. }
                | Message::Ack { .. }
                | Message::Call { .. }
                | Message::Ping
        )
    }

    /// Events that belong to a conversation's ordered, resumable stream.
    pub fn is_sequenced_event(&self) -> bool {
        matches!(
            self,
            Message::ConversationUpdated { .. }
                | Message::TurnStarted { .. }
                | Message::MessageDelta { .. }
                | Message::ProgressUpdated { .. }
                | Message::ToolStarted { .. }
                | Message::ToolProgress { .. }
                | Message::ToolCompleted { .. }
                | Message::BrowserScreenshot { .. }
                | Message::ComputerScreenshot { .. }
                | Message::TerminalOutput { .. }
                | Message::FileChanged { .. }
                | Message::InstallRequired { .. }
                | Message::ApprovalRequired { .. }
                | Message::ApprovalResolved { .. }
                | Message::MessageReset { .. }
                | Message::AssetCreated { .. }
                | Message::TurnCompleted { .. }
                | Message::TurnFailed { .. }
        )
    }

    /// Never written to logs (may contain private screen content).
    pub fn is_sensitive(&self) -> bool {
        matches!(
            self,
            Message::BrowserScreenshot { .. }
                | Message::ComputerScreenshot { .. }
                | Message::TerminalOutput { .. }
                | Message::AssetChunk { .. }
                | Message::UploadChunk { .. }
        )
    }
}

/// Canonical bytes a device signs when answering an approval.
pub fn approval_signing_payload(
    approval_id: &str,
    nonce: &str,
    decision: ApprovalDecision,
) -> Vec<u8> {
    let d = match decision {
        ApprovalDecision::Allow => "allow",
        ApprovalDecision::Conversation => "conversation",
        ApprovalDecision::Deny => "deny",
    };
    format!("buro-approval-v1\n{approval_id}\n{nonce}\n{d}").into_bytes()
}

#[cfg(test)]
mod tests;
