//! FeatherTab theme: every color, radius, spacing and font size
//! the chrome and New Tab page use lives here, in one place
//! (REQUIREMENT.md).
//!
//! Brand: Teal `#08B8A8`, Blue `#0A4DEB`, Ice `#D1F5FF`,
//! Ink `#12151C`, set in Inter. One accent (teal) on a restrained
//! base, in dark (`docs/design/screens/01-new-tab-dark.png`) and
//! light (`02-new-tab-light.png`) palettes. The shell picks one
//! from the profile's `theme` setting and passes it down; every
//! surface draws from the palette it was given, so the light
//! chrome is the same layout with light surfaces, not a second
//! implementation.
//!
//! Inter is not bundled yet, so egui's default font renders for
//! now; sizes below are the Inter sizes from the design and the
//! family swap is a one-line change here once the font ships in
//! `assets/`.

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, Visuals};

/// Brand teal — the one accent.
pub const TEAL: Color32 = Color32::from_rgb(0x08, 0xb8, 0xa8);
/// Darker teal for accent *text* on light surfaces, where the
/// brand teal alone does not have enough contrast to read.
pub const TEAL_DARK: Color32 = Color32::from_rgb(0x06, 0x7a, 0x6f);
/// Brand blue — logo gradient end, sparing use.
pub const BLUE: Color32 = Color32::from_rgb(0x0a, 0x4d, 0xeb);
/// Brand ice — pale highlight tint.
pub const ICE: Color32 = Color32::from_rgb(0xd1, 0xf5, 0xff);
/// Brand ink — the dark base.
pub const INK: Color32 = Color32::from_rgb(0x12, 0x15, 0x1c);

/// Every surface/text color one theme needs. Brand colors above
/// are shared; everything that flips between dark and light is
/// a field here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    /// Tab strip background.
    pub tab_strip_bg: Color32,
    /// Toolbar / bookmarks bar background.
    pub toolbar_bg: Color32,
    /// Active tab surface.
    pub tab_active_bg: Color32,
    /// Address bar surface.
    pub address_bg: Color32,
    /// Address bar surface while editing.
    pub address_bg_focused: Color32,
    /// Hover surface for icon buttons and rows.
    pub hover_bg: Color32,
    /// Hairline separators and card outlines.
    pub separator: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub text_disabled: Color32,
    /// Sleeping-tab title: dimmer than an ordinary inactive tab.
    pub text_asleep: Color32,
    /// Accent text (readable on this palette's surfaces).
    pub accent_text: Color32,
    /// RAM pill surface: teal tint, as designed (01/02/08).
    pub pill_bg: Color32,
    /// New Tab page background, behind the ridge artwork.
    pub page_bg: Color32,
    /// Ridge artwork layers, far to near.
    pub ridge_far: Color32,
    pub ridge_mid: Color32,
    pub ridge_near: Color32,
    /// New Tab card surface (Continue, Tab sleep).
    pub card_bg: Color32,
    /// Tab sleep card surface: teal-tinted, as designed.
    pub sleep_card_bg: Color32,
    /// New Tab search box surface.
    pub search_bg: Color32,
    /// Shortcut letter-tile surface.
    pub tile_bg: Color32,
}

pub const DARK: Palette = Palette {
    dark: true,
    tab_strip_bg: Color32::from_rgb(0x0b, 0x0d, 0x12),
    toolbar_bg: INK,
    tab_active_bg: Color32::from_rgb(0x1e, 0x23, 0x30),
    address_bg: Color32::from_rgb(0x1a, 0x1f, 0x2a),
    address_bg_focused: Color32::from_rgb(0x22, 0x28, 0x38),
    hover_bg: Color32::from_rgb(0x26, 0x2c, 0x3c),
    separator: Color32::from_rgb(0x2a, 0x30, 0x40),
    text: Color32::from_rgb(0xe8, 0xec, 0xf4),
    text_muted: Color32::from_rgb(0x9a, 0xa3, 0xb5),
    text_disabled: Color32::from_rgb(0x55, 0x5e, 0x70),
    text_asleep: Color32::from_rgb(0x6b, 0x74, 0x86),
    accent_text: TEAL,
    pill_bg: Color32::from_rgb(0x0a, 0x3d, 0x38),
    page_bg: Color32::from_rgb(0x0c, 0x16, 0x20),
    ridge_far: Color32::from_rgb(0x14, 0x2a, 0x38),
    ridge_mid: Color32::from_rgb(0x0f, 0x20, 0x2c),
    ridge_near: Color32::from_rgb(0x08, 0x13, 0x1b),
    card_bg: Color32::from_rgb(0x16, 0x1c, 0x28),
    sleep_card_bg: Color32::from_rgb(0x0b, 0x2c, 0x2a),
    search_bg: Color32::from_rgb(0x1c, 0x23, 0x31),
    tile_bg: Color32::from_rgb(0x1e, 0x25, 0x34),
};

