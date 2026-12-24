//! Code projects: a conversation tied to a folder (chosen in the native
//! dialog, never typed by the UI). The agent works inside it with relative
//! paths; every file an answer changes is kept first in that answer's
//! checkpoint (`<dados>/checkpoints/<conversa>/<mensagem>`), so
//! "Desfazer" puts the folder back as it was. Files outside a project are
//! kept too, with limits, in `<dados>/file-history/<conversa>/<mensagem>`.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_agent::history::{FileHistory, TurnFiles};
use buro_agent::project::{file_key, saved_files, Project, Restored, SavedFile};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, State};

/// Folder names never listed in the prompt's file overview.
const SKIP: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    "__pycache__",
    ".venv",
    "venv",
];
/// Instructions a project gives agents, read into the prompt (first found).
const AGENT_NOTES: &[&str] = &["AGENTS.md", "CLAUDE.md", ".cursorrules"];
const NOTES_CHARS: usize = 3000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectView {
    pub folder: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerChanges {
    pub message_id: String,
    /// Relative to the project folder, or whole paths outside it.
    pub files: Vec<String>,
    pub undone: bool,
    /// Files "Desfazer" left as they are: someone changed them after the
    /// answer.
    pub kept: Vec<String>,
}

const CHECKPOINTS: &str = "checkpoints";
const FILE_HISTORY: &str = "file-history";
/// Marks an answer already undone; it lists the files left as they are.
const UNDONE: &str = "undone";

fn checkpoints_dir(state: &AppState, conversation_id: &str) -> PathBuf {
    state.paths.data_dir.join(CHECKPOINTS).join(conversation_id)
}

/// Ids that are safe as one folder name (conversation and message ids).
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The project folder of a conversation, while it exists.
pub fn folder_of(state: &AppState, conversation_id: &str) -> Option<PathBuf> {
    let folder = state
        .store()
        .ok()?
        .project_folder(conversation_id)
        .ok()
        .flatten()?;
    let p = PathBuf::from(folder);
    p.is_dir().then_some(p)
}

/// The project of a turn, with the checkpoint of answer `message_id`.
pub fn for_turn(state: &AppState, conversation_id: &str, message_id: &str) -> Option<Arc<Project>> {
    if !safe_id(conversation_id) || !safe_id(message_id) {
        return None;
    }
    let root = folder_of(state, conversation_id)?;
    Some(Arc::new(Project::new(
        root,
        checkpoints_dir(state, conversation_id).join(message_id),
    )))
}

/// What answer `message_id` knows about files, with a copy of each one
/// outside a project before its first change.
pub fn turn_files(state: &AppState, conversation_id: &str, message_id: &str) -> TurnFiles {
    if !safe_id(conversation_id) || !safe_id(message_id) {
        return TurnFiles::default();
    }
    TurnFiles::new(Some(FileHistory::new(
        state.paths.data_dir.join(FILE_HISTORY),
        conversation_id,
        message_id,
    )))
}

/// Removes the copies older than their limit. They also leave when an answer
/// changes a file, which may not happen for months.
pub fn remove_expired_copies(data_dir: PathBuf) {
    std::thread::spawn(move || FileHistory::remove_expired(&data_dir.join(FILE_HISTORY)));
}

/// Removes the copies kept for a deleted conversation.
pub fn forget_conversation(data_dir: &Path, conversation_id: &str) {
    if !safe_id(conversation_id) {
        return;
    }
    for kind in [CHECKPOINTS, FILE_HISTORY] {
        let dir = data_dir.join(kind).join(conversation_id);
        if let Err(e) = std::fs::remove_dir_all(&dir) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(error = %e, "copies of a deleted conversation not removed");
            }
        }
    }
}

/// Whether the conversation works in a project folder.
pub fn is_project(state: &AppState, conversation_id: &str) -> bool {
    folder_of(state, conversation_id).is_some()
}

/// Top-level files and folders, for the prompt (folders first).
fn overview(root: &Path) -> String {
    let Ok(rd) = std::fs::read_dir(root) else {
        return String::new();
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if SKIP.contains(&name.as_str()) {
            continue;
        }
        if e.path().is_dir() {
            dirs.push(format!("{name}/"));
        } else {
            files.push(name);
        }
    }
    dirs.sort();
    files.sort();
    dirs.into_iter()
        .chain(files)
        .take(60)
        .collect::<Vec<_>>()
        .join(", ")
}

