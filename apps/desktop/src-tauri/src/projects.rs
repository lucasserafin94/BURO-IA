//! Code projects: a conversation tied to a folder (chosen in the native
//! dialog, never typed by the UI). The agent works inside it with relative
//! paths; every file an answer changes is kept first in that answer's
//! checkpoint (`<dados>/checkpoints/<conversa>/<mensagem>`), so
//! "Desfazer" puts the folder back as it was.

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use buro_agent::project::Project;
use serde::Serialize;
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
    /// Paths relative to the project folder.
    pub files: Vec<String>,
    pub undone: bool,
}

fn checkpoints_dir(state: &AppState, conversation_id: &str) -> PathBuf {
    state
        .paths
        .data_dir
        .join("checkpoints")
        .join(conversation_id)
}

/// Ids that are safe as one folder name (conversation and message ids).
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn folder_of(state: &AppState, conversation_id: &str) -> Option<PathBuf> {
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
/// not exist.
fn how_to_work(offers: impl Fn(&str) -> bool) -> String {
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
        s.push_str(" Para mudar um trecho, use fs_edit (old_text copiado exatamente do arquivo).");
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
    let mut s = format!(
        "\n\nProjeto de código: \"{name}\" (pasta {}). Trabalhe dentro dela com caminhos \
         relativos (ex.: src/main.rs).{}\nNa raiz: {}.",
        root.display(),
        how_to_work(|t| tools.get(t).is_some()),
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
    let Some(root) = folder_of(state, conversation_id) else {
        return Vec::new();
    };
    let dir = checkpoints_dir(state, conversation_id);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let project = Project::new(root, dir.clone());
    let mut out: Vec<(std::time::SystemTime, AnswerChanges)> = Vec::new();
    for e in rd.flatten() {
        let id = e.file_name().to_string_lossy().to_string();
        let Ok(text) = std::fs::read(e.path().join("checkpoint.json")) else {
            continue;
        };
        let Ok(saved) = serde_json::from_slice::<Vec<buro_agent::project::SavedFile>>(&text) else {
            continue;
        };
        let when = e
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        out.push((
            when,
            AnswerChanges {
                undone: e.path().join("undone").exists(),
                files: saved.iter().map(|s| project.relative(&s.path)).collect(),
                message_id: id,
            },
        ));
    }
    out.sort_by_key(|(w, _)| std::cmp::Reverse(*w));
    out.into_iter().map(|(_, c)| c).collect()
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
    let root = folder_of(&state, &conversation_id)
        .ok_or_else(|| CommandError::invalid("Esta conversa não tem um projeto aberto."))?;
    let dir = checkpoints_dir(&state, &conversation_id).join(&message_id);
    if dir.join("undone").exists() {
        return Err(CommandError::invalid("Essas mudanças já foram desfeitas."));
    }
    let restored = buro_agent::project::restore(&dir)
        .map_err(|e| CommandError::internal(format!("não foi possível desfazer: {e}")))?;
    std::fs::write(dir.join("undone"), b"").map_err(|e| CommandError::internal(e.to_string()))?;
    let project = Project::new(root, dir);
    let files: Vec<String> = restored.iter().map(|p| project.relative(p)).collect();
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
        let names: Vec<String> = all.infos().into_iter().map(|i| i.name).collect();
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
            let text = how_to_work(|t| offered.contains(&t));
            for n in named(&text) {
                assert!(offered.contains(&n.as_str()), "{n} is not offered: {text}");
            }
            for n in offered.iter().filter(|n| **n != "web_search") {
                assert!(text.contains(n), "{n} is offered: {text}");
            }
        }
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
