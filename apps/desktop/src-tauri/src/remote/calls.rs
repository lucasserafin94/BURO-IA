//! App functions a paired phone may call. Each one runs the same command
//! the desktop window uses, after two checks: the phone's scope is allowed
//! on this computer, and changes that widen what BURO can do (internet,
//! automatic installs, deleting) were confirmed with the phone's
//! biometrics. Everything is written to the audit log.

use super::{config, PairedDevice};
use crate::error::{CmdResult, CommandError};
use crate::settings::{AgentPermissions, AppSettings, InternetAccess};
use crate::state::AppState;
use buro_remote_protocol::{RemoteMethod, RemoteScope};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

/// A phone deleted a conversation: carries its id.
const CONVERSATION_DELETED_EVENT: &str = "buro://conversation-deleted";

/// Settings a phone may change (others, like the theme, stay per screen).
const SETTINGS_KEYS: &[&str] = &[
    "autoMode",
    "chatModel",
    "showDetails",
    "contextWindow",
    "autoInstall",
    "uncensoredMode",
    "imageModel",
    "speechModel",
    "speechLanguage",
    "speechFixNames",
    "internet",
    "searxngUrl",
    "memoryMode",
    "agentPermissions",
    "speakMode",
    "ttsVoice",
];

pub struct CallError {
    pub code: &'static str,
    pub message: String,
}

impl From<CommandError> for CallError {
    fn from(e: CommandError) -> Self {
        CallError {
            code: e.code,
            message: e.message,
        }
    }
}

fn err(code: &'static str, message: impl Into<String>) -> CallError {
    CallError {
        code,
        message: message.into(),
    }
}

fn arg<T: DeserializeOwned>(args: &Value, key: &str) -> Result<T, CallError> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|_| err("invalid", format!("Parâmetro inválido: {key}")))
}

fn to_value<T: serde::Serialize>(v: CmdResult<T>) -> Result<Value, CallError> {
    let v = v?;
    serde_json::to_value(v).map_err(|e| err("internal", e.to_string()))
}

pub fn allowed(device: &PairedDevice, scope: RemoteScope) -> bool {
    !device.denied_scopes.iter().any(|s| s == scope.as_str())
}

fn needs_verification() -> CallError {
    err(
        "verification_required",
        "Confirme com Face ID / biometria no celular para fazer esta mudança.",
    )
}

/// Merges the allowed keys of `patch` into the current settings.
pub fn merge_settings(current: &AppSettings, patch: &Value) -> Result<AppSettings, CallError> {
    let Some(p) = patch.as_object() else {
        return Err(err("invalid", "Configurações inválidas."));
    };
    if let Some(k) = p.keys().find(|k| !SETTINGS_KEYS.contains(&k.as_str())) {
        return Err(err(
            "invalid",
            format!("Esta configuração não muda pelo celular: {k}"),
        ));
    }
    current
        .patched(p)
        .map_err(|e| err("invalid", e.to_string()))
}

/// Widens access: internet turned on/up, automatic installs turned on, the
/// agent allowed to do more without asking, or "Modo sem censura" turned on.
pub fn widens(old: &AppSettings, new: &AppSettings) -> bool {
    let rank = |i: InternetAccess| match i {
        InternetAccess::Off => 0,
        InternetAccess::Limited => 1,
        InternetAccess::Full => 2,
    };
    let agent = |a: AgentPermissions| match a {
        AgentPermissions::Ask => 0,
        AgentPermissions::AllowEdits => 1,
        AgentPermissions::AllowAll => 2,
    };
    rank(new.internet) > rank(old.internet)
        || (new.auto_install && !old.auto_install)
        || agent(new.agent_permissions) > agent(old.agent_permissions)
        || (new.uncensored_mode && !old.uncensored_mode)
}

