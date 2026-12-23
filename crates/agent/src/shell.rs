//! The terminal tool (`shell_run`) and what a command's text tells about
//! the permission it needs.

use crate::process::{End, Finished};
use crate::tools::{
    arg, default_root, int_arg, spec, Intent, Tool, ToolContext, ToolOutput, MAX_TOOL_OUTPUT,
};
use async_trait::async_trait;
use buro_permissions::Permission;
use buro_runtime::ToolSpec;
use serde_json::{json, Value};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const SHELL_TIMEOUT: Duration = Duration::from_secs(120);
/// Most a command may ask for (`timeout_s`): long builds and test suites.
const MAX_SHELL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// UTF-8 for PowerShell and for the programs it starts; older ones
/// (ipconfig) still write the OEM code page: see [`decode_output`].
const PS_BEFORE: &str =
    "chcp 65001 > $null; [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; ";
/// `powershell -Command` reduces the code of the last program to 0 or 1;
/// this returns the real one. Same outcome as without it otherwise: 0 when
/// the last command worked, 1 when a PowerShell command failed. Two cases
/// are told apart: a command that does not exist (127, as in `sh`), and a
/// program that worked but wrote to stderr with `2>&1`, which PowerShell 5
/// takes for a failure. It starts on its own line, after a `;`, so a comment
/// or an unfinished line at the end of the command does not join it, and has
/// no quotes that could close one left open there.
const PS_AFTER: &str = "\n;if ($?) { exit 0 }; \
    if ($LASTEXITCODE) { exit $LASTEXITCODE }; \
    if ($Error.Count) { \
    if ($Error[0].Exception -is [System.Management.Automation.CommandNotFoundException]) { exit 127 }; \
    if ($LASTEXITCODE -eq 0 -and $Error[0].Exception -is [System.Management.Automation.RemoteException]) { exit 0 } \
    }; exit 1";
/// The code of a command that does not exist.
const NOT_FOUND: i32 = 127;
/// The summary of a step whose command does not exist.
pub(crate) const NO_COMMAND: &str = "comando não encontrado";

fn timeout_of(args: &Value) -> Duration {
    limit_of(args, SHELL_TIMEOUT)
}

/// The time a call asks for, or `default`.
pub(crate) fn limit_of(args: &Value, default: Duration) -> Duration {
    int_arg(args, &["timeout_s"])
        .filter(|s| *s > 0)
        .map_or(default, |s| Duration::from_secs(s as u64))
        .min(MAX_SHELL_TIMEOUT)
}

/// `90` → "90 segundos", `120` → "2 minutos".
pub(crate) fn in_words(d: Duration) -> String {
    match d.as_secs() {
        1 => "1 segundo".into(),
        60 => "1 minuto".into(),
        s if s % 60 == 0 => format!("{} minutos", s / 60),
        s => format!("{s} segundos"),
    }
}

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
            &format!("Executa um comando no terminal ({shell}) na pasta do usuário. {asks} Limite de 2 minutos; para compilar, testar ou instalar dependências, aumente com timeout_s. Saída longa vem com o começo e o fim."),
            json!({"type":"object","properties":{"command":{"type":"string"},"cwd":{"type":"string"},"timeout_s":{"type":"integer","description":"Tempo máximo em segundos (padrão: 120; máximo: 1800)"}},"required":["command"]}),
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
            summary: match timeout_of(args) {
                t if t > SHELL_TIMEOUT => {
                    format!(
                        "{what} (em {}, por até {}): {cmd}",
                        dir.display(),
                        in_words(t)
                    )
                }
                _ => format!("{what} (em {}): {cmd}", dir.display()),
            },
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
            let wrapped = format!("{PS_BEFORE}{cmd}{PS_AFTER}");
            c.args(["-NoProfile", "-NonInteractive", "-Command", &wrapped]);
            c
        } else {
            let mut c = tokio::process::Command::new("sh");
            c.args(["-c", &cmd]);
            c
        };
        c.current_dir(&dir);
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
        let limit = timeout_of(args);
        match crate::process::run(c, limit, cancel).await {
            Ok(f) => report(&f, limit),
            Err(e) => ToolOutput::err(format!("não foi possível executar: {e}")),
        }
    }
}

