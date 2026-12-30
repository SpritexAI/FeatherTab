//! Tab strip + toolbar, drawn to the dark design screen
//! (`docs/design/screens/01-new-tab-dark.png`): ink surfaces, one
//! teal accent, pill address bar.
//!
//! The strip shows every open tab: the active one on the raised
//! surface with the teal underline, inactive ones muted. Tabs
//! shrink as more open (down to a floor; a scrolling overflow
//! strip is a later step). Each tab has a close button, middle
//! click closes too, and the `+` button opens a new tab.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use ft_core::{resolve_address_input, AddressAction, Tab, TabId, Tabs};

use crate::theme;

/// What the user asked the chrome to do. The shell executes these
/// against the tab model and the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChromeAction {
    Back,
    Forward,
    Reload,
    Stop,
    Navigate(String),
    NewTab,
    ActivateTab(TabId),
    CloseTab(TabId),
}

/// Chrome-local state: what is being typed, and the hint shown
/// when typed text is not a URL.
pub struct Chrome {
    /// Created once, reused every frame: the address bar's
    /// persistent egui identity for focus/selection state.
    address_id: egui::Id,
    address_text: String,
    address_focused: bool,
    focus_address_requested: bool,
    hint: Option<String>,
}

/// What the address bar shows for a tab URL. A fresh tab is
/// `about:blank` until the New Tab page lands; like every
/// browser's new tab, its address bar starts empty.
fn address_display(url: &str) -> &str {
    if url == "about:blank" {
        ""
    } else {
        url
    }
}

impl Chrome {
    pub fn new(url: &str) -> Self {
        Self {
            address_id: egui::Id::unique("ft-address-bar"),
            address_text: address_display(url).to_owned(),
            address_focused: false,
            focus_address_requested: false,
            hint: None,
        }
    }

    /// Follow engine address changes unless the user is typing.
    pub fn sync_address(&mut self, url: &str) {
        let display = address_display(url);
        if !self.address_focused && self.address_text != display {
            self.address_text = display.to_owned();
        }
    }

    /// Show `url` unconditionally — the active tab changed, so
    /// whatever was typed for the previous tab no longer applies.
    pub fn force_sync_address(&mut self, url: &str) {
        self.address_text = address_display(url).to_owned();
        self.hint = None;
    }

    /// Drop address-bar focus (the active tab changed and the
    /// page should get the keyboard).
    pub fn surrender_address_focus(&mut self, ctx: &egui::Context) {
        ctx.memory_mut(|memory| memory.surrender_focus(self.address_id));
        self.address_focused = false;
    }

    pub fn address_focused(&self) -> bool {
        self.address_focused
    }

    /// Ask the chrome to focus (and select) the address bar next
    /// frame — Ctrl+L, and opening a new tab.
    pub fn request_focus_address(&mut self) {
        self.focus_address_requested = true;
    }

    /// Draw the tab strip and toolbar. Returns the actions the
    /// user triggered this frame.
    pub fn show(&mut self, ui: &mut egui::Ui, tabs: &Tabs) -> Vec<ChromeAction> {
        let mut actions = Vec::new();
        self.show_tab_strip(ui, tabs, &mut actions);
        self.show_toolbar(ui, tabs.active(), &mut actions);
        actions
    }

