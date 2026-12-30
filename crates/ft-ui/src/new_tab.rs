//! The native New Tab page (design screens 01/02/04): wordmark,
//! greeting, search box, shortcut tiles, Continue card and Tab
//! sleep card, drawn with egui over procedural ridge artwork —
//! no HTML, no CEF browser, no renderer RAM until the tab
//! navigates somewhere real.
//!
//! The page is a pure view: the shell supplies shortcuts,
//! recent pages, memory and the greeting line (all selected in
//! `ft-core`), and executes the [`NewTabAction`]s returned.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use ft_core::{
    display_host, format_memory, format_relative_time, resolve_input, AddressAction, HistoryEntry,
    SearchEngine, Shortcut, TabId,
};

use crate::theme::{self, Palette};

/// What the user asked the New Tab page to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewTabAction {
    /// Navigate this tab (shortcut, recent page, or search).
    Navigate(String),
    /// Footer toggle: switch dark/light theme (persisted).
    ToggleTheme,
    /// Tab sleep card button: sleep inactive tabs now.
    SleepInactive,
}

/// Data the page draws but does not own.
pub struct NewTabData<'a> {
    pub palette: Palette,
    pub search_engine: SearchEngine,
    /// `Good evening · 7:11 PM · Wednesday, December 30`,
    /// formatted in `ft-core` from local time.
    pub greeting_line: &'a str,
    pub shortcuts: &'a [Shortcut],
    pub recent: &'a [HistoryEntry],
    /// Unix seconds, for the Continue card's relative times.
    pub now_unix: i64,
    pub asleep_count: usize,
    pub tab_count: usize,
    /// Process-tree PSS for the Tab sleep card, when measurable.
    pub ram_bytes: Option<u64>,
    /// Automatic tab sleep is enabled (timeout > 0).
    pub sleep_auto: bool,
    /// There is at least one inactive tab that could sleep.
    pub can_sleep_inactive: bool,
}

/// Page-local state: the search text (kept per tab, so switching
/// away and back does not lose a half-typed query) and focus.
pub struct NewTab {
    search_id: egui::Id,
    text: String,
    saved_texts: Vec<(TabId, String)>,
    shown_tab: Option<TabId>,
    focused: bool,
    focus_requested: bool,
    hint: Option<String>,
}

impl NewTab {
    pub fn new() -> Self {
        Self {
            search_id: egui::Id::unique("ft-new-tab-search"),
            text: String::new(),
            saved_texts: Vec::new(),
            shown_tab: None,
            focused: false,
            focus_requested: false,
            hint: None,
        }
    }

    /// Focus the search box next frame — a fresh New Tab page
    /// should be ready to type into.
    pub fn request_focus(&mut self) {
        self.focus_requested = true;
    }

    pub fn search_focused(&self) -> bool {
        self.focused
    }

    /// Drop search-box focus (the tab navigated away).
    pub fn surrender_focus(&mut self, ctx: &egui::Context) {
        ctx.memory_mut(|memory| memory.surrender_focus(self.search_id));
        self.focused = false;
        self.focus_requested = false;
    }

