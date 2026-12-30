//! FeatherTab feasibility spike (step 1 in REQUIREMENT.md).
//!
//! Question: can an egui window host a real CEF page as a native X11
//! child window below an egui toolbar?
//!
//! Approach: eframe/winit owns the top-level X11 window and the main
//! loop. CEF runs with `multi_threaded_message_loop` on its own UI
//! thread and creates an Alloy-style browser parented to the winit
//! window's XID, positioned under the toolbar. Resizes are applied
//! with XMoveResizeWindow on the CEF child window.
//!
//! Spike-only shortcuts (do not ship): sandbox disabled, no popup /
//! focus / fullscreen handling, single hardcoded start URL.

use std::ffi::{c_int, c_ulong, c_void, CString};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

use cef::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

const TOOLBAR_HEIGHT: f32 = 52.0;
const START_URL: &str = "https://example.com/";

/// The browser must be kept alive for the lifetime of the window;
/// dropping the last reference lets CEF tear the child window down.
static BROWSER: OnceLock<Mutex<Option<Browser>>> = OnceLock::new();

/// Events sent from CEF threads to the egui thread.
enum SpikeEvent {
    BrowserCreated { child_xid: u64 },
    TitleChanged(String),
    AddressChanged(String),
    LoadEnded { status: i32 },
    LoadError { code: i32, url: String },
}

type EventTx = mpsc::Sender<SpikeEvent>;

wrap_app! {
    struct SpikeApp;

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            // Native child embedding on Linux is X11-only; force
            // Chromium onto X11 (XWayland on Wayland sessions).
            if let Some(command_line) = command_line {
                command_line.append_switch_with_value(
                    Some(&CefString::from("ozone-platform")),
                    Some(&CefString::from("x11")),
                );
                // Test environments behind a TLS-intercepting proxy
                // can opt in; never set this for real browsing.
                for switch in ["disable-dev-shm-usage"] {
                    command_line.append_switch(Some(&CefString::from(switch)));
                }
                command_line.append_switch_with_value(
                    Some(&CefString::from("use-angle")),
                    Some(&CefString::from("swiftshader")),
                );
                if std::env::var("SPIKE_IGNORE_CERT_ERRORS").as_deref() == Ok("1") {
                    command_line.append_switch(Some(&CefString::from(
                        "ignore-certificate-errors",
                    )));
                }
            }
        }
    }
}

wrap_client! {
    struct SpikeClient {
        tx: EventTx,
    }

    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(SpikeDisplayHandler::new(self.tx.clone()))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(SpikeLifeSpanHandler::new(self.tx.clone()))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(SpikeLoadHandler::new(self.tx.clone()))
        }
    }
}

wrap_display_handler! {
    struct SpikeDisplayHandler {
        tx: EventTx,
    }

    impl DisplayHandler {
        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = title.map(CefString::to_string).unwrap_or_default();
            let _ = self.tx.send(SpikeEvent::TitleChanged(title));
        }

        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            let url = url.map(CefString::to_string).unwrap_or_default();
            let _ = self.tx.send(SpikeEvent::AddressChanged(url));
        }
    }
}

wrap_life_span_handler! {
    struct SpikeLifeSpanHandler {
        tx: EventTx,
    }

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser.as_ref() {
                let slot = BROWSER.get_or_init(|| Mutex::new(None));
                *slot.lock().unwrap() = Some((*browser).clone());
            }
            let child_xid = browser
                .and_then(|b| b.host())
                .map(|host| {
                    host.was_hidden(0);
                    host.set_focus(1);
                    host.window_handle()
                })
                .unwrap_or(0);
            eprintln!("[spike] browser created, child XID = {child_xid:#x}");
            let _ = self.tx.send(SpikeEvent::BrowserCreated { child_xid });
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
            // Spike: block popups instead of creating detached windows.
            let url = target_url.map(CefString::to_string).unwrap_or_default();
            eprintln!("[spike] popup blocked: {url}");
            1
        }
    }
}

