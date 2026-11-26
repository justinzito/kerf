//! The Measure tool: distances, angles and edge lengths/radii. Pinned
//! measurements stay in the views (and in `kerf live`) until cleared.

use glam::DVec3;
use kerf_core::Curve;
use kerf_core::geom::arc_frame;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Distance,
    Angle,
    Edge,
}

impl Mode {
    pub fn next(self) -> Mode {
        match self {
            Mode::Distance => Mode::Angle,
            Mode::Angle => Mode::Edge,
            Mode::Edge => Mode::Distance,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Distance => "distance",
            Mode::Angle => "angle",
            Mode::Edge => "edge",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Measurement {
    Distance { a: DVec3, b: DVec3 },
    /// The angle at `v` between `a` and `c`.
    Angle { a: DVec3, v: DVec3, c: DVec3 },
    /// A curve or solid edge: its points and what was found.
    Edge { pts: Vec<DVec3>, info: EdgeInfo },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeInfo {
    pub length: f64,
    /// Radius if the edge is (part of) a circle.
    pub radius: Option<f64>,
    pub closed: bool,
}

fn mm(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

pub fn angle_deg(a: DVec3, v: DVec3, c: DVec3) -> f64 {
    let (p, q) = ((a - v).normalize_or_zero(), (c - v).normalize_or_zero());
    p.dot(q).clamp(-1.0, 1.0).acos().to_degrees()
}

impl Measurement {
    pub fn label(&self) -> String {
        match self {
            Measurement::Distance { a, b } => {
                let d = *b - *a;
                format!("{}  (dx {}  dy {}  dz {})", mm(d.length()), mm(d.x.abs()), mm(d.y.abs()), mm(d.z.abs()))
            }
            Measurement::Angle { a, v, c } => format!("{:.2}°", angle_deg(*a, *v, *c)),
            Measurement::Edge { info, .. } => info.label(),
        }
    }

    /// Lines to draw.
    pub fn lines(&self) -> Vec<Vec<DVec3>> {
        match self {
            Measurement::Distance { a, b } => vec![vec![*a, *b]],
            Measurement::Angle { a, v, c } => vec![vec![*a, *v, *c]],
            Measurement::Edge { pts, .. } => vec![pts.clone()],
        }
    }

    /// Where the label goes.
    pub fn anchor(&self) -> DVec3 {
        match self {
            Measurement::Distance { a, b } => (*a + *b) * 0.5,
            Measurement::Angle { v, .. } => *v,
            Measurement::Edge { pts, .. } => kerf_core::kernel::polyline_mid(pts).unwrap_or_default(),
        }
    }

    pub fn json(&self) -> Value {
        let r3 = |p: &DVec3| [p.x, p.y, p.z].map(|v| (v * 1000.0).round() / 1000.0);
        match self {
            Measurement::Distance { a, b } => json!({ "kind": "distance", "from": r3(a), "to": r3(b), "distance": a.distance(*b), "label": self.label() }),
            Measurement::Angle { a, v, c } => {
                json!({ "kind": "angle", "points": [r3(a), r3(v), r3(c)], "degrees": angle_deg(*a, *v, *c), "label": self.label() })
            }
            Measurement::Edge { info, pts } => json!({
                "kind": "edge",
                "length": info.length,
                "radius": info.radius,
                "closed": info.closed,
                "middle": r3(&kerf_core::kernel::polyline_mid(pts).unwrap_or_default()),
                "label": self.label(),
            }),
        }
    }
}

impl EdgeInfo {
    pub fn label(&self) -> String {
        match (self.radius, self.closed) {
            (Some(r), true) => format!("Ø {}  (r {})", mm(2.0 * r), mm(r)),
            (Some(r), false) => format!("arc r {}  length {}", mm(r), mm(self.length)),
            (None, _) => format!("length {}", mm(self.length)),
        }
    }

    /// From a polyline (a solid edge, or a sampled curve): its length, and a
    /// radius when every point sits on one circle.
    pub fn of_points(pts: &[DVec3]) -> EdgeInfo {
        let length = pts.windows(2).map(|w| w[0].distance(w[1])).sum();
        let closed = pts.len() > 2 && pts[0].distance(*pts.last().unwrap()) < 1e-6;
        // A circle: every point on one circle, and the middles of the pieces
        // close to it too (a rectangle's corners alone lie on a circle).
        let radius = (pts.len() >= 8)
            .then(|| {
                let n = pts.len();
                let (a, b, c) = (pts[0], pts[n / 3], pts[2 * n / 3]);
                let f = arc_frame(a, b, c)?;
                let on = |p: DVec3, tol: f64| (p.distance(f.center) - f.radius).abs() < tol;
                let mid_tol = (0.02 * f.radius).max(0.02);
                (pts.iter().all(|p| on(*p, 1e-3 * f.radius.max(1.0))) && pts.windows(2).all(|w| on((w[0] + w[1]) * 0.5, mid_tol)))
                    .then_some(f.radius)
            })
            .flatten();
        EdgeInfo { length, radius, closed }
    }

    /// From a curve, exact for circles and arcs.
    pub fn of_curve(c: &Curve) -> EdgeInfo {
        match c {
            Curve::Circle { radius, .. } => EdgeInfo { length: std::f64::consts::TAU * radius, radius: Some(*radius), closed: true },
            Curve::Arc { start, mid, end } => match arc_frame(*start, *mid, *end) {
                Some(f) => EdgeInfo { length: f.radius * f.sweep.abs(), radius: Some(f.radius), closed: false },
                None => EdgeInfo::of_points(&c.sample(0.001)),
            },
            _ => {
                let mut i = EdgeInfo::of_points(&c.sample(0.001));
                i.closed = c.is_closed();
                i
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        let d = Measurement::Distance { a: DVec3::ZERO, b: DVec3::new(3.0, 4.0, 0.0) };
        assert_eq!(d.label(), "5  (dx 3  dy 4  dz 0)");
        let a = Measurement::Angle { a: DVec3::X, v: DVec3::ZERO, c: DVec3::Y };
        assert_eq!(a.label(), "90.00°");
    }

    #[test]
    fn edges_find_circles() {
        let circle = Curve::Circle { center: DVec3::ZERO, normal: DVec3::Z, radius: 5.0 };
        let i = EdgeInfo::of_curve(&circle);
        assert_eq!(i.label(), "Ø 10  (r 5)");
        // A solid's circular edge comes as a polyline: the radius is found.
        let pts = circle.sample(0.01);
        let i = EdgeInfo::of_points(&pts);
        assert!(i.closed && (i.radius.unwrap() - 5.0).abs() < 1e-6, "{i:?}");
        // A straight edge is just a length.
        let line = EdgeInfo::of_points(&[DVec3::ZERO, DVec3::new(0.0, 0.0, 12.5)]);
        assert_eq!(line.label(), "length 12.5");
        // A rectangle isn't a circle.
        let rect = Curve::Polyline { points: vec![DVec3::ZERO, DVec3::X * 4.0, DVec3::new(4.0, 2.0, 0.0), DVec3::Y * 2.0], closed: true };
        assert_eq!(EdgeInfo::of_curve(&rect).label(), "length 12");
    }
}
