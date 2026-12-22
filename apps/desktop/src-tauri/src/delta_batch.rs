//! Text deltas of a streaming answer, sent to the window in small batches.
//! A fast model writes 100+ tokens a second and each one was its own IPC
//! message and its own render. The first piece of text goes at once; while
//! more keeps coming, it leaves every [`FLUSH_EVERY`]. Any other event sends
//! the waiting text before it, so the window sees everything in order.

use crate::commands::chat::ChatEvent;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tauri::ipc::Channel;

/// About two frames of a 60 Hz screen: still reads as text being written.
const FLUSH_EVERY: Duration = Duration::from_millis(30);

#[derive(Default)]
struct Pending {
    text: String,
    /// The timer is running: text sent now would come too soon after the
    /// last batch.
    paced: bool,
}

struct Inner {
    sink: Box<dyn Fn(ChatEvent) + Send + Sync>,
    pending: Mutex<Pending>,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Called with the lock held, so two threads never swap two batches.
    fn flush(&self, pending: &mut Pending) {
        if !pending.text.is_empty() {
            (self.sink)(ChatEvent::Delta {
                text: std::mem::take(&mut pending.text),
            });
        }
    }
}

pub struct DeltaBatcher {
    inner: Arc<Inner>,
}

impl DeltaBatcher {
    pub fn new(sink: impl Fn(ChatEvent) + Send + Sync + 'static) -> Self {
        Self {
            inner: Arc::new(Inner {
                sink: Box::new(sink),
                pending: Mutex::default(),
            }),
        }
    }

    /// The events of one command, to the window that called it.
    pub fn for_channel(channel: Channel<ChatEvent>) -> Self {
        Self::new(move |ev| {
            if let Err(e) = channel.send(ev) {
                tracing::debug!(error = %e, "chat channel closed");
            }
        })
    }

    pub fn send(&self, event: ChatEvent) {
        let mut pending = self.inner.lock();
        let ChatEvent::Delta { text } = event else {
            self.inner.flush(&mut pending);
            (self.inner.sink)(event);
            return;
        };
        if pending.paced {
            pending.text.push_str(&text);
            return;
        }
        (self.inner.sink)(ChatEvent::Delta { text });
        // Outside the async runtime there is no timer: every piece goes on
        // its own, as before.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            pending.paced = true;
            runtime.spawn(pace(self.inner.clone()));
        }
    }
}

/// The turn is over: what is still waiting goes now.
impl Drop for DeltaBatcher {
    fn drop(&mut self) {
        let mut pending = self.inner.lock();
        self.inner.flush(&mut pending);
    }
}

/// Sends the waiting text at each tick; stops at the first tick with none,
/// so a slow model never waits for a batch.
async fn pace(inner: Arc<Inner>) {
    loop {
        tokio::time::sleep(FLUSH_EVERY).await;
        let mut pending = inner.lock();
        if pending.text.is_empty() {
            pending.paced = false;
            return;
        }
        inner.flush(&mut pending);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the window received, in order: text as is, other events by name.
    fn batcher() -> (DeltaBatcher, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let batcher = DeltaBatcher::new(move |ev| {
            log.lock().unwrap().push(match ev {
                ChatEvent::Delta { text } => text,
                ChatEvent::ShowPanel { panel } => format!("<{panel}>"),
                _ => "<other>".into(),
            });
        });
        (batcher, seen)
    }

    fn delta(b: &DeltaBatcher, text: &str) {
        b.send(ChatEvent::Delta { text: text.into() });
    }

    fn panel(b: &DeltaBatcher) {
        b.send(ChatEvent::ShowPanel {
            panel: "activity".into(),
        });
    }

    async fn wait(ms: u64) {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_piece_goes_at_once_and_the_rest_in_batches() {
        let (b, seen) = batcher();
        delta(&b, "Era");
        assert_eq!(*seen.lock().unwrap(), ["Era"]);
        delta(&b, " uma");
        delta(&b, " vez");
        assert_eq!(*seen.lock().unwrap(), ["Era"], "waits for the tick");
        wait(31).await;
        assert_eq!(*seen.lock().unwrap(), ["Era", " uma vez"]);
        delta(&b, " um");
        delta(&b, " gato");
        wait(31).await;
        assert_eq!(*seen.lock().unwrap(), ["Era", " uma vez", " um gato"]);
        // Quiet for a while: the next piece does not wait.
        wait(100).await;
        delta(&b, "!");
        assert_eq!(seen.lock().unwrap().last().unwrap(), "!");
    }

    #[tokio::test(start_paused = true)]
    async fn a_fast_model_sends_far_fewer_events_and_loses_no_text() {
        let (b, seen) = batcher();
        let mut whole = String::new();
        for i in 0..300 {
            let piece = format!("{i} ");
            whole.push_str(&piece);
            delta(&b, &piece);
            wait(2).await;
        }
        drop(b);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.concat(), whole);
        assert!(seen.len() < 30, "{} events", seen.len());
    }

    #[tokio::test(start_paused = true)]
    async fn other_events_never_pass_the_text_written_before_them() {
        let (b, seen) = batcher();
        delta(&b, "a");
        delta(&b, "b");
        panel(&b);
        delta(&b, "c");
        panel(&b);
        assert_eq!(
            *seen.lock().unwrap(),
            ["a", "b", "<activity>", "c", "<activity>"]
        );
        // Nothing is sent twice by the timer.
        wait(100).await;
        assert_eq!(seen.lock().unwrap().len(), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn the_end_of_the_turn_sends_what_was_waiting() {
        let (b, seen) = batcher();
        delta(&b, "a");
        delta(&b, "b");
        drop(b);
        assert_eq!(*seen.lock().unwrap(), ["a", "b"]);
    }

    #[test]
    fn without_a_timer_nothing_is_held_back() {
        let (b, seen) = batcher();
        delta(&b, "a");
        delta(&b, "b");
        assert_eq!(*seen.lock().unwrap(), ["a", "b"]);
    }
}