/// What the model and the card get. Only a program that ran to its end has
/// an exit code; one that does not exist, was stopped or ran out of time is
/// a failed step. That a program does not exist, and what one wrote until its
/// time ended, are still something to answer from.
fn report(f: &Finished, limit: Duration) -> ToolOutput {
    let failed = |why: String, output: String| {
        let mut out = ToolOutput::err(why);
        if !output.is_empty() {
            out.content.push('\n');
            out.content.push_str(&output);
        }
        out
    };
    let code = match f.end {
        End::Cancelled => return ToolOutput::err("cancelado"),
        End::TimedOut => {
            let output = both(f);
            let evidence = !output.trim().is_empty();
            let mut out = failed(
                format!(
                    "o comando passou de {} e foi interrompido, com os programas que ele abriu",
                    in_words(limit)
                ),
                if evidence {
                    format!("Saída até ali:\n{output}")
                } else {
                    "Ele não tinha escrito nada.".into()
                },
            );
            out.evidence = evidence;
            return out;
        }
        End::Exited(None) => return failed("o comando foi encerrado pelo sistema".into(), both(f)),
        End::Exited(Some(code)) => code,
    };
    if code == NOT_FOUND {
        let mut out = failed(NO_COMMAND.into(), both(f));
        out.evidence = true;
        return out;
    }
    let mut out = ToolOutput::ok_limited(
        if code == 0 {
            "Comando concluído".to_string()
        } else {
            format!("Comando terminou com código {code}")
        },
        format!("código de saída: {code}\n{}", both(f)),
    );
    out.ok = code == 0;
    out.exit_code = Some(code);
    out
}

