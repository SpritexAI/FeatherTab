//! The native screens behind the design files 08–11: Settings,
//! History, Bookmarks and Downloads pages (drawn in the page
//! area like the New Tab page, no CEF browser), plus the find
//! bar and the permission prompt that float over a web page
//! (design 09).
//!
//! Every screen is a pure view: the shell supplies profile data
//! and executes the actions returned. Decisions (grouping,
//! filtering, prompt wording) live in `ft-core`.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use ft_core::{
    bookmark_folders, display_host, download_status_label, filter_bookmarks, filter_downloads,
    format_clock, format_memory, group_history, Bookmark, DownloadRecord, DownloadStatus,
    HistoryEntry, SearchEngine, Settings,
};

use crate::theme::{self, Palette};

// ----------------------------------------------------------------
// Shared bits
// ----------------------------------------------------------------

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Page background + centred content column, as designed: a
/// quiet dark/light surface, content capped at 980px.
fn page_column(ui: &mut egui::Ui, rect: Rect, palette: Palette) -> Rect {
    ui.painter_at(rect)
        .rect_filled(rect, CornerRadius::ZERO, palette.page_bg);
    let width = 980.0_f32.min((rect.width() - 48.0).max(300.0));
    Rect::from_min_size(
        Pos2::new(rect.center().x - width / 2.0, rect.min.y + 34.0),
        Vec2::new(width, (rect.height() - 68.0).max(200.0)),
    )
}

fn page_title(painter: &egui::Painter, palette: Palette, x: f32, y: f32, title: &str) {
    painter.text(
        Pos2::new(x, y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(34.0),
        palette.text,
    );
}

/// A sidebar row: teal-tinted when selected (design 08/11).
fn sidebar_row(ui: &mut egui::Ui, palette: Palette, label: &str, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(216.0, 40.0), Sense::click());
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(rect, CornerRadius::same(10), palette.pill_bg);
    } else if response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(10), palette.hover_bg);
    }
    painter.text(
        Pos2::new(rect.min.x + 16.0, rect.center().y),
        Align2::LEFT_CENTER,
        truncate(label, 26),
        FontId::proportional(14.5),
        if selected {
            palette.accent_text
        } else {
            palette.text
        },
    );
    response.clicked()
}

/// The design's switch: teal track, white knob.
fn toggle(ui: &mut egui::Ui, palette: Palette, on: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(46.0, 26.0), Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        CornerRadius::same(13),
        if on { theme::TEAL } else { palette.hover_bg },
    );
    let knob_x = if on {
        rect.max.x - 13.0
    } else {
        rect.min.x + 13.0
    };
    painter.circle_filled(
        Pos2::new(knob_x, rect.center().y),
        10.0,
        if on {
            Color32::WHITE
        } else {
            palette.text_muted
        },
    );
    response.clicked()
}

/// One settings row: title + explanation left, control right,
/// hairline under (design 08). The closure draws the control
/// and may push actions.
fn setting_row(
    ui: &mut egui::Ui,
    palette: Palette,
    title: &str,
    detail: &str,
    control: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 220.0).max(180.0));
            ui.label(
                egui::RichText::new(title)
                    .font(FontId::proportional(15.0))
                    .color(palette.text),
            );
            ui.label(
                egui::RichText::new(detail)
                    .font(theme::font_hint())
                    .color(palette.text_muted),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
    });
    ui.add_space(4.0);
    let rect = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [
            Pos2::new(rect.min.x, rect.min.y),
            Pos2::new(rect.max.x, rect.min.y),
        ],
        Stroke::new(1.0, palette.separator),
    );
    ui.add_space(10.0);
}

/// Segmented choice (search engine, theme): one teal-selected
/// segment among quiet ones. Returns the clicked index.
fn segmented(
    ui: &mut egui::Ui,
    palette: Palette,
    labels: &[&str],
    selected: usize,
) -> Option<usize> {
    let mut clicked = None;
    // Explicit left-to-right: the settings row places controls
    // right-to-left, which would reverse the segment order.
    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        for (index, label) in labels.iter().enumerate() {
            let is_selected = index == selected;
            let button = egui::Button::new(
                egui::RichText::new(*label)
                    .font(FontId::proportional(13.5))
                    .color(if is_selected {
                        Color32::WHITE
                    } else {
                        palette.text
                    }),
            )
            .fill(if is_selected {
                theme::TEAL_DARK
            } else {
                palette.address_bg
            })
            .corner_radius(CornerRadius::same(9))
            .min_size(Vec2::new(86.0, 34.0));
            if ui.add(button).clicked() && !is_selected {
                clicked = Some(index);
            }
        }
    });
    clicked
}

fn search_field(
    ui: &mut egui::Ui,
    palette: Palette,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    width: f32,
) -> bool {
    let frame = egui::Frame::new()
        .fill(palette.address_bg)
        .corner_radius(CornerRadius::same(20))
        .inner_margin(egui::Margin::symmetric(16, 9));
    let mut changed = false;
    frame.show(ui, |ui| {
        ui.set_width((width - 32.0).max(120.0));
        let response = ui.add(
            egui::TextEdit::singleline(text)
                .id(id)
                .frame(egui::Frame::NONE)
                .font(FontId::proportional(14.5))
                .text_color(palette.text)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
        changed = response.changed();
    });
    changed
}

// ----------------------------------------------------------------
// Settings (design 08)
// ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsAction {
    SetSleepEnabled(bool),
    SetSleepTimeoutMinutes(u32),
    SetNeverSleepPinned(bool),
    SetNeverSleepAudio(bool),
    SetShowRamPill(bool),
    SetSearchEngine(SearchEngine),
    SetTheme(String),
    ClearHistory,
}

