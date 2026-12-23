//! Tests of the file tools added for common tasks: move/rename, copy,
//! create folder, search inside files and documents in `fs_read`.

use crate::documents::{DocumentReader, DocumentText};
use crate::tools::{self, CopyLimits, GrepLimits};
use crate::{default_tools, InternetLevel, Tool, ToolContext};
use buro_permissions::Permission;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

fn ctx(home: &Path) -> ToolContext {
    ToolContext {
        home: home.to_path_buf(),
        internet: InternetLevel::Off,
        search: Vec::new(),
        use_trash: false,
        artifacts_dir: home.join(".buro-artifacts"),
        vision: false,
        browser: None,
        project: None,
        files: Default::default(),
    }
}

/// The home folder as the tools see it (real path: short names and links
/// resolved), so paths compare equal.
fn home() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let real = crate::paths::real_path(dir.path());
    (dir, real)
}

fn s(p: &Path) -> String {
    p.display().to_string()
}

async fn run(tool: &dyn Tool, args: Value, c: &ToolContext) -> crate::ToolOutput {
    tool.intent(&args, c).unwrap();
    tool.run(&args, c, &CancellationToken::new()).await
}

// ------------------------------------------------------------ fs_move

#[tokio::test]
async fn move_and_rename_inside_the_users_folders() {
    let (_d, h) = home();
    let c = ctx(&h);
    std::fs::write(h.join("a.txt"), "um").unwrap();
    let args = json!({"from": s(&h.join("a.txt")), "to": "projeto/b.txt"});
    let i = tools::FsMove.intent(&args, &c).unwrap();
    assert_eq!(i.permission, Permission::FilesystemWrite);
    assert!(i.summary.starts_with("Mover"), "{}", i.summary);
    assert!(i.target.contains("→"), "{}", i.target);
    let out = run(&tools::FsMove, args, &c).await;
    assert!(out.ok, "{}", out.content);
    assert!(!h.join("a.txt").exists());
    assert_eq!(
        std::fs::read_to_string(h.join("projeto").join("b.txt")).unwrap(),
        "um"
    );

    // Same folder: a rename.
    let args = json!({"from": "projeto/b.txt", "to": "projeto/c.txt"});
    let i = tools::FsMove.intent(&args, &c).unwrap();
    assert!(i.summary.starts_with("Renomear"), "{}", i.summary);
    assert!(run(&tools::FsMove, args, &c).await.ok);
    assert!(h.join("projeto").join("c.txt").exists());

    // An existing folder as the destination: the item goes inside it.
    std::fs::create_dir(h.join("arquivo")).unwrap();
    let out = run(
        &tools::FsMove,
        json!({"from": "projeto/c.txt", "to": "arquivo"}),
        &c,
    )
    .await;
    assert!(out.ok, "{}", out.content);
    assert!(h.join("arquivo").join("c.txt").is_file());

    // A whole folder moves too.
    let out = run(
        &tools::FsMove,
        json!({"from": "arquivo", "to": "projeto/arquivo-2026"}),
        &c,
    )
    .await;
    assert!(out.ok, "{}", out.content);
    assert!(h
        .join("projeto")
        .join("arquivo-2026")
        .join("c.txt")
        .is_file());
}

#[test]
fn move_never_leaves_the_users_folders() {
    let (_d, h) = home();
    let (_o, other) = home();
    let c = ctx(&h);
    std::fs::write(h.join("a.txt"), "x").unwrap();
    std::fs::write(other.join("fora.txt"), "x").unwrap();
    // Out of the home folder.
    let e = tools::FsMove
        .intent(&json!({"from": "a.txt", "to": s(&other.join("a.txt"))}), &c)
        .unwrap_err();
    assert!(e.contains("fora da pasta"), "{e}");
    // From outside the home folder (a move removes the original).
    let e = tools::FsMove
        .intent(
            &json!({"from": s(&other.join("fora.txt")), "to": "fora.txt"}),
            &c,
        )
        .unwrap_err();
    assert!(e.contains("fora da pasta"), "{e}");
    // System folders.
    let sys = if cfg!(windows) {
        "C:\\Windows\\a.txt"
    } else {
        "/etc/a.txt"
    };
    assert!(tools::FsMove
        .intent(&json!({"from": "a.txt", "to": sys}), &c)
        .is_err());
    // A main folder is never moved or renamed.
    std::fs::create_dir(h.join("Documents")).unwrap();
    let e = tools::FsMove
        .intent(&json!({"from": "Documents", "to": "Docs-velho"}), &c)
        .unwrap_err();
    assert!(e.contains("pasta principal"), "{e}");
    // A folder into itself.
    std::fs::create_dir_all(h.join("p").join("q")).unwrap();
    let e = tools::FsMove
        .intent(&json!({"from": "p", "to": "p/q/p2"}), &c)
        .unwrap_err();
    assert!(e.contains("dentro dela mesma"), "{e}");
    // Something that does not exist.
    assert!(tools::FsMove
        .intent(&json!({"from": "nada.txt", "to": "b.txt"}), &c)
        .is_err());
}

#[tokio::test]
async fn move_and_copy_refuse_to_overwrite_without_the_flag() {
    let (_d, h) = home();
    let c = ctx(&h);
    std::fs::write(h.join("novo.txt"), "novo").unwrap();
    std::fs::write(h.join("velho.txt"), "velho").unwrap();
    for tool in [&tools::FsMove as &dyn Tool, &tools::FsCopy] {
        let e = tool
            .intent(&json!({"from": "novo.txt", "to": "velho.txt"}), &c)
            .unwrap_err();
        assert!(e.contains("overwrite: true"), "{e}");
    }
    assert_eq!(
        std::fs::read_to_string(h.join("velho.txt")).unwrap(),
        "velho"
    );
    // Folders are never replaced, even with the flag.
    std::fs::create_dir(h.join("pasta")).unwrap();
    std::fs::create_dir(h.join("outra")).unwrap();
    std::fs::create_dir(h.join("outra").join("pasta")).unwrap();
    let e = tools::FsMove
        .intent(
            &json!({"from": "pasta", "to": "outra", "overwrite": true}),
            &c,
        )
        .unwrap_err();
    assert!(e.contains("não substitui pastas"), "{e}");
    // With the flag the file is replaced, and the card says so.
    let args = json!({"from": "novo.txt", "to": "velho.txt", "overwrite": true});
    let i = tools::FsCopy.intent(&args, &c).unwrap();
    assert!(i.summary.contains("substituindo"), "{}", i.summary);
    assert!(run(&tools::FsCopy, args, &c).await.ok);
    assert_eq!(
        std::fs::read_to_string(h.join("velho.txt")).unwrap(),
        "novo"
    );
    assert!(h.join("novo.txt").exists());
    std::fs::write(h.join("novo.txt"), "mais novo").unwrap();
    let out = run(
        &tools::FsMove,
        json!({"from": "novo.txt", "to": "velho.txt", "overwrite": true}),
        &c,
    )
    .await;
    assert!(out.ok, "{}", out.content);
    assert!(!h.join("novo.txt").exists());
    assert_eq!(
        std::fs::read_to_string(h.join("velho.txt")).unwrap(),
        "mais novo"
    );
}

/// A file moved or copied to where the system runs it by itself is a
/// command run later: the terminal's permission, as for `fs_write`.
#[test]
fn moving_into_an_autostart_place_needs_the_terminal_permission() {
    let (_d, h) = home();
    let c = ctx(&h);
    std::fs::write(h.join("x.sh"), "echo").unwrap();
    for tool in [&tools::FsMove as &dyn Tool, &tools::FsCopy] {
        let i = tool
            .intent(&json!({"from": "x.sh", "to": ".bashrc"}), &c)
            .unwrap();
        assert_eq!(i.permission, Permission::ShellExecute);
        assert!(i.summary.contains("roda sozinho"), "{}", i.summary);
    }
}

// ------------------------------------------------------------ fs_copy

#[tokio::test]
async fn copy_files_and_folders() {
    let (_d, h) = home();
    let (_o, other) = home();
    let c = ctx(&h);
    std::fs::create_dir_all(h.join("fotos").join("2026")).unwrap();
    std::fs::write(h.join("fotos").join("a.txt"), "a").unwrap();
    std::fs::write(h.join("fotos").join("2026").join("b.txt"), "bb").unwrap();
    let args = json!({"from": "fotos", "to": "backup/fotos"});
    let i = tools::FsCopy.intent(&args, &c).unwrap();
    assert_eq!(i.permission, Permission::FilesystemWrite);
    assert!(i.summary.contains("2 arquivos"), "{}", i.summary);
    let out = run(&tools::FsCopy, args, &c).await;
    assert!(out.ok, "{}", out.content);
    assert_eq!(
        std::fs::read_to_string(h.join("backup").join("fotos").join("2026").join("b.txt")).unwrap(),
        "bb"
    );
    assert!(h.join("fotos").join("a.txt").exists(), "the original stays");
    // A copy may come from any readable place, but only lands at home.
    std::fs::write(other.join("de-fora.txt"), "x").unwrap();
    let out = run(
        &tools::FsCopy,
        json!({"from": s(&other.join("de-fora.txt")), "to": "trazido.txt"}),
        &c,
    )
    .await;
    assert!(out.ok, "{}", out.content);
    assert!(h.join("trazido.txt").is_file());
    assert!(tools::FsCopy
        .intent(
            &json!({"from": "trazido.txt", "to": s(&other.join("levado.txt"))}),
            &c
        )
        .is_err());
    // Copying onto itself.
    assert!(tools::FsCopy
        .intent(&json!({"from": "trazido.txt", "to": "trazido.txt"}), &c)
        .is_err());
}

