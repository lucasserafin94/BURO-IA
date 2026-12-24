//! The person's MCP servers and their permissions, kept in
//! `<data>/mcp/servers.json`. Tokens are not here: they live in the system
//! vault, and this file only names which ones a server uses.

use crate::catalog::{fill_args, CatalogEntry, Launch, ParamSpec, SecretSpec};
use crate::risk::ToolRisk;
use crate::{McpError, McpResult};
use buro_permissions::PermissionsEngine;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolPolicy {
    /// Asks every time (unless the agent mode allows it). The default.
    #[default]
    Ask,
    /// Runs without asking. Only for tools that do not delete.
    Allow,
    /// Never offered to the model, blocked if called.
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolPrefs {
    #[serde(default)]
    pub policy: ToolPolicy,
    /// Class BURO uses (catalog, hints and name).
    pub risk: ToolRisk,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `None` for servers added by hand.
    #[serde(default)]
    pub catalog_id: Option<String>,
    pub launch: Launch,
    #[serde(default)]
    pub params: Vec<ParamSpec>,
    /// Chosen values for `params` (paths picked in the system dialog).
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    #[serde(default)]
    pub secrets: Vec<SecretSpec>,
    #[serde(default)]
    pub needs_internet: bool,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Tools that only read run without asking.
    #[serde(default)]
    pub allow_reads: bool,
    /// Last known tools, with the person's choice for each.
    #[serde(default)]
    pub tools: BTreeMap<String, ToolPrefs>,
}

fn yes() -> bool {
    true
}

/// Ids are used in tool names and folder names.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 24
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !id.starts_with('-')
}

impl ServerConfig {
    pub fn from_catalog(entry: &CatalogEntry, values: BTreeMap<String, String>) -> Self {
        Self {
            id: entry.id.clone(),
            name: entry.name.clone(),
            description: entry.description.clone(),
            catalog_id: Some(entry.id.clone()),
            launch: entry.launch.clone(),
            params: entry.params.clone(),
            values,
            secrets: entry.secrets.clone(),
            needs_internet: entry.needs_internet,
            keywords: entry.keywords.clone(),
            enabled: true,
            allow_reads: false,
            tools: BTreeMap::new(),
        }
    }

    pub fn validate(&self) -> McpResult<()> {
        if !valid_id(&self.id) {
            return Err(McpError::Invalid(
                "o identificador do servidor deve ter só letras minúsculas, números e hífen".into(),
            ));
        }
        if self.name.trim().is_empty() || self.name.len() > 60 {
            return Err(McpError::Invalid("dê um nome ao servidor".into()));
        }
        self.launch.validate()?;
        fill_args(self.launch.args(), &self.values)?;
        Ok(())
    }

    /// Whether the person may sign in to it by the browser: a remote server
    /// that does not require a token of its own.
    pub fn can_login(&self) -> bool {
        self.launch.is_http() && self.secrets.iter().all(SecretSpec::is_optional)
    }

    /// Prefix of the PermissionsEngine targets of this server's tools.
    pub fn target_prefix(&self) -> String {
        format!("mcp:{}/", self.id)
    }

    pub fn target(&self, tool: &str) -> String {
        format!("mcp:{}/{tool}", self.id)
    }

    /// Whether `tool` runs without asking, by the person's choices.
    pub fn allowed_without_asking(&self, tool: &str) -> bool {
        let Some(t) = self.tools.get(tool) else {
            return false;
        };
        match t.policy {
            ToolPolicy::Off => false,
            // Nothing that deletes is ever released, one by one or in bulk.
            _ if t.risk == ToolRisk::Destructive => false,
            ToolPolicy::Allow => true,
            ToolPolicy::Ask => self.allow_reads && t.risk == ToolRisk::Read,
        }
    }

    /// Records the tools the server offers now, keeping earlier choices.
    pub fn update_tools(&mut self, found: Vec<(String, ToolRisk, String)>) {
        let mut next = BTreeMap::new();
        for (name, risk, description) in found {
            let policy = self.tools.get(&name).map(|t| t.policy).unwrap_or_default();
            // A tool that became destructive loses an earlier "allow".
            let policy = if risk == ToolRisk::Destructive && policy == ToolPolicy::Allow {
                ToolPolicy::Ask
            } else {
                policy
            };
            next.insert(
                name,
                ToolPrefs {
                    policy,
                    risk,
                    description,
                },
            );
        }
        self.tools = next;
    }

    /// Sets one tool's policy. "Allow" is refused for destructive tools.
    pub fn set_policy(&mut self, tool: &str, policy: ToolPolicy) -> McpResult<()> {
        let t = self
            .tools
            .get_mut(tool)
            .ok_or_else(|| McpError::Invalid(format!("ferramenta desconhecida: {tool}")))?;
        if policy == ToolPolicy::Allow && t.risk == ToolRisk::Destructive {
            return Err(McpError::Invalid(
                "ferramentas que podem apagar ou sobrescrever pedem confirmação sempre".into(),
            ));
        }
        t.policy = policy;
        Ok(())
    }
}

