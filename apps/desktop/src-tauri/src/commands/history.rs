//! History controls of a conversation, like other chat apps:
//! "Regenerar" (answer the last message again), "Editar" (change a message
//! of yours and answer it again), "‹ 2/3 ›" (go back to what there was before
//! one of these) and "Ramificar daqui" (a new conversation with the messages
//! up to one).
//!
//! The answer runs through the same path as a sent message
//! ([`chat::answer_turn`]); nothing here talks to a model. Edits and retries
//! wait for an idle conversation. Branches can copy a stable prefix at any time.
//!
//! Files an answer changed never go back by themselves when it leaves the
//! screen: its copies stay, [`crate::projects::changes`] still lists it, and
//! the window offers "Desfazer" for it after the last message, or under the
//! answer when that version is shown again.

use crate::commands::chat::{self, ChatEvent};
use crate::delta_batch::DeltaBatcher;
use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use crate::turn::TurnMark;
use buro_conversations::{
    Conversation, ConversationVersions, ForkFile, ForkFiles, Message, MessageStatus, RemovedFiles,
    Role,
};
use std::collections::HashMap;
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
    #[error(
        "Esta resposta criou um lembrete, uma tarefa ou uma memória; gerar de novo criaria outra vez. Edite a mensagem ou envie um novo pedido."
    )]
    SideEffect,
}

impl From<HistoryError> for CommandError {
    fn from(e: HistoryError) -> Self {
        let code = match e {
            HistoryError::Busy => BUSY_CODE,
            HistoryError::NotFound => "not_found",
            HistoryError::NotLastAnswer
            | HistoryError::NotUserMessage
            | HistoryError::SideEffect => "invalid_input",
        };
        CommandError::new(code, e.to_string())
    }
}

fn meta_str<'a>(m: &'a Message, key: &str) -> Option<&'a str> {
    m.meta.as_ref()?.get(key)?.as_str()
}

/// An answer still being written: a streaming message, or an image,
/// video, agent or compaction card that has not finished. Other cards with
/// a "running" status (Guru's "@sd está criando a imagem" line) are only
/// history: the job's own image card is what shows it is still running.
pub fn turn_in_progress(messages: &[Message]) -> bool {
    messages.iter().any(|m| {
        m.status == MessageStatus::Streaming
            || matches!(
                (meta_str(m, "type"), meta_str(m, "status")),
                (Some("image" | "video"), Some("generating"))
                    | (Some("agent" | "compaction"), Some("running"))
            )
    })
}

/// A line posted on its own, not as the turn's answer: a reminder that
/// fired, Guru's background image job, a compaction, a memory saved.
/// "Regenerar" is not offered on it.
pub fn is_background_notice(m: &Message) -> bool {
    m.role == Role::Notice
        && matches!(
            meta_str(m, "type"),
            Some("task" | "teamJob" | "compaction" | "memory")
        )
}

/// A line of a turn that changed something outside the conversation (a
/// task or reminder created, memory saved): answering again would do it
/// a second time.
pub fn has_side_effect(m: &Message) -> bool {
    m.role == Role::Notice && matches!(meta_str(m, "type"), Some("task" | "memory"))
}

/// The conversation, taken for the turn that is about to start: nothing else
/// starts there while its last answer is being replaced.
fn begin_idle(state: &AppState, conversation_id: &str) -> CmdResult<TurnMark> {
    crate::turn::begin_if_idle(state, conversation_id).ok_or_else(|| HistoryError::Busy.into())
}

/// The turn "Regenerar" redoes when clicked on `message_id`: the index of
/// its user message, and the model that wrote the answer. Only the last
/// message, when it is the answer to your last message: not a line posted
/// later on its own (a reminder, a finished image job), and not a turn that
/// created a task or saved a memory.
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
    if at <= user || at + 1 != messages.len() || is_background_notice(&messages[at]) {
        return Err(HistoryError::NotLastAnswer);
    }
    if messages[user + 1..].iter().any(has_side_effect) {
        return Err(HistoryError::SideEffect);
    }
    let model_of = |m: &Message| m.execution.as_ref().and_then(|e| e.model.clone());
    let model = model_of(&messages[at]).or_else(|| messages[user + 1..].iter().find_map(model_of));
    Ok((user, model))
}

