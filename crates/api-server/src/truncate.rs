//! Making a long conversation fit the context, as Ollama does on
//! `/api/chat`: the oldest turns leave, the system messages and the last
//! turn stay. The other APIs return the error instead: their clients
//! (Codex, Claude Code) summarize the conversation themselves.

use crate::engine;
use crate::error::{ApiError, Overflow};
use crate::{Ctx, Upstream};
use serde_json::Value;
use std::collections::BTreeSet;

/// How many shorter versions are tried. The last one is the shortest.
const MAX_CUTS: usize = 4;
/// What an image weighs in a conversation, in characters: about 768
/// tokens, Ollama's own figure.
const IMAGE_WEIGHT: usize = 768 * 4;

/// Sends a chat request, dropping the oldest turns while the engine says
/// it does not fit. Nothing has been sent to the client yet: llama-server
/// refuses before it answers, so a cut costs little.
pub(crate) async fn send_trimmed(
    ctx: &Ctx,
    up: &Upstream,
    path: &str,
    body: &mut Value,
) -> Result<reqwest::Response, ApiError> {
    let mut plan: Option<Plan> = None;
    let mut cuts = 0;
    loop {
        let refused = match engine::send(ctx, up, path, body).await {
            Ok(resp) => {
                if cuts > 0 {
                    let dropped = plan.map_or(0, |p| p.dropped);
                    tracing::debug!(dropped, "conversation shortened to fit the context");
                }
                return Ok(resp);
            }
            Err(e) => e,
        };
        let Some(overflow) = refused.overflow else {
            return Err(refused);
        };
        let plan = plan.get_or_insert_with(|| Plan::new(body));
        cuts += 1;
        if cuts > MAX_CUTS || !plan.cut(overflow, cuts == MAX_CUTS) {
            return Err(refused);
        }
        body["messages"] = plan.messages();
    }
}

/// What may leave a conversation, oldest first.
struct Plan {
    messages: Vec<Value>,
    /// Messages that only make sense together: a whole turn, or a call
    /// with its results. Dropped whole.
    units: Vec<Vec<usize>>,
    /// Units already dropped.
    dropped: usize,
    /// Weight of everything in the request that is not a message (tools).
    fixed: usize,
    /// Tokens left for the answer.
    answer: Option<u64>,
}

impl Plan {
    fn new(body: &Value) -> Self {
        let messages = body
            .get("messages")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Self {
            units: units(&messages),
            messages,
            dropped: 0,
            fixed: body.get("tools").map_or(0, weight),
            answer: body.get("max_tokens").and_then(Value::as_u64),
        }
    }

    /// Drops as few more units as should make the request fit, or all of
    /// them when `most`. `false` when there is nothing left to drop.
    fn cut(&mut self, over: Overflow, most: bool) -> bool {
        if self.dropped == self.units.len() {
            return false;
        }
        let room = self
            .answer
            .unwrap_or(over.context / 8)
            .min(over.context / 4);
        let target = (over.context - room) as f64;
        let gone = self.gone();
        let mut left: usize = self.fixed
            + (0..self.messages.len())
                .filter(|i| !gone.contains(i))
                .map(|i| weight(&self.messages[i]))
                .sum::<usize>();
        // Tokens per character, from what the engine just counted.
        let rate = over.prompt as f64 / left.max(1) as f64;
        while self.dropped < self.units.len() {
            left -= self.units[self.dropped]
                .iter()
                .map(|i| weight(&self.messages[*i]))
                .sum::<usize>();
            self.dropped += 1;
            if !most && left as f64 * rate <= target {
                break;
            }
        }
        true
    }

    fn gone(&self) -> BTreeSet<usize> {
        self.units[..self.dropped]
            .iter()
            .flatten()
            .copied()
            .collect()
    }

    fn messages(&self) -> Value {
        let gone = self.gone();
        self.messages
            .iter()
            .enumerate()
            .filter(|(i, _)| !gone.contains(i))
            .map(|(_, m)| m.clone())
            .collect()
    }
}

