// Thin wrappers around the Rust commands and events.

const tauri = window.__TAURI__;
if (!tauri) {
  document.body.textContent = 'ULF must be started as the desktop app (cargo tauri dev).';
  throw new Error('Tauri API not available');
}

const { invoke } = tauri.core;
const { listen } = tauri.event;

export const EVENTS = {
  tabs: 'ulf://tabs',
  policy: 'ulf://policy',
  session: 'ulf://session',
  tick: 'ulf://tick',
  sessionDone: 'ulf://session-completed',
  blocked: 'ulf://blocked',
  embedBlocked: 'ulf://embed-blocked',
  download: 'ulf://download',
};

export const api = {
  // browser
  browserState: () => invoke('browser_state'),
  newTab: (input = null) => invoke('new_tab', { input }),
  closeTab: (id) => invoke('close_tab', { id }),
  activateTab: (id) => invoke('activate_tab', { id }),
  navigate: (id, input) => invoke('navigate', { id, input }),
  back: (id) => invoke('go_back', { id }),
  forward: (id) => invoke('go_forward', { id }),
  reload: (id) => invoke('reload_tab', { id }),
  home: (id) => invoke('go_home', { id }),
  setContentBounds: (bounds) => invoke('set_content_bounds', { bounds }),
  setContentVisible: (visible) => invoke('set_content_visible', { visible }),

  // study mode & allow-list
  getPolicy: () => invoke('get_policy'),
  requestUnlock: () => invoke('request_unlock'),
  setStudyMode: (enabled, confirm = null) => invoke('set_study_mode', { enabled, confirm }),
  addAllowed: (pattern, confirm = null) => invoke('add_allowed', { pattern, confirm }),
  removeAllowed: (id, confirm = null) => invoke('remove_allowed', { id, confirm }),
  getSettings: () => invoke('get_settings'),
  setSearchUrl: (template) => invoke('set_search_url', { template }),

  // focus sessions
  getSession: () => invoke('get_session'),
  startSession: (tag, minutes) => invoke('start_session', { tag, minutes }),
  pauseSession: () => invoke('pause_session'),
  resumeSession: () => invoke('resume_session'),
  stopSession: (confirm = null) => invoke('stop_session', { confirm }),
  recentTags: () => invoke('recent_tags'),

  // notes & checklist
  getNotes: () => invoke('get_notes'),
  saveNotes: (content) => invoke('save_notes', { content }),
  listChecklist: () => invoke('list_checklist'),
  addChecklistItem: (text) => invoke('add_checklist_item', { text }),
  toggleChecklistItem: (id) => invoke('toggle_checklist_item', { id }),
  deleteChecklistItem: (id) => invoke('delete_checklist_item', { id }),
  clearDoneChecklist: () => invoke('clear_done_checklist'),

  // analytics
  getStats: () => invoke('get_stats'),
  exportData: (format, dataset) => invoke('export_data', { format, dataset }),
};

/** Subscribes to a backend event and hands the payload to `handler`. */
export function on(event, handler) {
  return listen(event, (e) => handler(e.payload));
}

export const isLocked = (err) => String(err).startsWith('LOCKED');
export const errText = (err) => String(err).replace(/^LOCKED:\s*/, '');
