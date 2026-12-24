//! Finding a project's checks, running them, and the verdict of the steps.

use super::*;
use crate::InternetLevel;
use std::sync::Arc;

fn put(root: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let p = root.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

fn names(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), files);
    find(dir.path()).into_iter().map(|c| c.name).collect()
}

struct Env {
    dir: tempfile::TempDir,
    ctx: ToolContext,
}

impl Env {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::paths::real_path(dir.path());
        let root = home.join("projeto");
        std::fs::create_dir(&root).unwrap();
        put(&root, files);
        let ctx = ToolContext {
            internet: InternetLevel::Off,
            search: Vec::new(),
            use_trash: false,
            artifacts_dir: home.join("a"),
            vision: false,
            browser: None,
            project: Some(Arc::new(Project::new(root, home.join("cp")))),
            files: Default::default(),
            home,
        };
        Self { dir, ctx }
    }
    fn project(&self) -> &Project {
        self.ctx.project.as_deref().unwrap()
    }
    /// Writes a file as the answer does, through `fs_write`.
    async fn write(&self, path: &str, content: &str) -> ToolOutput {
        crate::tools::FsWrite
            .run(
                &json!({"path": path, "content": content}),
                &self.ctx,
                &CancellationToken::new(),
            )
            .await
    }
    async fn check(&self) -> ToolOutput {
        ProjectCheck
            .run(&json!({}), &self.ctx, &CancellationToken::new())
            .await
    }
}

// ---- Finding ----

#[test]
fn cargo_checks() {
    let package = "[package]\nname = \"a\"\n";
    assert_eq!(
        names(&[("Cargo.toml", package)]),
        ["cargo check", "cargo test"]
    );
    // One folder below, and no further.
    assert_eq!(
        names(&[("src-tauri/Cargo.toml", package), ("a/b/Cargo.toml", "")]),
        ["src-tauri: cargo check", "src-tauri: cargo test"]
    );
    // A workspace covers its crates.
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        &[
            ("Cargo.toml", "[workspace]\nmembers = [\"a\"]\n"),
            ("a/Cargo.toml", package),
        ],
    );
    let found = find(dir.path());
    assert_eq!(found.len(), 2);
    assert_eq!(found[1].command, "cargo test --workspace");
}

#[test]
fn npm_checks() {
    let scripts = r#"{"scripts": {
        "dev": "vite", "test": "vitest run", "lint": "eslint .", "build": "vite build",
        "pretest": "node antes.js"
    }}"#;
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), &[("package.json", scripts)]);
    let found = find(dir.path());
    let found_names: Vec<&str> = found.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(found_names, ["npm run lint", "npm run test"]);
    // The card tells everything that runs.
    assert_eq!(
        found[1].script.as_deref(),
        Some("node antes.js && vitest run")
    );
    assert!(found[1].command.ends_with("npm run test"));
    assert!(found.iter().all(|c| c.missing.is_none()));

    // The manager is the one of the lock file, also of the root's.
    let one = r#"{"scripts": {"lint": "x"}}"#;
    assert_eq!(
        names(&[("pnpm-lock.yaml", ""), ("web/package.json", one)]),
        ["web: pnpm run lint"]
    );
    // The build only when there is nothing better.
    let build = r#"{"scripts": {
        "build": "tsc", "test": "echo \"Error: no test specified\" && exit 1",
        "lint": "eslint --watch"
    }}"#;
    assert_eq!(names(&[("package.json", build)]), ["npm run build"]);
    // A monorepo's root speaks for its packages; another root does not.
    let mono = r#"{"workspaces": ["web"], "scripts": {"test": "x"}}"#;
    assert_eq!(
        names(&[("package.json", mono), ("web/package.json", one)]),
        ["npm run test"]
    );
    assert_eq!(
        names(&[("package.json", one), ("web/package.json", one)]),
        ["npm run lint", "web: npm run lint"]
    );
    for broken in ["{", "[]", r#"{"scripts": 3}"#] {
        assert!(names(&[("package.json", broken)]).is_empty(), "{broken}");
    }
}

#[test]
fn npm_without_its_dependencies_says_so() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        &[(
            "package.json",
            r#"{"scripts": {"test": "vitest run"}, "devDependencies": {"vitest": "3"}}"#,
        )],
    );
    assert!(find(dir.path())[0]
        .missing
        .as_deref()
        .is_some_and(|m| m.contains("npm install")));
    std::fs::create_dir(dir.path().join("node_modules")).unwrap();
    assert_eq!(find(dir.path())[0].missing, None);
}

