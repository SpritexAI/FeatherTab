//! Tab strip + toolbar, drawn to the design screens
//! (`docs/design/screens/01-new-tab-dark.png` and
//! `02-new-tab-light.png`): one teal accent, pill address bar,
//! in whichever palette the profile's theme selects.
//!
//! The strip shows every open tab: the active one on the raised
//! surface with the teal underline, inactive ones muted. Tabs
//! shrink as more open (down to a floor; a scrolling overflow
//! strip is a later step). Each tab has a close button, middle
//! click closes too, and the `+` button opens a new tab.
//! Sleeping tabs are dimmed with a moon mark (design 01);
//! clicking one wakes it. The toolbar carries the RAM pill —
//! real process-tree memory and the asleep count — a pin
//! toggle for the active tab (pinned tabs never sleep) and the
//! dark/light theme toggle. Non-URL address text searches on
//! the configured engine.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use ft_core::{
    format_memory, resolve_input, AddressAction, Bookmark, SearchEngine, Suggestion,
    SuggestionSource, Tab, TabId, Tabs, NEW_TAB_URL,
};

use crate::theme::{self, Palette};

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
    /// Star button: bookmark / unbookmark the current page.
    ToggleBookmark,
    /// Pin button: pin / unpin the active tab. Pinned tabs
    /// never sleep.
    TogglePin,
    /// Sun/moon button: switch dark/light theme (persisted).
    ToggleTheme,
}

/// Profile data the chrome draws but does not own: the shell
/// loads bookmarks from the store and computes suggestions for
/// the text typed so far.
pub struct ChromeData<'a> {
    /// Dark or light surfaces for this frame.
    pub palette: Palette,
    /// Engine non-URL address text searches on.
    pub search_engine: SearchEngine,
    pub bookmarks: &'a [Bookmark],
    pub suggestions: &'a [Suggestion],
    /// Whether the active tab's page is bookmarked (star state).
    pub current_bookmarked: bool,
    /// Process-tree RSS in bytes for the RAM pill, sampled by
    /// the shell about once a second. `None` when `/proc` is
    /// unavailable: the pill then shows the asleep count only,
    /// never an invented number.
    pub ram_bytes: Option<u64>,
    /// How many tabs are asleep right now.
    pub asleep_count: usize,
    /// Back is available: the page's own history, or the shell
    /// can return to the New Tab page this tab came from.
    pub can_go_back: bool,
    /// Forward is available, likewise.
    pub can_go_forward: bool,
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
    /// Highlighted suggestion row, if the user arrowed to one.
    suggestion_selected: Option<usize>,
    /// Query the selection belongs to; typing resets it.
    suggestion_query: String,
    /// Esc dismissed the dropdown for the current query.
    suggestions_dismissed: bool,
    /// Last drawn address-bar rect, for dropdown placement.
    address_rect: Option<Rect>,
}

