// Dashboard view: stats, export and search settings.

import { api, errText } from './api.js';
import { $, el, store, status, setOverlay, fmtDuration, updateStatusRight, quietEscape } from './ui.js';

let open = false;
let exporting = false;

export const isDashboardOpen = () => open;

export function openDashboard(section = null) {
  if (!open) {
    open = true;
    quietEscape(400);
    $('#dashboard').hidden = false;
    $('#btn-dashboard').setAttribute('aria-pressed', 'true');
    setOverlay('dashboard', true);
    refreshStats();
    loadSettings();
    document.dispatchEvent(new CustomEvent('ulf:dashboard-open'));
  }
  if (section) {
    const card = $(`#card-${section}`);
    if (card) card.scrollIntoView({ block: 'start', behavior: 'smooth' });
  }
}

export function closeDashboard() {
  if (!open) return;
  open = false;
  $('#dashboard').hidden = true;
  $('#btn-dashboard').setAttribute('aria-pressed', 'false');
  setOverlay('dashboard', false);
}

export function toggleDashboard() {
  if (open) closeDashboard();
  else openDashboard();
}

/* ---------- stats ---------- */

function table(headers, rows, numeric = []) {
  if (!rows.length) return el('p', { class: 'table-empty' }, 'Nothing yet.');
  return el(
    'table',
    { class: 'data' },
    el('thead', {}, el('tr', {}, headers.map((h, i) => el('th', { class: numeric.includes(i) ? 'num' : null }, h)))),
    el(
      'tbody',
      {},
      rows.map((cells) =>
        el('tr', {}, cells.map((cell, i) => {
          if (cell && typeof cell === 'object' && !(cell instanceof Node)) {
            return el('td', { class: cell.class || (numeric.includes(i) ? 'num' : null), title: cell.title || null }, cell.content);
          }
          return el('td', { class: numeric.includes(i) ? 'num' : null }, cell);
        })),
      ),
    ),
  );
}

function kpi(label, value, sub, tone = '') {
  return el('div', { class: `kpi ${tone}` }, el('div', { class: 'label' }, label), el('div', { class: 'value' }, value), el('div', { class: 'sub' }, sub));
}

function dayLabel(iso, isToday) {
  if (isToday) return 'Today';
  const [y, m, d] = iso.split('-').map(Number);
  return new Date(y, m - 1, d).toLocaleDateString(undefined, { weekday: 'short' });
}

function shortTime(stamp) {
  if (!stamp) return '—';
  const [date, time] = stamp.split(' ');
  return `${date.slice(5)} ${time ? time.slice(0, 5) : ''}`;
}

function renderStats(s) {
  $('#kpis').replaceChildren(
    kpi('Total study time', fmtDuration(s.total_focus_seconds), `${s.sessions_total} ${s.sessions_total === 1 ? 'session' : 'sessions'}`, 'accent'),
    kpi('Today', fmtDuration(s.today_focus_seconds), 'focused time'),
    kpi('Last 7 days', fmtDuration(s.week_focus_seconds), 'focused time'),
    kpi('Completed', `${s.sessions_completed}/${s.sessions_total}`, 'sessions finished on time'),
    kpi('Blocked attempts', String(s.blocked_total), `${s.blocked_today} today`, s.blocked_today ? 'alert' : ''),
  );

  const max = Math.max(1, ...s.last_7_days.map((d) => d.focus_seconds));
  $('#chart-7d').replaceChildren(
    ...s.last_7_days.map((d, i) => {
      const isToday = i === s.last_7_days.length - 1;
      const pct = Math.round((d.focus_seconds / max) * 100);
      return el(
        'div',
        { class: `bar${isToday ? ' today' : ''}`, title: `${d.date}: ${fmtDuration(d.focus_seconds)}` },
        el('span', { class: 'v' }, d.focus_seconds ? fmtDuration(d.focus_seconds) : '·'),
        el('div', { class: 'fill', style: `height:${Math.max(2, pct * 0.78)}%` }),
        el('span', { class: 'd' }, dayLabel(d.date, isToday)),
      );
    }),
  );

  $('#tag-table').replaceChildren(
    table(
      ['Tag', 'Sessions', 'Completed', 'Time'],
      s.by_tag.map((t) => [t.tag, t.sessions, t.completed, fmtDuration(t.focus_seconds)]),
      [1, 2, 3],
    ),
  );

  $('#sessions-table').replaceChildren(
    table(
      ['Started', 'Tag', 'Planned', 'Focused', 'Status'],
      s.recent_sessions.map((r) => [
        shortTime(r.started_at),
        r.tag,
        `${r.planned_minutes}m`,
        fmtDuration(r.focused_seconds),
        { content: el('span', { class: `status-tag ${r.status}` }, r.status) },
      ]),
      [2, 3],
    ),
  );

  $('#hosts-table').replaceChildren(
    table(['Site', 'Attempts'], s.top_blocked_hosts.map((h) => [h.host, h.attempts]), [1]),
  );

  $('#blocked-table').replaceChildren(
    table(
      ['When', 'Address'],
      s.recent_blocked.map((b) => [shortTime(b.attempted_at), { class: 'url', title: b.url, content: b.url.length > 90 ? `${b.url.slice(0, 90)}…` : b.url }]),
    ),
  );
}

export async function refreshStats() {
  try {
    const stats = await api.getStats();
    store.blockedToday = stats.blocked_today;
    updateStatusRight();
    if (open) renderStats(stats);
  } catch (e) {
    status(errText(e), 'error');
  }
}

/* ---------- export ---------- */

function syncExportOptions() {
  const csv = document.querySelector('input[name="format"]:checked').value === 'csv';
  const dataset = $('#export-dataset');
  dataset.querySelector('option[value="all"]').disabled = csv;
  if (csv && dataset.value === 'all') dataset.value = 'sessions';
}

async function exportData(e) {
  e.preventDefault();
  if (exporting) return;
  const format = document.querySelector('input[name="format"]:checked').value;
  const dataset = $('#export-dataset').value;
  const button = $('#export-form button[type="submit"]');
  exporting = true;
  button.disabled = true;
  try {
    const path = await api.exportData(format, dataset);
    if (path) status(`Exported to ${path}`, 'success', 9000);
    else status('Export cancelled.', 'muted');
  } catch (err) {
    status(errText(err), 'error');
  } finally {
    exporting = false;
    button.disabled = false;
    // The Escape that dismissed the native save dialog may be replayed into the page.
    quietEscape(1500);
  }
}

/* ---------- settings ---------- */

async function loadSettings() {
  try {
    const settings = await api.getSettings();
    const input = $('#search-url');
    if (document.activeElement !== input) input.value = settings.search_url;
  } catch (e) {
    status(errText(e), 'error');
  }
}

async function saveSearch(e) {
  e.preventDefault();
  try {
    const settings = await api.setSearchUrl($('#search-url').value);
    $('#search-url').value = settings.search_url;
    status('Search address saved.', 'success');
  } catch (err) {
    status(errText(err), 'error');
  }
}

export function init() {
  $('#btn-dashboard').addEventListener('click', toggleDashboard);
  $('#dash-close').addEventListener('click', closeDashboard);
  $('#stats-refresh').addEventListener('click', refreshStats);
  $('#export-form').addEventListener('submit', exportData);
  for (const radio of document.querySelectorAll('input[name="format"]')) radio.addEventListener('change', syncExportOptions);
  $('#search-form').addEventListener('submit', saveSearch);
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && open && !exporting && $('#modal').hidden) closeDashboard();
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'd') {
      e.preventDefault();
      toggleDashboard();
    }
  });
  syncExportOptions();
}