#[test]
fn python_checks() {
    assert_eq!(names(&[("pytest.ini", "")]), ["pytest"]);
    assert_eq!(
        names(&[("requirements.txt", "flask\npytest==8\n")]),
        ["pytest"]
    );
    assert_eq!(
        names(&[(
            "api/pyproject.toml",
            "[tool.ruff]\n[tool.mypy]\n[tool.pytest.ini_options]\n"
        )]),
        ["api: ruff check", "api: mypy", "api: pytest"]
    );
    assert!(names(&[("requirements.txt", "flask")]).is_empty());
    // The project's own environment, by a relative path.
    let program = if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    };
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), &[(program, ""), ("api/pytest.ini", "")]);
    let command = find(dir.path())[0].command.replace('\\', "/");
    assert_eq!(command, format!("../{program} -m pytest"));
}

#[test]
fn go_checks() {
    assert_eq!(names(&[("go.mod", "module a")]), ["go vet", "go test"]);
}

#[test]
fn folders_of_others_are_left_out() {
    for folder in ["node_modules", ".git", "target", "vendor", "dist"] {
        let file = format!("{folder}/Cargo.toml");
        assert!(names(&[(file.as_str(), "")]).is_empty(), "{folder}");
    }
}

#[test]
fn a_check_is_asked_for_by_name() {
    let env = Env::new(&[
        ("Cargo.toml", "[package]\nname = \"a\"\n"),
        (
            "web/package.json",
            r#"{"scripts": {"test": "x", "lint": "y"}}"#,
        ),
    ]);
    let asked = |name: &str| -> Vec<String> {
        chosen(&json!({"check": name}), env.project())
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect()
    };
    assert_eq!(asked("cargo test"), ["cargo test"]);
    assert_eq!(asked("cargo test -p a"), ["cargo test"]);
    assert_eq!(asked("npm test"), ["web: npm run test"]);
    assert_eq!(asked("test"), ["cargo test", "web: npm run test"]);
    assert_eq!(asked("web").len(), 2);
    assert_eq!(asked("todas").len(), 4);
    let e = chosen(&json!({"check": "go test"}), env.project()).unwrap_err();
    assert!(e.contains("web: npm run lint"), "{e}");
}

/// Small models write the check under other names.
#[test]
fn other_names_for_the_check_are_understood() {
    let source = crate::tools::ToolSource::BuiltIn;
    let given = json!({"name": "cargo test", "timeout_s": "900"});
    let args = crate::repair::arguments(&ProjectCheck.spec(), &source, &given, None, false);
    assert_eq!(
        args.unwrap(),
        json!({"check": "cargo test", "timeout_s": 900})
    );
}

// ---- The card ----

#[test]
fn the_card_shows_the_commands_and_asks_like_the_terminal() {
    let intent = |script: &str| {
        let package = json!({"scripts": {"test": script}}).to_string();
        let env = Env::new(&[("package.json", package.as_str())]);
        ProjectCheck.intent(&json!({}), &env.ctx).unwrap()
    };
    let i = intent("vitest run");
    assert_eq!(i.permission, Permission::ShellExecute);
    assert!(i.target.contains("npm run test"), "{}", i.target);
    assert!(i.summary.contains("(vitest run)"), "{}", i.summary);
    assert!(i.summary.contains("10 minutos"), "{}", i.summary);
    // Only the card has the script; the target goes to the audit.
    assert!(!i.target.contains("vitest"));
    // A script is a command too.
    assert_eq!(
        intent("powershell -enc AAAA").permission,
        Permission::HiddenCommand
    );
    assert_eq!(
        intent("winget install x").permission,
        Permission::SoftwareInstall
    );
}

#[tokio::test]
async fn without_a_project_or_checks_it_says_so() {
    let mut env = Env::new(&[]);
    assert!(ProjectCheck.intent(&json!({}), &env.ctx).is_err());
    env.ctx.project = None;
    assert_eq!(
        ProjectCheck.intent(&json!({}), &env.ctx).unwrap_err(),
        NO_PROJECT
    );
    assert!(!env.check().await.ok);
}

// ---- Running ----

fn command(env: &Env, name: &str, command: &str) -> Check {
    Check {
        name: name.into(),
        dir: env.project().root.clone(),
        command: command.into(),
        needs: "programa".into(),
        script: None,
        missing: None,
    }
}

