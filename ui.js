// Shared state, DOM helpers, status bar, dialogs and the focus-lock prompt.

import { api, errText, isLocked } from './api.js';

export const store = {
  policy: { study_mode: true, locked: false, rules: [] },
  session: null,
  browser: { tabs: [], active: null },
  blockedToday: 0,
};

export const $ = (selector, root = document) => root.querySelector(selector);

/* ---------- stale Escape filter ----------
   After a native dialog (e.g. the export save dialog) is dismissed with Escape,
   WebKitGTK can replay that Escape into the page later — typically the moment a
   field gains focus. Left alone it would instantly close the next dialog or kick
   the user out of the address bar. Real presses never land within a few hundred
   milliseconds of a focus change, so those are dropped here, before any handler. */

let escapeQuietUntil = 0;
let lastFocusChange = 0;

/** Ignore Escape for the next `ms` milliseconds (call around native dialogs and view changes). */
export function quietEscape(ms) {
  escapeQuietUntil = Math.max(escapeQuietUntil, performance.now() + ms);
}

document.addEventListener('focusin', () => { lastFocusChange = performance.now(); }, true);
window.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  const now = performance.now();
  if (e.repeat || now < escapeQuietUntil || now - lastFocusChange < 300) {
    e.preventDefault();
    e.stopImmediatePropagation();
  }
}, true);

/** Small element builder: el('button', { class: 'btn', onclick }, 'Label'). */
export function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props || {})) {
    if (value === null || value === undefined || value === false) continue;
    if (key === 'class') node.className = value;
    else if (key === 'text') node.textContent = value;
    else if (key === 'dataset') Object.assign(node.dataset, value);
    else if (key.startsWith('on') && typeof value === 'function') node.addEventListener(key.slice(2), value);
    else if (value === true) node.setAttribute(key, '');
    else node.setAttribute(key, String(value));
  }
  for (const child of children.flat()) {
    if (child === null || child === undefined || child === false) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return node;
}

export function fmtClock(totalSeconds) {
  const s = Math.max(0, Math.floor(totalSeconds));
  const h = Math.floor(s / 3600);
  const m = String(Math.floor((s % 3600) / 60)).padStart(2, '0');
  const sec = String(s % 60).padStart(2, '0');
  return h ? `${h}:${m}:${sec}` : `${m}:${sec}`;
}

export function fmtDuration(totalSeconds) {
  const minutes = Math.round(Math.max(0, totalSeconds) / 60);
  if (minutes < 60) return `${minutes}m`;
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return m ? `${h}h ${m}m` : `${h}h`;
}

/* ---------- content visibility ----------
   Website tabs are native webviews drawn above this page, so anything the UI
   shows over the content area (dashboard, dialogs) first hides the tab. */

const overlays = new Set();

export function setOverlay(name, active) {
  const wasClear = overlays.size === 0;
  if (active) overlays.add(name);
  else overlays.delete(name);
  const isClear = overlays.size === 0;
  if (wasClear !== isClear) {
    api.setContentVisible(isClear).catch((e) => status(errText(e), 'error'));
  }
}

export const hasOverlay = (name) => overlays.has(name);

/* ---------- status bar ---------- */

let statusTimer = 0;

export function status(message, tone = 'info', ms = 5000) {
  const node = $('#status-msg');
  node.textContent = message;
  node.dataset.tone = tone;
  node.classList.add('show');
  clearTimeout(statusTimer);
  if (ms > 0) statusTimer = setTimeout(() => node.classList.remove('show'), ms);
}

export function updateStatusRight() {
  const p = store.policy;
  const parts = [p.study_mode ? `Study mode on · ${p.rules.length} allowed` : 'Study mode off'];
  if (p.locked) parts.push('locked by focus session');
  parts.push(`blocked today: ${store.blockedToday}`);
  $('#status-right').textContent = parts.join('  ·  ');
}

/* ---------- dialogs ---------- */

let modalBusy = false;

/**
 * Opens the modal. `actions` are { label, kind, value, disabled, onClick(ctx) }.
 * Resolves with the chosen value, or null on Escape/cancel.
 * `setup(ctx)` may wire extra behaviour and return a cleanup function.
 */
