//! The terminal tool (`shell_run`) and what a command's text tells about
//! the permission it needs.

use crate::tools::{
    arg, default_root, spec, truncate, Intent, Tool, ToolContext, ToolOutput, MAX_TOOL_OUTPUT,
};
use async_trait::async_trait;
use buro_permissions::Permission;
use buro_runtime::ToolSpec;
use serde_json::{json, Value};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const SHELL_TIMEOUT: Duration = Duration::from_secs(120);

pub struct ShellRun;
#[async_trait]
impl Tool for ShellRun {
    fn name(&self) -> &str {
        "shell_run"
    }
    fn spec(&self) -> ToolSpec {
        let (shell, asks) = if cfg!(windows) {
            ("PowerShell", "Comandos que só leem (listar pastas, ler um arquivo, Get-Process, git status/log, versões) rodam sem pedir; os outros pedem autorização.")
        } else {
            ("sh", "Pede autorização.")
        };
        spec(
            "shell_run",
            &format!("Executa um comando no terminal ({shell}) na pasta do usuário. {asks} Limite de 2 minutos."),
            json!({"type":"object","properties":{"command":{"type":"string"},"cwd":{"type":"string"}},"required":["command"]}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let cmd = arg(args, "command")?;
        if cmd.len() > 4000 {
            return Err("comando longo demais".into());
        }
        let cwd = args
            .get("cwd")
            .and_then(|v| v.as_str())
            .unwrap_or(default_root(ctx));
        let dir = ctx
            .writable(cwd)
            .or_else(|_| ctx.readable(cwd))
            .map_err(|e| e.to_string())?;
        let mut permission = shell_permission(cmd);
        if permission == Permission::ShellExecute
            && crate::shell_read::is_read_only(cmd, &dir, &ctx.home)
        {
            permission = Permission::ShellRead;
        }
        let what = match permission {
            Permission::ShellRead => "Consultar no terminal (só leitura)",
            Permission::InputSimulation => {
                "Executar no terminal um comando que digita ou clica em outras janelas"
            }
            Permission::AppLaunch => "Abrir um programa pelo terminal",
            Permission::HiddenCommand => {
                "Executar no terminal um script ou comando cujo conteúdo não dá para ler"
            }
            Permission::ClipboardRead => "Ler pelo terminal o texto da área de transferência",
            Permission::ScreenCapture => "Capturar a tela pelo terminal",
            _ => "Executar no terminal",
        };
        Ok(Intent {
            permission,
            target: cmd.to_string(),
            summary: format!("{what} (em {}): {cmd}", dir.display()),
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, cancel: &CancellationToken) -> ToolOutput {
        let cmd = arg(args, "command").unwrap_or("").to_string();
        let cwd = args
            .get("cwd")
            .and_then(|v| v.as_str())
            .unwrap_or(default_root(ctx));
        let dir = ctx.readable(cwd).unwrap_or_else(|_| {
            ctx.project
                .as_ref()
                .map_or_else(|| ctx.home.clone(), |p| p.root.clone())
        });
        let mut c = if cfg!(windows) {
            let mut c = tokio::process::Command::new("powershell.exe");
            // UTF-8 for PowerShell and for the programs it starts; older
            // ones (ipconfig) still write the OEM code page: see
            // [`decode_output`].
            let wrapped = format!("chcp 65001 > $null; [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; {cmd}");
            c.args(["-NoProfile", "-NonInteractive", "-Command", &wrapped]);
            c
        } else {
            let mut c = tokio::process::Command::new("sh");
            c.args(["-c", &cmd]);
            c
        };
        c.current_dir(&dir)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        // A read-only command ran without a card: a repository's own config
        // cannot make git start a program.
        if crate::shell_read::is_read_only(&cmd, &dir, &ctx.home) {
            c.envs(crate::shell_read::GIT_READ_ENV);
        }
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            c.creation_flags(CREATE_NO_WINDOW);
        }
        let out = tokio::select! {
            _ = cancel.cancelled() => return ToolOutput::err("cancelado"),
            r = tokio::time::timeout(SHELL_TIMEOUT, c.output()) => r,
        };
        match out {
            Err(_) => ToolOutput::err("o comando passou de 2 minutos e foi interrompido"),
            Ok(Err(e)) => ToolOutput::err(format!("não foi possível executar: {e}")),
            Ok(Ok(o)) => {
                let mut text = decode_output(&o.stdout);
                let err = decode_output(&o.stderr);
                if !err.trim().is_empty() {
                    text.push_str("\n[stderr]\n");
                    text.push_str(&err);
                }
                let code = o.status.code().unwrap_or(-1);
                let summary = if o.status.success() {
                    "Comando concluído".to_string()
                } else {
                    format!("Comando terminou com código {code}")
                };
                ToolOutput {
                    ok: o.status.success(),
                    summary,
                    content: truncate(format!("código de saída: {code}\n{text}"), MAX_TOOL_OUTPUT),
                    images: Vec::new(),
                    diff: None,
                    exit_code: None,
                }
            }
        }
    }
}

/// Upper half of code page 850, the Windows console's default in Portuguese
/// and Western Europe.
const CP850: [char; 128] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', //
    'É', 'æ', 'Æ', 'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', 'ø', '£', 'Ø', '×', 'ƒ', //
    'á', 'í', 'ó', 'ú', 'ñ', 'Ñ', 'ª', 'º', '¿', '®', '¬', '½', '¼', '¡', '«', '»', //
    '░', '▒', '▓', '│', '┤', 'Á', 'Â', 'À', '©', '╣', '║', '╗', '╝', '¢', '¥', '┐', //
    '└', '┴', '┬', '├', '─', '┼', 'ã', 'Ã', '╚', '╔', '╩', '╦', '╠', '═', '╬', '¤', //
    'ð', 'Ð', 'Ê', 'Ë', 'È', 'ı', 'Í', 'Î', 'Ï', '┘', '┌', '█', '▄', '¦', 'Ì', '▀', //
    'Ó', 'ß', 'Ô', 'Ò', 'õ', 'Õ', 'µ', 'þ', 'Þ', 'Ú', 'Û', 'Ù', 'ý', 'Ý', '¯', '´', //
    '\u{ad}', '±', '‗', '¾', '¶', '§', '÷', '¸', '°', '¨', '·', '¹', '³', '²', '■', '\u{a0}',
];

/// Terminal output as text: each line as UTF-8 when it is, otherwise in
/// code page 850. Programs like `ipconfig` ignore the UTF-8 console and
/// came out as "Configura��o".
pub fn decode_output(raw: &[u8]) -> String {
    raw.split_inclusive(|b| *b == b'\n')
        .map(|line| match std::str::from_utf8(line) {
            Ok(s) => s.to_string(),
            Err(_) => line
                .iter()
                .map(|&b| {
                    if b < 0x80 {
                        b as char
                    } else {
                        CP850[(b - 0x80) as usize]
                    }
                })
                .collect(),
        })
        .collect()
}

/// Whether a terminal command installs software. Such commands need the
/// install permission, which asks every time, even with "Autorizar tudo".
/// Read word by word, so `winget.exe  install`, aliases (`winget add`,
/// `cinst`) and download-and-run scripts are caught too.
pub fn installs_software(cmd: &str) -> bool {
    let c = cmd.to_lowercase();
    let raw: Vec<&str> = c
        .split(|ch: char| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    ';' | '|' | '&' | '(' | ')' | '{' | '}' | '"' | '\'' | '`' | ','
                )
        })
        .filter(|w| !w.is_empty())
        .collect();
    // Program names without folder or extension: `C:\x\winget.exe` → winget.
    let words: Vec<&str> = raw.iter().map(|w| program_name(w)).collect();
    let next_is = |i: usize, verbs: &[&str]| words.get(i + 1).is_some_and(|w| verbs.contains(w));
    let global = words.iter().any(|w| matches!(*w, "-g" | "--global"));
    let has = |w: &str| words.contains(&w);
    let by_manager = words.iter().enumerate().any(|(i, w)| match *w {
        "winget" => next_is(i, &["install", "add", "upgrade", "update", "import"]),
        "choco" => next_is(i, &["install", "upgrade"]),
        "scoop" => next_is(i, &["install", "update"]),
        "pip" | "pip3" | "cargo" | "go" => next_is(i, &["install"]),
        "npm" | "pnpm" => next_is(i, &["install", "i", "add"]) && global,
        "yarn" => next_is(i, &["global"]),
        "cinst"
        | "msiexec"
        | "add-appxpackage"
        | "add-appprovisionedpackage"
        | "install-package"
        | "install-module"
        | "install-script"
        | "install-psresource" => true,
        _ => false,
    });
    let package_file = raw.iter().any(|w| {
        [".msi", ".msix", ".msixbundle", ".appx", ".appxbundle"]
            .iter()
            .any(|ext| w.ends_with(ext))
    });
    // An installer by name, also quoted with spaces ("Firefox Setup 1.0.exe").
    let installer_exe = c.match_indices(".exe").any(|(i, _)| {
        let stem = c[..i]
            .rsplit(['\\', '/', '"', '\'', '`', ';', '|', '&', '=', '('])
            .next();
        stem.is_some_and(|s| {
            ["setup", "install", "instalador"]
                .iter()
                .any(|k| s.contains(k))
        })
    });
    // A downloaded program run in silent mode.
    let silent = raw.iter().any(|w| {
        matches!(
            *w,
            "/silent" | "/verysilent" | "/quiet" | "/qn" | "/passive"
        )
    }) || (has("start-process") && raw.contains(&"/s"));
    let runs_exe = raw.iter().any(|w| w.ends_with(".exe"));
    // A script downloaded and run on the spot (`iwr … | iex`, `curl … | sh`).
    let downloads = [
        "iwr",
        "irm",
        "curl",
        "wget",
        "invoke-webrequest",
        "invoke-restmethod",
    ]
    .iter()
    .any(|w| has(w))
        || c.contains("downloadstring")
        || c.contains("net.webclient");
    let runs_script = has("iex") || c.contains("invoke-expression") || has("sh") || has("bash");
    by_manager
        || package_file
        || installer_exe
        || (silent && runs_exe)
        || (downloads && runs_script)
}

