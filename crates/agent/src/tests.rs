use super::*;
use buro_permissions::Permission;
use serde_json::json;
use std::sync::Mutex as StdMutex;

/// Scripted model: returns the queued outcomes in order.
struct Script(StdMutex<Vec<ToolChatOutcome>>);

#[async_trait]
impl Llm for Script {
    async fn step(
        &self,
        _m: &[AgentMessage],
        _t: &[ToolSpec],
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        _c: CancellationToken,
    ) -> RuntimeResult<ToolChatOutcome> {
        let next = self.0.lock().unwrap().remove(0);
        if !next.content.is_empty() {
            on_delta(&next.content);
        }
        Ok(next)
    }
}

fn call(name: &str, args: serde_json::Value) -> ToolChatOutcome {
    ToolChatOutcome {
        tool_calls: vec![ToolCall {
            name: name.into(),
            arguments: args,
        }],
        ..Default::default()
    }
}

fn answer(text: &str) -> ToolChatOutcome {
    ToolChatOutcome {
        content: text.into(),
        ..Default::default()
    }
}

struct Fixed(ApprovalAnswer, StdMutex<u32>);
#[async_trait]
impl Approver for Fixed {
    async fn approve(&self, _r: ApprovalRequest) -> ApprovalAnswer {
        *self.1.lock().unwrap() += 1;
        self.0
    }
}

fn ctx(home: &std::path::Path) -> ToolContext {
    ToolContext {
        home: home.to_path_buf(),
        internet: InternetLevel::Off,
        search: Vec::new(),
        use_trash: false,
        artifacts_dir: home.join(".buro-artifacts"),
        vision: false,
        browser: None,
    }
}

fn engine() -> StdMutex<PermissionsEngine> {
    let mut p = PermissionsEngine::new();
    p.grant(
        &PermissionRequest {
            permission: Permission::FilesystemRead,
            conversation_id: None,
            target: String::new(),
        },
        GrantScope::Always,
    )
    .unwrap();
    StdMutex::new(p)
}

async fn run(
    script: Vec<ToolChatOutcome>,
    approver: &dyn Approver,
    tool_ctx: &ToolContext,
    perms: &StdMutex<PermissionsEngine>,
) -> (AgentRun, Vec<AgentEvent>) {
    let events = StdMutex::new(Vec::new());
    let tools = default_tools();
    let on_event = |e: AgentEvent| events.lock().unwrap().push(e);
    let on_audit = |_: &str, _: &str, _: &str| {};
    let r = run_agent(
        &Script(StdMutex::new(script)),
        AgentContext {
            tools: &tools,
            tool_ctx,
            permissions: perms,
            conversation_id: "c1",
            approver,
            on_event: &on_event,
            on_audit: &on_audit,
            max_steps: 6,
        },
        vec![AgentMessage::new("user", "x")],
        CancellationToken::new(),
    )
    .await
    .unwrap();
    (r, events.into_inner().unwrap())
}

/// Acceptance scenario E: deleting needs confirmation; without it nothing
/// is removed.
#[tokio::test]
async fn delete_without_confirmation_keeps_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("arquivo.zip");
    std::fs::write(&f, b"x").unwrap();
    let deny = Fixed(ApprovalAnswer::Deny, StdMutex::new(0));
    let (r, events) = run(
        vec![
            call("fs_delete", json!({"path": f.display().to_string()})),
            answer("Ok, não apaguei."),
        ],
        &deny,
        &ctx(dir.path()),
        &engine(),
    )
    .await;
    assert!(f.exists(), "file must survive a denied delete");
    assert_eq!(*deny.1.lock().unwrap(), 1, "user was asked");
    assert_eq!(r.steps[0].decision, "denied_by_user");
    assert!(events.iter().any(|e| matches!(e, AgentEvent::ApprovalRequired(a) if a.risk == RiskLevel::Destructive && !a.can_allow_conversation)));
    assert!(r.answer.starts_with("Não fiz nada"), "{}", r.answer);
}

/// The user's permission mode approves without a card; the audit says so.
#[tokio::test]
async fn permission_mode_approves_and_is_audited() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("novo.txt");
    let auto = Fixed(ApprovalAnswer::AllowedByMode, StdMutex::new(0));
    let (r, _) = run(
        vec![
            call(
                "fs_write",
                json!({"path": f.display().to_string(), "content": "oi"}),
            ),
            answer("Criei."),
        ],
        &auto,
        &ctx(dir.path()),
        &engine(),
    )
    .await;
    assert!(f.exists());
    assert_eq!(r.steps[0].decision, "approved_by_mode");
}

