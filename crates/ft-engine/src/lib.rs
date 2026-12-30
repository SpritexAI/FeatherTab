//! FeatherTab engine: CEF off-screen rendering behind a small,
//! CEF-free API, one browser per tab.
//!
//! The spike (see `SPIKE.md`) settled the embedding question: a
//! native X11 child window never paints, so CEF runs windowless
//! and `RenderHandler::on_paint` hands us a BGRA buffer that the
//! shell uploads as an egui texture. This crate is that mechanism
//! with a real boundary around it:
//!
//! - **No CEF type appears in the public API.** Callers see
//!   [`Engine`], [`BrowserId`], [`EngineEvent`], [`PaintedFrame`]
//!   and plain input types.
//! - All `unsafe` and all CEF callbacks live here.
//! - Every tab gets its own CEF browser, addressed by the
//!   caller-chosen [`BrowserId`] (the shell passes its tab id).
//!   Callbacks, painted frames and input are all routed by that
//!   id, so an inactive tab keeps its own state and can never
//!   paint over or navigate the tab being viewed. Inactive
//!   browsers are told they are hidden (`was_hidden`), which
//!   stops them painting until they are shown again.
//!
//! Known costs carried over from the spike: every paint copies the
//! full frame (CEF buffer → owned `Vec`, then BGRA→RGBA on
//! [`Engine::take_frame`]) and dirty rects are ignored. Frame rate
//! is capped at 30 fps. Sleeping tabs will not paint at all, which
//! is where the RAM promise comes from; dirty-rect uploads are a
//! later optimization, measured before it is claimed.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

use cef::*;

/// Identifies one browser (one tab) inside the engine. Chosen by
/// the caller and never reused within a session — the shell uses
/// its tab id, which has the same guarantee.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BrowserId(pub u64);

/// How to start the engine. Paths and test-only switches are the
/// caller's decision; nothing here reads the environment.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// CEF root cache directory (created if missing).
    pub cache_dir: PathBuf,
    /// Directory holding CEF resources (`resources.pak`, locales).
    /// `None` lets CEF look next to the executable, which is where
    /// the build copies them.
    pub resources_dir: Option<PathBuf>,
    /// Accept invalid TLS certificates. **Test environments behind
    /// a TLS-intercepting proxy only — never a user default.** The
    /// binary only sets this from an explicit environment variable.
    pub ignore_certificate_errors: bool,
}

/// One callback from one browser, drained by the shell each frame.
/// `browser` says which tab it belongs to; events for a tab that
/// has since closed are the shell's to drop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineEvent {
    pub browser: BrowserId,
    pub kind: EngineEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEventKind {
    BrowserCreated,
    /// `on_before_close` fired; the browser is gone.
    BrowserClosed,
    TitleChanged(String),
    AddressChanged(String),
    /// Favicon URLs the page declared. The shell draws a
    /// placeholder for now; fetching/decoding is a later step.
    FaviconUrlsChanged(Vec<String>),
    LoadingChanged {
        loading: bool,
        can_go_back: bool,
        can_go_forward: bool,
    },
    LoadEnded {
        http_status: i32,
    },
    LoadError {
        code: i32,
        url: String,
    },
    /// The page asked for a new window (`target=_blank`,
    /// `window.open`, Ctrl+click, …). The CEF popup itself is
    /// refused and the shell opens `url` in a new tab instead —
    /// foreground, or background when CEF reported a background
    /// disposition. Note the trade: the new tab has no
    /// `window.opener` link back to this page.
    PopupRequested {
        url: String,
        background: bool,
    },
    /// Find-in-page progress for this browser: `count` total
    /// matches, `active` the 1-based ordinal of the highlighted
    /// match (0 when none). CEF may report several updates for
    /// one search; the last one is final.
    FindResult {
        count: i32,
        active: i32,
        final_update: bool,
    },
    /// The page asked for a device/site permission. Nothing is
    /// granted until the shell answers with
    /// [`Engine::respond_permission`]; ignoring the request
    /// grants nothing.
    PermissionRequested(PermissionRequest),
    /// CEF dismissed a permission prompt itself (navigation,
    /// browser closure, …): the shell drops its prompt UI.
    /// The request is already resolved as not granted.
    PermissionDismissed {
        request_id: u64,
    },
    /// A download is about to start. Nothing is written until
    /// the shell answers with [`Engine::continue_download`]
    /// (choosing the path — sanitizing the suggested name and
    /// avoiding collisions is the shell's/core's job) or
    /// [`Engine::cancel_download`]. Ignoring the request
    /// cancels the download.
    DownloadRequested(DownloadRequest),
    /// Progress or final state of a download. Always arrives
    /// after its [`Self::DownloadRequested`], even when CEF
    /// reported progress first — early updates are buffered
    /// in the engine and flushed in order.
    DownloadUpdated(DownloadUpdate),
}

/// A download waiting for the shell to choose its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRequest {
    /// Engine-wide id; answer with
    /// [`Engine::continue_download`] or
    /// [`Engine::cancel_download`].
    pub download_id: u64,
    pub url: String,
    /// CEF's suggested filename. Untrusted: it can carry
    /// directory components from a hostile
    /// `Content-Disposition`; sanitize before use.
    pub suggested_name: String,
    /// Total bytes, or -1 when the server did not say.
    pub total_bytes: i64,
}

/// Where one download stands, mapped from CEF's item flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadState {
    InProgress,
    Complete,
    Cancelled,
    Interrupted,
}

impl DownloadState {
    pub fn is_terminal(self) -> bool {
        self != Self::InProgress
    }
}

/// One progress report for one download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadUpdate {
    pub download_id: u64,
    pub url: String,
    pub suggested_name: String,
    /// Path CEF is writing to (empty before it starts).
    pub full_path: String,
    pub received_bytes: i64,
    /// Total bytes, or -1 when unknown.
    pub total_bytes: i64,
    /// CEF's own percent, -1 when unknown.
    pub percent_complete: i32,
    pub state: DownloadState,
}

