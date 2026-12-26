use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::error::{AppError, AppResult};
use crate::mime::sanitize_html;
use crate::models::{
    flags_to_set, Address, AttachmentMeta, ComposeDraft, Folder, FolderStatus,
    MessageDetail, MessageSummary, ParsedMessage, RemoteFlags, RemoteFolder,
};
#[cfg(test)]
use crate::models::DraftAttachment;

const MIGRATIONS: &[(i64, &str)] = &[
    (
        1,
        r#"
        CREATE TABLE accounts (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            email TEXT NOT NULL,
            imap_host TEXT NOT NULL,
            imap_port INTEGER NOT NULL CHECK(imap_port BETWEEN 1 AND 65535),
            imap_security TEXT NOT NULL CHECK(imap_security IN ('tls','starttls')),
            smtp_host TEXT NOT NULL,
            smtp_port INTEGER NOT NULL CHECK(smtp_port BETWEEN 1 AND 65535),
            smtp_security TEXT NOT NULL CHECK(smtp_security IN ('tls','starttls')),
            username TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE folders (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            display_name TEXT NOT NULL,
            delimiter TEXT NOT NULL DEFAULT '/',
            special_use TEXT NOT NULL DEFAULT '',
            selectable INTEGER NOT NULL DEFAULT 1,
            uidvalidity INTEGER NOT NULL DEFAULT 0,
            uidnext INTEGER NOT NULL DEFAULT 0,
            total_count INTEGER NOT NULL DEFAULT 0,
            unread_count INTEGER NOT NULL DEFAULT 0,
            last_synced_at INTEGER,
            PRIMARY KEY(account_id, name)
        );
        CREATE TABLE messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            folder TEXT NOT NULL,
            uid INTEGER NOT NULL,
            uidvalidity INTEGER NOT NULL DEFAULT 0,
            message_id TEXT NOT NULL DEFAULT '',
            in_reply_to TEXT NOT NULL DEFAULT '',
            references_header TEXT NOT NULL DEFAULT '',
            sender_name TEXT NOT NULL DEFAULT '',
            sender_email TEXT NOT NULL DEFAULT '',
            to_json TEXT NOT NULL DEFAULT '[]',
            cc_json TEXT NOT NULL DEFAULT '[]',
            bcc_json TEXT NOT NULL DEFAULT '[]',
            subject TEXT NOT NULL DEFAULT '',
            date_ts INTEGER NOT NULL DEFAULT 0,
            is_read INTEGER NOT NULL DEFAULT 0,
            is_starred INTEGER NOT NULL DEFAULT 0,
            is_answered INTEGER NOT NULL DEFAULT 0,
            flags_json TEXT NOT NULL DEFAULT '[]',
            has_attachments INTEGER NOT NULL DEFAULT 0,
            preview TEXT NOT NULL DEFAULT '',
            body_text TEXT NOT NULL DEFAULT '',
            body_html TEXT NOT NULL DEFAULT '',
            body_loaded INTEGER NOT NULL DEFAULT 0,
            cached_at INTEGER NOT NULL,
            UNIQUE(account_id, folder, uidvalidity, uid),
            FOREIGN KEY(account_id, folder) REFERENCES folders(account_id, name) ON DELETE CASCADE
        );
        CREATE INDEX messages_list_idx ON messages(account_id, folder, date_ts DESC, id DESC);
        CREATE INDEX messages_unread_idx ON messages(account_id, folder, is_read);
        "#,
    ),
    (
        2,
        r#"
        CREATE TABLE attachments (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            content_type TEXT NOT NULL DEFAULT 'application/octet-stream',
            size INTEGER NOT NULL DEFAULT 0,
            data BLOB NOT NULL,
            is_inline INTEGER NOT NULL DEFAULT 0,
            content_id TEXT NOT NULL DEFAULT ''
        );
        CREATE INDEX attachments_message_idx ON attachments(message_id);
        CREATE TABLE drafts (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            to_addr TEXT NOT NULL DEFAULT '',
            cc_addr TEXT NOT NULL DEFAULT '',
            bcc_addr TEXT NOT NULL DEFAULT '',
            subject TEXT NOT NULL DEFAULT '',
            text_body TEXT NOT NULL DEFAULT '',
            in_reply_to TEXT NOT NULL DEFAULT '',
            references_header TEXT NOT NULL DEFAULT '',
            attachments_json TEXT NOT NULL DEFAULT '[]',
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX drafts_account_idx ON drafts(account_id, updated_at DESC);
        CREATE TABLE settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        "#,
    ),
];

const MESSAGE_SUMMARY_COLS: &str = "id, account_id, folder, uid, sender_name, sender_email, subject, date_ts, is_read, is_starred, is_answered, has_attachments, preview, body_loaded, to_json";

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

impl Db {
    pub fn open(path: &Path) -> AppResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.configure()?;
        db.migrate()?;
        Ok(db)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> AppResult<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.configure()?;
        db.migrate()?;
        Ok(db)
    }

    fn lock(&self) -> AppResult<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| AppError::msg("Внутренняя блокировка базы данных повреждена; перезапустите приложение."))
    }

    fn configure(&self) -> AppResult<()> {
        let conn = self.lock()?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;",
        )?;
        Ok(())
    }

    fn migrate(&self) -> AppResult<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let current: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if current > MIGRATIONS.last().map(|m| m.0).unwrap_or(0) {
            return Err(AppError::msg(
                "База данных создана более новой версией приложения. Обновите NEUN Mail.",
            ));
        }
        for (version, sql) in MIGRATIONS {
            if *version > current {
                tx.execute_batch(sql)?;
                tx.pragma_update(None, "user_version", *version)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn schema_version(&self) -> AppResult<i64> {
        let conn = self.lock()?;
        Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    // ------------------------------------------------------------------ accounts

    pub fn list_accounts(&self) -> AppResult<Vec<crate::models::Account>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT id, name, email, imap_host, imap_port, imap_security, smtp_host, smtp_port, smtp_security, username, created_at, updated_at FROM accounts ORDER BY id")?;
        let rows = stmt.query_map([], row_to_account)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_account(&self, id: i64) -> AppResult<crate::models::Account> {
        let conn = self.lock()?;
        conn.query_row("SELECT id, name, email, imap_host, imap_port, imap_security, smtp_host, smtp_port, smtp_security, username, created_at, updated_at FROM accounts WHERE id = ?1", params![id], row_to_account)
            .optional()?
            .ok_or_else(|| AppError::msg("Аккаунт не найден."))
    }

    pub fn insert_account(
        &self,
        name: &str,
        email: &str,
        imap_host: &str,
        imap_port: u16,
        imap_security: &str,
        smtp_host: &str,
        smtp_port: u16,
        smtp_security: &str,
        username: &str,
        now: i64,
    ) -> AppResult<i64> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO accounts(name,email,imap_host,imap_port,imap_security,smtp_host,smtp_port,smtp_security,username,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10)",
            params![name, email, imap_host, imap_port, imap_security, smtp_host, smtp_port, smtp_security, username, now],
        )?;
        Ok(conn.last_insert_rowid())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_account(
        &self,
        id: i64,
        name: &str,
        email: &str,
        imap_host: &str,
        imap_port: u16,
        imap_security: &str,
        smtp_host: &str,
        smtp_port: u16,
        smtp_security: &str,
        username: &str,
        now: i64,
    ) -> AppResult<()> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "UPDATE accounts SET name=?2,email=?3,imap_host=?4,imap_port=?5,imap_security=?6,smtp_host=?7,smtp_port=?8,smtp_security=?9,username=?10,updated_at=?11 WHERE id=?1",
            params![id, name, email, imap_host, imap_port, imap_security, smtp_host, smtp_port, smtp_security, username, now],
        )?;
        if changed == 0 {
            return Err(AppError::msg("Аккаунт не найден."));
        }
        Ok(())
    }

    pub fn delete_account(&self, id: i64) -> AppResult<()> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM accounts WHERE id=?1", params![id])?;
        Ok(())
    }

    // ------------------------------------------------------------------- folders

    pub fn replace_folders(&self, account_id: i64, folders: &[RemoteFolder]) -> AppResult<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        for f in folders {
            tx.execute(
                "INSERT INTO folders(account_id,name,display_name,delimiter,special_use,selectable) VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(account_id,name) DO UPDATE SET display_name=excluded.display_name, delimiter=excluded.delimiter, special_use=excluded.special_use, selectable=excluded.selectable",
                params![account_id, f.name, f.display_name, f.delimiter, f.special_use, f.selectable as i64],
            )?;
        }
        let remote: HashSet<&str> = folders.iter().map(|f| f.name.as_str()).collect();
        let cached: Vec<String> = {
            let mut stmt = tx.prepare("SELECT name FROM folders WHERE account_id=?1")?;
            let rows = stmt.query_map(params![account_id], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for name in cached {
            if !remote.contains(name.as_str()) {
                tx.execute(
                    "DELETE FROM folders WHERE account_id=?1 AND name=?2",
                    params![account_id, name],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_folders(&self, account_id: i64) -> AppResult<Vec<Folder>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT f.account_id, f.name, f.display_name, f.delimiter, f.special_use, f.selectable, f.uidvalidity, f.total_count,
                    COALESCE((SELECT COUNT(*) FROM messages m WHERE m.account_id=f.account_id AND m.folder=f.name AND m.is_read=0),0) AS unread,
                    (SELECT COUNT(*) FROM messages m WHERE m.account_id=f.account_id AND m.folder=f.name) AS cached,
                    f.last_synced_at
             FROM folders f WHERE f.account_id=?1 AND f.selectable=1
             ORDER BY CASE f.special_use WHEN 'inbox' THEN 0 WHEN 'sent' THEN 1 WHEN 'drafts' THEN 2 WHEN 'archive' THEN 3 WHEN 'junk' THEN 4 WHEN 'trash' THEN 5 ELSE 10 END, f.display_name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map(params![account_id], |row| {
            Ok(Folder {
                account_id: row.get(0)?,
                name: row.get(1)?,
                display_name: row.get(2)?,
                delimiter: row.get(3)?,
                special_use: row.get(4)?,
                selectable: row.get::<_, i64>(5)? != 0,
                uidvalidity: row.get(6)?,
                total_count: row.get(7)?,
                unread_count: row.get(8)?,
                cached_count: row.get(9)?,
                last_synced_at: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn folder_by_special(&self, account_id: i64, special: &str) -> AppResult<Option<String>> {
        let conn = self.lock()?;
        Ok(conn
            .query_row(
                "SELECT name FROM folders WHERE account_id=?1 AND special_use=?2 AND selectable=1 ORDER BY CASE WHEN name='INBOX' THEN 0 ELSE 1 END, name LIMIT 1",
                params![account_id, special],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Returns true when changed UIDVALIDITY required clearing cached messages.
    pub fn prepare_folder_sync(&self, account_id: i64, name: &str, status: &FolderStatus) -> AppResult<bool> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let existing: Option<u32> = tx
            .query_row(
                "SELECT uidvalidity FROM folders WHERE account_id=?1 AND name=?2",
                params![account_id, name],
                |r| r.get(0),
            )
            .optional()?;
        let Some(old) = existing else {
            return Err(AppError::msg("Папка не найдена в локальном кэше."));
        };
        let reset = old != 0 && old != status.uidvalidity;
        if reset {
            tx.execute(
                "DELETE FROM messages WHERE account_id=?1 AND folder=?2",
                params![account_id, name],
            )?;
        }
        tx.execute(
            "UPDATE folders SET uidvalidity=?3, total_count=?4 WHERE account_id=?1 AND name=?2",
            params![account_id, name, status.uidvalidity, status.exists],
        )?;
        tx.commit()?;
        Ok(reset)
    }

    pub fn cached_uids(&self, account_id: i64, folder: &str, uidvalidity: u32) -> AppResult<HashSet<u32>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT uid FROM messages WHERE account_id=?1 AND folder=?2 AND uidvalidity=?3",
        )?;
        let rows = stmt.query_map(params![account_id, folder, uidvalidity], |r| r.get::<_, u32>(0))?;
        Ok(rows.collect::<Result<HashSet<_>, _>>()?)
    }

    pub fn remove_messages_not_remote(
        &self,
        account_id: i64,
        folder: &str,
        uidvalidity: u32,
        remote_uids: &HashSet<u32>,
    ) -> AppResult<u32> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let cached: Vec<u32> = {
            let mut stmt = tx.prepare(
                "SELECT uid FROM messages WHERE account_id=?1 AND folder=?2 AND uidvalidity=?3",
            )?;
            let rows = stmt.query_map(params![account_id, folder, uidvalidity], |r| r.get(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let mut removed = 0u32;
        for uid in cached {
            if !remote_uids.contains(&uid) {
                removed += tx.execute(
                    "DELETE FROM messages WHERE account_id=?1 AND folder=?2 AND uidvalidity=?3 AND uid=?4",
                    params![account_id, folder, uidvalidity, uid],
                )? as u32;
            }
        }
        tx.commit()?;
        Ok(removed)
    }

    pub fn mark_folder_synced(
        &self,
        account_id: i64,
        folder: &str,
        uidvalidity: u32,
        total: u32,
        now: i64,
    ) -> AppResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE folders SET uidvalidity=?3, total_count=?4, last_synced_at=?5 WHERE account_id=?1 AND name=?2",
            params![account_id, folder, uidvalidity, total, now],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------------ messages

    pub fn store_parsed_message(
        &self,
        account_id: i64,
        folder: &str,
        uid: u32,
        uidvalidity: u32,
        flags: &[String],
        parsed: &ParsedMessage,
        now: i64,
    ) -> AppResult<i64> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let (seen, flagged, answered) = flags_to_set(flags);
        let flags_json = serde_json::to_string(flags)?;
        let to_json = serde_json::to_string(&parsed.to)?;
        let cc_json = serde_json::to_string(&parsed.cc)?;
        let bcc_json = serde_json::to_string(&parsed.bcc)?;
        tx.execute(
            "INSERT INTO messages(account_id,folder,uid,uidvalidity,message_id,in_reply_to,references_header,sender_name,sender_email,to_json,cc_json,bcc_json,subject,date_ts,is_read,is_starred,is_answered,flags_json,has_attachments,preview,body_text,body_html,body_loaded,cached_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,1,?23)
             ON CONFLICT(account_id,folder,uidvalidity,uid) DO UPDATE SET
                message_id=excluded.message_id, in_reply_to=excluded.in_reply_to,
                references_header=excluded.references_header, sender_name=excluded.sender_name,
                sender_email=excluded.sender_email, to_json=excluded.to_json, cc_json=excluded.cc_json,
                bcc_json=excluded.bcc_json, subject=excluded.subject, date_ts=excluded.date_ts,
                is_read=excluded.is_read, is_starred=excluded.is_starred, is_answered=excluded.is_answered,
                flags_json=excluded.flags_json, has_attachments=excluded.has_attachments, preview=excluded.preview,
                body_text=excluded.body_text, body_html=excluded.body_html, body_loaded=1, cached_at=excluded.cached_at",
            params![
                account_id, folder, uid, uidvalidity, parsed.message_id, parsed.in_reply_to,
                parsed.references, parsed.sender_name, parsed.sender_email, to_json, cc_json, bcc_json,
                parsed.subject, parsed.date_ts, seen as i64, flagged as i64, answered as i64, flags_json,
                (!parsed.attachments.is_empty()) as i64, parsed.preview, parsed.body_text, parsed.body_html, now
            ],
        )?;
        let id: i64 = tx.query_row(
            "SELECT id FROM messages WHERE account_id=?1 AND folder=?2 AND uidvalidity=?3 AND uid=?4",
            params![account_id, folder, uidvalidity, uid],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM attachments WHERE message_id=?1", params![id])?;
        for att in &parsed.attachments {
            tx.execute(
                "INSERT INTO attachments(message_id,name,content_type,size,data,is_inline,content_id) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![id, att.name, att.content_type, att.data.len() as i64, att.data, att.is_inline as i64, att.content_id],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn apply_remote_flags(
        &self,
        account_id: i64,
        folder: &str,
        uidvalidity: u32,
        flags: &[RemoteFlags],
    ) -> AppResult<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        for f in flags {
            let (seen, flagged, answered) = flags_to_set(&f.flags);
            let json = serde_json::to_string(&f.flags)?;
            tx.execute(
                "UPDATE messages SET is_read=?5, is_starred=?6, is_answered=?7, flags_json=?8 WHERE account_id=?1 AND folder=?2 AND uidvalidity=?3 AND uid=?4",
                params![account_id, folder, uidvalidity, f.uid, seen as i64, flagged as i64, answered as i64, json],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_messages(
        &self,
        account_id: i64,
        folder: &str,
        offset: u32,
        limit: u32,
        search: Option<&str>,
    ) -> AppResult<(Vec<MessageSummary>, u32)> {
        let conn = self.lock()?;
        let needle = search.map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);
        if let Some(needle) = needle {
            // SQLite's lower()/LIKE only fold ASCII. Search the cached summaries
            // in Rust so Cyrillic and other Unicode text match case-insensitively.
            let sql = format!("SELECT {MESSAGE_SUMMARY_COLS} FROM messages WHERE account_id=?1 AND folder=?2 ORDER BY date_ts DESC, id DESC");
            let mut stmt = conn.prepare(&sql)?;
            let all = stmt
                .query_map(params![account_id, folder], row_to_summary)?
                .collect::<Result<Vec<_>, _>>()?;
            let matched: Vec<MessageSummary> = all
                .into_iter()
                .filter(|m| {
                    m.sender_name.to_lowercase().contains(&needle)
                        || m.sender_email.to_lowercase().contains(&needle)
                        || m.subject.to_lowercase().contains(&needle)
                        || m.preview.to_lowercase().contains(&needle)
                })
                .collect();
            let total = matched.len() as u32;
            let rows = matched
                .into_iter()
                .skip(offset as usize)
                .take(limit as usize)
                .collect();
            return Ok((rows, total));
        }
        let total: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE account_id=?1 AND folder=?2",
            params![account_id, folder],
            |r| r.get(0),
        )?;
        let sql = format!("SELECT {MESSAGE_SUMMARY_COLS} FROM messages WHERE account_id=?1 AND folder=?2 ORDER BY date_ts DESC, id DESC LIMIT ?3 OFFSET ?4");
        let mut stmt = conn.prepare(&sql)?;
        let mapped = stmt.query_map(params![account_id, folder, limit, offset], row_to_summary)?;
        let rows = mapped.collect::<Result<Vec<_>, _>>()?;
        Ok((rows, total as u32))
    }

    /// MCP search across cached summaries. All filters are applied before
    /// pagination, including Unicode lowercase matching for Cyrillic text.
    pub fn search_messages(
        &self,
        account_id: Option<i64>,
        folder: Option<&str>,
        query: Option<&str>,
        unread_only: bool,
        starred_only: bool,
        offset: u32,
        limit: u32,
    ) -> AppResult<(Vec<MessageSummary>, u32)> {
        let conn = self.lock()?;
        let mut sql = format!("SELECT {MESSAGE_SUMMARY_COLS} FROM messages");
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(account_id) = account_id {
            sql.push_str(" WHERE account_id=?");
            values.push(account_id.into());
        }
        sql.push_str(" ORDER BY date_ts DESC, id DESC");
        let mut stmt = conn.prepare(&sql)?;
        let mapped = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            Ok((row_to_summary(row)?, row.get::<_, String>(14)?))
        })?;
        let all = mapped.collect::<Result<Vec<_>, _>>()?;
        let needle = query.map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);
        let matched: Vec<MessageSummary> = all
            .into_iter()
            .filter(|(message, to_json)| {
                if let Some(folder) = folder {
                    if message.folder != folder {
                        return false;
                    }
                }
                if unread_only && message.is_read {
                    return false;
                }
                if starred_only && !message.is_starred {
                    return false;
                }
                if let Some(needle) = &needle {
                    message.sender_name.to_lowercase().contains(needle)
                        || message.sender_email.to_lowercase().contains(needle)
                        || message.subject.to_lowercase().contains(needle)
                        || message.preview.to_lowercase().contains(needle)
                        || to_json.to_lowercase().contains(needle)
                } else {
                    true
                }
            })
            .map(|(message, _)| message)
            .collect();
        let total = matched.len() as u32;
        let rows = matched
            .into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .collect();
        Ok((rows, total))
    }

    pub fn get_message_detail(&self, id: i64, allow_remote_images: bool) -> AppResult<MessageDetail> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT m.id,m.account_id,m.folder,m.uid,m.sender_name,m.sender_email,m.subject,m.date_ts,m.is_read,m.is_starred,m.is_answered,m.has_attachments,m.preview,m.body_loaded,m.to_json,
                        m.cc_json,m.bcc_json,m.message_id,m.in_reply_to,m.references_header,m.body_text,m.body_html,m.uidvalidity
                 FROM messages m WHERE m.id=?1",
                params![id],
                |row| {
                    Ok((
                        summary_from_row(row)?,
                        row.get::<_, String>(14)?,
                        row.get::<_, String>(15)?,
                        row.get::<_, String>(16)?,
                        row.get::<_, String>(17)?,
                        row.get::<_, String>(18)?,
                        row.get::<_, String>(19)?,
                        row.get::<_, String>(20)?,
                        row.get::<_, String>(21)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| AppError::msg("Письмо не найдено в локальном кэше."))?;
        let (message, to_json, cc_json, bcc_json, message_id, in_reply_to, references, body_text, body_html) = row;
        let to: Vec<Address> = serde_json::from_str(&to_json)?;
        let cc: Vec<Address> = serde_json::from_str(&cc_json)?;
        let bcc: Vec<Address> = serde_json::from_str(&bcc_json)?;
        let mut stmt = conn.prepare("SELECT id,name,content_type,size,is_inline,content_id,data FROM attachments WHERE message_id=?1 ORDER BY id")?;
        let mut attachments = Vec::new();
        let mut cids: HashMap<String, (String, Vec<u8>)> = HashMap::new();
        let mapped = stmt.query_map(params![id], |row| {
            Ok((
                AttachmentMeta {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    content_type: row.get(2)?,
                    size: row.get(3)?,
                    is_inline: row.get::<_, i64>(4)? != 0,
                },
                row.get::<_, String>(5)?,
                row.get::<_, Vec<u8>>(6)?,
            ))
        })?;
        for att in mapped {
            let (meta, content_id, data) = att?;
            if meta.is_inline && !content_id.is_empty() {
                cids.insert(content_id.to_ascii_lowercase(), (meta.content_type.clone(), data));
            }
            attachments.push(meta);
        }
        let (sanitized, blocked) = sanitize_html(&body_html, allow_remote_images, &cids);
        Ok(MessageDetail {
            message: MessageSummary {
                body_loaded: message.body_loaded,
                ..message
            },
            to,
            cc,
            bcc,
            message_id,
            in_reply_to,
            references,
            body_text,
            body_html: sanitized,
            remote_images_blocked: blocked,
            allow_remote_images,
            attachments,
        })
    }

    pub fn message_for_reply(&self, id: i64) -> AppResult<MessageDetail> {
        self.get_message_detail(id, false)
    }

    pub fn set_flag_local(&self, id: i64, read: Option<bool>, star: Option<bool>) -> AppResult<MessageSummary> {
        let conn = self.lock()?;
        if let Some(read) = read {
            conn.execute("UPDATE messages SET is_read=?2 WHERE id=?1", params![id, read as i64])?;
        }
        if let Some(star) = star {
            conn.execute("UPDATE messages SET is_starred=?2 WHERE id=?1", params![id, star as i64])?;
        }
        let sql = format!("SELECT {MESSAGE_SUMMARY_COLS} FROM messages WHERE id=?1");
        conn.query_row(&sql, params![id], row_to_summary)
            .optional()?
            .ok_or_else(|| AppError::msg("Письмо не найдено."))
    }

    /// Removes a cached message after the server accepted MOVE/EXPUNGE.
    /// The UI reloads folder counts immediately, so keep the cached server
    /// totals in step with the local copy instead of waiting for the next sync.
    pub fn delete_message_local(
        &self,
        id: i64,
        moved_to: Option<&str>,
    ) -> AppResult<Option<MessageSummary>> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let sql = format!("SELECT {MESSAGE_SUMMARY_COLS} FROM messages WHERE id=?1");
        let found = tx.query_row(&sql, params![id], row_to_summary).optional()?;
        if let Some(message) = &found {
            tx.execute(
                "UPDATE folders SET total_count = CASE WHEN total_count > 0 THEN total_count - 1 ELSE 0 END
                 WHERE account_id=?1 AND name=?2",
                params![message.account_id, message.folder],
            )?;
            if let Some(target) = moved_to.filter(|target| *target != message.folder) {
                tx.execute(
                    "UPDATE folders SET total_count = total_count + 1
                     WHERE account_id=?1 AND name=?2",
                    params![message.account_id, target],
                )?;
            }
            tx.execute("DELETE FROM messages WHERE id=?1", params![id])?;
        }
        tx.commit()?;
        Ok(found)
    }

    pub fn attachment_meta_and_data(&self, id: i64) -> AppResult<(AttachmentMeta, Vec<u8>)> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id,name,content_type,size,is_inline,data FROM attachments WHERE id=?1",
            params![id],
            |row| {
                Ok((
                    AttachmentMeta {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        content_type: row.get(2)?,
                        size: row.get(3)?,
                        is_inline: row.get::<_, i64>(4)? != 0,
                    },
                    row.get::<_, Vec<u8>>(5)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| AppError::msg("Вложение не найдено."))
    }

    // -------------------------------------------------------------------- drafts

    pub fn save_draft(&self, draft: &ComposeDraft, now: i64) -> AppResult<i64> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let attachments = serde_json::to_string(&draft.attachments)?;
        let id = if let Some(id) = draft.id {
            let changed = tx.execute(
                "UPDATE drafts SET account_id=?2,to_addr=?3,cc_addr=?4,bcc_addr=?5,subject=?6,text_body=?7,in_reply_to=?8,references_header=?9,attachments_json=?10,updated_at=?11 WHERE id=?1",
                params![id, draft.account_id, draft.to, draft.cc, draft.bcc, draft.subject, draft.text_body, draft.in_reply_to, draft.references, attachments, now],
            )?;
            if changed == 0 {
                return Err(AppError::msg("Черновик не найден."));
            }
            id
        } else {
            tx.execute(
                "INSERT INTO drafts(account_id,to_addr,cc_addr,bcc_addr,subject,text_body,in_reply_to,references_header,attachments_json,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![draft.account_id, draft.to, draft.cc, draft.bcc, draft.subject, draft.text_body, draft.in_reply_to, draft.references, attachments, now],
            )?;
            tx.last_insert_rowid()
        };
        tx.commit()?;
        Ok(id)
    }

    pub fn list_drafts(&self, account_id: i64) -> AppResult<Vec<ComposeDraft>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT id,account_id,to_addr,cc_addr,bcc_addr,subject,text_body,in_reply_to,references_header,attachments_json,updated_at FROM drafts WHERE account_id=?1 ORDER BY updated_at DESC")?;
        let rows = stmt.query_map(params![account_id], |row| {
            let attachments_json: String = row.get(9)?;
            Ok(ComposeDraft {
                id: row.get(0)?,
                account_id: row.get(1)?,
                to: row.get(2)?,
                cc: row.get(3)?,
                bcc: row.get(4)?,
                subject: row.get(5)?,
                text_body: row.get(6)?,
                in_reply_to: row.get(7)?,
                references: row.get(8)?,
                attachments: serde_json::from_str(&attachments_json).unwrap_or_default(),
                updated_at: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_draft(&self, id: i64) -> AppResult<ComposeDraft> {
        let conn = self.lock()?;
        let draft = conn
            .query_row(
                "SELECT id,account_id,to_addr,cc_addr,bcc_addr,subject,text_body,in_reply_to,references_header,attachments_json,updated_at FROM drafts WHERE id=?1",
                params![id],
                |row| {
                    let attachments_json: String = row.get(9)?;
                    Ok(ComposeDraft {
                        id: row.get(0)?,
                        account_id: row.get(1)?,
                        to: row.get(2)?,
                        cc: row.get(3)?,
                        bcc: row.get(4)?,
                        subject: row.get(5)?,
                        text_body: row.get(6)?,
                        in_reply_to: row.get(7)?,
                        references: row.get(8)?,
                        attachments: serde_json::from_str(&attachments_json).unwrap_or_default(),
                        updated_at: row.get(10)?,
                    })
                },
            )
            .optional()?;
        draft.ok_or_else(|| AppError::msg("Черновик не найден."))
    }

    pub fn delete_draft(&self, id: i64) -> AppResult<()> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM drafts WHERE id=?1", params![id])?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> AppResult<Option<String>> {
        let conn = self.lock()?;
        Ok(conn
            .query_row("SELECT value FROM settings WHERE key=?1", params![key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> AppResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

fn row_to_account(row: &Row<'_>) -> rusqlite::Result<crate::models::Account> {
    Ok(crate::models::Account {
        id: row.get(0)?,
        name: row.get(1)?,
        email: row.get(2)?,
        imap_host: row.get(3)?,
        imap_port: row.get(4)?,
        imap_security: row.get(5)?,
        smtp_host: row.get(6)?,
        smtp_port: row.get(7)?,
        smtp_security: row.get(8)?,
        username: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn row_to_summary(row: &Row<'_>) -> rusqlite::Result<MessageSummary> {
    summary_from_row(row)
}

fn summary_from_row(row: &Row<'_>) -> rusqlite::Result<MessageSummary> {
    let to_json: String = row.get(14)?;
    let to: Vec<Address> = serde_json::from_str(&to_json).unwrap_or_default();
    let recipients = to
        .iter()
        .take(2)
        .map(|a| {
            if a.name.trim().is_empty() {
                a.email.clone()
            } else {
                a.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    Ok(MessageSummary {
        id: row.get(0)?,
        account_id: row.get(1)?,
        folder: row.get(2)?,
        uid: row.get(3)?,
        sender_name: row.get(4)?,
        sender_email: row.get(5)?,
        subject: row.get(6)?,
        date_ts: row.get(7)?,
        is_read: row.get::<_, i64>(8)? != 0,
        is_starred: row.get::<_, i64>(9)? != 0,
        is_answered: row.get::<_, i64>(10)? != 0,
        has_attachments: row.get::<_, i64>(11)? != 0,
        preview: row.get(12)?,
        body_loaded: row.get::<_, i64>(13)? != 0,
        recipients,
    })
}

/// Internal helper for callers that need to know which UIDs are cached.
pub fn cached_folder_state(db: &Db, account_id: i64, folder: &str) -> AppResult<(u32, u32)> {
    let conn = db.lock()?;
    let row = conn.query_row(
        "SELECT uidvalidity, (SELECT COUNT(*) FROM messages WHERE account_id=?1 AND folder=?2) FROM folders WHERE account_id=?1 AND name=?2",
        params![account_id, folder],
        |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)),
    ).optional()?;
    row.ok_or_else(|| AppError::msg("Папка не найдена."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ParsedAttachment, SyncOptions};

    fn insert_account(db: &Db) -> i64 {
        db.insert_account(
            "Работа", "me@example.org", "imap.example.org", 993, "tls", "smtp.example.org", 465,
            "tls", "me@example.org", 100,
        )
        .unwrap()
    }

    fn folder(name: &str, special: &str) -> RemoteFolder {
        RemoteFolder {
            name: name.into(),
            display_name: name.into(),
            delimiter: "/".into(),
            special_use: special.into(),
            selectable: true,
        }
    }

    fn parsed(subject: &str, body: &str) -> ParsedMessage {
        ParsedMessage {
            message_id: format!("<{subject}@example.org>"),
            sender_name: "Анна".into(),
            sender_email: "anna@example.org".into(),
            to: vec![Address { name: "Я".into(), email: "me@example.org".into() }],
            subject: subject.into(),
            date_ts: 1_800_000_000,
            body_text: body.into(),
            preview: body.into(),
            attachments: vec![ParsedAttachment {
                name: "a.txt".into(),
                content_type: "text/plain".into(),
                data: vec![1, 2, 3],
                is_inline: false,
                content_id: String::new(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn migrations_are_applied_once_and_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mail.db");
        let db = Db::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 2);
        drop(db);
        let db = Db::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 2);
        assert!(db.list_accounts().unwrap().is_empty());
    }

    #[test]
    fn account_crud_cascades_and_never_stores_a_password() {
        let db = Db::open_in_memory().unwrap();
        let id = insert_account(&db);
        assert_eq!(db.list_accounts().unwrap()[0].name, "Работа");
        db.update_account(id, "Личное", "me@example.org", "imap.example.org", 993, "tls", "smtp.example.org", 587, "starttls", "me@example.org", 200).unwrap();
        assert_eq!(db.get_account(id).unwrap().smtp_security, "starttls");
        db.delete_account(id).unwrap();
        assert!(db.list_accounts().unwrap().is_empty());
    }

    #[test]
    fn folders_and_messages_round_trip_with_attachments() {
        let db = Db::open_in_memory().unwrap();
        let id = insert_account(&db);
        db.replace_folders(id, &[folder("INBOX", "inbox"), folder("Sent", "sent")]).unwrap();
        let status = FolderStatus { uidvalidity: 77, exists: 1 };
        db.prepare_folder_sync(id, "INBOX", &status).unwrap();
        let msg = parsed("Тест", "Текст письма");
        let row_id = db.store_parsed_message(id, "INBOX", 10, 77, &[], &msg, 300).unwrap();
        let folders = db.list_folders(id).unwrap();
        assert_eq!(folders[0].name, "INBOX");
        assert_eq!(folders[0].unread_count, 1);
        assert_eq!(folders[1].name, "Sent");
        let (list, total) = db.list_messages(id, "INBOX", 0, 20, None).unwrap();
        assert_eq!(total, 1);
        assert_eq!(list[0].subject, "Тест");
        assert!(list[0].has_attachments);
        let detail = db.get_message_detail(row_id, false).unwrap();
        assert_eq!(detail.to[0].email, "me@example.org");
        assert_eq!(detail.attachments[0].name, "a.txt");
        let (_, data) = db.attachment_meta_and_data(detail.attachments[0].id).unwrap();
        assert_eq!(data, vec![1, 2, 3]);
    }

    #[test]
    fn local_delete_after_remote_move_updates_folder_totals() {
        let db = Db::open_in_memory().unwrap();
        let id = insert_account(&db);
        db.replace_folders(id, &[folder("INBOX", "inbox"), folder("Trash", "trash")]).unwrap();
        db.mark_folder_synced(id, "INBOX", 77, 2, 300).unwrap();
        db.mark_folder_synced(id, "Trash", 77, 1, 300).unwrap();
        let first = db.store_parsed_message(id, "INBOX", 10, 77, &[], &parsed("Письмо 1", "тело"), 300).unwrap();
        db.store_parsed_message(id, "INBOX", 11, 77, &[], &parsed("Письмо 2", "тело"), 300).unwrap();
        let old_trash = db.store_parsed_message(id, "Trash", 5, 77, &[], &parsed("Старое", "тело"), 300).unwrap();

        db.delete_message_local(first, Some("Trash")).unwrap();
        let folders = db.list_folders(id).unwrap();
        let inbox = folders.iter().find(|f| f.name == "INBOX").unwrap();
        let trash = folders.iter().find(|f| f.name == "Trash").unwrap();
        assert_eq!((inbox.total_count, inbox.unread_count), (1, 1));
        assert_eq!(trash.total_count, 2);

        db.delete_message_local(old_trash, None).unwrap();
        let trash = db.list_folders(id).unwrap().into_iter().find(|f| f.name == "Trash").unwrap();
        assert_eq!(trash.total_count, 1);
        assert_eq!(db.list_messages(id, "Trash", 0, 20, None).unwrap().1, 0);
    }

    #[test]
    fn uidvalidity_change_clears_cache_and_flags_are_applied() {
        let db = Db::open_in_memory().unwrap();
        let id = insert_account(&db);
        db.replace_folders(id, &[folder("INBOX", "inbox")]).unwrap();
        db.prepare_folder_sync(id, "INBOX", &FolderStatus { uidvalidity: 1, exists: 1 }).unwrap();
        db.store_parsed_message(id, "INBOX", 10, 1, &[], &parsed("a", "body"), 1).unwrap();
        assert_eq!(db.cached_uids(id, "INBOX", 1).unwrap().len(), 1);
        let reset = db.prepare_folder_sync(id, "INBOX", &FolderStatus { uidvalidity: 2, exists: 0 }).unwrap();
        assert!(reset);
        assert!(db.cached_uids(id, "INBOX", 2).unwrap().is_empty());
        db.store_parsed_message(id, "INBOX", 99, 2, &[], &parsed("b", "body"), 1).unwrap();
        db.apply_remote_flags(id, "INBOX", 2, &[RemoteFlags { uid: 99, flags: vec!["\\Seen".into(), "\\Flagged".into()] }]).unwrap();
        let (list, _) = db.list_messages(id, "INBOX", 0, 20, None).unwrap();
        assert!(list[0].is_read && list[0].is_starred);
    }

    #[test]
    fn draft_round_trip_and_search_pagination() {
        let db = Db::open_in_memory().unwrap();
        let id = insert_account(&db);
        db.replace_folders(id, &[folder("INBOX", "inbox")]).unwrap();
        db.prepare_folder_sync(id, "INBOX", &FolderStatus { uidvalidity: 5, exists: 3 }).unwrap();
        for (uid, subject) in [(1, "Первый"), (2, "Второй"), (3, "Третий")] {
            db.store_parsed_message(id, "INBOX", uid, 5, &[], &parsed(subject, "тело"), 100 + uid as i64).unwrap();
        }
        let (page, total) = db.list_messages(id, "INBOX", 1, 1, None).unwrap();
        assert_eq!(total, 3);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].subject, "Второй");
        let (found, total) = db.list_messages(id, "INBOX", 0, 10, Some("третий")).unwrap();
        assert_eq!(total, 1);
        assert_eq!(found[0].uid, 3);
        let mut draft = ComposeDraft {
            account_id: id,
            to: "anna@example.org".into(),
            subject: "Черновик".into(),
            text_body: "текст".into(),
            attachments: vec![DraftAttachment { name: "a.txt".into(), size: 3, path: Some("a.txt".into()), attachment_id: None }],
            ..Default::default()
        };
        let did = db.save_draft(&draft, 500).unwrap();
        draft.id = Some(did);
        draft.subject = "Обновлён".into();
        db.save_draft(&draft, 501).unwrap();
        let drafts = db.list_drafts(id).unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].subject, "Обновлён");
        db.delete_draft(did).unwrap();
        assert!(db.list_drafts(id).unwrap().is_empty());
    }

    #[test]
    fn mcp_search_filters_before_pagination_and_gets_one_draft() {
        let db = Db::open_in_memory().unwrap();
        let id = insert_account(&db);
        db.replace_folders(id, &[folder("INBOX", "inbox"), folder("Sent", "sent")]).unwrap();
        db.prepare_folder_sync(id, "INBOX", &FolderStatus { uidvalidity: 5, exists: 2 }).unwrap();
        db.prepare_folder_sync(id, "Sent", &FolderStatus { uidvalidity: 6, exists: 1 }).unwrap();
        let first = db.store_parsed_message(id, "INBOX", 1, 5, &[], &parsed("Первый", "тело"), 100).unwrap();
        db.store_parsed_message(id, "INBOX", 2, 5, &[], &parsed("Второй", "тело"), 200).unwrap();
        db.store_parsed_message(id, "Sent", 3, 6, &[], &parsed("Отправленный", "тело"), 300).unwrap();
        db.set_flag_local(first, Some(true), Some(true)).unwrap();

        let (rows, total) = db.search_messages(Some(id), None, Some("ТЕЛО"), false, false, 0, 2).unwrap();
        assert_eq!((rows.len(), total), (2, 3));
        assert_eq!(rows[0].subject, "Отправленный");
        let (rows, total) = db.search_messages(Some(id), None, Some("ТЕЛО"), false, false, 2, 2).unwrap();
        assert_eq!((rows.len(), total), (1, 3));
        let (rows, total) = db.search_messages(Some(id), Some("INBOX"), Some("второй"), false, false, 0, 50).unwrap();
        assert_eq!(total, 1);
        assert_eq!(rows[0].subject, "Второй");
        let (_, total) = db.search_messages(Some(id), Some("INBOX"), None, true, false, 0, 50).unwrap();
        assert_eq!(total, 1);
        let (_, total) = db.search_messages(Some(id), None, None, false, true, 0, 50).unwrap();
        assert_eq!(total, 1);
        let (_, total) = db.search_messages(Some(id), Some("Sent"), None, false, false, 0, 50).unwrap();
        assert_eq!(total, 1);

        let draft = ComposeDraft {
            account_id: id,
            subject: "Черновик".into(),
            attachments: vec![DraftAttachment { name: "a.txt".into(), size: 3, path: Some("a.txt".into()), attachment_id: None }],
            ..Default::default()
        };
        let did = db.save_draft(&draft, 500).unwrap();
        let loaded = db.get_draft(did).unwrap();
        assert_eq!(loaded.id, Some(did));
        assert_eq!(loaded.subject, "Черновик");
        assert_eq!(loaded.attachments[0].name, "a.txt");
        assert!(db.get_draft(did + 100).is_err());
    }

    #[test]
    fn sync_options_are_only_a_model_helper() {
        // Keeps the SyncOptions import intentional and guards against accidental
        // changes to defaults used by the sync tests.
        assert_eq!(SyncOptions::default().clamped_page_size(), 40);
    }
}
