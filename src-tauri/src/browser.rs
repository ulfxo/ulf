//! Tabs as child webviews of the main window, plus every navigation guard.
//!
//! Window layout: the `ui` webview fills the window (toolbar, notes panel,
//! status bar, dashboard). Each tab is a separate child webview placed over the
//! content slot that the UI reports through `set_content_bounds`; only the
//! active tab is shown.
//!
//! All commands here are `async`: they run on the async runtime instead of the
//! main thread, so creating or driving webviews never deadlocks WebView2.

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Rect, Webview, WebviewUrl};
use url::Url;

use crate::error::{Error, Result};
use crate::pages::{self, PageKind};
use crate::state::{AppState, EVT_BLOCKED, EVT_DOWNLOAD, EVT_EMBED_BLOCKED, EVT_TABS};
use crate::whitelist::is_app_url;

pub const MAIN_WINDOW: &str = "main";
pub const UI_WEBVIEW: &str = "ui";

/// WebView2 only reports top-level navigations to the handler; WebKitGTK and
/// WKWebView also report sub-frame (iframe) navigations, which need telling apart.
const HANDLER_SEES_FRAMES: bool = cfg!(not(windows));
const FRAME_PROBE_TIMEOUT: Duration = Duration::from_millis(1200);

/// Injected into every tab's top frame: remembers the last link the user
/// clicked or form they submitted, so a blocked navigation the user asked for
/// is never mistaken for an embedded frame from the same site.
const INTENT_SCRIPT: &str = r#"(function () {
  if (window.top !== window) return;
  var remember = function (raw) {
    try {
      Object.defineProperty(window, '__ulfIntent', {
        value: { href: new URL(raw, document.baseURI).href, at: Date.now() },
        configurable: true, enumerable: false, writable: false
      });
    } catch (e) {}
  };
  document.addEventListener('click', function (e) {
    var a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
    if (a) remember(a.href);
  }, true);
  document.addEventListener('submit', function (e) {
    var f = e.target;
    if (f && f.action) remember(f.action);
  }, true);
})();"#;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 88.0,
            width: 900.0,
            height: 600.0,
        }
    }
}

impl Bounds {
    fn sanitized(self) -> Self {
        let finite = |v: f64, fallback: f64| if v.is_finite() { v } else { fallback };
        Self {
            x: finite(self.x, 0.0).max(0.0).round(),
            y: finite(self.y, 0.0).max(0.0).round(),
            width: finite(self.width, 1.0).max(1.0).round(),
            height: finite(self.height, 1.0).max(1.0).round(),
        }
    }

    fn rect(self) -> Rect {
        Rect {
            position: LogicalPosition::new(self.x, self.y).into(),
            size: LogicalSize::new(self.width, self.height).into(),
        }
    }
}

#[derive(Debug, Clone)]
struct Tab {
    id: u32,
    label: String,
    url: String,
    title: String,
    loading: bool,
    /// Last real web page shown, used for the blocked screen's "Back to study".
    last_allowed: Option<String>,
}

