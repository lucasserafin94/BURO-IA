use super::*;
use buro_agent::{ApprovalAnswer, ApprovalRequest, Approver};
use std::sync::atomic::{AtomicUsize, Ordering};

const BURO: u32 = 4242;

fn win(handle: isize, pid: u32, title: &str, process: &str) -> WindowInfo {
    WindowInfo {
        handle,
        pid,
        title: title.into(),
        process: process.into(),
    }
}

fn notepad() -> WindowInfo {
    win(10, 100, "Sem título - Bloco de Notas", "notepad.exe")
}

fn open_windows() -> Vec<WindowInfo> {
    vec![
        win(1, BURO, "BURO", "buro-desktop.exe"),
        notepad(),
        win(20, 200, "Relatório.docx - Word", "WINWORD.EXE"),
        win(30, 300, "Caixa de entrada - Outlook", "olk.exe"),
        win(31, 301, "Planilha - Excel", "EXCEL.EXE"),
        win(32, 302, "Planilha antiga - Excel", "EXCEL.EXE"),
    ]
}

/// A desktop that records what it was asked to do.
#[derive(Default)]
struct Fake {
    windows: Vec<WindowInfo>,
    /// What `foreground` answers, in order; the last one repeats. Empty:
    /// the window last focused.
    front: Mutex<Vec<Option<WindowInfo>>>,
    focused: Mutex<Option<WindowInfo>>,
    /// Focus requests do nothing (Windows refused).
    refuse_focus: bool,
    password: bool,
    /// The focused field turns into a password box from this check on
    /// (1-based count of `focused_is_password` calls).
    password_from_check: Option<usize>,
    password_checks: AtomicUsize,
    /// The window's program runs as administrator.
    elevated: bool,
    typed: Mutex<String>,
    combos: Mutex<Vec<Combo>>,
    clipboard: Mutex<Option<String>>,
    closed: Mutex<Vec<isize>>,
    shown: Mutex<Vec<(isize, ShowCommand)>>,
    shot: Option<Bgra>,
}

impl Desktop for Fake {
    fn windows(&self) -> Vec<WindowInfo> {
        self.windows.clone()
    }
    fn foreground(&self) -> Option<WindowInfo> {
        let mut f = self.front.lock().unwrap();
        match f.len() {
            0 => self.focused.lock().unwrap().clone(),
            1 => f[0].clone(),
            _ => f.remove(0),
        }
    }
    fn focus(&self, w: &WindowInfo) -> Result<(), ComputerError> {
        if !self.refuse_focus {
            *self.focused.lock().unwrap() = Some(w.clone());
        }
        Ok(())
    }
    fn show(&self, w: &WindowInfo, cmd: ShowCommand) -> Result<(), ComputerError> {
        self.shown.lock().unwrap().push((w.handle, cmd));
        Ok(())
    }
    fn close(&self, w: &WindowInfo) -> Result<(), ComputerError> {
        self.closed.lock().unwrap().push(w.handle);
        Ok(())
    }
    fn focused_is_password(&self, _w: &WindowInfo) -> bool {
        let n = self.password_checks.fetch_add(1, Ordering::SeqCst) + 1;
        self.password || self.password_from_check.is_some_and(|from| n >= from)
    }
    fn above_buro(&self, _w: &WindowInfo) -> bool {
        self.elevated
    }
    fn send_text(&self, text: &str) -> Result<(), ComputerError> {
        self.typed.lock().unwrap().push_str(text);
        Ok(())
    }
    fn send_combo(&self, combo: Combo) -> Result<(), ComputerError> {
        self.combos.lock().unwrap().push(combo);
        Ok(())
    }
    fn clipboard_text(&self, max_units: usize) -> Result<String, ComputerError> {
        let c = self.clipboard.lock().unwrap().clone();
        c.map(|t| t.chars().take(max_units).collect())
            .ok_or(ComputerError::NoText)
    }
    fn set_clipboard_text(&self, text: &str) -> Result<(), ComputerError> {
        *self.clipboard.lock().unwrap() = Some(text.into());
        Ok(())
    }
    fn capture_screen(&self) -> Result<Bgra, ComputerError> {
        self.shot.clone().ok_or(ComputerError::Empty)
    }
    fn capture_window(&self, _w: &WindowInfo) -> Result<Bgra, ComputerError> {
        self.shot.clone().ok_or(ComputerError::Empty)
    }
}

fn fake() -> Fake {
    Fake {
        windows: open_windows(),
        ..Default::default()
    }
}

fn pc(f: Arc<Fake>) -> Pc {
    Pc::new(f, BURO, Duration::ZERO)
}

fn ctx(dir: &Path, vision: bool) -> ToolContext {
    ToolContext {
        home: dir.to_path_buf(),
        internet: buro_agent::InternetLevel::Off,
        search: Vec::new(),
        use_trash: false,
        artifacts_dir: dir.join("assets").join("conversa"),
        vision,
        browser: None,
        project: None,
        files: Default::default(),
    }
}

