//! FeatherTab binary: the core shell.
//!
//! One window, one tab, end to end: dark egui chrome (`ft-ui`)
//! over a CEF page rendered off-screen into a texture
//! (`ft-engine`), with tab state in `ft-core`. Multi-tab, tab
//! sleep, history and the New Tab page are later steps in
//! REQUIREMENT.md — this shell is the session they build on.
//!
//! Environment variables (testing and packaging hooks, not user
//! settings):
//! - `FEATHERTAB_START_URL` — first page (default example.com)
//! - `FEATHERTAB_CACHE` — CEF cache directory
//! - `CEF_PATH` — CEF resources directory override
//! - `FEATHERTAB_IGNORE_CERT_ERRORS=1` — test proxies only; never
//!   a default, never for real browsing
//! - `FEATHERTAB_MARKER=/path` — write a file once the page has
//!   loaded and painted (screenshot timing in tests)

use std::path::PathBuf;

use ft_core::Tabs;
use ft_engine::{Engine, EngineConfig, EngineEvent, Modifiers, MouseButton};
use ft_ui::{theme, Chrome, ChromeAction};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

const START_URL: &str = "https://example.com/";

struct Shell {
    engine: Engine,
    tabs: Tabs,
    chrome: Chrome,
    parent_xid: Option<u64>,
    frames: u32,
    last_size: Option<(i32, i32)>,
    texture: Option<egui::TextureHandle>,
    page_focused: bool,
    /// Buttons whose press was forwarded to the page. Their
    /// release must be forwarded too, wherever the pointer is,
    /// or CEF keeps believing the button is held.
    page_buttons_down: [bool; 3],
    loaded: bool,
    marker_written: bool,
    start_url: String,
}

impl Shell {
    fn new(cc: &eframe::CreationContext<'_>, engine: Engine, start_url: String) -> Self {
        theme::apply(&cc.egui_ctx);
        let parent_xid = cc.winit_window().and_then(|window| {
            let handle = window.window_handle().ok()?;
            match handle.as_raw() {
                RawWindowHandle::Xlib(h) => Some(h.window),
                RawWindowHandle::Xcb(h) => Some(h.window.get() as u64),
                _ => None,
            }
        });
        Self {
            engine,
            tabs: Tabs::new(start_url.clone()),
            chrome: Chrome::new(&start_url),
            parent_xid,
            frames: 0,
            last_size: None,
            texture: None,
            page_focused: true,
            page_buttons_down: [false; 3],
            loaded: false,
            marker_written: false,
            start_url,
        }
    }

