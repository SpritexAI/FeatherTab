//! FeatherTab engine: CEF off-screen rendering behind a small,
//! CEF-free API.
//!
//! The spike (see `SPIKE.md`) settled the embedding question: a
//! native X11 child window never paints, so CEF runs windowless
//! and `RenderHandler::on_paint` hands us a BGRA buffer that the
//! shell uploads as an egui texture. This crate is that mechanism
//! with a real boundary around it:
//!
//! - **No CEF type appears in the public API.** Callers see
//!   [`Engine`], [`EngineEvent`], [`PaintedFrame`] and plain input types.
//! - All `unsafe` and all CEF callbacks live here.
//! - One browser for now (the core shell has one tab). The event
//!   channel and frame slot are per-engine, so a browser-per-tab
//!   split later stays inside this crate.
//!
//! Known costs carried over from the spike: every paint copies the
//! full frame (CEF buffer → owned `Vec`, then BGRA→RGBA on
//! [`Engine::take_frame`]) and dirty rects are ignored. Frame rate
//! is capped at 30 fps. Sleeping tabs will not paint at all, which
//! is where the RAM promise comes from; dirty-rect uploads are a
//! later optimization, measured before it is claimed.

use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, OnceLock};

use cef::*;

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

/// Events from CEF callbacks, drained by the shell each frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    BrowserCreated,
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
    /// A popup was refused (single-tab shell). The URL is reported
    /// so the shell can surface it instead of dropping it silently.
    PopupBlocked {
        url: String,
    },
}

/// One painted frame, RGBA, ready for texture upload.
#[derive(Debug, Clone)]
pub struct PaintedFrame {
    pub width: usize,
    pub height: usize,
    /// `width * height * 4` bytes, RGBA, opaque.
    pub rgba: Vec<u8>,
    /// Monotonic paint counter; lets the shell skip re-uploads.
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

/// State shared between CEF callbacks and the shell thread.
#[derive(Default)]
struct Shared {
    /// Current view size in physical pixels, read by `view_rect`.
    size: (i32, i32),
    /// Latest painted frame: (width, height, BGRA bytes).
    frame: Option<(usize, usize, Vec<u8>)>,
    paint_count: u64,
    non_white_pixels: usize,
    /// Set by `on_before_close`; shutdown waits for it.
    browser_closed: bool,
}

type SharedState = Arc<Mutex<Shared>>;
type EventTx = mpsc::Sender<EngineEvent>;

/// The single browser, kept alive for the window's lifetime.
/// CEF callbacks and shell calls meet here.
static BROWSER: OnceLock<Mutex<Option<Browser>>> = OnceLock::new();

/// Set by `on_before_close`, waited on by [`shutdown`].
static BROWSER_CLOSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn browser_slot() -> &'static Mutex<Option<Browser>> {
    BROWSER.get_or_init(|| Mutex::new(None))
}

fn with_browser<R>(f: impl FnOnce(&Browser) -> R) -> Option<R> {
    let guard = browser_slot().lock().unwrap();
    guard.as_ref().map(f)
}

fn with_host(f: impl FnOnce(&BrowserHost)) {
    let _ = with_browser(|browser| {
        if let Some(host) = browser.host() {
            f(&host);
        }
    });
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
        tx: EventTx,
        shared: SharedState,
    }

    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(EngineDisplayHandler::new(self.tx.clone()))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(EngineLifeSpanHandler::new(
                self.tx.clone(),
                self.shared.clone(),
            ))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(EngineLoadHandler::new(self.tx.clone()))
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            Some(EngineRenderHandler::new(self.shared.clone()))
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
            // Only the main view; popups are refused for now.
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
        tx: EventTx,
    }

    impl DisplayHandler {
        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = title.map(CefString::to_string).unwrap_or_default();
            let _ = self.tx.send(EngineEvent::TitleChanged(title));
        }

        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            let url = url.map(CefString::to_string).unwrap_or_default();
            let _ = self.tx.send(EngineEvent::AddressChanged(url));
        }

        fn on_favicon_urlchange(
            &self,
            _browser: Option<&mut Browser>,
            icon_urls: Option<&mut CefStringList>,
        ) {
            let urls = icon_urls
                .map(|urls| urls.clone().into_iter().collect())
                .unwrap_or_default();
            let _ = self.tx.send(EngineEvent::FaviconUrlsChanged(urls));
        }
    }
}

