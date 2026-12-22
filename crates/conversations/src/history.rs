//! History controls: redo a turn ("Regenerar", "Editar") and branch a
//! conversation ("Ramificar daqui").
//!
//! Redoing a turn deletes every message after the one it starts from, with
//! what hangs off them (executions, attachments, generated files, waiting
//! requests, compactions that summarized them). The store only drops rows;
//! the files left without a row are returned for the caller to delete.
//! Cloud spending is never removed: the daily limit still counts it.

use super::{
    new_id, now, Conversation, Message, MessageStatus, Role, Store, StoreError, StoreResult,
};
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use std::collections::{HashMap, HashSet};

/// Files no row points to any more after a history change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemovedFiles {
    /// Attachment copies (`attachments/<uuid>/<name>`).
    pub attachments: Vec<String>,
    /// Generated files (images, audio, code outputs).
    pub assets: Vec<String>,
}

/// A file of the conversation being branched. The caller copies it and
/// returns the copy's path, or `None` to share the original.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForkFile<'a> {
    Attachment {
        path: &'a str,
    },
    Asset {
        path: &'a str,
        /// The new conversation (its files live in `assets/<id>/`).
        conversation_id: &'a str,
    },
}

/// The files a branch would copy: attachments and generated files of the
/// messages up to and including the one it starts from (each path once).
/// Listed first so they can be copied without holding the store.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForkFiles {
    pub attachments: Vec<String>,
    pub assets: Vec<String>,
}

fn fork_prefix<'a>(messages: &'a [Message], through: &str) -> StoreResult<&'a [Message]> {
    let at = messages
        .iter()
        .position(|message| message.id == through)
        .ok_or_else(|| StoreError::NotFound(format!("message {through}")))?;
    let prefix = &messages[..=at];
    if prefix
        .iter()
        .any(|message| message.status == MessageStatus::Streaming)
    {
        return Err(StoreError::Invalid(
            "Escolha um ponto do histórico anterior à resposta em andamento.".into(),
        ));
    }
    Ok(prefix)
}

/// A request card ("usar RAM também?", "instalar e continuar") whose
/// waiting request stays with the original conversation: in a branch it is
/// only history, with no button that would run the original's request.
fn detach_waiting_request(meta: &mut serde_json::Value) {
    let Some(o) = meta.as_object_mut() else {
        return;
    };
    let kind = o.get("type").and_then(|v| v.as_str());
    let status = o.get("status").and_then(|v| v.as_str());
    let waiting = status == Some("waiting")
        || (kind == Some("delegateLocal") && status == Some("downloading"));
    if waiting
        && matches!(
            kind,
            Some("memorySplit")
                | Some("installRequired")
                | Some("delegateLocal")
                | Some("confirmMedia")
        )
    {
        o.insert("status".into(), "branched".into());
        o.insert("pendingId".into(), "".into());
    }
}

