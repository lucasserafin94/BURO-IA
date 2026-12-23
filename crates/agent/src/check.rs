//! Checking a project after changing it: the checks it already has (its
//! tests, its linter, its compiler), run by the `project_check` tool, and
//! what the steps of an answer say about them ("Verificado").
//!
//! Only commands BURO knows are run, in the folder of the manifest that has
//! them, by the same path as `shell_run`: nothing read from a manifest ever
//! becomes part of a command.

use crate::project::Project;
use crate::shell::{in_words, limit_of, shell_permission, ShellRun, NO_COMMAND};
use crate::tools::{spec, Intent, Tool, ToolContext, ToolOutput, MAX_TOOL_OUTPUT, SKIP_DIRS};
use crate::{StepRecord, ToolRegistry};
use async_trait::async_trait;
use buro_permissions::Permission;
use buro_runtime::{ToolCall, ToolSpec};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// The tool's name.
pub const PROJECT_CHECK: &str = "project_check";
/// Longest one check may take when the call does not say: a first build.
const CHECK_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Folders looked at under the root, and checks kept in all.
const MAX_FOLDERS: usize = 100;
const MAX_CHECKS: usize = 16;
/// Largest manifest, and largest JSON or TOML file, read.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_DATA_BYTES: u64 = 5 * 1024 * 1024;
/// Longest part of an npm script shown on the card.
const SCRIPT_CHARS: usize = 160;
/// Folders with programs of others or generated files.
const NOT_SOURCE: &[&str] = &["dist", "build", "out", "vendor", "venv", "__pycache__"];
/// Scripts of a `package.json` that check something, quickest first.
const SCRIPTS: &[&str] = &["typecheck", "type-check", "check", "lint", "test"];
/// How the check of the JSON and TOML files is called.
const DATA: &str = "JSON e TOML alterados";
/// Why a check did not run, when its program is not there.
const NO_PROGRAM: &str = "o programa dela não está instalado";
const NO_PROJECT: &str = "project_check só funciona numa conversa com um projeto aberto";
/// What the model is told, once, before its answer is accepted.
pub(crate) const REMINDER: &str =
    "você mudou arquivos do projeto e nenhuma verificação rodou depois disso. \
     Chame project_check agora e corrija o que falhar por causa das suas mudanças. Se não der para \
     verificar, diga isso à pessoa. Depois escreva a resposta final completa, sem citar este aviso.";

/// A check the project has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// `cargo test`, or `web: npm run lint` in a folder of the project.
    pub name: String,
    dir: PathBuf,
    command: String,
    /// The program or the Python module it needs.
    needs: String,
    /// What an npm script runs, from `package.json`.
    script: Option<String>,
    /// Why it cannot run now.
    missing: Option<String>,
}

impl Check {
    fn folder(&self) -> &str {
        self.name.split_once(": ").map_or("", |(at, _)| at)
    }
}

/// The name of a check without the folder.
fn own_name(name: &str) -> &str {
    name.split_once(": ").map_or(name, |(_, own)| own)
}

// ------------------------------------------------------ finding the checks

/// A folder whose manifests are read.
struct Place<'a> {
    root: &'a Path,
    dir: &'a Path,
    /// Its name; empty for the root.
    at: &'a str,
}

impl Place<'_> {
    fn has(&self, file: &str) -> bool {
        self.dir.join(file).is_file()
    }

    /// The text of a manifest; `None` when it is not there or is too big.
    fn read(&self, file: &str) -> Option<String> {
        let path = self.dir.join(file);
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX_MANIFEST_BYTES {
            return None;
        }
        std::fs::read_to_string(path).ok()
    }

    fn check(&self, name: &str, command: String, needs: &str) -> Check {
        Check {
            name: if self.at.is_empty() {
                name.to_string()
            } else {
                format!("{}: {name}", self.at)
            },
            dir: self.dir.to_path_buf(),
            command,
            needs: needs.to_string(),
            script: None,
            missing: None,
        }
    }
}

