//! Shared application state and event names.
//!
//! Locking rules (they keep the UI thread from ever waiting on a worker):
//! - hold a guard only for quick in-memory work or one SQLite statement;
//! - never call a webview/window method while holding a guard;
//! - never hold two guards at once, except `session` → `db`.

use std::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

use crate::browser::Tabs;
use crate::db::Db;
use crate::lock::LockState;
use crate::session::ActiveSession;
use crate::whitelist::Policy;

pub const EVT_TABS: &str = "ulf://tabs";
pub const EVT_POLICY: &str = "ulf://policy";
pub const EVT_SESSION: &str = "ulf://session";
pub const EVT_TICK: &str = "ulf://tick";
pub const EVT_SESSION_DONE: &str = "ulf://session-completed";
pub const EVT_BLOCKED: &str = "ulf://blocked";
pub const EVT_EMBED_BLOCKED: &str = "ulf://embed-blocked";
pub const EVT_DOWNLOAD: &str = "ulf://download";

pub struct AppState {
    db: Mutex<Db>,
    policy: RwLock<Policy>,
    session: Mutex<Option<ActiveSession>>,
    unlock: Mutex<LockState>,
    tabs: Mutex<Tabs>,
    last_block: Mutex<Option<(String, Instant)>>,
}

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl AppState {
    pub fn new(db: Db, policy: Policy) -> Self {
        Self {
            db: Mutex::new(db),
            policy: RwLock::new(policy),
            session: Mutex::new(None),
            unlock: Mutex::new(LockState::default()),
            tabs: Mutex::new(Tabs::new()),
            last_block: Mutex::new(None),
        }
    }

    pub fn db(&self) -> MutexGuard<'_, Db> {
        guard(&self.db)
    }

    pub fn policy(&self) -> RwLockReadGuard<'_, Policy> {
        self.policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn policy_mut(&self) -> RwLockWriteGuard<'_, Policy> {
        self.policy
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn session(&self) -> MutexGuard<'_, Option<ActiveSession>> {
        guard(&self.session)
    }

    pub fn unlock(&self) -> MutexGuard<'_, LockState> {
        guard(&self.unlock)
    }

    pub fn tabs(&self) -> MutexGuard<'_, Tabs> {
        guard(&self.tabs)
    }

    /// A running or paused focus session holds the lock.
    pub fn is_locked(&self) -> bool {
        self.session().is_some()
    }

    pub fn session_id(&self) -> Option<i64> {
        self.session().as_ref().map(|s| s.id)
    }

    /// Collapses bursts (redirect loops, retrying scripts) of the same blocked URL
    /// into one logged attempt.
    pub fn is_repeat_block(&self, url: &str) -> bool {
        let mut last = guard(&self.last_block);
        let now = Instant::now();
        let repeat = matches!(&*last, Some((prev, at)) if prev == url && now.duration_since(*at) < Duration::from_secs(3));
        *last = Some((url.to_string(), now));
        repeat
    }
}
