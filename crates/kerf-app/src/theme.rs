//! Colors, fonts and egui style, taken from the Kerf design canvas.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle};
use std::sync::Arc;

pub const BG: Color32 = Color32::WHITE;
pub const VIEWPORT_BG: Color32 = Color32::from_rgb(0xFA, 0xFA, 0xFA);
/// The viewport background as a renderer color (locked layers fade toward it).
pub const VIEWPORT_BG_RGB: [f32; 4] = rgb(0xFA, 0xFA, 0xFA);
pub const DIVIDER: Color32 = Color32::from_rgb(0xD6, 0xD2, 0xCA);
pub const BORDER: Color32 = Color32::from_rgb(0xE6, 0xE6, 0xE6);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0xDA, 0xDA, 0xDA);
pub const TEXT: Color32 = Color32::from_rgb(0x1E, 0x1E, 0x1E);
pub const MUTED: Color32 = Color32::from_rgb(0x6B, 0x6B, 0x6B);
pub const DISABLED: Color32 = Color32::from_rgb(0xB4, 0xB4, 0xB4);
pub const FIELD: Color32 = Color32::from_rgb(0xF5, 0xF5, 0xF5);
pub const SEGMENTED: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF2);
pub const HOVER: Color32 = Color32::from_rgb(0xF0, 0xEF, 0xEC);

pub const ACCENT: Color32 = Color32::from_rgb(0xB8, 0x90, 0x5A);
/// Accent at ~15% over white: toggles that are on.
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0xF4, 0xEE, 0xE6);
/// Accent at ~35% over white: the active tool.
pub const ACCENT_FILL: Color32 = Color32::from_rgb(0xE9, 0xDC, 0xCA);
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(0x6E, 0x51, 0x29);
pub const ACCENT_INK: Color32 = Color32::from_rgb(0x3D, 0x2F, 0x1E);

pub const ERROR: Color32 = Color32::from_rgb(0xC1, 0x27, 0x2D);

// Viewport content, linear-ish sRGB floats for the GPU.
pub const GRID_MINOR: [f32; 4] = rgb(0xED, 0xED, 0xED);
pub const GRID_MAJOR: [f32; 4] = rgb(0xDC, 0xDC, 0xDC);
pub const AXIS_X: [f32; 4] = rgb(0xE5, 0x48, 0x4D);
pub const AXIS_Y: [f32; 4] = rgb(0x30, 0xA4, 0x6C);
pub const AXIS_Z: [f32; 4] = rgb(0x3E, 0x63, 0xDD);
pub const EDGE: [f32; 4] = rgb(0x3A, 0x3A, 0x3A);
/// Isocurves: lighter than edges so creases still read first.
pub const ISO: [f32; 4] = rgb(0x8E, 0x8E, 0x8E);
/// Measurement lines.
pub const MEASURE: [f32; 4] = rgb(0x2E, 0x7D, 0x9A);
/// Objects Claude has marked (`mark #3`): its violet, as in its tags.
pub const CLAUDE: [f32; 4] = rgb(0x7C, 0x4D, 0xE0);
pub const FACE_CLAUDE: [f32; 4] = rgb(0xE6, 0xE1, 0xF2);
pub const CURVE: [f32; 4] = rgb(0x1E, 0x1E, 0x1E);
/// Selected and hovered curves and edges: one bright amber (Justin: the
/// vivid orange #F07A00 read too red; was #D49B50 / #C4A06E before that).
/// Selection still draws heavier than hover.
pub const SELECTED: [f32; 4] = rgb(0xFF, 0xA6, 0x2B);
pub const HOVERED: [f32; 4] = SELECTED;
pub const PREVIEW: [f32; 4] = rgb(0x8A, 0x6A, 0x3E);
pub const FACE: [f32; 4] = rgb(0xE4, 0xE6, 0xEA);
/// Faces of selected solids: a light warm beige at about FACE's brightness,
/// so selection reads as a tint rather than a darker part.
pub const FACE_SELECTED: [f32; 4] = rgb(0xF7, 0xDC, 0xBC);
/// Faces of hovered solids: lightly warm.
pub const FACE_HOVERED: [f32; 4] = rgb(0xF2, 0xE6, 0xD6);

pub const LABEL_X: Color32 = Color32::from_rgb(0xC1, 0x27, 0x2D);
pub const LABEL_Y: Color32 = Color32::from_rgb(0x1D, 0x7A, 0x4D);
pub const LABEL_Z: Color32 = Color32::from_rgb(0x2B, 0x4B, 0xB8);

const fn rgb(r: u8, g: u8, b: u8) -> [f32; 4] {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
}

pub fn medium() -> FontFamily {
    FontFamily::Name("medium".into())
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let add = |fonts: &mut FontDefinitions, name: &str, bytes: &'static [u8]| {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
    };
    add(&mut fonts, "inter", include_bytes!("../assets/fonts/Inter-Regular.ttf"));
    add(&mut fonts, "inter-medium", include_bytes!("../assets/fonts/Inter-Medium.ttf"));
    add(&mut fonts, "inter-semibold", include_bytes!("../assets/fonts/Inter-SemiBold.ttf"));
    add(&mut fonts, "jbmono", include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"));

    // Keep egui's defaults behind ours as glyph fallbacks, plus Apple Symbols
    // on macOS for ⌘ ⇧ ⌥ (not in Inter's Latin subset).
    let mut fallbacks = fonts.families[&FontFamily::Proportional].clone();
    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/Apple Symbols.ttf") {
        fonts.font_data.insert("symbols".into(), Arc::new(FontData::from_owned(bytes)));
        fallbacks.insert(0, "symbols".into());
    }
    let family = |primary: &str| {
        let mut v = vec![primary.to_string()];
        v.extend(fallbacks.iter().cloned());
        v
    };
    fonts.families.insert(FontFamily::Proportional, family("inter"));
    fonts.families.insert(medium(), family("inter-medium"));
    fonts.families.insert(semibold(), family("inter-semibold"));
    let mut mono = vec!["jbmono".to_string()];
    mono.extend(fonts.families[&FontFamily::Monospace].iter().cloned());
    fonts.families.insert(FontFamily::Monospace, mono);
    ctx.set_fonts(fonts);

    ctx.global_style_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(11.0)),
            (TextStyle::Body, FontId::proportional(12.0)),
            (TextStyle::Button, FontId::proportional(12.0)),
            (TextStyle::Heading, FontId::new(13.0, semibold())),
            (TextStyle::Monospace, FontId::monospace(11.5)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(4.0, 4.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        style.interaction.tooltip_delay = 0.4;
        let v = &mut style.visuals;
        *v = egui::Visuals::light();
        v.panel_fill = BG;
        v.window_fill = BG;
        v.extreme_bg_color = FIELD;
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT_FILL;
        v.selection.stroke = Stroke::new(1.0, ACCENT_INK);
        v.text_cursor.stroke = Stroke::new(1.5, TEXT);
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.window_corner_radius = 8.into();
        v.menu_corner_radius = 8.into();
        v.popup_shadow = egui::epaint::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(24) };
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = 6.into();
            w.bg_stroke = Stroke::NONE;
            w.fg_stroke = Stroke::new(1.0, TEXT);
        }
        v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        v.widgets.inactive.bg_fill = Color32::TRANSPARENT;
        v.widgets.hovered.weak_bg_fill = HOVER;
        v.widgets.hovered.bg_fill = HOVER;
        v.widgets.active.weak_bg_fill = ACCENT_SOFT;
        v.widgets.active.bg_fill = ACCENT_SOFT;
        v.widgets.open.weak_bg_fill = HOVER;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    });
}
