//! New Tab page logic: greeting, date line, shortcut and
//! recent-page selection. Pure decisions over data the shell
//! supplies (local time parts, bookmarks, history), so the page
//! is testable without UI or CEF. Rendering lives in `ft-ui`.

use crate::storage::{Bookmark, HistoryEntry};

/// Greeting for a local hour (0–23). Boundaries follow ordinary
/// usage: morning from 05:00, afternoon from noon, evening from
/// 17:00, night otherwise. Out-of-range hours wrap, so a bad
/// clock reading can never panic the page.
pub fn greeting_for_hour(hour: u32) -> &'static str {
    match hour % 24 {
        5..=11 => "Good morning",
        12..=16 => "Good afternoon",
        17..=21 => "Good evening",
        _ => "Good night",
    }
}

/// `9:41 AM` style clock for a local hour/minute.
pub fn format_time_12h(hour: u32, minute: u32) -> String {
    let hour = hour % 24;
    let minute = minute % 60;
    let (hour12, suffix) = match hour {
        0 => (12, "AM"),
        1..=11 => (hour, "AM"),
        12 => (12, "PM"),
        _ => (hour - 12, "PM"),
    };
    format!("{hour12}:{minute:02} {suffix}")
}

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The line under the wordmark, as designed:
/// `Good morning · 9:41 AM · Wednesday, December 30`.
/// `weekday` is 0 for Sunday (the `tm_wday` convention) and
/// `month` is 1–12; both wrap/clamp rather than panic.
pub fn greeting_line(hour: u32, minute: u32, weekday: u32, month: u32, day: u32) -> String {
    let weekday = WEEKDAYS[(weekday % 7) as usize];
    let month = MONTHS[(month.clamp(1, 12) - 1) as usize];
    format!(
        "{} · {} · {}, {} {}",
        greeting_for_hour(hour),
        format_time_12h(hour, minute),
        weekday,
        month,
        day.clamp(1, 31),
    )
}

/// `just now`, `6 min ago`, `2 h ago`, `3 d ago` for the
/// Continue card. A timestamp in the future (clock skew) reads
/// as `just now`, never a negative age.
pub fn format_relative_time(now_unix: i64, then_unix: i64) -> String {
    let age = now_unix.saturating_sub(then_unix).max(0);
    match age {
        0..=59 => "just now".to_owned(),
        60..=3599 => format!("{} min ago", age / 60),
        3600..=86_399 => format!("{} h ago", age / 3600),
        _ => format!("{} d ago", age / 86_400),
    }
}

/// Host part of a URL for display (`www.` stripped), or "" for
/// URLs with no host (`about:newtab`).
pub fn display_host(url: &str) -> String {
    let Some((_, rest)) = url.split_once("://") else {
        return String::new();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = host.split(':').next().unwrap_or_default();
    host.strip_prefix("www.")
        .unwrap_or(host)
        .to_ascii_lowercase()
}

/// One shortcut tile on the New Tab page: a letter tile (until
/// real favicons are fetched), a label and where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    pub title: String,
    pub url: String,
    /// First letter of the title (or host), uppercased.
    pub letter: char,
}

/// Short site name from a host for tile labels:
/// `doc.rust-lang.org` -> `Rust-lang`, `tokio.rs` -> `Tokio`,
/// `localhost` -> `Localhost`. Page titles are too long for a
/// tile label; the Continue card shows those in full.
fn site_name(host: &str) -> String {
    let labels: Vec<&str> = host.split('.').filter(|label| !label.is_empty()).collect();
    let name = match labels.len() {
        0 => "Site",
        1 => labels[0],
        // Second-level label: the site, not the subdomain/TLD.
        _ => labels[labels.len() - 2],
    };
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Site".to_owned(),
    }
}

fn shortcut(title: &str, url: &str) -> Shortcut {
    let host = display_host(url);
    let title = title.trim();
    let title = if title.is_empty() {
        site_name(&host)
    } else {
        title.to_owned()
    };
    let letter = title
        .chars()
        .chain(host.chars())
        .find(|c| c.is_alphanumeric())
        .unwrap_or('F')
        .to_uppercase()
        .next()
        .unwrap_or('F');
    Shortcut {
        title,
        url: url.to_owned(),
        letter,
    }
}

