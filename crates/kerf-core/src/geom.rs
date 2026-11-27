//! Pure-math curve definitions and sampling. No kernel calls here, so curves
//! can be previewed every frame while the user is drawing.

use glam::DVec3;
use serde::{Deserialize, Serialize};

/// A 2D-ish curve drawn on a construction plane, stored in world coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Curve {
    Line { a: DVec3, b: DVec3 },
    /// Three-point arc: start, a point on the arc, end.
    Arc { start: DVec3, mid: DVec3, end: DVec3 },
    Circle { center: DVec3, normal: DVec3, radius: f64 },
    Polyline { points: Vec<DVec3>, closed: bool },
    /// Cubic Bezier path, Illustrator style: anchors with in/out handles.
    /// A handle equal to its anchor means a corner on that side.
    Bezier { nodes: Vec<BezierNode>, closed: bool },
    /// Mixed lines, arcs and cubics joined end to end (made by Join/Trim).
    PolyCurve { segs: Vec<crate::curves::Seg> },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BezierNode {
    pub p: DVec3,
    pub h_in: DVec3,
    pub h_out: DVec3,
}

impl BezierNode {
    pub fn corner(p: DVec3) -> Self {
        Self { p, h_in: p, h_out: p }
    }
}

/// The cubic segments of a Bezier path as control points [p0, c1, c2, p1].
pub fn bezier_segments(nodes: &[BezierNode], closed: bool) -> Vec<[DVec3; 4]> {
    let n = nodes.len();
    let count = if closed && n > 1 { n } else { n.saturating_sub(1) };
    (0..count)
        .map(|i| {
            let (a, b) = (nodes[i], nodes[(i + 1) % n]);
            [a.p, a.h_out, b.h_in, b.p]
        })
        .collect()
}

pub fn cubic(c: &[DVec3; 4], t: f64) -> DVec3 {
    let u = 1.0 - t;
    c[0] * (u * u * u) + c[1] * (3.0 * u * u * t) + c[2] * (3.0 * u * t * t) + c[3] * (t * t * t)
}

/// True when both handles sit on their anchors, so the segment is straight.
pub fn is_straight(c: &[DVec3; 4]) -> bool {
    c[1].distance(c[0]) < 1e-12 && c[2].distance(c[3]) < 1e-12
}

fn sample_cubic(c: &[DVec3; 4], tol: f64, out: &mut Vec<DVec3>) {
    if is_straight(c) {
        out.push(c[3]);
        return;
    }
    let ctrl = c[0].distance(c[1]) + c[1].distance(c[2]) + c[2].distance(c[3]);
    let n = ((ctrl / tol.max(1e-6)).sqrt() * 0.6).ceil().clamp(4.0, 256.0) as usize;
    out.extend((1..=n).map(|i| cubic(c, i as f64 / n as f64)));
}

impl Curve {
    pub fn is_closed(&self) -> bool {
        match self {
            Curve::Line { .. } | Curve::Arc { .. } => false,
            Curve::Circle { .. } => true,
            Curve::Bezier { nodes, closed } => *closed && nodes.len() >= 2,
            Curve::PolyCurve { segs } => crate::curves::is_closed(segs),
            Curve::Polyline { points, closed } => {
                *closed || (points.len() > 2 && points[0].distance(*points.last().unwrap()) < 1e-9)
            }
        }
    }

    /// Normal of the plane the curve lies on, if it defines one.
    pub fn plane_normal(&self) -> Option<DVec3> {
        let n = match self {
            Curve::Circle { normal, .. } => *normal,
            Curve::Arc { start, mid, end } => (*mid - *start).cross(*end - *start),
            Curve::Polyline { points, .. } => newell_normal(points),
            Curve::Bezier { .. } | Curve::PolyCurve { .. } => newell_normal(&self.sample(0.05)),
            Curve::Line { .. } => return None,
        };
        (n.length_squared() > 1e-18).then(|| n.normalize())
    }

