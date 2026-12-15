// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-device SQLite cache (ADR-0013): threads, messages, attachments,
//! contacts, media index and transfer history at
//! `$XDG_DATA_HOME/tether/devices/<id>/cache.db`. Binary payloads live as
//! files under the cache directory and are referenced by path.
//!
//! The schema is versioned with `PRAGMA user_version`; [`Db::open`] migrates
//! step by step (v1: Milestone 2 tables; v2: `call_log`, Milestone 3; v3: `apps`,
//! Milestone 4.2).

use std::path::Path;

use anyhow::Context;
use rusqlite::{params, Connection, OptionalExtension, Row};
use tether_proto::v1::{self as pb};
use tracing::info;

/// Current schema version.
pub const SCHEMA_VERSION: i32 = 3;

/// One SQLite connection (wrap in a mutex; `Connection` is `Send` but not `Sync`).
pub struct Db {
    conn: Connection,
}

/// A conversation row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadRow {
    pub thread_id: String,
    pub addresses: Vec<String>,
    pub snippet: String,
    pub date_ms: u64,
    pub message_count: u32,
    pub archived: bool,
    pub last_message_id: String,
    /// Desktop-local unread count.
    pub unread_count: u32,
}

/// A message row with its attachments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageRow {
    pub id: String,
    pub thread_id: String,
    pub addresses: Vec<String>,
    pub body: String,
    pub date_ms: u64,
    /// `inbox|sent|draft|outbox|failed|queued`.
    pub kind: String,
    pub read: bool,
    pub sub_id: i32,
    pub mms: bool,
    pub subject: String,
    pub pending: bool,
    pub attachments: Vec<AttachmentRow>,
}

/// An MMS part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentRow {
    pub part_id: String,
    pub message_id: String,
    pub mime: String,
    pub size: u64,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub path: String,
}

/// Per-thread sync progress.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThreadSync {
    /// Oldest `date_ms` fetched so far (0 = nothing yet).
    pub oldest_ms: u64,
    /// The beginning of the thread has been reached.
    pub complete: bool,
}

/// A cached contact.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContactRow {
    pub uid: String,
    pub version: u64,
    pub display_name: String,
    /// `(type, number)`.
    pub phones: Vec<(String, String)>,
    /// `(type, email)`.
    pub emails: Vec<(String, String)>,
    pub photo_path: String,
    pub starred: bool,
}

/// A gallery item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaRow {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub date_ms: u64,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub album: String,
    /// `image|video|screenshot|all`.
    pub kind: String,
    pub orientation: u32,
    pub thumb_path: String,
}

/// `MessageType` as the lowercase D-Bus string.
pub fn message_type_str(t: i32) -> &'static str {
    match pb::MessageType::try_from(t) {
        Ok(pb::MessageType::Inbox) => "inbox",
        Ok(pb::MessageType::Sent) => "sent",
        Ok(pb::MessageType::Draft) => "draft",
        Ok(pb::MessageType::Outbox) => "outbox",
        Ok(pb::MessageType::Failed) => "failed",
        Ok(pb::MessageType::Queued) => "queued",
        _ => "inbox",
    }
}

/// `MediaKind` as the lowercase D-Bus string.
pub fn media_kind_str(k: i32) -> &'static str {
    match pb::MediaKind::try_from(k) {
        Ok(pb::MediaKind::Image) => "image",
        Ok(pb::MediaKind::Video) => "video",
        Ok(pb::MediaKind::Screenshot) => "screenshot",
        _ => "all",
    }
}

/// Parse the lowercase D-Bus string back into `MediaKind`.
pub fn media_kind_from_str(s: &str) -> pb::MediaKind {
    match s {
        "image" => pb::MediaKind::Image,
        "video" => pb::MediaKind::Video,
        "screenshot" => pb::MediaKind::Screenshot,
        _ => pb::MediaKind::All,
    }
}

fn json_list(v: &[String]) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

fn parse_list(s: &str) -> Vec<String> {
    serde_json::from_str(s).unwrap_or_default()
}