/// How to work in the project with the tools of this turn. A tool that is
/// not on offer is never named: the model would call it and be told it does
/// not exist. `checks`: the names of the project's own checks.
fn how_to_work(offers: impl Fn(&str) -> bool, checks: &[String]) -> String {
    let mut s = String::new();
    let find: Vec<&str> = ["fs_list", "fs_search", "fs_grep"]
        .into_iter()
        .filter(|t| offers(t))
        .collect();
    if !find.is_empty() {
        s.push_str(&format!(
            " Para achar arquivos e trechos, use {}.",
            find.join(", ")
        ));
    }
    if offers("fs_read") {
        s.push_str(" Antes de mudar um arquivo, leia com fs_read.");
    }
    if offers("fs_edit") {
        s.push_str(" Para mudar um trecho, use fs_edit (old_text copiado exatamente do arquivo, sem o número da linha).");
    }
    if offers("fs_write") {
        s.push_str(" Para criar um arquivo, use fs_write.");
    }
    if offers("fs_edit") || offers("fs_write") {
        s.push_str(
            " Cada mudança é guardada e a pessoa pode desfazer a resposta inteira. No fim, diga \
             em poucas linhas o que mudou e em quais arquivos.",
        );
    }
    if offers("project_check") {
        s.push_str(&if checks.is_empty() {
            " Para conferir os arquivos JSON e TOML que mudou, use project_check (não achei testes \
             nem outras verificações neste projeto)."
                .to_string()
        } else {
            format!(
                " Depois de mudar código, rode project_check e leia o resultado antes de dizer que \
                 funcionou. As verificações deste projeto são: {}.",
                checks.join(", ")
            )
        });
    }
    if offers("shell_run") {
        s.push_str(
            " Para compilar ou rodar testes, use shell_run (ele já começa na pasta do projeto) e \
             leia o resultado antes de dizer que funcionou.",
        );
    }
    s
}

/// What the model is told about the project (empty without one), with the
/// tools this turn offers.
pub fn prompt_section(
    state: &AppState,
    conversation_id: &str,
    tools: &buro_agent::ToolRegistry,
) -> String {
    let Some(root) = folder_of(state, conversation_id) else {
        return String::new();
    };
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let checks: Vec<String> = buro_agent::check::find(&root)
        .into_iter()
        .map(|c| c.name)
        .collect();
    let mut s = format!(
        "\n\nProjeto de código: \"{name}\" (pasta {}). Trabalhe dentro dela com caminhos \
         relativos (ex.: src/main.rs).{}\nNa raiz: {}.",
        root.display(),
        how_to_work(|t| tools.get(t).is_some(), &checks),
        overview(&root)
    );
    if let Some((file, text)) = AGENT_NOTES
        .iter()
        .find_map(|f| std::fs::read_to_string(root.join(f)).ok().map(|t| (f, t)))
    {
        let text: String = text.chars().take(NOTES_CHARS).collect();
        s.push_str(&format!(
            "\nInstruções do projeto ({file}), escritas por quem mantém o código:\n{text}"
        ));
    }
    s
}

/// The answers of a conversation that changed files, newest first.
pub fn changes(state: &AppState, conversation_id: &str) -> Vec<AnswerChanges> {
    if !safe_id(conversation_id) {
        return Vec::new();
    }
    let root = folder_of(state, conversation_id);
    changes_in(&state.paths.data_dir, conversation_id, root.as_deref())
}

/// A path as shown: relative inside the project, whole outside it.
fn shown(path: &Path, root: Option<&Path>) -> String {
    match root {
        Some(root) => Project::new(root.to_path_buf(), PathBuf::new()).relative(path),
        None => path.display().to_string(),
    }
}

/// The files "Desfazer" left as they were in an answer it undid. `None`: the
/// answer was not undone.
fn undo_mark(answer: &Path) -> Option<Vec<PathBuf>> {
    let mark = std::fs::read(answer.join(UNDONE)).ok()?;
    // Marked by an earlier version of the app: an empty file.
    Some(serde_json::from_slice(&mark).unwrap_or_default())
}

