//! A tool of an MCP server as an agent tool. It goes through the same path
//! as BURO's own tools: the intent names the permission for its risk class
//! and the target `mcp:<server>/<tool>`, the PermissionsEngine and the
//! approval card decide, and the result reaches the model as untrusted data
//! (`ToolSource::Mcp`).

use crate::config::{ServerConfig, ToolPolicy};
use crate::host::{McpHost, CALL_TIMEOUT};
use crate::risk::{classify, ToolRisk};
use async_trait::async_trait;
use buro_agent::{Intent, InternetLevel, Tool, ToolContext, ToolOutput, ToolSource};
use buro_runtime::ToolSpec;
use rmcp::model::{CallToolResult, Tool as ToolDef};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const MAX_OUTPUT: usize = 12_000;
const MAX_DESCRIPTION: usize = 300;

pub struct McpTool {
    host: Arc<McpHost>,
    server_id: String,
    server_name: String,
    needs_internet: bool,
    /// Name on the server.
    remote: String,
    /// Name given to the model: `mcp_<server>_<tool>`.
    exposed: String,
    description: String,
    schema: Value,
    risk: ToolRisk,
    target: String,
}

/// Name for the model: ASCII, at most 64 characters, unique per server.
pub fn exposed_name(server_id: &str, tool: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect()
    };
    let mut name = format!("mcp_{}_{}", clean(server_id), clean(tool));
    name.truncate(64);
    name
}

/// Classifies the server's tools with the catalog's curated classes.
pub fn classify_tools(
    defs: &[ToolDef],
    curated: &BTreeMap<String, ToolRisk>,
) -> Vec<(String, ToolRisk, String)> {
    defs.iter()
        .map(|d| {
            let a = d.annotations.as_ref();
            let risk = classify(
                &d.name,
                a.and_then(|a| a.read_only_hint),
                a.and_then(|a| a.destructive_hint),
                curated.get(d.name.as_ref()).copied(),
            );
            let desc = d.description.as_deref().unwrap_or_default();
            (d.name.to_string(), risk, short(desc, MAX_DESCRIPTION))
        })
        .collect()
}

fn short(s: &str, max: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= max {
        s
    } else {
        let t: String = s.chars().take(max).collect();
        format!("{t}…")
    }
}

/// The agent tools of a connected server, without the ones the person
/// turned off.
pub fn tools_for(host: &Arc<McpHost>, cfg: &ServerConfig, defs: &[ToolDef]) -> Vec<McpTool> {
    defs.iter()
        .filter_map(|d| {
            let prefs = cfg.tools.get(d.name.as_ref())?;
            if prefs.policy == ToolPolicy::Off {
                return None;
            }
            let schema = Value::Object((*d.input_schema).clone());
            let description = d
                .description
                .as_deref()
                .map(|s| short(s, MAX_DESCRIPTION))
                .unwrap_or_else(|| d.name.to_string());
            Some(McpTool {
                host: host.clone(),
                server_id: cfg.id.clone(),
                server_name: cfg.name.clone(),
                needs_internet: cfg.needs_internet,
                remote: d.name.to_string(),
                exposed: exposed_name(&cfg.id, &d.name),
                description: format!("[{}] {description}", cfg.name),
                schema: sanitize_schema(schema),
                risk: prefs.risk,
                target: cfg.target(&d.name),
            })
        })
        .collect()
}

/// Keeps the schema a function-calling template can render: an object
/// with properties. Anything else becomes an empty object schema.
fn sanitize_schema(schema: Value) -> Value {
    match schema {
        Value::Object(mut m) => {
            m.insert("type".into(), Value::String("object".into()));
            if !m.get("properties").is_some_and(Value::is_object) {
                m.insert("properties".into(), Value::Object(Default::default()));
            }
            Value::Object(m)
        }
        _ => serde_json::json!({"type": "object", "properties": {}}),
    }
}

impl McpTool {
    pub fn risk(&self) -> ToolRisk {
        self.risk
    }

    /// Arguments in one line, for the approval card (so the person sees
    /// the exact query, path or text).
    fn args_line(args: &Value) -> String {
        match args {
            Value::Object(m) if m.is_empty() => String::new(),
            Value::Object(m) => m
                .iter()
                .map(|(k, v)| {
                    let v = match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    format!("{k}: {}", short(&v, 400))
                })
                .collect::<Vec<_>>()
                .join(" · "),
            other => short(&other.to_string(), 400),
        }
    }

    fn check_args(&self, args: &Value) -> Result<(), String> {
        let obj = match args {
            Value::Object(m) => m,
            Value::Null => return self.check_args(&Value::Object(Default::default())),
            _ => return Err("os argumentos devem ser um objeto JSON".into()),
        };
        if let Some(req) = self.schema.get("required").and_then(Value::as_array) {
            for r in req.iter().filter_map(Value::as_str) {
                if !obj.contains_key(r) {
                    return Err(format!("parâmetro obrigatório ausente: {r}"));
                }
            }
        }
        Ok(())
    }
}