/// Pick the shortcut tiles: bookmarks first, in bar order (the
/// user chose those, so two bookmarked subdomains both show),
/// then the most-visited history pages (visit count, then
/// recency), one tile per site — `doc.rust-lang.org` and
/// `www.rust-lang.org` are one tile, and a history page on a
/// bookmarked site is skipped. The row reads as sites, not
/// pages. At most `limit` tiles.
pub fn select_shortcuts(
    bookmarks: &[Bookmark],
    history: &[HistoryEntry],
    limit: usize,
) -> Vec<Shortcut> {
    // Site key: last two host labels (`doc.rust-lang.org` and
    // `www.rust-lang.org` share `rust-lang.org`).
    fn site_key(host: &str) -> String {
        let labels: Vec<&str> = host.split('.').collect();
        if labels.len() >= 2 {
            labels[labels.len() - 2..].join(".")
        } else {
            host.to_owned()
        }
    }
    let mut out: Vec<Shortcut> = Vec::new();
    let mut seen_hosts: Vec<String> = Vec::new();
    let mut seen_sites: Vec<String> = Vec::new();
    for bookmark in bookmarks {
        if out.len() >= limit {
            break;
        }
        let host = display_host(&bookmark.url);
        if host.is_empty() || seen_hosts.contains(&host) {
            continue;
        }
        seen_sites.push(site_key(&host));
        seen_hosts.push(host);
        out.push(shortcut(&bookmark.title, &bookmark.url));
    }
    let mut ranked: Vec<&HistoryEntry> = history.iter().collect();
    ranked.sort_by(|a, b| {
        b.visit_count
            .cmp(&a.visit_count)
            .then(b.visited_at.cmp(&a.visited_at))
    });
    for entry in ranked {
        if out.len() >= limit {
            break;
        }
        let host = display_host(&entry.url);
        if host.is_empty() || seen_sites.contains(&site_key(&host)) {
            continue;
        }
        seen_sites.push(site_key(&host));
        seen_hosts.push(host);
        // History tiles are labelled by site, not page title:
        // "Rust-lang", not "Asynchronous Programming in Rust".
        out.push(shortcut("", &entry.url));
    }
    out
}