/// The checks of the project in `root`, from the manifests there and one
/// folder below.
pub fn find(root: &Path) -> Vec<Check> {
    let mut out = Vec::new();
    // Checks at the root that already cover the folders below.
    let (mut cargo_done, mut npm_done, mut python_done) = (false, false, false);
    for (at, dir) in folders(root) {
        let place = Place {
            root,
            dir: &dir,
            at: &at,
        };
        let top = at.is_empty();
        if !cargo_done {
            cargo_done = cargo(&place, &mut out) && top;
        }
        if !npm_done {
            npm_done = npm(&place, &mut out) && top;
        }
        if !python_done {
            python_done = python(&place, &mut out) && top;
        }
        go(&place, &mut out);
    }
    out.truncate(MAX_CHECKS);
    out
}

/// The root and the folders in it that can hold source, by name. Links are
/// left out: they may lead anywhere.
fn folders(root: &Path) -> Vec<(String, PathBuf)> {
    let mut below: Vec<(String, PathBuf)> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(name, _)| {
            let lower = name.to_lowercase();
            !lower.starts_with('.')
                && !SKIP_DIRS.contains(&lower.as_str())
                && !NOT_SOURCE.contains(&lower.as_str())
        })
        .collect();
    below.sort();
    below.truncate(MAX_FOLDERS);
    below.insert(0, (String::new(), root.to_path_buf()));
    below
}

/// `true`: a workspace, whose checks cover the crates below.
fn cargo(place: &Place<'_>, out: &mut Vec<Check>) -> bool {
    let Some(text) = place.read("Cargo.toml") else {
        return false;
    };
    let workspace = toml::from_str::<toml::Table>(&text).is_ok_and(|t| t.contains_key("workspace"));
    let all = if workspace { " --workspace" } else { "" };
    out.push(place.check(
        "cargo check",
        format!("cargo check --all-targets{all}"),
        "cargo",
    ));
    out.push(place.check("cargo test", format!("cargo test{all}"), "cargo"));
    workspace
}

fn script<'a>(package: &'a Value, name: &str) -> Option<&'a str> {
    package
        .get("scripts")?
        .get(name)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// A script that checks something and ends: not what `npm init` writes, nor
/// one that keeps watching the files.
fn usable(package: &Value, name: &str) -> bool {
    script(package, name).is_some_and(|s| {
        !s.contains("no test specified")
            && !s
                .split_whitespace()
                .any(|w| matches!(w, "--watch" | "--watchAll"))
    })
}

/// `true`: the root of a monorepo with checks of its own.
fn npm(place: &Place<'_>, out: &mut Vec<Check>) -> bool {
    let Some(package) = place
        .read("package.json")
        .and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok())
    else {
        return false;
    };
    let mut names: Vec<&str> = SCRIPTS
        .iter()
        .copied()
        .filter(|n| usable(&package, n))
        .collect();
    if names.is_empty() && usable(&package, "build") {
        names.push("build");
    }
    let manager = package_manager(place);
    let has_dependencies = ["dependencies", "devDependencies"].iter().any(|k| {
        package
            .get(k)
            .and_then(Value::as_object)
            .is_some_and(|d| !d.is_empty())
    });
    let installed = [place.dir, place.root]
        .iter()
        .any(|d| d.join("node_modules").is_dir() || d.join(".pnp.cjs").is_file());
    for name in &names {
        let mut check = place.check(
            &format!("{manager} run {name}"),
            npm_command(manager, name),
            manager,
        );
        // npm also runs the scripts around it.
        let parts: Vec<&str> = [format!("pre{name}"), name.to_string(), format!("post{name}")]
            .iter()
            .filter_map(|n| script(&package, n))
            .collect();
        check.script = Some(parts.join(" && "));
        if has_dependencies && !installed {
            check.missing = Some(format!(
                "as dependências do projeto não estão instaladas: falta rodar {manager} install"
            ));
        }
        out.push(check);
    }
    let monorepo = package.get("workspaces").is_some() || place.has("pnpm-workspace.yaml");
    monorepo && !names.is_empty()
}