#[test]
fn copy_is_capped_by_files_and_bytes() {
    let (_d, h) = home();
    let dir = h.join("muitos");
    std::fs::create_dir(&dir).unwrap();
    for i in 0..5 {
        std::fs::write(dir.join(format!("{i}.txt")), "12345").unwrap();
    }
    let ok = CopyLimits {
        files: 5,
        bytes: 25,
    };
    assert_eq!(tools::measure(&dir, ok).unwrap(), (5, 25));
    let few_files = CopyLimits {
        files: 4,
        bytes: 1_000,
    };
    let e = tools::measure(&dir, few_files).unwrap_err();
    assert!(e.contains("grande demais"), "{e}");
    let few_bytes = CopyLimits {
        files: 100,
        bytes: 24,
    };
    assert!(tools::measure(&dir, few_bytes).is_err());
    // The tool states its real caps.
    assert_eq!(tools::COPY_LIMITS.files, 2_000);
    assert_eq!(tools::COPY_LIMITS.bytes, 1024 * 1024 * 1024);
}

// ------------------------------------------------------------ fs_mkdir

#[tokio::test]
async fn mkdir_creates_folders_only_at_home() {
    let (_d, h) = home();
    let (_o, other) = home();
    let c = ctx(&h);
    let args = json!({"path": "Projetos/2026/notas"});
    let i = tools::FsMkdir.intent(&args, &c).unwrap();
    assert_eq!(i.permission, Permission::FilesystemWrite);
    assert!(i.summary.starts_with("Criar a pasta"), "{}", i.summary);
    assert!(run(&tools::FsMkdir, args.clone(), &c).await.ok);
    assert!(h.join("Projetos").join("2026").join("notas").is_dir());
    let e = tools::FsMkdir.intent(&args, &c).unwrap_err();
    assert!(e.contains("já existe"), "{e}");
    assert!(tools::FsMkdir
        .intent(&json!({"path": s(&other.join("x"))}), &c)
        .is_err());
    assert!(tools::FsMkdir.intent(&json!({"path": "~"}), &c).is_err());
}

// ------------------------------------------------------------ fs_grep

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

#[tokio::test]
async fn grep_finds_text_inside_files_and_skips_binaries() {
    let (_d, h) = home();
    let c = ctx(&h);
    std::fs::create_dir_all(h.join("src")).unwrap();
    std::fs::write(
        h.join("src").join("main.rs"),
        "fn main() {}\n// TODO: Revisar o Contrato\n",
    )
    .unwrap();
    std::fs::write(h.join("notas.md"), "nada aqui\no contrato vence em maio\n").unwrap();
    // A binary with the text inside, by content and by extension.
    let mut bin = b"\0\0contrato".to_vec();
    bin.extend_from_slice(&[0u8; 16]);
    std::fs::write(h.join("dados.dat"), &bin).unwrap();
    std::fs::write(h.join("foto.png"), "contrato").unwrap();
    // Dependency and hidden folders are not searched.
    std::fs::create_dir_all(h.join("node_modules")).unwrap();
    std::fs::write(h.join("node_modules").join("x.js"), "contrato").unwrap();
    std::fs::create_dir_all(h.join(".git")).unwrap();
    std::fs::write(h.join(".git").join("c"), "contrato").unwrap();

    let r = tools::grep_tree(
        &h,
        "CONTRATO",
        tools::GREP_LIMITS,
        deadline(),
        &CancellationToken::new(),
    );
    assert_eq!(r.hits.len(), 2, "{:?}", r.hits);
    assert_eq!(r.files_with_hits, 2);
    assert_eq!(r.skipped_binary, 2, "{r:?}");
    assert!(r
        .hits
        .iter()
        .any(|l| l.contains("main.rs:2:") && l.contains("Revisar o Contrato")));
    assert!(r.hits.iter().any(|l| l.contains("notas.md:2:")));
    assert!(r.stopped.is_none());

    let args = json!({"query": "contrato", "root": "~"});
    let i = tools::FsGrep.intent(&args, &c).unwrap();
    assert_eq!(i.permission, Permission::FilesystemRead);
    assert!(i.summary.contains("dentro dos arquivos"), "{}", i.summary);
    let out = run(&tools::FsGrep, args, &c).await;
    assert!(out.ok);
    assert!(
        out.content.starts_with("2 ocorrência(s)"),
        "{}",
        out.content
    );
    // What the files say is data written by others.
    assert!(tools::FsGrep.untrusted_origin(&json!({})).is_some());
    // A single file as the root.
    let r = tools::grep_tree(
        &h.join("notas.md"),
        "maio",
        tools::GREP_LIMITS,
        deadline(),
        &CancellationToken::new(),
    );
    assert_eq!(r.hits.len(), 1);
}

#[test]
fn grep_is_capped() {
    let (_d, h) = home();
    for i in 0..10 {
        std::fs::write(h.join(format!("{i}.txt")), "alfa\nalfa\nalfa\n").unwrap();
    }
    let limits = |files, total_bytes, results| GrepLimits {
        files,
        file_bytes: 1024,
        total_bytes,
        results,
    };
    let none = CancellationToken::new();
    let r = tools::grep_tree(&h, "alfa", limits(100, 1 << 20, 5), deadline(), &none);
    assert_eq!(r.hits.len(), 5);
    assert_eq!(r.stopped, Some("limite de resultados"));
    let r = tools::grep_tree(&h, "alfa", limits(3, 1 << 20, 1000), deadline(), &none);
    assert_eq!(r.files_read, 3);
    assert_eq!(r.stopped, Some("limite de arquivos lidos"));
    let r = tools::grep_tree(&h, "alfa", limits(100, 40, 1000), deadline(), &none);
    assert_eq!(r.files_read, 2);
    assert_eq!(r.stopped, Some("limite de bytes lidos"));
    // Files over the per-file cap are skipped.
    std::fs::write(h.join("grande.txt"), "alfa ".repeat(400)).unwrap();
    let r = tools::grep_tree(
        &h.join("grande.txt"),
        "alfa",
        limits(100, 1 << 20, 1000),
        deadline(),
        &none,
    );
    assert!(r.hits.is_empty());
    // A long line comes back as a short piece around the match.
    std::fs::write(
        h.join("linha.txt"),
        format!("{}AQUI{}", "x".repeat(900), "y".repeat(900)),
    )
    .unwrap();
    let r = tools::grep_tree(
        &h.join("linha.txt"),
        "aqui",
        tools::GREP_LIMITS,
        deadline(),
        &none,
    );
    assert_eq!(r.hits.len(), 1);
    assert!(r.hits[0].contains("AQUI"));
    assert!(r.hits[0].chars().count() < 400, "{}", r.hits[0]);
    // Cancelled: stops at once.
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let r = tools::grep_tree(&h, "alfa", tools::GREP_LIMITS, deadline(), &cancelled);
    assert!(r.hits.is_empty());
    assert_eq!(r.stopped, Some("cancelada"));
}