// ------------------------------------------------------- windows, safety

#[test]
fn windows_are_found_by_title_program_or_a_unique_part() {
    let list = open_windows();
    let r = |q: &str| resolve_window(&list, q, BURO);
    assert_eq!(r("Sem título - Bloco de Notas").unwrap().handle, 10);
    assert_eq!(r("  sem título - bloco de notas ").unwrap().handle, 10);
    assert_eq!(r("notepad").unwrap().handle, 10);
    assert_eq!(r("notepad.exe").unwrap().handle, 10);
    assert_eq!(r("winword.exe").unwrap().handle, 20);
    assert_eq!(r("Bloco de Notas").unwrap().handle, 10);
    // Two Excel windows: the model must say which.
    let e = r("excel").unwrap_err();
    assert!(
        e.contains("Planilha - Excel") && e.contains("Planilha antiga"),
        "{e}"
    );
    assert!(r("Photoshop").unwrap_err().contains("window_list"));
    assert!(r("").is_err());
    // Too short to match a part of a title.
    assert!(r("de").is_err());
}

#[test]
fn buro_and_credential_prompts_are_never_targets() {
    let mut list = open_windows();
    let e = resolve_window(&list, "BURO", BURO).unwrap_err();
    assert!(e.contains("próprio BURO"), "{e}");
    let e = resolve_window(&list, "buro-desktop.exe", BURO).unwrap_err();
    assert!(e.contains("próprio BURO"), "{e}");
    for (title, process) in [
        ("Segurança do Windows", "CredentialUIBroker.exe"),
        ("Controle de Conta de Usuário", "consent.exe"),
        ("Tela de bloqueio", "LockApp.exe"),
        ("Windows Logon", "LogonUI.exe"),
    ] {
        list.push(win(90, 900, title, process));
        let e = resolve_window(&list, title, BURO).unwrap_err();
        assert!(e.contains("segurança"), "{title}: {e}");
        list.pop();
        assert!(is_credential_ui(process), "{process}");
    }
    assert!(!is_credential_ui("notepad.exe"));
}

#[test]
fn input_goes_only_to_the_approved_window_in_front() {
    let n = notepad();
    assert_eq!(check_input_target(&n, Some(&n), BURO), Ok(()));
    // The window in front changed (same title, another window).
    let other = win(11, 100, n.title.as_str(), "notepad.exe");
    let e = check_input_target(&n, Some(&other), BURO).unwrap_err();
    assert!(e.contains("mudou"), "{e}");
    let e = check_input_target(&n, Some(&win(20, 200, "Word", "WINWORD.EXE")), BURO).unwrap_err();
    assert!(e.contains("mudou"), "{e}");
    // Nothing in front: UAC and the lock screen are on another desktop.
    assert!(check_input_target(&n, None, BURO).is_err());
    let uac = win(50, 500, "Controle de Conta de Usuário", "consent.exe");
    assert!(check_input_target(&n, Some(&uac), BURO)
        .unwrap_err()
        .contains("segurança"));
    let buro = win(1, BURO, "BURO", "buro-desktop.exe");
    assert!(check_input_target(&n, Some(&buro), BURO)
        .unwrap_err()
        .contains("BURO"));
    // BURO itself is never the target.
    assert!(check_input_target(&buro, Some(&buro), BURO).is_err());
}

#[test]
fn typing_stops_when_the_window_in_front_changes() {
    let n = notepad();
    let word = win(20, 200, "Relatório.docx - Word", "WINWORD.EXE");
    let text = "a".repeat(TYPE_CHUNK_CHARS * 3);
    let f = Arc::new(Fake {
        // Front after focusing, check before piece 1, piece 2, then Word.
        front: Mutex::new(vec![
            Some(n.clone()),
            Some(n.clone()),
            Some(n.clone()),
            Some(n.clone()),
            Some(word),
        ]),
        ..fake()
    });
    let r = type_into(&pc(f.clone()), &n, &text, &CancellationToken::new());
    let s = r.unwrap_err();
    assert_eq!(s.sent, TYPE_CHUNK_CHARS * 2, "{s:?}");
    assert!(s.reason.contains("mudou"), "{s:?}");
    assert_eq!(f.typed.lock().unwrap().len(), TYPE_CHUNK_CHARS * 2);
}

#[test]
fn typing_goes_through_when_the_window_stays_in_front() {
    let n = notepad();
    let f = Arc::new(fake());
    let text = "Olá, mundo!\nSegunda linha com acentuação: ção, ü, 😀";
    let r = type_into(&pc(f.clone()), &n, text, &CancellationToken::new());
    assert_eq!(r, Ok(text.chars().count()));
    assert_eq!(*f.typed.lock().unwrap(), text);
}

