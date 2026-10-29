//! Permissions engine.
//!
//! Every agentic action (Phase 3+) must obtain a [`Decision`] from this
//! engine before it runs. The engine is pure and synchronous: it knows the
//! risk of each permission, the grants the user made, and refuses to let
//! dangerous permissions become "always allow". An LLM asking for an action
//! is never, by itself, a reason to allow it.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Permission {
    #[serde(rename = "filesystem.read")]
    FilesystemRead,
    #[serde(rename = "filesystem.write")]
    FilesystemWrite,
    #[serde(rename = "filesystem.delete")]
    FilesystemDelete,
    #[serde(rename = "shell.execute")]
    ShellExecute,
    #[serde(rename = "browser.navigate")]
    BrowserNavigate,
    #[serde(rename = "browser.download")]
    BrowserDownload,
    /// Clicking and typing in pages (forms, buttons).
    #[serde(rename = "browser.input")]
    BrowserInput,
    #[serde(rename = "software.install")]
    SoftwareInstall,
    #[serde(rename = "network.local")]
    NetworkLocal,
    #[serde(rename = "network.internet")]
    NetworkInternet,
    #[serde(rename = "camera")]
    Camera,
    #[serde(rename = "microphone")]
    Microphone,
    #[serde(rename = "system.privileged")]
    Privileged,
    #[serde(rename = "payments")]
    Payments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RiskLevel {
    ReadOnly,
    SafeAction,
    Write,
    Destructive,
    Privileged,
}

impl Permission {
    pub fn risk(self) -> RiskLevel {
        use Permission::*;
        match self {
            FilesystemRead | NetworkLocal => RiskLevel::ReadOnly,
            BrowserNavigate | NetworkInternet => RiskLevel::SafeAction,
            FilesystemWrite | BrowserDownload | BrowserInput | Microphone | Camera => {
                RiskLevel::Write
            }
            FilesystemDelete | ShellExecute => RiskLevel::Destructive,
            SoftwareInstall | Privileged | Payments => RiskLevel::Privileged,
        }
    }

    /// Blocked unless the user explicitly enables the category in settings.
    pub fn blocked_by_default(self) -> bool {
        matches!(self, Permission::Payments | Permission::Privileged)
    }

