//! Turning a set of closed planar curves into extrudable regions: curves on
//! the same plane are nested by containment, and alternate depths become
//! outlines and holes (a hole's hole is a solid island again).

use crate::command::extrude_normal;
use crate::geom::{Curve, basis};
use glam::{DVec2, DVec3};

/// One face to extrude: an outline and the holes cut through it.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    pub outer: Curve,
    pub holes: Vec<Curve>,
}

const PLANE_TOL: f64 = 1e-4;

struct Flat {
    poly: Vec<DVec2>,
    area: f64,
}

fn flatten(curve: &Curve, n: DVec3) -> Flat {
    let (u, v) = basis(n);
    let poly: Vec<DVec2> = curve.sample(0.02).iter().map(|p| DVec2::new(p.dot(u), p.dot(v))).collect();
    let area = shoelace(&poly).abs();
    Flat { poly, area }
}

fn shoelace(p: &[DVec2]) -> f64 {
    let n = p.len();
    (0..n).map(|i| p[i].perp_dot(p[(i + 1) % n])).sum::<f64>() * 0.5
}

fn inside(poly: &[DVec2], q: DVec2) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + n - 1) % n]);
        if (a.y > q.y) != (b.y > q.y) && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x {
            c = !c;
        }
    }
    c
}

/// Does `a` enclose `b`? Checked at several points along `b`, so curves
/// that cross aren't treated as nested.
fn contains(a: &Flat, b: &Flat) -> bool {
    if a.area <= b.area {
        return false;
    }
    let step = (b.poly.len() / 12).max(1);
    b.poly.iter().step_by(step).all(|q| inside(&a.poly, *q))
}

/// The plane a closed curve lies on, as (unit normal pointing "up", offset).
pub fn plane_of(curve: &Curve) -> Option<(DVec3, f64)> {
    let n = extrude_normal(curve)?;
    let p = curve.sample(0.5).first().copied()?;
    Some((n, n.dot(p)))
}

/// Indexes of `candidates` that are closed, on `outer`'s plane, and fully inside it.
pub fn enclosed(outer: &Curve, candidates: &[Curve]) -> Vec<usize> {
    let Some((n, d)) = plane_of(outer) else { return vec![] };
    let fo = flatten(outer, n);
    candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.is_closed()
                && plane_of(c).is_some_and(|(cn, cd)| cn.dot(n) > 1.0 - 1e-6 && (cd - d).abs() < PLANE_TOL)
                && contains(&fo, &flatten(c, n))
        })
        .map(|(i, _)| i)
        .collect()
}

/// Group closed planar curves into regions. Each plane is handled on its own;
/// returns (plane normal, regions on that plane).
pub fn regions(curves: &[Curve]) -> Result<Vec<(DVec3, Vec<Region>)>, String> {
    let mut planes: Vec<(DVec3, f64, Vec<usize>)> = Vec::new();
    for (i, c) in curves.iter().enumerate() {
        if !c.is_closed() {
            return Err("only closed curves can be extruded".into());
        }
        let (n, d) = plane_of(c).ok_or("that curve isn't planar")?;
        match planes.iter_mut().find(|(pn, pd, _)| pn.dot(n) > 1.0 - 1e-6 && (pd - d).abs() < PLANE_TOL) {
            Some(p) => p.2.push(i),
            None => planes.push((n, d, vec![i])),
        }
    }
    let mut out = Vec::new();
    for (n, _, idx) in planes {
        let flats: Vec<Flat> = idx.iter().map(|&i| flatten(&curves[i], n)).collect();
        // Depth = how many others enclose it; parent = the smallest encloser.
        let depth: Vec<usize> =
            (0..idx.len()).map(|a| (0..idx.len()).filter(|&b| b != a && contains(&flats[b], &flats[a])).count()).collect();
        let mut regs: Vec<(usize, Region)> = Vec::new();
        for a in 0..idx.len() {
            if depth[a] % 2 == 0 {
                regs.push((a, Region { outer: curves[idx[a]].clone(), holes: vec![] }));
            }
        }
        for a in 0..idx.len() {
            if depth[a] % 2 == 1 {
                let parent = (0..idx.len())
                    .filter(|&b| depth[b] + 1 == depth[a] && contains(&flats[b], &flats[a]))
                    .min_by(|&x, &y| flats[x].area.total_cmp(&flats[y].area));
                if let Some(r) = parent.and_then(|p| regs.iter_mut().find(|(k, _)| *k == p)) {
                    r.1.holes.push(curves[idx[a]].clone());
                }
            }
        }
        out.push((n, regs.into_iter().map(|(_, r)| r).collect()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Curve {
        Curve::Polyline {
            points: vec![DVec3::new(x0, y0, 0.0), DVec3::new(x1, y0, 0.0), DVec3::new(x1, y1, 0.0), DVec3::new(x0, y1, 0.0)],
            closed: true,
        }
    }

    fn circle(x: f64, y: f64, r: f64) -> Curve {
        Curve::Circle { center: DVec3::new(x, y, 0.0), normal: DVec3::Z, radius: r }
    }

    #[test]
    fn circle_in_rect_is_a_hole() {
        let r = regions(&[rect(0.0, 0.0, 20.0, 10.0), circle(10.0, 5.0, 3.0)]).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].1.len(), 1);
        assert_eq!(r[0].1[0].holes.len(), 1);
    }

    #[test]
    fn island_inside_a_hole_is_solid_again() {
        let r = regions(&[rect(0.0, 0.0, 30.0, 30.0), circle(15.0, 15.0, 10.0), circle(15.0, 15.0, 4.0)]).unwrap();
        let regs = &r[0].1;
        assert_eq!(regs.len(), 2, "outer plate + inner island");
        assert_eq!(regs.iter().map(|r| r.holes.len()).sum::<usize>(), 1);
    }

    #[test]
    fn separate_and_overlapping_curves_stay_separate() {
        let r = regions(&[rect(0.0, 0.0, 10.0, 10.0), rect(20.0, 0.0, 30.0, 10.0), circle(10.0, 5.0, 3.0)]).unwrap();
        assert_eq!(r[0].1.len(), 3, "a circle straddling an edge isn't a hole");
        assert!(r[0].1.iter().all(|r| r.holes.is_empty()));
    }

    #[test]
    fn enclosed_finds_inner_curves_on_the_same_plane_only() {
        let lifted = Curve::Circle { center: DVec3::new(5.0, 5.0, 2.0), normal: DVec3::Z, radius: 1.0 };
        let found = enclosed(&rect(0.0, 0.0, 20.0, 10.0), &[circle(5.0, 5.0, 2.0), lifted, circle(30.0, 5.0, 2.0)]);
        assert_eq!(found, vec![0]);
    }
}