fn package_manager(place: &Place<'_>) -> &'static str {
    const LOCKS: &[(&str, &str)] = &[
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
        ("package-lock.json", "npm"),
    ];
    [place.dir, place.root]
        .iter()
        .find_map(|dir| LOCKS.iter().find(|(lock, _)| dir.join(lock).is_file()))
        .map_or("npm", |(_, manager)| *manager)
}

/// `CI`: some test runners wait for keys without it. On Windows through
/// `cmd`: PowerShell would pick `npm.ps1`, which its default policy refuses.
fn npm_command(manager: &str, script: &str) -> String {
    let run = format!("{manager} run {script}");
    match (cfg!(windows), script == "test") {
        (true, true) => format!("$env:CI = 'true'; cmd /d /c {run}"),
        (true, false) => format!("cmd /d /c {run}"),
        (false, true) => format!("CI=true {run}"),
        (false, false) => run,
    }
}

/// `true`: pytest at the root, which also finds the tests below.
fn python(place: &Place<'_>, out: &mut Vec<Check>) -> bool {
    let pyproject = place.read("pyproject.toml").unwrap_or_default();
    let setup = place.read("setup.cfg").unwrap_or_default();
    let tests = place.has("pytest.ini")
        || pyproject.contains("pytest")
        || setup.contains("[tool:pytest]")
        || [
            "tox.ini",
            "requirements.txt",
            "requirements-dev.txt",
            "requirements_dev.txt",
            "dev-requirements.txt",
        ]
        .iter()
        .any(|f| place.read(f).is_some_and(|t| t.contains("pytest")));
    let ruff =
        place.has("ruff.toml") || place.has(".ruff.toml") || pyproject.contains("[tool.ruff");
    let mypy =
        place.has("mypy.ini") || pyproject.contains("[tool.mypy") || setup.contains("[mypy");
    let program = python_program(place);
    for (found, name, module, args) in [
        (ruff, "ruff check", "ruff", "ruff check ."),
        (mypy, "mypy", "mypy", "mypy ."),
        (tests, "pytest", "pytest", "pytest"),
    ] {
        if found {
            out.push(place.check(name, format!("{program} -m {args}"), module));
        }
    }
    tests
}

/// The project's own environment when it has one, by a relative path: a
/// folder's name never goes in the command.
fn python_program(place: &Place<'_>) -> String {
    let program = if cfg!(windows) {
        "Scripts/python.exe"
    } else {
        "bin/python"
    };
    let places = [
        (place.dir, "./"),
        (place.root, if place.at.is_empty() { "./" } else { "../" }),
    ];
    let own = places.iter().find_map(|(dir, up)| {
        [".venv", "venv"]
            .iter()
            .find(|v| dir.join(v).join(program).is_file())
            .map(|v| format!("{up}{v}/{program}"))
    });
    match own {
        Some(p) if cfg!(windows) => p.replace('/', "\\"),
        Some(p) => p,
        None if cfg!(windows) => "python".into(),
        None => "python3".into(),
    }
}

fn go(place: &Place<'_>, out: &mut Vec<Check>) {
    if place.has("go.mod") {
        for name in ["go vet", "go test"] {
            out.push(place.check(name, format!("{name} ./..."), "go"));
        }
    }
}

/// The checks a call asks for. Empty: only the JSON and TOML files the
/// answer changed are left to look at.
fn chosen(args: &Value, project: &Project) -> Result<Vec<Check>, String> {
    let found = find(&project.root);
    let asked = args
        .get("check")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    let all = asked.is_empty()
        || ["all", "todas", "todos", "tudo", "*"].contains(&asked.to_lowercase().as_str());
    if all {
        if found.is_empty()
            && !only_data_changed(project)
            && data_state(project).is_none_or(|bad| bad.is_empty())
        {
            return Err(
                "não achei verificações neste projeto (Cargo.toml, scripts do package.json, \
                 Python ou go.mod, na raiz ou uma pasta abaixo). Se souber o comando certo, use \
                 shell_run; se não, diga à pessoa que as mudanças não foram verificadas"
                    .into(),
            );
        }
        return Ok(found);
    }
    if let Some(c) = found.iter().find(|c| c.name == asked) {
        return Ok(vec![c.clone()]);
    }
    let named = check_name(asked);
    let last_word = format!(" {asked}");
    let some: Vec<Check> = found
        .iter()
        .filter(|c| {
            let own = own_name(&c.name);
            own == asked
                || named.as_deref() == Some(own)
                || own.ends_with(&last_word)
                || c.folder() == asked
        })
        .cloned()
        .collect();
    if !some.is_empty() {
        return Ok(some);
    }
    let names: Vec<&str> = found.iter().map(|c| c.name.as_str()).collect();
    Err(if names.is_empty() {
        format!("não achei a verificação {asked}, nem outra, neste projeto")
    } else {
        format!(
            "não achei a verificação {asked}. As do projeto são: {}",
            names.join(", ")
        )
    })
}

// ------------------------------------------------------- JSON and TOML files

/// A JSON or TOML file the answer changed that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unreadable {
    path: PathBuf,
    /// As the person sees the path.
    shown: String,
    kind: &'static str,
    line: usize,
    why: String,
}

