//! Curated catalog of MCP servers.
//!
//! The catalog ships inside the binary (`registry/mcp-servers.json`) with a
//! minisign signature (`mcp-servers.json.minisig`) made with the key whose
//! public half is [`CATALOG_PUBLIC_KEY`]. It is verified before use, so an
//! edited catalog (a different package, a newer unpinned version) is
//! refused. Every server has an exact version; Python servers also pin the
//! date of the newest dependency allowed (`excludeNewer`), so `uv` resolves
//! the same versions every time.

use crate::risk::ToolRisk;
use crate::{McpError, McpResult};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const BUNDLED_CATALOG: &str = include_str!("../../../registry/mcp-servers.json");
pub const BUNDLED_SIGNATURE: &str = include_str!("../../../registry/mcp-servers.json.minisig");

/// Minisign public key of the MCP catalog. The secret key never enters the
/// repository (see `docs/security.md`, "Catálogo MCP assinado").
pub const CATALOG_PUBLIC_KEY: &str = "RWQAKhy7nEuKBPnsoYdf8bE1UHHzof/IgFWZ48OEj4EEAHDV+2XkxO45";

pub const SUPPORTED_SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub schema: u32,
    pub version: u32,
    pub servers: Vec<CatalogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub publisher: String,
    pub homepage: String,
    pub launch: Launch,
    /// Values the person chooses when adding the server (a folder, a
    /// database file), inserted into the arguments as `{key}`.
    #[serde(default)]
    pub params: Vec<ParamSpec>,
    /// Tokens kept in the system vault.
    #[serde(default)]
    pub secrets: Vec<SecretSpec>,
    /// The server talks to a service on the internet: it only runs while
    /// BURO's internet is on.
    #[serde(default)]
    pub needs_internet: bool,
    /// Curated risk of each known tool (wins over the server's hints).
    #[serde(default)]
    pub tool_risk: BTreeMap<String, ToolRisk>,
    /// Words (pt-BR and English) that point a request at this server.
    #[serde(default)]
    pub keywords: Vec<String>,
}

/// How a server is started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Launch {
    /// npm package run with the portable `bun`.
    Npm {
        package: String,
        version: String,
        /// Key of the package's `bin` map (or the single `bin`).
        bin: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// PyPI package in a venv made by the portable `uv`, with a Python
    /// that `uv` downloads into BURO's folder.
    Pypi {
        package: String,
        version: String,
        bin: String,
        #[serde(default)]
        args: Vec<String>,
        python: String,
        /// RFC 3339 date: no dependency newer than this is installed.
        exclude_newer: String,
    },
    /// Remote server (streamable HTTP). Only with the internet on.
    Http { url: String },
    /// A program on this computer chosen by the person (manual servers
    /// only; the path comes from the system file dialog).
    Exe {
        path: String,
        #[serde(default)]
        args: Vec<String>,
    },
}

impl Launch {
    pub fn is_http(&self) -> bool {
        matches!(self, Launch::Http { .. })
    }

    /// Short description for the settings screen.
    pub fn describe(&self) -> String {
        match self {
            Launch::Npm {
                package, version, ..
            } => format!("{package}@{version} (npm, via bun)"),
            Launch::Pypi {
                package, version, ..
            } => format!("{package}=={version} (PyPI, via uv)"),
            Launch::Http { url } => url.clone(),
            Launch::Exe { path, .. } => path.clone(),
        }
    }

    pub fn validate(&self) -> McpResult<()> {
        let bad = |what: &str| Err(McpError::Invalid(what.to_string()));
        match self {
            Launch::Npm {
                package,
                version,
                bin,
                ..
            } => {
                if !valid_npm_name(package) {
                    return bad("nome de pacote npm inválido");
                }
                if !valid_version(version) {
                    return bad("informe a versão exata do pacote (ex.: 1.2.3)");
                }
                if !valid_bin(bin) {
                    return bad("nome do comando inválido");
                }
            }
            Launch::Pypi {
                package,
                version,
                bin,
                python,
                exclude_newer,
                ..
            } => {
                if !valid_pypi_name(package) {
                    return bad("nome de pacote PyPI inválido");
                }
                if !valid_version(version) {
                    return bad("informe a versão exata do pacote (ex.: 1.2.3)");
                }
                if !valid_bin(bin) {
                    return bad("nome do comando inválido");
                }
                if !python.chars().all(|c| c.is_ascii_digit() || c == '.') || python.is_empty() {
                    return bad("versão do Python inválida");
                }
                if !exclude_newer.is_empty()
                    && !exclude_newer
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-:+.".contains(c))
                {
                    return bad("data inválida");
                }
            }
            Launch::Http { url } => {
                if !allowed_url(url) || url.len() > 2000 || url.chars().any(|c| c.is_whitespace()) {
                    return bad("o endereço precisa começar com https://");
                }
            }
            Launch::Exe { path, .. } => {
                if path.is_empty() {
                    return bad("escolha o programa");
                }
            }
        }
        Ok(())
    }

