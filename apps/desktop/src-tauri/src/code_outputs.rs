//! Code in an answer and files the agent wrote become outputs ("Saídas"),
//! ready to open or save, like the files of ChatGPT or Claude.

use crate::state::AppState;
use buro_agent::{StepRecord, Wrote};

/// A block shorter than this is an example in the text, not a file.
const MIN_LINES: usize = 3;
const MIN_CHARS: usize = 80;
/// Blocks saved from one answer, at most.
const MAX_FILES: usize = 10;

/// File extension for a code fence language.
fn extension(lang: &str) -> &'static str {
    match lang.trim().to_ascii_lowercase().as_str() {
        "python" | "py" => "py",
        "javascript" | "js" | "node" => "js",
        "typescript" | "ts" => "ts",
        "tsx" => "tsx",
        "jsx" => "jsx",
        "html" => "html",
        "css" => "css",
        "json" => "json",
        "bash" | "sh" | "shell" | "zsh" => "sh",
        "powershell" | "ps1" | "pwsh" => "ps1",
        "bat" | "batch" | "cmd" => "bat",
        "c" => "c",
        "cpp" | "c++" => "cpp",
        "csharp" | "cs" | "c#" => "cs",
        "java" => "java",
        "kotlin" | "kt" => "kt",
        "go" => "go",
        "rust" | "rs" => "rs",
        "php" => "php",
        "ruby" | "rb" => "rb",
        "swift" => "swift",
        "sql" => "sql",
        "yaml" | "yml" => "yml",
        "toml" => "toml",
        "xml" => "xml",
        "markdown" | "md" => "md",
        "csv" => "csv",
        "dockerfile" => "dockerfile",
        _ => "txt",
    }
}

/// A file name written right before the block ("**app.py**", "`index.html`:").
fn name_hint(line: &str) -> Option<String> {
    line.split(|c: char| c.is_whitespace() || matches!(c, '`' | '*' | ':' | '"' | '\'' | '(' | ')'))
        .rev()
        .map(|w| w.trim_end_matches(['.', ',']))
        .find(|w| {
            let Some((stem, ext)) = w.rsplit_once('.') else {
                return false;
            };
            !stem.is_empty()
                && (1..=6).contains(&ext.len())
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
                && w.chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
        })
        .map(|w| w.rsplit('/').next().unwrap_or(w).to_string())
}

/// Code blocks worth a file, as (file name, content).
pub fn code_blocks(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut prev = "";
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some(lang) = line.trim_start().strip_prefix("```") else {
            if !line.trim().is_empty() {
                prev = line;
            }
            continue;
        };
        let mut body = Vec::new();
        for l in lines.by_ref() {
            if l.trim_start().starts_with("```") {
                break;
            }
            body.push(l);
        }
        let content = body.join("\n");
        if body.len() < MIN_LINES && content.chars().count() < MIN_CHARS {
            continue;
        }
        let n = out.len() + 1;
        let mut name = name_hint(prev).unwrap_or_else(|| format!("codigo-{n}.{}", extension(lang)));
        if out.iter().any(|(o, _)| *o == name) {
            name = format!("{n}-{name}");
        }
        out.push((name, content + "\n"));
        if out.len() == MAX_FILES {
            break;
        }
    }
    out
}

/// Saves the answer's code blocks as outputs of the conversation.
pub fn save_code(state: &AppState, conversation_id: &str, message_id: &str, answer: &str) -> usize {
    let blocks = code_blocks(answer);
    if blocks.is_empty() {
        return 0;
    }
    let dir = state
        .paths
        .data_dir
        .join("assets")
        .join(conversation_id)
        .join(message_id);
    if std::fs::create_dir_all(&dir).is_err() {
        return 0;
    }
    let Ok(store) = state.store() else {
        return 0;
    };
    blocks
        .into_iter()
        .filter(|(name, content)| {
            let path = dir.join(name);
            std::fs::write(&path, content).is_ok()
                && store
                    .add_asset(
                        conversation_id,
                        Some(message_id),
                        "code",
                        &path.display().to_string(),
                    )
                    .is_ok()
        })
        .count()
}

