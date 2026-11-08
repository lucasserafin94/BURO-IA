//! Terminal commands that only read: listing folders, reading a file inside
//! the folders the agent may read, process and service lists, the date, the
//! user name, versions, `git status`/`log`… They run without an approval
//! card (in every permission mode), as `fs_list` and `fs_read` do, and are
//! still audited (`Permission::ShellRead`).
//!
//! The check is an allowlist on the command's text, strict on purpose:
//! anything it does not fully understand is a normal terminal command and
//! asks. A read-only command is one command, or a pipeline whose first
//! stage is a listed reader and whose other stages are pure formatters
//! (`Select-Object`, `Sort-Object`, `Where-Object`, `Measure-Object`,
//! `Format-Table`/`List`, `Out-String`, `findstr`, `Select-String`), with
//! only known parameters. Refused anywhere: redirection, `;`, `&&`, `||`,
//! `&` and `.` invocation, `$` outside a filter block, subexpressions,
//! `@`, `[`, `#`, backticks, line breaks, any non-ASCII character that is
//! not a letter or digit (PowerShell reads `–`/`—` as `-` and `‘’“”` as
//! quotes), parameters it does not know (`-EncodedCommand`, `-ComputerName`,
//! `--output`…) and every other command (`Set-Content`, `Out-File`,
//! `Tee-Object`, `Invoke-Expression`, `ForEach-Object`, `rm`…).
//!
//! Paths are checked with the same rules as `fs_read` ([`readable`]),
//! relative to the command's folder; a wildcard is accepted only in the
//! last part, and every entry it matches must be readable. Provider paths
//! (`Env:`, `HKLM:`, `Cert:`), network paths (`\\server`), 8.3 names and
//! alternate streams are refused. Readers never take paths from the
//! pipeline (`gci | Get-Content` asks), so a listing cannot feed a read.

use crate::paths::{contains_protected, inside, readable, real_path};
use std::path::{Path, PathBuf};

/// Whether `cmd`, run in `cwd`, only reads (see the module docs).
pub fn is_read_only(cmd: &str, cwd: &Path, home: &Path) -> bool {
    let Some(stages) = parse(cmd) else {
        return false;
    };
    let env = Env { cwd, home };
    let mut lister_before = false;
    for (i, stage) in stages.iter().enumerate() {
        let Some(Token::Word(name)) = stage.first() else {
            return false;
        };
        if name.quoted {
            return false;
        }
        let name = name.text.to_ascii_lowercase();
        let args = &stage[1..];
        let ok = if i == 0 {
            reader(&name, args, &env) || formatter(&name, args, false, &env)
        } else {
            formatter(&name, args, lister_before, &env)
        };
        if !ok {
            return false;
        }
        if matches!(
            name.as_str(),
            "get-childitem" | "gci" | "dir" | "ls" | "get-item" | "gi"
        ) {
            lister_before = true;
        }
    }
    true
}

/// Environment for git when a read-only command runs: a repository's own
/// config cannot start a program on `git status` (`core.fsmonitor`) or on
/// `git log` (`log.showSignature` → `gpg.program`), and `git status` does
/// not rewrite the index.
pub const GIT_READ_ENV: [(&str, &str); 6] = [
    ("GIT_CONFIG_COUNT", "2"),
    ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
    ("GIT_CONFIG_VALUE_0", "false"),
    ("GIT_CONFIG_KEY_1", "log.showSignature"),
    ("GIT_CONFIG_VALUE_1", "false"),
    ("GIT_OPTIONAL_LOCKS", "0"),
];

struct Env<'a> {
    cwd: &'a Path,
    home: &'a Path,
}

#[derive(Debug, Clone, PartialEq)]
struct Word {
    text: String,
    /// Any part of it was in quotes (then it is never a parameter).
    quoted: bool,
    /// The parts between unquoted commas (`a,b` is an array).
    parts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(Word),
    /// `{ … }`: a filter block for `Where-Object`/`Sort-Object`.
    Block(String),
}

/// Splits the command into pipeline stages of tokens; `None` when it has
/// anything outside the small grammar the allowlist understands.
fn parse(cmd: &str) -> Option<Vec<Vec<Token>>> {
    if cmd.contains("--%") {
        return None;
    }
    for c in cmd.chars() {
        if c.is_control() && c != '\t' {
            return None;
        }
        if !c.is_ascii() && !c.is_alphanumeric() {
            return None;
        }
        if matches!(c, '`' | ';' | '&' | '>' | '<' | '#' | '@' | '[' | ']') {
            return None;
        }
    }
    let mut stages: Vec<Vec<Token>> = vec![Vec::new()];
    let mut cur: Option<Word> = None;
    let mut part = String::new();
    let mut chars = cmd.chars().peekable();
    fn flush(cur: &mut Option<Word>, part: &mut String, stages: &mut [Vec<Token>]) {
        if let Some(mut w) = cur.take() {
            w.parts.push(std::mem::take(part));
            if let Some(stage) = stages.last_mut() {
                stage.push(Token::Word(w));
            }
        }
        part.clear();
    }
    fn word(cur: &mut Option<Word>) -> &mut Word {
        cur.get_or_insert_with(|| Word {
            text: String::new(),
            quoted: false,
            parts: Vec::new(),
        })
    }
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => flush(&mut cur, &mut part, &mut stages),
            '|' => {
                flush(&mut cur, &mut part, &mut stages);
                if stages.last().is_none_or(|s| s.is_empty()) {
                    return None;
                }
                stages.push(Vec::new());
            }
            '\'' | '"' => {
                let w = word(&mut cur);
                w.quoted = true;
                loop {
                    match chars.next() {
                        None => return None,
                        Some(q) if q == c => {
                            // '' (or "") inside the string is one quote.
                            if chars.peek() == Some(&c) {
                                chars.next();
                                w.text.push(c);
                                part.push(c);
                            } else {
                                break;
                            }
                        }
                        // Variables expand in double quotes; refused in both.
                        Some('$') => return None,
                        Some(o) => {
                            w.text.push(o);
                            part.push(o);
                        }
                    }
                }
            }
            '{' => {
                if cur.is_some() {
                    return None;
                }
                let mut body = String::new();
                loop {
                    match chars.next() {
                        None | Some('{') => return None,
                        Some('}') => break,
                        Some(o) => body.push(o),
                    }
                }
                if let Some(stage) = stages.last_mut() {
                    stage.push(Token::Block(body));
                }
            }
            '}' | '$' | '(' | ')' => return None,
            ',' => {
                let w = word(&mut cur);
                w.text.push(',');
                w.parts.push(std::mem::take(&mut part));
            }
            o => {
                word(&mut cur).text.push(o);
                part.push(o);
            }
        }
    }
    flush(&mut cur, &mut part, &mut stages);
    if stages.iter().any(|s| s.is_empty()) {
        return None;
    }
    Some(stages)
}