#[test]
fn nothing_is_typed_when_focus_fails_or_a_password_box_has_focus() {
    let n = notepad();
    // Windows did not let the window come to the front: BURO is there.
    let f = Arc::new(Fake {
        refuse_focus: true,
        front: Mutex::new(vec![Some(win(1, BURO, "BURO", "buro-desktop.exe"))]),
        ..fake()
    });
    let s = type_into(&pc(f.clone()), &n, "oi", &CancellationToken::new()).unwrap_err();
    assert_eq!(s.sent, 0);
    assert!(s.reason.contains("clique"), "{s:?}");
    assert!(f.typed.lock().unwrap().is_empty());
    let f = Arc::new(Fake {
        password: true,
        ..fake()
    });
    let s = type_into(&pc(f.clone()), &n, "1234", &CancellationToken::new()).unwrap_err();
    assert!(s.reason.contains("senha"), "{s:?}");
    assert!(f.typed.lock().unwrap().is_empty());
    let f = Arc::new(fake());
    let combos = parse_keys("ctrl+s").unwrap();
    let f2 = Arc::new(Fake {
        password: true,
        ..fake()
    });
    assert!(press_into(
        &pc(f2.clone()),
        &n,
        &combos,
        None,
        &CancellationToken::new()
    )
    .is_err());
    assert!(f2.combos.lock().unwrap().is_empty());
    assert_eq!(
        press_into(&pc(f.clone()), &n, &combos, None, &CancellationToken::new()),
        Ok(1)
    );
}

// ------------------------------------------------------------------ keys

#[test]
fn keys_and_shortcuts_are_parsed() {
    let k = parse_keys("ctrl+s").unwrap();
    assert_eq!(
        k,
        vec![Combo {
            ctrl: true,
            alt: false,
            shift: false,
            vk: 0x53,
            extended: false
        }]
    );
    let k = parse_keys("Ctrl + Shift + T, enter tab").unwrap();
    assert_eq!(k.len(), 3);
    assert!(k[0].ctrl && k[0].shift && k[0].vk == 0x54);
    assert_eq!(k[1].vk, 0x0D);
    assert_eq!(k[2].vk, 0x09);
    let k = parse_keys("f5 down pagedown delete 7").unwrap();
    assert_eq!(k[0].vk, 0x74);
    assert!(k[1].extended && k[2].extended && k[3].extended);
    assert_eq!(k[4].vk, 0x37);
    assert_eq!(
        combo_text(&parse_keys("shift+ctrl+a").unwrap()[0], "a"),
        "ctrl+shift+a"
    );
}

#[test]
fn risky_or_unknown_keys_are_refused() {
    for bad in ["win+r", "windows", "ctrl+win+d", "meta+l"] {
        assert!(parse_keys(bad).unwrap_err().contains("Windows"), "{bad}");
    }
    assert!(parse_keys("alt+f4").unwrap_err().contains("window_action"));
    for bad in ["alt+tab", "ctrl+shift+esc", "ctrl+alt+delete", "ctrl+esc"] {
        assert!(
            parse_keys(bad).unwrap_err().contains("não é aceito"),
            "{bad}"
        );
    }
    assert!(parse_keys("ctrl").is_err());
    assert!(parse_keys("ctrl+a+b").is_err());
    assert!(parse_keys("f13").is_err());
    assert!(parse_keys("printscreen").is_err());
    assert!(parse_keys("").is_err());
    let many = ["tab"; MAX_COMBOS + 1].join(" ");
    assert!(parse_keys(&many).is_err());
    assert!(parse_keys(&["tab"; MAX_COMBOS].join(" ")).is_ok());
}

// ---------------------------------------------------------------- images

#[test]
fn captures_are_shrunk_to_the_longest_side() {
    assert_eq!(scaled_size(1280, 720, 1600), (1280, 720));
    assert_eq!(scaled_size(3840, 2160, 1600), (1600, 900));
    assert_eq!(scaled_size(2160, 3840, 1600), (900, 1600));
    assert_eq!(scaled_size(10000, 3, 1600), (1600, 1));
    // 4×2 BGRA → 2×1 RGB, each pixel the average of its 2×2 block.
    let mut px = Vec::new();
    for (b, g, r) in [
        (0u8, 0u8, 100u8),
        (0, 0, 200),
        (10, 20, 30),
        (30, 40, 50),
        (0, 0, 0),
        (0, 0, 100),
        (10, 20, 30),
        (30, 40, 50),
    ] {
        px.extend_from_slice(&[b, g, r, 255]);
    }
    let img = Bgra {
        width: 4,
        height: 2,
        pixels: px,
    };
    let (w, h, rgb) = to_rgb_scaled(&img, 2).unwrap();
    assert_eq!((w, h), (2, 1));
    assert_eq!(rgb, vec![100, 0, 0, 40, 30, 20]);
    // Same size: only the channel order changes.
    let (w, h, rgb) = to_rgb_scaled(&img, 1600).unwrap();
    assert_eq!((w, h), (4, 2));
    assert_eq!(&rgb[..3], &[100, 0, 0]);
    let broken = Bgra {
        width: 4,
        height: 2,
        pixels: vec![0; 5],
    };
    assert!(to_rgb_scaled(&broken, 1600).is_err());
}