    fn show_tab_strip(&mut self, ui: &mut egui::Ui, tabs: &Tabs, actions: &mut Vec<ChromeAction>) {
        let frame = egui::Frame::new()
            .fill(theme::TAB_STRIP_BG)
            .inner_margin(egui::Margin {
                left: 10,
                right: 10,
                top: 6,
                bottom: 0,
            });
        egui::Panel::top("ft-tab-strip")
            .exact_size(theme::TAB_STRIP_HEIGHT)
            .frame(frame)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // Tabs share the width left over by the new-tab
                    // button and the brand mark, shrinking from
                    // the design width to a floor as more open.
                    let reserved = theme::ICON_BUTTON_SIZE + 130.0;
                    let available = (ui.available_width() - reserved).max(0.0);
                    let spacing = ui.spacing().item_spacing.x;
                    let count = tabs.len().max(1) as f32;
                    let tab_width = ((available - spacing * (count - 1.0)) / count)
                        .clamp(theme::TAB_MIN_WIDTH, theme::TAB_WIDTH);
                    let active_id = tabs.active().id;
                    for tab in tabs.iter() {
                        draw_tab(ui, tab, tab.id == active_id, tab_width, actions);
                    }
                    if icon_button(ui, Icon::Plus, true, "New tab (Ctrl+T)") {
                        actions.push(ChromeAction::NewTab);
                    }
                    // Brand mark on the right, quiet. Window
                    // controls belong to the window manager.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new("FeatherTab")
                                .font(theme::font_hint())
                                .color(theme::TEXT_MUTED),
                        );
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 4.0, theme::TEAL);
                    });
                });
            });
    }

    fn show_toolbar(&mut self, ui: &mut egui::Ui, tab: &Tab, actions: &mut Vec<ChromeAction>) {
        let height = theme::TOOLBAR_HEIGHT + if self.hint.is_some() { 20.0 } else { 0.0 };
        let frame = egui::Frame::new()
            .fill(theme::TOOLBAR_BG)
            .inner_margin(egui::Margin {
                left: 10,
                right: 10,
                top: 6,
                bottom: 6,
            });
        egui::Panel::top("ft-toolbar")
            .exact_size(height)
            .frame(frame)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if icon_button(ui, Icon::Back, tab.can_go_back, "Back") {
                        actions.push(ChromeAction::Back);
                    }
                    if icon_button(ui, Icon::Forward, tab.can_go_forward, "Forward") {
                        actions.push(ChromeAction::Forward);
                    }
                    if tab.loading {
                        if icon_button(ui, Icon::Stop, true, "Stop loading") {
                            actions.push(ChromeAction::Stop);
                        }
                    } else if icon_button(ui, Icon::Reload, true, "Reload") {
                        actions.push(ChromeAction::Reload);
                    }
                    self.show_address_bar(ui, tab, actions);
                });
                if let Some(hint) = &self.hint {
                    ui.label(
                        egui::RichText::new(hint)
                            .font(theme::font_hint())
                            .color(theme::TEAL),
                    );
                }
                if tab.loading {
                    draw_loading_bar(ui);
                }
            });
    }

    fn show_address_bar(&mut self, ui: &mut egui::Ui, tab: &Tab, actions: &mut Vec<ChromeAction>) {
        let bg = if self.address_focused {
            theme::ADDRESS_BG_FOCUSED
        } else {
            theme::ADDRESS_BG
        };
        let width = ui.available_width();
        let frame = egui::Frame::new()
            .fill(bg)
            .corner_radius(CornerRadius::same(theme::RADIUS_ADDRESS))
            .inner_margin(egui::Margin::symmetric(14, 7));
        frame.show(ui, |ui| {
            ui.set_width((width - 28.0).max(80.0));
            ui.horizontal(|ui| {
                // Secure indicator: teal dot for https, muted
                // otherwise. A real lock glyph waits for the icon
                // set; a dot never pretends to be one.
                let secure = tab.url.starts_with("https://");
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                ui.painter().circle_filled(
                    rect.center(),
                    3.5,
                    if secure {
                        theme::TEAL
                    } else {
                        theme::TEXT_DISABLED
                    },
                );
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.address_text)
                        .id(self.address_id)
                        .frame(egui::Frame::NONE)
                        .font(theme::font_address())
                        .text_color(theme::TEXT)
                        .hint_text("Type a web address")
                        .desired_width(ui.available_width()),
                );
                if self.focus_address_requested {
                    response.request_focus();
                    // Select the whole address, like every browser:
                    // Ctrl+L then typing replaces it.
                    let id = self.address_id;
                    if let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), id) {
                        let end = egui::text::CCursor::new(self.address_text.chars().count());
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                end,
                            )));
                        state.store(ui.ctx(), id);
                    }
                    self.focus_address_requested = false;
                }
                self.address_focused = response.has_focus();

                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if response.lost_focus() && enter {
                    match resolve_address_input(&self.address_text) {
                        AddressAction::Navigate(url) => {
                            self.hint = None;
                            self.address_text = url.clone();
                            actions.push(ChromeAction::Navigate(url));
                        }
                        AddressAction::NotUrl => {
                            // No search engine is decided yet, so
                            // say so instead of guessing one.
                            self.hint = Some(
                                "Search isn't set up yet — type a web address, \
                                 like example.com"
                                    .to_owned(),
                            );
                        }
                        AddressAction::Empty => {}
                    }
                }
                if self.address_focused && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.address_text = address_display(&tab.url).to_owned();
                    self.hint = None;
                    response.surrender_focus();
                    self.address_focused = false;
                }
            });
        });
    }
}