    /// Points along the curve for display. `tol` is the max chord deviation.
    pub fn sample(&self, tol: f64) -> Vec<DVec3> {
        match self {
            Curve::Line { a, b } => vec![*a, *b],
            Curve::Polyline { points, closed } => {
                let mut p = points.clone();
                if *closed && !p.is_empty() {
                    p.push(p[0]);
                }
                p
            }
            Curve::Bezier { nodes, closed } => {
                let mut out: Vec<DVec3> = nodes.first().map(|n| n.p).into_iter().collect();
                for seg in bezier_segments(nodes, *closed) {
                    sample_cubic(&seg, tol, &mut out);
                }
                out
            }
            Curve::PolyCurve { segs } => {
                let mut out: Vec<DVec3> = segs.first().map(|s| s.start()).into_iter().collect();
                for s in segs {
                    out.extend(s.sample(tol).into_iter().skip(1).map(|(_, p)| p));
                }
                out
            }
            Curve::Circle { center, normal, radius } => {
                let (u, v) = basis(*normal);
                let n = segments_for(*radius, std::f64::consts::TAU, tol);
                (0..=n)
                    .map(|i| {
                        let t = std::f64::consts::TAU * i as f64 / n as f64;
                        *center + (u * t.cos() + v * t.sin()) * *radius
                    })
                    .collect()
            }
            Curve::Arc { start, mid, end } => match arc_frame(*start, *mid, *end) {
                Some(f) => {
                    let n = segments_for(f.radius, f.sweep, tol);
                    (0..=n).map(|i| f.point(f.sweep * i as f64 / n as f64)).collect()
                }
                None => vec![*start, *end],
            },
        }
    }

    pub fn translated(&self, d: DVec3) -> Curve {
        match self {
            Curve::Line { a, b } => Curve::Line { a: *a + d, b: *b + d },
            Curve::Arc { start, mid, end } => Curve::Arc { start: *start + d, mid: *mid + d, end: *end + d },
            Curve::Circle { center, normal, radius } => Curve::Circle { center: *center + d, normal: *normal, radius: *radius },
            Curve::Polyline { points, closed } => Curve::Polyline { points: points.iter().map(|p| *p + d).collect(), closed: *closed },
            Curve::Bezier { nodes, closed } => Curve::Bezier {
                nodes: nodes.iter().map(|n| BezierNode { p: n.p + d, h_in: n.h_in + d, h_out: n.h_out + d }).collect(),
                closed: *closed,
            },
            Curve::PolyCurve { segs } => Curve::PolyCurve { segs: segs.iter().map(|s| s.translated(d)).collect() },
        }
    }

    /// Control/defining points, for snapping and selection grips.
    pub fn grips(&self) -> Vec<DVec3> {
        match self {
            Curve::Line { a, b } => vec![*a, *b],
            Curve::Arc { start, mid, end } => vec![*start, *mid, *end],
            Curve::Circle { center, .. } => vec![*center],
            Curve::Polyline { points, .. } => points.clone(),
            Curve::Bezier { nodes, .. } => nodes.iter().map(|n| n.p).collect(),
            Curve::PolyCurve { segs } => {
                let mut g: Vec<DVec3> = segs.iter().map(|s| s.start()).collect();
                if !crate::curves::is_closed(segs) {
                    g.extend(segs.last().map(|s| s.end()));
                }
                g
            }
        }
    }
}

/// Center, radius and angular parameterization of a three-point arc.
pub struct ArcFrame {
    pub center: DVec3,
    pub radius: f64,
    pub u: DVec3,
    pub v: DVec3,
    pub sweep: f64,
}

impl ArcFrame {
    pub fn point(&self, t: f64) -> DVec3 {
        self.center + (self.u * t.cos() + self.v * t.sin()) * self.radius
    }
}

pub fn arc_frame(a: DVec3, b: DVec3, c: DVec3) -> Option<ArcFrame> {
    let ab = b - a;
    let ac = c - a;
    let n = ab.cross(ac);
    let n2 = n.length_squared();
    if n2 < 1e-18 {
        return None; // collinear
    }
    // Circumcenter of triangle abc.
    let center = a + (n.cross(ab) * ac.length_squared() + ac.cross(n) * ab.length_squared()) / (2.0 * n2);
    let radius = center.distance(a);
    let normal = n.normalize();
    let u = (a - center).normalize();
    let v = normal.cross(u);
    let angle = |p: DVec3| {
        let d = p - center;
        let t = d.dot(v).atan2(d.dot(u));
        if t < 0.0 { t + std::f64::consts::TAU } else { t }
    };
    // Going counter-clockwise around `normal` from a, b comes before c by construction.
    let sweep = angle(c);
    Some(ArcFrame { center, radius, u, v, sweep })
}

