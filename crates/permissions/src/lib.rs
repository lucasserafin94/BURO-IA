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
    /// A terminal command that only reads (listing a folder, reading a
    /// file the agent may read, `git status`, versions…), recognised by a
    /// strict allowlist (`buro_agent::shell_read`). Same risk as reading
    /// files; still audited.
    #[serde(rename = "shell.read")]
    ShellRead,
    #[serde(rename = "browser.navigate")]
    BrowserNavigate,
    #[serde(rename = "browser.download")]
    BrowserDownload,
    /// Clicking and typing in pages (forms, buttons).
    #[serde(rename = "browser.input")]
    BrowserInput,
    #[serde(rename = "software.install")]
    SoftwareInstall,
    /// Opening an installed program (by name, from the Start menu, or a
    /// terminal command that launches one). Confirmed every time unless
    /// the mode is "Autorizar tudo".
    #[serde(rename = "app.launch")]
    AppLaunch,
    /// Typing or clicking in other programs' windows (simulated keys or
    /// mouse, bringing a window to the front). Asks every time, in every
    /// mode: whatever has focus would receive the input.
    #[serde(rename = "input.simulate")]
    InputSimulation,
    /// A terminal command whose real content cannot be read from its text
    /// (an encoded command, a script file, code assembled or evaluated at
    /// run time). Asks every time, in every mode: it could type into other
    /// windows or open programs without saying so.
    #[serde(rename = "shell.hidden")]
    HiddenCommand,
    /// Reading the text on the clipboard. Asks every time, in every mode:
    /// it may hold a password or a private message copied elsewhere.
    #[serde(rename = "clipboard.read")]
    ClipboardRead,
    /// Replacing the text on the clipboard.
    #[serde(rename = "clipboard.write")]
    ClipboardWrite,
    /// A picture of the screen or of a window. Asks every time, in every
    /// mode: whatever is open (a bank, a chat) ends up in the picture.
    #[serde(rename = "screen.capture")]
    ScreenCapture,
    /// The titles and programs of the open windows (titles can name a
    /// document, a chat or a site). A "yes" covers the conversation.
    #[serde(rename = "window.list")]
    WindowList,
    /// Searching and reading the person's other conversations with BURO. A
    /// "yes" covers the conversation.
    #[serde(rename = "chat.history.read")]
    ChatHistoryRead,
    /// Bringing a window to the front, minimizing, maximizing or restoring
    /// it: the level of opening a program.
    #[serde(rename = "window.control")]
    WindowControl,
    /// Closing another program's window. Asks every time, in every mode:
    /// unsaved work could be lost.
    #[serde(rename = "window.close")]
    WindowClose,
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
    /// An external (MCP) tool that only reads.
    #[serde(rename = "mcp.read")]
    McpRead,
    /// An external (MCP) tool that creates or changes something.
    #[serde(rename = "mcp.write")]
    McpWrite,
    /// An external (MCP) tool that deletes, overwrites or acts outside the
    /// computer in a way that cannot be undone.
    #[serde(rename = "mcp.destructive")]
    McpDestructive,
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
            FilesystemRead | ShellRead | NetworkLocal | McpRead | WindowList | ChatHistoryRead => {
                RiskLevel::ReadOnly
            }
            BrowserNavigate | NetworkInternet => RiskLevel::SafeAction,
            FilesystemWrite | BrowserDownload | BrowserInput | Microphone | Camera | McpWrite
            | ClipboardWrite => RiskLevel::Write,
            FilesystemDelete | ShellExecute | AppLaunch | McpDestructive | WindowControl => {
                RiskLevel::Destructive
            }
            SoftwareInstall | InputSimulation | HiddenCommand | Privileged | Payments
            | ClipboardRead | ScreenCapture | WindowClose => RiskLevel::Privileged,
        }
    }

    /// Blocked unless the user explicitly enables the category in settings.
    pub fn blocked_by_default(self) -> bool {
        matches!(self, Permission::Payments | Permission::Privileged)
    }

    /// A "yes" on the card covers the rest of the conversation even when
    /// the person answered "só desta vez": the action is asked once per
    /// conversation (listing the open windows, reading other conversations).
    pub fn approval_covers_conversation(self) -> bool {
        matches!(self, Permission::WindowList | Permission::ChatHistoryRead)
    }

    /// Whether an earlier grant stops covering it once a tool result tried
    /// to give orders: anything that acts or reaches the internet, and the
    /// open windows' titles (they name documents, chats and sites) and the
    /// other conversations.
    pub fn asks_again_after_injection(self) -> bool {
        self.risk() >= RiskLevel::SafeAction || self.approval_covers_conversation()
    }

    /// Whether an action with this permission can change something, so that
    /// what was read before it may no longer be true. A search on the web or
    /// opening a page reaches the internet, but leaves files and programs as
    /// they were; a click in a page does not.
    pub fn can_change_state(self) -> bool {
        use Permission::*;
        match self {
            FilesystemRead | ShellRead | NetworkLocal | NetworkInternet | BrowserNavigate
            | McpRead | WindowList | ChatHistoryRead | ClipboardRead | ScreenCapture | Camera
            | Microphone => false,
            FilesystemWrite | FilesystemDelete | ShellExecute | HiddenCommand | BrowserDownload
            | BrowserInput | SoftwareInstall | AppLaunch | InputSimulation | ClipboardWrite
            | WindowControl | WindowClose | Privileged | Payments | McpWrite | McpDestructive => {
                true
            }
        }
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
    /// Standing rules for one target (e.g. one MCP tool), set by the user
    /// in settings: `true` = allowed without asking, `false` = blocked.
    targets: HashMap<(Permission, String), bool>,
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
        let key = (p, req.target.clone());
        if self.targets.get(&key) == Some(&false) {
            return Decision::Deny;
        }
        if self.once.contains(&key) {
            return Decision::Allow;
        }
        // Destructive / privileged actions are confirmed every time, even
        // when the conversation previously approved one.
        if p.risk() >= RiskLevel::Destructive {
            return Decision::Ask;
        }
        if self.always.contains(&p) || self.targets.get(&key) == Some(&true) {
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

    /// Lets one target run without asking. Refused for anything that may
    /// not be "always allowed" (deleting, privileged…): those keep asking
    /// every time, so nothing destructive is ever released in bulk.
    pub fn allow_target(&mut self, p: Permission, target: &str) -> Result<(), GrantError> {
        if !p.allows_always() {
            return Err(GrantError::AlwaysNotAllowed(p));
        }
        self.targets.insert((p, target.to_string()), true);
        Ok(())
    }

    /// Blocks one target in every mode.
    pub fn block_target(&mut self, p: Permission, target: &str) {
        self.targets.insert((p, target.to_string()), false);
    }

    /// Drops the standing rules whose target starts with `prefix` (before
    /// the settings that own them are applied again).
    pub fn clear_targets(&mut self, prefix: &str) {
        self.targets.retain(|(_, t), _| !t.starts_with(prefix));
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

    #[test]
    fn reading_and_searching_change_nothing() {
        for p in [
            Permission::FilesystemRead,
            Permission::ShellRead,
            Permission::NetworkInternet,
            Permission::BrowserNavigate,
        ] {
            assert!(!p.can_change_state(), "{p:?}");
        }
        for p in [
            Permission::FilesystemWrite,
            Permission::ShellExecute,
            Permission::BrowserInput,
            Permission::McpWrite,
        ] {
            assert!(p.can_change_state(), "{p:?}");
        }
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
    fn target_rules() {
        let mut e = PermissionsEngine::new();
        let read = req(Permission::McpRead, "mcp:sqlite/read_query");
        assert_eq!(e.evaluate(&read), Decision::Ask);
        e.allow_target(Permission::McpRead, "mcp:sqlite/read_query")
            .unwrap();
        assert_eq!(e.evaluate(&read), Decision::Allow);
        // Another tool of the same kind still asks.
        assert_eq!(
            e.evaluate(&req(Permission::McpRead, "mcp:sqlite/list_tables")),
            Decision::Ask
        );
        // Destructive tools can never be released.
        assert_eq!(
            e.allow_target(Permission::McpDestructive, "mcp:sqlite/write_query"),
            Err(GrantError::AlwaysNotAllowed(Permission::McpDestructive))
        );
        e.block_target(Permission::McpWrite, "mcp:sqlite/create_table");
        let create = req(Permission::McpWrite, "mcp:sqlite/create_table");
        assert_eq!(e.evaluate(&create), Decision::Deny);
        // A user approval on the card does not override a blocked tool.
        e.grant(&create, GrantScope::Once).unwrap();
        assert_eq!(e.evaluate(&create), Decision::Deny);
        e.clear_targets("mcp:");
        assert_eq!(e.evaluate(&read), Decision::Ask);
        assert_eq!(e.evaluate(&create), Decision::Allow);
    }

    #[test]
    fn risk_levels() {
        assert_eq!(Permission::FilesystemRead.risk(), RiskLevel::ReadOnly);
        assert_eq!(Permission::FilesystemWrite.risk(), RiskLevel::Write);
        assert_eq!(Permission::FilesystemDelete.risk(), RiskLevel::Destructive);
        assert_eq!(Permission::SoftwareInstall.risk(), RiskLevel::Privileged);
        assert!(!Permission::ShellExecute.allows_always());
        // A read-only terminal command reads like `fs_read`.
        assert_eq!(Permission::ShellRead.risk(), RiskLevel::ReadOnly);
        assert!(Permission::ShellRead.allows_always());
        assert_eq!(Permission::McpRead.risk(), RiskLevel::ReadOnly);
        assert_eq!(Permission::McpWrite.risk(), RiskLevel::Write);
        assert_eq!(Permission::McpDestructive.risk(), RiskLevel::Destructive);
        assert!(!Permission::McpDestructive.allows_always());
        // Opening a program: "Autorizar tudo" (destructive) runs it,
        // "Autorizar edições" (write) still asks.
        assert_eq!(Permission::AppLaunch.risk(), RiskLevel::Destructive);
        assert!(!Permission::AppLaunch.allows_always());
        // Simulated keys or mouse: above every mode, asks every time.
        assert_eq!(Permission::InputSimulation.risk(), RiskLevel::Privileged);
        assert!(!Permission::InputSimulation.blocked_by_default());
        let mut e = PermissionsEngine::new();
        let r = req(Permission::InputSimulation, "SendKeys");
        e.grant(&r, GrantScope::Conversation).unwrap();
        e.consume(&r);
        assert_eq!(e.evaluate(&r), Decision::Ask);
        // A command that hides what it runs: the same, never blocked.
        assert_eq!(Permission::HiddenCommand.risk(), RiskLevel::Privileged);
        assert!(!Permission::HiddenCommand.blocked_by_default());
    }

    /// The computer tools (clipboard, screen, windows): reading the
    /// clipboard, capturing the screen and closing a window ask every time
    /// in every mode; writing the clipboard is an edit; moving windows is
    /// the level of opening a program; the window list is asked once.
    #[test]
    fn computer_tool_levels() {
        use Permission::*;
        for p in [ClipboardRead, ScreenCapture, WindowClose] {
            assert_eq!(p.risk(), RiskLevel::Privileged, "{p:?}");
            assert!(!p.blocked_by_default(), "{p:?}");
            assert!(!p.allows_always(), "{p:?}");
            // Above "Autorizar tudo" (Destructive): the card every time.
            assert!(p.risk() > RiskLevel::Destructive, "{p:?}");
            let mut e = PermissionsEngine::new();
            let r = req(p, "x");
            e.grant(&r, GrantScope::Conversation).unwrap();
            e.consume(&r);
            assert_eq!(e.evaluate(&r), Decision::Ask, "{p:?}");
        }
        assert_eq!(ClipboardWrite.risk(), RiskLevel::Write);
        assert_eq!(WindowControl.risk(), AppLaunch.risk());
        assert!(!WindowControl.allows_always());
        assert_eq!(WindowList.risk(), RiskLevel::ReadOnly);
        assert!(WindowList.approval_covers_conversation());
        assert_eq!(ChatHistoryRead.risk(), RiskLevel::ReadOnly);
        assert!(ChatHistoryRead.approval_covers_conversation());
        assert!(ChatHistoryRead.asks_again_after_injection());
        assert!(!ChatHistoryRead.can_change_state());
        assert!(!InputSimulation.approval_covers_conversation());
        assert!(!ScreenCapture.approval_covers_conversation());
        // A conversation grant of the list covers later calls.
        let mut e = PermissionsEngine::new();
        let r = req(WindowList, "janelas abertas");
        e.grant(&r, GrantScope::Conversation).unwrap();
        e.consume(&r);
        assert_eq!(e.evaluate(&r), Decision::Allow);
        // After an injection attempt that grant no longer covers the list;
        // plain reads (files) keep theirs.
        assert!(WindowList.asks_again_after_injection());
        assert!(ClipboardWrite.asks_again_after_injection());
        assert!(BrowserNavigate.asks_again_after_injection());
        assert!(!FilesystemRead.asks_again_after_injection());
        assert!(!McpRead.asks_again_after_injection());
        for (p, s) in [
            (ClipboardRead, "\"clipboard.read\""),
            (ClipboardWrite, "\"clipboard.write\""),
            (ScreenCapture, "\"screen.capture\""),
            (WindowList, "\"window.list\""),
            (ChatHistoryRead, "\"chat.history.read\""),
            (WindowControl, "\"window.control\""),
            (WindowClose, "\"window.close\""),
        ] {
            assert_eq!(serde_json::to_string(&p).unwrap(), s);
        }
    }
}