    fn drain_engine_events(&mut self, ctx: &egui::Context) {
        for event in self.engine.poll_events() {
            match event {
                EngineEvent::BrowserCreated => {
                    eprintln!("[feathertab] browser created");
                }
                EngineEvent::TitleChanged(title) => {
                    self.tabs.on_title_changed(title);
                    let title = self.tabs.active().display_title().to_owned();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                        "{title} — FeatherTab"
                    )));
                }
                EngineEvent::AddressChanged(url) => {
                    self.tabs.on_address_changed(url);
                }
                EngineEvent::FaviconUrlsChanged(_) => {
                    // Placeholder favicon for now (ft-ui).
                }
                EngineEvent::LoadingChanged {
                    loading,
                    can_go_back,
                    can_go_forward,
                } => {
                    self.tabs
                        .on_loading_changed(loading, can_go_back, can_go_forward);
                }
                EngineEvent::LoadEnded { http_status } => {
                    eprintln!("[feathertab] load ended, HTTP {http_status}");
                    self.loaded = true;
                }
                EngineEvent::LoadError { code, url } => {
                    eprintln!("[feathertab] load error {code}: {url}");
                }
                EngineEvent::PopupBlocked { url } => {
                    eprintln!("[feathertab] popup blocked (single tab): {url}");
                }
            }
        }
        self.chrome.sync_address(&self.tabs.active().url.clone());
    }

    fn run_chrome_actions(&mut self, actions: Vec<ChromeAction>) {
        for action in actions {
            match action {
                ChromeAction::Back => self.engine.go_back(),
                ChromeAction::Forward => self.engine.go_forward(),
                ChromeAction::Reload => self.engine.reload(),
                ChromeAction::Stop => self.engine.stop_load(),
                ChromeAction::Navigate(url) => {
                    self.loaded = false;
                    self.page_focused = true;
                    self.engine.navigate(&url);
                    self.engine.set_focus(true);
                }
            }
        }
    }

    fn upload_frame(&mut self, ctx: &egui::Context) {
        let Some(frame) = self.engine.take_frame() else {
            return;
        };
        let image =
            egui::ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
        match &mut self.texture {
            Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
            None => {
                self.texture =
                    Some(ctx.load_texture("ft-page", image, egui::TextureOptions::LINEAR));
            }
        }
        if self.loaded && frame.non_white_pixels > 0 && !self.marker_written {
            self.marker_written = true;
            if let Ok(path) = std::env::var("FEATHERTAB_MARKER") {
                let _ = std::fs::write(
                    path,
                    format!(
                        "painted paints={} non_white={} url={} title={}\n",
                        frame.paint_count,
                        frame.non_white_pixels,
                        self.tabs.active().url,
                        self.tabs.active().display_title(),
                    ),
                );
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // Read modifiers off the key events themselves; the
        // frame-level modifier state can lag a fast chord.
        let (ctrl_l, ctrl_r, f5) = ctx.input(|i| {
            let mut found = (false, false, false);
            for event in &i.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                {
                    match key {
                        egui::Key::L if modifiers.ctrl => found.0 = true,
                        egui::Key::R if modifiers.ctrl => found.1 = true,
                        egui::Key::F5 => found.2 = true,
                        _ => {}
                    }
                }
            }
            found
        });
        if ctrl_l {
            self.chrome.request_focus_address();
            self.page_focused = false;
        }
        if ctrl_r || f5 {
            self.engine.reload();
        }
    }

    fn forward_input(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let ppp = ui.ctx().pixels_per_point();
        let modifiers = modifiers_of(ui);
        let to_view = |pos: egui::Pos2| {
            (
                ((pos.x - rect.min.x) * ppp) as i32,
                ((pos.y - rect.min.y) * ppp) as i32,
            )
        };
        let response = ui.interact(
            rect,
            egui::Id::unique("ft-page-input"),
            egui::Sense::click_and_drag(),
        );

        // Clicking the page focuses it; clicking the chrome (or
        // focusing the address bar) takes keyboard focus away.
        if ui.input(|i| i.pointer.primary_pressed()) {
            let on_page = ui
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|pos| rect.contains(pos));
            self.page_focused = on_page;
            self.engine.set_focus(on_page);
        }
        if self.chrome.address_focused() {
            self.page_focused = false;
        }

        if let Some(pos) = response.hover_pos() {
            let (x, y) = to_view(pos);
            self.engine.mouse_move(x, y, modifiers);
        }
        for (index, (button, engine_button)) in [
            (egui::PointerButton::Primary, MouseButton::Left),
            (egui::PointerButton::Secondary, MouseButton::Right),
            (egui::PointerButton::Middle, MouseButton::Middle),
        ]
        .into_iter()
        .enumerate()
        {
            // Note: not `is_pointer_button_down_on` — a fast click
            // can press and release inside one frame batch, by
            // which time the button is no longer "down on" the
            // widget and the press would be dropped.
            if ui.input(|i| i.pointer.button_pressed(button)) {
                if let Some(pos) = ui
                    .input(|i| i.pointer.interact_pos())
                    .filter(|pos| rect.contains(*pos))
                {
                    let (x, y) = to_view(pos);
                    let clicks = if response.double_clicked_by(button) {
                        2
                    } else {
                        1
                    };
                    self.page_buttons_down[index] = true;
                    self.engine
                        .mouse_click(x, y, engine_button, false, clicks, modifiers);
                }
            }
            if ui.input(|i| i.pointer.button_released(button)) && self.page_buttons_down[index] {
                self.page_buttons_down[index] = false;
                // Forward the release wherever the pointer is —
                // clamped to the page edge when it has left the
                // rect — so CEF never keeps a stuck button.
                let pos = ui
                    .input(|i| i.pointer.interact_pos())
                    .unwrap_or(rect.center());
                let clamped = egui::pos2(
                    pos.x.clamp(rect.min.x, rect.max.x),
                    pos.y.clamp(rect.min.y, rect.max.y),
                );
                let (x, y) = to_view(clamped);
                self.engine
                    .mouse_click(x, y, engine_button, true, 1, modifiers);
            }
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta);
            if scroll != egui::Vec2::ZERO {
                if let Some(pos) = response.hover_pos() {
                    let (x, y) = to_view(pos);
                    self.engine.mouse_wheel(
                        x,
                        y,
                        (scroll.x * ppp) as i32,
                        (scroll.y * ppp) as i32,
                        modifiers,
                    );
                }
            }
        }

        if self.page_focused && !self.chrome.address_focused() {
            self.forward_keyboard(ui, modifiers);
        }
    }

    fn forward_keyboard(&mut self, ui: &egui::Ui, modifiers: Modifiers) {
        let events = ui.input(|i| i.events.clone());
        for event in events {
            match event {
                egui::Event::Text(text) => {
                    // Ctrl/Alt combos arrive as Key events; text
                    // with them held is not typing.
                    if !modifiers.control && !modifiers.alt && !modifiers.meta {
                        for ch in text.chars() {
                            self.engine.key_char(ch, modifiers);
                        }
                    }
                }
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers: key_modifiers,
                    ..
                } => {
                    // Shell shortcuts are not page input.
                    if key_modifiers.ctrl && matches!(key, egui::Key::L | egui::Key::R) {
                        continue;
                    }
                    let modifiers = Modifiers {
                        shift: key_modifiers.shift,
                        control: key_modifiers.ctrl,
                        alt: key_modifiers.alt,
                        meta: key_modifiers.mac_cmd,
                        ..modifiers
                    };
                    if let Some(code) = windows_key_code(key) {
                        self.engine.key_raw(code, pressed, modifiers);
                    }
                }
                _ => {}
            }
        }
    }
}

