//! Versions of a turn. "Regenerar" and "Editar" take everything after a
//! question out of the conversation; it is kept here, whole, and can be put
//! back in the place of what came instead ("‹ 2/3 ›" under the answer).
//!
//! The conversation itself only ever has the version on screen. The others
//! are one JSON text each, in a table nothing else reads, so the prompts, the
//! search, the exports, the phone and the branches need no care to leave them
//! out. Ids stay the same: a card still finds its picture, an answer still
//! finds the copies of the files it changed, and a question of the turn that
//! has versions of its own finds them again.
//!
//! The version on screen has no row: its place is the number missing among
//! the others. The files of a version stay on the disk, and what tells which
//! files are still needed (`conversation_files`) counts them. Cloud spending
//! is never removed: the daily limit still counts it.

use super::{
    new_id, now, Asset, Compaction, Execution, Message, MessageStatus, PendingExecution,
    PendingStatus, Role, Store, StoreError, StoreResult,
};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Files no row points to any more after a history change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemovedFiles {
    /// Attachment copies (`attachments/<uuid>/<name>`).
    pub attachments: Vec<String>,
    /// Generated files (images, audio, code outputs).
    pub assets: Vec<String>,
}

/// A question of the conversation with more than one version of what follows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnVersions {
    /// The question.
    pub message_id: String,
    /// The one on screen, from 1.
    pub active: u32,
    pub total: u32,
    /// The question is not the same in all of them ("Editar").
    pub edited: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationVersions {
    pub turns: Vec<TurnVersions>,
    /// Messages in the versions that are not on screen.
    pub archived: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Attachment {
    id: String,
    kind: String,
    path: String,
    mime: Option<String>,
    size: Option<i64>,
    created_at: String,
}

/// A message with every row that goes when it is deleted.
#[derive(Debug, Serialize, Deserialize)]
struct StoredMessage {
    message: Message,
    executions: Vec<Execution>,
    attachments: Vec<Attachment>,
    assets: Vec<Asset>,
}

/// What follows a question.
#[derive(Debug, Serialize, Deserialize)]
struct Turn {
    messages: Vec<StoredMessage>,
    /// Summaries of these messages, or whose line is one of them.
    compactions: Vec<Compaction>,
    /// Requests of the question or of these messages: their cards need them.
    pending: Vec<PendingExecution>,
}

impl Turn {
    /// (kind in `conversation_files`, path) of each file.
    fn files(&self) -> Vec<(&'static str, &str)> {
        let mut out = Vec::new();
        for m in &self.messages {
            out.extend(
                m.attachments
                    .iter()
                    .map(|a| ("attachment", a.path.as_str())),
            );
            out.extend(m.assets.iter().map(|a| ("asset", a.path.as_str())));
        }
        out
    }
}

/// The text shown of an answer has something in it (its reasoning is folded).
fn says_something(content: &str) -> bool {
    let answer = match content.trim_start().strip_prefix("<think>") {
        Some(rest) => rest.split_once("</think>").map_or("", |(_, answer)| answer),
        None => content,
    };
    !answer.trim().is_empty()
}

fn meta_type(m: &Message) -> Option<&str> {
    m.meta.as_ref()?.get("type")?.as_str()
}

/// It failed, or was stopped, before the first word, picture or action.
fn is_empty_answer(m: &Message) -> bool {
    if !matches!(m.status, MessageStatus::Error | MessageStatus::Cancelled) {
        return false;
    }
    // The text of these only says that they were not made.
    if matches!(meta_type(m), Some("image" | "video")) {
        return true;
    }
    let acted = m
        .meta
        .as_ref()
        .and_then(|meta| meta.get("steps"))
        .and_then(|steps| steps.as_array())
        .is_some_and(|steps| !steps.is_empty());
    !acted && !says_something(&m.content)
}

/// A turn that ended with no answer. What it posted beside a failed one (a
/// note about the cost, a compaction) is no answer either. Nothing after the
/// question counts too: the turn did not even start.
fn nothing_written(turn: &[Message]) -> bool {
    let tried = turn.iter().any(|m| m.role == Role::Assistant);
    turn.iter().all(|m| match m.role {
        Role::Assistant => is_empty_answer(m),
        Role::Notice => tried && matches!(meta_type(m), None | Some("compaction")),
        Role::User | Role::System => false,
    })
}

/// The message `message_id`, of the person, and what follows it.
fn split_at_question<'a>(
    messages: &'a [Message],
    message_id: &str,
) -> StoreResult<(&'a Message, &'a [Message])> {
    let at = messages
        .iter()
        .position(|m| m.id == message_id)
        .ok_or_else(|| StoreError::NotFound(format!("message {message_id}")))?;
    let question = &messages[at];
    if question.role != Role::User {
        return Err(StoreError::Invalid(
            "só mensagens suas podem ser editadas".into(),
        ));
    }
    Ok((question, &messages[at + 1..]))
}

