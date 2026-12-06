use super::*;
use chrono::TimeZone;

fn ts() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, 29, 12, 0, 0)
        .single()
        .unwrap()
}

fn env(message: Message) -> Envelope {
    Envelope {
        v: 1,
        message_id: "m-1".into(),
        device_id: "dev_1".into(),
        host_id: "host_1".into(),
        conversation_id: None,
        turn_id: None,
        seq: None,
        ts: ts(),
        message,
    }
}

fn msg(id: &str, role: Role, content: &str) -> ChatMessage {
    ChatMessage {
        id: id.into(),
        role,
        content: content.into(),
        status: MessageStatus::Complete,
        created_at: ts(),
        meta: None,
        details: None,
    }
}

/// Canonical examples shared with `packages/protocol` (TypeScript). The
/// TS tests parse these files; if a Rust type changes, regenerate them
/// with `BURO_UPDATE_FIXTURES=1 cargo test -p buro-remote-protocol` and
/// update the TS schema in the same commit.
fn fixtures() -> Vec<(&'static str, Envelope)> {
    vec![
        (
            "hello",
            env(Message::Hello {
                versions: vec![1],
                device_name: "Lucas iPhone".into(),
                app_version: "0.1.0".into(),
            }),
        ),
        (
            "welcome",
            env(Message::Welcome {
                version: 1,
                host: HostInfo {
                    host_name: "Notebook-Lucas".into(),
                    app_version: "0.2.0".into(),
                    capabilities: vec!["CHAT".into(), "IMAGE_GENERATION".into()],
                    active_turns: 0,
                },
            }),
        ),
        (
            "turn_request",
            env(Message::TurnRequest {
                client_turn_id: "ct-1".into(),
                conversation_id: Some("c-1".into()),
                text: "Olá".into(),
                attachments: vec![AttachmentRef {
                    upload_id: "u-1".into(),
                    name: "foto.jpg".into(),
                    kind: AttachmentKind::Image,
                    size: 1024,
                }],
                model: None,
            }),
        ),
        (
            "turn_started",
            env(Message::TurnStarted {
                user_message: msg("u-m", Role::User, "Olá"),
                assistant_message_id: "a-m".into(),
                worker: "Qwen 3.8".into(),
            })
            .in_conversation("c-1", Some("t-1"))
            .with_seq(41),
        ),
        (
            "message_delta",
            env(Message::MessageDelta {
                message_id: "a-m".into(),
                text: "Oi".into(),
            })
            .in_conversation("c-1", Some("t-1"))
            .with_seq(42),
        ),
        (
            "install_required",
            env(Message::InstallRequired {
                pending_id: "p-1".into(),
                capability: "IMAGE_GENERATION".into(),
                message: msg(
                    "n-1",
                    Role::Notice,
                    "Para criar imagens preciso de um modelo.",
                ),
                options: vec![InstallOption {
                    install_ref: "sdcpp:z-image-turbo/q4_k".into(),
                    model_name: "Z-Image Turbo".into(),
                    rating: "excellent".into(),
                    download_size: 6_696_835_812,
                    recommended: true,
                }],
            })
            .in_conversation("c-1", Some("t-2"))
            .with_seq(50),
        ),
        (
            "approval_required",
            env(Message::ApprovalRequired {
                approval_id: "ap-1".into(),
                nonce: "n0nce".into(),
                action: "filesystem.delete".into(),
                target: "C:\\Users\\Lucas\\arquivo.zip".into(),
                risk: RiskLevel::Destructive,
                summary: "Apagar o arquivo arquivo.zip".into(),
                can_allow_conversation: false,
                origin: "BURO".into(),
                after_injection: false,
                expires_at: ts(),
            })
            .in_conversation("c-1", Some("t-3"))
            .with_seq(60),
        ),
        (
            "tool_started",
            env(Message::ToolStarted {
                step_id: "s-1".into(),
                tool: ToolKind::Browser,
                summary: "Abrindo página da NVIDIA…".into(),
            })
            .in_conversation("c-1", Some("t-3"))
            .with_seq(55),
        ),
        ("ping", env(Message::Ping)),
        (
            "call",
            env(Message::Call {
                call_id: "c-9".into(),
                method: RemoteMethod::UpdateSettings,
                args: serde_json::json!({ "internet": "full" }),
                user_verified: true,
            }),
        ),
        (
            "call_result",
            env(Message::CallResult {
                call_id: "c-9".into(),
                ok: false,
                result: None,
                code: Some("permission_denied".into()),
                error: Some("Permita em Configurações → Conexões no computador.".into()),
            }),
        ),
        (
            "pairing_status",
            env(Message::PairingStatus {
                state: PairingState::Waiting,
                detail: None,
            }),
        ),
        (
            "approval_resolved",
            env(Message::ApprovalResolved {
                approval_id: "ap-1".into(),
                allowed: true,
            })
            .in_conversation("c-1", Some("t-3"))
            .with_seq(61),
        ),
        (
            "asset_error",
            env(Message::Error {
                code: "asset".into(),
                message: "O arquivo não está mais no computador.".into(),
                asset_id: Some("as-1".into()),
            }),
        ),
        (
            "message_reset",
            env(Message::MessageReset {
                message_id: "a-m".into(),
            })
            .in_conversation("c-1", Some("t-3"))
            .with_seq(62),
        ),
    ]
}

