//! Focus sessions: start / pause / resume / end, a background ticker that drives
//! the countdown, and the desktop notification on completion.

use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::browser::{self, MAIN_WINDOW, UI_WEBVIEW};
use crate::error::{Error, Result};
use crate::policy;
use crate::state::{AppState, EVT_SESSION, EVT_SESSION_DONE, EVT_TICK};

const MAX_MINUTES: u32 = 600;
const PERSIST_EVERY: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub struct ActiveSession {
    pub id: i64,
    pub tag: String,
    planned: Duration,
    accumulated: Duration,
    running_since: Option<Instant>,
    last_persist: Instant,
    /// Study mode as it was before the session forced it on; restored afterwards.
    study_mode_before: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionSnapshot {
    pub id: i64,
    pub tag: String,
    pub planned_seconds: u64,
    pub focused_seconds: u64,
    pub remaining_seconds: u64,
    pub paused: bool,
}

impl ActiveSession {
    fn new(id: i64, tag: String, minutes: u32, study_mode_before: bool) -> Self {
        let now = Instant::now();
        Self {
            id,
            tag,
            planned: Duration::from_secs(u64::from(minutes) * 60),
            accumulated: Duration::ZERO,
            running_since: Some(now),
            last_persist: now,
            study_mode_before,
        }
    }

    fn focused(&self) -> Duration {
        let running = self
            .running_since
            .map(|since| since.elapsed())
            .unwrap_or_default();
        (self.accumulated + running).min(self.planned)
    }

    pub fn is_paused(&self) -> bool {
        self.running_since.is_none()
    }

    fn is_due(&self) -> bool {
        !self.is_paused() && self.focused() >= self.planned
    }

    fn pause(&mut self) {
        if let Some(since) = self.running_since.take() {
            self.accumulated += since.elapsed();
        }
    }

    fn resume(&mut self) {
        if self.running_since.is_none() {
            self.running_since = Some(Instant::now());
        }
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        let focused = self.focused().as_secs();
        let planned = self.planned.as_secs();
        SessionSnapshot {
            id: self.id,
            tag: self.tag.clone(),
            planned_seconds: planned,
            focused_seconds: focused,
            remaining_seconds: planned.saturating_sub(focused),
            paused: self.is_paused(),
        }
    }

    fn status(&self) -> &'static str {
        if self.is_paused() {
            "paused"
        } else {
            "running"
        }
    }
}

/// Lower-case, hyphenated, at most 32 characters; empty becomes `general`.
pub fn normalize_tag(raw: &str) -> String {
    let joined = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase();
    let cut: String = joined.chars().take(32).collect();
    let cut = cut.trim_matches('-').to_string();
    if cut.is_empty() {
        "general".to_string()
    } else {
        cut
    }
}

fn emit_state(app: &AppHandle) {
    let snapshot = app
        .state::<AppState>()
        .session()
        .as_ref()
        .map(ActiveSession::snapshot);
    set_window_title(app, snapshot.as_ref());
    let _ = app.emit_to(UI_WEBVIEW, EVT_SESSION, snapshot);
}

fn format_clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn set_window_title(app: &AppHandle, snapshot: Option<&SessionSnapshot>) {
    let title = match snapshot {
        Some(s) if s.paused => format!("Paused · {} — ULF", s.tag),
        Some(s) => format!("{} · {} — ULF", format_clock(s.remaining_seconds), s.tag),
        None => "ULF".to_string(),
    };
    if let Some(window) = app.get_window(MAIN_WINDOW) {
        let _ = window.set_title(&title);
    }
}

/// Writes the live focused time of the active session to SQLite.
pub fn persist_progress(app: &AppHandle) {
    let state = app.state::<AppState>();
    let mut session = state.session();
    if let Some(active) = session.as_mut() {
        active.last_persist = Instant::now();
        let snap = active.snapshot();
        if let Err(e) = state
            .db()
            .update_session(active.id, snap.focused_seconds, active.status())
        {
            eprintln!("[ulf] could not save session progress: {e}");
        }
    }
}

