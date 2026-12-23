//! What an answer's details say about how it was made: whether the size
//! limit cut it, how fast it was written and how much of the prompt was
//! already read. Stored in the answer's plan (`stopReason`, `timings`).

use buro_runtime::{EngineTimings, PromptProgress, ToolChatOutcome};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnswerStats {
    /// Why the model stopped writing the answer. In an agent run it comes from
    /// the run (`AgentRun::finish_reason`): the last step may be another one,
    /// such as the check of the goal.
    pub finish_reason: Option<String>,
    /// The engine's own measurements, over all the steps.
    pub timings: Option<EngineTimings>,
}

/// Two measures of the same answer as one.
pub fn add(a: Option<EngineTimings>, b: Option<EngineTimings>) -> Option<EngineTimings> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.plus(b)),
        (a, b) => a.or(b),
    }
}

/// The answer ended because it reached the size limit (or the model's
/// window), not because it was finished.
fn was_cut(finish_reason: Option<&str>) -> bool {
    finish_reason
        .is_some_and(|r| r.eq_ignore_ascii_case("length") || r.eq_ignore_ascii_case("max_tokens"))
}

impl AnswerStats {
    /// One more step of an agent run.
    pub fn step(&mut self, out: &ToolChatOutcome) {
        self.timings = add(self.timings, out.timings);
    }

    /// Adds what is known to a stored plan. `stopped`: something else ended
    /// the answer (the person, the loop detector, the spending limit) and
    /// already says so.
    pub fn store(&self, plan: &mut Value, stopped: bool) {
        let Value::Object(plan) = plan else { return };
        if !stopped && was_cut(self.finish_reason.as_deref()) {
            plan.insert("stopReason".into(), json!("length"));
        }
        if let Some(t) = self.timings {
            plan.insert("timings".into(), json!(t));
        }
    }
}

/// Turns the engine's prompt progress into a percentage worth showing.
#[derive(Default)]
pub struct ReadingMeter {
    last: Mutex<Option<(u32, Instant)>>,
}

/// The engine may report many times a second.
const READING_EVERY: Duration = Duration::from_millis(250);

impl ReadingMeter {
    /// The percentage read, or `None` when there is nothing new to show.
    pub fn percent(&self, p: PromptProgress, now: Instant) -> Option<u32> {
        let percent = u32::try_from(p.read.min(p.total) * 100 / p.total.max(1)).ok()?;
        let mut last = self.last.lock().ok()?;
        if let Some((shown, at)) = *last {
            if percent == shown || (percent < 100 && now.duration_since(at) < READING_EVERY) {
                return None;
            }
        }
        *last = Some((percent, now));
        Some(percent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timings(n: u64) -> EngineTimings {
        EngineTimings {
            prompt_tokens: n,
            prompt_us: n * 10,
            generated_tokens: n * 2,
            generation_us: n * 100,
            cached_tokens: 1,
        }
    }

    fn stored(reason: Option<&str>, stopped: bool) -> Value {
        let mut plan = json!({ "intent": "conversation" });
        AnswerStats {
            finish_reason: reason.map(String::from),
            timings: None,
        }
        .store(&mut plan, stopped);
        plan
    }

    #[test]
    fn only_the_size_limit_marks_an_answer_as_cut() {
        assert_eq!(stored(Some("length"), false)["stopReason"], "length");
        assert_eq!(stored(Some("MAX_TOKENS"), false)["stopReason"], "length");
        for reason in [None, Some("stop"), Some("tool_calls"), Some("refusal")] {
            assert!(
                stored(reason, false).get("stopReason").is_none(),
                "{reason:?}"
            );
        }
        // Stopped by the person, by the loop detector or by the spending
        // limit: those say so on their own.
        assert!(stored(Some("length"), true).get("stopReason").is_none());
    }

    #[test]
    fn the_timings_keep_the_names_the_window_reads() {
        let mut plan = json!({});
        AnswerStats {
            finish_reason: None,
            timings: Some(timings(5)),
        }
        .store(&mut plan, false);
        assert_eq!(
            plan["timings"],
            json!({
                "promptTokens": 5, "promptUs": 50, "generatedTokens": 10,
                "generationUs": 500, "cachedTokens": 1,
            })
        );
    }

    #[test]
    fn an_agent_run_adds_the_timings_of_its_steps() {
        let mut stats = AnswerStats::default();
        let step = |reason: &str, t| ToolChatOutcome {
            finish_reason: Some(reason.into()),
            timings: t,
            ..Default::default()
        };
        stats.step(&step("tool_calls", Some(timings(5))));
        stats.step(&step("length", None));
        stats.step(&step("stop", Some(timings(7))));
        // Whether the answer was cut is the run's to say, not the last step's.
        assert!(stats.finish_reason.is_none());
        assert_eq!(stats.timings, Some(timings(5).plus(timings(7))));
        assert_eq!(stats.timings.unwrap().generated_tokens, 24);
    }

    /// "Continuar" sends this text as a message: it must be answered as
    /// conversation, never routed to a task, an image or the computer.
    #[test]
    fn continuing_a_cut_answer_is_conversation() {
        let ts = include_str!("../../src/lib/chat.ts");
        let start = ts.find("CONTINUE_TEXT = '").expect("CONTINUE_TEXT");
        let text = ts[start..].split('\'').nth(1).unwrap();
        assert!(text.starts_with("Continue"), "{text}");
        let plan = buro_capability_router::plan(&buro_capability_router::RouterInput {
            message: text,
            attachments: &[],
            available: &[buro_core::Capability::Chat].into(),
        });
        assert_eq!(
            plan.intent,
            buro_capability_router::Intent::Conversation,
            "{text}"
        );
        // Nor does it wait for another model's opinion or match a command.
        assert!(!buro_capability_router::needs_arbitration(text, &[]));
        assert!(!buro_capability_router::vague_create(text));
        assert!(crate::user_memory::parse(text).is_none());
        assert!(!crate::compaction::is_compact_request(text));
        assert!(buro_skills::app_query(text).is_none());
        let settings = crate::settings::AppSettings::default();
        assert!(crate::app_actions::parse(text, &settings, None, 8192, false).is_none());
    }

    #[test]
    fn reading_is_told_at_most_four_times_a_second() {
        let meter = ReadingMeter::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let p = |read| PromptProgress { read, total: 8000 };
        assert_eq!(meter.percent(p(0), at(0)), Some(0));
        assert_eq!(meter.percent(p(2000), at(100)), None, "too soon");
        assert_eq!(meter.percent(p(4000), at(260)), Some(50));
        assert_eq!(meter.percent(p(4010), at(900)), None, "same number");
        assert_eq!(meter.percent(p(8000), at(910)), Some(100), "the end shows");
    }
}
