use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};
use talk_api::{Message, Room};

use crate::key::{DatabaseKey, random_hex};
use crate::schema::MIGRATIONS;
use crate::{Result, StoreError};

#[derive(Debug, Clone)]
pub struct CachedRoom {
    pub room: Room,
    // Highest message the user has read on this device; the server value can lag
    // behind or go backwards, so the effective marker is the maximum of both.
    pub local_read_marker: i64,
}

impl CachedRoom {
    pub fn read_marker(&self) -> i64 {
        self.local_read_marker.max(self.room.last_read_message)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryWindow {
    pub oldest_id: i64,
    pub newest_id: i64,
    // True once the server reported that nothing older exists.
    pub complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboxState {
    Pending,
    Sending,
    Failed,
}

impl OutboxState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Sending => "sending",
            Self::Failed => "failed",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "sending" => Self::Sending,
            "failed" => Self::Failed,
            _ => Self::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxEntry {
    pub local_id: i64,
    pub room_token: String,
    pub reference_id: String,
    pub message: String,
    pub reply_to: Option<i64>,
    pub silent: bool,
    pub state: OutboxState,
    pub attempts: i64,
    pub created_at: i64,
}

// Synchronous access to the encrypted cache. Methods do not open transactions of
// their own; Store wraps every batch of writes in one.
pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &Path, key: &DatabaseKey) -> Result<Self> {
        let conn = Connection::open(path)?;
        let db = Self::unlock(conn, key)?;
        db.conn.pragma_update(None, "journal_mode", "WAL")?;
        // Durable enough for a cache that can be refetched, and far fewer fsyncs.
        db.conn.pragma_update(None, "synchronous", "NORMAL")?;
        db.migrate()?;
        Ok(db)
    }

    // Second connection for reads while the writer holds a transaction (WAL).
    pub fn open_read_only(path: &Path, key: &DatabaseKey) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Self::unlock(conn, key)
    }

