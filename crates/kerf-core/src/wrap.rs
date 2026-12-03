//! Wrap: a flat drawing rolled onto a cylinder. The drawing is the tube
//! unrolled: across (along `side`) is the distance around the tube, measured
//! on its surface, starting from the drawing's left edge at `front` (0°)
//! wherever it was drawn; up (along `axis`) is height. A closed
//! shape becomes a solid that follows the tube, from its surface (the
//! circle's radius) `depth` in, its sides square to the wall (each point
//! moves in along its own radius).

use crate::curves::{Seg, from_segments, segments};
use crate::geom::Curve;
use glam::DVec3;

/// How closely the rolled curve follows the exact wrap (mm).
const FIT_TOL: f64 = 0.005;

/// The cylinder a drawing wraps onto.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub center: DVec3,
    /// Unit, along the tube.
    pub axis: DVec3,
    /// Unit, square to the axis: where 0 across lands.
    pub front: DVec3,
    /// Unit: the drawing's across direction; going that way turns from
    /// `front` toward `side`.
    pub side: DVec3,
    /// The tube's outer radius: distances across the drawing are measured on it.
    pub radius: f64,
    /// The across position (from `center`) that lands at `front`: the
    /// drawing's left edge (see `starting_at`).
    pub start: f64,
    /// Unit: across on the page (where `side` started out; turning the
    /// frame moves `front` and `side` but not this).
    pub across: DVec3,
}

impl Frame {
    /// The flat point `p` rolled onto the cylinder of radius `r`.
    pub fn map(&self, p: DVec3, r: f64) -> DVec3 {
        let d = p - self.center;
        let theta = (d.dot(self.across) - self.start) / self.radius;
        self.center + self.axis * d.dot(self.axis) + (self.front * theta.cos() + self.side * theta.sin()) * r
    }

    /// The turn (radians) a flat point lands at.
    pub fn angle(&self, p: DVec3) -> f64 {
        ((p - self.center).dot(self.across) - self.start) / self.radius
    }

    /// This frame turned `angle` radians around the axis (positive goes the
    /// way across goes): the drawing's start lands there instead of at the front.
    pub fn turned(mut self, angle: f64) -> Self {
        if angle != 0.0 {
            let (s, c) = angle.sin_cos();
            (self.front, self.side) = (self.front * c + self.side * s, self.side * c - self.front * s);
        }
        self
    }

    /// The same placement measured from the far side of the tube from the
    /// drawing's middle: the drawing then sits between 0 and 2π, clear of
    /// a cylinder's seam at 0 (a face on the seam won't mesh).
    pub fn away_from_seam(self, drawing: &Curve) -> Self {
        let (lo, hi) = drawing.sample(0.01).iter().map(|p| self.angle(*p)).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), t| (a.min(t), b.max(t)));
        if !lo.is_finite() {
            return self;
        }
        let shift = (lo + hi) / 2.0 - std::f64::consts::PI;
        let mut f = self.turned(shift);
        f.start += shift * f.radius;
        f
    }

    /// This frame with the drawing's left edge at 0° (the front), so where
    /// it was drawn on the page doesn't matter.
    pub fn starting_at(mut self, drawing: &Curve) -> Self {
        let lo = drawing.sample(0.01).iter().map(|p| (*p - self.center).dot(self.across)).fold(f64::INFINITY, f64::min);
        self.start = if lo.is_finite() { lo } else { 0.0 };
        self
    }
}

/// A frame for wrapping around the circle `(center, normal, radius)`: 0
/// across faces the Front view (-y), or -x / +z when the tube runs along y.
pub fn frame_for_circle(center: DVec3, normal: DVec3, radius: f64) -> Option<Frame> {
    let axis = normal.try_normalize()?;
    let front = [DVec3::NEG_Y, DVec3::NEG_X, DVec3::Z]
        .into_iter()
        .find_map(|v| (v - axis * v.dot(axis)).try_normalize().filter(|f| f.dot(v) > 0.5))?;
    let side = axis.cross(front);
    (radius > 0.0).then_some(Frame { center, axis, front, side, radius, start: 0.0, across: side })
}