/// Ids of the messages of a conversation, in display order.
fn ordered_ids(store: &Store, conversation_id: &str) -> StoreResult<Vec<String>> {
    let mut st = store.conn.prepare(
        "SELECT id FROM messages WHERE conversation_id = ?1 ORDER BY created_at ASC, rowid ASC",
    )?;
    let rows = st.query_map([conversation_id], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn position(ids: &[String], message_id: &str) -> StoreResult<usize> {
    ids.iter()
        .position(|id| id == message_id)
        .ok_or_else(|| StoreError::NotFound(format!("message {message_id}")))
}

/// Replaces every string equal to an old asset id (uuids, so no false
/// match) by the new one: image cards, audio, answer files, agent shots.
fn remap_asset_ids(v: &mut serde_json::Value, map: &HashMap<String, String>) {
    match v {
        serde_json::Value::String(s) => {
            if let Some(new) = map.get(s.as_str()) {
                *s = new.clone();
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(|i| remap_asset_ids(i, map)),
        serde_json::Value::Object(o) => o.values_mut().for_each(|i| remap_asset_ids(i, map)),
        _ => {}
    }
}

impl Store {
    /// Deletes every message after `message_id` (it stays) and the waiting
    /// requests of `message_id` itself, whose turn is about to run again.
    /// Returns the files that lost their last row.
    pub fn delete_messages_after(
        &self,
        conversation_id: &str,
        message_id: &str,
    ) -> StoreResult<RemovedFiles> {
        let ids = ordered_ids(self, conversation_id)?;
        let at = position(&ids, message_id)?;
        let doomed = &ids[at + 1..];
        let tx = self.conn.unchecked_transaction()?;
        let mut attachments = Vec::new();
        let mut assets = Vec::new();
        for id in doomed {
            {
                let mut st = tx.prepare("SELECT path FROM attachments WHERE message_id = ?1")?;
                let rows = st.query_map([id], |r| r.get::<_, String>(0))?;
                for p in rows {
                    attachments.push(p?);
                }
                let mut st = tx.prepare(
                    "SELECT path FROM generated_assets WHERE conversation_id = ?1 AND message_id = ?2",
                )?;
                let rows = st.query_map(params![conversation_id, id], |r| r.get::<_, String>(0))?;
                for p in rows {
                    assets.push(p?);
                }
            }
            tx.execute(
                "DELETE FROM generated_assets WHERE conversation_id = ?1 AND message_id = ?2",
                params![conversation_id, id],
            )?;
            // A summary of messages that are gone (or whose line is gone)
            // must not feed the prompt any more.
            tx.execute(
                "DELETE FROM context_compactions WHERE conversation_id = ?1
                   AND (through_message_id = ?2 OR notice_message_id = ?2)",
                params![conversation_id, id],
            )?;
            // Attachments, executions and waiting requests go by cascade.
            tx.execute("DELETE FROM messages WHERE id = ?1", [id])?;
        }
        tx.execute(
            "DELETE FROM pending_executions WHERE user_message_id = ?1 AND status != 'running'",
            [message_id],
        )?;
        // A file another row still uses (a branch that shares it) stays.
        let still_attached = |p: &str| -> rusqlite::Result<bool> {
            tx.query_row("SELECT 1 FROM attachments WHERE path = ?1", [p], |_| Ok(()))
                .optional()
                .map(|r| r.is_some())
        };
        let mut kept_attachments = Vec::new();
        for p in attachments {
            if !still_attached(&p)? && !kept_attachments.contains(&p) {
                kept_attachments.push(p);
            }
        }
        let mut kept_assets = Vec::new();
        for p in assets {
            let used = tx
                .query_row(
                    "SELECT 1 FROM generated_assets WHERE path = ?1",
                    [&p],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if !used && !kept_assets.contains(&p) {
                kept_assets.push(p);
            }
        }
        tx.execute(
            "UPDATE conversations SET updated_at = ?2 WHERE id = ?1",
            params![conversation_id, now()],
        )?;
        tx.commit()?;
        Ok(RemovedFiles {
            attachments: kept_attachments,
            assets: kept_assets,
        })
    }

    /// New text for a message the person wrote ("Editar"). Its attachments
    /// stay. Only user messages can be edited.
    pub fn edit_user_message(
        &self,
        conversation_id: &str,
        message_id: &str,
        content: &str,
    ) -> StoreResult<super::Message> {
        let m = self.get_message(conversation_id, message_id)?;
        if m.role != Role::User {
            return Err(StoreError::Invalid(
                "só mensagens suas podem ser editadas".into(),
            ));
        }
        self.conn.execute(
            "UPDATE messages SET content = ?2 WHERE id = ?1",
            params![message_id, content],
        )?;
        self.touch(conversation_id)?;
        self.get_message(conversation_id, message_id)
    }

    /// The files [`Store::fork_conversation`] would hand to `copy_file`
    /// for a branch through `through_message_id`.
    pub fn fork_files(
        &self,
        conversation_id: &str,
        through_message_id: &str,
    ) -> StoreResult<ForkFiles> {
        let messages = self.list_messages(conversation_id)?;
        let prefix = fork_prefix(&messages, through_message_id)?;
        let copied: HashSet<&str> = prefix.iter().map(|message| message.id.as_str()).collect();
        let mut out = ForkFiles::default();
        for message in prefix {
            let mut st = self
                .conn
                .prepare("SELECT path FROM attachments WHERE message_id = ?1 ORDER BY rowid")?;
            let rows = st.query_map([&message.id], |r| r.get::<_, String>(0))?;
            for p in rows {
                let p = p?;
                if !out.attachments.contains(&p) {
                    out.attachments.push(p);
                }
            }
        }
        let mut st = self.conn.prepare(
            "SELECT message_id, path FROM generated_assets
             WHERE conversation_id = ?1 AND message_id IS NOT NULL ORDER BY rowid",
        )?;
        let rows = st.query_map([conversation_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (mid, p) = row?;
            if copied.contains(mid.as_str()) && !out.assets.contains(&p) {
                out.assets.push(p);
            }
        }
        Ok(out)
    }

    /// A new conversation with copies of the messages of `conversation_id`
    /// up to and including `through_message_id`, in the same order, with
    /// their details, attachments, generated files, team, "só local" flag,
    /// project folder and the compactions that only cover copied messages.
    /// The original is not touched. The changes made in the project are not
    /// copied: their "Desfazer" belongs to the original's answers.
    /// `copy_file` copies each file; `None` shares it. The branch gets the
    /// id `new_conversation_id` (a fresh uuid from the caller, who may have
    /// copied files into its folder already).
    /// Request cards still waiting in the original become history only.
    pub fn fork_conversation(
        &self,
        conversation_id: &str,
        through_message_id: &str,
        new_conversation_id: &str,
        title: &str,
        copy_file: &mut dyn FnMut(ForkFile<'_>) -> Option<String>,
    ) -> StoreResult<Conversation> {
        self.get_conversation(conversation_id)?;
        let messages = self.list_messages(conversation_id)?;
        let copied = fork_prefix(&messages, through_message_id)?;
        let team = self.team(conversation_id)?;
        let compactions = self.list_compactions(conversation_id)?;

        let tx = self.conn.unchecked_transaction()?;
        let stamp = Utc::now().to_rfc3339();
        let new = Conversation {
            id: new_conversation_id.to_string(),
            title: title.to_string(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            parent_id: Some(conversation_id.to_string()),
        };
        tx.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at, parent_id) VALUES (?1, ?2, ?3, ?3, ?4)",
            params![new.id, new.title, stamp, new.parent_id],
        )?;
        for (i, m) in team.iter().enumerate() {
            tx.execute(
                "INSERT INTO conversation_team (conversation_id, alias, model, role, position)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![new.id, m.alias, m.model, m.role, i as i64],
            )?;
        }
        // "Só local" and the project folder live in the same row.
        tx.execute(
            "INSERT INTO conversation_flags (conversation_id, local_only, project_folder)
             SELECT ?1, local_only, project_folder FROM conversation_flags
             WHERE conversation_id = ?2",
            params![new.id, conversation_id],
        )?;

        let mut ids: HashMap<String, String> = HashMap::new();
        for m in copied {
            ids.insert(m.id.clone(), new_id());
        }
        // Generated files first: the copied cards point at the new ids.
        let mut asset_ids: HashMap<String, String> = HashMap::new();
        let mut asset_rows = Vec::new();
        {
            let mut st = tx.prepare(
                "SELECT id, message_id, kind, path, created_at FROM generated_assets
                 WHERE conversation_id = ?1 AND message_id IS NOT NULL ORDER BY rowid",
            )?;
            let rows = st.query_map([conversation_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?;
            for row in rows {
                let row = row?;
                if ids.contains_key(&row.1) {
                    asset_rows.push(row);
                }
            }
        }
        for m in copied {
            let new_mid = &ids[&m.id];
            // A copy never shows a live spinner.
            let status = if m.status == MessageStatus::Streaming {
                MessageStatus::Cancelled
            } else {
                m.status
            };
            tx.execute(
                "INSERT INTO messages (id, conversation_id, role, content, status, created_at, meta)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
                params![
                    new_mid,
                    new.id,
                    m.role.as_str(),
                    m.content,
                    status.as_str(),
                    m.created_at.to_rfc3339()
                ],
            )?;
            if let Some(e) = &m.execution {
                tx.execute(
                    "INSERT INTO executions (id, message_id, plan, model, runtime, locality, prompt_tokens,
                        completion_tokens, latency_ms, first_token_ms, error, created_at, cost_usd)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![
                        new_id(),
                        new_mid,
                        serde_json::to_string(&e.plan)?,
                        e.model,
                        e.runtime,
                        e.locality,
                        e.prompt_tokens,
                        e.completion_tokens,
                        e.latency_ms,
                        e.first_token_ms,
                        e.error,
                        e.created_at.to_rfc3339(),
                        e.cost_usd
                    ],
                )?;
            }
            let files: Vec<(String, String, Option<String>, Option<i64>)> = {
                let mut st = tx.prepare(
                    "SELECT kind, path, mime, size FROM attachments WHERE message_id = ?1 ORDER BY rowid",
                )?;
                let rows = st.query_map([&m.id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?;
                rows.collect::<Result<_, _>>()?
            };
            for (kind, path, mime, size) in files {
                let path = copy_file(ForkFile::Attachment { path: &path }).unwrap_or(path);
                tx.execute(
                    "INSERT INTO attachments (id, message_id, kind, path, mime, size, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![new_id(), new_mid, kind, path, mime, size, stamp],
                )?;
            }
        }
        for (old_id, mid, kind, path, created_at) in asset_rows {
            let path = copy_file(ForkFile::Asset {
                path: &path,
                conversation_id: &new.id,
            })
            .unwrap_or(path);
            let id = new_id();
            tx.execute(
                "INSERT INTO generated_assets (id, conversation_id, message_id, kind, path, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, new.id, ids[&mid], kind, path, created_at],
            )?;
            asset_ids.insert(old_id, id);
        }
        for m in copied {
            if let Some(mut meta) = m.meta.clone() {
                remap_asset_ids(&mut meta, &asset_ids);
                detach_waiting_request(&mut meta);
                tx.execute(
                    "UPDATE messages SET meta = ?2 WHERE id = ?1",
                    params![ids[&m.id], serde_json::to_string(&meta)?],
                )?;
            }
        }
        // Summaries of copied messages keep the branch's prompt as short as
        // the original's. Their "Contexto compactado" line moves along.
        let copied_ids: HashSet<&str> = copied.iter().map(|m| m.id.as_str()).collect();
        for c in compactions
            .iter()
            .filter(|c| copied_ids.contains(c.through_message_id.as_str()))
        {
            let notice = c.notice_message_id.as_ref().and_then(|n| ids.get(n));
            tx.execute(
                "INSERT INTO context_compactions (id, conversation_id, member, model, through_message_id,
                    message_count, summary, tokens_before, tokens_after, automatic, notice_message_id,
                    created_at, undone_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    new_id(),
                    new.id,
                    c.member,
                    c.model,
                    ids[&c.through_message_id],
                    c.message_count,
                    c.summary,
                    c.tokens_before,
                    c.tokens_after,
                    c.automatic,
                    notice,
                    c.created_at.to_rfc3339(),
                    c.undone_at.map(|t| t.to_rfc3339())
                ],
            )?;
        }
        tx.commit()?;
        self.get_conversation(&new.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Execution, PendingStatus, TeamMember, MAIN_MEMBER};

    fn add(s: &Store, c: &str, role: Role, text: &str) -> crate::Message {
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

    #[test]
    fn delete_after_keeps_the_anchor_and_everything_before() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let other = s.create_conversation("o").unwrap();
        add(&s, &c.id, Role::User, "1");
        add(&s, &c.id, Role::Assistant, "2");
        let u = add(&s, &c.id, Role::User, "3");
        let a = add(&s, &c.id, Role::Assistant, "4");
        let n = add(&s, &c.id, Role::Notice, "5");
        add(&s, &other.id, Role::User, "x");
        s.add_attachment(&a.id, "image", "/d/attachments/a/x.png", None, 1)
            .unwrap();
        s.add_attachment(&u.id, "pdf", "/d/attachments/u/y.pdf", None, 1)
            .unwrap();
        s.add_asset(&c.id, Some(&a.id), "image", "/d/assets/c/a.png")
            .unwrap();
        s.add_asset(&c.id, None, "export.markdown", "/tmp/e.md")
            .unwrap();
        s.record_execution(&Execution {
            id: "e".into(),
            message_id: a.id.clone(),
            plan: serde_json::json!({}),
            model: Some("m".into()),
            runtime: None,
            locality: "LOCAL".into(),
            prompt_tokens: None,
            completion_tokens: None,
            latency_ms: None,
            first_token_ms: None,
            error: None,
            created_at: Utc::now(),
            cost_usd: None,
        })
        .unwrap();
        let p = s.add_pending(&c.id, &u.id, "VISION", "3").unwrap();
        s.set_pending_notice(&p.id, &n.id).unwrap();
        s.add_compaction(&c.id, MAIN_MEMBER, None, &a.id, 4, "r", 10, 2, false)
            .unwrap();
        let kept = s
            .add_compaction(&c.id, MAIN_MEMBER, None, &u.id, 3, "r0", 9, 2, false)
            .unwrap();
        s.set_compaction_notice(&kept.id, &n.id).unwrap();

        let removed = s.delete_messages_after(&c.id, &u.id).unwrap();
        assert_eq!(contents(&s, &c.id), vec!["1", "2", "3"]);
        assert_eq!(removed.attachments, vec!["/d/attachments/a/x.png"]);
        assert_eq!(removed.assets, vec!["/d/assets/c/a.png"]);
        // The anchor keeps its files; exports and other conversations stay.
        assert_eq!(s.list_attachments(&u.id).unwrap().len(), 1);
        assert_eq!(s.list_assets(Some(&c.id)).unwrap().len(), 1);
        assert_eq!(contents(&s, &other.id), vec!["x"]);
        // The waiting request of the redone turn and summaries of gone
        // messages (or whose line is gone) are dropped.
        assert_eq!(s.pending_count_for_message(&u.id).unwrap(), 0);
        assert!(s.list_compactions(&c.id).unwrap().is_empty());
        // Deleting after the last message is a no-op.
        let none = s.delete_messages_after(&c.id, &u.id).unwrap();
        assert_eq!(none, RemovedFiles::default());
        assert!(matches!(
            s.delete_messages_after(&c.id, "nada"),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn delete_after_follows_display_order_not_insert_time() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let a = add(&s, &c.id, Role::User, "a");
        let b = add(&s, &c.id, Role::Assistant, "b");
        add(&s, &c.id, Role::User, "c");
        // Same timestamp for all: insertion order (rowid) decides.
        s.conn
            .execute(
                "UPDATE messages SET created_at = ?2 WHERE conversation_id = ?1",
                params![c.id, "2026-01-01T00:00:00+00:00"],
            )
            .unwrap();
        s.delete_messages_after(&c.id, &b.id).unwrap();
        assert_eq!(contents(&s, &c.id), vec!["a", "b"]);
        s.delete_messages_after(&c.id, &a.id).unwrap();
        assert_eq!(contents(&s, &c.id), vec!["a"]);
    }

    #[test]
    fn a_running_request_is_not_dropped() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let u = add(&s, &c.id, Role::User, "a");
        let p = s.add_pending(&c.id, &u.id, "VISION", "a").unwrap();
        s.set_pending_status(&p.id, PendingStatus::Running).unwrap();
        s.delete_messages_after(&c.id, &u.id).unwrap();
        assert_eq!(s.pending_count_for_message(&u.id).unwrap(), 1);
    }

    #[test]
    fn edit_changes_only_user_messages() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let u = add(&s, &c.id, Role::User, "antes");
        let a = add(&s, &c.id, Role::Assistant, "resposta");
        let m = s.edit_user_message(&c.id, &u.id, "depois").unwrap();
        assert_eq!(m.content, "depois");
        assert_eq!(m.id, u.id);
        assert!(matches!(
            s.edit_user_message(&c.id, &a.id, "x"),
            Err(StoreError::Invalid(_))
        ));
        let other = s.create_conversation("o").unwrap();
        assert!(matches!(
            s.edit_user_message(&other.id, &u.id, "x"),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn fork_copies_up_to_the_message_and_leaves_the_original() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("Viagem").unwrap();
        let u1 = add(&s, &c.id, Role::User, "1");
        let a1 = s
            .add_message_with_meta(&c.id, Role::Assistant, "2", MessageStatus::Complete, None)
            .unwrap();
        add(&s, &c.id, Role::User, "3");
        add(&s, &c.id, Role::Assistant, "4");
        s.add_attachment(
            &u1.id,
            "pdf",
            "/d/attachments/u/y.pdf",
            Some("application/pdf"),
            7,
        )
        .unwrap();
        let asset = s
            .add_asset(&c.id, Some(&a1.id), "image", "/d/assets/c/a.png")
            .unwrap();
        s.set_message_meta(
            &a1.id,
            &serde_json::json!({"type": "image", "status": "done", "assetId": asset.id, "steps": [{"images": [asset.id]}]}),
        )
        .unwrap();
        s.record_execution(&Execution {
            id: "e".into(),
            message_id: a1.id.clone(),
            plan: serde_json::json!({"intent": "image"}),
            model: Some("sd".into()),
            runtime: Some("sdCpp".into()),
            locality: "LOCAL".into(),
            prompt_tokens: None,
            completion_tokens: None,
            latency_ms: Some(5),
            first_token_ms: None,
            error: None,
            created_at: Utc::now(),
            cost_usd: None,
        })
        .unwrap();
        let team = vec![TeamMember {
            alias: "qwen".into(),
            model: "llamacpp:qwen/q4".into(),
            role: "member".into(),
        }];
        s.set_team(&c.id, &team).unwrap();
        s.set_local_only(&c.id, true).unwrap();
        s.add_compaction(&c.id, MAIN_MEMBER, None, &u1.id, 1, "r", 10, 2, false)
            .unwrap();

        let mut seen = Vec::new();
        let f = s
            .fork_conversation(&c.id, &a1.id, &new_id(), "Viagem (ramo)", &mut |file| {
                seen.push(format!("{file:?}"));
                match file {
                    ForkFile::Attachment { path } => Some(format!("{path}.copia")),
                    ForkFile::Asset { .. } => None,
                }
            })
            .unwrap();
        assert_ne!(f.id, c.id);
        assert_eq!(f.parent_id.as_deref(), Some(c.id.as_str()));
        assert_eq!(s.get_conversation(&f.id).unwrap().parent_id, f.parent_id);
        assert_eq!(f.title, "Viagem (ramo)");
        assert_eq!(seen.len(), 2);
        assert_eq!(contents(&s, &f.id), vec!["1", "2"]);
        assert_eq!(contents(&s, &c.id), vec!["1", "2", "3", "4"]);

        let msgs = s.list_messages(&f.id).unwrap();
        assert!(msgs.iter().all(|m| m.id != u1.id && m.id != a1.id));
        assert_eq!(msgs[0].role, Role::User);
        let files = s.list_attachments(&msgs[0].id).unwrap();
        assert_eq!(files[0].1, "/d/attachments/u/y.pdf.copia");
        let e = msgs[1].execution.as_ref().unwrap();
        assert_eq!(e.model.as_deref(), Some("sd"));
        assert_eq!(e.message_id, msgs[1].id);
        // The card points at the branch's own asset row.
        let meta = msgs[1].meta.as_ref().unwrap();
        let new_asset = meta["assetId"].as_str().unwrap();
        assert_ne!(new_asset, asset.id);
        assert_eq!(meta["steps"][0]["images"][0], new_asset);
        let got = s.get_asset(new_asset).unwrap();
        assert_eq!(got.conversation_id, f.id);
        assert_eq!(got.message_id.as_deref(), Some(msgs[1].id.as_str()));
        assert_eq!(s.team(&f.id).unwrap(), team);
        assert!(s.local_only(&f.id).unwrap());
        let comp = s.active_compaction(&f.id, MAIN_MEMBER).unwrap().unwrap();
        assert_eq!(comp.through_message_id, msgs[0].id);

        // Deleting the original leaves the branch whole.
        s.delete_conversation(&c.id).unwrap();
        assert!(s.get_conversation(&f.id).unwrap().parent_id.is_none());
        assert_eq!(contents(&s, &f.id), vec!["1", "2"]);
        assert!(s.get_asset(new_asset).is_ok());
        assert!(matches!(
            s.fork_conversation(&f.id, "nada", &new_id(), "x", &mut |_| None),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn a_branch_keeps_the_project_folder() {
        let s = Store::open_in_memory().unwrap();
        for local_only in [false, true] {
            let c = s.create_conversation("código").unwrap();
            let m = add(&s, &c.id, Role::User, "1");
            s.set_project_folder(&c.id, Some("G:/projeto")).unwrap();
            if local_only {
                s.set_local_only(&c.id, true).unwrap();
            }
            let f = s
                .fork_conversation(&c.id, &m.id, &new_id(), "ramo", &mut |_| None)
                .unwrap();
            assert_eq!(
                s.project_folder(&f.id).unwrap().as_deref(),
                Some("G:/projeto")
            );
            assert_eq!(s.local_only(&f.id).unwrap(), local_only);
            // Each conversation keeps its own folder from here on.
            s.set_project_folder(&f.id, Some("G:/outro")).unwrap();
            assert_eq!(
                s.project_folder(&c.id).unwrap().as_deref(),
                Some("G:/projeto")
            );
        }
        let plain = s.create_conversation("sem projeto").unwrap();
        let m = add(&s, &plain.id, Role::User, "1");
        let f = s
            .fork_conversation(&plain.id, &m.id, &new_id(), "ramo", &mut |_| None)
            .unwrap();
        assert_eq!(s.project_folder(&f.id).unwrap(), None);
        assert!(!s.local_only(&f.id).unwrap());
    }

    #[test]
    fn a_shared_file_is_not_reported_while_a_branch_uses_it() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let u = add(&s, &c.id, Role::User, "1");
        let a = add(&s, &c.id, Role::User, "2");
        s.add_attachment(&a.id, "pdf", "/d/attachments/a/x.pdf", None, 1)
            .unwrap();
        s.fork_conversation(&c.id, &a.id, &new_id(), "ramo", &mut |_| None)
            .unwrap();
        s.add_asset(&c.id, Some(&a.id), "image", "/d/assets/c/a.png")
            .unwrap();
        s.fork_conversation(&c.id, &a.id, &new_id(), "ramo 2", &mut |_| None)
            .unwrap();
        // Deleting the original would not take the shared files either.
        assert!(s.conversation_attachment_paths(&c.id).unwrap().is_empty());
        assert!(s.conversation_asset_paths(&c.id).unwrap().is_empty());
        let removed = s.delete_messages_after(&c.id, &u.id).unwrap();
        assert!(removed.attachments.is_empty(), "the branch still uses it");
    }

    #[test]
    fn fork_uses_saved_history_while_the_next_reply_is_streaming() {
        let store = Store::open_in_memory().unwrap();
        let main = store.create_conversation("Principal").unwrap();
        let anchor = store
            .add_message(&main.id, Role::User, "pedido", MessageStatus::Complete)
            .unwrap();
        let live = store
            .add_message(
                &main.id,
                Role::Assistant,
                "parcial",
                MessageStatus::Streaming,
            )
            .unwrap();
        store.fork_files(&main.id, &anchor.id).unwrap();
        let branch = store
            .fork_conversation(&main.id, &anchor.id, &new_id(), "Ramo", &mut |_| None)
            .unwrap();
        assert_eq!(contents(&store, &branch.id), vec!["pedido"]);
        assert!(matches!(
            store.fork_files(&main.id, &live.id),
            Err(StoreError::Invalid(_))
        ));
        assert_eq!(
            store.get_message(&main.id, &live.id).unwrap().status,
            MessageStatus::Streaming
        );
    }

    #[test]
    fn fork_files_lists_what_the_branch_copies() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let u = add(&s, &c.id, Role::User, "1");
        let a = add(&s, &c.id, Role::Assistant, "2");
        let later = add(&s, &c.id, Role::Assistant, "3");
        s.add_attachment(&u.id, "pdf", "/d/attachments/u/y.pdf", None, 1)
            .unwrap();
        s.add_asset(&c.id, Some(&a.id), "image", "/d/assets/c/a.png")
            .unwrap();
        s.add_asset(&c.id, Some(&later.id), "image", "/d/assets/c/b.png")
            .unwrap();
        s.add_asset(&c.id, None, "export.markdown", "/tmp/e.md")
            .unwrap();
        let files = s.fork_files(&c.id, &a.id).unwrap();
        assert_eq!(files.attachments, vec!["/d/attachments/u/y.pdf"]);
        assert_eq!(files.assets, vec!["/d/assets/c/a.png"]);
        assert!(matches!(
            s.fork_files(&c.id, "nada"),
            Err(StoreError::NotFound(_))
        ));
        // The branch takes the id it was given.
        let id = new_id();
        let f = s
            .fork_conversation(&c.id, &a.id, &id, "ramo", &mut |_| None)
            .unwrap();
        assert_eq!(f.id, id);
        assert!(s
            .fork_conversation(&c.id, &a.id, &id, "ramo", &mut |_| None)
            .is_err());
    }

    #[test]
    fn a_waiting_request_card_is_only_history_in_a_branch() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let u = add(&s, &c.id, Role::User, "1");
        let p = s.add_pending(&c.id, &u.id, "VISION", "1").unwrap();
        let split = serde_json::json!({"type": "memorySplit", "pendingId": p.id, "model": "m", "status": "waiting"});
        let install =
            serde_json::json!({"type": "installRequired", "pendingId": p.id, "status": "waiting"});
        let done =
            serde_json::json!({"type": "memorySplit", "pendingId": p.id, "status": "resumed"});
        let delegate = serde_json::json!({"type": "delegateLocal", "pendingId": p.id, "status": "downloading"});
        let media = serde_json::json!({"type": "confirmMedia", "pendingId": p.id, "status": "waiting", "kind": "video", "prompt": "um gato"});
        let mut last = u.id.clone();
        for meta in [&split, &install, &done, &delegate, &media] {
            let m = s
                .add_message_with_meta(
                    &c.id,
                    Role::Notice,
                    "?",
                    MessageStatus::Complete,
                    Some(meta.clone()),
                )
                .unwrap();
            last = m.id;
        }
        let f = s
            .fork_conversation(&c.id, &last, &new_id(), "ramo", &mut |_| None)
            .unwrap();
        let metas: Vec<serde_json::Value> = s
            .list_messages(&f.id)
            .unwrap()
            .into_iter()
            .filter_map(|m| m.meta)
            .collect();
        assert_eq!(metas[0]["status"], "branched");
        assert_eq!(metas[0]["pendingId"], "");
        assert_eq!(metas[1]["status"], "branched");
        assert_eq!(metas[1]["pendingId"], "");
        // A card already answered keeps what happened.
        assert_eq!(metas[2]["status"], "resumed");
        assert_eq!(metas[3]["status"], "branched");
        assert_eq!(metas[3]["pendingId"], "");
        // "Quer que eu gere…?" would generate in the original conversation.
        assert_eq!(metas[4]["status"], "branched");
        assert_eq!(metas[4]["pendingId"], "");
        // The original still waits.
        let orig = s.list_messages(&c.id).unwrap();
        assert_eq!(orig[1].meta.as_ref().unwrap()["status"], "waiting");
        assert_eq!(s.pending_count_for_message(&u.id).unwrap(), 1);
    }
}