async fn run_these(env: &Env, checks: Vec<Check>, cancel: &CancellationToken) -> ToolOutput {
    let limit = Duration::from_secs(60);
    run_checks(checks, limit, &env.ctx, env.project(), cancel).await
}

#[tokio::test]
async fn every_check_runs_and_the_code_is_the_real_one() {
    let env = Env::new(&[]);
    let go_on = CancellationToken::new();
    let two = vec![
        command(&env, "um", "exit 3"),
        command(&env, "dois", "echo certo"),
    ];
    let out = run_these(&env, two, &go_on).await;
    assert!(!out.ok);
    assert_eq!(out.exit_code, Some(3));
    assert!(
        out.content
            .starts_with("um: falhou (código 3)\ndois: passou"),
        "{}",
        out.content
    );
    let runs = env.project().take_checks();
    let passed: Vec<bool> = runs.iter().map(|r| r.passed).collect();
    assert_eq!(passed, [false, true]);

    let one = vec![command(&env, "dois", "echo certo")];
    let out = run_these(&env, one, &go_on).await;
    assert!(out.ok && out.content.contains("certo"), "{}", out.content);
    assert_eq!(out.exit_code, Some(0));
    assert_eq!(out.summary, "dois: passou");

    // A program that is not there checked nothing, and takes nothing from
    // the check that passed.
    let two = vec![
        command(&env, "dois", "echo certo"),
        command(&env, "tres", "buro-programa-que-nao-existe"),
    ];
    let out = run_these(&env, two, &go_on).await;
    assert!(!out.ok && out.exit_code.is_none(), "{}", out.content);
    assert!(
        out.content.contains("tres: não verificou"),
        "{}",
        out.content
    );
    let passed: Vec<bool> = env
        .project()
        .take_checks()
        .iter()
        .map(|r| r.passed)
        .collect();
    assert_eq!(passed, [true]);

    // Alone, it leaves nothing checked: a good JSON file does not count for it.
    env.write("dados.json", "{}").await;
    let one = vec![command(&env, "tres", "buro-programa-que-nao-existe")];
    assert!(!run_these(&env, one, &go_on).await.ok);
    assert!(env.project().take_checks().is_empty());
}

#[tokio::test]
async fn a_check_that_ran_out_of_time_leaves_the_change_unchecked() {
    let env = Env::new(&[]);
    let two = vec![
        command(&env, "um", "echo certo"),
        command(&env, "dois", "sleep 60"),
    ];
    let limit = Duration::from_secs(5);
    let go_on = CancellationToken::new();
    let out = run_checks(two, limit, &env.ctx, env.project(), &go_on).await;
    assert!(!out.ok && out.exit_code.is_none(), "{}", out.content);
    assert!(
        out.content.contains("dois: não verificou"),
        "{}",
        out.content
    );
    assert!(env.project().take_checks().is_empty());
}

