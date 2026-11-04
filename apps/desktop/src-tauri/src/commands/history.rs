//! History controls of a conversation, like other chat apps:
//! "Regenerar" (answer the last message again), "Editar" (change a message
//! of yours and answer it again; what came after it is removed) and
//! "Ramificar daqui" (a new conversation with the messages up to one).
//!
//! The answer runs through the same path as a sent message
//! ([`chat::answer_turn`]); nothing here talks to a model. Nothing changes
//! while an answer of the conversation is still being written.

use crate::commands::chat::{self, ChatEvent};
use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_conversations::{Conversation, ForkFile, Message, MessageStatus, RemovedFiles, Role};
use std::path::Path;
use tauri::ipc::Channel;
use tauri::State;

/// Error code when the conversation is still answering.
pub const BUSY_CODE: &str = "conversation_busy";
const BUSY_MESSAGE: &str =
    "Espere a resposta terminar (ou clique em Parar) antes de mudar o histórico desta conversa.";
/// Longest conversation title (as in `rename_conversation`).
const MAX_TITLE_CHARS: usize = 120;
const BRANCH_SUFFIX: &str = " (ramo)";

/// Why a history change was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HistoryError {
    #[error("{BUSY_MESSAGE}")]
    Busy,
    #[error("Mensagem não encontrada nesta conversa.")]
    NotFound,
    #[error("Só a última resposta pode ser gerada de novo.")]
    NotLastAnswer,
    #[error("Só mensagens suas podem ser editadas.")]
    NotUserMessage,
}

impl From<HistoryError> for CommandError {
    fn from(e: HistoryError) -> Self {
        let code = match e {
            HistoryError::Busy => BUSY_CODE,
            HistoryError::NotFound => "not_found",
            HistoryError::NotLastAnswer | HistoryError::NotUserMessage => "invalid_input",
        };
        CommandError::new(code, e.to_string())
    }
}

/// An answer still being written: a streaming message, or an image,
/// video or agent card that has not finished.
pub fn turn_in_progress(messages: &[Message]) -> bool {
    messages.iter().any(|m| {
        m.status == MessageStatus::Streaming
            || m.meta
                .as_ref()
                .and_then(|v| v.get("status"))
                .and_then(|s| s.as_str())
                .is_some_and(|s| s == "generating" || s == "running")
    })
}

fn ensure_idle(state: &AppState, conversation_id: &str) -> CmdResult<()> {
    let registered = state
        .generations
        .lock()
        .map(|g| g.contains_key(conversation_id))
        .unwrap_or(false);
    if registered || turn_in_progress(&state.store()?.list_messages(conversation_id)?) {
        return Err(HistoryError::Busy.into());
    }
    Ok(())
}

/// The turn "Regenerar" redoes when clicked on `message_id`: the index of
/// its user message, and the model that wrote the answer (to use again).
pub fn regenerate_target(
    messages: &[Message],
    message_id: &str,
) -> Result<(usize, Option<String>), HistoryError> {
    let at = messages
        .iter()
        .position(|m| m.id == message_id)
        .ok_or(HistoryError::NotFound)?;
    let user = messages
        .iter()
        .rposition(|m| m.role == Role::User)
        .ok_or(HistoryError::NotLastAnswer)?;
    if at <= user {
        return Err(HistoryError::NotLastAnswer);
    }
    let model_of = |m: &Message| m.execution.as_ref().and_then(|e| e.model.clone());
    let model = model_of(&messages[at]).or_else(|| messages[user + 1..].iter().find_map(model_of));
    Ok((user, model))
}

/// "<title> (ramo)", within the title limit.
pub fn branch_title(title: &str) -> String {
    let room = MAX_TITLE_CHARS - BRANCH_SUFFIX.chars().count();
    let base: String = title.trim().chars().take(room).collect();
    format!("{}{BRANCH_SUFFIX}", base.trim_end())
}

/// Copies an attachment of a branched message to its own
/// `attachments/<uuid>/`. `None` (outside that folder, or a failed copy)
/// shares the original, which the store then never reports for removal
/// while the branch uses it.
fn copy_attachment(data_dir: &Path, path: &str) -> Option<String> {
    let base = data_dir.join("attachments");
    let root = base.canonicalize().ok()?;
    let src = Path::new(path).canonicalize().ok()?;
    if !src.is_file() || src.parent()?.parent() != Some(root.as_path()) {
        return None;
    }
    let dir = base.join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).ok()?;
    let dest = dir.join(src.file_name()?);
    if std::fs::copy(&src, &dest).is_err() {
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    }
    Some(dest.display().to_string())
}