fn lower_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn data_kind(path: &Path) -> Option<&'static str> {
    match extension(path).as_str() {
        "json" => Some("JSON"),
        "toml" => Some("TOML"),
        _ => None,
    }
}

/// The JSON and TOML files this answer changed that cannot be read. `None`:
/// it changed no such file.
fn data_state(project: &Project) -> Option<Vec<Unreadable>> {
    let mut any = false;
    let mut out = Vec::new();
    for saved in project.checkpoint.files() {
        let Some(kind) = data_kind(&saved.path) else {
            continue;
        };
        let small = std::fs::metadata(&saved.path)
            .is_ok_and(|m| m.is_file() && m.len() <= MAX_DATA_BYTES);
        if !small {
            continue;
        }
        let Ok(bytes) = std::fs::read(&saved.path) else {
            continue;
        };
        any = true;
        let error = match crate::text::decode(&bytes) {
            Some(d) => data_error(&saved.path, kind, &d.text),
            None => Some((1, "o arquivo é binário".to_string())),
        };
        if let Some((line, why)) = error {
            out.push(Unreadable {
                shown: project.relative(&saved.path),
                path: saved.path,
                kind,
                line,
                why,
            });
        }
    }
    any.then_some(out)
}

/// The line of the first error of a JSON or TOML text, and the error.
fn data_error(path: &Path, kind: &str, text: &str) -> Option<(usize, String)> {
    let (line, why) = if kind == "TOML" {
        let e = toml::from_str::<toml::Table>(text).err()?;
        let start = e.span().map_or(0, |s| s.start).min(text.len());
        let before = text.bytes().take(start).filter(|b| *b == b'\n').count();
        (before + 1, e.message().to_string())
    } else {
        let read = |t: &str| serde_json::from_str::<serde::de::IgnoredAny>(t).err();
        let e = if allows_comments(path) {
            read(&without_comments(text))?
        } else {
            read(text)?
        };
        (e.line().max(1), e.to_string())
    };
    let why = why.split_whitespace().collect::<Vec<_>>().join(" ");
    Some((line, why.chars().take(200).collect()))
}

/// Files whose programs accept comments and a comma after the last item.
fn allows_comments(path: &Path) -> bool {
    let name = lower_name(path);
    let folder = path.parent().map(lower_name).unwrap_or_default();
    ["tsconfig", "jsconfig", "typedoc", "api-extractor"]
        .iter()
        .any(|p| name.starts_with(p))
        || matches!(
            name.as_str(),
            ".eslintrc.json" | "devcontainer.json" | "turbo.json" | "wrangler.json" | "deno.json"
        )
        || matches!(folder.as_str(), ".vscode" | ".devcontainer")
}

/// The JSON left without comments and last commas, on the same lines.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                out.extend(chars.next());
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                while chars.next_if(|c| *c != '\n').is_some() {}
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push(c);
                    }
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            ']' | '}' => {
                let end = out.trim_end().len();
                if out[..end].ends_with(',') {
                    out.replace_range(end - 1..end, " ");
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// Text for people: changing it breaks nothing a check would see.
fn is_prose(path: &Path) -> bool {
    let name = lower_name(path);
    match extension(path).as_str() {
        // Read by pip and by CMake.
        "txt" => !(name.contains("requirements") || name == "cmakelists.txt"),
        "md" | "markdown" | "rst" | "adoc" | "asciidoc" | "org" | "rtf" | "doc" | "docx"
        | "odt" | "pdf" | "pptx" | "xlsx" => true,
        "" => matches!(
            name.as_str(),
            "readme" | "license" | "licence" | "changelog" | "authors" | "notice" | "contributing"
        ),
        _ => false,
    }
}

/// Every file changed, prose aside, is a JSON or TOML one: reading them is
/// a whole check in a project with no other.
fn only_data_changed(project: &Project) -> bool {
    let files = project.checkpoint.files();
    let mut code = files.iter().filter(|s| !is_prose(&s.path)).peekable();
    code.peek().is_some() && code.all(|s| data_kind(&s.path).is_some() && s.path.is_file())
}

/// What to add to the result of a step that left a JSON or TOML file of the
/// project unreadable: for the card, and for the model.
pub(crate) fn unreadable_note(out: &ToolOutput, ctx: &ToolContext) -> Option<(String, String)> {
    let project = ctx.project.as_deref()?;
    let path = &out.file.as_ref()?.path;
    data_kind(path)?;
    let bad = data_state(project)?.into_iter().find(|u| u.path == *path)?;
    Some((
        format!(" · {} inválido na linha {}", bad.kind, bad.line),
        format!(
            "\n\nATENÇÃO: o arquivo foi salvo, mas não é um {} válido. Erro na linha {}: {}. \
             Corrija antes de terminar.",
            bad.kind, bad.line, bad.why
        ),
    ))
}

// ------------------------------------------------- what the steps tell of it

/// A check that ran to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRun {
    pub name: String,
    pub passed: bool,
    /// Run by a terminal command: its folder is not known.
    pub anywhere: bool,
}

impl CheckRun {
    fn same(&self, other: &CheckRun) -> bool {
        self.name == other.name
            || ((self.anywhere || other.anywhere) && own_name(&self.name) == own_name(&other.name))
    }
}

/// What a step did for the project's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    /// Changed a file that is not prose.
    Changed,
    /// The same, and a JSON or TOML file of the answer cannot be read.
    Broken,
    Ran(Vec<CheckRun>),
}

