//! The split-view study notes and checklist.

use tauri::{AppHandle, Manager};

use crate::db::ChecklistItem;
use crate::error::{Error, Result};
use crate::state::AppState;

const MAX_NOTES_BYTES: usize = 1_000_000;
const MAX_ITEM_CHARS: usize = 200;

#[tauri::command]
pub async fn get_notes(app: AppHandle) -> Result<String> {
    app.state::<AppState>().db().notes()
}

#[tauri::command]
pub async fn save_notes(app: AppHandle, content: String) -> Result<()> {
    if content.len() > MAX_NOTES_BYTES {
        return Err(Error::invalid("notes are limited to about 1 MB"));
    }
    app.state::<AppState>().db().save_notes(&content)
}

#[tauri::command]
pub async fn list_checklist(app: AppHandle) -> Result<Vec<ChecklistItem>> {
    app.state::<AppState>().db().checklist()
}

#[tauri::command]
pub async fn add_checklist_item(app: AppHandle, text: String) -> Result<Vec<ChecklistItem>> {
    let text: String = text.trim().chars().take(MAX_ITEM_CHARS).collect();
    if text.is_empty() {
        return Err(Error::invalid("the task is empty"));
    }
    let state = app.state::<AppState>();
    let db = state.db();
    db.add_checklist_item(&text)?;
    db.checklist()
}

#[tauri::command]
pub async fn toggle_checklist_item(app: AppHandle, id: i64) -> Result<Vec<ChecklistItem>> {
    let state = app.state::<AppState>();
    let db = state.db();
    db.toggle_checklist_item(id)?;
    db.checklist()
}

#[tauri::command]
pub async fn delete_checklist_item(app: AppHandle, id: i64) -> Result<Vec<ChecklistItem>> {
    let state = app.state::<AppState>();
    let db = state.db();
    db.delete_checklist_item(id)?;
    db.checklist()
}

#[tauri::command]
pub async fn clear_done_checklist(app: AppHandle) -> Result<Vec<ChecklistItem>> {
    let state = app.state::<AppState>();
    let db = state.db();
    db.clear_done_checklist()?;
    db.checklist()
}