/// One tab: favicon placeholder (or spinner while loading),
/// display title and a close button. Click activates, the close
/// button and middle click close.
fn draw_tab(
    ui: &mut egui::Ui,
    tab: &Tab,
    active: bool,
    width: f32,
    actions: &mut Vec<ChromeAction>,
) {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, theme::TAB_HEIGHT), Sense::click());
    let painter = ui.painter_at(rect);

    // The close button's hit area, inside the tab's right edge.
    // One interact for the whole tab, resolved by click position,
    // so a close click can never also activate the tab.
    let close_rect = Rect::from_center_size(
        Pos2::new(rect.max.x - 16.0, rect.center().y),
        Vec2::splat(20.0),
    );
    let hover_pos = response.hover_pos();
    let close_hovered = hover_pos.is_some_and(|pos| close_rect.contains(pos));

    if active {
        painter.rect_filled(
            rect,
            CornerRadius {
                nw: theme::RADIUS_TAB,
                ne: theme::RADIUS_TAB,
                sw: 4,
                se: 4,
            },
            theme::TAB_ACTIVE_BG,
        );
        // Teal underline: the active tab marker from the design.
        let underline = Rect::from_min_max(
            Pos2::new(rect.min.x + 12.0, rect.max.y - 2.0),
            Pos2::new(rect.min.x + 44.0, rect.max.y),
        );
        painter.rect_filled(underline, CornerRadius::same(1), theme::TEAL);
    } else if response.hovered() {
        painter.rect_filled(
            rect,
            CornerRadius {
                nw: theme::RADIUS_TAB,
                ne: theme::RADIUS_TAB,
                sw: 4,
                se: 4,
            },
            theme::HOVER_BG,
        );
    }

    let icon_center = Pos2::new(rect.min.x + 20.0, rect.center().y);
    if tab.loading {
        let spinner_rect = Rect::from_center_size(icon_center, Vec2::splat(16.0));
        ui.put(
            spinner_rect,
            egui::Spinner::new().size(14.0).color(theme::TEAL),
        );
    } else {
        draw_favicon_placeholder(&painter, icon_center, tab, active);
    }

    let title_pos = Pos2::new(rect.min.x + 36.0, rect.center().y);
    let title_rect = Rect::from_min_max(
        title_pos - Vec2::new(0.0, 9.0),
        Pos2::new(close_rect.min.x - 4.0, rect.center().y + 9.0),
    );
    if title_rect.width() > 8.0 {
        painter.with_clip_rect(title_rect).text(
            title_pos,
            Align2::LEFT_CENTER,
            tab.display_title(),
            theme::font_tab(),
            if active {
                theme::TEXT
            } else {
                theme::TEXT_MUTED
            },
        );
    }

    // Close ×, with a hover disc so the target reads clearly.
    if close_hovered {
        painter.circle_filled(close_rect.center(), 9.0, theme::HOVER_BG);
    }
    let close_color = if close_hovered || active {
        theme::TEXT
    } else {
        theme::TEXT_MUTED
    };
    let close_stroke = Stroke::new(1.5, close_color);
    let c = close_rect.center();
    painter.line_segment(
        [c + Vec2::new(-4.0, -4.0), c + Vec2::new(4.0, 4.0)],
        close_stroke,
    );
    painter.line_segment(
        [c + Vec2::new(4.0, -4.0), c + Vec2::new(-4.0, 4.0)],
        close_stroke,
    );

    if response.middle_clicked() {
        actions.push(ChromeAction::CloseTab(tab.id));
    } else if response.clicked() {
        let on_close = ui
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|pos| close_rect.contains(pos));
        if on_close {
            actions.push(ChromeAction::CloseTab(tab.id));
        } else if !active {
            actions.push(ChromeAction::ActivateTab(tab.id));
        }
    }
    response.on_hover_text(tab.display_title());
}

