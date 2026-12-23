//! Maps chat events to remote protocol events. Pure functions; the caller
//! numbers them (`conversation_events`) and fans them out.

use crate::commands::chat::{strip_thinking, ChatEvent};
use buro_agent::AgentEvent;
use buro_conversations::{Message, MessageStatus, Role};
use buro_remote_protocol as rp;
use chrono::{DateTime, Utc};

/// How long a phone may take to answer an approval (the agent's own
/// timeout; after it the action is denied).
pub const APPROVAL_TTL_SECS: i64 = 10 * 60;

pub fn chat_message(m: &Message) -> rp::ChatMessage {
    rp::ChatMessage {
        id: m.id.clone(),
        role: match m.role {
            Role::User => rp::Role::User,
            Role::Assistant => rp::Role::Assistant,
            Role::System | Role::Notice => rp::Role::Notice,
        },
        content: if m.role == Role::Assistant {
            strip_thinking(&m.content)
        } else {
            m.content.clone()
        },
        status: match m.status {
            MessageStatus::Complete => rp::MessageStatus::Complete,
            MessageStatus::Streaming => rp::MessageStatus::Streaming,
            MessageStatus::Error => rp::MessageStatus::Error,
            MessageStatus::Cancelled => rp::MessageStatus::Cancelled,
        },
        created_at: m.created_at,
        meta: m.meta.clone().map(phone_meta),
        details: m
            .execution
            .as_ref()
            .and_then(|e| serde_json::to_value(e).ok()),
    }
}

/// An answer's meta for the phone, which shows only the summary of each step.
/// The lines of the files it changed and what its commands printed stay on
/// this computer (they would also make a long conversation too large to send).
fn phone_meta(mut meta: serde_json::Value) -> serde_json::Value {
    let is_agent = meta.get("type").and_then(|t| t.as_str()) == Some("agent");
    let steps = meta.get_mut("steps").and_then(|s| s.as_array_mut());
    if let (true, Some(steps)) = (is_agent, steps) {
        for step in steps.iter_mut().filter_map(|s| s.as_object_mut()) {
            step.remove("diff");
            step.remove("detail");
        }
    }
    meta
}

pub fn tool_kind(tool: &str) -> rp::ToolKind {
    if tool.starts_with("fs_") {
        rp::ToolKind::Filesystem
    } else if tool.starts_with("shell_") || tool == buro_agent::check::PROJECT_CHECK {
        rp::ToolKind::Terminal
    } else if tool.starts_with("browser_") {
        rp::ToolKind::Browser
    } else if tool == "web_search" {
        rp::ToolKind::Search
    } else if tool.starts_with("web_") {
        rp::ToolKind::Http
    } else if tool.starts_with("mcp_") {
        rp::ToolKind::Mcp
    } else {
        rp::ToolKind::Other
    }
}

pub fn risk(r: buro_permissions::RiskLevel) -> rp::RiskLevel {
    use buro_permissions::RiskLevel as R;
    match r {
        R::ReadOnly => rp::RiskLevel::ReadOnly,
        R::SafeAction => rp::RiskLevel::SafeAction,
        R::Write => rp::RiskLevel::Write,
        R::Destructive => rp::RiskLevel::Destructive,
        R::Privileged => rp::RiskLevel::Privileged,
    }
}

pub fn asset_kind(kind: &str) -> rp::AttachmentKind {
    match kind {
        "image" => rp::AttachmentKind::Image,
        "video" => rp::AttachmentKind::Video,
        "audio" => rp::AttachmentKind::Audio,
        _ => rp::AttachmentKind::Other,
    }
}

/// Approval issued to devices: the nonce they must sign.
#[derive(Debug, Clone)]
pub struct IssuedApproval {
    pub nonce: String,
    pub expires_at: DateTime<Utc>,
}

/// Per-turn mapping state: `Delta` carries no message id, so the id from
/// `Started` is remembered.
#[derive(Default)]
pub struct TurnMapper {
    assistant_id: Option<String>,
}

