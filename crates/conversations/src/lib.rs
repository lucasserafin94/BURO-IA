//! Local persistence for BURO.
//!
//! A single SQLite file holds conversations, messages, execution metadata
//! (model, runtime, tokens, latency — shown only in the details view),
//! settings, hardware profiles and the audit log. Secrets never go here;
//! they belong in the OS credential store.

pub mod backup;
mod compaction;
mod export;
mod history;
mod migrations;
mod search;
mod versions;

pub use compaction::{Compaction, MAIN_MEMBER};
pub use export::{export_conversation, ExportFormat};
pub use history::{ForkFile, ForkFiles};
pub use search::{MessageHit, SearchHit, SnippetPart};
pub use versions::{ConversationVersions, RemovedFiles, TurnVersions};

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("database schema {0} is newer than this build supports")]
    FutureSchema(i64),
    #[error("invalid input: {0}")]
    Invalid(String),
    /// The file is not a sound database (see [`StoreError::is_damaged`]).
    #[error("the database file is damaged: {0}")]
    Damaged(String),
    /// Nothing was changed: the copy made before an update comes first.
    #[error("could not copy the database before updating it: {0}")]
    BackupFailed(Box<StoreError>),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
}

impl StoreError {
    /// The file itself is broken, so opening it again will not help: only a
    /// copy will. False for a full disk, a locked file or a newer schema.
    pub fn is_damaged(&self) -> bool {
        use rusqlite::ErrorCode;
        match self {
            StoreError::Damaged(_) => true,
            StoreError::BackupFailed(e) => e.is_damaged(),
            StoreError::Sqlite(e) => matches!(
                e.sqlite_error_code(),
                Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
            ),
            _ => false,
        }
    }
}

