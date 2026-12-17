//! Allow-list patterns and the study-mode navigation policy.
//!
//! Pattern syntax (host is case-insensitive and IDN-normalised, path is case-sensitive):
//!
//! | Pattern              | Allows                                                        |
//! |----------------------|---------------------------------------------------------------|
//! | `docs.rs`            | `docs.rs` and `www.docs.rs`, any path                          |
//! | `*.example.edu`      | `example.edu` and every subdomain at any depth                 |
//! | `github.com/ulfxo`   | that host, only `/ulfxo` and paths below it (segment-aware)    |
//! | `https://site.org`   | the optional scheme pins the match to `http` or `https`        |
//! | `localhost:8080`     | the optional port must match too                               |
//!
//! Query strings and fragments in a pattern are ignored.

use serde::Serialize;
use url::{Host, Url};

/// Scheme used by ULF's own pages (start page, blocked screen).
pub const PAGE_SCHEME: &str = "ulf";

#[derive(Debug, Clone, PartialEq, Eq)]
enum HostRule {
    /// One host, also matching its `www.` twin.
    Exact(String),
    /// The base domain and all of its subdomains.
    Subdomains(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PatternKind {
    Domain,
    Wildcard,
    Url,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    scheme: Option<String>,
    host: HostRule,
    port: Option<u16>,
    path_prefix: Option<String>,
}

impl Pattern {
    pub fn parse(input: &str) -> Result<Self, String> {
        let raw = input.trim();
        if raw.is_empty() {
            return Err("Enter a domain such as docs.rs or *.example.edu".into());
        }
        if raw.chars().any(char::is_whitespace) {
            return Err("A pattern cannot contain spaces".into());
        }

        let (scheme, rest) = match raw.find("://") {
            Some(index) => {
                let scheme = raw[..index].to_ascii_lowercase();
                if scheme != "http" && scheme != "https" {
                    return Err(format!("Unsupported scheme '{scheme}' — use http or https"));
                }
                (Some(scheme), &raw[index + 3..])
            }
            None => (None, raw),
        };

        let (wildcard, rest) = match rest.strip_prefix("*.") {
            Some(stripped) => (true, stripped),
            None => (false, rest),
        };
        if rest.contains('*') {
            return Err("Only a leading '*.' wildcard is supported, e.g. *.example.edu".into());
        }
        if rest.is_empty() || rest.starts_with('/') || rest.starts_with(':') {
            return Err("The pattern is missing a domain".into());
        }

        let probe = format!("{}://{}", scheme.as_deref().unwrap_or("https"), rest);
        let parsed = Url::parse(&probe)
            .map_err(|e| format!("'{raw}' is not a valid domain or URL ({e})"))?;
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err("Patterns cannot contain a username or password".into());
        }

        let host = parsed
            .host_str()
            .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .ok_or_else(|| "The pattern is missing a domain".to_string())?;

        let host = if wildcard {
            if !matches!(parsed.host(), Some(Host::Domain(_))) {
                return Err("Wildcards only work with domain names, not IP addresses".into());
            }
            if !host.contains('.') {
                return Err(format!(
                    "'*.{host}' is far too broad — use something like *.example.edu"
                ));
            }
            HostRule::Subdomains(host)
        } else {
            HostRule::Exact(host)
        };

        let path = parsed.path().trim_end_matches('/');
        let path_prefix = if path.is_empty() {
            None
        } else {
            Some(path.to_string())
        };

        Ok(Self {
            scheme,
            host,
            port: parsed.port(),
            path_prefix,
        })
    }

    fn host_name(&self) -> &str {
        match &self.host {
            HostRule::Exact(h) | HostRule::Subdomains(h) => h,
        }
    }

    /// Normalised text form, used as the unique key in the database.
    pub fn canonical(&self) -> String {
        let mut out = String::new();
        if let Some(scheme) = &self.scheme {
            out.push_str(scheme);
            out.push_str("://");
        }
        if matches!(self.host, HostRule::Subdomains(_)) {
            out.push_str("*.");
        }
        out.push_str(self.host_name());
        if let Some(port) = self.port {
            out.push(':');
            out.push_str(&port.to_string());
        }
        if let Some(path) = &self.path_prefix {
            out.push_str(path);
        }
        out
    }

    pub fn kind(&self) -> PatternKind {
        if self.path_prefix.is_some() {
            PatternKind::Url
        } else if matches!(self.host, HostRule::Subdomains(_)) {
            PatternKind::Wildcard
        } else {
            PatternKind::Domain
        }
    }

    /// A URL that opens the allowed site (wildcards open the base domain).
    pub fn launch_url(&self) -> String {
        let host = self.host_name();
        let scheme = match &self.scheme {
            Some(s) => s.as_str(),
            None if host == "localhost" || host.starts_with("127.") => "http",
            None => "https",
        };
        let port = self.port.map(|p| format!(":{p}")).unwrap_or_default();
        let path = self.path_prefix.as_deref().unwrap_or("/");
        format!("{scheme}://{host}{port}{path}")
    }

    pub fn matches(&self, url: &Url) -> bool {
        let scheme = url.scheme();
        if scheme != "http" && scheme != "https" {
            return false;
        }
        if let Some(required) = &self.scheme {
            if required != scheme {
                return false;
            }
        }

        let Some(host) = url.host_str() else {
            return false;
        };
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let host_ok = match &self.host {
            HostRule::Exact(expected) => strip_www(&host) == strip_www(expected),
            HostRule::Subdomains(base) => {
                host == *base
                    || (host.len() > base.len()
                        && host.ends_with(base.as_str())
                        && host.as_bytes()[host.len() - base.len() - 1] == b'.')
            }
        };
        if !host_ok {
            return false;
        }

        if let Some(port) = self.port {
            if url.port_or_known_default() != Some(port) {
                return false;
            }
        }

        if let Some(prefix) = &self.path_prefix {
            let path = url.path();
            let under = path
                .strip_prefix(prefix.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
            if !under {
                return false;
            }
        }
        true
    }
}

fn strip_www(host: &str) -> &str {
    host.strip_prefix("www.").unwrap_or(host)
}

/// A stored allow-list entry.
#[derive(Debug, Clone)]
pub struct Rule {
    pub id: i64,
    pub pattern: Pattern,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// ULF's own pages — always reachable.
    Internal,
    Allowed,
    Blocked,
}

#[derive(Debug, Clone, Default)]
pub struct Policy {
    pub study_mode: bool,
    pub rules: Vec<Rule>,
}

impl Policy {
    pub fn verdict(&self, url: &Url) -> Verdict {
        if is_internal(url) {
            return Verdict::Internal;
        }
        if !self.study_mode {
            return Verdict::Allowed;
        }
        match url.scheme() {
            "http" | "https" => {
                if self.rules.iter().any(|rule| rule.pattern.matches(url)) {
                    Verdict::Allowed
                } else {
                    Verdict::Blocked
                }
            }
            // Empty documents some sites use as a staging step.
            "about" if matches!(url.path(), "blank" | "srcdoc") => Verdict::Allowed,
            // blob: URLs belong to the origin that created them.
            "blob" => match Url::parse(url.path()) {
                Ok(inner) if matches!(inner.scheme(), "http" | "https") => {
                    match self.verdict(&inner) {
                        Verdict::Blocked => Verdict::Blocked,
                        _ => Verdict::Allowed,
                    }
                }
                _ => Verdict::Blocked,
            },
            // data:, file:, javascript:, mailto:, custom app links… are all closed in study mode.
            _ => Verdict::Blocked,
        }
    }

    pub fn allows(&self, url: &Url) -> bool {
        self.verdict(url) != Verdict::Blocked
    }
}

/// True for ULF's own documents: the app UI and the `ulf://` pages.
///
/// Windows (WebView2) serves custom schemes as `http://<scheme>.localhost`; on the
/// other platforms those hostnames would reach the network, so they only count on Windows.
pub fn is_internal(url: &Url) -> bool {
    match url.scheme() {
        "tauri" | PAGE_SCHEME => true,
        "http" | "https" if cfg!(windows) => {
            matches!(
                url.host_str(),
                Some("tauri.localhost") | Some("ulf.localhost")
            )
        }
        _ => false,
    }
}

/// True for the bundled UI (`tauri://localhost` or `http://tauri.localhost` on Windows).
pub fn is_app_url(url: &Url) -> bool {
    url.scheme() == "tauri" || (cfg!(windows) && url.host_str() == Some("tauri.localhost"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn p(s: &str) -> Pattern {
        Pattern::parse(s).unwrap()
    }

    fn policy(patterns: &[&str]) -> Policy {
        Policy {
            study_mode: true,
            rules: patterns
                .iter()
                .enumerate()
                .map(|(i, s)| Rule {
                    id: i as i64,
                    pattern: p(s),
                })
                .collect(),
        }
    }

    #[test]
    fn plain_domain_matches_host_and_www_only() {
        let pat = p("docs.rs");
        assert!(pat.matches(&u("https://docs.rs/")));
        assert!(pat.matches(&u("https://docs.rs/serde/latest/serde/")));
        assert!(pat.matches(&u("http://www.docs.rs/x")));
        assert!(pat.matches(&u("https://DOCS.RS/")));
        assert!(!pat.matches(&u("https://evil-docs.rs/")));
        assert!(!pat.matches(&u("https://docs.rs.evil.com/")));
        assert!(!pat.matches(&u("https://api.docs.rs/")));
        assert!(!pat.matches(&u("ftp://docs.rs/")));
    }

    #[test]
    fn www_pattern_also_matches_bare_host() {
        let pat = p("www.example.com");
        assert!(pat.matches(&u("https://example.com/")));
        assert!(pat.matches(&u("https://www.example.com/a")));
    }

    #[test]
    fn wildcard_matches_apex_and_any_depth() {
        let pat = p("*.example.edu");
        assert!(pat.matches(&u("https://example.edu/")));
        assert!(pat.matches(&u("https://cs.example.edu/course")));
        assert!(pat.matches(&u("https://a.b.c.example.edu/")));
        assert!(!pat.matches(&u("https://notexample.edu/")));
        assert!(!pat.matches(&u("https://example.edu.evil.com/")));
        assert_eq!(pat.kind(), PatternKind::Wildcard);
        assert_eq!(pat.launch_url(), "https://example.edu/");
    }

    #[test]
    fn path_prefix_respects_segment_boundaries() {
        let pat = p("github.com/ulfxo");
        assert!(pat.matches(&u("https://github.com/ulfxo")));
        assert!(pat.matches(&u("https://github.com/ulfxo/")));
        assert!(pat.matches(&u("https://github.com/ulfxo/ULF/issues?q=1")));
        assert!(!pat.matches(&u("https://github.com/ulfxo-fake/repo")));
        assert!(!pat.matches(&u("https://github.com/trending")));
        assert!(!pat.matches(&u("https://github.com/")));
        assert_eq!(pat.kind(), PatternKind::Url);
    }

    #[test]
    fn scheme_and_port_are_enforced_when_given() {
        let pat = p("https://secure.example.org");
        assert!(pat.matches(&u("https://secure.example.org/")));
        assert!(!pat.matches(&u("http://secure.example.org/")));

        let pat = p("localhost:8080");
        assert!(pat.matches(&u("http://localhost:8080/app")));
        assert!(!pat.matches(&u("http://localhost:3000/")));
        assert_eq!(pat.launch_url(), "http://localhost:8080/");
    }

    #[test]
    fn canonical_form_is_normalised() {
        assert_eq!(p("HTTPS://Docs.RS/").canonical(), "https://docs.rs");
        assert_eq!(p("  *.Example.EDU  ").canonical(), "*.example.edu");
        assert_eq!(p("github.com/ulfxo//").canonical(), "github.com/ulfxo");
        assert_eq!(p("example.com/a?x=1#frag").canonical(), "example.com/a");
        assert_eq!(p("bücher.example").canonical(), "xn--bcher-kva.example");
        assert_eq!(p("example.com.").canonical(), "example.com");
    }

    #[test]
    fn invalid_patterns_are_rejected() {
        for bad in [
            "",
            "   ",
            "two words.com",
            "ftp://x.org",
            "ex*ample.com",
            "*.com",
            "*.",
            "*",
            "/path",
            "user:pw@site.com",
            "*.127.0.0.1",
        ] {
            assert!(
                Pattern::parse(bad).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn study_mode_off_allows_everything() {
        let mut pol = policy(&["docs.rs"]);
        pol.study_mode = false;
        assert!(pol.allows(&u("https://youtube.com/")));
        assert!(pol.allows(&u("data:text/html,hi")));
    }

    #[test]
    fn study_mode_on_blocks_unknown_and_odd_schemes() {
        let pol = policy(&["docs.rs", "*.wikipedia.org"]);
        assert_eq!(pol.verdict(&u("https://docs.rs/x")), Verdict::Allowed);
        assert_eq!(
            pol.verdict(&u("https://en.wikipedia.org/wiki/Rust")),
            Verdict::Allowed
        );
        assert_eq!(
            pol.verdict(&u("https://www.youtube.com/")),
            Verdict::Blocked
        );
        assert_eq!(
            pol.verdict(&u("data:text/html,<h1>x</h1>")),
            Verdict::Blocked
        );
        assert_eq!(pol.verdict(&u("file:///etc/passwd")), Verdict::Blocked);
        assert_eq!(pol.verdict(&u("mailto:a@b.c")), Verdict::Blocked);
        assert_eq!(pol.verdict(&u("about:blank")), Verdict::Allowed);
        assert_eq!(pol.verdict(&u("about:config")), Verdict::Blocked);
        assert_eq!(
            pol.verdict(&u("blob:https://docs.rs/1234-5678")),
            Verdict::Allowed
        );
        assert_eq!(
            pol.verdict(&u("blob:https://youtube.com/1234")),
            Verdict::Blocked
        );
    }

    #[test]
    fn internal_pages_are_always_reachable() {
        let pol = policy(&[]);
        assert_eq!(
            pol.verdict(&u("ulf://localhost/blocked?url=x")),
            Verdict::Internal
        );
        assert_eq!(
            pol.verdict(&u("tauri://localhost/index.html")),
            Verdict::Internal
        );
        assert!(is_app_url(&u("tauri://localhost/")));
        assert!(!is_app_url(&u("https://example.com/")));
    }
}