wrap_life_span_handler! {
    struct EngineLifeSpanHandler {
        tx: EventTx,
        shared: SharedState,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser.as_ref() {
                *browser_slot().lock().unwrap() = Some((*browser).clone());
                if let Some(host) = browser.host() {
                    host.was_hidden(0);
                    host.set_focus(1);
                }
            }
            let _ = self.tx.send(EngineEvent::BrowserCreated);
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            self.shared.lock().unwrap().browser_closed = true;
            BROWSER_CLOSED.store(true, std::sync::atomic::Ordering::SeqCst);
            // Release our strong handle; CEF is done with it.
            *browser_slot().lock().unwrap() = None;
        }

        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            // Single-tab shell: refuse the popup, report the URL.
            let url = target_url.map(CefString::to_string).unwrap_or_default();
            let _ = self.tx.send(EngineEvent::PopupBlocked { url });
            1
        }
    }
}

wrap_load_handler! {
    struct EngineLoadHandler {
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
            let _ = self.tx.send(EngineEvent::LoadingChanged {
                loading: is_loading != 0,
                can_go_back: can_go_back != 0,
                can_go_forward: can_go_forward != 0,
            });
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            http_status_code: i32,
        ) {
            if frame.map(|f| f.is_main()).unwrap_or(0) != 0 {
                let _ = self.tx.send(EngineEvent::LoadEnded {
                    http_status: http_status_code,
                });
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
                    let _ = self.tx.send(EngineEvent::LoadError {
                        code,
                        url: failed_url.map(CefString::to_string).unwrap_or_default(),
                    });
                }
            }
        }
    }
}