#[test]
fn captures_are_saved_as_png_in_the_conversation_folder() {
    let dir = tempfile::tempdir().unwrap();
    let png = encode_png(2, 1, &[255, 0, 0, 0, 255, 0]).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let folder = dir.path().join("assets").join("c1");
    let path = save_capture(&folder, &png).unwrap();
    assert_eq!(path.parent(), Some(folder.as_path()));
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("png"));
    assert!(path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("captura-")));
    assert_eq!(std::fs::read(&path).unwrap(), png);
    // Two captures never overwrite each other.
    assert_ne!(save_capture(&folder, &png).unwrap(), path);
}

fn screen(w: u32, h: u32) -> Bgra {
    Bgra {
        width: w,
        height: h,
        pixels: vec![128; (w * h * 4) as usize],
    }
}

#[tokio::test]
async fn screenshot_gives_the_image_or_says_the_model_cannot_see() {
    let dir = tempfile::tempdir().unwrap();
    let f = Arc::new(Fake {
        shot: Some(screen(3200, 1800)),
        ..fake()
    });
    let t = Screenshot::new(pc(f));
    let args = json!({"target": "tela"});
    let blind = ctx(dir.path(), false);
    let i = t.intent(&args, &blind).unwrap();
    assert_eq!(i.permission, Permission::ScreenCapture);
    assert_eq!(i.target, "tela inteira");
    let o = t.run(&args, &blind, &CancellationToken::new()).await;
    assert!(o.ok, "{o:?}");
    assert_eq!(o.images.len(), 1);
    assert!(o.images[0].starts_with(&blind.artifacts_dir));
    assert!(
        o.content.contains("não consegue ver imagens"),
        "{}",
        o.content
    );
    assert!(o.content.contains("1600×900"), "{}", o.content);
    let saved = std::fs::read(&o.images[0]).unwrap();
    assert_eq!(&saved[..4], b"\x89PNG");
    let seeing = ctx(dir.path(), true);
    t.intent(&args, &seeing).unwrap();
    let o = t.run(&args, &seeing, &CancellationToken::new()).await;
    assert!(o.content.contains("anexada"), "{}", o.content);
    assert!(!o.content.contains(&dir.path().display().to_string()));
}

/// A call with no target means the whole screen: the check of the required
/// arguments must not turn it away.
#[test]
fn a_screenshot_needs_no_argument() {
    let t = Screenshot::new(pc(Arc::new(fake())));
    let args =
        buro_agent::repair::arguments(&t.spec(), &t.source(), &json!({}), None, false).unwrap();
    assert_eq!(args, json!({}));
}

#[tokio::test]
async fn screenshot_of_the_active_window_skips_buro() {
    let dir = tempfile::tempdir().unwrap();
    let f = Arc::new(Fake {
        shot: Some(screen(10, 10)),
        ..fake()
    });
    let t = Screenshot::new(pc(f));
    let args = json!({"target": "janela ativa"});
    let c = ctx(dir.path(), false);
    let i = t.intent(&args, &c).unwrap();
    assert!(i.target.contains("Bloco de Notas"), "{}", i.target);
    assert!(t.run(&args, &c, &CancellationToken::new()).await.ok);
    // Without the approval step there is no window to capture.
    let o = t.run(&args, &c, &CancellationToken::new()).await;
    assert!(!o.ok);
    assert!(t.intent(&json!({"target": "outra"}), &c).is_err());
    let alone = Arc::new(Fake {
        windows: vec![win(1, BURO, "BURO", "buro-desktop.exe")],
        ..Default::default()
    });
    assert!(Screenshot::new(pc(alone)).intent(&args, &c).is_err());
}

// ------------------------------------------------------------- clipboard

#[tokio::test]
async fn clipboard_is_capped_and_marked_as_outside_data() {
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), false);
    let f = Arc::new(Fake {
        clipboard: Mutex::new(Some("x".repeat(CLIPBOARD_MAX_CHARS + 500))),
        ..fake()
    });
    let read = ClipboardRead(pc(f.clone()));
    let i = read.intent(&json!({}), &c).unwrap();
    assert_eq!(i.permission, Permission::ClipboardRead);
    assert_eq!(
        read.untrusted_origin(&json!({})).as_deref(),
        Some("área de transferência")
    );
    let o = read.run(&json!({}), &c, &CancellationToken::new()).await;
    assert!(o.ok);
    assert_eq!(
        o.content.chars().filter(|&ch| ch == 'x').count(),
        CLIPBOARD_MAX_CHARS
    );
    assert!(o.content.contains("cortado"));
    // Short text comes whole.
    *f.clipboard.lock().unwrap() = Some("olá".into());
    let o = read.run(&json!({}), &c, &CancellationToken::new()).await;
    assert_eq!(o.content, "olá");
    *f.clipboard.lock().unwrap() = None;
    let o = read.run(&json!({}), &c, &CancellationToken::new()).await;
    assert!(!o.ok && o.content.contains("não tem texto"));

    let write = ClipboardWrite(pc(f.clone()));
    let args = json!({"text": "segredo de teste"});
    let i = write.intent(&args, &c).unwrap();
    assert_eq!(i.permission, Permission::ClipboardWrite);
    // The audit log gets the size, not the text.
    assert_eq!(i.target, "16 caracteres");
    assert!(write.run(&args, &c, &CancellationToken::new()).await.ok);
    assert_eq!(
        f.clipboard.lock().unwrap().as_deref(),
        Some("segredo de teste")
    );
    let huge = json!({"text": "y".repeat(CLIPBOARD_WRITE_MAX_CHARS + 1)});
    assert!(write.intent(&huge, &c).is_err());
    assert!(write.intent(&json!({"text": ""}), &c).is_err());
}

