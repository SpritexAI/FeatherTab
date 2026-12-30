//! Local persistence: history, bookmarks, settings and
//! download history in SQLite.
//!
//! `rusqlite` with the `bundled` feature compiles SQLite from
//! source, so the profile database needs no system SQLite library
//! and behaves identically on every machine — the right trade for
//! a local-only, single-user profile (REQUIREMENT.md: "History,
//! bookmarks and settings in SQLite", "local only", no telemetry).
//! An async pool (sqlx) would buy nothing here: one process, one
//! connection, tiny queries on the UI thread.
//!
//! Schema versioning uses SQLite's `user_version` pragma.
//! Migrations are idempotent: opening an up-to-date database is a
//! no-op, and every `CREATE` is `IF NOT EXISTS`, so a crash
//! mid-migration still reopens cleanly.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use crate::address::SearchEngine;
use crate::downloads::{DownloadRecord, DownloadStatus};

/// Current schema version, stored in `PRAGMA user_version`.
const SCHEMA_VERSION: i64 = 2;

/// Setting keys. Values are stored as text; the typed accessors
/// on [`Store`] parse them with defaults as fallback.
pub mod keys {
    /// Minutes of inactivity before a tab sleeps (Step 4 uses it).
    pub const SLEEP_TIMEOUT_MINUTES: &str = "sleep_timeout_minutes";
    /// Search engine name: "google" (default), "duckduckgo" or
    /// "bing". The default itself is still an open decision;
    /// see [`super::Settings::default`].
    pub const SEARCH_ENGINE: &str = "search_engine";
    /// UI theme name: "dark" (default) or "light".
    pub const THEME: &str = "theme";
    /// Automatic tab sleep master switch: "true" (default) or
    /// "false". Manual sleep works either way.
    pub const SLEEP_ENABLED: &str = "sleep_enabled";
    /// "true" (default): pinned tabs never sleep.
    pub const NEVER_SLEEP_PINNED: &str = "never_sleep_pinned";
    /// "true" (default): tabs playing audio never sleep.
    pub const NEVER_SLEEP_AUDIO: &str = "never_sleep_audio";
    /// "true" (default): show the RAM pill in the toolbar.
    pub const SHOW_RAM_PILL: &str = "show_ram_pill";
}

/// One visited page. `visited_at` is Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visited_at: i64,
    pub visit_count: i64,
}

/// One bookmark. `folder` is "" for the bookmarks bar itself;
/// named folders arrive with the bookmark manager. `created_at`
/// is Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub folder: String,
    pub created_at: i64,
}

/// Where an address-bar suggestion came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionSource {
    Bookmark,
    History,
}

/// One address-bar suggestion, from bookmarks or history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub url: String,
    pub title: String,
    pub source: SuggestionSource,
    /// History visit count; 0 for bookmarks.
    pub visit_count: i64,
}

/// Typed settings with defaults. The Settings page
/// (`about:settings`) edits these; every change persists here
/// and applies live in the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Minutes before an inactive tab sleeps. Default 30
    /// (REQUIREMENT.md).
    pub sleep_timeout_minutes: u32,
    /// Search engine name ("google", "duckduckgo" or "bing").
    /// The design screens show Google, so that is the default —
    /// but the choice is still pending in REQUIREMENT.md, so it
    /// stays a setting, never a hardcoded engine.
    pub search_engine: String,
    /// "dark" (default) or "light".
    pub theme: String,
    /// Automatic tab sleep on (default) or off. Manual sleep
    /// (menu, Ctrl+Shift+S) works either way.
    pub sleep_enabled: bool,
    /// Pinned tabs never sleep (default true).
    pub never_sleep_pinned: bool,
    /// Tabs playing audio never sleep (default true).
    pub never_sleep_audio: bool,
    /// Show the RAM pill in the toolbar (default true).
    pub show_ram_pill: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sleep_timeout_minutes: 30,
            search_engine: "google".to_owned(),
            theme: "dark".to_owned(),
            sleep_enabled: true,
            never_sleep_pinned: true,
            never_sleep_audio: true,
            show_ram_pill: true,
        }
    }
}

/// Storage failure. Wraps rusqlite so callers do not depend on it.
#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
    /// The database was written by a newer FeatherTab.
    UnsupportedVersion(i64),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Sqlite(e) => write!(f, "sqlite error: {e}"),
            StoreError::Io(e) => write!(f, "io error: {e}"),
            StoreError::UnsupportedVersion(v) => {
                write!(f, "database schema version {v} is newer than supported")
            }
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// The profile database path:
/// `$XDG_DATA_HOME/feathertab/feathertab.db`, falling back to
/// `~/.local/share/feathertab/feathertab.db`. A relative
/// `XDG_DATA_HOME` is ignored, per the XDG spec.
pub fn default_db_path() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        let xdg = PathBuf::from(xdg);
        if xdg.is_absolute() {
            return xdg.join("feathertab").join("feathertab.db");
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    home.join(".local/share/feathertab/feathertab.db")
}

