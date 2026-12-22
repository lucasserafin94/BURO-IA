//! "Usar com Claude Code, Codex e OpenCode": opens one of these coding
//! agents in a terminal, in a folder the person picks, already pointed at
//! BURO's local server and a local model (like `ollama launch`).
//!
//! Claude Code talks to `/v1/messages` (Anthropic, with tools), Codex to
//! `/v1/responses`, OpenCode to `/v1/chat/completions`. The server key goes
//! in the environment of the new terminal, never on its command line, and
//! nothing about the tool is written to the person's own config files
//! (OpenCode gets a config file inside BURO's data folder).

use crate::error::{CmdResult, CommandError};
use crate::state::AppState;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CodingTool {
    ClaudeCode,
    Codex,
    OpenCode,
}

impl CodingTool {
    const ALL: [Self; 3] = [Self::ClaudeCode, Self::Codex, Self::OpenCode];

    fn program(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
        }
    }

    /// How to install it (shown when it is missing).
    fn install(self) -> &'static str {
        match self {
            Self::ClaudeCode => "npm install -g @anthropic-ai/claude-code",
            Self::Codex => "npm install -g @openai/codex",
            Self::OpenCode => "npm install -g opencode-ai",
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodingToolView {
    pub tool: CodingTool,
    pub label: &'static str,
    pub installed: bool,
    pub install_command: &'static str,
}

/// `name` on the PATH, with Windows' program extensions.
fn find_program(name: &str, path: &str, exts: &[String]) -> Option<PathBuf> {
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for ext in exts {
            let p = dir.join(format!("{name}{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn program_path(tool: CodingTool) -> Option<PathBuf> {
    let path = std::env::var("PATH").unwrap_or_default();
    let exts: Vec<String> = if cfg!(windows) {
        // npm installs `.cmd` shims; `.exe` for native installs.
        vec![".exe".into(), ".cmd".into(), ".bat".into()]
    } else {
        vec![String::new()]
    };
    find_program(tool.program(), &path, &exts)
}

#[tauri::command]
pub fn list_coding_tools() -> Vec<CodingToolView> {
    CodingTool::ALL
        .into_iter()
        .map(|tool| CodingToolView {
            tool,
            label: tool.label(),
            installed: program_path(tool).is_some(),
            install_command: tool.install(),
        })
        .collect()
}

/// A model id as the server accepts it, safe to pass as an argument
/// (`gemma3-12b/q4_k_m` → `gemma3-12b:q4_k_m`: no slash for OpenCode's
/// `provider/model`).
fn model_arg(model: &str) -> Option<String> {
    let m = model
        .trim()
        .trim_start_matches("llamacpp:")
        .replace('/', ":");
    let ok = !m.is_empty()
        && m.len() <= 120
        && m.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'));
    ok.then_some(m)
}

/// How long the tools wait for a local model, in milliseconds (30 min).
/// Their own limits (5 to 10 min) are for cloud models: reading a long
/// conversation on this computer can take longer than that before the
/// first word, and each retry would start over.
const PATIENCE_MS: u32 = 1_800_000;

/// What the terminal runs: arguments and environment.
#[derive(Debug, PartialEq)]
struct Launch {
    args: Vec<String>,
    env: Vec<(String, String)>,
    /// Variables removed from the terminal (a cloud key would win over BURO).
    remove: Vec<&'static str>,
}

/// `opencode.json` pointing at BURO (OpenAI-compatible provider).
fn opencode_config(base: &str, model: &str, with_key: bool) -> serde_json::Value {
    let mut options = serde_json::json!({ "baseURL": format!("{base}/v1") });
    if with_key {
        options["apiKey"] = serde_json::json!("{env:BURO_API_KEY}");
    }
    // Its limits on the whole answer, the headers and each silence.
    for limit in ["timeout", "headerTimeout", "chunkTimeout"] {
        options[limit] = serde_json::json!(PATIENCE_MS);
    }
    serde_json::json!({
        "$schema": "https://opencode.ai/config.json",
        "provider": { "buro": {
            "npm": "@ai-sdk/openai-compatible",
            "name": "BURO (local)",
            "options": options,
            "models": { model: { "name": model } }
        }},
        "model": format!("buro/{model}")
    })
}

fn launch_plan(
    tool: CodingTool,
    base: &str,
    key: Option<&str>,
    model: &str,
    opencode_file: &Path,
) -> Launch {
    let mut env: Vec<(String, String)> = Vec::new();
    let mut args: Vec<String> = Vec::new();
    let mut remove = Vec::new();
    match tool {
        CodingTool::ClaudeCode => {
            env.push(("ANTHROPIC_BASE_URL".into(), base.to_string()));
            // Claude Code needs some token to skip its sign-in.
            env.push((
                "ANTHROPIC_AUTH_TOKEN".into(),
                key.unwrap_or("buro").to_string(),
            ));
            for var in [
                "ANTHROPIC_MODEL",
                "ANTHROPIC_DEFAULT_OPUS_MODEL",
                "ANTHROPIC_DEFAULT_SONNET_MODEL",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL",
                "ANTHROPIC_SMALL_FAST_MODEL",
                "CLAUDE_CODE_SUBAGENT_MODEL",
            ] {
                env.push((var.into(), model.to_string()));
            }
            // Silence in a stream, wait for headers and whole answers.
            env.push((
                "CLAUDE_STREAM_IDLE_TIMEOUT_MS".into(),
                PATIENCE_MS.to_string(),
            ));
            env.push(("API_TIMEOUT_MS".into(), PATIENCE_MS.to_string()));
            env.push(("API_FORCE_IDLE_TIMEOUT".into(), "0".into()));
            // Local-first: no telemetry, error reports or update checks.
            env.push((
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
                "1".into(),
            ));
            remove.push("ANTHROPIC_API_KEY");
        }
        CodingTool::Codex => {
            // Values that are not TOML are taken as plain text by Codex, so
            // no quotes are needed (and none get mangled by the shell).
            for c in [
                "model_provider=buro".to_string(),
                "model_providers.buro.name=BURO".to_string(),
                format!("model_providers.buro.base_url={base}/v1"),
                "model_providers.buro.wire_api=responses".to_string(),
                format!("model_providers.buro.stream_idle_timeout_ms={PATIENCE_MS}"),
            ] {
                args.push("-c".into());
                args.push(c);
            }
            if let Some(k) = key {
                args.push("-c".into());
                args.push("model_providers.buro.env_key=BURO_API_KEY".into());
                env.push(("BURO_API_KEY".into(), k.to_string()));
            }
            args.push("-m".into());
            args.push(model.to_string());
        }
        CodingTool::OpenCode => {
            env.push((
                "OPENCODE_CONFIG".into(),
                opencode_file.display().to_string(),
            ));
            if let Some(k) = key {
                env.push(("BURO_API_KEY".into(), k.to_string()));
            }
            args.push("-m".into());
            args.push(format!("buro/{model}"));
        }
    }
    Launch { args, env, remove }
}

/// Opens the tool in a new terminal window in `folder`.
#[cfg(windows)]
fn spawn_terminal(program: &Path, folder: &Path, plan: &Launch) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    let mut cmd = std::process::Command::new("cmd");
    // `/k`: the window stays after the tool exits, with its last messages.
    // `call` first, so a quoted program path (spaces) is not unquoted by
    // cmd's rule for a line that starts with a quote.
    cmd.arg("/k")
        .arg("call")
        .arg(program)
        .args(&plan.args)
        .current_dir(folder)
        .creation_flags(CREATE_NEW_CONSOLE);
    for (k, v) in &plan.env {
        cmd.env(k, v);
    }
    for k in &plan.remove {
        cmd.env_remove(k);
    }
    cmd.spawn().map(|_| ())
}

#[cfg(not(windows))]
fn spawn_terminal(_: &Path, _: &Path, _: &Launch) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "por enquanto só no Windows",
    ))
}

