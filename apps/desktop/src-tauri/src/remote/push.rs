//! Push notifications for phones that are not connected right now (the
//! app is closed or in the background). Sent through the Expo push service
//! (FCM on Android, APNs on iPhone) only to phones that registered a token.
//! The text is generic: no conversation content leaves the computer.

use super::{config, lock};
use crate::state::AppState;
use buro_remote_protocol::Message;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

const EXPO_PUSH_URL: &str = "https://exp.host/--/api/v2/push/send";
/// At most one notification per conversation and kind in this window.
const DEDUP: Duration = Duration::from_secs(30);

/// What a phone may be told, without content.
pub fn notification_for(m: &Message) -> Option<(&'static str, &'static str)> {
    match m {
        Message::ApprovalRequired { .. } => Some((
            "BURO precisa da sua autorização",
            "Abra o app para autorizar ou negar a ação no computador.",
        )),
        Message::TurnCompleted { message } => match message.role {
            buro_remote_protocol::Role::Assistant => Some((
                "Resposta pronta",
                "O BURO terminou de responder no computador.",
            )),
            buro_remote_protocol::Role::Notice
                if message
                    .meta
                    .as_ref()
                    .and_then(|m| m.get("type"))
                    .and_then(|t| t.as_str())
                    == Some("task") =>
            {
                Some((
                    "Lembrete do BURO",
                    "Você tem um lembrete. Abra o app para ver.",
                ))
            }
            _ => None,
        },
        Message::TurnFailed { .. } => Some((
            "O BURO não conseguiu terminar",
            "Abra o app para ver o que houve.",
        )),
        _ => None,
    }
}

pub fn valid_token(token: &str) -> bool {
    (token.starts_with("ExponentPushToken[") || token.starts_with("ExpoPushToken["))
        && token.ends_with(']')
        && token.len() < 200
}

#[derive(Default)]
pub struct PushState {
    last: HashMap<String, Instant>,
}

/// Sends `m`'s notification to every phone with a token that is offline.
pub fn maybe_notify(app: &AppHandle, conversation_id: &str, m: &Message) {
    let Some((title, body)) = notification_for(m) else {
        return;
    };
    let state = app.state::<AppState>();
    let online = lock(&state.remote.online).clone();
    let Ok(cfg) = config(&state) else { return };
    let tokens: Vec<String> = cfg
        .devices
        .iter()
        .filter(|d| !online.contains(&d.device_id))
        .filter_map(|d| d.push_token.clone())
        .collect();
    if tokens.is_empty() {
        return;
    }
    {
        let mut push = lock(&state.remote.push);
        let key = format!("{conversation_id}/{title}");
        if push.last.get(&key).is_some_and(|t| t.elapsed() < DEDUP) {
            return;
        }
        push.last.insert(key, Instant::now());
        push.last.retain(|_, t| t.elapsed() < DEDUP);
    }
    let messages: Vec<serde_json::Value> = tokens
        .iter()
        .map(|to| {
            serde_json::json!({
                "to": to,
                "title": title,
                "body": body,
                "sound": "default",
                "priority": "high",
                "data": { "conversationId": conversation_id },
            })
        })
        .collect();
    let http = state.http.clone();
    tauri::async_runtime::spawn(async move {
        match http.post(EXPO_PUSH_URL).json(&messages).send().await {
            Ok(r) if r.status().is_success() => {}
            Ok(r) => tracing::warn!(status = %r.status(), "push not accepted"),
            Err(e) => tracing::warn!(error = %e, "push failed"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use buro_remote_protocol::{ChatMessage, MessageStatus, Role};

    fn msg(role: Role, meta: Option<serde_json::Value>) -> Message {
        Message::TurnCompleted {
            message: ChatMessage {
                id: "m".into(),
                role,
                content: "segredo".into(),
                status: MessageStatus::Complete,
                created_at: chrono::Utc::now(),
                meta,
                details: None,
            },
        }
    }

    #[test]
    fn notifications_carry_no_content() {
        let (t, b) = notification_for(&msg(Role::Assistant, None)).unwrap();
        assert!(!t.contains("segredo") && !b.contains("segredo"));
        assert!(notification_for(&msg(
            Role::Notice,
            Some(serde_json::json!({"type": "task"}))
        ))
        .is_some());
        assert!(notification_for(&msg(Role::Notice, None)).is_none());
        assert!(notification_for(&Message::Pong).is_none());
        assert!(valid_token("ExponentPushToken[abc]"));
        assert!(!valid_token("https://evil"));
    }
}
