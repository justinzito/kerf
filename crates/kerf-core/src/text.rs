//! Text as curves: installed fonts, a line of text laid out with the font's
//! spacing and kerning (rustybuzz), and each glyph's outline as closed
//! curves of lines and cubics (quadratic TrueType pieces converted exactly).
//! Sized by cap height: a capital H comes out exactly `cap_height` tall.

use crate::curves::Seg;
use crate::geom::Curve;
use anyhow::{anyhow, bail};
use glam::DVec3;
use rustybuzz::ttf_parser;
use std::sync::OnceLock;

/// One installed font face, as the font list shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct FontFace {
    /// "Helvetica Bold": family plus style.
    pub name: String,
    pub family: String,
    pub style: String,
    id: fontdb::ID,
}

fn db() -> &'static fontdb::Database {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

fn style_name(f: &fontdb::FaceInfo) -> String {
    let w = match f.weight.0 {
        0..=149 => "Thin",
        150..=249 => "Extra Light",
        250..=349 => "Light",
        350..=449 => "Regular",
        450..=549 => "Medium",
        550..=649 => "Semibold",
        650..=749 => "Bold",
        750..=849 => "Extra Bold",
        _ => "Black",
    };
    let slant = match f.style {
        fontdb::Style::Normal => "",
        fontdb::Style::Italic => "Italic",
        fontdb::Style::Oblique => "Oblique",
    };
    match (w, slant) {
        ("Regular", "") => "Regular".into(),
        ("Regular", s) => s.into(),
        (w, "") => w.into(),
        (w, s) => format!("{w} {s}"),
    }
}

/// Every installed font face with outlines, sorted by name (one entry per
/// distinct family + style).
pub fn fonts() -> &'static [FontFace] {
    static LIST: OnceLock<Vec<FontFace>> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut out: Vec<FontFace> = Vec::new();
        for f in db().faces() {
            let Some((family, _)) = f.families.first() else { continue };
            // Emoji and other color/bitmap fonts have no outlines to give;
            // names starting with a dot are macOS's private system faces.
            if family.to_ascii_lowercase().contains("emoji") || family.starts_with('.') {
                continue;
            }
            let style = style_name(f);
            let name = if style == "Regular" { family.clone() } else { format!("{family} {style}") };
            if out.iter().any(|o| o.name == name) {
                continue;
            }
            out.push(FontFace { name, family: family.clone(), style, id: f.id });
        }
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        out
    })
}

/// A font by its list name ("Helvetica Bold"), else by family (its
/// regular style), case-insensitive.
pub fn find_font(name: &str) -> Option<&'static FontFace> {
    let n = name.trim().to_lowercase();
    let all = fonts();
    all.iter()
        .find(|f| f.name.to_lowercase() == n)
        .or_else(|| all.iter().find(|f| f.family.to_lowercase() == n && f.style == "Regular"))
        .or_else(|| all.iter().find(|f| f.family.to_lowercase() == n))
}

/// The default font: Helvetica, else the first one installed.
pub fn default_font() -> Option<&'static FontFace> {
    find_font("Helvetica").or_else(|| find_font("Arial")).or_else(|| fonts().first())
}

/// Collects one glyph's outline as closed segment loops (font units, y up).
struct Outline {
    loops: Vec<Vec<Seg>>,
    cur: Vec<Seg>,
    start: DVec3,
    at: DVec3,
    dx: f64,
    dy: f64,
    k: f64,
}

impl Outline {
    fn p(&self, x: f32, y: f32) -> DVec3 {
        DVec3::new((x as f64 + self.dx) * self.k, (y as f64 + self.dy) * self.k, 0.0)
    }
    fn push(&mut self, s: Seg) {
        if s.start().distance(s.end()) > 1e-9 || matches!(s, Seg::Cubic { .. }) {
            self.cur.push(s);
        }
    }
    fn finish(&mut self) {
        if self.at.distance(self.start) > 1e-9 {
            self.push(Seg::Line { a: self.at, b: self.start });
        }
        // Weld the last end to the first start exactly (the loop must close).
        if let (Some(first), Some(last)) = (self.cur.first().map(|s| s.start()), self.cur.last_mut()) {
            match last {
                Seg::Line { b, .. } => *b = first,
                Seg::Cubic { c } => c[3] = first,
                _ => {}
            }
        }
        if !self.cur.is_empty() {
            self.loops.push(std::mem::take(&mut self.cur));
        }
    }
}

impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        if !self.cur.is_empty() {
            self.finish();
        }
        self.start = self.p(x, y);
        self.at = self.start;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let b = self.p(x, y);
        self.push(Seg::Line { a: self.at, b });
        self.at = b;
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        // A quadratic is a cubic with its handles 2/3 of the way to the control point.
        let (q, e) = (self.p(x1, y1), self.p(x, y));
        let c1 = self.at + (q - self.at) * (2.0 / 3.0);
        let c2 = e + (q - e) * (2.0 / 3.0);
        self.push(Seg::Cubic { c: [self.at, c1, c2, e] });
        self.at = e;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let e = self.p(x, y);
        self.push(Seg::Cubic { c: [self.at, self.p(x1, y1), self.p(x2, y2), e] });
        self.at = e;
    }
    fn close(&mut self) {
        self.finish();
        self.at = self.start;
    }
}

/// A line of `text` in `font` as closed curves, cap height `cap_height`,
/// laid out from 0,0 along +x on the baseline (y up, z 0). Letter holes
/// (o, e, a) are their own inner curves.
pub fn text_curves(text: &str, font: &FontFace, cap_height: f64) -> anyhow::Result<Vec<Curve>> {
    if text.trim().is_empty() {
        bail!("no text to lay out");
    }
    if cap_height <= 0.0 {
        bail!("letter height must be positive");
    }
    db().with_face_data(font.id, |data, index| -> anyhow::Result<Vec<Curve>> {
        let face = rustybuzz::Face::from_slice(data, index).ok_or_else(|| anyhow!("couldn't read the font {}", font.name))?;
        // Cap height from the font, else measured off a capital H.
        let cap_units = face
            .capital_height()
            .map(|h| h as f64)
            .filter(|h| *h > 0.0)
            .or_else(|| face.glyph_index('H').and_then(|g| face.glyph_bounding_box(g)).map(|b| b.y_max as f64))
            .unwrap_or(face.ascender() as f64 * 0.7);
        let k = cap_height / cap_units;
        let mut buf = rustybuzz::UnicodeBuffer::new();
        buf.push_str(text);
        let shaped = rustybuzz::shape(&face, &[], buf);
        let mut out = Vec::new();
        let (mut pen_x, mut pen_y) = (0.0f64, 0.0f64);
        for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
            let mut o = Outline { loops: vec![], cur: vec![], start: DVec3::ZERO, at: DVec3::ZERO, dx: pen_x + pos.x_offset as f64, dy: pen_y + pos.y_offset as f64, k };
            if face.outline_glyph(ttf_parser::GlyphId(info.glyph_id as u16), &mut o).is_some() {
                o.finish();
                out.extend(o.loops.into_iter().filter(|l| !l.is_empty()).map(|segs| Curve::PolyCurve { segs }));
            }
            pen_x += pos.x_advance as f64;
            pen_y += pos.y_advance as f64;
        }
        if out.is_empty() {
            bail!("{} has no outlines for that text", font.name);
        }
        Ok(out)
    })
    .ok_or_else(|| anyhow!("couldn't open the font {}", font.name))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helvetica_h_is_cap_height_tall() {
        let Some(font) = default_font() else { return };
        let curves = text_curves("H", font, 5.0).unwrap();
        assert!(!curves.is_empty());
        let pts: Vec<DVec3> = curves.iter().flat_map(|c| c.sample(0.01)).collect();
        let (lo, hi) = pts.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.y), hi.max(p.y)));
        assert!(lo.abs() < 0.05, "sits on the baseline: {lo}");
        assert!((hi - 5.0).abs() < 0.05, "cap height 5: {hi}");
        assert!(curves.iter().all(|c| c.is_closed()), "every contour closed");
    }

    #[test]
    fn letters_with_holes_have_inner_curves() {
        let Some(font) = default_font() else { return };
        let o = text_curves("o", font, 5.0).unwrap();
        assert_eq!(o.len(), 2, "an o is an outer and an inner contour");
        assert!(text_curves("  ", font, 5.0).is_err());
        assert!(text_curves("A", font, 0.0).is_err());
        // Kerning: "AV" is narrower than "A" and "V" set apart.
        let width = |t: &str| {
            let pts: Vec<DVec3> = text_curves(t, font, 5.0).unwrap().iter().flat_map(|c| c.sample(0.05)).collect();
            pts.iter().map(|p| p.x).fold(f64::MIN, f64::max) - pts.iter().map(|p| p.x).fold(f64::MAX, f64::min)
        };
        assert!(width("AV") <= width("A") + width("V") + 0.01);
    }
}