impl Tab {
    fn info(&self) -> TabInfo {
        let (kind, display_url) = pages::classify(&self.url);
        let title = if !self.title.trim().is_empty() && kind == PageKind::Web {
            self.title.trim().to_string()
        } else {
            match kind {
                PageKind::Home => "Start page".to_string(),
                PageKind::Blocked => "Blocked".to_string(),
                PageKind::Web => Url::parse(&self.url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .unwrap_or_else(|| "New tab".to_string()),
            }
        };
        TabInfo {
            id: self.id,
            url: self.url.clone(),
            display_url,
            title,
            kind,
            loading: self.loading,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TabInfo {
    pub id: u32,
    pub url: String,
    pub display_url: String,
    pub title: String,
    pub kind: PageKind,
    pub loading: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BrowserSnapshot {
    pub tabs: Vec<TabInfo>,
    pub active: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
struct BlockedEvent {
    url: String,
    host: String,
    tab_id: Option<u32>,
    kind: &'static str,
}

#[derive(Debug, Clone, Serialize)]
struct DownloadNotice {
    url: String,
    path: Option<String>,
    success: bool,
}

#[derive(Debug)]
pub struct Tabs {
    next_id: u32,
    order: Vec<u32>,
    map: HashMap<u32, Tab>,
    active: Option<u32>,
    bounds: Bounds,
    content_visible: bool,
}

impl Tabs {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            order: Vec::new(),
            map: HashMap::new(),
            active: None,
            bounds: Bounds::default(),
            content_visible: true,
        }
    }

    fn snapshot(&self) -> BrowserSnapshot {
        BrowserSnapshot {
            tabs: self
                .order
                .iter()
                .filter_map(|id| self.map.get(id))
                .map(Tab::info)
                .collect(),
            active: self.active,
        }
    }

    fn label(&self, id: u32) -> Option<String> {
        self.map.get(&id).map(|t| t.label.clone())
    }

    fn resolve(&self, id: Option<u32>) -> Option<u32> {
        id.filter(|id| self.map.contains_key(id)).or(self.active)
    }

    /// Removes a tab and returns it with the neighbour that should become active.
    fn remove(&mut self, id: u32) -> Option<(Tab, Option<u32>)> {
        let index = self.order.iter().position(|&t| t == id)?;
        self.order.remove(index);
        let tab = self.map.remove(&id)?;
        let neighbour = self
            .order
            .get(index)
            .or_else(|| index.checked_sub(1).and_then(|i| self.order.get(i)))
            .copied();
        Some((tab, neighbour))
    }
}

impl Default for Tabs {
    fn default() -> Self {
        Self::new()
    }
}

// ---------- helpers ----------

fn state(app: &AppHandle) -> tauri::State<'_, AppState> {
    app.state::<AppState>()
}

pub fn emit_tabs(app: &AppHandle) {
    let snapshot = state(app).tabs().snapshot();
    let _ = app.emit_to(UI_WEBVIEW, EVT_TABS, snapshot);
}

fn tab_webview(app: &AppHandle, id: u32) -> Option<Webview> {
    let label = state(app).tabs().label(id)?;
    app.get_webview(&label)
}

fn allowed(app: &AppHandle, url: &Url) -> bool {
    state(app).policy().allows(url)
}

fn webview_url(url: Url) -> WebviewUrl {
    if matches!(url.scheme(), "http" | "https") {
        WebviewUrl::External(url)
    } else {
        WebviewUrl::CustomProtocol(url)
    }
}

/// Turns address-bar text into a URL: full URLs pass through, bare hosts get
/// `https://` (`http://` for localhost), anything else becomes a search.
pub fn resolve_input(input: &str, search_template: &str) -> Url {
    let text = input.trim();
    if text.is_empty() {
        return pages::home_url();
    }
    if let Ok(url) = Url::parse(text) {
        let internal = crate::whitelist::is_internal(&url);
        if matches!(url.scheme(), "http" | "https")
            || (internal && !is_app_url(&url))
            || url.as_str() == "about:blank"
        {
            return url;
        }
    }
    let looks_like_host = !text.contains(char::is_whitespace)
        && !text.starts_with('.')
        && (text.contains('.') || text.starts_with("localhost"));
    if looks_like_host {
        let local = text.starts_with("localhost") || text.starts_with("127.");
        let candidate = format!("{}://{text}", if local { "http" } else { "https" });
        if let Ok(url) = Url::parse(&candidate) {
            if url.host_str().is_some_and(|h| !h.is_empty()) {
                return url;
            }
        }
    }
    search_url(search_template, text)
}

fn search_url(template: &str, query: &str) -> Url {
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    Url::parse(&template.replace("{q}", &encoded))
        .or_else(|_| Url::parse(&crate::db::DEFAULT_SEARCH_URL.replace("{q}", &encoded)))
        .expect("default search url is valid")
}

/// Logs a blocked top-level attempt (once per burst) and tells the UI.
pub fn record_blocked(app: &AppHandle, tab_id: Option<u32>, url: &Url, kind: &'static str) {
    let url_text = url.to_string();
    let st = state(app);
    if st.is_repeat_block(&url_text) {
        return;
    }
    let host = url
        .host_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}:", url.scheme()));
    let session_id = st.session_id();
    let _ = app.emit_to(
        UI_WEBVIEW,
        EVT_BLOCKED,
        BlockedEvent {
            url: url_text.clone(),
            host: host.clone(),
            tab_id,
            kind,
        },
    );
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(e) = app
            .state::<AppState>()
            .db()
            .log_blocked(&url_text, &host, session_id)
        {
            eprintln!("[ulf] could not log blocked attempt: {e}");
        }
    });
}