/// Rounded square in brand colors with the site's first letter,
/// until real favicons are fetched. Dimmed on inactive tabs.
fn draw_favicon_placeholder(painter: &egui::Painter, center: Pos2, tab: &Tab, active: bool) {
    let rect = Rect::from_center_size(center, Vec2::splat(18.0));
    painter.rect_filled(
        rect,
        CornerRadius::same(5),
        theme::TEAL.gamma_multiply(if active { 0.55 } else { 0.3 }),
    );
    let letter = tab
        .display_title()
        .chars()
        .next()
        .unwrap_or('F')
        .to_uppercase()
        .next()
        .unwrap_or('F');
    painter.text(
        center,
        Align2::CENTER_CENTER,
        letter.to_string(),
        FontId::proportional(11.0),
        if active {
            Color32::WHITE
        } else {
            theme::TEXT_MUTED
        },
    );
}

#[derive(Clone, Copy)]
enum Icon {
    Back,
    Forward,
    Reload,
    Stop,
    Plus,
}

/// A 32px icon button with hand-drawn glyphs (no icon font yet).
/// Returns true when clicked; disabled buttons never fire.
fn icon_button(ui: &mut egui::Ui, icon: Icon, enabled: bool, tooltip: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::splat(theme::ICON_BUTTON_SIZE),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let painter = ui.painter_at(rect);
    if enabled && response.hovered() {
        painter.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_BUTTON),
            theme::HOVER_BG,
        );
    }
    let color = if enabled {
        theme::TEXT
    } else {
        theme::TEXT_DISABLED
    };
    let stroke = Stroke::new(1.8, color);
    let c = rect.center();
    match icon {
        Icon::Back => {
            painter.line_segment([c + Vec2::new(6.0, 0.0), c + Vec2::new(-6.0, 0.0)], stroke);
            painter.line_segment(
                [c + Vec2::new(-6.0, 0.0), c + Vec2::new(-1.0, -5.0)],
                stroke,
            );
            painter.line_segment([c + Vec2::new(-6.0, 0.0), c + Vec2::new(-1.0, 5.0)], stroke);
        }
        Icon::Forward => {
            painter.line_segment([c + Vec2::new(-6.0, 0.0), c + Vec2::new(6.0, 0.0)], stroke);
            painter.line_segment([c + Vec2::new(6.0, 0.0), c + Vec2::new(1.0, -5.0)], stroke);
            painter.line_segment([c + Vec2::new(6.0, 0.0), c + Vec2::new(1.0, 5.0)], stroke);
        }
        Icon::Reload => {
            // Open arc with an arrowhead at the gap.
            let radius = 6.5;
            let points: Vec<Pos2> = (0..=24)
                .map(|i| {
                    let angle = -0.6 + (i as f32 / 24.0) * std::f32::consts::TAU * 0.82;
                    c + Vec2::new(angle.cos(), angle.sin()) * radius
                })
                .collect();
            painter.add(egui::Shape::line(points, stroke));
            let tip = c + Vec2::new((-0.6f32).cos(), (-0.6f32).sin()) * radius;
            painter.line_segment([tip, tip + Vec2::new(-1.0, -5.0)], stroke);
            painter.line_segment([tip, tip + Vec2::new(5.0, -1.5)], stroke);
        }
        Icon::Stop => {
            painter.line_segment([c + Vec2::new(-5.0, -5.0), c + Vec2::new(5.0, 5.0)], stroke);
            painter.line_segment([c + Vec2::new(5.0, -5.0), c + Vec2::new(-5.0, 5.0)], stroke);
        }
        Icon::Plus => {
            painter.line_segment([c + Vec2::new(-6.0, 0.0), c + Vec2::new(6.0, 0.0)], stroke);
            painter.line_segment([c + Vec2::new(0.0, -6.0), c + Vec2::new(0.0, 6.0)], stroke);
        }
    }
    let clicked = enabled && response.clicked();
    if enabled {
        response.on_hover_text(tooltip);
    }
    clicked
}

/// Indeterminate teal progress segment along the toolbar's bottom
/// edge while the page loads.
fn draw_loading_bar(ui: &mut egui::Ui) {
    let rect = ui.max_rect();
    let y = rect.max.y - 1.0;
    let width = rect.width();
    let time = ui.input(|i| i.time) as f32;
    // A segment a quarter of the bar wide, sweeping left to right.
    let segment = width * 0.25;
    let offset = (time * 0.7).fract() * (width + segment) - segment;
    let bar = Rect::from_min_max(
        Pos2::new(rect.min.x + offset, y - 1.0),
        Pos2::new(rect.min.x + offset + segment, y + 1.0),
    );
    ui.painter_at(rect)
        .rect_filled(bar, CornerRadius::ZERO, theme::TEAL);
}
