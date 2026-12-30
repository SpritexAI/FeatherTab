//! Address-bar input resolution.
//!
//! Turns what the user typed into either a URL to navigate to, a
//! search on the configured engine, or `NotUrl` for input that is
//! neither (a refused scheme like `javascript:`).
//!
//! The default search engine is still an open decision in
//! REQUIREMENT.md. The design screens show Google, so Google is
//! the stored default, and the engine is a setting
//! (`search_engine`: `google`, `duckduckgo` or `bing`) rather
//! than a hardcoded choice — changing the default later is a
//! one-line change, and the user can already switch it in the
//! profile.

use crate::tab::InternalPage;

/// What the shell should do with address-bar input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressAction {
    /// Navigate to this absolute URL.
    Navigate(String),
    /// Not a URL and not searchable (a refused scheme). The
    /// chrome shows a hint; nothing is sent anywhere.
    NotUrl,
    /// Empty input; do nothing at all.
    Empty,
}

/// A search engine the address bar and New Tab search box can
/// send queries to. Stored in the profile by [`Self::setting_name`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchEngine {
    /// The design screens show Google; it is the default until
    /// the open decision in REQUIREMENT.md is made.
    #[default]
    Google,
    DuckDuckGo,
    Bing,
}

impl SearchEngine {
    /// Parse a stored setting value. Unknown or empty values
    /// fall back to the default rather than breaking search.
    pub fn from_setting_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "duckduckgo" | "duck-duck-go" | "ddg" => Self::DuckDuckGo,
            "bing" => Self::Bing,
            _ => Self::Google,
        }
    }

    /// The value stored in the profile's `search_engine` setting.
    pub fn setting_name(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::DuckDuckGo => "duckduckgo",
            Self::Bing => "bing",
        }
    }

    /// Human-readable name for the search box and settings.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Bing => "Bing",
        }
    }

    /// The letter shown on the search box's engine tile.
    pub fn tile_letter(self) -> char {
        match self {
            Self::Google => 'G',
            Self::DuckDuckGo => 'D',
            Self::Bing => 'B',
        }
    }

    /// The results URL for `query`, percent-encoded.
    pub fn search_url(self, query: &str) -> String {
        let base = match self {
            Self::Google => "https://www.google.com/search?q=",
            Self::DuckDuckGo => "https://duckduckgo.com/?q=",
            Self::Bing => "https://www.bing.com/search?q=",
        };
        format!("{base}{}", percent_encode_query(query.trim()))
    }
}