#[tokio::test]
async fn a_stopped_check_tells_nothing() {
    let env = Env::new(&[]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let one = vec![command(&env, "um", "echo certo")];
    let out = run_these(&env, one, &cancel).await;
    assert_eq!(out.summary, "cancelado");
    assert!(env.project().take_checks().is_empty());
}

#[test]
fn a_check_that_never_started_did_not_fail() {
    assert!(not_started("pytest", 5, "no tests ran").is_some());
    assert!(not_started("ruff", 1, "python: No module named ruff").is_some());
    assert!(not_started("npm", 1, "código\n'npm' não é reconhecido").is_some());
    assert!(not_started("pytest", 9009, "").is_some());
    assert!(not_started("pytest", 1, "1 failed").is_none());
    assert!(not_started("npm", 1, "npm error 'x'").is_none());
}

#[test]
fn long_outputs_fit_with_their_end() {
    let done = |name: &str| Done {
        name: name.into(),
        outcome: Outcome::Failed(1),
        output: format!("começo {} FIM de {name}", "x".repeat(MAX_TOOL_OUTPUT)),
    };
    let out = report(&[done("a"), done("b")], None);
    assert!(out.content.chars().count() <= MAX_TOOL_OUTPUT);
    assert!(out.content.contains("FIM de a") && out.content.ends_with("FIM de b"));
}

// ---- JSON and TOML ----

#[test]
fn the_error_names_its_line() {
    let error = |name: &str, text: &str| {
        let p = Path::new(name);
        data_error(p, data_kind(p).unwrap(), text).map(|(line, _)| line)
    };
    assert_eq!(error("a.json", "{\n  \"a\": 1,\n  \"b\" 2\n}"), Some(3));
    assert_eq!(error("a.json", "{\"a\": [1, 2]}\n"), None);
    assert_eq!(error("a.toml", "a = 1\nb = = 2\n"), Some(2));
    assert_eq!(error("a.toml", "a = 1\n[b]\nc = \"ç\"\n"), None);
    // Comments and a last comma, where the program takes them.
    let text = "{\n  // sim\n  \"a\": \"http://x\", /* e\n isto */\n  \"b\": [1,],\n}";
    assert_eq!(error("tsconfig.json", text), None);
    assert_eq!(error(".vscode/settings.json", text), None);
    assert_eq!(error("dados.json", text), Some(2));
    assert_eq!(
        error("tsconfig.json", "{\n /* a\n b */\n \"a\" 1\n}"),
        Some(4)
    );
}

#[tokio::test]
async fn a_json_written_wrong_is_told_and_then_checked() {
    let env = Env::new(&[]);
    let bad = env.write("dados.json", "{\n\"a\" 1\n}").await;
    let (short, long) = unreadable_note(&bad, &env.ctx).unwrap();
    assert!(short.contains("JSON inválido na linha 2"), "{short}");
    assert!(long.contains("linha 2"), "{long}");
    // No command to run: only the file is read.
    let i = ProjectCheck.intent(&json!({}), &env.ctx).unwrap();
    assert_eq!(i.permission, Permission::FilesystemRead);
    let out = env.check().await;
    assert!(!out.ok && out.content.contains("dados.json"), "{out:?}");
    assert_eq!(env.project().take_checks(), [data_run(false)]);

    let good = env.write("dados.json", "{\"a\": 1}").await;
    assert!(unreadable_note(&good, &env.ctx).is_none());
    assert!(env.check().await.ok);
    assert_eq!(env.project().take_checks(), [data_run(true)]);

    // With code changed too, reading the JSON is not a check of it.
    env.write("a.py", "x = 1").await;
    assert!(!env.check().await.ok);
    // Outside the project nothing is said.
    let outside = env.dir.path().join("fora.json").display().to_string();
    let out = env.write(&outside, "{").await;
    assert!(unreadable_note(&out, &env.ctx).is_none());
}

// ---- What the steps tell ----

#[test]
fn checks_run_in_the_terminal_are_recognised() {
    for (command, name) in [
        ("cargo test -p buro-agent", "cargo test"),
        ("cargo +nightly clippy --all", "cargo clippy"),
        ("npm test", "npm run test"),
        ("npm run lint -- --fix", "npm run lint"),
        ("yarn typecheck", "yarn run typecheck"),
        ("npx tsc --noEmit", "tsc"),
        ("CI=1 npx vitest run", "vitest"),
        (r".\.venv\Scripts\python.exe -m pytest -q", "pytest"),
        ("uv run pytest", "pytest"),
        ("go test ./...", "go test"),
        ("./gradlew test", "gradlew test"),
    ] {
        assert_eq!(check_name(command).as_deref(), Some(name), "{command}");
    }
    for command in [
        "",
        "cargo run",
        "cargo test --help",
        "npm install",
        "npm run dev",
        "python -m http.server",
        "python teste.py",
        "git status",
        "echo cargo test",
    ] {
        assert_eq!(check_name(command), None, "{command}");
    }
}

#[test]
fn a_command_counts_only_when_its_code_is_the_checks() {
    let env = Env::new(&[]);
    let ran = |command: &str, code: Option<i32>| {
        let mut out = ToolOutput::ok("", "");
        out.exit_code = code;
        let call = ToolCall {
            name: "shell_run".into(),
            arguments: json!({ "command": command }),
        };
        match mark(&call, &out, &env.ctx) {
            Some(Mark::Ran(runs)) => Some(runs[0].passed),
            _ => None,
        }
    };
    assert_eq!(ran("cargo test", Some(0)), Some(true));
    assert_eq!(ran("cargo test", Some(101)), Some(false));
    assert_eq!(ran("cd web; npm test 2>&1", Some(0)), Some(true));
    assert_eq!(ran("cargo build && cargo test", Some(1)), Some(false));
    // Ran out of time.
    assert_eq!(ran("cargo test", None), None);
    for hidden in [
        "cargo test | more",
        "cargo test || true",
        "cargo test; echo fim",
        "cargo test &",
    ] {
        assert_eq!(ran(hidden, Some(0)), None, "{hidden}");
    }
}

#[tokio::test]
async fn only_changes_a_check_would_see_are_marked() {
    let env = Env::new(&[("velho.rs", "")]);
    let mark_of = |name: &str, args: Value, out: ToolOutput| {
        let call = ToolCall {
            name: name.into(),
            arguments: args,
        };
        mark(&call, &out, &env.ctx)
    };
    for (path, wanted) in [
        ("src/a.rs", Some(Mark::Changed)),
        ("README.md", None),
        ("notas.txt", None),
        ("LICENSE", None),
        ("requirements.txt", Some(Mark::Changed)),
        ("a.json", Some(Mark::Changed)),
    ] {
        let out = env.write(path, "{}").await;
        assert_eq!(mark_of("fs_write", json!({}), out), wanted, "{path}");
    }
    let done = || ToolOutput::ok("", "");
    let gone = json!({"path": "velho.rs"});
    assert_eq!(
        mark_of("fs_delete", gone.clone(), done()),
        Some(Mark::Changed)
    );
    assert_eq!(mark_of("fs_read", gone.clone(), done()), None);
    assert_eq!(mark_of("fs_delete", gone, ToolOutput::err("não")), None);
    // A text moved into a folder is still a text; a copy leaves the original
    // as it was.
    std::fs::create_dir(env.project().root.join("docs")).unwrap();
    for (tool, from, to, wanted) in [
        ("fs_move", "README.md", "docs", None),
        ("fs_move", "src/a.rs", "docs", Some(Mark::Changed)),
        ("fs_copy", "src/a.rs", "src/c.rs", Some(Mark::Changed)),
        ("fs_copy", "src/a.rs", "../fora.rs", None),
    ] {
        let args = json!({"from": from, "to": to});
        assert_eq!(mark_of(tool, args, done()), wanted, "{tool} {from} {to}");
    }
    // Another file wrong does not hide behind a good one.
    let out = env.write("b.json", "{").await;
    assert_eq!(mark_of("fs_write", json!({}), out), Some(Mark::Broken));
    let out = env.write("src/b.rs", "").await;
    assert_eq!(mark_of("fs_write", json!({}), out), Some(Mark::Broken));
}

fn step(mark: Option<Mark>) -> StepRecord {
    StepRecord {
        step_id: String::new(),
        tool: String::new(),
        summary: String::new(),
        ok: true,
        detail: String::new(),
        decision: "allowed".into(),
        images: Vec::new(),
        diff: None,
        exit_code: None,
        evidence: false,
        file: None,
        mark,
    }
}

#[test]
fn the_verdict_is_of_the_last_change() {
    let ran = |name: &str, passed: bool, anywhere: bool| {
        Mark::Ran(vec![CheckRun {
            name: name.into(),
            passed,
            anywhere,
        }])
    };
    let of = |marks: Vec<Mark>| {
        let steps: Vec<StepRecord> = marks.into_iter().map(|m| step(Some(m))).collect();
        verdict(&steps)
    };
    let good = || ran("a", true, false);
    let bad = || ran("a", false, false);
    let edit = || Mark::Changed;
    assert_eq!(of(vec![]), None);
    assert_eq!(of(vec![good()]), None, "nothing changed");
    assert_eq!(of(vec![edit()]), Some(Verdict::NotRun));
    assert_eq!(of(vec![good(), edit()]), Some(Verdict::NotRun));
    assert_eq!(of(vec![edit(), good()]), Some(Verdict::Passed));
    assert_eq!(of(vec![edit(), bad()]), Some(Verdict::Failed));
    assert_eq!(of(vec![edit(), bad(), good()]), Some(Verdict::Passed));
    assert_eq!(of(vec![edit(), bad(), edit()]), Some(Verdict::NotRun));
    // Another check that passes does not mend the one that failed.
    let other = ran("b", true, true);
    assert_eq!(of(vec![edit(), bad(), other]), Some(Verdict::Failed));
    // The same one, run by hand in the terminal, does.
    let (in_web, by_hand) = (ran("web: a", false, false), ran("a", true, true));
    assert_eq!(of(vec![edit(), in_web, by_hand]), Some(Verdict::Passed));
    assert_eq!(of(vec![Mark::Broken]), Some(Verdict::Failed));
    assert_eq!(of(vec![Mark::Broken, good()]), Some(Verdict::Failed));
    assert_eq!(
        serde_json::to_value(Verdict::NotRun).unwrap(),
        json!("notRun")
    );
    assert_eq!(verdict(&[step(None)]), None);
}