pub type StoreResult<T> = Result<T, StoreError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    System,
    /// BURO's own informational message (e.g. "capability not installed").
    Notice,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::System => "system",
            Role::Notice => "notice",
        }
    }
    fn parse(s: &str) -> Role {
        match s {
            "user" => Role::User,
            "assistant" => Role::Assistant,
            "system" => Role::System,
            _ => Role::Notice,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageStatus {
    Complete,
    Streaming,
    Error,
    Cancelled,
}

impl MessageStatus {
    fn as_str(self) -> &'static str {
        match self {
            MessageStatus::Complete => "complete",
            MessageStatus::Streaming => "streaming",
            MessageStatus::Error => "error",
            MessageStatus::Cancelled => "cancelled",
        }
    }
    fn parse(s: &str) -> MessageStatus {
        match s {
            "complete" => MessageStatus::Complete,
            "streaming" => MessageStatus::Streaming,
            "cancelled" => MessageStatus::Cancelled,
            _ => MessageStatus::Error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

/// One model of a conversation's team (Guru): `` in a message sends
/// the turn to it; `role` is `coordinator` or `member`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamMember {
    pub alias: String,
    pub model: String,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Execution {
    pub id: String,
    pub message_id: String,
    pub plan: serde_json::Value,
    pub model: Option<String>,
    pub runtime: Option<String>,
    pub locality: String,
    pub prompt_tokens: Option<i64>,
    pub completion_tokens: Option<i64>,
    pub latency_ms: Option<i64>,
    pub first_token_ms: Option<i64>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Estimated or charged cost in US dollars (cloud models only).
    #[serde(default)]
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub role: Role,
    pub content: String,
    pub status: MessageStatus,
    pub created_at: DateTime<Utc>,
    pub execution: Option<Execution>,
    /// Structured payload for non-text messages (generated image, install
    /// card, …). `None` for plain text.
    #[serde(default)]
    pub meta: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PendingStatus {
    Waiting,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl PendingStatus {
    fn as_str(self) -> &'static str {
        match self {
            PendingStatus::Waiting => "waiting",
            PendingStatus::Running => "running",
            PendingStatus::Done => "done",
            PendingStatus::Failed => "failed",
            PendingStatus::Cancelled => "cancelled",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "waiting" => PendingStatus::Waiting,
            "running" => PendingStatus::Running,
            "done" => PendingStatus::Done,
            "cancelled" => PendingStatus::Cancelled,
            _ => PendingStatus::Failed,
        }
    }
}

/// A request that could not run because a capability was missing. It is
/// resumed automatically once the capability is installed.
/// A fact the user asked BURO to remember across conversations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    pub id: String,
    pub content: String,
    pub source_conversation_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// A scheduled task or reminder. `schedule` is the JSON of
/// `buro_tasks::Schedule`; this crate does not interpret it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub title: String,
    pub body: String,
    /// `reminder` or `prompt`.
    pub kind: String,
    pub schedule: serde_json::Value,
    pub next_run: Option<DateTime<Utc>>,
    pub enabled: bool,
    pub conversation_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_run: Option<DateTime<Utc>>,
    pub last_status: Option<String>,
    pub run_count: i64,
}

/// `last_status` of a task: booked, waiting for its turn. Nothing was done
/// yet, so it can safely start over after a restart.
pub const TASK_QUEUED: &str = "na fila";
/// The work started and may already have changed something.
pub const TASK_RUNNING: &str = "executando";
/// BURO closed during the run. Never repeated on its own.
pub const TASK_INTERRUPTED: &str = "interrompida";
/// Paused or deleted by the person during the run.
pub const TASK_CANCELLED: &str = "cancelada";

/// Setting with the lowest number of a new event; see
/// [`Store::start_events_at`].
const FIRST_EVENT_KEY: &str = "events.first";

/// Setting: [`Store::index_messages`] was done.
const INDEXED_KEY: &str = "search.indexed";

/// Audit rows stay in the database this long; see [`Store::archive_audit`].
pub const AUDIT_KEPT_DAYS: i64 = 180;

/// Longest memory kept, in characters.
pub const MEMORY_MAX_CHARS: usize = 500;

/// Text that carries no fact: no letters at all, or mostly one repeated
/// character ("xxxx…", "abababab", "!!!!!!"). Such a "memory" once reached
/// every prompt as 600 "x".
pub fn is_degenerate_memory(content: &str) -> bool {
    let chars: Vec<char> = content
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if chars.is_empty() || !chars.iter().any(|c| c.is_alphabetic()) {
        return true;
    }
    let mut counts: std::collections::HashMap<char, usize> = std::collections::HashMap::new();
    for c in &chars {
        *counts.entry(*c).or_default() += 1;
    }
    let most = counts.values().copied().max().unwrap_or(0);
    let mut run = 1;
    let mut longest = 1;
    for w in chars.windows(2) {
        run = if w[0] == w[1] { run + 1 } else { 1 };
        longest = longest.max(run);
    }
    if (chars.len() >= 8 && (most * 2 > chars.len() || counts.len() <= 2)) || longest >= 12 {
        return true;
    }
    // "abcabcabc…", "testetesteteste…": a short piece repeated at least 4 times.
    if chars.len() >= 16 {
        let periodic = (1..=(chars.len() / 4).min(20))
            .any(|p| (p..chars.len()).all(|i| chars[i] == chars[i - p]));
        if periodic {
            return true;
        }
    }
    // "teste teste teste …", "ok ok sim ok ok sim …": a few words over and over.
    let words: Vec<String> = content
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect();
    let distinct: std::collections::HashSet<&String> = words.iter().collect();
    words.len() >= 8 && distinct.len() * 4 <= words.len()
}

/// Why `content` cannot be stored as a memory, in Portuguese for the user;
/// `None` when it can.
pub fn memory_problem(content: &str) -> Option<String> {
    let content = content.trim();
    if content.is_empty() {
        return Some("Escreva o que o BURO deve lembrar.".into());
    }
    if content.chars().count() > MEMORY_MAX_CHARS {
        return Some(format!(
            "Uma memória tem até {MEMORY_MAX_CHARS} caracteres: guarde um fato curto."
        ));
    }
    if is_degenerate_memory(content) {
        return Some(
            "Isso não parece um fato para lembrar. Escreva uma frase com palavras, por exemplo \
             \"meu nome é Ana\"."
                .into(),
        );
    }
    None
}
/// Most memories kept; the oldest are dropped first.
pub const MEMORY_MAX_ITEMS: usize = 200;
/// Events kept per conversation (older ones are covered by `GetMessages`).
pub const EVENTS_KEPT: i64 = 5000;

/// What one cloud answer used and cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudUsage {
    pub conversation_id: String,
    pub message_id: Option<String>,
    pub model: String,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cost_usd: f64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingExecution {
    pub id: String,
    pub conversation_id: String,
    pub user_message_id: String,
    pub notice_message_id: Option<String>,
    pub capability: String,
    pub text: String,
    pub status: PendingStatus,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub actor: String,
    pub action: String,
    pub target: Option<String>,
    pub decision: String,
    pub details: Option<String>,
}

/// A file produced by BURO and tracked so the UI can list and open it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub id: String,
    pub conversation_id: String,
    pub message_id: Option<String>,
    /// e.g. `export.markdown`, later `image`, `audio`.
    pub kind: String,
    pub path: String,
    pub created_at: DateTime<Utc>,
}

pub struct Store {
    conn: Connection,
}

/// Read with [`Store::row_message`].
const SELECT_MESSAGES: &str =
    "SELECT m.id, m.conversation_id, m.role, m.content, m.status, m.created_at,
            e.id, e.plan, e.model, e.runtime, e.locality, e.prompt_tokens, e.completion_tokens,
            e.latency_ms, e.first_token_ms, e.error, e.created_at, m.meta, e.cost_usd
     FROM messages m LEFT JOIN executions e ON e.message_id = m.id";

/// The schema this build writes.
const LATEST_SCHEMA: i64 = migrations::MIGRATIONS.len() as i64;
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

fn schema_version(conn: &Connection) -> StoreResult<i64> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

fn ts(s: String) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

impl Store {
    /// Opens (or creates) the database. A file from an older version is
    /// copied to [`backup::dir`] before it is updated; one from a newer
    /// version is refused without being written to.
    pub fn open(path: &Path) -> StoreResult<Self> {
        Self::open_file(path, false)
    }

    /// [`Store::open`] for a damaged file the person chose to open anyway.
    /// No copy of it can pass the check, so before a schema update the file
    /// is kept as it is in [`backup::damaged_dir`] instead: otherwise the
    /// next update would lock the person out of what can still be read.
    pub fn open_damaged(path: &Path) -> StoreResult<Self> {
        Self::open_file(path, true)
    }

    fn open_file(path: &Path, damage_accepted: bool) -> StoreResult<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        backup::finish_restore(path)?;
        if backup::was_emptied(path) {
            // SQLite would take a 0-byte file (a power cut, a full disk) for
            // a new database, and the person would find an empty BURO.
            return Err(StoreError::Damaged("the file is empty".into()));
        }
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        let version = schema_version(&conn)?;
        if version > LATEST_SCHEMA {
            return Err(StoreError::FutureSchema(version));
        }
        if version > 0 && version < LATEST_SCHEMA {
            match backup::create(&conn, path, backup::Kind::BeforeUpdate) {
                Ok(_) => {}
                Err(e) if damage_accepted && e.is_damaged() => {
                    // Closed first: that also brings the -wal into the file.
                    drop(conn);
                    backup::keep_as_is(path).map_err(|e| StoreError::BackupFailed(Box::new(e)))?;
                    conn = Connection::open(path)?;
                }
                Err(e) => return Err(StoreError::BackupFailed(Box::new(e))),
            }
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> StoreResult<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> StoreResult<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        let mut store = Self { conn };
        store.migrate()?;
        if let Err(e) = store.index_messages() {
            tracing::warn!(error = %e, "the search has no older messages yet");
        }
        Ok(store)
    }

    pub fn schema_version(&self) -> StoreResult<i64> {
        schema_version(&self.conn)
    }

    fn migrate(&mut self) -> StoreResult<()> {
        let current = self.schema_version()?;
        if current > LATEST_SCHEMA {
            return Err(StoreError::FutureSchema(current));
        }
        for (i, sql) in migrations::MIGRATIONS
            .iter()
            .enumerate()
            .skip(current as usize)
        {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
            tracing::info!(version = i + 1, "applied database migration");
        }
        Ok(())
    }

    /// The part of migration 12 that reads every message. Apart from it, and
    /// tried again at the next start when it fails, because a damaged file
    /// the person chose to open must not stay closed for the search.
    fn index_messages(&self) -> StoreResult<()> {
        if self.get_setting::<bool>(INDEXED_KEY)? == Some(true) {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute_batch(migrations::INDEX_MESSAGES)?;
        self.set_setting(INDEXED_KEY, &true)?;
        tx.commit()?;
        Ok(())
    }

    // ------------------------------------------------------------ conversations

    pub fn create_conversation(&self, title: &str) -> StoreResult<Conversation> {
        let c = Conversation {
            id: new_id(),
            title: title.to_string(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            parent_id: None,
        };
        self.conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                c.id,
                c.title,
                c.created_at.to_rfc3339(),
                c.updated_at.to_rfc3339()
            ],
        )?;
        Ok(c)
    }

    fn row_conversation(r: &Row<'_>) -> rusqlite::Result<Conversation> {
        Ok(Conversation {
            id: r.get(0)?,
            title: r.get(1)?,
            created_at: ts(r.get(2)?),
            updated_at: ts(r.get(3)?),
            parent_id: r.get(4)?,
        })
    }

    pub fn get_conversation(&self, id: &str) -> StoreResult<Conversation> {
        self.conn
            .query_row(
                "SELECT id, title, created_at, updated_at, parent_id FROM conversations WHERE id = ?1",
                [id],
                Self::row_conversation,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("conversation {id}")))
    }

    pub fn list_conversations(&self) -> StoreResult<Vec<Conversation>> {
        let mut st = self.conn.prepare(
            "SELECT id, title, created_at, updated_at, parent_id FROM conversations ORDER BY updated_at DESC",
        )?;
        let rows = st.query_map([], Self::row_conversation)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // ------------------------------------------------------------ team (Guru)

    /// The models of a conversation's team, in their order (empty: no team).
    pub fn team(&self, conversation_id: &str) -> StoreResult<Vec<TeamMember>> {
        let mut st = self.conn.prepare(
            "SELECT alias, model, role FROM conversation_team
             WHERE conversation_id = ?1 ORDER BY position",
        )?;
        let rows = st.query_map([conversation_id], |r| {
            Ok(TeamMember {
                alias: r.get(0)?,
                model: r.get(1)?,
                role: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Replaces the team (validated by the caller).
    pub fn set_team(&self, conversation_id: &str, members: &[TeamMember]) -> StoreResult<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM conversation_team WHERE conversation_id = ?1",
            [conversation_id],
        )?;
        for (i, m) in members.iter().enumerate() {
            tx.execute(
                "INSERT INTO conversation_team (conversation_id, alias, model, role, position)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![conversation_id, m.alias, m.model, m.role, i as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// "Só local": nothing of this conversation goes to a cloud model.
    pub fn local_only(&self, conversation_id: &str) -> StoreResult<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT local_only FROM conversation_flags WHERE conversation_id = ?1",
                [conversation_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some_and(|v| v != 0))
    }

    pub fn set_local_only(&self, conversation_id: &str, on: bool) -> StoreResult<()> {
        self.conn.execute(
            "INSERT INTO conversation_flags (conversation_id, local_only) VALUES (?1, ?2)
             ON CONFLICT(conversation_id) DO UPDATE SET local_only = excluded.local_only",
            params![conversation_id, i64::from(on)],
        )?;
        Ok(())
    }

    /// The folder of a code project this conversation works in.
    pub fn project_folder(&self, conversation_id: &str) -> StoreResult<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT project_folder FROM conversation_flags WHERE conversation_id = ?1",
                [conversation_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Ties the conversation to a folder (`None` unties it).
    pub fn set_project_folder(
        &self,
        conversation_id: &str,
        folder: Option<&str>,
    ) -> StoreResult<()> {
        self.conn.execute(
            "INSERT INTO conversation_flags (conversation_id, project_folder) VALUES (?1, ?2)
             ON CONFLICT(conversation_id) DO UPDATE SET project_folder = excluded.project_folder",
            params![conversation_id, folder],
        )?;
        Ok(())
    }

    pub fn rename_conversation(&self, id: &str, title: &str) -> StoreResult<()> {
        let n = self.conn.execute(
            "UPDATE conversations SET title = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, title, now()],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound(format!("conversation {id}")));
        }
        Ok(())
    }

    pub fn delete_conversation(&self, id: &str) -> StoreResult<()> {
        self.conn
            .execute("DELETE FROM conversations WHERE id = ?1", [id])?;
        Ok(())
    }

    fn touch(&self, id: &str) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE conversations SET updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        Ok(())
    }

    // ----------------------------------------------------------------- messages

    pub fn add_message(
        &self,
        conversation_id: &str,
        role: Role,
        content: &str,
        status: MessageStatus,
    ) -> StoreResult<Message> {
        self.add_message_with_meta(conversation_id, role, content, status, None)
    }

    pub fn add_message_with_meta(
        &self,
        conversation_id: &str,
        role: Role,
        content: &str,
        status: MessageStatus,
        meta: Option<serde_json::Value>,
    ) -> StoreResult<Message> {
        self.insert_message(conversation_id, role, content, status, meta, Utc::now())
    }

    /// Adds a message listed right before `before` (a note about the answer
    /// being written, stored once the answer already exists).
    pub fn add_message_before(
        &self,
        before: &Message,
        role: Role,
        content: &str,
        status: MessageStatus,
    ) -> StoreResult<Message> {
        let at = before.created_at - chrono::Duration::microseconds(1);
        self.insert_message(&before.conversation_id, role, content, status, None, at)
    }

    fn insert_message(
        &self,
        conversation_id: &str,
        role: Role,
        content: &str,
        status: MessageStatus,
        meta: Option<serde_json::Value>,
        created_at: DateTime<Utc>,
    ) -> StoreResult<Message> {
        let m = Message {
            id: new_id(),
            conversation_id: conversation_id.to_string(),
            role,
            content: content.to_string(),
            status,
            created_at,
            execution: None,
            meta,
        };
        self.put_message(&m)?;
        self.touch(conversation_id)?;
        Ok(m)
    }

    /// The row of `m`, without its execution.
    fn put_message(&self, m: &Message) -> StoreResult<()> {
        let meta_json = m.meta.as_ref().map(serde_json::to_string).transpose()?;
        self.conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, status, created_at, meta)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                m.id,
                m.conversation_id,
                m.role.as_str(),
                m.content,
                m.status.as_str(),
                m.created_at.to_rfc3339(),
                meta_json
            ],
        )?;
        Ok(())
    }

    pub fn update_message(
        &self,
        id: &str,
        content: &str,
        status: MessageStatus,
    ) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE messages SET content = ?2, status = ?3 WHERE id = ?1",
            params![id, content, status.as_str()],
        )?;
        Ok(())
    }

    pub fn set_message_meta(&self, id: &str, meta: &serde_json::Value) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE messages SET meta = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(meta)?],
        )?;
        Ok(())
    }

    pub fn get_message(&self, conversation_id: &str, id: &str) -> StoreResult<Message> {
        self.conn
            .query_row(
                &format!("{SELECT_MESSAGES} WHERE m.id = ?1 AND m.conversation_id = ?2"),
                [id, conversation_id],
                Self::row_message,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("message {id}")))
    }

    // ------------------------------------------------------- pending executions

    pub fn add_pending(
        &self,
        conversation_id: &str,
        user_message_id: &str,
        capability: &str,
        text: &str,
    ) -> StoreResult<PendingExecution> {
        let p = PendingExecution {
            id: new_id(),
            conversation_id: conversation_id.into(),
            user_message_id: user_message_id.into(),
            notice_message_id: None,
            capability: capability.into(),
            text: text.into(),
            status: PendingStatus::Waiting,
            created_at: Utc::now(),
        };
        self.put_pending(&p)?;
        Ok(p)
    }

    fn put_pending(&self, p: &PendingExecution) -> StoreResult<()> {
        self.conn.execute(
            "INSERT INTO pending_executions
                (id, conversation_id, user_message_id, notice_message_id, capability, text,
                 status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                p.id,
                p.conversation_id,
                p.user_message_id,
                p.notice_message_id,
                p.capability,
                p.text,
                p.status.as_str(),
                p.created_at.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    /// How many times this message already waited for an install. A
    /// request resumed after an install must never park itself again.
    pub fn pending_count_for_message(&self, user_message_id: &str) -> StoreResult<u32> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM pending_executions WHERE user_message_id = ?1",
            params![user_message_id],
            |r| r.get(0),
        )?)
    }

    /// Like [`Self::pending_count_for_message`], without the rows of
    /// `capability` (a confirmation card is not an install that failed).
    pub fn pending_count_for_message_except(
        &self,
        user_message_id: &str,
        capability: &str,
    ) -> StoreResult<u32> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM pending_executions WHERE user_message_id = ?1 AND capability != ?2",
            params![user_message_id, capability],
            |r| r.get(0),
        )?)
    }

    pub fn set_pending_notice(&self, id: &str, notice_message_id: &str) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE pending_executions SET notice_message_id = ?2 WHERE id = ?1",
            params![id, notice_message_id],
        )?;
        Ok(())
    }

    pub fn set_pending_status(&self, id: &str, status: PendingStatus) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE pending_executions SET status = ?2 WHERE id = ?1",
            params![id, status.as_str()],
        )?;
        Ok(())
    }

    fn row_pending(r: &Row<'_>) -> rusqlite::Result<PendingExecution> {
        Ok(PendingExecution {
            id: r.get(0)?,
            conversation_id: r.get(1)?,
            user_message_id: r.get(2)?,
            notice_message_id: r.get(3)?,
            capability: r.get(4)?,
            text: r.get(5)?,
            status: PendingStatus::parse(&r.get::<_, String>(6)?),
            created_at: ts(r.get(7)?),
        })
    }

    /// Requests taken from the queue and not finished, oldest first. At
    /// startup: the ones the last close cut.
    pub fn running_pending(&self) -> StoreResult<Vec<PendingExecution>> {
        let mut st = self.conn.prepare(
            "SELECT id, conversation_id, user_message_id, notice_message_id, capability, text,
                    status, created_at
             FROM pending_executions WHERE status = 'running'
             ORDER BY created_at ASC",
        )?;
        let rows = st.query_map([], Self::row_pending)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Takes one waiting request by id (marks it running).
    pub fn take_pending_by_id(&self, id: &str) -> StoreResult<Option<PendingExecution>> {
        let p = self
            .conn
            .query_row(
                "SELECT id, conversation_id, user_message_id, notice_message_id, capability, text,
                        status, created_at
                 FROM pending_executions WHERE id = ?1 AND status = 'waiting'",
                [id],
                Self::row_pending,
            )
            .optional()?;
        if p.is_some() {
            self.set_pending_status(id, PendingStatus::Running)?;
        }
        Ok(p)
    }

    /// Waiting requests for a capability, oldest first. Marks them
    /// `running` in the same transaction so two completions never resume
    /// the same request.
    pub fn take_pending(&self, capability: &str) -> StoreResult<Vec<PendingExecution>> {
        let tx = self.conn.unchecked_transaction()?;
        let list: Vec<PendingExecution> = {
            let mut st = tx.prepare(
                "SELECT id, conversation_id, user_message_id, notice_message_id, capability, text,
                        status, created_at
                 FROM pending_executions
                 WHERE capability = ?1 AND status = 'waiting'
                 ORDER BY created_at ASC",
            )?;
            let rows = st.query_map([capability], Self::row_pending)?;
            rows.collect::<Result<_, _>>()?
        };
        tx.execute(
            "UPDATE pending_executions SET status = 'running'
             WHERE capability = ?1 AND status = 'waiting'",
            [capability],
        )?;
        tx.commit()?;
        Ok(list)
    }

    /// Messages left `streaming` by a crash or forced quit are marked
    /// cancelled at startup so the UI never shows a phantom spinner; resumed
    /// requests interrupted mid-run go back to the queue.
    pub fn recover_interrupted(&self) -> StoreResult<usize> {
        let messages = self.conn.execute(
            "UPDATE messages SET status = 'cancelled' WHERE status = 'streaming'",
            [],
        )?;
        // Image, video and agent cards must not stay "generating" forever.
        // An image or video says it stopped because the app was closed.
        self.conn.execute(
            "UPDATE messages SET meta = json_set(meta, '$.status', 'cancelled', '$.cancelReason', 'appClosed')
             WHERE meta IS NOT NULL AND json_valid(meta)
               AND json_extract(meta, '$.type') IN ('image', 'video')
               AND json_extract(meta, '$.status') = 'generating'",
            [],
        )?;
        self.conn.execute(
            "UPDATE messages SET meta = json_set(meta, '$.status', 'cancelled')
             WHERE meta IS NOT NULL AND json_valid(meta)
               AND json_extract(meta, '$.status') IN ('generating', 'running')",
            [],
        )?;
        // A card with buttons whose job was cut goes back to them (its
        // pending row goes back to waiting just below). The list of every
        // status there is only for the index.
        self.conn.execute(
            "UPDATE messages SET meta = json_set(meta, '$.status', 'waiting')
             WHERE meta IS NOT NULL AND json_valid(meta)
               AND json_extract(meta, '$.status') IN ('accepted', 'answered', 'resumed', 'cloud')
               AND ((json_extract(meta, '$.type') = 'confirmMedia'
                     AND json_extract(meta, '$.status') IN ('accepted', 'answered'))
                 OR (json_extract(meta, '$.type') = 'delegateLocal'
                     AND json_extract(meta, '$.status') IN ('resumed', 'cloud')))
               AND json_extract(meta, '$.pendingId') IN
                   (SELECT id FROM pending_executions WHERE status = 'running')",
            [],
        )?;
        let pending = self.conn.execute(
            "UPDATE pending_executions SET status = 'waiting' WHERE status = 'running'",
            [],
        )?;
        if let Err(e) = self.settle_cut_redos() {
            tracing::warn!(error = %e, "an answer being redone was not settled");
        }
        Ok(messages + pending)
    }

    pub fn record_execution(&self, e: &Execution) -> StoreResult<()> {
        self.conn.execute(
            "INSERT INTO executions (id, message_id, plan, model, runtime, locality, prompt_tokens,
                completion_tokens, latency_ms, first_token_ms, error, created_at, cost_usd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                e.id,
                e.message_id,
                serde_json::to_string(&e.plan)?,
                e.model,
                e.runtime,
                e.locality,
                e.prompt_tokens,
                e.completion_tokens,
                e.latency_ms,
                e.first_token_ms,
                e.error,
                e.created_at.to_rfc3339(),
                e.cost_usd
            ],
        )?;
        Ok(())
    }

    /// Model of the latest answer that ran on `runtime` without an error
    /// (the one to have ready when the app opens).
    pub fn last_model_for_runtime(&self, runtime: &str) -> StoreResult<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT model FROM executions
                 WHERE runtime = ?1 AND model IS NOT NULL AND error IS NULL
                 ORDER BY created_at DESC LIMIT 1",
                params![runtime],
                |r| r.get::<_, String>(0),
            )
            .optional()?)
    }

    // ------------------------------------------------------------- cloud usage

    /// Logs what one cloud answer cost. Kept when the conversation is
    /// deleted, so the daily spending limit still counts it.
    pub fn record_cloud_usage(&self, u: &CloudUsage) -> StoreResult<()> {
        self.conn.execute(
            "INSERT INTO cloud_usage (id, conversation_id, message_id, model, prompt_tokens,
                completion_tokens, cost_usd, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                uuid::Uuid::new_v4().to_string(),
                u.conversation_id,
                u.message_id,
                u.model,
                u.prompt_tokens,
                u.completion_tokens,
                u.cost_usd,
                u.created_at.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    /// Dollars spent on cloud models since `since`.
    pub fn cloud_spend_since(&self, since: DateTime<Utc>) -> StoreResult<f64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(cost_usd), 0) FROM cloud_usage WHERE created_at >= ?1",
            [since.to_rfc3339()],
            |r| r.get(0),
        )?)
    }

    /// Dollars spent on cloud models in one conversation.
    pub fn cloud_spend_for_conversation(&self, conversation_id: &str) -> StoreResult<f64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(cost_usd), 0) FROM cloud_usage WHERE conversation_id = ?1",
            [conversation_id],
            |r| r.get(0),
        )?)
    }

    pub fn list_messages(&self, conversation_id: &str) -> StoreResult<Vec<Message>> {
        let mut st = self.conn.prepare(&format!(
            "{SELECT_MESSAGES} WHERE m.conversation_id = ?1 ORDER BY m.created_at ASC, m.rowid ASC"
        ))?;
        let rows = st.query_map([conversation_id], Self::row_message)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A row of [`SELECT_MESSAGES`].
    fn row_message(r: &Row<'_>) -> rusqlite::Result<Message> {
        let exec_id: Option<String> = r.get(6)?;
        let execution = match exec_id {
            Some(id) => {
                let plan: String = r.get(7)?;
                Some(Execution {
                    id,
                    message_id: r.get(0)?,
                    plan: serde_json::from_str(&plan).unwrap_or(serde_json::Value::Null),
                    model: r.get(8)?,
                    runtime: r.get(9)?,
                    locality: r.get(10)?,
                    prompt_tokens: r.get(11)?,
                    completion_tokens: r.get(12)?,
                    latency_ms: r.get(13)?,
                    first_token_ms: r.get(14)?,
                    error: r.get(15)?,
                    created_at: ts(r.get(16)?),
                    cost_usd: r.get(18)?,
                })
            }
            None => None,
        };
        Ok(Message {
            id: r.get(0)?,
            conversation_id: r.get(1)?,
            role: Role::parse(&r.get::<_, String>(2)?),
            content: r.get(3)?,
            status: MessageStatus::parse(&r.get::<_, String>(4)?),
            created_at: ts(r.get(5)?),
            execution,
            meta: r
                .get::<_, Option<String>>(17)?
                .and_then(|s| serde_json::from_str(&s).ok()),
        })
    }

    // ----------------------------------------------------------------- settings

    pub fn get_setting<T: DeserializeOwned>(&self, key: &str) -> StoreResult<Option<T>> {
        let v: Option<String> = self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        match v {
            Some(s) => Ok(Some(serde_json::from_str(&s)?)),
            None => Ok(None),
        }
    }

    pub fn set_setting<T: Serialize>(&self, key: &str, value: &T) -> StoreResult<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------- attachments

    pub fn add_attachment(
        &self,
        message_id: &str,
        kind: &str,
        path: &str,
        mime: Option<&str>,
        size: u64,
    ) -> StoreResult<String> {
        let id = new_id();
        self.conn.execute(
            "INSERT INTO attachments (id, message_id, kind, path, mime, size, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, message_id, kind, path, mime, size as i64, now()],
        )?;
        Ok(id)
    }

    /// `(kind, path, mime)` of a message's attachments, in insertion order.
    pub fn list_attachments(
        &self,
        message_id: &str,
    ) -> StoreResult<Vec<(String, String, Option<String>)>> {
        let mut st = self.conn.prepare(
            "SELECT kind, path, mime FROM attachments WHERE message_id = ?1 ORDER BY rowid ASC",
        )?;
        let rows = st.query_map([message_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Attachment paths of a conversation, those of its other versions
    /// included. Read before deleting it: the cascade removes the rows, never
    /// the files. A file another conversation still uses (a branch that
    /// shares it) is left out.
    pub fn conversation_attachment_paths(&self, conversation_id: &str) -> StoreResult<Vec<String>> {
        self.own_files(conversation_id, "attachment")
    }

    fn own_files(&self, conversation_id: &str, kind: &str) -> StoreResult<Vec<String>> {
        let paths: Vec<String> = {
            let mut st = self.conn.prepare(
                "SELECT DISTINCT path FROM conversation_files
                 WHERE conversation_id = ?1 AND kind = ?2",
            )?;
            let rows = st.query_map([conversation_id, kind], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let mut own = Vec::new();
        for path in paths {
            if !self.file_in_use(kind, &path, Some(conversation_id))? {
                own.push(path);
            }
        }
        Ok(own)
    }

    /// Whether a conversation (other than `except`) still needs the file.
    fn file_in_use(&self, kind: &str, path: &str, except: Option<&str>) -> StoreResult<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM conversation_files
                 WHERE path = ?1 AND kind = ?2 AND conversation_id IS NOT ?3 LIMIT 1",
                params![path, kind, except],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Every attachment path still referenced, to find abandoned copies.
    pub fn all_attachment_paths(&self) -> StoreResult<Vec<String>> {
        let mut st = self
            .conn
            .prepare("SELECT path FROM conversation_files WHERE kind = 'attachment'")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // ------------------------------------------------------------------ assets

    /// Records a file BURO produced (export, and later generated media).
    pub fn add_asset(
        &self,
        conversation_id: &str,
        message_id: Option<&str>,
        kind: &str,
        path: &str,
    ) -> StoreResult<Asset> {
        let a = Asset {
            id: new_id(),
            conversation_id: conversation_id.to_string(),
            message_id: message_id.map(String::from),
            kind: kind.to_string(),
            path: path.to_string(),
            created_at: Utc::now(),
        };
        self.put_asset(&a)?;
        Ok(a)
    }

    fn put_asset(&self, a: &Asset) -> StoreResult<()> {
        self.conn.execute(
            "INSERT INTO generated_assets (id, conversation_id, message_id, kind, path, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                a.id,
                a.conversation_id,
                a.message_id,
                a.kind,
                a.path,
                a.created_at.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    fn row_asset(r: &Row<'_>) -> rusqlite::Result<Asset> {
        Ok(Asset {
            id: r.get(0)?,
            conversation_id: r.get(1)?,
            message_id: r.get(2)?,
            kind: r.get(3)?,
            path: r.get(4)?,
            created_at: ts(r.get(5)?),
        })
    }

    /// Assets of one conversation, or of all conversations, newest first.
    pub fn list_assets(&self, conversation_id: Option<&str>) -> StoreResult<Vec<Asset>> {
        // One text each: "?1 IS NULL OR …" would read every row.
        let filter = conversation_id.map_or("", |_| "WHERE conversation_id = ?1");
        let mut st = self.conn.prepare(&format!(
            "SELECT id, conversation_id, message_id, kind, path, created_at FROM generated_assets
             {filter} ORDER BY created_at DESC LIMIT 200"
        ))?;
        let rows = st.query_map(rusqlite::params_from_iter(conversation_id), Self::row_asset)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every asset path of a conversation (no limit, unlike `list_assets`),
    /// those of its other versions included, except files another
    /// conversation still uses (a branch).
    pub fn conversation_asset_paths(&self, conversation_id: &str) -> StoreResult<Vec<String>> {
        self.own_files(conversation_id, "asset")
    }

    pub fn get_asset(&self, id: &str) -> StoreResult<Asset> {
        self.conn
            .query_row(
                "SELECT id, conversation_id, message_id, kind, path, created_at FROM generated_assets WHERE id = ?1",
                [id],
                Self::row_asset,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("asset {id}")))
    }

    // ------------------------------------------------------------------ events

    /// Appends an event to a conversation's ordered log; returns its `seq`
    /// (1, 2, 3… per conversation, or from [`Store::start_events_at`]).
    /// `body` is opaque to the store.
    pub fn append_event(
        &self,
        conversation_id: &str,
        kind: &str,
        message_id: Option<&str>,
        body: &serde_json::Value,
    ) -> StoreResult<u64> {
        let seq: i64 = self.conn.query_row(
            "INSERT INTO conversation_events (conversation_id, seq, kind, message_id, body, created_at)
             VALUES (?1,
                     (SELECT MAX(COALESCE(MAX(seq), 0) + 1,
                                 COALESCE((SELECT CAST(value AS INTEGER) FROM settings WHERE key = ?6), 1))
                      FROM conversation_events WHERE conversation_id = ?1),
                     ?2, ?3, ?4, ?5)
             RETURNING seq",
            params![
                conversation_id,
                kind,
                message_id,
                body.to_string(),
                now(),
                FIRST_EVENT_KEY
            ],
            |r| r.get(0),
        )?;
        Ok(seq as u64)
    }

    /// From now on no new event is numbered below `first`. An older copy put
    /// back in place of the database knows fewer events than a phone that
    /// stayed open already applied, and the phone drops the numbers it knows.
    pub fn start_events_at(&self, first: i64) -> StoreResult<()> {
        self.set_setting(FIRST_EVENT_KEY, &first)
    }

    /// Events after `after_seq`, oldest first, at most `limit`.
    pub fn events_after(
        &self,
        conversation_id: &str,
        after_seq: u64,
        limit: u32,
    ) -> StoreResult<Vec<(u64, serde_json::Value)>> {
        let mut st = self.conn.prepare(
            "SELECT seq, body FROM conversation_events
             WHERE conversation_id = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3",
        )?;
        let rows = st.query_map(params![conversation_id, after_seq as i64, limit], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, body) = row?;
            if let Ok(v) = serde_json::from_str(&body) {
                out.push((seq as u64, v));
            }
        }
        Ok(out)
    }

    pub fn last_event_seq(&self, conversation_id: &str) -> StoreResult<u64> {
        let seq: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM conversation_events WHERE conversation_id = ?1",
            [conversation_id],
            |r| r.get(0),
        )?;
        Ok(seq as u64)
    }

    /// Drops the streamed pieces of a finished message (its final event
    /// carries the whole text) and keeps the log bounded. `seq` never
    /// goes back: the newest event is always kept.
    pub fn compact_events(&self, conversation_id: &str, message_id: &str) -> StoreResult<()> {
        self.conn.execute(
            "DELETE FROM conversation_events WHERE conversation_id = ?1 AND message_id = ?2
               AND kind IN ('MessageDelta', 'MessageReset')",
            params![conversation_id, message_id],
        )?;
        self.conn.execute(
            "DELETE FROM conversation_events WHERE conversation_id = ?1 AND seq <=
               (SELECT MAX(seq) FROM conversation_events WHERE conversation_id = ?1) - ?2",
            params![conversation_id, EVENTS_KEPT],
        )?;
        Ok(())
    }

    // ---------------------------------------------------------------- memories

    /// Stores a memory (trimmed). Empty, oversized or degenerate text is
    /// refused (see [`memory_problem`]). An identical one is not duplicated.
    pub fn add_memory(
        &self,
        content: &str,
        source_conversation_id: Option<&str>,
    ) -> StoreResult<Memory> {
        if let Some(problem) = memory_problem(content) {
            return Err(StoreError::Invalid(problem));
        }
        let content = content.trim().to_string();
        if let Some(existing) = self
            .list_memories()?
            .into_iter()
            .find(|m| m.content.eq_ignore_ascii_case(&content))
        {
            return Ok(existing);
        }
        let m = Memory {
            id: new_id(),
            content,
            source_conversation_id: source_conversation_id.map(String::from),
            created_at: Utc::now(),
        };
        self.conn.execute(
            "INSERT INTO memories (id, content, source_conversation_id, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![m.id, m.content, m.source_conversation_id, m.created_at.to_rfc3339()],
        )?;
        self.conn.execute(
            "DELETE FROM memories WHERE id NOT IN
               (SELECT id FROM memories ORDER BY created_at DESC LIMIT ?1)",
            [MEMORY_MAX_ITEMS as i64],
        )?;
        Ok(m)
    }

    /// All memories, oldest first (the order they are given to the model).
    pub fn list_memories(&self) -> StoreResult<Vec<Memory>> {
        let mut st = self.conn.prepare(
            "SELECT id, content, source_conversation_id, created_at FROM memories ORDER BY created_at",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Memory {
                id: r.get(0)?,
                content: r.get(1)?,
                source_conversation_id: r.get(2)?,
                created_at: ts(r.get(3)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn delete_memory(&self, id: &str) -> StoreResult<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM memories WHERE id = ?1", [id])?
            > 0)
    }

    /// Deletes memories containing `needle` (case-insensitive). Returns how many.
    pub fn forget_matching(&self, needle: &str) -> StoreResult<usize> {
        let n = needle.trim().to_lowercase();
        if n.is_empty() {
            return Ok(0);
        }
        let mut removed = 0;
        for m in self.list_memories()? {
            if m.content.to_lowercase().contains(&n) && self.delete_memory(&m.id)? {
                removed += 1;
            }
        }
        Ok(removed)
    }

    // ---------------------------------------------------------------- tasks

    fn row_task(r: &Row<'_>) -> rusqlite::Result<Task> {
        let schedule: String = r.get(4)?;
        let opt_ts = |v: Option<String>| v.map(ts);
        Ok(Task {
            id: r.get(0)?,
            title: r.get(1)?,
            body: r.get(2)?,
            kind: r.get(3)?,
            schedule: serde_json::from_str(&schedule).unwrap_or(serde_json::Value::Null),
            next_run: opt_ts(r.get(5)?),
            enabled: r.get::<_, i64>(6)? != 0,
            conversation_id: r.get(7)?,
            created_at: ts(r.get(8)?),
            last_run: opt_ts(r.get(9)?),
            last_status: r.get(10)?,
            run_count: r.get(11)?,
        })
    }

    const TASK_COLS: &'static str = "id, title, body, kind, schedule, next_run, enabled, conversation_id, created_at, last_run, last_status, run_count";

    pub fn add_task(
        &self,
        title: &str,
        body: &str,
        kind: &str,
        schedule: &serde_json::Value,
        next_run: Option<DateTime<Utc>>,
        conversation_id: Option<&str>,
    ) -> StoreResult<Task> {
        let id = new_id();
        self.conn.execute(
            "INSERT INTO tasks (id, title, body, kind, schedule, next_run, enabled, conversation_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8)",
            params![
                id,
                title,
                body,
                kind,
                schedule.to_string(),
                next_run.map(|t| t.to_rfc3339()),
                conversation_id,
                now()
            ],
        )?;
        self.get_task(&id)
    }

    pub fn get_task(&self, id: &str) -> StoreResult<Task> {
        self.conn
            .query_row(
                &format!("SELECT {} FROM tasks WHERE id = ?1", Self::TASK_COLS),
                [id],
                Self::row_task,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("task {id}")))
    }

    pub fn list_tasks(&self) -> StoreResult<Vec<Task>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {} FROM tasks ORDER BY enabled DESC, next_run IS NULL, next_run, created_at DESC",
            Self::TASK_COLS
        ))?;
        let rows = st.query_map([], Self::row_task)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Enabled tasks whose next run is at or before `at`.
    pub fn due_tasks(&self, at: DateTime<Utc>) -> StoreResult<Vec<Task>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {} FROM tasks WHERE enabled = 1 AND next_run IS NOT NULL AND next_run <= ?1 ORDER BY next_run",
            Self::TASK_COLS
        ))?;
        let rows = st.query_map([at.to_rfc3339()], Self::row_task)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Books a run of `task` ([`TASK_QUEUED`]) and sets the next one. False
    /// when the task was deleted, paused or booked since it was read: then it
    /// must not run. A one-time task (`next_run` = `None`) stays enabled
    /// until the run ends, so it can still be paused.
    pub fn book_task_run(&self, task: &Task, next_run: Option<DateTime<Utc>>) -> StoreResult<bool> {
        Ok(self.conn.execute(
            "UPDATE tasks SET last_run = ?2, last_status = ?3, next_run = ?4,
               run_count = run_count + 1
             WHERE id = ?1 AND next_run IS ?5 AND enabled = ?6",
            params![
                task.id,
                now(),
                TASK_QUEUED,
                next_run.map(|t| t.to_rfc3339()),
                task.next_run.map(|t| t.to_rfc3339()),
                i64::from(task.enabled)
            ],
        )? > 0)
    }

    /// The booked run starts working now.
    pub fn start_task_run(&self, id: &str) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE tasks SET last_status = ?2 WHERE id = ?1",
            params![id, TASK_RUNNING],
        )?;
        Ok(())
    }

    /// The run ended; a task with no next run is done.
    pub fn finish_task_status(&self, id: &str, status: &str) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE tasks SET last_status = ?2,
               enabled = CASE WHEN next_run IS NULL THEN 0 ELSE enabled END
             WHERE id = ?1",
            params![id, status],
        )?;
        Ok(())
    }

    /// Runs cut by a close or a crash, at startup. One still waiting for its
    /// turn is due again right away. One that had started may already have
    /// written files or sent messages, so it only becomes
    /// [`TASK_INTERRUPTED`] and the person decides. Returns (due again,
    /// interrupted).
    pub fn recover_tasks(&self) -> StoreResult<(usize, usize)> {
        let queued = self.conn.execute(
            "UPDATE tasks SET next_run = ?1, last_status = NULL,
               run_count = MAX(run_count - 1, 0)
             WHERE last_status = ?2 AND enabled = 1",
            params![now(), TASK_QUEUED],
        )?;
        let interrupted = self.conn.execute(
            "UPDATE tasks SET last_status = ?1,
               enabled = CASE WHEN next_run IS NULL THEN 0 ELSE enabled END
             WHERE last_status IN (?2, ?3)",
            params![TASK_INTERRUPTED, TASK_RUNNING, TASK_QUEUED],
        )?;
        Ok((queued, interrupted))
    }

    pub fn set_task_enabled(
        &self,
        id: &str,
        enabled: bool,
        next_run: Option<DateTime<Utc>>,
    ) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE tasks SET enabled = ?2, next_run = ?3 WHERE id = ?1",
            params![id, enabled as i64, next_run.map(|t| t.to_rfc3339())],
        )?;
        Ok(())
    }

    /// What a folder task knows of its folder. `None`: it never looked, so
    /// what is there now is not new.
    pub fn task_watch<T: DeserializeOwned>(&self, id: &str) -> StoreResult<Option<T>> {
        let v: Option<Option<String>> = self
            .conn
            .query_row("SELECT watch FROM tasks WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        Ok(match v.flatten() {
            Some(s) => Some(serde_json::from_str(&s)?),
            None => None,
        })
    }

    pub fn set_task_watch<T: Serialize>(&self, id: &str, watch: &T) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE tasks SET watch = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(watch)?],
        )?;
        Ok(())
    }

    /// Every folder task starts looking anew (an older copy of the database
    /// does not know the files that were already done since).
    pub fn forget_task_watches(&self) -> StoreResult<()> {
        self.conn.execute("UPDATE tasks SET watch = NULL", [])?;
        Ok(())
    }

    pub fn set_task_conversation(&self, id: &str, conversation_id: &str) -> StoreResult<()> {
        self.conn.execute(
            "UPDATE tasks SET conversation_id = ?2 WHERE id = ?1",
            params![id, conversation_id],
        )?;
        Ok(())
    }

    pub fn delete_task(&self, id: &str) -> StoreResult<bool> {
        Ok(self.conn.execute("DELETE FROM tasks WHERE id = ?1", [id])? > 0)
    }

    // ---------------------------------------------------------------- hardware

    pub fn save_hardware_profile<T: Serialize>(&self, profile: &T) -> StoreResult<()> {
        self.conn.execute(
            "INSERT INTO hardware_profiles (profile, detected_at) VALUES (?1, ?2)",
            params![serde_json::to_string(profile)?, now()],
        )?;
        // Keep a short history for diagnostics only.
        self.conn.execute(
            "DELETE FROM hardware_profiles WHERE id NOT IN
             (SELECT id FROM hardware_profiles ORDER BY id DESC LIMIT 5)",
            [],
        )?;
        Ok(())
    }

    pub fn latest_hardware_profile<T: DeserializeOwned>(&self) -> StoreResult<Option<T>> {
        let v: Option<String> = self
            .conn
            .query_row(
                "SELECT profile FROM hardware_profiles ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match v {
            Some(s) => Ok(serde_json::from_str(&s).ok()),
            None => Ok(None),
        }
    }

    // ---------------------------------------------------------------- audit log

    pub fn audit(
        &self,
        actor: &str,
        action: &str,
        target: Option<&str>,
        decision: &str,
        details: Option<&str>,
    ) -> StoreResult<()> {
        self.conn.execute(
            "INSERT INTO audit_log (at, actor, action, target, decision, details) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![now(), actor, action, target, decision, details],
        )?;
        Ok(())
    }

    /// Moves the audit rows from before `before` to one JSON-lines file per
    /// year in `folder`. The log is append-only: a row leaves the database
    /// only after it is safely in the file (a crash in between can repeat a
    /// row there, with the same `id`, but never lose it).
    pub fn archive_audit(&self, before: DateTime<Utc>, folder: &Path) -> StoreResult<usize> {
        use std::io::Write;
        const BATCH: u32 = 2000;
        let before = before.to_rfc3339();
        let mut moved = 0;
        loop {
            let rows: Vec<AuditEntry> = {
                let mut st = self.conn.prepare(
                    "SELECT id, at, actor, action, target, decision, details FROM audit_log
                     WHERE at < ?1 ORDER BY id LIMIT ?2",
                )?;
                let rows = st.query_map(params![before, BATCH], Self::row_audit)?;
                rows.collect::<Result<_, _>>()?
            };
            let Some(last) = rows.last().map(|r| r.id) else {
                return Ok(moved);
            };
            std::fs::create_dir_all(folder)?;
            let mut years: std::collections::BTreeMap<String, Vec<u8>> = Default::default();
            for r in &rows {
                let lines = years.entry(r.at.format("%Y").to_string()).or_default();
                serde_json::to_writer(&mut *lines, r)?;
                lines.push(b'\n');
            }
            for (year, lines) in years {
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(folder.join(format!("auditoria-{year}.jsonl")))?;
                file.write_all(&lines)?;
                file.sync_all()?;
            }
            moved += self.conn.execute(
                "DELETE FROM audit_log WHERE at < ?1 AND id <= ?2",
                params![before, last],
            )?;
        }
    }

    fn row_audit(r: &Row<'_>) -> rusqlite::Result<AuditEntry> {
        Ok(AuditEntry {
            id: r.get(0)?,
            at: ts(r.get(1)?),
            actor: r.get(2)?,
            action: r.get(3)?,
            target: r.get(4)?,
            decision: r.get(5)?,
            details: r.get(6)?,
        })
    }

    pub fn list_audit(&self, limit: u32) -> StoreResult<Vec<AuditEntry>> {
        let mut st = self.conn.prepare(
            "SELECT id, at, actor, action, target, decision, details FROM audit_log ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit], Self::row_audit)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_apply_and_are_idempotent() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(
            s.schema_version().unwrap(),
            migrations::MIGRATIONS.len() as i64
        );
    }

    #[test]
    fn a_message_added_before_another_is_listed_before_it() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        s.add_message(&c.id, Role::User, "pergunta", MessageStatus::Complete)
            .unwrap();
        let answer = s
            .add_message(&c.id, Role::Assistant, "", MessageStatus::Streaming)
            .unwrap();
        s.add_message_before(&answer, Role::Notice, "aviso", MessageStatus::Complete)
            .unwrap();
        let order: Vec<String> = s
            .list_messages(&c.id)
            .unwrap()
            .into_iter()
            .map(|m| m.content)
            .collect();
        assert_eq!(order, vec!["pergunta", "aviso", ""]);
    }

    #[test]
    fn events_are_numbered_per_conversation_and_compacted() {
        let s = Store::open_in_memory().unwrap();
        let a = s.create_conversation("a").unwrap();
        let b = s.create_conversation("b").unwrap();
        let v = serde_json::json!({"type": "MessageDelta"});
        assert_eq!(
            s.append_event(&a.id, "TurnStarted", Some("m"), &v).unwrap(),
            1
        );
        assert_eq!(
            s.append_event(&a.id, "MessageDelta", Some("m"), &v)
                .unwrap(),
            2
        );
        assert_eq!(
            s.append_event(&b.id, "MessageDelta", Some("x"), &v)
                .unwrap(),
            1
        );
        assert_eq!(
            s.append_event(&a.id, "TurnCompleted", Some("m"), &v)
                .unwrap(),
            3
        );
        assert_eq!(s.events_after(&a.id, 1, 10).unwrap().len(), 2);
        s.compact_events(&a.id, "m").unwrap();
        let left: Vec<u64> = s
            .events_after(&a.id, 0, 10)
            .unwrap()
            .iter()
            .map(|e| e.0)
            .collect();
        assert_eq!(left, vec![1, 3]);
        assert_eq!(s.last_event_seq(&a.id).unwrap(), 3);
        assert_eq!(s.append_event(&a.id, "TurnStarted", None, &v).unwrap(), 4);
        s.delete_conversation(&a.id).unwrap();
        assert_eq!(s.last_event_seq(&a.id).unwrap(), 0);
    }

    #[test]
    fn new_events_can_start_above_the_old_ones() {
        let s = Store::open_in_memory().unwrap();
        let a = s.create_conversation("a").unwrap();
        let b = s.create_conversation("b").unwrap();
        let v = serde_json::json!({"type": "TurnStarted"});
        let add = |id: &str| s.append_event(id, "TurnStarted", None, &v).unwrap();
        assert_eq!(add(&a.id), 1);
        // Milliseconds since 1970, as after a restore.
        s.start_events_at(1_790_000_000_000).unwrap();
        assert_eq!(add(&a.id), 1_790_000_000_000);
        assert_eq!(add(&a.id), 1_790_000_000_001);
        assert_eq!(add(&b.id), 1_790_000_000_000);
        // A phone that had applied 5000 of them gets the new ones.
        assert_eq!(s.events_after(&a.id, 5000, 10).unwrap().len(), 2);
    }

    #[test]
    fn files_of_a_conversation_are_listed_before_delete() {
        let s = Store::open_in_memory().unwrap();
        let a = s.create_conversation("a").unwrap();
        let b = s.create_conversation("b").unwrap();
        let m = s
            .add_message(&a.id, Role::User, "oi", MessageStatus::Complete)
            .unwrap();
        let other = s
            .add_message(&b.id, Role::User, "oi", MessageStatus::Complete)
            .unwrap();
        s.add_attachment(&m.id, "pdf", "/d/attachments/1/x.pdf", None, 1)
            .unwrap();
        s.add_attachment(&other.id, "pdf", "/d/attachments/2/y.pdf", None, 1)
            .unwrap();
        s.add_asset(&a.id, None, "image", "/d/assets/a.png")
            .unwrap();
        s.add_asset(&b.id, None, "image", "/d/assets/b.png")
            .unwrap();
        assert_eq!(
            s.conversation_attachment_paths(&a.id).unwrap(),
            vec!["/d/attachments/1/x.pdf".to_string()]
        );
        assert_eq!(
            s.conversation_asset_paths(&a.id).unwrap(),
            vec!["/d/assets/a.png".to_string()]
        );
        assert_eq!(s.all_attachment_paths().unwrap().len(), 2);
        s.delete_conversation(&a.id).unwrap();
        assert!(s.conversation_attachment_paths(&a.id).unwrap().is_empty());
        assert_eq!(s.all_attachment_paths().unwrap().len(), 1);
    }

    #[test]
    fn conversation_roundtrip_and_order() {
        let s = Store::open_in_memory().unwrap();
        let a = s.create_conversation("A").unwrap();
        let b = s.create_conversation("B").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        s.add_message(&a.id, Role::User, "olá", MessageStatus::Complete)
            .unwrap();
        let list = s.list_conversations().unwrap();
        assert_eq!(list[0].id, a.id, "most recently touched first");
        assert_eq!(list[1].id, b.id);
        s.rename_conversation(&b.id, "Renomeada").unwrap();
        assert_eq!(s.get_conversation(&b.id).unwrap().title, "Renomeada");
    }

    #[test]
    fn messages_with_execution() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("T").unwrap();
        s.add_message(&c.id, Role::User, "Olá", MessageStatus::Complete)
            .unwrap();
        let m = s
            .add_message(&c.id, Role::Assistant, "", MessageStatus::Streaming)
            .unwrap();
        s.update_message(&m.id, "Oi!", MessageStatus::Complete)
            .unwrap();
        s.record_execution(&Execution {
            id: "e1".into(),
            message_id: m.id.clone(),
            plan: serde_json::json!({"intent":"conversation"}),
            model: Some("qwen3:8b".into()),
            runtime: Some("ollama".into()),
            locality: "LOCAL".into(),
            prompt_tokens: Some(10),
            completion_tokens: Some(2),
            latency_ms: Some(1234),
            first_token_ms: Some(200),
            error: None,
            created_at: Utc::now(),
            cost_usd: Some(0.0012),
        })
        .unwrap();
        let msgs = s.list_messages(&c.id).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[1].content, "Oi!");
        let e = msgs[1].execution.as_ref().unwrap();
        assert_eq!(e.model.as_deref(), Some("qwen3:8b"));
        assert_eq!(e.completion_tokens, Some(2));
        assert_eq!(e.cost_usd, Some(0.0012));
        assert!(msgs[0].execution.is_none());
        assert_eq!(
            s.last_model_for_runtime("ollama").unwrap().as_deref(),
            Some("qwen3:8b")
        );
        // A failed answer does not make its model the one to preload.
        let m2 = s
            .add_message(&c.id, Role::Assistant, "", MessageStatus::Error)
            .unwrap();
        s.record_execution(&Execution {
            id: "e2".into(),
            message_id: m2.id.clone(),
            plan: serde_json::json!({}),
            model: Some("quebrado".into()),
            runtime: Some("ollama".into()),
            locality: "LOCAL".into(),
            prompt_tokens: None,
            completion_tokens: None,
            latency_ms: None,
            first_token_ms: None,
            error: Some("runtime_not_running".into()),
            created_at: Utc::now(),
            cost_usd: None,
        })
        .unwrap();
        assert_eq!(
            s.last_model_for_runtime("ollama").unwrap().as_deref(),
            Some("qwen3:8b")
        );
        assert_eq!(s.last_model_for_runtime("llamacpp").unwrap(), None);
    }

    #[test]
    fn a_conversation_can_be_tied_to_a_project_folder() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("T").unwrap();
        assert_eq!(s.project_folder(&c.id).unwrap(), None);
        s.set_local_only(&c.id, true).unwrap();
        s.set_project_folder(&c.id, Some("G:/site")).unwrap();
        assert_eq!(s.project_folder(&c.id).unwrap().as_deref(), Some("G:/site"));
        // The other flag of the conversation is kept.
        assert!(s.local_only(&c.id).unwrap());
        s.set_project_folder(&c.id, None).unwrap();
        assert_eq!(s.project_folder(&c.id).unwrap(), None);
    }

    #[test]
    fn team_and_local_only_live_and_die_with_the_conversation() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("T").unwrap();
        assert!(s.team(&c.id).unwrap().is_empty());
        assert!(!s.local_only(&c.id).unwrap());
        let team = vec![
            TeamMember {
                alias: "guru".into(),
                model: "cloud:openrouter/x".into(),
                role: "coordinator".into(),
            },
            TeamMember {
                alias: "qwen".into(),
                model: "llamacpp:qwen/q4".into(),
                role: "member".into(),
            },
        ];
        s.set_team(&c.id, &team).unwrap();
        assert_eq!(s.team(&c.id).unwrap(), team);
        s.set_team(&c.id, &team[1..]).unwrap();
        assert_eq!(s.team(&c.id).unwrap(), team[1..].to_vec());
        s.set_local_only(&c.id, true).unwrap();
        assert!(s.local_only(&c.id).unwrap());
        s.set_local_only(&c.id, false).unwrap();
        assert!(!s.local_only(&c.id).unwrap());
        s.set_local_only(&c.id, true).unwrap();
        s.delete_conversation(&c.id).unwrap();
        assert!(s.team(&c.id).unwrap().is_empty());
        assert!(!s.local_only(&c.id).unwrap());
    }

    #[test]
    fn delete_cascades() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("T").unwrap();
        s.add_message(&c.id, Role::User, "x", MessageStatus::Complete)
            .unwrap();
        s.delete_conversation(&c.id).unwrap();
        assert!(s.list_messages(&c.id).unwrap().is_empty());
        assert!(matches!(
            s.get_conversation(&c.id),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn search_matches_title_and_content_and_escapes() {
        let s = Store::open_in_memory().unwrap();
        let a = s.create_conversation("Receitas").unwrap();
        let b = s.create_conversation("Trabalho").unwrap();
        s.add_message(
            &b.id,
            Role::User,
            "relatório de 100% vendas",
            MessageStatus::Complete,
        )
        .unwrap();
        assert_eq!(s.search_conversations("receit").unwrap()[0].id, a.id);
        assert_eq!(s.search_conversations("100%").unwrap()[0].id, b.id);
        assert!(s.search_conversations("_x_").unwrap().is_empty());
        assert_eq!(s.search_conversations("  ").unwrap().len(), 2);
    }

    #[test]
    fn settings_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.get_setting::<bool>("auto").unwrap(), None);
        s.set_setting("auto", &true).unwrap();
        s.set_setting("auto", &false).unwrap();
        assert_eq!(s.get_setting::<bool>("auto").unwrap(), Some(false));
    }

    #[test]
    fn hardware_history_is_bounded() {
        let s = Store::open_in_memory().unwrap();
        for i in 0..8 {
            s.save_hardware_profile(&serde_json::json!({"n": i}))
                .unwrap();
        }
        let latest: serde_json::Value = s.latest_hardware_profile().unwrap().unwrap();
        assert_eq!(latest["n"], 7);
        let count: i64 = s
            .conn
            .query_row("SELECT COUNT(*) FROM hardware_profiles", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 5);
    }

    #[test]
    fn interrupted_streams_recovered() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("T").unwrap();
        s.add_message(&c.id, Role::Assistant, "parcial", MessageStatus::Streaming)
            .unwrap();
        assert_eq!(s.recover_interrupted().unwrap(), 1);
        assert_eq!(
            s.list_messages(&c.id).unwrap()[0].status,
            MessageStatus::Cancelled
        );
    }

    #[test]
    fn a_delegated_request_cut_by_closing_gets_its_buttons_back() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("T").unwrap();
        let ask = s
            .add_message(
                &c.id,
                Role::User,
                "organize a pasta",
                MessageStatus::Complete,
            )
            .unwrap();
        let p = s
            .add_pending(&c.id, &ask.id, "DELEGATE_LOCAL", "organize a pasta")
            .unwrap();
        let card = s
            .add_message_with_meta(
                &c.id,
                Role::Notice,
                "Rodar no modelo local?",
                MessageStatus::Complete,
                Some(serde_json::json!({ "type": "delegateLocal", "status": "resumed", "pendingId": p.id })),
            )
            .unwrap();
        s.set_pending_notice(&p.id, &card.id).unwrap();
        s.take_pending_by_id(&p.id).unwrap().expect("taken");
        assert_eq!(s.running_pending().unwrap()[0].id, p.id);
        s.recover_interrupted().unwrap();
        let meta = s.get_message(&c.id, &card.id).unwrap().meta.unwrap();
        assert_eq!(meta["status"], "waiting");
        assert!(s.take_pending_by_id(&p.id).unwrap().is_some());
    }

    #[test]
    fn a_video_cut_by_closing_the_app_says_so() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("T").unwrap();
        let video = s
            .add_message_with_meta(
                &c.id,
                Role::Assistant,
                "",
                MessageStatus::Streaming,
                Some(serde_json::json!({ "type": "video", "status": "generating", "userMessageId": "u1" })),
            )
            .unwrap();
        let agent = s
            .add_message_with_meta(
                &c.id,
                Role::Assistant,
                "",
                MessageStatus::Complete,
                Some(serde_json::json!({ "type": "agent", "status": "running" })),
            )
            .unwrap();
        s.recover_interrupted().unwrap();
        let meta = s.get_message(&c.id, &video.id).unwrap().meta.unwrap();
        assert_eq!(meta["status"], "cancelled");
        assert_eq!(meta["cancelReason"], "appClosed");
        assert_eq!(meta["userMessageId"], "u1");
        let meta = s.get_message(&c.id, &agent.id).unwrap().meta.unwrap();
        assert_eq!(meta["status"], "cancelled");
        assert!(meta.get("cancelReason").is_none());
    }

    /// Acceptance: closing and reopening the app keeps history.
    #[test]
    fn history_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("buro.db");
        let id = {
            let s = Store::open(&path).unwrap();
            let c = s.create_conversation("Persistente").unwrap();
            s.add_message(&c.id, Role::User, "Olá", MessageStatus::Complete)
                .unwrap();
            s.add_message(&c.id, Role::Assistant, "Oi!", MessageStatus::Complete)
                .unwrap();
            c.id
        };
        let s = Store::open(&path).unwrap();
        let list = s.list_conversations().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "Persistente");
        assert_eq!(s.list_messages(&id).unwrap().len(), 2);
    }

    #[test]
    fn assets_are_listed_per_conversation_and_cascade() {
        let s = Store::open_in_memory().unwrap();
        let a = s.create_conversation("A").unwrap();
        let b = s.create_conversation("B").unwrap();
        let x = s
            .add_asset(&a.id, None, "export.markdown", "/tmp/a.md")
            .unwrap();
        s.add_asset(&b.id, None, "export.json", "/tmp/b.json")
            .unwrap();
        assert_eq!(s.list_assets(Some(&a.id)).unwrap().len(), 1);
        assert_eq!(s.list_assets(None).unwrap().len(), 2);
        assert_eq!(s.get_asset(&x.id).unwrap().path, "/tmp/a.md");
        s.delete_conversation(&a.id).unwrap();
        assert!(matches!(s.get_asset(&x.id), Err(StoreError::NotFound(_))));
    }

    #[test]
    fn pending_executions_are_taken_once_and_recovered() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("T").unwrap();
        let u = s
            .add_message(
                &c.id,
                Role::User,
                "gere uma imagem",
                MessageStatus::Complete,
            )
            .unwrap();
        assert_eq!(s.pending_count_for_message(&u.id).unwrap(), 0);
        let p = s
            .add_pending(&c.id, &u.id, "IMAGE_GENERATION", "gere uma imagem")
            .unwrap();
        // The install loop guard sees that this message already waited.
        assert_eq!(s.pending_count_for_message(&u.id).unwrap(), 1);
        let n = s
            .add_message_with_meta(
                &c.id,
                Role::Notice,
                "x",
                MessageStatus::Complete,
                Some(serde_json::json!({"type": "installRequired"})),
            )
            .unwrap();
        s.set_pending_notice(&p.id, &n.id).unwrap();
        let taken = s.take_pending("IMAGE_GENERATION").unwrap();
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].notice_message_id.as_deref(), Some(n.id.as_str()));
        assert!(s.take_pending("IMAGE_GENERATION").unwrap().is_empty());
        // A crash while running puts it back in the queue.
        s.recover_interrupted().unwrap();
        assert_eq!(s.take_pending("IMAGE_GENERATION").unwrap().len(), 1);
        let msgs = s.list_messages(&c.id).unwrap();
        assert_eq!(msgs[1].meta.as_ref().unwrap()["type"], "installRequired");
    }

    #[test]
    fn audit_log_append_only() {
        let s = Store::open_in_memory().unwrap();
        s.audit("agent", "filesystem.delete", Some("/tmp/x"), "denied", None)
            .unwrap();
        let log = s.list_audit(10).unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].decision, "denied");
    }

    #[test]
    fn old_audit_rows_move_to_a_file_and_are_never_lost() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("auditoria");
        let s = Store::open_in_memory().unwrap();
        let old = |at: &str| {
            s.conn
                .execute(
                    "INSERT INTO audit_log (at, actor, action, target, decision)
                     VALUES (?1, 'agent', 'shell.execute', 'ls', 'allowed')",
                    [at],
                )
                .unwrap();
        };
        old("2025-12-30T10:00:00+00:00");
        old("2026-01-02T10:00:00+00:00");
        s.audit("user", "task.create", Some("nova"), "allowed", None)
            .unwrap();
        let limit = Utc::now() - chrono::Duration::days(AUDIT_KEPT_DAYS);

        // The file cannot be written: nothing leaves the database.
        std::fs::write(&folder, "not a folder").unwrap();
        assert!(s.archive_audit(limit, &folder).is_err());
        assert_eq!(s.list_audit(10).unwrap().len(), 3);
        std::fs::remove_file(&folder).unwrap();

        // Fixed dates: count from a day that is always after them.
        let limit = limit.max("2026-02-01T00:00:00Z".parse().unwrap());
        assert_eq!(s.archive_audit(limit, &folder).unwrap(), 2);
        let left = s.list_audit(10).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].target.as_deref(), Some("nova"));
        let read =
            |y: &str| std::fs::read_to_string(folder.join(format!("auditoria-{y}.jsonl"))).unwrap();
        let row: AuditEntry = serde_json::from_str(read("2025").trim()).unwrap();
        assert_eq!(row.action, "shell.execute");
        assert_eq!(read("2026").lines().count(), 1);

        // Later rows are added to the same file.
        old("2026-01-03T10:00:00+00:00");
        assert_eq!(s.archive_audit(limit, &folder).unwrap(), 1);
        assert_eq!(read("2026").lines().count(), 2);
        assert_eq!(s.archive_audit(limit, &folder).unwrap(), 0);
    }

    #[test]
    fn memories_dedupe_cap_and_forget() {
        let s = Store::open_in_memory().unwrap();
        let a = s.add_memory("  Meu nome é Lucas  ", None).unwrap();
        assert_eq!(a.content, "Meu nome é Lucas");
        let again = s.add_memory("meu nome é lucas", None).unwrap();
        assert_eq!(a.id, again.id, "no duplicates");
        s.add_memory("Prefiro respostas curtas", None).unwrap();
        assert!(s.add_memory("   ", None).is_err());
        assert_eq!(s.list_memories().unwrap().len(), 2);
        assert_eq!(s.forget_matching("respostas").unwrap(), 1);
        assert_eq!(s.list_memories().unwrap()[0].content, "Meu nome é Lucas");
        let long = "Meu nome é Lucas. ".repeat(40);
        assert!(s.add_memory(&long, None).is_err(), "too long");
        assert!(s.add_memory(&"x".repeat(600), None).is_err(), "degenerate");
        assert_eq!(s.list_memories().unwrap().len(), 1);
    }

    #[test]
    fn degenerate_text_is_not_a_memory() {
        for junk in [
            "",
            "   ",
            "xxxxxxxxxxxxxxxxxxxx",
            &"x".repeat(600),
            "x x x x x x x x x x",
            "abababababab",
            "!!!!!!!!!!",
            "1234567890",
            "12/12/2024 15:30",
            "Nome: aaaaaaaaaaaaaaaaaaaaaaaa",
            &"abc".repeat(160),
            &"teste ".repeat(80),
            &"ok sim ".repeat(10),
            &"Lucas ".repeat(5),
            &"meu nome ".repeat(20),
        ] {
            assert!(memory_problem(junk).is_some(), "{junk:?}");
            assert!(is_degenerate_memory(junk), "{junk:?}");
        }
        for fact in [
            "Meu nome é Lucas",
            "Prefiro respostas curtas",
            "Moro em Curitiba desde 2019",
            "Meu CEP é 80000-000",
            "Uso Windows 11",
            "Sou vegano",
            "Meu filho se chama Ana Ana",
            "Trabalho de segunda a sexta, das 9h às 18h, e almoço ao meio-dia",
            "Gosto de café, gosto de chá e gosto de suco de laranja",
        ] {
            assert_eq!(memory_problem(fact), None, "{fact}");
        }
        assert!(memory_problem(&"a".repeat(MEMORY_MAX_CHARS + 1)).is_some());
    }

    #[test]
    fn recovery_reopens_a_confirmation_card_cut_mid_job() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let u = s
            .add_message(
                &c.id,
                Role::User,
                "crie um vídeo de um gato",
                MessageStatus::Complete,
            )
            .unwrap();
        let p = s
            .add_pending(&c.id, &u.id, "MEDIA_CONFIRM", "crie um vídeo de um gato")
            .unwrap();
        let card = |status: &str| {
            s.add_message_with_meta(
                &c.id,
                Role::Notice,
                "x",
                MessageStatus::Complete,
                Some(serde_json::json!({"type": "confirmMedia", "pendingId": p.id, "status": status})),
            )
            .unwrap()
        };
        let cut = card("accepted");
        // Not the install loop guard's business.
        assert_eq!(s.pending_count_for_message(&u.id).unwrap(), 1);
        assert_eq!(
            s.pending_count_for_message_except(&u.id, "MEDIA_CONFIRM")
                .unwrap(),
            0
        );
        assert!(s.take_pending_by_id(&p.id).unwrap().is_some());
        s.recover_interrupted().unwrap();
        let got = s.get_message(&c.id, &cut.id).unwrap();
        assert_eq!(got.meta.unwrap()["status"], "waiting");
        // A card whose job finished stays as it is.
        s.set_pending_status(&p.id, PendingStatus::Done).unwrap();
        let done = card("accepted");
        s.recover_interrupted().unwrap();
        let got = s.get_message(&c.id, &done.id).unwrap();
        assert_eq!(got.meta.unwrap()["status"], "accepted");
    }

    #[test]
    fn recovery_closes_generating_cards() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("c").unwrap();
        let m = s
            .add_message_with_meta(
                &c.id,
                Role::Assistant,
                "",
                MessageStatus::Streaming,
                Some(serde_json::json!({"type": "image", "status": "generating"})),
            )
            .unwrap();
        s.recover_interrupted().unwrap();
        let got = s.get_message(&c.id, &m.id).unwrap();
        assert_eq!(got.status, MessageStatus::Cancelled);
        assert_eq!(got.meta.unwrap()["status"], "cancelled");
    }

    #[test]
    fn tasks_due_run_and_disable() {
        let s = Store::open_in_memory().unwrap();
        let past = Utc::now() - chrono::Duration::minutes(1);
        let t = s
            .add_task(
                "Água",
                "beber água",
                "reminder",
                &serde_json::json!({"kind": "every", "minutes": 60}),
                Some(past),
                None,
            )
            .unwrap();
        assert_eq!(s.due_tasks(Utc::now()).unwrap().len(), 1);
        let next = Utc::now() + chrono::Duration::hours(1);
        assert!(s.book_task_run(&t, Some(next)).unwrap());
        assert!(
            !s.book_task_run(&t, Some(next)).unwrap(),
            "one due time is booked once"
        );
        assert!(s.due_tasks(Utc::now()).unwrap().is_empty());
        let got = s.get_task(&t.id).unwrap();
        assert_eq!(got.run_count, 1);
        assert_eq!(got.last_status.as_deref(), Some(TASK_QUEUED));
        s.start_task_run(&t.id).unwrap();
        s.finish_task_status(&t.id, "ok").unwrap();
        let got = s.get_task(&t.id).unwrap();
        assert!(got.enabled, "there is a next run");
        assert!(s.book_task_run(&got, None).unwrap());
        assert!(
            s.get_task(&t.id).unwrap().enabled,
            "a one-shot can be paused while it runs"
        );
        s.finish_task_status(&t.id, "ok").unwrap();
        assert!(
            !s.get_task(&t.id).unwrap().enabled,
            "one-shot disables itself"
        );
        assert!(s.delete_task(&t.id).unwrap());
        assert!(s.list_tasks().unwrap().is_empty());
        assert!(!s.book_task_run(&got, None).unwrap(), "deleted meanwhile");
    }

    #[test]
    fn a_restart_requeues_waiting_tasks_and_flags_started_ones() {
        let s = Store::open_in_memory().unwrap();
        let past = Utc::now() - chrono::Duration::minutes(1);
        let tomorrow = Utc::now() + chrono::Duration::days(1);
        let task = |title: &str| {
            s.add_task(
                title,
                "resuma as notícias",
                "prompt",
                &serde_json::json!({"kind": "once"}),
                Some(past),
                None,
            )
            .unwrap()
        };
        let waiting = task("na fila");
        s.book_task_run(&waiting, None).unwrap();
        let started = task("começou");
        s.book_task_run(&started, None).unwrap();
        s.start_task_run(&started.id).unwrap();
        let daily = task("todo dia");
        s.book_task_run(&daily, Some(tomorrow)).unwrap();
        s.start_task_run(&daily.id).unwrap();
        let paused = task("pausada na fila");
        s.book_task_run(&paused, None).unwrap();
        s.set_task_enabled(&paused.id, false, None).unwrap();
        let done = task("feita");
        s.book_task_run(&done, None).unwrap();
        s.finish_task_status(&done.id, "ok").unwrap();

        assert_eq!(s.recover_tasks().unwrap(), (1, 3));
        let due = s.due_tasks(Utc::now()).unwrap();
        assert_eq!(due.len(), 1, "only the run that had not started");
        assert_eq!(due[0].id, waiting.id);
        assert_eq!(due[0].run_count, 0, "the cut booking does not count");
        let status = |t: &Task| s.get_task(&t.id).unwrap();
        assert_eq!(
            status(&started).last_status.as_deref(),
            Some(TASK_INTERRUPTED)
        );
        assert!(!status(&started).enabled);
        assert!(status(&daily).enabled, "tomorrow's run stays");
        assert_eq!(status(&daily).next_run, Some(tomorrow));
        assert!(!status(&paused).enabled);
        assert_eq!(status(&done).last_status.as_deref(), Some("ok"));

        // Closing again before it runs changes nothing.
        assert_eq!(s.recover_tasks().unwrap(), (0, 0));
        assert_eq!(s.due_tasks(Utc::now()).unwrap().len(), 1);
    }

    #[test]
    fn cloud_spend_survives_deleting_the_conversation() {
        let s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("Nuvem").unwrap();
        let other = s.create_conversation("Outra").unwrap();
        let use_ = |conv: &str, cost: f64, at: DateTime<Utc>| CloudUsage {
            conversation_id: conv.into(),
            message_id: None,
            model: "cloud:openrouter/deepseek/deepseek-v4-pro".into(),
            prompt_tokens: 100,
            completion_tokens: 20,
            cost_usd: cost,
            created_at: at,
        };
        let now = Utc::now();
        let yesterday = now - chrono::Duration::days(1);
        s.record_cloud_usage(&use_(&c.id, 0.25, now)).unwrap();
        s.record_cloud_usage(&use_(&c.id, 0.5, yesterday)).unwrap();
        s.record_cloud_usage(&use_(&other.id, 0.1, now)).unwrap();
        let today = now - chrono::Duration::hours(1);
        assert!((s.cloud_spend_since(today).unwrap() - 0.35).abs() < 1e-9);
        assert!((s.cloud_spend_for_conversation(&c.id).unwrap() - 0.75).abs() < 1e-9);
        s.delete_conversation(&c.id).unwrap();
        assert!((s.cloud_spend_since(today).unwrap() - 0.35).abs() < 1e-9);
        assert_eq!(s.cloud_spend_for_conversation("nada").unwrap(), 0.0);
    }
}