/// A permission a page asked for, mapped from CEF's permission
/// bits. Unnamed permissions arrive as `Other` with a human
/// label and are still prompted for — never silently granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionKind {
    Camera,
    Microphone,
    Geolocation,
    Notifications,
    Other(String),
}

/// One pending permission request from one browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRequest {
    /// Engine-wide id; answer with
    /// [`Engine::respond_permission`].
    pub request_id: u64,
    /// Requesting origin, e.g. `https://meet.google.com`.
    pub origin: String,
    pub kinds: Vec<PermissionKind>,
}

/// The user's answer to a [`PermissionRequest`]. `Dismiss`
/// (Esc, close button, navigating away) grants nothing, same
/// as `Block`; CEF records it differently so the site may ask
/// again later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    Allow,
    Block,
    Dismiss,
}

/// One painted frame, RGBA, ready for texture upload.
#[derive(Debug, Clone)]
pub struct PaintedFrame {
    pub width: usize,
    pub height: usize,
    /// `width * height * 4` bytes, RGBA, opaque.
    pub rgba: Vec<u8>,
    /// Monotonic paint counter for this browser; lets the shell
    /// skip re-uploads.
    pub paint_count: u64,
    /// Pixels that are not pure white. Lets tests tell a painted
    /// page from a blank buffer without reading pixels back.
    pub non_white_pixels: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

/// Keyboard/mouse modifiers, translated to CEF event flags inside
/// this crate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
    /// Mouse buttons currently held. CEF needs these in the event
    /// flags or a press/move/release sequence does not register
    /// as a click (the link takes focus but never activates).
    pub left_button: bool,
    pub middle_button: bool,
    pub right_button: bool,
}

impl Modifiers {
    fn to_cef_flags(self) -> u32 {
        // cef_event_flags_t values from CEF's cef_types.h.
        let mut flags = 0u32;
        if self.shift {
            flags |= 2; // EVENTFLAG_SHIFT_DOWN
        }
        if self.control {
            flags |= 4; // EVENTFLAG_CONTROL_DOWN
        }
        if self.alt {
            flags |= 8; // EVENTFLAG_ALT_DOWN
        }
        if self.meta {
            flags |= 128; // EVENTFLAG_COMMAND_DOWN
        }
        if self.left_button {
            flags |= 16; // EVENTFLAG_LEFT_MOUSE_BUTTON
        }
        if self.middle_button {
            flags |= 32; // EVENTFLAG_MIDDLE_MOUSE_BUTTON
        }
        if self.right_button {
            flags |= 64; // EVENTFLAG_RIGHT_MOUSE_BUTTON
        }
        flags
    }
}

/// State shared between one browser's CEF callbacks and the shell
/// thread. One per browser — a background tab's paint lands in
/// its own slot, never the visible tab's.
#[derive(Default)]
struct Shared {
    /// Current view size in physical pixels, read by `view_rect`.
    size: (i32, i32),
    /// Latest painted frame: (width, height, BGRA bytes).
    frame: Option<(usize, usize, Vec<u8>)>,
    paint_count: u64,
    non_white_pixels: usize,
}

type SharedState = Arc<Mutex<Shared>>;
type EventTx = mpsc::Sender<EngineEvent>;

/// Every live browser, kept alive for its tab's lifetime. CEF
/// callbacks (which run on CEF threads) and shell calls meet
/// here. Entries are removed by `on_before_close`, which is also
/// how [`shutdown`] knows every browser is really gone.
static BROWSERS: OnceLock<Mutex<HashMap<BrowserId, Browser>>> = OnceLock::new();

fn browsers() -> &'static Mutex<HashMap<BrowserId, Browser>> {
    BROWSERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Clone the browser handle out from under the lock, then act on
/// it. Holding the map lock across a CEF call would deadlock if
/// that call fired a callback that touched the map.
fn browser(id: BrowserId) -> Option<Browser> {
    browsers().lock().unwrap().get(&id).cloned()
}

fn with_host(id: BrowserId, f: impl FnOnce(&BrowserHost)) {
    if let Some(host) = browser(id).and_then(|browser| browser.host()) {
        f(&host);
    }
}

/// A permission callback waiting for the shell's answer. The
/// CEF callback object must be kept alive until it is executed
/// exactly once; this registry is that owner.
enum PendingPermission {
    Media {
        browser: BrowserId,
        requested_permissions: u32,
        callback: MediaAccessCallback,
    },
    Prompt {
        browser: BrowserId,
        prompt_id: u64,
        callback: PermissionPromptCallback,
    },
}

impl PendingPermission {
    fn browser(&self) -> BrowserId {
        match self {
            Self::Media { browser, .. } | Self::Prompt { browser, .. } => *browser,
        }
    }

    /// Execute the CEF callback for `decision`. Media access
    /// must be allowed with exactly the requested permission
    /// set (CEF header contract); anything else cancels.
    fn resolve(self, decision: PermissionDecision) {
        match self {
            Self::Media {
                requested_permissions,
                callback,
                ..
            } => match decision {
                PermissionDecision::Allow => callback.cont(requested_permissions),
                PermissionDecision::Block | PermissionDecision::Dismiss => callback.cancel(),
            },
            Self::Prompt { callback, .. } => callback.cont(match decision {
                PermissionDecision::Allow => PermissionRequestResult::ACCEPT,
                PermissionDecision::Block => PermissionRequestResult::DENY,
                PermissionDecision::Dismiss => PermissionRequestResult::DISMISS,
            }),
        }
    }
}

static PENDING_PERMISSIONS: OnceLock<Mutex<HashMap<u64, PendingPermission>>> = OnceLock::new();
static NEXT_PERMISSION_ID: AtomicU64 = AtomicU64::new(1);

fn pending_permissions() -> &'static Mutex<HashMap<u64, PendingPermission>> {
    PENDING_PERMISSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Register a pending request and hand the shell its event.