pub struct SettingsData<'a> {
    pub palette: Palette,
    pub settings: &'a Settings,
    pub asleep_count: usize,
    pub ram_bytes: Option<u64>,
    pub history_count: i64,
    /// e.g. "0.1.0", for the About section.
    pub version: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsSection {
    General,
    Appearance,
    TabSleep,
    Privacy,
    About,
}

pub struct SettingsPage {
    section: SettingsSection,
    confirm_clear: bool,
}

impl SettingsPage {
    pub fn new() -> Self {
        Self {
            // The design screen opens on Tab sleep, the headline
            // feature; so does the page.
            section: SettingsSection::TabSleep,
            confirm_clear: false,
        }
    }

    /// Jump to the About section (main menu's About row).
    pub fn show_about(&mut self) {
        self.section = SettingsSection::About;
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        data: &SettingsData<'_>,
    ) -> Vec<SettingsAction> {
        let palette = data.palette;
        let column = page_column(ui, rect, palette);
        let painter = ui.painter_at(column);
        page_title(
            &painter,
            palette,
            column.min.x,
            column.min.y + 18.0,
            "Settings",
        );

        let mut actions = Vec::new();
        let body = Rect::from_min_max(Pos2::new(column.min.x, column.min.y + 58.0), column.max);
        let mut body_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(egui::Layout::left_to_right(egui::Align::Min)),
        );
        body_ui.vertical(|ui| {
            ui.set_width(232.0);
            for (section, label) in [
                (SettingsSection::General, "General"),
                (SettingsSection::Appearance, "Appearance"),
                (SettingsSection::TabSleep, "Tab sleep"),
                (SettingsSection::Privacy, "Privacy"),
                (SettingsSection::About, "About"),
            ] {
                if sidebar_row(ui, palette, label, self.section == section) {
                    self.section = section;
                    self.confirm_clear = false;
                }
            }
        });
        body_ui.add_space(36.0);
        egui::ScrollArea::vertical()
            .id_salt("ft-settings-scroll")
            .show(&mut body_ui, |ui| {
                // The body row is left-to-right (sidebar + pane);
                // the pane itself stacks vertically.
                ui.vertical(|ui| {
                    ui.set_width((body.width() - 280.0).max(320.0));
                    match self.section {
                        SettingsSection::General => self.show_general(ui, data, &mut actions),
                        SettingsSection::Appearance => self.show_appearance(ui, data, &mut actions),
                        SettingsSection::TabSleep => self.show_tab_sleep(ui, data, &mut actions),
                        SettingsSection::Privacy => self.show_privacy(ui, data, &mut actions),
                        SettingsSection::About => self.show_about_section(ui, data),
                    }
                });
            });
        actions
    }

    fn section_title(ui: &mut egui::Ui, palette: Palette, title: &str) {
        ui.label(
            egui::RichText::new(title)
                .font(FontId::proportional(24.0))
                .color(palette.text),
        );
        ui.add_space(14.0);
    }

    fn show_general(
        &mut self,
        ui: &mut egui::Ui,
        data: &SettingsData<'_>,
        actions: &mut Vec<SettingsAction>,
    ) {
        let palette = data.palette;
        Self::section_title(ui, palette, "General");
        let engines = [
            SearchEngine::Google,
            SearchEngine::DuckDuckGo,
            SearchEngine::Bing,
        ];
        let labels: Vec<&str> = engines.iter().map(|engine| engine.display_name()).collect();
        let selected = engines
            .iter()
            .position(|engine| engine.setting_name() == data.settings.search_engine)
            .unwrap_or(0);
        setting_row(
            ui,
            palette,
            "Search engine",
            "Used by the address bar and the New Tab search box",
            |ui| {
                if let Some(index) = segmented(ui, palette, &labels, selected) {
                    actions.push(SettingsAction::SetSearchEngine(engines[index]));
                }
            },
        );
    }

    fn show_appearance(
        &mut self,
        ui: &mut egui::Ui,
        data: &SettingsData<'_>,
        actions: &mut Vec<SettingsAction>,
    ) {
        let palette = data.palette;
        Self::section_title(ui, palette, "Appearance");
        let selected = usize::from(data.settings.theme != "light");
        setting_row(ui, palette, "Theme", "Dark or light chrome", |ui| {
            if let Some(index) = segmented(ui, palette, &["Light", "Dark"], selected) {
                actions.push(SettingsAction::SetTheme(
                    if index == 0 { "light" } else { "dark" }.to_owned(),
                ));
            }
        });
        setting_row(
            ui,
            palette,
            "Show RAM use in toolbar",
            "The feather pill next to the address bar",
            |ui| {
                if toggle(ui, palette, data.settings.show_ram_pill) {
                    actions.push(SettingsAction::SetShowRamPill(!data.settings.show_ram_pill));
                }
            },
        );
    }

    fn show_tab_sleep(
        &mut self,
        ui: &mut egui::Ui,
        data: &SettingsData<'_>,
        actions: &mut Vec<SettingsAction>,
    ) {
        let palette = data.palette;
        let settings = data.settings;
        Self::section_title(ui, palette, "Tab sleep");
        setting_row(
            ui,
            palette,
            "Sleep inactive tabs automatically",
            "Free memory from tabs you are not using",
            |ui| {
                if toggle(ui, palette, settings.sleep_enabled) {
                    actions.push(SettingsAction::SetSleepEnabled(!settings.sleep_enabled));
                }
            },
        );
        let mut minutes = settings.sleep_timeout_minutes;
        setting_row(
            ui,
            palette,
            "Sleep after",
            &format!("{} minutes of inactivity", settings.sleep_timeout_minutes),
            |ui| {
                let response = ui.add(
                    egui::DragValue::new(&mut minutes)
                        .range(1..=1440)
                        .speed(1.0)
                        .suffix(" min"),
                );
                if response.changed() && minutes != settings.sleep_timeout_minutes {
                    actions.push(SettingsAction::SetSleepTimeoutMinutes(minutes));
                }
            },
        );
        setting_row(
            ui,
            palette,
            "Never sleep tabs playing audio",
            "Music and calls keep playing",
            |ui| {
                if toggle(ui, palette, settings.never_sleep_audio) {
                    actions.push(SettingsAction::SetNeverSleepAudio(
                        !settings.never_sleep_audio,
                    ));
                }
            },
        );
        setting_row(
            ui,
            palette,
            "Never sleep pinned tabs",
            "Pinned tabs always stay awake",
            |ui| {
                if toggle(ui, palette, settings.never_sleep_pinned) {
                    actions.push(SettingsAction::SetNeverSleepPinned(
                        !settings.never_sleep_pinned,
                    ));
                }
            },
        );
        // Live state, real numbers only (design 08's teal card).
        let card = egui::Frame::new()
            .fill(palette.pill_bg)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(18, 14));
        card.show(ui, |ui| {
            let ram = data
                .ram_bytes
                .map(|bytes| format!(" · {} in use", format_memory(bytes)))
                .unwrap_or_default();
            ui.label(
                egui::RichText::new(format!(
                    "{} {} asleep now{}",
                    data.asleep_count,
                    if data.asleep_count == 1 {
                        "tab"
                    } else {
                        "tabs"
                    },
                    ram
                ))
                .font(FontId::proportional(15.0))
                .color(palette.accent_text),
            );
        });
    }

    fn show_privacy(
        &mut self,
        ui: &mut egui::Ui,
        data: &SettingsData<'_>,
        actions: &mut Vec<SettingsAction>,
    ) {
        let palette = data.palette;
        Self::section_title(ui, palette, "Privacy");
        ui.label(
            egui::RichText::new(
                "History, bookmarks and settings stay on this device. \
                 FeatherTab has no account and no telemetry.",
            )
            .font(FontId::proportional(14.0))
            .color(palette.text_muted),
        );
        ui.add_space(14.0);
        let confirm = self.confirm_clear;
        setting_row(
            ui,
            palette,
            "Clear history",
            &format!("{} pages in history", data.history_count),
            |ui| {
                let label = if confirm {
                    "Confirm clear"
                } else {
                    "Clear history"
                };
                let button = egui::Button::new(
                    egui::RichText::new(label)
                        .font(FontId::proportional(13.5))
                        .color(if confirm {
                            Color32::WHITE
                        } else {
                            palette.text
                        }),
                )
                .fill(if confirm {
                    Color32::from_rgb(0xb0, 0x3a, 0x2e)
                } else {
                    palette.address_bg
                })
                .corner_radius(CornerRadius::same(9))
                .min_size(Vec2::new(130.0, 34.0));
                if ui.add(button).clicked() {
                    if confirm {
                        actions.push(SettingsAction::ClearHistory);
                        self.confirm_clear = false;
                    } else {
                        self.confirm_clear = true;
                    }
                }
            },
        );
    }

    fn show_about_section(&mut self, ui: &mut egui::Ui, data: &SettingsData<'_>) {
        let palette = data.palette;
        Self::section_title(ui, palette, "About");
        ui.label(
            egui::RichText::new(format!("FeatherTab {}", data.version))
                .font(FontId::proportional(17.0))
                .color(palette.text),
        );
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(
                "Many tabs, low RAM. A lightweight browser that puts \
                 inactive tabs to sleep instead of letting them eat \
                 your memory.",
            )
            .font(FontId::proportional(14.0))
            .color(palette.text_muted),
        );
        ui.add_space(10.0);
        ui.label(
            egui::RichText::new("Free software under the GNU GPL v3.")
                .font(theme::font_hint())
                .color(palette.text_muted),
        );
    }
}