impl TurnMapper {
    /// Protocol events for one chat event. `issue` creates the nonce of
    /// an approval card. Finished messages with a generated image/video
    /// get an `AssetCreated` first, so the phone can fetch the file.
    pub fn map(
        &mut self,
        ev: &ChatEvent,
        issue: &mut dyn FnMut(&str) -> IssuedApproval,
        asset: &dyn Fn(&str) -> Option<(String, u64)>,
    ) -> Vec<rp::Message> {
        match ev {
            ChatEvent::Started {
                user_message,
                assistant_message_id,
                model,
                ..
            } => {
                self.assistant_id = Some(assistant_message_id.clone());
                vec![rp::Message::TurnStarted {
                    user_message: chat_message(user_message),
                    assistant_message_id: assistant_message_id.clone(),
                    worker: model.clone(),
                }]
            }
            // The phone has no side panels yet.
            ChatEvent::ShowPanel { .. } => vec![],
            ChatEvent::Delta { text } => match &self.assistant_id {
                Some(id) => vec![rp::Message::MessageDelta {
                    message_id: id.clone(),
                    text: text.clone(),
                }],
                None => vec![],
            },
            // The phone reads the stored message again when it reopens the
            // conversation; as TurnCompleted it would end the running turn.
            ChatEvent::MessageUpdated { .. } => vec![],
            ChatEvent::Notice { message } => vec![rp::Message::TurnCompleted {
                message: chat_message(message),
            }],
            ChatEvent::Finished { message } => {
                let mut out = Vec::new();
                let meta = message.meta.as_ref();
                let kind = meta
                    .and_then(|m| m.get("type"))
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                if let Some(asset_id) = meta
                    .and_then(|m| m.get("assetId"))
                    .and_then(|a| a.as_str())
                    .filter(|_| kind == "image" || kind == "video")
                {
                    if let Some((name, size)) = asset(asset_id) {
                        out.push(rp::Message::AssetCreated {
                            asset_id: asset_id.to_string(),
                            message_id: message.id.clone(),
                            kind: asset_kind(kind),
                            name,
                            size,
                            thumbnail: None,
                        });
                    }
                }
                out.push(rp::Message::TurnCompleted {
                    message: chat_message(message),
                });
                out
            }
            ChatEvent::Failed {
                code,
                error,
                message,
            } => vec![rp::Message::TurnFailed {
                code: code.clone(),
                error: error.clone(),
                message: message.as_ref().map(chat_message),
            }],
            ChatEvent::Progress {
                message_id,
                label,
                current,
                total,
            } => vec![rp::Message::ProgressUpdated {
                message_id: message_id.clone(),
                label: label.clone(),
                current: *current,
                total: *total,
            }],
            ChatEvent::Agent { message_id, event } => match event {
                AgentEvent::StepStarted {
                    step_id,
                    tool,
                    summary,
                } => vec![rp::Message::ToolStarted {
                    step_id: step_id.clone(),
                    tool: tool_kind(tool),
                    summary: summary.clone(),
                }],
                AgentEvent::StepCompleted {
                    step_id,
                    ok,
                    summary,
                    ..
                } => vec![rp::Message::ToolCompleted {
                    step_id: step_id.clone(),
                    ok: *ok,
                    summary: summary.clone(),
                }],
                AgentEvent::ApprovalRequired(a) => {
                    let issued = issue(&a.approval_id);
                    vec![rp::Message::ApprovalRequired {
                        approval_id: a.approval_id.clone(),
                        nonce: issued.nonce,
                        action: a.permission.clone(),
                        target: a.target.clone(),
                        risk: risk(a.risk),
                        summary: a.summary.clone(),
                        can_allow_conversation: a.can_allow_conversation,
                        origin: a.origin.clone(),
                        after_injection: a.after_injection,
                        expires_at: issued.expires_at,
                    }]
                }
                AgentEvent::ApprovalResolved {
                    approval_id,
                    allowed,
                } => vec![rp::Message::ApprovalResolved {
                    approval_id: approval_id.clone(),
                    allowed: *allowed,
                }],
                AgentEvent::Text { delta } => vec![rp::Message::MessageDelta {
                    message_id: message_id.clone(),
                    text: delta.clone(),
                }],
                AgentEvent::TextReset => vec![rp::Message::MessageReset {
                    message_id: message_id.clone(),
                }],
            },
        }
    }
}