/// Ends the active session with `status` (`completed`, `stopped` or `interrupted`).
fn finish(app: &AppHandle, status: &str) -> Option<SessionSnapshot> {
    let state = app.state::<AppState>();
    let ended = state.session().take()?;
    let snapshot = ended.snapshot();
    if let Err(e) = state
        .db()
        .finish_session(ended.id, snapshot.focused_seconds, status)
    {
        eprintln!("[ulf] could not finish session {}: {e}", ended.id);
    }
    state.unlock().clear();

    if !ended.study_mode_before {
        if let Err(e) = policy::apply_study_mode(app, false) {
            eprintln!("[ulf] could not restore study mode: {e}");
        }
    } else {
        policy::emit_policy(app);
    }
    emit_state(app);
    Some(snapshot)
}

fn notify_completed(app: &AppHandle, snapshot: &SessionSnapshot) {
    let minutes = snapshot.planned_seconds / 60;
    let body = format!(
        "{minutes} minutes of {} done. Stand up, stretch, drink some water.",
        snapshot.tag
    );
    if let Err(e) = app
        .notification()
        .builder()
        .title("Focus session complete")
        .body(body)
        .show()
    {
        eprintln!("[ulf] notification failed: {e}");
    }
}

/// Background thread: emits a tick whenever the visible second changes,
/// persists progress, and completes the session when time is up.
pub fn spawn_ticker(app: AppHandle) {
    thread::Builder::new()
        .name("ulf-session-ticker".into())
        .spawn(move || {
            let mut last_shown: Option<(i64, u64)> = None;
            loop {
                thread::sleep(Duration::from_millis(250));
                let state = app.state::<AppState>();
                let (snapshot, due, persist) = {
                    let mut session = state.session();
                    match session.as_mut() {
                        None => (None, false, None),
                        Some(active) => {
                            let snap = active.snapshot();
                            let persist = (active.last_persist.elapsed() >= PERSIST_EVERY
                                && !active.is_paused())
                            .then(|| {
                                active.last_persist = Instant::now();
                                (active.id, snap.focused_seconds)
                            });
                            (Some(snap), active.is_due(), persist)
                        }
                    }
                };

                if let Some((id, seconds)) = persist {
                    if let Err(e) = state.db().update_session(id, seconds, "running") {
                        eprintln!("[ulf] could not save session progress: {e}");
                    }
                }

                if due {
                    if let Some(done) = finish(&app, "completed") {
                        notify_completed(&app, &done);
                        let _ = app.emit_to(UI_WEBVIEW, EVT_SESSION_DONE, done);
                    }
                    last_shown = None;
                    continue;
                }

                match snapshot {
                    Some(snap) => {
                        let key = (snap.id, snap.remaining_seconds);
                        if last_shown != Some(key) {
                            last_shown = Some(key);
                            set_window_title(&app, Some(&snap));
                            let _ = app.emit_to(UI_WEBVIEW, EVT_TICK, snap);
                        }
                    }
                    None => last_shown = None,
                }
            }
        })
        .expect("failed to start the session ticker thread");
}

/// Called when the app exits: an unfinished session is saved as `interrupted`.
pub fn shutdown(app: &AppHandle) {
    let state = app.state::<AppState>();
    let ended = state.session().take();
    if let Some(ended) = ended {
        let snap = ended.snapshot();
        if let Err(e) = state
            .db()
            .finish_session(ended.id, snap.focused_seconds, "interrupted")
        {
            eprintln!("[ulf] could not save interrupted session: {e}");
        }
    }
}

// ---------- commands ----------

#[tauri::command]
pub async fn get_session(app: AppHandle) -> Result<Option<SessionSnapshot>> {
    Ok(app
        .state::<AppState>()
        .session()
        .as_ref()
        .map(ActiveSession::snapshot))
}