/// "Abrir": asks for the folder, then opens the tool there.
#[tauri::command]
pub async fn launch_coding_tool(
    app: AppHandle,
    state: State<'_, AppState>,
    tool: CodingTool,
    model: String,
) -> CmdResult<bool> {
    let Some(model) = model_arg(&model) else {
        return Err(CommandError::invalid("Escolha um modelo instalado."));
    };
    let Some(program) = program_path(tool) else {
        return Err(CommandError::invalid(format!(
            "O {} não está instalado. Instale com: {}",
            tool.label(),
            tool.install()
        )));
    };
    let Some((base, key)) = crate::api_server::connection(&state)? else {
        return Err(CommandError::invalid(
            "Ligue o servidor local primeiro (logo acima).",
        ));
    };
    let Some(folder) = crate::dialogs::pick_folder(&app).await? else {
        return Ok(false);
    };
    if buro_agent::paths::is_protected(&folder) {
        return Err(CommandError::invalid(
            "Essa pasta é do sistema ou do próprio BURO. Escolha a pasta do seu projeto.",
        ));
    }
    let opencode_file = state.paths.data_dir.join("opencode-buro.json");
    if tool == CodingTool::OpenCode {
        let cfg = opencode_config(&base, &model, key.is_some());
        let text = serde_json::to_string_pretty(&cfg)
            .map_err(|e| CommandError::internal(e.to_string()))?;
        std::fs::write(&opencode_file, text)?;
    }
    let plan = launch_plan(tool, &base, key.as_deref(), &model, &opencode_file);
    spawn_terminal(&program, &folder, &plan)
        .map_err(|e| CommandError::internal(format!("não foi possível abrir o terminal: {e}")))?;
    // The key is never in the audit.
    let _ = state.store()?.audit(
        "user",
        "coding_tool.launch",
        Some(tool.label()),
        "allowed",
        Some(&format!("{model} em {}", folder.display())),
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_ids_are_safe_arguments() {
        assert_eq!(
            model_arg("llamacpp:gemma3-12b/q4_k_m").as_deref(),
            Some("gemma3-12b:q4_k_m")
        );
        assert_eq!(
            model_arg("qwen3-coder-30b").as_deref(),
            Some("qwen3-coder-30b")
        );
        assert!(model_arg("a b").is_none());
        assert!(model_arg("x&calc").is_none());
        assert!(model_arg("").is_none());
    }

    #[test]
    fn each_tool_points_at_its_api_and_keeps_the_key_off_the_command_line() {
        let file = Path::new("C:/BURO/opencode-buro.json");
        let base = "http://127.0.0.1:11434";
        let c = launch_plan(
            CodingTool::ClaudeCode,
            base,
            Some("buro-k"),
            "qwen3:q4",
            file,
        );
        assert!(c.env.contains(&("ANTHROPIC_BASE_URL".into(), base.into())));
        assert!(c
            .env
            .contains(&("ANTHROPIC_AUTH_TOKEN".into(), "buro-k".into())));
        assert!(c
            .env
            .contains(&("ANTHROPIC_DEFAULT_HAIKU_MODEL".into(), "qwen3:q4".into())));
        assert_eq!(c.remove, ["ANTHROPIC_API_KEY"]);
        assert!(c.args.is_empty());

        let x = launch_plan(CodingTool::Codex, base, Some("buro-k"), "qwen3:q4", file);
        assert!(x
            .args
            .contains(&"model_providers.buro.base_url=http://127.0.0.1:11434/v1".to_string()));
        assert!(x
            .args
            .contains(&"model_providers.buro.wire_api=responses".to_string()));
        assert!(
            !x.args.iter().any(|a| a.contains("buro-k")),
            "the key is not an argument"
        );
        assert!(x.env.contains(&("BURO_API_KEY".into(), "buro-k".into())));
        assert_eq!(
            x.args[x.args.len() - 2..],
            ["-m".to_string(), "qwen3:q4".to_string()]
        );

        let o = launch_plan(CodingTool::OpenCode, base, None, "qwen3:q4", file);
        assert!(o
            .env
            .contains(&("OPENCODE_CONFIG".into(), file.display().to_string())));
        assert_eq!(o.args, ["-m", "buro/qwen3:q4"]);
        let cfg = opencode_config(base, "qwen3:q4", false);
        assert_eq!(
            cfg["provider"]["buro"]["options"]["baseURL"],
            "http://127.0.0.1:11434/v1"
        );
        assert!(cfg["provider"]["buro"]["options"].get("apiKey").is_none());
        assert_eq!(cfg["model"], "buro/qwen3:q4");
    }

    #[test]
    fn the_tools_wait_for_a_slow_local_model() {
        let file = Path::new("C:/BURO/opencode-buro.json");
        let base = "http://127.0.0.1:11434";
        let c = launch_plan(CodingTool::ClaudeCode, base, None, "qwen3:q4", file);
        for (name, value) in [
            ("CLAUDE_STREAM_IDLE_TIMEOUT_MS", "1800000"),
            ("API_TIMEOUT_MS", "1800000"),
            ("API_FORCE_IDLE_TIMEOUT", "0"),
        ] {
            assert!(c.env.contains(&(name.into(), value.into())), "{name}");
        }
        let x = launch_plan(CodingTool::Codex, base, None, "qwen3:q4", file);
        let limit = "model_providers.buro.stream_idle_timeout_ms=1800000";
        assert!(x.args.contains(&limit.to_string()));
        let o = opencode_config(base, "qwen3:q4", true);
        for limit in ["timeout", "headerTimeout", "chunkTimeout"] {
            assert_eq!(o["provider"]["buro"]["options"][limit], 1_800_000);
        }
    }

    #[test]
    fn programs_are_found_on_the_path_with_their_extension() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("codex.cmd"), "@echo off").unwrap();
        let path = std::env::join_paths([dir.path()]).unwrap();
        let exts = vec![".exe".to_string(), ".cmd".to_string()];
        assert_eq!(
            find_program("codex", &path.to_string_lossy(), &exts),
            Some(dir.path().join("codex.cmd"))
        );
        assert!(find_program("claude", &path.to_string_lossy(), &exts).is_none());
    }
}