// ------------------------------------------------------- tools, levels

#[tokio::test]
async fn window_tools_act_on_the_approved_window_with_their_permission() {
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), false);
    let f = Arc::new(fake());
    let t = WindowAction::new(pc(f.clone()));
    for (action, p) in [
        ("focus", Permission::WindowControl),
        ("minimize", Permission::WindowControl),
        ("maximize", Permission::WindowControl),
        ("restore", Permission::WindowControl),
        ("close", Permission::WindowClose),
    ] {
        let args = json!({"window": "notepad", "action": action});
        let i = t.intent(&args, &c).unwrap();
        assert_eq!(i.permission, p, "{action}");
        assert!(i.target.contains("Bloco de Notas"));
        let o = t.run(&args, &c, &CancellationToken::new()).await;
        assert!(o.ok, "{action}: {o:?}");
    }
    assert_eq!(*f.closed.lock().unwrap(), vec![10]);
    assert_eq!(f.shown.lock().unwrap().len(), 3);
    assert!(t
        .intent(&json!({"window": "BURO", "action": "minimize"}), &c)
        .is_err());
    assert!(t
        .intent(&json!({"window": "notepad", "action": "explodir"}), &c)
        .is_err());

    let typing = TypeText::new(pc(f.clone()));
    let args = json!({"window": "notepad.exe", "text": "minha senha é 123"});
    let i = typing.intent(&args, &c).unwrap();
    assert_eq!(i.permission, Permission::InputSimulation);
    // Never the text in the audit log.
    assert!(!i.target.contains("senha"), "{}", i.target);
    assert!(i.target.contains("17 caracteres"), "{}", i.target);
    // A call that was not approved first does not type.
    let other = json!({"window": "notepad.exe", "text": "outro"});
    assert!(!typing.run(&other, &c, &CancellationToken::new()).await.ok);
    assert!(f.typed.lock().unwrap().is_empty());
    let long = json!({"window": "notepad", "text": "a".repeat(TYPE_MAX_CHARS + 1)});
    assert!(typing.intent(&long, &c).is_err());

    let keys = PressKeys::new(pc(f.clone()));
    let i = keys
        .intent(&json!({"window": "notepad", "keys": "ctrl+s"}), &c)
        .unwrap();
    assert_eq!(i.permission, Permission::InputSimulation);
    assert!(keys
        .intent(&json!({"window": "notepad", "keys": "win+r"}), &c)
        .is_err());

    let list = WindowList(pc(f));
    let i = list.intent(&json!({}), &c).unwrap();
    assert_eq!(i.permission, Permission::WindowList);
    let o = list.run(&json!({}), &c, &CancellationToken::new()).await;
    assert!(
        o.content.contains("Bloco de Notas — notepad.exe"),
        "{}",
        o.content
    );
    assert!(!o.content.contains("buro-desktop"), "{}", o.content);
    assert!(list.untrusted_origin(&json!({})).is_some());
}

/// In "Autorizar tudo" the mode approves moving a window and writing the
/// clipboard, never reading it, capturing, closing or typing.
#[test]
fn permission_modes_and_the_computer_tools() {
    use crate::settings::AgentPermissions;
    let all = AgentPermissions::AllowAll.auto_up_to().unwrap();
    let edits = AgentPermissions::AllowEdits.auto_up_to().unwrap();
    for p in [
        Permission::ClipboardRead,
        Permission::ScreenCapture,
        Permission::WindowClose,
        Permission::InputSimulation,
    ] {
        assert!(p.risk() > all, "{p:?} asks in every mode");
    }
    assert!(Permission::WindowControl.risk() <= all);
    assert!(Permission::WindowControl.risk() > edits);
    assert!(Permission::ClipboardWrite.risk() <= edits);
    assert!(Permission::WindowList.risk() <= edits);
}

