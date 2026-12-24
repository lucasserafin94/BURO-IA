//! Tells a loop from work.
//!
//! Small models call the same tool with the same arguments again and again.
//! Read, edit, read again and test, edit, test look the same from the
//! outside, but there something changed in between. The guard keeps an
//! *epoch* that advances with every call that can change something, and only
//! refuses a call that repeats an earlier one of the same epoch.

use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};

/// Identical runs in one epoch before a [`Rerun::WhileOutputChanges`] call
/// counts as a repeat.
const SAME_OUTPUT_RUNS: u32 = 2;
/// Times a sequence of calls must come round, with the same results, to
/// count as going in circles.
const CYCLE_ROUNDS: usize = 3;
/// Longest sequence looked for (read, edit, test, undo…).
const CYCLE_MAX_LEN: usize = 4;

/// When a call with the same arguments may run again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rerun {
    /// Each call is a new action (pressing Enter twice).
    Always,
    /// What it shows can change by itself (a terminal command, the page in
    /// the browser), or it acts on what is open now (the "next" link of each
    /// page has the same number): stopped only when it showed the same thing
    /// twice.
    WhileOutputChanges,
    /// Its result only changes when something else does (reading a file).
    OncePerEpoch,
}

/// The rule for a tool. `repeatable` is what the tool says of itself.
pub fn rerun_rule(tool: &str, repeatable: bool) -> Rerun {
    match tool {
        _ if repeatable => Rerun::Always,
        "shell_run" | "project_check" | "browser_read" | "browser_open" | "browser_scroll"
        | "browser_click" => Rerun::WhileOutputChanges,
        _ => Rerun::OncePerEpoch,
    }
}

struct Seen {
    tool: String,
    args: Value,
    epoch: u64,
    output: u64,
    /// Runs in a row, in this epoch, with this output.
    same: u32,
}

struct Turn {
    call: u64,
    output: u64,
    /// The call gave something to work with (it did not just fail).
    useful: bool,
    rule: Rerun,
}

#[derive(Default)]
pub struct LoopGuard {
    seen: Vec<Seen>,
    epoch: u64,
    recent: VecDeque<Turn>,
}

impl LoopGuard {
    /// Whether running this call now would only repeat what is already in
    /// the conversation.
    pub fn is_repeat(&self, tool: &str, args: &Value, rule: Rerun) -> bool {
        let earlier = self
            .seen
            .iter()
            .find(|s| s.epoch == self.epoch && s.tool == tool && s.args == *args);
        match (rule, earlier) {
            (Rerun::Always, _) | (_, None) => false,
            (Rerun::WhileOutputChanges, Some(s)) => s.same >= SAME_OUTPUT_RUNS,
            (Rerun::OncePerEpoch, Some(_)) => true,
        }
    }

    /// Records a call that ran. `changed`: it can have changed something
    /// (`Permission::can_change_state`), so what was read before may no
    /// longer be true. `useful`: it did not just fail.
    pub fn record(
        &mut self,
        tool: &str,
        args: &Value,
        rule: Rerun,
        output: &str,
        changed: bool,
        useful: bool,
    ) {
        let output = output_hash(output);
        self.recent.push_back(Turn {
            call: hash_of(&(tool, args.to_string())),
            output,
            useful,
            rule,
        });
        while self.recent.len() > CYCLE_MAX_LEN * CYCLE_ROUNDS {
            self.recent.pop_front();
        }
        let before = self.epoch;
        if changed {
            self.epoch += 1;
        }
        if !useful {
            return;
        }
        // The entry gets the epoch after the call: a command does not make
        // itself new, only another change does.
        let epoch = self.epoch;
        match self
            .seen
            .iter_mut()
            .find(|s| s.tool == tool && s.args == *args)
        {
            Some(s) => {
                s.same = if s.epoch == before && s.output == output {
                    s.same + 1
                } else {
                    1
                };
                s.epoch = epoch;
                s.output = output;
            }
            None => self.seen.push(Seen {
                tool: tool.to_string(),
                args: args.clone(),
                epoch,
                output,
                same: 1,
            }),
        }
    }

    /// The call's result left the conversation (see [`crate::context`]): it
    /// is no longer "above", so asking for it again is not a repeat.
    pub fn forget(&mut self, tool: &str, args: &Value) {
        self.seen.retain(|s| s.tool != tool || s.args != *args);
    }

    /// The same calls, in the same order and with the same results, came
    /// round [`CYCLE_ROUNDS`] times: nothing new will come of it. Calls that
    /// only failed are left to the failure counter, and keys or clicks that
    /// are meant to be repeated do not count.
    pub fn going_in_circles(&self) -> bool {
        let turns: Vec<&Turn> = self.recent.iter().rev().collect();
        (1..=CYCLE_MAX_LEN).any(|len| {
            let Some(window) = turns.get(..len * CYCLE_ROUNDS) else {
                return false;
            };
            window.iter().all(|t| t.rule != Rerun::Always)
                && window[..len].iter().any(|t| t.useful)
                && window
                    .iter()
                    .zip(&window[len..])
                    .all(|(a, b)| a.call == b.call && a.output == b.output)
        })
    }
}