impl Default for SettingsPage {
    fn default() -> Self {
        Self::new()
    }
}

// ----------------------------------------------------------------
// History (design 10)
// ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryAction {
    Navigate(String),
    Delete(String),
    Clear,
    /// The search text changed; the shell re-queries the store
    /// so search covers all history, not just the loaded page.
    SearchChanged(String),
}

pub struct HistoryData<'a> {
    pub palette: Palette,
    pub entries: &'a [HistoryEntry],
    pub now_unix: i64,
    pub utc_offset_secs: i64,
}

pub struct HistoryPage {
    search_id: egui::Id,
    query: String,
    confirm_clear: bool,
}

impl HistoryPage {
    pub fn new() -> Self {
        Self {
            search_id: egui::Id::unique("ft-history-search"),
            query: String::new(),
            confirm_clear: false,
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        data: &HistoryData<'_>,
    ) -> Vec<HistoryAction> {
        let palette = data.palette;
        let column = page_column(ui, rect, palette);
        let painter = ui.painter_at(column);
        page_title(
            &painter,
            palette,
            column.min.x,
            column.min.y + 18.0,
            "History",
        );

        let mut actions = Vec::new();
        let body = Rect::from_min_max(Pos2::new(column.min.x, column.min.y + 58.0), column.max);
        let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body));
        body_ui.horizontal(|ui| {
            let search_width = (body.width() - 190.0).max(240.0);
            if search_field(
                ui,
                palette,
                self.search_id,
                &mut self.query,
                "Search history",
                search_width,
            ) {
                actions.push(HistoryAction::SearchChanged(self.query.clone()));
            }
            let label = if self.confirm_clear {
                "Confirm clear"
            } else {
                "Clear history"
            };
            let button = egui::Button::new(
                egui::RichText::new(label)
                    .font(FontId::proportional(13.5))
                    .color(if self.confirm_clear {
                        Color32::WHITE
                    } else {
                        palette.text
                    }),
            )
            .fill(if self.confirm_clear {
                Color32::from_rgb(0xb0, 0x3a, 0x2e)
            } else {
                palette.address_bg
            })
            .corner_radius(CornerRadius::same(20))
            .min_size(Vec2::new(150.0, 40.0));
            if ui.add(button).clicked() {
                if self.confirm_clear {
                    actions.push(HistoryAction::Clear);
                    self.confirm_clear = false;
                } else {
                    self.confirm_clear = true;
                }
            }
        });
        body_ui.add_space(18.0);