/// "Verificado", "Falhou na verificação" and "Não verificado".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    Passed,
    Failed,
    NotRun,
}

/// What the steps show about the last state of the project; the model's
/// words do not count. `None`: they changed nothing a check would see.
pub fn verdict(steps: &[StepRecord]) -> Option<Verdict> {
    let mut changed = false;
    let mut ran = false;
    let mut failed: Vec<CheckRun> = Vec::new();
    for mark in steps.iter().filter_map(|s| s.mark.as_ref()) {
        match mark {
            Mark::Changed | Mark::Broken => {
                changed = true;
                ran = false;
                failed.clear();
                if *mark == Mark::Broken {
                    failed.push(data_run(false));
                }
            }
            // One that failed stays failed until the same one passes.
            Mark::Ran(runs) => {
                ran = true;
                for run in runs {
                    failed.retain(|f| !f.same(run));
                }
                failed.extend(runs.iter().filter(|r| !r.passed).cloned());
            }
        }
    }
    changed.then_some(if !failed.is_empty() {
        Verdict::Failed
    } else if ran {
        Verdict::Passed
    } else {
        Verdict::NotRun
    })
}

fn data_run(passed: bool) -> CheckRun {
    CheckRun {
        name: DATA.into(),
        passed,
        anywhere: false,
    }
}

/// The mark of a call that ran.
pub(crate) fn mark(call: &ToolCall, out: &ToolOutput, ctx: &ToolContext) -> Option<Mark> {
    let project = ctx.project.as_deref()?;
    let args = &call.arguments;
    let name = call.name.as_str();
    if name == PROJECT_CHECK {
        let runs = project.take_checks();
        return (!runs.is_empty()).then_some(Mark::Ran(runs));
    }
    if name == "shell_run" {
        let mut runs = vec![shell_check(args, out, project)?];
        runs.extend(data_state(project).map(|bad| data_run(bad.is_empty())));
        return Some(Mark::Ran(runs));
    }
    let paths: Vec<PathBuf> = match &out.file {
        Some(f) => vec![f.path.clone()],
        None if out.ok => {
            let given = |k: &str| args.get(k).and_then(Value::as_str);
            // What goes into a folder keeps its name.
            let arrived = || {
                let to = project.resolve(given("to")?)?;
                let kept = Path::new(given("from")?)
                    .file_name()
                    .filter(|_| to.is_dir());
                Some(kept.map_or_else(|| to.clone(), |n| to.join(n)))
            };
            let left = |k: &str| project.resolve(given(k)?);
            match name {
                "fs_delete" => left("path").into_iter().collect(),
                "fs_move" => left("from").into_iter().chain(arrived()).collect(),
                "fs_copy" => arrived().into_iter().collect(),
                _ => return None,
            }
        }
        None => return None,
    };
    if !paths.iter().any(|p| ctx.in_project(p) && !is_prose(p)) {
        return None;
    }
    let broken = data_state(project).is_some_and(|bad| !bad.is_empty());
    Some(if broken { Mark::Broken } else { Mark::Changed })
}