/// Orthonormal basis perpendicular to `n`.
/// Nominal Torx (hexalobular) sizes: point-to-point A and across-flutes B,
/// in mm (ISO 10664, nominal).
pub const TORX: &[(&str, f64, f64)] = &[
    ("T5", 1.42, 1.02),
    ("T6", 1.75, 1.27),
    ("T7", 1.97, 1.42),
    ("T8", 2.40, 1.75),
    ("T9", 2.58, 1.87),
    ("T10", 2.80, 2.05),
    ("T15", 3.35, 2.40),
    ("T20", 3.95, 2.85),
    ("T25", 4.50, 3.25),
    ("T27", 5.10, 3.65),
    ("T30", 5.60, 4.05),
    ("T40", 6.75, 4.85),
    ("T45", 7.93, 5.64),
    ("T50", 8.95, 6.45),
    ("T55", 11.35, 7.75),
    ("T60", 13.45, 9.65),
];

/// A Torx outline: six outer lobes (radius `0.0857 A`) joined by tangent
/// concave flutes, A point to point and B across the flutes, as twelve arcs.
pub fn torx(center: DVec3, normal: DVec3, a: f64, b: f64) -> Curve {
    let (u, v) = basis(normal);
    let re = 0.0857 * a;
    let ro = a / 2.0 - re;
    // Flute radius so it meets the lobes tangentially.
    let gap = |ri: f64| {
        let r_in = b / 2.0 + ri;
        (ro * ro + r_in * r_in - 2.0 * ro * r_in * (std::f64::consts::PI / 6.0).cos()).sqrt() - (re + ri)
    };
    let (mut lo, mut hi) = (0.0, a);
    for _ in 0..100 {
        let m = (lo + hi) / 2.0;
        if gap(m) > 0.0 { lo = m } else { hi = m }
    }
    let ri = (lo + hi) / 2.0;
    let r_in = b / 2.0 + ri;
    let at = |r: f64, deg: f64| {
        let t = deg.to_radians();
        center + (u * t.cos() + v * t.sin()) * r
    };
    let touch = |lobe: DVec3, flute: DVec3| lobe + (flute - lobe) * (re / (re + ri));
    let mut segs = Vec::new();
    for k in 0..6 {
        let d = 60.0 * k as f64;
        let lobe = at(ro, d);
        let (f0, f1) = (at(r_in, d - 30.0), at(r_in, d + 30.0));
        let (t0, t1) = (touch(lobe, f0), touch(lobe, f1));
        segs.push(crate::curves::Seg::Arc { start: t0, mid: at(ro + re, d), end: t1 });
        let next = at(ro, d + 60.0);
        segs.push(crate::curves::Seg::Arc { start: t1, mid: at(b / 2.0, d + 30.0), end: touch(next, f1) });
    }
    crate::curves::from_segments(segs).expect("a torx outline")
}

/// What a regular polygon's size means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolySize {
    /// Center to a corner.
    Corner,
    /// Across flats: side to opposite side (hex stock, wrench sizes).
    Flats,
    /// Length of one side.
    Side,
}

impl PolySize {
    /// Center-to-corner radius for this size.
    pub fn circumradius(self, sides: usize, size: f64) -> f64 {
        let half = std::f64::consts::PI / sides as f64;
        match self {
            PolySize::Corner => size,
            PolySize::Flats => size / 2.0 / half.cos(),
            PolySize::Side => size / (2.0 * half.sin()),
        }
    }

    /// The size shown for a center-to-corner radius.
    pub fn from_circumradius(self, sides: usize, r: f64) -> f64 {
        let half = std::f64::consts::PI / sides as f64;
        match self {
            PolySize::Corner => r,
            PolySize::Flats => 2.0 * r * half.cos(),
            PolySize::Side => 2.0 * r * half.sin(),
        }
    }
}

