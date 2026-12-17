//! Stats for the dashboard and JSON/CSV export of the logs.

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

use crate::db::{BlockedRow, Clock, Db, DomainRow, SessionRow, Stats};
use crate::error::{Error, Result};
use crate::state::AppState;

/// Export everything, not just the recent rows.
const ALL_ROWS: i64 = -1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Csv,
}

impl Format {
    pub fn parse(value: &str) -> Result<Self> {
        match value.to_ascii_lowercase().as_str() {
            "json" => Ok(Self::Json),
            "csv" => Ok(Self::Csv),
            other => Err(Error::invalid(format!(
                "unknown export format '{other}' (use json or csv)"
            ))),
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
        }
    }

    fn filter_name(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Csv => "CSV (comma separated)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dataset {
    Sessions,
    Blocked,
    Domains,
    All,
}

impl Dataset {
    pub fn parse(value: &str) -> Result<Self> {
        match value.to_ascii_lowercase().as_str() {
            "sessions" => Ok(Self::Sessions),
            "blocked" => Ok(Self::Blocked),
            "domains" => Ok(Self::Domains),
            "all" => Ok(Self::All),
            other => Err(Error::invalid(format!("unknown dataset '{other}'"))),
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Sessions => "sessions",
            Self::Blocked => "blocked-attempts",
            Self::Domains => "allow-list",
            Self::All => "all",
        }
    }
}

#[derive(Debug)]
pub struct ExportFile {
    pub file_name: String,
    pub content: String,
    pub format: Format,
}

#[derive(Serialize)]
struct JsonExport {
    app: &'static str,
    version: &'static str,
    exported_at_utc: String,
    timestamps: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    focus_sessions: Option<Vec<SessionRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked_attempts: Option<Vec<BlockedRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    allowed_domains: Option<Vec<DomainRow>>,
}

pub fn build(db: &Db, format: Format, dataset: Dataset) -> Result<ExportFile> {
    let file_name = format!(
        "ulf-{}-{}.{}",
        dataset.slug(),
        db.local_stamp()?,
        format.extension()
    );
    let content = match format {
        Format::Json => {
            let wants = |d: Dataset| dataset == Dataset::All || dataset == d;
            let doc = JsonExport {
                app: "ULF",
                version: env!("CARGO_PKG_VERSION"),
                exported_at_utc: db.utc_now()?,
                timestamps: "UTC, YYYY-MM-DD HH:MM:SS",
                focus_sessions: if wants(Dataset::Sessions) { Some(db.sessions(Clock::Utc, ALL_ROWS)?) } else { None },
                blocked_attempts: if wants(Dataset::Blocked) { Some(db.blocked(Clock::Utc, ALL_ROWS)?) } else { None },
                allowed_domains: if wants(Dataset::Domains) { Some(db.domains(Clock::Utc)?) } else { None },
            };
            serde_json::to_string_pretty(&doc)?
        }
        Format::Csv => match dataset {
            Dataset::Sessions => sessions_csv(&db.sessions(Clock::Utc, ALL_ROWS)?),
            Dataset::Blocked => blocked_csv(&db.blocked(Clock::Utc, ALL_ROWS)?),
            Dataset::Domains => domains_csv(&db.domains(Clock::Utc)?),
            Dataset::All => {
                return Err(Error::invalid(
                    "CSV holds one table per file — pick sessions, blocked attempts or the allow-list (or use JSON for everything)",
                ))
            }
        },
    };
    Ok(ExportFile {
        file_name,
        content,
        format,
    })
}

/// RFC 4180 quoting plus a guard against spreadsheet formula injection.
pub fn csv_text(value: &str) -> String {
    let guarded = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

fn csv_document(header: &[&str], rows: impl Iterator<Item = Vec<String>>) -> String {
    let mut out = header.join(",");
    out.push_str("\r\n");
    for row in rows {
        out.push_str(&row.join(","));
        out.push_str("\r\n");
    }
    out
}

fn sessions_csv(rows: &[SessionRow]) -> String {
    csv_document(
        &[
            "id",
            "tag",
            "planned_minutes",
            "focused_seconds",
            "status",
            "started_at_utc",
            "ended_at_utc",
        ],
        rows.iter().map(|r| {
            vec![
                r.id.to_string(),
                csv_text(&r.tag),
                r.planned_minutes.to_string(),
                r.focused_seconds.to_string(),
                csv_text(&r.status),
                csv_text(&r.started_at),
                csv_text(r.ended_at.as_deref().unwrap_or("")),
            ]
        }),
    )
}

fn blocked_csv(rows: &[BlockedRow]) -> String {
    csv_document(
        &["id", "url", "host", "session_id", "attempted_at_utc"],
        rows.iter().map(|r| {
            vec![
                r.id.to_string(),
                csv_text(&r.url),
                csv_text(&r.host),
                r.session_id.map(|v| v.to_string()).unwrap_or_default(),
                csv_text(&r.attempted_at),
            ]
        }),
    )
}

fn domains_csv(rows: &[DomainRow]) -> String {
    csv_document(
        &["id", "pattern", "created_at_utc"],
        rows.iter().map(|r| {
            vec![
                r.id.to_string(),
                csv_text(&r.pattern),
                csv_text(&r.created_at),
            ]
        }),
    )
}

// ---------- commands ----------

#[tauri::command]
pub async fn get_stats(app: AppHandle) -> Result<Stats> {
    crate::session::persist_progress(&app);
    let state = app.state::<AppState>();
    let stats = state.db().stats()?;
    Ok(stats)
}

/// Asks where to save, then writes the file. Returns the saved path, or `None` if cancelled.
#[tauri::command]
pub async fn export_data(
    app: AppHandle,
    format: String,
    dataset: String,
) -> Result<Option<String>> {
    let format = Format::parse(&format)?;
    let dataset = Dataset::parse(&dataset)?;
    crate::session::persist_progress(&app);
    let file = {
        let state = app.state::<AppState>();
        let db = state.db();
        build(&db, format, dataset)?
    };

    let dialog_app = app.clone();
    let suggested = file.file_name.clone();
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        dialog_app
            .dialog()
            .file()
            .set_title("Export ULF data")
            .set_file_name(suggested)
            .add_filter(file.format.filter_name(), &[file.format.extension()])
            .blocking_save_file()
    })
    .await
    .map_err(|e| Error::invalid(format!("save dialog failed: {e}")))?;