/// The flat curve rolled onto radius `r`, as cubic pieces that follow the
/// exact wrap within `FIT_TOL` (lines across become arcs and spirals).
pub fn wrap_curve(curve: &Curve, f: &Frame, r: f64) -> Option<Curve> {
    let mut out = Vec::new();
    for s in segments(curve) {
        let s = match s {
            // A full circle: as four pieces, so it can be rolled.
            Seg::Circle { .. } => {
                for k in 0..4 {
                    fit(&|t| f.map(s.eval((k as f64 + t) / 4.0), r), 0, &mut out);
                }
                continue;
            }
            s => s,
        };
        fit(&|t| f.map(s.eval(t), r), 0, &mut out);
    }
    // Weld the pieces end to end exactly.
    for k in 1..out.len() {
        let p = out[k - 1].end();
        if let Seg::Cubic { c } = &mut out[k] {
            c[0] = p;
        }
    }
    if curve.is_closed() {
        if let (Some(first), Some(Seg::Cubic { c })) = (out.first().map(|s| s.start()), out.last_mut()) {
            c[3] = first;
        }
    }
    let mut nodes_curve = from_segments(out)?;
    if let Curve::Bezier { closed, .. } = &mut nodes_curve {
        *closed = curve.is_closed();
    }
    Some(nodes_curve)
}

/// A cubic through `g(0)` and `g(1)` with `g`'s end directions, handle
/// lengths fitted to `g`; split in half until within `FIT_TOL`.
fn fit(g: &dyn Fn(f64) -> DVec3, depth: u32, out: &mut Vec<Seg>) {
    let dir = |t: f64| {
        let h = 1e-5;
        let (a, b) = ((t - h).max(0.0), (t + h).min(1.0));
        (g(b) - g(a)).normalize_or_zero()
    };
    let (p0, p3) = (g(0.0), g(1.0));
    let (t0, t3) = (dir(0.0), dir(1.0));
    let bern = |u: f64| {
        let w = 1.0 - u;
        [w * w * w, 3.0 * w * w * u, 3.0 * w * u * u, u * u * u]
    };
    let (mut a11, mut a12, mut a22, mut r1, mut r2) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for k in 1..12 {
        let u = k as f64 / 12.0;
        let w = bern(u);
        let r = g(u) - (p0 * (w[0] + w[1]) + p3 * (w[2] + w[3]));
        let (x, y) = (t0 * w[1], -t3 * w[2]);
        a11 += x.dot(x);
        a12 += x.dot(y);
        a22 += y.dot(y);
        r1 += x.dot(r);
        r2 += y.dot(r);
    }
    let det = a11 * a22 - a12 * a12;
    let third = p0.distance(p3) / 3.0;
    let (alpha, beta) = if det.abs() > 1e-12 { ((r1 * a22 - r2 * a12) / det, (a11 * r2 - a12 * r1) / det) } else { (third, third) };
    let c = [p0, p0 + t0 * alpha, p3 - t3 * beta, p3];
    let fitted = Seg::Cubic { c };
    let pts: Vec<DVec3> = (0..=64).map(|k| fitted.eval(k as f64 / 64.0)).collect();
    let err = (0..16)
        .map(|k| {
            let q = g((k as f64 + 0.5) / 16.0);
            pts.windows(2).map(|w| point_seg(q, w[0], w[1])).fold(f64::MAX, f64::min)
        })
        .fold(0.0, f64::max);
    if err > FIT_TOL && depth < 12 {
        fit(&|t| g(t * 0.5), depth + 1, out);
        fit(&|t| g(0.5 + t * 0.5), depth + 1, out);
    } else {
        out.push(fitted);
    }
}

