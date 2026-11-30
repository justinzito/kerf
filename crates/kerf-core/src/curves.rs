//! Curve editing: every curve breaks down into exact segments (line, arc,
//! cubic, full circle). Trim, join and explode work on segments and rebuild
//! the simplest curve type that fits.

use crate::geom::{BezierNode, Curve, arc_frame, basis, bezier_segments, cubic, is_straight};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

/// Ends closer than this count as touching (join, closed checks).
pub const JOIN_TOL: f64 = 1e-3;
/// Intersections must refine to within this distance.
const HIT_TOL: f64 = 1e-6;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "seg", rename_all = "snake_case")]
pub enum Seg {
    Line { a: DVec3, b: DVec3 },
    Arc { start: DVec3, mid: DVec3, end: DVec3 },
    Cubic { c: [DVec3; 4] },
    Circle { center: DVec3, normal: DVec3, radius: f64 },
}

impl Seg {
    pub fn start(&self) -> DVec3 {
        match *self {
            Seg::Line { a, .. } => a,
            Seg::Arc { start, .. } => start,
            Seg::Cubic { c } => c[0],
            Seg::Circle { .. } => self.eval(0.0),
        }
    }

    pub fn end(&self) -> DVec3 {
        match *self {
            Seg::Line { b, .. } => b,
            Seg::Arc { end, .. } => end,
            Seg::Cubic { c } => c[3],
            Seg::Circle { .. } => self.eval(0.0),
        }
    }

    /// Point at local parameter u in [0, 1]. Circles accept any u (periodic).
    pub fn eval(&self, u: f64) -> DVec3 {
        match *self {
            Seg::Line { a, b } => a.lerp(b, u),
            Seg::Arc { start, mid, end } => match arc_frame(start, mid, end) {
                Some(f) => f.point(f.sweep * u),
                None => start.lerp(end, u),
            },
            Seg::Cubic { c } => cubic(&c, u),
            Seg::Circle { center, normal, radius } => {
                let (x, y) = basis(normal);
                let t = TAU * u;
                center + (x * t.cos() + y * t.sin()) * radius
            }
        }
    }

    fn eval_exact(&self, u: f64) -> DVec3 {
        if matches!(self, Seg::Circle { .. }) {
            self.eval(u)
        } else if u <= 0.0 {
            self.start()
        } else if u >= 1.0 {
            self.end()
        } else {
            self.eval(u)
        }
    }

    /// The piece between u0 and u1. Ends at 0 and 1 are copied exactly so
    /// neighbouring segments stay welded.
    pub fn sub(&self, u0: f64, u1: f64) -> Seg {
        match *self {
            Seg::Line { .. } => Seg::Line { a: self.eval_exact(u0), b: self.eval_exact(u1) },
            Seg::Arc { .. } | Seg::Circle { .. } => Seg::Arc {
                start: self.eval_exact(u0),
                mid: self.eval((u0 + u1) * 0.5),
                end: self.eval_exact(u1),
            },
            Seg::Cubic { c } => {
                let mut s = sub_cubic(&c, u0, u1);
                if u0 <= 0.0 {
                    s[0] = c[0];
                }
                if u1 >= 1.0 {
                    s[3] = c[3];
                }
                Seg::Cubic { c: s }
            }
        }
    }

    pub fn translated(&self, d: DVec3) -> Seg {
        match *self {
            Seg::Line { a, b } => Seg::Line { a: a + d, b: b + d },
            Seg::Arc { start, mid, end } => Seg::Arc { start: start + d, mid: mid + d, end: end + d },
            Seg::Cubic { c } => Seg::Cubic { c: c.map(|p| p + d) },
            Seg::Circle { center, normal, radius } => Seg::Circle { center: center + d, normal, radius },
        }
    }

    pub fn reversed(&self) -> Seg {
        match *self {
            Seg::Line { a, b } => Seg::Line { a: b, b: a },
            Seg::Arc { start, mid, end } => Seg::Arc { start: end, mid, end: start },
            Seg::Cubic { c } => Seg::Cubic { c: [c[3], c[2], c[1], c[0]] },
            Seg::Circle { center, normal, radius } => Seg::Circle { center, normal: -normal, radius },
        }
    }

    /// (u, point) samples including both ends.
    pub fn sample(&self, tol: f64) -> Vec<(f64, DVec3)> {
        let n = match *self {
            Seg::Line { .. } => 1,
            Seg::Cubic { c } => {
                let ctrl = c[0].distance(c[1]) + c[1].distance(c[2]) + c[2].distance(c[3]);
                ((ctrl / tol.max(1e-6)).sqrt() * 0.6).ceil().clamp(4.0, 256.0) as usize
            }
            Seg::Arc { start, mid, end } => match arc_frame(start, mid, end) {
                Some(f) => arc_steps(f.radius, f.sweep, tol),
                None => 1,
            },
            Seg::Circle { radius, .. } => arc_steps(radius, TAU, tol),
        };
        (0..=n).map(|i| i as f64 / n as f64).map(|u| (u, self.eval_exact(u))).collect()
    }

    fn is_degenerate(&self) -> bool {
        match *self {
            Seg::Line { a, b } => a.distance(b) < 1e-9,
            Seg::Arc { start, mid, end } => arc_frame(start, mid, end).is_none(),
            Seg::Cubic { c } => c.iter().all(|p| p.distance(c[0]) < 1e-9),
            Seg::Circle { radius, .. } => radius < 1e-9,
        }
    }
}

fn arc_steps(radius: f64, sweep: f64, tol: f64) -> usize {
    let tol = tol.max(1e-6).min(radius.max(1e-6));
    let step = 2.0 * (1.0 - tol / radius.max(1e-9)).clamp(-1.0, 1.0).acos();
    ((sweep.abs() / step.max(1e-3)).ceil() as usize).clamp(8, 512)
}

fn split_cubic(c: &[DVec3; 4], t: f64) -> ([DVec3; 4], [DVec3; 4]) {
    let l = |a: DVec3, b: DVec3| a.lerp(b, t);
    let (p01, p12, p23) = (l(c[0], c[1]), l(c[1], c[2]), l(c[2], c[3]));
    let (p012, p123) = (l(p01, p12), l(p12, p23));
    let m = l(p012, p123);
    ([c[0], p01, p012, m], [m, p123, p23, c[3]])
}

fn sub_cubic(c: &[DVec3; 4], u0: f64, u1: f64) -> [DVec3; 4] {
    let (left, _) = split_cubic(c, u1);
    let t = if u1 > 1e-12 { (u0 / u1).clamp(0.0, 1.0) } else { 0.0 };
    split_cubic(&left, t).1
}