/// Returns the request id.
/// One download known to the engine: the callbacks CEF gave
/// us and whether the shell has been told about it yet.
///
/// CEF may report progress (`on_download_updated`) before it
/// asks where the file goes (`on_before_download`), so an
/// entry can exist before its request event is sent; those
/// early updates are buffered and flushed right after the
/// request, keeping the shell's event order sane.
struct DownloadEntry {
    browser: BrowserId,
    /// CEF's per-download id, the key updates arrive under.
    cef_id: u32,
    /// Waiting for the shell's path. Dropping it without
    /// executing cancels the download (CEF's contract).
    before_callback: Option<BeforeDownloadCallback>,
    /// Latest item callback; `cancel()` on it stops an
    /// in-progress download.
    item_callback: Option<DownloadItemCallback>,
    requested_sent: bool,
    buffered_updates: Vec<DownloadUpdate>,
    /// A terminal update is buffered: the entry is dropped
    /// once the request and its updates have been flushed.
    terminal_buffered: bool,
}

static DOWNLOADS: OnceLock<Mutex<HashMap<u64, DownloadEntry>>> = OnceLock::new();
static NEXT_DOWNLOAD_ID: AtomicU64 = AtomicU64::new(1);

fn downloads() -> &'static Mutex<HashMap<u64, DownloadEntry>> {
    DOWNLOADS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The engine id for CEF download `cef_id` on `browser`,
/// creating the entry on first sight. CEF ids are only
/// meaningful per browser session, so the pair is the key;
/// engine ids are never reused.
fn download_entry_id(browser: BrowserId, cef_id: u32) -> u64 {
    let mut entries = downloads().lock().unwrap();
    if let Some((id, _)) = entries
        .iter()
        .find(|(_, entry)| entry.browser == browser && entry.cef_id == cef_id)
    {
        return *id;
    }
    let id = NEXT_DOWNLOAD_ID.fetch_add(1, Ordering::Relaxed);
    entries.insert(
        id,
        DownloadEntry {
            browser,
            cef_id,
            before_callback: None,
            item_callback: None,
            requested_sent: false,
            buffered_updates: Vec::new(),
            terminal_buffered: false,
        },
    );
    id
}

/// Map a CEF download item's flags onto our state. Terminal
/// flags win over in-progress; a valid item that is none of
/// complete/cancelled/interrupted is still going.
/// A CEF-owned string as an owned Rust string.
fn userfree_string(value: CefStringUserfree) -> String {
    CefString::from(&value).to_string()
}

fn download_state(item: &DownloadItem) -> DownloadState {
    if item.is_complete() != 0 {
        DownloadState::Complete
    } else if item.is_canceled() != 0 {
        DownloadState::Cancelled
    } else if item.is_interrupted() != 0 {
        DownloadState::Interrupted
    } else {
        DownloadState::InProgress
    }
}

fn register_permission(
    tx: &EventTx,
    browser: BrowserId,
    origin: String,
    kinds: Vec<PermissionKind>,
    pending: PendingPermission,
) -> u64 {
    let request_id = NEXT_PERMISSION_ID.fetch_add(1, Ordering::Relaxed);
    pending_permissions()
        .lock()
        .unwrap()
        .insert(request_id, pending);
    send(
        tx,
        browser,
        EngineEventKind::PermissionRequested(PermissionRequest {
            request_id,
            origin,
            kinds,
        }),
    );
    request_id
}

/// Map `cef_media_access_permission_types_t` bits (getUserMedia
/// and screen capture) onto prompt kinds.
fn media_permission_kinds(requested: u32) -> Vec<PermissionKind> {
    let mut kinds = Vec::new();
    if requested & MediaAccessPermissionTypes::DEVICE_VIDEO_CAPTURE.get_raw() != 0 {
        kinds.push(PermissionKind::Camera);
    }
    if requested & MediaAccessPermissionTypes::DEVICE_AUDIO_CAPTURE.get_raw() != 0 {
        kinds.push(PermissionKind::Microphone);
    }
    if requested & MediaAccessPermissionTypes::DESKTOP_VIDEO_CAPTURE.get_raw() != 0 {
        kinds.push(PermissionKind::Other("your screen".to_owned()));
    }
    if requested & MediaAccessPermissionTypes::DESKTOP_AUDIO_CAPTURE.get_raw() != 0 {
        kinds.push(PermissionKind::Other("your system audio".to_owned()));
    }
    kinds
}

/// Map `cef_permission_request_types_t` bits onto prompt kinds.
/// Every set bit produces a kind: an unnamed permission is
/// still named in the prompt, never waved through.
fn prompt_permission_kinds(requested: u32) -> Vec<PermissionKind> {
    let named: [(PermissionRequestTypes, PermissionKind); 4] = [
        (
            PermissionRequestTypes::CAMERA_STREAM,
            PermissionKind::Camera,
        ),
        (
            PermissionRequestTypes::MIC_STREAM,
            PermissionKind::Microphone,
        ),
        (
            PermissionRequestTypes::GEOLOCATION,
            PermissionKind::Geolocation,
        ),
        (
            PermissionRequestTypes::NOTIFICATIONS,
            PermissionKind::Notifications,
        ),
    ];
    let mut kinds = Vec::new();
    let mut known = 0u32;
    for (bit, kind) in named {
        known |= bit.get_raw();
        if requested & bit.get_raw() != 0 {
            kinds.push(kind);
        }
    }
    let other_labels: [(PermissionRequestTypes, &str); 14] = [
        (PermissionRequestTypes::CLIPBOARD, "your clipboard"),
        (PermissionRequestTypes::LOCAL_FONTS, "your local fonts"),
        (PermissionRequestTypes::MIDI_SYSEX, "your MIDI devices"),
        (
            PermissionRequestTypes::MULTIPLE_DOWNLOADS,
            "multiple automatic downloads",
        ),
        (PermissionRequestTypes::POINTER_LOCK, "your pointer"),
        (PermissionRequestTypes::KEYBOARD_LOCK, "your keyboard"),
        (
            PermissionRequestTypes::FILE_SYSTEM_ACCESS,
            "files on this device",
        ),
        (PermissionRequestTypes::SENSORS, "your device sensors"),
        (PermissionRequestTypes::LOCAL_NETWORK, "your local network"),
        (
            PermissionRequestTypes::LOOPBACK_NETWORK,
            "services on this device",
        ),
        (PermissionRequestTypes::WINDOW_MANAGEMENT, "your windows"),
        (PermissionRequestTypes::STORAGE_ACCESS, "site storage"),
        (PermissionRequestTypes::IDLE_DETECTION, "your idle state"),
        (
            PermissionRequestTypes::CAMERA_PAN_TILT_ZOOM,
            "camera pan, tilt and zoom",
        ),
    ];
    for (bit, label) in other_labels {
        known |= bit.get_raw();
        if requested & bit.get_raw() != 0 {
            kinds.push(PermissionKind::Other(label.to_owned()));
        }
    }
    if requested & !known != 0 {
        kinds.push(PermissionKind::Other("a device permission".to_owned()));
    }
    kinds
}