impl Db {
    /// Open (creating directories and the file) and migrate.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    /// In-memory database (tests).
    #[cfg(test)]
    pub fn open_memory() -> anyhow::Result<Self> {
        let db = Self {
            conn: Connection::open_in_memory()?,
        };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> anyhow::Result<()> {
        let version: i32 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version < 1 {
            self.conn.execute_batch(
                r#"
                CREATE TABLE IF NOT EXISTS threads(
                    thread_id TEXT PRIMARY KEY,
                    addresses TEXT NOT NULL DEFAULT '[]',
                    snippet TEXT NOT NULL DEFAULT '',
                    date_ms INTEGER NOT NULL DEFAULT 0,
                    phone_unread INTEGER NOT NULL DEFAULT 0,
                    message_count INTEGER NOT NULL DEFAULT 0,
                    archived INTEGER NOT NULL DEFAULT 0,
                    last_message_id TEXT NOT NULL DEFAULT ''
                );
                CREATE TABLE IF NOT EXISTS thread_sync(
                    thread_id TEXT PRIMARY KEY,
                    oldest_ms INTEGER NOT NULL DEFAULT 0,
                    complete INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS messages(
                    id TEXT PRIMARY KEY,
                    thread_id TEXT NOT NULL,
                    addresses TEXT NOT NULL DEFAULT '[]',
                    body TEXT NOT NULL DEFAULT '',
                    date_ms INTEGER NOT NULL DEFAULT 0,
                    type TEXT NOT NULL DEFAULT 'inbox',
                    phone_read INTEGER NOT NULL DEFAULT 0,
                    read_local INTEGER NOT NULL DEFAULT 0,
                    sub_id INTEGER NOT NULL DEFAULT -1,
                    mms INTEGER NOT NULL DEFAULT 0,
                    subject TEXT NOT NULL DEFAULT '',
                    pending INTEGER NOT NULL DEFAULT 0
                );
                CREATE INDEX IF NOT EXISTS messages_thread_date ON messages(thread_id, date_ms DESC);
                CREATE INDEX IF NOT EXISTS messages_date ON messages(date_ms DESC);
                CREATE TABLE IF NOT EXISTS attachments(
                    part_id TEXT PRIMARY KEY,
                    message_id TEXT NOT NULL,
                    mime TEXT NOT NULL DEFAULT '',
                    size INTEGER NOT NULL DEFAULT 0,
                    name TEXT NOT NULL DEFAULT '',
                    width INTEGER NOT NULL DEFAULT 0,
                    height INTEGER NOT NULL DEFAULT 0,
                    path TEXT NOT NULL DEFAULT ''
                );
                CREATE INDEX IF NOT EXISTS attachments_message ON attachments(message_id);
                CREATE TABLE IF NOT EXISTS contacts(
                    uid TEXT PRIMARY KEY,
                    version INTEGER NOT NULL DEFAULT 0,
                    display_name TEXT NOT NULL DEFAULT '',
                    photo_path TEXT NOT NULL DEFAULT '',
                    starred INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS contact_phones(
                    uid TEXT NOT NULL,
                    type TEXT NOT NULL DEFAULT '',
                    number TEXT NOT NULL,
                    digits TEXT NOT NULL DEFAULT ''
                );
                CREATE INDEX IF NOT EXISTS contact_phones_uid ON contact_phones(uid);
                CREATE TABLE IF NOT EXISTS contact_emails(
                    uid TEXT NOT NULL,
                    type TEXT NOT NULL DEFAULT '',
                    email TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS contact_emails_uid ON contact_emails(uid);
                CREATE TABLE IF NOT EXISTS media_items(
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL DEFAULT '',
                    mime TEXT NOT NULL DEFAULT '',
                    date_ms INTEGER NOT NULL DEFAULT 0,
                    size INTEGER NOT NULL DEFAULT 0,
                    width INTEGER NOT NULL DEFAULT 0,
                    height INTEGER NOT NULL DEFAULT 0,
                    duration_ms INTEGER NOT NULL DEFAULT 0,
                    album TEXT NOT NULL DEFAULT '',
                    kind TEXT NOT NULL DEFAULT 'image',
                    orientation INTEGER NOT NULL DEFAULT 0,
                    thumb_path TEXT NOT NULL DEFAULT ''
                );
                CREATE INDEX IF NOT EXISTS media_items_date ON media_items(date_ms DESC);
                CREATE TABLE IF NOT EXISTS transfers(
                    transfer_id TEXT PRIMARY KEY,
                    started_ms INTEGER NOT NULL DEFAULT 0,
                    json TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS kv(key TEXT PRIMARY KEY, value TEXT NOT NULL);
                "#,
            )?;
            self.conn.pragma_update(None, "user_version", 1)?;
            info!("cache schema created (v1)");
        }
        if version < 2 {
            self.conn.execute_batch(
                r#"
                CREATE TABLE IF NOT EXISTS call_log(
                    id TEXT PRIMARY KEY,
                    number TEXT NOT NULL DEFAULT '',
                    name TEXT NOT NULL DEFAULT '',
                    type INTEGER NOT NULL DEFAULT 0,
                    date_ms INTEGER NOT NULL DEFAULT 0,
                    duration_s INTEGER NOT NULL DEFAULT 0,
                    sub_id INTEGER NOT NULL DEFAULT -1,
                    is_new INTEGER NOT NULL DEFAULT 0
                );
                CREATE INDEX IF NOT EXISTS call_log_date ON call_log(date_ms DESC);
                "#,
            )?;
            self.conn.pragma_update(None, "user_version", 2)?;
            info!("cache schema migrated to v2 (call log)");
        }
        if version < 3 {
            self.conn.execute_batch(
                r#"
                CREATE TABLE IF NOT EXISTS apps(
                    package TEXT PRIMARY KEY,
                    label TEXT NOT NULL DEFAULT '',
                    icon_hash TEXT NOT NULL DEFAULT '',
                    system INTEGER NOT NULL DEFAULT 0,
                    updated_ms INTEGER NOT NULL DEFAULT 0,
                    position INTEGER NOT NULL DEFAULT 0
                );
                "#,
            )?;
            self.conn
                .pragma_update(None, "user_version", SCHEMA_VERSION)?;
            info!("cache schema migrated to v{SCHEMA_VERSION} (apps)");
        }
        Ok(())
    }

    // ----- apps (M4.2) -----------------------------------------------------

    /// Replace the app list with the phone's (kept in the phone's order).
    pub fn replace_apps(&self, apps: &[pb::AppInfo]) -> anyhow::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM apps", [])?;
        {
            let mut ins = tx.prepare_cached(
                "INSERT OR REPLACE INTO apps(package, label, icon_hash, system, updated_ms, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (i, a) in apps.iter().enumerate() {
                if a.package.is_empty() {
                    continue;
                }
                ins.execute(rusqlite::params![
                    a.package,
                    a.label,
                    a.icon_hash,
                    a.system,
                    a.updated_ms as i64,
                    i as i64
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The cached app list in the phone's order.
    pub fn apps(&self) -> anyhow::Result<Vec<pb::AppInfo>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT package, label, icon_hash, system, updated_ms FROM apps ORDER BY position",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(pb::AppInfo {
                package: r.get(0)?,
                label: r.get(1)?,
                icon_hash: r.get(2)?,
                system: r.get(3)?,
                updated_ms: r.get::<_, i64>(4)? as u64,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    // ----- call log --------------------------------------------------------

    /// Insert or update call log entries; returns how many ids were new.
    pub fn upsert_call_log(&self, entries: &[pb::CallLogEntry]) -> anyhow::Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let mut added = 0;
        {
            let mut exists = tx.prepare_cached("SELECT 1 FROM call_log WHERE id = ?1")?;
            let mut upsert = tx.prepare_cached(
                "INSERT INTO call_log(id, number, name, type, date_ms, duration_s, sub_id, is_new)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET number = excluded.number, name = excluded.name,
                   type = excluded.type, date_ms = excluded.date_ms, duration_s = excluded.duration_s,
                   sub_id = excluded.sub_id, is_new = excluded.is_new",
            )?;
            for e in entries {
                if e.id.is_empty() {
                    continue;
                }
                if !exists.exists(params![e.id])? {
                    added += 1;
                }
                upsert.execute(params![
                    e.id,
                    e.number,
                    e.name,
                    e.r#type,
                    e.date_ms as i64,
                    e.duration_s,
                    e.sub_id,
                    e.new
                ])?;
            }
        }
        tx.commit()?;
        Ok(added)
    }

    /// Newest first; `before_ms = 0` = newest page; `before_ms` is exclusive
    /// here (the D-Bus `GetCallLog` pages by the last row's date and id).
    pub fn call_log(&self, before_ms: u64, limit: u32) -> anyhow::Result<Vec<pb::CallLogEntry>> {
        let limit = if limit == 0 { -1 } else { limit as i64 };
        let before = if before_ms == 0 {
            i64::MAX
        } else {
            before_ms as i64
        };
        let mut st = self.conn.prepare_cached(
            "SELECT id, number, name, type, date_ms, duration_s, sub_id, is_new FROM call_log
             WHERE date_ms < ?1 ORDER BY date_ms DESC, CAST(id AS INTEGER) DESC, id DESC LIMIT ?2",
        )?;
        let rows = st
            .query_map(params![before, limit], |r| {
                Ok(pb::CallLogEntry {
                    id: r.get(0)?,
                    number: r.get(1)?,
                    name: r.get(2)?,
                    r#type: r.get(3)?,
                    date_ms: r.get::<_, i64>(4)? as u64,
                    duration_s: r.get(5)?,
                    sub_id: r.get(6)?,
                    new: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// `(newest, oldest)` cached call date, `(0, 0)` when empty.
    pub fn call_log_bounds(&self) -> anyhow::Result<(u64, u64)> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(date_ms), 0), COALESCE(MIN(date_ms), 0) FROM call_log",
            [],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
        )?)
    }

    /// Number of cached call log entries.
    pub fn call_log_len(&self) -> anyhow::Result<u64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM call_log", [], |r| r.get::<_, i64>(0))?
            as u64)
    }

    /// Unseen missed calls: `MISSED`, flagged new by the phone and newer than
    /// the desktop's `seen_ms` mark.
    pub fn missed_calls_since(&self, seen_ms: u64) -> anyhow::Result<u32> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM call_log WHERE type = ?1 AND is_new = 1 AND date_ms > ?2",
            params![pb::CallLogType::Missed as i32, seen_ms as i64],
            |r| r.get::<_, i64>(0),
        )? as u32)
    }

    // ----- threads ---------------------------------------------------------

    /// Insert or update a thread from the phone's `Conversation`.
    pub fn upsert_thread(&self, c: &pb::Conversation) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO threads(thread_id, addresses, snippet, date_ms, phone_unread, message_count, archived, last_message_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(thread_id) DO UPDATE SET addresses = excluded.addresses, snippet = excluded.snippet,
               date_ms = excluded.date_ms, phone_unread = excluded.phone_unread, message_count = excluded.message_count,
               archived = excluded.archived, last_message_id = excluded.last_message_id",
            params![
                c.thread_id,
                json_list(&c.addresses),
                c.snippet,
                c.date_ms as i64,
                c.unread_count,
                c.message_count,
                c.archived,
                c.last_message_id
            ],
        )?;
        Ok(())
    }

    /// Make sure a thread row exists and reflects `m` as its latest message
    /// (used for live pushes about threads the list has not reported yet).
    pub fn touch_thread_with_message(&self, m: &pb::Message) -> anyhow::Result<()> {
        let snippet: String = m.body.chars().take(200).collect();
        self.conn.execute(
            "INSERT INTO threads(thread_id, addresses, snippet, date_ms, message_count, last_message_id)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)
             ON CONFLICT(thread_id) DO UPDATE SET
               snippet = CASE WHEN excluded.date_ms >= threads.date_ms THEN excluded.snippet ELSE threads.snippet END,
               last_message_id = CASE WHEN excluded.date_ms >= threads.date_ms THEN excluded.last_message_id ELSE threads.last_message_id END,
               date_ms = MAX(threads.date_ms, excluded.date_ms),
               addresses = CASE WHEN threads.addresses = '[]' THEN excluded.addresses ELSE threads.addresses END,
               message_count = (SELECT COUNT(*) FROM messages WHERE thread_id = threads.thread_id)",
            params![
                m.thread_id,
                json_list(&m.addresses),
                snippet,
                m.date_ms as i64,
                m.id
            ],
        )?;
        Ok(())
    }

    fn thread_from_row(&self, r: &Row<'_>) -> rusqlite::Result<ThreadRow> {
        let thread_id: String = r.get(0)?;
        let unread_count: u32 = self.conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE thread_id = ?1 AND type = 'inbox' AND read_local = 0 AND pending = 0",
            params![thread_id],
            |r| r.get(0),
        )?;
        Ok(ThreadRow {
            thread_id,
            addresses: parse_list(&r.get::<_, String>(1)?),
            snippet: r.get(2)?,
            date_ms: r.get::<_, i64>(3)? as u64,
            message_count: r.get::<_, i64>(4)?.max(0) as u32,
            archived: r.get::<_, i64>(5)? != 0,
            last_message_id: r.get(6)?,
            unread_count,
        })
    }

    /// Threads newest first; `limit = 0` = all.
    pub fn threads(&self, limit: u32, offset: u32) -> anyhow::Result<Vec<ThreadRow>> {
        let lim = if limit == 0 { -1 } else { limit as i64 };
        let mut st = self.conn.prepare(
            "SELECT thread_id, addresses, snippet, date_ms, message_count, archived, last_message_id
             FROM threads ORDER BY date_ms DESC LIMIT ?1 OFFSET ?2",
        )?;
        let rows = st
            .query_map(params![lim, offset as i64], |r| self.thread_from_row(r))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// One thread.
    pub fn thread(&self, thread_id: &str) -> anyhow::Result<Option<ThreadRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT thread_id, addresses, snippet, date_ms, message_count, archived, last_message_id
                 FROM threads WHERE thread_id = ?1",
                params![thread_id],
                |r| self.thread_from_row(r),
            )
            .optional()?)
    }