    pub fn args(&self) -> &[String] {
        match self {
            Launch::Npm { args, .. } | Launch::Pypi { args, .. } | Launch::Exe { args, .. } => args,
            Launch::Http { .. } => &[],
        }
    }
}

fn valid_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 40
        && v.chars().next().is_some_and(|c| c.is_ascii_digit())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
}

fn valid_bin(b: &str) -> bool {
    !b.is_empty()
        && b.len() <= 80
        && b.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        && !b.starts_with('.')
}

pub fn valid_npm_name(n: &str) -> bool {
    let body = n.strip_prefix('@').unwrap_or(n);
    let parts: Vec<&str> = body.split('/').collect();
    let scoped = n.starts_with('@');
    if (scoped && parts.len() != 2) || (!scoped && parts.len() != 1) || n.len() > 214 {
        return false;
    }
    parts.iter().all(|p| {
        !p.is_empty()
            && !p.starts_with('.')
            && p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_.".contains(c))
    })
}

pub fn valid_pypi_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 100
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParamKind {
    /// A folder chosen in the system dialog.
    Folder,
    /// An existing file chosen in the system dialog.
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamSpec {
    pub key: String,
    pub label: String,
    pub kind: ParamKind,
    #[serde(default)]
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretSpec {
    pub key: String,
    pub label: String,
    /// Where the person creates the token.
    #[serde(default)]
    pub help_url: String,
    pub target: SecretTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SecretTarget {
    /// Environment variable of a stdio server.
    Env { name: String },
    /// `Authorization: Bearer …` of an HTTP server.
    Bearer,
}

impl SecretSpec {
    /// Whether the server may work without it. The label says so, which is
    /// what the person reads and what `servers.json` already keeps.
    pub fn is_optional(&self) -> bool {
        self.label.contains("opcional")
    }
}

/// `https://`, or plain HTTP to this computer. The host is compared whole:
/// `http://127.0.0.1.example.com` is another computer.
fn allowed_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| match u.scheme() {
        "https" => u.host_str().is_some(),
        "http" => matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")),
        _ => false,
    })
}

impl Catalog {
    /// The catalog bundled in this build, after checking its signature.
    pub fn bundled() -> McpResult<Catalog> {
        Self::verified(BUNDLED_CATALOG, BUNDLED_SIGNATURE, CATALOG_PUBLIC_KEY)
    }

    /// Parses `body` only if `signature` is a valid minisign signature of
    /// it by `public_key`.
    pub fn verified(body: &str, signature: &str, public_key: &str) -> McpResult<Catalog> {
        buro_model_registry::verify_signature(public_key, body.as_bytes(), signature)
            .map_err(|e| McpError::Catalog(format!("assinatura inválida ({e})")))?;
        let c: Catalog = serde_json::from_str(body)?;
        c.validate()?;
        Ok(c)
    }

    fn validate(&self) -> McpResult<()> {
        if self.schema > SUPPORTED_SCHEMA {
            return Err(McpError::Catalog(format!(
                "schema {} não suportado",
                self.schema
            )));
        }
        let mut ids = std::collections::HashSet::new();
        for s in &self.servers {
            if !crate::config::valid_id(&s.id) || !ids.insert(s.id.as_str()) {
                return Err(McpError::Catalog(format!(
                    "id inválido ou repetido: {}",
                    s.id
                )));
            }
            if matches!(s.launch, Launch::Exe { .. }) {
                return Err(McpError::Catalog(format!(
                    "{}: o catálogo não pode apontar para programas do PC",
                    s.id
                )));
            }
            s.launch
                .validate()
                .map_err(|e| McpError::Catalog(format!("{}: {e}", s.id)))?;
            for a in s.launch.args() {
                for key in placeholders(a) {
                    if !s.params.iter().any(|p| p.key == key) {
                        return Err(McpError::Catalog(format!(
                            "{}: parâmetro {{{key}}} sem definição",
                            s.id
                        )));
                    }
                }
            }
            if s.launch.is_http() && !s.needs_internet {
                return Err(McpError::Catalog(format!(
                    "{}: servidor HTTP precisa de internet",
                    s.id
                )));
            }
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&CatalogEntry> {
        self.servers.iter().find(|s| s.id == id)
    }
}

/// `{key}` placeholders in an argument.
pub fn placeholders(arg: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = arg;
    while let Some(i) = rest.find('{') {
        let after = &rest[i + 1..];
        let Some(j) = after.find('}') else { break };
        out.push(after[..j].to_string());
        rest = &after[j + 1..];
    }
    out
}

/// Replaces `{key}` with the chosen values. Missing values are an error.
pub fn fill_args(args: &[String], values: &BTreeMap<String, String>) -> McpResult<Vec<String>> {
    args.iter()
        .map(|a| {
            let mut s = a.clone();
            for key in placeholders(a) {
                let v = values
                    .get(&key)
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| McpError::Invalid(format!("falta escolher: {key}")))?;
                s = s.replace(&format!("{{{key}}}"), v);
            }
            Ok(s)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_catalog_is_signed_and_valid() {
        let c = Catalog::bundled().unwrap();
        assert!(c.servers.len() >= 3);
        for id in ["sqlite", "filesystem", "time", "github", "notion"] {
            assert!(c.get(id).is_some(), "{id}");
        }
        // Every stdio server is pinned to an exact version.
        for s in &c.servers {
            if let Launch::Pypi { exclude_newer, .. } = &s.launch {
                assert!(!exclude_newer.is_empty(), "{}", s.id);
            }
        }
    }

    #[test]
    fn edited_catalog_is_refused() {
        let tampered = BUNDLED_CATALOG.replace("2025.4.25", "2025.4.26");
        assert_ne!(tampered, BUNDLED_CATALOG);
        let err = Catalog::verified(&tampered, BUNDLED_SIGNATURE, CATALOG_PUBLIC_KEY);
        assert!(matches!(err, Err(McpError::Catalog(_))));
    }

    #[test]
    fn signed_with_another_key_is_refused() {
        let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let sig = minisign::sign(
            None,
            &kp.sk,
            std::io::Cursor::new(BUNDLED_CATALOG.as_bytes()),
            None,
            None,
        )
        .unwrap()
        .into_string();
        assert!(Catalog::verified(BUNDLED_CATALOG, &sig, CATALOG_PUBLIC_KEY).is_err());
        assert!(Catalog::verified(BUNDLED_CATALOG, &sig, &kp.pk.to_base64()).is_ok());
    }

    #[test]
    fn launch_validation() {
        let npm = |p: &str, v: &str| Launch::Npm {
            package: p.into(),
            version: v.into(),
            bin: "x".into(),
            args: vec![],
        };
        assert!(npm("@modelcontextprotocol/server-filesystem", "2.0.1")
            .validate()
            .is_ok());
        assert!(npm("pkg", "latest").validate().is_err());
        assert!(npm("pkg", "^1.0.0").validate().is_err());
        assert!(npm("../evil", "1.0.0").validate().is_err());
        assert!(npm("pkg; rm -rf", "1.0.0").validate().is_err());
        assert!(Launch::Http {
            url: "http://exemplo.com/mcp".into()
        }
        .validate()
        .is_err());
        assert!(Launch::Http {
            url: "https://exemplo.com/mcp".into()
        }
        .validate()
        .is_ok());
    }

    #[test]
    fn args_are_filled() {
        let mut v = BTreeMap::new();
        v.insert("database".to_string(), "C:/a b/x.db".to_string());
        assert_eq!(
            fill_args(&["--db-path".into(), "{database}".into()], &v).unwrap(),
            vec!["--db-path", "C:/a b/x.db"]
        );
        assert!(fill_args(&["{folder}".into()], &v).is_err());
    }
}