/// What the address bar shows for a tab URL. The New Tab page
/// starts with an empty address bar, like every browser's new
/// tab; `about:blank` is a real (blank) page and shows itself.
fn address_display(url: &str) -> &str {
    if url == NEW_TAB_URL {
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
            suggestion_selected: None,
            suggestion_query: String::new(),
            suggestions_dismissed: false,
            address_rect: None,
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
        self.suggestion_selected = None;
        self.suggestions_dismissed = false;
    }

    /// Text typed so far, so the shell can query suggestions.
    pub fn address_text(&self) -> &str {
        &self.address_text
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
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        tabs: &Tabs,
        data: &ChromeData<'_>,
    ) -> Vec<ChromeAction> {
        let mut actions = Vec::new();
        self.show_tab_strip(ui, tabs, data.palette, &mut actions);
        self.show_toolbar(ui, tabs.active(), data, &mut actions);
        if !data.bookmarks.is_empty() {
            self.show_bookmarks_bar(ui, data.bookmarks, data.palette, &mut actions);
        }
        self.show_suggestions(ui, data.suggestions, data.palette, &mut actions);
        actions
    }

    fn show_bookmarks_bar(
        &mut self,
        ui: &mut egui::Ui,
        bookmarks: &[Bookmark],
        palette: Palette,
        actions: &mut Vec<ChromeAction>,
    ) {
        let frame = egui::Frame::new()
            .fill(palette.toolbar_bg)
            .inner_margin(egui::Margin {
                left: 10,
                right: 10,
                top: 2,
                bottom: 6,
            });
        egui::Panel::top("ft-bookmarks-bar")
            .exact_size(theme::BOOKMARKS_BAR_HEIGHT)
            .frame(frame)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for bookmark in bookmarks {
                        let label = if bookmark.title.trim().is_empty() {
                            bookmark.url.as_str()
                        } else {
                            bookmark.title.trim()
                        };
                        let button = egui::Button::new(
                            egui::RichText::new(truncate(label, 28))
                                .font(theme::font_bookmark())
                                .color(palette.text),
                        )
                        .fill(palette.address_bg)
                        .corner_radius(CornerRadius::same(theme::RADIUS_BUTTON));
                        if ui.add(button).on_hover_text(&bookmark.url).clicked() {
                            actions.push(ChromeAction::Navigate(bookmark.url.clone()));
                        }
                    }
                });
            });
    }

    /// The suggestions dropdown, floating over the page under
    /// the address bar. Keyboard selection lives in
    /// `show_address_bar`; this draws rows and handles clicks.
    fn show_suggestions(
        &mut self,
        ui: &mut egui::Ui,
        suggestions: &[Suggestion],
        palette: Palette,
        actions: &mut Vec<ChromeAction>,
    ) {
        if !self.address_focused
            || self.suggestions_dismissed
            || self.address_text.trim().is_empty()
            || suggestions.is_empty()
        {
            return;
        }
        let Some(address_rect) = self.address_rect else {
            return;
        };
        let mut clicked: Option<String> = None;
        egui::Area::new(egui::Id::unique("ft-suggestions"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(address_rect.min.x, address_rect.max.y + 6.0))
            .show(ui.ctx(), |ui| {
                let frame = egui::Frame::new()
                    .fill(palette.tab_active_bg)
                    .stroke(Stroke::new(1.0, palette.separator))
                    .corner_radius(CornerRadius::same(theme::RADIUS_DROPDOWN))
                    .inner_margin(egui::Margin::same(6));
                frame.show(ui, |ui| {
                    ui.set_width((address_rect.width() - 12.0).max(200.0));
                    ui.vertical(|ui| {
                        for (index, suggestion) in suggestions.iter().enumerate() {
                            let selected = self.suggestion_selected == Some(index);
                            if suggestion_row(ui, palette, suggestion, selected) {
                                clicked = Some(suggestion.url.clone());
                            }
                        }
                    });
                });
            });
        if let Some(url) = clicked {
            self.address_text = url.clone();
            self.hint = None;
            self.suggestion_selected = None;
            self.suggestions_dismissed = true;
            actions.push(ChromeAction::Navigate(url));
        }
    }

    fn show_tab_strip(
        &mut self,
        ui: &mut egui::Ui,
        tabs: &Tabs,
        palette: Palette,
        actions: &mut Vec<ChromeAction>,
    ) {
        let frame = egui::Frame::new()
            .fill(palette.tab_strip_bg)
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
                        draw_tab(ui, palette, tab, tab.id == active_id, tab_width, actions);
                    }
                    if icon_button(ui, palette, Icon::Plus, true, "New tab (Ctrl+T)") {
                        actions.push(ChromeAction::NewTab);
                    }
                    // Brand mark on the right, quiet. Window
                    // controls belong to the window manager.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new("FeatherTab")
                                .font(theme::font_hint())
                                .color(palette.text_muted),
                        );
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 4.0, theme::TEAL);
                    });
                });
            });
    }

    fn show_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        tab: &Tab,
        data: &ChromeData<'_>,
        actions: &mut Vec<ChromeAction>,
    ) {
        let palette = data.palette;
        let height = theme::TOOLBAR_HEIGHT + if self.hint.is_some() { 20.0 } else { 0.0 };
        let frame = egui::Frame::new()
            .fill(palette.toolbar_bg)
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
                    if icon_button(ui, palette, Icon::Back, data.can_go_back, "Back") {
                        actions.push(ChromeAction::Back);
                    }
                    if icon_button(ui, palette, Icon::Forward, data.can_go_forward, "Forward") {
                        actions.push(ChromeAction::Forward);
                    }
                    if tab.loading {
                        if icon_button(ui, palette, Icon::Stop, true, "Stop loading") {
                            actions.push(ChromeAction::Stop);
                        }
                    } else if icon_button(ui, palette, Icon::Reload, true, "Reload") {
                        actions.push(ChromeAction::Reload);
                    }
                    self.show_address_bar(ui, tab, data, actions);
                    ram_pill(ui, palette, data.ram_bytes, data.asleep_count);
                    if pin_button(ui, palette, tab.pinned) {
                        actions.push(ChromeAction::TogglePin);
                    }
                    if theme_button(ui, palette) {
                        actions.push(ChromeAction::ToggleTheme);
                    }
                });
                if let Some(hint) = &self.hint {
                    ui.label(
                        egui::RichText::new(hint)
                            .font(theme::font_hint())
                            .color(palette.accent_text),
                    );
                }
                if tab.loading {
                    draw_loading_bar(ui);
                }
            });
    }

    fn show_address_bar(
        &mut self,
        ui: &mut egui::Ui,
        tab: &Tab,
        data: &ChromeData<'_>,
        actions: &mut Vec<ChromeAction>,
    ) {
        // Typing a new query resets keyboard selection and any
        // Esc dismissal from the previous query.
        if self.suggestion_query != self.address_text {
            self.suggestion_query = self.address_text.clone();
            self.suggestion_selected = None;
            self.suggestions_dismissed = false;
        }
        let palette = data.palette;
        let bg = if self.address_focused {
            palette.address_bg_focused
        } else {
            palette.address_bg
        };
        // Reserve room for the RAM pill and the pin/theme
        // buttons that follow the address bar in the toolbar row.
        let reserved = theme::RAM_PILL_WIDTH + theme::ICON_BUTTON_SIZE * 2.0 + 24.0;
        let width = (ui.available_width() - reserved).max(120.0);
        let frame = egui::Frame::new()
            .fill(bg)
            .corner_radius(CornerRadius::same(theme::RADIUS_ADDRESS))
            .inner_margin(egui::Margin::symmetric(14, 7));
        let frame_response = frame.show(ui, |ui| {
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
                        palette.text_disabled
                    },
                );
                // Reserve room for the star at the right edge.
                let text_width = (ui.available_width() - 34.0).max(60.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.address_text)
                        .id(self.address_id)
                        .frame(egui::Frame::NONE)
                        .font(theme::font_address())
                        .text_color(palette.text)
                        .hint_text("Search or enter address")
                        .desired_width(text_width),
                );
                if star_button(ui, palette, data.current_bookmarked) {
                    actions.push(ChromeAction::ToggleBookmark);
                }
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

                // Arrow keys walk the suggestions. The text field
                // itself ignores Up/Down in single-line mode, so
                // reading them here cannot fight the cursor.
                if self.address_focused && !data.suggestions.is_empty() {
                    let count = data.suggestions.len();
                    if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                        self.suggestions_dismissed = false;
                        self.suggestion_selected = Some(match self.suggestion_selected {
                            None => 0,
                            Some(index) => (index + 1) % count,
                        });
                    }
                    if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                        self.suggestions_dismissed = false;
                        self.suggestion_selected = Some(match self.suggestion_selected {
                            None | Some(0) => count - 1,
                            Some(index) => index - 1,
                        });
                    }
                }

                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if response.lost_focus() && enter {
                    // A keyboard-selected suggestion wins over
                    // resolving the typed text.
                    let selected_url = self
                        .suggestion_selected
                        .and_then(|index| data.suggestions.get(index))
                        .map(|suggestion| suggestion.url.clone());
                    if let Some(url) = selected_url {
                        self.hint = None;
                        self.address_text = url.clone();
                        self.suggestion_selected = None;
                        actions.push(ChromeAction::Navigate(url));
                    } else {
                        match resolve_input(&self.address_text, data.search_engine) {
                            AddressAction::Navigate(url) => {
                                self.hint = None;
                                self.address_text = url.clone();
                                actions.push(ChromeAction::Navigate(url));
                            }
                            AddressAction::NotUrl => {
                                // A refused scheme (javascript:,
                                // data:, …): sent nowhere.
                                self.hint = Some(
                                    "FeatherTab can't open that kind of link — \
                                     try a web address or a search"
                                        .to_owned(),
                                );
                            }
                            AddressAction::Empty => {}
                        }
                    }
                }
                if self.address_focused && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    // The dropdown is open only while it is not
                    // dismissed; suggestions stay non-empty after
                    // dismissal, so keying off them alone would
                    // trap every later Esc in the dismiss branch.
                    let dropdown_open = !self.suggestions_dismissed
                        && !self.address_text.trim().is_empty()
                        && !data.suggestions.is_empty();
                    if dropdown_open {
                        // First Esc only closes the dropdown; the
                        // next one exits address editing below.
                        self.suggestion_selected = None;
                        self.suggestions_dismissed = true;
                    } else {
                        self.address_text = address_display(&tab.url).to_owned();
                        self.hint = None;
                        response.surrender_focus();
                        self.address_focused = false;
                    }
                }
            });
        });
        self.address_rect = Some(frame_response.response.rect);
    }
}