/// What a parameter or a positional argument holds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// A path checked with the `fs_read` rules.
    Path,
    /// Plain text (a name, a property, a number): never run.
    Text,
    /// A name pattern (`*.pdf`), no folder in it.
    Pattern,
    /// A process, service or command name.
    Name,
}

struct Spec {
    switches: &'static [&'static str],
    values: &'static [(&'static str, Kind)],
    /// Kinds of the positional arguments, in order (more are refused).
    positional: &'static [Kind],
    /// Accepts one `{ … }` filter block.
    block: bool,
}

/// Arguments of a PowerShell command, sorted by the spec. `None` when one
/// does not fit.
struct Parsed {
    switches: Vec<String>,
    values: Vec<(String, Kind, Word)>,
    positional: Vec<(Kind, Word)>,
}

fn parse_args(args: &[Token], spec: &Spec) -> Option<Parsed> {
    let mut out = Parsed {
        switches: Vec::new(),
        values: Vec::new(),
        positional: Vec::new(),
    };
    let mut blocks = 0;
    let mut i = 0;
    while i < args.len() {
        let w = match &args[i] {
            Token::Block(b) => {
                blocks += 1;
                if !spec.block || blocks > 1 || !block_ok(b) {
                    return None;
                }
                i += 1;
                continue;
            }
            Token::Word(w) => w,
        };
        if !w.quoted && w.text.starts_with('-') {
            let (name, inline) = match w.text.split_once(':') {
                Some((n, v)) => (n.to_ascii_lowercase(), Some(v.to_string())),
                None => (w.text.to_ascii_lowercase(), None),
            };
            if let Some((_, kind)) = spec.values.iter().find(|(n, _)| *n == name) {
                let value = match inline {
                    Some(v) if !v.is_empty() => Word {
                        parts: v.split(',').map(str::to_string).collect(),
                        text: v,
                        quoted: false,
                    },
                    Some(_) => return None,
                    None => {
                        i += 1;
                        match args.get(i) {
                            Some(Token::Word(v)) if v.quoted || !v.text.starts_with('-') => {
                                v.clone()
                            }
                            _ => return None,
                        }
                    }
                };
                out.values.push((name, *kind, value));
            } else if inline.is_none() && spec.switches.contains(&name.as_str()) {
                out.switches.push(name);
            } else {
                return None;
            }
        } else {
            let kind = *spec.positional.get(out.positional.len())?;
            out.positional.push((kind, w.clone()));
        }
        i += 1;
    }
    Some(out)
}

/// Whether every value in `p` is acceptable for its kind.
fn values_ok(p: &Parsed, env: &Env<'_>) -> bool {
    p.values
        .iter()
        .map(|(_, k, w)| (*k, w))
        .chain(p.positional.iter().map(|(k, w)| (*k, w)))
        .all(|(k, w)| value_ok(k, w, env))
}

fn value_ok(kind: Kind, w: &Word, env: &Env<'_>) -> bool {
    match kind {
        Kind::Text => true,
        Kind::Path => w.parts.iter().all(|p| path_ok(p, env).is_some()),
        Kind::Pattern => w
            .parts
            .iter()
            .all(|p| !p.is_empty() && !p.contains(['/', '\\', ':'])),
        Kind::Name => w.parts.iter().all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '*' | ' '))
        }),
    }
}

/// The readable paths `raw` names (several with a wildcard in the last
/// part), or `None` when any is off limits or the form is not a plain
/// file system path.
fn path_ok(raw: &str, env: &Env<'_>) -> Option<Vec<PathBuf>> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with("\\\\") || raw.starts_with("//") {
        return None;
    }
    let chars: Vec<char> = raw.chars().collect();
    // A colon only as a drive letter followed by a separator (`C:\`): not
    // `Env:`, `HKLM:\`, `C:foo` or `a.txt:stream`.
    for (i, c) in chars.iter().enumerate() {
        if *c == ':'
            && !(i == 1
                && chars[0].is_ascii_alphabetic()
                && matches!(chars.get(2), Some('\\') | Some('/')))
        {
            return None;
        }
    }
    // `~` only as the home folder (`~`, `~\x`): not an 8.3 name (`PROGRA~1`).
    for (i, c) in chars.iter().enumerate() {
        if *c == '~' && !(i == 0 && matches!(chars.get(1), None | Some('\\') | Some('/'))) {
            return None;
        }
    }
    let full = |s: &str| -> Option<PathBuf> {
        let s = if s.starts_with('~') || is_drive_absolute(s) {
            s.to_string()
        } else {
            env.cwd.join(s).display().to_string()
        };
        readable(&s, env.home).ok()
    };
    let (parent, last) = match raw.rfind(['\\', '/']) {
        Some(i) => (&raw[..=i], &raw[i + 1..]),
        None => ("", raw),
    };
    if parent.contains(['*', '?']) {
        return None;
    }
    if !last.contains(['*', '?']) {
        return full(raw).map(|p| vec![p]);
    }
    let dir = full(if parent.is_empty() { "." } else { parent })?;
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Some(Vec::new());
    };
    let mut out = Vec::new();
    for (n, e) in entries.flatten().enumerate() {
        if n > 20_000 {
            return None;
        }
        let name = e.file_name().to_string_lossy().to_string();
        if glob(&last.to_lowercase(), &name.to_lowercase()) {
            out.push(full(&e.path().display().to_string())?);
        }
    }
    Some(out)
}