impl eframe::App for Shell {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.engine.pump();
        self.drain_engine_events(&ctx);
        self.handle_shortcuts(&ctx);
        self.upload_frame(&ctx);
        // CEF callbacks arrive on CEF threads; poll every frame.
        ctx.request_repaint_after(std::time::Duration::from_millis(16));

        let tab = self.tabs.active().clone();
        let actions = self.chrome.show(ui, &tab);
        self.run_chrome_actions(actions);

        let rect = ui.available_rect_before_wrap();
        let ppp = ctx.pixels_per_point();
        let size = (
            (rect.width() * ppp).max(1.0) as i32,
            (rect.height() * ppp).max(1.0) as i32,
        );

        self.frames += 1;
        if !self.engine.browser_started() {
            // Let the window map before creating the browser.
            if self.frames > 15 {
                self.engine
                    .create_browser(self.parent_xid.unwrap_or(0), size, &self.start_url);
                self.last_size = Some(size);
            }
        } else if self.last_size != Some(size) {
            self.engine.resize(size);
            self.last_size = Some(size);
        }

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
                "Loading…",
                egui::FontId::proportional(15.0),
                egui::Color32::DARK_GRAY,
            );
        }
        self.forward_input(ui, rect);
    }
}

fn modifiers_of(ui: &egui::Ui) -> Modifiers {
    let m = ui.input(|i| i.modifiers);
    let pointer = ui.input(|i| i.pointer.clone());
    Modifiers {
        shift: m.shift,
        control: m.ctrl,
        alt: m.alt,
        meta: m.mac_cmd,
        left_button: pointer.button_down(egui::PointerButton::Primary),
        middle_button: pointer.button_down(egui::PointerButton::Middle),
        right_button: pointer.button_down(egui::PointerButton::Secondary),
    }
}