/// The exact segments of any curve, in order.
pub fn segments(curve: &Curve) -> Vec<Seg> {
    let segs = match curve {
        Curve::Line { a, b } => vec![Seg::Line { a: *a, b: *b }],
        Curve::Arc { start, mid, end } => vec![Seg::Arc { start: *start, mid: *mid, end: *end }],
        Curve::Circle { center, normal, radius } => vec![Seg::Circle { center: *center, normal: *normal, radius: *radius }],
        Curve::Polyline { points, closed } => {
            let mut v: Vec<Seg> = points.windows(2).map(|w| Seg::Line { a: w[0], b: w[1] }).collect();
            if *closed && points.len() > 2 {
                v.push(Seg::Line { a: *points.last().unwrap(), b: points[0] });
            }
            v
        }
        Curve::Bezier { nodes, closed } => bezier_segments(nodes, *closed)
            .into_iter()
            .map(|c| if is_straight(&c) { Seg::Line { a: c[0], b: c[3] } } else { Seg::Cubic { c } })
            .collect(),
        Curve::PolyCurve { segs } => segs.clone(),
    };
    segs.into_iter().filter(|s| !s.is_degenerate()).collect()
}

fn same_circle(a: &Seg, b: &Seg) -> Option<(DVec3, DVec3, DVec3)> {
    let (Seg::Arc { start: s1, mid: m1, end: e1 }, Seg::Arc { start: s2, mid: m2, end: e2 }) = (a, b) else {
        return None;
    };
    let (f1, f2) = (arc_frame(*s1, *m1, *e1)?, arc_frame(*s2, *m2, *e2)?);
    let n1 = f1.u.cross(f1.v);
    let n2 = f2.u.cross(f2.v);
    let same = f1.center.distance(f2.center) < JOIN_TOL
        && (f1.radius - f2.radius).abs() < JOIN_TOL
        && n1.dot(n2) > 0.999
        && e1.distance(*s2) < JOIN_TOL
        && f1.sweep + f2.sweep < TAU - 1e-6;
    same.then_some((*s1, *e1, *e2))
}

/// Merge neighbouring arcs that lie on the same circle (left over from trims).
fn merge_arcs(segs: Vec<Seg>) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::with_capacity(segs.len());
    for s in segs {
        if let Some(prev) = out.last() {
            if let Some((start, mid, end)) = same_circle(prev, &s) {
                *out.last_mut().unwrap() = Seg::Arc { start, mid, end };
                continue;
            }
        }
        out.push(s);
    }
    out
}

/// Build the simplest curve type that represents these segments exactly.
pub fn from_segments(segs: Vec<Seg>) -> Option<Curve> {
    let segs = merge_arcs(segs.into_iter().filter(|s| !s.is_degenerate()).collect());
    let first = segs.first()?;
    let last = segs.last().unwrap();
    if segs.len() == 1 {
        return Some(match *first {
            Seg::Line { a, b } => Curve::Line { a, b },
            Seg::Arc { start, mid, end } => Curve::Arc { start, mid, end },
            Seg::Circle { center, normal, radius } => Curve::Circle { center, normal, radius },
            Seg::Cubic { c } => Curve::Bezier {
                nodes: vec![
                    BezierNode { p: c[0], h_in: c[0], h_out: c[1] },
                    BezierNode { p: c[3], h_in: c[2], h_out: c[3] },
                ],
                closed: false,
            },
        });
    }
    let closed = first.start().distance(last.end()) < JOIN_TOL;
    if segs.iter().all(|s| matches!(s, Seg::Line { .. })) {
        let mut points: Vec<DVec3> = segs.iter().map(|s| s.start()).collect();
        if !closed {
            points.push(last.end());
        }
        return Some(Curve::Polyline { points, closed });
    }
    if segs.iter().all(|s| matches!(s, Seg::Line { .. } | Seg::Cubic { .. })) {
        let out_handle = |s: &Seg| match *s {
            Seg::Cubic { c } => c[1],
            _ => s.start(),
        };
        let in_handle = |s: &Seg| match *s {
            Seg::Cubic { c } => c[2],
            _ => s.end(),
        };
        let n = segs.len();
        let mut nodes: Vec<BezierNode> = (0..n)
            .map(|i| {
                let p = segs[i].start();
                let h_in = if i > 0 {
                    in_handle(&segs[i - 1])
                } else if closed {
                    in_handle(&segs[n - 1])
                } else {
                    p
                };
                BezierNode { p, h_in, h_out: out_handle(&segs[i]) }
            })
            .collect();
        if !closed {
            nodes.push(BezierNode { p: last.end(), h_in: in_handle(last), h_out: last.end() });
        }
        return Some(Curve::Bezier { nodes, closed });
    }
    Some(Curve::PolyCurve { segs })
}

pub fn is_closed(segs: &[Seg]) -> bool {
    match segs {
        [Seg::Circle { .. }] => true,
        [] => false,
        [first, .., last] => first.start().distance(last.end()) < JOIN_TOL,
        [one] => one.start().distance(one.end()) < JOIN_TOL,
    }
}

/// Global parameter: segment index plus local u, so t runs 0..segs.len().
fn eval_global(segs: &[Seg], t: f64) -> DVec3 {
    let i = (t.floor() as usize).min(segs.len() - 1);
    segs[i].eval_exact(t - i as f64)
}

/// Parameter of the point on the curve closest to `p`.
pub fn closest_param(segs: &[Seg], p: DVec3) -> f64 {
    let mut best = (f64::MAX, 0.0);
    for (i, s) in segs.iter().enumerate() {
        let pts = s.sample(0.002);
        for w in pts.windows(2) {
            let (u0, a) = w[0];
            let (u1, b) = w[1];
            let ab = b - a;
            let k = ((p - a).dot(ab) / ab.length_squared().max(1e-18)).clamp(0.0, 1.0);
            let d = p.distance(a + ab * k);
            if d < best.0 {
                best = (d, i as f64 + u0 + (u1 - u0) * k);
            }
        }
    }
    best.1
}

/// Pieces of the curve between global parameters t0 < t1.
fn extract(segs: &[Seg], t0: f64, t1: f64) -> Vec<Seg> {
    let mut out = Vec::new();
    let first = t0.floor().max(0.0) as usize;
    let last = (t1.ceil() as usize).min(segs.len());
    for (i, s) in segs.iter().enumerate().take(last).skip(first) {
        let u0 = (t0 - i as f64).max(0.0);
        let u1 = (t1 - i as f64).min(1.0);
        if u1 - u0 > 1e-9 {
            out.push(if u0 <= 0.0 && u1 >= 1.0 { *s } else { s.sub(u0, u1) });
        }
    }
    out
}

/// Closest points between segments p0p1 and q0q1: (s, t, distance).
fn seg_seg(p0: DVec3, p1: DVec3, q0: DVec3, q1: DVec3) -> (f64, f64, f64) {
    let (d1, d2, r) = (p1 - p0, q1 - q0, p0 - q0);
    let (a, e, f) = (d1.dot(d1), d2.dot(d2), d2.dot(r));
    let (mut s, mut t);
    if a < 1e-18 && e < 1e-18 {
        return (0.0, 0.0, p0.distance(q0));
    }
    if a < 1e-18 {
        s = 0.0;
        t = (f / e).clamp(0.0, 1.0);
    } else {
        let c = d1.dot(r);
        if e < 1e-18 {
            t = 0.0;
            s = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            s = if denom > 1e-18 { ((b * f - c * e) / denom).clamp(0.0, 1.0) } else { 0.0 };
            t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }
        }
    }
    (s, t, (p0 + d1 * s).distance(q0 + d2 * t))
}

