//! Local SQLite storage: settings, allow-list, focus sessions, blocked attempts,
//! notes and checklist. Timestamps are stored as UTC `YYYY-MM-DD HH:MM:SS` text,
//! so SQLite's `'localtime'` modifier can group them by the user's day.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::error::{Error, Result};

const SCHEMA_VERSION: i64 = 1;

pub const DEFAULT_SEARCH_URL: &str = "https://duckduckgo.com/?q={q}";

const DEFAULT_ALLOWED: &[&str] = &[
    "docs.rs",
    "doc.rust-lang.org",
    "*.wikipedia.org",
    "developer.mozilla.org",
    "*.khanacademy.org",
    "github.com/ulfxo",
];

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS allowed_domains (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    pattern    TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS focus_sessions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    tag             TEXT NOT NULL,
    planned_minutes INTEGER NOT NULL,
    focused_seconds INTEGER NOT NULL DEFAULT 0,
    status          TEXT NOT NULL CHECK (status IN ('running','paused','completed','stopped','interrupted')),
    started_at      TEXT NOT NULL DEFAULT (datetime('now')),
    ended_at        TEXT
);
CREATE INDEX IF NOT EXISTS idx_focus_sessions_started ON focus_sessions(started_at);
CREATE TABLE IF NOT EXISTS blocked_attempts (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    url          TEXT NOT NULL,
    host         TEXT NOT NULL,
    session_id   INTEGER REFERENCES focus_sessions(id) ON DELETE SET NULL,
    attempted_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_blocked_attempts_at ON blocked_attempts(attempted_at);
CREATE TABLE IF NOT EXISTS notes (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    content    TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS checklist_items (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    text       TEXT NOT NULL,
    done       INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    /// Convert to the computer's local time (for display).
    Local,
    /// Keep UTC (for exports).
    Utc,
}

impl Clock {
    fn wrap(self, column: &str) -> String {
        match self {
            Clock::Local => format!("datetime({column}, 'localtime')"),
            Clock::Utc => column.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionRow {
    pub id: i64,
    pub tag: String,
    pub planned_minutes: i64,
    pub focused_seconds: i64,
    pub status: String,
    pub started_at: String,
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlockedRow {
    pub id: i64,
    pub url: String,
    pub host: String,
    pub session_id: Option<i64>,
    pub attempted_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DomainRow {
    pub id: i64,
    pub pattern: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChecklistItem {
    pub id: i64,
    pub text: String,
    pub done: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TagStat {
    pub tag: String,
    pub sessions: i64,
    pub completed: i64,
    pub focus_seconds: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DayStat {
    pub date: String,
    pub focus_seconds: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostStat {
    pub host: String,
    pub attempts: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Stats {
    pub total_focus_seconds: i64,
    pub today_focus_seconds: i64,
    pub week_focus_seconds: i64,
    pub sessions_total: i64,
    pub sessions_completed: i64,
    pub blocked_total: i64,
    pub blocked_today: i64,
    pub by_tag: Vec<TagStat>,
    pub last_7_days: Vec<DayStat>,
    pub top_blocked_hosts: Vec<HostStat>,
    pub recent_sessions: Vec<SessionRow>,
    pub recent_blocked: Vec<BlockedRow>,
}

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let _mode: String =
            conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version >= SCHEMA_VERSION {
            return Ok(());
        }
        self.conn.execute_batch("BEGIN;")?;
        let applied = (|| -> Result<()> {
            self.conn.execute_batch(SCHEMA)?;
            if version == 0 {
                for pattern in DEFAULT_ALLOWED {
                    self.conn.execute(
                        "INSERT OR IGNORE INTO allowed_domains(pattern) VALUES (?1)",
                        params![pattern],
                    )?;
                }
                self.conn.execute(
                    "INSERT OR IGNORE INTO settings(key, value) VALUES ('study_mode', '1')",
                    [],
                )?;
                self.conn.execute(
                    "INSERT OR IGNORE INTO settings(key, value) VALUES ('search_url', ?1)",
                    params![DEFAULT_SEARCH_URL],
                )?;
            }
            self.conn
                .pragma_update(None, "user_version", SCHEMA_VERSION)?;
            Ok(())
        })();
        match applied {
            Ok(()) => {
                self.conn.execute_batch("COMMIT;")?;
                Ok(())
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK;");
                Err(e)
            }
        }
    }

    // ---------- settings ----------

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn study_mode(&self) -> Result<bool> {
        Ok(self.setting("study_mode")?.as_deref() != Some("0"))
    }

    pub fn set_study_mode(&self, enabled: bool) -> Result<()> {
        self.set_setting("study_mode", if enabled { "1" } else { "0" })
    }

    pub fn search_url(&self) -> Result<String> {
        Ok(self
            .setting("search_url")?
            .unwrap_or_else(|| DEFAULT_SEARCH_URL.to_string()))
    }

    // ---------- allow-list ----------

    pub fn domains(&self, clock: Clock) -> Result<Vec<DomainRow>> {
        let sql = format!(
            "SELECT id, pattern, {} FROM allowed_domains ORDER BY pattern",
            clock.wrap("created_at")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| {
            Ok(DomainRow {
                id: row.get(0)?,
                pattern: row.get(1)?,
                created_at: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn insert_domain(&self, pattern: &str) -> Result<i64> {
        match self.conn.execute(
            "INSERT INTO allowed_domains(pattern) VALUES (?1)",
            params![pattern],
        ) {
            Ok(_) => Ok(self.conn.last_insert_rowid()),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Err(Error::invalid(format!(
                    "'{pattern}' is already on the allow-list"
                )))
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn delete_domain(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM allowed_domains WHERE id = ?1", params![id])?
            > 0)
    }

    // ---------- focus sessions ----------

    pub fn insert_session(&self, tag: &str, planned_minutes: u32) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO focus_sessions(tag, planned_minutes, status) VALUES (?1, ?2, 'running')",
            params![tag, planned_minutes],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_session(&self, id: i64, focused_seconds: u64, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE focus_sessions SET focused_seconds = ?2, status = ?3 WHERE id = ?1",
            params![id, focused_seconds as i64, status],
        )?;
        Ok(())
    }

    pub fn finish_session(&self, id: i64, focused_seconds: u64, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE focus_sessions SET focused_seconds = ?2, status = ?3, ended_at = datetime('now') WHERE id = ?1",
            params![id, focused_seconds as i64, status],
        )?;
        Ok(())
    }

    /// Sessions left open by a crash or forced quit become `interrupted`.
    pub fn close_dangling_sessions(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE focus_sessions SET status = 'interrupted', ended_at = COALESCE(ended_at, datetime('now'))
             WHERE status IN ('running', 'paused')",
            [],
        )?)
    }

    pub fn recent_tags(&self, limit: i64) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT tag FROM focus_sessions GROUP BY tag ORDER BY MAX(id) DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn sessions(&self, clock: Clock, limit: i64) -> Result<Vec<SessionRow>> {
        let sql = format!(
            "SELECT id, tag, planned_minutes, focused_seconds, status, {}, {} FROM focus_sessions ORDER BY id DESC LIMIT ?1",
            clock.wrap("started_at"),
            clock.wrap("ended_at"),
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok(SessionRow {
                id: row.get(0)?,
                tag: row.get(1)?,
                planned_minutes: row.get(2)?,
                focused_seconds: row.get(3)?,
                status: row.get(4)?,
                started_at: row.get(5)?,
                ended_at: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---------- blocked attempts ----------

    pub fn log_blocked(&self, url: &str, host: &str, session_id: Option<i64>) -> Result<()> {
        let url: String = url.chars().take(2048).collect();
        let host: String = host.chars().take(255).collect();
        self.conn.execute(
            "INSERT INTO blocked_attempts(url, host, session_id) VALUES (?1, ?2, ?3)",
            params![url, host, session_id],
        )?;
        Ok(())
    }

    pub fn blocked(&self, clock: Clock, limit: i64) -> Result<Vec<BlockedRow>> {
        let sql = format!(
            "SELECT id, url, host, session_id, {} FROM blocked_attempts ORDER BY id DESC LIMIT ?1",
            clock.wrap("attempted_at"),
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok(BlockedRow {
                id: row.get(0)?,
                url: row.get(1)?,
                host: row.get(2)?,
                session_id: row.get(3)?,
                attempted_at: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---------- notes & checklist ----------

    pub fn notes(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("SELECT content FROM notes WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()?
            .unwrap_or_default())
    }

    pub fn save_notes(&self, content: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO notes(id, content, updated_at) VALUES (1, ?1, datetime('now'))
             ON CONFLICT(id) DO UPDATE SET content = excluded.content, updated_at = excluded.updated_at",
            params![content],
        )?;
        Ok(())
    }

    pub fn checklist(&self) -> Result<Vec<ChecklistItem>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, text, done FROM checklist_items ORDER BY done ASC, id ASC")?;
        let rows = stmt.query_map([], |row| {
            Ok(ChecklistItem {
                id: row.get(0)?,
                text: row.get(1)?,
                done: row.get::<_, i64>(2)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_checklist_item(&self, text: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO checklist_items(text) VALUES (?1)",
            params![text],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn toggle_checklist_item(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE checklist_items SET done = 1 - done WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn delete_checklist_item(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM checklist_items WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn clear_done_checklist(&self) -> Result<usize> {
        Ok(self
            .conn
            .execute("DELETE FROM checklist_items WHERE done = 1", [])?)
    }

    // ---------- stats ----------

    pub fn stats(&self) -> Result<Stats> {
        let c = &self.conn;
        let (total_focus_seconds, sessions_total, sessions_completed): (i64, i64, i64) = c.query_row(
            "SELECT COALESCE(SUM(focused_seconds), 0), COUNT(*), COALESCE(SUM(status = 'completed'), 0) FROM focus_sessions",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let today_focus_seconds: i64 = c.query_row(
            "SELECT COALESCE(SUM(focused_seconds), 0) FROM focus_sessions
             WHERE date(started_at, 'localtime') = date('now', 'localtime')",
            [],
            |r| r.get(0),
        )?;
        let week_focus_seconds: i64 = c.query_row(
            "SELECT COALESCE(SUM(focused_seconds), 0) FROM focus_sessions
             WHERE date(started_at, 'localtime') >= date('now', 'localtime', '-6 days')",
            [],
            |r| r.get(0),
        )?;
        let (blocked_total, blocked_today): (i64, i64) = c.query_row(
            "SELECT COUNT(*), COALESCE(SUM(date(attempted_at, 'localtime') = date('now', 'localtime')), 0) FROM blocked_attempts",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;

        let by_tag = {
            let mut stmt = c.prepare(
                "SELECT tag, COUNT(*), COALESCE(SUM(status = 'completed'), 0), COALESCE(SUM(focused_seconds), 0)
                 FROM focus_sessions GROUP BY tag ORDER BY 4 DESC, 1 ASC LIMIT 50",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(TagStat {
                    tag: r.get(0)?,
                    sessions: r.get(1)?,
                    completed: r.get(2)?,
                    focus_seconds: r.get(3)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let last_7_days = {
            let mut stmt = c.prepare(
                "WITH RECURSIVE days(d, n) AS (
                     SELECT date('now', 'localtime'), 0
                     UNION ALL SELECT date(d, '-1 day'), n + 1 FROM days WHERE n < 6
                 )
                 SELECT days.d, COALESCE((SELECT SUM(focused_seconds) FROM focus_sessions
                                          WHERE date(started_at, 'localtime') = days.d), 0)
                 FROM days ORDER BY days.d ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(DayStat {
                    date: r.get(0)?,
                    focus_seconds: r.get(1)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let top_blocked_hosts = {
            let mut stmt = c.prepare(
                "SELECT host, COUNT(*) FROM blocked_attempts GROUP BY host ORDER BY 2 DESC, 1 ASC LIMIT 8",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(HostStat {
                    host: r.get(0)?,
                    attempts: r.get(1)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        Ok(Stats {
            total_focus_seconds,
            today_focus_seconds,
            week_focus_seconds,
            sessions_total,
            sessions_completed,
            blocked_total,
            blocked_today,
            by_tag,
            last_7_days,
            top_blocked_hosts,
            recent_sessions: self.sessions(Clock::Local, 12)?,
            recent_blocked: self.blocked(Clock::Local, 12)?,
        })
    }

    /// Current local time formatted for file names, e.g. `20261217-051500`.
    pub fn local_stamp(&self) -> Result<String> {
        Ok(self.conn.query_row(
            "SELECT strftime('%Y%m%d-%H%M%S', 'now', 'localtime')",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn utc_now(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("SELECT datetime('now')", [], |r| r.get(0))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_database_is_seeded() {
        let db = Db::open_in_memory().unwrap();
        let domains = db.domains(Clock::Utc).unwrap();
        assert_eq!(domains.len(), DEFAULT_ALLOWED.len());
        assert!(db.study_mode().unwrap());
        assert_eq!(db.search_url().unwrap(), DEFAULT_SEARCH_URL);
    }

    #[test]
    fn duplicate_domains_are_reported() {
        let db = Db::open_in_memory().unwrap();
        let err = db.insert_domain("docs.rs").unwrap_err().to_string();
        assert!(err.contains("already"));
        let id = db.insert_domain("example.org").unwrap();
        assert!(db.delete_domain(id).unwrap());
        assert!(!db.delete_domain(id).unwrap());
    }

    #[test]
    fn sessions_and_stats_add_up() {
        let db = Db::open_in_memory().unwrap();
        let a = db.insert_session("rust", 25).unwrap();
        db.finish_session(a, 1500, "completed").unwrap();
        let b = db.insert_session("math", 50).unwrap();
        db.finish_session(b, 600, "stopped").unwrap();
        let c = db.insert_session("rust", 25).unwrap();
        db.update_session(c, 120, "paused").unwrap();
        db.log_blocked("https://youtube.com/", "youtube.com", Some(a))
            .unwrap();
        db.log_blocked("https://youtube.com/shorts", "youtube.com", None)
            .unwrap();
        db.log_blocked("https://x.com/", "x.com", Some(b)).unwrap();

        assert_eq!(db.close_dangling_sessions().unwrap(), 1);

        let s = db.stats().unwrap();
        assert_eq!(s.total_focus_seconds, 1500 + 600 + 120);
        assert_eq!(s.today_focus_seconds, 2220);
        assert_eq!(s.sessions_total, 3);
        assert_eq!(s.sessions_completed, 1);
        assert_eq!(s.blocked_total, 3);
        assert_eq!(s.blocked_today, 3);
        assert_eq!(s.by_tag[0].tag, "rust");
        assert_eq!(s.by_tag[0].sessions, 2);
        assert_eq!(s.by_tag[0].focus_seconds, 1620);
        assert_eq!(s.last_7_days.len(), 7);
        assert_eq!(s.last_7_days[6].focus_seconds, 2220);
        assert_eq!(s.top_blocked_hosts[0].host, "youtube.com");
        assert_eq!(s.top_blocked_hosts[0].attempts, 2);
        assert_eq!(s.recent_sessions[0].status, "interrupted");
        assert_eq!(
            db.recent_tags(5).unwrap(),
            vec!["rust".to_string(), "math".to_string()]
        );
    }

    #[test]
    fn notes_and_checklist_round_trip() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.notes().unwrap(), "");
        db.save_notes("ownership rules").unwrap();
        db.save_notes("borrowing rules").unwrap();
        assert_eq!(db.notes().unwrap(), "borrowing rules");

        let a = db.add_checklist_item("read chapter 4").unwrap();
        let _b = db.add_checklist_item("do exercises").unwrap();
        db.toggle_checklist_item(a).unwrap();
        let items = db.checklist().unwrap();
        assert_eq!(items[0].text, "do exercises");
        assert!(items[1].done);
        assert_eq!(db.clear_done_checklist().unwrap(), 1);
        assert_eq!(db.checklist().unwrap().len(), 1);
    }
}