/// Replaces the tab's page with the "Blocked — Back to Study" screen.
fn show_blocked_page(app: &AppHandle, id: u32, target: &Url, log: bool) {
    if log {
        record_blocked(app, Some(id), target, "navigation");
    }
    let (label, back) = {
        let st = state(app);
        let tabs = st.tabs();
        let Some(tab) = tabs.map.get(&id) else {
            return;
        };
        (tab.label.clone(), tab.last_allowed.clone())
    };
    let page = pages::blocked_url(target, back.as_deref(), log);
    if let Some(webview) = app.get_webview(&label) {
        if let Err(e) = webview.navigate(page) {
            eprintln!("[ulf] could not show the blocked page: {e}");
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameProbe {
    Embedded,
    TopLevel,
    Unknown,
}

/// Asks the page whether `target` belongs to an iframe/embed it contains.
async fn probe_frame(webview: &Webview, target: &Url) -> FrameProbe {
    let target_json = match serde_json::to_string(target.as_str()) {
        Ok(json) => json,
        Err(_) => return FrameProbe::Unknown,
    };
    let script = format!(
        r#"(function (raw) {{
  try {{
    var t = new URL(raw);
    var intent = window.__ulfIntent;
    if (intent && Date.now() - intent.at < 4000) {{
      try {{ var iu = new URL(intent.href); if (iu.href === t.href || iu.host === t.host) return 'top'; }} catch (e) {{}}
    }}
    var resolve = function (src) {{
      if (!src) return null;
      try {{ return new URL(src, document.baseURI); }} catch (e) {{ return null; }}
    }};
    var scan = function (doc, depth, sameHostCounts) {{
      if (!doc || depth > 4) return false;
      var els = doc.querySelectorAll('iframe, frame, embed, object');
      for (var i = 0; i < els.length; i++) {{
        var el = els[i];
        var srcs = [resolve(el.getAttribute('src')), resolve(el.getAttribute('data'))];
        for (var j = 0; j < srcs.length; j++) {{
          var u = srcs[j];
          if (u && (u.href === t.href || (sameHostCounts && u.host === t.host))) return true;
        }}
        try {{ if (scan(el.contentDocument, depth + 1, sameHostCounts)) return true; }} catch (e) {{}}
      }}
      return false;
    }};
    return (scan(document, 0, false) || scan(document, 0, true)) ? 'embedded' : 'top';
  }} catch (e) {{ return 'unknown'; }}
}})({target_json})"#
    );

    let (tx, rx) = mpsc::channel::<String>();
    if webview
        .eval_with_callback(script, move |result| {
            let _ = tx.send(result);
        })
        .is_err()
    {
        return FrameProbe::Unknown;
    }
    let answer =
        tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(FRAME_PROBE_TIMEOUT)).await;
    match answer {
        Ok(Ok(raw)) => match raw.trim().trim_matches('"') {
            "embedded" => FrameProbe::Embedded,
            "top" => FrameProbe::TopLevel,
            _ => FrameProbe::Unknown,
        },
        _ => FrameProbe::Unknown,
    }
}