/// Applies every server's choices to the PermissionsEngine: released tools
/// run without asking, turned-off tools and disabled servers are blocked.
pub fn apply_permissions(engine: &mut PermissionsEngine, servers: &[ServerConfig]) {
    engine.clear_targets("mcp:");
    for s in servers {
        for (name, t) in &s.tools {
            let p = t.risk.permission();
            let target = s.target(name);
            if !s.enabled || t.policy == ToolPolicy::Off {
                engine.block_target(p, &target);
            } else if s.allowed_without_asking(name) && engine.allow_target(p, &target).is_err() {
                tracing::warn!(%target, "refused to release a tool");
            }
        }
    }
}

/// Load/save of `servers.json`.
#[derive(Debug, Clone)]
pub struct McpStore {
    path: PathBuf,
}

impl McpStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn load(&self) -> McpResult<Vec<ServerConfig>> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => Ok(serde_json::from_str(&text)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, servers: &[ServerConfig]) -> McpResult<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(servers)?)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use buro_permissions::{Decision, Permission, PermissionRequest};

    fn server() -> ServerConfig {
        let c = crate::Catalog::bundled().unwrap();
        let mut values = BTreeMap::new();
        values.insert("database".into(), "C:/x.db".into());
        let mut s = ServerConfig::from_catalog(c.get("sqlite").unwrap(), values);
        s.update_tools(vec![
            ("read_query".into(), ToolRisk::Read, String::new()),
            ("create_table".into(), ToolRisk::Write, String::new()),
            ("write_query".into(), ToolRisk::Destructive, String::new()),
        ]);
        s
    }

    fn eval(e: &PermissionsEngine, p: Permission, target: &str) -> Decision {
        e.evaluate(&PermissionRequest {
            permission: p,
            conversation_id: Some("c".into()),
            target: target.into(),
        })
    }

    #[test]
    fn default_is_ask_and_reads_can_be_released_per_server() {
        let mut s = server();
        s.validate().unwrap();
        let mut e = PermissionsEngine::new();
        apply_permissions(&mut e, std::slice::from_ref(&s));
        assert_eq!(
            eval(&e, Permission::McpRead, "mcp:sqlite/read_query"),
            Decision::Ask
        );
        s.allow_reads = true;
        apply_permissions(&mut e, std::slice::from_ref(&s));
        assert_eq!(
            eval(&e, Permission::McpRead, "mcp:sqlite/read_query"),
            Decision::Allow
        );
        // Writes and deletes are not released by "allow reads".
        assert_eq!(
            eval(&e, Permission::McpWrite, "mcp:sqlite/create_table"),
            Decision::Ask
        );
        assert_eq!(
            eval(&e, Permission::McpDestructive, "mcp:sqlite/write_query"),
            Decision::Ask
        );
    }

    #[test]
    fn destructive_tools_cannot_be_released() {
        let mut s = server();
        assert!(s.set_policy("write_query", ToolPolicy::Allow).is_err());
        s.set_policy("create_table", ToolPolicy::Allow).unwrap();
        s.set_policy("write_query", ToolPolicy::Off).unwrap();
        let mut e = PermissionsEngine::new();
        apply_permissions(&mut e, std::slice::from_ref(&s));
        assert_eq!(
            eval(&e, Permission::McpWrite, "mcp:sqlite/create_table"),
            Decision::Allow
        );
        assert_eq!(
            eval(&e, Permission::McpDestructive, "mcp:sqlite/write_query"),
            Decision::Deny
        );
        // A tool that turns destructive later loses its "allow".
        s.update_tools(vec![(
            "create_table".into(),
            ToolRisk::Destructive,
            String::new(),
        )]);
        assert_eq!(s.tools["create_table"].policy, ToolPolicy::Ask);
    }

    #[test]
    fn disabled_server_is_blocked() {
        let mut s = server();
        s.allow_reads = true;
        s.enabled = false;
        let mut e = PermissionsEngine::new();
        apply_permissions(&mut e, std::slice::from_ref(&s));
        assert_eq!(
            eval(&e, Permission::McpRead, "mcp:sqlite/read_query"),
            Decision::Deny
        );
    }

    #[test]
    fn store_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = McpStore::new(dir.path().join("mcp").join("servers.json"));
        assert!(store.load().unwrap().is_empty());
        store.save(&[server()]).unwrap();
        assert_eq!(store.load().unwrap(), vec![server()]);
    }

    #[test]
    fn ids() {
        assert!(valid_id("sqlite"));
        assert!(valid_id("meu-servidor-2"));
        assert!(!valid_id("../x"));
        assert!(!valid_id("Upper"));
        assert!(!valid_id(""));
    }
}
