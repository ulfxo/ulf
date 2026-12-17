//! Study mode and allow-list commands, including the focus-lock checks.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::browser::{self, UI_WEBVIEW};
use crate::db::{Clock, Db};
use crate::error::{Error, Result};
use crate::lock::CHALLENGE_TTL;
use crate::state::{AppState, EVT_POLICY};
use crate::whitelist::{Pattern, PatternKind, Policy, Rule};

#[derive(Debug, Clone, Serialize)]
pub struct RuleInfo {
    pub id: i64,
    pub pattern: String,
    pub kind: PatternKind,
    pub launch_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PolicySnapshot {
    pub study_mode: bool,
    pub locked: bool,
    pub rules: Vec<RuleInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnlockChallenge {
    pub phrase: String,
    pub expires_in_seconds: u64,
}

/// Builds the in-memory policy from the database. Entries that no longer parse are skipped.
pub fn load(db: &Db) -> Result<Policy> {
    let rules = db
        .domains(Clock::Utc)?
        .into_iter()
        .filter_map(|row| match Pattern::parse(&row.pattern) {
            Ok(pattern) => Some(Rule {
                id: row.id,
                pattern,
            }),
            Err(e) => {
                eprintln!(
                    "[ulf] ignoring invalid allow-list entry '{}': {e}",
                    row.pattern
                );
                None
            }
        })
        .collect();
    Ok(Policy {
        study_mode: db.study_mode()?,
        rules,
    })
}

fn snapshot(app: &AppHandle) -> PolicySnapshot {
    let state = app.state::<AppState>();
    let locked = state.is_locked();
    let policy = state.policy();
    let mut rules: Vec<RuleInfo> = policy
        .rules
        .iter()
        .map(|r| RuleInfo {
            id: r.id,
            pattern: r.pattern.canonical(),
            kind: r.pattern.kind(),
            launch_url: r.pattern.launch_url(),
        })
        .collect();
    rules.sort_by(|a, b| a.pattern.cmp(&b.pattern));
    PolicySnapshot {
        study_mode: policy.study_mode,
        locked,
        rules,
    }
}

pub fn emit_policy(app: &AppHandle) {
    let _ = app.emit_to(UI_WEBVIEW, EVT_POLICY, snapshot(app));
}

/// Persists and applies study mode, then re-checks open tabs when it turns on.
pub fn apply_study_mode(app: &AppHandle, enabled: bool) -> Result<()> {
    let state = app.state::<AppState>();
    state.db().set_study_mode(enabled)?;
    state.policy_mut().study_mode = enabled;
    emit_policy(app);
    if enabled {
        browser::enforce_open_tabs(app);
    }
    Ok(())
}

/// During a focus session, changes that weaken the rules need the typed phrase.
fn ensure_unlocked(app: &AppHandle, confirm: Option<&str>) -> Result<()> {
    let state = app.state::<AppState>();
    if !state.is_locked() {
        return Ok(());
    }
    let verdict = state.unlock().verify(confirm);
    verdict
}

fn reload_rules(app: &AppHandle) -> Result<()> {
    let state = app.state::<AppState>();
    let fresh = load(&state.db())?;
    state.policy_mut().rules = fresh.rules;
    Ok(())
}

// ---------- commands ----------

#[tauri::command]
pub async fn get_policy(app: AppHandle) -> Result<PolicySnapshot> {
    Ok(snapshot(&app))
}

#[tauri::command]
pub async fn request_unlock(app: AppHandle) -> Result<UnlockChallenge> {
    let phrase = app.state::<AppState>().unlock().issue();
    Ok(UnlockChallenge {
        phrase,
        expires_in_seconds: CHALLENGE_TTL.as_secs(),
    })
}

#[tauri::command]
pub async fn set_study_mode(
    app: AppHandle,
    enabled: bool,
    confirm: Option<String>,
) -> Result<PolicySnapshot> {
    if !enabled {
        ensure_unlocked(&app, confirm.as_deref())?;
    }
    apply_study_mode(&app, enabled)?;
    Ok(snapshot(&app))
}

#[tauri::command]
pub async fn add_allowed(
    app: AppHandle,
    pattern: String,
    confirm: Option<String>,
) -> Result<PolicySnapshot> {
    let parsed = Pattern::parse(&pattern).map_err(Error::Invalid)?;
    let canonical = parsed.canonical();
    let exists = app
        .state::<AppState>()
        .policy()
        .rules
        .iter()
        .any(|r| r.pattern.canonical() == canonical);
    if exists {
        return Err(Error::invalid(format!(
            "'{canonical}' is already on the allow-list"
        )));
    }
    ensure_unlocked(&app, confirm.as_deref())?;
    app.state::<AppState>().db().insert_domain(&canonical)?;
    reload_rules(&app)?;
    emit_policy(&app);
    Ok(snapshot(&app))
}

#[tauri::command]
pub async fn remove_allowed(
    app: AppHandle,
    id: i64,
    confirm: Option<String>,
) -> Result<PolicySnapshot> {
    ensure_unlocked(&app, confirm.as_deref())?;
    if !app.state::<AppState>().db().delete_domain(id)? {
        return Err(Error::invalid("that allow-list entry no longer exists"));
    }
    reload_rules(&app)?;
    emit_policy(&app);
    browser::enforce_open_tabs(&app);
    Ok(snapshot(&app))
}

#[derive(Debug, Clone, Serialize)]
pub struct Settings {
    pub search_url: String,
}

#[tauri::command]
pub async fn get_settings(app: AppHandle) -> Result<Settings> {
    Ok(Settings {
        search_url: app.state::<AppState>().db().search_url()?,
    })
}

#[tauri::command]
pub async fn set_search_url(app: AppHandle, template: String) -> Result<Settings> {
    let template = template.trim().to_string();
    if !template.contains("{q}") {
        return Err(Error::invalid(
            "the search address must contain {q} where the query goes",
        ));
    }
    let sample = url::Url::parse(&template.replace("{q}", "test"))
        .map_err(|_| Error::invalid("that is not a valid web address"))?;
    if !matches!(sample.scheme(), "http" | "https") {
        return Err(Error::invalid(
            "the search address must start with http:// or https://",
        ));
    }
    app.state::<AppState>()
        .db()
        .set_setting("search_url", &template)?;
    Ok(Settings {
        search_url: template,
    })
}