#[tokio::test]
async fn grep_takes_patterns_globs_and_context_and_follows_gitignore() {
    let (_d, h) = home();
    let c = ctx(&h);
    std::fs::create_dir_all(h.join("src")).unwrap();
    std::fs::create_dir_all(h.join("gerado")).unwrap();
    std::fs::write(h.join(".gitignore"), "/gerado/\n*.log\n").unwrap();
    let code = "um\n    fn alfa() {}\ntres\nquatro\ncinco\n    fn beta() {}\nsete\n";
    std::fs::write(h.join("src").join("a.rs"), code).unwrap();
    std::fs::write(h.join("gerado").join("b.rs"), "fn alfa() {}").unwrap();
    std::fs::write(h.join("x.log"), "fn alfa() {}").unwrap();
    std::fs::write(h.join("ansi.txt"), b"fn alfa: op\xE7\xE3o").unwrap();
    let grep = |args: Value| {
        let c = &c;
        async move {
            tools::FsGrep.intent(&args, c).unwrap();
            run(&tools::FsGrep, args, c).await.content
        }
    };
    let out = grep(json!({"query": r"fn \w+\(\)", "regex": true})).await;
    assert!(out.starts_with("2 ocorrência(s) em 1 arquivo(s)"), "{out}");
    assert!(
        out.contains("2 item(ns) fora por causa do .gitignore"),
        "{out}"
    );
    let out = grep(json!({"query": "FN ALFA", "include_ignored": true})).await;
    assert!(out.starts_with("4 ocorrência(s)"), "{out}");
    let out = grep(json!({"query": "fn alfa", "glob": "*.txt"})).await;
    assert!(
        out.starts_with("1 ocorrência(s)") && out.contains("opção"),
        "{out}"
    );
    let out = grep(json!({"query": "fn alfa", "glob": "src/**"})).await;
    assert!(
        out.starts_with("1 ocorrência(s)") && out.contains("a.rs"),
        "{out}"
    );

    // Lines around, once each, with a mark where the file jumps.
    let near = |n: usize| json!({"query": "fn ", "glob": "*.rs", "context": n});
    let short = |out: String| -> Vec<String> {
        let file = h.join("src").join("a.rs").display().to_string();
        out.lines().skip(1).map(|l| l.replace(&file, "")).collect()
    };
    assert_eq!(
        short(grep(near(1)).await),
        [
            "-1- um",
            ":2:     fn alfa() {}",
            "-3- tres",
            "--",
            "-5- cinco",
            ":6:     fn beta() {}",
            "-7- sete"
        ]
    );
    assert_eq!(
        short(grep(near(5)).await),
        [
            "-1- um",
            ":2:     fn alfa() {}",
            "-3- tres",
            "-4- quatro",
            "-5- cinco",
            ":6:     fn beta() {}",
            "-7- sete"
        ]
    );
    let bad = json!({"query": "(", "regex": true});
    let e = tools::FsGrep.intent(&bad, &c).unwrap_err();
    assert!(e.contains("expressão regular inválida"), "{e}");
    assert!(run(&tools::FsGrep, json!({"query": "("}), &c).await.ok);

    // A search result leads to that part of the file.
    let read = run(
        &tools::FsRead,
        json!({"path": "src/a.rs", "start_line": 6, "max_lines": 1}),
        &c,
    )
    .await;
    assert!(
        read.content.contains("6\t    fn beta() {}"),
        "{}",
        read.content
    );
}

#[tokio::test]
async fn a_large_search_result_says_what_it_leaves_out() {
    let (_d, h) = home();
    let c = ctx(&h);
    let text: String = (0..90)
        .map(|_| format!("alfa {}\n", "x".repeat(170)))
        .collect();
    std::fs::write(h.join("a.txt"), text).unwrap();
    let out = run(&tools::FsGrep, json!({"query": "alfa"}), &c)
        .await
        .content;
    assert!(out.starts_with("90 ocorrência(s)"));
    assert!(out.contains("não mostrada(s)"), "{out}");
    assert!(out.chars().count() < 12_000);
}

// ------------------------------------------------------- fs_read documents

/// Stands for the app's extractors: says which file it read.
struct FakeReader;
impl DocumentReader for FakeReader {
    fn read(&self, path: &Path, max_chars: usize) -> Result<DocumentText, String> {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.starts_with("vazio") {
            return Ok(DocumentText {
                text: "  ".into(),
                truncated: false,
            });
        }
        if name.starts_with("ruim") {
            return Err("o arquivo está danificado".into());
        }
        Ok(DocumentText {
            text: format!("texto de {name} (até {max_chars})"),
            truncated: name.starts_with("longo"),
        })
    }
}

#[tokio::test]
async fn fs_read_reads_documents_through_the_registered_reader() {
    crate::documents::set_reader(Arc::new(FakeReader));
    let (_d, h) = home();
    let c = ctx(&h);
    for f in [
        "contrato.pdf",
        "a.docx",
        "b.xlsx",
        "longo.pptx",
        "vazio.pdf",
        "ruim.odt",
        "velho.doc",
    ] {
        std::fs::write(h.join(f), b"PK\x03\x04 bytes").unwrap();
    }
    let read = |f: &str| {
        let args = json!({"path": f});
        let c = &c;
        async move { run(&tools::FsRead, args, c).await }
    };
    let out = read("contrato.pdf").await;
    assert!(out.ok, "{}", out.content);
    assert!(
        out.content.contains("texto de contrato.pdf"),
        "{}",
        out.content
    );
    assert!(read("a.docx").await.content.contains("texto de a.docx"));
    assert!(read("b.xlsx").await.content.contains("texto de b.xlsx"));
    assert!(read("longo.pptx").await.content.contains("truncado"));
    assert!(read("vazio.pdf").await.content.contains("não tem texto"));
    let bad = read("ruim.odt").await;
    assert!(
        !bad.ok && bad.content.contains("danificado"),
        "{}",
        bad.content
    );
    let old = read("velho.doc").await;
    assert!(!old.ok && old.content.contains("formato antigo"));

    // A document's text is untrusted (wrapped), a text file's is not.
    let reg = default_tools();
    let t = reg.get("fs_read").unwrap();
    assert!(t
        .untrusted_origin(&json!({"path": "~/contrato.pdf"}))
        .is_some_and(|o| o.contains("contrato.pdf")));
    assert!(t
        .untrusted_origin(&json!({"path": "~/notas.txt"}))
        .is_none());
}

// ------------------------------------------------------------ registry

#[test]
fn new_file_tools_are_registered_with_portuguese_descriptions() {
    let reg = default_tools();
    for (name, perm) in [
        ("fs_move", Permission::FilesystemWrite),
        ("fs_copy", Permission::FilesystemWrite),
        ("fs_mkdir", Permission::FilesystemWrite),
        ("fs_grep", Permission::FilesystemRead),
    ] {
        let t = reg.get(name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(t.group(), "files", "{name}");
        let d = t.spec().description;
        assert!(d.contains("pasta") || d.contains("arquivo"), "{name}: {d}");
        let (_d, h) = home();
        std::fs::write(h.join("a.txt"), "x").unwrap();
        let args = match name {
            "fs_mkdir" => json!({"path": "nova"}),
            "fs_grep" => json!({"query": "x"}),
            _ => json!({"from": "a.txt", "to": "b.txt"}),
        };
        assert_eq!(
            t.intent(&args, &ctx(&h)).unwrap().permission,
            perm,
            "{name}"
        );
    }
    let read = reg.get("fs_read").unwrap().spec().description;
    assert!(read.contains("PDF") && read.contains(".docx"), "{read}");
}

// ------------------------------------------- moves, copies and their risks

/// Sets the Windows OFFLINE attribute, as a OneDrive file that is only in
/// the cloud has (reading it would download it).
#[cfg(windows)]
fn mark_cloud_only(p: &Path) {
    let st = std::process::Command::new("attrib")
        .arg("+O")
        .arg(p)
        .status()
        .unwrap();
    assert!(st.success());
}

/// Moving (or deleting) a folder that holds a protected area would leave
/// that area where nothing protects it.
#[tokio::test]
async fn folders_holding_protected_areas_are_not_moved_or_deleted() {
    let (_d, h) = home();
    let c = ctx(&h);
    let protect = h
        .join("AppData")
        .join("Roaming")
        .join("Microsoft")
        .join("Protect");
    std::fs::create_dir_all(&protect).unwrap();
    std::fs::write(protect.join("chave"), "k").unwrap();
    for from in ["AppData/Roaming", "AppData/Roaming/Microsoft", "AppData"] {
        let e = tools::FsMove
            .intent(&json!({"from": from, "to": "r"}), &c)
            .unwrap_err();
        assert!(e.contains("área protegida"), "{from}: {e}");
        let out = tools::FsMove
            .run(
                &json!({"from": from, "to": "r"}),
                &c,
                &CancellationToken::new(),
            )
            .await;
        assert!(!out.ok, "{from}");
        let e = tools::FsDelete
            .intent(&json!({"path": from}), &c)
            .unwrap_err();
        assert!(e.contains("área protegida"), "{from}: {e}");
    }
    assert!(protect.join("chave").is_file());
    // A sibling without protected parts moves normally.
    std::fs::create_dir_all(h.join("AppData").join("Roaming").join("Jogo")).unwrap();
    let out = run(
        &tools::FsMove,
        json!({"from": "AppData/Roaming/Jogo", "to": "Jogo"}),
        &c,
    )
    .await;
    assert!(out.ok, "{}", out.content);
    // A copy is allowed: the protected part is left out and reported.
    let out = run(
        &tools::FsCopy,
        json!({"from": "AppData/Roaming", "to": "copia"}),
        &c,
    )
    .await;
    assert!(out.ok, "{}", out.content);
    assert!(out.content.contains("não copiado"), "{}", out.content);
    assert!(!h.join("copia").join("Microsoft").join("Protect").exists());
}

/// Only a rename that fails because the destination is on another disk
/// becomes copy + remove. A locked file or a denied access is an error.
#[test]
fn only_another_disk_falls_back_to_copying() {
    use std::io::{Error, ErrorKind};
    assert!(tools::crosses_devices(&Error::from(
        ErrorKind::CrossesDevices
    )));
    let raw = if cfg!(windows) { 17 } else { 18 };
    assert!(tools::crosses_devices(&Error::from_raw_os_error(raw)));
    for k in [
        ErrorKind::PermissionDenied,
        ErrorKind::ResourceBusy,
        ErrorKind::NotFound,
    ] {
        assert!(!tools::crosses_devices(&Error::from(k)), "{k:?}");
    }
    // ERROR_ACCESS_DENIED / ERROR_SHARING_VIOLATION (a file open in Word).
    assert!(!tools::crosses_devices(&Error::from_raw_os_error(5)));
    assert!(!tools::crosses_devices(&Error::from_raw_os_error(32)));
}

/// The move between disks: when the copy leaves anything out (a link, a
/// protected entry, a file only in the cloud), nothing is removed.
#[test]
fn move_by_copy_never_loses_what_it_could_not_copy() {
    let (_d, h) = home();
    let src = h.join("projeto");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("a.txt"), "a").unwrap();
    std::fs::write(src.join("sub").join("b.txt"), "b").unwrap();
    std::fs::create_dir_all(src.join(".ssh")).unwrap();
    std::fs::write(src.join(".ssh").join("id_ed25519"), "segredo").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(h.join("fora"), src.join("link")).unwrap();
    let dst = h.join("outro-disco").join("projeto");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    let e = tools::move_by_copy(&src, &dst, tools::COPY_LIMITS, false).unwrap_err();
    assert!(e.contains("nada foi movido"), "{e}");
    assert!(!dst.exists(), "the partial copy is removed");
    assert_eq!(
        std::fs::read_to_string(src.join(".ssh").join("id_ed25519")).unwrap(),
        "segredo"
    );
    assert!(src.join("a.txt").is_file() && src.join("sub").join("b.txt").is_file());
    #[cfg(unix)]
    assert!(std::fs::symlink_metadata(src.join("link")).is_ok());

    // Nothing left out: copied, then the original removed.
    std::fs::remove_dir_all(src.join(".ssh")).unwrap();
    #[cfg(unix)]
    std::fs::remove_file(src.join("link")).unwrap();
    let st = tools::move_by_copy(&src, &dst, tools::COPY_LIMITS, false).unwrap();
    assert_eq!((st.files, st.skipped), (2, 0));
    assert!(!src.exists());
    assert_eq!(
        std::fs::read_to_string(dst.join("sub").join("b.txt")).unwrap(),
        "b"
    );

    // A file only in the cloud is not downloaded to be moved.
    #[cfg(windows)]
    {
        let nuvem = h.join("nuvem");
        std::fs::create_dir_all(&nuvem).unwrap();
        std::fs::write(nuvem.join("c.txt"), "c").unwrap();
        mark_cloud_only(&nuvem.join("c.txt"));
        let to = h.join("outro-disco").join("nuvem");
        assert!(tools::move_by_copy(&nuvem, &to, tools::COPY_LIMITS, false).is_err());
        assert!(nuvem.join("c.txt").is_file() && !to.exists());
    }
}