fn is_drive_absolute(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
}

/// `*` and `?` wildcards.
fn glob(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// A folder listed with `-Recurse`/`-Depth`: inside the user's folder but
/// not the whole of it, and with no protected area below it (BURO's data,
/// `AppData\…\Protect`, browser profiles…).
fn recursion_ok(p: &Path, env: &Env<'_>) -> bool {
    let home = real_path(env.home);
    inside(p, &home) && !inside(&home, p) && !contains_protected(p)
}

/// Comparison operators of `Where-Object` (with the `i`/`c` forms).
const OPERATORS: &[&str] = &[
    "eq",
    "ne",
    "gt",
    "ge",
    "lt",
    "le",
    "like",
    "notlike",
    "match",
    "notmatch",
    "contains",
    "notcontains",
    "in",
    "notin",
];

fn operator(word: &str) -> bool {
    let w = word.trim_start_matches('-');
    let base = w
        .strip_prefix('c')
        .or_else(|| w.strip_prefix('i'))
        .filter(|b| OPERATORS.contains(b))
        .unwrap_or(w);
    OPERATORS.contains(&base) || matches!(w, "not" | "and" | "or" | "xor" | "is" | "isnot")
}

/// A filter block that only compares: `$_`/`$PSItem`, properties (never a
/// method call), comparison and logic operators, numbers, strings and
/// parentheses. Any bare word would be a command; `=` an assignment.
fn block_ok(body: &str) -> bool {
    let c: Vec<char> = body.chars().collect();
    let mut i = 0;
    let ident = |i: &mut usize| -> String {
        let start = *i;
        while *i < c.len() && (c[*i].is_ascii_alphanumeric() || c[*i] == '_') {
            *i += 1;
        }
        c[start..*i].iter().collect::<String>().to_ascii_lowercase()
    };
    let mut values = 0;
    while i < c.len() {
        match c[i] {
            ' ' | '\t' | '(' | ')' | '!' => i += 1,
            '$' => {
                i += 1;
                let v = ident(&mut i);
                if !matches!(v.as_str(), "_" | "psitem" | "true" | "false" | "null") {
                    return false;
                }
                values += 1;
            }
            '.' => {
                i += 1;
                if i < c.len() && c[i] == '.' {
                    return false;
                }
                if ident(&mut i).is_empty() {
                    return false;
                }
                let mut j = i;
                while j < c.len() && c[j].is_whitespace() {
                    j += 1;
                }
                if j < c.len() && c[j] == '(' {
                    return false;
                }
            }
            '-' => {
                i += 1;
                if i < c.len() && c[i].is_ascii_digit() {
                    continue;
                }
                if !operator(&ident(&mut i)) {
                    return false;
                }
            }
            '\'' | '"' => {
                let q = c[i];
                i += 1;
                loop {
                    match c.get(i) {
                        None => return false,
                        Some(&x) if x == q => {
                            i += 1;
                            if c.get(i) == Some(&q) {
                                i += 1;
                            } else {
                                break;
                            }
                        }
                        Some('$') => return false,
                        Some(_) => i += 1,
                    }
                }
                values += 1;
            }
            d if d.is_ascii_digit() => {
                let n = ident(&mut i);
                let digits = n.trim_end_matches(|x: char| x.is_ascii_alphabetic());
                let suffix = &n[digits.len()..];
                if !matches!(suffix, "" | "kb" | "mb" | "gb" | "tb" | "pb")
                    || !digits.chars().all(|x| x.is_ascii_digit())
                {
                    return false;
                }
                if i < c.len() && c[i] == '.' && c.get(i + 1).is_some_and(char::is_ascii_digit) {
                    i += 1;
                    ident(&mut i);
                }
                values += 1;
            }
            _ => return false,
        }
    }
    values > 0
}

// ------------------------------------------------------------ the readers

const LIST: Spec = Spec {
    switches: &[
        "-recurse",
        "-force",
        "-name",
        "-file",
        "-directory",
        "-hidden",
        "-system",
        "-readonly",
    ],
    values: &[
        ("-path", Kind::Path),
        ("-literalpath", Kind::Path),
        ("-filter", Kind::Pattern),
        ("-include", Kind::Pattern),
        ("-exclude", Kind::Pattern),
        ("-depth", Kind::Text),
        ("-attributes", Kind::Text),
    ],
    positional: &[Kind::Path],
    block: false,
};

const CONTENT: Spec = Spec {
    switches: &["-raw"],
    values: &[
        ("-path", Kind::Path),
        ("-literalpath", Kind::Path),
        ("-totalcount", Kind::Text),
        ("-head", Kind::Text),
        ("-first", Kind::Text),
        ("-tail", Kind::Text),
        ("-last", Kind::Text),
        ("-encoding", Kind::Text),
        ("-readcount", Kind::Text),
    ],
    positional: &[Kind::Path],
    block: false,
};

const ITEM: Spec = Spec {
    switches: &["-force", "-isvalid"],
    values: &[
        ("-path", Kind::Path),
        ("-literalpath", Kind::Path),
        ("-pathtype", Kind::Text),
    ],
    positional: &[Kind::Path],
    block: false,
};

const PROCESS: Spec = Spec {
    switches: &["-fileversioninfo", "-module"],
    values: &[("-name", Kind::Name), ("-id", Kind::Text)],
    positional: &[Kind::Name],
    block: false,
};

const SERVICE: Spec = Spec {
    switches: &["-dependentservices", "-requiredservices"],
    values: &[("-name", Kind::Name), ("-displayname", Kind::Name)],
    positional: &[Kind::Name],
    block: false,
};

const DATE: Spec = Spec {
    switches: &[],
    values: &[("-format", Kind::Text), ("-uformat", Kind::Text)],
    positional: &[Kind::Text],
    block: false,
};

const COMPUTER: Spec = Spec {
    switches: &[],
    values: &[("-property", Kind::Text)],
    positional: &[Kind::Text],
    block: false,
};

const COMMAND: Spec = Spec {
    switches: &["-all", "-syntax"],
    values: &[
        ("-name", Kind::Name),
        ("-commandtype", Kind::Text),
        ("-module", Kind::Name),
    ],
    positional: &[Kind::Name],
    block: false,
};

const SEARCH: Spec = Spec {
    switches: &[
        "-simplematch",
        "-casesensitive",
        "-notmatch",
        "-allmatches",
        "-quiet",
        "-list",
        "-raw",
        "-noemphasis",
    ],
    values: &[
        ("-path", Kind::Path),
        ("-literalpath", Kind::Path),
        ("-pattern", Kind::Text),
        ("-context", Kind::Text),
        ("-encoding", Kind::Text),
    ],
    positional: &[Kind::Text, Kind::Path],
    block: false,
};

/// The first stage of a read-only pipeline.
fn reader(name: &str, args: &[Token], env: &Env<'_>) -> bool {
    let ps = |spec: &Spec| parse_args(args, spec).filter(|p| values_ok(p, env));
    match name {
        "get-childitem" | "gci" | "dir" | "ls" => {
            let Some(p) = ps(&LIST) else {
                return false;
            };
            let recurse = p.switches.iter().any(|s| s == "-recurse")
                || p.values.iter().any(|(n, _, _)| n == "-depth");
            if !recurse {
                return true;
            }
            let paths: Vec<&Word> = p
                .values
                .iter()
                .filter(|(_, k, _)| *k == Kind::Path)
                .map(|(_, _, w)| w)
                .chain(p.positional.iter().map(|(_, w)| w))
                .collect();
            if paths.is_empty() {
                return recursion_ok(&real_path(env.cwd), env);
            }
            paths.iter().all(|w| {
                w.parts.iter().all(|part| {
                    path_ok(part, env).is_some_and(|ps| ps.iter().all(|p| recursion_ok(p, env)))
                })
            })
        }
        "get-content" | "gc" | "type" | "cat" => ps(&CONTENT).is_some_and(|p| has_path(&p)),
        "get-item" | "gi" | "test-path" => ps(&ITEM).is_some_and(|p| has_path(&p)),
        "select-string" | "sls" => ps(&SEARCH).is_some_and(|p| has_path(&p)),
        "get-process" | "ps" | "gps" => ps(&PROCESS).is_some(),
        "get-service" | "gsv" => ps(&SERVICE).is_some(),
        "get-date" => ps(&DATE).is_some(),
        "get-location" | "gl" | "pwd" | "hostname" => args.is_empty(),
        "get-computerinfo" | "gin" => ps(&COMPUTER).is_some(),
        "get-command" | "gcm" => ps(&COMMAND).is_some(),
        "systeminfo" => native_flags(args, &["/fo", "/nh", "list", "table", "csv"]),
        "whoami" => native_flags(
            args,
            &[
                "/user", "/groups", "/priv", "/all", "/upn", "/fqdn", "/logonid", "/fo", "/nh",
                "list", "table", "csv",
            ],
        ),
        "where.exe" => {
            !args.is_empty()
                && words(args).is_some_and(|ws| {
                    ws.iter().all(|w| {
                        !w.text.is_empty()
                            && w.text
                                .chars()
                                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '*'))
                    })
                })
        }
        "git" => git(args, env),
        "python" | "python3" | "py" | "node" | "cargo" | "rustc" => {
            version_only(args)
                && (!matches!(name, "cargo" | "rustc") || !rust_toolchain_file(env.cwd))
        }
        "npm" => version_only(args) || npm_ls(args),
        "pip" | "pip3" => version_only(args) || pip_read(args),
        _ => false,
    }
}