/// Gauss-Newton on |A(u) - B(v)|, both clamped to [0, 1].
fn refine(a: &Seg, b: &Seg, mut u: f64, mut v: f64) -> (f64, f64, f64) {
    let h = 1e-7;
    for _ in 0..20 {
        let r = a.eval(u) - b.eval(v);
        if r.length() < 1e-12 {
            break;
        }
        let ja = (a.eval(u + h) - a.eval(u - h)) / (2.0 * h);
        let jb = -(b.eval(v + h) - b.eval(v - h)) / (2.0 * h);
        let (m11, m12, m22) = (ja.dot(ja), ja.dot(jb), jb.dot(jb));
        let (g1, g2) = (ja.dot(r), jb.dot(r));
        let det = m11 * m22 - m12 * m12;
        if det.abs() < 1e-24 {
            break;
        }
        let du = (-g1 * m22 + g2 * m12) / det;
        let dv = (-g2 * m11 + g1 * m12) / det;
        u = (u + du).clamp(0.0, 1.0);
        v = (v + dv).clamp(0.0, 1.0);
        if du.abs() < 1e-14 && dv.abs() < 1e-14 {
            break;
        }
    }
    (u, v, a.eval(u).distance(b.eval(v)))
}

fn bbox(pts: &[(f64, DVec3)]) -> (DVec3, DVec3) {
    pts.iter().fold((DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)), |(lo, hi), (_, p)| (lo.min(*p), hi.max(*p)))
}