/// Percent-encode a search query for a URL query component:
/// unreserved characters pass through, spaces become `+`, and
/// everything else (including `&`, `+`, `%` and non-ASCII) is
/// `%XX` over its UTF-8 bytes, so a query can never break out
/// of the `q=` parameter or smuggle extra parameters in.
fn percent_encode_query(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for byte in query.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Resolve typed text the way the address bar and the New Tab
/// search box do: a URL navigates, anything else searches on
/// `engine` — except a refused explicit scheme (`javascript:`,
/// `data:`, …), which stays `NotUrl` and is sent nowhere.
pub fn resolve_input(input: &str, engine: SearchEngine) -> AddressAction {
    match resolve_address_input(input) {
        AddressAction::NotUrl if is_refused_scheme(input.trim()) => AddressAction::NotUrl,
        AddressAction::NotUrl => AddressAction::Navigate(engine.search_url(input)),
        other => other,
    }
}

/// An explicit scheme FeatherTab refuses to navigate to *or*
/// search for: script/data schemes and other browsers' internal
/// schemes, typed with no spaces. Anything else with a colon —
/// `site:example.com rust`, `what is 3:30`, an unknown scheme —
/// is an ordinary search, the way other browsers treat it.
fn is_refused_scheme(text: &str) -> bool {
    if text.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((scheme, _rest)) = text.split_once(':') else {
        return false;
    };
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "javascript"
            | "data"
            | "vbscript"
            | "blob"
            | "filesystem"
            | "view-source"
            | "chrome"
            | "chrome-extension"
            | "moz-extension"
            | "ftp"
            | "ws"
            | "wss"
    )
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
///   `NotUrl` here; [`resolve_input`] turns the searchable
///   part of that into a search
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
    // Internal pages canonicalize to `about:<name>` (the
    // `feathertab://<name>` design form is an accepted alias).
    if let Some(page) = InternalPage::from_url(text) {
        return AddressAction::Navigate(page.url().to_owned());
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
    fn internal_pages_canonicalize() {
        for (input, expected) in [
            ("about:settings", "about:settings"),
            ("ABOUT:History", "about:history"),
            ("feathertab://bookmarks", "about:bookmarks"),
            ("feathertab://settings/", "about:settings"),
            ("about:newtab", "about:newtab"),
        ] {
            assert_eq!(
                nav(input),
                AddressAction::Navigate(expected.to_owned()),
                "input: {input}"
            );
        }
        // Unknown internal names stay ordinary about: URLs.
        assert_eq!(
            nav("about:config"),
            AddressAction::Navigate("about:config".to_owned())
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
    #[test]
    fn search_engines_build_encoded_urls() {
        assert_eq!(
            SearchEngine::Google.search_url("rust async"),
            "https://www.google.com/search?q=rust+async"
        );
        assert_eq!(
            SearchEngine::DuckDuckGo.search_url("rust async"),
            "https://duckduckgo.com/?q=rust+async"
        );
        assert_eq!(
            SearchEngine::Bing.search_url("rust async"),
            "https://www.bing.com/search?q=rust+async"
        );
        // A query cannot break out of q= or add parameters.
        assert_eq!(
            SearchEngine::Google.search_url("a&b=c+d%e"),
            "https://www.google.com/search?q=a%26b%3Dc%2Bd%25e"
        );
        // Non-ASCII is UTF-8 percent-encoded.
        assert_eq!(
            SearchEngine::Google.search_url("ঢাকা"),
            "https://www.google.com/search?q=%E0%A6%A2%E0%A6%BE%E0%A6%95%E0%A6%BE"
        );
        assert_eq!(
            SearchEngine::Google.search_url("  trimmed  "),
            "https://www.google.com/search?q=trimmed"
        );
    }

    #[test]
    fn search_engine_setting_names_round_trip_with_fallback() {
        for engine in [
            SearchEngine::Google,
            SearchEngine::DuckDuckGo,
            SearchEngine::Bing,
        ] {
            assert_eq!(
                SearchEngine::from_setting_name(engine.setting_name()),
                engine
            );
        }
        assert_eq!(SearchEngine::default(), SearchEngine::Google);
        assert_eq!(
            SearchEngine::from_setting_name(" DuckDuckGo "),
            SearchEngine::DuckDuckGo
        );
        assert_eq!(SearchEngine::from_setting_name(""), SearchEngine::Google);
        assert_eq!(
            SearchEngine::from_setting_name("altavista"),
            SearchEngine::Google
        );
    }

    #[test]
    fn resolve_input_searches_non_urls_but_refuses_schemes() {
        let google = SearchEngine::Google;
        assert_eq!(
            resolve_input("hello world", google),
            AddressAction::Navigate("https://www.google.com/search?q=hello+world".to_owned())
        );
        assert_eq!(
            resolve_input("hello", SearchEngine::DuckDuckGo),
            AddressAction::Navigate("https://duckduckgo.com/?q=hello".to_owned())
        );
        // URLs still navigate, on any engine.
        assert_eq!(
            resolve_input("example.com", google),
            AddressAction::Navigate("https://example.com".to_owned())
        );
        assert_eq!(resolve_input("  ", google), AddressAction::Empty);
        // Colons inside an ordinary query still search.
        assert_eq!(
            resolve_input("site:example.com rust", google),
            AddressAction::Navigate(
                "https://www.google.com/search?q=site%3Aexample.com+rust".to_owned()
            )
        );
        // Refused schemes are sent nowhere, not even to search.
        for input in ["javascript:alert(1)", "data:text/html,hi", "ftp://x/y"] {
            assert_eq!(
                resolve_input(input, google),
                AddressAction::NotUrl,
                "input: {input}"
            );
        }
    }
}