/// A closed regular polygon: `first` points from the center to the first
/// corner (its length is ignored), `r` is center to corner.
pub fn regular_polygon(center: DVec3, normal: DVec3, first: DVec3, sides: usize, r: f64) -> Curve {
    let n = normal.normalize();
    let u = (first - n * first.dot(n)).normalize();
    let v = n.cross(u);
    let points = (0..sides)
        .map(|k| {
            let a = k as f64 / sides as f64 * std::f64::consts::TAU;
            center + (u * a.cos() + v * a.sin()) * r
        })
        .collect();
    Curve::Polyline { points, closed: true }
}

/// An ellipse as a closed Bezier: `axis` is the first semi-axis (direction
/// and length), `b` the second. Eight cubic pieces (an affine image of a
/// circle's), within about a millionth of the radius of the true ellipse.
pub fn ellipse(center: DVec3, normal: DVec3, axis: DVec3, b: f64) -> Curve {
    let n = normal.normalize();
    let u = axis - n * axis.dot(n);
    let a = u.length();
    let (u, v) = (u / a, n.cross(u / a));
    const K: usize = 8;
    let step = std::f64::consts::TAU / K as f64;
    let h = 4.0 / 3.0 * (step / 4.0).tan();
    let at = |t: f64| center + u * (a * t.cos()) + v * (b * t.sin());
    let tangent = |t: f64| u * (-a * t.sin()) + v * (b * t.cos());
    let nodes = (0..K)
        .map(|k| {
            let t = k as f64 * step;
            let p = at(t);
            BezierNode { p, h_in: p - tangent(t) * h, h_out: p + tangent(t) * h }
        })
        .collect();
    Curve::Bezier { nodes, closed: true }
}

pub fn basis(n: DVec3) -> (DVec3, DVec3) {
    let n = n.normalize();
    let helper = if n.z.abs() < 0.9 { DVec3::Z } else { DVec3::X };
    let u = helper.cross(n).normalize();
    // For n = +Z this gives u = -Y; rotate so u = +X for the common case.
    let (u, v) = if (n - DVec3::Z).length_squared() < 1e-12 {
        (DVec3::X, DVec3::Y)
    } else {
        (u, n.cross(u))
    };
    (u, v)
}

fn segments_for(radius: f64, sweep: f64, tol: f64) -> usize {
    let tol = tol.max(1e-6).min(radius.max(1e-6));
    let step = 2.0 * (1.0 - tol / radius.max(1e-9)).clamp(-1.0, 1.0).acos();
    ((sweep / step.max(1e-3)).ceil() as usize).clamp(8, 512)
}

fn newell_normal(points: &[DVec3]) -> DVec3 {
    let mut n = DVec3::ZERO;
    for (i, p) in points.iter().enumerate() {
        let q = points[(i + 1) % points.len()];
        n += DVec3::new((p.y - q.y) * (p.z + q.z), (p.z - q.z) * (p.x + q.x), (p.x - q.x) * (p.y + q.y));
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_through_three_points() {
        let f = arc_frame(DVec3::X, DVec3::Y, -DVec3::X).unwrap();
        assert!(f.center.length() < 1e-9);
        assert!((f.radius - 1.0).abs() < 1e-9);
        assert!((f.sweep - std::f64::consts::PI).abs() < 1e-9);
    }

    #[test]
    fn bezier_closed_path() {
        let n = |x: f64, y: f64| BezierNode::corner(DVec3::new(x, y, 0.0));
        let mut b = n(10.0, 0.0);
        b.h_out = DVec3::new(10.0, 5.0, 0.0);
        let c = Curve::Bezier { nodes: vec![n(0.0, 0.0), b, n(0.0, 10.0)], closed: true };
        assert!(c.is_closed());
        assert!((c.plane_normal().unwrap() - DVec3::Z).length() < 1e-9);
        let s = c.sample(0.01);
        assert_eq!(s.first(), s.last());
        assert!(s.len() > 6);
    }

    #[test]
    fn rectangle_normal_is_z() {
        let c = Curve::Polyline {
            points: vec![DVec3::ZERO, DVec3::X, DVec3::new(1.0, 1.0, 0.0), DVec3::Y],
            closed: true,
        };
        assert!((c.plane_normal().unwrap() - DVec3::Z).length() < 1e-9);
        assert!(c.is_closed());
    }
}