fn send(tx: &EventTx, browser: BrowserId, kind: EngineEventKind) {
    let _ = tx.send(EngineEvent { browser, kind });
}

wrap_app! {
    struct EngineApp {
        ignore_certificate_errors: bool,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            if let Some(command_line) = command_line {
                // Windowless rendering still needs a platform; X11
                // matches the Linux-first target (XWayland later).
                command_line.append_switch_with_value(
                    Some(&CefString::from("ozone-platform")),
                    Some(&CefString::from("x11")),
                );
                command_line.append_switch(Some(&CefString::from(
                    "disable-dev-shm-usage",
                )));
                command_line.append_switch_with_value(
                    Some(&CefString::from("use-angle")),
                    Some(&CefString::from("swiftshader")),
                );
                if self.ignore_certificate_errors {
                    command_line.append_switch(Some(&CefString::from(
                        "ignore-certificate-errors",
                    )));
                }
            }
        }
    }
}

wrap_client! {
    struct EngineClient {
        id: BrowserId,
        tx: EventTx,
        shared: SharedState,
        hidden: bool,
    }

    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(EngineDisplayHandler::new(self.id, self.tx.clone()))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(EngineLifeSpanHandler::new(
                self.id,
                self.tx.clone(),
                self.hidden,
            ))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(EngineLoadHandler::new(self.id, self.tx.clone()))
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            Some(EngineRenderHandler::new(self.shared.clone()))
        }

        fn find_handler(&self) -> Option<FindHandler> {
            Some(EngineFindHandler::new(self.id, self.tx.clone()))
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(EnginePermissionHandler::new(self.id, self.tx.clone()))
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(EngineDownloadHandler::new(self.id, self.tx.clone()))
        }
    }
}

wrap_find_handler! {
    struct EngineFindHandler {
        id: BrowserId,
        tx: EventTx,
    }

    impl FindHandler {
        fn on_find_result(
            &self,
            _browser: Option<&mut Browser>,
            _identifier: i32,
            count: i32,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: i32,
            final_update: i32,
        ) {
            send(
                &self.tx,
                self.id,
                EngineEventKind::FindResult {
                    count,
                    active: active_match_ordinal,
                    final_update: final_update != 0,
                },
            );
        }
    }
}

wrap_permission_handler! {
    struct EnginePermissionHandler {
        id: BrowserId,
        tx: EventTx,
    }

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> i32 {
            // Returning 1 promises the callback will be executed
            // later, when the user answers the prompt. Without a
            // callback there is nothing to promise: return 0 and
            // CEF's default (deny, Alloy style) applies.
            let Some(callback) = callback else {
                return 0;
            };
            let origin = requesting_origin
                .map(CefString::to_string)
                .unwrap_or_default();
            register_permission(
                &self.tx,
                self.id,
                origin,
                media_permission_kinds(requested_permissions),
                PendingPermission::Media {
                    browser: self.id,
                    requested_permissions,
                    callback: callback.clone(),
                },
            );
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> i32 {
            let Some(callback) = callback else {
                return 0;
            };
            let origin = requesting_origin
                .map(CefString::to_string)
                .unwrap_or_default();
            register_permission(
                &self.tx,
                self.id,
                origin,
                prompt_permission_kinds(requested_permissions),
                PendingPermission::Prompt {
                    browser: self.id,
                    prompt_id,
                    callback: callback.clone(),
                },
            );
            1
        }

        fn on_dismiss_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            prompt_id: u64,
            _result: PermissionRequestResult,
        ) {
            // CEF resolved this prompt itself (or our own answer
            // landed). Drop the pending callback without
            // executing it again and tell the shell to hide the
            // prompt if it is still showing.
            let request_id = {
                let mut pending = pending_permissions().lock().unwrap();
                let found = pending.iter().find_map(|(request_id, entry)| match entry {
                    PendingPermission::Prompt {
                        browser,
                        prompt_id: known,
                        ..
                    } if *browser == self.id && *known == prompt_id => Some(*request_id),
                    _ => None,
                });
                if let Some(request_id) = found {
                    pending.remove(&request_id);
                }
                found
            };
            if let Some(request_id) = request_id {
                send(
                    &self.tx,
                    self.id,
                    EngineEventKind::PermissionDismissed { request_id },
                );
            }
        }
    }
}

