// Study mode toggle and the allow-list editor (both guarded by the focus lock).

import { api, on, errText, EVENTS } from './api.js';
import { $, el, store, status, updateStatusRight, withUnlock } from './ui.js';
import { refreshAddress } from './browser.js';

const KIND_LABEL = { domain: 'site', wildcard: 'wildcard', url: 'path' };

export function renderPolicy() {
  const p = store.policy;

  const pill = $('#btn-study');
  pill.dataset.on = String(p.study_mode);
  pill.dataset.locked = String(p.locked);
  $('#study-state').textContent = p.study_mode ? 'ON' : 'OFF';
  pill.title = p.study_mode
    ? p.locked
      ? 'Study mode is on and locked by your focus session'
      : 'Study mode is on — only allowed sites open. Click to turn off.'
    : 'Study mode is off — click to allow only your study sites';

  $('#lock-badge').hidden = !p.locked;
  $('#allow-count').textContent = String(p.rules.length);
  $('#dash-study-toggle').textContent = p.study_mode ? 'Turn study mode off' : 'Turn study mode on';

  const list = $('#allow-list');
  if (!p.rules.length) {
    list.replaceChildren(el('li', { class: 'rule-empty' }, 'Nothing is allowed yet — with study mode on, every site is blocked.'));
  } else {
    list.replaceChildren(
      ...p.rules.map((rule) =>
        el(
          'li',
          { class: 'rule', title: `Opens ${rule.launch_url}` },
          el('span', { class: `kind kind-${rule.kind}` }, KIND_LABEL[rule.kind] || rule.kind),
          el('span', { class: 'pattern' }, rule.pattern),
          el('button', {
            class: 'icon-btn',
            type: 'button',
            'aria-label': `Remove ${rule.pattern}`,
            title: 'Remove',
            onclick: () => removeRule(rule),
          }, '×'),
        ),
      ),
    );
  }

  updateStatusRight();
  refreshAddress();
}

async function toggleStudyMode() {
  try {
    if (store.policy.study_mode) {
      const result = await withUnlock('turn study mode off', (confirm) => api.setStudyMode(false, confirm));
      if (!result) return;
      store.policy = result;
      status('Study mode off — every site is reachable.', 'muted');
    } else {
      store.policy = await api.setStudyMode(true);
      status('Study mode on — only allowed sites will open.', 'success');
    }
    renderPolicy();
  } catch (e) {
    status(errText(e), 'error');
  }
}

async function addRule(event) {
  event.preventDefault();
  const input = $('#allow-input');
  const value = input.value.trim();
  if (!value) return;
  try {
    const result = await withUnlock(`add “${value}” to the allow-list`, (confirm) => api.addAllowed(value, confirm));
    if (!result) return;
    store.policy = result;
    input.value = '';
    renderPolicy();
    status(`Allowed ${value}.`, 'success');
  } catch (e) {
    status(errText(e), 'error');
  }
}

async function removeRule(rule) {
  try {
    const result = await withUnlock(`remove “${rule.pattern}” from the allow-list`, (confirm) => api.removeAllowed(rule.id, confirm));
    if (!result) return;
    store.policy = result;
    renderPolicy();
    status(`Removed ${rule.pattern}.`, 'muted');
  } catch (e) {
    status(errText(e), 'error');
  }
}

export function init() {
  $('#btn-study').addEventListener('click', toggleStudyMode);
  $('#dash-study-toggle').addEventListener('click', toggleStudyMode);
  $('#allow-form').addEventListener('submit', addRule);
  on(EVENTS.policy, (snapshot) => {
    store.policy = snapshot;
    renderPolicy();
  });
}