async fn handle_blocked_navigation(app: AppHandle, id: u32, target: Url) {
    let Some(webview) = tab_webview(&app, id) else {
        return;
    };
    let probe = if HANDLER_SEES_FRAMES {
        probe_frame(&webview, &target).await
    } else {
        FrameProbe::TopLevel
    };
    match probe {
        FrameProbe::TopLevel => show_blocked_page(&app, id, &target, true),
        FrameProbe::Embedded => {
            let host = target.host_str().unwrap_or_default().to_string();
            let _ = app.emit_to(
                UI_WEBVIEW,
                EVT_EMBED_BLOCKED,
                BlockedEvent {
                    url: target.to_string(),
                    host,
                    tab_id: Some(id),
                    kind: "embedded",
                },
            );
        }
        // The navigation is already cancelled; log it and let the UI say so.
        FrameProbe::Unknown => record_blocked(&app, Some(id), &target, "navigation"),
    }
}

/// Runs on the UI thread for every navigation request: decide fast, act later.
fn on_tab_navigation(app: &AppHandle, id: u32, url: &Url) -> bool {
    if allowed(app, url) {
        return true;
    }
    let app = app.clone();
    let url = url.clone();
    tauri::async_runtime::spawn(handle_blocked_navigation(app, id, url));
    false
}

fn on_tab_page_load(app: &AppHandle, id: u32, url: &Url, event: PageLoadEvent) {
    {
        let st = state(app);
        let mut tabs = st.tabs();
        let Some(tab) = tabs.map.get_mut(&id) else {
            return;
        };
        let text = url.to_string();
        let started = matches!(event, PageLoadEvent::Started);
        if started && tab.url != text {
            tab.title.clear();
        }
        tab.loading = started;
        if pages::classify(&text).0 == PageKind::Web {
            tab.last_allowed = Some(text.clone());
        }
        tab.url = text;
    }
    emit_tabs(app);
}

/// Title changes also reveal in-page (history.pushState) navigation, which never
/// reaches the navigation handler — so the URL is re-checked here.
async fn on_tab_title(app: AppHandle, id: u32, title: String) {
    {
        let st = state(&app);
        let mut tabs = st.tabs();
        match tabs.map.get_mut(&id) {
            Some(tab) => tab.title = title,
            None => return,
        }
    }
    if let Some(current) = tab_webview(&app, id).and_then(|w| w.url().ok()) {
        let text = current.to_string();
        let kind = pages::classify(&text).0;
        {
            let st = state(&app);
            let mut tabs = st.tabs();
            if let Some(tab) = tabs.map.get_mut(&id) {
                if kind == PageKind::Web {
                    tab.url = text;
                }
            }
        }
        if kind == PageKind::Web && !allowed(&app, &current) {
            show_blocked_page(&app, id, &current, true);
        }
    }
    emit_tabs(&app);
}

fn on_tab_download(app: &AppHandle, id: u32, event: DownloadEvent<'_>) -> bool {
    match event {
        DownloadEvent::Requested { url, .. } => {
            let ok = allowed(app, &url);
            if !ok {
                record_blocked(app, Some(id), &url, "download");
            }
            ok
        }
        DownloadEvent::Finished { url, path, success } => {
            let _ = app.emit_to(
                UI_WEBVIEW,
                EVT_DOWNLOAD,
                DownloadNotice {
                    url: url.to_string(),
                    path: path.map(|p| p.display().to_string()),
                    success,
                },
            );
            true
        }
        _ => true,
    }
}

