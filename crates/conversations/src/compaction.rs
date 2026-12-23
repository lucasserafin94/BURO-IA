//! Context compactions: the old messages of a conversation summarized for
//! the prompt. The messages are never deleted; undoing a compaction only
//! marks it undone, and the one before it (if any) applies again.
//!
//! A cutoff ("Começar do zero aqui", after switching models) is a
//! compaction with no summary: the messages up to it stop reaching the
//! model, and nothing stands in for them.
//!
//! Each model of a conversation has its own window, so a compaction belongs
//! to a `member`: today one model per conversation ([`MAIN_MEMBER`]); with a
//! team of models (Guru), one per model.

use super::{new_id, now, ts, Store, StoreError, StoreResult};
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

/// The conversation's own model.
pub const MAIN_MEMBER: &str = "main";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Compaction {
    pub id: String,
    pub conversation_id: String,
    pub member: String,
    /// Model that wrote the summary.
    pub model: Option<String>,
    /// Last message summarized (inclusive); later messages go whole.
    pub through_message_id: String,
    /// Messages covered, counting those of earlier compactions it folds in.
    pub message_count: u32,
    /// Empty for a cutoff.
    pub summary: String,
    /// A cutoff: the earlier messages are left out with no summary.
    #[serde(default)]
    pub cutoff: bool,
    /// Estimated prompt tokens of the covered messages, before and after.
    pub tokens_before: u32,
    pub tokens_after: u32,
    pub automatic: bool,
    /// The "Contexto compactado" line in the conversation.
    pub notice_message_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub undone_at: Option<DateTime<Utc>>,
}

const COLUMNS: &str =
    "id, conversation_id, member, model, through_message_id, message_count, summary,
     tokens_before, tokens_after, automatic, notice_message_id, created_at, undone_at";

fn row(r: &Row<'_>) -> rusqlite::Result<Compaction> {
    Ok(Compaction {
        id: r.get(0)?,
        conversation_id: r.get(1)?,
        member: r.get(2)?,
        model: r.get(3)?,
        through_message_id: r.get(4)?,
        message_count: r.get(5)?,
        cutoff: r.get::<_, String>(6)?.trim().is_empty(),
        summary: r.get(6)?,
        tokens_before: r.get(7)?,
        tokens_after: r.get(8)?,
        automatic: r.get(9)?,
        notice_message_id: r.get(10)?,
        created_at: ts(r.get(11)?),
        undone_at: r.get::<_, Option<String>>(12)?.map(ts),
    })
}

impl Store {
    /// Stores a new compaction; it replaces the member's active one.
    #[allow(clippy::too_many_arguments)]
    pub fn add_compaction(
        &self,
        conversation_id: &str,
        member: &str,
        model: Option<&str>,
        through_message_id: &str,
        message_count: u32,
        summary: &str,
        tokens_before: u32,
        tokens_after: u32,
        automatic: bool,
    ) -> StoreResult<Compaction> {
        if summary.trim().is_empty() {
            return Err(StoreError::Invalid("empty summary".into()));
        }
        let id = new_id();
        self.conn.execute(
            &format!(
                "INSERT INTO context_compactions ({COLUMNS}) VALUES
                 (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, ?11, NULL)"
            ),
            params![
                id,
                conversation_id,
                member,
                model,
                through_message_id,
                message_count,
                summary,
                tokens_before,
                tokens_after,
                automatic,
                now()
            ],
        )?;
        self.get_compaction(&id)
    }

    /// Stores a cutoff: the messages up to `through_message_id` stop
    /// reaching the model, with no summary. It replaces the member's active
    /// compaction and is undone like one.
    pub fn add_cutoff(
        &self,
        conversation_id: &str,
        member: &str,
        model: Option<&str>,
        through_message_id: &str,
        message_count: u32,
        tokens_before: u32,
    ) -> StoreResult<Compaction> {
        let id = new_id();
        self.conn.execute(
            &format!(
                "INSERT INTO context_compactions ({COLUMNS}) VALUES
                 (?1, ?2, ?3, ?4, ?5, ?6, '', ?7, 0, 0, NULL, ?8, NULL)"
            ),
            params![
                id,
                conversation_id,
                member,
                model,
                through_message_id,
                message_count,
                tokens_before,
                now()
            ],
        )?;
        self.get_compaction(&id)
    }

