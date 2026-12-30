//! Address-bar input resolution.
//!
//! Turns what the user typed into either a URL to navigate to, or
//! `NotUrl`. There is deliberately no search fallback yet: the
//! default search engine is still undecided (see REQUIREMENT.md),
//! so non-URL text does nothing and the chrome shows a hint instead
//! of silently sending the text to some hardcoded engine.

/// What the shell should do with address-bar input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressAction {
    /// Navigate to this absolute URL.
    Navigate(String),
    /// Not a URL. The chrome shows a hint; nothing is sent anywhere.
    NotUrl,
    /// Empty input; do nothing at all.
    Empty,
}

/// Resolve raw address-bar text.
///
/// Rules, in order:
/// - surrounding whitespace is trimmed; empty input is `Empty`
/// - an explicit `http://`, `https://`, `file://` or `about:` URL
///   is used as typed
/// - `localhost` (optionally with port/path) gets `http://`
/// - a bare domain (`example.com`, `sub.example.co.uk/path`,
///   `example.com:8080`) gets `https://`
/// - an IPv4 address gets `http://` (bare IPs rarely have TLS)
/// - anything else — spaces, a single word, other schemes — is
///   `NotUrl`
pub fn resolve_address_input(input: &str) -> AddressAction {
    let text = input.trim();
    if text.is_empty() {
        return AddressAction::Empty;
    }
    if text.chars().any(char::is_whitespace) {
        return AddressAction::NotUrl;
    }

    let lower = text.to_ascii_lowercase();
    for scheme in ["https://", "http://", "file://"] {
        if lower.starts_with(scheme) {
            // A scheme with nothing after it is not navigable.
            return if text.len() > scheme.len() {
                AddressAction::Navigate(text.to_owned())
            } else {
                AddressAction::NotUrl
            };
        }
    }
    if lower.starts_with("about:") {
        return AddressAction::Navigate(text.to_owned());
    }
    // Any other explicit scheme (javascript:, data:, ftp:, …) is
    // refused rather than guessed at. A colon followed by digits is
    // a port, not a scheme, and falls through to the host checks.
    if let Some((scheme, rest)) = text.split_once(':') {
        let looks_like_scheme = !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            && scheme
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
            && !rest.chars().next().is_some_and(|c| c.is_ascii_digit());
        if looks_like_scheme {
            return AddressAction::NotUrl;
        }
    }

    // Split host[:port] from path/query/fragment.
    let authority_end = text.find(['/', '?', '#']).unwrap_or(text.len());
    let (authority, _path) = text.split_at(authority_end);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
            (host, Some(port))
        }
        _ => (authority, None),
    };
    if host.is_empty() || authority.contains('@') {
        return AddressAction::NotUrl;
    }
    let _ = port;

    if host.eq_ignore_ascii_case("localhost") {
        return AddressAction::Navigate(format!("http://{text}"));
    }
    if is_ipv4(host) {
        return AddressAction::Navigate(format!("http://{text}"));
    }
    if is_domain(host) {
        return AddressAction::Navigate(format!("https://{text}"));
    }
    AddressAction::NotUrl
}

/// Four dotted decimal octets, each 0–255.
fn is_ipv4(host: &str) -> bool {
    let mut parts = host.split('.');
    let mut count = 0;
    for part in &mut parts {
        count += 1;
        if part.is_empty()
            || part.len() > 3
            || !part.chars().all(|c| c.is_ascii_digit())
            || part.parse::<u16>().map_or(true, |n| n > 255)
        {
            return false;
        }
    }
    count == 4
}

/// A plausible public domain: at least two labels, labels made of
/// letters/digits/hyphens (not leading/trailing hyphen), and a
/// final label of at least two letters. This is a typing heuristic,
/// not DNS validation.
fn is_domain(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for label in &labels {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return false;
        }
    }
    let tld = labels[labels.len() - 1];
    tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nav(input: &str) -> AddressAction {
        resolve_address_input(input)
    }

    #[test]
    fn empty_and_whitespace_are_empty() {
        assert_eq!(nav(""), AddressAction::Empty);
        assert_eq!(nav("   "), AddressAction::Empty);
    }

    #[test]
    fn explicit_urls_pass_through() {
        assert_eq!(
            nav("https://example.com/path?q=1"),
            AddressAction::Navigate("https://example.com/path?q=1".to_owned())
        );
        assert_eq!(
            nav("http://example.com"),
            AddressAction::Navigate("http://example.com".to_owned())
        );
        assert_eq!(
            nav("  https://example.com  "),
            AddressAction::Navigate("https://example.com".to_owned())
        );
        assert_eq!(
            nav("about:blank"),
            AddressAction::Navigate("about:blank".to_owned())
        );
        assert_eq!(
            nav("file:///tmp/fixture.html"),
            AddressAction::Navigate("file:///tmp/fixture.html".to_owned())
        );
    }

    #[test]
    fn bare_domains_get_https() {
        for (input, expected) in [
            ("example.com", "https://example.com"),
            ("www.example.com", "https://www.example.com"),
            ("sub.example.co.uk/path", "https://sub.example.co.uk/path"),
            ("example.com:8080/x", "https://example.com:8080/x"),
            ("example.com?q=1", "https://example.com?q=1"),
            ("my-site.example.com", "https://my-site.example.com"),
        ] {
            assert_eq!(
                nav(input),
                AddressAction::Navigate(expected.to_owned()),
                "input: {input}"
            );
        }
    }

    #[test]
    fn localhost_and_ipv4_get_http() {
        assert_eq!(
            nav("localhost"),
            AddressAction::Navigate("http://localhost".to_owned())
        );
        assert_eq!(
            nav("localhost:3000/app"),
            AddressAction::Navigate("http://localhost:3000/app".to_owned())
        );
        assert_eq!(
            nav("127.0.0.1:8080"),
            AddressAction::Navigate("http://127.0.0.1:8080".to_owned())
        );
        assert_eq!(
            nav("192.168.1.1"),
            AddressAction::Navigate("http://192.168.1.1".to_owned())
        );
    }

    #[test]
    fn non_urls_are_not_urls() {
        for input in [
            "hello",                  // single word: would be a search
            "hello world",            // spaces: would be a search
            "how to cook rice",       // a question, not a URL
            "example",                // no TLD
            "example.c",              // TLD too short
            "example.123",            // numeric TLD
            "-example.com",           // label starts with hyphen
            "example-.com",           // label ends with hyphen
            "exam ple.com",           // space inside
            "https://",               // scheme only
            "javascript:alert(1)",    // refused scheme
            "data:text/html,hi",      // refused scheme
            "ftp://example.com/file", // refused scheme
            "999.999.999.999",        // not IPv4, not a domain
            "user@example.com",       // userinfo in bare input
        ] {
            assert_eq!(nav(input), AddressAction::NotUrl, "input: {input}");
        }
    }
}