/// The model "Regenerar" asks for when none is picked: the one that wrote
/// the answer, unless it was in the cloud. Then "Automático" decides again,
/// as a sent message would (the cloud may be off now, or the conversation
/// "só local"), instead of stopping with a notice.
pub fn regenerate_model(original: Option<String>) -> Option<String> {
    original.filter(|m| !buro_runtime::is_cloud_ref(m))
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

/// The redone turn is over: with nothing written, the answer before it is
/// back in the conversation. Kept for the next start when it fails here.
fn settle_redo(app: &tauri::AppHandle, state: &AppState, conversation_id: &str, message_id: &str) {
    let settled = state
        .store()
        .and_then(|s| Ok(s.settle_redo(conversation_id, message_id)?));
    match settled {
        Ok(Some(removed)) => {
            remove_files(state, &removed);
            crate::remote::messages_replaced(app, conversation_id);
        }
        Ok(None) => {}
        Err(e) => tracing::warn!(error = %e.message, "the answer before could not come back"),
    }
}

/// The versions of the questions of a conversation ("‹ 2/3 ›").
#[tauri::command]
pub fn get_versions(
    state: State<'_, AppState>,
    conversation_id: String,
) -> CmdResult<ConversationVersions> {
    Ok(state.store()?.versions(&conversation_id)?)
}

/// "‹ 2/3 ›": puts the version `version` of what follows the question
/// `message_id` on screen. The one that was there is kept.
#[tauri::command]
pub fn show_version(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
    version: u32,
) -> CmdResult<()> {
    let _turn = begin_idle(&state, &conversation_id)?;
    state
        .store()?
        .show_version(&conversation_id, &message_id, version)?;
    crate::remote::messages_replaced(&app, &conversation_id);
    Ok(())
}

/// "Regenerar": answers your last message again, with the same files and,
/// unless `model` picks another, the local model that wrote the answer. The
/// answer there was becomes another version. A conversation with a team
/// answers with the team again.
#[tauri::command]
pub async fn regenerate_message(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
    model: Option<String>,
    on_event: Channel<ChatEvent>,
) -> CmdResult<()> {
    let _turn = begin_idle(&state, &conversation_id)?;
    let (user_message, model) = {
        let store = state.store()?;
        let messages = store.list_messages(&conversation_id)?;
        let (user, original) = regenerate_target(&messages, &message_id)?;
        let user_message = messages[user].clone();
        // Older memory lines have no card type: the message itself says.
        if crate::user_memory::parse(&user_message.content).is_some() {
            return Err(HistoryError::SideEffect.into());
        }
        let model = match model {
            Some(m) => Some(m),
            None if store.team(&conversation_id)?.is_empty() => regenerate_model(original),
            None => None,
        };
        let (_, removed) = store.start_redo(&conversation_id, &user_message.id, None)?;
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
    redo_turn(&app, &state, conversation_id, user_message, model, on_event).await
}

/// Answers a question whose old answer was just put away, and brings that one
/// back if there is no new one.
async fn redo_turn(
    app: &tauri::AppHandle,
    state: &AppState,
    conversation_id: String,
    user_message: Message,
    model: Option<String>,
    on_event: Channel<ChatEvent>,
) -> CmdResult<()> {
    crate::remote::messages_replaced(app, &conversation_id);
    let message_id = user_message.id.clone();
    let events = DeltaBatcher::for_channel(on_event);
    let send = |ev: ChatEvent| events.send(ev);
    let answered = chat::answer_turn(
        app,
        state,
        conversation_id.clone(),
        user_message,
        model,
        false,
        None,
        &send,
    )
    .await;
    settle_redo(app, state, &conversation_id, &message_id);
    answered
}

/// "Editar": new text for a message you wrote (its files stay), answered
/// again. The old text and every message after it become another version.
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
    let _turn = begin_idle(&state, &conversation_id)?;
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
        let (edited, removed) = store.start_redo(&conversation_id, &message_id, Some(&text))?;
        remove_files(&state, &removed);
        let _ = store.audit(
            "user",
            "conversation.edit",
            Some(&conversation_id),
            "allowed",
            None,
        );
        edited
    };
    redo_turn(&app, &state, conversation_id, user_message, model, on_event).await
}

