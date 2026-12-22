//! Arguments of the calls a model writes, read without guessing.
//!
//! A call whose JSON is cut or broken used to be handed on with `{}`: the
//! agent then told the model a parameter was missing, which was not true, and
//! a tool that needs no parameter ran. Now it carries `null` and is reported
//! apart ([`ToolChatOutcome::call_errors`](crate::ToolChatOutcome)); what to do
//! with it is the agent loop's decision.

use crate::adapter::ToolCall;
use serde_json::{json, Value};

/// The arguments as an object. Nothing (or `null`) written is a call without
/// arguments; anything else that is not an object cannot be read.
fn read(raw: &str) -> Option<Value> {
    if raw.trim().is_empty() {
        return Some(json!({}));
    }
    match serde_json::from_str(raw) {
        Ok(Value::Null) => Some(json!({})),
        Ok(v @ Value::Object(_)) => Some(v),
        _ => None,
    }
}

/// The calls of one step from their (name, raw arguments), and which of them
/// could not be read: the index in the first list and the raw text. Those
/// carry `null` as arguments. Calls without a name are dropped.
pub(crate) fn read_calls(
    raw: impl IntoIterator<Item = (String, String)>,
) -> (Vec<ToolCall>, Vec<(usize, String)>) {
    let mut calls = Vec::new();
    let mut errors = Vec::new();
    for (name, args) in raw {
        if name.is_empty() {
            continue;
        }
        let arguments = read(&args).unwrap_or_else(|| {
            errors.push((calls.len(), args));
            Value::Null
        });
        calls.push(ToolCall { name, arguments });
    }
    (calls, errors)
}

/// A past call's arguments as sent back in the history: chat templates and
/// providers accept only an object there.
pub(crate) fn for_history(arguments: &Value) -> Value {
    if arguments.is_object() {
        arguments.clone()
    } else {
        json!({})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calls(raw: &[(&str, &str)]) -> (Vec<ToolCall>, Vec<(usize, String)>) {
        read_calls(raw.iter().map(|(n, a)| (n.to_string(), a.to_string())))
    }

    #[test]
    fn broken_arguments_are_reported_never_replaced() {
        let cut = r#"{"path": "a.txt", "content": "metade"#;
        let (c, e) = calls(&[
            ("", "{}"),
            ("fs_list", r#"{"path": "."}"#),
            ("fs_write", cut),
            ("shell_run", r#""dir""#),
        ]);
        assert_eq!(c.len(), 3, "the nameless call is dropped");
        assert_eq!(c[0].arguments, json!({"path": "."}));
        assert_eq!(c[1].arguments, Value::Null);
        assert_eq!(
            e,
            vec![(1, cut.to_string()), (2, r#""dir""#.to_string())],
            "indexes point into the calls returned"
        );
    }

    #[test]
    fn a_call_without_arguments_is_not_an_error() {
        for raw in ["", "  ", "null", "{}"] {
            let (c, e) = calls(&[("window_list", raw)]);
            assert_eq!(c[0].arguments, json!({}), "{raw:?}");
            assert!(e.is_empty(), "{raw:?}");
        }
    }

    #[test]
    fn the_history_only_carries_objects() {
        assert_eq!(for_history(&Value::Null), json!({}));
        assert_eq!(for_history(&json!({"a": 1})), json!({"a": 1}));
    }
}
