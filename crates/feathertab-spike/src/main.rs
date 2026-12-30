//! FeatherTab feasibility spike, round 2 (step 1 in REQUIREMENT.md).
//!
//! Round 1 asked: can an egui window host a real CEF page as a
//! native X11 child window below an egui toolbar? Answer: no. CEF
//! initialized, the page loaded and callbacks reached the toolbar,
//! but the CEF child window died immediately and never painted —
//! both under Xvfb and on real Linux Mint / X11 / Intel HD 520.
//!
//! Round 2 asks: can CEF render off-screen (windowless) and hand
//! us pixels that egui draws as a texture below the toolbar?
//! RenderHandler::on_paint delivers a BGRA buffer; the egui thread
//! uploads it as a texture. Mouse, wheel and basic keyboard input
//! are forwarded to the browser host; resizes call was_resized().
//!
//! Spike-only shortcuts (do not ship): sandbox disabled, popups
//! blocked, single hardcoded start URL, full-frame texture upload
//! on every paint (dirty rects ignored), no IME, no drag/drop, no
//! context menu, no cursor shape handling.

use std::sync::{mpsc, Arc, Mutex, OnceLock};

use cef::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

const TOOLBAR_HEIGHT: f32 = 52.0;
const START_URL: &str = "https://example.com/";

/// The browser must be kept alive for the lifetime of the window.
static BROWSER: OnceLock<Mutex<Option<Browser>>> = OnceLock::new();

/// State shared between CEF callbacks and the egui thread.
#[derive(Default)]
struct Shared {
    /// Current view size in physical pixels, read by view_rect.
    size: (i32, i32),
    /// Latest painted frame: (width, height, BGRA bytes).
    frame: Option<(usize, usize, Vec<u8>)>,
    paint_count: u64,
    /// Pixels that are not pure white in the latest frame; lets the
    /// test harness tell "painted page" from "blank buffer".
    non_white_pixels: usize,
}

type SharedState = Arc<Mutex<Shared>>;

/// Events sent from CEF threads to the egui thread.
enum SpikeEvent {
    BrowserCreated,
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
        shared: SharedState,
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

        fn render_handler(&self) -> Option<RenderHandler> {
            Some(SpikeRenderHandler::new(self.shared.clone()))
        }
    }
}