fn tab_builder(app: &AppHandle, id: u32, label: &str, url: Url) -> WebviewBuilder<tauri::Wry> {
    let nav_app = app.clone();
    let load_app = app.clone();
    let title_app = app.clone();
    let popup_app = app.clone();
    let download_app = app.clone();

    WebviewBuilder::new(label, webview_url(url))
        .zoom_hotkeys_enabled(true)
        .initialization_script(INTENT_SCRIPT)
        .on_navigation(move |url| on_tab_navigation(&nav_app, id, url))
        .on_page_load(move |_webview, payload| {
            on_tab_page_load(&load_app, id, payload.url(), payload.event())
        })
        .on_document_title_changed(move |_webview, title| {
            tauri::async_runtime::spawn(on_tab_title(title_app.clone(), id, title));
        })
        .on_new_window(move |url, _features| {
            // Popups and target=_blank links open as ULF tabs, under the same rules.
            let app = popup_app.clone();
            tauri::async_runtime::spawn(async move {
                if url.as_str() == "about:blank" {
                    return;
                }
                if allowed(&app, &url) {
                    if let Err(e) = open_tab(&app, url, true) {
                        eprintln!("[ulf] could not open a new tab: {e}");
                    }
                } else {
                    record_blocked(&app, Some(id), &url, "popup");
                }
            });
            NewWindowResponse::Deny
        })
        .on_download(move |_webview, event| on_tab_download(&download_app, id, event))
}

fn open_tab(app: &AppHandle, target: Url, activate: bool) -> Result<TabInfo> {
    let window = app
        .get_window(MAIN_WINDOW)
        .ok_or_else(|| Error::invalid("the main window is not available"))?;

    let blocked_target = (!allowed(app, &target)).then(|| target.clone());
    let initial = match &blocked_target {
        Some(t) => pages::blocked_url(t, None, true),
        None => target,
    };

    let (id, label, bounds) = {
        let st = state(app);
        let mut tabs = st.tabs();
        let id = tabs.next_id;
        tabs.next_id += 1;
        let label = format!("tab-{id}");
        tabs.order.push(id);
        tabs.map.insert(
            id,
            Tab {
                id,
                label: label.clone(),
                url: initial.to_string(),
                title: String::new(),
                loading: true,
                last_allowed: None,
            },
        );
        (id, label, tabs.bounds)
    };
    if let Some(t) = &blocked_target {
        record_blocked(app, Some(id), t, "navigation");
    }

    let builder = tab_builder(app, id, &label, initial);
    let webview = match window.add_child(
        builder,
        LogicalPosition::new(bounds.x, bounds.y),
        LogicalSize::new(bounds.width, bounds.height),
    ) {
        Ok(webview) => webview,
        Err(e) => {
            state(app).tabs().remove(id);
            emit_tabs(app);
            return Err(e.into());
        }
    };

    if activate {
        show_only(app, id)?;
    } else {
        let _ = webview.hide();
    }
    emit_tabs(app);
    state(app)
        .tabs()
        .map
        .get(&id)
        .map(Tab::info)
        .ok_or_else(|| Error::invalid("the tab closed while opening"))
}

/// Makes `id` the active tab and shows it (if content is visible); hides the rest.
fn show_only(app: &AppHandle, id: u32) -> Result<()> {
    let (show, hide, visible) = {
        let st = state(app);
        let mut tabs = st.tabs();
        let Some(show) = tabs.label(id) else {
            return Err(Error::invalid("that tab no longer exists"));
        };
        tabs.active = Some(id);
        let hide: Vec<String> = tabs
            .map
            .values()
            .filter(|t| t.id != id)
            .map(|t| t.label.clone())
            .collect();
        (show, hide, tabs.content_visible)
    };
    for label in hide {
        if let Some(webview) = app.get_webview(&label) {
            let _ = webview.hide();
        }
    }
    if let Some(webview) = app.get_webview(&show) {
        if visible {
            webview.show()?;
        } else {
            webview.hide()?;
        }
    }
    Ok(())
}

/// Sends tabs showing a page that the current policy forbids to the blocked screen.
pub fn enforce_open_tabs(app: &AppHandle) {
    let policy = state(app).policy().clone();
    let offenders: Vec<(u32, Url)> = {
        let st = state(app);
        let tabs = st.tabs();
        tabs.order
            .iter()
            .filter_map(|id| {
                let tab = tabs.map.get(id)?;
                let url = Url::parse(&tab.url).ok()?;
                (!policy.allows(&url)).then_some((*id, url))
            })
            .collect()
    };
    for (id, url) in offenders {
        show_blocked_page(app, id, &url, false);
    }
}

