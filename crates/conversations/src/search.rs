//! Search in the titles and in the text of the messages, without accents or
//! case: "acao" finds "AÇÃO". Every word of the request must be there; each
//! one can be the start of a word of the text.
//!
//! Triggers keep the two FTS5 tables right (migration 12): a message is there
//! once its text is final, and only while it is in the conversation, so
//! another version of an answer is not found.

use super::{Conversation, Role, Store, StoreResult};
use serde::Serialize;
use std::collections::HashMap;

/// Words of a request that count: a page pasted in the box is no search.
const MAX_WORDS: usize = 16;
/// Messages shown per conversation, the newest ones.
const HITS_PER_CONVERSATION: u32 = 3;
/// Messages shown in all.
const MAX_HITS: u32 = 300;

/// A piece of the text around a match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnippetPart {
    pub text: String,
    /// This piece is what was searched for.
    pub hit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageHit {
    pub message_id: String,
    pub role: Role,
    pub snippet: Vec<SnippetPart>,
}

/// A conversation found by its title, by its messages (newest first) or both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub conversation: Conversation,
    pub messages: Vec<MessageHit>,
}

/// The request in the language of FTS5. Each word goes between quotes, so no
/// character of it is an operator. `None`: there is no word in it.
fn fts_query(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .take(MAX_WORDS)
        .map(|w| format!("\"{}\"*", w.replace('"', "\"\"")))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// Cuts at the marks [`Store::search`] asks for: `\u{2}` before a match and
/// `\u{3}` after it.
fn snippet_parts(marked: &str) -> Vec<SnippetPart> {
    marked
        .split(['\u{2}', '\u{3}'])
        .enumerate()
        .filter(|(_, text)| !text.is_empty())
        .map(|(i, text)| SnippetPart {
            text: text.to_string(),
            hit: i % 2 == 1,
        })
        .collect()
}

impl Store {
    /// The conversations whose title or messages have what was asked, the
    /// latest used first. Nothing asked: all of them.
    pub fn search_conversations(&self, text: &str) -> StoreResult<Vec<Conversation>> {
        if text.trim().is_empty() {
            return self.list_conversations();
        }
        let Some(query) = fts_query(text) else {
            return Ok(Vec::new());
        };
        let mut st = self.conn.prepare(
            "SELECT id, title, created_at, updated_at, parent_id FROM conversations
             WHERE rowid IN (SELECT rowid FROM title_search WHERE title_search MATCH ?1)
                OR id IN (SELECT m.conversation_id
                          FROM message_search JOIN messages m ON m.rowid = message_search.rowid
                          WHERE message_search MATCH ?1)
             ORDER BY updated_at DESC",
        )?;
        let rows = st.query_map([query], Self::row_conversation)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// [`Store::search_conversations`], with the messages that match.
    pub fn search(&self, text: &str) -> StoreResult<Vec<SearchHit>> {
        let Some(query) = fts_query(text) else {
            return Ok(Vec::new());
        };
        let mut messages: HashMap<String, Vec<MessageHit>> = HashMap::new();
        {
            // The snippet is only written for the rows that are shown. "+":
            // one search filtered by the list, not one search per row of it.
            let mut st = self.conn.prepare(
                "SELECT m.conversation_id, m.id, m.role,
                        snippet(message_search, 0, char(2), char(3), '…', 14)
                 FROM message_search JOIN messages m ON m.rowid = message_search.rowid
                 WHERE message_search MATCH ?1 AND +message_search.rowid IN (
                     SELECT hit FROM (
                         SELECT message_search.rowid AS hit,
                                row_number() OVER (PARTITION BY m.conversation_id
                                                   ORDER BY message_search.rowid DESC) AS nth
                         FROM message_search JOIN messages m ON m.rowid = message_search.rowid
                         WHERE message_search MATCH ?1)
                     WHERE nth <= ?2)
                 ORDER BY message_search.rowid DESC LIMIT ?3",
            )?;
            let rows = st.query_map(
                rusqlite::params![query, HITS_PER_CONVERSATION, MAX_HITS],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        MessageHit {
                            message_id: r.get(1)?,
                            role: Role::parse(&r.get::<_, String>(2)?),
                            snippet: snippet_parts(&r.get::<_, String>(3)?),
                        },
                    ))
                },
            )?;
            for row in rows {
                let (conversation, hit) = row?;
                messages.entry(conversation).or_default().push(hit);
            }
        }
        Ok(self
            .search_conversations(text)?
            .into_iter()
            .map(|conversation| SearchHit {
                messages: messages.remove(&conversation.id).unwrap_or_default(),
                conversation,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{migrations::MIGRATIONS, MessageStatus};
    use rusqlite::Connection;

    fn add(s: &Store, c: &str, role: Role, text: &str) -> crate::Message {
        s.add_message(c, role, text, MessageStatus::Complete)
            .unwrap()
    }

    /// The messages found, as "[match] around it".
    fn found(s: &Store, text: &str) -> Vec<String> {
        let show = |p: &SnippetPart| match p.hit {
            true => format!("[{}]", p.text),
            false => p.text.clone(),
        };
        s.search(text)
            .unwrap()
            .iter()
            .flat_map(|h| &h.messages)
            .map(|m| m.snippet.iter().map(show).collect())
            .collect()
    }

    #[test]
    fn accents_and_case_do_not_matter() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("Reunião de março").unwrap();
        let m = add(&s, &c.id, Role::User, "Marque a AÇÃO na agenda");
        for q in ["acao", "AÇÃO", "ação", "aca", "agenda ACAO"] {
            let hits = s.search(q).unwrap();
            assert_eq!(hits.len(), 1, "{q}");
            assert_eq!(hits[0].messages[0].message_id, m.id, "{q}");
        }
        assert_eq!(found(&s, "acao"), ["Marque a [AÇÃO] na agenda"]);
        // By the title alone there is no message to open.
        let hits = s.search("reuniao marco").unwrap();
        assert_eq!(hits[0].conversation.id, c.id);
        assert!(hits[0].messages.is_empty());
        assert!(s.search("acao inexistente").unwrap().is_empty());
        s.rename_conversation(&c.id, "Férias").unwrap();
        assert!(s.search("reuniao").unwrap().is_empty());
        assert_eq!(s.search("ferias").unwrap().len(), 1);
    }

    #[test]
    fn no_character_is_an_error() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("Código").unwrap();
        add(
            &s,
            &c.id,
            Role::User,
            "use foo-bar(\"x\") AND col:valor * 100%",
        );
        for q in [
            "\"",
            "\"\"",
            "*",
            "(",
            ")",
            "a\"b",
            "AND",
            "OR NOT",
            "NEAR(",
            "col:",
            "-foo",
            "^foo",
            "{a b}",
            "+",
            "\\",
            "%_%",
            "'",
            ";--",
            "\0",
            "a\0b",
            "🙂",
            "…",
        ] {
            assert!(s.search(q).is_ok(), "{q:?}");
            assert!(s.search_conversations(q).is_ok(), "{q:?}");
        }
        for q in [
            "foo-bar",
            "foo-bar(",
            "\"x\"",
            "col:valor",
            "100%",
            "* valor *",
        ] {
            assert_eq!(s.search(q).unwrap().len(), 1, "{q}");
        }
        // Only symbols: nothing to look for, and not the whole list.
        assert!(s.search_conversations("%%").unwrap().is_empty());
        assert!(s.search(&"palavra ".repeat(5000)).unwrap().is_empty());
    }

    #[test]
    fn a_message_is_found_only_when_it_is_final_and_as_it_is_now() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let m = s
            .add_message(&c.id, Role::Assistant, "", MessageStatus::Streaming)
            .unwrap();
        s.update_message(&m.id, "girafa parcial", MessageStatus::Streaming)
            .unwrap();
        assert!(s.search("girafa").unwrap().is_empty());
        s.update_message(&m.id, "girafa inteira", MessageStatus::Complete)
            .unwrap();
        assert_eq!(found(&s, "girafa"), ["[girafa] inteira"]);
        // Its card changing does not touch the search.
        s.set_message_meta(&m.id, &serde_json::json!({"type": "answer"}))
            .unwrap();
        s.update_message(&m.id, "elefante", MessageStatus::Complete)
            .unwrap();
        assert!(s.search("girafa").unwrap().is_empty());
        assert_eq!(found(&s, "elef"), ["[elefante]"]);
        s.delete_conversation(&c.id).unwrap();
        assert!(s.search("elefante").unwrap().is_empty());
        let left: i64 = s
            .conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM message_search) + (SELECT COUNT(*) FROM title_search)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "nothing of a deleted conversation stays");
    }

    #[test]
    fn an_answer_cut_by_closing_is_found_after_the_next_start() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        s.add_message(
            &c.id,
            Role::Assistant,
            "girafa cortada",
            MessageStatus::Streaming,
        )
        .unwrap();
        s.recover_interrupted().unwrap();
        assert_eq!(found(&s, "girafa"), ["[girafa] cortada"]);
    }

    #[test]
    fn the_reasoning_is_not_searched() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        add(
            &s,
            &c.id,
            Role::Assistant,
            "\n<think>talvez uma girafa</think>É um cavalo.",
        );
        add(&s, &c.id, Role::Assistant, "<think>girafa sem fim");
        assert!(s.search("girafa").unwrap().is_empty());
        assert_eq!(found(&s, "cavalo"), ["É um [cavalo]."]);
    }

    #[test]
    fn each_conversation_shows_its_newest_messages() {
        let s = Store::open_in_memory().unwrap();
        let old = s.create_conversation("antiga").unwrap();
        add(&s, &old.id, Role::User, "um gato");
        let c = s.create_conversation("nova").unwrap();
        for i in 1..=5 {
            add(&s, &c.id, Role::User, &format!("gato {i}"));
        }
        let hits = s.search("gato").unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].conversation.id, c.id, "the latest used first");
        assert_eq!(
            found(&s, "gato"),
            ["[gato] 5", "[gato] 4", "[gato] 3", "um [gato]"]
        );
    }

    #[test]
    fn a_database_from_before_the_search_keeps_its_data_and_is_searched() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("buro.db");
        {
            let conn = Connection::open(&db).unwrap();
            for sql in &MIGRATIONS[..10] {
                conn.execute_batch(sql).unwrap();
            }
            conn.pragma_update(None, "user_version", 10).unwrap();
            conn.execute_batch(
                "INSERT INTO conversations (id, title, created_at, updated_at)
                 VALUES ('c', 'Orçamento', '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00');
                 INSERT INTO messages (id, conversation_id, role, content, status, created_at)
                 VALUES ('m1', 'c', 'user', 'Qual a AÇÃO?', 'complete', '2026-01-01T00:00:01+00:00'),
                        ('m2', 'c', 'assistant', 'parcial da ação', 'streaming', '2026-01-01T00:00:02+00:00');",
            )
            .unwrap();
        }
        let s = Store::open(&db).unwrap();
        assert_eq!(s.schema_version().unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(s.list_messages("c").unwrap().len(), 2);
        assert_eq!(found(&s, "acao"), ["Qual a [AÇÃO]?"]);
        assert_eq!(s.search("orcamento").unwrap().len(), 1);
        drop(s);
        // Filled once: opening again repeats nothing.
        let s = Store::open(&db).unwrap();
        assert_eq!(found(&s, "acao"), ["Qual a [AÇÃO]?"]);
    }

    #[test]
    fn what_runs_on_every_start_and_every_open_uses_an_index() {
        let s = Store::open_in_memory().unwrap();
        let plan = |sql: &str| -> String {
            let mut st = s.conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let rows = st.query_map([], |r| r.get::<_, String>(3)).unwrap();
            rows.map(|r| r.unwrap()).collect::<Vec<_>>().join("; ")
        };
        for (sql, index) in [
            (
                "UPDATE messages SET status = 'cancelled' WHERE status = 'streaming'",
                "idx_messages_streaming",
            ),
            (
                "SELECT id FROM messages WHERE meta IS NOT NULL AND json_valid(meta)
                   AND json_extract(meta, '$.status') IN ('generating', 'running')",
                "idx_messages_card",
            ),
            (
                "SELECT model FROM executions WHERE runtime = 'x' AND model IS NOT NULL
                   AND error IS NULL ORDER BY created_at DESC LIMIT 1",
                "idx_executions_runtime",
            ),
            (
                "SELECT id FROM messages WHERE conversation_id = 'c' ORDER BY created_at, rowid",
                "idx_messages_conversation",
            ),
            (
                "SELECT id FROM conversations ORDER BY updated_at DESC",
                "idx_conversations_updated",
            ),
            (
                "SELECT id FROM generated_assets WHERE conversation_id = 'c'
                 ORDER BY created_at DESC LIMIT 200",
                "idx_assets_conversation",
            ),
            (
                "SELECT path FROM attachments WHERE message_id = 'm'",
                "idx_attachments_message",
            ),
            (
                "SELECT COUNT(*) FROM pending_executions WHERE user_message_id = 'm'",
                "idx_pending_message",
            ),
            (
                "DELETE FROM conversation_events WHERE conversation_id = 'c' AND message_id = 'm'
                   AND kind IN ('MessageDelta', 'MessageReset')",
                "idx_events_message",
            ),
        ] {
            let plan = plan(sql);
            assert!(plan.contains(index), "{sql}: {plan}");
            // Neither a walk through the whole table nor a sort after it.
            assert!(!plan.contains("TEMP B-TREE"), "{sql}: {plan}");
        }
    }
}