/// The engine handle the shell owns. Create with [`Engine::initialize`]
/// after [`run_subprocess_if_needed`], then [`Engine::create_browser`]
/// once the window exists.
pub struct Engine {
    tx: EventTx,
    rx: mpsc::Receiver<EngineEvent>,
    shared: SharedState,
    browser_started: bool,
    last_uploaded_paint: u64,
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
            shared: Arc::new(Mutex::new(Shared::default())),
            browser_started: false,
            last_uploaded_paint: 0,
        })
    }

    /// Create the (single) windowless browser at `url`, sized
    /// `size` physical pixels, parented to the shell window `parent`
    /// (an X11 window id; 0 if unknown).
    pub fn create_browser(&mut self, parent: u64, size: (i32, i32), url: &str) {
        if self.browser_started {
            return;
        }
        self.browser_started = true;
        self.shared.lock().unwrap().size = size;
        let window_info = WindowInfo::default().set_as_windowless(parent as _);
        let mut client = EngineClient::new(self.tx.clone(), self.shared.clone());
        let url = CefString::from(url);
        let settings = BrowserSettings {
            windowless_frame_rate: 30,
            // Opaque white background so paint buffers are not
            // transparent where the page does not paint.
            background_color: 0xffff_ffff,
            ..Default::default()
        };
        let browser = browser_host_create_browser_sync(
            Some(&window_info),
            Some(&mut client),
            Some(&url),
            Some(&settings),
            None,
            None,
        );
        if let Some(browser) = browser {
            *browser_slot().lock().unwrap() = Some(browser);
        }
    }

    pub fn browser_started(&self) -> bool {
        self.browser_started
    }

    /// Run pending CEF work on the shell thread. Call every frame.
    pub fn pump(&self) {
        do_message_loop_work();
    }

    /// Drain pending callback events.
    pub fn poll_events(&self) -> Vec<EngineEvent> {
        self.rx.try_iter().collect()
    }

    /// The newest painted frame, if one arrived since the last call.
    /// Converts BGRA (CEF) to RGBA (egui) here so the shell never
    /// touches CEF pixel formats.
    pub fn take_frame(&mut self) -> Option<PaintedFrame> {
        let (width, height, bgra, paint_count, non_white_pixels) = {
            let shared = self.shared.lock().unwrap();
            if shared.paint_count == self.last_uploaded_paint {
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
        self.last_uploaded_paint = paint_count;
        Some(PaintedFrame {
            width,
            height,
            rgba,
            paint_count,
            non_white_pixels,
        })
    }

    /// Tell CEF the page area changed size (physical pixels).
    pub fn resize(&self, size: (i32, i32)) {
        self.shared.lock().unwrap().size = size;
        with_host(|host| host.was_resized());
    }

    pub fn navigate(&self, url: &str) {
        let url = CefString::from(url);
        let _ = with_browser(|browser| {
            if let Some(frame) = browser.main_frame() {
                frame.load_url(Some(&url));
            }
        });
    }

    pub fn go_back(&self) {
        let _ = with_browser(|browser| browser.go_back());
    }

    pub fn go_forward(&self) {
        let _ = with_browser(|browser| browser.go_forward());
    }

    pub fn reload(&self) {
        let _ = with_browser(|browser| browser.reload());
    }

    pub fn stop_load(&self) {
        let _ = with_browser(|browser| browser.stop_load());
    }

    pub fn set_focus(&self, focused: bool) {
        with_host(|host| host.set_focus(i32::from(focused)));
    }

    // -- Input forwarding. Coordinates are physical pixels relative
    // to the page area's top-left corner.

    pub fn mouse_move(&self, x: i32, y: i32, modifiers: Modifiers) {
        let event = MouseEvent {
            x,
            y,
            modifiers: modifiers.to_cef_flags(),
        };
        with_host(|host| host.send_mouse_move_event(Some(&event), 0));
    }

    pub fn mouse_click(
        &self,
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
        with_host(|host| {
            host.send_mouse_click_event(Some(&event), button, i32::from(mouse_up), click_count)
        });
    }

    pub fn mouse_wheel(&self, x: i32, y: i32, delta_x: i32, delta_y: i32, modifiers: Modifiers) {
        let event = MouseEvent {
            x,
            y,
            modifiers: modifiers.to_cef_flags(),
        };
        with_host(|host| host.send_mouse_wheel_event(Some(&event), delta_x, delta_y));
    }

    /// A typed character (from text input, IME composed text, …).
    pub fn key_char(&self, ch: char, modifiers: Modifiers) {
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
        with_host(|host| {
            host.send_key_event(Some(&event));
            event.type_ = KeyEventType::KEYUP;
            host.send_key_event(Some(&event));
        });
    }

    /// A non-character key (arrows, Backspace, Enter, shortcuts).
    /// `windows_key_code` is the VK_* code Chromium expects; the
    /// shell maps its key type to VK codes.
    pub fn key_raw(&self, windows_key_code: i32, pressed: bool, modifiers: Modifiers) {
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
        with_host(|host| host.send_key_event(Some(&event)));
    }
}

/// Shut CEF down. Call after the window closes.
///
/// CEF requires every browser to be closed before shutdown, so
/// this asks the browser to close (forced — the window is already
/// gone), pumps the message loop until `on_before_close` reports
/// the browser closed, and only then shuts CEF down. There is no
/// timeout fallback: shutting CEF down with a live browser is
/// exactly the crash this ordering exists to prevent.
pub fn shutdown() {
    let browser = browser_slot().lock().unwrap().clone();
    if let Some(browser) = browser {
        match browser.host() {
            Some(host) => {
                eprintln!("[ft-engine] closing browser");
                host.close_browser(1);
                while !BROWSER_CLOSED.load(std::sync::atomic::Ordering::SeqCst) {
                    do_message_loop_work();
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            None => {
                // No host means there is nothing to ask to close
                // and on_before_close will never fire; waiting
                // would hang exit forever. Release the handle and
                // proceed — this state should not occur for a
                // created browser.
                eprintln!("[ft-engine] browser has no host at shutdown");
            }
        }
    }
    *browser_slot().lock().unwrap() = None;
    eprintln!("[ft-engine] browser closed, shutting CEF down");
    shutdown_cef();
    eprintln!("[ft-engine] CEF shut down");
}

fn shutdown_cef() {
    // `cef::shutdown`, renamed at the import site would shadow this
    // module's own `shutdown`; call it fully qualified.
    cef::shutdown();
}
