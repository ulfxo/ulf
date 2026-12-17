//! ULF's built-in pages, served from the `ulf://` scheme (`http://ulf.localhost`
//! on Windows): the start page and the "Blocked — Back to Study" screen.
//! They are plain HTML with no script and no access to Tauri APIs.

use serde::Serialize;
use tauri::http::{header, Request, Response, StatusCode};
use tauri::{Manager, Runtime, UriSchemeContext};
use url::Url;

use crate::state::AppState;
use crate::whitelist::{Pattern, PAGE_SCHEME};

const PAGE_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PageKind {
    Web,
    Home,
    Blocked,
}

pub fn base_url() -> Url {
    let base = if cfg!(any(windows, target_os = "android")) {
        "http://ulf.localhost/"
    } else {
        "ulf://localhost/"
    };
    Url::parse(base).expect("static base url is valid")
}

pub fn home_url() -> Url {
    base_url().join("home").expect("static path is valid")
}

/// `logged` is false when the page was closed because study mode turned on,
/// rather than because the user tried to open it.
pub fn blocked_url(target: &Url, back: Option<&str>, logged: bool) -> Url {
    let mut url = base_url().join("blocked").expect("static path is valid");
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("url", target.as_str());
        if let Some(back) = back {
            query.append_pair("back", back);
        }
        if !logged {
            query.append_pair("why", "enforced");
        }
    }
    url
}

fn is_page_url(url: &Url) -> bool {
    url.scheme() == PAGE_SCHEME
        || (cfg!(any(windows, target_os = "android")) && url.host_str() == Some("ulf.localhost"))
}

/// What kind of document a tab shows, plus the text for the address bar.
pub fn classify(raw: &str) -> (PageKind, String) {
    let Ok(url) = Url::parse(raw) else {
        return (PageKind::Web, raw.to_string());
    };
    if !is_page_url(&url) {
        return (PageKind::Web, raw.to_string());
    }
    match url.path() {
        "/blocked" => {
            let target = url
                .query_pairs()
                .find(|(k, _)| k == "url")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            (PageKind::Blocked, target)
        }
        _ => (PageKind::Home, String::new()),
    }
}

pub fn handle<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let path = request.uri().path().to_string();
    let query: Vec<(String, String)> = request
        .uri()
        .query()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .into_owned()
                .collect()
        })
        .unwrap_or_default();
    let param = |name: &str| {
        query
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };

    match path.as_str() {
        "" | "/" | "/home" => html(StatusCode::OK, home_page(ctx.app_handle())),
        "/blocked" => html(
            StatusCode::OK,
            blocked_page(
                param("url").unwrap_or_default(),
                param("back"),
                param("why").as_deref() == Some("enforced"),
            ),
        ),
        "/favicon.ico" => Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Vec::new())
            .unwrap_or_else(|_| Response::new(Vec::new())),
        _ => html(
            StatusCode::NOT_FOUND,
            layout("Not found", "<main class=\"card\"><h1>Page not found</h1><p class=\"muted\">This ULF page does not exist.</p><a class=\"btn\" href=\"home\">Start page</a></main>"),
        ),
    }
}

fn html(status: StatusCode, body: String) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header("Content-Security-Policy", PAGE_CSP)
        .header("X-Content-Type-Options", "nosniff")
        .body(body.into_bytes())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn home_page<R: Runtime>(app: &tauri::AppHandle<R>) -> String {
    let state = app.state::<AppState>();
    let (study_mode, patterns): (bool, Vec<Pattern>) = {
        let policy = state.policy();
        (
            policy.study_mode,
            policy.rules.iter().map(|r| r.pattern.clone()).collect(),
        )
    };
    let session = state.session().as_ref().map(|s| s.snapshot());

    let status = match (&session, study_mode) {
        (Some(s), _) => format!(
            "<span class=\"pill focus\">Focus · {} · {} min left{}</span>",
            escape(&s.tag),
            s.remaining_seconds.div_ceil(60),
            if s.paused { " · paused" } else { "" }
        ),
        (None, true) => {
            "<span class=\"pill on\">Study mode on — only allowed sites open</span>".to_string()
        }
        (None, false) => {
            "<span class=\"pill off\">Study mode off — every site is reachable</span>".to_string()
        }
    };

    let mut cards = String::new();
    for pattern in &patterns {
        let label = pattern.canonical();
        let kind = match pattern.kind() {
            crate::whitelist::PatternKind::Domain => "site",
            crate::whitelist::PatternKind::Wildcard => "site + subdomains",
            crate::whitelist::PatternKind::Url => "section",
        };
        cards.push_str(&format!(
            "<a class=\"site\" href=\"{href}\"><span class=\"site-name\">{label}</span><span class=\"site-kind\">{kind}</span></a>",
            href = escape(&pattern.launch_url()),
            label = escape(&label),
        ));
    }
    if cards.is_empty() {
        cards.push_str("<p class=\"muted\">Your allow-list is empty. Add sites from <b>Dashboard → Allow-list</b>.</p>");
    }

    let body = format!(
        r#"<main class="wrap">
  <header class="hero">
    <div class="mark" aria-hidden="true"></div>
    <div>
      <h1>Ready to study.</h1>
      <p class="muted">Type an allowed address above, or pick one of your study sites.</p>
    </div>
  </header>
  <div class="status">{status}</div>
  <section>
    <h2>Allowed sites</h2>
    <div class="grid">{cards}</div>
  </section>
  <p class="foot muted">Start a focus session, edit the allow-list or export your stats from <b>Dashboard</b>. Your notes and checklist live in the panel on the right.</p>
</main>"#
    );
    layout("Start page", &body)
}

