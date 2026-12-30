//! Pure logic behind the native screens (Step 6): history
//! grouping/search, bookmark folders/search, and the wording of
//! a permission prompt. The egui screens in `ft-ui` draw these
//! results; keeping the decisions here makes them testable
//! without a window.

use crate::storage::{Bookmark, HistoryEntry};

/// One day's worth of history rows, newest day first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryGroup {
    /// "Today", "Yesterday", or a date like "December 28, 2026".
    pub label: String,
    pub entries: Vec<HistoryEntry>,
}

/// Filter history by a case-insensitive substring of title or
/// URL. Empty query keeps everything.
pub fn filter_history(entries: &[HistoryEntry], query: &str) -> Vec<HistoryEntry> {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return entries.to_vec();
    }
    entries
        .iter()
        .filter(|entry| {
            entry.title.to_ascii_lowercase().contains(&query)
                || entry.url.to_ascii_lowercase().contains(&query)
        })
        .cloned()
        .collect()
}

/// Group history (assumed newest first) by local calendar day.
/// `utc_offset_secs` is the local offset from UTC (Dhaka: 21600),
/// supplied by the shell from the system timezone, so "Today"
/// means the user's today, not UTC's. Entries keep their input
/// order inside a group; groups come out newest day first even
/// if the input was not perfectly sorted.
pub fn group_history(
    entries: &[HistoryEntry],
    now_unix: i64,
    utc_offset_secs: i64,
) -> Vec<HistoryGroup> {
    let today = local_day(now_unix, utc_offset_secs);
    let mut days: Vec<(i64, Vec<HistoryEntry>)> = Vec::new();
    for entry in entries {
        let day = local_day(entry.visited_at, utc_offset_secs);
        match days.iter_mut().find(|(known, _)| *known == day) {
            Some((_, group)) => group.push(entry.clone()),
            None => days.push((day, vec![entry.clone()])),
        }
    }
    days.sort_by_key(|(day, _)| std::cmp::Reverse(*day));
    days.into_iter()
        .map(|(day, entries)| HistoryGroup {
            label: day_label(day, today),
            entries,
        })
        .collect()
}

fn local_day(unix_secs: i64, utc_offset_secs: i64) -> i64 {
    (unix_secs + utc_offset_secs).div_euclid(86_400)
}

fn day_label(day: i64, today: i64) -> String {
    match today - day {
        0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        _ => {
            let (year, month, day_of_month) = civil_from_days(day);
            format!("{} {day_of_month}, {year}", month_name(month))
        }
    }
}

fn month_name(month: u32) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        _ => "December",
    }
}

/// Days since 1970-01-01 to (year, month, day), after Howard
/// Hinnant's civil-from-days algorithm.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { y + 1 } else { y }, month, day)
}

/// Clock label for a history row, in local time: "9:32 AM".
pub fn format_clock(unix_secs: i64, utc_offset_secs: i64) -> String {
    let day_secs = (unix_secs + utc_offset_secs).rem_euclid(86_400);
    let hour24 = (day_secs / 3600) as u32;
    let minute = ((day_secs % 3600) / 60) as u32;
    let (hour12, suffix) = match hour24 {
        0 => (12, "AM"),
        1..=11 => (hour24, "AM"),
        12 => (12, "PM"),
        _ => (hour24 - 12, "PM"),
    };
    format!("{hour12}:{minute:02} {suffix}")
}

/// Bookmark folders with counts, in first-appearance order.
/// The empty folder is the bookmarks bar itself.
pub fn bookmark_folders(bookmarks: &[Bookmark]) -> Vec<(String, usize)> {
    let mut folders: Vec<(String, usize)> = Vec::new();
    for bookmark in bookmarks {
        match folders
            .iter_mut()
            .find(|(name, _)| *name == bookmark.folder)
        {
            Some((_, count)) => *count += 1,
            None => folders.push((bookmark.folder.clone(), 1)),
        }
    }
    folders
}

