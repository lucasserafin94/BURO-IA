//! Ordered, append-only schema migrations. Never edit a shipped migration;
//! add a new one. The index + 1 is stored in `PRAGMA user_version`.

pub const MIGRATIONS: &[&str] = &[
    // 1 — initial schema
    r#"
    CREATE TABLE conversations (
        id          TEXT PRIMARY KEY,
        title       TEXT NOT NULL,
        created_at  TEXT NOT NULL,
        updated_at  TEXT NOT NULL
    );
    CREATE INDEX idx_conversations_updated ON conversations(updated_at DESC);

    CREATE TABLE messages (
        id               TEXT PRIMARY KEY,
        conversation_id  TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        role             TEXT NOT NULL CHECK (role IN ('user','assistant','system','notice')),
        content          TEXT NOT NULL,
        status           TEXT NOT NULL CHECK (status IN ('complete','streaming','error','cancelled')),
        created_at       TEXT NOT NULL
    );
    CREATE INDEX idx_messages_conversation ON messages(conversation_id, created_at);

    CREATE TABLE attachments (
        id          TEXT PRIMARY KEY,
        message_id  TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
        kind        TEXT NOT NULL,
        path        TEXT NOT NULL,
        mime        TEXT,
        size        INTEGER,
        created_at  TEXT NOT NULL
    );

    CREATE TABLE executions (
        id                 TEXT PRIMARY KEY,
        message_id         TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
        plan               TEXT NOT NULL,
        model              TEXT,
        runtime            TEXT,
        locality           TEXT NOT NULL DEFAULT 'LOCAL',
        prompt_tokens      INTEGER,
        completion_tokens  INTEGER,
        latency_ms         INTEGER,
        first_token_ms     INTEGER,
        error              TEXT,
        created_at         TEXT NOT NULL
    );
    CREATE INDEX idx_executions_message ON executions(message_id);

    CREATE TABLE tool_calls (
        id            TEXT PRIMARY KEY,
        execution_id  TEXT NOT NULL REFERENCES executions(id) ON DELETE CASCADE,
        name          TEXT NOT NULL,
        arguments     TEXT NOT NULL,
        result        TEXT,
        status        TEXT NOT NULL,
        created_at    TEXT NOT NULL
    );

    CREATE TABLE generated_assets (
        id               TEXT PRIMARY KEY,
        conversation_id  TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        message_id       TEXT REFERENCES messages(id) ON DELETE SET NULL,
        kind             TEXT NOT NULL,
        path             TEXT NOT NULL,
        created_at       TEXT NOT NULL
    );

    CREATE TABLE settings (
        key    TEXT PRIMARY KEY,
        value  TEXT NOT NULL
    );

    CREATE TABLE hardware_profiles (
        id           INTEGER PRIMARY KEY AUTOINCREMENT,
        profile      TEXT NOT NULL,
        detected_at  TEXT NOT NULL
    );

    CREATE TABLE audit_log (
        id        INTEGER PRIMARY KEY AUTOINCREMENT,
        at        TEXT NOT NULL,
        actor     TEXT NOT NULL,
        action    TEXT NOT NULL,
        target    TEXT,
        decision  TEXT NOT NULL,
        details   TEXT
    );
    "#,
    // 2 — structured message payloads + resumable requests
    r#"
    ALTER TABLE messages ADD COLUMN meta TEXT;

    CREATE TABLE pending_executions (
        id                 TEXT PRIMARY KEY,
        conversation_id    TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        user_message_id    TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
        notice_message_id  TEXT REFERENCES messages(id) ON DELETE SET NULL,
        capability         TEXT NOT NULL,
        text               TEXT NOT NULL,
        status             TEXT NOT NULL,
        created_at         TEXT NOT NULL
    );
    CREATE INDEX idx_pending_capability ON pending_executions(capability, status);
    "#,
    // 3 — long-term memory the user asked BURO to keep
    r#"
    CREATE TABLE memories (
        id                      TEXT PRIMARY KEY,
        content                 TEXT NOT NULL,
        source_conversation_id  TEXT REFERENCES conversations(id) ON DELETE SET NULL,
        created_at              TEXT NOT NULL
    );
    "#,
    // 4 — scheduled tasks and reminders
    r#"
    CREATE TABLE tasks (
        id               TEXT PRIMARY KEY,
        title            TEXT NOT NULL,
        body             TEXT NOT NULL,
        kind             TEXT NOT NULL,
        schedule         TEXT NOT NULL,
        next_run         TEXT,
        enabled          INTEGER NOT NULL DEFAULT 1,
        conversation_id  TEXT REFERENCES conversations(id) ON DELETE SET NULL,
        created_at       TEXT NOT NULL,
        last_run         TEXT,
        last_status      TEXT,
        run_count        INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX idx_tasks_next ON tasks(enabled, next_run);
    "#,
    // 5 — ordered event log per conversation (remote devices resume by seq)
    r#"
    CREATE TABLE conversation_events (
        conversation_id  TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        seq              INTEGER NOT NULL,
        kind             TEXT NOT NULL,
        message_id       TEXT,
        body             TEXT NOT NULL,
        created_at       TEXT NOT NULL,
        PRIMARY KEY (conversation_id, seq)
    );
    "#,
    // 6 — context compaction: old messages summarized for the prompt, per
    // model of the conversation (`member`); the messages themselves stay
    r#"
    CREATE TABLE context_compactions (
        id                  TEXT PRIMARY KEY,
        conversation_id     TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        member              TEXT NOT NULL,
        model               TEXT,
        through_message_id  TEXT NOT NULL,
        message_count       INTEGER NOT NULL,
        summary             TEXT NOT NULL,
        tokens_before       INTEGER NOT NULL,
        tokens_after        INTEGER NOT NULL,
        automatic           INTEGER NOT NULL DEFAULT 0,
        notice_message_id   TEXT,
        created_at          TEXT NOT NULL,
        undone_at           TEXT
    );
    CREATE INDEX idx_compactions_conversation ON context_compactions(conversation_id, member, created_at);
    "#,
    // 7 — cloud models (F12): cost of each answer, and a spending log that
    // outlives deleted conversations so the daily limit cannot be dodged
    r#"
    ALTER TABLE executions ADD COLUMN cost_usd REAL;
    CREATE TABLE cloud_usage (
        id                 TEXT PRIMARY KEY,
        conversation_id    TEXT NOT NULL,
        message_id         TEXT,
        model              TEXT NOT NULL,
        prompt_tokens      INTEGER NOT NULL,
        completion_tokens  INTEGER NOT NULL,
        cost_usd           REAL NOT NULL,
        created_at         TEXT NOT NULL
    );
    CREATE INDEX idx_cloud_usage_day ON cloud_usage(created_at);
    CREATE INDEX idx_cloud_usage_conversation ON cloud_usage(conversation_id);
    "#,
    // 8 — Guru (F13): a team of models per conversation, and "só local"
    r#"
    CREATE TABLE conversation_team (
        conversation_id  TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        alias            TEXT NOT NULL,
        model            TEXT NOT NULL,
        role             TEXT NOT NULL,
        position         INTEGER NOT NULL,
        PRIMARY KEY (conversation_id, alias)
    );
    CREATE TABLE conversation_flags (
        conversation_id  TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
        local_only       INTEGER NOT NULL DEFAULT 0
    );
    "#,
    // 9 — code projects: the folder a conversation works in
    r#"
    ALTER TABLE conversation_flags ADD COLUMN project_folder TEXT;
    "#,
    // 10 — keep branches linked to the conversation they were copied from.
    r#"
    ALTER TABLE conversations ADD COLUMN parent_id TEXT REFERENCES conversations(id) ON DELETE SET NULL;
    CREATE INDEX idx_conversations_parent ON conversations(parent_id);
    "#,
    // 11 — answer versions: what followed a question before "Regenerar" or
    // "Editar". Kept out of `messages`, so nothing that reads a conversation
    // has to leave it out. `message_id` (the question) is no reference: the
    // question may itself be inside a version of an earlier one.
    r#"
    CREATE TABLE message_versions (
        id               TEXT PRIMARY KEY,
        conversation_id  TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        message_id       TEXT NOT NULL,
        position         INTEGER NOT NULL,
        question         TEXT NOT NULL,
        turn             TEXT NOT NULL,
        redoing          INTEGER NOT NULL DEFAULT 0,
        created_at       TEXT NOT NULL,
        UNIQUE (message_id, position)
    );
    CREATE INDEX idx_versions_conversation ON message_versions(conversation_id);
    CREATE INDEX idx_versions_redoing ON message_versions(message_id) WHERE redoing = 1;

    CREATE TABLE message_version_files (
        version_id       TEXT NOT NULL REFERENCES message_versions(id) ON DELETE CASCADE,
        conversation_id  TEXT NOT NULL,
        kind             TEXT NOT NULL CHECK (kind IN ('attachment','asset')),
        path             TEXT NOT NULL
    );
    CREATE INDEX idx_version_files_version ON message_version_files(version_id);
    CREATE INDEX idx_version_files_conversation ON message_version_files(conversation_id);
    CREATE INDEX idx_version_files_path ON message_version_files(path);

    -- Every file a conversation still needs, on screen or in a version.
    CREATE VIEW conversation_files AS
        SELECT m.conversation_id AS conversation_id, 'attachment' AS kind, a.path AS path
        FROM attachments a JOIN messages m ON m.id = a.message_id
        UNION ALL
        SELECT conversation_id, 'asset', path FROM generated_assets
        UNION ALL
        SELECT conversation_id, kind, path FROM message_version_files;
    "#,
    // 12 — search without accents, and the indexes that were missing. The
    // text of a message is searched once it is final. The triggers keep the
    // search right whatever changes the row, cascades included.
    // `Store::index_messages` fills it with what is already there.
    r#"
    CREATE INDEX idx_attachments_message ON attachments(message_id);
    CREATE INDEX idx_attachments_path ON attachments(path);
    CREATE INDEX idx_assets_conversation ON generated_assets(conversation_id, created_at);
    CREATE INDEX idx_assets_created ON generated_assets(created_at);
    CREATE INDEX idx_assets_message ON generated_assets(message_id);
    CREATE INDEX idx_assets_path ON generated_assets(path);
    CREATE INDEX idx_pending_message ON pending_executions(user_message_id);
    CREATE INDEX idx_pending_notice ON pending_executions(notice_message_id);
    CREATE INDEX idx_events_message ON conversation_events(conversation_id, message_id);

    CREATE VIRTUAL TABLE title_search USING fts5(title, tokenize = 'unicode61 remove_diacritics 2');
    CREATE TRIGGER title_search_added AFTER INSERT ON conversations BEGIN
        INSERT INTO title_search (rowid, title) VALUES (NEW.rowid, NEW.title);
    END;
    CREATE TRIGGER title_search_changed AFTER UPDATE OF title ON conversations BEGIN
        DELETE FROM title_search WHERE rowid = OLD.rowid;
        INSERT INTO title_search (rowid, title) VALUES (NEW.rowid, NEW.title);
    END;
    CREATE TRIGGER title_search_removed AFTER DELETE ON conversations BEGIN
        DELETE FROM title_search WHERE rowid = OLD.rowid;
    END;

    -- The reasoning before an answer is folded on screen: a match there
    -- would lead to a message that does not show it.
    CREATE VIEW searchable_messages AS
        SELECT rowid AS row, CASE
                 WHEN ltrim(content, char(9, 10, 13, 32)) NOT LIKE '<think>%' THEN content
                 WHEN instr(content, '</think>') = 0 THEN ''
                 ELSE substr(content, instr(content, '</think>') + 8)
               END AS content
        FROM messages WHERE status != 'streaming' AND role != 'system';
    CREATE VIRTUAL TABLE message_search USING fts5(content, tokenize = 'unicode61 remove_diacritics 2');
    CREATE TRIGGER message_search_added AFTER INSERT ON messages WHEN NEW.status != 'streaming' BEGIN
        INSERT INTO message_search (rowid, content)
        SELECT row, content FROM searchable_messages WHERE row = NEW.rowid;
    END;
    CREATE TRIGGER message_search_changed AFTER UPDATE OF content, status ON messages
    WHEN NEW.status != 'streaming' OR OLD.status != 'streaming' BEGIN
        DELETE FROM message_search WHERE rowid = OLD.rowid;
        INSERT INTO message_search (rowid, content)
        SELECT row, content FROM searchable_messages WHERE row = NEW.rowid;
    END;
    CREATE TRIGGER message_search_removed AFTER DELETE ON messages BEGIN
        DELETE FROM message_search WHERE rowid = OLD.rowid;
    END;
    "#,
    // 13: what a folder task already saw in its folder (see `Store::task_watch`).
    "ALTER TABLE tasks ADD COLUMN watch TEXT;",
];

/// The part of migration 12 that reads every message (see
/// `Store::index_messages`). The partial indexes are what each start looks
/// for: answers and cards the last close cut.
pub const INDEX_MESSAGES: &str = r#"
    CREATE INDEX IF NOT EXISTS idx_messages_streaming ON messages(status) WHERE status = 'streaming';
    CREATE INDEX IF NOT EXISTS idx_messages_card ON messages(json_extract(meta, '$.status'))
        WHERE meta IS NOT NULL AND json_valid(meta);
    CREATE INDEX IF NOT EXISTS idx_executions_runtime ON executions(runtime, created_at);
    DELETE FROM title_search;
    INSERT INTO title_search (rowid, title) SELECT rowid, title FROM conversations;
    DELETE FROM message_search;
    INSERT INTO message_search (rowid, content) SELECT row, content FROM searchable_messages;
"#;
