//! Download decisions (Step 7): what a downloaded file is
//! called, where it lands, and how its progress reads.
//!
//! The engine reports CEF's suggested name and byte counts;
//! the shell asks here for a safe, collision-free filename in
//! the user's download directory, and the chrome draws the
//! progress these helpers compute. Keeping the rules here
//! makes the filename cases — path traversal in a
//! `Content-Disposition` name, collisions, unknown totals —
//! testable without CEF or a window.

use std::path::PathBuf;

/// Where one download stands. Persisted by name in the
/// profile store; an in-progress row found at startup is a
/// leftover from a previous session and reads as interrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadStatus {
    InProgress,
    Complete,
    Cancelled,
    Interrupted,
}

impl DownloadStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Complete => "complete",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    /// Parse a stored status. Unknown values (a hand-edited
    /// profile) read as interrupted rather than breaking the
    /// downloads list.
    pub fn from_stored(text: &str) -> Self {
        match text {
            "in_progress" => Self::InProgress,
            "complete" => Self::Complete,
            "cancelled" => Self::Cancelled,
            _ => Self::Interrupted,
        }
    }

    pub fn is_active(self) -> bool {
        self == Self::InProgress
    }
}

/// One download, live or from history. `total_bytes` is -1
/// when the server did not say; `finished_at` is Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRecord {
    pub id: i64,
    pub url: String,
    pub filename: String,
    /// Full path the file was (or is being) written to.
    pub path: String,
    pub total_bytes: i64,
    pub received_bytes: i64,
    pub status: DownloadStatus,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

impl DownloadRecord {
    /// Whole percent complete, when the total is known.
    pub fn percent(&self) -> Option<u8> {
        progress_percent(self.received_bytes, self.total_bytes)
    }
}

/// Whole percent for `received` of `total`, clamped to
/// 0–100. `None` when the total is unknown (≤ 0): the UI
/// shows bytes so far instead of inventing a percent.
pub fn progress_percent(received: i64, total: i64) -> Option<u8> {
    if total <= 0 {
        return None;
    }
    if received <= 0 {
        return Some(0);
    }
    if received >= total {
        return Some(100);
    }
    // i128 so a huge download cannot overflow the multiply.
    Some(((received as i128 * 100) / total as i128) as u8)
}

/// Byte count for download rows: `512 B`, `12.4 KB`,
/// `3.1 MB`, `1.2 GB`. Binary units, one decimal from KB up.
pub fn format_download_bytes(bytes: i64) -> String {
    if bytes < 1024 {
        return format!("{} B", bytes.max(0));
    }
    let mut value = bytes as f64;
    for unit in ["KB", "MB", "GB", "TB"] {
        value /= 1024.0;
        if value < 1024.0 || unit == "TB" {
            return format!("{value:.1} {unit}");
        }
    }
    unreachable!("the TB arm always returns")
}

/// One-line state for a download row, e.g.
/// `62% · 3.1 MB of 5.0 MB`, `Complete · 5.0 MB`,
/// `Cancelled · 1.2 MB downloaded`.
pub fn download_status_label(record: &DownloadRecord) -> String {
    match record.status {
        DownloadStatus::InProgress => match record.percent() {
            Some(percent) => format!(
                "{percent}% · {} of {}",
                format_download_bytes(record.received_bytes),
                format_download_bytes(record.total_bytes)
            ),
            None => format!(
                "{} downloaded",
                format_download_bytes(record.received_bytes)
            ),
        },
        DownloadStatus::Complete => {
            let size = if record.total_bytes > 0 {
                record.total_bytes
            } else {
                record.received_bytes
            };
            format!("Complete · {}", format_download_bytes(size))
        }
        DownloadStatus::Cancelled => format!(
            "Cancelled · {} downloaded",
            format_download_bytes(record.received_bytes)
        ),
        DownloadStatus::Interrupted => format!(
            "Interrupted · {} downloaded",
            format_download_bytes(record.received_bytes)
        ),
    }
}