/// Bookmarks in `folder` (`None` = all) matching `query` in
/// title or URL, case-insensitively.
pub fn filter_bookmarks(
    bookmarks: &[Bookmark],
    folder: Option<&str>,
    query: &str,
) -> Vec<Bookmark> {
    let query = query.trim().to_ascii_lowercase();
    bookmarks
        .iter()
        .filter(|bookmark| folder.is_none_or(|folder| bookmark.folder == folder))
        .filter(|bookmark| {
            query.is_empty()
                || bookmark.title.to_ascii_lowercase().contains(&query)
                || bookmark.url.to_ascii_lowercase().contains(&query)
        })
        .cloned()
        .collect()
}

/// A permission a page can ask for. The engine maps CEF's
/// permission bits onto these; anything FeatherTab does not
/// name specifically arrives as `Other` with a human label, and
/// is still prompted for — never silently granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionKind {
    Camera,
    Microphone,
    Geolocation,
    Notifications,
    Other(String),
}

impl PermissionKind {
    /// The noun phrase used in the prompt body.
    fn phrase(&self) -> String {
        match self {
            PermissionKind::Camera => "your camera".to_owned(),
            PermissionKind::Microphone => "your microphone".to_owned(),
            PermissionKind::Geolocation => "your location".to_owned(),
            PermissionKind::Notifications => "notifications".to_owned(),
            PermissionKind::Other(label) => label.clone(),
        }
    }
}

/// The host part of an origin for display ("https://meet.google.com"
/// shows as "meet.google.com"). Falls back to the whole origin.
pub fn origin_host(origin: &str) -> &str {
    let after_scheme = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    let host = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if host.is_empty() {
        origin
    } else {
        host
    }
}

