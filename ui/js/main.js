// Entry point: wires the modules together and loads the initial state.

import { api, on, errText, EVENTS } from './api.js';
import { store, status, updateStatusRight } from './ui.js';
import * as browser from './browser.js';
import * as policy from './policy.js';
import * as session from './session.js';
import * as notes from './notes.js';
import * as dashboard from './dashboard.js';

const embedNotices = new Map();

function wireNotifications() {
  on(EVENTS.blocked, (event) => {
    store.blockedToday += 1;
    updateStatusRight();
    const prefix = event.kind === 'download' ? 'Download from ' : event.kind === 'popup' ? 'Popup to ' : '';
    status(`${prefix}${event.host} is blocked — back to study.`, 'block', 6000);
    if (dashboard.isDashboardOpen()) dashboard.refreshStats();
  });

  // Embedded frames (ads, video players) are silently refused; mention it at most every 30s per site.
  on(EVENTS.embedBlocked, (event) => {
    const last = embedNotices.get(event.host) || 0;
    if (Date.now() - last < 30000) return;
    embedNotices.set(event.host, Date.now());
    status(`Embedded content from ${event.host} was blocked.`, 'muted', 3500);
  });

  on(EVENTS.download, (event) => {
    if (event.success) status(event.path ? `Downloaded to ${event.path}` : 'Download finished.', 'success', 8000);
    else status('Download failed.', 'error');
  });
}

// Surface unexpected script errors instead of failing silently.
window.addEventListener('error', (e) => status(`Interface error: ${e.message}`, 'error', 10000));
window.addEventListener('unhandledrejection', (e) => status(`Interface error: ${errText(e.reason)}`, 'error', 10000));

async function boot() {
  browser.init();
  policy.init();
  session.init();
  notes.init();
  dashboard.init();
  wireNotifications();

  try {
    await api.setContentVisible(true);
    const [policySnapshot, sessionSnapshot, browserSnapshot] = await Promise.all([
      api.getPolicy(),
      api.getSession(),
      api.browserState(),
    ]);
    store.policy = policySnapshot;
    store.session = sessionSnapshot;
    store.browser = browserSnapshot;
    policy.renderPolicy();
    session.render();
    browser.renderTabs();

    await browser.pushBounds();
    if (!browserSnapshot.tabs.length) await browser.newTab();

    await notes.load();
    await dashboard.refreshStats();
  } catch (e) {
    status(`Startup problem: ${errText(e)}`, 'error', 0);
  }
}

boot();