/// A copy that hits the cap half-way leaves nothing behind.
#[test]
fn a_copy_stopped_by_the_cap_is_removed() {
    let (_d, h) = home();
    let src = h.join("muitos");
    std::fs::create_dir_all(&src).unwrap();
    for i in 0..5 {
        std::fs::write(src.join(format!("{i}.txt")), "12345").unwrap();
    }
    let dst = h.join("copia");
    let e = tools::copy_fresh(
        &src,
        &dst,
        CopyLimits {
            files: 2,
            bytes: 1_000,
        },
    )
    .unwrap_err();
    assert!(
        e.contains("grande demais") && e.contains("nada foi copiado"),
        "{e}"
    );
    assert!(!dst.exists());
    let e = tools::move_by_copy(
        &src,
        &dst,
        CopyLimits {
            files: 100,
            bytes: 12,
        },
        false,
    )
    .unwrap_err();
    assert!(e.contains("grande demais"), "{e}");
    assert!(!dst.exists());
    assert_eq!(std::fs::read_dir(&src).unwrap().count(), 5, "source intact");
    // Within the caps the whole folder is copied.
    let st = tools::copy_fresh(&src, &dst, tools::COPY_LIMITS).unwrap();
    assert_eq!((st.files, st.bytes, st.skipped), (5, 25, 0));
}

/// The move card says how much is moved.
#[test]
fn moving_a_folder_shows_its_size() {
    let (_d, h) = home();
    std::fs::create_dir_all(h.join("fotos")).unwrap();
    std::fs::write(h.join("fotos").join("a.jpg"), "123").unwrap();
    std::fs::write(h.join("fotos").join("b.jpg"), "456").unwrap();
    let i = tools::FsMove
        .intent(&json!({"from": "fotos", "to": "viagem"}), &ctx(&h))
        .unwrap();
    assert!(i.summary.contains("2 arquivos"), "{}", i.summary);
}

/// Changing only the case of a name is a rename on Windows; on a
/// case-sensitive disk `A.txt` is another file and is not replaced.
#[tokio::test]
async fn case_only_rename_never_replaces_another_file() {
    let (_d, h) = home();
    let c = ctx(&h);
    std::fs::write(h.join("a.txt"), "minúsculo").unwrap();
    let args = json!({"from": "a.txt", "to": "A.txt"});
    // Windows and macOS (APFS) ignore case in names: "A.txt" is "a.txt".
    let ignores_case = h.join("A.txt").exists();
    if ignores_case {
        let out = run(&tools::FsMove, args, &c).await;
        assert!(out.ok, "{}", out.content);
        let names: Vec<String> = std::fs::read_dir(&h)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"A.txt".to_string()), "{names:?}");
    } else {
        std::fs::write(h.join("A.txt"), "MAIÚSCULO").unwrap();
        let e = tools::FsMove.intent(&args, &c).unwrap_err();
        assert!(e.contains("overwrite: true"), "{e}");
        assert_eq!(
            std::fs::read_to_string(h.join("A.txt")).unwrap(),
            "MAIÚSCULO"
        );
    }
}

#[cfg(windows)]
#[test]
fn grep_and_copy_skip_files_only_in_the_cloud() {
    let (_d, h) = home();
    std::fs::write(h.join("local.txt"), "contrato").unwrap();
    std::fs::write(h.join("nuvem.txt"), "contrato").unwrap();
    mark_cloud_only(&h.join("nuvem.txt"));
    let r = tools::grep_tree(
        &h,
        "contrato",
        tools::GREP_LIMITS,
        deadline(),
        &CancellationToken::new(),
    );
    assert_eq!(r.hits.len(), 1, "{:?}", r.hits);
    assert_eq!(r.skipped_cloud, 1);
    assert_eq!(tools::measure(&h, tools::COPY_LIMITS).unwrap().0, 1);
}

// ------------------------------------------ fs_read: wrapping and limits

/// The path as written decides whether the text is wrapped as untrusted;
/// a path that only becomes a document once resolved is not read.
#[tokio::test]
async fn a_document_reached_by_another_spelling_is_not_read_unwrapped() {
    crate::documents::set_reader(Arc::new(FakeReader));
    let (_d, h) = home();
    let c = ctx(&h);
    std::fs::write(h.join("fatura.pdf"), b"%PDF-1.4").unwrap();
    // Windows ignores a trailing dot; elsewhere a link hides the name.
    #[cfg(windows)]
    let alias = "fatura.pdf.";
    #[cfg(unix)]
    let alias = {
        std::os::unix::fs::symlink(h.join("fatura.pdf"), h.join("notas")).unwrap();
        "notas"
    };
    assert!(default_tools()
        .get("fs_read")
        .unwrap()
        .untrusted_origin(&json!({"path": alias}))
        .is_none());
    let out = tools::FsRead
        .run(&json!({"path": alias}), &c, &CancellationToken::new())
        .await;
    assert!(!out.ok, "{}", out.content);
    assert!(!out.content.contains("texto de"), "{}", out.content);
    assert!(out.content.contains("fatura.pdf"), "{}", out.content);
}

/// Stands for a PDF whose extraction takes too long.
struct SlowReader;
impl DocumentReader for SlowReader {
    fn read(&self, _path: &Path, _max_chars: usize) -> Result<DocumentText, String> {
        std::thread::sleep(Duration::from_secs(3));
        Ok(DocumentText {
            text: "tarde demais".into(),
            truncated: false,
        })
    }
}