        let groups = group_history(data.entries, data.now_unix, data.utc_offset_secs);
        if groups.is_empty() {
            body_ui.label(
                egui::RichText::new(if self.query.trim().is_empty() {
                    "No history yet. Pages you visit will appear here."
                } else {
                    "No pages match that search."
                })
                .font(FontId::proportional(14.5))
                .color(palette.text_muted),
            );
            return actions;
        }
        egui::ScrollArea::vertical()
            .id_salt("ft-history-scroll")
            .show(&mut body_ui, |ui| {
                for group in &groups {
                    ui.label(
                        egui::RichText::new(&group.label)
                            .font(FontId::proportional(16.0))
                            .color(palette.accent_text),
                    );
                    ui.add_space(6.0);
                    for entry in &group.entries {
                        if let Some(action) = history_row(ui, palette, entry, data) {
                            actions.push(action);
                        }
                        ui.add_space(8.0);
                    }
                    ui.add_space(12.0);
                }
            });
        actions
    }
}

impl Default for HistoryPage {
    fn default() -> Self {
        Self::new()
    }
}

fn history_row(
    ui: &mut egui::Ui,
    palette: Palette,
    entry: &HistoryEntry,
    data: &HistoryData<'_>,
) -> Option<HistoryAction> {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        CornerRadius::same(12),
        if response.hovered() {
            palette.hover_bg
        } else {
            palette.card_bg
        },
    );
    painter.circle_filled(
        Pos2::new(rect.min.x + 28.0, rect.center().y),
        10.0,
        theme::TEAL.gamma_multiply(0.75),
    );
    let title = if entry.title.trim().is_empty() {
        entry.url.as_str()
    } else {
        entry.title.trim()
    };
    let text_clip = Rect::from_min_max(
        Pos2::new(rect.min.x + 52.0, rect.min.y),
        Pos2::new(rect.max.x - 130.0, rect.max.y),
    );
    let text_painter = painter.with_clip_rect(text_clip);
    text_painter.text(
        Pos2::new(rect.min.x + 52.0, rect.min.y + 19.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(14.5),
        palette.text,
    );
    text_painter.text(
        Pos2::new(rect.min.x + 52.0, rect.min.y + 39.0),
        Align2::LEFT_CENTER,
        display_host(&entry.url),
        theme::font_hint(),
        palette.text_muted,
    );
    painter.text(
        Pos2::new(rect.max.x - 44.0, rect.center().y),
        Align2::RIGHT_CENTER,
        format_clock(entry.visited_at, data.utc_offset_secs),
        theme::font_hint(),
        palette.text_muted,
    );
    // Delete × at the right edge; its click wins over the row's.
    let delete_rect = Rect::from_center_size(
        Pos2::new(rect.max.x - 24.0, rect.center().y),
        Vec2::splat(28.0),
    );
    let delete_hovered = response
        .hover_pos()
        .is_some_and(|pos| delete_rect.contains(pos));
    let c = delete_rect.center();
    let stroke = Stroke::new(
        1.6,
        if delete_hovered {
            palette.text
        } else {
            palette.text_muted
        },
    );
    painter.line_segment([c + Vec2::new(-4.0, -4.0), c + Vec2::new(4.0, 4.0)], stroke);
    painter.line_segment([c + Vec2::new(4.0, -4.0), c + Vec2::new(-4.0, 4.0)], stroke);

    if response.clicked() {
        let on_delete = ui
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|pos| delete_rect.contains(pos));
        return Some(if on_delete {
            HistoryAction::Delete(entry.url.clone())
        } else {
            HistoryAction::Navigate(entry.url.clone())
        });
    }
    response.on_hover_text(&entry.url);
    None
}

// ----------------------------------------------------------------
// Bookmarks (design 11)
// ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BookmarksAction {
    Navigate(String),
    Delete(i64),
    Rename(i64, String),
}

pub struct BookmarksData<'a> {
    pub palette: Palette,
    pub bookmarks: &'a [Bookmark],
}

pub struct BookmarksPage {
    search_id: egui::Id,
    query: String,
    /// `None` = all bookmarks; `Some("")` = the bookmarks bar.
    folder: Option<String>,
    renaming: Option<(i64, String)>,
}