wrap_load_handler! {
    struct SpikeLoadHandler {
        tx: EventTx,
    }

    impl LoadHandler {
        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            http_status_code: i32,
        ) {
            if frame.map(|f| f.is_main()).unwrap_or(0) != 0 {
                eprintln!("[spike] main frame load ended, HTTP {http_status_code}");
                let _ = self.tx.send(SpikeEvent::LoadEnded {
                    status: http_status_code,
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
                let url = failed_url.map(CefString::to_string).unwrap_or_default();
                eprintln!("[spike] main frame load error {code}: {url}");
                let _ = self.tx.send(SpikeEvent::LoadError { code, url });
            }
        }
    }
}

// Minimal Xlib FFI for moving/resizing the CEF child window. The
// real ft-engine crate will decide on a proper X11 binding; the
// spike only needs these three calls.
#[link(name = "X11")]
extern "C" {
    fn XOpenDisplay(name: *const i8) -> *mut c_void;
    fn XMoveResizeWindow(
        display: *mut c_void,
        window: c_ulong,
        x: c_int,
        y: c_int,
        width: u32,
        height: u32,
    ) -> c_int;
    fn XFlush(display: *mut c_void) -> c_int;
    fn XCreateSimpleWindow(
        display: *mut c_void,
        parent: c_ulong,
        x: c_int,
        y: c_int,
        width: u32,
        height: u32,
        border_width: u32,
        border: c_ulong,
        background: c_ulong,
    ) -> c_ulong;
    fn XMapWindow(display: *mut c_void, window: c_ulong) -> c_int;
    fn XSync(display: *mut c_void, discard: c_int) -> c_int;
}

struct X11Connection(*mut c_void);

// The display connection is only used from the egui thread.
unsafe impl Send for X11Connection {}

impl X11Connection {
    fn open() -> Option<Self> {
        let display = unsafe { XOpenDisplay(std::ptr::null()) };
        if display.is_null() {
            None
        } else {
            Some(Self(display))
        }
    }

    /// Create a plain mapped child window to host the CEF browser.
    /// CEF's own child window did not survive being parented
    /// directly to the winit/GL window in this environment, so the
    /// browser gets a neutral X11 container instead.
    fn create_container(&self, parent: u64, bounds: &Rect) -> u64 {
        unsafe {
            let window = XCreateSimpleWindow(
                self.0,
                parent as c_ulong,
                bounds.x,
                bounds.y,
                bounds.width.max(1) as u32,
                bounds.height.max(1) as u32,
                0,
                0,
                0x00ff_ffff,
            );
            XMapWindow(self.0, window);
            XSync(self.0, 0);
            window as u64
        }
    }

    fn move_resize(&self, window: u64, x: i32, y: i32, width: u32, height: u32) {
        unsafe {
            XMoveResizeWindow(self.0, window as c_ulong, x, y, width, height);
            XFlush(self.0);
        }
    }
}

struct SpikeUi {
    tx: EventTx,
    rx: mpsc::Receiver<SpikeEvent>,
    parent_xid: Option<u64>,
    child_xid: Option<u64>,
    container_xid: Option<u64>,
    browser_started: bool,
    last_bounds: Option<(i32, i32, u32, u32)>,
    x11: Option<X11Connection>,
    title: String,
    address: String,
    status: String,
    marker_written: bool,
    frames: u32,
}

impl SpikeUi {
    fn new(cc: &eframe::CreationContext<'_>, tx: EventTx, rx: mpsc::Receiver<SpikeEvent>) -> Self {
        let parent_xid = cc.winit_window().and_then(|window| {
            let handle = window.window_handle().ok()?;
            match handle.as_raw() {
                RawWindowHandle::Xlib(h) => Some(h.window as u64),
                RawWindowHandle::Xcb(h) => Some(h.window.get() as u64),
                _ => None,
            }
        });
        eprintln!("[spike] parent XID = {parent_xid:?}");
        Self {
            tx,
            rx,
            parent_xid,
            child_xid: None,
            container_xid: None,
            browser_started: false,
            last_bounds: None,
            x11: X11Connection::open(),
            title: String::new(),
            address: START_URL.to_owned(),
            status: "starting CEF…".to_owned(),
            marker_written: false,
            frames: 0,
        }
    }

    fn start_browser(&mut self, bounds: Rect) {
        let Some(parent_xid) = self.parent_xid else {
            self.status = "no X11 parent window handle".to_owned();
            return;
        };
        self.browser_started = true;
        eprintln!("[spike] creating browser, bounds = {bounds:?}");
        let parent_xid = match &self.x11 {
            Some(x11) => {
                let container = x11.create_container(parent_xid, &bounds);
                eprintln!("[spike] container XID = {container:#x}");
                self.container_xid = Some(container);
                container
            }
            None => parent_xid,
        };
        let window_info = WindowInfo {
            runtime_style: RuntimeStyle::ALLOY,
            ..Default::default()
        }
        .set_as_child(
            parent_xid as _,
            &Rect {
                x: 0,
                y: 0,
                width: bounds.width,
                height: bounds.height,
            },
        );
        let mut client = SpikeClient::new(self.tx.clone());
        let url = CefString::from(START_URL);
        let settings = BrowserSettings::default();
        // Synchronous creation on the CEF UI thread (the egui
        // thread, under the external message pump).
        let browser = browser_host_create_browser_sync(
            Some(&window_info),
            Some(&mut client),
            Some(&url),
            Some(&settings),
            None,
            None,
        );
        eprintln!(
            "[spike] browser_host_create_browser_sync returned {}",
            if browser.is_some() { "browser" } else { "None" }
        );
        if let Some(browser) = browser {
            let slot = BROWSER.get_or_init(|| Mutex::new(None));
            *slot.lock().unwrap() = Some(browser);
        }
        self.status = format!("creating browser (bounds {bounds:?})…");
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                SpikeEvent::BrowserCreated { child_xid } => {
                    self.child_xid = Some(child_xid);
                    self.status = "browser created, loading…".to_owned();
                    // Force a resize pass so the child matches the
                    // current layout even if it was created late.
                    self.last_bounds = None;
                }
                SpikeEvent::TitleChanged(title) => self.title = title,
                SpikeEvent::AddressChanged(url) => self.address = url,
                SpikeEvent::LoadEnded { status } => {
                    self.status = format!("loaded (HTTP {status})");
                    if !self.marker_written {
                        self.marker_written = true;
                        if let Ok(path) = std::env::var("SPIKE_MARKER") {
                            let _ = std::fs::write(path, "loaded\n");
                        }
                    }
                }
                SpikeEvent::LoadError { code, url } => {
                    self.status = format!("load error {code}: {url}");
                }
            }
            ctx.request_repaint();
        }
    }
}