#[test]
fn fixtures_roundtrip_and_match_disk() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/protocol/fixtures");
    let update = std::env::var("BURO_UPDATE_FIXTURES").is_ok();
    for (name, e) in fixtures() {
        let json = serde_json::to_string_pretty(&e).unwrap();
        let back = Envelope::decode(&json).unwrap();
        assert_eq!(back, e, "{name} roundtrip");
        let path = dir.join(format!("{name}.json"));
        if update {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, format!("{json}\n")).unwrap();
        } else {
            let disk = std::fs::read_to_string(&path).unwrap_or_else(|_| {
                panic!("missing fixture {name}; run with BURO_UPDATE_FIXTURES=1")
            });
            let disk_env = Envelope::decode(&disk).unwrap();
            assert_eq!(disk_env, e, "fixture {name} is stale");
        }
    }
}

#[test]
fn wire_shape_is_flat_with_type_and_payload() {
    let v: serde_json::Value = serde_json::from_str(
        &env(Message::Ack {
            conversation_id: "c".into(),
            seq: 3,
        })
        .encode()
        .unwrap(),
    )
    .unwrap();
    assert_eq!(v["type"], "Ack");
    assert_eq!(v["payload"]["conversationId"], "c");
    assert_eq!(v["messageId"], "m-1");
    assert!(v.get("seq").is_none(), "absent optionals are omitted");
    let p: serde_json::Value = serde_json::from_str(&env(Message::Ping).encode().unwrap()).unwrap();
    assert_eq!(p["type"], "Ping");
}

#[test]
fn rejects_unknown_versions_and_oversize() {
    let mut e = env(Message::Ping);
    e.v = 99;
    let s = serde_json::to_string(&e).unwrap();
    assert_eq!(
        Envelope::decode(&s),
        Err(ProtocolError::UnsupportedVersion(99))
    );
    assert!(matches!(
        Envelope::decode(&"x".repeat(MAX_ENVELOPE_BYTES + 1)),
        Err(ProtocolError::TooLarge(_))
    ));
    assert!(matches!(
        Envelope::decode("{}"),
        Err(ProtocolError::Malformed(_))
    ));
}

#[test]
fn unknown_message_type_is_malformed() {
    let s = r#"{"v":1,"messageId":"x","deviceId":"d","hostId":"h","ts":"2026-10-29T12:00:00Z","type":"RunShell","payload":{"cmd":"rm -rf /"}}"#;
    assert!(matches!(
        Envelope::decode(s),
        Err(ProtocolError::Malformed(_))
    ));
}

#[test]
fn negotiation() {
    assert_eq!(negotiate(&[1]), Some(1));
    assert_eq!(negotiate(&[2, 1]), Some(1));
    assert_eq!(negotiate(&[7]), None);
}

#[test]
fn direction_and_sensitivity() {
    assert!(Message::Ping.is_device_command());
    assert!(!Message::Pong.is_device_command());
    let shot = Message::BrowserScreenshot {
        step_id: "s".into(),
        asset_id: "a".into(),
        thumbnail: String::new(),
        url: None,
    };
    assert!(shot.is_sensitive());
    assert!(shot.is_sequenced_event());
    assert!(!shot.is_device_command());
    assert!(RiskLevel::Destructive.requires_biometrics());
    assert!(!RiskLevel::Write.requires_biometrics());
}

#[test]
fn approval_payload_binds_decision() {
    let a = approval_signing_payload("ap", "n", ApprovalDecision::Allow);
    let d = approval_signing_payload("ap", "n", ApprovalDecision::Deny);
    assert_ne!(a, d);
    assert!(String::from_utf8(a)
        .unwrap()
        .starts_with("buro-approval-v1\n"));
}

#[test]
fn reorder_buffer_dedups_and_orders() {
    let mut b = ReorderBuffer::new(10, 64);
    assert!(b.push(10, "old").is_empty(), "already delivered");
    assert!(b.push(12, "b").is_empty(), "gap waits");
    assert!(b.has_gap());
    assert_eq!(b.push(11, "a"), vec![(11, "a"), (12, "b")]);
    assert!(b.push(12, "dup").is_empty(), "duplicate dropped");
    assert_eq!(b.push(13, "c"), vec![(13, "c")]);
    assert_eq!(b.last_delivered(), 13);
}

#[test]
fn reorder_buffer_is_bounded() {
    let mut b = ReorderBuffer::new(0, 2);
    b.push(5, 5);
    b.push(6, 6);
    // Full: a farther event is dropped, a nearer one evicts the farthest.
    assert!(b.push(9, 9).is_empty());
    b.push(3, 3);
    assert_eq!(b.push(1, 1), vec![(1, 1)]);
    assert_eq!(b.push(2, 2), vec![(2, 2), (3, 3)]);
}

#[test]
fn idempotency_returns_original() {
    let mut c = IdempotencyCache::new(2);
    assert_eq!(c.insert("ct-1", "turn-A"), None);
    assert_eq!(c.insert("ct-1", "turn-B"), Some("turn-A"));
    c.insert("ct-2", "x");
    c.insert("ct-3", "y");
    assert_eq!(c.get("ct-1"), None, "evicted beyond capacity");
    assert_eq!(c.get("ct-3"), Some("y"));
}