/// The permission a terminal command needs. Installing asks every time;
/// simulating keys or mouse in other windows too (whatever has focus gets
/// the input); launching a program is the app permission, not a plain
/// command, so "abrir programa" rules cover it whichever way it is done.
pub fn shell_permission(cmd: &str) -> Permission {
    if installs_software(cmd) {
        Permission::SoftwareInstall
    } else if simulates_input(cmd) {
        Permission::InputSimulation
    } else if hides_payload(cmd) {
        Permission::HiddenCommand
    } else if let Some(p) = reads_screen_or_clipboard(cmd) {
        p
    } else if launches_program(cmd) {
        Permission::AppLaunch
    } else {
        Permission::ShellExecute
    }
}

/// Ways to take a picture of the screen from a command or a one-line
/// script: .NET and Win32, Python's PIL/pyautogui/mss/pyscreenshot, the
/// screenshot tools of other systems.
const SCREEN_MARKERS: &[&str] = &[
    "copyfromscreen",
    "printwindow",
    "imagegrab",
    "pyautogui.screenshot",
    "pyscreenshot",
    "mss.mss",
    "mss",
    "d3dshot",
    "dxcam",
    "screencapture",
    "gnome-screenshot",
    "spectacle",
    "scrot",
    "grim",
    "xwd -root",
    "import -window root",
    "snippingtool",
    "screenclip",
];

