// Applied in order; the index + 1 is the schema version (PRAGMA user_version).
// Never edit or reorder a released migration, append a new one instead.
pub(crate) const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;

-- data holds the conversation as returned by the server (JSON).
CREATE TABLE room (
    token TEXT PRIMARY KEY,
    last_activity INTEGER NOT NULL,
    local_read_marker INTEGER NOT NULL DEFAULT 0,
    data TEXT NOT NULL
) WITHOUT ROWID;
CREATE INDEX room_by_activity ON room (last_activity DESC);

CREATE TABLE message (
    room_token TEXT NOT NULL REFERENCES room (token) ON DELETE CASCADE,
    id INTEGER NOT NULL,
    reference_id TEXT,
    data TEXT NOT NULL,
    PRIMARY KEY (room_token, id)
) WITHOUT ROWID;
CREATE INDEX message_by_reference ON message (reference_id) WHERE reference_id IS NOT NULL;

-- Contiguous range of cached messages per room; anything outside it is unknown.
CREATE TABLE history_window (
    room_token TEXT PRIMARY KEY REFERENCES room (token) ON DELETE CASCADE,
    oldest_id INTEGER NOT NULL,
    newest_id INTEGER NOT NULL,
    complete INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;

CREATE TABLE outbox (
    local_id INTEGER PRIMARY KEY,
    room_token TEXT NOT NULL REFERENCES room (token) ON DELETE CASCADE,
    reference_id TEXT NOT NULL UNIQUE,
    message TEXT NOT NULL,
    reply_to INTEGER,
    silent INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE INDEX outbox_by_room ON outbox (room_token, local_id);
"#,
    r#"
-- Image previews of files shared in chats; the oldest used go first above a size limit.
CREATE TABLE preview (
    file_id TEXT NOT NULL,
    size INTEGER NOT NULL,
    etag TEXT NOT NULL,
    data BLOB NOT NULL,
    last_used INTEGER NOT NULL,
    PRIMARY KEY (file_id, size)
);
CREATE INDEX preview_by_use ON preview (last_used);
"#,
];
