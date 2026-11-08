//! The route record of a turn ([`RouteRecord`]): what the router decided
//! and why, for the "Depuração" panel and an answer's "Detalhes". It lives
//! in the plan stored with the answer (`route`, absent in older plans) and
//! goes out live in `ChatEvent::Started`. A rule that answers before any
//! model (clock, arithmetic, a task, …) leaves a small record in its
//! notice's meta instead, so the panel does not miss it.
//!
//! Only routing facts are recorded: never the message, a tool's arguments
//! or its output.

use crate::error::CmdResult;
use crate::state::AppState;
use buro_capability_router::{ExecutionPlan, RouteRecord, RouteTool};
use buro_conversations::{Message, MessageStatus, Role};
use serde_json::Value;
use std::time::Instant;

/// Milliseconds since `since`.
pub fn ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The tools an agent turn called, from its card's meta (`steps`).
pub fn tools_of(meta: Option<&Value>) -> Vec<RouteTool> {
    meta.and_then(|m| m.get("steps"))
        .and_then(Value::as_array)
        .map(|steps| {
            steps
                .iter()
                .filter_map(|s| {
                    Some(RouteTool {
                        name: s.get("tool")?.as_str()?.to_string(),
                        ok: s.get("ok").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The plan as stored with an answer: its route gets the tools the turn
/// called and the time to the first word.
pub fn plan_json(
    plan: &ExecutionPlan,
    meta: Option<&Value>,
    first_token_ms: Option<i64>,
) -> serde_json::Result<Value> {
    let mut plan = plan.clone();
    if let Some(r) = plan.route.as_mut() {
        r.tools.extend(tools_of(meta));
        r.first_token_ms = first_token_ms.and_then(|v| u64::try_from(v).ok());
    }
    serde_json::to_value(&plan)
}

/// A shortcut notice's meta: its own meta (if any) with the route added
/// under `route`, or a meta of type `route`.
pub fn tag(meta: Option<Value>, kind: &str, routing_ms: u64) -> Value {
    let route =
        serde_json::to_value(RouteRecord::shortcut(kind, routing_ms)).unwrap_or(Value::Null);
    match meta {
        Some(Value::Object(mut m)) => {
            m.insert("route".into(), route);
            Value::Object(m)
        }
        _ => serde_json::json!({ "type": "route", "route": route }),
    }
}

/// Posts a notice answered by a rule, with its route record.
pub fn shortcut_notice(
    state: &AppState,
    conversation_id: &str,
    content: &str,
    meta: Option<Value>,
    kind: &str,
    since: Instant,
) -> CmdResult<Message> {
    Ok(state.store()?.add_message_with_meta(
        conversation_id,
        Role::Notice,
        content,
        MessageStatus::Complete,
        Some(tag(meta, kind, ms(since))),
    )?)
}

/// Adds the route record to a notice another module already posted (a
/// task created by rules). On a store error the notice goes as it was.
pub fn retag(
    state: &AppState,
    conversation_id: &str,
    notice: Message,
    kind: &str,
    since: Instant,
) -> Message {
    let meta = tag(notice.meta.clone(), kind, ms(since));
    let Ok(store) = state.store() else {
        return notice;
    };
    if store.set_message_meta(&notice.id, &meta).is_err() {
        return notice;
    }
    store
        .get_message(conversation_id, &notice.id)
        .unwrap_or(notice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use buro_capability_router::{plan_intent, Intent, RouteSource};
    use buro_core::Capability;

    #[test]
    fn the_stored_plan_gets_the_tools_and_the_first_token() {
        let available = [Capability::Chat].into_iter().collect();
        let mut plan = plan_intent(Intent::ComputerTask, &available);
        // No record (a plan from before it existed): stored as it was.
        let v = plan_json(&plan, None, Some(300)).unwrap();
        assert!(v.get("route").is_none());

        plan.route = Some(Box::new(RouteRecord::new(
            Intent::ComputerTask,
            0.8,
            RouteSource::Mcp,
            7,
        )));
        let meta = serde_json::json!({
            "type": "agent",
            "steps": [
                { "stepId": "1", "tool": "mcp:banco/query", "ok": true, "summary": "Consultou" },
                { "stepId": "2", "tool": "read_file", "ok": false },
                { "stepId": "3" }
            ]
        });
        let v = plan_json(&plan, Some(&meta), Some(420)).unwrap();
        let r = &v["route"];
        assert_eq!(r["source"], "mcp");
        assert_eq!(r["confidence"], 80);
        assert_eq!(r["routingMs"], 7);
        assert_eq!(r["firstTokenMs"], 420);
        assert_eq!(
            r["tools"],
            serde_json::json!([
                { "name": "mcp:banco/query", "ok": true },
                { "name": "read_file", "ok": false }
            ])
        );
        // Only names and outcomes: no summary or output of a step.
        assert!(!v.to_string().contains("Consultou"));
        // The plan itself is untouched.
        assert!(plan.route.as_ref().is_some_and(|r| r.tools.is_empty()));
        assert!(plan_json(&plan, None, Some(-1)).unwrap()["route"]
            .get("firstTokenMs")
            .is_none());
    }

    #[test]
    fn shortcut_notices_keep_their_own_meta() {
        let plain = tag(None, "clock", 2);
        assert_eq!(plain["type"], "route");
        assert_eq!(plain["route"]["source"], "shortcut");
        assert_eq!(plain["route"]["shortcut"], "clock");
        assert_eq!(plain["route"]["routingMs"], 2);

        let memory = tag(Some(serde_json::json!({ "type": "memory" })), "memory", 5);
        assert_eq!(memory["type"], "memory");
        assert_eq!(memory["route"]["shortcut"], "memory");

        let task = tag(
            Some(serde_json::json!({ "type": "task", "taskId": "t1" })),
            "task",
            1,
        );
        assert_eq!(task["taskId"], "t1");
        assert_eq!(task["route"]["intent"], "conversation");
        // A meta that is not an object becomes a route meta.
        assert_eq!(tag(Some(Value::Null), "arithmetic", 0)["type"], "route");
    }
}