    fn unlock(conn: Connection, key: &DatabaseKey) -> Result<Self> {
        conn.pragma_update(None, "key", key.pragma_value().as_str())?;
        // SQLCipher only notices a wrong key on the first read.
        let check = conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()));
        match check {
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::NotADatabase => {
                return Err(StoreError::WrongKey);
            }
            other => other?,
        }
        conn.pragma_update(None, "foreign_keys", true)?;
        Ok(Self { conn })
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        let known = MIGRATIONS.len() as i64;
        if version > known {
            return Err(StoreError::SchemaTooNew { found: version });
        }
        for (index, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = self.conn.unchecked_transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", index as i64 + 1)?;
            tx.commit()?;
        }
        Ok(())
    }

    // Preview of a file at an edge length, if cached for this file version (etag);
    // marks it as used now.
    pub fn preview(
        &self,
        file_id: &str,
        size: u32,
        etag: &str,
        now: i64,
    ) -> Result<Option<Vec<u8>>> {
        let data: Option<Vec<u8>> = self
            .conn
            .prepare_cached(
                "SELECT data FROM preview WHERE file_id = ?1 AND size = ?2 AND etag = ?3",
            )?
            .query_row(params![file_id, size, etag], |r| r.get(0))
            .optional()?;
        if data.is_some() {
            self.conn
                .prepare_cached(
                    "UPDATE preview SET last_used = ?3 WHERE file_id = ?1 AND size = ?2",
                )?
                .execute(params![file_id, size, now])?;
        }
        Ok(data)
    }

    // Stores a preview and drops the least recently used ones above `budget` bytes.
    pub fn store_preview(
        &self,
        file_id: &str,
        size: u32,
        etag: &str,
        data: &[u8],
        now: i64,
        budget: i64,
    ) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT OR REPLACE INTO preview (file_id, size, etag, data, last_used)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?
            .execute(params![file_id, size, etag, data, now])?;
        self.conn
            .prepare_cached(
                "DELETE FROM preview WHERE rowid IN (
                     SELECT rowid FROM (
                         SELECT rowid, SUM(length(data)) OVER (
                             ORDER BY last_used DESC, rowid DESC
                         ) AS running
                         FROM preview
                     ) WHERE running > ?1
                 )",
            )?
            .execute([budget])?;
        Ok(())
    }

    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }

    pub(crate) fn execute_batch(&self, sql: &str) -> Result<()> {
        Ok(self.conn.execute_batch(sql)?)
    }

    pub(crate) fn is_autocommit(&self) -> bool {
        self.conn.is_autocommit()
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .prepare_cached("SELECT value FROM meta WHERE key = ?1")?
            .query_row([key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn
            .prepare_cached("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)")?
            .execute([key, value])?;
        Ok(())
    }

    pub fn upsert_rooms(&self, rooms: &[Room]) -> Result<()> {
        let mut statement = self.conn.prepare_cached(
            "INSERT INTO room (token, last_activity, data) VALUES (?1, ?2, ?3)
             ON CONFLICT (token) DO UPDATE SET
                 last_activity = excluded.last_activity, data = excluded.data",
        )?;
        for room in rooms {
            let data = serde_json::to_string(room)?;
            statement.execute(params![room.token, room.last_activity, data])?;
        }
        Ok(())
    }

    // Full room list from the server: rooms missing from it were left or deleted,
    // and their messages go with them. Rooms with queued outgoing messages stay until
    // the user has seen those messages fail and discarded them.
    pub fn replace_rooms(&self, rooms: &[Room]) -> Result<()> {
        self.upsert_rooms(rooms)?;
        let tokens = serde_json::to_string(&rooms.iter().map(|r| &r.token).collect::<Vec<_>>())?;
        self.conn
            .prepare_cached(
                "DELETE FROM room WHERE token NOT IN (SELECT value FROM json_each(?1))
                 AND token NOT IN (SELECT room_token FROM outbox)",
            )?
            .execute([tokens])?;
        Ok(())
    }

    pub fn rooms(&self) -> Result<Vec<CachedRoom>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT data, local_read_marker FROM room ORDER BY last_activity DESC, token",
        )?;
        let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))?;
        rows.map(|row| {
            let (data, local_read_marker) = row?;
            Ok(CachedRoom {
                room: serde_json::from_str(&data)?,
                local_read_marker,
            })
        })
        .collect()
    }

    pub fn room(&self, token: &str) -> Result<Option<CachedRoom>> {
        let row: Option<(String, i64)> = self
            .conn
            .prepare_cached("SELECT data, local_read_marker FROM room WHERE token = ?1")?
            .query_row([token], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        row.map(|(data, local_read_marker)| {
            Ok(CachedRoom {
                room: serde_json::from_str(&data)?,
                local_read_marker,
            })
        })
        .transpose()
    }

    pub fn mark_read_locally(&self, token: &str, message_id: i64) -> Result<()> {
        self.conn
            .prepare_cached(
                "UPDATE room SET local_read_marker = max(local_read_marker, ?2) WHERE token = ?1",
            )?
            .execute(params![token, message_id])?;
        Ok(())
    }

    // Before "mark as unread": the local marker must not push the old position again.
    // The server's marker (part of the room data) counts from then on.
    pub fn reset_local_read_marker(&self, token: &str) -> Result<()> {
        self.conn
            .prepare_cached("UPDATE room SET local_read_marker = 0 WHERE token = ?1")?
            .execute([token])?;
        Ok(())
    }

    // Inserts or updates (edits, deletions, reactions) messages of a cached room.
    // Outbox entries whose reference id arrived from the server are done.
    pub fn store_messages(&self, token: &str, messages: &[Message]) -> Result<()> {
        let mut insert = self.conn.prepare_cached(
            "INSERT INTO message (room_token, id, reference_id, data) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (room_token, id) DO UPDATE SET
                 reference_id = excluded.reference_id, data = excluded.data",
        )?;
        let mut confirm = self
            .conn
            .prepare_cached("DELETE FROM outbox WHERE room_token = ?1 AND reference_id = ?2")?;
        for message in messages {
            let reference_id = Some(message.reference_id.as_str()).filter(|r| !r.is_empty());
            let data = serde_json::to_string(message)?;
            insert.execute(params![token, message.id, reference_id, data])?;
            if let Some(reference_id) = reference_id {
                confirm.execute(params![token, reference_id])?;
            }
        }
        Ok(())
    }

    // Up to `limit` messages older than `before` (or the newest ones), oldest first.
    pub fn messages(&self, token: &str, before: Option<i64>, limit: u32) -> Result<Vec<Message>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT data FROM message WHERE room_token = ?1 AND id < ?2 ORDER BY id DESC LIMIT ?3",
        )?;
        let rows = statement.query_map(params![token, before.unwrap_or(i64::MAX), limit], |r| {
            r.get::<_, String>(0)
        })?;
        let mut messages = rows
            .map(|data| Ok(serde_json::from_str(&data?)?))
            .collect::<Result<Vec<Message>>>()?;
        messages.reverse();
        Ok(messages)
    }

    pub fn messages_after(&self, token: &str, after: i64, limit: u32) -> Result<Vec<Message>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT data FROM message WHERE room_token = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
        )?;
        let rows = statement.query_map(params![token, after, limit], |r| r.get::<_, String>(0))?;
        rows.map(|data| Ok(serde_json::from_str(&data?)?)).collect()
    }

    pub fn history_window(&self, token: &str) -> Result<Option<HistoryWindow>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT oldest_id, newest_id, complete FROM history_window WHERE room_token = ?1",
            )?
            .query_row([token], |r| {
                Ok(HistoryWindow {
                    oldest_id: r.get(0)?,
                    newest_id: r.get(1)?,
                    complete: r.get(2)?,
                })
            })
            .optional()?)
    }

    pub fn set_history_window(&self, token: &str, window: HistoryWindow) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT OR REPLACE INTO history_window (room_token, oldest_id, newest_id, complete)
                 VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![
                token,
                window.oldest_id,
                window.newest_id,
                window.complete
            ])?;
        Ok(())
    }

    // Used when the gap to the server became too large to fill; the outbox stays.
    pub fn forget_history(&self, token: &str) -> Result<()> {
        self.conn
            .prepare_cached("DELETE FROM message WHERE room_token = ?1")?
            .execute([token])?;
        self.conn
            .prepare_cached("DELETE FROM history_window WHERE room_token = ?1")?
            .execute([token])?;
        Ok(())
    }

    pub fn enqueue(
        &self,
        token: &str,
        message: &str,
        reply_to: Option<i64>,
        silent: bool,
    ) -> Result<OutboxEntry> {
        // Talk accepts any reference id up to 64 characters; the docs suggest a SHA-256
        // sized random value.
        let reference_id = random_hex(32)?;
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        self.conn
            .prepare_cached(
                "INSERT INTO outbox (room_token, reference_id, message, reply_to, silent, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(params![
                token,
                reference_id,
                message,
                reply_to,
                silent,
                created_at
            ])?;
        Ok(OutboxEntry {
            local_id: self.conn.last_insert_rowid(),
            room_token: token.to_owned(),
            reference_id,
            message: message.to_owned(),
            reply_to,
            silent,
            state: OutboxState::Pending,
            attempts: 0,
            created_at,
        })
    }

    // All unsent messages in creation order, optionally of one room.
    pub fn outbox(&self, token: Option<&str>) -> Result<Vec<OutboxEntry>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT local_id, room_token, reference_id, message, reply_to, silent, state,
                    attempts, created_at
             FROM outbox WHERE ?1 IS NULL OR room_token = ?1 ORDER BY local_id",
        )?;
        let rows = statement.query_map([token], |r| {
            Ok(OutboxEntry {
                local_id: r.get(0)?,
                room_token: r.get(1)?,
                reference_id: r.get(2)?,
                message: r.get(3)?,
                reply_to: r.get(4)?,
                silent: r.get(5)?,
                state: OutboxState::parse(&r.get::<_, String>(6)?),
                attempts: r.get(7)?,
                created_at: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_outbox_state(&self, local_id: i64, state: OutboxState) -> Result<()> {
        let attempt = i64::from(state == OutboxState::Sending);
        self.conn
            .prepare_cached(
                "UPDATE outbox SET state = ?2, attempts = attempts + ?3 WHERE local_id = ?1",
            )?
            .execute(params![local_id, state.as_str(), attempt])?;
        Ok(())
    }

    pub fn remove_from_outbox(&self, local_id: i64) -> Result<()> {
        self.conn
            .prepare_cached("DELETE FROM outbox WHERE local_id = ?1")?
            .execute([local_id])?;
        Ok(())
    }
}