/// The check a terminal command ran, when the command's code is the check's:
/// in `cargo test | more` or `npm test; echo fim` it is not.
fn shell_check(args: &Value, out: &ToolOutput, project: &Project) -> Option<CheckRun> {
    let code = out.exit_code?;
    if let Some(cwd) = args.get("cwd").and_then(Value::as_str) {
        project.resolve(cwd)?;
    }
    let command = args.get("command")?.as_str()?.replace("2>&1", " ");
    let last = command
        .rsplit([';', '\n'])
        .map(str::trim)
        .find(|s| !s.is_empty())?;
    if last.replace("&&", " ").contains(['|', '&']) {
        return None;
    }
    Some(CheckRun {
        name: last.split("&&").find_map(check_name)?,
        passed: code == 0,
        anywhere: true,
    })
}

/// The check in a command (`cargo test -p x` is `cargo test`), written as in
/// [`find`]. `None`: it checks nothing.
fn check_name(command: &str) -> Option<String> {
    let words: Vec<&str> = command
        .split_whitespace()
        .skip_while(|w| w.contains('=') && !w.starts_with('-'))
        .collect();
    let (first, rest) = words.split_first()?;
    let only_tells = |w: &&str| {
        matches!(
            *w,
            "--help" | "-h" | "--version" | "-V" | "--list" | "--listTests" | "--collect-only"
        )
    };
    if rest.iter().any(only_tells) {
        return None;
    }
    let file = first.rsplit(['\\', '/']).next()?.to_lowercase();
    let program = [".exe", ".cmd", ".bat"]
        .iter()
        .find_map(|e| file.strip_suffix(e))
        .unwrap_or(&file);
    let plain: Vec<&str> = rest
        .iter()
        .copied()
        .filter(|w| !w.starts_with(['-', '+']))
        .collect();
    let verb = plain.first().copied().unwrap_or_default();
    let verbs: &[&str] = match program {
        "tsc" | "vitest" | "jest" | "mocha" | "ava" | "eslint" | "pytest" | "mypy" | "tox"
        | "unittest" => return Some(program.to_string()),
        "npm" | "pnpm" | "yarn" | "bun" => {
            let script = match verb {
                "run" | "run-script" => plain.get(1).copied().unwrap_or_default(),
                "t" | "tst" => "test",
                other => other,
            };
            let checks = SCRIPTS.contains(&script)
                || ["build", "test:", "lint:"]
                    .iter()
                    .any(|p| script.starts_with(p));
            return checks.then(|| format!("{program} run {script}"));
        }
        // The program they run is the one that checks.
        "npx" | "pnpx" | "bunx" => return check_name(&plain.join(" ")),
        "uv" | "poetry" | "pipenv" if verb == "run" => return check_name(&plain[1..].join(" ")),
        "python" | "python3" | "py" => {
            let module = rest.iter().position(|w| *w == "-m")?;
            return check_name(&rest[module + 1..].join(" "));
        }
        "cargo" => &["check", "clippy", "test", "nextest", "build"],
        "ruff" => &["check"],
        "go" => &["vet", "test", "build"],
        "dotnet" => &["test", "build"],
        "mvn" | "mvnw" | "gradle" | "gradlew" => &["test", "check", "verify", "build"],
        "make" => &["test", "check", "lint"],
        _ => &[],
    };
    verbs.contains(&verb).then(|| format!("{program} {verb}"))
}

/// Whether the model is about to answer without having checked its changes,
/// and there is something it could check them with.
pub(crate) fn needs_reminder(
    ctx: &ToolContext,
    tools: &ToolRegistry,
    steps: &[StepRecord],
) -> bool {
    let Some(project) = ctx.project.as_deref() else {
        return false;
    };
    let Some(last) = steps
        .iter()
        .rposition(|s| matches!(s.mark, Some(Mark::Changed | Mark::Broken)))
    else {
        return false;
    };
    let tried = steps[last + 1..].iter().any(|s| {
        matches!(s.mark, Some(Mark::Ran(_))) || (s.tool == PROJECT_CHECK && s.decision != "invalid")
    });
    !tried
        && tools.get(PROJECT_CHECK).is_some()
        && chosen(&Value::Null, project)
            .is_ok_and(|c| c.is_empty() || c.iter().any(|c| c.missing.is_none()))
}

// ----------------------------------------------------------------- the tool