fn folders(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

/// When BURO last changed each file, by [`file_key`] (nanoseconds since
/// 1970): a file it wrote itself did not arrive in a watched folder.
pub(crate) fn written_by_buro(data_dir: &Path) -> HashMap<String, u64> {
    changed_by_others(data_dir, "")
}

/// When the answers of the other conversations last changed each file, by
/// [`file_key`]. Branches work in the folder of the conversation they came
/// from, at the same time as it. What was already undone does not count.
fn changed_by_others(data_dir: &Path, conversation_id: &str) -> HashMap<String, u64> {
    let mut out = HashMap::new();
    let conversations = [CHECKPOINTS, FILE_HISTORY]
        .into_iter()
        .flat_map(|kind| folders(&data_dir.join(kind)))
        .filter(|c| c.file_name().is_none_or(|n| n != conversation_id));
    for answer in conversations.flat_map(|c| folders(&c)) {
        let Ok(saved) = saved_files(&answer) else {
            continue;
        };
        let undone = undo_mark(&answer);
        for s in saved {
            if undone.as_ref().is_some_and(|kept| !kept.contains(&s.path)) {
                continue;
            }
            let last = out.entry(file_key(&s.path)).or_insert(0);
            *last = s.changed_at.max(*last);
        }
    }
    out
}

/// Without `root` (no project open), what was changed in a project is not
/// offered: it belongs to a folder the conversation no longer works in.
fn changes_in(data_dir: &Path, conversation_id: &str, root: Option<&Path>) -> Vec<AnswerChanges> {
    let mut out: Vec<(std::time::SystemTime, AnswerChanges)> = Vec::new();
    for kind in [CHECKPOINTS, FILE_HISTORY] {
        if kind == CHECKPOINTS && root.is_none() {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(data_dir.join(kind).join(conversation_id)) else {
            continue;
        };
        for e in rd.flatten() {
            let id = e.file_name().to_string_lossy().to_string();
            let Ok(saved) = saved_files(&e.path()) else {
                continue;
            };
            let when = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            let mark = undo_mark(&e.path());
            let undone = mark.is_some();
            let kept = mark.unwrap_or_default();
            let files = saved.iter().map(|s| shown(&s.path, root));
            let kept = kept.iter().map(|p| shown(p, root));
            // One answer may have changed files in and out of the project.
            if let Some((w, c)) = out.iter_mut().find(|(_, c)| c.message_id == id) {
                *w = (*w).max(when);
                c.files.extend(files);
                c.kept.extend(kept);
                c.undone &= undone;
            } else {
                out.push((
                    when,
                    AnswerChanges {
                        files: files.collect(),
                        kept: kept.collect(),
                        undone,
                        message_id: id,
                    },
                ));
            }
        }
    }
    out.sort_by_key(|(w, _)| std::cmp::Reverse(*w));
    out.into_iter().map(|(_, c)| c).collect()
}

/// Puts back what an answer changed, in the project (when one is open) and
/// outside it. Each part is marked when done, so trying again after a
/// failure only repeats what is missing. A file that an answer of another
/// conversation changed after this one kept its copy stays as it is: that
/// work is not in the copy, and nothing would bring it back.
fn undo_in(
    data_dir: &Path,
    conversation_id: &str,
    message_id: &str,
    with_project: bool,
) -> CmdResult<Restored> {
    let mut out = Restored::default();
    let mut found = false;
    let mut pending = false;
    let others = changed_by_others(data_dir, conversation_id);
    let taken = |s: &SavedFile| {
        others
            .get(&file_key(&s.path))
            .is_some_and(|last| *last >= s.kept_at)
    };
    for kind in [CHECKPOINTS, FILE_HISTORY] {
        let dir = data_dir.join(kind).join(conversation_id).join(message_id);
        if (kind == CHECKPOINTS && !with_project) || !dir.is_dir() {
            continue;
        }
        found = true;
        if dir.join(UNDONE).exists() {
            continue;
        }
        pending = true;
        let r = buro_agent::project::restore_except(&dir, &taken)
            .map_err(|e| CommandError::internal(format!("não foi possível desfazer: {e}")))?;
        // Nothing done: not marked, so it can be undone after the answer
        // that changed the same files later is.
        if out.files.is_empty() && r.files.is_empty() && !r.changed_later.is_empty() {
            let files: Vec<String> = r
                .changed_later
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            return Err(CommandError::invalid(format!(
                "Nada foi desfeito, porque isto mudou depois desta resposta: {}. Se foi outra \
                 resposta do BURO que mudou, nesta ou em outra conversa, desfaça essa primeiro.",
                files.join(", ")
            )));
        }
        let kept = serde_json::to_vec(&r.changed_later)
            .map_err(|e| CommandError::internal(e.to_string()))?;
        std::fs::write(dir.join(UNDONE), kept)
            .map_err(|e| CommandError::internal(e.to_string()))?;
        out.files.extend(r.files);
        out.changed_later.extend(r.changed_later);
    }
    if !found {
        return Err(CommandError::invalid(
            "Não há mais cópias dos arquivos desta resposta para desfazer.",
        ));
    }
    if !pending {
        return Err(CommandError::invalid("Essas mudanças já foram desfeitas."));
    }
    Ok(out)
}

fn view(folder: &Path) -> ProjectView {
    ProjectView {
        name: folder
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| folder.display().to_string()),
        folder: folder.display().to_string(),
    }
}

#[tauri::command]
pub fn get_project(
    state: State<'_, AppState>,
    conversation_id: String,
) -> CmdResult<Option<ProjectView>> {
    Ok(folder_of(&state, &conversation_id).map(|f| view(&f)))
}

/// "Abrir pasta como projeto": the folder comes from the native dialog.
#[tauri::command]
pub async fn choose_project(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
) -> CmdResult<Option<ProjectView>> {
    if !safe_id(&conversation_id) {
        return Err(CommandError::invalid("Conversa inválida."));
    }
    let Some(folder) = crate::dialogs::pick_folder(&app).await? else {
        return Ok(None);
    };
    if buro_agent::paths::is_protected(&folder) {
        return Err(CommandError::invalid(
            "Essa pasta é do sistema ou do próprio BURO e não pode virar um projeto.",
        ));
    }
    let store = state.store()?;
    store.get_conversation(&conversation_id)?;
    store.set_project_folder(&conversation_id, Some(&folder.display().to_string()))?;
    store.audit(
        "user",
        "project.open",
        Some(&conversation_id),
        "allowed",
        Some(&folder.display().to_string()),
    )?;
    Ok(Some(view(&folder)))
}

#[tauri::command]
pub fn close_project(state: State<'_, AppState>, conversation_id: String) -> CmdResult<()> {
    state.store()?.set_project_folder(&conversation_id, None)?;
    Ok(())
}

#[tauri::command]
pub fn list_project_changes(
    state: State<'_, AppState>,
    conversation_id: String,
) -> CmdResult<Vec<AnswerChanges>> {
    Ok(changes(&state, &conversation_id))
}

/// "Desfazer": puts back the files answer `message_id` changed.
#[tauri::command]
pub fn undo_project_changes(
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
) -> CmdResult<Vec<String>> {
    if !safe_id(&conversation_id) || !safe_id(&message_id) {
        return Err(CommandError::invalid("Resposta inválida."));
    }
    let root = folder_of(&state, &conversation_id);
    let restored = undo_in(
        &state.paths.data_dir,
        &conversation_id,
        &message_id,
        root.is_some(),
    )?;
    let files: Vec<String> = restored
        .files
        .iter()
        .map(|p| shown(p, root.as_deref()))
        .collect();
    state.store()?.audit(
        "user",
        "project.undo",
        Some(&conversation_id),
        "allowed",
        Some(&format!("{} arquivo(s)", files.len())),
    )?;
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_single_folder_names() {
        assert!(safe_id("0b9f6c1e-1d2a-4c3b-9e8f-123456789abc"));
        assert!(!safe_id("../x"));
        assert!(!safe_id(""));
        assert!(!safe_id("a/b"));
    }

    /// The prompt names a tool exactly when it is on offer.
    #[test]
    fn the_project_prompt_names_only_the_tools_on_offer() {
        let all = buro_agent::default_tools();
        let mut names: Vec<String> = all.infos().into_iter().map(|i| i.name).collect();
        names.push(buro_agent::check::PROJECT_CHECK.into());
        let named = |text: &str| -> Vec<String> {
            text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .filter(|w| names.iter().any(|n| n == w))
                .map(str::to_string)
                .collect()
        };
        for offered in [
            buro_capability_router::tools::CODE_TOOLS.to_vec(),
            vec!["fs_read", "fs_list"],
            vec!["fs_write", "shell_run"],
            vec!["web_search"],
            vec![],
        ] {
            for checks in [vec![], vec!["web: npm run lint".to_string()]] {
                let text = how_to_work(|t| offered.contains(&t), &checks);
                for n in named(&text) {
                    assert!(offered.contains(&n.as_str()), "{n} is not offered: {text}");
                }
                for n in offered.iter().filter(|n| **n != "web_search") {
                    assert!(text.contains(n), "{n} is offered: {text}");
                }
                let listed = offered.contains(&"project_check") && !checks.is_empty();
                assert_eq!(text.contains("npm run lint"), listed, "{text}");
            }
        }
    }

    const CONV: &str = "0b9f6c1e-1d2a-4c3b-9e8f-123456789abc";

    #[test]
    fn an_answer_is_undone_in_and_out_of_the_project() {
        use buro_agent::project::Checkpoint;
        let dir = tempfile::tempdir().unwrap();
        let (data, root) = (dir.path().join("dados"), dir.path().join("projeto"));
        std::fs::create_dir_all(&root).unwrap();
        let inside = root.join("a.txt");
        let outside = dir.path().join("nota.txt");
        let write = |kind: &str, m: &str, p: &Path, text: &str| {
            Checkpoint::new(data.join(kind).join(CONV).join(m))
                .save_before(p)
                .unwrap();
            std::fs::write(p, text).unwrap();
        };
        std::fs::write(&inside, "antes").unwrap();
        std::fs::write(&outside, "antes").unwrap();
        write(CHECKPOINTS, "m1", &inside, "depois");
        write(FILE_HISTORY, "m1", &outside, "depois");

        let c = changes_in(&data, CONV, Some(&root));
        assert_eq!(c.len(), 1);
        assert_eq!(
            c[0].files,
            ["a.txt".to_string(), outside.display().to_string()]
        );
        assert!(!c[0].undone && c[0].kept.is_empty());
        // Without the project, only what is outside it.
        let c = changes_in(&data, CONV, None);
        assert_eq!(c[0].files, [outside.display().to_string()]);

        let r = undo_in(&data, CONV, "m1", true).unwrap();
        assert_eq!(r.files.len(), 2);
        for p in [&inside, &outside] {
            assert_eq!(std::fs::read_to_string(p).unwrap(), "antes");
        }
        assert!(changes_in(&data, CONV, Some(&root))[0].undone);
        assert!(undo_in(&data, CONV, "m1", true).is_err());
        assert!(undo_in(&data, CONV, "outra", true).is_err());

        // The copies leave with the conversation, and only its own.
        write(FILE_HISTORY, "m2", &outside, "x");
        std::fs::create_dir_all(data.join(FILE_HISTORY).join("outra")).unwrap();
        forget_conversation(&data, "..");
        assert!(data.join(FILE_HISTORY).join(CONV).exists());
        forget_conversation(&data, CONV);
        assert!(!data.join(FILE_HISTORY).join(CONV).exists());
        assert!(!data.join(CHECKPOINTS).join(CONV).exists());
        assert!(data.join(FILE_HISTORY).join("outra").exists());
    }

    #[test]
    fn what_undo_leaves_alone_is_listed() {
        let dir = tempfile::tempdir().unwrap();
        let answer = dir.path().join(FILE_HISTORY).join(CONV).join("m1");
        std::fs::create_dir_all(&answer).unwrap();
        let p = dir.path().join("nota.txt");
        std::fs::write(&p, "da pessoa").unwrap();
        let done = dir.path().join("feito.txt");
        std::fs::write(&done, "do agente").unwrap();
        let saved = serde_json::json!([
            { "path": p, "backup": null, "after": "outra coisa" },
            { "path": done, "backup": null },
        ]);
        std::fs::write(answer.join("checkpoint.json"), saved.to_string()).unwrap();
        let r = undo_in(dir.path(), CONV, "m1", false).unwrap();
        assert_eq!(r.files, [done]);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "da pessoa");
        let c = changes_in(dir.path(), CONV, None);
        assert!(c[0].undone);
        assert_eq!(c[0].kept, [p.display().to_string()]);
        // Marked by an earlier version of the app: an empty file.
        std::fs::write(answer.join(UNDONE), b"").unwrap();
        assert!(changes_in(dir.path(), CONV, None)[0].undone);
    }

    /// Undoing the older of two answers that changed the same file does
    /// nothing, says so, and still works after the newer one is undone.
    #[test]
    fn an_older_answer_can_be_undone_after_the_newer_one() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("nota.txt");
        let print = |text: &str| {
            use sha2::Digest;
            sha2::Sha256::digest(text.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        for (m, before, after) in [("m1", "zero", "um"), ("m2", "um", "dois")] {
            let answer = dir.path().join(FILE_HISTORY).join(CONV).join(m);
            std::fs::create_dir_all(&answer).unwrap();
            let backup = answer.join("0.bak");
            std::fs::write(&backup, before).unwrap();
            let saved = serde_json::json!([
                { "path": p, "backup": backup, "after": print(after) },
            ]);
            std::fs::write(answer.join("checkpoint.json"), saved.to_string()).unwrap();
        }
        std::fs::write(&p, "dois").unwrap();
        let e = undo_in(dir.path(), CONV, "m1", false).unwrap_err();
        assert!(e.message.contains("nota.txt"), "{}", e.message);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "dois");
        assert!(changes_in(dir.path(), CONV, None).iter().all(|c| !c.undone));
        undo_in(dir.path(), CONV, "m2", false).unwrap();
        undo_in(dir.path(), CONV, "m1", false).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "zero");
    }

    /// Branches work in the same folder: undoing an answer of one never takes
    /// away what the other did later, and says which files stayed.
    #[test]
    fn undo_leaves_what_another_conversation_changed_later() {
        use buro_agent::project::Checkpoint;
        const BRANCH: &str = "7d1a3b52-90c4-4e0f-8a6d-abcdef012345";
        let dir = tempfile::tempdir().unwrap();
        let (data, root) = (dir.path().join("dados"), dir.path().join("projeto"));
        std::fs::create_dir_all(&root).unwrap();
        let file = |name: &str| root.join(name);
        let write = |conversation: &str, m: &str, name: &str, text: &str| {
            let answer = data.join(CHECKPOINTS).join(conversation).join(m);
            Checkpoint::new(answer).save_before(&file(name)).unwrap();
            std::fs::write(file(name), text).unwrap();
        };
        let text = |name: &str| std::fs::read_to_string(file(name)).unwrap();

        // The other one changed a file this one created.
        write(CONV, "m1", "a.txt", "um");
        write(CONV, "m1", "b.txt", "só desta conversa");
        write(BRANCH, "r1", "a.txt", "um\ndois");
        let r = undo_in(&data, CONV, "m1", true).unwrap();
        assert_eq!(r.changed_later, [file("a.txt")]);
        assert_eq!(r.files, [file("b.txt")]);
        assert_eq!(text("a.txt"), "um\ndois");
        assert!(!file("b.txt").exists());
        let changes = changes_in(&data, CONV, Some(&root));
        assert!(changes[0].undone);
        assert_eq!(changes[0].kept, ["a.txt"]);

        // Only that file: nothing is undone, until the other answer is.
        write(CONV, "m2", "c.txt", "um");
        write(BRANCH, "r2", "c.txt", "dois");
        let e = undo_in(&data, CONV, "m2", true).unwrap_err();
        assert!(e.message.contains("c.txt"), "{}", e.message);
        assert_eq!(text("c.txt"), "dois");
        undo_in(&data, BRANCH, "r2", true).unwrap();
        assert_eq!(text("c.txt"), "um");
        undo_in(&data, CONV, "m2", true).unwrap();
        assert!(!file("c.txt").exists());

        // Changed there before: the copy has that work.
        write(BRANCH, "r3", "d.txt", "dela");
        write(CONV, "m3", "d.txt", "desta");
        undo_in(&data, CONV, "m3", true).unwrap();
        assert_eq!(text("d.txt"), "dela");

        // In one conversation, the folder goes back to before the answer
        // whatever came after it.
        write(CONV, "m4", "e.txt", "um");
        write(CONV, "m5", "e.txt", "dois");
        undo_in(&data, CONV, "m4", true).unwrap();
        assert!(!file("e.txt").exists());
    }

    #[test]
    fn overview_skips_build_folders_and_lists_folders_first() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::create_dir(dir.path().join("node_modules")).unwrap();
        std::fs::write(dir.path().join("README.md"), "x").unwrap();
        assert_eq!(overview(dir.path()), "src/, README.md");
    }
}
