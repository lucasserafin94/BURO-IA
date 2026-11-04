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
    // 3 — local document index for retrieval
    r#"
    CREATE TABLE conversation_documents (
        id               TEXT PRIMARY KEY,
        conversation_id  TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        name             TEXT NOT NULL,
        kind             TEXT NOT NULL,
        path             TEXT NOT NULL,
        size             INTEGER NOT NULL,
        status           TEXT NOT NULL CHECK (status IN ('indexing','ready','error','cancelled','waiting_model')),
        error            TEXT,
        chunk_count      INTEGER NOT NULL DEFAULT 0,
        embed_model      TEXT,
        embed_runtime    TEXT,
        embed_dim        INTEGER,
        truncated        INTEGER NOT NULL DEFAULT 0,
        created_at       TEXT NOT NULL
    );
    CREATE INDEX idx_documents_conversation ON conversation_documents(conversation_id, created_at);
    CREATE INDEX idx_documents_status ON conversation_documents(status);

    CREATE TABLE document_chunks (
        id               TEXT PRIMARY KEY,
        document_id      TEXT NOT NULL REFERENCES conversation_documents(id) ON DELETE CASCADE,
        conversation_id  TEXT NOT NULL,
        ordinal          INTEGER NOT NULL,
        text             TEXT NOT NULL,
        embedding        BLOB NOT NULL,
        created_at       TEXT NOT NULL
    );
    CREATE INDEX idx_chunks_document ON document_chunks(document_id, ordinal);
    CREATE INDEX idx_chunks_conversation ON document_chunks(conversation_id);
    "#,
];
