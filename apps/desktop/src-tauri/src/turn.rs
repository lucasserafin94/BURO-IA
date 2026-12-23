//! Who owns a conversation's turn.
//!
//! A turn has a "Parar" token in `AppState::generations` and grants ("sim
//! para esta conversa", the internet switch) in the PermissionsEngine, both
//! under the conversation's id. A new message replaces the token and stops
//! the turn before it, which may take a while to end: when it does, it must
//! leave the new turn's token and grants alone.
//!
//! The token covers only the steps "Parar" can stop. What must not start
//! beside a turn (a scheduled task, a resumed request, an update) asks
//! [`Turns`], which knows of it from its first step to its last.

use crate::state::AppState;
use buro_conversations::MessageStatus;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Shown on an answer whose turn ended before it could be written.
const NOT_FINISHED: &str = "A resposta não pôde ser concluída. Tente de novo.";

/// The turns going on, by conversation. A turn still choosing its model, or a
/// team still dividing the request, has no token and no message being
/// written, and a task that started then cut it. Parts of a turn (the stages
/// of a team) count too: they add up.
#[derive(Default)]
pub struct Turns(Mutex<HashMap<String, usize>>);

/// The key of work no conversation waits for (see [`mark_background`]).
const BACKGROUND: &str = "";

/// One turn (or part of one) in [`Turns`], until dropped.
#[must_use = "the turn counts only while its mark is held"]
pub struct TurnMark {
    turns: Arc<Turns>,
    key: String,
}

impl Turns {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, usize>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(self: &Arc<Self>, counts: &mut HashMap<String, usize>, key: &str) -> TurnMark {
        *counts.entry(key.to_string()).or_default() += 1;
        TurnMark {
            turns: self.clone(),
            key: key.to_string(),
        }
    }

    /// Something is going on, in any conversation or beside them.
    pub fn any(&self) -> bool {
        !self.lock().is_empty()
    }
}

impl Drop for TurnMark {
    fn drop(&mut self) {
        let mut counts = self.turns.lock();
        if let Some(n) = counts.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                counts.remove(&self.key);
            }
        }
    }
}

/// A turn that starts whatever else goes on there: a message of the person,
/// which takes the conversation over, or a part of a turn already marked.
pub fn mark(state: &AppState, cid: &str) -> TurnMark {
    state.turns.add(&mut state.turns.lock(), cid)
}

/// Work the chat goes on beside (a team's image): only an update waits for it.
pub fn mark_background(state: &AppState) -> TurnMark {
    mark(state, BACKGROUND)
}

fn has_token(state: &AppState, cid: &str) -> bool {
    state.generations.lock().is_ok_and(|g| g.contains_key(cid))
}

/// A turn is going on in the conversation. Only for who is outside of it:
/// asked from inside, a turn finds its own mark.
pub fn at_work(state: &AppState, cid: &str) -> bool {
    state.turns.lock().contains_key(cid) || has_token(state, cid)
}

/// An answer, an image, an agent run or a compaction is shown there as still
/// going on.
fn shows_work(state: &AppState, cid: &str) -> bool {
    state
        .store()
        .and_then(|s| Ok(s.list_messages(cid)?))
        .is_ok_and(|m| crate::commands::history::turn_in_progress(&m))
}

/// [`at_work`], or work still shown there with no turn of its own (a team's
/// image). Not with the store held.
pub fn busy(state: &AppState, cid: &str) -> bool {
    at_work(state, cid) || shows_work(state, cid)
}

/// [`mark`] when no turn is going on there, in one step: of two that waited
/// for the same conversation, one starts and the other goes on waiting.
/// Never while BURO closes: stopping the engine ends the answer that was in
/// the way, and what started then would only fail and count as done.
pub fn begin_if_free(state: &AppState, cid: &str) -> Option<TurnMark> {
    let mut counts = state.turns.lock();
    let closing = state.closing.load(Ordering::SeqCst);
    if closing || counts.contains_key(cid) || has_token(state, cid) {
        return None;
    }
    Some(state.turns.add(&mut counts, cid))
}

/// [`begin_if_free`], and nothing is shown there as going on either (see
/// [`busy`]). Not with the store held.
pub fn begin_if_idle(state: &AppState, cid: &str) -> Option<TurnMark> {
    if shows_work(state, cid) {
        return None;
    }
    begin_if_free(state, cid)
}

/// [`begin_if_free`], waiting for at most `limit` and looking every `poll`.
pub async fn begin_when_free(
    state: &AppState,
    cid: &str,
    poll: Duration,
    limit: Duration,
) -> Option<TurnMark> {
    let start = Instant::now();
    loop {
        if let Some(mark) = begin_if_free(state, cid) {
            return Some(mark);
        }
        if start.elapsed() >= limit {
            return None;
        }
        tokio::time::sleep(poll).await;
    }
}