wrap_render_handler! {
    struct SpikeRenderHandler {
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
            // Only the main view; popups are blocked in this spike.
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
            if shared.paint_count <= 3 || shared.paint_count % 60 == 0 {
                eprintln!(
                    "[spike] on_paint #{} {}x{} non_white={}",
                    shared.paint_count, width, height, non_white
                );
            }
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
                if let Some(host) = browser.host() {
                    host.was_hidden(0);
                    host.set_focus(1);
                }
            }
            eprintln!("[spike] browser created (windowless)");
            let _ = self.tx.send(SpikeEvent::BrowserCreated);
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
            // Spike: block popups instead of creating new browsers.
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

fn browser_host() -> Option<BrowserHost> {
    let slot = BROWSER.get()?;
    let guard = slot.lock().unwrap();
    guard.as_ref().and_then(|browser| browser.host())
}

struct SpikeUi {
    tx: EventTx,
    rx: mpsc::Receiver<SpikeEvent>,
    shared: SharedState,
    parent_xid: Option<u64>,
    browser_started: bool,
    last_size: Option<(i32, i32)>,
    texture: Option<egui::TextureHandle>,
    uploaded_paints: u64,
    title: String,
    address: String,
    status: String,
    loaded: bool,
    marker_written: bool,
    frames: u32,
}

impl SpikeUi {
    fn new(
        cc: &eframe::CreationContext<'_>,
        tx: EventTx,
        rx: mpsc::Receiver<SpikeEvent>,
        shared: SharedState,
    ) -> Self {
        let parent_xid = cc.winit_window().and_then(|window| {
            let handle = window.window_handle().ok()?;
            match handle.as_raw() {
                RawWindowHandle::Xlib(h) => Some(h.window),
                RawWindowHandle::Xcb(h) => Some(h.window.get() as u64),
                _ => None,
            }
        });
        eprintln!("[spike] parent XID = {parent_xid:?}");
        Self {
            tx,
            rx,
            shared,
            parent_xid,
            browser_started: false,
            last_size: None,
            texture: None,
            uploaded_paints: 0,
            title: String::new(),
            address: START_URL.to_owned(),
            status: "starting CEF…".to_owned(),
            loaded: false,
            marker_written: false,
            frames: 0,
        }
    }

    fn start_browser(&mut self, size: (i32, i32)) {
        self.browser_started = true;
        self.shared.lock().unwrap().size = size;
        eprintln!("[spike] creating windowless browser, size = {size:?}");
        let window_info =
            WindowInfo::default().set_as_windowless(self.parent_xid.unwrap_or(0) as _);
        let mut client = SpikeClient::new(self.tx.clone(), self.shared.clone());
        let url = CefString::from(START_URL);
        let settings = BrowserSettings {
            windowless_frame_rate: 30,
            // Opaque white background so on_paint buffers are not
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
        eprintln!(
            "[spike] browser_host_create_browser_sync returned {}",
            if browser.is_some() { "browser" } else { "None" }
        );
        if let Some(browser) = browser {
            let slot = BROWSER.get_or_init(|| Mutex::new(None));
            *slot.lock().unwrap() = Some(browser);
        }
        self.status = "creating windowless browser…".to_owned();
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                SpikeEvent::BrowserCreated => {
                    self.status = "browser created, loading…".to_owned();
                }
                SpikeEvent::TitleChanged(title) => self.title = title,
                SpikeEvent::AddressChanged(url) => self.address = url,
                SpikeEvent::LoadEnded { status } => {
                    self.status = format!("loaded (HTTP {status})");
                    self.loaded = true;
                }
                SpikeEvent::LoadError { code, url } => {
                    self.status = format!("load error {code}: {url}");
                }
            }
            ctx.request_repaint();
        }
    }

    /// Upload the newest painted frame as an egui texture.
    fn upload_frame(&mut self, ctx: &egui::Context) {
        let (width, height, bgra, paints, non_white) = {
            let shared = self.shared.lock().unwrap();
            if shared.paint_count == self.uploaded_paints {
                return;
            }
            match &shared.frame {
                Some((w, h, bytes)) => (
                    *w,
                    *h,
                    bytes.clone(),
                    shared.paint_count,
                    shared.non_white_pixels,
                ),
                None => return,
            }
        };
        // CEF gives BGRA; egui wants RGBA.
        let mut rgba = bgra;
        for px in rgba.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            px[3] = 0xff;
        }
        let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba);
        match &mut self.texture {
            Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
            None => {
                self.texture =
                    Some(ctx.load_texture("cef-page", image, egui::TextureOptions::LINEAR));
            }
        }
        self.uploaded_paints = paints;
        if self.loaded && non_white > 0 && !self.marker_written {
            self.marker_written = true;
            if let Ok(path) = std::env::var("SPIKE_MARKER") {
                let _ = std::fs::write(
                    path,
                    format!("painted paints={paints} non_white={non_white}\n"),
                );
            }
        }
    }

    fn forward_input(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let Some(host) = browser_host() else { return };
        let ppp = ui.ctx().pixels_per_point();
        let to_view = |pos: egui::Pos2| MouseEvent {
            x: ((pos.x - rect.min.x) * ppp) as i32,
            y: ((pos.y - rect.min.y) * ppp) as i32,
            modifiers: 0,
        };
        let response = ui.interact(
            rect,
            egui::Id::unique("cef-page-input"),
            egui::Sense::click_and_drag(),
        );
        if let Some(pos) = response.hover_pos() {
            host.send_mouse_move_event(Some(&to_view(pos)), 0);
        }
        for (button, cef_button) in [
            (egui::PointerButton::Primary, MouseButtonType::LEFT),
            (egui::PointerButton::Secondary, MouseButtonType::RIGHT),
            (egui::PointerButton::Middle, MouseButtonType::MIDDLE),
        ] {
            if response.is_pointer_button_down_on()
                && ui.input(|i| i.pointer.button_pressed(button))
            {
                if let Some(pos) = response.interact_pointer_pos() {
                    host.set_focus(1);
                    host.send_mouse_click_event(Some(&to_view(pos)), cef_button, 0, 1);
                }
            }
            if ui.input(|i| i.pointer.button_released(button)) {
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if rect.contains(pos) {
                        host.send_mouse_click_event(Some(&to_view(pos)), cef_button, 1, 1);
                    }
                }
            }
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta);
            if scroll != egui::Vec2::ZERO {
                if let Some(pos) = response.hover_pos() {
                    host.send_mouse_wheel_event(
                        Some(&to_view(pos)),
                        (scroll.x * ppp) as i32,
                        (scroll.y * ppp) as i32,
                    );
                }
            }
            // Keyboard: text input as CHAR events, a few control
            // keys as RAWKEYDOWN/KEYUP. Full key mapping is real
            // shell work, not spike work.
            let events = ui.input(|i| i.events.clone());
            for event in events {
                match event {
                    egui::Event::Text(text) => {
                        for ch in text.chars() {
                            let mut key = KeyEvent {
                                size: std::mem::size_of::<KeyEvent>(),
                                type_: KeyEventType::CHAR,
                                modifiers: 0,
                                windows_key_code: ch as i32,
                                native_key_code: 0,
                                is_system_key: 0,
                                character: ch as u16,
                                unmodified_character: ch as u16,
                                focus_on_editable_field: 0,
                            };
                            host.send_key_event(Some(&key));
                            key.type_ = KeyEventType::KEYUP;
                            host.send_key_event(Some(&key));
                        }
                    }
                    egui::Event::Key { key, pressed, .. } => {
                        let code = match key {
                            egui::Key::Backspace => 0x08,
                            egui::Key::Tab => 0x09,
                            egui::Key::Enter => 0x0d,
                            egui::Key::Escape => 0x1b,
                            egui::Key::Delete => 0x2e,
                            egui::Key::ArrowLeft => 0x25,
                            egui::Key::ArrowUp => 0x26,
                            egui::Key::ArrowRight => 0x27,
                            egui::Key::ArrowDown => 0x28,
                            egui::Key::Home => 0x24,
                            egui::Key::End => 0x23,
                            egui::Key::PageUp => 0x21,
                            egui::Key::PageDown => 0x22,
                            _ => continue,
                        };
                        let key_event = KeyEvent {
                            size: std::mem::size_of::<KeyEvent>(),
                            type_: if pressed {
                                KeyEventType::RAWKEYDOWN
                            } else {
                                KeyEventType::KEYUP
                            },
                            modifiers: 0,
                            windows_key_code: code,
                            native_key_code: 0,
                            is_system_key: 0,
                            character: 0,
                            unmodified_character: 0,
                            focus_on_editable_field: 0,
                        };
                        host.send_key_event(Some(&key_event));
                    }
                    _ => {}
                }
            }
        }
    }
}