/// How a check ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Passed,
    Failed(i32),
    /// Nothing to run it with, or nothing for it to check.
    NotRun(String),
    /// Began and was stopped before its end.
    Cut(String),
}

struct Done {
    name: String,
    outcome: Outcome,
    output: String,
}

pub struct ProjectCheck;

#[async_trait]
impl Tool for ProjectCheck {
    fn name(&self) -> &str {
        PROJECT_CHECK
    }
    fn spec(&self) -> ToolSpec {
        spec(
            PROJECT_CHECK,
            "Verifica o projeto depois de mudanças: roda as verificações que ele já tem (testes, \
             lint, tipos, compilação; Cargo, npm, Python e Go) e confere os arquivos JSON e TOML \
             que você alterou. Sem check, roda todas. Pede autorização. Limite de 10 minutos por \
             verificação; aumente com timeout_s.",
            json!({"type":"object","properties":{
                "check":{"type":"string","description":"Só esta verificação, ex.: cargo test, lint"},
                "timeout_s":{"type":"integer","description":"Tempo máximo de cada uma, em segundos (máximo: 1800)"}
            }}),
        )
    }
    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        let project = ctx.project.as_deref().ok_or(NO_PROJECT)?;
        let checks: Vec<Check> = chosen(args, project)?
            .into_iter()
            .filter(|c| c.missing.is_none())
            .collect();
        let root = project.root.display();
        if checks.is_empty() {
            return Ok(Intent {
                permission: Permission::FilesystemRead,
                target: root.to_string(),
                summary: format!("Conferir o projeto em {root}, sem rodar comandos"),
            });
        }
        // An npm script can do anything a command can: one that installs or
        // hides what it runs asks as it would in the terminal.
        let permission = checks
            .iter()
            .filter_map(|c| c.script.as_deref())
            .map(shell_permission)
            .find(|p| p.risk() > Permission::ShellExecute.risk())
            .unwrap_or(Permission::ShellExecute);
        let shown: Vec<String> = checks
            .iter()
            .map(|c| match &c.script {
                Some(s) => {
                    let start: String = s.chars().take(SCRIPT_CHARS).collect();
                    let more = if start.len() < s.len() { "…" } else { "" };
                    format!("{} ({start}{more})", c.name)
                }
                None => c.name.clone(),
            })
            .collect();
        let commands: Vec<&str> = checks.iter().map(|c| c.command.as_str()).collect();
        Ok(Intent {
            permission,
            target: commands.join("\n"),
            summary: format!(
                "Verificar o projeto pelo terminal (em {root}, até {} por verificação): {}",
                in_words(limit_of(args, CHECK_TIMEOUT)),
                shown.join(", ")
            ),
        })
    }
    async fn run(&self, args: &Value, ctx: &ToolContext, cancel: &CancellationToken) -> ToolOutput {
        let Some(project) = ctx.project.as_deref() else {
            return ToolOutput::err(NO_PROJECT);
        };
        match chosen(args, project) {
            Ok(checks) => {
                run_checks(checks, limit_of(args, CHECK_TIMEOUT), ctx, project, cancel).await
            }
            Err(e) => ToolOutput::err(e),
        }
    }
}

async fn run_checks(
    checks: Vec<Check>,
    limit: Duration,
    ctx: &ToolContext,
    project: &Project,
    cancel: &CancellationToken,
) -> ToolOutput {
    let mut done = Vec::new();
    for c in checks {
        if let Some(why) = c.missing {
            done.push(Done {
                name: c.name,
                outcome: Outcome::NotRun(why),
                output: String::new(),
            });
            continue;
        }
        let call = json!({
            "command": c.command,
            "cwd": c.dir.display().to_string(),
            "timeout_s": limit.as_secs(),
        });
        let out = ShellRun.run(&call, ctx, cancel).await;
        if cancel.is_cancelled() {
            return ToolOutput::err("cancelado");
        }
        let outcome = match out.exit_code {
            Some(0) => Outcome::Passed,
            Some(code) => match not_started(&c.needs, code, &out.content) {
                Some(why) => Outcome::NotRun(why),
                None => Outcome::Failed(code),
            },
            None if out.summary == NO_COMMAND => Outcome::NotRun(NO_PROGRAM.into()),
            None => Outcome::Cut(out.summary),
        };
        done.push(Done {
            name: c.name,
            outcome,
            output: out.content,
        });
    }
    let data = data_state(project);
    let mut runs: Vec<CheckRun> = done
        .iter()
        .filter(|d| matches!(d.outcome, Outcome::Passed | Outcome::Failed(_)))
        .map(|d| CheckRun {
            name: d.name.clone(),
            passed: d.outcome == Outcome::Passed,
            anywhere: false,
        })
        .collect();
    // One that had no time to end may be stuck because of the change: the
    // others do not say that all is well.
    let cut = done.iter().any(|d| matches!(d.outcome, Outcome::Cut(_)));
    runs.extend(data.as_ref().map(|bad| data_run(bad.is_empty())));
    // The files that can be read say nothing of the checks that did not run.
    if cut || (!done.is_empty() && done.iter().all(|d| matches!(d.outcome, Outcome::NotRun(_)))) {
        runs.retain(|r| !r.passed);
    }
    project.set_checks(runs);
    report(&done, data.as_deref())
}