/// Filter downloads by a case-insensitive substring of
/// filename or URL. Empty query keeps everything.
pub fn filter_downloads(records: &[DownloadRecord], query: &str) -> Vec<DownloadRecord> {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return records.to_vec();
    }
    records
        .iter()
        .filter(|record| {
            record.filename.to_ascii_lowercase().contains(&query)
                || record.url.to_ascii_lowercase().contains(&query)
        })
        .cloned()
        .collect()
}

/// Longest filename we hand the filesystem, in bytes. Well
/// under the usual 255-byte component limit, with room for
/// the ` (n)` collision suffix and CEF's partial suffix.
const MAX_FILENAME_BYTES: usize = 180;

/// Turn a server-suggested name (or, failing that, the URL's
/// last path segment) into a filename that is safe to create
/// inside the download directory:
///
/// - directory components are stripped (`../../etc/passwd`
///   and `C:\evil.exe` both become a bare name) — a hostile
///   `Content-Disposition` must never choose the directory;
/// - control characters and `<>:"|?*` become `_`;
/// - leading dots/spaces go (no hidden files, no `.`/`..`),
///   trailing dots/spaces go (Windows-hostile, confusing
///   everywhere);
/// - overlong names are truncated keeping the extension;
/// - nothing usable left means `download`.
pub fn sanitize_filename(suggested: &str, url: &str) -> String {
    let candidate = if suggested.trim().is_empty() {
        filename_from_url(url)
    } else {
        suggested.to_owned()
    };
    // Bare name only: everything up to the last separator,
    // either flavour, is directory and is dropped.
    let bare = candidate
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim();
    let mut cleaned: String = bare
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                ch
            }
        })
        .collect();
    cleaned = cleaned
        .trim_start_matches(['.', ' '])
        .trim_end_matches(['.', ' '])
        .to_owned();
    if cleaned.is_empty() {
        return "download".to_owned();
    }
    truncate_filename(&cleaned)
}

/// Last path segment of a URL, percent-decoded, query and
/// fragment dropped. Empty when the URL has no usable segment.
fn filename_from_url(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or_default();
    // Drop scheme and authority: `https://example.com` has no
    // path segment, and the host is not a filename.
    let path = match without_query.split_once("://") {
        Some((_, rest)) => match rest.find('/') {
            Some(index) => &rest[index..],
            None => "",
        },
        None => without_query,
    };
    let segment = path.rsplit('/').next().unwrap_or_default();
    percent_decode(segment)
}

/// Minimal percent-decoding for a filename segment: `%XX`
/// hex becomes the byte, the result read as UTF-8 lossily.
/// A malformed `%` stays literal.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let decoded = if bytes[i] == b'%' && i + 2 < bytes.len() {
            match (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                (Some(hi), Some(lo)) => Some(hi * 16 + lo),
                _ => None,
            }
        } else {
            None
        };
        if let Some(byte) = decoded {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Split `name.ext` into (`name`, `.ext`). A leading dot is
/// not an extension separator (`.gitignore` is all name), and
/// neither is a trailing one.
fn split_extension(filename: &str) -> (&str, &str) {
    match filename.rfind('.') {
        Some(index) if index > 0 && index + 1 < filename.len() => filename.split_at(index),
        _ => (filename, ""),
    }
}

/// Truncate to [`MAX_FILENAME_BYTES`] bytes on a char
/// boundary, keeping the extension when it fits.
fn truncate_filename(filename: &str) -> String {
    if filename.len() <= MAX_FILENAME_BYTES {
        return filename.to_owned();
    }
    let (stem, extension) = split_extension(filename);
    let extension = if extension.len() < MAX_FILENAME_BYTES / 2 {
        extension
    } else {
        ""
    };
    let budget = MAX_FILENAME_BYTES - extension.len();
    let mut end = budget.min(stem.len());
    while end > 0 && !stem.is_char_boundary(end) {
        end -= 1;
    }
    let stem = stem[..end].trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        return "download".to_owned();
    }
    format!("{stem}{extension}")
}