/// Copies a generated file into `assets/<new conversation>/`, keeping its
/// path below the old conversation's folder (or its name).
fn copy_asset(data_dir: &Path, path: &str, from: &str, to: &str) -> Option<String> {
    let base = data_dir.join("assets");
    let root = base.canonicalize().ok()?;
    let src = Path::new(path).canonicalize().ok()?;
    if !src.is_file() || !src.starts_with(&root) {
        return None;
    }
    let own = root.join(from);
    let rel = match src.strip_prefix(&own) {
        Ok(rel) if !from.is_empty() => rel.to_path_buf(),
        _ => src.file_name()?.into(),
    };
    let mut dest = base.join(to).join(&rel);
    if dest.exists() {
        let name = format!(
            "{}-{}",
            uuid::Uuid::new_v4().simple(),
            rel.file_name()?.to_string_lossy()
        );
        dest = dest.with_file_name(name);
    }
    std::fs::create_dir_all(dest.parent()?).ok()?;
    std::fs::copy(&src, &dest).ok()?;
    Some(dest.display().to_string())
}

fn remove_files(state: &AppState, removed: &RemovedFiles) {
    crate::attachments::remove_message_files(
        &state.paths.data_dir,
        &removed.attachments,
        &removed.assets,
    );
}

fn channel_sender(on_event: &Channel<ChatEvent>) -> impl Fn(ChatEvent) + Send + Sync + '_ {
    move |ev: ChatEvent| {
        if let Err(e) = on_event.send(ev) {
            tracing::debug!(error = %e, "chat channel closed");
        }
    }
}

/// "Regenerar": drops the last answer (every message after the last one you
/// wrote) and answers that message again, with the same files and, unless
/// `model` picks another, the model that wrote the answer. A conversation
/// with a team answers with the team again.
#[tauri::command]
pub async fn regenerate_message(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
    model: Option<String>,
    on_event: Channel<ChatEvent>,
) -> CmdResult<()> {
    ensure_idle(&state, &conversation_id)?;
    let (user_message, model) = {
        let store = state.store()?;
        let messages = store.list_messages(&conversation_id)?;
        let (user, original) = regenerate_target(&messages, &message_id)?;
        let model = match model {
            Some(m) => Some(m),
            None if store.team(&conversation_id)?.is_empty() => original,
            None => None,
        };
        let user_message = messages[user].clone();
        let removed = store.delete_messages_after(&conversation_id, &user_message.id)?;
        remove_files(&state, &removed);
        let _ = store.audit(
            "user",
            "conversation.regenerate",
            Some(&conversation_id),
            "allowed",
            None,
        );
        (user_message, model)
    };
    let send = channel_sender(&on_event);
    chat::answer_turn(&app, &state, conversation_id, user_message, model, &send).await
}

/// "Editar": new text for a message you wrote (its files stay); every
/// message after it is removed and it is answered again.
#[tauri::command]
pub async fn edit_message(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
    text: String,
    model: Option<String>,
    on_event: Channel<ChatEvent>,
) -> CmdResult<()> {
    ensure_idle(&state, &conversation_id)?;
    let user_message = {
        let store = state.store()?;
        let original = store
            .get_message(&conversation_id, &message_id)
            .map_err(|_| HistoryError::NotFound)?;
        if original.role != Role::User {
            return Err(HistoryError::NotUserMessage.into());
        }
        let has_files = !store.list_attachments(&message_id)?.is_empty();
        let text = chat::message_text(&text, has_files)?;
        let removed = store.delete_messages_after(&conversation_id, &message_id)?;
        remove_files(&state, &removed);
        let edited = store.edit_user_message(&conversation_id, &message_id, &text)?;
        let _ = store.audit(
            "user",
            "conversation.edit",
            Some(&conversation_id),
            "allowed",
            None,
        );
        edited
    };
    let send = channel_sender(&on_event);
    chat::answer_turn(&app, &state, conversation_id, user_message, model, &send).await
}