impl eframe::App for SpikeUi {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        do_message_loop_work();
        self.drain_events(&ctx);
        self.upload_frame(&ctx);
        // CEF callbacks arrive on CEF's thread; poll every frame.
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

        let rect = ui.available_rect_before_wrap();
        let ppp = ctx.pixels_per_point();
        let size = (
            (rect.width() * ppp).max(1.0) as i32,
            (rect.height() * ppp).max(1.0) as i32,
        );

        self.frames += 1;
        if !self.browser_started && self.frames > 30 {
            self.start_browser(size);
            self.last_size = Some(size);
        } else if self.browser_started && self.last_size != Some(size) {
            self.shared.lock().unwrap().size = size;
            if let Some(host) = browser_host() {
                host.was_resized();
            }
            self.last_size = Some(size);
        }

        // Page area: draw the latest CEF frame as a texture.
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, egui::Color32::WHITE);
        if let Some(texture) = &self.texture {
            painter.image(
                texture.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "waiting for first CEF paint…",
                egui::FontId::proportional(16.0),
                egui::Color32::DARK_GRAY,
            );
        }
        self.forward_input(ui, rect);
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
        // Required for windowless browsers.
        windowless_rendering_enabled: 1,
        // External pump: CEF work runs on the egui thread via
        // do_message_loop_work() each frame.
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
    eprintln!("[spike] CEF initialized (windowless)");

    let (tx, rx) = mpsc::channel::<SpikeEvent>();
    let tx_for_ui = tx.clone();
    let shared: SharedState = Arc::new(Mutex::new(Shared::default()));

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
        Box::new(move |cc| Ok(Box::new(SpikeUi::new(cc, tx_for_ui, rx, shared)))),
    );

    // Spike-grade shutdown: browsers may still be closing. The real
    // shell needs close-then-shutdown ordering.
    shutdown();
    result.map_err(|e| e.into())
}