/// `filename`, or `name (1).ext`, `name (2).ext`, … — the
/// first that `exists` says is free. A name already carrying
/// a ` (n)` suffix counts up from there (`file (1).txt`
/// colliding becomes `file (2).txt`, not `file (1) (1).txt`).
/// `exists` is the caller's check against the directory and
/// the downloads already in flight, so two simultaneous
/// downloads of one name cannot pick the same path.
pub fn collision_free_name(filename: &str, exists: impl Fn(&str) -> bool) -> String {
    if !exists(filename) {
        return filename.to_owned();
    }
    let (stem, extension) = split_extension(filename);
    let (base, mut next) = match parse_numbered_suffix(stem) {
        Some((base, number)) => (base.to_owned(), number + 1),
        None => (stem.to_owned(), 1),
    };
    loop {
        let candidate = format!("{base} ({next}){extension}");
        if !exists(&candidate) {
            return candidate;
        }
        next += 1;
    }
}

/// `file (3)` → (`file`, 3). Anything else is `None`.
fn parse_numbered_suffix(stem: &str) -> Option<(&str, u64)> {
    let open = stem.rfind(" (")?;
    let number = stem[open + 2..].strip_suffix(')')?;
    if number.is_empty() || !number.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    Some((&stem[..open], number.parse().ok()?))
}

/// The user's download directory, XDG style:
/// `$XDG_DOWNLOAD_DIR` when set to an absolute path, else the
/// `XDG_DOWNLOAD_DIR` entry of `~/.config/user-dirs.dirs`
/// (where desktop environments record a localized name like
/// `~/Téléchargements`), else `~/Downloads`.
pub fn default_download_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_DOWNLOAD_DIR") {
        let dir = PathBuf::from(dir);
        if dir.is_absolute() {
            return dir;
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    if let Ok(contents) = std::fs::read_to_string(config_home.join("user-dirs.dirs")) {
        if let Some(dir) = parse_user_dirs_download(&contents, &home) {
            return dir;
        }
    }
    home.join("Downloads")
}