/// "Ramificar daqui": a new conversation, "<title> (ramo)", with copies of
/// the messages up to and including `message_id` (files copied too). The
/// original stays as it is.
#[tauri::command]
pub fn fork_conversation(
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
) -> CmdResult<Conversation> {
    ensure_idle(&state, &conversation_id)?;
    let store = state.store()?;
    let original = store.get_conversation(&conversation_id)?;
    let data_dir = state.paths.data_dir.clone();
    let from = conversation_id.clone();
    let mut copy = |f: ForkFile<'_>| match f {
        ForkFile::Attachment { path } => copy_attachment(&data_dir, path),
        ForkFile::Asset {
            path,
            conversation_id,
        } => copy_asset(&data_dir, path, &from, conversation_id),
    };
    let branch = store
        .fork_conversation(
            &conversation_id,
            &message_id,
            &branch_title(&original.title),
            &mut copy,
        )
        .map_err(|e| match e {
            buro_conversations::StoreError::NotFound(_) => HistoryError::NotFound.into(),
            other => CommandError::from(other),
        })?;
    // Effort and fast mode chosen for this conversation go with the branch.
    let controls = crate::model_controls::key(&conversation_id);
    if let Some(v) = store.get_setting::<serde_json::Value>(&controls)? {
        store.set_setting(&crate::model_controls::key(&branch.id), &v)?;
    }
    let _ = store.audit(
        "user",
        "conversation.fork",
        Some(&conversation_id),
        "allowed",
        None,
    );
    Ok(branch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use buro_conversations::Execution;

    fn msg(id: &str, role: Role, model: Option<&str>) -> Message {
        Message {
            id: id.into(),
            conversation_id: "c".into(),
            role,
            content: id.into(),
            status: MessageStatus::Complete,
            created_at: chrono::Utc::now(),
            execution: model.map(|m| Execution {
                id: format!("e-{id}"),
                message_id: id.into(),
                plan: serde_json::Value::Null,
                model: Some(m.into()),
                runtime: None,
                locality: "LOCAL".into(),
                prompt_tokens: None,
                completion_tokens: None,
                latency_ms: None,
                first_token_ms: None,
                error: None,
                created_at: chrono::Utc::now(),
                cost_usd: None,
            }),
            meta: None,
        }
    }

    #[test]
    fn only_the_last_answer_is_regenerated_with_its_model() {
        let list = vec![
            msg("u1", Role::User, None),
            msg("a1", Role::Assistant, Some("velho")),
            msg("u2", Role::User, None),
            msg("n2", Role::Notice, None),
            msg("a2", Role::Assistant, Some("llamacpp:qwen/q4")),
        ];
        assert_eq!(
            regenerate_target(&list, "a2"),
            Ok((2, Some("llamacpp:qwen/q4".into())))
        );
        // A notice of the same turn redoes the turn with the answer's model.
        assert_eq!(
            regenerate_target(&list, "n2"),
            Ok((2, Some("llamacpp:qwen/q4".into())))
        );
        assert_eq!(
            regenerate_target(&list, "a1"),
            Err(HistoryError::NotLastAnswer)
        );
        assert_eq!(
            regenerate_target(&list, "u2"),
            Err(HistoryError::NotLastAnswer)
        );
        assert_eq!(regenerate_target(&list, "x"), Err(HistoryError::NotFound));
        let no_user = vec![msg("n", Role::Notice, None)];
        assert_eq!(
            regenerate_target(&no_user, "n"),
            Err(HistoryError::NotLastAnswer)
        );
    }

    #[test]
    fn a_live_answer_or_card_blocks_history_changes() {
        let mut list = vec![msg("u", Role::User, None), msg("a", Role::Assistant, None)];
        assert!(!turn_in_progress(&list));
        list[1].status = MessageStatus::Streaming;
        assert!(turn_in_progress(&list));
        list[1].status = MessageStatus::Complete;
        list[1].meta = Some(serde_json::json!({"type": "image", "status": "generating"}));
        assert!(turn_in_progress(&list));
        list[1].meta = Some(serde_json::json!({"type": "image", "status": "done"}));
        assert!(!turn_in_progress(&list));
        let e: CommandError = HistoryError::Busy.into();
        assert_eq!(e.code, BUSY_CODE);
        assert!(e.message.contains("Espere a resposta terminar"));
    }

    #[test]
    fn branch_titles_fit_the_limit() {
        assert_eq!(branch_title("Viagem"), "Viagem (ramo)");
        let long = "x".repeat(300);
        let t = branch_title(&long);
        assert_eq!(t.chars().count(), MAX_TITLE_CHARS);
        assert!(t.ends_with(" (ramo)"));
    }

    #[test]
    fn branch_files_are_copied_inside_buro_folders_only() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let att = data.join("attachments").join("a1");
        let from = "0b4f6a7e-1c2d-4e5f-8a9b-0c1d2e3f4a5b";
        let to = "1b4f6a7e-1c2d-4e5f-8a9b-0c1d2e3f4a5b";
        let conv_assets = data.join("assets").join(from).join("site");
        std::fs::create_dir_all(&att).unwrap();
        std::fs::create_dir_all(&conv_assets).unwrap();
        std::fs::write(att.join("x.pdf"), "x").unwrap();
        std::fs::write(conv_assets.join("index.html"), "h").unwrap();
        std::fs::write(data.join("assets").join("c.png"), "c").unwrap();
        let outside = tmp.path().join("fora.txt");
        std::fs::write(&outside, "o").unwrap();
        let s = |p: std::path::PathBuf| p.display().to_string();

        let copied = copy_attachment(&data, &s(att.join("x.pdf"))).unwrap();
        assert!(copied.ends_with("x.pdf"));
        assert_ne!(Path::new(&copied).parent(), Some(att.as_path()));
        assert_eq!(std::fs::read_to_string(&copied).unwrap(), "x");
        assert!(copy_attachment(&data, &s(outside.clone())).is_none());

        let html = copy_asset(&data, &s(conv_assets.join("index.html")), from, to).unwrap();
        assert_eq!(
            Path::new(&html),
            data.join("assets").join(to).join("site").join("index.html")
        );
        let png = copy_asset(&data, &s(data.join("assets").join("c.png")), from, to).unwrap();
        assert_eq!(Path::new(&png), data.join("assets").join(to).join("c.png"));
        // A second copy of the same name does not overwrite the first.
        let again = copy_asset(&data, &s(data.join("assets").join("c.png")), from, to).unwrap();
        assert_ne!(again, png);
        assert!(copy_asset(&data, &s(outside), from, to).is_none());
    }
}