    let Some(chosen) = chosen else {
        return Ok(None);
    };
    let path = chosen
        .into_path()
        .map_err(|e| Error::invalid(format!("cannot save there: {e}")))?;
    std::fs::write(&path, file.content.as_bytes())?;
    Ok(Some(path.display().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quoting_and_injection_guard() {
        assert_eq!(csv_text("plain"), "plain");
        assert_eq!(csv_text("a,b"), "\"a,b\"");
        assert_eq!(csv_text("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_text("line1\nline2"), "\"line1\nline2\"");
        assert_eq!(csv_text("=HYPERLINK(1)"), "'=HYPERLINK(1)");
        assert_eq!(csv_text("-math"), "'-math");
    }

    #[test]
    fn exports_contain_rows() {
        let db = Db::open_in_memory().unwrap();
        let id = db.insert_session("physics", 25).unwrap();
        db.finish_session(id, 1500, "completed").unwrap();
        db.log_blocked(
            "https://www.youtube.com/watch?v=a,b",
            "www.youtube.com",
            Some(id),
        )
        .unwrap();

        let csv = build(&db, Format::Csv, Dataset::Sessions).unwrap();
        assert!(csv.file_name.starts_with("ulf-sessions-") && csv.file_name.ends_with(".csv"));
        let mut lines = csv.content.lines();
        assert_eq!(
            lines.next().unwrap(),
            "id,tag,planned_minutes,focused_seconds,status,started_at_utc,ended_at_utc"
        );
        assert!(lines
            .next()
            .unwrap()
            .starts_with(&format!("{id},physics,25,1500,completed,")));

        let blocked = build(&db, Format::Csv, Dataset::Blocked).unwrap();
        assert!(blocked
            .content
            .contains("\"https://www.youtube.com/watch?v=a,b\""));

        assert!(build(&db, Format::Csv, Dataset::All).is_err());

        let json = build(&db, Format::Json, Dataset::All).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json.content).unwrap();
        assert_eq!(value["app"], "ULF");
        assert_eq!(value["focus_sessions"][0]["tag"], "physics");
        assert_eq!(value["blocked_attempts"][0]["host"], "www.youtube.com");
        assert!(value["allowed_domains"].as_array().unwrap().len() >= 5);

        let only = build(&db, Format::Json, Dataset::Blocked).unwrap();
        let value: serde_json::Value = serde_json::from_str(&only.content).unwrap();
        assert!(value.get("focus_sessions").is_none());
    }
}