/// Read `XDG_DOWNLOAD_DIR` out of `user-dirs.dirs` contents.
/// Values are quoted and may start with `$HOME/`; a value of
/// exactly `$HOME` (the xdg-user-dirs "disabled" marker)
/// means no download directory was configured.
pub fn parse_user_dirs_download(contents: &str, home: &std::path::Path) -> Option<PathBuf> {
    for line in contents.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some(value) = line.strip_prefix("XDG_DOWNLOAD_DIR=") else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if value.is_empty() || value == "$HOME" {
            return None;
        }
        if let Some(rest) = value.strip_prefix("$HOME/") {
            return Some(home.join(rest));
        }
        let path = PathBuf::from(value);
        return path.is_absolute().then_some(path);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::Path;

    #[test]
    fn sanitize_keeps_ordinary_names() {
        assert_eq!(
            sanitize_filename("report.pdf", "https://x.example/r"),
            "report.pdf"
        );
        assert_eq!(
            sanitize_filename("my file (final).tar.gz", ""),
            "my file (final).tar.gz"
        );
        assert_eq!(sanitize_filename("ফরিদপুর বাস.pdf", ""), "ফরিদপুর বাস.pdf");
    }

    #[test]
    fn sanitize_strips_directories_and_hostile_characters() {
        // Path traversal in a suggested name never survives.
        assert_eq!(sanitize_filename("../../etc/passwd", ""), "passwd");
        assert_eq!(sanitize_filename("/home/user/.ssh/id_rsa", ""), "id_rsa");
        assert_eq!(
            sanitize_filename(r"C:\Users\evil\setup.exe", ""),
            "setup.exe"
        );
        assert_eq!(sanitize_filename("a/b\\c.txt", ""), "c.txt");
        // Windows-hostile and control characters become `_`.
        assert_eq!(
            sanitize_filename("a<b>c:d\"e|f?g*h.txt", ""),
            "a_b_c_d_e_f_g_h.txt"
        );
        assert_eq!(
            sanitize_filename("line\nbreak\ttab.txt", ""),
            "line_break_tab.txt"
        );
        // No hidden files, no dot-only names, no trailing dots.
        assert_eq!(sanitize_filename(".hidden", ""), "hidden");
        assert_eq!(sanitize_filename("...", ""), "download");
        assert_eq!(sanitize_filename("  spaced.txt  ", ""), "spaced.txt");
        assert_eq!(sanitize_filename("name...", ""), "name");
        assert_eq!(sanitize_filename("", ""), "download");
        assert_eq!(sanitize_filename("   ", ""), "download");
    }

    #[test]
    fn sanitize_falls_back_to_the_url_segment() {
        assert_eq!(
            sanitize_filename("", "https://example.com/files/report.pdf?dl=1#x"),
            "report.pdf"
        );
        assert_eq!(
            sanitize_filename("", "https://example.com/my%20file%20%281%29.zip"),
            "my file (1).zip"
        );
        // A malformed percent stays literal.
        assert_eq!(
            sanitize_filename("", "https://example.com/100%_done.txt"),
            "100%_done.txt"
        );
        // No segment: the neutral fallback.
        assert_eq!(sanitize_filename("", "https://example.com/"), "download");
        assert_eq!(sanitize_filename("", "https://example.com"), "download");
        // The URL segment is sanitized too.
        assert_eq!(
            sanitize_filename("", "https://example.com/%2E%2E%2Fsecret.txt"),
            "secret.txt"
        );
    }

    #[test]
    fn sanitize_truncates_long_names_keeping_the_extension() {
        let long = format!("{}.pdf", "a".repeat(300));
        let cleaned = sanitize_filename(&long, "");
        assert!(cleaned.len() <= MAX_FILENAME_BYTES);
        assert!(cleaned.ends_with(".pdf"));
        // Multi-byte characters are cut on a char boundary.
        let long = format!("{}.txt", "ফ".repeat(200));
        let cleaned = sanitize_filename(&long, "");
        assert!(cleaned.len() <= MAX_FILENAME_BYTES);
        assert!(cleaned.ends_with(".txt"));
    }

    #[test]
    fn collision_names_count_up_before_the_extension() {
        let taken: HashSet<&str> = ["report.pdf", "report (1).pdf", "archive.tar.gz"]
            .into_iter()
            .collect();
        let exists = |name: &str| taken.contains(name);
        assert_eq!(collision_free_name("new.txt", exists), "new.txt");
        assert_eq!(collision_free_name("report.pdf", exists), "report (2).pdf");
        // Only the last extension is split off.
        assert_eq!(
            collision_free_name("archive.tar.gz", exists),
            "archive.tar (1).gz"
        );
        // No extension: the suffix goes at the end.
        let taken: HashSet<&str> = ["LICENSE"].into_iter().collect();
        assert_eq!(
            collision_free_name("LICENSE", |name| taken.contains(name)),
            "LICENSE (1)"
        );
        // An already-numbered name counts from its number.
        let taken: HashSet<&str> = ["file (1).txt", "file (2).txt"].into_iter().collect();
        assert_eq!(
            collision_free_name("file (1).txt", |name| taken.contains(name)),
            "file (3).txt"
        );
        // A parenthesised non-number is part of the name.
        let taken: HashSet<&str> = ["file (final).txt"].into_iter().collect();
        assert_eq!(
            collision_free_name("file (final).txt", |name| taken.contains(name)),
            "file (final) (1).txt"
        );
    }

    #[test]
    fn progress_percent_clamps_and_handles_unknown_totals() {
        assert_eq!(progress_percent(0, 100), Some(0));
        assert_eq!(progress_percent(50, 100), Some(50));
        assert_eq!(progress_percent(1, 3), Some(33));
        assert_eq!(progress_percent(100, 100), Some(100));
        assert_eq!(progress_percent(150, 100), Some(100));
        assert_eq!(progress_percent(-5, 100), Some(0));
        // Unknown total: no invented percent.
        assert_eq!(progress_percent(500, -1), None);
        assert_eq!(progress_percent(500, 0), None);
        // Huge counts do not overflow.
        assert_eq!(progress_percent(i64::MAX / 2, i64::MAX), Some(49));
    }

    fn record(status: DownloadStatus, received: i64, total: i64) -> DownloadRecord {
        DownloadRecord {
            id: 1,
            url: "https://example.com/report.pdf".to_owned(),
            filename: "report.pdf".to_owned(),
            path: "/home/user/Downloads/report.pdf".to_owned(),
            total_bytes: total,
            received_bytes: received,
            status,
            started_at: 100,
            finished_at: None,
        }
    }

    #[test]
    fn status_labels_read_like_a_downloads_list() {
        assert_eq!(
            download_status_label(&record(DownloadStatus::InProgress, 512, 1024)),
            "50% · 512 B of 1.0 KB"
        );
        assert_eq!(
            download_status_label(&record(DownloadStatus::InProgress, 2048, -1)),
            "2.0 KB downloaded"
        );
        assert_eq!(
            download_status_label(&record(
                DownloadStatus::Complete,
                5 * 1024 * 1024,
                5 * 1024 * 1024
            )),
            "Complete · 5.0 MB"
        );
        assert_eq!(
            download_status_label(&record(DownloadStatus::Cancelled, 1024, 4096)),
            "Cancelled · 1.0 KB downloaded"
        );
        assert_eq!(format_download_bytes(0), "0 B");
        assert_eq!(format_download_bytes(1536), "1.5 KB");
        assert_eq!(format_download_bytes(1024 * 1024 * 1024), "1.0 GB");
    }

    #[test]
    fn status_round_trips_through_storage_names() {
        for status in [
            DownloadStatus::InProgress,
            DownloadStatus::Complete,
            DownloadStatus::Cancelled,
            DownloadStatus::Interrupted,
        ] {
            assert_eq!(DownloadStatus::from_stored(status.as_str()), status);
        }
        assert_eq!(
            DownloadStatus::from_stored("garbage"),
            DownloadStatus::Interrupted
        );
    }

    #[test]
    fn filter_matches_filename_and_url() {
        let records = vec![
            record(DownloadStatus::Complete, 10, 10),
            DownloadRecord {
                filename: "photo.png".to_owned(),
                url: "https://cdn.example.org/photo.png".to_owned(),
                ..record(DownloadStatus::Complete, 10, 10)
            },
        ];
        assert_eq!(filter_downloads(&records, "").len(), 2);
        assert_eq!(filter_downloads(&records, "REPORT").len(), 1);
        assert_eq!(filter_downloads(&records, "cdn.example").len(), 1);
        assert!(filter_downloads(&records, "zzz").is_empty());
    }

    #[test]
    fn user_dirs_download_parsing() {
        let home = Path::new("/home/user");
        let contents = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\n\
                        XDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\n";
        assert_eq!(
            parse_user_dirs_download(contents, home),
            Some(PathBuf::from("/home/user/Téléchargements"))
        );
        assert_eq!(
            parse_user_dirs_download("XDG_DOWNLOAD_DIR=\"/data/downloads\"\n", home),
            Some(PathBuf::from("/data/downloads"))
        );
        // The disabled marker and relative paths mean "not set".
        assert_eq!(
            parse_user_dirs_download("XDG_DOWNLOAD_DIR=\"$HOME\"\n", home),
            None
        );
        assert_eq!(
            parse_user_dirs_download("XDG_DOWNLOAD_DIR=\"relative\"\n", home),
            None
        );
        assert_eq!(parse_user_dirs_download("", home), None);
    }
}