wrap_download_handler! {
    struct EngineDownloadHandler {
        id: BrowserId,
        tx: EventTx,
    }

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> i32 {
            // Every download proceeds to on_before_download,
            // where the shell chooses the path. Returning 0
            // would cancel it outright.
            1
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> i32 {
            // Returning 1 promises the callback will be
            // executed (continue) or dropped (cancel) once the
            // shell answers. Without a callback there is
            // nothing to promise: return 0 and CEF's default
            // handling (cancel, Alloy style) applies.
            let (Some(item), Some(callback)) = (download_item, callback) else {
                return 0;
            };
            let download_id = download_entry_id(self.id, item.id());
            let suggested_name = suggested_name
                .map(CefString::to_string)
                .unwrap_or_else(|| userfree_string(item.suggested_file_name()));
            let request = DownloadRequest {
                download_id,
                url: userfree_string(item.url()),
                suggested_name,
                total_bytes: item.total_bytes(),
            };
            let (buffered, terminal) = {
                let mut entries = downloads().lock().unwrap();
                match entries.get_mut(&download_id) {
                    Some(entry) => {
                        entry.before_callback = Some(callback.clone());
                        entry.requested_sent = true;
                        (
                            std::mem::take(&mut entry.buffered_updates),
                            entry.terminal_buffered,
                        )
                    }
                    None => (Vec::new(), false),
                }
            };
            send(
                &self.tx,
                self.id,
                EngineEventKind::DownloadRequested(request),
            );
            for update in buffered {
                send(&self.tx, self.id, EngineEventKind::DownloadUpdated(update));
            }
            if terminal {
                downloads().lock().unwrap().remove(&download_id);
            }
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = download_item else {
                return;
            };
            let download_id = download_entry_id(self.id, item.id());
            let update = DownloadUpdate {
                download_id,
                url: userfree_string(item.url()),
                suggested_name: userfree_string(item.suggested_file_name()),
                full_path: userfree_string(item.full_path()),
                received_bytes: item.received_bytes(),
                total_bytes: item.total_bytes(),
                percent_complete: item.percent_complete(),
                state: download_state(item),
            };
            let terminal = update.state.is_terminal();
            let send_now = {
                let mut entries = downloads().lock().unwrap();
                match entries.get_mut(&download_id) {
                    Some(entry) => {
                        if let Some(callback) = callback {
                            entry.item_callback = Some(callback.clone());
                        }
                        if entry.requested_sent {
                            true
                        } else {
                            // Progress before the request: hold
                            // it until the shell knows the
                            // download exists.
                            entry.terminal_buffered |= terminal;
                            entry.buffered_updates.push(update.clone());
                            false
                        }
                    }
                    None => false,
                }
            };
            if send_now {
                send(
                    &self.tx,
                    self.id,
                    EngineEventKind::DownloadUpdated(update),
                );
                if terminal {
                    downloads().lock().unwrap().remove(&download_id);
                }
            }
        }
    }
}

wrap_render_handler! {
    struct EngineRenderHandler {
        shared: SharedState,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                let shared = self.shared.lock().unwrap();
                rect.x = 0;
                rect.y = 0;
                rect.width = shared.size.0.max(1);
                rect.height = shared.size.1.max(1);
            }
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: i32,
            height: i32,
        ) {
            // Only the main view; CEF popups are refused and
            // re-opened as tabs (see `on_before_popup`).
            if type_ != PaintElementType::VIEW || buffer.is_null() || width <= 0 || height <= 0 {
                return;
            }
            let len = (width as usize) * (height as usize) * 4;
            // SAFETY: CEF guarantees `buffer` holds width*height*4
            // BGRA bytes for the duration of this callback.
            let bytes = unsafe { std::slice::from_raw_parts(buffer, len) };
            let non_white = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] != 0xff || px[1] != 0xff || px[2] != 0xff)
                .count();
            let mut shared = self.shared.lock().unwrap();
            shared.frame = Some((width as usize, height as usize, bytes.to_vec()));
            shared.paint_count += 1;
            shared.non_white_pixels = non_white;
        }
    }
}

wrap_display_handler! {
    struct EngineDisplayHandler {
        id: BrowserId,
        tx: EventTx,
    }

    impl DisplayHandler {
        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = title.map(CefString::to_string).unwrap_or_default();
            send(&self.tx, self.id, EngineEventKind::TitleChanged(title));
        }

        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            // Subframe navigations are not the tab's address.
            if frame.map(|f| f.is_main()).unwrap_or(0) == 0 {
                return;
            }
            let url = url.map(CefString::to_string).unwrap_or_default();
            send(&self.tx, self.id, EngineEventKind::AddressChanged(url));
        }

        fn on_favicon_urlchange(
            &self,
            _browser: Option<&mut Browser>,
            icon_urls: Option<&mut CefStringList>,
        ) {
            let urls = icon_urls
                .map(|urls| urls.clone().into_iter().collect())
                .unwrap_or_default();
            send(
                &self.tx,
                self.id,
                EngineEventKind::FaviconUrlsChanged(urls),
            );
        }
    }
}

wrap_life_span_handler! {
    struct EngineLifeSpanHandler {
        id: BrowserId,
        tx: EventTx,
        hidden: bool,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser.as_ref() {
                browsers()
                    .lock()
                    .unwrap()
                    .insert(self.id, (*browser).clone());
                if let Some(host) = browser.host() {
                    // A background tab starts hidden and unfocused;
                    // it loads, but does not paint or take input.
                    host.was_hidden(i32::from(self.hidden));
                    host.set_focus(i32::from(!self.hidden));
                }
            }
            send(&self.tx, self.id, EngineEventKind::BrowserCreated);
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            // Release our strong handle; CEF is done with it.
            // This removal is what shutdown waits on.
            browsers().lock().unwrap().remove(&self.id);
            send(&self.tx, self.id, EngineEventKind::BrowserClosed);
        }

        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            // Refuse the CEF popup window; the shell opens the
            // URL in a new tab (background for Ctrl+click-style
            // dispositions). Returning 1 cancels popup creation.
            let url = target_url.map(CefString::to_string).unwrap_or_default();
            let background = target_disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB;
            send(
                &self.tx,
                self.id,
                EngineEventKind::PopupRequested { url, background },
            );
            1
        }
    }
}

wrap_load_handler! {
    struct EngineLoadHandler {
        id: BrowserId,
        tx: EventTx,
    }

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            _browser: Option<&mut Browser>,
            is_loading: i32,
            can_go_back: i32,
            can_go_forward: i32,
        ) {
            send(
                &self.tx,
                self.id,
                EngineEventKind::LoadingChanged {
                    loading: is_loading != 0,
                    can_go_back: can_go_back != 0,
                    can_go_forward: can_go_forward != 0,
                },
            );
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            http_status_code: i32,
        ) {
            if frame.map(|f| f.is_main()).unwrap_or(0) != 0 {
                send(
                    &self.tx,
                    self.id,
                    EngineEventKind::LoadEnded {
                        http_status: http_status_code,
                    },
                );
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            _error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            if frame.map(|f| f.is_main()).unwrap_or(0) != 0 {
                let code = sys::cef_errorcode_t::from(error_code) as i32;
                // -3 is ERR_ABORTED: a navigation the user or a
                // redirect replaced. Not an error worth surfacing.
                if code != -3 {
                    send(
                        &self.tx,
                        self.id,
                        EngineEventKind::LoadError {
                            code,
                            url: failed_url.map(CefString::to_string).unwrap_or_default(),
                        },
                    );
                }
            }
        }
    }
}