/// One turn, from its first message to its end. Dropping it (an early
/// return included) ends the turn; an answer still marked as being written
/// becomes an error, so the conversation is never stuck with "Regenerar"
/// off.
pub struct TurnGuard<'a> {
    state: &'a AppState,
    cid: String,
    token: CancellationToken,
    /// The answer being written, until [`TurnGuard::answered`].
    placeholder: Option<String>,
    /// Set once the turn is over: whether it was still the current one.
    ended: Option<bool>,
}

impl<'a> TurnGuard<'a> {
    /// A new turn: it stops the conversation's previous one and starts with
    /// no grants (that turn's "sim para esta conversa" was for its own work).
    pub fn start(state: &'a AppState, cid: &str) -> Self {
        let token = CancellationToken::new();
        if let Ok(mut g) = state.generations.lock() {
            if let Some(prev) = g.insert(cid.to_string(), token.clone()) {
                prev.cancel();
            }
            // Still holding the lock: no other turn starts in between.
            end_grants(state, cid);
        }
        Self {
            state,
            cid: cid.to_string(),
            token,
            placeholder: None,
            ended: None,
        }
    }

    pub fn token(&self) -> &CancellationToken {
        &self.token
    }

    /// The answer this turn is writing, just added to the conversation.
    pub fn writes(&mut self, message_id: &str) {
        self.placeholder = Some(message_id.to_string());
    }

    /// The answer has its final text and status in the store.
    pub fn answered(&mut self) {
        self.placeholder = None;
    }

    /// The work is over: "Parar" has nothing left to stop and the grants
    /// end. False when a newer turn took the conversation over; its token
    /// and grants stay.
    pub fn end(&mut self) -> bool {
        if let Some(current) = self.ended {
            return current;
        }
        let current = match self.state.generations.lock() {
            Ok(mut g) => {
                let owner = g.get(&self.cid).map(|t| *t == self.token);
                if owner == Some(true) {
                    g.remove(&self.cid);
                }
                // No turn at all (the conversation was deleted): the grants
                // are nobody else's.
                if owner != Some(false) {
                    end_grants(self.state, &self.cid);
                }
                owner == Some(true)
            }
            Err(_) => false,
        };
        self.ended = Some(current);
        current
    }
}

impl Drop for TurnGuard<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.placeholder.take() {
            fail_answer(self.state, &self.cid, &id, self.token.is_cancelled());
        }
        self.end();
    }
}

/// Ends the grants of a turn whose token someone else keeps (a chat answer
/// with tools), unless a newer turn owns the conversation.
pub fn end_grants_of(state: &AppState, cid: &str, token: &CancellationToken) {
    if let Ok(g) = state.generations.lock() {
        if g.get(cid).is_none_or(|t| t == token) {
            end_grants(state, cid);
        }
    }
}

fn end_grants(state: &AppState, cid: &str) {
    if let Ok(mut p) = state.permissions.lock() {
        p.end_conversation(cid);
    }
}