/// Ways to read the clipboard: PowerShell, .NET, WinRT, Win32, Python
/// (tkinter, pyperclip, win32clipboard, pandas) and other systems' tools.
const CLIPBOARD_MARKERS: &[&str] = &[
    "get-clipboard",
    "clipboard]::gettext",
    "clipboard]::getdata",
    "clipboard]::getimage",
    "clipboard]::getfiledroplist",
    "datatransfer.clipboard",
    "getclipboarddata",
    "clipboard_get",
    "pyperclip.paste",
    "win32clipboard",
    "read_clipboard",
    "pbpaste",
    "xclip",
    "xsel",
    "wl-paste",
    "termux-clipboard-get",
];

/// A terminal command that reads the clipboard (`Get-Clipboard`, `gcb`,
/// `[Windows.Forms.Clipboard]::GetText()`, `pyperclip.paste()`) or takes a
/// picture of the screen (`CopyFromScreen`, `ImageGrab.grab()`): the same
/// permission as the `clipboard_read` and `screenshot` tools, so the
/// terminal is not a way around their card. Code that names its commands
/// at run time (`& (gcm Get-Clipb*)`, `__import__`) is a hidden command
/// ([`hides_payload`]), asked every time too.
pub fn reads_screen_or_clipboard(cmd: &str) -> Option<Permission> {
    let c = cmd.to_lowercase();
    let joined = joined_strings(&c);
    let has = |k: &str| c.contains(k) || joined.contains(k);
    let word = |k: &str| {
        c.split(|ch: char| !(ch.is_alphanumeric() || ch == '-'))
            .any(|w| w == k)
    };
    let screen_word = ["scrot", "grim", "spectacle", "screencapture", "mss"];
    let clip_word = ["xclip", "xsel", "pbpaste"];
    let marker = |list: &[&str], words: &[&str]| {
        list.iter()
            .any(|k| if words.contains(k) { word(k) } else { has(k) })
    };
    if marker(SCREEN_MARKERS, &screen_word) {
        Some(Permission::ScreenCapture)
    } else if marker(CLIPBOARD_MARKERS, &clip_word) || word("gcb") {
        Some(Permission::ClipboardRead)
    } else {
        None
    }
}

