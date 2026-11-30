//! Offset curves: a copy of a flat curve at a set distance, staying that far
//! away all along. Lines stay lines, arcs stay arcs on the same center,
//! circles stay circles, and Bezier pieces are refitted with cubics. At the
//! corners: two lines meeting on the outside are extended until they meet
//! (sharp, like Rhino's default); other outside corners get a round fill;
//! inside corners are trimmed where the pieces cross.

use crate::curves::{Seg, closest_param, eval_at, from_segments, intersections, segments};
use crate::geom::{Curve, arc_frame};
use glam::DVec3;

/// How close a refitted Bezier stays to the true offset (mm).
const FIT_TOL: f64 = 0.01;

/// The plane the offset happens in. A flat curve has its own; a single line
/// takes the plane through it and the side point.
pub fn offset_normal(curve: &Curve, toward: DVec3) -> DVec3 {
    if let Some(n) = curve.plane_normal() {
        return n;
    }
    let (a, b) = match curve {
        Curve::Line { a, b } => (*a, *b),
        c => {
            let s = c.sample(0.01);
            (s[0], *s.last().unwrap_or(&s[0]))
        }
    };
    (b - a).cross(toward - a).try_normalize().unwrap_or(DVec3::Z)
}

/// How far `p` is from the curve.
pub fn distance_to(curve: &Curve, p: DVec3) -> f64 {
    let segs = segments(curve);
    if segs.is_empty() {
        return 0.0;
    }
    eval_at(curve, closest_param(&segs, p)).distance(p)
}

/// The curve offset by `distance` toward the side `toward` is on.
pub fn offset(curve: &Curve, distance: f64, toward: DVec3) -> Result<Curve, String> {
    if distance <= 0.0 {
        return Err("The offset distance must be more than 0".into());
    }
    let segs = segments(curve);
    if segs.is_empty() {
        return Err("The curve is empty".into());
    }
    let n = offset_normal(curve, toward);
    // Left of the direction of travel is +; pick the sign from the side point.
    let t = closest_param(&segs, toward);
    let i = (t.floor() as usize).min(segs.len() - 1);
    let u = t - i as f64;
    let on = segs[i].eval(u.clamp(0.0, 1.0));
    let left = n.cross(tangent(&segs[i], u));
    let side = if (toward - on).dot(left) >= 0.0 { 1.0 } else { -1.0 };
    offset_signed(&segs, n, distance * side)
}

/// The unit direction of travel at `u`.
fn tangent(s: &Seg, u: f64) -> DVec3 {
    let h = 1e-4;
    let (a, b) = if matches!(s, Seg::Circle { .. }) { (u - h, u + h) } else { ((u - h).max(0.0), (u + h).min(1.0)) };
    (s.eval(b) - s.eval(a)).normalize_or_zero()
}

/// The point `d` to the left of `s` at `u`.
fn off(s: &Seg, u: f64, n: DVec3, d: f64) -> DVec3 {
    s.eval(u) + n.cross(tangent(s, u)).normalize_or_zero() * d
}

/// One segment, offset. Empty when an arc shrinks to nothing.
fn offset_seg(s: &Seg, n: DVec3, d: f64) -> Result<Vec<Seg>, String> {
    Ok(match *s {
        Seg::Line { a, b } => {
            let shift = n.cross(b - a).normalize_or_zero() * d;
            vec![Seg::Line { a: a + shift, b: b + shift }]
        }
        Seg::Arc { start, mid, end } => {
            let Some(f) = arc_frame(start, mid, end) else {
                return offset_seg(&Seg::Line { a: start, b: end }, n, d);
            };
            // Going left either grows or shrinks the radius, everywhere alike.
            let radial = (start - f.center).normalize();
            let grow = n.cross(tangent(s, 0.0)).dot(radial).signum();
            let r = f.radius + grow * d;
            if r <= 1e-9 {
                return Ok(vec![]);
            }
            let at = |p: DVec3| f.center + (p - f.center).normalize() * r;
            vec![Seg::Arc { start: at(start), mid: at(mid), end: at(end) }]
        }
        Seg::Circle { center, normal, radius } => {
            let p = s.eval(0.0);
            let grow = n.cross(tangent(s, 0.0)).dot((p - center).normalize()).signum();
            let r = radius + grow * d;
            if r <= 1e-9 {
                return Err(format!("A circle of radius {} can't go {} inward", trim(radius), trim(d.abs())));
            }
            vec![Seg::Circle { center, normal, radius: r }]
        }
        Seg::Cubic { .. } => {
            let mut out = Vec::new();
            fit_cubic(s, n, d, 0, &mut out);
            out
        }
    })
}