#[test]
fn the_tools_exist_only_where_the_system_has_them() {
    let names: Vec<String> = agent_tools().iter().map(|t| t.name().to_string()).collect();
    if cfg!(windows) {
        assert_eq!(
            names,
            [
                "clipboard_read",
                "clipboard_write",
                "screenshot",
                "window_list",
                "window_action",
                "type_text",
                "press_keys"
            ]
        );
    } else {
        assert!(names.is_empty());
    }
}

struct Answer(ApprovalAnswer, AtomicUsize);
#[async_trait::async_trait]
impl Approver for Answer {
    async fn approve(&self, _r: ApprovalRequest) -> ApprovalAnswer {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0
    }
}

/// Calls window_list twice, then answers.
struct TwoLists;
#[async_trait::async_trait]
impl buro_agent::Llm for TwoLists {
    async fn step(
        &self,
        messages: &[buro_runtime::AgentMessage],
        _tools: &[buro_runtime::ToolSpec],
        _on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        _cancel: CancellationToken,
    ) -> buro_runtime::RuntimeResult<buro_runtime::ToolChatOutcome> {
        let done = messages.iter().filter(|m| m.role == "tool").count();
        let list = |n: u32| buro_runtime::ToolCall {
            name: "window_list".into(),
            // Different arguments, so the second call is not a repeat.
            arguments: json!({ "n": n }),
        };
        Ok(buro_runtime::ToolChatOutcome {
            content: if done >= 2 {
                "Pronto.".into()
            } else {
                String::new()
            },
            tool_calls: match done {
                0 => vec![list(1)],
                1 => vec![list(2)],
                _ => Vec::new(),
            },
            ..Default::default()
        })
    }
}

/// The window list is asked once per conversation: a "só desta vez" covers
/// the next call too, and the audit log records both.
#[tokio::test]
async fn window_list_is_asked_once_per_conversation() {
    let mut reg = buro_agent::ToolRegistry::default();
    reg.register(Arc::new(WindowList(pc(Arc::new(fake())))))
        .unwrap();
    let approver = Answer(ApprovalAnswer::AllowOnce, AtomicUsize::new(0));
    let audit = Mutex::new(Vec::<String>::new());
    let on_audit = |p: &str, _t: &str, d: &str| {
        audit.lock().unwrap().push(format!("{p}:{d}"));
    };
    let perms = Mutex::new(buro_permissions::PermissionsEngine::new());
    let dir = tempfile::tempdir().unwrap();
    let tool_ctx = ctx(dir.path(), false);
    let run = buro_agent::run_agent(
        &TwoLists,
        buro_agent::AgentContext {
            tools: &reg,
            tool_ctx: &tool_ctx,
            permissions: &perms,
            conversation_id: "c",
            approver: &approver,
            on_event: &|_| {},
            on_audit: &on_audit,
            max_steps: 4,
            untrusted_input: false,
            outside_orders: false,
            native_calls: false,
            keep_working: false,
        },
        vec![buro_runtime::AgentMessage::new(
            "user",
            "quais janelas estão abertas?",
        )],
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(run.steps.len(), 2);
    assert!(run.steps.iter().all(|s| s.ok));
    assert_eq!(approver.1.load(Ordering::SeqCst), 1, "asked once");
    assert_eq!(
        *audit.lock().unwrap(),
        vec!["WindowList:approved_by_user", "WindowList:allowed"]
    );
}

/// The real desktop, read-only: `cargo test -p buro-desktop -- --ignored
/// real_window_list`. Lists the windows and resolves the first one; nothing
/// is typed, closed or captured.
#[test]
#[ignore]
fn real_window_list() {
    let list = System.windows();
    println!("{} janelas", list.len());
    if let Some(first) = list.iter().find(|w| w.pid != std::process::id()) {
        let r = resolve_window(&list, &first.title, std::process::id());
        println!("{:?}", r.map(|w| w.process));
    }
}

// ------------------------------------------------- review: input safety

fn terminals() -> Vec<WindowInfo> {
    vec![
        win(60, 600, "Windows PowerShell", "powershell.exe"),
        win(61, 601, "Prompt de Comando", "cmd.exe"),
        win(62, 602, "Terminal", "WindowsTerminal.exe"),
        win(63, 603, "PowerShell 7", "pwsh.exe"),
        win(64, 604, "Executar", "explorer.exe"),
    ]
}

/// Text typed into a terminal (or the "Executar" box) runs as a command
/// without shell_run's checks: typing and keys there are refused; moving
/// the window is not.
#[tokio::test]
async fn terminals_and_the_run_box_never_get_typed_text_or_keys() {
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), false);
    let mut windows = open_windows();
    windows.extend(terminals());
    let f = Arc::new(Fake {
        windows,
        ..Default::default()
    });
    let typing = TypeText::new(pc(f.clone()));
    let keys = PressKeys::new(pc(f.clone()));
    let action = WindowAction::new(pc(f.clone()));
    for t in terminals() {
        assert!(is_terminal(&t), "{}", t.process);
        let e = typing
            .intent(&json!({"window": t.title, "text": "dir"}), &c)
            .unwrap_err();
        assert!(e.contains("terminal") && e.contains("shell_run"), "{e}");
        let e = keys
            .intent(&json!({"window": t.title, "keys": "ctrl+v enter"}), &c)
            .unwrap_err();
        assert!(e.contains("terminal"), "{e}");
        // Bringing it to the front is fine.
        let args = json!({"window": t.title, "action": "focus"});
        assert!(action.intent(&args, &c).is_ok());
        // Even an approved window that turned out to be a terminal gets
        // nothing at input time.
        let s = type_into(&pc(f.clone()), &t, "dir", &CancellationToken::new()).unwrap_err();
        assert!(s.reason.contains("terminal"), "{s:?}");
    }
    assert!(f.typed.lock().unwrap().is_empty());
    assert!(f.combos.lock().unwrap().is_empty());
    // Explorer's other windows are not the Run box.
    assert!(!is_terminal(&win(65, 605, "Documentos", "explorer.exe")));
    assert!(!is_terminal(&notepad()));
}

