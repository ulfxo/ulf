// Tab strip, address bar, navigation buttons, keyboard shortcuts and the
// content-slot geometry that positions the native website webviews.

import { api, on, errText, EVENTS } from './api.js';
import { $, el, store, status } from './ui.js';

const tabsHost = $('#tabs');
const address = $('#address');
const badge = $('#address-badge');
const slot = $('#content-slot');

const BADGE_TITLES = {
  allowed: 'On your allow-list',
  blocked: 'Blocked by study mode',
  open: 'Study mode is off',
  home: 'ULF start page',
};

async function run(promise) {
  try {
    return await promise;
  } catch (e) {
    status(errText(e), 'error');
    return undefined;
  }
}

export function activeTab() {
  return store.browser.tabs.find((t) => t.id === store.browser.active) || null;
}

export function refreshAddress(force = false) {
  const tab = activeTab();
  if (force || document.activeElement !== address) {
    address.value = tab ? tab.display_url : '';
  }
  const kind = tab ? tab.kind : 'home';
  let state = 'home';
  if (kind === 'blocked') state = 'blocked';
  else if (kind === 'web') state = store.policy.study_mode ? 'allowed' : 'open';
  badge.dataset.state = state;
  badge.title = BADGE_TITLES[state];
  $('#btn-reload').classList.toggle('spinning', !!(tab && tab.loading));
  const canNavigate = !!tab;
  for (const id of ['#btn-back', '#btn-forward', '#btn-reload', '#btn-home']) $(id).disabled = !canNavigate;
}

export function renderTabs() {
  const { tabs, active } = store.browser;
  tabsHost.replaceChildren(
    ...tabs.map((tab) =>
      el(
        'div',
        {
          class: 'tab',
          role: 'tab',
          'aria-selected': String(tab.id === active),
          title: tab.display_url ? `${tab.title}\n${tab.display_url}` : tab.title,
          dataset: { id: tab.id, kind: tab.kind },
          onmousedown: (e) => {
            if (e.button === 1) {
              e.preventDefault();
              closeTab(tab.id);
            }
          },
          onclick: (e) => {
            if (!e.target.closest('.tab-close')) activateTab(tab.id);
          },
        },
        el('span', { class: `tab-icon${tab.loading ? ' loading' : ''}`, 'aria-hidden': 'true' }),
        el('span', { class: 'tab-title' }, tab.title),
        el('button', {
          class: 'tab-close',
          type: 'button',
          'aria-label': `Close ${tab.title}`,
          onclick: () => closeTab(tab.id),
        }, '×'),
      ),
    ),
  );
  const current = tabsHost.querySelector('[aria-selected="true"]');
  if (current) current.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  refreshAddress();
}

export const newTab = (input = null) => run(api.newTab(input));
export const closeTab = (id) => run(api.closeTab(id));
export const activateTab = (id) => run(api.activateTab(id));
const back = () => run(api.back(store.browser.active));
const forward = () => run(api.forward(store.browser.active));
const reload = () => run(api.reload(store.browser.active));
const home = () => run(api.home(store.browser.active));

function cycleTabs(step) {
  const { tabs, active } = store.browser;
  if (tabs.length < 2) return;
  const index = tabs.findIndex((t) => t.id === active);
  const next = tabs[(index + step + tabs.length) % tabs.length];
  activateTab(next.id);
}

/* ---------- geometry ---------- */

let lastBounds = '';
let frame = 0;

/** Sends the content slot's rectangle (CSS px = logical px) to the backend. */
export function pushBounds() {
  const r = slot.getBoundingClientRect();
  const bounds = {
    x: Math.round(r.left),
    y: Math.round(r.top),
    width: Math.max(1, Math.round(r.width)),
    height: Math.max(1, Math.round(r.height)),
  };
  const key = JSON.stringify(bounds);
  if (key === lastBounds) return Promise.resolve();
  lastBounds = key;
  return api.setContentBounds(bounds).catch((e) => {
    lastBounds = '';
    status(errText(e), 'error');
  });
}

function scheduleBounds() {
  cancelAnimationFrame(frame);
  frame = requestAnimationFrame(() => pushBounds());
}

/* ---------- init ---------- */

export function init() {
  $('#btn-new-tab').addEventListener('click', () => newTab());
  $('#btn-back').addEventListener('click', back);
  $('#btn-forward').addEventListener('click', forward);
  $('#btn-reload').addEventListener('click', reload);
  $('#btn-home').addEventListener('click', home);

  $('#address-form').addEventListener('submit', async (e) => {
    e.preventDefault();
    const value = address.value;
    address.blur();
    await run(api.navigate(store.browser.active, value));
  });
  address.addEventListener('focus', () => setTimeout(() => address.select(), 0));
  address.addEventListener('blur', () => refreshAddress(true));
  address.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      address.blur();
    }
  });

  document.addEventListener('keydown', (e) => {
    const mod = e.ctrlKey || e.metaKey;
    const key = e.key.toLowerCase();
    if (mod && key === 't') { e.preventDefault(); newTab(); }
    else if (mod && key === 'w') { e.preventDefault(); if (store.browser.active) closeTab(store.browser.active); }
    else if (mod && key === 'l') { e.preventDefault(); address.focus(); }
    else if ((mod && key === 'r') || e.key === 'F5') { e.preventDefault(); reload(); }
    else if (mod && e.key === 'Tab') { e.preventDefault(); cycleTabs(e.shiftKey ? -1 : 1); }
    else if (e.altKey && e.key === 'ArrowLeft') { e.preventDefault(); back(); }
    else if (e.altKey && e.key === 'ArrowRight') { e.preventDefault(); forward(); }
  });

  new ResizeObserver(scheduleBounds).observe(slot);
  window.addEventListener('resize', scheduleBounds);

  on(EVENTS.tabs, (snapshot) => {
    store.browser = snapshot;
    renderTabs();
  });
}