#[async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.exposed
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.exposed.clone(),
            description: self.description.clone(),
            parameters: self.schema.clone(),
        }
    }

    fn source(&self) -> ToolSource {
        ToolSource::Mcp {
            server_id: self.server_id.clone(),
            server_name: self.server_name.clone(),
        }
    }

    fn group(&self) -> String {
        format!("mcp:{}", self.server_id)
    }

    fn intent(&self, args: &Value, ctx: &ToolContext) -> Result<Intent, String> {
        if self.needs_internet && ctx.internet == InternetLevel::Off {
            return Err(format!(
                "{} usa a internet, que está desligada nas configurações do BURO",
                self.server_name
            ));
        }
        self.check_args(args)?;
        let line = Self::args_line(args);
        Ok(Intent {
            permission: self.risk.permission(),
            target: self.target.clone(),
            summary: if line.is_empty() {
                format!(
                    "{}: {} ({})",
                    self.server_name,
                    self.remote,
                    self.risk.label()
                )
            } else {
                format!(
                    "{}: {} ({}) — {line}",
                    self.server_name,
                    self.remote,
                    self.risk.label()
                )
            },
        })
    }

    async fn run(&self, args: &Value, ctx: &ToolContext, cancel: &CancellationToken) -> ToolOutput {
        let args = if args.is_null() {
            Value::Object(Default::default())
        } else {
            args.clone()
        };
        match self
            .host
            .call(&self.server_id, &self.remote, &args, CALL_TIMEOUT, cancel)
            .await
        {
            Ok(res) => to_output(&self.server_name, &self.remote, &res, ctx),
            Err(e) => ToolOutput {
                ok: false,
                summary: format!("{}: {e}", self.server_name),
                content: format!("ERRO: {e}"),
                images: Vec::new(),
                diff: None,
                exit_code: None,
                evidence: false,
                file: None,
            },
        }
    }
}

/// Text for the model and images for the person.
fn to_output(server: &str, tool: &str, res: &CallToolResult, ctx: &ToolContext) -> ToolOutput {
    use base64::Engine;
    let mut parts = Vec::new();
    let mut images = Vec::new();
    for block in &res.content {
        let Ok(v) = serde_json::to_value(block) else {
            continue;
        };
        match v.get("type").and_then(Value::as_str) {
            Some("text") => parts.push(
                v.get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            ),
            Some("image") => {
                let ext = match v.get("mimeType").and_then(Value::as_str) {
                    Some("image/jpeg") => "jpg",
                    Some("image/webp") => "webp",
                    Some("image/gif") => "gif",
                    _ => "png",
                };
                let bytes = v
                    .get("data")
                    .and_then(Value::as_str)
                    .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok());
                if let Some(b) = bytes.filter(|b| b.len() <= 20 * 1024 * 1024) {
                    let path = ctx
                        .artifacts_dir
                        .join(format!("mcp-{}.{ext}", uuid::Uuid::new_v4()));
                    if std::fs::create_dir_all(&ctx.artifacts_dir).is_ok()
                        && std::fs::write(&path, b).is_ok()
                    {
                        images.push(path);
                        parts.push("[imagem]".into());
                    }
                }
            }
            Some("resource") => {
                let r = v.get("resource");
                let uri = r
                    .and_then(|r| r.get("uri"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                match r.and_then(|r| r.get("text")).and_then(Value::as_str) {
                    Some(t) => parts.push(format!("[{uri}]\n{t}")),
                    None => parts.push(format!("[arquivo {uri}]")),
                }
            }
            Some("resource_link") => parts.push(format!(
                "[link {}]",
                v.get("uri").and_then(Value::as_str).unwrap_or_default()
            )),
            _ => {}
        }
    }
    if parts.is_empty() {
        if let Some(s) = &res.structured_content {
            parts.push(s.to_string());
        }
    }
    let mut content = parts.join("\n");
    if content.chars().count() > MAX_OUTPUT {
        content = content.chars().take(MAX_OUTPUT).collect();
        content.push_str("\n[… resultado truncado]");
    }
    // Some servers report errors as plain text ("Database error: …")
    // without `isError`; the step must not look like a success.
    let failed = res.is_error == Some(true) || reads_as_error(&content);
    ToolOutput {
        ok: !failed,
        summary: if failed {
            format!("{server}: {tool} falhou")
        } else {
            format!("{server}: {tool}")
        },
        content: if failed {
            format!("ERRO: {content}")
        } else {
            content
        },
        images,
        diff: None,
        exit_code: None,
        evidence: false,
        file: None,
    }
}

/// Whether a result's first line is an error report.
fn reads_as_error(text: &str) -> bool {
    let first = text
        .trim_start()
        .lines()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    [
        "error",
        "erro:",
        "database error",
        "exception",
        "traceback",
        "failed to",
        "falha:",
    ]
    .iter()
    .any(|p| first.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_errors_are_failures() {
        assert!(reads_as_error("Database error: near \"(\": syntax error"));
        assert!(reads_as_error("  Error: no such table: customers"));
        assert!(!reads_as_error("[{'nome': 'Ana', 'cidade': 'São Paulo'}]"));
        assert!(!reads_as_error("The error rate is 2%"));
    }

    #[test]
    fn exposed_names_are_valid() {
        assert_eq!(
            exposed_name("sqlite", "read_query"),
            "mcp_sqlite_read_query"
        );
        assert_eq!(
            exposed_name("notion", "API-post-page"),
            "mcp_notion_API_post_page"
        );
        let long = exposed_name("servidor-longo", &"x".repeat(100));
        assert_eq!(long.len(), 64);
        assert!(buro_agent::tools::valid_tool_name(&long));
    }

    #[test]
    fn schemas_become_objects() {
        assert_eq!(
            sanitize_schema(Value::Null),
            serde_json::json!({"type":"object","properties":{}})
        );
        let s = sanitize_schema(serde_json::json!({"type":"object"}));
        assert!(s["properties"].is_object());
    }

    #[test]
    fn args_line_shows_the_query() {
        let l = McpTool::args_line(&serde_json::json!({"query": "DELETE FROM clientes"}));
        assert_eq!(l, "query: DELETE FROM clientes");
    }
}