/// Only real web pages enter history/bookmarks. `about:blank`,
/// `file://` test fixtures and other schemes are deliberately
/// excluded — they are not places the user "visited" in the
/// history sense, and suggesting them back would be noise.
pub fn is_recordable_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("http://") && url.len() > "http://".len())
        || (lower.starts_with("https://") && url.len() > "https://".len())
}

/// The profile store: one SQLite connection, all profile data.
pub struct Store {
    conn: Connection,
}

impl Store {
    /// Open (creating directories and the database if needed)
    /// and migrate to the current schema.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        Self::from_connection(conn)
    }

    /// In-memory store, for tests.
    pub fn open_in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(conn: Connection) -> Result<Self> {
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    /// Bring the schema to [`SCHEMA_VERSION`]. Idempotent.
    fn migrate(&mut self) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StoreError::UnsupportedVersion(version));
        }
        if version < 1 {
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS history (
                     url TEXT PRIMARY KEY,
                     title TEXT NOT NULL DEFAULT '',
                     visited_at INTEGER NOT NULL,
                     visit_count INTEGER NOT NULL DEFAULT 1
                 );
                 CREATE INDEX IF NOT EXISTS idx_history_visited_at
                     ON history(visited_at DESC);
                 CREATE TABLE IF NOT EXISTS bookmarks (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     url TEXT NOT NULL,
                     title TEXT NOT NULL DEFAULT '',
                     folder TEXT NOT NULL DEFAULT '',
                     created_at INTEGER NOT NULL,
                     UNIQUE(url, folder)
                 );
                 CREATE TABLE IF NOT EXISTS settings (
                     key TEXT PRIMARY KEY,
                     value TEXT NOT NULL
                 );",
            )?;
            tx.execute_batch("PRAGMA user_version = 1;")?;
            tx.commit()?;
        }
        if version < 2 {
            // Step 7: download history. Rows are kept after
            // the download finishes; the file itself lives in
            // the download directory, never in the database.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS downloads (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     url TEXT NOT NULL,
                     filename TEXT NOT NULL,
                     path TEXT NOT NULL,
                     total_bytes INTEGER NOT NULL DEFAULT -1,
                     received_bytes INTEGER NOT NULL DEFAULT 0,
                     status TEXT NOT NULL DEFAULT 'in_progress',
                     started_at INTEGER NOT NULL,
                     finished_at INTEGER
                 );
                 CREATE INDEX IF NOT EXISTS idx_downloads_started_at
                     ON downloads(started_at DESC);",
            )?;
            tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
            tx.commit()?;
        }
        Ok(())
    }

    /// The stored schema version (tests, diagnostics).
    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?)
    }

    // -- History -------------------------------------------------

    /// Record a main-frame visit. Returns false (and writes
    /// nothing) for non-http(s) URLs. Re-visiting a URL bumps
    /// its count and recency; a non-empty title replaces the old
    /// one, an empty title never erases a known one (titles often
    /// arrive after the address commits).
    pub fn record_visit(&self, url: &str, title: &str, visited_at: i64) -> Result<bool> {
        if !is_recordable_url(url) {
            return Ok(false);
        }
        self.conn.execute(
            "INSERT INTO history (url, title, visited_at, visit_count)
             VALUES (?1, ?2, ?3, 1)
             ON CONFLICT(url) DO UPDATE SET
                 title = CASE WHEN excluded.title != ''
                              THEN excluded.title ELSE history.title END,
                 visited_at = excluded.visited_at,
                 visit_count = history.visit_count + 1",
            params![url, title.trim(), visited_at],
        )?;
        Ok(true)
    }

    /// Fill in a page title that arrived after its visit was
    /// recorded. No-op for unknown URLs and empty titles.
    pub fn update_history_title(&self, url: &str, title: &str) -> Result<()> {
        let title = title.trim();
        if title.is_empty() || !is_recordable_url(url) {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE history SET title = ?2 WHERE url = ?1",
            params![url, title],
        )?;
        Ok(())
    }

    /// Most recent history first.
    pub fn history(&self, limit: usize) -> Result<Vec<HistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT url, title, visited_at, visit_count FROM history
             ORDER BY visited_at DESC, visit_count DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok(HistoryEntry {
                url: row.get(0)?,
                title: row.get(1)?,
                visited_at: row.get(2)?,
                visit_count: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// History matching `query` in title or URL
    /// (case-insensitive substring, LIKE wildcards literal),
    /// most recent first. Empty query is [`Self::history`].
    pub fn search_history(&self, query: &str, limit: usize) -> Result<Vec<HistoryEntry>> {
        let query = query.trim();
        if query.is_empty() {
            return self.history(limit);
        }
        let pattern = format!("%{}%", escape_like(query));
        let mut stmt = self.conn.prepare(
            "SELECT url, title, visited_at, visit_count FROM history
             WHERE lower(title) LIKE lower(?1) ESCAPE '\\'
                OR lower(url) LIKE lower(?1) ESCAPE '\\'
             ORDER BY visited_at DESC, visit_count DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![pattern, limit as i64], |row| {
            Ok(HistoryEntry {
                url: row.get(0)?,
                title: row.get(1)?,
                visited_at: row.get(2)?,
                visit_count: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn history_count(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM history", [], |row| row.get(0))?)
    }

    pub fn delete_history(&self, url: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM history WHERE url = ?1", params![url])?
            > 0)
    }

    pub fn clear_history(&self) -> Result<()> {
        self.conn.execute("DELETE FROM history", [])?;
        Ok(())
    }

    // -- Bookmarks -----------------------------------------------

    /// Add a bookmark (folder "" = bookmarks bar). Adding the
    /// same URL to the same folder again updates its title and
    /// returns the existing id — never a duplicate row.
    pub fn add_bookmark(
        &self,
        url: &str,
        title: &str,
        folder: &str,
        created_at: i64,
    ) -> Result<Option<i64>> {
        if !is_recordable_url(url) {
            return Ok(None);
        }
        self.conn.execute(
            "INSERT INTO bookmarks (url, title, folder, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(url, folder) DO UPDATE SET
                 title = CASE WHEN excluded.title != ''
                              THEN excluded.title ELSE bookmarks.title END",
            params![url, title.trim(), folder, created_at],
        )?;
        let id = self.conn.query_row(
            "SELECT id FROM bookmarks WHERE url = ?1 AND folder = ?2",
            params![url, folder],
            |row| row.get(0),
        )?;
        Ok(Some(id))
    }

    pub fn is_bookmarked(&self, url: &str) -> Result<bool> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM bookmarks WHERE url = ?1 LIMIT 1",
                params![url],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// Ctrl+D / star behaviour: bookmark if absent, remove if
    /// present. Returns whether the page is bookmarked now.
    pub fn toggle_bookmark(&self, url: &str, title: &str, created_at: i64) -> Result<bool> {
        if !is_recordable_url(url) {
            return Ok(false);
        }
        if self.is_bookmarked(url)? {
            self.remove_bookmark_by_url(url)?;
            Ok(false)
        } else {
            self.add_bookmark(url, title, "", created_at)?;
            Ok(true)
        }
    }

    pub fn remove_bookmark_by_url(&self, url: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM bookmarks WHERE url = ?1", params![url])?
            > 0)
    }

    pub fn delete_bookmark(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM bookmarks WHERE id = ?1", params![id])?
            > 0)
    }

    /// Rename a bookmark (bookmarks manager). Empty titles are
    /// refused: a nameless row would be unfindable. Returns
    /// false for an unknown id or an empty title.
    pub fn rename_bookmark(&self, id: i64, title: &str) -> Result<bool> {
        let title = title.trim();
        if title.is_empty() {
            return Ok(false);
        }
        Ok(self.conn.execute(
            "UPDATE bookmarks SET title = ?2 WHERE id = ?1",
            params![id, title],
        )? > 0)
    }

    /// All bookmarks, oldest first (bar order).
    pub fn bookmarks(&self) -> Result<Vec<Bookmark>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, url, title, folder, created_at FROM bookmarks
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Bookmark {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                folder: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    // -- Suggestions ---------------------------------------------

    /// Address-bar suggestions for typed text: bookmarks first
    /// (the user chose those), then history by visit count and
    /// recency. Matches title or URL, case-insensitively, as a
    /// substring; `%`/`_` in the query match literally. A URL
    /// that is both bookmarked and in history appears once, as
    /// the bookmark. Empty text returns the most-visited/recent
    /// pages, for a just-focused address bar.
    pub fn suggestions(&self, query: &str, limit: usize) -> Result<Vec<Suggestion>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let pattern = format!("%{}%", escape_like(query.trim()));
        let mut out: Vec<Suggestion> = Vec::new();

        let mut stmt = self.conn.prepare(
            "SELECT url, title FROM bookmarks
             WHERE lower(title) LIKE lower(?1) ESCAPE '\\'
                OR lower(url) LIKE lower(?1) ESCAPE '\\'
             ORDER BY created_at ASC, id ASC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![pattern, limit as i64], |row| {
            Ok(Suggestion {
                url: row.get(0)?,
                title: row.get(1)?,
                source: SuggestionSource::Bookmark,
                visit_count: 0,
            })
        })?;
        for row in rows {
            out.push(row?);
        }
        drop(stmt);

        if out.len() < limit {
            let mut stmt = self.conn.prepare(
                "SELECT url, title, visit_count FROM history
                 WHERE (lower(title) LIKE lower(?1) ESCAPE '\\'
                     OR lower(url) LIKE lower(?1) ESCAPE '\\')
                   AND url NOT IN (SELECT url FROM bookmarks)
                 ORDER BY visit_count DESC, visited_at DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![pattern, (limit - out.len()) as i64], |row| {
                Ok(Suggestion {
                    url: row.get(0)?,
                    title: row.get(1)?,
                    source: SuggestionSource::History,
                    visit_count: row.get(2)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    // -- Downloads -----------------------------------------------

    /// Record a download that just started. Returns its id;
    /// progress and the final state land through
    /// [`Self::update_download`].
    pub fn add_download(
        &self,
        url: &str,
        filename: &str,
        path: &str,
        total_bytes: i64,
        started_at: i64,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO downloads
                 (url, filename, path, total_bytes, received_bytes,
                  status, started_at, finished_at)
             VALUES (?1, ?2, ?3, ?4, 0, 'in_progress', ?5, NULL)",
            params![url, filename, path, total_bytes, started_at],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Progress / state update for one download. A finished
    /// status stamps `finished_at` when the caller supplies
    /// it; an in-progress update never clears a stamp.
    pub fn update_download(
        &self,
        id: i64,
        received_bytes: i64,
        total_bytes: i64,
        status: DownloadStatus,
        finished_at: Option<i64>,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE downloads
             SET received_bytes = ?2, total_bytes = ?3, status = ?4,
                 finished_at = COALESCE(?5, finished_at)
             WHERE id = ?1",
            params![
                id,
                received_bytes,
                total_bytes,
                status.as_str(),
                finished_at
            ],
        )? > 0)
    }

    /// Download history, newest first.
    pub fn downloads(&self, limit: usize) -> Result<Vec<DownloadRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, url, filename, path, total_bytes, received_bytes,
                    status, started_at, finished_at
             FROM downloads ORDER BY started_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok(DownloadRecord {
                id: row.get(0)?,
                url: row.get(1)?,
                filename: row.get(2)?,
                path: row.get(3)?,
                total_bytes: row.get(4)?,
                received_bytes: row.get(5)?,
                status: DownloadStatus::from_stored(&row.get::<_, String>(6)?),
                started_at: row.get(7)?,
                finished_at: row.get(8)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Remove one history row. The downloaded file is the
    /// user's; removing the row never touches it.
    pub fn delete_download(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM downloads WHERE id = ?1", params![id])?
            > 0)
    }

    /// Clear finished download history (complete, cancelled,
    /// interrupted). In-progress rows stay: their downloads
    /// are still writing. Returns rows removed.
    pub fn clear_finished_downloads(&self) -> Result<usize> {
        Ok(self
            .conn
            .execute("DELETE FROM downloads WHERE status != 'in_progress'", [])?)
    }

    /// At startup, downloads a previous session left marked
    /// in progress are interrupted — their CEF download is
    /// gone with that process. Returns rows corrected.
    pub fn mark_stale_downloads_interrupted(&self, finished_at: i64) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE downloads
             SET status = 'interrupted', finished_at = ?1
             WHERE status = 'in_progress'",
            params![finished_at],
        )?)
    }

    // -- Settings ------------------------------------------------

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM settings WHERE key = ?1", params![key])?
            > 0)
    }

    /// Typed settings: stored values over [`Settings::default`].
    /// An unparseable or zero sleep timeout falls back to the
    /// default rather than breaking tab sleep later.
    pub fn settings(&self) -> Result<Settings> {
        let defaults = Settings::default();
        let sleep = self
            .get_setting(keys::SLEEP_TIMEOUT_MINUTES)?
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|minutes| *minutes > 0)
            .unwrap_or(defaults.sleep_timeout_minutes);
        // Unknown engine/theme names fall back to the defaults
        // rather than breaking search or the chrome.
        let search_engine = self
            .get_setting(keys::SEARCH_ENGINE)?
            .map(|v| {
                SearchEngine::from_setting_name(&v)
                    .setting_name()
                    .to_owned()
            })
            .unwrap_or(defaults.search_engine);
        let theme = match self
            .get_setting(keys::THEME)?
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("light") => "light".to_owned(),
            _ => defaults.theme,
        };
        Ok(Settings {
            sleep_timeout_minutes: sleep,
            search_engine,
            theme,
            sleep_enabled: self.bool_setting(keys::SLEEP_ENABLED, defaults.sleep_enabled)?,
            never_sleep_pinned: self
                .bool_setting(keys::NEVER_SLEEP_PINNED, defaults.never_sleep_pinned)?,
            never_sleep_audio: self
                .bool_setting(keys::NEVER_SLEEP_AUDIO, defaults.never_sleep_audio)?,
            show_ram_pill: self.bool_setting(keys::SHOW_RAM_PILL, defaults.show_ram_pill)?,
        })
    }

    /// A stored boolean setting. "true"/"1" and "false"/"0"
    /// parse; anything else (or absence) is the default, so a
    /// hand-edited profile can never break the chrome.
    fn bool_setting(&self, key: &str, default: bool) -> Result<bool> {
        Ok(
            match self
                .get_setting(key)?
                .map(|v| v.trim().to_ascii_lowercase())
                .as_deref()
            {
                Some("true" | "1") => true,
                Some("false" | "0") => false,
                _ => default,
            },
        )
    }

    fn set_bool_setting(&self, key: &str, value: bool) -> Result<()> {
        self.set_setting(key, if value { "true" } else { "false" })
    }

    pub fn set_sleep_enabled(&self, enabled: bool) -> Result<()> {
        self.set_bool_setting(keys::SLEEP_ENABLED, enabled)
    }

    pub fn set_never_sleep_pinned(&self, never: bool) -> Result<()> {
        self.set_bool_setting(keys::NEVER_SLEEP_PINNED, never)
    }

    pub fn set_never_sleep_audio(&self, never: bool) -> Result<()> {
        self.set_bool_setting(keys::NEVER_SLEEP_AUDIO, never)
    }

    pub fn set_show_ram_pill(&self, show: bool) -> Result<()> {
        self.set_bool_setting(keys::SHOW_RAM_PILL, show)
    }

    pub fn set_sleep_timeout_minutes(&self, minutes: u32) -> Result<()> {
        self.set_setting(keys::SLEEP_TIMEOUT_MINUTES, &minutes.to_string())
    }

    /// Store a search engine by name, normalized; an unknown
    /// name stores the default instead of a broken value.
    pub fn set_search_engine(&self, name: &str) -> Result<()> {
        self.set_setting(
            keys::SEARCH_ENGINE,
            SearchEngine::from_setting_name(name).setting_name(),
        )
    }

    /// Store a theme by name, normalized to "dark"/"light".
    pub fn set_theme(&self, name: &str) -> Result<()> {
        let theme = if name.trim().eq_ignore_ascii_case("light") {
            "light"
        } else {
            "dark"
        };
        self.set_setting(keys::THEME, theme)
    }
}

/// Escape LIKE wildcards so typed `%`/`_` match literally.
fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    #[test]
    fn migration_is_idempotent_and_versioned() {
        let path =
            std::env::temp_dir().join(format!("feathertab-store-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
            store
                .record_visit("https://example.com/", "Example", 100)
                .unwrap();
        }
        // Reopening migrates nothing and keeps the data.
        {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
            assert_eq!(store.history_count().unwrap(), 1);
            // Migrating again by hand is also a no-op.
            let mut store = store;
            store.migrate().unwrap();
            assert_eq!(store.history_count().unwrap(), 1);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn open_creates_parent_directories() {
        let dir =
            std::env::temp_dir().join(format!("feathertab-store-test-dir-{}", std::process::id()));
        let path = dir.join("nested/feathertab.db");
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.history_count().unwrap(), 0);
        drop(store);
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_records_only_http_and_https() {
        let store = store();
        assert!(store
            .record_visit("https://example.com/", "Example", 10)
            .unwrap());
        assert!(store
            .record_visit("http://localhost:3000/", "Local", 11)
            .unwrap());
        for url in [
            "about:blank",
            "file:///tmp/fixture.html",
            "data:text/html,hi",
            "https://",
            "",
        ] {
            assert!(
                !store.record_visit(url, "Nope", 12).unwrap(),
                "must not record {url}"
            );
        }
        assert_eq!(store.history_count().unwrap(), 2);
    }

    #[test]
    fn revisit_bumps_count_and_recency_and_keeps_title() {
        let store = store();
        store
            .record_visit("https://example.com/", "Example Domain", 100)
            .unwrap();
        store
            .record_visit("https://example.org/", "Other", 200)
            .unwrap();
        // Revisit with no title yet (address committed first).
        store.record_visit("https://example.com/", "", 300).unwrap();

        let history = store.history(10).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].url, "https://example.com/");
        assert_eq!(history[0].title, "Example Domain", "empty title kept");
        assert_eq!(history[0].visited_at, 300);
        assert_eq!(history[0].visit_count, 2);

        // A later title fills in; unknown URLs are a no-op.
        store.record_visit("https://example.net/", "", 400).unwrap();
        store
            .update_history_title("https://example.net/", "Net Title")
            .unwrap();
        store
            .update_history_title("https://unknown.example/", "Ghost")
            .unwrap();
        let history = store.history(10).unwrap();
        assert_eq!(history[0].title, "Net Title");
        assert_eq!(store.history_count().unwrap(), 3);
    }

    #[test]
    fn history_delete_and_clear() {
        let store = store();
        store.record_visit("https://a.example/", "A", 1).unwrap();
        store.record_visit("https://b.example/", "B", 2).unwrap();
        assert!(store.delete_history("https://a.example/").unwrap());
        assert!(!store.delete_history("https://a.example/").unwrap());
        assert_eq!(store.history_count().unwrap(), 1);
        store.clear_history().unwrap();
        assert_eq!(store.history_count().unwrap(), 0);
    }

    #[test]
    fn bookmark_crud_and_toggle() {
        let store = store();
        assert!(!store.is_bookmarked("https://example.com/").unwrap());
        // Toggle on, then off.
        assert!(store
            .toggle_bookmark("https://example.com/", "Example", 100)
            .unwrap());
        assert!(store.is_bookmarked("https://example.com/").unwrap());
        let bookmarks = store.bookmarks().unwrap();
        assert_eq!(bookmarks.len(), 1);
        assert_eq!(bookmarks[0].title, "Example");
        assert_eq!(bookmarks[0].folder, "");
        assert_eq!(bookmarks[0].created_at, 100);
        assert!(!store
            .toggle_bookmark("https://example.com/", "Example", 200)
            .unwrap());
        assert!(store.bookmarks().unwrap().is_empty());

        // Non-web pages cannot be bookmarked.
        assert!(!store.toggle_bookmark("about:blank", "", 1).unwrap());
        assert_eq!(
            store
                .add_bookmark("file:///tmp/x.html", "X", "", 1)
                .unwrap(),
            None
        );

        // Duplicate add updates the title, never duplicates.
        let id = store
            .add_bookmark("https://example.org/", "Old", "", 10)
            .unwrap()
            .unwrap();
        let again = store
            .add_bookmark("https://example.org/", "New", "", 20)
            .unwrap()
            .unwrap();
        assert_eq!(id, again);
        let bookmarks = store.bookmarks().unwrap();
        assert_eq!(bookmarks.len(), 1);
        assert_eq!(bookmarks[0].title, "New");

        // Same URL in another folder is a separate bookmark.
        store
            .add_bookmark("https://example.org/", "New", "Work", 30)
            .unwrap();
        assert_eq!(store.bookmarks().unwrap().len(), 2);
        assert!(store.delete_bookmark(id).unwrap());
        assert!(!store.delete_bookmark(id).unwrap());
        assert!(store
            .remove_bookmark_by_url("https://example.org/")
            .unwrap());
        assert!(store.bookmarks().unwrap().is_empty());
    }

    #[test]
    fn suggestions_match_title_and_url_bookmarks_first() {
        let store = store();
        store
            .record_visit("https://example.com/docs", "Example Docs", 100)
            .unwrap();
        store
            .record_visit("https://example.com/docs", "Example Docs", 200)
            .unwrap();
        store
            .record_visit("https://rust-lang.org/", "Rust Programming", 300)
            .unwrap();
        store
            .add_bookmark("https://example.com/", "Example Home", "", 50)
            .unwrap();
        // Bookmarked AND in history: appears once, as bookmark.
        store
            .record_visit("https://example.com/", "Example Home", 400)
            .unwrap();

        let found = store.suggestions("example", 8).unwrap();
        let urls: Vec<&str> = found.iter().map(|s| s.url.as_str()).collect();
        assert_eq!(
            urls,
            vec!["https://example.com/", "https://example.com/docs"]
        );
        assert_eq!(found[0].source, SuggestionSource::Bookmark);
        assert_eq!(found[1].source, SuggestionSource::History);
        assert_eq!(found[1].visit_count, 2);

        // Case-insensitive title match.
        let found = store.suggestions("RUST prog", 8).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].url, "https://rust-lang.org/");

        // No match, and the limit is honoured.
        assert!(store.suggestions("zzz-no-match", 8).unwrap().is_empty());
        assert_eq!(store.suggestions("example", 1).unwrap().len(), 1);
        assert!(store.suggestions("example", 0).unwrap().is_empty());

        // Empty query: bookmarks, then history by visits/recency.
        let found = store.suggestions("", 8).unwrap();
        assert_eq!(found[0].source, SuggestionSource::Bookmark);
        assert_eq!(found.len(), 3);
    }

    #[test]
    fn suggestions_treat_like_wildcards_literally() {
        let store = store();
        store
            .record_visit("https://example.com/100%_done", "Progress", 1)
            .unwrap();
        store
            .record_visit("https://example.com/other", "Other", 2)
            .unwrap();
        // "%" must match only the URL containing a literal %.
        let found = store.suggestions("%", 8).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].url, "https://example.com/100%_done");
        let found = store.suggestions("_done", 8).unwrap();
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn settings_defaults_round_trip_and_fallback() {
        let store = store();
        assert_eq!(store.settings().unwrap(), Settings::default());
        assert_eq!(store.settings().unwrap().sleep_timeout_minutes, 30);
        assert_eq!(store.settings().unwrap().search_engine, "google");
        assert_eq!(store.settings().unwrap().theme, "dark");

        store.set_sleep_timeout_minutes(15).unwrap();
        store.set_search_engine("duckduckgo").unwrap();
        store.set_theme("light").unwrap();
        let settings = store.settings().unwrap();
        assert_eq!(settings.sleep_timeout_minutes, 15);
        assert_eq!(settings.search_engine, "duckduckgo");
        assert_eq!(settings.theme, "light");

        // Raw key-value access and delete.
        assert_eq!(
            store.get_setting(keys::THEME).unwrap().as_deref(),
            Some("light")
        );
        assert!(store.delete_setting(keys::THEME).unwrap());
        assert_eq!(store.settings().unwrap().theme, "dark");

        // Garbage values fall back to defaults, never break.
        store
            .set_setting(keys::SLEEP_TIMEOUT_MINUTES, "soon")
            .unwrap();
        assert_eq!(store.settings().unwrap().sleep_timeout_minutes, 30);
        store.set_setting(keys::SLEEP_TIMEOUT_MINUTES, "0").unwrap();
        assert_eq!(store.settings().unwrap().sleep_timeout_minutes, 30);
        store.set_setting(keys::SEARCH_ENGINE, "  ").unwrap();
        assert_eq!(store.settings().unwrap().search_engine, "google");
        store.set_setting(keys::SEARCH_ENGINE, "altavista").unwrap();
        assert_eq!(store.settings().unwrap().search_engine, "google");
        store.set_setting(keys::SEARCH_ENGINE, "Bing").unwrap();
        assert_eq!(store.settings().unwrap().search_engine, "bing");
        store.set_setting(keys::THEME, "solarized").unwrap();
        assert_eq!(store.settings().unwrap().theme, "dark");
        // The typed setters normalize too.
        store.set_search_engine("nonsense").unwrap();
        assert_eq!(store.settings().unwrap().search_engine, "google");
        store.set_theme(" Light ").unwrap();
        assert_eq!(store.settings().unwrap().theme, "light");
    }

    #[test]
    fn recordable_url_rules() {
        assert!(is_recordable_url("https://example.com/"));
        assert!(is_recordable_url("HTTP://EXAMPLE.COM/"));
        assert!(!is_recordable_url("about:blank"));
        assert!(!is_recordable_url("file:///tmp/fixture.html"));
        assert!(!is_recordable_url("https://"));
    }
    #[test]
    fn screen_settings_round_trip_with_fallback() {
        let store = store();
        let defaults = store.settings().unwrap();
        assert!(defaults.sleep_enabled);
        assert!(defaults.never_sleep_pinned);
        assert!(defaults.never_sleep_audio);
        assert!(defaults.show_ram_pill);

        store.set_sleep_enabled(false).unwrap();
        store.set_never_sleep_pinned(false).unwrap();
        store.set_never_sleep_audio(false).unwrap();
        store.set_show_ram_pill(false).unwrap();
        let settings = store.settings().unwrap();
        assert!(!settings.sleep_enabled);
        assert!(!settings.never_sleep_pinned);
        assert!(!settings.never_sleep_audio);
        assert!(!settings.show_ram_pill);

        // Garbage falls back to the default, never breaks.
        store.set_setting(keys::SLEEP_ENABLED, "maybe").unwrap();
        assert!(store.settings().unwrap().sleep_enabled);
        store.set_setting(keys::SHOW_RAM_PILL, "0").unwrap();
        assert!(!store.settings().unwrap().show_ram_pill);
        store.set_setting(keys::SHOW_RAM_PILL, "1").unwrap();
        assert!(store.settings().unwrap().show_ram_pill);
    }

    #[test]
    fn history_search_and_bookmark_rename() {
        let store = store();
        store
            .record_visit("https://github.com/rust-lang/rust", "Pull requests", 100)
            .unwrap();
        store
            .record_visit("https://figma.com/", "Guide", 200)
            .unwrap();
        assert_eq!(store.search_history("GITHUB", 10).unwrap().len(), 1);
        assert_eq!(store.search_history("guide", 10).unwrap().len(), 1);
        assert_eq!(store.search_history("", 10).unwrap().len(), 2);
        assert!(store.search_history("zzz", 10).unwrap().is_empty());

        let id = store
            .add_bookmark("https://example.com/", "Old", "", 1)
            .unwrap()
            .unwrap();
        assert!(store.rename_bookmark(id, "  New name  ").unwrap());
        assert_eq!(store.bookmarks().unwrap()[0].title, "New name");
        assert!(!store.rename_bookmark(id, "   ").unwrap());
        assert!(!store.rename_bookmark(999, "Ghost").unwrap());
        assert_eq!(store.bookmarks().unwrap()[0].title, "New name");
    }

    #[test]
    fn download_history_round_trip_and_clear() {
        let store = store();
        let first = store
            .add_download(
                "https://example.com/report.pdf",
                "report.pdf",
                "/home/user/Downloads/report.pdf",
                4096,
                100,
            )
            .unwrap();
        let second = store
            .add_download(
                "https://example.com/photo.png",
                "photo.png",
                "/home/user/Downloads/photo.png",
                -1,
                200,
            )
            .unwrap();
        assert_ne!(first, second);

        // Progress, then completion with a finish stamp.
        assert!(store
            .update_download(first, 2048, 4096, DownloadStatus::InProgress, None)
            .unwrap());
        assert!(store
            .update_download(first, 4096, 4096, DownloadStatus::Complete, Some(150))
            .unwrap());
        assert!(!store
            .update_download(999, 0, 0, DownloadStatus::Complete, Some(1))
            .unwrap());

        // Newest first; fields survive the round trip.
        let downloads = store.downloads(10).unwrap();
        assert_eq!(downloads.len(), 2);
        assert_eq!(downloads[0].id, second);
        assert_eq!(downloads[0].status, DownloadStatus::InProgress);
        assert_eq!(downloads[0].total_bytes, -1);
        assert_eq!(downloads[1].status, DownloadStatus::Complete);
        assert_eq!(downloads[1].received_bytes, 4096);
        assert_eq!(downloads[1].finished_at, Some(150));
        assert_eq!(downloads[1].percent(), Some(100));

        // Clearing finished history keeps the active row.
        assert_eq!(store.clear_finished_downloads().unwrap(), 1);
        let downloads = store.downloads(10).unwrap();
        assert_eq!(downloads.len(), 1);
        assert_eq!(downloads[0].id, second);

        assert!(store.delete_download(second).unwrap());
        assert!(!store.delete_download(second).unwrap());
        assert!(store.downloads(10).unwrap().is_empty());
    }

    #[test]
    fn stale_in_progress_downloads_become_interrupted() {
        let store = store();
        let id = store
            .add_download("https://example.com/a.zip", "a.zip", "/tmp/a.zip", 10, 100)
            .unwrap();
        store
            .update_download(id, 4, 10, DownloadStatus::InProgress, None)
            .unwrap();
        assert_eq!(store.mark_stale_downloads_interrupted(500).unwrap(), 1);
        // Idempotent: nothing in progress the second time.
        assert_eq!(store.mark_stale_downloads_interrupted(600).unwrap(), 0);
        let downloads = store.downloads(10).unwrap();
        assert_eq!(downloads[0].status, DownloadStatus::Interrupted);
        assert_eq!(downloads[0].finished_at, Some(500));
        assert_eq!(downloads[0].received_bytes, 4);
    }

    #[test]
    fn version_1_database_migrates_to_downloads() {
        // A profile written before Step 7: v1 tables only.
        let path = std::env::temp_dir().join(format!(
            "feathertab-store-v1-test-{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE history (
                     url TEXT PRIMARY KEY,
                     title TEXT NOT NULL DEFAULT '',
                     visited_at INTEGER NOT NULL,
                     visit_count INTEGER NOT NULL DEFAULT 1
                 );
                 INSERT INTO history VALUES ('https://example.com/', 'Example', 1, 1);
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(store.history_count().unwrap(), 1, "old data kept");
        assert!(store.downloads(10).unwrap().is_empty());
        drop(store);
        let _ = std::fs::remove_file(&path);
    }
}
