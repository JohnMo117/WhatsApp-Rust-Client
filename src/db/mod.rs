use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;

use crate::events::MessagePayload;

/// Persistent chat metadata row stored in the SQLite `chats` table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct ChatRow {
    pub id: String,
    pub name: String,
    pub avatar_path: Option<String>,
    pub last_message_preview: Option<String>,
    pub last_message_ts: i64,
    pub unread_count: i64,
    pub is_pinned: bool,
    pub is_muted: bool,
    pub is_archived: bool,
    pub updated_at: i64,
}

/// Persistent message row stored in the SQLite `messages` table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct MessageRow {
    pub id: String,
    pub chat_id: String,
    pub sender_id: String,
    pub from_me: bool,
    pub body: String,
    pub msg_type: String,
    pub reply_to_id: Option<String>,
    pub status: String,
    pub timestamp: i64,
    pub created_at: i64,
}

/// SQLite persistence handle shared across the WhatsApp engine and Axum HTTP/WS server.
#[derive(Clone, Debug)]
pub struct Database {
    pool: SqlitePool,
}

impl Database {
    /// Ensures the parent directory exists, opens SQLite with WAL + foreign keys enabled,
    /// and runs idempotent startup schema migrations.
    pub async fn init(db_path: &str) -> anyhow::Result<Self> {
        if let Some(parent) = Path::new(db_path).parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("failed to create database directory {:?}", parent))?;
            }
        }

        let options = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await
            .with_context(|| format!("failed to connect SQLite pool at {db_path}"))?;

        Self::run_migrations(&pool).await?;

        Ok(Self { pool })
    }

    /// Returns a reference to the underlying `SqlitePool`.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    async fn run_migrations(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS chats (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                avatar_path TEXT,
                last_message_preview TEXT,
                last_message_ts INTEGER NOT NULL DEFAULT 0,
                unread_count INTEGER NOT NULL DEFAULT 0,
                is_pinned INTEGER NOT NULL DEFAULT 0,
                is_muted INTEGER NOT NULL DEFAULT 0,
                is_archived INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL DEFAULT 0
            )",
        )
        .execute(pool)
        .await
        .context("failed to create chats table")?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY,
                chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
                sender_id TEXT NOT NULL,
                from_me INTEGER NOT NULL DEFAULT 0,
                body TEXT NOT NULL,
                msg_type TEXT NOT NULL DEFAULT 'text',
                reply_to_id TEXT,
                status TEXT NOT NULL DEFAULT 'sent',
                timestamp INTEGER NOT NULL,
                created_at INTEGER NOT NULL DEFAULT (unixepoch())
            )",
        )
        .execute(pool)
        .await
        .context("failed to create messages table")?;

        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_chats_last_ts ON chats(last_message_ts DESC)",
        )
        .execute(pool)
        .await
        .context("failed to create idx_chats_last_ts index")?;

        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_messages_chat_ts ON messages(chat_id, timestamp DESC)",
        )
        .execute(pool)
        .await
        .context("failed to create idx_messages_chat_ts index")?;

        Ok(())
    }

    /// Inserts or updates a chat summary row, optionally incrementing `unread_count`
    /// and preserving newer `last_message_*` metadata during out-of-order history sync.
    pub async fn upsert_chat(
        &self,
        id: &str,
        name: &str,
        last_message_preview: Option<&str>,
        last_message_ts: i64,
        increment_unread: bool,
    ) -> anyhow::Result<()> {
        let unread_delta: i64 = if increment_unread { 1 } else { 0 };
        let effective_name = if name.is_empty() { id } else { name };

        sqlx::query(
            "INSERT INTO chats (
                id,
                name,
                last_message_preview,
                last_message_ts,
                unread_count,
                updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, unixepoch())
            ON CONFLICT(id) DO UPDATE SET
                name = CASE
                    WHEN excluded.name != ''
                        AND (chats.name = '' OR chats.name = chats.id OR excluded.name != excluded.id)
                    THEN excluded.name
                    ELSE chats.name
                END,
                last_message_preview = CASE
                    WHEN excluded.last_message_ts >= chats.last_message_ts
                    THEN COALESCE(excluded.last_message_preview, chats.last_message_preview)
                    ELSE chats.last_message_preview
                END,
                last_message_ts = MAX(chats.last_message_ts, excluded.last_message_ts),
                unread_count = chats.unread_count + excluded.unread_count,
                updated_at = unixepoch()",
        )
        .bind(id)
        .bind(effective_name)
        .bind(last_message_preview)
        .bind(last_message_ts)
        .bind(unread_delta)
        .execute(&self.pool)
        .await
        .with_context(|| format!("failed to upsert chat {id}"))?;

        Ok(())
    }

    /// Inserts or updates a message row. Ensures the parent chat row exists so the
    /// foreign-key constraint is satisfied even if called before `upsert_chat`.
    pub async fn insert_message(
        &self,
        msg: &MessagePayload,
        msg_type: &str,
        reply_to_id: Option<&str>,
    ) -> anyhow::Result<()> {
        let fallback_chat_name = msg
            .sender_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&msg.chat_id);

        sqlx::query(
            "INSERT OR IGNORE INTO chats (
                id,
                name,
                last_message_preview,
                last_message_ts,
                updated_at
            ) VALUES (?1, ?2, ?3, ?4, unixepoch())",
        )
        .bind(&msg.chat_id)
        .bind(fallback_chat_name)
        .bind(&msg.body)
        .bind(msg.timestamp)
        .execute(&self.pool)
        .await
        .with_context(|| format!("failed to ensure parent chat {} exists", msg.chat_id))?;

        sqlx::query(
            "INSERT INTO messages (
                id,
                chat_id,
                sender_id,
                from_me,
                body,
                msg_type,
                reply_to_id,
                status,
                timestamp
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(id) DO UPDATE SET
                body = excluded.body,
                msg_type = excluded.msg_type,
                reply_to_id = COALESCE(excluded.reply_to_id, messages.reply_to_id),
                status = excluded.status,
                timestamp = excluded.timestamp",
        )
        .bind(&msg.id)
        .bind(&msg.chat_id)
        .bind(&msg.sender_id)
        .bind(msg.from_me)
        .bind(&msg.body)
        .bind(msg_type)
        .bind(reply_to_id)
        .bind(&msg.status)
        .bind(msg.timestamp)
        .execute(&self.pool)
        .await
        .with_context(|| format!("failed to insert message {}", msg.id))?;

        Ok(())
    }

    /// Updates the delivery/read status (`sent`, `delivered`, `read`, etc.) of a message.
    pub async fn update_message_status(&self, msg_id: &str, status: &str) -> anyhow::Result<()> {
        sqlx::query("UPDATE messages SET status = ?1 WHERE id = ?2")
            .bind(status)
            .bind(msg_id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("failed to update status for message {msg_id}"))?;

        Ok(())
    }

    /// Lists paginated chats ordered by pinned state first, then latest message timestamp.
    pub async fn list_chats(&self, limit: i64, offset: i64) -> anyhow::Result<Vec<ChatRow>> {
        let limit = limit.max(0);
        let offset = offset.max(0);

        let rows = sqlx::query_as::<_, ChatRow>(
            "SELECT
                id,
                name,
                avatar_path,
                last_message_preview,
                last_message_ts,
                unread_count,
                is_pinned,
                is_muted,
                is_archived,
                updated_at
            FROM chats
            ORDER BY is_pinned DESC, last_message_ts DESC, updated_at DESC
            LIMIT ?1 OFFSET ?2",
        )
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .context("failed to list chats")?;

        Ok(rows)
    }

    /// Lists messages for `chat_id` ordered chronologically ascending for the UI.
    /// When `before_id` is `Some`, returns up to `limit` messages strictly older than that message.
    pub async fn list_messages(
        &self,
        chat_id: &str,
        before_id: Option<&str>,
        limit: i64,
    ) -> anyhow::Result<Vec<MessageRow>> {
        let limit = limit.max(0);
        if limit == 0 {
            return Ok(Vec::new());
        }

        let mut rows = match before_id {
            Some(anchor_id) => {
                let anchor = sqlx::query_as::<_, (i64, i64)>(
                    "SELECT timestamp, rowid FROM messages WHERE id = ?1 AND chat_id = ?2",
                )
                .bind(anchor_id)
                .bind(chat_id)
                .fetch_optional(&self.pool)
                .await
                .with_context(|| {
                    format!("failed to look up pagination anchor {anchor_id} in chat {chat_id}")
                })?;

                let Some((anchor_ts, anchor_rowid)) = anchor else {
                    return Ok(Vec::new());
                };

                sqlx::query_as::<_, MessageRow>(
                    "SELECT
                        id,
                        chat_id,
                        sender_id,
                        from_me,
                        body,
                        msg_type,
                        reply_to_id,
                        status,
                        timestamp,
                        created_at
                    FROM messages
                    WHERE chat_id = ?1
                        AND (timestamp < ?2 OR (timestamp = ?2 AND rowid < ?3))
                    ORDER BY timestamp DESC, rowid DESC
                    LIMIT ?4",
                )
                .bind(chat_id)
                .bind(anchor_ts)
                .bind(anchor_rowid)
                .bind(limit)
                .fetch_all(&self.pool)
                .await
                .with_context(|| format!("failed to list messages before {anchor_id} in {chat_id}"))?
            }
            None => sqlx::query_as::<_, MessageRow>(
                "SELECT
                    id,
                    chat_id,
                    sender_id,
                    from_me,
                    body,
                    msg_type,
                    reply_to_id,
                    status,
                    timestamp,
                    created_at
                FROM messages
                WHERE chat_id = ?1
                ORDER BY timestamp DESC, rowid DESC
                LIMIT ?2",
            )
            .bind(chat_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .with_context(|| format!("failed to list latest messages in {chat_id}"))?,
        };

        rows.reverse();
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db_path(name: &str) -> std::path::PathBuf {
        let unique = format!(
            "wa_db_test_{}_{}_{}.db",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        std::env::temp_dir().join("wa_rust_tests").join(unique)
    }

    fn make_msg(id: &str, chat_id: &str, body: &str, timestamp: i64, from_me: bool) -> MessagePayload {
        MessagePayload {
            id: id.to_string(),
            chat_id: chat_id.to_string(),
            sender_id: if from_me {
                "me".to_string()
            } else {
                chat_id.to_string()
            },
            sender_name: Some("Alice".to_string()),
            from_me,
            body: body.to_string(),
            timestamp,
            status: "sent".to_string(),
        }
    }

    #[tokio::test]
    async fn init_upsert_and_pagination_work() {
        let path = temp_db_path("crud");
        let path_str = path.to_string_lossy().to_string();

        let db = Database::init(&path_str).await.expect("init 1");
        db.pool().close().await;
        // Idempotent re-init on existing database
        let db = Database::init(&path_str).await.expect("init 2");
        let _ = db.pool();

        db.upsert_chat("chat_a", "Alice", Some("hi"), 100, true)
            .await
            .expect("upsert chat_a 1");
        db.upsert_chat("chat_a", "chat_a", Some("older"), 50, true)
            .await
            .expect("upsert chat_a older");
        db.upsert_chat("chat_b", "Bob", Some("hey"), 200, false)
            .await
            .expect("upsert chat_b");

        let chats = db.list_chats(10, 0).await.expect("list_chats");
        assert_eq!(chats.len(), 2);
        assert_eq!(chats[0].id, "chat_b");
        assert_eq!(chats[1].id, "chat_a");
        assert_eq!(chats[1].name, "Alice");
        assert_eq!(chats[1].last_message_preview.as_deref(), Some("hi"));
        assert_eq!(chats[1].last_message_ts, 100);
        assert_eq!(chats[1].unread_count, 2);

        for (i, ts) in [(1, 10), (2, 20), (3, 20), (4, 30)] {
            let m = make_msg(&format!("m{i}"), "chat_a", &format!("body {i}"), ts, i % 2 == 0);
            db.insert_message(&m, "text", None).await.expect("insert");
        }
        db.update_message_status("m4", "read").await.expect("ack");

        let latest = db.list_messages("chat_a", None, 2).await.expect("latest 2");
        assert_eq!(latest.len(), 2);
        assert_eq!(latest[0].id, "m3");
        assert_eq!(latest[1].id, "m4");
        assert_eq!(latest[1].status, "read");

        let older = db
            .list_messages("chat_a", Some("m3"), 10)
            .await
            .expect("before m3");
        assert_eq!(older.len(), 2);
        assert_eq!(older[0].id, "m1");
        assert_eq!(older[1].id, "m2");

        db.pool().close().await;
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