/// Points where any two of these curves cross or touch (each pair once,
/// close duplicates merged). For the Int snap.
pub fn crossing_points(curves: &[Curve]) -> Vec<DVec3> {
    let segs: Vec<Vec<Seg>> = curves.iter().map(segments).collect();
    let mut out: Vec<DVec3> = Vec::new();
    for i in 0..segs.len() {
        for j in i + 1..segs.len() {
            if segs[i].is_empty() || segs[j].is_empty() {
                continue;
            }
            for t in intersections(&segs[i], &segs[j]) {
                let p = eval_global(&segs[i], t);
                if !out.iter().any(|q| q.distance(p) < 1e-6) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// Global parameters on `a` where it meets `b`.
pub fn intersections(a: &[Seg], b: &[Seg]) -> Vec<f64> {
    const NEAR: f64 = 0.05;
    let mut out = Vec::new();
    let bs: Vec<Vec<(f64, DVec3)>> = b.iter().map(|s| s.sample(0.005)).collect();
    for (i, sa) in a.iter().enumerate() {
        let pa = sa.sample(0.005);
        let (alo, ahi) = bbox(&pa);
        for (j, sb) in b.iter().enumerate() {
            let pb = &bs[j];
            let (blo, bhi) = bbox(pb);
            if (alo - DVec3::splat(NEAR)).cmpgt(bhi).any() || (blo - DVec3::splat(NEAR)).cmpgt(ahi).any() {
                continue;
            }
            for wa in pa.windows(2) {
                for wb in pb.windows(2) {
                    let (s, t, d) = seg_seg(wa[0].1, wa[1].1, wb[0].1, wb[1].1);
                    if d > NEAR {
                        continue;
                    }
                    let u = wa[0].0 + (wa[1].0 - wa[0].0) * s;
                    let v = wb[0].0 + (wb[1].0 - wb[0].0) * t;
                    let (u, _, dist) = refine(sa, sb, u, v);
                    if dist < HIT_TOL {
                        out.push(i as f64 + u);
                    }
                }
            }
        }
    }
    out.sort_by(f64::total_cmp);
    out.dedup_by(|x, y| (*x - *y).abs() < 1e-7);
    out
}

/// What a trim at a point would keep and remove.
pub struct TrimSplit {
    pub keep: Vec<Vec<Seg>>,
    pub removed: Vec<Seg>,
}

/// Split `curve` at its crossings with `cutters`; the piece nearest `near`
/// is removed. No crossings removes the whole curve.
pub fn trim_split(curve: &Curve, cutters: &[Curve], near: DVec3) -> Result<TrimSplit, String> {
    let segs = segments(curve);
    if segs.is_empty() {
        return Err("Curve is empty".into());
    }
    let n = segs.len() as f64;
    let mut ts: Vec<f64> = cutters.iter().flat_map(|c| intersections(&segs, &segments(c))).collect();
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|x, y| (*x - *y).abs() < 1e-7);
    let tc = closest_param(&segs, near);

    if !is_closed(&segs) {
        ts.retain(|t| *t > 1e-7 && *t < n - 1e-7);
        let a = ts.iter().copied().filter(|t| *t < tc).last().unwrap_or(0.0);
        let b = ts.iter().copied().find(|t| *t > tc).unwrap_or(n);
        let mut keep = Vec::new();
        if a > 1e-7 {
            keep.push(extract(&segs, 0.0, a));
        }
        if b < n - 1e-7 {
            keep.push(extract(&segs, b, n));
        }
        return Ok(TrimSplit { keep, removed: extract(&segs, a, b) });
    }

    // Closed: treat the parameter range as a loop.
    match ts.len() {
        0 => return Ok(TrimSplit { keep: vec![], removed: segs }),
        1 => return Err("A closed curve needs two crossings to trim".into()),
        _ => {}
    }
    let a = ts.iter().copied().filter(|t| *t < tc).last().unwrap_or(*ts.last().unwrap());
    let b = ts.iter().copied().find(|t| *t > tc).unwrap_or(ts[0]);
    let span = |from: f64, to: f64| -> Vec<Seg> {
        if from < to {
            extract(&segs, from, to)
        } else {
            let mut v = extract(&segs, from, n);
            v.extend(extract(&segs, 0.0, to));
            v
        }
    };
    let removed = span(a, b);
    let keep = vec![span(b, a)];
    Ok(TrimSplit { keep, removed })
}

pub fn trim(curve: &Curve, cutters: &[Curve], near: DVec3) -> Result<Vec<Curve>, String> {
    let split = trim_split(curve, cutters, near)?;
    Ok(split.keep.into_iter().filter_map(from_segments).collect())
}

/// Chain curves whose ends touch. Returns one curve per chain.
pub fn join(curves: &[Curve]) -> Vec<Curve> {
    let mut chains: Vec<Vec<Seg>> = curves.iter().map(segments).filter(|s| !s.is_empty()).collect();
    let mut merged = true;
    while merged {
        merged = false;
        'outer: for i in 0..chains.len() {
            if is_closed(&chains[i]) {
                continue;
            }
            for j in 0..chains.len() {
                if i == j || is_closed(&chains[j]) {
                    continue;
                }
                let (is, ie) = (chains[i][0].start(), chains[i].last().unwrap().end());
                let (js, je) = (chains[j][0].start(), chains[j].last().unwrap().end());
                let other = || chains[j].clone();
                let rev = |c: Vec<Seg>| c.into_iter().rev().map(|s| s.reversed()).collect::<Vec<_>>();
                let joined: Option<Vec<Seg>> = if ie.distance(js) < JOIN_TOL {
                    Some([chains[i].clone(), other()].concat())
                } else if ie.distance(je) < JOIN_TOL {
                    Some([chains[i].clone(), rev(other())].concat())
                } else if is.distance(je) < JOIN_TOL {
                    Some([other(), chains[i].clone()].concat())
                } else if is.distance(js) < JOIN_TOL {
                    Some([rev(other()), chains[i].clone()].concat())
                } else {
                    None
                };
                if let Some(mut c) = joined {
                    weld(&mut c);
                    let (lo, hi) = (i.min(j), i.max(j));
                    chains.remove(hi);
                    chains[lo] = c;
                    merged = true;
                    break 'outer;
                }
            }
        }
    }
    chains.into_iter().filter_map(from_segments).collect()
}

/// Snap each segment's start onto the previous end so joined chains are exact.
fn weld(segs: &mut [Seg]) {
    for i in 1..segs.len() {
        let p = segs[i - 1].end();
        match &mut segs[i] {
            Seg::Line { a, .. } => *a = p,
            Seg::Arc { start, .. } => *start = p,
            Seg::Cubic { c } => c[0] = p,
            Seg::Circle { .. } => {}
        }
    }
    if let (Some(first), Some(last)) = (segs.first().map(|s| s.start()), segs.last_mut()) {
        if last.end().distance(first) < JOIN_TOL {
            match last {
                Seg::Line { b, .. } => *b = first,
                Seg::Arc { end, .. } => *end = first,
                Seg::Cubic { c } => c[3] = first,
                Seg::Circle { .. } => {}
            }
        }
    }
}

/// One curve per segment, or None if there's nothing to break apart.
pub fn explode(curve: &Curve) -> Option<Vec<Curve>> {
    let segs = segments(curve);
    (segs.len() > 1).then(|| segs.into_iter().filter_map(|s| from_segments(vec![s])).collect())
}

/// An editable point on a curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grip {
    pub pos: DVec3,
    /// Bezier handles carry the anchor they hang off (drawn as a stalk).
    pub anchor: Option<DVec3>,
}

#[derive(Debug, Clone, Copy)]
enum GripRef {
    LineA,
    LineB,
    ArcStart,
    ArcMid,
    ArcEnd,
    CircleCenter,
    CircleRadius,
    PolyPoint(usize),
    BezAnchor(usize),
    BezIn(usize),
    BezOut(usize),
    /// Start of segment i (shared with the end of the previous one).
    Joint(usize),
    /// End of the last segment of an open polycurve.
    LastEnd,
    ArcMidOf(usize),
    CubicHandle(usize, usize),
}

fn grip_refs(curve: &Curve) -> Vec<(GripRef, Grip)> {
    let pt = |r: GripRef, pos: DVec3| (r, Grip { pos, anchor: None });
    match curve {
        Curve::Line { a, b } => vec![pt(GripRef::LineA, *a), pt(GripRef::LineB, *b)],
        Curve::Arc { start, mid, end } => {
            vec![pt(GripRef::ArcStart, *start), pt(GripRef::ArcMid, *mid), pt(GripRef::ArcEnd, *end)]
        }
        Curve::Circle { center, normal, radius } => {
            let (u, _) = basis(*normal);
            vec![pt(GripRef::CircleCenter, *center), pt(GripRef::CircleRadius, *center + u * *radius)]
        }
        Curve::Polyline { points, .. } => points.iter().enumerate().map(|(i, p)| pt(GripRef::PolyPoint(i), *p)).collect(),
        Curve::Bezier { nodes, .. } => {
            let mut v = Vec::new();
            for (i, n) in nodes.iter().enumerate() {
                v.push(pt(GripRef::BezAnchor(i), n.p));
                if n.h_in.distance(n.p) > 1e-9 {
                    v.push((GripRef::BezIn(i), Grip { pos: n.h_in, anchor: Some(n.p) }));
                }
                if n.h_out.distance(n.p) > 1e-9 {
                    v.push((GripRef::BezOut(i), Grip { pos: n.h_out, anchor: Some(n.p) }));
                }
            }
            v
        }
        Curve::PolyCurve { segs } => {
            let mut v = Vec::new();
            for (i, s) in segs.iter().enumerate() {
                v.push(pt(GripRef::Joint(i), s.start()));
                match *s {
                    Seg::Arc { mid, .. } => v.push(pt(GripRef::ArcMidOf(i), mid)),
                    Seg::Cubic { c } => {
                        v.push((GripRef::CubicHandle(i, 1), Grip { pos: c[1], anchor: Some(c[0]) }));
                        v.push((GripRef::CubicHandle(i, 2), Grip { pos: c[2], anchor: Some(c[3]) }));
                    }
                    _ => {}
                }
            }
            if !is_closed(segs) {
                if let Some(last) = segs.last() {
                    v.push(pt(GripRef::LastEnd, last.end()));
                }
            }
            v
        }
    }
}

/// Points of a curve that can be dragged, in a stable order (indexes are
/// what `move_grip` and the `grip` command take).
pub fn grips(curve: &Curve) -> Vec<Grip> {
    grip_refs(curve).into_iter().map(|(_, g)| g).collect()
}

fn set_start(s: &mut Seg, p: DVec3) {
    match s {
        Seg::Line { a, .. } => *a = p,
        Seg::Arc { start, .. } => *start = p,
        Seg::Cubic { c } => {
            let d = p - c[0];
            c[0] = p;
            c[1] += d;
        }
        Seg::Circle { .. } => {}
    }
}

fn set_end(s: &mut Seg, p: DVec3) {
    match s {
        Seg::Line { b, .. } => *b = p,
        Seg::Arc { end, .. } => *end = p,
        Seg::Cubic { c } => {
            let d = p - c[3];
            c[3] = p;
            c[2] += d;
        }
        Seg::Circle { .. } => {}
    }
}

/// Keep a smooth Bezier point smooth: when one handle moves, swing the
/// other to stay opposite (same length as before).
fn mirror_if_smooth(p: DVec3, moved_old: DVec3, moved_new: DVec3, other: DVec3) -> DVec3 {
    let (a, b) = (moved_old - p, other - p);
    if a.length() < 1e-9 || b.length() < 1e-9 {
        return other;
    }
    let smooth = a.normalize().dot(b.normalize()) < -0.999;
    let dir = moved_new - p;
    if smooth && dir.length() > 1e-9 { p - dir.normalize() * b.length() } else { other }
}

/// The curve with grip `index` moved to `to`, or None if that would make it
/// invalid (zero length, collinear arc, ...).
pub fn move_grip(curve: &Curve, index: usize, to: DVec3) -> Option<Curve> {
    let (r, _) = *grip_refs(curve).get(index)?;
    let out = match (curve.clone(), r) {
        (Curve::Line { b, .. }, GripRef::LineA) => Curve::Line { a: to, b },
        (Curve::Line { a, .. }, GripRef::LineB) => Curve::Line { a, b: to },
        (Curve::Arc { mid, end, .. }, GripRef::ArcStart) => Curve::Arc { start: to, mid, end },
        (Curve::Arc { start, end, .. }, GripRef::ArcMid) => Curve::Arc { start, mid: to, end },
        (Curve::Arc { start, mid, .. }, GripRef::ArcEnd) => Curve::Arc { start, mid, end: to },
        (Curve::Circle { normal, radius, .. }, GripRef::CircleCenter) => Curve::Circle { center: to, normal, radius },
        (Curve::Circle { center, normal, .. }, GripRef::CircleRadius) => {
            let d = to - center;
            let radius = (d - normal.normalize() * d.dot(normal.normalize())).length();
            Curve::Circle { center, normal, radius }
        }
        (Curve::Polyline { mut points, closed }, GripRef::PolyPoint(i)) => {
            points[i] = to;
            Curve::Polyline { points, closed }
        }
        (Curve::Bezier { mut nodes, closed }, r @ (GripRef::BezAnchor(_) | GripRef::BezIn(_) | GripRef::BezOut(_))) => {
            match r {
                GripRef::BezAnchor(i) => {
                    let d = to - nodes[i].p;
                    let n = &mut nodes[i];
                    (n.p, n.h_in, n.h_out) = (n.p + d, n.h_in + d, n.h_out + d);
                }
                GripRef::BezIn(i) => {
                    let n = &mut nodes[i];
                    n.h_out = mirror_if_smooth(n.p, n.h_in, to, n.h_out);
                    n.h_in = to;
                }
                GripRef::BezOut(i) => {
                    let n = &mut nodes[i];
                    n.h_in = mirror_if_smooth(n.p, n.h_out, to, n.h_in);
                    n.h_out = to;
                }
                _ => unreachable!(),
            }
            Curve::Bezier { nodes, closed }
        }
        (Curve::PolyCurve { mut segs }, r) => {
            let closed = is_closed(&segs);
            let n = segs.len();
            match r {
                GripRef::Joint(i) => {
                    set_start(&mut segs[i], to);
                    if i > 0 {
                        set_end(&mut segs[i - 1], to);
                    } else if closed {
                        set_end(&mut segs[n - 1], to);
                    }
                }
                GripRef::LastEnd => set_end(&mut segs[n - 1], to),
                GripRef::ArcMidOf(i) => {
                    if let Seg::Arc { mid, .. } = &mut segs[i] {
                        *mid = to;
                    }
                }
                GripRef::CubicHandle(i, k) => {
                    if let Seg::Cubic { c } = &mut segs[i] {
                        c[k] = to;
                    }
                }
                _ => return None,
            }
            Curve::PolyCurve { segs }
        }
        _ => return None,
    };
    let ok = match &out {
        Curve::Line { a, b } => a.distance(*b) > 1e-9,
        Curve::Arc { start, mid, end } => arc_frame(*start, *mid, *end).is_some(),
        Curve::Circle { radius, .. } => *radius > 1e-9,
        Curve::PolyCurve { segs } => segs.iter().all(|s| !s.is_degenerate()),
        _ => true,
    };
    ok.then_some(out)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CornerOp {
    /// Round the corner with an arc of this radius.
    Fillet(f64),
    /// Cut the corner back this far along both sides (45° on a square corner).
    Chamfer(f64),
}

/// The direction of travel at a segment's start and end.
fn start_dir(s: &Seg) -> DVec3 {
    (s.eval(1e-5) - s.start()).normalize_or_zero()
}

fn end_dir(s: &Seg) -> DVec3 {
    (s.end() - s.eval(1.0 - 1e-5)).normalize_or_zero()
}

/// Where segment `k` starts there's a corner: the direction breaks there
/// (not a smooth join, and not doubling straight back).
fn is_corner(segs: &[Seg], k: usize) -> bool {
    let n = segs.len();
    let prev = if k == 0 { n - 1 } else { k - 1 };
    if matches!(segs[prev], Seg::Circle { .. }) || matches!(segs[k], Seg::Circle { .. }) {
        return false;
    }
    let c = end_dir(&segs[prev]).dot(start_dir(&segs[k]));
    c < (0.5f64).to_radians().cos() && c > -1.0 + 1e-6
}

fn corner_indices(segs: &[Seg]) -> Vec<usize> {
    let n = segs.len();
    if n < 2 {
        return Vec::new();
    }
    let range: Vec<usize> = if is_closed(segs) { (0..n).collect() } else { (1..n).collect() };
    range.into_iter().filter(|&k| is_corner(segs, k)).collect()
}

fn nearest_corner(segs: &[Seg], near: DVec3) -> Option<usize> {
    corner_indices(segs).into_iter().min_by(|&x, &y| segs[x].start().distance(near).total_cmp(&segs[y].start().distance(near)))
}

/// Corners a fillet or chamfer can work on: points where the curve's
/// direction breaks, between any mix of lines, arcs and Bezier pieces
/// (including the closing corner of a closed curve).
pub fn corners(curve: &Curve) -> Vec<DVec3> {
    let segs = segments(curve);
    corner_indices(&segs).into_iter().map(|k| segs[k].start()).collect()
}

/// The largest fillet radius (`chamfer` false) or chamfer distance the
/// corner nearest `near` can take before it runs off a side.
pub fn corner_max(curve: &Curve, near: DVec3, chamfer: bool) -> Option<f64> {
    let segs = segments(curve);
    let k = nearest_corner(&segs, near)?;
    let n = segs.len();
    let prev = if k == 0 { n - 1 } else { k - 1 };
    if let (Seg::Line { .. }, Seg::Line { .. }) = (segs[prev], segs[k]) {
        let (side, theta, _) = corner_info(curve, near)?;
        return Some(if chamfer { side } else { side * (theta / 2.0).tan() });
    }
    // Curved sides: the largest size that still works, found by halving.
    let p = segs[k].start();
    let op = |v: f64| if chamfer { CornerOp::Chamfer(v) } else { CornerOp::Fillet(v) };
    let reach = segs[prev].sample(0.01).iter().chain(segs[k].sample(0.01).iter()).map(|(_, q)| q.distance(p)).fold(0.0, f64::max);
    let (mut lo, mut hi) = (0.0, reach * if chamfer { 1.0 } else { 4.0 });
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        if modify_corner(curve, p, op(mid)).is_ok() { lo = mid } else { hi = mid }
    }
    (lo > 1e-6).then_some(lo)
}

/// The corner nearest `near`: a length to size against (the shorter
/// side's), the angle between its sides (radians), and the unit direction
/// into the corner (halfway between the sides).
pub fn corner_info(curve: &Curve, near: DVec3) -> Option<(f64, f64, DVec3)> {
    let segs = segments(curve);
    let k = nearest_corner(&segs, near)?;
    let n = segs.len();
    let prev = if k == 0 { n - 1 } else { k - 1 };
    let p = segs[k].start();
    let side = segs[prev].start().distance(p).min(segs[k].end().distance(p));
    let (u1, u2) = (-end_dir(&segs[prev]), start_dir(&segs[k]));
    let theta = u1.dot(u2).clamp(-1.0, 1.0).acos();
    Some((side, theta, (u1 + u2).try_normalize()?))
}

/// Fillet or chamfer the corner of `curve` nearest `near`. Between two
/// straight sides it's exact; with a curved side (arc or Bezier) the
/// chamfer cuts where a circle of its size around the corner meets each
/// side, and the fillet's center is where both sides offset inward by the
/// radius cross.
pub fn modify_corner(curve: &Curve, near: DVec3, op: CornerOp) -> Result<Curve, String> {
    let mut segs = segments(curve);
    let n = segs.len();
    let k = nearest_corner(&segs, near).ok_or("No corner on that curve (a corner is where its direction breaks)")?;
    let prev = if k == 0 { n - 1 } else { k - 1 };
    let size = match op {
        CornerOp::Fillet(v) | CornerOp::Chamfer(v) => v,
    };
    if size <= 0.0 {
        return Err("Size must be positive".into());
    }
    let (sa, sb) = match (segs[prev], segs[k]) {
        (Seg::Line { a, b: p }, Seg::Line { b, .. }) => {
            let (u1, u2) = ((a - p).normalize(), (b - p).normalize());
            let theta = u1.dot(u2).clamp(-1.0, 1.0).acos();
            if theta < 1e-3 || std::f64::consts::PI - theta < 1e-3 {
                return Err("There's no corner there (the sides are in line)".into());
            }
            let (t, mid) = match op {
                CornerOp::Fillet(r) => {
                    let t = r / (theta / 2.0).tan();
                    let bis = (u1 + u2).normalize();
                    let center = p + bis * (r / (theta / 2.0).sin());
                    (t, Seg::Arc { start: p + u1 * t, mid: center - bis * r, end: p + u2 * t })
                }
                CornerOp::Chamfer(d) => (d, Seg::Line { a: p + u1 * d, b: p + u2 * d }),
            };
            let (la, lb) = (a.distance(p), b.distance(p));
            if t > la + 1e-9 || t > lb + 1e-9 {
                return Err(format!("Too big for that corner: it needs {t:.3} along each side, the sides are {la:.3} and {lb:.3}"));
            }
            segs[prev] = Seg::Line { a, b: p + u1 * t };
            segs[k] = Seg::Line { a: p + u2 * t, b };
            segs.insert(k, mid);
            return from_segments(segs).ok_or_else(|| "Corner change left nothing".into());
        }
        pair => pair,
    };
    let p = sb.start();
    let too_big = || "Too big for that corner (it runs off a side)".to_string();
    let (ua, ub, mid) = match op {
        CornerOp::Chamfer(d) => {
            let ua = at_distance(&sa, p, d, true).ok_or_else(too_big)?;
            let ub = at_distance(&sb, p, d, false).ok_or_else(too_big)?;
            (ua, ub, None)
        }
        CornerOp::Fillet(r) => {
            let (u1, u2) = (-end_dir(&sa), start_dir(&sb));
            let bis = (u1 + u2).try_normalize().ok_or("There's no corner there (the sides double back)")?;
            let half = u1.dot(u2).clamp(-1.0, 1.0).acos() / 2.0;
            let toward = p + bis * r;
            let one = |s: Seg| from_segments(vec![s]).ok_or_else(too_big);
            let oa = crate::offset::offset(&one(sa)?, r, toward).map_err(|_| too_big())?;
            let ob = crate::offset::offset(&one(sb)?, r, toward).map_err(|_| too_big())?;
            let (ga, gb) = (segments(&oa), segments(&ob));
            // The crossing nearest where a straight corner's center would be.
            let guess = p + bis * (r / half.sin().max(1e-6));
            let center = intersections(&ga, &gb)
                .into_iter()
                .map(|t| eval_global(&ga, t))
                .min_by(|x, y| x.distance(guess).total_cmp(&y.distance(guess)))
                .ok_or_else(too_big)?;
            // The offsets are fitted (within 0.01): nudge the center until
            // it's exactly r from both sides.
            let mut center = center;
            for _ in 0..30 {
                let (qa, qb) = (sa.eval(foot(&sa, center)), sb.eval(foot(&sb, center)));
                let (da, db) = (center.distance(qa), center.distance(qb));
                if da < 1e-9 || db < 1e-9 {
                    break;
                }
                let step = (center - qa) / da * (r - da) + (center - qb) / db * (r - db);
                center += step;
                if step.length() < 1e-10 {
                    break;
                }
            }
            let ua = foot(&sa, center);
            let ub = foot(&sb, center);
            (ua, ub, Some((center, r)))
        }
    };
    if ua <= 1e-6 || ub >= 1.0 - 1e-6 {
        return Err(too_big());
    }
    let (a2, b2) = (sa.sub(0.0, ua), sb.sub(ub, 1.0));
    let (pa, pb) = (a2.end(), b2.start());
    let join = match mid {
        None => Seg::Line { a: pa, b: pb },
        Some((c, r)) => {
            let m = ((pa - c) + (pb - c)).try_normalize().ok_or_else(too_big)?;
            Seg::Arc { start: pa, mid: c + m * r, end: pb }
        }
    };
    segs[prev] = a2;
    segs[k] = b2;
    segs.insert(k, join);
    from_segments(segs).ok_or_else(|| "Corner change left nothing".into())
}

/// The parameter on `s` that's `d` (straight line) from `p`, searching in
/// from its end (`from_end`) or its start.
fn at_distance(s: &Seg, p: DVec3, d: f64, from_end: bool) -> Option<f64> {
    const N: usize = 400;
    let u_at = |k: usize| if from_end { 1.0 - k as f64 / N as f64 } else { k as f64 / N as f64 };
    let far = |u: f64| s.eval(u).distance(p) >= d;
    let k = (1..=N).find(|&k| far(u_at(k)))?;
    let (mut inside, mut outside) = (u_at(k - 1), u_at(k));
    for _ in 0..60 {
        let mid = 0.5 * (inside + outside);
        if far(mid) { outside = mid } else { inside = mid }
    }
    Some(0.5 * (inside + outside))
}

/// The parameter of the point on `s` closest to `p`, refined past sampling.
fn foot(s: &Seg, p: DVec3) -> f64 {
    let u = closest_param(std::slice::from_ref(s), p);
    let (mut lo, mut hi) = ((u - 0.02).max(0.0), (u + 0.02).min(1.0));
    for _ in 0..80 {
        let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
        if s.eval(m1).distance(p) < s.eval(m2).distance(p) { hi = m2 } else { lo = m1 }
    }
    0.5 * (lo + hi)
}

pub fn eval_at(curve: &Curve, t: f64) -> DVec3 {
    eval_global(&segments(curve), t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f64, y: f64) -> DVec3 {
        DVec3::new(x, y, 0.0)
    }

    #[test]
    fn corners_of_a_rectangle_and_an_open_polyline() {
        let rect = Curve::Polyline { points: vec![v(0.0, 0.0), v(4.0, 0.0), v(4.0, 3.0), v(0.0, 3.0)], closed: true };
        assert_eq!(corners(&rect).len(), 4);
        // Open: the ends aren't corners; the straight-through point isn't either.
        let pl = Curve::Polyline { points: vec![v(0.0, 0.0), v(2.0, 0.0), v(4.0, 0.0), v(4.0, 3.0)], closed: false };
        assert_eq!(corners(&pl), vec![v(4.0, 0.0)]);
        assert!(corners(&Curve::Circle { center: v(0.0, 0.0), normal: DVec3::Z, radius: 2.0 }).is_empty());
    }

    #[test]
    fn corners_between_lines_and_beziers() {
        // A line into a Bezier hump into a line, joined (a mixed curve).
        let segs = vec![
            Seg::Line { a: v(-10.0, 0.0), b: v(0.0, 0.0) },
            Seg::Cubic { c: [v(0.0, 0.0), v(0.0, 8.0), v(10.0, 8.0), v(10.0, 0.0)] },
            Seg::Line { a: v(10.0, 0.0), b: v(20.0, 0.0) },
        ];
        let c = Curve::PolyCurve { segs: segs.clone() };
        assert_eq!(corners(&c).len(), 2);
        // Chamfer: both cut points 1.5 from the corner.
        let out = modify_corner(&c, v(0.0, 0.0), CornerOp::Chamfer(1.5)).unwrap();
        let s = segments(&out);
        let Seg::Line { a, b } = s[1] else { panic!("{s:?}") };
        assert!((a.distance(v(0.0, 0.0)) - 1.5).abs() < 1e-6 && (b.distance(v(0.0, 0.0)) - 1.5).abs() < 1e-6, "{a} {b}");
        // Fillet: an arc of radius 1 tangent to both sides.
        let out = modify_corner(&c, v(0.0, 0.0), CornerOp::Fillet(1.0)).unwrap();
        let s = segments(&out);
        let Seg::Arc { start, mid, end } = s[1] else { panic!("{s:?}") };
        let f = arc_frame(start, mid, end).unwrap();
        assert!((f.radius - 1.0).abs() < 1e-6, "{}", f.radius);
        // Tangent: the arc's center is square to the line at its start...
        assert!((f.center - start).dot(v(1.0, 0.0)).abs() < 1e-3);
        // ...and to the Bezier's direction where the arc meets it.
        let t = start_dir(&s[2]);
        assert!((f.center - end).normalize().dot(t).abs() < 2e-3, "{}", (f.center - end).normalize().dot(t));
        // Too big says so; the most it takes works.
        assert!(modify_corner(&c, v(0.0, 0.0), CornerOp::Fillet(50.0)).is_err());
        let m = corner_max(&c, v(0.0, 0.0), false).unwrap();
        assert!(m > 1.0 && modify_corner(&c, v(0.0, 0.0), CornerOp::Fillet(m * 0.99)).is_ok());
    }

    #[test]
    fn corner_max_fits_the_shorter_side() {
        // Square corner, sides 4 and 3: the fillet can be r 3, the chamfer 3.
        let rect = Curve::Polyline { points: vec![v(0.0, 0.0), v(4.0, 0.0), v(4.0, 3.0), v(0.0, 3.0)], closed: true };
        let r = corner_max(&rect, v(4.0, 0.0), false).unwrap();
        assert!((r - 3.0).abs() < 1e-9);
        assert!(modify_corner(&rect, v(4.0, 0.0), CornerOp::Fillet(r)).is_ok());
        assert!(modify_corner(&rect, v(4.0, 0.0), CornerOp::Fillet(r + 0.01)).is_err());
        assert!((corner_max(&rect, v(4.0, 0.0), true).unwrap() - 3.0).abs() < 1e-9);
    }

    #[test]
    fn crossing_points_of_a_rectangle_and_a_circle() {
        // A 10x10 square and a circle of radius 5 at its corner: the circle
        // crosses the two sides that meet there.
        let sq = Curve::Polyline { points: vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 10.0), v(0.0, 10.0)], closed: true };
        let c = Curve::Circle { center: v(10.0, 10.0), normal: DVec3::Z, radius: 5.0 };
        let line = Curve::Line { a: v(-5.0, 2.0), b: v(20.0, 2.0) };
        let pts = crossing_points(&[sq, c, line]);
        let has = |p: DVec3| pts.iter().any(|q| q.distance(p) < 1e-6);
        assert!(has(v(10.0, 5.0)) && has(v(5.0, 10.0)), "{pts:?}");
        assert!(has(v(0.0, 2.0)) && has(v(10.0, 2.0)), "{pts:?}");
        assert_eq!(pts.len(), 4, "{pts:?}");
    }

    #[test]
    fn crossing_lines_intersect_once() {
        let a = segments(&Curve::Line { a: v(0.0, 0.0), b: v(10.0, 0.0) });
        let b = segments(&Curve::Line { a: v(4.0, -5.0), b: v(4.0, 5.0) });
        let t = intersections(&a, &b);
        assert_eq!(t.len(), 1);
        assert!((t[0] - 0.4).abs() < 1e-9);
    }

    #[test]
    fn line_through_circle_hits_twice() {
        let c = segments(&Curve::Circle { center: v(0.0, 0.0), normal: DVec3::Z, radius: 5.0 });
        let l = segments(&Curve::Line { a: v(-10.0, 3.0), b: v(10.0, 3.0) });
        let t = intersections(&c, &l);
        assert_eq!(t.len(), 2);
        for ti in t {
            let p = eval_global(&c, ti);
            assert!((p.y - 3.0).abs() < 1e-6 && (p.x.abs() - 4.0).abs() < 1e-6);
        }
    }

    #[test]
    fn trim_middle_of_line_leaves_two() {
        let target = Curve::Line { a: v(0.0, 0.0), b: v(10.0, 0.0) };
        let cutters = [
            Curve::Line { a: v(3.0, -1.0), b: v(3.0, 1.0) },
            Curve::Line { a: v(7.0, -1.0), b: v(7.0, 1.0) },
        ];
        let out = trim(&target, &cutters, v(5.0, 0.2)).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], Curve::Line { a: v(0.0, 0.0), b: v(3.0, 0.0) });
        assert_eq!(out[1], Curve::Line { a: v(7.0, 0.0), b: v(10.0, 0.0) });
    }

    #[test]
    fn trim_end_of_line_leaves_one() {
        let target = Curve::Line { a: v(0.0, 0.0), b: v(10.0, 0.0) };
        let cutters = [Curve::Line { a: v(3.0, -1.0), b: v(3.0, 1.0) }];
        let out = trim(&target, &cutters, v(1.0, 0.0)).unwrap();
        assert_eq!(out, vec![Curve::Line { a: v(3.0, 0.0), b: v(10.0, 0.0) }]);
    }

    #[test]
    fn trim_circle_leaves_one_arc() {
        let target = Curve::Circle { center: v(0.0, 0.0), normal: DVec3::Z, radius: 5.0 };
        let cutters = [Curve::Line { a: v(-10.0, 0.0), b: v(10.0, 0.0) }];
        let out = trim(&target, &cutters, v(0.0, -5.0)).unwrap();
        assert_eq!(out.len(), 1);
        let Curve::Arc { start, mid, end } = out[0] else { panic!("expected an arc, got {:?}", out[0]) };
        assert!(mid.y > 4.99, "kept the top half");
        assert!((start.y.abs() + end.y.abs()) < 1e-6);
    }

    #[test]
    fn trim_closed_rect_opens_it() {
        let rect = Curve::Polyline { points: vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 10.0), v(0.0, 10.0)], closed: true };
        let cutters = [Curve::Line { a: v(5.0, -5.0), b: v(5.0, 15.0) }];
        let out = trim(&rect, &cutters, v(10.0, 5.0)).unwrap();
        assert_eq!(out.len(), 1);
        let Curve::Polyline { points, closed } = &out[0] else { panic!() };
        assert!(!closed);
        assert_eq!(points.first(), Some(&v(5.0, 10.0)));
        assert_eq!(points.last(), Some(&v(5.0, 0.0)));
        assert_eq!(points.len(), 4);
    }

    #[test]
    fn untouched_curve_trims_away() {
        let target = Curve::Line { a: v(0.0, 0.0), b: v(10.0, 0.0) };
        assert!(trim(&target, &[], v(5.0, 0.0)).unwrap().is_empty());
    }

    #[test]
    fn join_lines_and_arc_into_closed_polycurve() {
        let curves = [
            Curve::Line { a: v(0.0, 0.0), b: v(10.0, 0.0) },
            Curve::Arc { start: v(10.0, 0.0), mid: v(15.0, 5.0), end: v(10.0, 10.0) },
            Curve::Line { a: v(0.0, 0.0), b: v(0.0, 10.0) }, // reversed on purpose
            Curve::Line { a: v(10.0, 10.0), b: v(0.0, 10.0) },
        ];
        let out = join(&curves);
        assert_eq!(out.len(), 1);
        assert!(matches!(out[0], Curve::PolyCurve { .. }));
        assert!(out[0].is_closed());
    }

    #[test]
    fn join_lines_makes_polyline_and_skips_far_ones() {
        let curves = [
            Curve::Line { a: v(0.0, 0.0), b: v(10.0, 0.0) },
            Curve::Line { a: v(10.0, 0.0), b: v(10.0, 5.0) },
            Curve::Line { a: v(50.0, 0.0), b: v(60.0, 0.0) },
        ];
        let out = join(&curves);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], Curve::Polyline { points: vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 5.0)], closed: false });
    }

    fn rect() -> Curve {
        Curve::Polyline { points: vec![v(-14.0, 7.0), v(13.0, 7.0), v(13.0, -6.0), v(-14.0, -6.0)], closed: true }
    }

    #[test]
    fn fillet_rect_corner() {
        let out = modify_corner(&rect(), v(13.0, 7.0), CornerOp::Fillet(3.0)).unwrap();
        let Curve::PolyCurve { segs } = &out else { panic!("{out:?}") };
        assert!(out.is_closed());
        assert_eq!(segs.len(), 5);
        let Seg::Arc { start, mid, end } = segs[1] else { panic!("{segs:?}") };
        assert!(start.distance(v(10.0, 7.0)) < 1e-9 && end.distance(v(13.0, 4.0)) < 1e-9);
        let c = v(10.0, 4.0);
        assert!((mid.distance(c) - 3.0).abs() < 1e-9, "mid lies on the radius-3 arc");
    }

    #[test]
    fn chamfer_first_corner_of_closed_rect() {
        let out = modify_corner(&rect(), v(-14.0, 7.0), CornerOp::Chamfer(3.0)).unwrap();
        let Curve::Polyline { points, closed } = &out else { panic!("{out:?}") };
        assert!(closed);
        assert_eq!(points.len(), 5);
        assert!(points.contains(&v(-11.0, 7.0)) && points.contains(&v(-14.0, 4.0)));
        assert!(!points.contains(&v(-14.0, 7.0)));
    }

    #[test]
    fn oversized_fillet_is_refused() {
        assert!(modify_corner(&rect(), v(13.0, 7.0), CornerOp::Fillet(20.0)).is_err());
    }

    #[test]
    fn grips_move_points_and_keep_bezier_smooth() {
        let r = rect();
        assert_eq!(grips(&r).len(), 4);
        let moved = move_grip(&r, 1, v(15.0, 9.0)).unwrap();
        let Curve::Polyline { points, .. } = &moved else { panic!() };
        assert_eq!(points[1], v(15.0, 9.0));

        let b = Curve::Bezier {
            nodes: vec![
                BezierNode { p: v(0.0, 0.0), h_in: v(-2.0, 0.0), h_out: v(2.0, 0.0) },
                BezierNode::corner(v(10.0, 0.0)),
            ],
            closed: false,
        };
        let g = grips(&b);
        assert_eq!(g.len(), 4, "anchor, in, out, anchor");
        assert_eq!(g[2].anchor, Some(v(0.0, 0.0)));
        // Pull the out handle up: the in handle swings to stay opposite.
        let Curve::Bezier { nodes, .. } = move_grip(&b, 2, v(0.0, 3.0)).unwrap() else { panic!() };
        assert!(nodes[0].h_in.distance(v(0.0, -2.0)) < 1e-9);
        // Moving an anchor carries its handles.
        let Curve::Bezier { nodes, .. } = move_grip(&b, 0, v(1.0, 1.0)).unwrap() else { panic!() };
        assert_eq!(nodes[0].h_out, v(3.0, 1.0));
    }

    #[test]
    fn polycurve_joint_moves_both_neighbours() {
        let pc = modify_corner(&rect(), v(13.0, 7.0), CornerOp::Fillet(3.0)).unwrap();
        let g = grips(&pc);
        let first = g[0].pos;
        let moved = move_grip(&pc, 0, first + v(-1.0, 0.0)).unwrap();
        assert!(moved.is_closed(), "closing joint moves the last segment's end too");
        assert!(move_grip(&Curve::Line { a: v(0.0, 0.0), b: v(1.0, 0.0) }, 1, v(0.0, 0.0)).is_none());
    }

    #[test]
    fn circle_radius_grip() {
        let c = Curve::Circle { center: v(0.0, 0.0), normal: DVec3::Z, radius: 5.0 };
        let Curve::Circle { radius, .. } = move_grip(&c, 1, v(0.0, 8.0)).unwrap() else { panic!() };
        assert!((radius - 8.0).abs() < 1e-9);
    }

    #[test]
    fn explode_rect_gives_four_lines() {
        let rect = Curve::Polyline { points: vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 10.0), v(0.0, 10.0)], closed: true };
        let out = explode(&rect).unwrap();
        assert_eq!(out.len(), 4);
        assert!(out.iter().all(|c| matches!(c, Curve::Line { .. })));
        assert!(explode(&Curve::Line { a: v(0.0, 0.0), b: v(1.0, 0.0) }).is_none());
    }

    #[test]
    fn explode_then_join_round_trips_bezier() {
        let b = Curve::Bezier {
            nodes: vec![
                BezierNode { p: v(0.0, 0.0), h_in: v(0.0, 0.0), h_out: v(3.0, 4.0) },
                BezierNode { p: v(10.0, 0.0), h_in: v(7.0, 4.0), h_out: v(13.0, -4.0) },
                BezierNode { p: v(20.0, 0.0), h_in: v(17.0, -4.0), h_out: v(20.0, 0.0) },
            ],
            closed: false,
        };
        let parts = explode(&b).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(join(&parts), vec![b]);
    }
}