/// The output and, after it, the errors, within the tool's limit. When they
/// do not fit, the errors keep at least 40% of it.
fn both(f: &Finished) -> String {
    const ROOM: usize = MAX_TOOL_OUTPUT - 300;
    if f.stderr.is_blank() {
        return f.stdout.fit(ROOM);
    }
    let errors = f
        .stderr
        .chars()
        .min((ROOM * 2 / 5).max(ROOM.saturating_sub(f.stdout.chars())));
    format!(
        "{}\n[stderr]\n{}",
        f.stdout.fit(ROOM - errors),
        f.stderr.fit(errors)
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InternetLevel;
    use std::path::Path;
    use std::time::Instant;

    fn ctx(home: &Path) -> ToolContext {
        ToolContext {
            home: home.to_path_buf(),
            internet: InternetLevel::Off,
            search: Vec::new(),
            use_trash: false,
            artifacts_dir: home.join("a"),
            vision: false,
            browser: None,
            project: None,
            files: Default::default(),
        }
    }

    async fn run(home: &Path, args: Value) -> ToolOutput {
        ShellRun
            .run(&args, &ctx(home), &CancellationToken::new())
            .await
    }

    async fn sh(windows: &str, unix: &str) -> ToolOutput {
        let dir = tempfile::tempdir().unwrap();
        let cmd = if cfg!(windows) { windows } else { unix };
        run(dir.path(), json!({ "command": cmd })).await
    }

    #[tokio::test]
    async fn the_real_exit_code_comes_back() {
        let out = sh("cmd /c exit 7", "exit 7").await;
        assert_eq!((out.ok, out.exit_code), (false, Some(7)));
        assert!(out.summary.contains("código 7"), "{}", out.summary);
        let out = sh("echo oi # fim", "echo oi # fim").await;
        assert_eq!((out.ok, out.exit_code), (true, Some(0)));
        assert_eq!(out.content, "código de saída: 0\noi");
    }

    /// Cases where the text added after the command could change what it
    /// means or what it returns.
    #[cfg(windows)]
    #[tokio::test]
    async fn powershell_outcomes_stay_as_they_were() {
        for (cmd, code) in [
            ("cmd /c exit 7; echo ok", 0),
            ("Get-Item nao-existe", 1),
            ("cmd /c exit 0; Get-Item nao-existe", 1),
            ("exit 3", 3),
            ("throw 'x'", 1),
            (
                "cmd /c 'echo x 1>&2 & exit 5' 2>&1 | Select-Object -Last 3",
                5,
            ),
            // It worked, and only wrote to stderr.
            ("cmd /c 'echo x 1>&2' 2>&1", 0),
            ("cmd /c exit 5 | Select-Object -Last 3", 5),
            (
                "cmd /c 'echo x 1>&2 & exit 0' 2>&1 | Select-Object -Last 3",
                0,
            ),
            ("cmd /c exit 1 | Out-Null; echo ok", 0),
            // The code is the last command's, as for any other error.
            ("nao-existe-xyz; cmd /c exit 3", 3),
            ("nao-existe-xyz; echo ok", 0),
            // Left open: still an error, never joined to what comes after.
            ("echo 'abc", 1),
            ("echo \"abc", 1),
            ("$x =", 1),
            ("echo a |", 1),
            ("if (0) {", 1),
        ] {
            assert_eq!(sh(cmd, "").await.exit_code, Some(code), "{cmd}");
        }
    }

    #[tokio::test]
    async fn a_command_that_does_not_exist_has_no_exit_code() {
        for cmd in ["nao-existe-xyz", "nao-existe-xyz 2>&1"] {
            let out = sh(cmd, cmd).await;
            assert_eq!((out.ok, out.exit_code), (false, None), "{cmd}");
            assert!(out.evidence, "it answers \"is it installed?\"");
            assert_eq!(out.summary, "comando não encontrado");
            assert!(out.content.contains("nao-existe-xyz"), "{}", out.content);
        }
    }

    #[tokio::test]
    async fn the_last_line_and_the_errors_survive_a_long_output() {
        let out = sh(
            "[Console]::Out.WriteLine((1..50000 -replace '^', 'linha numero ') -join [char]10); \
             [Console]::Error.WriteLine('erro: faltou ;'); cmd /c exit 2",
            "seq 1 50000 | sed 's/^/linha numero /'; echo 'erro: faltou ;' >&2; exit 2",
        )
        .await;
        assert_eq!(out.exit_code, Some(2));
        let c = &out.content;
        assert!(c.starts_with("código de saída: 2\nlinha numero 1\n"));
        assert!(c.contains("linha numero 50000\n"), "{c}");
        assert!(c.contains("[stderr]\nerro: faltou ;"), "{c}");
        assert!(c.contains("omitida(s)"));
        assert!(c.chars().count() <= MAX_TOOL_OUTPUT);
    }

    #[tokio::test]
    async fn out_of_time_returns_what_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let cmd = if cfg!(windows) {
            "echo comecou; Start-Sleep 60"
        } else {
            "echo comecou; sleep 60"
        };
        let started = Instant::now();
        let out = run(dir.path(), json!({"command": cmd, "timeout_s": 5})).await;
        assert!(started.elapsed() < Duration::from_secs(20));
        assert_eq!((out.ok, out.exit_code), (false, None));
        assert!(out.evidence, "what it wrote may be the answer");
        assert!(
            out.summary.contains("passou de 5 segundos"),
            "{}",
            out.summary
        );
        assert!(
            out.content.contains("Saída até ali:\ncomecou"),
            "{}",
            out.content
        );
    }

    #[test]
    fn the_time_limit_is_shown_and_capped() {
        let dir = tempfile::tempdir().unwrap();
        let c = ctx(dir.path());
        let summary = |args: Value| ShellRun.intent(&args, &c).unwrap().summary;
        assert!(!summary(json!({"command": "make"})).contains("por até"));
        assert!(
            summary(json!({"command": "make", "timeout_s": 600})).contains("por até 10 minutos")
        );
        assert!(
            summary(json!({"command": "make", "timeout_s": 99999})).contains("por até 30 minutos")
        );
        assert_eq!(timeout_of(&json!({"timeout_s": 0})), SHELL_TIMEOUT);
    }

    /// "Parar" ends what the command started, not only the shell.
    #[tokio::test]
    async fn stopping_ends_the_programs_the_command_started() {
        let dir = tempfile::tempdir().unwrap();
        let tick = dir.path().join("tick.txt");
        // Bounded, in case the test fails.
        let cmd = if cfg!(windows) {
            "powershell -NoProfile -Command \"1..200 | % { Add-Content tick.txt x; Start-Sleep -Milliseconds 100 }\"; echo fim"
        } else {
            "(i=0; while [ $i -lt 200 ]; do echo x >> tick.txt; sleep 0.1; i=$((i+1)); done) & wait"
        };
        let (cancel, args) = (CancellationToken::new(), json!({ "command": cmd }));
        let c = ctx(dir.path());
        let size = || std::fs::metadata(&tick).map_or(0, |m| m.len());
        let stop = async {
            for _ in 0..300 {
                if size() > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            cancel.cancel();
        };
        let (out, ()) = tokio::join!(ShellRun.run(&args, &c, &cancel), stop);
        assert_eq!((out.ok, out.exit_code), (false, None));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let then = size();
        assert!(then > 0, "it had started");
        tokio::time::sleep(Duration::from_millis(1_000)).await;
        assert_eq!(size(), then, "the grandchild is still writing");
    }

    /// A program opened by a command that ended normally stays open.
    #[tokio::test]
    async fn what_a_finished_command_opened_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let cmd = if cfg!(windows) {
            "Start-Process powershell -WindowStyle Hidden -ArgumentList '-NoProfile','-Command','Start-Sleep 2; Set-Content depois.txt x'"
        } else {
            "(sleep 2; echo x > depois.txt) > /dev/null 2>&1 &"
        };
        let out = run(dir.path(), json!({ "command": cmd })).await;
        assert!(out.ok, "{}", out.content);
        let file = dir.path().join("depois.txt");
        assert!(!file.exists());
        for _ in 0..200 {
            if file.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the program was ended with the command");
    }
}