/// Star toggle at the address bar's right edge: filled teal
/// when the page is bookmarked, muted outline otherwise.
/// Hand-drawn polygon, like the other chrome glyphs.
fn star_button(ui: &mut egui::Ui, palette: Palette, bookmarked: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    let painter = ui.painter_at(rect);
    if response.hovered() {
        painter.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_BUTTON),
            palette.hover_bg,
        );
    }
    let center = rect.center();
    let mut points = Vec::with_capacity(10);
    for i in 0..10 {
        let radius = if i % 2 == 0 { 8.0 } else { 3.4 };
        let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
        points.push(center + Vec2::new(angle.cos(), angle.sin()) * radius);
    }
    if bookmarked {
        // A star is concave, so convex_polygon would fill the
        // indentations; a filled path tessellates it correctly.
        painter.add(egui::Shape::Path(egui::epaint::PathShape {
            points,
            closed: true,
            fill: theme::TEAL,
            stroke: egui::epaint::PathStroke::NONE,
        }));
    } else {
        let color = if response.hovered() {
            palette.text
        } else {
            palette.text_muted
        };
        points.push(points[0]);
        painter.add(egui::Shape::line(points, Stroke::new(1.4, color)));
    }
    let clicked = response.clicked();
    response.on_hover_text(if bookmarked {
        "Remove bookmark (Ctrl+D)"
    } else {
        "Bookmark this page (Ctrl+D)"
    });
    clicked
}