/// The card shows every character that will be typed, line breaks as ⏎,
/// with a warning that Enter will be pressed.
#[test]
fn the_type_card_shows_the_whole_text_and_warns_about_enter() {
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), false);
    let f = Arc::new(fake());
    let typing = TypeText::new(pc(f));
    let text = format!(
        "# anotações da reunião de hoje {}\nRemove-Item -Recurse -Force $HOME\\Documents\n",
        "x".repeat(80)
    );
    let i = typing
        .intent(&json!({"window": "notepad", "text": text}), &c)
        .unwrap();
    assert!(
        i.summary.contains("Remove-Item -Recurse -Force"),
        "{}",
        i.summary
    );
    assert!(i.summary.contains('⏎'), "{}", i.summary);
    assert!(i.summary.contains("Enter 2 vez"), "{}", i.summary);
    assert!(!i.summary.contains('\n'), "{}", i.summary);
    let i = typing
        .intent(&json!({"window": "notepad", "text": "nome\tsobrenome"}), &c)
        .unwrap();
    assert!(i.summary.contains("nome ⇥ sobrenome"), "{}", i.summary);
    assert!(i.summary.contains("Tab 1 vez"), "{}", i.summary);
    let i = typing
        .intent(&json!({"window": "notepad", "text": "só uma linha"}), &c)
        .unwrap();
    assert!(!i.summary.contains("Atenção"), "{}", i.summary);
}

#[test]
fn typed_text_breaks_at_every_enter_and_tab() {
    assert_eq!(
        type_pieces("alice\thunter2"),
        vec!["alice", "\t", "hunter2"]
    );
    assert_eq!(
        type_pieces("a\r\nb\n\nc"),
        vec!["a", "\r\n", "b", "\n", "\n", "c"]
    );
    let long = "a".repeat(TYPE_CHUNK_CHARS + 5);
    let p = type_pieces(&long);
    assert_eq!(p.len(), 2);
    assert_eq!(p[0].chars().count(), TYPE_CHUNK_CHARS);
    assert_eq!(p.concat(), long);
    assert!(type_pieces("").is_empty());
}

/// A Tab that moves the focus into a password box stops the typing before
/// the next character: the check runs again after every Tab and Enter.
#[test]
fn a_tab_into_a_password_box_stops_before_the_password() {
    let n = notepad();
    // Checks: after focusing (1), before "alice" (2), before Tab (3),
    // before "hunter2" (4): the Tab moved into a password box.
    let f = Arc::new(Fake {
        password_from_check: Some(4),
        ..fake()
    });
    let s = type_into(
        &pc(f.clone()),
        &n,
        "alice\thunter2",
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert_eq!(*f.typed.lock().unwrap(), "alice\t");
    assert_eq!(s.sent, 6);
    assert!(s.reason.contains("senha"), "{s:?}");
    // An Enter that brings another window to the front: what follows is
    // not sent.
    let other = win(20, 200, "Relatório.docx - Word", "WINWORD.EXE");
    let f = Arc::new(Fake {
        front: Mutex::new(vec![
            Some(n.clone()),
            Some(n.clone()),
            Some(n.clone()),
            Some(n.clone()),
            Some(other),
        ]),
        ..fake()
    });
    let s = type_into(
        &pc(f.clone()),
        &n,
        "start\nsegredo",
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert_eq!(*f.typed.lock().unwrap(), "start\n");
    assert!(s.reason.contains("mudou"), "{s:?}");
}

/// Windows drops keys sent to a program opened as administrator while
/// SendInput still reports them sent: BURO refuses instead of claiming it
/// typed.
#[tokio::test]
async fn programs_opened_as_administrator_are_refused_not_faked() {
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), false);
    let f = Arc::new(Fake {
        elevated: true,
        ..fake()
    });
    let typing = TypeText::new(pc(f.clone()));
    let e = typing
        .intent(&json!({"window": "notepad", "text": "oi"}), &c)
        .unwrap_err();
    assert!(e.contains("administrador"), "{e}");
    let keys = PressKeys::new(pc(f.clone()));
    assert!(keys
        .intent(&json!({"window": "notepad", "keys": "ctrl+s"}), &c)
        .unwrap_err()
        .contains("administrador"));
    let s = type_into(&pc(f.clone()), &notepad(), "oi", &CancellationToken::new()).unwrap_err();
    assert!(s.reason.contains("administrador"), "{s:?}");
    assert!(f.typed.lock().unwrap().is_empty());
    // Moving the window still works.
    let action = WindowAction::new(pc(f.clone()));
    let args = json!({"window": "notepad", "action": "focus"});
    action.intent(&args, &c).unwrap();
    assert!(action.run(&args, &c, &CancellationToken::new()).await.ok);
}