impl BookmarksPage {
    pub fn new() -> Self {
        Self {
            search_id: egui::Id::unique("ft-bookmarks-search"),
            query: String::new(),
            folder: None,
            renaming: None,
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        data: &BookmarksData<'_>,
    ) -> Vec<BookmarksAction> {
        let palette = data.palette;
        let column = page_column(ui, rect, palette);
        let painter = ui.painter_at(column);
        page_title(
            &painter,
            palette,
            column.min.x,
            column.min.y + 18.0,
            "Bookmarks",
        );

        let mut actions = Vec::new();
        let body = Rect::from_min_max(Pos2::new(column.min.x, column.min.y + 58.0), column.max);
        let mut body_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(egui::Layout::left_to_right(egui::Align::Min)),
        );
        let folders = bookmark_folders(data.bookmarks);
        body_ui.vertical(|ui| {
            ui.set_width(232.0);
            let all_label = format!("All bookmarks ({})", data.bookmarks.len());
            if sidebar_row(ui, palette, &all_label, self.folder.is_none()) {
                self.folder = None;
            }
            for (folder, count) in &folders {
                let name = if folder.is_empty() {
                    "Bookmarks bar"
                } else {
                    folder.as_str()
                };
                let label = format!("{name} ({count})");
                let selected = self.folder.as_deref() == Some(folder.as_str());
                if sidebar_row(ui, palette, &label, selected) {
                    self.folder = Some(folder.clone());
                }
            }
        });
        body_ui.add_space(36.0);
        body_ui.vertical(|ui| {
            ui.set_width((body.width() - 280.0).max(320.0));
            search_field(
                ui,
                palette,
                self.search_id,
                &mut self.query,
                "Search bookmarks",
                ui.available_width(),
            );
            ui.add_space(16.0);
            let visible = filter_bookmarks(data.bookmarks, self.folder.as_deref(), &self.query);
            if visible.is_empty() {
                ui.label(
                    egui::RichText::new(if data.bookmarks.is_empty() {
                        "No bookmarks yet. Press Ctrl+D on a page to add one."
                    } else {
                        "No bookmarks match."
                    })
                    .font(FontId::proportional(14.5))
                    .color(palette.text_muted),
                );
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt("ft-bookmarks-scroll")
                .show(ui, |ui| {
                    for bookmark in &visible {
                        if let Some(action) = self.bookmark_row(ui, palette, bookmark) {
                            actions.push(action);
                        }
                        ui.add_space(8.0);
                    }
                });
        });
        actions
    }

    fn bookmark_row(
        &mut self,
        ui: &mut egui::Ui,
        palette: Palette,
        bookmark: &Bookmark,
    ) -> Option<BookmarksAction> {
        let width = ui.available_width();
        let renaming = matches!(&self.renaming, Some((id, _)) if *id == bookmark.id);
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(
            rect,
            CornerRadius::same(12),
            if response.hovered() && !renaming {
                palette.hover_bg
            } else {
                palette.card_bg
            },
        );
        painter.circle_filled(
            Pos2::new(rect.min.x + 28.0, rect.center().y),
            10.0,
            theme::TEAL.gamma_multiply(0.75),
        );

        if renaming {
            // Inline rename: text field + Save/Cancel over the row.
            let field_rect = Rect::from_min_max(
                Pos2::new(rect.min.x + 52.0, rect.min.y + 10.0),
                Pos2::new(rect.max.x - 170.0, rect.max.y - 10.0),
            );
            let mut action = None;
            let mut close = false;
            if let Some((_, text)) = &mut self.renaming {
                let response = ui.put(
                    field_rect,
                    egui::TextEdit::singleline(text)
                        .font(FontId::proportional(14.5))
                        .text_color(palette.text),
                );
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if response.lost_focus() && enter && !text.trim().is_empty() {
                    action = Some(BookmarksAction::Rename(bookmark.id, text.clone()));
                    close = true;
                }
            }
            let save_rect = Rect::from_min_size(
                Pos2::new(rect.max.x - 160.0, rect.min.y + 12.0),
                Vec2::new(70.0, 32.0),
            );
            let cancel_rect = Rect::from_min_size(
                Pos2::new(rect.max.x - 82.0, rect.min.y + 12.0),
                Vec2::new(70.0, 32.0),
            );
            if ui
                .put(save_rect, egui::Button::new("Save").fill(theme::TEAL_DARK))
                .clicked()
            {
                if let Some((_, text)) = &self.renaming {
                    if !text.trim().is_empty() {
                        action = Some(BookmarksAction::Rename(bookmark.id, text.clone()));
                    }
                }
                close = true;
            }
            if ui.put(cancel_rect, egui::Button::new("Cancel")).clicked() {
                close = true;
            }
            if close {
                self.renaming = None;
            }
            return action;
        }

        let title = if bookmark.title.trim().is_empty() {
            bookmark.url.as_str()
        } else {
            bookmark.title.trim()
        };
        let text_clip = Rect::from_min_max(
            Pos2::new(rect.min.x + 52.0, rect.min.y),
            Pos2::new(rect.max.x - 150.0, rect.max.y),
        );
        let text_painter = painter.with_clip_rect(text_clip);
        text_painter.text(
            Pos2::new(rect.min.x + 52.0, rect.min.y + 19.0),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(14.5),
            palette.text,
        );
        let detail = if bookmark.folder.is_empty() {
            bookmark.url.clone()
        } else {
            format!("{} · {}", bookmark.folder, bookmark.url)
        };
        text_painter.text(
            Pos2::new(rect.min.x + 52.0, rect.min.y + 39.0),
            Align2::LEFT_CENTER,
            detail,
            theme::font_hint(),
            palette.text_muted,
        );
        // Rename / Delete text buttons at the right edge.
        let rename_rect = Rect::from_min_size(
            Pos2::new(rect.max.x - 142.0, rect.min.y + 14.0),
            Vec2::new(64.0, 28.0),
        );
        let delete_rect = Rect::from_min_size(
            Pos2::new(rect.max.x - 72.0, rect.min.y + 14.0),
            Vec2::new(60.0, 28.0),
        );
        for (button_rect, label) in [(rename_rect, "Rename"), (delete_rect, "Delete")] {
            let hovered = response
                .hover_pos()
                .is_some_and(|pos| button_rect.contains(pos));
            painter.text(
                button_rect.center(),
                Align2::CENTER_CENTER,
                label,
                theme::font_hint(),
                if hovered {
                    palette.accent_text
                } else {
                    palette.text_muted
                },
            );
        }
        if response.clicked() {
            let pos = ui.input(|i| i.pointer.interact_pos());
            if pos.is_some_and(|pos| delete_rect.contains(pos)) {
                return Some(BookmarksAction::Delete(bookmark.id));
            }
            if pos.is_some_and(|pos| rename_rect.contains(pos)) {
                self.renaming = Some((bookmark.id, title.to_owned()));
                return None;
            }
            return Some(BookmarksAction::Navigate(bookmark.url.clone()));
        }
        response.on_hover_text(&bookmark.url);
        None
    }
}

impl Default for BookmarksPage {
    fn default() -> Self {
        Self::new()
    }
}

// ----------------------------------------------------------------
// Downloads (about:downloads)
// ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadsAction {
    /// Cancel the in-progress download with this record id.
    Cancel(i64),
    /// Open the downloaded file with its default app.
    Open(i64),
    /// Show the file in its folder.
    ShowInFolder(i64),
    /// Remove the history row; the file itself stays.
    Remove(i64),
    /// Clear finished history (in-progress rows stay).
    ClearFinished,
}