/// One dropdown row: source label, title, URL. Returns true
/// when clicked. Hovering does not steal keyboard selection;
/// the highlight is keyboard state, the hover fill is pointer
/// feedback, and either reads clearly on its own.
fn suggestion_row(
    ui: &mut egui::Ui,
    palette: Palette,
    suggestion: &Suggestion,
    selected: bool,
) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(width, theme::SUGGESTION_ROW_HEIGHT),
        Sense::click(),
    );
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_BUTTON),
            theme::TEAL.gamma_multiply(0.28),
        );
    } else if response.hovered() {
        painter.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_BUTTON),
            palette.hover_bg,
        );
    }
    let source = match suggestion.source {
        SuggestionSource::Bookmark => "Bookmark",
        SuggestionSource::History => "History",
    };
    painter.text(
        Pos2::new(rect.min.x + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        source,
        theme::font_hint(),
        palette.accent_text,
    );
    let title = if suggestion.title.trim().is_empty() {
        suggestion.url.as_str()
    } else {
        suggestion.title.trim()
    };
    let text_x = rect.min.x + 78.0;
    let clip = Rect::from_min_max(
        Pos2::new(text_x, rect.min.y),
        Pos2::new(rect.max.x - 8.0, rect.max.y),
    );
    let painter = painter.with_clip_rect(clip);
    painter.text(
        Pos2::new(text_x, rect.min.y + 12.0),
        Align2::LEFT_CENTER,
        title,
        theme::font_suggestion(),
        palette.text,
    );
    painter.text(
        Pos2::new(text_x, rect.min.y + 28.0),
        Align2::LEFT_CENTER,
        &suggestion.url,
        theme::font_hint(),
        palette.text_muted,
    );
    response.clicked()
}