/// Why the program of a check did not get to check anything, from its code
/// and what it wrote.
fn not_started(needs: &str, code: i32, output: &str) -> Option<String> {
    if needs == "pytest" && code == 5 {
        return Some("o pytest não achou nenhum teste".into());
    }
    if output.contains(&format!("No module named {needs}")) {
        return Some(format!("o {needs} não está instalado neste Python"));
    }
    // The answer of `cmd`, in any language, and the code of the Python that
    // only opens the Microsoft Store.
    let refused = format!("'{needs}' ");
    let missing = code == 9009 || output.lines().any(|l| l.trim_start().starts_with(&refused));
    missing.then(|| NO_PROGRAM.into())
}

/// `data`: the JSON and TOML files that cannot be read, when the answer
/// changed any.
fn report(done: &[Done], data: Option<&[Unreadable]>) -> ToolOutput {
    let mut lines = Vec::new();
    let mut failed: Vec<&str> = Vec::new();
    let mut not_run: Vec<String> = Vec::new();
    let mut code = None;
    for d in done {
        lines.push(match &d.outcome {
            Outcome::Passed => format!("{}: passou", d.name),
            Outcome::Failed(c) => {
                failed.push(&d.name);
                code = code.or(Some(*c));
                format!("{}: falhou (código {c})", d.name)
            }
            Outcome::NotRun(why) | Outcome::Cut(why) => {
                not_run.push(format!("{} ({why})", d.name));
                format!("{}: não verificou ({why})", d.name)
            }
        });
    }
    for u in data.unwrap_or_default() {
        failed.push(&u.shown);
        lines.push(format!(
            "{}: não é um {} válido, erro na linha {}: {}",
            u.shown, u.kind, u.line, u.why
        ));
    }
    if data.is_some_and(|bad| bad.is_empty()) {
        lines.push(format!("{DATA}: sem erros de escrita"));
    }
    let ok = failed.is_empty() && not_run.is_empty();
    let summary = if !failed.is_empty() {
        format!("Falhou na verificação: {}", failed.join(", "))
    } else if !not_run.is_empty() {
        format!("Não deu para verificar: {}", not_run.join(", "))
    } else {
        match lines.as_slice() {
            [one] => one.clone(),
            all => format!("{} verificações passaram", all.len()),
        }
    };
    let mut content = lines.join("\n");
    // One check alone shows what it wrote; among many, only the ones that
    // need work do.
    let shown: Vec<&Done> = done
        .iter()
        .filter(|d| !d.output.is_empty() && (done.len() == 1 || d.outcome != Outcome::Passed))
        .collect();
    if !shown.is_empty() {
        let used = content.chars().count() + 200 * shown.len();
        let room = MAX_TOOL_OUTPUT.saturating_sub(used) / shown.len();
        for d in shown {
            content.push_str(&format!(
                "\n\n--- {} ---\n{}",
                d.name,
                excerpt(&d.output, room)
            ));
        }
    }
    let mut out = ToolOutput::ok_limited(summary, content);
    out.ok = ok;
    out.exit_code = if ok && !done.is_empty() {
        Some(0)
    } else {
        code
    };
    out.evidence = !ok;
    out
}

/// The start of a long output and, mostly, its end.
fn excerpt(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    let head = max * 3 / 10;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(n - (max - head)).collect();
    format!("{start}\n[… trecho omitido …]\n{end}")
}

#[cfg(test)]
#[path = "tests_check.rs"]
mod tests;