pub struct DownloadsData<'a> {
    pub palette: Palette,
    /// Download history, newest first (live rows included).
    pub downloads: &'a [DownloadRecord],
    /// Where downloads land, shown under the title.
    pub download_dir: &'a str,
}

pub struct DownloadsPage {
    search_id: egui::Id,
    query: String,
    confirm_clear: bool,
}

impl DownloadsPage {
    pub fn new() -> Self {
        Self {
            search_id: egui::Id::unique("ft-downloads-search"),
            query: String::new(),
            confirm_clear: false,
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        data: &DownloadsData<'_>,
    ) -> Vec<DownloadsAction> {
        let palette = data.palette;
        let column = page_column(ui, rect, palette);
        let painter = ui.painter_at(column);
        page_title(
            &painter,
            palette,
            column.min.x,
            column.min.y + 18.0,
            "Downloads",
        );
        painter.text(
            Pos2::new(column.min.x, column.min.y + 44.0),
            Align2::LEFT_CENTER,
            format!("Saving to {}", data.download_dir),
            theme::font_hint(),
            palette.text_muted,
        );

        let mut actions = Vec::new();
        let body = Rect::from_min_max(Pos2::new(column.min.x, column.min.y + 66.0), column.max);
        let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body));
        body_ui.horizontal(|ui| {
            let search_width = (body.width() - 220.0).max(240.0);
            search_field(
                ui,
                palette,
                self.search_id,
                &mut self.query,
                "Search downloads",
                search_width,
            );
            let has_finished = data
                .downloads
                .iter()
                .any(|download| !download.status.is_active());
            let label = if self.confirm_clear {
                "Confirm clear"
            } else {
                "Clear finished"
            };
            let button = egui::Button::new(
                egui::RichText::new(label)
                    .font(FontId::proportional(13.5))
                    .color(if self.confirm_clear {
                        Color32::WHITE
                    } else if has_finished {
                        palette.text
                    } else {
                        palette.text_disabled
                    }),
            )
            .fill(if self.confirm_clear {
                Color32::from_rgb(0xb0, 0x3a, 0x2e)
            } else {
                palette.address_bg
            })
            .corner_radius(CornerRadius::same(20))
            .min_size(Vec2::new(170.0, 40.0));
            if ui.add_enabled(has_finished, button).clicked() {
                if self.confirm_clear {
                    actions.push(DownloadsAction::ClearFinished);
                    self.confirm_clear = false;
                } else {
                    self.confirm_clear = true;
                }
            }
        });
        body_ui.add_space(18.0);

        let visible = filter_downloads(data.downloads, &self.query);
        if visible.is_empty() {
            body_ui.label(
                egui::RichText::new(if data.downloads.is_empty() {
                    "No downloads yet. Files you download will appear here."
                } else {
                    "No downloads match that search."
                })
                .font(FontId::proportional(14.5))
                .color(palette.text_muted),
            );
            return actions;
        }
        egui::ScrollArea::vertical()
            .id_salt("ft-downloads-scroll")
            .show(&mut body_ui, |ui| {
                for download in &visible {
                    if let Some(action) = download_page_row(ui, palette, download) {
                        actions.push(action);
                    }
                    ui.add_space(8.0);
                }
            });
        actions
    }
}

impl Default for DownloadsPage {
    fn default() -> Self {
        Self::new()
    }
}