/// Truncate to `max_chars` characters with an ellipsis, on a
/// char boundary (titles are not ASCII-only).
fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// One tab: favicon placeholder (or spinner while loading),
/// display title and a close button. Click activates, the close
/// button and middle click close.
fn draw_tab(
    ui: &mut egui::Ui,
    palette: Palette,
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
            palette.tab_active_bg,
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
            palette.hover_bg,
        );
    }

    let icon_center = Pos2::new(rect.min.x + 20.0, rect.center().y);
    if tab.asleep {
        draw_moon(&painter, palette, icon_center);
    } else if tab.loading {
        let spinner_rect = Rect::from_center_size(icon_center, Vec2::splat(16.0));
        ui.put(
            spinner_rect,
            egui::Spinner::new().size(14.0).color(theme::TEAL),
        );
    } else {
        draw_favicon_placeholder(&painter, palette, icon_center, tab, active);
    }

    if tab.pinned && !tab.asleep {
        // Pinned mark: a small teal pin head at the tab's
        // top-left corner, readable without stealing title room.
        painter.circle_filled(
            Pos2::new(rect.min.x + 7.0, rect.min.y + 7.0),
            3.0,
            theme::TEAL,
        );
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
            if tab.asleep {
                palette.text_asleep
            } else if active {
                palette.text
            } else {
                palette.text_muted
            },
        );
    }

    // Close ×, with a hover disc so the target reads clearly.
    if close_hovered {
        painter.circle_filled(close_rect.center(), 9.0, palette.hover_bg);
    }
    let close_color = if close_hovered || active {
        palette.text
    } else {
        palette.text_muted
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
    if tab.asleep {
        response.on_hover_text(format!("{} — asleep, click to wake", tab.display_title()));
    } else if tab.pinned {
        response.on_hover_text(format!("{} — pinned, never sleeps", tab.display_title()));
    } else {
        response.on_hover_text(tab.display_title());
    }
}

/// Crescent moon: the sleeping mark from the design. A muted
/// disc with a tab-surface-coloured disc cut out of it.
fn draw_moon(painter: &egui::Painter, palette: Palette, center: Pos2) {
    painter.circle_filled(center, 7.0, palette.text_asleep);
    // Cut-out in the strip colour; on hover the crescent still
    // reads clearly against the slightly lighter surface.
    painter.circle_filled(center + Vec2::new(3.5, -2.5), 6.0, palette.tab_strip_bg);
}

/// The RAM pill (design 01/08): real process-tree memory and
/// how many tabs are asleep, always visible in the toolbar.
fn ram_pill(ui: &mut egui::Ui, palette: Palette, ram_bytes: Option<u64>, asleep_count: usize) {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(theme::RAM_PILL_WIDTH, theme::RAM_PILL_HEIGHT),
        Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        CornerRadius::same((theme::RAM_PILL_HEIGHT / 2.0) as u8),
        palette.pill_bg,
    );
    // Feather dot, then the numbers.
    painter.circle_filled(
        Pos2::new(rect.min.x + 16.0, rect.center().y),
        3.5,
        theme::TEAL,
    );
    let label = match ram_bytes {
        Some(bytes) => format!("{} · {} asleep", format_memory(bytes), asleep_count),
        None => format!("{asleep_count} asleep"),
    };
    painter.text(
        Pos2::new(rect.min.x + 27.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        theme::font_pill(),
        palette.accent_text,
    );
    response.on_hover_text(
        "Memory used by FeatherTab and its page processes (RSS).          Sleeping tabs hold no renderer. Ctrl+Shift+S sleeps inactive tabs now.",
    );
}

