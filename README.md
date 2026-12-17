# ULF — study & focus browser

A desktop browser built for studying, written in Rust with Tauri v2. While study
mode is on, only the sites on your allow-list open; everything else lands on a
"Blocked — Back to Study" screen and is logged. Timed focus sessions lock the
rules so a weak moment can't undo them with one click, and everything you do is
stored locally in SQLite.

![ULF start page with the notes panel](docs/start-page.png)
![The Blocked — Back to Study screen](docs/blocked.png)

## Features

- **Strict study mode (allow-list).** Only allowed sites (plus ULF's own pages) load.
  Blocked navigations, popups and downloads are refused, logged to SQLite, and the
  tab shows a clear *Blocked — Back to Study* screen with a link back to the last
  allowed page. Turning study mode on also closes any open tab that is no longer allowed.
- **Clean pattern matching.**

  | Pattern            | Allows                                                     |
  |--------------------|------------------------------------------------------------|
  | `docs.rs`          | `docs.rs` and `www.docs.rs`, any path                      |
  | `*.example.edu`    | `example.edu` and every subdomain at any depth             |
  | `github.com/ulfxo` | only `/ulfxo` and the paths below it (segment-aware)       |
  | `https://site.org` | optional scheme pins the match to http or https            |
  | `localhost:8080`   | optional port must match too                               |

  Hosts are case-insensitive and IDN-normalised; `evil-docs.rs` or `docs.rs.evil.com`
  never match `docs.rs`. `file:`, `data:`, `javascript:` and other non-web links are
  closed in study mode.
- **Focus sessions with a lock.** 25 / 50 / 90 minutes or any length from 1 to 600 minutes,
  with a tag (`rust`, `math`, `physics`…). Pause and resume at any time. A session always
  enforces study mode. While it runs, adding or removing allow-list entries, turning
  study mode off or ending early requires typing a freshly generated phrase
  (e.g. `unlock cedar orbit willow`). Paste is blocked, the phrase expires after two
  minutes, and the backend checks it too, so the UI can't be bypassed. You get a
  desktop notification when the session completes.
- **Browser basics.** Tabs (each one its own webview), address bar with search fallback,
  back / forward / reload / start page, `target=_blank` links and popups open as tabs.
- **Split view.** A resizable notes + checklist panel stays next to the page; notes autosave.
- **Local analytics & export.** Total and daily study time, the last 7 days, sessions by tag,
  completion rate, blocked attempts and the most-blocked sites. Export sessions, blocked
  attempts or the allow-list to **CSV** or **JSON**, or everything to a single JSON file.

## Run it

### 1. Prerequisites

- Rust (stable, 1.80+): <https://rustup.rs>
- Platform dependencies for Tauri v2: <https://v2.tauri.app/start/prerequisites/>
  - **Windows:** Microsoft C++ Build Tools; WebView2 (preinstalled on Windows 10/11).
  - **macOS:** Xcode Command Line Tools (`xcode-select --install`).
  - **Debian/Ubuntu:**
    ```sh
    sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file \
      libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
    ```

No Node.js is needed: the interface is plain HTML/CSS/JS served straight from `ui/`.

### 2. Start in development

```sh
cd src-tauri
cargo run
```

or, with the Tauri CLI (`cargo install tauri-cli --version "^2" --locked`), from the repo root:

```sh
cargo tauri dev
```

### 3. Build an installer

```sh
cargo tauri build
```

Bundles land in `src-tauri/target/release/bundle/`.

### Tests

```sh
cd src-tauri
cargo test            # pattern matching, policy, lock, database, stats, export, sessions
cargo clippy --all-targets -- -D warnings
```

## How it works

```
┌ main window ─────────────────────────────────────────────────┐
│ "ui" webview (whole window): tabs · address bar · timer ·    │
│ notes panel · status bar · dashboard · dialogs               │
│   ┌ "tab-N" child webviews ───────────────┐                  │
│   │ one per tab, placed over the content  │   notes panel    │
│   │ slot; only the active one is shown    │                  │
│   └───────────────────────────────────────┘                  │
└──────────────────────────────────────────────────────────────┘
```

- **Multi-webview.** The window is created with `tauri::window::WindowBuilder` and each tab
  is added with `Window::add_child` (Tauri's `unstable` feature). The UI reports the
  content-slot rectangle (`set_content_bounds`), and the backend positions every tab
  webview there. When the dashboard or a dialog covers the content area, the active tab
  is hidden, because native webviews always draw above the UI's HTML.
- **No deadlocks on Windows.** Every command that creates or drives webviews is `async`,
  so it runs on the async runtime, not the main thread that WebView2 needs.
  Navigation callbacks only decide; any follow-up work is spawned.
- **Navigation guard.** Each tab has an `on_navigation` handler that checks the in-memory
  policy and cancels disallowed loads. Popups go through `on_new_window`, downloads through
  `on_download`, and in-page `history.pushState` changes are re-checked whenever the page title changes.
- **Embedded frames.** WebKitGTK (Linux) and WKWebView (macOS) also report iframe navigations
  to the handler. ULF asks the page whether the URL belongs to an embedded frame; if so, only
  that frame is refused (no full-page block screen and no stats entry). WebView2 only reports
  top-level navigations, so on Windows iframes are not filtered at all.
- **Built-in pages.** The start page and block screen are served by a custom `ulf://` scheme
  (`http://ulf.localhost` on Windows). They have no script and no access to Tauri APIs.
- **Security.** The only capability (`capabilities/ui.json`) is granted to the `ui` webview.
  Websites in tabs are remote origins, so Tauri refuses every app command they might try.
  The `ui` webview itself can only navigate to the bundled app.
- **Storage.** `ulf.sqlite3` in the app data directory
  (Windows `%APPDATA%\io.github.ulfxo.ulf`, macOS `~/Library/Application Support/io.github.ulfxo.ulf`,
  Linux `~/.local/share/io.github.ulfxo.ulf`). Timestamps are UTC; stats group by your local day.
  If the app is closed during a session, the session is saved as `interrupted`.

### Source map

| File | Purpose |
|------|---------|
| `src-tauri/src/whitelist.rs` | pattern parser/matcher and the study-mode policy (pure, unit-tested) |
| `src-tauri/src/browser.rs` | tabs, webview creation, navigation/new-window/download guards, frame probe |
| `src-tauri/src/pages.rs` | `ulf://` start page and blocked screen |
| `src-tauri/src/session.rs` | focus sessions, ticker thread, notification |
| `src-tauri/src/lock.rs` | unlock-phrase challenge |
| `src-tauri/src/policy.rs` | study mode, allow-list and settings commands |
| `src-tauri/src/notes.rs` | notes and checklist commands |
| `src-tauri/src/export.rs` | stats command and JSON/CSV export |
| `src-tauri/src/db.rs` | SQLite schema, migrations and queries |
| `ui/js/*.js` | interface modules (`browser`, `policy`, `session`, `notes`, `dashboard`, `ui`, `api`) |

## Keyboard shortcuts

When the ULF interface has focus (not the web page itself):

| Keys | Action |
|------|--------|
| `Ctrl/⌘ + T` | new tab |
| `Ctrl/⌘ + W` | close tab |
| `Ctrl/⌘ + L` | focus the address bar |
| `Ctrl/⌘ + R`, `F5` | reload the page |
| `Ctrl + Tab` / `Ctrl + Shift + Tab` | next / previous tab |
| `Alt + ←` / `Alt + →` | back / forward |
| `Ctrl/⌘ + Shift + D` | toggle the dashboard |
| `Esc` | close the dashboard or dialog |

## Known limits

- Search: text that isn't an address goes to the search template (DuckDuckGo by default,
  editable in the dashboard). In study mode the search site itself must be allowed.
- Sub-resources (scripts, images, CDNs) are not filtered. The allow-list controls which pages
  you can be on, so sites keep working.
- Tabs are not restored after a restart. Notes, checklist, allow-list and stats are.