#[tokio::test]
async fn a_slow_document_does_not_hold_the_turn() {
    let (_d, h) = home();
    let p = h.join("enorme.pdf");
    let (pages, files) = (crate::read::Pages::of(&json!({})), Default::default());
    std::fs::write(&p, b"%PDF-1.4").unwrap();
    let started = Instant::now();
    let out = crate::read::read_document(
        Arc::new(SlowReader),
        &p,
        pages,
        &files,
        Duration::from_millis(100),
        &CancellationToken::new(),
    )
    .await;
    assert!(
        !out.ok && out.content.contains("abandonada"),
        "{}",
        out.content
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    // "Parar" stops the wait as well.
    let cancel = CancellationToken::new();
    let stopper = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        stopper.cancel();
    });
    let out = crate::read::read_document(
        Arc::new(SlowReader),
        &p,
        pages,
        &files,
        Duration::from_secs(60),
        &cancel,
    )
    .await;
    assert!(
        !out.ok && out.content.contains("cancelada"),
        "{}",
        out.content
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(tools::DOCUMENT_TIMEOUT, Duration::from_secs(30));
}

// ------------------------------------------------------------ projects

/// A code project outside the home folder (another drive, in real use).
fn project_ctx(home: &Path, root: &Path, checkpoint: &Path) -> ToolContext {
    let mut c = ctx(home);
    c.project = Some(Arc::new(crate::project::Project::new(
        root.to_path_buf(),
        checkpoint.to_path_buf(),
    )));
    c
}

#[tokio::test]
async fn a_project_edits_by_relative_path_shows_the_diff_and_undoes() {
    let (_h, h) = home();
    let (_p, root) = home();
    let (_c, cp) = home();
    let c = project_ctx(&h, &root, &cp);
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("src").join("main.rs"),
        "fn main() {\n    println!(\"oi\");\n}\n",
    )
    .unwrap();
    let tools = default_tools();

    let edit = tools.get("fs_edit").unwrap();
    let out = run(
        edit.as_ref(),
        json!({"path": "src/main.rs", "old_text": "\"oi\"", "new_text": "\"olá\""}),
        &c,
    )
    .await;
    assert!(out.ok, "{}", out.content);
    let diff = out.diff.unwrap();
    assert!(diff.contains("--- a/src/main.rs"), "{diff}");
    assert!(diff.contains("-    println!(\"oi\");") && diff.contains("+    println!(\"olá\");"));

    let write = tools.get("fs_write").unwrap();
    let out = run(
        write.as_ref(),
        json!({"path": "src/novo.rs", "content": "// novo\n"}),
        &c,
    )
    .await;
    assert!(out.ok && out.diff.unwrap().contains("+// novo"));

    // Not found and ambiguous edits are explained to the model, nothing runs.
    let out = run(
        edit.as_ref(),
        json!({"path": "src/main.rs", "old_text": "nada disso", "new_text": "x"}),
        &c,
    )
    .await;
    assert!(!out.ok && out.content.contains("não foi encontrado"));

    // "Desfazer": the folder is back as it was before the answer.
    let restored = crate::project::restore(&cp).unwrap();
    assert_eq!(restored.files.len(), 2);
    assert!(std::fs::read_to_string(root.join("src").join("main.rs"))
        .unwrap()
        .contains("\"oi\""));
    assert!(!root.join("src").join("novo.rs").exists());
}

#[test]
fn a_project_never_reaches_outside_its_folder() {
    let (_h, h) = home();
    let (_p, root) = home();
    let (_c, cp) = home();
    let c = project_ctx(&h, &root, &cp);
    assert!(
        c.writable("../fora.txt").is_err() || !c.in_project(&c.writable("../fora.txt").unwrap())
    );
    assert!(c.in_project(&c.writable("a.txt").unwrap()));
}

#[test]
fn edit_text_matches_windows_line_endings_and_needs_a_unique_match() {
    assert_eq!(
        tools::edit_text("a\r\nb\r\n", "a\nb", "x\ny", false).unwrap(),
        "x\r\ny\r\n"
    );
    assert!(tools::edit_text("a a", "a", "b", false)
        .unwrap_err()
        .contains("2 vezes"));
    assert_eq!(tools::edit_text("a a", "a", "b", true).unwrap(), "b b");
}

#[tokio::test]
async fn documents_are_made_in_documents_and_undone_in_a_project() {
    let (_h, h) = home();
    let c = ctx(&h);
    let tools = default_tools();
    let doc = tools.get("fs_document").unwrap();

    // A bare name goes to Documents.
    let args =
        json!({"path": "vendas.xlsx", "content": "| Mês | Total |\n|---|---|\n| Jan | 10 |\n"});
    let intent = doc.intent(&args, &c).unwrap();
    assert_eq!(intent.permission, Permission::FilesystemWrite);
    assert!(
        intent.summary.starts_with("Criar planilha do Excel"),
        "{}",
        intent.summary
    );
    let out = run(doc.as_ref(), args, &c).await;
    assert!(out.ok, "{}", out.content);
    let bytes = std::fs::read(h.join("Documents").join("vendas.xlsx")).unwrap();
    assert!(bytes.starts_with(b"PK"));

    // Sheets given directly.
    let out = run(
        doc.as_ref(),
        json!({"path": "Documents/notas.xlsx", "sheets": [{"name": "Turma", "rows": [["Nome", "Nota"], ["Ana", 9.5]]}]}),
        &c,
    )
    .await;
    assert!(out.ok, "{}", out.content);

    // Unknown formats and empty documents are explained to the model.
    assert!(doc
        .intent(&json!({"path": "a.doc", "content": "x"}), &c)
        .unwrap_err()
        .contains(".docx"));
    let out = run(
        doc.as_ref(),
        json!({"path": "vazio.pptx", "content": ""}),
        &c,
    )
    .await;
    assert!(!out.ok, "{}", out.content);

    // Inside a project, the document is part of the answer's undo.
    let (_p, root) = home();
    let (_c, cp) = home();
    let pc = project_ctx(&h, &root, &cp);
    let out = run(
        doc.as_ref(),
        json!({"path": "docs/relatorio.pdf", "content": "# Relatório\n\nTexto."}),
        &pc,
    )
    .await;
    assert!(out.ok, "{}", out.content);
    assert!(root.join("docs").join("relatorio.pdf").is_file());
    crate::project::restore(&cp).unwrap();
    assert!(!root.join("docs").join("relatorio.pdf").exists());
}

// ------------------------------------------------ fs_read: pages of lines

#[tokio::test]
async fn a_long_file_is_read_to_its_end() {
    let (_d, h) = home();
    let c = ctx(&h);
    // Wide enough for a page of 250 lines to pass the old 12,000 limit.
    let text: String = (1..=2000)
        .map(|i| format!("linha {i} {}\n", "x".repeat(60)))
        .collect();
    std::fs::write(h.join("grande.rs"), &text).unwrap();
    let mut args = json!({"path": "grande.rs"});
    let mut lines = Vec::new();
    for page in 0.. {
        assert!(page < 20, "it never ends");
        let out = run(&tools::FsRead, args.clone(), &c).await;
        assert!(out.ok, "{}", out.content);
        let (head, body) = out.content.split_once('\n').unwrap();
        assert!(head.contains("de 2.000"), "{head}");
        for l in body.lines() {
            let (n, l) = l.split_once('\t').unwrap();
            assert_eq!(n.parse::<usize>().unwrap(), lines.len() + 1);
            lines.push(l.to_string());
        }
        match head.split_once("start_line=") {
            Some((_, next)) => args["start_line"] = json!(next.parse::<usize>().unwrap()),
            None => break,
        }
    }
    assert_eq!(lines.join("\n") + "\n", text);

    // Straight to a line, as after a search; the names other tools use too.
    for a in [
        json!({"path": "grande.rs", "start_line": 1840, "max_lines": 2}),
        json!({"path": "grande.rs", "offset": "1840", "limit": 2}),
    ] {
        let out = run(&tools::FsRead, a, &c).await;
        assert!(
            out.content.starts_with(
                "linhas 1.840-1.841 de 2.000; continue com start_line=1842\n1840\tlinha 1840 "
            ),
            "{}",
            out.content
        );
        assert_eq!(out.content.lines().count(), 3);
    }
    let out = run(
        &tools::FsRead,
        json!({"path": "grande.rs", "start_line": 2001}),
        &c,
    )
    .await;
    assert!(
        !out.ok && out.content.contains("passa do fim") && out.content.contains("2.000"),
        "{}",
        out.content
    );
}

