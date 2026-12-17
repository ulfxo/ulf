// Split-view notes and checklist, plus the resizable side panel.

import { api, errText } from './api.js';
import { $, el, status } from './ui.js';

const MIN_WIDTH = 260;
const STORAGE_KEY = 'ulf.notes-panel';

const app = $('#app');
const text = $('#notes-text');
const saved = $('#notes-saved');

/* ---------- notes ---------- */

let saveTimer = 0;
let lastSaved = '';

async function saveNow() {
  clearTimeout(saveTimer);
  const content = text.value;
  if (content === lastSaved) return;
  saved.textContent = 'Saving…';
  try {
    await api.saveNotes(content);
    lastSaved = content;
    saved.textContent = 'Saved';
  } catch (e) {
    saved.textContent = 'Not saved';
    status(errText(e), 'error');
  }
}

function scheduleSave() {
  saved.textContent = 'Editing…';
  clearTimeout(saveTimer);
  saveTimer = setTimeout(saveNow, 600);
}

/* ---------- checklist ---------- */

function renderChecklist(items) {
  const list = $('#check-list');
  const open = items.filter((i) => !i.done).length;
  $('#check-count').textContent = items.length ? `${open} open` : '';
  if (!items.length) {
    list.replaceChildren(el('li', { class: 'check-empty' }, 'No tasks yet. Break the session into small steps.'));
    return;
  }
  list.replaceChildren(
    ...items.map((item) =>
      el(
        'li',
        { class: `check-item${item.done ? ' done' : ''}` },
        el('input', {
          type: 'checkbox',
          checked: item.done,
          'aria-label': item.text,
          onchange: () => mutate(api.toggleChecklistItem(item.id)),
        }),
        el('span', {}, item.text),
        el('button', {
          class: 'icon-btn',
          type: 'button',
          'aria-label': `Delete ${item.text}`,
          title: 'Delete',
          onclick: () => mutate(api.deleteChecklistItem(item.id)),
        }, '×'),
      ),
    ),
  );
}

async function mutate(promise) {
  try {
    renderChecklist(await promise);
  } catch (e) {
    status(errText(e), 'error');
  }
}

/* ---------- panel visibility and width ---------- */

function readPanelPrefs() {
  try {
    return JSON.parse(localStorage.getItem(STORAGE_KEY)) || {};
  } catch {
    return {};
  }
}

function writePanelPrefs(prefs) {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    /* storage unavailable: the panel simply forgets its size */
  }
}

function maxWidth() {
  return Math.max(MIN_WIDTH, Math.min(760, window.innerWidth - 480));
}

function setWidth(px) {
  const width = Math.round(Math.min(maxWidth(), Math.max(MIN_WIDTH, px)));
  document.documentElement.style.setProperty('--notes-w', `${width}px`);
  return width;
}

function setVisible(visible) {
  app.classList.toggle('notes-hidden', !visible);
  $('#btn-notes').setAttribute('aria-pressed', String(visible));
}

function initPanel() {
  const prefs = readPanelPrefs();
  if (prefs.width) setWidth(prefs.width);
  setVisible(prefs.visible !== false);

  $('#btn-notes').addEventListener('click', () => {
    const visible = app.classList.contains('notes-hidden');
    setVisible(visible);
    writePanelPrefs({ ...readPanelPrefs(), visible });
    if (visible) text.focus();
  });

  const splitter = $('#splitter');
  let dragging = false;
  splitter.addEventListener('pointerdown', (e) => {
    dragging = true;
    splitter.setPointerCapture(e.pointerId);
    splitter.classList.add('dragging');
    e.preventDefault();
  });
  splitter.addEventListener('pointermove', (e) => {
    if (dragging) setWidth(window.innerWidth - e.clientX);
  });
  const stop = (e) => {
    if (!dragging) return;
    dragging = false;
    splitter.classList.remove('dragging');
    if (splitter.hasPointerCapture(e.pointerId)) splitter.releasePointerCapture(e.pointerId);
    const width = setWidth(window.innerWidth - e.clientX);
    writePanelPrefs({ ...readPanelPrefs(), width });
  };
  splitter.addEventListener('pointerup', stop);
  splitter.addEventListener('pointercancel', stop);
  splitter.addEventListener('keydown', (e) => {
    const current = parseInt(getComputedStyle(document.documentElement).getPropertyValue('--notes-w'), 10) || 340;
    if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
      e.preventDefault();
      const width = setWidth(current + (e.key === 'ArrowLeft' ? 24 : -24));
      writePanelPrefs({ ...readPanelPrefs(), width });
    }
  });
  window.addEventListener('resize', () => {
    const current = parseInt(getComputedStyle(document.documentElement).getPropertyValue('--notes-w'), 10) || 340;
    if (current > maxWidth()) setWidth(maxWidth());
  });
}

/* ---------- init ---------- */

export async function load() {
  try {
    const [content, items] = await Promise.all([api.getNotes(), api.listChecklist()]);
    text.value = content;
    lastSaved = content;
    saved.textContent = content ? 'Saved' : '';
    renderChecklist(items);
  } catch (e) {
    status(errText(e), 'error');
  }
}

export function init() {
  initPanel();
  text.addEventListener('input', scheduleSave);
  text.addEventListener('blur', saveNow);
  window.addEventListener('beforeunload', saveNow);

  $('#check-form').addEventListener('submit', (e) => {
    e.preventDefault();
    const input = $('#check-input');
    const value = input.value.trim();
    if (!value) return;
    input.value = '';
    mutate(api.addChecklistItem(value));
  });
  $('#check-clear').addEventListener('click', () => mutate(api.clearDoneChecklist()));
}