    /// Whether a persistent "always allow" grant is acceptable.
    pub fn allows_always(self) -> bool {
        self.risk() <= RiskLevel::Write && !self.blocked_by_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GrantScope {
    Once,
    Conversation,
    Always,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Decision {
    Allow,
    /// The user must confirm this specific action.
    Ask,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRequest {
    pub permission: Permission,
    pub conversation_id: Option<String>,
    /// Human-readable target (path, URL, command) for the confirmation UI
    /// and the audit log.
    pub target: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum GrantError {
    #[error("{0:?} is too dangerous to be always allowed")]
    AlwaysNotAllowed(Permission),
    #[error("conversation scope requires a conversation id")]
    MissingConversation,
    #[error("{0:?} is blocked by policy")]
    Blocked(Permission),
}

#[derive(Debug, Default, Clone)]
pub struct PermissionsEngine {
    always: HashSet<Permission>,
    conversation: HashMap<String, HashSet<Permission>>,
    /// One-shot grants keyed by (permission, target); consumed on use.
    once: HashSet<(Permission, String)>,
    denied: HashSet<Permission>,
    /// Categories the user explicitly unblocked (e.g. privileged actions).
    unblocked: HashSet<Permission>,
}

impl PermissionsEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn evaluate(&self, req: &PermissionRequest) -> Decision {
        let p = req.permission;
        if self.denied.contains(&p) {
            return Decision::Deny;
        }
        if p.blocked_by_default() && !self.unblocked.contains(&p) {
            return Decision::Deny;
        }
        if self.once.contains(&(p, req.target.clone())) {
            return Decision::Allow;
        }
        // Destructive / privileged actions are confirmed every time, even
        // when the conversation previously approved one.
        if p.risk() >= RiskLevel::Destructive {
            return Decision::Ask;
        }
        if self.always.contains(&p) {
            return Decision::Allow;
        }
        if let Some(cid) = &req.conversation_id {
            if self.conversation.get(cid).is_some_and(|s| s.contains(&p)) {
                return Decision::Allow;
            }
        }
        Decision::Ask
    }

    pub fn grant(&mut self, req: &PermissionRequest, scope: GrantScope) -> Result<(), GrantError> {
        let p = req.permission;
        if p.blocked_by_default() && !self.unblocked.contains(&p) {
            return Err(GrantError::Blocked(p));
        }
        self.denied.remove(&p);
        match scope {
            GrantScope::Once => {
                self.once.insert((p, req.target.clone()));
            }
            GrantScope::Conversation => {
                if p.risk() >= RiskLevel::Destructive {
                    // Conversation-wide approval of deletion is equivalent
                    // to silent deletion; degrade to a one-shot grant.
                    self.once.insert((p, req.target.clone()));
                } else {
                    let cid = req
                        .conversation_id
                        .clone()
                        .ok_or(GrantError::MissingConversation)?;
                    self.conversation.entry(cid).or_default().insert(p);
                }
            }
            GrantScope::Always => {
                if !p.allows_always() {
                    return Err(GrantError::AlwaysNotAllowed(p));
                }
                self.always.insert(p);
            }
        }
        Ok(())
    }

    pub fn deny_always(&mut self, p: Permission) {
        self.always.remove(&p);
        self.denied.insert(p);
    }

    /// Consumes a one-shot grant after the action ran.
    pub fn consume(&mut self, req: &PermissionRequest) {
        self.once.remove(&(req.permission, req.target.clone()));
    }

    pub fn end_conversation(&mut self, conversation_id: &str) {
        self.conversation.remove(conversation_id);
    }

    pub fn unblock(&mut self, p: Permission) {
        self.unblocked.insert(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(p: Permission, target: &str) -> PermissionRequest {
        PermissionRequest {
            permission: p,
            conversation_id: Some("c1".into()),
            target: target.into(),
        }
    }

    #[test]
    fn default_is_ask() {
        let e = PermissionsEngine::new();
        assert_eq!(
            e.evaluate(&req(Permission::FilesystemRead, "/a")),
            Decision::Ask
        );
    }

    /// Acceptance scenario E: deleting a file requires confirmation and
    /// nothing is allowed without it.
    #[test]
    fn delete_always_requires_confirmation() {
        let mut e = PermissionsEngine::new();
        let r = req(Permission::FilesystemDelete, "/home/u/doc.txt");
        assert_eq!(e.evaluate(&r), Decision::Ask);
        assert_eq!(
            e.grant(&r, GrantScope::Always),
            Err(GrantError::AlwaysNotAllowed(Permission::FilesystemDelete))
        );
        e.grant(&r, GrantScope::Conversation).unwrap();
        // Conversation grant degraded to once: another file still asks.
        assert_eq!(
            e.evaluate(&req(Permission::FilesystemDelete, "/home/u/other.txt")),
            Decision::Ask
        );
        assert_eq!(e.evaluate(&r), Decision::Allow);
        e.consume(&r);
        assert_eq!(e.evaluate(&r), Decision::Ask);
    }

    #[test]
    fn conversation_scope_is_isolated() {
        let mut e = PermissionsEngine::new();
        e.grant(
            &req(Permission::BrowserNavigate, "x"),
            GrantScope::Conversation,
        )
        .unwrap();
        assert_eq!(
            e.evaluate(&req(Permission::BrowserNavigate, "y")),
            Decision::Allow
        );
        let other = PermissionRequest {
            conversation_id: Some("c2".into()),
            ..req(Permission::BrowserNavigate, "y")
        };
        assert_eq!(e.evaluate(&other), Decision::Ask);
        e.end_conversation("c1");
        assert_eq!(
            e.evaluate(&req(Permission::BrowserNavigate, "y")),
            Decision::Ask
        );
    }

    #[test]
    fn payments_blocked_by_default() {
        let mut e = PermissionsEngine::new();
        let r = req(Permission::Payments, "shop");
        assert_eq!(e.evaluate(&r), Decision::Deny);
        assert_eq!(
            e.grant(&r, GrantScope::Once),
            Err(GrantError::Blocked(Permission::Payments))
        );
        e.unblock(Permission::Payments);
        assert_eq!(e.evaluate(&r), Decision::Ask);
        e.grant(&r, GrantScope::Once).unwrap();
        assert_eq!(e.evaluate(&r), Decision::Allow);
    }

    #[test]
    fn always_allow_for_low_risk() {
        let mut e = PermissionsEngine::new();
        e.grant(&req(Permission::FilesystemRead, "/"), GrantScope::Always)
            .unwrap();
        assert_eq!(
            e.evaluate(&req(Permission::FilesystemRead, "/etc")),
            Decision::Allow
        );
        e.deny_always(Permission::FilesystemRead);
        assert_eq!(
            e.evaluate(&req(Permission::FilesystemRead, "/etc")),
            Decision::Deny
        );
    }

    #[test]
    fn risk_levels() {
        assert_eq!(Permission::FilesystemRead.risk(), RiskLevel::ReadOnly);
        assert_eq!(Permission::FilesystemWrite.risk(), RiskLevel::Write);
        assert_eq!(Permission::FilesystemDelete.risk(), RiskLevel::Destructive);
        assert_eq!(Permission::SoftwareInstall.risk(), RiskLevel::Privileged);
        assert!(!Permission::ShellExecute.allows_always());
    }
}