fn hash_of(v: &impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// The output without the times programs print ("finished in 0.31s",
/// "12:03:44"): they differ on every run of the same thing. Other numbers
/// stay: "2 failed" is not "3 failed", and a progress of 40% is not 60%.
fn output_hash(output: &str) -> u64 {
    let mut h = DefaultHasher::new();
    let mut previous = "";
    for word in output.split_whitespace() {
        let word = word.trim_matches(|c: char| "()[],;".contains(c));
        let time = is_duration(word) || is_clock(word);
        // A number waits for the next word: in "em 12 ms" it is a time.
        if !time && !is_number(word) {
            if is_number(previous) && !is_time_unit(word) {
                previous.hash(&mut h);
            }
            word.hash(&mut h);
        } else if is_number(previous) {
            previous.hash(&mut h);
        }
        previous = word;
    }
    if is_number(previous) {
        previous.hash(&mut h);
    }
    h.finish()
}

fn is_number(w: &str) -> bool {
    !w.is_empty()
        && w.chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
}

fn is_time_unit(w: &str) -> bool {
    let w = w.trim_end_matches('.');
    matches!(
        w,
        "ns" | "us" | "µs" | "ms" | "s" | "sec" | "secs" | "seconds" | "segundos"
    )
}

/// "0.31s", "120ms".
fn is_duration(w: &str) -> bool {
    let unit = w.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ',');
    unit.len() < w.len() && is_time_unit(unit)
}

/// "12:03:44", "12:03:44.120".
fn is_clock(w: &str) -> bool {
    w.matches(':').count() == 2
        && w.chars()
            .all(|c| c.is_ascii_digit() || c == ':' || c == '.' || c == ',')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ONCE: Rerun = Rerun::OncePerEpoch;
    const OUT: Rerun = Rerun::WhileOutputChanges;

    #[test]
    fn a_read_is_new_again_after_a_change() {
        let mut g = LoopGuard::default();
        let a = json!({"path": "a"});
        g.record("fs_read", &a, ONCE, "um", false, true);
        assert!(g.is_repeat("fs_read", &a, ONCE));
        assert!(!g.is_repeat("fs_read", &json!({"path": "b"}), ONCE));
        g.record("fs_edit", &json!({"path": "a"}), ONCE, "ok", true, true);
        assert!(!g.is_repeat("fs_read", &a, ONCE));
        // The edit does not make itself new.
        assert!(g.is_repeat("fs_edit", &a, ONCE));
    }

    #[test]
    fn a_command_stops_after_the_same_output_twice() {
        let mut g = LoopGuard::default();
        let a = json!({"command": "cargo test"});
        // Even though the command itself can change things.
        g.record("shell_run", &a, OUT, "ok. finished in 0.31s", true, true);
        assert!(!g.is_repeat("shell_run", &a, OUT));
        g.record("shell_run", &a, OUT, "ok. finished in 0.52s", true, true);
        assert!(g.is_repeat("shell_run", &a, OUT));

        let mut g = LoopGuard::default();
        for n in 1..6 {
            g.record("shell_run", &a, OUT, &format!("{n}0% baixado"), false, true);
            assert!(!g.is_repeat("shell_run", &a, OUT), "{n}");
        }
    }

    #[test]
    fn a_removed_result_can_be_asked_again() {
        let mut g = LoopGuard::default();
        let a = json!({"path": "a"});
        g.record("fs_read", &a, ONCE, "um", false, true);
        g.forget("fs_read", &a);
        assert!(!g.is_repeat("fs_read", &a, ONCE));
    }

    #[test]
    fn circles_need_the_same_calls_and_results() {
        let step = |g: &mut LoopGuard, name: &str, out: &str| {
            g.record("shell_run", &json!({"command": name}), OUT, out, true, true)
        };
        let mut g = LoopGuard::default();
        for _ in 0..2 {
            step(&mut g, "a", "1");
            step(&mut g, "b", "2");
        }
        assert!(!g.going_in_circles());
        step(&mut g, "a", "1");
        step(&mut g, "b", "2");
        assert!(g.going_in_circles());
        step(&mut g, "a", "outro");
        assert!(!g.going_in_circles());

        // Tab three times is what was asked for.
        let mut g = LoopGuard::default();
        for _ in 0..4 {
            g.record("press_keys", &json!({}), Rerun::Always, "ok", true, true);
        }
        assert!(!g.going_in_circles());
        // Only failures: another rule handles them.
        let mut g = LoopGuard::default();
        for _ in 0..4 {
            g.record("fs_read", &json!({}), ONCE, "ERRO", false, false);
        }
        assert!(!g.going_in_circles());
    }

    #[test]
    fn only_times_are_ignored_in_an_output() {
        let same = |a: &str, b: &str| output_hash(a) == output_hash(b);
        assert!(same("ok 12:03:44 em 12 ms", "ok 12:04:01 em 9 ms"));
        assert!(!same("2 failed", "3 failed"));
        assert!(!same("40%", "60%"));
        assert!(!same("5 s3-buckets", "6 s3-buckets"));
    }
}