/// Old path -> copy path.
type CopyMap = HashMap<String, String>;

/// Copies the files of a branch before the store is touched, so a long
/// copy (videos, big attachments) never holds the database. A file left
/// out of the maps is shared.
fn copy_fork_files(data_dir: &Path, files: &ForkFiles, from: &str, to: &str) -> (CopyMap, CopyMap) {
    let attachments = files
        .attachments
        .iter()
        .filter_map(|p| copy_attachment(data_dir, p).map(|c| (p.clone(), c)))
        .collect();
    let assets = files
        .assets
        .iter()
        .filter_map(|p| copy_asset(data_dir, p, from, to).map(|c| (p.clone(), c)))
        .collect();
    (attachments, assets)
}

fn fork_store_error(e: buro_conversations::StoreError) -> CommandError {
    match e {
        buro_conversations::StoreError::NotFound(_) => HistoryError::NotFound.into(),
        other => CommandError::from(other),
    }
}

/// The database part of a branch: one short transaction, with the files
/// already copied (`attachments` / `assets` map old paths to copies).
fn create_branch(
    state: &AppState,
    conversation_id: &str,
    message_id: &str,
    branch_id: &str,
    title: &str,
    attachments: &CopyMap,
    assets: &CopyMap,
) -> CmdResult<Conversation> {
    let store = state.store()?;
    let mut lookup = |f: ForkFile<'_>| match f {
        ForkFile::Attachment { path } => attachments.get(path).cloned(),
        ForkFile::Asset { path, .. } => assets.get(path).cloned(),
    };
    let branch = store
        .fork_conversation(conversation_id, message_id, branch_id, title, &mut lookup)
        .map_err(fork_store_error)?;
    // Effort and fast mode chosen for this conversation go with the branch.
    let controls = crate::model_controls::key(conversation_id);
    if let Some(v) = store.get_setting::<serde_json::Value>(&controls)? {
        store.set_setting(&crate::model_controls::key(&branch.id), &v)?;
    }
    let _ = store.audit(
        "user",
        "conversation.fork",
        Some(conversation_id),
        "allowed",
        None,
    );
    Ok(branch)
}