fn blocked_page(target: String, back: Option<String>, enforced: bool) -> String {
    let parsed = Url::parse(&target).ok();
    let host = parsed
        .as_ref()
        .and_then(|u| u.host_str().map(str::to_owned))
        .or_else(|| parsed.as_ref().map(|u| format!("{}: link", u.scheme())))
        .unwrap_or_else(|| "This address".to_string());
    // Only offer a "back" link to a normal web page; anything else falls back to the start page.
    let back_href = back
        .and_then(|b| Url::parse(&b).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|u| u.to_string())
        .unwrap_or_else(|| "home".to_string());
    let shown_url: String = target.chars().take(300).collect();
    let (lead, foot) = if enforced {
        (
            format!("Study mode is on, and <b>{}</b> isn't on your allow-list, so this tab was closed.", escape(&host)),
            "Pages that were already open are closed when study mode turns on; this does not count as a distraction attempt.",
        )
    } else {
        (
            format!("<b>{}</b> isn't on your allow-list.", escape(&host)),
            "This attempt was logged in your stats. If you really need this site for studying, add it under <b>Dashboard → Allow-list</b> — during a focus session that asks for the unlock phrase.",
        )
    };

    let body = format!(
        r#"<main class="card blocked">
  <div class="shield" aria-hidden="true">
    <svg viewBox="0 0 24 24" width="34" height="34"><path fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" d="M12 3l7 3v5c0 4.6-3 8.3-7 10-4-1.7-7-5.4-7-10V6l7-3z"/><path fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" d="M9 9l6 6M15 9l-6 6"/></svg>
  </div>
  <p class="eyebrow">Study mode</p>
  <h1>Blocked — Back to Study</h1>
  <p class="lead">{lead}</p>
  <p class="url">{url}</p>
  <div class="actions">
    <a class="btn primary" href="{back}">← Back to study</a>
    <a class="btn" href="home">Start page</a>
  </div>
  <p class="foot muted">{foot}</p>
</main>"#,
        url = escape(&shown_url),
        back = escape(&back_href),
    );
    layout("Blocked", &body)
}

