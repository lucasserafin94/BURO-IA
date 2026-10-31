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
}

impl RemoteScope {
    pub const ALL: [RemoteScope; 6] = [
        RemoteScope::Conversations,
        RemoteScope::Settings,
        RemoteScope::Models,
        RemoteScope::Tasks,
        RemoteScope::Memory,
        RemoteScope::Skills,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            RemoteScope::Conversations => "conversations",
            RemoteScope::Settings => "settings",
            RemoteScope::Models => "models",
            RemoteScope::Tasks => "tasks",
            RemoteScope::Memory => "memory",
            RemoteScope::Skills => "skills",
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
    /// Installs voice recognition on the computer (first voice message).
    PrepareSpeech,
    // settings
    GetSettings,
    UpdateSettings,
    ListAuditLog,
    // models
    ListInstalledModels,
    GetRecommendations,
    StartModelDownload,
    CancelDownload,
    ListDownloads,
    DeleteModel,
    GetLoadedModels,
    UnloadModel,
    // conversations
    RenameConversation,
    DeleteConversation,
    // tasks
    ListTasks,
    CreateTask,
    SetTaskEnabled,
    DeleteTask,
    RunTaskNow,
    // skills
    ListSkills,
    SetSkillEnabled,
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
            | TranscribeUpload | GetSpeechStatus => return None,
            GetSettings | UpdateSettings | ListAuditLog => RemoteScope::Settings,
            ListInstalledModels | GetRecommendations | StartModelDownload | CancelDownload
            | ListDownloads | DeleteModel | GetLoadedModels | UnloadModel | PrepareSpeech => {
                RemoteScope::Models
            }
            RenameConversation | DeleteConversation => RemoteScope::Conversations,
            ListTasks | CreateTask | SetTaskEnabled | DeleteTask | RunTaskNow => RemoteScope::Tasks,
            ListSkills | SetSkillEnabled => RemoteScope::Skills,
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
    }
}