/// A reader with a path: one given, never one from the pipeline.
fn has_path(p: &Parsed) -> bool {
    p.positional.iter().any(|(k, _)| *k == Kind::Path)
        || p.values.iter().any(|(_, k, _)| *k == Kind::Path)
}

/// The words of `args`, unquoted parts included; `None` with a block.
fn words(args: &[Token]) -> Option<Vec<&Word>> {
    args.iter()
        .map(|t| match t {
            Token::Word(w) => Some(w),
            Token::Block(_) => None,
        })
        .collect()
}

fn native_flags(args: &[Token], allowed: &[&str]) -> bool {
    words(args).is_some_and(|ws| {
        ws.iter()
            .all(|w| allowed.contains(&w.text.to_ascii_lowercase().as_str()))
    })
}

fn version_only(args: &[Token]) -> bool {
    matches!(
        words(args).as_deref(),
        Some([w]) if matches!(w.text.as_str(), "--version" | "-v" | "-V")
    )
}

/// `rustup` reads `rust-toolchain(.toml)` from the folder and its parents,
/// and such a file may point at any program: `cargo --version` there asks.
fn rust_toolchain_file(cwd: &Path) -> bool {
    cwd.ancestors()
        .any(|d| d.join("rust-toolchain").exists() || d.join("rust-toolchain.toml").exists())
}