/// Map egui keys to the VK_* codes Chromium expects in
/// `send_key_event`. Text characters additionally arrive as CHAR
/// events via `key_char`.
fn windows_key_code(key: egui::Key) -> Option<i32> {
    use egui::Key::*;
    let code = match key {
        Backspace => 0x08,
        Tab => 0x09,
        Enter => 0x0d,
        Escape => 0x1b,
        Space => 0x20,
        PageUp => 0x21,
        PageDown => 0x22,
        End => 0x23,
        Home => 0x24,
        ArrowLeft => 0x25,
        ArrowUp => 0x26,
        ArrowRight => 0x27,
        ArrowDown => 0x28,
        Delete => 0x2e,
        Num0 => 0x30,
        Num1 => 0x31,
        Num2 => 0x32,
        Num3 => 0x33,
        Num4 => 0x34,
        Num5 => 0x35,
        Num6 => 0x36,
        Num7 => 0x37,
        Num8 => 0x38,
        Num9 => 0x39,
        A => 0x41,
        B => 0x42,
        C => 0x43,
        D => 0x44,
        E => 0x45,
        F => 0x46,
        G => 0x47,
        H => 0x48,
        I => 0x49,
        J => 0x4a,
        K => 0x4b,
        L => 0x4c,
        M => 0x4d,
        N => 0x4e,
        O => 0x4f,
        P => 0x50,
        Q => 0x51,
        R => 0x52,
        S => 0x53,
        T => 0x54,
        U => 0x55,
        V => 0x56,
        W => 0x57,
        X => 0x58,
        Y => 0x59,
        Z => 0x5a,
        F1 => 0x70,
        F2 => 0x71,
        F3 => 0x72,
        F4 => 0x73,
        F5 => 0x74,
        F6 => 0x75,
        F7 => 0x76,
        F8 => 0x77,
        F9 => 0x78,
        F10 => 0x79,
        F11 => 0x7a,
        F12 => 0x7b,
        Semicolon => 0xba,
        Equals => 0xbb,
        Comma => 0xbc,
        Minus => 0xbd,
        Period => 0xbe,
        Slash => 0xbf,
        Backtick => 0xc0,
        OpenBracket => 0xdb,
        Backslash => 0xdc,
        CloseBracket => 0xdd,
        Quote => 0xde,
        _ => return None,
    };
    Some(code)
}

fn engine_config() -> EngineConfig {
    let cache_dir = std::env::var_os("FEATHERTAB_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/tmp"));
            home.join(".cache/feathertab")
        });
    EngineConfig {
        cache_dir,
        resources_dir: std::env::var_os("CEF_PATH").map(PathBuf::from),
        // Test environments behind a TLS-intercepting proxy only.
        ignore_certificate_errors: std::env::var("FEATHERTAB_IGNORE_CERT_ERRORS").as_deref()
            == Ok("1"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // CEF subprocesses re-exec this binary; they exit here.
    if let Some(code) = ft_engine::run_subprocess_if_needed() {
        std::process::exit(code);
    }

    let engine = Engine::initialize(&engine_config())?;
    eprintln!("[feathertab] CEF initialized (windowless)");

    let start_url = std::env::var("FEATHERTAB_START_URL").unwrap_or_else(|_| START_URL.to_owned());

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FeatherTab")
            .with_inner_size([1100.0, 750.0])
            .with_min_inner_size([480.0, 360.0]),
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            builder.with_x11();
        })),
        ..Default::default()
    };

    let result = eframe::run_native(
        "FeatherTab",
        options,
        Box::new(move |cc| Ok(Box::new(Shell::new(cc, engine, start_url)))),
    );

    ft_engine::shutdown();
    result.map_err(|e| e.into())
}