/// Marks an answer that will not be written. Its text and the rest of its
/// card stay. An answer already in the store (only what follows it failed,
/// such as its card or its statistics) keeps its status, and a card still
/// "running" gets that same status.
fn fail_answer(state: &AppState, cid: &str, message_id: &str, cancelled: bool) {
    let marked = (|| -> crate::error::CmdResult<()> {
        let store = state.store()?;
        let m = store.get_message(cid, message_id)?;
        let status = match m.status {
            MessageStatus::Streaming if cancelled => MessageStatus::Cancelled,
            MessageStatus::Streaming => MessageStatus::Error,
            written => written,
        };
        if m.status == MessageStatus::Streaming {
            store.update_message(message_id, &m.content, status)?;
        }
        if let Some(mut meta) = m.meta {
            if matches!(meta["status"].as_str(), Some("running" | "generating")) {
                meta["status"] = serde_json::json!(match status {
                    MessageStatus::Cancelled => "cancelled",
                    MessageStatus::Error => "failed",
                    _ => "done",
                });
                if status == MessageStatus::Error {
                    meta["error"] = serde_json::json!(NOT_FINISHED);
                }
                store.set_message_meta(message_id, &meta)?;
            }
        }
        Ok(())
    })();
    if let Err(e) = marked {
        tracing::warn!(error = %e.message, "could not mark an unfinished answer");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::history::turn_in_progress;
    use buro_conversations::Role;
    use buro_permissions::{Decision, GrantScope, Permission, PermissionRequest};

    fn state(dir: &std::path::Path) -> AppState {
        let paths = crate::state::AppPaths {
            data_dir: dir.join("data"),
            log_dir: dir.join("logs"),
            db_path: dir.join("buro.db"),
            registry_cache: dir.join("registry.json"),
        };
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        AppState::new(
            paths,
            buro_conversations::Store::open_in_memory().unwrap(),
            buro_model_registry::ModelRegistry::load(None).unwrap(),
            tx,
        )
    }

    fn write_request(cid: &str) -> PermissionRequest {
        PermissionRequest {
            permission: Permission::FilesystemWrite,
            conversation_id: Some(cid.into()),
            target: "a.txt".into(),
        }
    }

    fn allow_writes(st: &AppState, cid: &str) {
        st.permissions
            .lock()
            .unwrap()
            .grant(&write_request(cid), GrantScope::Conversation)
            .unwrap();
    }

    fn writes(st: &AppState, cid: &str) -> Decision {
        st.permissions.lock().unwrap().evaluate(&write_request(cid))
    }

    fn registered(st: &AppState, cid: &str) -> Option<CancellationToken> {
        st.generations.lock().unwrap().get(cid).cloned()
    }

    #[test]
    fn a_turn_counts_until_its_last_part_ends() {
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        assert!(!st.turns.any() && !at_work(&st, "c1"));
        let team = mark(&st, "c1");
        let stage = mark(&st, "c1");
        assert!(begin_if_free(&st, "c1").is_none());
        drop(stage);
        assert!(at_work(&st, "c1"), "between two stages of a team");
        assert!(!at_work(&st, "c2"), "other conversations are free");
        drop(team);
        assert!(!at_work(&st, "c1") && !st.turns.any());
        // A team's image: the chat goes on, an update waits.
        let image = mark_background(&st);
        assert!(!at_work(&st, "c1") && st.turns.any());
        drop(image);
        assert!(!st.turns.any());
        // A token without a mark still counts.
        let turn = TurnGuard::start(&st, "c1");
        assert!(at_work(&st, "c1") && begin_if_free(&st, "c1").is_none());
        drop(turn);
        assert!(begin_if_free(&st, "c1").is_some());
    }

    /// Closing ends the answer a parked request waits for. The request stays
    /// parked, so the next start asks for it again.
    #[tokio::test]
    async fn nothing_that_waits_starts_while_buro_closes() {
        const POLL: Duration = Duration::from_millis(2);
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        let answer = mark(&st, "c1");
        st.closing.store(true, Ordering::SeqCst);
        drop(answer);
        assert!(!at_work(&st, "c1"));
        assert!(begin_if_free(&st, "c1").is_none());
        assert!(begin_if_idle(&st, "c1").is_none());
        let waited = begin_when_free(&st, "c1", POLL, POLL * 4).await;
        assert!(waited.is_none());
    }

    #[test]
    fn a_card_shown_as_working_keeps_a_task_out() {
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        let cid = st.store().unwrap().create_conversation("t").unwrap().id;
        assert!(begin_if_idle(&st, &cid).is_some());
        st.store()
            .unwrap()
            .add_message_with_meta(
                &cid,
                Role::Assistant,
                "",
                MessageStatus::Complete,
                Some(serde_json::json!({"type": "image", "status": "generating"})),
            )
            .unwrap();
        assert!(busy(&st, &cid) && begin_if_idle(&st, &cid).is_none());
        assert!(!at_work(&st, &cid), "the person can go on chatting");
    }

    /// A model finished installing while an answer is being written: the
    /// requests parked for it wait, and start one after the other.
    #[tokio::test]
    async fn waiting_requests_never_stop_the_answer_nor_each_other() {
        const POLL: Duration = Duration::from_millis(2);
        const LONG: Duration = Duration::from_secs(30);
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        let answer = TurnGuard::start(&st, "c1");
        let gave_up = begin_when_free(&st, "c1", POLL, POLL * 4).await;
        assert!(gave_up.is_none(), "the limit passed");

        let running = std::sync::atomic::AtomicUsize::new(0);
        let resumed = || async {
            let started = begin_when_free(&st, "c1", POLL, LONG).await.expect("free");
            assert_eq!(running.fetch_add(1, std::sync::atomic::Ordering::SeqCst), 0);
            tokio::time::sleep(POLL * 4).await;
            running.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            drop(started);
        };
        let ends = async {
            tokio::time::sleep(POLL * 10).await;
            assert_eq!(running.load(std::sync::atomic::Ordering::SeqCst), 0);
            assert!(!answer.token().is_cancelled(), "the answer goes on");
            st.generations.lock().unwrap().clear();
        };
        tokio::join!(resumed(), resumed(), ends);
        assert!(!answer.token().is_cancelled());
    }

    #[test]
    fn an_old_turn_ending_leaves_the_new_ones_token_and_grants() {
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        let mut a = TurnGuard::start(&st, "c1");
        allow_writes(&st, "c1");
        // A new message arrives while A still works.
        let mut b = TurnGuard::start(&st, "c1");
        assert!(a.token().is_cancelled() && !b.token().is_cancelled());
        assert_eq!(writes(&st, "c1"), Decision::Ask, "A's yes was for A");
        allow_writes(&st, "c1");
        assert!(!a.end(), "A is not the current turn");
        drop(a);
        assert_eq!(registered(&st, "c1").as_ref(), Some(b.token()));
        assert_eq!(writes(&st, "c1"), Decision::Allow, "B's yes still holds");
        assert!(b.end());
        assert!(registered(&st, "c1").is_none());
        assert_eq!(writes(&st, "c1"), Decision::Ask);
    }

    /// "Parar" cancels the token but leaves it registered; another
    /// conversation is never touched.
    #[test]
    fn a_stopped_turn_is_still_its_own_and_others_are_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        let other = TurnGuard::start(&st, "c2");
        allow_writes(&st, "c2");
        let mut a = TurnGuard::start(&st, "c1");
        a.token().cancel();
        assert!(a.end() && a.end(), "asked twice, same answer");
        assert_eq!(registered(&st, "c2").as_ref(), Some(other.token()));
        assert_eq!(writes(&st, "c2"), Decision::Allow);
    }

    #[test]
    fn a_borrowed_token_ends_only_its_own_grants() {
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        let old = CancellationToken::new();
        let new = TurnGuard::start(&st, "c1");
        allow_writes(&st, "c1");
        end_grants_of(&st, "c1", &old);
        assert_eq!(writes(&st, "c1"), Decision::Allow);
        end_grants_of(&st, "c1", &new.token().clone());
        assert_eq!(writes(&st, "c1"), Decision::Ask);
    }

    /// The turn gave up before writing its answer: it is an error, not an
    /// answer still being written, and "Regenerar" works again.
    #[test]
    fn a_turn_that_gives_up_frees_the_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let st = state(dir.path());
        let cid = st.store().unwrap().create_conversation("t").unwrap().id;
        let add = || {
            st.store()
                .unwrap()
                .add_message_with_meta(
                    &cid,
                    Role::Assistant,
                    "",
                    MessageStatus::Streaming,
                    Some(serde_json::json!({
                        "type": "agent", "status": "running", "steps": [], "delegation": {"rounds": 1}
                    })),
                )
                .unwrap()
                .id
        };
        let messages = || st.store().unwrap().list_messages(&cid).unwrap();
        let gives_up = |id: &str| -> Result<(), ()> {
            let mut turn = TurnGuard::start(&st, &cid);
            turn.writes(id);
            Err(())
        };
        let id = add();
        assert!(turn_in_progress(&messages()));
        assert!(gives_up(&id).is_err());
        let all = messages();
        assert!(!turn_in_progress(&all));
        assert_eq!(all[0].status, MessageStatus::Error);
        let meta = all[0].meta.as_ref().unwrap();
        assert_eq!(meta["status"], "failed");
        assert_eq!(meta["error"], NOT_FINISHED);
        assert_eq!(meta["delegation"]["rounds"], 1);
        assert!(registered(&st, &cid).is_none());
        // The answer was written and only its card failed: it stays a good
        // answer, and the card is not left "running".
        let id = add();
        {
            let mut turn = TurnGuard::start(&st, &cid);
            turn.writes(&id);
            st.store()
                .unwrap()
                .update_message(&id, "pronto", MessageStatus::Complete)
                .unwrap();
        }
        let m = st.store().unwrap().get_message(&cid, &id).unwrap();
        assert_eq!(
            (m.status, m.content.as_str()),
            (MessageStatus::Complete, "pronto")
        );
        let meta = m.meta.unwrap();
        assert_eq!(meta["status"], "done");
        assert!(meta["error"].is_null());
        // Written in time: untouched.
        let id = add();
        {
            let mut turn = TurnGuard::start(&st, &cid);
            turn.writes(&id);
            st.store()
                .unwrap()
                .update_message(&id, "ok", MessageStatus::Complete)
                .unwrap();
            turn.answered();
        }
        let m = st.store().unwrap().get_message(&cid, &id).unwrap();
        assert_eq!(
            (m.status, m.content.as_str()),
            (MessageStatus::Complete, "ok")
        );
    }
}