/// Splits a conversation into what may leave: each turn before the last
/// one (a question and all that followed it), then, inside the last turn,
/// each earlier step (what the assistant said or called, with the
/// results). The system messages, the last question and the last step are
/// not in the list.
fn units(messages: &[Value]) -> Vec<Vec<usize>> {
    let role = |i: usize| messages[i].get("role").and_then(Value::as_str);
    let last_question = (0..messages.len()).rev().find(|i| role(*i) == Some("user"));
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut steps: Vec<Vec<usize>> = Vec::new();
    for i in 0..messages.len() {
        if role(i) == Some("system") || Some(i) == last_question {
            continue;
        }
        let (list, starts) = if last_question.is_some_and(|q| i < q) {
            (&mut out, role(i) == Some("user"))
        } else {
            (&mut steps, role(i) != Some("tool"))
        };
        match list.last_mut() {
            Some(unit) if !starts => unit.push(i),
            _ => list.push(vec![i]),
        }
    }
    steps.pop();
    out.extend(steps);
    out
}

/// Roughly how long a value is once in the prompt, in characters.
fn weight(v: &Value) -> usize {
    match v {
        Value::String(s) if s.starts_with("data:") => IMAGE_WEIGHT,
        Value::String(s) => s.chars().count(),
        Value::Array(a) => a.iter().map(weight).sum(),
        Value::Object(o) => o.iter().map(|(k, v)| k.len() + weight(v)).sum(),
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(role: &str, text: &str) -> Value {
        json!({ "role": role, "content": text })
    }

    fn calls(id: &str) -> Value {
        json!({ "role": "assistant", "content": "", "tool_calls": [{ "id": id, "type": "function",
            "function": { "name": "ler", "arguments": "{}" } }] })
    }

    fn result(id: &str) -> Value {
        json!({ "role": "tool", "tool_call_id": id, "content": "x".repeat(400) })
    }

    #[test]
    fn older_turns_leave_first_and_calls_leave_with_their_results() {
        let conversation = [
            msg("system", "regras"),
            msg("user", "1"),
            calls("a"),
            result("a"),
            msg("assistant", "pronto"),
            msg("user", "2"),
            calls("b"),
            result("b"),
            result("b"),
            calls("c"),
            result("c"),
        ];
        assert_eq!(units(&conversation), [vec![1, 2, 3, 4], vec![6, 7, 8]]);
        // One question and its answer so far: nothing may leave.
        assert!(units(&conversation[..2]).is_empty());
        assert!(units(&[msg("user", "1"), calls("a"), result("a")]).is_empty());
    }

    #[test]
    fn a_cut_is_as_small_as_the_engines_count_allows() {
        let turns = |n: usize| -> Vec<Value> {
            (0..n)
                .flat_map(|_| {
                    [
                        msg("user", &"p".repeat(500)),
                        msg("assistant", &"r".repeat(500)),
                    ]
                })
                .chain([msg("user", "fim")])
                .collect()
        };
        let body = json!({ "messages": turns(10), "max_tokens": 50 });
        let mut plan = Plan::new(&body);
        // 10 turns are 2500 tokens; 2048 fit, 50 of them for the answer.
        let over = Overflow {
            prompt: 2500,
            context: 2048,
        };
        assert!(plan.cut(over, false));
        assert_eq!(plan.dropped, 3);
        let left = plan.messages();
        assert_eq!(left.as_array().unwrap().len(), 15);
        assert_eq!(left[0]["role"], "user");
        assert_eq!(left[14]["content"], "fim");
        // Still too long: more leave, then all of them, then no more.
        assert!(plan.cut(over, false));
        assert!(plan.dropped > 3);
        assert!(plan.cut(over, true));
        assert_eq!(plan.messages(), json!([msg("user", "fim")]));
        assert!(!plan.cut(over, true));
    }
}