#[tokio::test]
async fn small_empty_and_odd_files_say_what_they_are() {
    let (_d, h) = home();
    let c = ctx(&h);
    std::fs::write(h.join("a.txt"), "um\r\ndois").unwrap();
    std::fs::write(h.join("vazio.txt"), "").unwrap();
    std::fs::write(h.join("ansi.txt"), b"a\xE7\xE3o").unwrap();
    std::fs::write(h.join("b.bin"), b"a\0b").unwrap();
    std::fs::write(h.join("uma-linha.json"), "z".repeat(50_000)).unwrap();
    let read = |f: &str| {
        let args = json!({"path": f});
        let c = &c;
        async move { run(&tools::FsRead, args, c).await }
    };
    assert_eq!(
        read("a.txt").await.content,
        "linhas 1-2 de 2 (arquivo inteiro)\n1\tum\n2\tdois"
    );
    assert!(read("vazio.txt").await.content.contains("vazio"));
    assert!(read("ansi.txt").await.content.ends_with("1\tação"));
    assert!(!read("b.bin").await.ok);
    let long = read("uma-linha.json").await.content;
    assert!(
        long.contains("foi cortada: ela tem 50.000 caracteres"),
        "{}",
        &long[..200]
    );
    assert!(long.len() < 21_000);
}

/// A long document, counting how many times its text is taken.
struct LongReader(std::sync::atomic::AtomicUsize);
impl DocumentReader for LongReader {
    fn read(&self, _path: &Path, max_chars: usize) -> Result<DocumentText, String> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let text: String = (1..=3000).map(|i| format!("parágrafo {i}\n")).collect();
        Ok(DocumentText {
            truncated: text.chars().count() > max_chars,
            text: text.chars().take(max_chars).collect(),
        })
    }
}

#[tokio::test]
async fn a_long_document_reaches_its_last_page_and_is_extracted_once() {
    let (_d, h) = home();
    let p = h.join("livro.pdf");
    std::fs::write(&p, b"%PDF-1.4").unwrap();
    let reader = Arc::new(LongReader(Default::default()));
    let files = crate::history::TurnFiles::default();
    let page = |start: usize| {
        let (reader, p, files) = (reader.clone(), &p, &files);
        async move {
            crate::read::read_document(
                reader,
                p,
                crate::read::Pages::of(&json!({"start_line": start})),
                files,
                Duration::from_secs(5),
                &CancellationToken::new(),
            )
            .await
        }
    };
    let first = page(1).await.content;
    assert!(
        first.starts_with("linhas 1-250 de 3.000; continue com start_line=251\n1\tparágrafo 1\n"),
        "{}",
        &first[..80]
    );
    let last = page(2900).await.content;
    assert!(last.ends_with("3000\tparágrafo 3000"));
    assert!(last.contains("fim do arquivo"));
    assert_eq!(reader.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    // Another version of the file is read again.
    std::fs::write(&p, b"%PDF-1.4 outra").unwrap();
    page(1).await;
    assert_eq!(reader.0.load(std::sync::atomic::Ordering::SeqCst), 2);
}

// ------------------------------------------ fs_write and fs_edit: safety

fn edit_args(path: &str, old: &str, new: &str) -> Value {
    json!({"path": path, "old_text": old, "new_text": new})
}

#[tokio::test]
async fn an_edit_with_another_indentation_says_so_and_shows_the_result() {
    let (_d, h) = home();
    let c = ctx(&h);
    std::fs::write(
        h.join("a.rs"),
        "mod m {\n    fn f() {\n        1;\n    }\n}\n",
    )
    .unwrap();
    let read = run(&tools::FsRead, json!({"path": "a.rs"}), &c).await;
    assert!(read.content.contains("3\t        1;"));
    let out = run(
        &tools::FsEdit,
        edit_args("a.rs", "fn f() {\n    1;\n}", "fn f() {\n    2;\n}"),
        &c,
    )
    .await;
    assert!(out.ok, "{}", out.content);
    assert_eq!(
        std::fs::read_to_string(h.join("a.rs")).unwrap(),
        "mod m {\n    fn f() {\n        2;\n    }\n}\n"
    );
    assert!(
        out.summary.contains("indentação ajustada"),
        "{}",
        out.summary
    );
    assert!(out.content.contains("3\t        2;"), "{}", out.content);
    assert!(out.diff.unwrap().contains("+        2;"));
    // Its own change is not "someone else's".
    let out = run(
        &tools::FsEdit,
        edit_args("a.rs", "3\t        2;", "3\t        3;"),
        &c,
    )
    .await;
    assert!(out.ok, "{}", out.content);
    assert!(std::fs::read_to_string(h.join("a.rs"))
        .unwrap()
        .contains("        3;\n"));
}

#[tokio::test]
async fn several_edits_are_all_made_or_none() {
    let (_d, h) = home();
    let c = ctx(&h);
    let p = h.join("a.txt");
    std::fs::write(&p, "um\ndois\ntrês\n").unwrap();
    let args = |last: &str| {
        json!({"path": "a.txt", "edits": [
            {"old_text": "um", "new_text": "1"},
            {"old_text": last, "new_text": "3"},
        ]})
    };
    let out = run(&tools::FsEdit, args("quatro"), &c).await;
    assert!(
        !out.ok && out.content.contains("troca 2 de 2"),
        "{}",
        out.content
    );
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "um\ndois\ntrês\n");
    let out = run(&tools::FsEdit, args("três"), &c).await;
    assert!(out.ok, "{}", out.content);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "1\ndois\n3\n");
    // With the main one, in order.
    let mut both = edit_args("a.txt", "dois", "2");
    both["edits"] = json!([{"old_text": "2\n3", "new_text": "fim"}]);
    assert!(run(&tools::FsEdit, both, &c).await.ok);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "1\nfim\n");
    for bad in [
        json!({"path": "a.txt", "new_text": "x"}),
        json!({"path": "a.txt", "edits": []}),
        json!({"path": "a.txt", "edits": [{"new_text": "x"}]}),
        json!({"path": "a.txt", "edits": "x"}),
    ] {
        assert!(tools::FsEdit.intent(&bad, &c).is_err(), "{bad}");
    }
}

/// A forgotten or misnamed `new_text` never erases the passage: erasing is
/// asked for with an empty text.
#[tokio::test]
async fn an_edit_without_the_new_text_changes_nothing() {
    let (_d, h) = home();
    let c = ctx(&h);
    let p = h.join("a.rs");
    std::fs::write(&p, "fn soma() {}\nfn fim() {}\n").unwrap();
    for bad in [
        json!({"path": "a.rs", "old_text": "fn soma() {}"}),
        json!({"path": "a.rs", "old_text": "fn soma() {}", "new_text": {}}),
        json!({"path": "a.rs", "old_text": "fn soma() {}", "new_text": null}),
        json!({"path": "a.rs", "old_text": "fn soma() {}", "new_content": "fn soma() { 1 }"}),
        json!({"path": "a.rs", "edits": [{"old_text": "fn soma() {}"}]}),
        json!({"path": "a.rs", "edits": [
            {"old_text": "fn fim() {}", "new_text": "x"},
            {"old_text": "fn soma() {}", "replacement": "y"},
        ]}),
    ] {
        let e = tools::FsEdit.intent(&bad, &c).unwrap_err();
        assert!(e.contains("new_text") && e.contains("apagar"), "{bad}: {e}");
        let out = tools::FsEdit
            .run(&bad, &c, &CancellationToken::new())
            .await;
        assert!(!out.ok, "{bad}: {}", out.content);
    }
    assert_eq!(
        std::fs::read_to_string(&p).unwrap(),
        "fn soma() {}\nfn fim() {}\n"
    );
    let erase = edit_args("a.rs", "fn soma() {}\n", "");
    assert!(run(&tools::FsEdit, erase, &c).await.ok);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "fn fim() {}\n");
}

/// A JSON file sent as an object, or a text sent as its lines, is not an
/// empty file.
#[tokio::test]
async fn a_content_that_is_not_text_never_empties_a_file() {
    let (_d, h) = home();
    let c = ctx(&h);
    let p = h.join("package.json");
    std::fs::write(&p, "{\"name\": \"x\"}").unwrap();
    let doc = json!({"path": "r.docx", "content": "# Oi"});
    assert!(run(&tools::FsDocument, doc, &c).await.ok);
    let docx = h.join("Documents").join("r.docx");
    let before = std::fs::read(&docx).unwrap();
    for content in [
        json!({"name": "x", "dependencies": {}}),
        json!(["um", "dois"]),
        json!(null),
    ] {
        for (tool, path) in [
            (&tools::FsWrite as &dyn Tool, "package.json"),
            (&tools::FsDocument, "r.docx"),
        ] {
            let bad = json!({"path": path, "content": content});
            assert!(tool.intent(&bad, &c).is_err(), "{bad}");
            let out = tool.run(&bad, &c, &CancellationToken::new()).await;
            assert!(!out.ok, "{bad}: {}", out.content);
        }
    }
    for (tool, bad) in [
        (
            &tools::FsWrite as &dyn Tool,
            json!({"path": "package.json"}),
        ),
        (&tools::FsDocument, json!({"path": "r.docx"})),
        // Only a workbook is made of these.
        (
            &tools::FsDocument,
            json!({"path": "r.docx", "sheets": [{"rows": [["a"]]}]}),
        ),
    ] {
        assert!(tool.intent(&bad, &c).is_err(), "{bad}");
        let out = tool.run(&bad, &c, &CancellationToken::new()).await;
        assert!(!out.ok, "{bad}: {}", out.content);
    }
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "{\"name\": \"x\"}");
    assert_eq!(std::fs::read(&docx).unwrap(), before);
    // Asked for, an empty file is made.
    let empty = json!({"path": "vazio.txt", "content": ""});
    assert!(run(&tools::FsWrite, empty, &c).await.ok);
    assert_eq!(std::fs::read(h.join("vazio.txt")).unwrap(), b"");
}