impl Store {
    /// "Regenerar" and "Editar" (`new_text`): takes what follows the question
    /// out of the conversation and keeps it as a version, until
    /// [`Store::settle_redo`] knows whether there is a new answer. A turn
    /// that had no answer at all is not worth keeping: the files only it had
    /// are returned for the caller to delete. Returns the question as it is
    /// now; its attachments stay.
    pub fn start_redo(
        &self,
        conversation_id: &str,
        message_id: &str,
        new_text: Option<&str>,
    ) -> StoreResult<(Message, RemovedFiles)> {
        let messages = self.list_messages(conversation_id)?;
        let (question, after) = split_at_question(&messages, message_id)?;
        let text = new_text.unwrap_or(&question.content);
        let tx = self.conn.unchecked_transaction()?;
        self.close_redo(message_id)?;
        let turn = self.read_turn(conversation_id, message_id, after)?;
        self.delete_turn(message_id, &turn)?;
        let mut removed = RemovedFiles::default();
        if nothing_written(after) && text == question.content {
            removed = self.unused_files(&turn)?;
        } else {
            let position = self.active_position(message_id)?;
            self.archive(question, &turn, position, true)?;
        }
        self.conn.execute(
            "UPDATE messages SET content = ?2 WHERE id = ?1 AND content != ?2",
            params![message_id, text],
        )?;
        self.touch(conversation_id)?;
        tx.commit()?;
        Ok((self.get_message(conversation_id, message_id)?, removed))
    }

    /// The new turn is over. With nothing written, the one before it comes
    /// back, question included, and the files the new one left are returned.
    /// `None`: there is a new answer, or nothing to put back.
    pub fn settle_redo(
        &self,
        conversation_id: &str,
        message_id: &str,
    ) -> StoreResult<Option<RemovedFiles>> {
        let version: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM message_versions
                 WHERE message_id = ?1 AND conversation_id = ?2 AND redoing = 1",
                [message_id, conversation_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(version) = version else {
            return Ok(None);
        };
        let messages = self.list_messages(conversation_id)?;
        let tx = self.conn.unchecked_transaction()?;
        self.close_redo(message_id)?;
        let mut removed = None;
        if let Ok((_, after)) = split_at_question(&messages, message_id) {
            if nothing_written(after) {
                let failed = self.read_turn(conversation_id, message_id, after)?;
                self.delete_turn(message_id, &failed)?;
                self.put_back(&version, message_id)?;
                removed = Some(self.unused_files(&failed)?);
            }
        }
        tx.commit()?;
        Ok(removed)
    }

    /// BURO closed while an answer was redone: the same as
    /// [`Store::settle_redo`], at the next start.
    pub(crate) fn settle_cut_redos(&self) -> StoreResult<()> {
        let cut: Vec<(String, String)> = {
            let mut st = self.conn.prepare(
                "SELECT conversation_id, message_id FROM message_versions WHERE redoing = 1",
            )?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        for (conversation_id, message_id) in cut {
            self.settle_redo(&conversation_id, &message_id)?;
        }
        Ok(())
    }

    /// The questions on screen that have other versions, and the messages of
    /// every version that is not on screen.
    pub fn versions(&self, conversation_id: &str) -> StoreResult<ConversationVersions> {
        let mut turns: Vec<TurnVersions> = Vec::new();
        let mut st = self.conn.prepare(
            "SELECT v.message_id, v.position, v.question != m.content
             FROM message_versions v JOIN messages m ON m.id = v.message_id
             WHERE v.conversation_id = ?1 ORDER BY v.message_id, v.position",
        )?;
        let rows = st.query_map([conversation_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u32>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })?;
        for row in rows {
            let (message_id, position, edited) = row?;
            if turns.last().is_none_or(|t| t.message_id != message_id) {
                turns.push(TurnVersions {
                    message_id,
                    active: 1,
                    total: 1,
                    edited: false,
                });
            }
            if let Some(turn) = turns.last_mut() {
                turn.total += 1;
                turn.edited |= edited;
                // The first number nobody has.
                if turn.active == position {
                    turn.active += 1;
                }
            }
        }
        let mut st = self.conn.prepare(
            "SELECT json_extract(m.value, '$.message.id')
             FROM message_versions v, json_each(v.turn, '$.messages') m
             WHERE v.conversation_id = ?1",
        )?;
        let rows = st.query_map([conversation_id], |r| r.get::<_, String>(0))?;
        let archived = rows.collect::<Result<_, _>>()?;
        Ok(ConversationVersions { turns, archived })
    }

    /// "‹ 2/3 ›": the version `position` takes the place of the one on screen,
    /// which is kept. Whatever followed either of them goes with it.
    pub fn show_version(
        &self,
        conversation_id: &str,
        message_id: &str,
        position: u32,
    ) -> StoreResult<()> {
        let messages = self.list_messages(conversation_id)?;
        let (question, after) = split_at_question(&messages, message_id)?;
        if after.iter().any(|m| m.status == MessageStatus::Streaming) {
            return Err(StoreError::Invalid(
                "Espere a resposta terminar para trocar de versão.".into(),
            ));
        }
        let active = self.active_position(message_id)?;
        if active == position {
            return Ok(());
        }
        let version: String = self
            .conn
            .query_row(
                "SELECT id FROM message_versions
                 WHERE message_id = ?1 AND conversation_id = ?2 AND position = ?3",
                params![message_id, conversation_id, position],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| {
                StoreError::NotFound(format!("version {position} of message {message_id}"))
            })?;
        let tx = self.conn.unchecked_transaction()?;
        self.close_redo(message_id)?;
        let turn = self.read_turn(conversation_id, message_id, after)?;
        self.delete_turn(message_id, &turn)?;
        self.archive(question, &turn, active, false)?;
        self.put_back(&version, message_id)?;
        tx.commit()?;
        Ok(())
    }

    /// The place of the version on screen: the first number no other has.
    fn active_position(&self, message_id: &str) -> StoreResult<u32> {
        let mut st = self
            .conn
            .prepare("SELECT position FROM message_versions WHERE message_id = ?1")?;
        let rows = st.query_map([message_id], |r| r.get::<_, u32>(0))?;
        let taken: HashSet<u32> = rows.collect::<Result<_, _>>()?;
        let mut position = 1;
        while taken.contains(&position) {
            position += 1;
        }
        Ok(position)
    }

    /// No version of the question waits for a new answer any more.
    fn close_redo(&self, message_id: &str) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE message_versions SET redoing = 0 WHERE message_id = ?1 AND redoing = 1",
            [message_id],
        )?;
        Ok(())
    }