export function openModal({ title, body, actions, setup, focus }) {
  if (modalBusy) return Promise.resolve(null);
  modalBusy = true;
  return new Promise((resolve) => {
    const root = $('#modal');
    $('#modal-title').textContent = title;
    $('#modal-body').replaceChildren(...[body].flat());
    const actionsHost = $('#modal-actions');
    actionsHost.replaceChildren();

    let cleanup = null;
    let done = false;
    const close = (value) => {
      if (done) return;
      done = true;
      document.removeEventListener('keydown', onKey, true);
      if (typeof cleanup === 'function') cleanup();
      root.hidden = true;
      modalBusy = false;
      setOverlay('modal', false);
      resolve(value);
    };
    const ctx = { close, buttons: [] };
    ctx.buttons = actions.map((action) => {
      const button = el('button', {
        class: `btn ${action.kind || ''}`,
        type: 'button',
        disabled: !!action.disabled,
        onclick: () => (action.onClick ? action.onClick(ctx) : close(action.value)),
      }, action.label);
      actionsHost.append(button);
      return button;
    });
    const onKey = (e) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopImmediatePropagation();
        close(null);
      }
    };
    document.addEventListener('keydown', onKey, true);
    quietEscape(350);
    setOverlay('modal', true);
    root.hidden = false;
    if (setup) cleanup = setup(ctx);
    const target = focus ? focus() : ctx.buttons[ctx.buttons.length - 1];
    if (target) setTimeout(() => target.focus(), 30);
  });
}

const normalizePhrase = (text) => text.trim().split(/\s+/).join(' ').toLowerCase();

/** Shows a fresh unlock phrase and resolves with what the user typed (or null). */
export async function askUnlockPhrase(action) {
  let challenge;
  try {
    challenge = await api.requestUnlock();
  } catch (e) {
    status(errText(e), 'error');
    return null;
  }
  const phrase = challenge.phrase;
  const input = el('input', {
    class: 'phrase-input',
    type: 'text',
    autocomplete: 'off',
    spellcheck: 'false',
    placeholder: 'Type the phrase here',
    'aria-label': `Type the phrase: ${phrase}`,
  });
  const refuse = (e) => {
    e.preventDefault();
    input.classList.remove('shake');
    void input.offsetWidth;
    input.classList.add('shake');
  };
  input.addEventListener('paste', refuse);
  input.addEventListener('drop', refuse);
  const countdown = el('span');

  return openModal({
    title: 'Focus lock',
    body: [
      el('p', {}, 'A focus session is running. To ', el('b', {}, action), ', type this phrase by hand:'),
      el('div', { class: 'phrase', oncontextmenu: (e) => e.preventDefault() }, phrase),
      input,
      el('p', { class: 'muted small', style: 'margin-top:10px' }, 'Pasting is switched off on purpose. ', countdown),
    ],
    actions: [
      { label: 'Keep focusing', value: null },
      { label: 'Unlock', kind: 'danger', disabled: true, onClick: (ctx) => ctx.close(input.value) },
    ],
    focus: () => input,
    setup: (ctx) => {
      const confirm = ctx.buttons[1];
      input.addEventListener('input', () => {
        confirm.disabled = normalizePhrase(input.value) !== normalizePhrase(phrase);
      });
      input.addEventListener('keydown', (e) => {
        if (e.key === 'Enter' && !confirm.disabled) {
          e.preventDefault();
          ctx.close(input.value);
        }
      });
      let left = challenge.expires_in_seconds;
      const paint = () => { countdown.textContent = `The phrase expires in ${left}s.`; };
      paint();
      const timer = setInterval(() => {
        left -= 1;
        if (left <= 0) {
          clearInterval(timer);
          status('The unlock phrase expired — nothing was changed.', 'muted');
          ctx.close(null);
          return;
        }
        paint();
      }, 1000);
      return () => clearInterval(timer);
    },
  });
}

/**
 * Runs `task(confirm)` — directly when nothing is locked, otherwise after the
 * user types the unlock phrase. Resolves undefined if the user backs out.
 */
export async function withUnlock(action, task) {
  if (!store.policy.locked) {
    try {
      return await task(null);
    } catch (e) {
      if (!isLocked(e)) throw e;
    }
  }
  const typed = await askUnlockPhrase(action);
  if (typed === null) return undefined;
  return task(typed);
}