/// Pin toggle for the active tab: filled teal pin when pinned,
/// muted outline otherwise. Pinned tabs never sleep.
fn pin_button(ui: &mut egui::Ui, palette: Palette, pinned: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::splat(theme::ICON_BUTTON_SIZE), Sense::click());
    let painter = ui.painter_at(rect);
    if response.hovered() {
        painter.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_BUTTON),
            palette.hover_bg,
        );
    }
    let color = if pinned {
        theme::TEAL
    } else if response.hovered() {
        palette.text
    } else {
        palette.text_muted
    };
    let c = rect.center();
    // Pushpin, front view: round head, collar bar, needle.
    let head = c + Vec2::new(0.0, -5.0);
    if pinned {
        painter.circle_filled(head, 4.5, color);
    } else {
        painter.circle_stroke(head, 4.5, Stroke::new(1.5, color));
    }
    painter.line_segment(
        [c + Vec2::new(-5.5, 1.5), c + Vec2::new(5.5, 1.5)],
        Stroke::new(1.8, color),
    );
    painter.line_segment(
        [c + Vec2::new(0.0, 1.5), c + Vec2::new(0.0, 8.5)],
        Stroke::new(1.5, color),
    );
    let clicked = response.clicked();
    response.on_hover_text(if pinned {
        "Unpin tab (pinned tabs never sleep)"
    } else {
        "Pin tab — pinned tabs never sleep"
    });
    clicked
}

/// Dark/light toggle: a sun in dark mode (click for light), a
/// moon in light mode (click for dark). The choice persists in
/// the profile's `theme` setting.
fn theme_button(ui: &mut egui::Ui, palette: Palette) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::splat(theme::ICON_BUTTON_SIZE), Sense::click());
    let painter = ui.painter_at(rect);
    if response.hovered() {
        painter.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_BUTTON),
            palette.hover_bg,
        );
    }
    let c = rect.center();
    let color = if response.hovered() {
        palette.text
    } else {
        palette.text_muted
    };
    if palette.dark {
        // Sun: disc with eight rays.
        painter.circle_stroke(c, 4.5, Stroke::new(1.8, color));
        for i in 0..8 {
            let angle = i as f32 * std::f32::consts::FRAC_PI_4;
            let dir = Vec2::new(angle.cos(), angle.sin());
            painter.line_segment([c + dir * 7.0, c + dir * 9.5], Stroke::new(1.8, color));
        }
    } else {
        // Moon: crescent cut from a disc, like the sleep mark.
        painter.circle_filled(c, 7.5, color);
        painter.circle_filled(c + Vec2::new(3.5, -2.5), 6.5, palette.toolbar_bg);
    }
    let clicked = response.clicked();
    response.on_hover_text(if palette.dark {
        "Switch to light theme"
    } else {
        "Switch to dark theme"
    });
    clicked
}

/// Rounded square in brand colors with the site's first letter,
/// until real favicons are fetched. Dimmed on inactive tabs.
fn draw_favicon_placeholder(
    painter: &egui::Painter,
    palette: Palette,
    center: Pos2,
    tab: &Tab,
    active: bool,
) {
    let rect = Rect::from_center_size(center, Vec2::splat(18.0));
    if tab.is_new_tab() {
        // The feather mark, simplified: teal tile, white quill.
        painter.rect_filled(rect, CornerRadius::same(5), theme::TEAL);
        let stroke = Stroke::new(1.6, Color32::WHITE);
        painter.line_segment(
            [center + Vec2::new(-4.5, 4.5), center + Vec2::new(4.5, -4.5)],
            stroke,
        );
        painter.line_segment(
            [center + Vec2::new(0.5, -4.5), center + Vec2::new(4.5, -4.5)],
            stroke,
        );
        painter.line_segment(
            [center + Vec2::new(4.5, -0.5), center + Vec2::new(4.5, -4.5)],
            stroke,
        );
        return;
    }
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
        if active && palette.dark {
            Color32::WHITE
        } else {
            palette.text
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
fn icon_button(
    ui: &mut egui::Ui,
    palette: Palette,
    icon: Icon,
    enabled: bool,
    tooltip: &str,
) -> bool {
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
            palette.hover_bg,
        );
    }
    let color = if enabled {
        palette.text
    } else {
        palette.text_disabled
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