#[tokio::test]
async fn an_edit_refuses_a_file_changed_since_it_was_read() {
    let (_d, h) = home();
    let c = ctx(&h);
    let p = h.join("a.txt");
    std::fs::write(&p, "valor = 1\nfim\n").unwrap();
    run(&tools::FsRead, json!({"path": "a.txt"}), &c).await;
    std::fs::write(&p, "valor = 1\noutra coisa\n").unwrap();
    let args = edit_args("a.txt", "valor = 1", "valor = 2");
    let out = run(&tools::FsEdit, args.clone(), &c).await;
    assert!(
        !out.ok && out.content.contains("mudou desde a leitura"),
        "{}",
        out.content
    );
    assert_eq!(
        std::fs::read_to_string(&p).unwrap(),
        "valor = 1\noutra coisa\n"
    );
    // The model was told: asked again, it is made on what is there now.
    assert!(run(&tools::FsEdit, args, &c).await.ok);
    assert_eq!(
        std::fs::read_to_string(&p).unwrap(),
        "valor = 2\noutra coisa\n"
    );
}

#[tokio::test]
async fn files_keep_their_encoding() {
    let (_d, h) = home();
    let c = ctx(&h);
    let p = h.join("ansi.ini");
    std::fs::write(&p, b"op\xE7\xE3o=a\r\n\x93x\x94=\xE9\r\n").unwrap();
    let out = run(
        &tools::FsEdit,
        edit_args("ansi.ini", "opção=a", "opção=não"),
        &c,
    )
    .await;
    assert!(out.ok, "{}", out.content);
    assert_eq!(
        std::fs::read(&p).unwrap(),
        b"op\xE7\xE3o=n\xE3o\r\n\x93x\x94=\xE9\r\n"
    );
    // A character Windows-1252 does not have: refused, nothing lost.
    let before = std::fs::read(&p).unwrap();
    let out = run(&tools::FsEdit, edit_args("ansi.ini", "não", "🙂"), &c).await;
    assert!(
        !out.ok && out.content.contains("Windows-1252"),
        "{}",
        out.content
    );
    assert_eq!(std::fs::read(&p).unwrap(), before);
    // Text added follows the file.
    let add = json!({"path": "ansi.ini", "content": "ção\r\n", "append": true});
    assert!(run(&tools::FsWrite, add, &c).await.ok);
    assert!(std::fs::read(&p)
        .unwrap()
        .ends_with(b"\xE9\r\n\xE7\xE3o\r\n"));
    // Replaced: UTF-8 from now on, and the card says it.
    let whole = json!({"path": "ansi.ini", "content": "ção"});
    let out = run(&tools::FsWrite, whole, &c).await;
    assert!(
        out.summary.contains("agora está em UTF-8"),
        "{}",
        out.summary
    );
}

#[tokio::test]
async fn a_replaced_binary_is_not_shown_as_an_empty_file() {
    let (_h, h) = home();
    let (_p, root) = home();
    let (_c, cp) = home();
    let c = project_ctx(&h, &root, &cp);
    std::fs::write(root.join("dados"), b"\0\x01\x02").unwrap();
    let args = json!({"path": "dados", "content": "texto\n"});
    let out = run(&tools::FsWrite, args, &c).await;
    assert!(out.ok && out.diff.is_none(), "{:?}", out.diff);
    assert!(out.summary.contains("binário"), "{}", out.summary);
    crate::project::restore(&cp).unwrap();
    assert_eq!(std::fs::read(root.join("dados")).unwrap(), b"\0\x01\x02");
}

/// The bytes of a file that cannot be replaced are still all there.
#[cfg(windows)]
#[tokio::test]
async fn a_file_open_elsewhere_keeps_its_content() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_d, h) = home();
    let c = ctx(&h);
    let p = h.join("a.txt");
    std::fs::write(&p, "original").unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&p)
        .unwrap();
    let out = run(
        &tools::FsWrite,
        json!({"path": "a.txt", "content": "novo"}),
        &c,
    )
    .await;
    assert!(
        !out.ok && out.content.contains("outro programa"),
        "{}",
        out.content
    );
    let out = run(&tools::FsEdit, edit_args("a.txt", "original", "novo"), &c).await;
    assert!(!out.ok, "{}", out.content);
    drop(held);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "original");
    assert_eq!(std::fs::read_dir(&h).unwrap().count(), 1);
}

/// The line a model gives is the one it read, whatever the edits before it
/// in the same call moved.
#[tokio::test]
async fn a_line_given_with_several_edits_is_the_one_in_the_file_read() {
    let (_d, h) = home();
    let c = ctx(&h);
    let p = h.join("a.txt");
    std::fs::write(&p, "a\nx\ny\na\nz\na\n").unwrap();
    let args = json!({"path": "a.txt", "edits": [
        {"old_text": "x\ny", "new_text": "x\n1\n2\n3\n4\n5\n6\ny"},
        {"old_text": "a", "new_text": "certo", "near_line": 4},
        {"old_text": "a", "new_text": "último", "near_line": 6},
    ]});
    let out = run(&tools::FsEdit, args, &c).await;
    assert!(out.ok, "{}", out.content);
    assert_eq!(
        std::fs::read_to_string(&p).unwrap(),
        "a\nx\n1\n2\n3\n4\n5\n6\ny\ncerto\nz\núltimo\n"
    );
}

/// A log with one broken character is still UTF-8 text: its accents are
/// read right, text is added to it as it is, and an edit that would lose
/// the broken part is refused.
#[tokio::test]
async fn utf8_with_a_broken_character_is_not_taken_for_another_encoding() {
    let (_d, h) = home();
    let c = ctx(&h);
    let p = h.join("a.log");
    let old = b"a\xC3\xA7\xC3\xA3o\nquebrado \xC3\nfim\n".to_vec();
    std::fs::write(&p, &old).unwrap();
    let out = run(&tools::FsRead, json!({"path": "a.log"}), &c).await;
    assert!(out.content.contains("ação"), "{}", out.content);
    let out = run(&tools::FsEdit, edit_args("a.log", "fim", "é"), &c).await;
    assert!(!out.ok, "{}", out.content);
    assert_eq!(std::fs::read(&p).unwrap(), old);
    let args = json!({"path": "a.log", "content": "é\n", "append": true});
    let out = run(&tools::FsWrite, args, &c).await;
    assert!(out.ok, "{}", out.content);
    assert_eq!(
        std::fs::read(&p).unwrap(),
        [&old[..], "é\n".as_bytes()].concat()
    );
}

/// What the card shows is what the edit does, indentation included.
#[tokio::test]
async fn the_card_shows_the_change_before_it_is_made() {
    let (_d, h) = home();
    let c = ctx(&h);
    let p = h.join("a.rs");
    std::fs::write(&p, "mod m {\n    fn f() {\n        1;\n    }\n}\n").unwrap();
    let args = edit_args("a.rs", "fn f() {\n    1;\n}", "fn f() {\n    2;\n}");
    let shown = tools::FsEdit.preview(&args, &c).unwrap();
    assert!(shown.contains("-        1;\n+        2;\n"), "{shown}");
    assert!(std::fs::read_to_string(&p).unwrap().contains("1;"));
    let new = json!({"path": "a.rs", "content": "mod m {}\n"});
    assert!(tools::FsWrite
        .preview(&new, &c)
        .unwrap()
        .contains("+mod m {}"));
    assert!(tools::FsEdit
        .preview(&edit_args("a.rs", "nada", "x"), &c)
        .is_none());
    // Changed while the card waited: what was approved is not what would
    // be made.
    std::fs::write(
        &p,
        "mod m {\n    fn f() {\n        1;\n    }\n    // nova\n}\n",
    )
    .unwrap();
    let out = run(&tools::FsEdit, args.clone(), &c).await;
    assert!(
        !out.ok && out.content.contains("mudou desde"),
        "{}",
        out.content
    );
    // Unchanged: the same lines are in the step's card.
    let shown = tools::FsEdit.preview(&args, &c).unwrap();
    let out = run(&tools::FsEdit, args, &c).await;
    assert_eq!(out.diff.unwrap(), shown);
}

// ------------------------------------------- history outside a project

/// A turn that keeps copies of files outside a project in `store`.
fn history_ctx(home: &Path, store: &Path) -> ToolContext {
    let mut c = ctx(home);
    c.files = crate::history::TurnFiles::new(Some(crate::history::FileHistory::new(
        store.to_path_buf(),
        "conversa",
        "resposta",
    )));
    c
}