    /// Draw the page inside `rect` (the area under the chrome).
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        tab_id: TabId,
        data: &NewTabData<'_>,
    ) -> Vec<NewTabAction> {
        if self.shown_tab != Some(tab_id) {
            if let Some(previous) = self.shown_tab {
                self.saved_texts.retain(|(id, _)| *id != previous);
                self.saved_texts
                    .push((previous, std::mem::take(&mut self.text)));
                // Closed tabs never come back; cap the memory.
                if self.saved_texts.len() > 32 {
                    self.saved_texts.remove(0);
                }
            }
            self.text = self
                .saved_texts
                .iter()
                .find(|(id, _)| *id == tab_id)
                .map(|(_, text)| text.clone())
                .unwrap_or_default();
            self.shown_tab = Some(tab_id);
            self.hint = None;
            self.focus_requested = true;
        }

        let palette = data.palette;
        let painter = ui.painter_at(rect);
        draw_background(&painter, rect, palette);

        let mut actions = Vec::new();
        let content_w = theme::NEW_TAB_CONTENT_WIDTH.min((rect.width() - 40.0).max(280.0));
        let x0 = rect.center().x - content_w / 2.0;
        // Centre the column when there is room; pin it near the
        // top on short windows so search stays reachable.
        let mut y = rect.min.y + ((rect.height() - 560.0) * 0.4).clamp(18.0, 84.0);

        draw_wordmark(&painter, palette, rect.center().x, y + 24.0);
        y += 62.0;
        painter.text(
            Pos2::new(rect.center().x, y),
            Align2::CENTER_CENTER,
            data.greeting_line,
            theme::font_greeting(),
            palette.text_muted,
        );
        y += 30.0;

        let search_w = 640.0_f32.min(content_w);
        let search_rect = Rect::from_min_size(
            Pos2::new(rect.center().x - search_w / 2.0, y),
            Vec2::new(search_w, theme::NEW_TAB_SEARCH_HEIGHT),
        );
        if let Some(action) = self.show_search(ui, search_rect, data) {
            actions.push(action);
        }
        y += theme::NEW_TAB_SEARCH_HEIGHT;
        if let Some(hint) = &self.hint {
            painter.text(
                Pos2::new(rect.center().x, y + 14.0),
                Align2::CENTER_CENTER,
                hint,
                theme::font_hint(),
                palette.accent_text,
            );
        }
        y += 30.0;

        y = self.show_shortcuts(ui, rect, x0, content_w, y, data, &mut actions);
        y += 26.0;

        self.show_cards(ui, x0, content_w, y, data, &mut actions);
        self.show_footer(ui, rect, palette, &mut actions);
        actions
    }

    fn show_search(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        data: &NewTabData<'_>,
    ) -> Option<NewTabAction> {
        let palette = data.palette;
        let painter = ui.painter_at(rect);
        painter.rect_filled(
            rect,
            CornerRadius::same((theme::NEW_TAB_SEARCH_HEIGHT / 2.0) as u8),
            palette.search_bg,
        );
        painter.rect_stroke(
            rect,
            CornerRadius::same((theme::NEW_TAB_SEARCH_HEIGHT / 2.0) as u8),
            Stroke::new(
                if self.focused { 1.6 } else { 1.0 },
                if self.focused {
                    theme::TEAL
                } else {
                    palette.separator
                },
            ),
            egui::StrokeKind::Inside,
        );

        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        child.add_space(16.0);
        // Engine tile: the configured engine's letter. The
        // engine itself is a profile setting; the tile says
        // where the query will go before it is sent.
        let (tile_rect, tile_response) =
            child.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
        let tile_painter = child.painter_at(tile_rect);
        tile_painter.text(
            tile_rect.center(),
            Align2::CENTER_CENTER,
            data.search_engine.tile_letter().to_string(),
            FontId::proportional(19.0),
            palette.accent_text,
        );
        tile_response.on_hover_text(format!(
            "Searching with {} (search_engine setting)",
            data.search_engine.display_name()
        ));
        let (sep_rect, _) = child.allocate_exact_size(Vec2::new(10.0, 26.0), Sense::hover());
        child.painter_at(sep_rect).line_segment(
            [
                Pos2::new(sep_rect.center().x, sep_rect.min.y),
                Pos2::new(sep_rect.center().x, sep_rect.max.y),
            ],
            Stroke::new(1.0, palette.separator),
        );

        let text_width = (rect.width() - 130.0).max(80.0);
        let response = child.add(
            egui::TextEdit::singleline(&mut self.text)
                .id(self.search_id)
                .frame(egui::Frame::NONE)
                .font(theme::font_search())
                .text_color(palette.text)
                .hint_text("Search the web or type a URL")
                .desired_width(text_width),
        );
        if self.focus_requested {
            response.request_focus();
            self.focus_requested = false;
        }
        self.focused = response.has_focus();

        // Teal arrow button, as designed.
        let (arrow_rect, arrow_response) =
            child.allocate_exact_size(Vec2::splat(42.0), Sense::click());
        let arrow_painter = child.painter_at(arrow_rect);
        arrow_painter.circle_filled(
            arrow_rect.center(),
            19.0,
            if arrow_response.hovered() {
                theme::TEAL.gamma_multiply(1.15)
            } else {
                theme::TEAL
            },
        );
        let c = arrow_rect.center();
        let stroke = Stroke::new(2.0, Color32::WHITE);
        arrow_painter.line_segment([c + Vec2::new(-7.0, 0.0), c + Vec2::new(7.0, 0.0)], stroke);
        arrow_painter.line_segment([c + Vec2::new(2.0, -5.0), c + Vec2::new(7.0, 0.0)], stroke);
        arrow_painter.line_segment([c + Vec2::new(2.0, 5.0), c + Vec2::new(7.0, 0.0)], stroke);
        let arrow_clicked = arrow_response.clicked();
        arrow_response.on_hover_text(format!("Search with {}", data.search_engine.display_name()));

        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let submitted = arrow_clicked || (response.lost_focus() && enter);
        if !submitted {
            return None;
        }
        match resolve_input(&self.text, data.search_engine) {
            AddressAction::Navigate(url) => {
                self.text.clear();
                self.hint = None;
                Some(NewTabAction::Navigate(url))
            }
            AddressAction::NotUrl => {
                self.hint = Some(
                    "FeatherTab can't open that kind of link — try a web address or a search"
                        .to_owned(),
                );
                self.focus_requested = true;
                None
            }
            AddressAction::Empty => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn show_shortcuts(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        x0: f32,
        content_w: f32,
        y: f32,
        data: &NewTabData<'_>,
        actions: &mut Vec<NewTabAction>,
    ) -> f32 {
        let palette = data.palette;
        let painter = ui.painter_at(rect);
        if data.shortcuts.is_empty() {
            // First run (design 04): say how shortcuts appear
            // instead of inventing pinned sites.
            let tile = Rect::from_center_size(
                Pos2::new(rect.center().x, y + 32.0),
                Vec2::splat(theme::SHORTCUT_TILE_SIZE),
            );
            painter.rect_stroke(
                tile,
                CornerRadius::same(theme::RADIUS_TILE),
                Stroke::new(1.0, palette.separator),
                egui::StrokeKind::Inside,
            );
            let c = tile.center();
            let stroke = Stroke::new(1.8, palette.text_muted);
            painter.line_segment([c + Vec2::new(-8.0, 0.0), c + Vec2::new(8.0, 0.0)], stroke);
            painter.line_segment([c + Vec2::new(0.0, -8.0), c + Vec2::new(0.0, 8.0)], stroke);
            painter.text(
                Pos2::new(rect.center().x, y + 82.0),
                Align2::CENTER_CENTER,
                "Pin your favorite sites",
                theme::font_card_title(),
                palette.text,
            );
            painter.text(
                Pos2::new(rect.center().x, y + 104.0),
                Align2::CENTER_CENTER,
                "Bookmark a page (Ctrl+D) and it will appear here.",
                theme::font_hint(),
                palette.text_muted,
            );
            return y + 118.0;
        }

        let fit = ((content_w / theme::SHORTCUT_SLOT_WIDTH) as usize).max(1);
        let shown = &data.shortcuts[..data.shortcuts.len().min(fit)];
        let row_w = shown.len() as f32 * theme::SHORTCUT_SLOT_WIDTH;
        let row_x = x0 + (content_w - row_w) / 2.0;
        for (index, shortcut) in shown.iter().enumerate() {
            let slot = Rect::from_min_size(
                Pos2::new(row_x + index as f32 * theme::SHORTCUT_SLOT_WIDTH, y),
                Vec2::new(theme::SHORTCUT_SLOT_WIDTH, 92.0),
            );
            let response = ui.interact(
                slot,
                egui::Id::unique(("ft-ntp-shortcut", index)),
                Sense::click(),
            );
            let tile = Rect::from_center_size(
                Pos2::new(slot.center().x, y + theme::SHORTCUT_TILE_SIZE / 2.0),
                Vec2::splat(theme::SHORTCUT_TILE_SIZE),
            );
            painter.rect_filled(
                tile,
                CornerRadius::same(theme::RADIUS_TILE),
                if response.hovered() {
                    palette.hover_bg
                } else {
                    palette.tile_bg
                },
            );
            painter.rect_stroke(
                tile,
                CornerRadius::same(theme::RADIUS_TILE),
                Stroke::new(1.0, palette.separator),
                egui::StrokeKind::Inside,
            );
            painter.text(
                tile.center(),
                Align2::CENTER_CENTER,
                shortcut.letter.to_string(),
                FontId::proportional(26.0),
                palette.accent_text,
            );
            painter.text(
                Pos2::new(slot.center().x, y + theme::SHORTCUT_TILE_SIZE + 14.0),
                Align2::CENTER_CENTER,
                truncate(&shortcut.title, 13),
                theme::font_hint(),
                palette.text,
            );
            if response.clicked() {
                actions.push(NewTabAction::Navigate(shortcut.url.clone()));
            }
            response.on_hover_text(&shortcut.url);
        }
        y + 92.0
    }

    fn show_cards(
        &mut self,
        ui: &mut egui::Ui,
        x0: f32,
        content_w: f32,
        y: f32,
        data: &NewTabData<'_>,
        actions: &mut Vec<NewTabAction>,
    ) {
        if content_w >= 620.0 {
            let continue_w = content_w * 0.56;
            let sleep_w = content_w - continue_w - 16.0;
            self.show_continue_card(
                ui,
                Rect::from_min_size(Pos2::new(x0, y), Vec2::new(continue_w, 196.0)),
                data,
                actions,
            );
            self.show_sleep_card(
                ui,
                Rect::from_min_size(
                    Pos2::new(x0 + continue_w + 16.0, y),
                    Vec2::new(sleep_w, 196.0),
                ),
                data,
                actions,
            );
        } else {
            self.show_continue_card(
                ui,
                Rect::from_min_size(Pos2::new(x0, y), Vec2::new(content_w, 196.0)),
                data,
                actions,
            );
            self.show_sleep_card(
                ui,
                Rect::from_min_size(Pos2::new(x0, y + 212.0), Vec2::new(content_w, 196.0)),
                data,
                actions,
            );
        }
    }

    fn show_continue_card(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        data: &NewTabData<'_>,
        actions: &mut Vec<NewTabAction>,
    ) {
        let palette = data.palette;
        let painter = ui.painter_at(rect);
        painter.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_CARD),
            palette.card_bg,
        );
        painter.rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS_CARD),
            Stroke::new(1.0, palette.separator),
            egui::StrokeKind::Inside,
        );
        painter.text(
            Pos2::new(rect.min.x + 20.0, rect.min.y + 24.0),
            Align2::LEFT_CENTER,
            "Continue where you left off",
            theme::font_card_title(),
            palette.text,
        );
        if data.recent.is_empty() {
            painter.text(
                Pos2::new(rect.center().x, rect.min.y + 104.0),
                Align2::CENTER_CENTER,
                "No recent tabs yet",
                theme::font_card_title(),
                palette.text,
            );
            painter.text(
                Pos2::new(rect.center().x, rect.min.y + 130.0),
                Align2::CENTER_CENTER,
                "Pages you visit will appear here.",
                theme::font_hint(),
                palette.text_muted,
            );
            return;
        }
        for (index, entry) in data.recent.iter().take(3).enumerate() {
            let row = Rect::from_min_size(
                Pos2::new(rect.min.x + 10.0, rect.min.y + 48.0 + index as f32 * 47.0),
                Vec2::new(rect.width() - 20.0, 44.0),
            );
            let response = ui.interact(
                row,
                egui::Id::unique(("ft-ntp-recent", index)),
                Sense::click(),
            );
            if response.hovered() {
                painter.rect_filled(
                    row,
                    CornerRadius::same(theme::RADIUS_BUTTON),
                    palette.hover_bg,
                );
            }
            let tile = Rect::from_center_size(
                Pos2::new(row.min.x + 26.0, row.center().y),
                Vec2::splat(32.0),
            );
            painter.rect_filled(tile, CornerRadius::same(9), palette.tile_bg);
            painter.rect_stroke(
                tile,
                CornerRadius::same(9),
                Stroke::new(1.0, palette.separator),
                egui::StrokeKind::Inside,
            );
            let letter = entry
                .title
                .chars()
                .chain(display_host(&entry.url).chars())
                .find(|c| c.is_alphanumeric())
                .unwrap_or('F')
                .to_uppercase()
                .next()
                .unwrap_or('F');
            painter.text(
                tile.center(),
                Align2::CENTER_CENTER,
                letter.to_string(),
                FontId::proportional(15.0),
                palette.accent_text,
            );
            let title = if entry.title.trim().is_empty() {
                display_host(&entry.url)
            } else {
                entry.title.trim().to_owned()
            };
            let text_x = row.min.x + 52.0;
            let max_chars = (((row.max.x - text_x - 12.0) / 7.0) as usize).max(8);
            painter.text(
                Pos2::new(text_x, row.min.y + 14.0),
                Align2::LEFT_CENTER,
                truncate(&title, max_chars),
                theme::font_suggestion(),
                palette.text,
            );
            painter.text(
                Pos2::new(text_x, row.min.y + 31.0),
                Align2::LEFT_CENTER,
                format!(
                    "{} · {}",
                    display_host(&entry.url),
                    format_relative_time(data.now_unix, entry.visited_at)
                ),
                theme::font_hint(),
                palette.text_muted,
            );
            if response.clicked() {
                actions.push(NewTabAction::Navigate(entry.url.clone()));
            }
            response.on_hover_text(&entry.url);
        }
    }

    fn show_sleep_card(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        data: &NewTabData<'_>,
        actions: &mut Vec<NewTabAction>,
    ) {
        let palette = data.palette;
        let painter = ui.painter_at(rect);
        painter.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_CARD),
            palette.sleep_card_bg,
        );
        painter.rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS_CARD),
            Stroke::new(1.0, palette.separator),
            egui::StrokeKind::Inside,
        );
        painter.text(
            Pos2::new(rect.min.x + 20.0, rect.min.y + 24.0),
            Align2::LEFT_CENTER,
            "Tab sleep",
            theme::font_card_title(),
            palette.text,
        );
        // Auto on/off pill, as designed.
        let auto_label = if data.sleep_auto {
            "Auto on"
        } else {
            "Auto off"
        };
        let pill = Rect::from_min_size(
            Pos2::new(rect.max.x - 92.0, rect.min.y + 12.0),
            Vec2::new(72.0, 24.0),
        );
        painter.rect_filled(pill, CornerRadius::same(12), palette.pill_bg);
        painter.circle_filled(
            Pos2::new(pill.min.x + 14.0, pill.center().y),
            3.5,
            theme::TEAL,
        );
        painter.text(
            Pos2::new(pill.min.x + 24.0, pill.center().y),
            Align2::LEFT_CENTER,
            auto_label,
            theme::font_hint(),
            palette.accent_text,
        );

        // The big number is measured RAM in use, never an
        // invented "saved" figure (REQUIREMENT.md).
        let ram_label = data
            .ram_bytes
            .map(format_memory)
            .unwrap_or_else(|| "—".to_owned());
        let ram_width = painter
            .layout_no_wrap(
                ram_label.clone(),
                theme::font_big_number(),
                palette.accent_text,
            )
            .size()
            .x;
        painter.text(
            Pos2::new(rect.min.x + 20.0, rect.min.y + 78.0),
            Align2::LEFT_CENTER,
            ram_label,
            theme::font_big_number(),
            palette.accent_text,
        );
        painter.text(
            Pos2::new(rect.min.x + 28.0 + ram_width, rect.min.y + 88.0),
            Align2::LEFT_CENTER,
            "RAM in use",
            theme::font_hint(),
            palette.text_muted,
        );
        let asleep_label = match data.asleep_count {
            0 => "No tabs asleep".to_owned(),
            1 => "1 tab asleep".to_owned(),
            n => format!("{n} tabs asleep"),
        };
        painter.text(
            Pos2::new(rect.min.x + 20.0, rect.min.y + 112.0),
            Align2::LEFT_CENTER,
            format!(
                "{asleep_label} · {} {} open",
                data.tab_count,
                if data.tab_count == 1 { "tab" } else { "tabs" }
            ),
            theme::font_suggestion(),
            palette.text,
        );
        painter.text(
            Pos2::new(rect.min.x + 20.0, rect.min.y + 132.0),
            Align2::LEFT_CENTER,
            "Sleeping tabs hold no renderer. Click one to wake it.",
            theme::font_hint(),
            palette.text_muted,
        );

        let button = Rect::from_min_size(
            Pos2::new(rect.min.x + 18.0, rect.max.y - 58.0),
            Vec2::new(rect.width() - 36.0, 40.0),
        );
        let response = ui.interact(
            button,
            egui::Id::unique("ft-ntp-sleep-now"),
            if data.can_sleep_inactive {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        painter.rect_filled(
            button,
            CornerRadius::same(10),
            if data.can_sleep_inactive && response.hovered() {
                theme::TEAL.gamma_multiply(0.45)
            } else {
                theme::TEAL.gamma_multiply(0.28)
            },
        );
        painter.text(
            button.center(),
            Align2::CENTER_CENTER,
            if data.can_sleep_inactive {
                "Sleep inactive tabs now"
            } else {
                "No inactive tabs to sleep"
            },
            theme::font_suggestion(),
            if data.can_sleep_inactive {
                palette.accent_text
            } else {
                palette.text_muted
            },
        );
        if data.can_sleep_inactive && response.clicked() {
            actions.push(NewTabAction::SleepInactive);
        }
    }

    fn show_footer(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        palette: Palette,
        actions: &mut Vec<NewTabAction>,
    ) {
        let painter = ui.painter_at(rect);
        painter.text(
            Pos2::new(rect.min.x + 18.0, rect.max.y - 22.0),
            Align2::LEFT_CENTER,
            "No tracking, no telemetry",
            theme::font_hint(),
            palette.text_muted,
        );
        let label = if palette.dark {
            "Light theme"
        } else {
            "Dark theme"
        };
        let button = Rect::from_min_size(
            Pos2::new(rect.max.x - 128.0, rect.max.y - 40.0),
            Vec2::new(110.0, 34.0),
        );
        let response = ui.interact(
            button,
            egui::Id::unique("ft-ntp-theme-toggle"),
            Sense::click(),
        );
        painter.rect_filled(
            button,
            CornerRadius::same(17),
            if response.hovered() {
                palette.hover_bg
            } else {
                palette.card_bg
            },
        );
        painter.rect_stroke(
            button,
            CornerRadius::same(17),
            Stroke::new(1.0, palette.separator),
            egui::StrokeKind::Inside,
        );
        painter.text(
            button.center(),
            Align2::CENTER_CENTER,
            label,
            theme::font_hint(),
            palette.text,
        );
        if response.clicked() {
            actions.push(NewTabAction::ToggleTheme);
        }
        response.on_hover_text("Switch theme (saved in your profile)");
    }
}