/// Focusing sends no key: a password box in the window does not stop it.
#[tokio::test]
async fn focusing_a_window_with_a_password_box_works() {
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), false);
    let f = Arc::new(Fake {
        password: true,
        ..fake()
    });
    let action = WindowAction::new(pc(f.clone()));
    let args = json!({"window": "notepad", "action": "focus"});
    action.intent(&args, &c).unwrap();
    let o = action.run(&args, &c, &CancellationToken::new()).await;
    assert!(o.ok, "{o:?}");
    // Typing there is still refused.
    let s = type_into(&pc(f.clone()), &notepad(), "x", &CancellationToken::new()).unwrap_err();
    assert!(s.reason.contains("senha"), "{s:?}");
}

/// A paste shows on the card what it pastes; the model is never told; a
/// clipboard that changed after the card pastes nothing.
#[tokio::test]
async fn a_paste_shows_the_clipboard_on_the_card_and_checks_it_again() {
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), false);
    let f = Arc::new(Fake {
        clipboard: Mutex::new(Some("linha 1\nRemove-Item -Recurse ~".into())),
        ..fake()
    });
    let keys = PressKeys::new(pc(f.clone()));
    let args = json!({"window": "notepad", "keys": "ctrl+v enter"});
    let i = keys.intent(&args, &c).unwrap();
    assert!(
        i.summary.contains("linha 1 ⏎ Remove-Item -Recurse ~"),
        "{}",
        i.summary
    );
    assert!(i.summary.contains("Enter 1 vez"), "{}", i.summary);
    // Never in the audit log, never back to the model on a denial.
    assert!(!i.target.contains("Remove-Item"), "{}", i.target);
    let label = keys.denial_label(&args).unwrap();
    assert!(
        !label.contains("Remove-Item") && label.contains("ctrl+v"),
        "{label}"
    );
    let o = keys.run(&args, &c, &CancellationToken::new()).await;
    assert!(o.ok, "{o:?}");
    assert_eq!(f.combos.lock().unwrap().len(), 2);

    // Changed between the card and the paste: nothing is pressed.
    f.combos.lock().unwrap().clear();
    keys.intent(&args, &c).unwrap();
    *f.clipboard.lock().unwrap() = Some("outra coisa".into());
    let o = keys.run(&args, &c, &CancellationToken::new()).await;
    assert!(!o.ok && o.content.contains("mudou"), "{o:?}");
    assert!(f.combos.lock().unwrap().is_empty());

    // Longer than the card can show: refused.
    *f.clipboard.lock().unwrap() = Some("z".repeat(TYPE_MAX_CHARS + 1));
    assert!(keys.intent(&args, &c).unwrap_err().contains("longo demais"));
    // No text (an image): said so on the card.
    *f.clipboard.lock().unwrap() = None;
    let i = keys
        .intent(&json!({"window": "notepad", "keys": "shift+insert"}), &c)
        .unwrap();
    assert!(i.summary.contains("não tem texto"), "{}", i.summary);
    // Keys without a paste do not read the clipboard.
    let i = keys
        .intent(&json!({"window": "notepad", "keys": "ctrl+s"}), &c)
        .unwrap();
    assert!(
        !i.summary.contains("área de transferência"),
        "{}",
        i.summary
    );
    for (k, paste) in [
        ("ctrl+v", true),
        ("ctrl+shift+v", true),
        ("shift+insert", true),
        ("ctrl+c", false),
        ("ctrl+insert", false),
        ("v", false),
    ] {
        let c = parse_keys(k).unwrap()[0];
        assert_eq!(is_paste(&c), paste, "{k}");
    }
}

/// Every computer tool may run again with the same arguments (a second
/// Enter, a new screenshot); the capture counts as outside data.
#[test]
fn computer_tools_repeat_and_captures_are_outside_data() {
    let f = Arc::new(fake());
    for t in tools(pc(f.clone())) {
        assert!(t.repeatable(), "{}", t.name());
    }
    let shot = Screenshot::new(pc(f));
    assert!(shot.untrusted_origin(&json!({"target": "tela"})).is_some());
}