pub const LIGHT: Palette = Palette {
    dark: false,
    tab_strip_bg: Color32::from_rgb(0xe6, 0xeb, 0xf1),
    toolbar_bg: Color32::from_rgb(0xf4, 0xf7, 0xfa),
    tab_active_bg: Color32::WHITE,
    address_bg: Color32::from_rgb(0xe9, 0xef, 0xf4),
    address_bg_focused: Color32::WHITE,
    hover_bg: Color32::from_rgb(0xdf, 0xe8, 0xf0),
    separator: Color32::from_rgb(0xd2, 0xdb, 0xe4),
    text: INK,
    text_muted: Color32::from_rgb(0x55, 0x61, 0x73),
    text_disabled: Color32::from_rgb(0xa3, 0xad, 0xbc),
    text_asleep: Color32::from_rgb(0x8a, 0x94, 0xa6),
    accent_text: TEAL_DARK,
    pill_bg: Color32::from_rgb(0xd3, 0xf2, 0xec),
    page_bg: Color32::from_rgb(0xed, 0xf3, 0xf6),
    ridge_far: Color32::from_rgb(0xc9, 0xd9, 0xe2),
    ridge_mid: Color32::from_rgb(0xa9, 0xc0, 0xcf),
    ridge_near: Color32::from_rgb(0x7e, 0x99, 0xab),
    card_bg: Color32::WHITE,
    sleep_card_bg: Color32::from_rgb(0xdc, 0xf5, 0xf0),
    search_bg: Color32::WHITE,
    tile_bg: Color32::WHITE,
};

/// The palette for a stored theme name. Anything that is not
/// "light" is dark, matching the settings normalization.
pub fn palette_for(theme_name: &str) -> Palette {
    if theme_name.trim().eq_ignore_ascii_case("light") {
        LIGHT
    } else {
        DARK
    }
}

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

pub const RAM_PILL_WIDTH: f32 = 172.0;
pub const RAM_PILL_HEIGHT: f32 = 30.0;

/// New Tab content column width, as designed (01/02).
pub const NEW_TAB_CONTENT_WIDTH: f32 = 760.0;
pub const NEW_TAB_SEARCH_HEIGHT: f32 = 56.0;
pub const SHORTCUT_TILE_SIZE: f32 = 64.0;
pub const SHORTCUT_SLOT_WIDTH: f32 = 92.0;

pub const RADIUS_TAB: u8 = 10;
pub const RADIUS_ADDRESS: u8 = 17;
pub const RADIUS_BUTTON: u8 = 8;
pub const RADIUS_DROPDOWN: u8 = 12;
pub const RADIUS_CARD: u8 = 16;
pub const RADIUS_TILE: u8 = 16;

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

pub fn font_wordmark() -> FontId {
    FontId::new(40.0, FontFamily::Proportional)
}

pub fn font_greeting() -> FontId {
    FontId::new(14.5, FontFamily::Proportional)
}

pub fn font_search() -> FontId {
    FontId::new(16.0, FontFamily::Proportional)
}

pub fn font_card_title() -> FontId {
    FontId::new(15.0, FontFamily::Proportional)
}

pub fn font_big_number() -> FontId {
    FontId::new(34.0, FontFamily::Proportional)
}

/// Apply a palette to the whole egui context.
pub fn apply(ctx: &egui::Context, palette: Palette) {
    let mut visuals = if palette.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.panel_fill = palette.toolbar_bg;
    visuals.window_fill = palette.toolbar_bg;
    visuals.extreme_bg_color = palette.address_bg;
    visuals.faint_bg_color = palette.tab_active_bg;
    visuals.override_text_color = Some(palette.text);
    visuals.hyperlink_color = palette.accent_text;
    visuals.selection.bg_fill = TEAL.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, TEAL);
    visuals.widgets.inactive.bg_fill = palette.address_bg;
    visuals.widgets.inactive.weak_bg_fill = palette.address_bg;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.hovered.bg_fill = palette.hover_bg;
    visuals.widgets.hovered.weak_bg_fill = palette.hover_bg;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.active.bg_fill = palette.hover_bg;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, palette.accent_text);
    visuals.widgets.noninteractive.bg_fill = palette.toolbar_bg;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text_muted);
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