impl eframe::App for SpikeUi {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        do_message_loop_work();
        self.drain_events(&ctx);
        // CEF callbacks arrive on CEF's thread; poll the channel.
        ctx.request_repaint_after(std::time::Duration::from_millis(16));

        egui::Panel::top("toolbar")
            .exact_size(TOOLBAR_HEIGHT)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(egui::RichText::new("FeatherTab spike").strong());
                    ui.separator();
                    let mut address = self.address.clone();
                    ui.add_sized(
                        [420.0, 28.0],
                        egui::TextEdit::singleline(&mut address).interactive(false),
                    );
                    ui.label(&self.title);
                });
                ui.label(egui::RichText::new(&self.status).small().weak());
            });

        // Remaining space is where the CEF child window lives. egui
        // paints the background; the native child covers it.
        let rect = ui.available_rect_before_wrap();
        let ppp = ctx.pixels_per_point();
        let bounds = (
            (rect.min.x * ppp) as i32,
            (rect.min.y * ppp) as i32,
            (rect.width() * ppp).max(1.0) as u32,
            (rect.height() * ppp).max(1.0) as u32,
        );

        self.frames += 1;
        if !self.browser_started && self.frames > 30 {
            self.start_browser(Rect {
                x: bounds.0,
                y: bounds.1,
                width: bounds.2 as i32,
                height: bounds.3 as i32,
            });
        } else if let Some(x11) = &self.x11 {
            if self.last_bounds != Some(bounds) {
                if let Some(container) = self.container_xid {
                    x11.move_resize(container, bounds.0, bounds.1, bounds.2, bounds.3);
                }
                if let Some(child) = self.child_xid {
                    x11.move_resize(child, 0, 0, bounds.2, bounds.3);
                }
                self.last_bounds = Some(bounds);
            }
        }
    }
}

fn cef_settings() -> Settings {
    let root_cache = std::env::var("SPIKE_CACHE").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_owned());
        format!("{home}/.cache/feathertab-spike")
    });
    let _ = std::fs::create_dir_all(&root_cache);

    let mut settings = Settings {
        // Spike only: the sandbox needs a setuid helper or user
        // namespaces; packaging decides this later.
        no_sandbox: 1,
        // External pump: CEF work runs on the egui thread via
        // do_message_loop_work() each frame. (Multi-threaded loop
        // created the browser but its child window was destroyed
        // immediately in this environment; see SPIKE.md.)
        external_message_pump: 1,
        root_cache_path: CefString::from(root_cache.as_str()),
        ..Default::default()
    };
    if let Ok(cef_path) = std::env::var("CEF_PATH") {
        settings.resources_dir_path = CefString::from(cef_path.as_str());
        settings.locales_dir_path = CefString::from(format!("{cef_path}/locales").as_str());
    }
    settings
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // First CEF call in every process, before anything else.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    let args = cef::args::Args::new();
    let main_args = args.as_main_args();

    // CEF subprocesses (renderer, GPU, …) re-exec this binary.
    let exit_code = execute_process(Some(main_args), None, std::ptr::null_mut());
    if exit_code >= 0 {
        std::process::exit(exit_code);
    }

    let mut app = SpikeApp::new();
    let settings = cef_settings();
    let initialized = initialize(
        Some(main_args),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    if initialized != 1 {
        return Err("cef::initialize failed".into());
    }
    eprintln!("[spike] CEF initialized");

    let (tx, rx) = mpsc::channel::<SpikeEvent>();
    let tx_for_ui = tx.clone();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FeatherTab spike")
            .with_inner_size([1100.0, 750.0]),
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            builder.with_x11();
        })),
        ..Default::default()
    };

    let result = eframe::run_native(
        "FeatherTab spike",
        options,
        Box::new(move |cc| Ok(Box::new(SpikeUi::new(cc, tx_for_ui, rx)))),
    );

    // Spike-grade shutdown: browsers may still be closing. The real
    // shell needs close-then-shutdown ordering.
    shutdown();
    result.map_err(|e| e.into())
}

// Keep CString referenced so the FFI block above documents the
// display-name convention; XOpenDisplay(NULL) uses $DISPLAY.
#[allow(dead_code)]
fn _unused(_: CString, _: Arc<Mutex<()>>) {}