fn point_seg(p: DVec3, a: DVec3, b: DVec3) -> f64 {
    let ab = b - a;
    let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

/// The drawing as pieces in the cylinder's own coordinates (angle,
/// height), for the kernel: each piece is its degree (1 or 3) then its
/// points. Rolling is a straight scaling of the flat drawing in these
/// coordinates, so lines and Beziers stay exact; arcs become cubics.
pub fn surface_pieces(curve: &Curve, f: &Frame) -> Vec<f64> {
    let uv = |p: DVec3| {
        let d = p - f.center;
        [(d.dot(f.across) - f.start) / f.radius, d.dot(f.axis)]
    };
    let mut out = Vec::new();
    let cubic = |c: [DVec3; 4], out: &mut Vec<f64>| {
        out.push(3.0);
        for p in c {
            out.extend(uv(p));
        }
    };
    for s in segments(curve) {
        match s {
            Seg::Line { a, b } => {
                out.push(1.0);
                out.extend(uv(a));
                out.extend(uv(b));
            }
            Seg::Cubic { c } => cubic(c, &mut out),
            Seg::Arc { .. } | Seg::Circle { .. } => {
                for c in arc_cubics(&s) {
                    cubic(c, &mut out);
                }
            }
        }
    }
    out
}

/// Negate every angle in `surface_pieces` output (for a cylinder turning
/// the other way), keeping the heights.
pub fn flip_angles(segs: &mut [f64]) {
    let mut i = 0;
    while i < segs.len() {
        let n = segs[i] as usize + 1;
        for k in 0..n {
            let at = i + 1 + 2 * k;
            if at < segs.len() {
                segs[at] = 2.0 * std::f64::consts::PI - segs[at];
            }
        }
        i += 1 + 2 * n;
    }
}

/// An arc (or a whole circle) as cubics, a quarter turn or less each.
fn arc_cubics(s: &Seg) -> Vec<[DVec3; 4]> {
    let (center, u, v, r, sweep) = match *s {
        Seg::Arc { start, mid, end } => match crate::geom::arc_frame(start, mid, end) {
            Some(f) => (f.center, f.u, f.v, f.radius, f.sweep),
            None => return vec![[start, start.lerp(end, 1.0 / 3.0), start.lerp(end, 2.0 / 3.0), end]],
        },
        Seg::Circle { center, normal, radius } => {
            let (x, y) = crate::geom::basis(normal);
            (center, x, y, radius, std::f64::consts::TAU)
        }
        _ => return vec![],
    };
    let n = (sweep.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = sweep / n as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    (0..n)
        .map(|i| {
            let (a0, a1) = (step * i as f64, step * (i + 1) as f64);
            let p = |a: f64| center + (u * a.cos() + v * a.sin()) * r;
            let t = |a: f64| (-u * a.sin() + v * a.cos()) * r;
            [p(a0), p(a0) + t(a0) * k, p(a1) - t(a1) * k, p(a1)]
        })
        .collect()
}

/// Can this drawing wrap? It must fit once around (no overlapping itself).
pub fn check(curve: &Curve, f: &Frame) -> Result<(), String> {
    let pts = curve.sample(0.05);
    let (lo, hi) = pts.iter().map(|p| f.angle(*p)).fold((f64::MAX, f64::MIN), |(a, b), t| (a.min(t), b.max(t)));
    if hi - lo > std::f64::consts::TAU + 1e-6 {
        let around = std::f64::consts::TAU * f.radius;
        let r = format!("{:.3}", f.radius);
        let r = r.trim_end_matches('0').trim_end_matches('.');
        let wide = (hi - lo) * f.radius;
        return Err(format!("The drawing is {wide:.2} wide; once around the tube is {around:.2} (type 2*pi*{r})"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolls_across_into_turns_and_up_stays_up() {
        let f = frame_for_circle(DVec3::ZERO, DVec3::Z, 10.0).unwrap();
        assert!(f.front.distance(DVec3::NEG_Y) < 1e-12 && f.side.distance(DVec3::X) < 1e-12);
        // 0 across lands at the front; a quarter turn across lands at +x.
        assert!(f.map(DVec3::new(0.0, 0.0, 5.0), 10.0).distance(DVec3::new(0.0, -10.0, 5.0)) < 1e-12);
        let quarter = std::f64::consts::FRAC_PI_2 * 10.0;
        assert!(f.map(DVec3::new(quarter, 0.0, 0.0), 10.0).distance(DVec3::new(10.0, 0.0, 0.0)) < 1e-12);
        // A horizontal line once around becomes a ring.
        let line = Curve::Line { a: DVec3::new(-15.0, 0.0, 3.0), b: DVec3::new(15.0, 0.0, 3.0) };
        let w = wrap_curve(&line, &f, 10.0).unwrap();
        for p in w.sample(0.001) {
            assert!((p.truncate().length() - 10.0).abs() < 0.01 && (p.z - 3.0).abs() < 1e-9, "{p}");
        }
    }

    #[test]
    fn the_left_edge_starts_at_the_front_wherever_it_was_drawn() {
        let f = frame_for_circle(DVec3::ZERO, DVec3::Z, 10.0).unwrap();
        for x0 in [-30.0, 0.0, 47.5, 133.0] {
            let line = Curve::Line { a: DVec3::new(x0, 0.0, 3.0), b: DVec3::new(x0 + 5.0, 0.0, 3.0) };
            let g = f.starting_at(&line);
            // The left end lands at the front (-y), the right 0.5 rad around.
            assert!(g.map(DVec3::new(x0, 0.0, 3.0), 10.0).distance(DVec3::new(0.0, -10.0, 3.0)) < 1e-9);
            assert!((g.angle(DVec3::new(x0 + 5.0, 0.0, 3.0)) - 0.5).abs() < 1e-12);
        }
    }
}