/// Files the agent created, replaced or added to that are still there. One it
/// only edited is the person's, not something the answer made.
pub fn written_files<'a>(steps: impl IntoIterator<Item = &'a StepRecord>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let saved = steps.into_iter().filter_map(|s| s.file.as_ref());
    for f in saved.filter(|f| !matches!(f.how, Wrote::Edited { .. })) {
        let path = f.path.display().to_string();
        if f.path.is_file() && !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// Registers the agent's files as outputs of the conversation.
pub fn save_written(state: &AppState, conversation_id: &str, message_id: &str, paths: &[String]) {
    let Ok(store) = state.store() else {
        return;
    };
    for p in paths {
        let _ = store.add_asset(conversation_id, Some(message_id), "file", p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn code_blocks_become_named_files() {
        let answer = "Aqui está:\n\n**app.py**\n```python\nimport os\n\ndef main():\n    print('oi')\n```\n\
                      E a página:\n```html\n<!doctype html>\n<html><body>Olá</body></html>\n<p>fim</p>\n```\n\
                      Rode com `python app.py`:\n```bash\npython app.py\n```\n";
        let files = code_blocks(answer);
        assert_eq!(
            files.len(),
            2,
            "the one-line command is not a file: {files:?}"
        );
        assert_eq!(files[0].0, "app.py");
        assert!(files[0].1.contains("def main"));
        assert_eq!(files[1].0, "codigo-2.html");
    }

    #[test]
    fn short_snippets_and_plain_text_are_not_files() {
        assert!(code_blocks("Use `ls` para listar.").is_empty());
        assert!(code_blocks("```\nx = 1\n```").is_empty());
        // An unclosed block (answer cut off) still counts.
        let cut = format!("```js\n{}", "console.log(1);\n".repeat(5));
        assert_eq!(code_blocks(&cut)[0].0, "codigo-1.js");
    }

    #[test]
    fn same_name_twice_gets_a_prefix() {
        let b = "```py\na = 1\nb = 2\nc = 3\n```\n";
        let files = code_blocks(&format!("main.py\n{b}main.py\n{b}"));
        assert_eq!(files[0].0, "main.py");
        assert_eq!(files[1].0, "2-main.py");
    }

    #[test]
    fn the_files_the_agent_saved_are_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let (a, x) = (dir.path().join("a.txt"), dir.path().join("vendas.xlsx"));
        std::fs::write(&a, "x").unwrap();
        std::fs::write(&x, "PK").unwrap();
        let wrote = |path: Option<&Path>, how: Wrote| StepRecord {
            step_id: "s".into(),
            tool: "fs_write".into(),
            // Written for people, and shorter inside a project.
            summary: "Salvou a.txt (o original era binário)".into(),
            ok: true,
            detail: String::new(),
            decision: "allowed".into(),
            images: Vec::new(),
            diff: None,
            exit_code: None,
            evidence: false,
            file: path.map(|p| buro_agent::FileWritten {
                path: p.to_path_buf(),
                how,
                after: String::new(),
            }),
            mark: None,
        };
        let step = |path: Option<&Path>| wrote(path, Wrote::Whole);
        let gone = dir.path().join("apagado.txt");
        let edited = dir.path().join("da-pessoa.txt");
        std::fs::write(&edited, "x").unwrap();
        let before = String::new();
        let steps = [
            wrote(Some(&edited), Wrote::Edited { before }),
            step(Some(&a)),
            step(None),
            step(Some(&gone)),
            step(Some(&x)),
            step(Some(&a)),
        ];
        assert_eq!(
            written_files(&steps),
            [a.display().to_string(), x.display().to_string()]
        );
    }
}