/// Per-browser shell-side state: the callback-shared frame slot
/// plus upload bookkeeping.
struct BrowserState {
    shared: SharedState,
    last_uploaded_paint: u64,
    /// Set when a tab becomes visible again: its stored frame
    /// must be handed out once more even if it has not repainted,
    /// or the shell would keep showing the previous tab's page.
    force_frame: bool,
}

/// The engine handle the shell owns. Create with
/// [`Engine::initialize`] after [`run_subprocess_if_needed`],
/// then [`Engine::create_browser`] per tab once the window
/// exists.
pub struct Engine {
    tx: EventTx,
    rx: mpsc::Receiver<EngineEvent>,
    states: HashMap<BrowserId, BrowserState>,
}

/// CEF subprocesses (renderer, GPU, …) re-exec this binary. Call
/// this first in `main`; if it returns `Some(code)`, exit with it —
/// this process is a subprocess, not the browser.
pub fn run_subprocess_if_needed() -> Option<i32> {
    // First CEF call in every process, before anything else.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = cef::args::Args::new();
    let main_args = args.as_main_args();
    let exit_code = execute_process(Some(main_args), None, std::ptr::null_mut());
    (exit_code >= 0).then_some(exit_code)
}

impl Engine {
    /// Initialize CEF (windowless, external message pump). The
    /// shell must call [`Engine::pump`] every frame.
    pub fn initialize(config: &EngineConfig) -> Result<Self, String> {
        let _ = std::fs::create_dir_all(&config.cache_dir);
        let mut settings = Settings {
            // The sandbox needs a setuid helper or user namespaces;
            // packaging decides this. Same stance as the spike —
            // flagged in the PR, not hidden.
            no_sandbox: 1,
            windowless_rendering_enabled: 1,
            external_message_pump: 1,
            root_cache_path: CefString::from(config.cache_dir.to_string_lossy().as_ref()),
            ..Default::default()
        };
        if let Some(resources) = &config.resources_dir {
            settings.resources_dir_path = CefString::from(resources.to_string_lossy().as_ref());
            settings.locales_dir_path =
                CefString::from(resources.join("locales").to_string_lossy().as_ref());
        }

        let args = cef::args::Args::new();
        let main_args = args.as_main_args();
        let mut app = EngineApp::new(config.ignore_certificate_errors);
        let initialized = initialize(
            Some(main_args),
            Some(&settings),
            Some(&mut app),
            std::ptr::null_mut(),
        );
        if initialized != 1 {
            return Err("CEF initialize failed".to_owned());
        }

        let (tx, rx) = mpsc::channel();
        Ok(Self {
            tx,
            rx,
            states: HashMap::new(),
        })
    }

    /// Create a windowless browser for tab `id` at `url`, sized
    /// `size` physical pixels, parented to the shell window
    /// `parent` (an X11 window id; 0 if unknown). `hidden` tabs
    /// load in the background without painting or taking focus.
    /// Creating an id that already exists is a no-op. Returns
    /// false when CEF refused to create the browser; the tab's
    /// state is cleared in that case, so the caller can retry
    /// (throttled — a persistent failure must not spin) instead
    /// of the tab staying permanently browser-less.
    pub fn create_browser(
        &mut self,
        id: BrowserId,
        parent: u64,
        size: (i32, i32),
        url: &str,
        hidden: bool,
    ) -> bool {
        if self.states.contains_key(&id) {
            return true;
        }
        let shared = Arc::new(Mutex::new(Shared {
            size,
            ..Shared::default()
        }));
        self.states.insert(
            id,
            BrowserState {
                shared: shared.clone(),
                last_uploaded_paint: 0,
                force_frame: false,
            },
        );
        let window_info = WindowInfo::default().set_as_windowless(parent as _);
        let mut client = EngineClient::new(id, self.tx.clone(), shared, hidden);
        let url = CefString::from(url);
        let settings = BrowserSettings {
            windowless_frame_rate: 30,
            // Opaque white background so paint buffers are not
            // transparent where the page does not paint.
            background_color: 0xffff_ffff,
            ..Default::default()
        };
        match browser_host_create_browser_sync(
            Some(&window_info),
            Some(&mut client),
            Some(&url),
            Some(&settings),
            None,
            None,
        ) {
            Some(browser) => {
                browsers().lock().unwrap().insert(id, browser);
                true
            }
            None => {
                eprintln!("[ft-engine] CEF refused to create browser {}", id.0);
                self.states.remove(&id);
                false
            }
        }
    }

    pub fn has_browser(&self, id: BrowserId) -> bool {
        self.states.contains_key(&id)
    }

    /// Close tab `id`'s browser. The shell-side state goes now;
    /// the CEF handle is released by `on_before_close`. Closing
    /// an unknown id is a no-op.
    pub fn close_browser(&mut self, id: BrowserId) {
        self.states.remove(&id);
        // A closing tab's permission prompts are dismissed,
        // granting nothing, rather than leaking callbacks.
        let orphaned: Vec<PendingPermission> = {
            let mut pending = pending_permissions().lock().unwrap();
            let ids: Vec<u64> = pending
                .iter()
                .filter(|(_, entry)| entry.browser() == id)
                .map(|(request_id, _)| *request_id)
                .collect();
            ids.into_iter()
                .filter_map(|request_id| pending.remove(&request_id))
                .collect()
        };
        for entry in orphaned {
            entry.resolve(PermissionDecision::Dismiss);
        }
        with_host(id, |host| host.close_browser(1));
    }