/// Message id an event belongs to (for compaction of streamed pieces).
pub fn message_id_of(m: &rp::Message) -> Option<&str> {
    match m {
        rp::Message::TurnStarted {
            assistant_message_id,
            ..
        } => Some(assistant_message_id),
        rp::Message::MessageDelta { message_id, .. }
        | rp::Message::MessageReset { message_id }
        | rp::Message::ProgressUpdated { message_id, .. }
        | rp::Message::AssetCreated { message_id, .. } => Some(message_id),
        rp::Message::TurnCompleted { message } => Some(&message.id),
        rp::Message::TurnFailed {
            message: Some(m), ..
        } => Some(&m.id),
        _ => None,
    }
}

/// Wire name of an event (`"MessageDelta"`), as stored in `kind`.
pub fn kind_of(m: &rp::Message) -> String {
    serde_json::to_value(m)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(String::from))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, role: Role, content: &str, meta: Option<serde_json::Value>) -> Message {
        Message {
            id: id.into(),
            conversation_id: "c".into(),
            role,
            content: content.into(),
            status: MessageStatus::Complete,
            created_at: Utc::now(),
            execution: None,
            meta,
        }
    }

    fn issued(_: &str) -> IssuedApproval {
        IssuedApproval {
            nonce: "n".into(),
            expires_at: Utc::now(),
        }
    }

    #[test]
    fn a_mid_turn_message_update_does_not_end_the_phone_turn() {
        let mut m = TurnMapper::default();
        let none = |_: &str| None;
        let user = msg("u-1", Role::User, "ouça", None);
        let out = m.map(
            &ChatEvent::MessageUpdated { message: user },
            &mut issued,
            &none,
        );
        assert!(out.is_empty());
    }

    #[test]
    fn deltas_need_the_started_message_id() {
        let mut m = TurnMapper::default();
        let none = |_: &str| None;
        assert!(m
            .map(&ChatEvent::Delta { text: "a".into() }, &mut issued, &none)
            .is_empty());
        m.assistant_id = Some("a-1".into());
        let out = m.map(&ChatEvent::Delta { text: "Oi".into() }, &mut issued, &none);
        assert_eq!(
            out,
            vec![rp::Message::MessageDelta {
                message_id: "a-1".into(),
                text: "Oi".into()
            }]
        );
    }

    #[test]
    fn agent_steps_and_approvals_map_to_protocol_events() {
        let mut m = TurnMapper::default();
        let none = |_: &str| None;
        let agent = |event| ChatEvent::Agent {
            message_id: "a-1".into(),
            event,
        };
        let out = m.map(
            &agent(AgentEvent::StepStarted {
                step_id: "s".into(),
                tool: "shell_run".into(),
                summary: "Rodando".into(),
            }),
            &mut issued,
            &none,
        );
        assert!(matches!(
            out[0],
            rp::Message::ToolStarted {
                tool: rp::ToolKind::Terminal,
                ..
            }
        ));
        assert_eq!(tool_kind("project_check"), rp::ToolKind::Terminal);
        let out = m.map(
            &agent(AgentEvent::ApprovalRequired(buro_agent::ApprovalRequest {
                approval_id: "ap".into(),
                permission: "filesystem.delete".into(),
                risk: buro_permissions::RiskLevel::Destructive,
                target: "C:/x".into(),
                summary: "Apagar x".into(),
                can_allow_conversation: false,
                origin: "BURO".into(),
                after_injection: true,
                diff: Some("+segredo".into()),
            })),
            &mut issued,
            &none,
        );
        match &out[0] {
            rp::Message::ApprovalRequired {
                approval_id,
                nonce,
                risk,
                summary,
                after_injection,
                ..
            } => {
                assert!(after_injection);
                assert_eq!(approval_id, "ap");
                assert_eq!(nonce, "n");
                assert_eq!(*risk, rp::RiskLevel::Destructive);
                assert_eq!(summary, "Apagar x");
            }
            other => panic!("unexpected {other:?}"),
        }
        // The lines of the file stay on this computer.
        assert!(!format!("{out:?}").contains("segredo"));
        let out = m.map(&agent(AgentEvent::TextReset), &mut issued, &none);
        assert_eq!(kind_of(&out[0]), "MessageReset");
        assert_eq!(message_id_of(&out[0]), Some("a-1"));
    }

    /// The diff of a step and the text its command printed stay on this
    /// computer, whether the answer ended well or not.
    #[test]
    fn a_finished_answer_leaves_the_files_lines_here() {
        let mut m = TurnMapper::default();
        let none = |_: &str| None;
        let answer = || {
            let meta = serde_json::json!({
                "type": "agent", "status": "done", "durationMs": 5,
                "steps": [{
                    "stepId": "s1", "tool": "fs_edit", "summary": "Editou a.env",
                    "ok": true, "decision": "allowed", "images": ["as-1"],
                    "detail": "ok: a.env\n1\tsegredo", "diff": "+segredo",
                }, {
                    "stepId": "s2", "tool": "shell_run", "ok": false, "exitCode": 1,
                    "summary": "Comando terminou com código 1", "detail": "segredo",
                }],
            });
            msg("a-1", Role::Assistant, "Pronto", Some(meta))
        };
        for ev in [
            ChatEvent::Finished { message: answer() },
            ChatEvent::Failed {
                code: "model".into(),
                error: "parou".into(),
                message: Some(answer()),
            },
        ] {
            let out = m.map(&ev, &mut issued, &none);
            let sent = serde_json::to_value(&out[0]).unwrap();
            assert!(!sent.to_string().contains("segredo"), "{sent}");
            let steps = &sent["payload"]["message"]["meta"]["steps"];
            assert_eq!(
                steps[0],
                serde_json::json!({
                    "stepId": "s1", "tool": "fs_edit", "summary": "Editou a.env",
                    "ok": true, "decision": "allowed", "images": ["as-1"],
                })
            );
            assert_eq!(steps[1]["exitCode"], 1);
            assert_eq!(steps[1]["ok"], false);
        }
        // The card of another kind of answer goes as it is.
        let meta = serde_json::json!({"type": "research", "steps": [{"detail": "página"}]});
        let sent = chat_message(&msg("a-2", Role::Assistant, "x", Some(meta.clone())));
        assert_eq!(sent.meta, Some(meta));
    }

    #[test]
    fn generated_images_announce_the_asset_first() {
        let mut m = TurnMapper::default();
        let meta = serde_json::json!({"type": "image", "assetId": "as-1"});
        let fin = ChatEvent::Finished {
            message: msg("a-2", Role::Assistant, "Pronto", Some(meta)),
        };
        let asset = |id: &str| (id == "as-1").then(|| ("gato.png".to_string(), 1234));
        let out = m.map(&fin, &mut issued, &asset);
        assert!(matches!(
            &out[0],
            rp::Message::AssetCreated {
                size: 1234,
                kind: rp::AttachmentKind::Image,
                ..
            }
        ));
        assert!(matches!(&out[1], rp::Message::TurnCompleted { .. }));
        let notice = ChatEvent::Notice {
            message: msg("n", Role::Notice, "Lembrete criado", None),
        };
        let out = m.map(&notice, &mut issued, &asset);
        assert!(
            matches!(&out[0], rp::Message::TurnCompleted { message } if message.role == rp::Role::Notice)
        );
    }
}