/// Creates the main window with the UI webview filling it.
pub fn create_main_window(app: &AppHandle) -> Result<()> {
    let window = tauri::window::WindowBuilder::new(app, MAIN_WINDOW)
        .title("ULF")
        .inner_size(1360.0, 860.0)
        .min_inner_size(980.0, 620.0)
        .center()
        .build()?;
    let size = window
        .inner_size()?
        .to_logical::<f64>(window.scale_factor()?);
    let ui = WebviewBuilder::new(UI_WEBVIEW, WebviewUrl::App("index.html".into()))
        .auto_resize()
        // The UI webview may only ever show the bundled app.
        .on_navigation(is_app_url);
    window.add_child(ui, LogicalPosition::new(0.0, 0.0), size)?;
    Ok(())
}

// ---------- commands ----------

#[tauri::command]
pub async fn browser_state(app: AppHandle) -> Result<BrowserSnapshot> {
    Ok(state(&app).tabs().snapshot())
}

#[tauri::command]
pub async fn new_tab(app: AppHandle, input: Option<String>) -> Result<TabInfo> {
    let target = match input.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => {
            let template = state(&app).db().search_url()?;
            resolve_input(text, &template)
        }
        None => pages::home_url(),
    };
    open_tab(&app, target, true)
}

#[tauri::command]
pub async fn close_tab(app: AppHandle, id: u32) -> Result<()> {
    let (removed, next) = {
        let st = state(&app);
        let mut tabs = st.tabs();
        let Some((tab, neighbour)) = tabs.remove(id) else {
            return Ok(());
        };
        let next = if tabs.active == Some(id) {
            neighbour
        } else {
            tabs.active
        };
        tabs.active = next;
        (tab, next)
    };
    if let Some(webview) = app.get_webview(&removed.label) {
        webview.close()?;
    }
    match next {
        Some(next) => show_only(&app, next)?,
        None => {
            open_tab(&app, pages::home_url(), true)?;
        }
    }
    emit_tabs(&app);
    Ok(())
}

#[tauri::command]
pub async fn activate_tab(app: AppHandle, id: u32) -> Result<()> {
    show_only(&app, id)?;
    emit_tabs(&app);
    Ok(())
}

#[tauri::command]
pub async fn navigate(app: AppHandle, id: Option<u32>, input: String) -> Result<()> {
    let template = state(&app).db().search_url()?;
    let target = resolve_input(&input, &template);
    let tab = state(&app).tabs().resolve(id);
    let Some(tab) = tab else {
        open_tab(&app, target, true)?;
        return Ok(());
    };
    if !allowed(&app, &target) {
        show_blocked_page(&app, tab, &target, true);
        return Ok(());
    }
    let webview =
        tab_webview(&app, tab).ok_or_else(|| Error::invalid("that tab no longer exists"))?;
    webview.navigate(target)?;
    Ok(())
}

fn active_webview(app: &AppHandle, id: Option<u32>) -> Result<Webview> {
    let tab = state(app)
        .tabs()
        .resolve(id)
        .ok_or_else(|| Error::invalid("no tab is open"))?;
    tab_webview(app, tab).ok_or_else(|| Error::invalid("that tab no longer exists"))
}

#[tauri::command]
pub async fn go_back(app: AppHandle, id: Option<u32>) -> Result<()> {
    active_webview(&app, id)?.eval("history.back()")?;
    Ok(())
}

#[tauri::command]
pub async fn go_forward(app: AppHandle, id: Option<u32>) -> Result<()> {
    active_webview(&app, id)?.eval("history.forward()")?;
    Ok(())
}

#[tauri::command]
pub async fn reload_tab(app: AppHandle, id: Option<u32>) -> Result<()> {
    active_webview(&app, id)?.reload()?;
    Ok(())
}

#[tauri::command]
pub async fn go_home(app: AppHandle, id: Option<u32>) -> Result<()> {
    active_webview(&app, id)?.navigate(pages::home_url())?;
    Ok(())
}