    /// Answer a pending permission request. Returns false when
    /// the request is unknown (already answered or dismissed);
    /// the first answer wins and the CEF callback runs once.
    pub fn respond_permission(&self, request_id: u64, decision: PermissionDecision) -> bool {
        let pending = pending_permissions().lock().unwrap().remove(&request_id);
        match pending {
            Some(entry) => {
                entry.resolve(decision);
                true
            }
            None => false,
        }
    }

    /// Start a requested download, writing to `path` (the
    /// shell chose it: download directory + sanitized,
    /// collision-free name). No save dialog. Returns false
    /// when the download is unknown or already answered.
    pub fn continue_download(&self, download_id: u64, path: &std::path::Path) -> bool {
        let callback = downloads()
            .lock()
            .unwrap()
            .get_mut(&download_id)
            .and_then(|entry| entry.before_callback.take());
        match callback {
            Some(callback) => {
                callback.cont(Some(&CefString::from(path.to_string_lossy().as_ref())), 0);
                true
            }
            None => false,
        }
    }

    /// Cancel a download: a not-yet-started one by dropping
    /// its before-download callback unexecuted (CEF's cancel
    /// contract), an in-progress one through its item
    /// callback. The cancelled state still arrives as a
    /// [`EngineEventKind::DownloadUpdated`]. Returns false
    /// when the download is unknown or already finished.
    pub fn cancel_download(&self, download_id: u64) -> bool {
        let (before, item) = {
            let mut entries = downloads().lock().unwrap();
            match entries.get_mut(&download_id) {
                Some(entry) => (entry.before_callback.take(), entry.item_callback.clone()),
                None => return false,
            }
        };
        if before.is_some() {
            // Dropping `before` here cancels the download.
            drop(before);
            true
        } else if let Some(item) = item {
            item.cancel();
            true
        } else {
            false
        }
    }

    /// Find `text` in the page (Ctrl+F). `find_next` false
    /// starts a new search; true moves to the next/previous
    /// match. Results arrive as [`EngineEventKind::FindResult`].
    pub fn find(&self, id: BrowserId, text: &str, forward: bool, find_next: bool) {
        let text = CefString::from(text);
        with_host(id, |host| {
            host.find(
                Some(&text),
                i32::from(forward),
                0, // case-insensitive, like other browsers' default
                i32::from(find_next),
            )
        });
    }

    /// Stop finding and clear the match highlight.
    pub fn stop_finding(&self, id: BrowserId) {
        with_host(id, |host| host.stop_finding(1));
    }

    /// Make tab `id` the visible one: unhide it, focus it, ask
    /// for a repaint, and hand its stored frame out again on the
    /// next [`Engine::take_frame`] even before that repaint.
    pub fn show_browser(&mut self, id: BrowserId) {
        if let Some(state) = self.states.get_mut(&id) {
            state.force_frame = true;
        }
        with_host(id, |host| {
            host.was_hidden(0);
            host.set_focus(1);
            host.invalidate(PaintElementType::VIEW);
        });
    }

    /// Hide tab `id` (another tab is being viewed): it stops
    /// painting and gives up keyboard focus, but keeps its page,
    /// history and loading state.
    pub fn hide_browser(&self, id: BrowserId) {
        with_host(id, |host| {
            host.set_focus(0);
            host.was_hidden(1);
        });
    }

    /// Run pending CEF work on the shell thread. Call every frame.
    pub fn pump(&self) {
        do_message_loop_work();
    }

    /// Drain pending callback events.
    pub fn poll_events(&self) -> Vec<EngineEvent> {
        self.rx.try_iter().collect()
    }