    /// Puts back a compaction read before, as it was.
    pub(crate) fn put_compaction(&self, c: &Compaction) -> StoreResult<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO context_compactions ({COLUMNS}) VALUES
                 (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
            ),
            params![
                c.id,
                c.conversation_id,
                c.member,
                c.model,
                c.through_message_id,
                c.message_count,
                c.summary,
                c.tokens_before,
                c.tokens_after,
                c.automatic,
                c.notice_message_id,
                c.created_at.to_rfc3339(),
                c.undone_at.map(|t| t.to_rfc3339())
            ],
        )?;
        Ok(())
    }

    pub fn get_compaction(&self, id: &str) -> StoreResult<Compaction> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM context_compactions WHERE id = ?1"),
                [id],
                row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("compaction {id}")))
    }

    pub fn set_compaction_notice(&self, id: &str, notice_message_id: &str) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE context_compactions SET notice_message_id = ?2 WHERE id = ?1",
            params![id, notice_message_id],
        )?;
        Ok(())
    }

    /// Every compaction of a conversation, oldest first (undone included).
    pub fn list_compactions(&self, conversation_id: &str) -> StoreResult<Vec<Compaction>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM context_compactions WHERE conversation_id = ?1
             ORDER BY created_at ASC, rowid ASC"
        ))?;
        let rows = st.query_map([conversation_id], row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The compaction the member's prompt uses now: the newest not undone.
    pub fn active_compaction(
        &self,
        conversation_id: &str,
        member: &str,
    ) -> StoreResult<Option<Compaction>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM context_compactions
                     WHERE conversation_id = ?1 AND member = ?2 AND undone_at IS NULL
                     ORDER BY created_at DESC, rowid DESC LIMIT 1"
                ),
                params![conversation_id, member],
                row,
            )
            .optional()?)
    }

    /// Marks a compaction undone. Returns it as it is now.
    pub fn undo_compaction(&self, conversation_id: &str, id: &str) -> StoreResult<Compaction> {
        let n = self.conn.execute(
            "UPDATE context_compactions SET undone_at = ?3
             WHERE id = ?1 AND conversation_id = ?2 AND undone_at IS NULL",
            params![id, conversation_id, now()],
        )?;
        let c = self.get_compaction(id)?;
        if c.conversation_id != conversation_id {
            return Err(StoreError::NotFound(format!("compaction {id}")));
        }
        if n == 0 && c.undone_at.is_none() {
            return Err(StoreError::Invalid("compaction not undone".into()));
        }
        Ok(c)
    }

    /// Marks several compactions undone together, at the same instant (a
    /// cutoff and the automatic summaries written after it): all or none.
    /// Returns them as they are now, in the order given.
    pub fn undo_compactions(
        &self,
        conversation_id: &str,
        ids: &[&str],
    ) -> StoreResult<Vec<Compaction>> {
        let at = now();
        let tx = self.conn.unchecked_transaction()?;
        for id in ids {
            let n = tx.execute(
                "UPDATE context_compactions SET undone_at = ?3
                 WHERE id = ?1 AND conversation_id = ?2 AND undone_at IS NULL",
                params![id, conversation_id, at],
            )?;
            if n == 0 {
                return Err(StoreError::Invalid(format!("compaction {id} not undone")));
            }
        }
        tx.commit()?;
        ids.iter().map(|id| self.get_compaction(id)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MessageStatus, Role};

    #[test]
    fn several_compactions_are_undone_together_or_not_at_all() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let other = s.create_conversation("o").unwrap();
        let m1 = s
            .add_message(&c.id, Role::User, "a", MessageStatus::Complete)
            .unwrap();
        let m2 = s
            .add_message(&c.id, Role::User, "b", MessageStatus::Complete)
            .unwrap();
        let cut = s
            .add_cutoff(&c.id, MAIN_MEMBER, Some("m"), &m1.id, 1, 10)
            .unwrap();
        let sum = s
            .add_compaction(&c.id, MAIN_MEMBER, Some("m"), &m2.id, 1, "r", 10, 2, true)
            .unwrap();
        // Another conversation's id: nothing changes.
        assert!(s
            .undo_compactions(&other.id, &[cut.id.as_str(), sum.id.as_str()])
            .is_err());
        assert!(s.active_compaction(&c.id, MAIN_MEMBER).unwrap().is_some());
        let done = s
            .undo_compactions(&c.id, &[cut.id.as_str(), sum.id.as_str()])
            .unwrap();
        assert!(done[0].undone_at.is_some());
        assert_eq!(done[0].undone_at, done[1].undone_at);
        assert!(s.active_compaction(&c.id, MAIN_MEMBER).unwrap().is_none());
    }

    #[test]
    fn compactions_stack_and_undo_brings_back_the_previous_one() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let other = s.create_conversation("o").unwrap();
        let m1 = s
            .add_message(&c.id, Role::User, "a", MessageStatus::Complete)
            .unwrap();
        let m2 = s
            .add_message(&c.id, Role::User, "b", MessageStatus::Complete)
            .unwrap();
        assert!(s.active_compaction(&c.id, MAIN_MEMBER).unwrap().is_none());
        assert!(s
            .add_compaction(&c.id, MAIN_MEMBER, None, &m1.id, 1, "  ", 10, 2, false)
            .is_err());
        let first = s
            .add_compaction(&c.id, MAIN_MEMBER, Some("m"), &m1.id, 1, "r1", 10, 2, true)
            .unwrap();
        let second = s
            .add_compaction(&c.id, MAIN_MEMBER, Some("m"), &m2.id, 2, "r2", 20, 3, false)
            .unwrap();
        assert!(first.automatic && !second.automatic);
        assert_eq!(
            s.active_compaction(&c.id, MAIN_MEMBER).unwrap().unwrap().id,
            second.id
        );
        // Another member and another conversation are separate.
        assert!(s.active_compaction(&c.id, "other").unwrap().is_none());
        assert!(s.undo_compaction(&other.id, &second.id).is_err());

        s.set_compaction_notice(&second.id, &m2.id).unwrap();
        let undone = s.undo_compaction(&c.id, &second.id).unwrap();
        assert!(undone.undone_at.is_some());
        assert_eq!(undone.notice_message_id.as_deref(), Some(m2.id.as_str()));
        assert_eq!(
            s.active_compaction(&c.id, MAIN_MEMBER).unwrap().unwrap().id,
            first.id
        );
        // Undoing twice is harmless; the messages were never touched.
        assert!(s.undo_compaction(&c.id, &second.id).is_ok());
        assert_eq!(s.list_messages(&c.id).unwrap().len(), 2);
        assert_eq!(s.list_compactions(&c.id).unwrap().len(), 2);

        s.delete_conversation(&c.id).unwrap();
        assert!(s.list_compactions(&c.id).unwrap().is_empty());
    }

    #[test]
    fn a_cutoff_has_no_summary_and_is_undone_like_a_compaction() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let m1 = s
            .add_message(&c.id, Role::User, "a", MessageStatus::Complete)
            .unwrap();
        let summary = s
            .add_compaction(&c.id, MAIN_MEMBER, Some("m"), &m1.id, 1, "r1", 10, 2, false)
            .unwrap();
        assert!(!summary.cutoff);
        let cut = s
            .add_cutoff(&c.id, MAIN_MEMBER, Some("novo"), &m1.id, 1, 10)
            .unwrap();
        assert!(cut.cutoff && cut.summary.is_empty() && cut.tokens_after == 0);
        assert_eq!(cut.model.as_deref(), Some("novo"));
        assert_eq!(
            s.active_compaction(&c.id, MAIN_MEMBER).unwrap().unwrap().id,
            cut.id
        );
        s.undo_compaction(&c.id, &cut.id).unwrap();
        assert_eq!(
            s.active_compaction(&c.id, MAIN_MEMBER).unwrap().unwrap().id,
            summary.id
        );
        assert_eq!(s.list_messages(&c.id).unwrap().len(), 1);
    }
}