/// Prompt heading and body for a permission request, e.g.
/// ("meet.google.com wants to", "Use your camera and microphone").
/// Camera+microphone together read as one phrase, as designed.
pub fn permission_prompt_text(origin: &str, kinds: &[PermissionKind]) -> (String, String) {
    let heading = format!("{} wants to", origin_host(origin));
    let has_camera = kinds.contains(&PermissionKind::Camera);
    let has_microphone = kinds.contains(&PermissionKind::Microphone);
    let mut phrases: Vec<String> = Vec::new();
    if has_camera && has_microphone {
        phrases.push("your camera and microphone".to_owned());
    }
    for kind in kinds {
        if has_camera
            && has_microphone
            && matches!(kind, PermissionKind::Camera | PermissionKind::Microphone)
        {
            continue;
        }
        let phrase = kind.phrase();
        if !phrases.contains(&phrase) {
            phrases.push(phrase);
        }
    }
    if phrases.is_empty() {
        phrases.push("a device permission".to_owned());
    }
    let joined = match phrases.len() {
        1 => phrases.remove(0),
        2 => format!("{} and {}", phrases[0], phrases[1]),
        _ => {
            let last = phrases.pop().unwrap_or_default();
            format!("{}, and {last}", phrases.join(", "))
        }
    };
    let body = if joined == "notifications" {
        "Send you notifications".to_owned()
    } else {
        format!("Use {joined}")
    };
    (heading, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(url: &str, title: &str, visited_at: i64) -> HistoryEntry {
        HistoryEntry {
            url: url.to_owned(),
            title: title.to_owned(),
            visited_at,
            visit_count: 1,
        }
    }

    // 2026-12-30 12:00 UTC.
    const NOW: i64 = 1_798_632_000;

    #[test]
    fn history_groups_by_local_day() {
        let entries = vec![
            entry("https://a.example/", "A", NOW),
            entry("https://b.example/", "B", NOW - 3600),
            entry("https://c.example/", "C", NOW - 86_400),
            entry("https://d.example/", "D", NOW - 3 * 86_400),
        ];
        let groups = group_history(&entries, NOW, 0);
        let labels: Vec<&str> = groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, vec!["Today", "Yesterday", "December 27, 2026"]);
        assert_eq!(groups[0].entries.len(), 2);
        assert_eq!(groups[1].entries[0].title, "C");

        // Dhaka is UTC+6: 20:00 UTC is already tomorrow there,
        // so a visit at 19:00 UTC yesterday is "Today" locally.
        let evening_utc = NOW + 8 * 3600; // 20:00 UTC, 02:00 Dhaka next day
        let entries = vec![entry("https://a.example/", "A", NOW + 7 * 3600)];
        let groups = group_history(&entries, evening_utc, 6 * 3600);
        assert_eq!(groups[0].label, "Today");
        let groups = group_history(&entries, evening_utc, 0);
        assert_eq!(groups[0].label, "Today");
        let entries = vec![entry("https://a.example/", "A", NOW - 5 * 3600)];
        // 07:00 UTC = 13:00 Dhaka same day; at 02:00 Dhaka next
        // day that is Yesterday, while UTC still calls it Today
        // at 20:00.
        assert_eq!(
            group_history(&entries, evening_utc, 6 * 3600)[0].label,
            "Yesterday"
        );
        assert_eq!(group_history(&entries, evening_utc, 0)[0].label, "Today");
    }

    #[test]
    fn history_filter_matches_title_and_url() {
        let entries = vec![
            entry("https://github.com/rust-lang/rust", "Pull requests", NOW),
            entry("https://figma.com/", "Guide", NOW),
        ];
        assert_eq!(filter_history(&entries, "GITHUB").len(), 1);
        assert_eq!(filter_history(&entries, "guide").len(), 1);
        assert_eq!(filter_history(&entries, "  ").len(), 2);
        assert!(filter_history(&entries, "zzz").is_empty());
    }

    #[test]
    fn clock_labels_are_local_12_hour() {
        assert_eq!(format_clock(NOW, 0), "12:00 PM");
        assert_eq!(format_clock(NOW, 6 * 3600), "6:00 PM");
        assert_eq!(format_clock(NOW - 12 * 3600, 0), "12:00 AM");
        assert_eq!(format_clock(NOW + 9 * 3600 + 32 * 60, 0), "9:32 PM");
    }

    fn bookmark(id: i64, url: &str, title: &str, folder: &str) -> Bookmark {
        Bookmark {
            id,
            url: url.to_owned(),
            title: title.to_owned(),
            folder: folder.to_owned(),
            created_at: id,
        }
    }

    #[test]
    fn bookmark_folders_and_filter() {
        let bookmarks = vec![
            bookmark(1, "https://github.com/", "GitHub", ""),
            bookmark(2, "https://rust-lang.org/", "Rust", "Development"),
            bookmark(3, "https://tokio.rs/", "Tokio", "Development"),
            bookmark(4, "https://figma.com/", "Figma", "Design"),
        ];
        assert_eq!(
            bookmark_folders(&bookmarks),
            vec![
                (String::new(), 1),
                ("Development".to_owned(), 2),
                ("Design".to_owned(), 1),
            ]
        );
        assert_eq!(filter_bookmarks(&bookmarks, None, "").len(), 4);
        assert_eq!(
            filter_bookmarks(&bookmarks, Some("Development"), "").len(),
            2
        );
        assert_eq!(filter_bookmarks(&bookmarks, Some(""), "").len(), 1);
        assert_eq!(filter_bookmarks(&bookmarks, None, "rust").len(), 1);
        assert_eq!(
            filter_bookmarks(&bookmarks, Some("Design"), "rust").len(),
            0
        );
    }

    #[test]
    fn permission_prompt_wording() {
        let (heading, body) = permission_prompt_text(
            "https://meet.google.com",
            &[PermissionKind::Camera, PermissionKind::Microphone],
        );
        assert_eq!(heading, "meet.google.com wants to");
        assert_eq!(body, "Use your camera and microphone");

        let (_, body) =
            permission_prompt_text("https://example.com:8443", &[PermissionKind::Geolocation]);
        assert_eq!(body, "Use your location");
        let (_, body) =
            permission_prompt_text("https://example.com", &[PermissionKind::Notifications]);
        assert_eq!(body, "Send you notifications");
        let (heading, body) = permission_prompt_text(
            "https://example.com",
            &[PermissionKind::Other("your clipboard".to_owned())],
        );
        assert_eq!(heading, "example.com wants to");
        assert_eq!(body, "Use your clipboard");
        // No kinds named: still a prompt, never a silent grant.
        let (_, body) = permission_prompt_text("https://example.com", &[]);
        assert_eq!(body, "Use a device permission");
    }
}