fn trim(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A cubic that follows the offset of cubic `s`: same end directions, handle
/// lengths fitted to the true offset; split in half until it's within
/// `FIT_TOL`.
fn fit_cubic(s: &Seg, n: DVec3, d: f64, depth: u32, out: &mut Vec<Seg>) {
    let (p0, p3) = (off(s, 0.0, n, d), off(s, 1.0, n, d));
    let (t0, t3) = (tangent(s, 0.0), tangent(s, 1.0));
    let b = |u: f64| {
        let w = 1.0 - u;
        [w * w * w, 3.0 * w * w * u, 3.0 * w * u * u, u * u * u]
    };
    // Least squares for the handle lengths (alpha along t0, beta back along t3).
    let (mut a11, mut a12, mut a22, mut r1, mut r2) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for k in 1..12 {
        let u = k as f64 / 12.0;
        let w = b(u);
        let base = p0 * (w[0] + w[1]) + p3 * (w[2] + w[3]);
        let r = off(s, u, n, d) - base;
        let (x, y) = (t0 * w[1], -t3 * w[2]);
        a11 += x.dot(x);
        a12 += x.dot(y);
        a22 += y.dot(y);
        r1 += x.dot(r);
        r2 += y.dot(r);
    }
    let det = a11 * a22 - a12 * a12;
    let chord = p0.distance(p3) / 3.0;
    let (alpha, beta) = if det.abs() > 1e-12 { ((r1 * a22 - r2 * a12) / det, (a11 * r2 - a12 * r1) / det) } else { (chord, chord) };
    let c = [p0, p0 + t0 * alpha, p3 - t3 * beta, p3];
    let fitted = Seg::Cubic { c };
    // How far the true offset strays from the fitted curve.
    let pts: Vec<DVec3> = (0..=64).map(|k| fitted.eval(k as f64 / 64.0)).collect();
    let err = (0..16)
        .map(|k| {
            let q = off(s, (k as f64 + 0.5) / 16.0, n, d);
            pts.windows(2).map(|w| point_seg(q, w[0], w[1])).fold(f64::MAX, f64::min)
        })
        .fold(0.0, f64::max);
    if err > FIT_TOL && depth < 10 {
        fit_cubic(&s.sub(0.0, 0.5), n, d, depth + 1, out);
        fit_cubic(&s.sub(0.5, 1.0), n, d, depth + 1, out);
    } else {
        out.push(fitted);
    }
}

/// The stretches of cubic `c` (as parameter ranges) whose offset by `d`
/// runs the same way as the curve: where it bends toward the offset side
/// tighter than `d` (curvature × d > 1), the offset runs backwards.
fn unfolded(c: &[DVec3; 4], n: DVec3, d: f64) -> Vec<(f64, f64)> {
    let g = |u: f64| {
        let w = 1.0 - u;
        let d1 = 3.0 * (w * w * (c[1] - c[0]) + 2.0 * w * u * (c[2] - c[1]) + u * u * (c[3] - c[2]));
        let d2 = 6.0 * (w * (c[2] - 2.0 * c[1] + c[0]) + u * (c[3] - 2.0 * c[2] + c[1]));
        let len = d1.length();
        if len < 1e-12 {
            return 1.0;
        }
        1.0 - d * d1.cross(d2).dot(n) / (len * len * len)
    };
    const N: usize = 400;
    let mut out = Vec::new();
    let mut start = (g(0.0) > 0.0).then_some(0.0);
    let mut prev = (0.0, g(0.0));
    for k in 1..=N {
        let u = k as f64 / N as f64;
        let gu = g(u);
        if (gu > 0.0) != (prev.1 > 0.0) {
            // Narrow down where it changes.
            let (mut lo, mut hi) = (prev.0, u);
            for _ in 0..50 {
                let mid = 0.5 * (lo + hi);
                if (g(mid) > 0.0) == (prev.1 > 0.0) { lo = mid } else { hi = mid }
            }
            let x = 0.5 * (lo + hi);
            match start.take() {
                Some(s0) => out.push((s0, x)),
                None => start = Some(x),
            }
        }
        prev = (u, gu);
    }
    if let Some(s0) = start {
        out.push((s0, 1.0));
    }
    out.retain(|(a, b)| b - a > 1e-6);
    out
}

fn point_seg(p: DVec3, a: DVec3, b: DVec3) -> f64 {
    let ab = b - a;
    let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

/// An original segment's offset, with what the corners need to know.
struct Piece {
    segs: Vec<Seg>,
    /// The original's end point and its directions at both ends.
    corner: DVec3,
    t_in: DVec3,
    t_out: DVec3,
}

fn offset_signed(segs: &[Seg], n: DVec3, d: f64) -> Result<Curve, String> {
    if let [one @ Seg::Circle { .. }] = segs {
        return from_segments(offset_seg(one, n, d)?).ok_or_else(|| "Nothing left".to_string());
    }
    let closed = crate::curves::is_closed(segs);
    let mut pieces: Vec<Piece> = Vec::new();
    for s in segs {
        // A cubic bending tighter than the distance folds its offset back on
        // itself there: offset only the stretches that don't, as separate
        // pieces (the corner joins then trim them where they cross).
        if let Seg::Cubic { c } = *s {
            for (u0, u1) in unfolded(&c, n, d) {
                let part = s.sub(u0, u1);
                let mut o = Vec::new();
                fit_cubic(&part, n, d, 0, &mut o);
                pieces.push(Piece { segs: o, corner: part.end(), t_in: tangent(&part, 0.0), t_out: tangent(&part, 1.0) });
            }
            continue;
        }
        let o = offset_seg(s, n, d)?;
        if o.is_empty() {
            continue;
        }
        pieces.push(Piece { segs: o, corner: s.end(), t_in: tangent(s, 0.0), t_out: tangent(s, 1.0) });
    }
    if pieces.is_empty() {
        return Err("Nothing is left at that distance".into());
    }
    let count = pieces.len();
    let joins = if closed && count > 1 { count } else { count - 1 };
    for k in 0..joins {
        let j = (k + 1) % count;
        let (a, b) = if j == 0 {
            let (first, rest) = pieces.split_at_mut(1);
            (&mut rest[rest.len() - 1], &mut first[0])
        } else {
            let (left, right) = pieces.split_at_mut(j);
            (&mut left[k], &mut right[0])
        };
        join(a, b, n, d);
    }
    let mut all: Vec<Seg> = pieces.into_iter().flat_map(|p| p.segs).collect();
    if !closed {
        all = keep_clear(all, segs, d.abs());
    }
    from_segments(all).ok_or_else(|| "Nothing is left at that distance".into())
}

/// An open curve's offset with anything that came closer than `dist` to the
/// original cut away (left over where a tight bend near an end folded it),
/// keeping the longest stretch that's left.
fn keep_clear(segs: Vec<Seg>, orig: &[Seg], dist: f64) -> Vec<Seg> {
    let tol = 3.0 * FIT_TOL;
    let near = |p: DVec3| {
        let t = closest_param(orig, p);
        eval_global(orig, t).distance(p) < dist - tol
    };
    const K: usize = 48;
    let mut runs: Vec<Vec<Seg>> = Vec::new();
    let mut cur: Vec<Seg> = Vec::new();
    for s in &segs {
        let bad: Vec<bool> = (0..=K).map(|k| near(s.eval(k as f64 / K as f64))).collect();
        if bad.iter().all(|b| !b) {
            cur.push(*s);
            continue;
        }
        // Walk the samples, cutting where it goes from clear to too close.
        let mut from: Option<f64> = (!bad[0]).then_some(0.0);
        for k in 1..=K {
            if bad[k] == bad[k - 1] {
                continue;
            }
            let (mut lo, mut hi) = ((k - 1) as f64 / K as f64, k as f64 / K as f64);
            for _ in 0..40 {
                let mid = 0.5 * (lo + hi);
                if near(s.eval(mid)) == bad[k - 1] { lo = mid } else { hi = mid }
            }
            let x = 0.5 * (lo + hi);
            match from.take() {
                Some(u0) => {
                    cur.push(s.sub(u0, x));
                    runs.push(std::mem::take(&mut cur));
                }
                None => from = Some(x),
            }
        }
        match from {
            Some(u0) => cur.push(s.sub(u0, 1.0)),
            None => {
                if !cur.is_empty() {
                    runs.push(std::mem::take(&mut cur));
                }
            }
        }
    }
    if !cur.is_empty() {
        runs.push(cur);
    }
    let length = |r: &Vec<Seg>| r.iter().map(|s| s.start().distance(s.eval(0.5)) + s.eval(0.5).distance(s.end())).sum::<f64>();
    runs.into_iter().max_by(|a, b| length(a).total_cmp(&length(b))).unwrap_or(segs)
}

/// Close the gap, or cut the overlap, where piece `a` meets piece `b`.
fn join(a: &mut Piece, b: &mut Piece, n: DVec3, d: f64) {
    let ae = a.segs.last().unwrap().end();
    let bs = b.segs[0].start();
    if ae.distance(bs) < 1e-6 {
        b.segs[0] = with_start(&b.segs[0], ae);
        return;
    }
    let turn = a.t_out.cross(b.t_in).dot(n);
    let both_lines = matches!(a.segs.last(), Some(Seg::Line { .. })) && matches!(b.segs.first(), Some(Seg::Line { .. }));
    let inside = turn * d > 0.0;
    if inside {
        // Where the two offsets cross, nearest the corner.
        if let Some(&t) = intersections(&a.segs, &b.segs).last() {
            let x = eval_global(&a.segs, t);
            let v = closest_param(&b.segs, x);
            cut_end(&mut a.segs, t);
            cut_start(&mut b.segs, v);
            let x = a.segs.last().unwrap().end();
            b.segs[0] = with_start(&b.segs[0], x);
            return;
        }
        if both_lines {
            if let Some(x) = line_meet(ae, a.t_out, bs, b.t_in) {
                set_end(a.segs.last_mut().unwrap(), x);
                b.segs[0] = with_start(&b.segs[0], x);
                return;
            }
        }
        // They never cross (the offset is wider than the pieces): bridge it.
        a.segs.push(Seg::Line { a: ae, b: bs });
        return;
    }
    if both_lines {
        if let Some(x) = line_meet(ae, a.t_out, bs, b.t_in) {
            set_end(a.segs.last_mut().unwrap(), x);
            b.segs[0] = with_start(&b.segs[0], x);
            return;
        }
    }
    // Round fill around the original corner.
    let p = a.corner;
    let bis = ((ae - p) + (bs - p)).try_normalize().unwrap_or(a.t_out);
    a.segs.push(Seg::Arc { start: ae, mid: p + bis * d.abs(), end: bs });
}

fn eval_global(segs: &[Seg], t: f64) -> DVec3 {
    let i = (t.floor() as usize).min(segs.len() - 1);
    segs[i].eval((t - i as f64).clamp(0.0, 1.0))
}

/// Where the lines through `a` along `ta` and through `b` along `tb` meet
/// (they share a plane).
fn line_meet(a: DVec3, ta: DVec3, b: DVec3, tb: DVec3) -> Option<DVec3> {
    let w = a - b;
    let (aa, ab, bb) = (ta.dot(ta), ta.dot(tb), tb.dot(tb));
    let den = aa * bb - ab * ab;
    if den.abs() < 1e-12 {
        return None;
    }
    let s = (ab * tb.dot(w) - bb * ta.dot(w)) / den;
    Some(a + ta * s)
}

fn cut_end(segs: &mut Vec<Seg>, t: f64) {
    let i = (t.floor() as usize).min(segs.len() - 1);
    let u = t - i as f64;
    segs.truncate(i + 1);
    segs[i] = segs[i].sub(0.0, u);
}

fn cut_start(segs: &mut Vec<Seg>, t: f64) {
    let i = (t.floor() as usize).min(segs.len() - 1);
    let u = t - i as f64;
    segs.drain(..i);
    segs[0] = segs[0].sub(u, 1.0);
}

fn with_start(s: &Seg, p: DVec3) -> Seg {
    match *s {
        Seg::Line { b, .. } => Seg::Line { a: p, b },
        Seg::Arc { mid, end, .. } => Seg::Arc { start: p, mid, end },
        Seg::Cubic { c } => Seg::Cubic { c: [p, c[1] + (p - c[0]), c[2], c[3]] },
        Seg::Circle { .. } => *s,
    }
}

fn set_end(s: &mut Seg, p: DVec3) {
    *s = match *s {
        Seg::Line { a, .. } => Seg::Line { a, b: p },
        Seg::Arc { start, mid, .. } => Seg::Arc { start, mid, end: p },
        Seg::Cubic { c } => Seg::Cubic { c: [c[0], c[1], c[2] + (p - c[3]), p] },
        Seg::Circle { .. } => *s,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::BezierNode;

    fn v(x: f64, y: f64) -> DVec3 {
        DVec3::new(x, y, 0.0)
    }

    fn square(s: f64) -> Curve {
        Curve::Polyline { points: vec![v(0.0, 0.0), v(s, 0.0), v(s, s), v(0.0, s)], closed: true }
    }

    #[test]
    fn square_grows_and_shrinks_with_sharp_corners() {
        let Curve::Polyline { points, closed } = offset(&square(10.0), 2.0, v(20.0, 5.0)).unwrap() else { panic!() };
        assert!(closed && points.len() == 4);
        for p in [v(-2.0, -2.0), v(12.0, -2.0), v(12.0, 12.0), v(-2.0, 12.0)] {
            assert!(points.iter().any(|q| q.distance(p) < 1e-9), "{points:?}");
        }
        let Curve::Polyline { points, .. } = offset(&square(10.0), 2.0, v(5.0, 5.0)).unwrap() else { panic!() };
        for p in [v(2.0, 2.0), v(8.0, 2.0), v(8.0, 8.0), v(2.0, 8.0)] {
            assert!(points.iter().any(|q| q.distance(p) < 1e-6), "{points:?}");
        }
    }

    #[test]
    fn circles_and_arcs_keep_their_center() {
        let c = Curve::Circle { center: DVec3::ZERO, normal: DVec3::Z, radius: 5.0 };
        assert!(matches!(offset(&c, 1.0, v(10.0, 0.0)).unwrap(), Curve::Circle { radius, .. } if (radius - 6.0).abs() < 1e-9));
        assert!(matches!(offset(&c, 1.0, v(1.0, 0.0)).unwrap(), Curve::Circle { radius, .. } if (radius - 4.0).abs() < 1e-9));
        assert!(offset(&c, 6.0, v(1.0, 0.0)).is_err());
        let arc = Curve::Arc { start: v(5.0, 0.0), mid: v(0.0, 5.0), end: v(-5.0, 0.0) };
        let Curve::Arc { start, end, .. } = offset(&arc, 2.0, v(0.0, 9.0)).unwrap() else { panic!() };
        assert!(start.distance(v(7.0, 0.0)) < 1e-9 && end.distance(v(-7.0, 0.0)) < 1e-9);
    }

    #[test]
    fn a_line_moves_sideways() {
        let l = Curve::Line { a: v(0.0, 0.0), b: v(10.0, 0.0) };
        let Curve::Line { a, b } = offset(&l, 3.0, v(4.0, -1.0)).unwrap() else { panic!() };
        assert!(a.distance(v(0.0, -3.0)) < 1e-9 && b.distance(v(10.0, -3.0)) < 1e-9);
    }

    #[test]
    fn beziers_stay_the_distance_away() {
        // An S-curve like the holder's swoop.
        let c = Curve::Bezier {
            nodes: vec![
                BezierNode { p: v(0.0, 0.0), h_in: v(0.0, 0.0), h_out: v(30.0, 0.0) },
                BezierNode { p: v(60.0, 40.0), h_in: v(30.0, 40.0), h_out: v(60.0, 40.0) },
            ],
            closed: false,
        };
        let o = offset(&c, 5.0, v(40.0, 0.0)).unwrap();
        assert!(matches!(o, Curve::Bezier { .. }), "{o:?}");
        for q in o.sample(0.001) {
            let dist = distance_to(&c, q);
            assert!((dist - 5.0).abs() < 0.012, "{dist}");
        }
    }

    #[test]
    fn a_tight_hook_doesnt_fold_back() {
        // Down and then a hook that bends tighter than the offset.
        let c = Curve::Bezier {
            nodes: vec![
                BezierNode { p: v(0.0, 0.0), h_in: v(0.0, 0.0), h_out: v(10.0, 0.0) },
                BezierNode { p: v(20.0, -30.0), h_in: v(18.0, -20.0), h_out: v(22.0, -40.0) },
                BezierNode { p: v(30.0, -30.0), h_in: v(28.0, -36.0), h_out: v(30.0, -30.0) },
            ],
            closed: false,
        };
        let o = offset(&c, 6.0, v(25.0, -10.0)).unwrap();
        for q in o.sample(0.001) {
            assert!(distance_to(&c, q) > 5.96, "{q:?} is {}", distance_to(&c, q));
        }
    }

    #[test]
    fn an_l_shape_both_ways() {
        let l = Curve::Polyline { points: vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 4.0), v(4.0, 4.0), v(4.0, 10.0), v(0.0, 10.0)], closed: true };
        for toward in [v(2.0, 2.0), v(-5.0, -5.0)] {
            let Curve::Polyline { points, .. } = offset(&l, 1.0, toward).unwrap() else { panic!() };
            assert_eq!(points.len(), 6);
            for q in &points {
                assert!((distance_to(&l, *q) - 1.0).abs() < 1e-6 || (distance_to(&l, *q) - 2f64.sqrt()).abs() < 1e-6, "{q:?}");
            }
        }
        // Filleted rectangle inward past its fillets: the corners go sharp.
        let rr = crate::curves::modify_corner(&square(10.0), v(0.0, 0.0), crate::curves::CornerOp::Fillet(1.0)).unwrap();
        let o = offset(&rr, 2.0, v(5.0, 5.0)).unwrap();
        assert!(o.is_closed());
        for q in o.sample(0.001) {
            assert!(distance_to(&rr, q) > 1.99, "{q:?}");
        }
    }

    #[test]
    fn rounded_corner_on_a_line_and_arc() {
        // A slot shape: line, half circle, line, half circle; inward stays round.
        let segs = vec![
            Seg::Line { a: v(0.0, 0.0), b: v(10.0, 0.0) },
            Seg::Arc { start: v(10.0, 0.0), mid: v(13.0, 3.0), end: v(10.0, 6.0) },
            Seg::Line { a: v(10.0, 6.0), b: v(0.0, 6.0) },
            Seg::Arc { start: v(0.0, 6.0), mid: v(-3.0, 3.0), end: v(0.0, 0.0) },
        ];
        let slot = Curve::PolyCurve { segs };
        for toward in [v(5.0, 3.0), v(5.0, -9.0)] {
            let o = offset(&slot, 1.0, toward).unwrap();
            assert!(o.is_closed());
            for q in o.sample(0.001) {
                assert!((distance_to(&slot, q) - 1.0).abs() < 2e-3);
            }
        }
    }
}