fn layout(title: &str, body: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>
:root {{ color-scheme: dark; --bg:#0e1116; --card:#151a21; --line:#252c38; --text:#e7eaf0; --muted:#8a93a6; --amber:#f2b134; --green:#3fcf8e; --red:#ff6b6b; }}
* {{ box-sizing: border-box; }}
html, body {{ margin:0; min-height:100%; }}
body {{ background: radial-gradient(1200px 600px at 20% -10%, #1a2030 0%, var(--bg) 55%); color:var(--text);
  font: 15px/1.55 "Segoe UI Variable Text","Segoe UI",system-ui,-apple-system,"SF Pro Text","Helvetica Neue",Ubuntu,"Noto Sans",sans-serif;
  display:flex; align-items:flex-start; justify-content:center; padding:56px 24px; min-height:100vh; }}
.wrap {{ width:min(920px,100%); }}
.hero {{ display:flex; gap:20px; align-items:center; }}
.mark {{ width:56px; height:56px; border-radius:50%; flex:none; border:7px solid var(--amber); border-left-color:rgba(255,255,255,.1); position:relative; }}
.mark::after {{ content:""; position:absolute; inset:14px; border-radius:50%; background:#f6f1e7; }}
h1 {{ margin:0; font-size:30px; letter-spacing:-.02em; font-weight:650; }}
h2 {{ font-size:12px; text-transform:uppercase; letter-spacing:.12em; color:var(--muted); margin:34px 0 12px; font-weight:600; }}
.muted {{ color:var(--muted); }}
.status {{ margin-top:22px; }}
.pill {{ display:inline-block; padding:6px 12px; border-radius:999px; font-size:13px; border:1px solid var(--line); background:var(--card); }}
.pill.on {{ color:var(--green); border-color:rgba(63,207,142,.35); }}
.pill.off {{ color:var(--muted); }}
.pill.focus {{ color:var(--amber); border-color:rgba(242,177,52,.4); }}
.grid {{ display:grid; grid-template-columns:repeat(auto-fill,minmax(210px,1fr)); gap:10px; }}
.site {{ display:flex; flex-direction:column; gap:2px; padding:14px 16px; border-radius:12px; background:var(--card); border:1px solid var(--line); color:var(--text); text-decoration:none; transition:border-color .15s, transform .15s; }}
.site:hover {{ border-color:var(--amber); transform:translateY(-1px); }}
.site-name {{ font-weight:600; overflow-wrap:anywhere; }}
.site-kind {{ font-size:12px; color:var(--muted); }}
.foot {{ margin-top:36px; font-size:13px; }}
.card {{ width:min(560px,100%); margin-top:6vh; background:var(--card); border:1px solid var(--line); border-radius:18px; padding:36px; box-shadow:0 30px 80px rgba(0,0,0,.35); }}
.blocked .shield {{ width:60px; height:60px; border-radius:16px; display:grid; place-items:center; color:var(--red); background:rgba(255,107,107,.1); border:1px solid rgba(255,107,107,.3); }}
.eyebrow {{ margin:22px 0 4px; font-size:12px; letter-spacing:.14em; text-transform:uppercase; color:var(--red); font-weight:600; }}
.lead {{ font-size:17px; margin:12px 0 4px; }}
.url {{ font: 12.5px/1.5 "Cascadia Code","JetBrains Mono","SF Mono",Consolas,ui-monospace,monospace; color:var(--muted); overflow-wrap:anywhere; background:#0f1319; border:1px solid var(--line); border-radius:8px; padding:8px 10px; margin:12px 0 0; }}
.actions {{ display:flex; gap:10px; margin-top:24px; flex-wrap:wrap; }}
.btn {{ display:inline-block; padding:10px 16px; border-radius:10px; border:1px solid var(--line); color:var(--text); text-decoration:none; font-weight:600; font-size:14px; }}
.btn:hover {{ border-color:var(--muted); }}
.btn.primary {{ background:var(--amber); border-color:var(--amber); color:#1a1405; }}
.btn.primary:hover {{ filter:brightness(1.06); }}
</style>
</head>
<body>
{body}
</body>
</html>"#,
        title = escape(title),
        body = body
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_url_round_trips_through_classify() {
        let target = Url::parse("https://www.youtube.com/watch?v=1&t=2").unwrap();
        let page = blocked_url(&target, Some("https://docs.rs/"), true);
        let (kind, display) = classify(page.as_str());
        assert_eq!(kind, PageKind::Blocked);
        assert_eq!(display, target.as_str());
        assert_eq!(
            classify(home_url().as_str()),
            (PageKind::Home, String::new())
        );
        assert_eq!(classify("https://docs.rs/").0, PageKind::Web);
    }

    #[test]
    fn blocked_page_escapes_and_sanitises_input() {
        let html = blocked_page(
            "https://evil.test/<script>".into(),
            Some("javascript:alert(1)".into()),
            false,
        );
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(
            html.contains("href=\"home\""),
            "non-web back links fall back to the start page"
        );
        let html = blocked_page(
            "https://x.com/".into(),
            Some("https://docs.rs/std".into()),
            false,
        );
        assert!(html.contains("href=\"https://docs.rs/std\""));
        assert!(html.contains("<b>x.com</b>"));
        assert!(html.contains("was logged"));
        let html = blocked_page("https://x.com/".into(), None, true);
        assert!(html.contains("this tab was closed") && !html.contains("was logged"));
    }
}
