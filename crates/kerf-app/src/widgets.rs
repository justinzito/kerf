//! Small custom widgets that match the design: icon buttons, segmented
//! controls, chips and dividers.

use crate::icons::{self, Icon};
use crate::theme;
use eframe::egui::{self, Color32, CornerRadius, FontId, Response, Sense, Stroke, StrokeKind, Ui, vec2};

pub struct IconButton {
    icon: Icon,
    size: f32,
    icon_px: f32,
    stroke: f32,
    active: bool,
    strong: bool,
    enabled: bool,
    tip: String,
    show_tip: bool,
}

impl IconButton {
    pub fn new(icon: Icon, tip: impl Into<String>) -> Self {
        Self { icon, size: 32.0, icon_px: 16.0, stroke: 1.6, active: false, strong: false, enabled: true, tip: tip.into(), show_tip: true }
    }

    /// The 40px left-bar style.
    pub fn tool(mut self) -> Self {
        self.size = 40.0;
        self.icon_px = 18.0;
        self.stroke = 1.5;
        self
    }

    /// Soft accent background (toggles that are on).
    pub fn active(mut self, on: bool) -> Self {
        self.active = on;
        self
    }

    /// Stronger accent fill (the current tool).
    pub fn strong(mut self, on: bool) -> Self {
        self.strong = on;
        self
    }

    /// Show the tooltip on hover (off while a flyout is opening or open).
    pub fn tip_shown(mut self, on: bool) -> Self {
        self.show_tip = on;
        self
    }

    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let sense = if self.enabled { Sense::click() } else { Sense::hover() };
        let (rect, resp) = ui.allocate_exact_size(vec2(self.size, self.size), sense);
        let radius = if self.size >= 40.0 { 8 } else { 6 };
        let (bg, fg) = if !self.enabled {
            (Color32::TRANSPARENT, theme::DISABLED)
        } else if self.strong {
            (theme::ACCENT_FILL, theme::ACCENT_INK)
        } else if self.active {
            (theme::ACCENT_SOFT, theme::ACCENT_TEXT)
        } else if resp.hovered() {
            (theme::HOVER, theme::TEXT)
        } else {
            (Color32::TRANSPARENT, theme::TEXT)
        };
        let bg = if resp.is_pointer_button_down_on() && self.enabled { theme::ACCENT_SOFT } else { bg };
        ui.painter().rect_filled(rect, radius, bg);
        let icon_rect = egui::Rect::from_center_size(rect.center(), vec2(self.icon_px, self.icon_px));
        icons::paint(ui.painter(), icon_rect, self.icon, fg, self.stroke);
        if self.show_tip { resp.on_hover_text(self.tip) } else { resp }
    }
}

pub fn divider(ui: &mut Ui) {
    ui.add_space(6.0);
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, 20.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, theme::BORDER);
    ui.add_space(6.0);
}

pub fn hdivider(ui: &mut Ui) {
    ui.add_space(4.0);
    let (rect, _) = ui.allocate_exact_size(vec2(24.0, 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, theme::BORDER);
    ui.add_space(4.0);
}

pub enum SegItem<'a> {
    Text(&'a str),
    Icon(Icon, &'a str),
}

/// Segmented control. Returns the index clicked, if any.
pub fn segmented(ui: &mut Ui, items: &[SegItem], selected: usize) -> Option<usize> {
    segmented_sized(ui, items, selected, 26.0)
}

/// `segmented` with a given segment height; the control is 4px taller
/// (the top bar uses 28 so it lines up with its 32px buttons).
pub fn segmented_sized(ui: &mut Ui, items: &[SegItem], selected: usize, height: f32) -> Option<usize> {
    // Measured and allocated as one block (2px padding, 2px between
    // segments) so it aligns like any other widget, in either direction.
    const PAD: f32 = 2.0;
    let fonts: Vec<FontId> = (0..items.len())
        .map(|i| if i == selected { FontId::new(12.0, theme::medium()) } else { FontId::proportional(12.0) })
        .collect();
    let widths: Vec<f32> = items
        .iter()
        .zip(&fonts)
        .map(|(item, font)| match item {
            SegItem::Text(t) => ui.painter().layout_no_wrap(t.to_string(), font.clone(), theme::TEXT).size().x + 20.0,
            SegItem::Icon(..) => 28.0,
        })
        .collect();
    let total = widths.iter().sum::<f32>() + PAD * (items.len() as f32 - 1.0) + PAD * 2.0;
    let (outer, _) = ui.allocate_exact_size(vec2(total, height + PAD * 2.0), Sense::hover());
    ui.painter().rect_filled(outer, 7, theme::SEGMENTED);
    let mut clicked = None;
    let mut x = outer.min.x + PAD;
    for (i, item) in items.iter().enumerate() {
        let rect = egui::Rect::from_min_size(egui::pos2(x, outer.min.y + PAD), vec2(widths[i], height));
        x += widths[i] + PAD;
        let resp = ui.interact(rect, ui.scope_id().with(("segment", outer.min.x as i32, i)), Sense::click());
        let on = i == selected;
        if on {
            ui.painter().rect_filled(rect.translate(vec2(0.0, 1.0)), 5, Color32::from_black_alpha(18));
            ui.painter().rect_filled(rect, 5, Color32::WHITE);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 5, Color32::from_white_alpha(140));
        }
        let color = if on { theme::TEXT } else { theme::MUTED };
        let resp = match item {
            SegItem::Text(t) => {
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, *t, fonts[i].clone(), color);
                resp
            }
            SegItem::Icon(icon, tip) => {
                let r = egui::Rect::from_center_size(rect.center(), vec2(14.0, 14.0));
                icons::paint(ui.painter(), r, *icon, color, 1.6);
                resp.on_hover_text(*tip)
            }
        };
        if resp.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

/// Status-bar snap chip.
pub fn chip_response(ui: &mut Ui, label: &str, on: bool, enabled: bool) -> Response {
    let font = FontId::proportional(11.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), theme::TEXT);
    let size = vec2(galley.size().x + 14.0, 19.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let (bg, fg) = if !enabled {
        (Color32::TRANSPARENT, theme::DISABLED)
    } else if on {
        (theme::ACCENT_SOFT, theme::ACCENT_TEXT)
    } else if resp.hovered() {
        (theme::HOVER, theme::MUTED)
    } else {
        (Color32::TRANSPARENT, theme::MUTED)
    };
    ui.painter().rect_filled(rect, 4, bg);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, font, fg);
    resp
}

/// White pill button used for pane labels.
/// `active` paints the accent fill used for the active viewport's label.
pub fn pane_button_styled(ui: &mut Ui, rect: egui::Rect, id: egui::Id, active: bool) -> Response {
    let resp = ui.interact(rect, id, Sense::click());
    let (fill, stroke) = match (active, resp.hovered()) {
        (true, _) => (theme::ACCENT_FILL, theme::ACCENT),
        (false, true) => (Color32::from_rgb(0xF7, 0xF7, 0xF7), theme::BORDER),
        (false, false) => (Color32::WHITE, theme::BORDER),
    };
    ui.painter().rect(rect, CornerRadius::same(6), fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    resp
}