fn npm_ls(args: &[Token]) -> bool {
    let Some(ws) = words(args) else {
        return false;
    };
    let Some((sub, rest)) = ws.split_first() else {
        return false;
    };
    matches!(sub.text.as_str(), "ls" | "list")
        && rest.iter().all(|w| {
            let t = w.text.to_ascii_lowercase();
            matches!(
                t.as_str(),
                "--all"
                    | "-a"
                    | "-g"
                    | "--global"
                    | "--json"
                    | "--long"
                    | "--parseable"
                    | "--prod"
                    | "--dev"
            ) || t.starts_with("--depth=")
                || (!t.starts_with('-')
                    && t.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@')))
        })
}

fn pip_read(args: &[Token]) -> bool {
    let Some(ws) = words(args) else {
        return false;
    };
    let Some((sub, rest)) = ws.split_first() else {
        return false;
    };
    let plain = |t: &str| {
        t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    match sub.text.as_str() {
        "list" => rest.iter().all(|w| {
            let t = w.text.to_ascii_lowercase();
            matches!(
                t.as_str(),
                "-l" | "--local" | "--user" | "--not-required" | "-v" | "--verbose"
            ) || t.starts_with("--format=")
        }),
        "show" => {
            !rest.is_empty()
                && rest.iter().all(|w| {
                    matches!(w.text.as_str(), "-f" | "--files")
                        || (!w.text.starts_with('-') && plain(&w.text))
                })
        }
        _ => false,
    }
}

/// Git options that write a file, run a program or reach another
/// repository or folder, refused in every read-only git command.
const GIT_DENIED: &[&str] = &[
    "--output",
    "--ext-diff",
    "--textconv",
    "--show-signature",
    "--config-env",
    "--git-dir",
    "--work-tree",
    "--exec-path",
    "--no-index",
    "--open-files-in-pager",
    "--namespace",
    "--super-prefix",
    "--upload-pack",
    "--exec",
    "--paginate",
];

/// Options that make git compare file contents, where a repository's
/// config could run a program (external diff, `textconv`).
fn git_compares_content(t: &str) -> bool {
    matches!(
        t,
        "-p" | "-u" | "--patch" | "--cc" | "--full-diff" | "--check"
    ) || [
        "-U",
        "--unified",
        "--stat",
        "--numstat",
        "--shortstat",
        "--dirstat",
        "--patch-with",
        "--word-diff",
        "--color-words",
        "-L",
        "-S",
        "-G",
        "--pickaxe",
        "--find-object",
    ]
    .iter()
    .any(|p| t.starts_with(p))
}

fn git(args: &[Token], env: &Env<'_>) -> bool {
    let Some(ws) = words(args) else {
        return false;
    };
    let mut i = 0;
    let mut cwd = env.cwd.to_path_buf();
    // Global options: only `-C <folder>` and `--no-pager`.
    while let Some(w) = ws.get(i) {
        match w.text.as_str() {
            "-C" => {
                let Some(dir) = ws.get(i + 1) else {
                    return false;
                };
                match path_ok(&dir.text, env).as_deref() {
                    Some([p]) => cwd = p.clone(),
                    _ => return false,
                }
                i += 2;
            }
            "--no-pager" => i += 1,
            _ => break,
        }
    }
    let Some(sub) = ws.get(i) else {
        return false;
    };
    let rest: Vec<&str> = ws[i + 1..].iter().map(|w| w.text.as_str()).collect();
    if matches!(sub.text.as_str(), "--version" | "-v" | "version") {
        return rest.is_empty() && i == 0;
    }
    let lowered: Vec<String> = rest.iter().map(|t| t.to_ascii_lowercase()).collect();
    if lowered.iter().any(|t| {
        t == "-c" || t == "-o" || t.contains("%g") || GIT_DENIED.iter().any(|d| t.starts_with(d))
    }) {
        return false;
    }
    let local = Env {
        cwd: &cwd,
        home: env.home,
    };
    // A plain word is a revision or a path: a path must be readable, and
    // a word that is not a file is a revision only if it cannot be read as
    // a path somewhere else.
    let operand_ok = |t: &str| {
        path_ok(t, &local).is_some()
            || (!t.contains(['/', '\\', ':', '*', '?']) && !cwd.join(t).exists())
    };
    let operands_ok = || {
        rest.iter()
            .filter(|t| !t.starts_with('-'))
            .all(|t| operand_ok(t))
    };
    match sub.text.as_str() {
        "status" => operands_ok(),
        "log" => {
            operands_ok() && (!rest.iter().any(|t| git_compares_content(t)) || no_external(&rest))
        }
        "diff" | "show" => {
            let names_only = rest
                .iter()
                .any(|t| matches!(*t, "--name-only" | "--name-status"))
                && !rest.iter().any(|t| git_compares_content(t));
            operands_ok() && (names_only || no_external(&rest))
        }
        "branch" => {
            const FLAGS: &[&str] = &[
                "-a",
                "--all",
                "-r",
                "--remotes",
                "-v",
                "-vv",
                "--verbose",
                "--list",
                "-l",
                "--show-current",
                "--merged",
                "--no-merged",
                "--contains",
                "--no-contains",
                "--points-at",
            ];
            let filters = rest.iter().any(|t| {
                matches!(
                    *t,
                    "--list"
                        | "-l"
                        | "--merged"
                        | "--no-merged"
                        | "--contains"
                        | "--no-contains"
                        | "--points-at"
                )
            });
            rest.iter().all(|t| {
                if t.starts_with('-') {
                    FLAGS.contains(t) || t.starts_with("--sort=") || t.starts_with("--format=")
                } else {
                    // A name without a filter creates a branch.
                    filters && !t.contains(['/', '\\', ':'])
                }
            })
        }
        "remote" => matches!(rest.as_slice(), [] | ["-v"] | ["--verbose"]),
        _ => false,
    }
}

/// Content comparison with the repository's external programs turned off.
fn no_external(rest: &[&str]) -> bool {
    rest.contains(&"--no-ext-diff") && rest.contains(&"--no-textconv")
}

// ---------------------------------------------------------- the formatters

const SELECT: Spec = Spec {
    switches: &["-unique"],
    values: &[
        ("-property", Kind::Text),
        ("-first", Kind::Text),
        ("-last", Kind::Text),
        ("-skip", Kind::Text),
        ("-skiplast", Kind::Text),
        ("-index", Kind::Text),
        ("-expandproperty", Kind::Text),
        ("-excludeproperty", Kind::Text),
    ],
    positional: &[Kind::Text],
    block: false,
};

const SORT: Spec = Spec {
    switches: &["-descending", "-unique", "-casesensitive", "-stable"],
    values: &[
        ("-property", Kind::Text),
        ("-top", Kind::Text),
        ("-bottom", Kind::Text),
    ],
    positional: &[Kind::Text],
    block: true,
};

const MEASURE: Spec = Spec {
    switches: &[
        "-sum",
        "-average",
        "-maximum",
        "-minimum",
        "-line",
        "-word",
        "-character",
        "-ignorewhitespace",
        "-allstats",
        "-standarddeviation",
    ],
    values: &[("-property", Kind::Text)],
    positional: &[Kind::Text],
    block: false,
};

const TABLE: Spec = Spec {
    switches: &[
        "-autosize",
        "-wrap",
        "-hidetableheaders",
        "-force",
        "-repeatheader",
    ],
    values: &[("-property", Kind::Text), ("-groupby", Kind::Text)],
    positional: &[Kind::Text],
    block: false,
};

const LIST_FORMAT: Spec = Spec {
    switches: &["-force"],
    values: &[("-property", Kind::Text), ("-groupby", Kind::Text)],
    positional: &[Kind::Text],
    block: false,
};

const OUT_STRING: Spec = Spec {
    switches: &["-stream", "-nonewline"],
    values: &[("-width", Kind::Text)],
    positional: &[],
    block: false,
};

/// Text filter after a pipe: no path, so it reads only what it is given.
const SEARCH_PIPED: Spec = Spec {
    switches: SEARCH.switches,
    values: &[
        ("-pattern", Kind::Text),
        ("-context", Kind::Text),
        ("-encoding", Kind::Text),
    ],
    positional: &[Kind::Text],
    block: false,
};

/// A stage that only reshapes what it receives. `lister_before`: a folder
/// listing is upstream, so `Select-String` would open the listed files.
fn formatter(name: &str, args: &[Token], lister_before: bool, env: &Env<'_>) -> bool {
    let ok = |spec: &Spec| parse_args(args, spec).is_some_and(|p| values_ok(&p, env));
    match name {
        "select-object" | "select" => ok(&SELECT),
        "sort-object" | "sort" => ok(&SORT),
        "where-object" | "where" | "?" => where_ok(args),
        "measure-object" | "measure" => ok(&MEASURE),
        "format-table" | "ft" => ok(&TABLE),
        "format-list" | "fl" => ok(&LIST_FORMAT),
        "out-string" => ok(&OUT_STRING),
        "select-string" | "sls" => !lister_before && ok(&SEARCH_PIPED),
        "findstr" => findstr_ok(args),
        _ => false,
    }
}

fn where_ok(args: &[Token]) -> bool {
    if let [Token::Block(b)] = args {
        return block_ok(b);
    }
    // `Where-Object Name -eq 'x'`: a property, an operator, a value.
    let Some(ws) = words(args) else {
        return false;
    };
    let mut positional = 0;
    let mut ops = 0;
    for w in ws {
        if !w.quoted && w.text.starts_with('-') {
            if !operator(&w.text.to_ascii_lowercase()) {
                return false;
            }
            ops += 1;
        } else {
            positional += 1;
        }
    }
    ops <= 1 && (1..=2).contains(&positional)
}

/// `findstr` after a pipe: options and one pattern, no file.
fn findstr_ok(args: &[Token]) -> bool {
    let Some(ws) = words(args) else {
        return false;
    };
    let mut patterns = 0;
    let mut literal = false;
    for w in ws {
        let t = w.text.to_ascii_lowercase();
        if t.starts_with("/c:") {
            literal = true;
        } else if t.starts_with('/') && !w.quoted {
            if !matches!(
                t.as_str(),
                "/i" | "/v" | "/n" | "/r" | "/l" | "/b" | "/e" | "/x"
            ) {
                return false;
            }
        } else {
            patterns += 1;
        }
    }
    (literal && patterns == 0) || (!literal && patterns == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dirs {
        root: PathBuf,
        home: PathBuf,
    }

    impl Drop for Dirs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn dirs() -> Dirs {
        let root = std::env::temp_dir().join(format!("buro-shell-read-{}", uuid::Uuid::new_v4()));
        let home = root.join("home");
        for d in [
            "Documents/proj",
            ".ssh",
            "AppData/Roaming/Microsoft/Protect",
        ] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        std::fs::write(home.join("Documents/notas.txt"), "oi").unwrap();
        std::fs::write(home.join("Documents/b.txt"), "oi").unwrap();
        std::fs::write(home.join(".ssh/id_rsa"), "x").unwrap();
        std::fs::write(home.join(".git-credentials"), "x").unwrap();
        let home = real_path(&home);
        Dirs { root, home }
    }

    fn ro(d: &Dirs, cmd: &str) -> bool {
        is_read_only(cmd, &d.home.join("Documents"), &d.home)
    }

    #[test]
    fn plain_reads_are_read_only() {
        let d = dirs();
        for cmd in [
            "dir",
            "ls",
            "gci",
            "Get-ChildItem",
            "GET-CHILDITEM -Force",
            "Get-ChildItem proj -File",
            "Get-ChildItem -Path proj -Filter *.txt",
            "dir *.txt",
            "Get-ChildItem proj -Recurse",
            "Get-Content notas.txt",
            "type notas.txt",
            "cat .\\notas.txt",
            "gc notas.txt -TotalCount 5",
            "Get-Content -Path 'notas.txt' -Raw",
            "Get-Content ~/Documents/notas.txt",
            "Get-Content notas.txt,b.txt",
            "Test-Path notas.txt",
            "Get-Item notas.txt",
            "Get-Process",
            "ps",
            "Get-Process chrome",
            "Get-Service -Name wuauserv",
            "Get-Date",
            "Get-Date -Format 'dd/MM/yyyy HH:mm'",
            "Get-Location",
            "pwd",
            "Get-ComputerInfo",
            "systeminfo",
            "systeminfo /fo csv",
            "whoami",
            "whoami /all",
            "hostname",
            "where.exe git",
            "Get-Command python",
            "git status",
            "git status --short",
            "git log --oneline -n 10",
            "git log --format=%H",
            "git branch",
            "git branch -a -v",
            "git remote -v",
            "git diff --name-only",
            "git diff --no-ext-diff --no-textconv",
            "git show --no-ext-diff --no-textconv HEAD",
            "git --version",
            "python --version",
            "node -v",
            "npm -v",
            "npm ls --depth=0",
            "pip list",
            "pip show requests",
            "Get-ChildItem | Sort-Object Length -Descending | Select-Object -First 5",
            "Get-Process | Where-Object { $_.CPU -gt 100 } | Format-Table -AutoSize",
            "Get-Process | Where-Object CPU -gt 100",
            "gci | ? { $_.Length -gt 1mb -and $_.Name -like '*.txt' }",
            "Get-ChildItem | Measure-Object -Property Length -Sum",
            "Get-Process | Select-Object Name,Id | Format-List",
            "Get-Process | Out-String -Width 200",
            "Get-Service | findstr /i running",
            "Get-Content notas.txt | Select-String oi",
            "Get-Content notas.txt | Select-Object -Last 3",
            "Get-ChildItem 'Área de Trabalho'",
        ] {
            assert!(ro(&d, cmd), "should be read-only: {cmd}");
        }
    }

    #[test]
    fn anything_that_writes_runs_or_chains_asks() {
        let d = dirs();
        for cmd in [
            // Chaining, redirection, invocation.
            "dir; del x",
            "dir;del x",
            "dir && del x",
            "dir || del x",
            "dir | del",
            "dir & calc",
            "& calc",
            ". .\\x.ps1",
            ".\\x.ps1",
            "git log > f",
            "git log >> f",
            "Get-Process 2>&1",
            "Get-Content notas.txt < x",
            "dir\ndel x",
            "dir\rdel x",
            "dir # ; del x",
            // Writing commands and pipelines.
            "Get-Content x | Set-Content y",
            "Get-Content notas.txt | Out-File y",
            "Get-Process | Tee-Object y",
            "Get-ChildItem | Add-Content y",
            "gci | % { rm $_ }",
            "gci | ForEach-Object { Remove-Item $_ }",
            "gci | Where-Object { Remove-Item $_ }",
            "gci | Where-Object { $_.Delete() }",
            "gci | Where-Object { $_.Delete () }",
            "gci | Where-Object { $_.IsReadOnly = $true }",
            "gci | Where-Object { [IO.File]::Delete('x') }",
            "gci | Sort-Object { rm x }",
            "gci | Where-Object { $env:X }",
            "gci | Remove-Item",
            "Get-Process | Stop-Process",
            "Get-Process notepad | Stop-Process",
            "Get-Service x | Stop-Service",
            "rm notas.txt",
            "del notas.txt",
            "Remove-Item notas.txt",
            "Set-Date 01/01/2020",
            // Evaluation, encoded and hidden commands.
            "iex 'dir'",
            "Invoke-Expression 'dir'",
            "powershell -EncodedCommand ZABpAHIA",
            "powershell -enc ZABpAHIA",
            "dir $(rm x)",
            "dir (rm x)",
            "dir @(1)",
            "dir \"$(rm x)\"",
            "dir \"$env:APPDATA\"",
            "Get-Content `\nx",
            "dir -Path `$x",
            "cmd /c dir",
            "Start-Process notepad",
            // Unicode dashes and quotes PowerShell reads as - and '.
            "Get-ChildItem \u{2013}Recurse",
            "Get-ChildItem \u{2014}Path x",
            "Get-Content \u{2018}notas.txt\u{2019}",
            "dir\u{a0};del x",
            // Unknown parameters.
            "Get-Process -ComputerName srv",
            "Get-Service -ComputerName srv",
            "Get-ChildItem -FollowSymlink -Recurse",
            "Get-Content notas.txt -Wait",
            "Get-Content notas.txt -Stream x",
            "--% dir",
            // Git with output, config, other repos, programs.
            "git log --output=f",
            "git log --output f",
            "git -c core.pager=calc log",
            "git -c alias.x=!calc x",
            "git config user.name x",
            "git branch nova",
            "git branch -D main",
            "git remote add x y",
            "git remote show origin",
            "git checkout main",
            "git commit -m x",
            "git push",
            "git pull",
            "git fetch",
            "git reset --hard",
            "git diff",
            "git show HEAD",
            "git log -p",
            "git log --stat",
            "git diff --ext-diff",
            "git log --show-signature",
            "git log --format=%G?",
            "git diff --no-index a b",
            "git --git-dir=x status",
            "git --exec-path=x status",
            "git status --porcelain > f",
            // Other programs and their write commands.
            "npm install",
            "npm run build",
            "pip install x",
            "python script.py",
            "python -c 'import os'",
            "node x.js",
            "cargo build",
            "hostname novo",
            "whoami > x",
            "systeminfo /s srv",
            "where.exe /r C:\\ x",
            "findstr x notas.txt",
            "findstr /s x *.txt",
        ] {
            assert!(!ro(&d, cmd), "should ask: {cmd}");
        }
    }

    #[test]
    fn paths_follow_the_fs_read_rules() {
        let d = dirs();
        for cmd in [
            "Get-Content ~/.ssh/id_rsa",
            "Get-Content ..\\.ssh\\id_rsa",
            "type ~\\.git-credentials",
            "Get-Content ~\\.git-cred*",
            "Get-Content ~/.ss*/id_rsa",
            "Get-ChildItem ~/.ssh",
            "Get-ChildItem ~\\.ss*",
            "Get-Content Env:OPENAI_API_KEY",
            "Get-ChildItem Env:",
            "gci HKLM:\\SOFTWARE",
            "gci Cert:\\",
            "gc \\\\server\\share\\x.txt",
            "gc //server/share/x.txt",
            "gc C:notas.txt",
            "gc notas.txt:stream",
            "gc ~\\APPDAT~1\\Roaming",
            "Get-ChildItem ~/AppData -Recurse",
            "Get-ChildItem ~ -Recurse",
            "Get-ChildItem .. -Recurse",
            "Get-ChildItem -Recurse -Path ~/AppData/Roaming/Microsoft/Protect",
            "Select-String x ~/.ssh/id_rsa",
            "Select-String -Path ~\\.git-credentials -Pattern x",
            "Get-Content -Path notas.txt,~/.ssh/id_rsa",
            "Test-Path ~/.ssh/id_rsa",
            // A listing never feeds a reader.
            "Get-ChildItem | Get-Content",
            "Get-ChildItem ~ -Force | Select-String BEGIN",
            "Get-ChildItem | Sort-Object | Select-String x",
            "gci | Get-Item",
        ] {
            assert!(!ro(&d, cmd), "should ask: {cmd}");
        }
        if cfg!(windows) {
            for cmd in [
                "gc C:\\Windows\\System32\\drivers\\etc\\hosts",
                "Get-ChildItem C:\\Windows",
                "Get-ChildItem \\Windows",
                "Get-ChildItem C:\\ -Recurse",
            ] {
                assert!(!ro(&d, cmd), "should ask: {cmd}");
            }
        }
        // Reading the same names inside an allowed folder is fine.
        assert!(ro(&d, "Get-ChildItem ~/Documents -Recurse"));
        assert!(ro(&d, "Select-String oi *.txt"));
    }

    #[test]
    fn git_and_rust_with_a_folder_config_are_checked() {
        let d = dirs();
        let proj = d.home.join("Documents/proj");
        assert!(is_read_only("cargo --version", &proj, &d.home));
        std::fs::write(proj.join("rust-toolchain.toml"), "[toolchain]\npath = 'x'").unwrap();
        assert!(!is_read_only("cargo --version", &proj, &d.home));
        assert!(!is_read_only("rustc -V", &proj, &d.home));
        assert!(is_read_only(
            "git -C proj status",
            &d.home.join("Documents"),
            &d.home
        ));
        assert!(!is_read_only("git -C ~/.ssh status", &d.home, &d.home));
        // A git operand that is a file outside the rules is not a revision.
        assert!(!is_read_only("git log ~/.ssh/id_rsa", &d.home, &d.home));
        assert!(is_read_only("git log HEAD~3..HEAD", &d.home, &d.home));
    }

    #[test]
    fn filter_blocks_only_compare() {
        assert!(block_ok(" $_.Length -gt 10mb "));
        assert!(block_ok(
            "$PSItem.Name -like 'a*' -or -not ($_.PSIsContainer)"
        ));
        assert!(block_ok("$_.CPU -ge 1.5"));
        assert!(!block_ok("$_.Kill()"));
        assert!(!block_ok("$_.Name.Replace('a','b')"));
        assert!(!block_ok("Stop-Process $_"));
        assert!(!block_ok("$x"));
        assert!(!block_ok("$_.A = 1"));
        assert!(!block_ok("1..100000000"));
        assert!(!block_ok("\"$($_)\""));
        assert!(!block_ok(""));
    }

    #[test]
    fn wildcards_match_names() {
        assert!(glob("*.txt", "a.txt"));
        assert!(glob("a?c", "abc"));
        assert!(glob("*cred*", ".git-credentials"));
        assert!(!glob("*.txt", "a.pdf"));
    }
}
