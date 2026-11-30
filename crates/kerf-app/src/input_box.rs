//! The input box: one floating panel, above every view, where the current
//! tool's values are typed (copies and angle for a polar array...). It stays
//! where it was put when the cursor moves between views; its grip moves it
//! and its X cancels the operation. (Tags are different: read-only labels
//! pinned to things inside a view.)

use crate::theme;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, vec2};

/// One value: a label and what's in its box right now.
pub struct Field {
    pub label: &'static str,
    /// The value as shown (with a caret while it's being typed into).
    pub value: String,
    pub active: bool,
    /// Won't work at this value (shown red).
    pub bad: bool,
}

/// An on/off choice shown as a chip, e.g. "round ends".
pub struct Chip {
    pub label: &'static str,
    pub on: bool,
}

pub struct Spec {
    pub title: &'static str,
    pub fields: Vec<Field>,
    pub chips: Vec<Chip>,
    /// A short reminder at the end, e.g. "↑↓ count".
    pub hint: String,
}

/// What the person did with the box this frame.
#[derive(Default)]
pub struct Events {
    pub field: Option<usize>,
    pub chip: Option<usize>,
    pub close: bool,
    /// The box was dragged (save its spot).
    pub moved: bool,
    /// The pointer is over the box.
    pub hovered: bool,
}

const H: f32 = 34.0;

/// Draw the box with its bottom-left corner at `anchor`, inside `bounds`.
/// Returns what was clicked, and the new anchor after a drag.
pub fn show(ctx: &egui::Context, anchor: Pos2, bounds: Rect, spec: &Spec) -> (Events, Pos2) {
    let mut ev = Events::default();
    let mut new_anchor = anchor;
    let label_font = FontId::proportional(12.0);
    let value_font = FontId::monospace(12.0);
    // Lay out first to know the width.
    let measure = |t: &str, f: &FontId| ctx.fonts_mut(|fs| fs.layout_no_wrap(t.to_string(), f.clone(), Color32::WHITE).size().x);
    let title_w = measure(spec.title, &FontId::new(12.0, theme::semibold()));
    let fields_w: Vec<(f32, f32)> = spec.fields.iter().map(|f| (measure(f.label, &label_font), measure(&f.value, &value_font).max(28.0) + 14.0)).collect();
    let chips_w: Vec<f32> = spec.chips.iter().map(|c| measure(c.label, &label_font) + 16.0).collect();
    let hint_w = if spec.hint.is_empty() { 0.0 } else { measure(&spec.hint, &label_font) + 12.0 };
    let width = 16.0 + 6.0 + title_w + 14.0
        + fields_w.iter().map(|(l, v)| l + 6.0 + v + 12.0).sum::<f32>()
        + chips_w.iter().map(|w| w + 6.0).sum::<f32>()
        + hint_w
        + 28.0;
    let size = vec2(width, H);
    // Keep the whole box inside the bounds.
    let mut min = anchor - vec2(0.0, size.y);
    min.x = min.x.clamp(bounds.left(), (bounds.right() - size.x).max(bounds.left()));
    min.y = min.y.clamp(bounds.top(), (bounds.bottom() - size.y).max(bounds.top()));
    let rect = Rect::from_min_size(min, size);

    ev.hovered = ctx.pointer_hover_pos().is_some_and(|p| rect.contains(p));
    egui::Area::new(egui::Id::unique("kerf-input-box")).fixed_pos(rect.min).order(egui::Order::Foreground).show(ctx, |ui| {
        let (_, _) = ui.allocate_exact_size(size, Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 8, theme::TEXT);
        // Grip: drag to move.
        let grip = Rect::from_min_size(rect.min, vec2(18.0, H));
        let g = ui.interact(grip, ui.scope_id().with("grip"), Sense::DRAG).on_hover_cursor(egui::CursorIcon::Grab);
        let dot = if g.hovered() || g.dragged() { Color32::WHITE } else { Color32::from_white_alpha(110) };
        for row in -1..=1 {
            for col in [-1.0, 1.0] {
                p.circle_filled(grip.center() + vec2(2.0 + col * 2.0, row as f32 * 4.0), 1.1, dot);
            }
        }
        if g.dragged() {
            new_anchor = anchor + g.drag_delta();
            ev.moved = true;
        }
        let mut x = rect.min.x + 22.0;
        let cy = rect.center().y;
        p.text(Pos2::new(x, cy), Align2::LEFT_CENTER, spec.title, FontId::new(12.0, theme::semibold()), Color32::WHITE);
        x += title_w + 14.0;
        for (k, (f, (lw, vw))) in spec.fields.iter().zip(&fields_w).enumerate() {
            p.text(Pos2::new(x, cy), Align2::LEFT_CENTER, f.label, label_font.clone(), Color32::from_white_alpha(170));
            x += lw + 6.0;
            let r = Rect::from_min_size(Pos2::new(x, cy - 11.0), vec2(*vw, 22.0));
            let resp = ui.interact(r, ui.scope_id().with(("field", k)), Sense::CLICK).on_hover_cursor(egui::CursorIcon::Text);
            let fill = if f.active { Color32::from_white_alpha(28) } else { Color32::from_white_alpha(12) };
            p.rect_filled(r, 5, fill);
            let outline = if f.active {
                Stroke::new(1.5, theme::ACCENT)
            } else if resp.hovered() {
                Stroke::new(1.0, Color32::from_white_alpha(90))
            } else {
                Stroke::new(1.0, Color32::from_white_alpha(40))
            };
            p.rect_stroke(r, 5, outline, StrokeKind::Inside);
            let ink = if f.bad { Color32::from_rgb(0xFF, 0x8A, 0x8A) } else { Color32::WHITE };
            p.text(Pos2::new(r.min.x + 7.0, cy), Align2::LEFT_CENTER, &f.value, value_font.clone(), ink);
            if resp.clicked() {
                ev.field = Some(k);
            }
            x += vw + 12.0;
        }
        for (k, (c, w)) in spec.chips.iter().zip(&chips_w).enumerate() {
            let r = Rect::from_min_size(Pos2::new(x, cy - 10.0), vec2(*w, 20.0));
            let resp = ui.interact(r, ui.scope_id().with(("chip", k)), Sense::CLICK);
            let fill = if c.on { theme::ACCENT } else if resp.hovered() { Color32::from_white_alpha(30) } else { Color32::from_white_alpha(14) };
            p.rect_filled(r, 10, fill);
            p.text(r.center(), Align2::CENTER_CENTER, c.label, label_font.clone(), Color32::WHITE);
            if resp.clicked() {
                ev.chip = Some(k);
            }
            x += w + 6.0;
        }
        if !spec.hint.is_empty() {
            p.text(Pos2::new(x + 4.0, cy), Align2::LEFT_CENTER, &spec.hint, label_font.clone(), Color32::from_white_alpha(120));
        }
        // X: cancel the operation.
        let xr = Rect::from_center_size(Pos2::new(rect.right() - 15.0, cy), vec2(20.0, 20.0));
        let xresp = ui.interact(xr, ui.scope_id().with("close"), Sense::CLICK).on_hover_text("Cancel (Esc)");
        let xc = if xresp.hovered() { Color32::WHITE } else { Color32::from_white_alpha(140) };
        let s = 4.0;
        p.line_segment([xr.center() + vec2(-s, -s), xr.center() + vec2(s, s)], Stroke::new(1.5, xc));
        p.line_segment([xr.center() + vec2(-s, s), xr.center() + vec2(s, -s)], Stroke::new(1.5, xc));
        if xresp.clicked() {
            ev.close = true;
        }
    });
    (ev, new_anchor)
}