/// One full-width download row on the Downloads page.
fn download_page_row(
    ui: &mut egui::Ui,
    palette: Palette,
    download: &DownloadRecord,
) -> Option<DownloadsAction> {
    let mut chosen = None;
    let frame = egui::Frame::new()
        .fill(palette.card_bg)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(16, 12));
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            // File tile: teal while running or complete, muted
            // once cancelled/interrupted.
            let (tile, _) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
            let painter = ui.painter_at(tile);
            painter.rect_filled(
                tile,
                CornerRadius::same(10),
                if download.status.is_active() || download.status == DownloadStatus::Complete {
                    theme::TEAL.gamma_multiply(0.8)
                } else {
                    palette.hover_bg
                },
            );
            let c = tile.center();
            let stroke = Stroke::new(1.8, Color32::WHITE);
            painter.line_segment([c + Vec2::new(0.0, -8.0), c + Vec2::new(0.0, 3.0)], stroke);
            painter.line_segment([c + Vec2::new(-4.5, -1.5), c + Vec2::new(0.0, 3.0)], stroke);
            painter.line_segment([c + Vec2::new(4.5, -1.5), c + Vec2::new(0.0, 3.0)], stroke);
            painter.line_segment([c + Vec2::new(-7.0, 8.0), c + Vec2::new(7.0, 8.0)], stroke);

            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 290.0).max(200.0));
                ui.label(
                    egui::RichText::new(truncate(&download.filename, 64))
                        .font(FontId::proportional(15.0))
                        .color(palette.text),
                )
                .on_hover_text(&download.path);
                ui.label(
                    egui::RichText::new(format!(
                        "{} · {}",
                        download_status_label(download),
                        display_host(&download.url)
                    ))
                    .font(theme::font_hint())
                    .color(if download.status.is_active() {
                        palette.accent_text
                    } else {
                        palette.text_muted
                    }),
                );
            });
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| match download.status {
                    DownloadStatus::InProgress => {
                        if page_action_button(ui, palette, "Cancel") {
                            chosen = Some(DownloadsAction::Cancel(download.id));
                        }
                    }
                    DownloadStatus::Complete => {
                        if page_action_button(ui, palette, "Remove") {
                            chosen = Some(DownloadsAction::Remove(download.id));
                        }
                        if page_action_button(ui, palette, "Show in folder") {
                            chosen = Some(DownloadsAction::ShowInFolder(download.id));
                        }
                        if page_action_button(ui, palette, "Open") {
                            chosen = Some(DownloadsAction::Open(download.id));
                        }
                    }
                    DownloadStatus::Cancelled | DownloadStatus::Interrupted => {
                        if page_action_button(ui, palette, "Remove") {
                            chosen = Some(DownloadsAction::Remove(download.id));
                        }
                        if page_action_button(ui, palette, "Show in folder") {
                            chosen = Some(DownloadsAction::ShowInFolder(download.id));
                        }
                    }
                },
            );
        });
        if download.status.is_active() {
            ui.add_space(8.0);
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 6.0), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, CornerRadius::same(3), palette.hover_bg);
            let fraction = download
                .percent()
                .map(|percent| f32::from(percent) / 100.0)
                .unwrap_or(0.35);
            let filled = Rect::from_min_size(
                rect.min,
                Vec2::new((rect.width() * fraction).max(8.0), rect.height()),
            );
            painter.rect_filled(filled, CornerRadius::same(3), theme::TEAL);
        }
    });
    chosen
}

/// A quiet text button for Downloads page rows.
fn page_action_button(ui: &mut egui::Ui, palette: Palette, label: &str) -> bool {
    let button = egui::Button::new(
        egui::RichText::new(label)
            .font(FontId::proportional(13.0))
            .color(palette.accent_text),
    )
    .fill(palette.address_bg)
    .corner_radius(CornerRadius::same(9))
    .min_size(Vec2::new(76.0, 32.0));
    ui.add(button).clicked()
}

// ----------------------------------------------------------------
// Find bar (design 09)
// ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindAction {
    /// Run a search: `find_next` false starts fresh (typing),
    /// true steps to the next (`forward`) or previous match.
    Search {
        text: String,
        forward: bool,
        find_next: bool,
    },
    Close,
}

/// Find-in-page state. The shell opens it on Ctrl+F, feeds it
/// CEF's match counts, and executes the searches.
pub struct FindBar {
    text_id: egui::Id,
    pub open: bool,
    text: String,
    /// Matches reported by CEF for the current text.
    count: i32,
    /// 1-based highlighted match, 0 when none.
    active: i32,
    /// A result has arrived for the current text.
    searched: bool,
    focus_requested: bool,
}

impl FindBar {
    pub fn new() -> Self {
        Self {
            text_id: egui::Id::unique("ft-find-bar"),
            open: false,
            text: String::new(),
            count: 0,
            active: 0,
            searched: false,
            focus_requested: false,
        }
    }

    pub fn open(&mut self) {
        self.open = true;
        self.focus_requested = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.count = 0;
        self.active = 0;
        self.searched = false;
    }

    /// CEF reported match progress for this tab's search.
    pub fn on_result(&mut self, count: i32, active: i32) {
        self.count = count;
        self.active = active;
        self.searched = true;
    }

    /// Draw the bar at the page area's top-right (design 09).
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        page_rect: Rect,
        palette: Palette,
    ) -> Vec<FindAction> {
        let mut actions = Vec::new();
        if !self.open {
            return actions;
        }
        let width = 430.0_f32.min((page_rect.width() - 24.0).max(280.0));
        let pos = Pos2::new(page_rect.max.x - width - 16.0, page_rect.min.y + 12.0);
        egui::Area::new(egui::Id::unique("ft-find-area"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ui.ctx(), |ui| {
                let frame = egui::Frame::new()
                    .fill(palette.tab_active_bg)
                    .stroke(Stroke::new(1.0, palette.separator))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(egui::Margin::symmetric(10, 8));
                frame.show(ui, |ui| {
                    ui.set_width(width - 20.0);
                    ui.horizontal(|ui| {
                        let field = egui::Frame::new()
                            .fill(palette.address_bg)
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(egui::Margin::symmetric(10, 6));
                        let mut changed = false;
                        field.show(ui, |ui| {
                            ui.set_width(200.0);
                            let response = ui.add(
                                egui::TextEdit::singleline(&mut self.text)
                                    .id(self.text_id)
                                    .frame(egui::Frame::NONE)
                                    .font(FontId::proportional(14.0))
                                    .text_color(palette.text)
                                    .hint_text("Find in page")
                                    .desired_width(200.0),
                            );
                            if self.focus_requested {
                                response.request_focus();
                                self.focus_requested = false;
                            }
                            changed = response.changed();
                        });
                        if changed {
                            self.searched = false;
                            self.count = 0;
                            self.active = 0;
                            actions.push(FindAction::Search {
                                text: self.text.clone(),
                                forward: true,
                                find_next: false,
                            });
                        }
                        let label = if self.text.trim().is_empty() {
                            String::new()
                        } else if !self.searched {
                            "…".to_owned()
                        } else if self.count == 0 {
                            "No results".to_owned()
                        } else {
                            format!("{} / {}", self.active.max(1), self.count)
                        };
                        ui.label(
                            egui::RichText::new(label)
                                .font(theme::font_hint())
                                .color(palette.text_muted),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if find_button(ui, palette, FindGlyph::Close) {
                                actions.push(FindAction::Close);
                            }
                            if find_button(ui, palette, FindGlyph::Down) {
                                actions.push(FindAction::Search {
                                    text: self.text.clone(),
                                    forward: true,
                                    find_next: true,
                                });
                            }
                            if find_button(ui, palette, FindGlyph::Up) {
                                actions.push(FindAction::Search {
                                    text: self.text.clone(),
                                    forward: false,
                                    find_next: true,
                                });
                            }
                        });
                    });
                });
            });
        // Enter / Shift+Enter step through matches; Esc closes.
        // Read from the event stream so they work while the text
        // field holds focus.
        // Shift comes off the Enter event itself: frame-level
        // modifier state can already be released by the time
        // this runs, which would turn Shift+Enter into Enter.
        let (enter, shift, escape) = ui.input(|i| {
            let mut enter = false;
            let mut shift = false;
            let mut escape = false;
            for event in &i.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                {
                    match key {
                        egui::Key::Enter => {
                            enter = true;
                            shift = modifiers.shift;
                        }
                        egui::Key::Escape => escape = true,
                        _ => {}
                    }
                }
            }
            (enter, shift, escape)
        });
        if escape {
            actions.push(FindAction::Close);
        } else if enter && !self.text.trim().is_empty() {
            actions.push(FindAction::Search {
                text: self.text.clone(),
                forward: !shift,
                find_next: true,
            });
        }
        actions
    }
}