#[tokio::test]
async fn undo_brings_back_files_outside_a_project() {
    let (_h, h) = home();
    let (_s, store) = home();
    let c = history_ctx(&h, &store);
    std::fs::write(h.join("ansi.txt"), b"ol\xE1").unwrap();
    std::fs::write(h.join("notas.txt"), "minhas notas").unwrap();
    for (tool, args) in [
        (
            &tools::FsWrite as &dyn Tool,
            json!({"path": "ansi.txt", "content": "olá"}),
        ),
        (&tools::FsEdit, edit_args("notas.txt", "minhas", "suas")),
        (
            &tools::FsWrite,
            json!({"path": "notas.txt", "content": "nada"}),
        ),
        (
            &tools::FsWrite,
            json!({"path": "novo.txt", "content": "novo"}),
        ),
    ] {
        let out = run(tool, args, &c).await;
        assert!(out.ok, "{}", out.content);
    }
    let dir = store.join("conversa").join("resposta");
    let r = crate::project::restore(&dir).unwrap();
    assert_eq!(r.files.len(), 3);
    assert_eq!(std::fs::read(h.join("ansi.txt")).unwrap(), b"ol\xE1");
    assert_eq!(
        std::fs::read_to_string(h.join("notas.txt")).unwrap(),
        "minhas notas"
    );
    assert!(!h.join("novo.txt").exists());
}

/// A change that was not made has nothing to undo: "Desfazer" must not take
/// the file back over what the person writes in it later.
#[tokio::test]
async fn a_failed_write_leaves_nothing_to_undo() {
    let (_h, h) = home();
    let (_s, store) = home();
    let project = h.join("projeto");
    std::fs::create_dir(&project).unwrap();
    let mut c = history_ctx(&h, &store);
    c.project = project_ctx(&h, &project, &store.join("projeto")).project;
    for (p, dir) in [
        (h.join("a.txt"), store.join("conversa").join("resposta")),
        (project.join("a.txt"), store.join("projeto")),
    ] {
        std::fs::write(&p, "um").unwrap();
        let args = json!({"path": s(&p), "content": "dois"});
        let normal = std::fs::metadata(&p).unwrap().permissions();
        let mut read_only = normal.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&p, read_only).unwrap();
        let out = run(&tools::FsWrite, args.clone(), &c).await;
        assert!(
            !out.ok && out.content.contains("somente leitura"),
            "{}",
            out.content
        );
        std::fs::set_permissions(&p, normal).unwrap();
        // Refused by the system, at the last moment.
        let e = c.save(&p, b"dois", || Err(crate::atomic::SaveError::Changed));
        assert!(e.is_err());
        let left = crate::project::saved_files(&dir).unwrap_or_default();
        assert!(left.is_empty(), "{left:?}");
        // The next one that works keeps the file as it is then.
        std::fs::write(&p, "da pessoa").unwrap();
        assert!(run(&tools::FsWrite, args, &c).await.ok);
        let e = c.save(&p, b"x", || Err(crate::atomic::SaveError::Changed));
        assert!(e.is_err());
        crate::project::restore(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "da pessoa");
    }
}

/// Undoing again after a stop midway does not need to write the files that
/// are already back.
#[test]
fn undo_leaves_a_file_that_is_already_back() {
    let (_h, h) = home();
    let p = h.join("a.txt");
    std::fs::write(&p, "um").unwrap();
    let dir = h.join("c");
    crate::project::Checkpoint::new(dir.clone())
        .save_before(&p)
        .unwrap();
    let normal = std::fs::metadata(&p).unwrap().permissions();
    let mut read_only = normal.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&p, read_only).unwrap();
    let r = crate::project::restore(&dir);
    std::fs::set_permissions(&p, normal).unwrap();
    assert_eq!(r.unwrap().files, [p]);
}

/// Replacing a file that is only in the cloud does not download it first.
#[cfg(windows)]
#[tokio::test]
async fn a_file_only_in_the_cloud_is_replaced_without_reading_it() {
    let (_h, h) = home();
    let (_s, store) = home();
    let c = history_ctx(&h, &store);
    let p = h.join("a.txt");
    std::fs::write(&p, b"ol\xE1").unwrap();
    mark_cloud_only(&p);
    let args = json!({"path": "a.txt", "content": "novo"});
    let out = run(&tools::FsWrite, args, &c).await;
    assert!(out.ok, "{}", out.content);
    assert!(out.summary.contains("só na nuvem"), "{}", out.summary);
    // Its encoding could only come from reading it.
    assert!(!out.summary.contains("1252"), "{}", out.summary);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "novo");
}

#[tokio::test]
async fn undo_never_takes_what_the_person_wrote_later() {
    let (_h, h) = home();
    let (_s, store) = home();
    let c = history_ctx(&h, &store);
    std::fs::write(h.join("a.txt"), "antes").unwrap();
    for f in ["a.txt", "novo.txt", "b.txt"] {
        let args = json!({"path": f, "content": "do agente"});
        assert!(run(&tools::FsWrite, args, &c).await.ok);
    }
    std::fs::write(h.join("a.txt"), "da pessoa").unwrap();
    std::fs::write(h.join("novo.txt"), "da pessoa também").unwrap();
    let dir = store.join("conversa").join("resposta");
    let r = crate::project::restore(&dir).unwrap();
    assert_eq!(r.files, [h.join("b.txt")]);
    assert_eq!(r.changed_later.len(), 2);
    assert_eq!(
        std::fs::read_to_string(h.join("a.txt")).unwrap(),
        "da pessoa"
    );
    assert!(h.join("novo.txt").exists() && !h.join("b.txt").exists());
}

/// Who shows or checks the work reads which file was saved from the step,
/// not from its text.
#[tokio::test]
async fn a_saved_file_comes_with_the_result() {
    use crate::history::fingerprint;
    use crate::Wrote;
    let (_d, h) = home();
    let c = ctx(&h);
    let write = |args: Value| {
        let c = &c;
        async move { run(&tools::FsWrite, args, c).await.file.unwrap() }
    };
    let f = write(json!({"path": "novo.txt", "content": "um", "append": true})).await;
    assert_eq!(f.how, Wrote::Whole, "a new file is all the agent's");
    assert!(f.path.is_file());
    assert_eq!(f.after, fingerprint(b"um"));
    std::fs::write(h.join("diario.txt"), "da pessoa").unwrap();
    let f = write(json!({"path": "diario.txt", "content": "\num", "append": true})).await;
    let before = fingerprint(b"da pessoa");
    assert_eq!(f.how, Wrote::Added { before });
    assert_eq!(f.after, fingerprint(b"da pessoa\num"));
    let f = write(json!({"path": "diario.txt", "content": "outro"})).await;
    assert_eq!(f.how, Wrote::Whole);
    let doc = json!({"path": "r.docx", "content": "# Oi"});
    let f = run(&tools::FsDocument, doc, &c).await.file.unwrap();
    assert_eq!(f.how, Wrote::Whole);
    assert_eq!(f.after, fingerprint(&std::fs::read(&f.path).unwrap()));
    // An edit says which version it changed.
    let more = json!({"path": "novo.txt", "edits": [{"old_text": "um", "new_text": "dois"}]});
    let f = run(&tools::FsEdit, more, &c).await.file.unwrap();
    let before = fingerprint(b"um");
    assert_eq!(f.how, Wrote::Edited { before });
    assert_eq!(f.after, fingerprint(b"dois"));
    assert_eq!(std::fs::read_to_string(h.join("novo.txt")).unwrap(), "dois");
}

/// Two conversations in one folder, taking turns on the same file: each
/// checkpoint tells when its answer last changed it.
#[tokio::test]
async fn every_change_to_a_project_file_is_timed() {
    let (_h, h) = home();
    let (_p, root) = home();
    let (_c, store) = home();
    let (one, two) = (store.join("um"), store.join("dois"));
    let a = project_ctx(&h, &root, &one);
    let b = project_ctx(&h, &root, &two);
    let of = |dir: &Path| crate::project::saved_files(dir).unwrap().remove(0);
    let write = |text: &str| json!({"path": "a.txt", "content": text});
    assert!(run(&tools::FsWrite, write("um"), &a).await.ok);
    assert!(run(&tools::FsWrite, write("dois"), &b).await.ok);
    assert!(of(&one).changed_at < of(&two).kept_at);
    // Not its first change to the file, and still told.
    assert!(run(&tools::FsWrite, write("três"), &a).await.ok);
    assert!(of(&one).changed_at > of(&two).kept_at);
    let gone = json!({"path": "a.txt"});
    assert!(run(&tools::FsDelete, gone, &b).await.ok);
    assert!(of(&two).changed_at > of(&one).changed_at);
    // In a project the content is not compared.
    assert!(of(&one).after.is_none() && of(&two).after.is_none());
}
