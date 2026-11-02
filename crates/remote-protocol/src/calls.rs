//! App functions a paired phone may call on the computer (settings, models,
//! tasks, memory, skills…). A closed list: anything else is not a method.
//! Each method belongs to a scope the person can turn off per phone on the
//! computer; calls that widen what BURO can do also need the phone's
//! biometrics (`user_verified`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteScope {
    /// Rename and delete conversations.
    Conversations,
    /// Settings, including internet access and automatic installs.
    Settings,
    /// Install, remove, load and unload models.
    Models,
    Tasks,
    Memory,
    Skills,
    /// See and drive the BURO browser window (live view, taps, typing).
    Browser,
}

impl RemoteScope {
    pub const ALL: [RemoteScope; 7] = [
        RemoteScope::Conversations,
        RemoteScope::Settings,
        RemoteScope::Models,
        RemoteScope::Tasks,
        RemoteScope::Memory,
        RemoteScope::Skills,
        RemoteScope::Browser,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            RemoteScope::Conversations => "conversations",
            RemoteScope::Settings => "settings",
            RemoteScope::Models => "models",
            RemoteScope::Tasks => "tasks",
            RemoteScope::Memory => "memory",
            RemoteScope::Skills => "skills",
            RemoteScope::Browser => "browser",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteMethod {
    // Read-only, always allowed for a paired phone.
    GetPermissions,
    /// Expo push token of this phone (`null` turns notifications off).
    SetPushToken,
    GetAppInfo,
    GetHardwareProfile,
    GetRuntimeStatus,
    /// Speech to text of a voice message sent with `UploadChunk`.
    TranscribeUpload,
    GetSpeechStatus,
    /// Natural-voice status (Piper) and the voice to install.
    GetTtsStatus,
    /// Reads a message aloud with the computer's natural voice: returns a WAV asset id.
    SpeakMessage,
    /// How full the model's context is (the side panel's "Contexto").
    GetContextUsage,
    /// Generated files (the side panel's "Saídas").
    ListOutputs,
    /// Installs voice recognition on the computer (first voice message).
    PrepareSpeech,
    /// MCP servers connected on the computer and their tools (read only:
    /// servers are added and allowed on the computer).
    ListMcpServers,
    /// Cloud models the computer offers in the picker, with their price and
    /// whether they can answer now. The computer is the one that calls them.
    ListCloudModels,
    /// Usage popover of a cloud model: BURO's limits and the provider's.
    GetCloudUsage,
    /// Effort and fast mode under the message box, per conversation.
    GetModelControls,
    SetModelControls,
    // settings
    GetSettings,
    UpdateSettings,
    ListAuditLog,
    /// Refreshes the signed model catalog.
    UpdateRegistry,
    /// Whether the Brave Search key is set (never the key itself).
    SearchKeyStatus,
    /// Saves (or, with `null`, removes) the Brave Search key on the computer.
    SetSearchKey,
    // models
    ListInstalledModels,
    GetRecommendations,
    StartModelDownload,
    CancelDownload,
    ListDownloads,
    DeleteModel,
    GetLoadedModels,
    UnloadModel,
    GetMemoryStatus,
    SetModelGpuSplit,
    /// Answers the "split between GPU and RAM?" card of a request.
    ResolveMemorySplit,
    DeclineMemorySplit,
    /// Hugging Face: GGUF repositories, a repository's files (with fit for
    /// this computer), adding one to the personal catalog, removing it.
    HfSearch,
    HfRepoFiles,
    AddHfModel,
    RemoveCustomModel,
    // conversations
    RenameConversation,
    DeleteConversation,
    /// Markdown or JSON text of a conversation, to share from the phone.
    ExportConversation,
    /// Starts "Compactar agora" on the computer (progress comes as the
    /// conversation's "Contexto compactado" line).
    CompactContext,
    /// Undoes a compaction: the old messages go back whole.
    UndoCompaction,
    /// Opens a generated file with the computer's default app.
    OpenOutput,
    /// Shows a generated file in the computer's file manager.
    RevealOutput,
    // tasks
    ListTasks,
    CreateTask,
    SetTaskEnabled,
    DeleteTask,
    RunTaskNow,
    // skills
    ListSkills,
    SetSkillEnabled,
    SaveCustomSkill,
    DeleteCustomSkill,
    // browser
    BrowserFrame,
    BrowserGo,
    BrowserClick,
    BrowserInput,
    BrowserNav,
    BrowserClose,
    // memory
    ListMemories,
    AddMemory,
    DeleteMemory,
}

impl RemoteMethod {
    pub fn scope(self) -> Option<RemoteScope> {
        use RemoteMethod::*;
        Some(match self {
            GetPermissions | SetPushToken | GetAppInfo | GetHardwareProfile | GetRuntimeStatus
            | TranscribeUpload | GetSpeechStatus | GetTtsStatus | SpeakMessage
            | GetContextUsage | ListOutputs | ListMcpServers | ListCloudModels | GetCloudUsage
            | GetModelControls | SetModelControls => return None,
            GetSettings | UpdateSettings | ListAuditLog | UpdateRegistry | SearchKeyStatus
            | SetSearchKey => RemoteScope::Settings,
            ListInstalledModels | GetRecommendations | StartModelDownload | CancelDownload
            | ListDownloads | DeleteModel | GetLoadedModels | UnloadModel | PrepareSpeech
            | GetMemoryStatus | SetModelGpuSplit | ResolveMemorySplit | DeclineMemorySplit
            | HfSearch | HfRepoFiles | AddHfModel | RemoveCustomModel => RemoteScope::Models,
            RenameConversation | DeleteConversation | ExportConversation | CompactContext
            | UndoCompaction | OpenOutput | RevealOutput => RemoteScope::Conversations,
            ListTasks | CreateTask | SetTaskEnabled | DeleteTask | RunTaskNow => RemoteScope::Tasks,
            ListSkills | SetSkillEnabled | SaveCustomSkill | DeleteCustomSkill => {
                RemoteScope::Skills
            }
            BrowserFrame | BrowserGo | BrowserClick | BrowserInput | BrowserNav | BrowserClose => {
                RemoteScope::Browser
            }
            ListMemories | AddMemory | DeleteMemory => RemoteScope::Memory,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_scopes() {
        assert_eq!(
            serde_json::to_string(&RemoteMethod::UpdateSettings).unwrap(),
            r#""updateSettings""#
        );
        assert!(serde_json::from_str::<RemoteMethod>(r#""runShell""#).is_err());
        assert_eq!(RemoteMethod::GetAppInfo.scope(), None);
        assert_eq!(RemoteMethod::DeleteModel.scope(), Some(RemoteScope::Models));
        assert_eq!(RemoteMethod::AddHfModel.scope(), Some(RemoteScope::Models));
        assert_eq!(
            RemoteMethod::SetSearchKey.scope(),
            Some(RemoteScope::Settings)
        );
        assert_eq!(
            serde_json::to_string(&RemoteMethod::CompactContext).unwrap(),
            r#""compactContext""#
        );
        assert_eq!(
            RemoteMethod::UndoCompaction.scope(),
            Some(RemoteScope::Conversations)
        );
        // Read only, always allowed: servers are managed on the computer.
        assert_eq!(
            serde_json::to_string(&RemoteMethod::ListMcpServers).unwrap(),
            r#""listMcpServers""#
        );
        assert_eq!(RemoteMethod::ListMcpServers.scope(), None);
        assert_eq!(
            serde_json::to_string(&RemoteMethod::ListCloudModels).unwrap(),
            r#""listCloudModels""#
        );
        assert_eq!(RemoteMethod::ListCloudModels.scope(), None);
    }
}