/// After a "no", the agent stops instead of trying the same thing another
/// way (a small model answered a denied folder delete with "let's delete the
/// files one by one").
#[tokio::test]
async fn a_denied_action_ends_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, b"x").unwrap();
    std::fs::write(&b, b"y").unwrap();
    let deny = Fixed(ApprovalAnswer::Deny, StdMutex::new(0));
    let (r, _) = run(
        vec![
            call("fs_delete", json!({"path": a.display().to_string()})),
            call("fs_delete", json!({"path": b.display().to_string()})),
            answer("Apaguei um por um."),
        ],
        &deny,
        &ctx(dir.path()),
        &engine(),
    )
    .await;
    assert_eq!(*deny.1.lock().unwrap(), 1, "asked once, then stopped");
    assert!(a.exists() && b.exists());
    assert_eq!(r.stopped_reason.as_deref(), Some("denied_by_user"));
    assert!(r.answer.starts_with("Não fiz nada"), "{}", r.answer);
}

#[tokio::test]
async fn delete_with_confirmation_removes_and_asks_every_time() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, b"x").unwrap();
    std::fs::write(&b, b"y").unwrap();
    // Even "allow for this conversation" is downgraded to once for deletes.
    let allow = Fixed(ApprovalAnswer::AllowConversation, StdMutex::new(0));
    let (r, _) = run(
        vec![
            call("fs_delete", json!({"path": a.display().to_string()})),
            call("fs_delete", json!({"path": b.display().to_string()})),
            answer("feito"),
        ],
        &allow,
        &ctx(dir.path()),
        &engine(),
    )
    .await;
    assert!(!a.exists() && !b.exists());
    assert_eq!(*allow.1.lock().unwrap(), 2, "asked for each delete");
    assert!(r.steps.iter().all(|s| s.ok));
}

#[tokio::test]
async fn reads_run_without_asking_and_writes_ask_once_per_conversation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("nota.txt"), "olá").unwrap();
    let allow = Fixed(ApprovalAnswer::AllowConversation, StdMutex::new(0));
    let perms = engine();
    let (r, _) = run(
        vec![
            call("fs_list", json!({"path": "~"})),
            call("fs_read", json!({"path": "nota.txt"})),
            call("fs_write", json!({"path": "saida/a.md", "content": "# A"})),
            call("fs_write", json!({"path": "saida/b.md", "content": "# B"})),
            answer("pronto"),
        ],
        &allow,
        &ctx(dir.path()),
        &perms,
    )
    .await;
    assert_eq!(
        *allow.1.lock().unwrap(),
        1,
        "write asked once, then allowed for the conversation"
    );
    assert!(r.steps[1].detail.contains("olá"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("saida").join("b.md")).unwrap(),
        "# B"
    );
}

#[tokio::test]
async fn writes_outside_home_and_to_secrets_are_refused_without_running() {
    let dir = tempfile::tempdir().unwrap();
    let allow = Fixed(ApprovalAnswer::AllowOnce, StdMutex::new(0));
    let outside = if cfg!(windows) {
        r"C:\Windows\buro.txt"
    } else {
        "/etc/buro.txt"
    };
    let (r, _) = run(
        vec![
            call("fs_write", json!({"path": outside, "content": "x"})),
            call("fs_read", json!({"path": "~/.ssh/id_ed25519"})),
            call("rm_rf", json!({})),
            answer("não deu"),
        ],
        &allow,
        &ctx(dir.path()),
        &engine(),
    )
    .await;
    assert_eq!(
        *allow.1.lock().unwrap(),
        0,
        "invalid calls never reach the user"
    );
    assert!(r.steps.iter().all(|s| !s.ok && s.decision == "invalid"));
}

#[tokio::test]
async fn web_tools_respect_internet_setting() {
    let dir = tempfile::tempdir().unwrap();
    let allow = Fixed(ApprovalAnswer::AllowOnce, StdMutex::new(0));
    let (r, _) = run(
        vec![
            call("web_search", json!({"query": "driver nvidia"})),
            answer("sem internet"),
        ],
        &allow,
        &ctx(dir.path()),
        &engine(),
    )
    .await;
    assert!(r.steps[0].summary.contains("internet está desligada"));
}