#[tauri::command]
pub async fn start_session(app: AppHandle, tag: String, minutes: u32) -> Result<SessionSnapshot> {
    if minutes == 0 || minutes > MAX_MINUTES {
        return Err(Error::invalid(format!(
            "pick between 1 and {MAX_MINUTES} minutes"
        )));
    }
    let tag = normalize_tag(&tag);
    let state = app.state::<AppState>();
    let study_mode_before = state.policy().study_mode;

    let snapshot = {
        let mut session = state.session();
        if session.is_some() {
            return Err(Error::invalid("a focus session is already running"));
        }
        let id = state.db().insert_session(&tag, minutes)?;
        let active = ActiveSession::new(id, tag, minutes, study_mode_before);
        let snap = active.snapshot();
        *session = Some(active);
        snap
    };
    state.unlock().clear();

    // A session always enforces the allow-list.
    if !study_mode_before {
        policy::apply_study_mode(&app, true)?;
    } else {
        policy::emit_policy(&app);
        browser::enforce_open_tabs(&app);
    }
    emit_state(&app);
    Ok(snapshot)
}

#[tauri::command]
pub async fn pause_session(app: AppHandle) -> Result<SessionSnapshot> {
    let snapshot = {
        let state = app.state::<AppState>();
        let mut session = state.session();
        let active = session
            .as_mut()
            .ok_or_else(|| Error::invalid("no focus session is running"))?;
        active.pause();
        let snap = active.snapshot();
        state
            .db()
            .update_session(active.id, snap.focused_seconds, "paused")?;
        snap
    };
    emit_state(&app);
    Ok(snapshot)
}

#[tauri::command]
pub async fn resume_session(app: AppHandle) -> Result<SessionSnapshot> {
    let snapshot = {
        let state = app.state::<AppState>();
        let mut session = state.session();
        let active = session
            .as_mut()
            .ok_or_else(|| Error::invalid("no focus session is running"))?;
        active.resume();
        active.last_persist = Instant::now();
        let snap = active.snapshot();
        state
            .db()
            .update_session(active.id, snap.focused_seconds, "running")?;
        snap
    };
    emit_state(&app);
    Ok(snapshot)
}

/// Ending early is a lock-protected action: it needs the unlock phrase.
#[tauri::command]
pub async fn stop_session(
    app: AppHandle,
    confirm: Option<String>,
) -> Result<Option<SessionSnapshot>> {
    {
        let state = app.state::<AppState>();
        if state.session().is_none() {
            return Ok(None);
        }
        state.unlock().verify(confirm.as_deref())?;
    }
    Ok(finish(&app, "stopped"))
}

#[tauri::command]
pub async fn recent_tags(app: AppHandle) -> Result<Vec<String>> {
    let state = app.state::<AppState>();
    let db = state.db();
    db.recent_tags(8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_normalised() {
        assert_eq!(normalize_tag("  Rust  "), "rust");
        assert_eq!(normalize_tag("Linear   Algebra"), "linear-algebra");
        assert_eq!(normalize_tag(""), "general");
        assert_eq!(normalize_tag("   "), "general");
        assert_eq!(normalize_tag(&"x".repeat(50)).len(), 32);
    }

    #[test]
    fn pause_freezes_the_clock() {
        let mut s = ActiveSession::new(1, "rust".into(), 25, true);
        s.accumulated = Duration::from_secs(60);
        s.running_since = None;
        let a = s.snapshot();
        assert!(a.paused);
        assert_eq!(a.focused_seconds, 60);
        assert_eq!(a.remaining_seconds, 25 * 60 - 60);
        thread::sleep(Duration::from_millis(30));
        assert_eq!(s.snapshot().focused_seconds, 60);
        s.resume();
        assert!(!s.snapshot().paused);
    }

    #[test]
    fn session_becomes_due_at_the_planned_time() {
        let mut s = ActiveSession::new(1, "math".into(), 1, true);
        assert!(!s.is_due());
        s.accumulated = Duration::from_secs(61);
        assert!(s.is_due());
        assert_eq!(s.snapshot().remaining_seconds, 0);
        assert_eq!(
            s.snapshot().focused_seconds,
            60,
            "focused time is capped at the plan"
        );
        s.pause();
        assert!(!s.is_due(), "a paused session never auto-completes");
    }

    #[test]
    fn clock_format() {
        assert_eq!(format_clock(0), "00:00");
        assert_eq!(format_clock(25 * 60), "25:00");
        assert_eq!(format_clock(3600 + 61), "1:01:01");
    }
}