/// "Ramificar daqui": a new conversation, "<title> (ramo)", with copies of
/// the messages up to and including `message_id` (files copied too). The
/// original stays as it is. Files are copied off the main thread and
/// without the store; if the branch cannot be saved, the copies go.
#[tauri::command]
pub async fn fork_conversation(
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
    title: Option<String>,
) -> CmdResult<Conversation> {
    let title = title.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if title.is_some_and(|t| t.chars().count() > MAX_TITLE_CHARS) {
        return Err(CommandError::invalid("O nome do ramo é longo demais."));
    }
    let (title, files) = {
        let store = state.store()?;
        let original = store.get_conversation(&conversation_id)?;
        let files = store
            .fork_files(&conversation_id, &message_id)
            .map_err(fork_store_error)?;
        (
            title
                .map(str::to_owned)
                .unwrap_or_else(|| branch_title(&original.title)),
            files,
        )
    };
    let branch_id = uuid::Uuid::new_v4().to_string();
    let data_dir = state.paths.data_dir.clone();
    let (attachments, assets) = {
        let (dir, from, to) = (data_dir.clone(), conversation_id.clone(), branch_id.clone());
        tauri::async_runtime::spawn_blocking(move || copy_fork_files(&dir, &files, &from, &to))
            .await
            .map_err(|e| CommandError::internal(format!("cópia dos arquivos falhou: {e}")))?
    };
    let result = create_branch(
        &state,
        &conversation_id,
        &message_id,
        &branch_id,
        &title,
        &attachments,
        &assets,
    );
    if result.is_err() {
        let copied_attachments: Vec<String> = attachments.into_values().collect();
        let copied_assets: Vec<String> = assets.into_values().collect();
        crate::attachments::remove_conversation_files(
            &data_dir,
            &branch_id,
            &copied_attachments,
            &copied_assets,
        );
    }
    result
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
        // Only the last message is the answer to redo.
        assert_eq!(
            regenerate_target(&list, "n2"),
            Err(HistoryError::NotLastAnswer)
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

    fn with_meta(mut m: Message, meta: serde_json::Value) -> Message {
        m.meta = Some(meta);
        m
    }

    #[test]
    fn a_line_posted_later_is_not_the_answer_to_regenerate() {
        let base = vec![
            msg("u1", Role::User, None),
            msg("a1", Role::Assistant, Some("llamacpp:qwen/q4")),
        ];
        // A reminder that fired hours later, Guru's finished image job and a
        // compaction are not the answer: Regenerar would wipe the real one.
        for meta in [
            serde_json::json!({"type": "task", "taskId": "t"}),
            serde_json::json!({"type": "teamJob", "alias": "sd", "ok": true}),
            serde_json::json!({"type": "compaction", "status": "active"}),
        ] {
            let mut list = base.clone();
            list.push(with_meta(msg("n", Role::Notice, None), meta));
            assert_eq!(
                regenerate_target(&list, "n"),
                Err(HistoryError::NotLastAnswer)
            );
            assert_eq!(
                regenerate_target(&list, "a1"),
                Err(HistoryError::NotLastAnswer)
            );
        }
        // A plain notice of the turn ("só local", "modelo indisponível") can
        // be answered again.
        let mut list = base.clone();
        list.push(msg("n", Role::Notice, None));
        assert_eq!(
            regenerate_target(&list, "n"),
            Ok((0, Some("llamacpp:qwen/q4".into())))
        );
    }

    #[test]
    fn a_turn_that_made_a_task_or_memory_is_not_regenerated() {
        for meta in [
            serde_json::json!({"type": "task", "taskId": "t"}),
            serde_json::json!({"type": "memory"}),
        ] {
            let list = vec![
                msg("u1", Role::User, None),
                with_meta(msg("n", Role::Notice, None), meta),
                msg("a1", Role::Assistant, Some("m")),
            ];
            assert_eq!(
                regenerate_target(&list, "a1"),
                Err(HistoryError::SideEffect)
            );
        }
        let e: CommandError = HistoryError::SideEffect.into();
        assert_eq!(e.code, "invalid_input");
        assert!(e.message.contains("lembrete"));
    }

    #[test]
    fn regenerate_lets_automatico_pick_again_for_a_cloud_answer() {
        assert_eq!(
            regenerate_model(Some("llamacpp:qwen/q4".into())),
            Some("llamacpp:qwen/q4".into())
        );
        assert_eq!(
            regenerate_model(Some("cloud:openrouter/deepseek/deepseek-v4-pro".into())),
            None
        );
        assert_eq!(regenerate_model(None), None);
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
        list[1].meta = Some(serde_json::json!({"type": "agent", "status": "running"}));
        assert!(turn_in_progress(&list));
        list[1].meta = Some(serde_json::json!({"type": "compaction", "status": "running"}));
        assert!(turn_in_progress(&list));
        // Guru's "@sd está criando a imagem" line keeps "running" for good;
        // it must not lock the conversation after the image is done.
        list[1].meta =
            Some(serde_json::json!({"type": "teamJob", "alias": "sd", "status": "running"}));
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
