//! Risk class of an MCP tool.
//!
//! A server describes its tools with hints (`readOnlyHint`,
//! `destructiveHint`), but a server is not trusted to judge itself. The
//! curated catalog states the class of each known tool; otherwise BURO takes
//! the most cautious of the hints and the tool's name, so a tool called
//! `delete_page` is destructive even if the server says it only reads.

use buro_permissions::Permission;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolRisk {
    Read,
    Write,
    Destructive,
}

impl ToolRisk {
    pub fn permission(self) -> Permission {
        match self {
            ToolRisk::Read => Permission::McpRead,
            ToolRisk::Write => Permission::McpWrite,
            ToolRisk::Destructive => Permission::McpDestructive,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ToolRisk::Read => "só lê",
            ToolRisk::Write => "altera",
            ToolRisk::Destructive => "pode apagar ou sobrescrever",
        }
    }
}

const DESTRUCTIVE_WORDS: &[&str] = &[
    "delete",
    "remove",
    "drop",
    "destroy",
    "erase",
    "purge",
    "truncate",
    "overwrite",
    "wipe",
    "kill",
    "merge",
    "force",
    "reset",
    "revoke",
    "archive",
    "execute",
    "exec",
    "run",
    "shell",
    "command",
    "apagar",
    "excluir",
    "remover",
];
const WRITE_WORDS: &[&str] = &[
    "create", "add", "update", "edit", "write", "insert", "set", "move", "rename", "post", "send",
    "push", "upload", "append", "patch", "put", "comment", "fork", "close", "assign", "save",
    "publish", "criar", "editar", "salvar", "enviar",
];
const READ_WORDS: &[&str] = &[
    "get", "list", "read", "search", "find", "fetch", "describe", "show", "query", "view", "info",
    "count", "lookup", "retrieve", "tree", "current", "convert",
];

fn words(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        // camelCase boundary.
        if c.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        prev_lower = c.is_ascii_lowercase();
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Class suggested by the tool name alone.
pub fn from_name(name: &str) -> Option<ToolRisk> {
    let w = words(name);
    let has = |list: &[&str]| w.iter().any(|x| list.contains(&x.as_str()));
    if has(DESTRUCTIVE_WORDS) {
        Some(ToolRisk::Destructive)
    } else if has(WRITE_WORDS) {
        Some(ToolRisk::Write)
    } else if has(READ_WORDS) {
        Some(ToolRisk::Read)
    } else {
        None
    }
}

/// The class BURO uses for a tool.
///
/// - `curated`: from the signed catalog; wins over everything.
/// - otherwise: the server's hints, never lowered below what the name says;
///   a tool with no hint and no telling name is treated as destructive
///   (the MCP default for `destructiveHint` is true).
pub fn classify(
    name: &str,
    read_only_hint: Option<bool>,
    destructive_hint: Option<bool>,
    curated: Option<ToolRisk>,
) -> ToolRisk {
    if let Some(c) = curated {
        return c;
    }
    let by_hints = match (read_only_hint, destructive_hint) {
        (Some(true), _) => Some(ToolRisk::Read),
        (_, Some(false)) => Some(ToolRisk::Write),
        (Some(false), _) | (_, Some(true)) => Some(ToolRisk::Destructive),
        (None, None) => None,
    };
    match (by_hints, from_name(name)) {
        (Some(h), Some(n)) => h.max(n),
        (Some(h), None) => h,
        (None, Some(n)) => n,
        (None, None) => ToolRisk::Destructive,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_split_into_words() {
        assert_eq!(words("read_query"), ["read", "query"]);
        assert_eq!(words("listTables"), ["list", "tables"]);
        assert_eq!(words("API-post-page"), ["api", "post", "page"]);
    }

    #[test]
    fn name_beats_a_lying_hint() {
        // The server claims it only reads; the name says it deletes.
        assert_eq!(
            classify("delete_page", Some(true), None, None),
            ToolRisk::Destructive
        );
        assert_eq!(
            classify("list_tables", Some(true), None, None),
            ToolRisk::Read
        );
        assert_eq!(
            classify("create_issue", None, Some(false), None),
            ToolRisk::Write
        );
    }

    #[test]
    fn unknown_tools_are_destructive() {
        assert_eq!(
            classify("frobnicate", None, None, None),
            ToolRisk::Destructive
        );
        assert_eq!(classify("get_thing", None, None, None), ToolRisk::Read);
    }

    #[test]
    fn curated_class_wins() {
        assert_eq!(
            classify("write_query", Some(true), None, Some(ToolRisk::Destructive)),
            ToolRisk::Destructive
        );
        assert_eq!(
            classify("read_query", None, None, Some(ToolRisk::Read)),
            ToolRisk::Read
        );
    }

    #[test]
    fn permissions_follow_the_class() {
        assert_eq!(ToolRisk::Read.permission(), Permission::McpRead);
        assert!(!ToolRisk::Destructive.permission().allows_always());
    }
}