pub async fn call(
    app: &AppHandle,
    peer: &str,
    method: RemoteMethod,
    args: &Value,
    user_verified: bool,
) -> Result<Value, CallError> {
    let state = app.state::<AppState>();
    let device = config(&state)?
        .devices
        .into_iter()
        .find(|d| d.device_id == peer)
        .ok_or_else(|| err("forbidden", "Celular não autorizado."))?;
    if let Some(scope) = method.scope() {
        if !allowed(&device, scope) {
            return Err(err(
                "permission_denied",
                "Este celular não tem permissão para isso. Libere no computador em Configurações → Conexões → App BURO no celular.",
            ));
        }
    }
    use crate::commands::{conversations as conv, models, system};
    use RemoteMethod as M;
    let s = || app.state::<AppState>();
    let out = match method {
        M::GetPermissions => Ok(json!({
            "scopes": RemoteScope::ALL
                .iter()
                .map(|sc| json!({ "scope": sc.as_str(), "allowed": allowed(&device, *sc) }))
                .collect::<Vec<_>>(),
        })),
        M::SetPushToken => {
            let token: Option<String> = arg(args, "token")?;
            if token
                .as_deref()
                .is_some_and(|t| !super::push::valid_token(t))
            {
                return Err(err("invalid", "Token de notificação inválido."));
            }
            let mut cfg = config(&state)?;
            if let Some(d) = cfg.devices.iter_mut().find(|d| d.device_id == peer) {
                d.push_token = token.clone();
            }
            super::save_config(&state, &cfg)?;
            Ok(json!({ "enabled": token.is_some() }))
        }
        M::GetAppInfo => to_value(system::get_app_info(s())),
        M::GetHardwareProfile => to_value(
            system::get_hardware_profile(
                s(),
                arg::<Option<bool>>(args, "refresh")?.unwrap_or(false),
            )
            .await,
        ),
        M::OpenOutput => to_value(crate::commands::outputs::open_output_from_phone(
            app.clone(),
            s(),
            arg(args, "id")?,
        )),
        M::RevealOutput => to_value(crate::commands::outputs::reveal_output(
            app.clone(),
            s(),
            arg(args, "id")?,
        )),
        M::GetRuntimeStatus => to_value(system::get_runtime_status(s()).await),
        M::TranscribeUpload => {
            let upload_id: String = arg(args, "uploadId")?;
            // Dictation consumes the upload; its slot is free again.
            let staged_id = super::lock(&state.remote.uploads)
                .remove(&format!("{peer}/{upload_id}"))
                .and_then(|u| u.staged)
                .ok_or_else(|| {
                    err(
                        "upload_missing",
                        "O áudio não chegou inteiro. Grave de novo.",
                    )
                })?;
            let path = state
                .staged
                .lock()
                .ok()
                .and_then(|s| s.get(&staged_id).map(|a| a.path.clone()))
                .ok_or_else(|| {
                    err(
                        "upload_missing",
                        "O áudio não chegou inteiro. Grave de novo.",
                    )
                })?;
            let text = crate::speech::transcribe_path(&state, &path).await;
            // A voice message is dictation: the file is not kept.
            if let Some(a) = state
                .staged
                .lock()
                .ok()
                .and_then(|mut s| s.remove(&staged_id))
            {
                if let Some(dir) = a.path.parent() {
                    let _ = std::fs::remove_dir_all(dir);
                }
            }
            Ok(json!({ "text": text? }))
        }
        M::GetTtsStatus => to_value(crate::tts::tts_status(s()).await),
        M::SpeakMessage => to_value(
            crate::tts::speak_message(s(), arg(args, "conversationId")?, arg(args, "messageId")?)
                .await,
        ),
        M::GetSpeechStatus => to_value(crate::speech::get_speech_status(s()).await),
        M::PrepareSpeech => to_value(crate::speech::prepare_speech(app.clone(), s()).await),
        M::GetContextUsage => to_value(
            crate::commands::chat::get_context_usage(
                s(),
                arg(args, "conversationId")?,
                arg(args, "model")?,
            )
            .await,
        ),
        M::ListCloudModels => to_value(crate::cloud::list_cloud_models(s(), Some(false))),
        M::GetCloudUsage => to_value(
            crate::cloud::cloud_usage(s(), arg(args, "conversationId")?, arg(args, "model")?).await,
        ),
        M::GetModelControls => to_value(
            crate::model_controls::get_model_controls(
                s(),
                arg(args, "conversationId")?,
                arg(args, "model")?,
            )
            .await,
        ),
        M::SetModelControls => to_value(
            crate::model_controls::set_model_controls(
                s(),
                arg(args, "conversationId")?,
                arg(args, "model")?,
                arg(args, "effort")?,
                arg(args, "fast")?,
            )
            .await,
        ),
        M::ListOutputs => to_value(crate::commands::outputs::list_outputs(
            s(),
            arg(args, "conversationId")?,
        )),
        M::UpdateRegistry => to_value(system::update_registry(s()).await),
        M::GetMemoryStatus => to_value(crate::memory::get_memory_status(s()).await),
        M::SetModelGpuSplit => to_value(
            crate::memory::set_model_gpu_split(s(), arg(args, "model")?, arg(args, "percent")?)
                .await,
        ),
        M::ResolveMemorySplit => to_value(
            crate::memory::resolve_memory_split(
                app.clone(),
                s(),
                arg(args, "pendingId")?,
                arg(args, "model")?,
                arg(args, "percent")?,
                arg::<Option<bool>>(args, "neverAsk")?.unwrap_or(false),
            )
            .await,
        ),
        M::DeclineMemorySplit => to_value(
            crate::memory::decline_memory_split(
                app.clone(),
                s(),
                arg(args, "pendingId")?,
                arg::<Option<bool>>(args, "gpuOnlyAlways")?.unwrap_or(false),
            )
            .await,
        ),
        M::ExportConversation => {
            let id: String = arg(args, "id")?;
            let format: buro_conversations::ExportFormat = arg::<Option<_>>(args, "format")?
                .unwrap_or(buro_conversations::ExportFormat::Markdown);
            let (conv, messages) = {
                let store = state.store()?;
                (
                    store.get_conversation(&id).map_err(CommandError::from)?,
                    store.list_messages(&id).map_err(CommandError::from)?,
                )
            };
            let text = buro_conversations::export_conversation(&conv, &messages, format)
                .map_err(|e| err("internal", e.to_string()))?;
            Ok(json!({ "title": conv.title, "text": text }))
        }
        M::SaveCustomSkill => to_value(crate::skills::save_custom_skill(s(), arg(args, "skill")?)),
        M::DeleteCustomSkill => to_value(crate::skills::delete_custom_skill(s(), arg(args, "id")?)),
        M::BrowserFrame => to_value(crate::browser_panel::browser_frame(s()).await),
        M::BrowserGo => to_value(crate::browser_panel::browser_go(s(), arg(args, "url")?).await),
        M::BrowserClick => to_value(
            crate::browser_panel::browser_click(s(), arg(args, "x")?, arg(args, "y")?).await,
        ),
        M::BrowserInput => to_value(
            crate::browser_panel::browser_input(s(), arg(args, "text")?, arg(args, "key")?).await,
        ),
        M::BrowserNav => {
            to_value(crate::browser_panel::browser_nav(s(), arg(args, "action")?).await)
        }
        M::BrowserClose => to_value(crate::browser_panel::browser_close(s()).await),
        M::GetSettings => to_value(system::get_settings(s())),
        M::UpdateSettings => {
            // Checked against the settings as they are when it is saved.
            let new = system::change_settings(app, &state, |now| {
                let new = merge_settings(now, args)?;
                if widens(now, &new) && !user_verified {
                    return Err(needs_verification());
                }
                Ok(new)
            })?;
            to_value(Ok(new))
        }
        M::ListAuditLog => to_value(crate::agent::list_audit_log(s(), arg(args, "limit")?)),
        M::ListInstalledModels => to_value(models::list_installed_models(s()).await),
        M::GetRecommendations => {
            to_value(models::get_recommendations(s(), arg(args, "capability")?).await)
        }
        M::StartModelDownload => to_value(
            models::start_model_download(
                app.clone(),
                s(),
                arg(args, "modelRef")?,
                arg(args, "modelId")?,
            )
            .await,
        ),
        M::CancelDownload => to_value(models::cancel_download(s(), arg(args, "id")?)),
        M::ListDownloads => to_value(models::list_downloads(s())),
        M::HfSearch => to_value(crate::custom_models::hf_search(s(), arg(args, "query")?).await),
        M::HfRepoFiles => {
            to_value(crate::custom_models::hf_repo_files(s(), arg(args, "repo")?).await)
        }
        M::AddHfModel => to_value(
            crate::custom_models::add_hf_model(
                s(),
                arg(args, "repo")?,
                arg(args, "file")?,
                arg(args, "mmproj")?,
            )
            .await,
        ),
        M::RemoveCustomModel => {
            if !user_verified {
                return Err(needs_verification());
            }
            to_value(crate::custom_models::remove_custom_model(s(), arg(args, "modelId")?).await)
        }
        M::SearchKeyStatus => to_value(Ok::<_, CommandError>(crate::web::search_key_status())),
        M::SetSearchKey => {
            let key: Option<String> = arg(args, "key")?;
            // A new key widens what the internet answers reach.
            if key.is_some() && !user_verified {
                return Err(needs_verification());
            }
            to_value(crate::web::set_search_key(s(), key))
        }
        M::DeleteModel => {
            if !user_verified {
                return Err(needs_verification());
            }
            to_value(models::delete_model(s(), arg(args, "runtime")?, arg(args, "name")?).await)
        }
        M::GetLoadedModels => to_value(models::get_loaded_models(s()).await),
        M::UnloadModel => to_value(models::unload_model(s(), arg(args, "name")?).await),
        M::CompactContext => to_value(
            crate::compaction::start_in_background(
                app.clone(),
                arg(args, "conversationId")?,
                arg(args, "model")?,
            )
            .await,
        ),
        M::UndoCompaction => to_value(crate::compaction::undo(
            app,
            &s(),
            &arg::<String>(args, "conversationId")?,
            &arg::<String>(args, "compactionId")?,
        )),
        M::RenameConversation => to_value(conv::rename_conversation(
            s(),
            arg(args, "id")?,
            arg(args, "title")?,
        )),
        M::DeleteConversation => {
            if !user_verified {
                return Err(needs_verification());
            }
            let id: String = arg(args, "id")?;
            conv::delete_conversation(s(), id.clone())?;
            // The window keeps an unsent draft and the open conversation.
            if let Err(e) = app.emit(CONVERSATION_DELETED_EVENT, &id) {
                tracing::warn!(error = %e, "conversation deleted event");
            }
            to_value(Ok(()))
        }
        M::ListTasks => to_value(crate::tasks::list_tasks(s())),
        M::CreateTask => to_value(crate::tasks::create_task(s(), arg(args, "text")?)),
        M::SetTaskEnabled => to_value(crate::tasks::set_task_enabled(
            s(),
            arg(args, "id")?,
            arg(args, "enabled")?,
        )),
        M::DeleteTask => to_value(crate::tasks::delete_task(s(), arg(args, "id")?)),
        M::RunTaskNow => to_value(crate::tasks::run_task_now(
            app.clone(),
            s(),
            arg(args, "id")?,
        )),
        M::ListSkills => to_value(crate::skills::list_skills(s())),
        M::ListMcpServers => to_value(Ok::<_, crate::error::CommandError>(crate::mcp::summaries(
            &s(),
        ))),
        M::SetSkillEnabled => to_value(crate::skills::set_skill_enabled(
            s(),
            arg(args, "id")?,
            arg(args, "enabled")?,
        )),
        M::ListMemories => to_value(crate::user_memory::list_memories(s())),
        M::AddMemory => to_value(crate::user_memory::add_memory(s(), arg(args, "content")?)),
        M::DeleteMemory => to_value(crate::user_memory::delete_memory(s(), arg(args, "id")?)),
    };
    let read_only = matches!(
        method,
        M::GetPermissions
            | M::SetPushToken
            | M::GetAppInfo
            | M::GetHardwareProfile
            | M::GetRuntimeStatus
            | M::GetSpeechStatus
            | M::GetTtsStatus
            | M::SpeakMessage
            | M::TranscribeUpload
            | M::GetSettings
            | M::GetContextUsage
            | M::ListCloudModels
            | M::GetCloudUsage
            | M::GetModelControls
            | M::ListOutputs
            | M::GetMemoryStatus
            | M::ExportConversation
            | M::BrowserFrame
            | M::ListAuditLog
            | M::ListInstalledModels
            | M::HfSearch
            | M::HfRepoFiles
            | M::SearchKeyStatus
            | M::GetRecommendations
            | M::ListDownloads
            | M::GetLoadedModels
            | M::ListTasks
            | M::ListSkills
            | M::ListMcpServers
            | M::ListMemories
    );
    if !read_only {
        if let Ok(store) = state.store() {
            let name = serde_json::to_value(method)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default();
            let _ = store.audit(
                "remote",
                &format!("call.{name}"),
                Some(&device.name),
                if out.is_ok() { "allowed" } else { "failed" },
                None,
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_patch_is_limited_and_widening_is_detected() {
        let old = AppSettings {
            auto_install: false,
            uncensored_mode: false,
            ..AppSettings::default()
        };
        let new = merge_settings(&old, &json!({ "internet": "full" }))
            .ok()
            .unwrap();
        assert!(widens(&old, &new));
        let back = merge_settings(&new, &json!({ "internet": "off" }))
            .ok()
            .unwrap();
        assert!(!widens(&new, &back));
        assert!(merge_settings(&old, &json!({ "theme": "dark" })).is_err());
        assert!(merge_settings(&old, &json!({ "internet": "everything" })).is_err());
        let all = merge_settings(&old, &json!({ "agentPermissions": "allowAll" }))
            .ok()
            .unwrap();
        assert!(widens(&old, &all));
        let ask = merge_settings(&all, &json!({ "agentPermissions": "ask" }))
            .ok()
            .unwrap();
        assert!(!widens(&all, &ask));
        let auto = merge_settings(&old, &json!({ "autoInstall": true }))
            .ok()
            .unwrap();
        assert!(widens(&old, &auto));
        let free = merge_settings(&old, &json!({ "uncensoredMode": true }))
            .ok()
            .unwrap();
        assert!(widens(&old, &free));
        let strict = merge_settings(&free, &json!({ "uncensoredMode": false }))
            .ok()
            .unwrap();
        assert!(!widens(&free, &strict));
    }
}