/// The Continue card: most recently visited pages first, one
/// row per URL, at most `limit`.
pub fn select_recent(history: &[HistoryEntry], limit: usize) -> Vec<HistoryEntry> {
    let mut ranked: Vec<HistoryEntry> = history.to_vec();
    ranked.sort_by(|a, b| {
        b.visited_at
            .cmp(&a.visited_at)
            .then(b.visit_count.cmp(&a.visit_count))
    });
    ranked.dedup_by(|a, b| a.url == b.url);
    ranked.truncate(limit);
    ranked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bookmark(title: &str, url: &str) -> Bookmark {
        Bookmark {
            id: 0,
            url: url.to_owned(),
            title: title.to_owned(),
            folder: String::new(),
            created_at: 0,
        }
    }

    fn history(title: &str, url: &str, visited_at: i64, visit_count: i64) -> HistoryEntry {
        HistoryEntry {
            url: url.to_owned(),
            title: title.to_owned(),
            visited_at,
            visit_count,
        }
    }

    #[test]
    fn greeting_boundaries() {
        for (hour, expected) in [
            (0, "Good night"),
            (4, "Good night"),
            (5, "Good morning"),
            (11, "Good morning"),
            (12, "Good afternoon"),
            (16, "Good afternoon"),
            (17, "Good evening"),
            (21, "Good evening"),
            (22, "Good night"),
            (23, "Good night"),
            (24, "Good night"), // wraps, never panics
        ] {
            assert_eq!(greeting_for_hour(hour), expected, "hour {hour}");
        }
    }

    #[test]
    fn clock_and_greeting_line_match_the_design() {
        assert_eq!(format_time_12h(9, 41), "9:41 AM");
        assert_eq!(format_time_12h(0, 5), "12:05 AM");
        assert_eq!(format_time_12h(12, 0), "12:00 PM");
        assert_eq!(format_time_12h(19, 11), "7:11 PM");
        assert_eq!(format_time_12h(23, 59), "11:59 PM");
        // Wednesday, December 30 at 9:41 — design screen 01.
        assert_eq!(
            greeting_line(9, 41, 3, 12, 30),
            "Good morning · 9:41 AM · Wednesday, December 30"
        );
        assert_eq!(
            greeting_line(19, 11, 3, 12, 30),
            "Good evening · 7:11 PM · Wednesday, December 30"
        );
    }

    #[test]
    fn relative_time_buckets() {
        let now = 1_000_000;
        assert_eq!(format_relative_time(now, now), "just now");
        assert_eq!(format_relative_time(now, now + 500), "just now");
        assert_eq!(format_relative_time(now, now - 59), "just now");
        assert_eq!(format_relative_time(now, now - 60), "1 min ago");
        assert_eq!(format_relative_time(now, now - 6 * 60), "6 min ago");
        assert_eq!(format_relative_time(now, now - 3599), "59 min ago");
        assert_eq!(format_relative_time(now, now - 3600), "1 h ago");
        assert_eq!(format_relative_time(now, now - 5 * 3600), "5 h ago");
        assert_eq!(format_relative_time(now, now - 86_400), "1 d ago");
        assert_eq!(format_relative_time(now, now - 3 * 86_400), "3 d ago");
    }

    #[test]
    fn display_host_strips_www_port_and_userinfo() {
        assert_eq!(display_host("https://www.github.com/x"), "github.com");
        assert_eq!(
            display_host("https://sub.example.co.uk:8443/"),
            "sub.example.co.uk"
        );
        assert_eq!(display_host("http://user@localhost:3000/"), "localhost");
        assert_eq!(display_host("about:newtab"), "");
        assert_eq!(display_host("about:blank"), "");
    }

    #[test]
    fn shortcuts_bookmarks_first_then_most_visited_one_per_site() {
        let bookmarks = vec![
            bookmark("GitHub", "https://github.com/"),
            bookmark("", "https://www.youtube.com/"),
        ];
        let history = vec![
            history("GitHub PRs", "https://github.com/pulls", 300, 50),
            history("Rust", "https://www.rust-lang.org/", 100, 5),
            history("Docs", "https://doc.rust-lang.org/book/", 200, 9),
            history("Example", "https://example.com/", 400, 1),
        ];
        let picked = select_shortcuts(&bookmarks, &history, 8);
        let titles: Vec<&str> = picked.iter().map(|s| s.title.as_str()).collect();
        // Bookmarks first (untitled falls back to the site
        // name), then history by visits labelled by site; the
        // github.com history page is skipped — that site
        // already has a tile.
        assert_eq!(titles, vec!["GitHub", "Youtube", "Rust-lang", "Example"]);
        assert_eq!(picked[0].letter, 'G');
        assert_eq!(picked[1].letter, 'Y');
        assert_eq!(picked[1].url, "https://www.youtube.com/");
        // The limit is honoured.
        assert_eq!(select_shortcuts(&bookmarks, &history, 2).len(), 2);
        assert!(select_shortcuts(&[], &[], 8).is_empty());
        assert!(select_shortcuts(&bookmarks, &history, 0).is_empty());
    }

    #[test]
    fn shortcuts_skip_hostless_and_letter_falls_back() {
        let history = vec![
            history("Blank", "about:blank", 100, 99),
            history("123 go", "https://123.example/", 100, 1),
        ];
        let picked = select_shortcuts(&[], &history, 8);
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].letter, '1');
    }

    #[test]
    fn recent_is_newest_first_deduped_and_limited() {
        let history = vec![
            history("Old", "https://old.example/", 100, 9),
            history("New", "https://new.example/", 300, 1),
            history("Mid", "https://mid.example/", 200, 2),
            history("New again", "https://new.example/", 300, 1),
        ];
        let recent = select_recent(&history, 3);
        let urls: Vec<&str> = recent.iter().map(|e| e.url.as_str()).collect();
        assert_eq!(
            urls,
            vec![
                "https://new.example/",
                "https://mid.example/",
                "https://old.example/"
            ]
        );
        assert_eq!(select_recent(&history, 1).len(), 1);
        assert!(select_recent(&[], 3).is_empty());
    }
}