    fn read_turn(
        &self,
        conversation_id: &str,
        question_id: &str,
        after: &[Message],
    ) -> StoreResult<Turn> {
        let ids: HashSet<&str> = after.iter().map(|m| m.id.as_str()).collect();
        let mut messages: Vec<StoredMessage> = Vec::new();
        for m in after {
            let mut message = m.clone();
            let execution = message.execution.take();
            // A message with two executions is read twice.
            if let Some(same) = messages.last_mut().filter(|l| l.message.id == m.id) {
                same.executions.extend(execution);
                continue;
            }
            messages.push(StoredMessage {
                executions: execution.into_iter().collect(),
                attachments: self.attachment_rows(&m.id)?,
                assets: self.asset_rows(&m.id)?,
                message,
            });
        }
        let compactions = self
            .list_compactions(conversation_id)?
            .into_iter()
            .filter(|c| {
                let line = c.notice_message_id.as_deref();
                ids.contains(c.through_message_id.as_str())
                    || line.is_some_and(|id| ids.contains(id))
            })
            .collect();
        let mut pending = Vec::new();
        let mut st = self.conn.prepare(
            "SELECT id, conversation_id, user_message_id, notice_message_id, capability, text,
                    status, created_at
             FROM pending_executions WHERE conversation_id = ?1
             ORDER BY created_at ASC, rowid ASC",
        )?;
        for p in st.query_map([conversation_id], Self::row_pending)? {
            let p = p?;
            // One that is running goes on, and its answer is still to come.
            let of_question =
                p.user_message_id == question_id && p.status != PendingStatus::Running;
            if of_question || ids.contains(p.user_message_id.as_str()) {
                pending.push(p);
            }
        }
        Ok(Turn {
            messages,
            compactions,
            pending,
        })
    }

