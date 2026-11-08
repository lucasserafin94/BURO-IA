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