#[tauri::command]
pub async fn set_content_bounds(app: AppHandle, bounds: Bounds) -> Result<()> {
    let bounds = bounds.sanitized();
    let labels: Vec<String> = {
        let st = state(&app);
        let mut tabs = st.tabs();
        if tabs.bounds == bounds {
            return Ok(());
        }
        tabs.bounds = bounds;
        tabs.map.values().map(|t| t.label.clone()).collect()
    };
    for label in labels {
        if let Some(webview) = app.get_webview(&label) {
            webview.set_bounds(bounds.rect())?;
        }
    }
    Ok(())
}

/// Hides the page while the UI draws something over the content area
/// (dashboard, dialogs) — native webviews always sit above the UI's HTML.
#[tauri::command]
pub async fn set_content_visible(app: AppHandle, visible: bool) -> Result<()> {
    let active = {
        let st = state(&app);
        let mut tabs = st.tabs();
        tabs.content_visible = visible;
        tabs.active
    };
    if let Some(id) = active {
        show_only(&app, id)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH: &str = "https://duckduckgo.com/?q={q}";

    #[test]
    fn address_bar_input_resolution() {
        assert_eq!(
            resolve_input("docs.rs", SEARCH).as_str(),
            "https://docs.rs/"
        );
        assert_eq!(
            resolve_input("  https://example.org/a ", SEARCH).as_str(),
            "https://example.org/a"
        );
        assert_eq!(
            resolve_input("localhost:3000", SEARCH).as_str(),
            "http://localhost:3000/"
        );
        assert_eq!(
            resolve_input("github.com/ulfxo/ULF", SEARCH).as_str(),
            "https://github.com/ulfxo/ULF"
        );
        assert_eq!(
            resolve_input("rust borrow checker", SEARCH).as_str(),
            "https://duckduckgo.com/?q=rust+borrow+checker"
        );
        assert_eq!(
            resolve_input("c++", SEARCH).as_str(),
            "https://duckduckgo.com/?q=c%2B%2B"
        );
        assert_eq!(resolve_input("", SEARCH), pages::home_url());
        assert!(resolve_input("javascript:alert(1)", SEARCH)
            .as_str()
            .starts_with("https://duckduckgo.com/"));
        assert!(resolve_input("file:///etc/passwd", SEARCH)
            .as_str()
            .starts_with("https://duckduckgo.com/"));
    }

    #[test]
    fn closing_tabs_picks_a_neighbour() {
        let mut tabs = Tabs::new();
        for id in 1..=3 {
            tabs.order.push(id);
            tabs.map.insert(
                id,
                Tab {
                    id,
                    label: format!("tab-{id}"),
                    url: "https://docs.rs/".into(),
                    title: String::new(),
                    loading: false,
                    last_allowed: None,
                },
            );
        }
        assert_eq!(tabs.remove(2).unwrap().1, Some(3));
        assert_eq!(tabs.remove(3).unwrap().1, Some(1));
        assert_eq!(tabs.remove(1).unwrap().1, None);
        assert!(tabs.remove(1).is_none());
    }

    #[test]
    fn tab_info_titles() {
        let tab = Tab {
            id: 1,
            label: "tab-1".into(),
            url: pages::home_url().to_string(),
            title: "ignored".into(),
            loading: false,
            last_allowed: None,
        };
        assert_eq!(tab.info().title, "Start page");
        let web = Tab {
            url: "https://docs.rs/serde".into(),
            title: String::new(),
            ..tab
        };
        assert_eq!(web.info().title, "docs.rs");
        assert_eq!(web.info().display_url, "https://docs.rs/serde");
    }

    #[test]
    fn bounds_are_sanitised() {
        let b = Bounds {
            x: -5.0,
            y: f64::NAN,
            width: 0.2,
            height: 400.6,
        }
        .sanitized();
        assert_eq!(
            b,
            Bounds {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 401.0
            }
        );
    }
}