#[tokio::test]
async fn shell_runs_only_after_approval() {
    let dir = tempfile::tempdir().unwrap();
    let deny = Fixed(ApprovalAnswer::Deny, StdMutex::new(0));
    let marker = dir.path().join("marker.txt");
    let cmd = if cfg!(windows) {
        format!("Set-Content -Path '{}' -Value x", marker.display())
    } else {
        format!("echo x > '{}'", marker.display())
    };
    let (_, events) = run(
        vec![call("shell_run", json!({"command": cmd})), answer("ok")],
        &deny,
        &ctx(dir.path()),
        &engine(),
    )
    .await;
    assert!(!marker.exists(), "denied command must not run");
    assert!(events
        .iter()
        .any(|e| matches!(e, AgentEvent::ApprovalRequired(a) if a.target.contains("marker.txt"))));
}

#[tokio::test]
async fn stops_at_max_steps() {
    let dir = tempfile::tempdir().unwrap();
    let allow = Fixed(ApprovalAnswer::AllowOnce, StdMutex::new(0));
    let script: Vec<_> = (0..6)
        .map(|_| call("fs_list", json!({"path": "~"})))
        .collect();
    let (r, _) = run(script, &allow, &ctx(dir.path()), &engine()).await;
    assert_eq!(r.stopped_reason.as_deref(), Some("max_steps"));
    assert_eq!(r.steps.len(), 6);
}

#[tokio::test]
async fn browser_needs_full_internet_and_clicks_ask() {
    let dir = tempfile::tempdir().unwrap();
    let allow = Fixed(ApprovalAnswer::AllowOnce, StdMutex::new(0));
    let (r, _) = run(
        vec![
            call("browser_open", json!({"url": "https://example.com"})),
            answer("ok"),
        ],
        &allow,
        &ctx(dir.path()),
        &engine(),
    )
    .await;
    assert!(!r.steps[0].ok && r.steps[0].decision == "invalid");
    assert_eq!(*allow.1.lock().unwrap(), 0);
    let mut p = buro_permissions::PermissionsEngine::new();
    let req = PermissionRequest {
        permission: Permission::BrowserInput,
        conversation_id: Some("c".into()),
        target: "x".into(),
    };
    assert_eq!(p.evaluate(&req), buro_permissions::Decision::Ask);
    assert!(p.grant(&req, GrantScope::Conversation).is_ok());
}

/// A small model that "analyses" a page it never opened: when every tool
/// failed, the answer is the real failure, not the model's text.
#[tokio::test]
async fn failed_tools_never_get_an_invented_answer() {
    let dir = tempfile::tempdir().unwrap();
    let allow = Fixed(ApprovalAnswer::AllowOnce, StdMutex::new(0));
    let (r, events) = run(
        vec![
            call("web_fetch", json!({"url": "https://www.iptvburo.com"})),
            answer("Análise do site: o site tem um design limpo."),
        ],
        &allow,
        &ctx(dir.path()),
        &engine(),
    )
    .await;
    assert!(!r.answer.contains("design limpo"), "{}", r.answer);
    assert!(r.answer.starts_with("Não consegui concluir"));
    assert_eq!(r.stopped_reason.as_deref(), Some("all_tools_failed"));
    assert!(matches!(events.last(), Some(AgentEvent::Text { .. })));
}

#[test]
fn installing_software_always_needs_the_install_permission() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = ctx(dir.path());
    // Offline: nothing to download from.
    assert!(tools::AppInstall
        .intent(&json!({"id": "VideoLAN.VLC"}), &c)
        .is_err());
    c.internet = InternetLevel::Limited;
    if cfg!(windows) {
        let i = tools::AppInstall
            .intent(&json!({"id": "VideoLAN.VLC"}), &c)
            .unwrap();
        assert_eq!(i.permission, Permission::SoftwareInstall);
        // Above "Autorizar tudo" (destructive): it asks every time.
        assert!(i.permission.risk() > buro_permissions::RiskLevel::Destructive);
        for bad in ["vlc", "a..b", "x; rm -rf /", "-Evil.Id", "Foo.Bar & calc"] {
            assert!(
                tools::AppInstall.intent(&json!({"id": bad}), &c).is_err(),
                "{bad}"
            );
        }
    }
    // The same install through the terminal is not a plain command.
    for cmd in [
        "winget install Mozilla.Firefox",
        r"msiexec /i C:\x.msi /qn",
        r"Start-Process .\setup.exe",
        "Install-Module Foo",
    ] {
        let i = tools::ShellRun
            .intent(&json!({ "command": cmd }), &c)
            .unwrap();
        assert_eq!(i.permission, Permission::SoftwareInstall, "{cmd}");
    }
    let i = tools::ShellRun
        .intent(&json!({"command": "Get-ChildItem"}), &c)
        .unwrap();
    assert_eq!(i.permission, Permission::ShellExecute);
}