impl Default for FindBar {
    fn default() -> Self {
        Self::new()
    }
}

enum FindGlyph {
    Up,
    Down,
    Close,
}

fn find_button(ui: &mut egui::Ui, palette: Palette, glyph: FindGlyph) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    let painter = ui.painter_at(rect);
    if response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(7), palette.hover_bg);
    }
    let c = rect.center();
    let stroke = Stroke::new(1.7, palette.text);
    match glyph {
        FindGlyph::Up => {
            painter.line_segment([c + Vec2::new(-5.0, 3.0), c + Vec2::new(0.0, -3.0)], stroke);
            painter.line_segment([c + Vec2::new(0.0, -3.0), c + Vec2::new(5.0, 3.0)], stroke);
        }
        FindGlyph::Down => {
            painter.line_segment([c + Vec2::new(-5.0, -3.0), c + Vec2::new(0.0, 3.0)], stroke);
            painter.line_segment([c + Vec2::new(0.0, 3.0), c + Vec2::new(5.0, -3.0)], stroke);
        }
        FindGlyph::Close => {
            painter.line_segment([c + Vec2::new(-4.0, -4.0), c + Vec2::new(4.0, 4.0)], stroke);
            painter.line_segment([c + Vec2::new(4.0, -4.0), c + Vec2::new(-4.0, 4.0)], stroke);
        }
    }
    response.clicked()
}

// ----------------------------------------------------------------
// Permission prompt (design 09)
// ----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionAction {
    Allow,
    Block,
    /// Esc / close button: grants nothing (the safe default).
    Dismiss,
}

/// Draw the permission card at the page area's top-right, under
/// where the find bar sits. Returns the user's answer, if any.
pub fn show_permission_prompt(
    ui: &mut egui::Ui,
    page_rect: Rect,
    palette: Palette,
    heading: &str,
    body: &str,
) -> Option<PermissionAction> {
    let width = 430.0_f32.min((page_rect.width() - 24.0).max(280.0));
    let pos = Pos2::new(page_rect.max.x - width - 16.0, page_rect.min.y + 12.0);
    let mut action = None;
    egui::Area::new(egui::Id::unique("ft-permission-area"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ui.ctx(), |ui| {
            let frame = egui::Frame::new()
                .fill(palette.tab_active_bg)
                .stroke(Stroke::new(1.0, palette.separator))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(egui::Margin::same(18));
            frame.show(ui, |ui| {
                ui.set_width(width - 36.0);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(heading)
                            .font(FontId::proportional(16.0))
                            .color(palette.text),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if find_button(ui, palette, FindGlyph::Close) {
                            action = Some(PermissionAction::Dismiss);
                        }
                    });
                });
                ui.label(
                    egui::RichText::new(body)
                        .font(FontId::proportional(14.0))
                        .color(palette.text_muted),
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    let half = (ui.available_width() - 10.0) / 2.0;
                    let allow = egui::Button::new(
                        egui::RichText::new("Allow")
                            .font(FontId::proportional(14.5))
                            .color(Color32::WHITE),
                    )
                    .fill(theme::TEAL_DARK)
                    .corner_radius(CornerRadius::same(10))
                    .min_size(Vec2::new(half, 40.0));
                    if ui.add(allow).clicked() {
                        action = Some(PermissionAction::Allow);
                    }
                    let block = egui::Button::new(
                        egui::RichText::new("Block")
                            .font(FontId::proportional(14.5))
                            .color(palette.text),
                    )
                    .fill(palette.address_bg)
                    .corner_radius(CornerRadius::same(10))
                    .min_size(Vec2::new(half, 40.0));
                    if ui.add(block).clicked() {
                        action = Some(PermissionAction::Block);
                    }
                });
            });
        });
    if action.is_none()
        && ui.input(|i| {
            i.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::Escape,
                        pressed: true,
                        ..
                    }
                )
            })
        })
    {
        action = Some(PermissionAction::Dismiss);
    }
    action
}