impl Default for NewTab {
    fn default() -> Self {
        Self::new()
    }
}

/// Feather tile + "Feather" + teal "Tab", centred on `cx`.
fn draw_wordmark(painter: &egui::Painter, palette: Palette, cx: f32, cy: f32) {
    let font = theme::font_wordmark();
    let feather_w = painter
        .layout_no_wrap("Feather".to_owned(), font.clone(), palette.text)
        .size()
        .x;
    let tab_w = painter
        .layout_no_wrap("Tab".to_owned(), font.clone(), theme::TEAL)
        .size()
        .x;
    let tile_size = 46.0;
    let total = tile_size + 14.0 + feather_w + tab_w;
    let x = cx - total / 2.0;
    let tile = Rect::from_min_size(Pos2::new(x, cy - tile_size / 2.0), Vec2::splat(tile_size));
    painter.rect_filled(tile, CornerRadius::same(13), theme::TEAL);
    // Blue half of the logo gradient, clipped by the tile shape
    // approximation: a triangle over the bottom-right corner.
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(tile.max.x, tile.min.y + 10.0),
            tile.max,
            Pos2::new(tile.min.x + 10.0, tile.max.y),
        ],
        theme::BLUE.gamma_multiply(0.75),
        Stroke::NONE,
    ));
    // White quill.
    let c = tile.center();
    let stroke = Stroke::new(2.6, Color32::WHITE);
    painter.line_segment(
        [c + Vec2::new(-10.0, 10.0), c + Vec2::new(10.0, -10.0)],
        stroke,
    );
    painter.line_segment(
        [c + Vec2::new(-1.0, -10.0), c + Vec2::new(10.0, -10.0)],
        stroke,
    );
    painter.line_segment(
        [c + Vec2::new(10.0, 1.0), c + Vec2::new(10.0, -10.0)],
        stroke,
    );
    painter.line_segment(
        [c + Vec2::new(-5.0, -2.0), c + Vec2::new(4.0, -2.0)],
        Stroke::new(2.0, Color32::WHITE),
    );
    let text_x = x + tile_size + 14.0;
    painter.text(
        Pos2::new(text_x, cy),
        Align2::LEFT_CENTER,
        "Feather",
        font.clone(),
        palette.text,
    );
    painter.text(
        Pos2::new(text_x + feather_w, cy),
        Align2::LEFT_CENTER,
        "Tab",
        font,
        if palette.dark {
            theme::TEAL
        } else {
            theme::TEAL_DARK
        },
    );
}

