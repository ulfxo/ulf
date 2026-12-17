// Focus session controls: toolbar timer, dashboard card, completion dialog.

import { api, on, errText, EVENTS } from './api.js';
import { $, el, store, status, fmtClock, fmtDuration, openModal, withUnlock } from './ui.js';
import { openDashboard, closeDashboard, refreshStats } from './dashboard.js';

const DEFAULT_TAGS = ['rust', 'math', 'physics'];

export function render() {
  const s = store.session;
  const timer = $('#timer');
  const toggle = $('#timer-toggle');
  const bar = $('#progress-bar');

  if (!s) {
    timer.dataset.state = 'idle';
    $('#timer-text').textContent = 'Focus';
    $('#timer-tag').textContent = '';
    $('#timer-main').title = 'Start a focus session';
    toggle.hidden = true;
    bar.style.width = '0%';
  } else {
    timer.dataset.state = s.paused ? 'paused' : 'running';
    $('#timer-text').textContent = fmtClock(s.remaining_seconds);
    $('#timer-tag').textContent = s.tag;
    $('#timer-main').title = `${s.paused ? 'Paused' : 'Focusing'} · ${s.tag} · ${fmtClock(s.remaining_seconds)} left`;
    toggle.hidden = false;
    toggle.setAttribute('aria-label', s.paused ? 'Resume session' : 'Pause session');
    toggle.title = s.paused ? 'Resume' : 'Pause';
    const pct = s.planned_seconds ? (s.focused_seconds / s.planned_seconds) * 100 : 0;
    bar.style.width = `${Math.min(100, pct).toFixed(2)}%`;
  }

  $('#session-form').hidden = !!s;
  $('#session-live').hidden = !s;
  if (s) {
    $('#live-time').textContent = fmtClock(s.remaining_seconds);
    $('#live-meta').textContent = `${s.tag} · ${s.paused ? 'paused' : 'focusing'} · ${fmtDuration(s.focused_seconds)} of ${fmtDuration(s.planned_seconds)} done`;
    $('#live-pause').textContent = s.paused ? 'Resume' : 'Pause';
  }
}

async function togglePause() {
  const s = store.session;
  if (!s) return;
  try {
    store.session = s.paused ? await api.resumeSession() : await api.pauseSession();
    render();
    status(store.session.paused ? 'Session paused — the allow-list stays locked.' : 'Back to focus.', 'focus');
  } catch (e) {
    status(errText(e), 'error');
  }
}

async function endEarly() {
  try {
    const ended = await withUnlock('end this focus session early', (confirm) => api.stopSession(confirm));
    if (!ended) return;
    store.session = null;
    render();
    refreshStats();
    status(`Session ended early — ${fmtDuration(ended.focused_seconds)} counted.`, 'muted');
  } catch (e) {
    status(errText(e), 'error');
  }
}

function selectMinutes(minutes) {
  $('#session-minutes').value = String(minutes);
  for (const chip of document.querySelectorAll('.durations .chip')) {
    chip.classList.toggle('active', Number(chip.dataset.minutes) === minutes);
  }
}

async function loadTags() {
  let recent = [];
  try {
    recent = await api.recentTags();
  } catch (e) {
    status(errText(e), 'error');
  }
  const tags = [...new Set([...recent, ...DEFAULT_TAGS])].slice(0, 8);
  $('#tag-suggestions').replaceChildren(...tags.map((t) => el('option', { value: t })));
  $('#tag-chips').replaceChildren(
    ...tags.map((t) =>
      el('button', {
        class: 'chip',
        type: 'button',
        onclick: () => {
          $('#session-tag').value = t;
          syncTagChips();
        },
      }, t),
    ),
  );
  syncTagChips();
}

function syncTagChips() {
  const current = $('#session-tag').value.trim().toLowerCase();
  for (const chip of document.querySelectorAll('#tag-chips .chip')) {
    chip.classList.toggle('active', chip.textContent === current);
  }
}

async function startSession(e) {
  e.preventDefault();
  const minutes = Number.parseInt($('#session-minutes').value, 10);
  if (!Number.isInteger(minutes) || minutes < 1 || minutes > 600) {
    status('Pick between 1 and 600 minutes.', 'error');
    return;
  }
  try {
    store.session = await api.startSession($('#session-tag').value, minutes);
    render();
    closeDashboard();
    status(`Focus session started — ${minutes} min of ${store.session.tag}. Study mode is enforced and locked.`, 'focus', 7000);
  } catch (err) {
    status(errText(err), 'error');
  }
}

async function onCompleted(done) {
  store.session = null;
  render();
  refreshStats();
  status(`Focus session complete — ${fmtDuration(done.planned_seconds)} of ${done.tag}.`, 'success', 10000);
  const again = await openModal({
    title: 'Session complete',
    body: [
      el('p', {}, 'You finished ', el('b', {}, fmtDuration(done.planned_seconds)), ' of ', el('b', {}, done.tag), '. Take a real break — stand up, look far away, drink some water.'),
      el('p', {}, 'The allow-list is unlocked again.'),
    ],
    actions: [
      { label: 'Close', value: false },
      { label: 'Start another', kind: 'primary', value: true },
    ],
  });
  if (again) {
    $('#session-tag').value = done.tag;
    syncTagChips();
    openDashboard('focus');
  }
}

export function init() {
  $('#timer-main').addEventListener('click', () => openDashboard('focus'));
  $('#timer-toggle').addEventListener('click', togglePause);
  $('#live-pause').addEventListener('click', togglePause);
  $('#live-stop').addEventListener('click', endEarly);
  $('#session-form').addEventListener('submit', startSession);
  $('#session-tag').addEventListener('input', syncTagChips);
  for (const chip of document.querySelectorAll('.durations .chip')) {
    chip.addEventListener('click', () => selectMinutes(Number(chip.dataset.minutes)));
  }
  $('#session-minutes').addEventListener('input', () => {
    const value = Number.parseInt($('#session-minutes').value, 10);
    for (const chip of document.querySelectorAll('.durations .chip')) {
      chip.classList.toggle('active', Number(chip.dataset.minutes) === value);
    }
  });
  document.addEventListener('ulf:dashboard-open', loadTags);
  selectMinutes(25);

  on(EVENTS.session, (snapshot) => {
    store.session = snapshot;
    render();
  });
  on(EVENTS.tick, (snapshot) => {
    store.session = snapshot;
    render();
  });
  on(EVENTS.sessionDone, onCompleted);
}