    fn attachment_rows(&self, message_id: &str) -> StoreResult<Vec<Attachment>> {
        let mut st = self.conn.prepare(
            "SELECT id, kind, path, mime, size, created_at FROM attachments
             WHERE message_id = ?1 ORDER BY rowid",
        )?;
        let rows = st.query_map([message_id], |r| {
            Ok(Attachment {
                id: r.get(0)?,
                kind: r.get(1)?,
                path: r.get(2)?,
                mime: r.get(3)?,
                size: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn asset_rows(&self, message_id: &str) -> StoreResult<Vec<Asset>> {
        let mut st = self.conn.prepare(
            "SELECT id, conversation_id, message_id, kind, path, created_at FROM generated_assets
             WHERE message_id = ?1 ORDER BY rowid",
        )?;
        let rows = st.query_map([message_id], Self::row_asset)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn delete_turn(&self, question_id: &str, turn: &Turn) -> StoreResult<()> {
        // A summary of messages that are gone (or whose line is gone) must
        // not feed the prompt any more.
        for c in &turn.compactions {
            self.conn
                .execute("DELETE FROM context_compactions WHERE id = ?1", [&c.id])?;
        }
        for m in &turn.messages {
            let id = &m.message.id;
            self.conn
                .execute("DELETE FROM generated_assets WHERE message_id = ?1", [id])?;
            // Attachments, executions and waiting requests go by cascade.
            self.conn
                .execute("DELETE FROM messages WHERE id = ?1", [id])?;
        }
        self.conn.execute(
            "DELETE FROM pending_executions WHERE user_message_id = ?1 AND status != 'running'",
            [question_id],
        )?;
        Ok(())
    }

    /// The files of a deleted turn that nothing else needs (a branch may
    /// share one).
    fn unused_files(&self, turn: &Turn) -> StoreResult<RemovedFiles> {
        let mut removed = RemovedFiles::default();
        for (kind, path) in turn.files() {
            let list = match kind {
                "attachment" => &mut removed.attachments,
                _ => &mut removed.assets,
            };
            if !list.iter().any(|p| p == path) && !self.file_in_use(kind, path, None)? {
                list.push(path.to_string());
            }
        }
        Ok(removed)
    }

    fn archive(
        &self,
        question: &Message,
        turn: &Turn,
        position: u32,
        redoing: bool,
    ) -> StoreResult<()> {
        let id = new_id();
        self.conn.execute(
            "INSERT INTO message_versions
                (id, conversation_id, message_id, position, question, turn, redoing, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                question.conversation_id,
                question.id,
                position,
                question.content,
                serde_json::to_string(turn)?,
                redoing,
                now()
            ],
        )?;
        for (kind, path) in turn.files() {
            self.conn.execute(
                "INSERT INTO message_version_files (version_id, conversation_id, kind, path)
                 VALUES (?1, ?2, ?3, ?4)",
                params![id, question.conversation_id, kind, path],
            )?;
        }
        Ok(())
    }

    /// Puts a version back after the question. Nothing may follow it there.
    fn put_back(&self, version_id: &str, question_id: &str) -> StoreResult<()> {
        let (question, turn): (String, String) = self.conn.query_row(
            "SELECT question, turn FROM message_versions WHERE id = ?1",
            [version_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let turn: Turn = serde_json::from_str(&turn)?;
        self.conn.execute(
            "UPDATE messages SET content = ?2 WHERE id = ?1 AND content != ?2",
            params![question_id, question],
        )?;
        for m in &turn.messages {
            self.put_message(&m.message)?;
            for e in &m.executions {
                self.record_execution(e)?;
            }
            for a in &m.attachments {
                self.conn.execute(
                    "INSERT INTO attachments (id, message_id, kind, path, mime, size, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        a.id,
                        m.message.id,
                        a.kind,
                        a.path,
                        a.mime,
                        a.size,
                        a.created_at
                    ],
                )?;
            }
            for a in &m.assets {
                self.put_asset(a)?;
            }
        }
        for c in &turn.compactions {
            self.put_compaction(c)?;
        }
        for p in &turn.pending {
            self.put_pending(p)?;
        }
        // The list of its files goes with it.
        self.conn
            .execute("DELETE FROM message_versions WHERE id = ?1", [version_id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAIN_MEMBER;
    use serde_json::{json, Value};

    fn add(s: &Store, c: &str, role: Role, text: &str) -> Message {
        s.add_message(c, role, text, MessageStatus::Complete)
            .unwrap()
    }

    fn contents(s: &Store, c: &str) -> Vec<String> {
        s.list_messages(c)
            .unwrap()
            .into_iter()
            .map(|m| m.content)
            .collect()
    }

    /// (on screen, total) of the only question with versions.
    fn place(s: &Store, c: &str) -> (u32, u32) {
        let v = s.versions(c).unwrap();
        assert_eq!(v.turns.len(), 1, "{v:?}");
        (v.turns[0].active, v.turns[0].total)
    }

    fn execution(message_id: &str) -> Execution {
        Execution {
            id: format!("e-{message_id}"),
            message_id: message_id.into(),
            plan: json!({"intent": "conversation"}),
            model: Some("llamacpp:qwen/q4".into()),
            runtime: Some("llamaCpp".into()),
            locality: "LOCAL".into(),
            prompt_tokens: Some(10),
            completion_tokens: Some(3),
            latency_ms: Some(900),
            first_token_ms: Some(100),
            error: None,
            created_at: chrono::Utc::now(),
            cost_usd: Some(0.25),
        }
    }

    /// A question whose answer has one of everything an answer can have.
    fn full_turn(s: &Store) -> (String, Message, Message) {
        let c = s.create_conversation("c").unwrap().id;
        let q = add(s, &c, Role::User, "pergunta");
        s.add_attachment(&q.id, "pdf", "/d/attachments/q/y.pdf", None, 1)
            .unwrap();
        let a = add(s, &c, Role::Assistant, "primeira");
        let asset = s
            .add_asset(&c, Some(&a.id), "image", "/d/assets/c/a.png")
            .unwrap();
        s.set_message_meta(
            &a.id,
            &json!({"type": "agent", "steps": [{"images": [asset.id]}]}),
        )
        .unwrap();
        s.record_execution(&execution(&a.id)).unwrap();
        s.add_attachment(
            &a.id,
            "image",
            "/d/attachments/a/x.png",
            Some("image/png"),
            7,
        )
        .unwrap();
        let card = add(s, &c, Role::Notice, "instalar?");
        let p = s.add_pending(&c, &q.id, "VISION", "pergunta").unwrap();
        s.set_pending_notice(&p.id, &card.id).unwrap();
        let sum = s
            .add_compaction(&c, MAIN_MEMBER, None, &a.id, 2, "resumo", 10, 2, true)
            .unwrap();
        s.set_compaction_notice(&sum.id, &card.id).unwrap();
        (c, q, a)
    }

    #[test]
    fn a_redone_answer_is_kept_whole_and_comes_back_whole() {
        let s = Store::open_in_memory().unwrap();
        let (c, q, _) = full_turn(&s);
        let before = s.list_messages(&c).unwrap();
        let assets = s.list_assets(Some(&c)).unwrap();
        let files = s.list_attachments(&before[1].id).unwrap();
        let summary = s.active_compaction(&c, MAIN_MEMBER).unwrap();

        let (question, removed) = s.start_redo(&c, &q.id, None).unwrap();
        assert_eq!(question.content, "pergunta");
        assert_eq!(removed, RemovedFiles::default(), "every file is kept");
        // Nothing of it is left where the conversation is read.
        assert_eq!(contents(&s, &c), ["pergunta"]);
        assert!(s.list_assets(Some(&c)).unwrap().is_empty());
        assert!(s.active_compaction(&c, MAIN_MEMBER).unwrap().is_none());
        assert_eq!(s.pending_count_for_message(&q.id).unwrap(), 0);
        assert!(s.take_pending("VISION").unwrap().is_empty());
        assert_eq!(s.list_attachments(&q.id).unwrap().len(), 1);
        let b = add(&s, &c, Role::Assistant, "segunda");
        assert!(s.settle_redo(&c, &q.id).unwrap().is_none());
        assert_eq!(place(&s, &c), (2, 2));
        assert!(!s.versions(&c).unwrap().turns[0].edited);

        s.show_version(&c, &q.id, 1).unwrap();
        assert_eq!(s.list_messages(&c).unwrap(), before, "ids and details too");
        assert_eq!(s.list_assets(Some(&c)).unwrap(), assets);
        assert_eq!(s.list_attachments(&before[1].id).unwrap(), files);
        assert_eq!(s.active_compaction(&c, MAIN_MEMBER).unwrap(), summary);
        let pending = s.take_pending("VISION").unwrap();
        assert_eq!(
            pending[0].notice_message_id.as_deref(),
            Some(before[2].id.as_str())
        );
        assert_eq!(place(&s, &c), (1, 2));
        assert_eq!(s.versions(&c).unwrap().archived, [b.id]);
        s.show_version(&c, &q.id, 2).unwrap();
        assert_eq!(contents(&s, &c), ["pergunta", "segunda"]);
        assert_eq!(place(&s, &c), (2, 2));
    }

    #[test]
    fn versions_keep_their_numbers() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap().id;
        let q = add(&s, &c, Role::User, "q");
        add(&s, &c, Role::Assistant, "1");
        for n in ["2", "3"] {
            s.start_redo(&c, &q.id, None).unwrap();
            add(&s, &c, Role::Assistant, n);
            s.settle_redo(&c, &q.id).unwrap();
        }
        assert_eq!(place(&s, &c), (3, 3));
        for n in [1, 2, 3, 1] {
            s.show_version(&c, &q.id, n).unwrap();
            assert_eq!(contents(&s, &c)[1], n.to_string());
            assert_eq!(place(&s, &c), (n, 3));
        }
        // The one on screen already, and one that does not exist.
        s.show_version(&c, &q.id, 1).unwrap();
        for n in [0, 4] {
            assert!(matches!(
                s.show_version(&c, &q.id, n),
                Err(StoreError::NotFound(_))
            ));
        }
        assert_eq!(contents(&s, &c), ["q", "1"], "a refusal changes nothing");
        // Redone from the first one: the new answer is the last number.
        s.start_redo(&c, &q.id, None).unwrap();
        add(&s, &c, Role::Assistant, "4");
        s.settle_redo(&c, &q.id).unwrap();
        assert_eq!(place(&s, &c), (4, 4));
    }

    /// Edits the question of [`full_turn`], and the new turn posts these
    /// (role, text, status, card). Returns whether the old one came back.
    fn comes_back(posted: &[(Role, &str, MessageStatus, Value)]) -> bool {
        let s = Store::open_in_memory().unwrap();
        let (c, q, _) = full_turn(&s);
        let before = s.list_messages(&c).unwrap();
        s.start_redo(&c, &q.id, Some("outra pergunta")).unwrap();
        for (role, text, status, meta) in posted {
            s.add_message_with_meta(&c, *role, text, *status, Some(meta.clone()))
                .unwrap();
        }
        let back = s.settle_redo(&c, &q.id).unwrap().is_some();
        if back {
            // The question goes back to what it was too.
            assert_eq!(s.list_messages(&c).unwrap(), before);
            assert!(s.versions(&c).unwrap().turns.is_empty());
        } else {
            let mut now = vec!["outra pergunta"];
            now.extend(posted.iter().map(|p| p.1));
            assert_eq!(contents(&s, &c), now);
            assert_eq!(place(&s, &c), (2, 2));
        }
        // Asked again, nothing else happens.
        assert!(s.settle_redo(&c, &q.id).unwrap().is_none());
        back
    }

    #[test]
    fn the_old_answer_comes_back_when_nothing_was_written() {
        use MessageStatus::{Cancelled, Complete, Error, Streaming};
        let agent = |steps: Value| json!({"type": "agent", "steps": steps});
        let failed = || (Role::Assistant, "", Error, json!({}));
        assert!(comes_back(&[]), "the turn did not start");
        assert!(comes_back(&[failed()]));
        for (text, status, meta) in [
            ("", Cancelled, json!({})),
            ("<think>será que", Cancelled, json!({})),
            ("", Error, agent(json!([]))),
            ("Não deu.", Error, json!({"type": "image"})),
        ] {
            assert!(
                comes_back(&[(Role::Assistant, text, status, meta)]),
                "{text}"
            );
        }
        let cost = (Role::Notice, "Este pedido custa caro.", Complete, json!({}));
        assert!(comes_back(&[cost.clone(), failed()]));

        for (text, status, meta) in [
            ("uma palavra", Error, json!({})),
            ("uma palavra", Cancelled, json!({})),
            ("<think>x</think>sim", Cancelled, json!({})),
            ("", Complete, json!({})),
            ("", Streaming, json!({})),
            // It acted on the computer: its "Desfazer" must stay in reach.
            ("", Error, agent(json!([{"tool": "fs_write"}]))),
        ] {
            assert!(
                !comes_back(&[(Role::Assistant, text, status, meta)]),
                "{text} {status:?}"
            );
        }
        // A reply that is only a notice, and a message sent meanwhile.
        assert!(!comes_back(&[cost]));
        let phone = (Role::User, "do celular", Complete, json!({}));
        assert!(!comes_back(&[failed(), phone]));
    }

    #[test]
    fn an_answer_that_never_was_is_no_version() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap().id;
        let q = add(&s, &c, Role::User, "q");
        let failed = s
            .add_message_with_meta(
                &c,
                Role::Assistant,
                "Não deu.",
                MessageStatus::Error,
                Some(json!({"type": "image", "status": "failed"})),
            )
            .unwrap();
        s.add_asset(&c, Some(&failed.id), "image", "/d/assets/c/x.png")
            .unwrap();
        let (_, removed) = s.start_redo(&c, &q.id, None).unwrap();
        assert_eq!(removed.assets, ["/d/assets/c/x.png"]);
        assert_eq!(s.versions(&c).unwrap(), ConversationVersions::default());
        // The new one fails too: it stays, to say so.
        s.add_message(&c, Role::Assistant, "", MessageStatus::Error)
            .unwrap();
        assert!(s.settle_redo(&c, &q.id).unwrap().is_none());
        assert_eq!(contents(&s, &c), ["q", ""]);
    }

    #[test]
    fn closing_in_the_middle_loses_no_answer() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap().id;
        let q = add(&s, &c, Role::User, "q");
        add(&s, &c, Role::Assistant, "boa");
        s.start_redo(&c, &q.id, None).unwrap();
        s.add_message(&c, Role::Assistant, "", MessageStatus::Streaming)
            .unwrap();
        s.recover_interrupted().unwrap();
        assert_eq!(contents(&s, &c), ["q", "boa"]);

        s.start_redo(&c, &q.id, None).unwrap();
        s.add_message(&c, Role::Assistant, "um peda", MessageStatus::Streaming)
            .unwrap();
        s.recover_interrupted().unwrap();
        assert_eq!(contents(&s, &c), ["q", "um peda"], "what there is stays");
        assert_eq!(place(&s, &c), (2, 2));
    }

    #[test]
    fn an_edited_question_takes_all_that_followed_and_its_versions_along() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap().id;
        add(&s, &c, Role::User, "antes");
        let q = add(&s, &c, Role::User, "q");
        add(&s, &c, Role::Assistant, "a");
        let later = add(&s, &c, Role::User, "depois");
        add(&s, &c, Role::Assistant, "b1");
        s.start_redo(&c, &later.id, None).unwrap();
        add(&s, &c, Role::Assistant, "b2");
        s.settle_redo(&c, &later.id).unwrap();

        let (edited, _) = s.start_redo(&c, &q.id, Some("Q")).unwrap();
        assert_eq!(edited.id, q.id);
        assert_eq!(edited.content, "Q");
        add(&s, &c, Role::Assistant, "A");
        s.settle_redo(&c, &q.id).unwrap();
        assert_eq!(contents(&s, &c), ["antes", "Q", "A"]);
        let v = s.versions(&c).unwrap();
        assert_eq!(v.turns.len(), 1, "the later question is not on screen");
        assert!(v.turns[0].edited);
        assert_eq!(v.archived.len(), 4, "a, depois, b2 and b1");

        s.show_version(&c, &q.id, 1).unwrap();
        assert_eq!(contents(&s, &c), ["antes", "q", "a", "depois", "b2"]);
        assert_eq!(s.versions(&c).unwrap().turns.len(), 2);
        s.show_version(&c, &later.id, 1).unwrap();
        assert_eq!(contents(&s, &c), ["antes", "q", "a", "depois", "b1"]);
        // Its own change goes along when the earlier one changes again.
        s.show_version(&c, &q.id, 2).unwrap();
        s.show_version(&c, &q.id, 1).unwrap();
        assert_eq!(contents(&s, &c), ["antes", "q", "a", "depois", "b1"]);
    }

    #[test]
    fn only_a_question_of_the_conversation_can_be_redone() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap().id;
        let other = s.create_conversation("o").unwrap().id;
        let q = add(&s, &c, Role::User, "q");
        let a = add(&s, &c, Role::Assistant, "a");
        assert!(matches!(
            s.start_redo(&c, &a.id, Some("x")),
            Err(StoreError::Invalid(_))
        ));
        assert!(matches!(
            s.start_redo(&other, &q.id, None),
            Err(StoreError::NotFound(_))
        ));
        s.start_redo(&c, &q.id, None).unwrap();
        s.add_message(&c, Role::Assistant, "", MessageStatus::Streaming)
            .unwrap();
        assert!(matches!(
            s.show_version(&c, &q.id, 1),
            Err(StoreError::Invalid(_))
        ));
        assert_eq!(contents(&s, &c), ["q", ""]);
    }

    #[test]
    fn what_reads_the_conversation_never_sees_another_version() {
        let s = Store::open_in_memory().unwrap();
        let (c, q, a) = full_turn(&s);
        s.start_redo(&c, &q.id, Some("cavalo")).unwrap();
        let b = add(&s, &c, Role::Assistant, "segunda");
        s.settle_redo(&c, &q.id).unwrap();
        assert!(s.get_message(&c, &a.id).is_err());
        for gone in ["primeira", "pergunta"] {
            assert!(s.search(gone).unwrap().is_empty(), "{gone}");
        }
        assert_eq!(s.search("segunda").unwrap()[0].messages[0].message_id, b.id);
        let conv = s.get_conversation(&c).unwrap();
        let messages = s.list_messages(&c).unwrap();
        let text =
            crate::export_conversation(&conv, &messages, crate::ExportFormat::Markdown).unwrap();
        assert!(!text.contains("primeira"));
        let branch = s
            .fork_conversation(&c, &b.id, &new_id(), "ramo", &mut |_| None)
            .unwrap();
        assert_eq!(contents(&s, &branch.id), ["cavalo", "segunda"]);
        assert!(s.versions(&branch.id).unwrap().turns.is_empty());

        // The search follows the version on screen.
        s.show_version(&c, &q.id, 1).unwrap();
        assert_eq!(
            s.search("primeira").unwrap()[0].messages[0].message_id,
            a.id
        );
        let with_second = s.search_conversations("segunda").unwrap();
        assert_eq!(with_second.len(), 1);
        assert_eq!(with_second[0].id, branch.id);
    }

    #[test]
    fn deleting_the_conversation_takes_its_versions_and_their_files() {
        let s = Store::open_in_memory().unwrap();
        let (c, q, _) = full_turn(&s);
        s.start_redo(&c, &q.id, None).unwrap();
        // Kept by the clean-up of copies nobody uses.
        let all = s.all_attachment_paths().unwrap();
        assert!(all.contains(&"/d/attachments/a/x.png".to_string()));
        let mut attachments = s.conversation_attachment_paths(&c).unwrap();
        attachments.sort();
        assert_eq!(
            attachments,
            ["/d/attachments/a/x.png", "/d/attachments/q/y.pdf"]
        );
        assert_eq!(
            s.conversation_asset_paths(&c).unwrap(),
            ["/d/assets/c/a.png"]
        );
        s.delete_conversation(&c).unwrap();
        assert!(s.all_attachment_paths().unwrap().is_empty());
        for table in ["message_versions", "message_version_files"] {
            let left: i64 = s
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(left, 0, "{table}");
        }
    }

    #[test]
    fn a_file_shared_with_a_branch_stays_while_a_version_needs_it() {
        let s = Store::open_in_memory().unwrap();
        let (c, q, a) = full_turn(&s);
        let branch = s
            .fork_conversation(&c, &a.id, &new_id(), "ramo", &mut |_| None)
            .unwrap()
            .id;
        s.start_redo(&c, &q.id, None).unwrap();
        // The branch goes: the original still has the files, in a version.
        assert!(s.conversation_attachment_paths(&branch).unwrap().is_empty());
        assert!(s.conversation_asset_paths(&branch).unwrap().is_empty());
        s.delete_conversation(&branch).unwrap();
        assert_eq!(s.conversation_attachment_paths(&c).unwrap().len(), 2);
    }

    #[test]
    fn a_running_request_is_not_dropped() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap().id;
        let q = add(&s, &c, Role::User, "a");
        let p = s.add_pending(&c, &q.id, "VISION", "a").unwrap();
        s.set_pending_status(&p.id, PendingStatus::Running).unwrap();
        s.start_redo(&c, &q.id, None).unwrap();
        assert_eq!(s.pending_count_for_message(&q.id).unwrap(), 1);
    }

    #[test]
    fn what_follows_is_told_by_the_order_on_screen() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap().id;
        let q = add(&s, &c, Role::User, "a");
        add(&s, &c, Role::Assistant, "b");
        add(&s, &c, Role::User, "c");
        // Same timestamp for all: insertion order (rowid) decides, and it is
        // the same after a version comes back.
        s.conn
            .execute(
                "UPDATE messages SET created_at = '2026-01-01T00:00:00+00:00'",
                [],
            )
            .unwrap();
        s.start_redo(&c, &q.id, None).unwrap();
        assert_eq!(contents(&s, &c), ["a"]);
        assert!(s.settle_redo(&c, &q.id).unwrap().is_some());
        assert_eq!(contents(&s, &c), ["a", "b", "c"]);
    }
}
