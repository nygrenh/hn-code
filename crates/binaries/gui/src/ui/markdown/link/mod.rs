//! Which link destinations may be opened, and what the reader is told about them.
use crate::prelude::*;

const MAX_URL: usize = 2048;
const MAX_HINT: usize = 80;

/// Whether `url` is a plain web address safe to hand to the system browser.
pub(crate) fn openable(url: &str) -> bool {
    url.len() <= MAX_URL
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        && host(url).is_some()
}

/// The host of an `http` or `https` URL, without credentials.
fn host(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then_some(host)
}

/// Shown after a link whose text hides where it leads.
pub(crate) fn hint(text: &str, url: &str) -> Option<String> {
    let bare = url.split_once("://").map_or(url, |(_, rest)| rest);
    let text = text.trim();
    if text == url || text == bare || text == bare.trim_end_matches('/') {
        return None;
    }
    let shown = if openable(url) { host(url)? } else { url };
    let mut cut: String = shown.chars().take(MAX_HINT).collect();
    if cut.len() < shown.len() {
        cut.push('…');
    }
    (!cut.is_empty()).then(|| format!(" ({cut})"))
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    use super::*;

    #[test]
    fn only_web_addresses_open() {
        assert!(openable("https://example.com/a?b=c&d#e"));
        assert!(openable("HTTP://example.com"));
        for url in [
            "",
            "example.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data://text/html,x",
            "https://",
            "https://a.com/ b",
            "https://a.com\\@b.com",
            "https://a.com/\n",
            "-https://a.com",
        ] {
            assert!(!openable(url), "{url:?}");
        }
        assert!(!openable(&format!("https://a.com/{}", "a".repeat(MAX_URL))));
    }

    #[test]
    fn hidden_destinations_are_named() {
        assert_eq!(hint("https://a.dev", "https://a.dev"), None);
        assert_eq!(hint("a.dev/x", "https://a.dev/x"), None);
        assert_eq!(hint("docs", "https://a.dev/x"), Some(" (a.dev)".into()));
        assert_eq!(
            hint("bank.com", "https://bank.com@evil.dev/"),
            Some(" (evil.dev)".into())
        );
        assert_eq!(hint("src", "src/main.rs"), Some(" (src/main.rs)".into()));
        assert_eq!(hint("x", ""), None);
    }
}