/// Page background: solid base with layered ridge silhouettes,
/// echoing the design's mountain wallpaper without shipping a
/// photo asset. Deterministic, so it never shimmers.
fn draw_background(painter: &egui::Painter, rect: Rect, palette: Palette) {
    painter.rect_filled(rect, CornerRadius::ZERO, palette.page_bg);
    if palette.dark {
        // A few quiet stars in the upper sky.
        for i in 0..70 {
            let fx = fract((i as f32 * 127.1).sin() * 43_758.547);
            let fy = fract((i as f32 * 311.7).sin() * 12_545.123);
            let pos = Pos2::new(
                rect.min.x + fx * rect.width(),
                rect.min.y + fy * rect.height() * 0.45,
            );
            painter.circle_filled(pos, 1.1, Color32::WHITE.gamma_multiply(0.35));
        }
    }
    draw_ridge(painter, rect, 0.50, 38.0, 1.7, palette.ridge_far);
    draw_ridge(painter, rect, 0.65, 50.0, 4.2, palette.ridge_mid);
    draw_ridge(painter, rect, 0.82, 56.0, 8.9, palette.ridge_near);
}

fn fract(x: f32) -> f32 {
    x - x.floor()
}

fn draw_ridge(
    painter: &egui::Painter,
    rect: Rect,
    base_fraction: f32,
    amplitude: f32,
    seed: f32,
    color: Color32,
) {
    let base_y = rect.min.y + rect.height() * base_fraction;
    let mut points = Vec::new();
    let steps = 48;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = rect.min.x + t * rect.width();
        let y = base_y
            + (t * 9.0 + seed).sin() * amplitude * 0.55
            + (t * 23.0 + seed * 2.3).sin() * amplitude * 0.3
            + (t * 41.0 + seed * 4.1).sin() * amplitude * 0.15;
        points.push(Pos2::new(x, y));
    }
    points.push(rect.max);
    points.push(Pos2::new(rect.min.x, rect.max.y));
    painter.add(egui::Shape::Path(egui::epaint::PathShape {
        points,
        closed: true,
        fill: color,
        stroke: egui::epaint::PathStroke::NONE,
    }));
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