    /// Thread whose address set equals `addresses` (exact normalised match done by the caller).
    pub fn thread_ids_and_addresses(&self) -> anyhow::Result<Vec<(String, Vec<String>)>> {
        let mut st = self
            .conn
            .prepare("SELECT thread_id, addresses FROM threads")?;
        let rows = st
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, parse_list(&r.get::<_, String>(1)?)))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Newest `date_ms` of any real (non-pending) message, 0 if none.
    pub fn newest_message_date(&self) -> anyhow::Result<u64> {
        let v: Option<i64> = self.conn.query_row(
            "SELECT MAX(date_ms) FROM messages WHERE pending = 0",
            [],
            |r| r.get(0),
        )?;
        Ok(v.unwrap_or(0).max(0) as u64)
    }

    /// `(count, newest date_ms)` of cached messages in a thread.
    pub fn thread_stats(&self, thread_id: &str) -> anyhow::Result<(u32, u64)> {
        let (count, newest): (i64, Option<i64>) = self.conn.query_row(
            "SELECT COUNT(*), MAX(date_ms) FROM messages WHERE thread_id = ?1 AND pending = 0",
            params![thread_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((count.max(0) as u32, newest.unwrap_or(0).max(0) as u64))
    }

    /// Sync progress of a thread.
    pub fn thread_sync(&self, thread_id: &str) -> anyhow::Result<ThreadSync> {
        Ok(self
            .conn
            .query_row(
                "SELECT oldest_ms, complete FROM thread_sync WHERE thread_id = ?1",
                params![thread_id],
                |r| {
                    Ok(ThreadSync {
                        oldest_ms: r.get::<_, i64>(0)?.max(0) as u64,
                        complete: r.get::<_, i64>(1)? != 0,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Record sync progress of a thread.
    pub fn set_thread_sync(&self, thread_id: &str, sync: ThreadSync) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO thread_sync(thread_id, oldest_ms, complete) VALUES (?1, ?2, ?3)
             ON CONFLICT(thread_id) DO UPDATE SET oldest_ms = excluded.oldest_ms, complete = excluded.complete",
            params![thread_id, sync.oldest_ms as i64, sync.complete],
        )?;
        Ok(())
    }

    /// Desktop-local: mark every message of a thread read. Returns rows changed.
    pub fn mark_thread_read(&self, thread_id: &str) -> anyhow::Result<usize> {
        Ok(self.conn.execute(
            "UPDATE messages SET read_local = 1 WHERE thread_id = ?1 AND read_local = 0",
            params![thread_id],
        )?)
    }

    // ----- messages --------------------------------------------------------

    /// Insert or update a message from the wire. Returns `true` when the
    /// message was not cached before. `read_local` of an existing row is kept;
    /// a new row starts as read when the phone says so or it is not inbound.
    pub fn upsert_message(&self, m: &pb::Message) -> anyhow::Result<bool> {
        let existed: bool = self
            .conn
            .query_row(
                "SELECT 1 FROM messages WHERE id = ?1",
                params![m.id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        let kind = message_type_str(m.r#type);
        let initial_read = m.read || kind != "inbox";
        self.conn.execute(
            "INSERT INTO messages(id, thread_id, addresses, body, date_ms, type, phone_read, read_local, sub_id, mms, subject, pending)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0)
             ON CONFLICT(id) DO UPDATE SET thread_id = excluded.thread_id, addresses = excluded.addresses,
               body = excluded.body, date_ms = excluded.date_ms, type = excluded.type, phone_read = excluded.phone_read,
               sub_id = excluded.sub_id, mms = excluded.mms, subject = excluded.subject, pending = 0",
            params![
                m.id,
                m.thread_id,
                json_list(&m.addresses),
                m.body,
                m.date_ms as i64,
                kind,
                m.read,
                initial_read,
                m.sub_id,
                m.mms,
                m.subject
            ],
        )?;
        for a in &m.attachments {
            if a.part_id.is_empty() {
                continue;
            }
            self.conn.execute(
                "INSERT INTO attachments(part_id, message_id, mime, size, name, width, height)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(part_id) DO UPDATE SET message_id = excluded.message_id, mime = excluded.mime,
                   size = excluded.size, name = excluded.name, width = excluded.width, height = excluded.height",
                params![
                    a.part_id,
                    m.id,
                    a.mime,
                    a.size as i64,
                    a.name,
                    a.width,
                    a.height
                ],
            )?;
        }
        Ok(!existed)
    }

    /// Insert a placeholder for a message this desktop is sending.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_pending(
        &self,
        request_id: &str,
        thread_id: &str,
        addresses: &[String],
        body: &str,
        sub_id: i32,
        mms: bool,
        date_ms: u64,
    ) -> anyhow::Result<String> {
        let id = format!("pending:{request_id}");
        self.conn.execute(
            "INSERT OR REPLACE INTO messages(id, thread_id, addresses, body, date_ms, type, phone_read, read_local, sub_id, mms, subject, pending)
             VALUES (?1, ?2, ?3, ?4, ?5, 'outbox', 1, 1, ?6, ?7, '', 1)",
            params![id, thread_id, json_list(addresses), body, date_ms as i64, sub_id, mms],
        )?;
        Ok(id)
    }

    /// Mark a pending placeholder failed (or delete it when `delete`).
    pub fn finish_pending(&self, request_id: &str, ok: bool) -> anyhow::Result<Option<MessageRow>> {
        let id = format!("pending:{request_id}");
        if ok {
            self.delete_message(&id)?;
            return Ok(None);
        }
        self.conn.execute(
            "UPDATE messages SET type = 'failed', pending = 0 WHERE id = ?1",
            params![id],
        )?;
        self.message(&id)
    }

    /// Delete a message and its attachments. Returns whether it existed.
    pub fn delete_message(&self, id: &str) -> anyhow::Result<bool> {
        self.conn
            .execute("DELETE FROM attachments WHERE message_id = ?1", params![id])?;
        Ok(self
            .conn
            .execute("DELETE FROM messages WHERE id = ?1", params![id])?
            > 0)
    }

    fn message_from_row(&self, r: &Row<'_>) -> rusqlite::Result<MessageRow> {
        let id: String = r.get(0)?;
        let attachments = self.attachments_of(&id)?;
        Ok(MessageRow {
            id,
            thread_id: r.get(1)?,
            addresses: parse_list(&r.get::<_, String>(2)?),
            body: r.get(3)?,
            date_ms: r.get::<_, i64>(4)?.max(0) as u64,
            kind: r.get(5)?,
            read: r.get::<_, i64>(6)? != 0,
            sub_id: r.get(7)?,
            mms: r.get::<_, i64>(8)? != 0,
            subject: r.get(9)?,
            pending: r.get::<_, i64>(10)? != 0,
            attachments,
        })
    }

    fn attachments_of(&self, message_id: &str) -> rusqlite::Result<Vec<AttachmentRow>> {
        let mut st = self.conn.prepare_cached(
            "SELECT part_id, message_id, mime, size, name, width, height, path FROM attachments WHERE message_id = ?1 ORDER BY part_id",
        )?;
        let rows = st
            .query_map(params![message_id], |r| {
                Ok(AttachmentRow {
                    part_id: r.get(0)?,
                    message_id: r.get(1)?,
                    mime: r.get(2)?,
                    size: r.get::<_, i64>(3)?.max(0) as u64,
                    name: r.get(4)?,
                    width: r.get::<_, i64>(5)?.max(0) as u32,
                    height: r.get::<_, i64>(6)?.max(0) as u32,
                    path: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    const MESSAGE_COLS: &'static str =
        "id, thread_id, addresses, body, date_ms, type, read_local, sub_id, mms, subject, pending";

    /// One message.
    pub fn message(&self, id: &str) -> anyhow::Result<Option<MessageRow>> {
        let sql = format!("SELECT {} FROM messages WHERE id = ?1", Self::MESSAGE_COLS);
        Ok(self
            .conn
            .query_row(&sql, params![id], |r| self.message_from_row(r))
            .optional()?)
    }

    /// SIM (`sub_id`) of the newest message of a thread that names one.
    pub fn thread_sim(&self, thread_id: &str) -> anyhow::Result<Option<i32>> {
        if thread_id.is_empty() {
            return Ok(None);
        }
        Ok(self
            .conn
            .query_row(
                "SELECT sub_id FROM messages WHERE thread_id = ?1 AND sub_id >= 0 AND pending = 0
                 ORDER BY date_ms DESC, id DESC LIMIT 1",
                params![thread_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Messages of a thread, newest first, older than `before_ms` (0 = newest page).
    pub fn messages(
        &self,
        thread_id: &str,
        before_ms: u64,
        limit: u32,
    ) -> anyhow::Result<Vec<MessageRow>> {
        let before = if before_ms == 0 {
            i64::MAX
        } else {
            before_ms as i64
        };
        let lim = if limit == 0 { -1 } else { limit as i64 };
        let sql = format!(
            "SELECT {} FROM messages WHERE thread_id = ?1 AND date_ms < ?2 ORDER BY date_ms DESC, id DESC LIMIT ?3",
            Self::MESSAGE_COLS
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st
            .query_map(params![thread_id, before, lim], |r| {
                self.message_from_row(r)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Case-insensitive substring search over bodies, newest first.
    pub fn search_messages(&self, query: &str, limit: u32) -> anyhow::Result<Vec<MessageRow>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = format!(
            "%{}%",
            q.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let lim = if limit == 0 { 100 } else { limit as i64 };
        let sql = format!(
            "SELECT {} FROM messages WHERE body LIKE ?1 ESCAPE '\\' ORDER BY date_ms DESC LIMIT ?2",
            Self::MESSAGE_COLS
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st
            .query_map(params![pattern, lim], |r| self.message_from_row(r))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Record the cached file of an attachment.
    pub fn set_attachment_path(&self, part_id: &str, path: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE attachments SET path = ?2 WHERE part_id = ?1",
            params![part_id, path],
        )?;
        Ok(())
    }

    /// One attachment.
    pub fn attachment(&self, part_id: &str) -> anyhow::Result<Option<AttachmentRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT part_id, message_id, mime, size, name, width, height, path FROM attachments WHERE part_id = ?1",
                params![part_id],
                |r| {
                    Ok(AttachmentRow {
                        part_id: r.get(0)?,
                        message_id: r.get(1)?,
                        mime: r.get(2)?,
                        size: r.get::<_, i64>(3)?.max(0) as u64,
                        name: r.get(4)?,
                        width: r.get::<_, i64>(5)?.max(0) as u32,
                        height: r.get::<_, i64>(6)?.max(0) as u32,
                        path: r.get(7)?,
                    })
                },
            )
            .optional()?)
    }

    // ----- contacts --------------------------------------------------------

    /// `(uid, version)` of every cached contact, for `ContactsRequest.known`.
    pub fn known_contacts(&self) -> anyhow::Result<Vec<(String, u64)>> {
        let mut st = self.conn.prepare("SELECT uid, version FROM contacts")?;
        let rows = st
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u64))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Insert or replace a contact and its phones/emails.
    pub fn upsert_contact(&self, c: &ContactRow) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO contacts(uid, version, display_name, photo_path, starred) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(uid) DO UPDATE SET version = excluded.version, display_name = excluded.display_name,
               photo_path = excluded.photo_path, starred = excluded.starred",
            params![c.uid, c.version as i64, c.display_name, c.photo_path, c.starred],
        )?;
        self.conn
            .execute("DELETE FROM contact_phones WHERE uid = ?1", params![c.uid])?;
        self.conn
            .execute("DELETE FROM contact_emails WHERE uid = ?1", params![c.uid])?;
        for (t, n) in &c.phones {
            self.conn.execute(
                "INSERT INTO contact_phones(uid, type, number, digits) VALUES (?1, ?2, ?3, ?4)",
                params![c.uid, t, n, crate::features::contacts::normalize_phone(n)],
            )?;
        }
        for (t, e) in &c.emails {
            self.conn.execute(
                "INSERT INTO contact_emails(uid, type, email) VALUES (?1, ?2, ?3)",
                params![c.uid, t, e],
            )?;
        }
        Ok(())
    }

    /// Remove a contact. Returns its photo path (for cleanup) if it existed.
    pub fn delete_contact(&self, uid: &str) -> anyhow::Result<Option<String>> {
        let photo: Option<String> = self
            .conn
            .query_row(
                "SELECT photo_path FROM contacts WHERE uid = ?1",
                params![uid],
                |r| r.get(0),
            )
            .optional()?;
        self.conn
            .execute("DELETE FROM contact_phones WHERE uid = ?1", params![uid])?;
        self.conn
            .execute("DELETE FROM contact_emails WHERE uid = ?1", params![uid])?;
        self.conn
            .execute("DELETE FROM contacts WHERE uid = ?1", params![uid])?;
        Ok(photo)
    }

    /// All contacts sorted by display name (case-insensitive).
    pub fn contacts(&self) -> anyhow::Result<Vec<ContactRow>> {
        let mut st = self.conn.prepare(
            "SELECT uid, version, display_name, photo_path, starred FROM contacts ORDER BY display_name COLLATE NOCASE",
        )?;
        let mut rows = st
            .query_map([], |r| {
                Ok(ContactRow {
                    uid: r.get(0)?,
                    version: r.get::<_, i64>(1)?.max(0) as u64,
                    display_name: r.get(2)?,
                    photo_path: r.get(3)?,
                    starred: r.get::<_, i64>(4)? != 0,
                    phones: Vec::new(),
                    emails: Vec::new(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut ph = self
            .conn
            .prepare("SELECT type, number FROM contact_phones WHERE uid = ?1")?;
        let mut em = self
            .conn
            .prepare("SELECT type, email FROM contact_emails WHERE uid = ?1")?;
        for c in &mut rows {
            c.phones = ph
                .query_map(params![c.uid], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            c.emails = em
                .query_map(params![c.uid], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
        }
        Ok(rows)
    }

    // ----- media index -----------------------------------------------------

    /// Insert or update a gallery item (keeps a cached thumbnail path).
    pub fn upsert_media_item(&self, m: &pb::MediaItem) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO media_items(id, name, mime, date_ms, size, width, height, duration_ms, album, kind, orientation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, mime = excluded.mime, date_ms = excluded.date_ms,
               size = excluded.size, width = excluded.width, height = excluded.height, duration_ms = excluded.duration_ms,
               album = excluded.album, kind = excluded.kind, orientation = excluded.orientation",
            params![
                m.id,
                m.name,
                m.mime,
                m.date_ms as i64,
                m.size as i64,
                m.width,
                m.height,
                m.duration_ms as i64,
                m.album,
                media_kind_str(m.kind),
                m.orientation
            ],
        )?;
        Ok(())
    }

    fn media_from_row(r: &Row<'_>) -> rusqlite::Result<MediaRow> {
        Ok(MediaRow {
            id: r.get(0)?,
            name: r.get(1)?,
            mime: r.get(2)?,
            date_ms: r.get::<_, i64>(3)?.max(0) as u64,
            size: r.get::<_, i64>(4)?.max(0) as u64,
            width: r.get::<_, i64>(5)?.max(0) as u32,
            height: r.get::<_, i64>(6)?.max(0) as u32,
            duration_ms: r.get::<_, i64>(7)?.max(0) as u64,
            album: r.get(8)?,
            kind: r.get(9)?,
            orientation: r.get::<_, i64>(10)?.max(0) as u32,
            thumb_path: r.get(11)?,
        })
    }

    const MEDIA_COLS: &'static str =
        "id, name, mime, date_ms, size, width, height, duration_ms, album, kind, orientation, thumb_path";

    /// Items newest first. `kind = "all"` and `album = ""` disable the filters.
    /// `before_ms` is inclusive (like the phone's `MediaQuery`), so items that
    /// share the boundary timestamp are never skipped; callers de-duplicate by id.
    pub fn media_items(
        &self,
        kind: &str,
        limit: u32,
        before_ms: u64,
        album: &str,
    ) -> anyhow::Result<Vec<MediaRow>> {
        let before = if before_ms == 0 {
            i64::MAX
        } else {
            before_ms as i64
        };
        let lim = if limit == 0 {
            500
        } else {
            limit.min(5000) as i64
        };
        let kind_filter = if kind == "all" || kind.is_empty() {
            String::new()
        } else {
            kind.to_string()
        };
        let sql = format!(
            "SELECT {} FROM media_items WHERE date_ms <= ?1 AND (?2 = '' OR kind = ?2) AND (?3 = '' OR album = ?3)
             ORDER BY date_ms DESC, id DESC LIMIT ?4",
            Self::MEDIA_COLS
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st
            .query_map(
                params![before, kind_filter, album, lim],
                Self::media_from_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// One item.
    pub fn media_item(&self, id: &str) -> anyhow::Result<Option<MediaRow>> {
        let sql = format!("SELECT {} FROM media_items WHERE id = ?1", Self::MEDIA_COLS);
        Ok(self
            .conn
            .query_row(&sql, params![id], Self::media_from_row)
            .optional()?)
    }

    /// Remove items.
    pub fn delete_media_items(&self, ids: &[String]) -> anyhow::Result<usize> {
        let mut n = 0;
        for id in ids {
            n += self
                .conn
                .execute("DELETE FROM media_items WHERE id = ?1", params![id])?;
        }
        Ok(n)
    }

    /// Record a cached thumbnail.
    pub fn set_thumb_path(&self, id: &str, path: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE media_items SET thumb_path = ?2 WHERE id = ?1",
            params![id, path],
        )?;
        Ok(())
    }

    /// Distinct album names, sorted.
    pub fn albums(&self) -> anyhow::Result<Vec<String>> {
        let mut st = self.conn.prepare(
            "SELECT DISTINCT album FROM media_items WHERE album <> '' ORDER BY album COLLATE NOCASE",
        )?;
        let rows = st
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // ----- transfers and kv -----------------------------------------------

    /// Store a transfer record (JSON blob chosen by the files feature).
    pub fn upsert_transfer(
        &self,
        transfer_id: &str,
        started_ms: u64,
        json: &str,
    ) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO transfers(transfer_id, started_ms, json) VALUES (?1, ?2, ?3)
             ON CONFLICT(transfer_id) DO UPDATE SET started_ms = excluded.started_ms, json = excluded.json",
            params![transfer_id, started_ms as i64, json],
        )?;
        self.conn.execute(
            "DELETE FROM transfers WHERE transfer_id NOT IN (SELECT transfer_id FROM transfers ORDER BY started_ms DESC LIMIT 20)",
            [],
        )?;
        Ok(())
    }

    /// Most recent transfer records (JSON), newest first.
    pub fn recent_transfers(&self, limit: u32) -> anyhow::Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare("SELECT json FROM transfers ORDER BY started_ms DESC LIMIT ?1")?;
        let rows = st
            .query_map(params![limit as i64], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Read a key.
    pub fn kv_get(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM kv WHERE key = ?1", params![key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Write a key.
    pub fn kv_set(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT INTO kv(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, thread: &str, date: u64, t: pb::MessageType, read: bool) -> pb::Message {
        pb::Message {
            id: id.into(),
            thread_id: thread.into(),
            addresses: vec!["+1 555 123 4567".into()],
            body: format!("body {id}"),
            date_ms: date,
            r#type: t as i32,
            read,
            sub_id: 1,
            attachments: vec![],
            mms: false,
            subject: String::new(),
        }
    }

    #[test]
    fn thread_sim_is_the_newest_known_one() {
        let db = Db::open_memory().unwrap();
        assert_eq!(db.thread_sim("t").unwrap(), None);
        let mut a = msg("1", "t", 100, pb::MessageType::Inbox, true);
        a.sub_id = 2;
        let mut b = msg("2", "t", 200, pb::MessageType::Sent, true);
        b.sub_id = 5;
        // The newest one does not say which SIM it used.
        let mut c = msg("3", "t", 300, pb::MessageType::Inbox, true);
        c.sub_id = -1;
        for m in [&a, &b, &c] {
            db.upsert_message(m).unwrap();
        }
        assert_eq!(db.thread_sim("t").unwrap(), Some(5));
        assert_eq!(db.thread_sim("other").unwrap(), None);
        assert_eq!(db.thread_sim("").unwrap(), None);
    }

    #[test]
    fn schema_version_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("devices").join("x").join("cache.db");
        {
            let db = Db::open(&path).unwrap();
            db.kv_set("a", "1").unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.kv_get("a").unwrap().as_deref(), Some("1"));
        let v: i32 = db
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
    }

    #[test]
    fn apps_are_replaced_and_keep_their_order() {
        let db = Db::open_memory().unwrap();
        assert!(db.apps().unwrap().is_empty());
        let app = |package: &str, label: &str, system: bool| pb::AppInfo {
            package: package.into(),
            label: label.into(),
            icon_hash: "ab".repeat(32),
            system,
            updated_ms: 9,
        };
        db.replace_apps(&[
            app("org.b", "Alpha", false),
            app("org.a", "Beta", true),
            app("", "ignored", false),
        ])
        .unwrap();
        let apps = db.apps().unwrap();
        assert_eq!(
            apps.iter().map(|a| a.package.as_str()).collect::<Vec<_>>(),
            vec!["org.b", "org.a"]
        );
        assert!(apps[1].system && !apps[0].system);
        assert_eq!(apps[0].updated_ms, 9);
        db.replace_apps(&[app("org.c", "Gamma", false)]).unwrap();
        assert_eq!(db.apps().unwrap().len(), 1);
    }

    #[test]
    fn migrates_v1_cache_to_call_log_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        {
            // A Milestone 2 cache: v1 tables only, with data.
            let db = Db::open(&path).unwrap();
            db.kv_set("messages.last_sync_ms", "42").unwrap();
            db.conn
                .execute_batch("DROP TABLE call_log; DROP TABLE apps; PRAGMA user_version = 1;")
                .unwrap();
        }
        let db = Db::open(&path).unwrap();
        let v: i32 = db
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert!(db.apps().unwrap().is_empty());
        assert_eq!(
            db.kv_get("messages.last_sync_ms").unwrap().as_deref(),
            Some("42"),
            "v1 data survives"
        );
        assert_eq!(db.call_log_len().unwrap(), 0);
        db.upsert_call_log(&[pb::CallLogEntry {
            id: "1".into(),
            date_ms: 5,
            ..Default::default()
        }])
        .unwrap();
        assert_eq!(db.call_log_bounds().unwrap(), (5, 5));
    }

    #[test]
    fn threads_messages_and_unread() {
        let db = Db::open_memory().unwrap();
        db.upsert_thread(&pb::Conversation {
            thread_id: "7".into(),
            addresses: vec!["+15551234567".into()],
            snippet: "hi".into(),
            date_ms: 3000,
            unread_count: 9,
            message_count: 3,
            archived: false,
            last_message_id: "sms:3".into(),
        })
        .unwrap();
        assert!(db
            .upsert_message(&msg("sms:1", "7", 1000, pb::MessageType::Inbox, true))
            .unwrap());
        assert!(db
            .upsert_message(&msg("sms:2", "7", 2000, pb::MessageType::Sent, false))
            .unwrap());
        assert!(db
            .upsert_message(&msg("sms:3", "7", 3000, pb::MessageType::Inbox, false))
            .unwrap());
        assert!(!db
            .upsert_message(&msg("sms:3", "7", 3000, pb::MessageType::Inbox, false))
            .unwrap());
        assert_eq!(db.newest_message_date().unwrap(), 3000);
        assert_eq!(db.thread_stats("7").unwrap(), (3, 3000));

        let t = db.threads(0, 0).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].unread_count, 1, "only sms:3 is unread locally");
        assert_eq!(t[0].message_count, 3);

        let page = db.messages("7", 0, 2).unwrap();
        assert_eq!(
            page.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["sms:3", "sms:2"]
        );
        let older = db.messages("7", 2000, 10).unwrap();
        assert_eq!(older.len(), 1);
        assert_eq!(older[0].id, "sms:1");
        assert_eq!(older[0].kind, "inbox");
        assert!(older[0].read);

        assert_eq!(db.mark_thread_read("7").unwrap(), 1);
        assert_eq!(db.threads(0, 0).unwrap()[0].unread_count, 0);

        // Re-upserting keeps the local read flag.
        db.upsert_message(&msg("sms:3", "7", 3000, pb::MessageType::Inbox, false))
            .unwrap();
        assert!(db.message("sms:3").unwrap().unwrap().read);

        assert_eq!(db.search_messages("body sms:2", 10).unwrap().len(), 1);
        assert!(db.search_messages("%", 10).unwrap().is_empty());
        assert!(db.delete_message("sms:1").unwrap());
        assert!(!db.delete_message("sms:1").unwrap());
    }

    #[test]
    fn pending_placeholder_lifecycle() {
        let db = Db::open_memory().unwrap();
        let id = db
            .insert_pending(
                "r1",
                "7",
                &["+15551234567".into()],
                "hello",
                -1,
                false,
                5000,
            )
            .unwrap();
        assert_eq!(id, "pending:r1");
        let row = db.message(&id).unwrap().unwrap();
        assert!(row.pending && row.kind == "outbox" && row.read);
        assert_eq!(
            db.newest_message_date().unwrap(),
            0,
            "pending rows are not sync anchors"
        );
        let failed = db.finish_pending("r1", false).unwrap().unwrap();
        assert_eq!(failed.kind, "failed");
        assert!(!failed.pending);
        db.insert_pending("r2", "7", &[], "x", -1, false, 1)
            .unwrap();
        assert!(db.finish_pending("r2", true).unwrap().is_none());
        assert!(db.message("pending:r2").unwrap().is_none());
    }

    #[test]
    fn attachments_and_sync_state() {
        let db = Db::open_memory().unwrap();
        let mut m = msg("mms:1", "7", 100, pb::MessageType::Inbox, false);
        m.mms = true;
        m.attachments.push(pb::Attachment {
            part_id: "p1".into(),
            mime: "image/jpeg".into(),
            size: 10,
            name: "a.jpg".into(),
            width: 4,
            height: 3,
        });
        db.upsert_message(&m).unwrap();
        let row = db.message("mms:1").unwrap().unwrap();
        assert_eq!(row.attachments.len(), 1);
        assert_eq!(row.attachments[0].path, "");
        db.set_attachment_path("p1", "/tmp/a.jpg").unwrap();
        assert_eq!(db.attachment("p1").unwrap().unwrap().path, "/tmp/a.jpg");
        assert_eq!(db.thread_sync("7").unwrap(), ThreadSync::default());
        db.set_thread_sync(
            "7",
            ThreadSync {
                oldest_ms: 100,
                complete: true,
            },
        )
        .unwrap();
        assert!(db.thread_sync("7").unwrap().complete);
        db.touch_thread_with_message(&m).unwrap();
        assert_eq!(db.thread("7").unwrap().unwrap().snippet, "body mms:1");
    }

    #[test]
    fn contacts_media_transfers() {
        let db = Db::open_memory().unwrap();
        db.upsert_contact(&ContactRow {
            uid: "u1".into(),
            version: 3,
            display_name: "Zed".into(),
            phones: vec![("cell".into(), "+1 (555) 123-4567".into())],
            emails: vec![("home".into(), "z@example.org".into())],
            photo_path: String::new(),
            starred: true,
        })
        .unwrap();
        db.upsert_contact(&ContactRow {
            uid: "u2".into(),
            version: 1,
            display_name: "alice".into(),
            ..Default::default()
        })
        .unwrap();
        let all = db.contacts().unwrap();
        assert_eq!(
            all.iter().map(|c| c.uid.as_str()).collect::<Vec<_>>(),
            ["u2", "u1"]
        );
        assert_eq!(all[1].phones[0].1, "+1 (555) 123-4567");
        assert_eq!(db.known_contacts().unwrap().len(), 2);
        assert!(db.delete_contact("u2").unwrap().is_some());
        assert!(db.delete_contact("u2").unwrap().is_none());

        for (i, kind) in [
            pb::MediaKind::Image,
            pb::MediaKind::Video,
            pb::MediaKind::Screenshot,
        ]
        .iter()
        .enumerate()
        {
            db.upsert_media_item(&pb::MediaItem {
                id: format!("{i}"),
                name: format!("f{i}"),
                date_ms: 1000 + i as u64,
                album: if i == 2 {
                    "Screenshots".into()
                } else {
                    "Camera".into()
                },
                kind: *kind as i32,
                ..Default::default()
            })
            .unwrap();
        }
        assert_eq!(db.media_items("all", 10, 0, "").unwrap().len(), 3);
        assert_eq!(db.media_items("video", 10, 0, "").unwrap()[0].id, "1");
        assert_eq!(
            db.media_items("all", 10, 1002, "").unwrap().len(),
            3,
            "before_ms is inclusive"
        );
        assert_eq!(db.media_items("all", 10, 1001, "").unwrap().len(), 2);
        assert_eq!(db.media_items("all", 10, 0, "Camera").unwrap().len(), 2);
        assert_eq!(db.albums().unwrap(), vec!["Camera", "Screenshots"]);
        db.set_thumb_path("0", "/t/0.jpg").unwrap();
        assert_eq!(db.media_item("0").unwrap().unwrap().thumb_path, "/t/0.jpg");
        assert_eq!(db.delete_media_items(&["0".into(), "9".into()]).unwrap(), 1);

        for i in 0..25u64 {
            db.upsert_transfer(&format!("t{i}"), i, "{}").unwrap();
        }
        assert_eq!(
            db.recent_transfers(50).unwrap().len(),
            20,
            "history capped at 20"
        );
    }
}