/// Whether a terminal command types, clicks or moves windows in other
/// programs (SendKeys, `WScript.Shell`, `keybd_event`, `AppActivate`…).
pub fn simulates_input(cmd: &str) -> bool {
    let c = cmd.to_lowercase();
    let joined = joined_strings(&c);
    [
        "wscript.shell",
        "sendkeys",
        "sendwait",
        "keybd_event",
        "mouse_event",
        "sendinput",
        "setforegroundwindow",
        "appactivate",
        "setcursorpos",
        "postmessage",
        "sendmessage",
        "windows.automation",
    ]
    .iter()
    .any(|k| c.contains(k) || joined.contains(k))
}

/// The command's text with quotes, backticks and `+` joins taken out, so
/// a name built from pieces (`'Send'+'Keys'`) reads as one word.
fn joined_strings(c: &str) -> String {
    let mut out = String::with_capacity(c.len());
    let mut chars = c.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' | '"' | '`' => {}
            '+' => {
                while out.ends_with(char::is_whitespace) {
                    out.pop();
                }
                while chars.peek().is_some_and(|n| n.is_whitespace()) {
                    chars.next();
                }
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Script files the system runs by their extension.
const SCRIPT_EXTS: [&str; 13] = [
    ".ps1", ".psm1", ".vbs", ".vbe", ".js", ".jse", ".wsf", ".wsh", ".hta", ".ahk", ".bat", ".cmd",
    ".au3",
];

/// Programs that run what they are given (a script, a page with code) or
/// send keys and clicks themselves.
const SCRIPT_HOSTS: [&str; 7] = [
    "cscript",
    "wscript",
    "mshta",
    "autohotkey",
    "autohotkey64",
    "nircmd",
    "nircmdc",
];

/// Parts of a pipeline or sequence (`;`, `|`, `&&`, new lines, blocks),
/// each starting at a command. `&` alone is PowerShell's call operator.
fn command_segments(c: &str) -> Vec<String> {
    c.replace("&&", ";")
        .split([';', '|', '\n', '{', '}'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The program a segment runs, the rest of its words and whether it was
/// run with a call operator: `& "c:\a b\x.exe" y` → (`c:\a b\x.exe`,
/// [`y`], true); `. .\s.ps1` → (`.\s.ps1`, [], true).
fn segment_command(seg: &str) -> (String, Vec<String>, bool) {
    let mut rest = seg.trim();
    let mut called = false;
    if let Some(r) = rest.strip_prefix('&') {
        rest = r.trim_start();
        called = true;
    } else if let Some(r) = rest.strip_prefix(". ") {
        rest = r.trim_start();
        called = true;
    }
    let (first, tail) = match rest.chars().next() {
        Some(q @ ('"' | '\'')) => {
            let body = &rest[1..];
            match body.find(q) {
                Some(end) => (&body[..end], &body[end + 1..]),
                None => (body, ""),
            }
        }
        _ => match rest.find(char::is_whitespace) {
            Some(end) => (&rest[..end], &rest[end..]),
            None => (rest, ""),
        },
    };
    let words = tail
        .split(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | ','))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    (first.to_string(), words, called)
}

fn is_script(word: &str) -> bool {
    SCRIPT_EXTS.iter().any(|e| word.ends_with(e))
}

/// Whether a terminal command hides what it really runs, so its text
/// cannot be checked: an encoded command (`powershell -enc`), a script file
/// (`cscript x.vbs`, `& .\x.ps1`, `powershell -File x.ps1`), code evaluated
/// or compiled at run time (`iex`, `Add-Type`, reflection, base64) or a
/// program that runs scripts or sends keys itself (mshta, AutoHotkey,
/// nircmd). Errs on the side of asking: such a command could type into
/// other windows or open programs without saying so.
pub fn hides_payload(cmd: &str) -> bool {
    let c = cmd.to_lowercase();
    let joined = joined_strings(&c);
    let markers = [
        "frombase64string",
        "invoke-expression",
        "add-type",
        "reflection.assembly",
        "getmethod(",
        "invokemember(",
        "-encodedcommand",
        "vbscript:",
        "javascript:",
        "scriptblock]::create",
        "createobject(",
        // Python and other one-liners that pick what to run at run time.
        "__import__(",
        "importlib",
        "exec(",
        "eval(",
    ];
    if markers.iter().any(|m| c.contains(m) || joined.contains(m)) {
        return true;
    }
    command_segments(&c).iter().any(|seg| {
        let (first, words, _) = segment_command(seg);
        let program = program_name(&first);
        if is_script(&first) || program == "iex" || SCRIPT_HOSTS.contains(&program) {
            return true;
        }
        // `& (gcm Get-Clip*)`, `Get-Command *board`: the command is found
        // by a pattern, so its name is not in the text.
        let tokens: Vec<&str> = seg
            .split(|ch: char| ch.is_whitespace() || matches!(ch, '(' | ')' | '&' | '$' | '.'))
            .filter(|t| !t.is_empty())
            .collect();
        if let Some(i) = tokens
            .iter()
            .position(|t| matches!(*t, "gcm" | "get-command" | "get-alias" | "gal"))
        {
            if tokens[i + 1..].iter().any(|t| t.contains(['*', '?'])) {
                return true;
            }
        }
        let runs_args = matches!(
            program,
            "powershell"
                | "pwsh"
                | "cmd"
                | "call"
                | "start"
                | "start-process"
                | "saps"
                | "invoke-item"
                | "ii"
                | "start-job"
                | "invoke-command"
                | "icm"
        );
        if !runs_args {
            return false;
        }
        if words.iter().any(|w| is_script(w) || w == "iex") {
            return true;
        }
        // `powershell -e`, `-enc`, `-ec`, `-f`, `-file` (any prefix of the
        // parameter name works), before the command text starts.
        matches!(program, "powershell" | "pwsh")
            && words
                .iter()
                .take_while(|w| !matches!(w.as_str(), "-c" | "-command" | "/c" | "/command"))
                .any(|w| {
                    let w = w.replacen('/', "-", 1);
                    w == "-ec"
                        || (w.len() >= 2
                            && w.starts_with('-')
                            && ("-encodedcommand".starts_with(&w) || "-file".starts_with(&w)))
                })
    })
}

/// Windows programs with a window: run by name, they open it.
const GUI_PROGRAMS: [&str; 22] = [
    "notepad",
    "calc",
    "mspaint",
    "wordpad",
    "write",
    "msedge",
    "chrome",
    "firefox",
    "brave",
    "opera",
    "spotify",
    "winword",
    "excel",
    "powerpnt",
    "outlook",
    "taskmgr",
    "regedit",
    "control",
    "mmc",
    "snippingtool",
    "discord",
    "whatsapp",
];

/// Command-line programs: run from the terminal, they print and return.
const CONSOLE_PROGRAMS: [&str; 40] = [
    "git",
    "python",
    "python3",
    "py",
    "node",
    "npm",
    "npx",
    "pnpm",
    "yarn",
    "bun",
    "deno",
    "go",
    "cargo",
    "rustc",
    "dotnet",
    "java",
    "pip",
    "ffmpeg",
    "ffprobe",
    "where",
    "ping",
    "ipconfig",
    "robocopy",
    "xcopy",
    "tar",
    "curl",
    "winget",
    "cmd",
    "powershell",
    "pwsh",
    "wsl",
    "bash",
    "findstr",
    "netstat",
    "tasklist",
    "systeminfo",
    "whoami",
    "hostname",
    "tree",
    "sort",
];

/// Whether a terminal command opens a program or a file in its program
/// (`Start-Process`, `start`, `Invoke-Item`/`ii`, `explorer <alvo>`,
/// `cmd /c start`, `[Diagnostics.Process]::Start`).
pub fn launches_program(cmd: &str) -> bool {
    let c = cmd.to_lowercase();
    let joined = joined_strings(&c);
    if c.contains("process]::start(")
        || c.contains("shell.application")
        || joined.contains("start-process")
    {
        return true;
    }
    // A program run directly: a shortcut, an .exe or a path (with the call
    // operator), or a windowed program by its name.
    if command_segments(&c).iter().any(|seg| {
        let (first, _, called) = segment_command(seg);
        let program = program_name(&first);
        if [".lnk", ".url", ".appref-ms"]
            .iter()
            .any(|e| first.ends_with(e))
            || GUI_PROGRAMS.contains(&program)
        {
            return true;
        }
        let is_path = first.contains(['\\', '/', ':']);
        (first.ends_with(".exe") || (called && is_path)) && !CONSOLE_PROGRAMS.contains(&program)
    }) {
        return true;
    }
    let tokens = |s: &str| -> Vec<String> {
        s.split(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | '`' | ','))
            .filter(|w| !w.is_empty())
            .map(|w| program_name(w).to_string())
            .collect()
    };
    // Cmdlets that only launch, wherever they appear.
    if tokens(&c).iter().any(|w| {
        matches!(
            w.as_str(),
            "start-process" | "saps" | "invoke-item" | "rundll32"
        )
    }) {
        return true;
    }
    // Short aliases count only where a command starts (`npm start` is not
    // a launch): first word of each part of a pipeline or sequence.
    c.split([';', '|', '&', '\n', '(', ')', '{', '}'])
        .map(tokens)
        .any(|words| {
            let Some(first) = words.first() else {
                return false;
            };
            match first.as_str() {
                "start" | "ii" | "explorer" => words.len() > 1,
                // `/c` reads as `c` here (the folder part is dropped).
                "cmd" => words
                    .iter()
                    .position(|w| w == "c" || w == "k")
                    .and_then(|i| words.get(i + 1))
                    .is_some_and(|w| w == "start"),
                _ => false,
            }
        })
}

/// `C:\tools\winget.exe` → `winget`.
fn program_name(word: &str) -> &str {
    let name = word.rsplit(['\\', '/']).next().unwrap_or(word);
    [".exe", ".cmd", ".bat", ".ps1"]
        .iter()
        .find_map(|ext| name.strip_suffix(ext))
        .unwrap_or(name)
}
