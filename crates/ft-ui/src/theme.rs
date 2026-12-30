//! FeatherTab theme: every color, radius, spacing and font size
//! the chrome uses lives here, in one place (REQUIREMENT.md).
//!
//! Brand: Teal `#08B8A8`, Blue `#0A4DEB`, Ice `#D1F5FF`,
//! Ink `#12151C`, set in Inter. One accent (teal) on a restrained
//! dark base, matching `docs/design/screens/01-new-tab-dark.png`.
//!
//! Inter is not bundled yet, so egui's default font renders for
//! now; sizes below are the Inter sizes from the design and the
//! family swap is a one-line change here once the font ships in
//! `assets/`.

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, Visuals};

/// Brand teal — the one accent.
pub const TEAL: Color32 = Color32::from_rgb(0x08, 0xb8, 0xa8);
/// Brand blue — logo gradient end, sparing use.
pub const BLUE: Color32 = Color32::from_rgb(0x0a, 0x4d, 0xeb);
/// Brand ice — pale highlight tint.
pub const ICE: Color32 = Color32::from_rgb(0xd1, 0xf5, 0xff);
/// Brand ink — the dark base.
pub const INK: Color32 = Color32::from_rgb(0x12, 0x15, 0x1c);

/// Tab strip background: a shade darker than ink, as designed.
pub const TAB_STRIP_BG: Color32 = Color32::from_rgb(0x0b, 0x0d, 0x12);
/// Toolbar background.
pub const TOOLBAR_BG: Color32 = INK;
/// Active tab surface.
pub const TAB_ACTIVE_BG: Color32 = Color32::from_rgb(0x1e, 0x23, 0x30);
/// Address bar surface.
pub const ADDRESS_BG: Color32 = Color32::from_rgb(0x1a, 0x1f, 0x2a);
/// Address bar surface while editing.
pub const ADDRESS_BG_FOCUSED: Color32 = Color32::from_rgb(0x22, 0x28, 0x38);
/// Hover surface for icon buttons.
pub const HOVER_BG: Color32 = Color32::from_rgb(0x26, 0x2c, 0x3c);
/// Hairline separators.
pub const SEPARATOR: Color32 = Color32::from_rgb(0x2a, 0x30, 0x40);

pub const TEXT: Color32 = Color32::from_rgb(0xe8, 0xec, 0xf4);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x9a, 0xa3, 0xb5);
pub const TEXT_DISABLED: Color32 = Color32::from_rgb(0x55, 0x5e, 0x70);

pub const TAB_STRIP_HEIGHT: f32 = 40.0;
pub const TOOLBAR_HEIGHT: f32 = 46.0;
pub const TAB_WIDTH: f32 = 248.0;
/// Tabs shrink to this floor as more open; below it the strip
/// would need scrolling overflow (a later step).
pub const TAB_MIN_WIDTH: f32 = 76.0;
pub const TAB_HEIGHT: f32 = 34.0;
pub const ADDRESS_HEIGHT: f32 = 34.0;
pub const BOOKMARKS_BAR_HEIGHT: f32 = 30.0;
pub const SUGGESTION_ROW_HEIGHT: f32 = 40.0;
pub const ICON_BUTTON_SIZE: f32 = 32.0;

/// RAM pill surface: deep teal tint, as designed (01/08).
pub const PILL_BG: Color32 = Color32::from_rgb(0x0a, 0x3d, 0x38);
/// Sleeping-tab title: dimmer than an ordinary inactive tab.
pub const TEXT_ASLEEP: Color32 = Color32::from_rgb(0x6b, 0x74, 0x86);

pub const RAM_PILL_WIDTH: f32 = 172.0;
pub const RAM_PILL_HEIGHT: f32 = 30.0;

pub const RADIUS_TAB: u8 = 10;
pub const RADIUS_ADDRESS: u8 = 17;
pub const RADIUS_BUTTON: u8 = 8;
pub const RADIUS_DROPDOWN: u8 = 12;

pub fn font_tab() -> FontId {
    FontId::new(13.0, FontFamily::Proportional)
}

pub fn font_address() -> FontId {
    FontId::new(13.5, FontFamily::Proportional)
}

pub fn font_bookmark() -> FontId {
    FontId::new(12.5, FontFamily::Proportional)
}

pub fn font_suggestion() -> FontId {
    FontId::new(13.0, FontFamily::Proportional)
}

pub fn font_pill() -> FontId {
    FontId::new(12.5, FontFamily::Proportional)
}

pub fn font_hint() -> FontId {
    FontId::new(12.0, FontFamily::Proportional)
}

/// Apply the dark theme to the whole egui context.
pub fn apply(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.panel_fill = INK;
    visuals.window_fill = INK;
    visuals.extreme_bg_color = ADDRESS_BG;
    visuals.faint_bg_color = TAB_ACTIVE_BG;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = TEAL;
    visuals.selection.bg_fill = TEAL.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, TEAL);
    visuals.widgets.inactive.bg_fill = ADDRESS_BG;
    visuals.widgets.inactive.weak_bg_fill = ADDRESS_BG;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.bg_fill = HOVER_BG;
    visuals.widgets.hovered.weak_bg_fill = HOVER_BG;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.active.bg_fill = HOVER_BG;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEAL);
    visuals.widgets.noninteractive.bg_fill = INK;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_MUTED);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(RADIUS_BUTTON);
        widget.bg_stroke = Stroke::NONE;
    }
    ctx.set_visuals(visuals);

    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
    });
}