    /// The newest painted frame of tab `id`, if one arrived since
    /// the last call (or the tab was just shown again). Converts
    /// BGRA (CEF) to RGBA (egui) here so the shell never touches
    /// CEF pixel formats.
    pub fn take_frame(&mut self, id: BrowserId) -> Option<PaintedFrame> {
        let state = self.states.get_mut(&id)?;
        let (width, height, bgra, paint_count, non_white_pixels) = {
            let shared = state.shared.lock().unwrap();
            if shared.paint_count == state.last_uploaded_paint && !state.force_frame {
                return None;
            }
            match &shared.frame {
                Some((w, h, bytes)) => (
                    *w,
                    *h,
                    bytes.clone(),
                    shared.paint_count,
                    shared.non_white_pixels,
                ),
                None => return None,
            }
        };
        let mut rgba = bgra;
        for px in rgba.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            px[3] = 0xff;
        }
        state.last_uploaded_paint = paint_count;
        state.force_frame = false;
        Some(PaintedFrame {
            width,
            height,
            rgba,
            paint_count,
            non_white_pixels,
        })
    }

    /// Tell every browser the page area changed size (physical
    /// pixels). Hidden tabs record the size and repaint at it
    /// when shown.
    pub fn resize_all(&self, size: (i32, i32)) {
        for (id, state) in &self.states {
            state.shared.lock().unwrap().size = size;
            with_host(*id, |host| host.was_resized());
        }
    }

    pub fn navigate(&self, id: BrowserId, url: &str) {
        let url = CefString::from(url);
        if let Some(frame) = browser(id).and_then(|browser| browser.main_frame()) {
            frame.load_url(Some(&url));
        }
    }

    pub fn go_back(&self, id: BrowserId) {
        if let Some(browser) = browser(id) {
            browser.go_back();
        }
    }

    pub fn go_forward(&self, id: BrowserId) {
        if let Some(browser) = browser(id) {
            browser.go_forward();
        }
    }

    pub fn reload(&self, id: BrowserId) {
        if let Some(browser) = browser(id) {
            browser.reload();
        }
    }

    pub fn stop_load(&self, id: BrowserId) {
        if let Some(browser) = browser(id) {
            browser.stop_load();
        }
    }

    pub fn set_focus(&self, id: BrowserId, focused: bool) {
        with_host(id, |host| host.set_focus(i32::from(focused)));
    }

    // -- Input forwarding, to the tab being viewed. Coordinates
    // are physical pixels relative to the page area's top-left.

    pub fn mouse_move(&self, id: BrowserId, x: i32, y: i32, modifiers: Modifiers) {
        let event = MouseEvent {
            x,
            y,
            modifiers: modifiers.to_cef_flags(),
        };
        with_host(id, |host| host.send_mouse_move_event(Some(&event), 0));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn mouse_click(
        &self,
        id: BrowserId,
        x: i32,
        y: i32,
        button: MouseButton,
        mouse_up: bool,
        click_count: i32,
        modifiers: Modifiers,
    ) {
        // A press must carry its own button flag even if the
        // shell's button state already moved on (fast click).
        let mut modifiers = modifiers;
        if !mouse_up {
            match button {
                MouseButton::Left => modifiers.left_button = true,
                MouseButton::Middle => modifiers.middle_button = true,
                MouseButton::Right => modifiers.right_button = true,
            }
        }
        let event = MouseEvent {
            x,
            y,
            modifiers: modifiers.to_cef_flags(),
        };
        let button = match button {
            MouseButton::Left => MouseButtonType::LEFT,
            MouseButton::Middle => MouseButtonType::MIDDLE,
            MouseButton::Right => MouseButtonType::RIGHT,
        };
        with_host(id, |host| {
            host.send_mouse_click_event(Some(&event), button, i32::from(mouse_up), click_count)
        });
    }

    pub fn mouse_wheel(
        &self,
        id: BrowserId,
        x: i32,
        y: i32,
        delta_x: i32,
        delta_y: i32,
        modifiers: Modifiers,
    ) {
        let event = MouseEvent {
            x,
            y,
            modifiers: modifiers.to_cef_flags(),
        };
        with_host(id, |host| {
            host.send_mouse_wheel_event(Some(&event), delta_x, delta_y)
        });
    }

    /// A typed character (from text input, IME composed text, …).
    pub fn key_char(&self, id: BrowserId, ch: char, modifiers: Modifiers) {
        let mut event = KeyEvent {
            size: std::mem::size_of::<KeyEvent>(),
            type_: KeyEventType::CHAR,
            modifiers: modifiers.to_cef_flags(),
            windows_key_code: ch as i32,
            native_key_code: 0,
            is_system_key: 0,
            character: ch as u16,
            unmodified_character: ch as u16,
            focus_on_editable_field: 0,
        };
        with_host(id, |host| {
            host.send_key_event(Some(&event));
            event.type_ = KeyEventType::KEYUP;
            host.send_key_event(Some(&event));
        });
    }

    /// A non-character key (arrows, Backspace, Enter, shortcuts).
    /// `windows_key_code` is the VK_* code Chromium expects; the
    /// shell maps its key type to VK codes.
    pub fn key_raw(
        &self,
        id: BrowserId,
        windows_key_code: i32,
        pressed: bool,
        modifiers: Modifiers,
    ) {
        let event = KeyEvent {
            size: std::mem::size_of::<KeyEvent>(),
            type_: if pressed {
                KeyEventType::RAWKEYDOWN
            } else {
                KeyEventType::KEYUP
            },
            modifiers: modifiers.to_cef_flags(),
            windows_key_code,
            native_key_code: 0,
            is_system_key: 0,
            character: 0,
            unmodified_character: 0,
            focus_on_editable_field: 0,
        };
        with_host(id, |host| host.send_key_event(Some(&event)));
    }
}

/// Shut CEF down. Call after the window closes.
///
/// CEF requires every browser to be closed before shutdown, so
/// this asks each remaining browser to close (forced — the
/// window is already gone), pumps the message loop until
/// `on_before_close` has removed every browser, and only then
/// shuts CEF down. There is no timeout fallback: shutting CEF
/// down with a live browser is exactly the crash this ordering
/// exists to prevent.
pub fn shutdown() {
    let remaining: Vec<(BrowserId, Browser)> = browsers()
        .lock()
        .unwrap()
        .iter()
        .map(|(id, browser)| (*id, browser.clone()))
        .collect();
    for (id, browser) in remaining {
        match browser.host() {
            Some(host) => {
                eprintln!("[ft-engine] closing browser {}", id.0);
                host.close_browser(1);
            }
            None => {
                // No host means there is nothing to ask to close
                // and on_before_close will never fire; waiting
                // would hang exit forever. Release the handle and
                // proceed — this state should not occur for a
                // created browser.
                eprintln!("[ft-engine] browser {} has no host at shutdown", id.0);
                browsers().lock().unwrap().remove(&id);
            }
        }
    }
    while !browsers().lock().unwrap().is_empty() {
        do_message_loop_work();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    eprintln!("[ft-engine] all browsers closed, shutting CEF down");
    shutdown_cef();
    eprintln!("[ft-engine] CEF shut down");
}

fn shutdown_cef() {
    // `cef::shutdown`, renamed at the import site would shadow this
    // module's own `shutdown`; call it fully qualified.
    cef::shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_kinds_map_camera_and_microphone() {
        let requested = MediaAccessPermissionTypes::DEVICE_VIDEO_CAPTURE.get_raw()
            | MediaAccessPermissionTypes::DEVICE_AUDIO_CAPTURE.get_raw();
        assert_eq!(
            media_permission_kinds(requested),
            vec![PermissionKind::Camera, PermissionKind::Microphone]
        );
        assert!(media_permission_kinds(0).is_empty());
    }

    #[test]
    fn prompt_kinds_cover_named_and_unknown_bits() {
        let requested = PermissionRequestTypes::GEOLOCATION.get_raw()
            | PermissionRequestTypes::NOTIFICATIONS.get_raw();
        assert_eq!(
            prompt_permission_kinds(requested),
            vec![PermissionKind::Geolocation, PermissionKind::Notifications]
        );
        // An unnamed bit still prompts, as a generic permission.
        let kinds = prompt_permission_kinds(PermissionRequestTypes::AR_SESSION.get_raw());
        assert_eq!(
            kinds,
            vec![PermissionKind::Other("a device permission".to_owned())]
        );
        assert!(prompt_permission_kinds(0).is_empty());
    }
}
