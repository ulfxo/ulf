//! ULF — a study and focus desktop browser.
//!
//! Module map:
//! - [`whitelist`] allow-list pattern matching and the navigation policy (pure logic)
//! - [`browser`]   tabs as child webviews, navigation/new-window/download guards
//! - [`pages`]     the built-in `ulf://` start page and "Blocked — Back to Study" screen
//! - [`session`]   focus sessions, ticker thread, completion notification
//! - [`lock`]      the typed unlock phrase that guards changes during a session
//! - [`policy`]    study mode / allow-list / settings commands
//! - [`notes`]     split-view notes and checklist
//! - [`export`]    stats and JSON/CSV export
//! - [`db`]        SQLite storage

mod browser;
mod db;
mod error;
mod export;
mod lock;
mod notes;
mod pages;
mod policy;
mod session;
mod state;
mod whitelist;

use tauri::{Manager, RunEvent};

use crate::state::AppState;

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = app.path().app_data_dir()?;
    std::fs::create_dir_all(&data_dir)?;
    let database = db::Db::open(&data_dir.join("ulf.sqlite3"))?;
    let dangling = database.close_dangling_sessions()?;
    if dangling > 0 {
        eprintln!("[ulf] marked {dangling} unfinished session(s) from last run as interrupted");
    }
    let policy = policy::load(&database)?;
    app.manage(AppState::new(database, policy));

    browser::create_main_window(app.handle())?;
    session::spawn_ticker(app.handle().clone());
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .register_uri_scheme_protocol(whitelist::PAGE_SCHEME, pages::handle)
        .invoke_handler(tauri::generate_handler![
            browser::browser_state,
            browser::new_tab,
            browser::close_tab,
            browser::activate_tab,
            browser::navigate,
            browser::go_back,
            browser::go_forward,
            browser::reload_tab,
            browser::go_home,
            browser::set_content_bounds,
            browser::set_content_visible,
            policy::get_policy,
            policy::request_unlock,
            policy::set_study_mode,
            policy::add_allowed,
            policy::remove_allowed,
            policy::get_settings,
            policy::set_search_url,
            session::get_session,
            session::start_session,
            session::pause_session,
            session::resume_session,
            session::stop_session,
            session::recent_tags,
            notes::get_notes,
            notes::save_notes,
            notes::list_checklist,
            notes::add_checklist_item,
            notes::toggle_checklist_item,
            notes::delete_checklist_item,
            notes::clear_done_checklist,
            export::get_stats,
            export::export_data,
        ])
        .setup(setup)
        .build(tauri::generate_context!())
        .expect("error while building ULF");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            session::shutdown(handle);
        }
    });
}
