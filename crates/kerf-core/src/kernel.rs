//! The only module that touches OpenCascade. Builds B-rep from recipes and
//! hands back plain triangle/edge data for the viewport.

use crate::doc::{Document, ObjectKind, SolidRecipe};
use crate::curves::Seg;
use crate::geom::Curve;
use anyhow::{Context, anyhow, bail};
use glam::DVec3;
use glam_occ::DVec3 as OVec3;
use opencascade::primitives::{Compound, Edge, Face, Shape, Wire};
use std::path::Path;

/// Display data for one solid, in f32 for the GPU.
#[derive(Debug, Clone, Default)]
pub struct Tessellation {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    /// B-rep edges as polylines, for wireframe and silhouettes.
    pub edges: Vec<Vec<[f32; 3]>>,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

fn o(v: DVec3) -> OVec3 {
    OVec3::new(v.x, v.y, v.z)
}

fn f(v: OVec3) -> [f32; 3] {
    [v.x as f32, v.y as f32, v.z as f32]
}

fn profile_wire(curve: &Curve) -> anyhow::Result<Wire> {
    if !curve.is_closed() {
        bail!("profile must be a closed curve");
    }
    let edges: Vec<Edge> = crate::curves::segments(curve)
        .iter()
        .map(|s| match *s {
            Seg::Line { a, b } => Edge::segment(o(a), o(b)),
            Seg::Arc { start, mid, end } => Edge::arc(o(start), o(mid), o(end)),
            Seg::Cubic { c } => Edge::bezier(c.iter().map(|p| o(*p))),
            Seg::Circle { center, normal, radius } => Edge::circle(o(center), o(normal), radius),
        })
        .collect();
    Ok(Wire::from_edges(edges.iter()))
}

/// A boolean's shape before the seam merge. Nested booleans combine these
/// raw results: merging (healing) before another boolean can break it.
fn boolean_raw(recipe: &SolidRecipe) -> anyhow::Result<Shape> {
    use crate::doc::BoolOp;
    let SolidRecipe::Boolean { operation, target, tools } = recipe else { return build(recipe) };
    anyhow::ensure!(!tools.is_empty(), "a boolean needs at least two solids");
    let mut shape = boolean_raw(target)?;
    for t in tools {
        let other = boolean_raw(t)?;
        shape = match operation {
            BoolOp::Union => shape.union(&other).shape,
            BoolOp::Subtract => shape.subtract(&other).shape,
            BoolOp::Intersect => shape.intersect(&other).shape,
        };
    }
    Ok(shape)
}

/// The curve wound so its normal points along `dir` (`along`) or against it.
fn wound(curve: &Curve, dir: DVec3, along: bool) -> Curve {
    let flip = curve.plane_normal().is_some_and(|n| (n.dot(dir) > 0.0) != along);
    if !flip {
        return curve.clone();
    }
    crate::curves::from_segments(crate::curves::segments(curve).into_iter().rev().map(|s| s.reversed()).collect())
        .unwrap_or_else(|| curve.clone())
}

pub fn build(recipe: &SolidRecipe) -> anyhow::Result<Shape> {
    match recipe {
        SolidRecipe::Extrude { profile, holes, direction } => {
            // Outline counter-clockwise about the extrude direction, holes
            // clockwise. Otherwise OCC orients faces inward (dark shading,
            // inside-out STL facets) or fills the holes.
            let outer = profile_wire(&wound(profile, *direction, true))?;
            let face = if holes.is_empty() {
                Face::from_wire(&outer)
            } else {
                let hole_wires =
                    holes.iter().map(|h| profile_wire(&wound(h, *direction, false))).collect::<anyhow::Result<Vec<_>>>()?;
                Face::from_wire_with_holes(&outer, &hole_wires)
            };
            Ok(Shape::from(face.extrude(o(*direction))))
        }
        SolidRecipe::Sphere { center, radius } => {
            anyhow::ensure!(*radius > 0.0, "sphere radius must be positive");
            Ok(Shape::sphere(*radius).at(o(*center)).build())
        }
        SolidRecipe::Cone { base, axis, base_radius, top_radius } => {
            let h = axis.length();
            anyhow::ensure!(h > 1e-9, "cone height can't be zero");
            anyhow::ensure!(*base_radius >= 0.0 && *top_radius >= 0.0, "cone radii can't be negative");
            anyhow::ensure!(*base_radius + *top_radius > 1e-9, "cone needs a radius");
            // OCC builds cones along +Z; rotate onto the axis, then move into place.
            let cone = Shape::cone().bottom_radius(*base_radius).top_radius(*top_radius).height(h).build();
            let dir = *axis / h;
            let rot_axis = DVec3::Z.cross(dir);
            let angle = DVec3::Z.dot(dir).clamp(-1.0, 1.0).acos();
            let cone = if rot_axis.length() > 1e-9 {
                cone.rotated(o(rot_axis.normalize()), angle)
            } else if dir.z < 0.0 {
                cone.rotated(o(DVec3::X), std::f64::consts::PI)
            } else {
                cone
            };
            Ok(cone.translated(o(*base)))
        }
        SolidRecipe::Revolve { profile, holes, origin, axis, angle } => {
            anyhow::ensure!(axis.length() > 1e-12, "revolve axis can't be zero");
            anyhow::ensure!(angle.abs() > 1e-9, "revolve angle can't be zero");
            let n = profile.plane_normal().unwrap_or(DVec3::Z);
            let outer = profile_wire(&wound(profile, n, true))?;
            let face = if holes.is_empty() {
                Face::from_wire(&outer)
            } else {
                let hole_wires =
                    holes.iter().map(|h| profile_wire(&wound(h, n, false))).collect::<anyhow::Result<Vec<_>>>()?;
                Face::from_wire_with_holes(&outer, &hole_wires)
            };
            let turn = angle.clamp(-std::f64::consts::TAU, std::f64::consts::TAU);
            Ok(Shape::from(face.revolve(o(*origin), o(*axis), Some(opencascade::angle::Angle::Radians(turn)))))
        }
        SolidRecipe::Boolean { .. } => {
            let shape = boolean_raw(recipe)?;
            anyhow::ensure!(shape.faces().count() > 0, "nothing is left (do the solids overlap?)");
            // Merge the faces and edges a boolean leaves split along the
            // seams (two boxes unioned side by side become one box). The
            // merge can leave a face OCC can't mesh (two overlapping spheres
            // intersected), so fall back to the unmerged shape then. It's
            // rebuilt fresh: the failed mesh attempt leaves coarse edge
            // polygons on the topology the two shapes share.
            let cleaned = shape.clean();
            if cleaned.mesh_with_tolerance(0.01).is_ok() {
                Ok(cleaned)
            } else {
                boolean_raw(recipe)
            }
        }
        SolidRecipe::Torus { center, normal, major, minor } => {
            anyhow::ensure!(*minor > 0.0 && *major > *minor, "torus needs ring radius > tube radius > 0");
            Ok(Shape::torus().at(o(*center)).z_axis(o(normal.normalize())).radius_1(*major).radius_2(*minor).build())
        }
    }
}

pub fn tessellate(shape: &Shape, tolerance: f64) -> anyhow::Result<Tessellation> {
    tessellate_with(shape, tolerance, false)
}

/// `hide_smooth`: leave out edges where the two faces meet tangentially
/// (a surface a boolean left split in two), so only creases are drawn.
pub fn tessellate_with(shape: &Shape, tolerance: f64, hide_smooth: bool) -> anyhow::Result<Tessellation> {
    let mesh = shape.mesh_with_tolerance(tolerance).map_err(|e| anyhow!("{e}"))?;
    let mut t = Tessellation {
        positions: mesh.vertices.iter().map(|v| f(*v)).collect(),
        normals: mesh.normals.iter().map(|v| f(*v)).collect(),
        indices: mesh.indices.iter().map(|&i| i as u32).collect(),
        edges: unique_edges(shape, hide_smooth),
        min: [f32::MAX; 3],
        max: [f32::MIN; 3],
    };
    fix_poles(&mut t);
    for p in &t.positions {
        for k in 0..3 {
            t.min[k] = t.min[k].min(p[k]);
            t.max[k] = t.max[k].max(p[k]);
        }
    }
    Ok(t)
}

/// Where a revolved surface meets its axis (a cone tip, the top of a
/// revolve), OCC's face holds several nodes at the same point and, having
/// no surface normal there, averages each one over its part of the fan, so
/// they lean in different directions. The outline then stops short of the
/// tip. Give each fan triangle its own tip copies carrying the normals of
/// its ring corners, which is what the surface does approaching the tip.
/// Seam copies (same point, same normal) are left alone.
fn fix_poles(t: &mut Tessellation) {
    let n = t.positions.len();
    // Faces don't share vertices, so connected vertices are one face.
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    for tri in t.indices.chunks_exact(3) {
        let a = root(&mut parent, tri[0] as usize);
        for &k in &tri[1..] {
            let b = root(&mut parent, k as usize);
            parent[b] = a;
        }
    }
    let key = |p: &[f32; 3]| p.map(|c| (c * 1e4).round() as i64);
    let mut groups: std::collections::HashMap<(usize, [i64; 3]), Vec<usize>> = Default::default();
    for i in 0..n {
        let r = root(&mut parent, i);
        groups.entry((r, key(&t.positions[i]))).or_default().push(i);
    }
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let mut pole = vec![false; n];
    for g in groups.values().filter(|g| g.len() > 1) {
        if g.iter().any(|&i| dot(t.normals[i], t.normals[g[0]]) < 0.9998) {
            g.iter().for_each(|&i| pole[i] = true);
        }
    }
    if !pole.iter().any(|&p| p) {
        return;
    }
    let mut slivers = Vec::new();
    for c in 0..t.indices.len() / 3 {
        for k in 0..3 {
            let v = t.indices[c * 3 + k] as usize;
            if !pole[v] {
                continue;
            }
            let (a, b) = (t.indices[c * 3 + (k + 1) % 3] as usize, t.indices[c * 3 + (k + 2) % 3] as usize);
            if pole[a] || pole[b] {
                // Two tip copies: a zero-area sliver, dropped below.
                continue;
            }
            // The triangle stands for a thin wedge of surface whose normal
            // runs unchanged from each ring corner up to the tip: give the
            // tip a's normal here, plus a zero-width sliver (tip_a, b, tip_b)
            // so the outline can follow b's side into the tip too.
            let tip = t.positions[v];
            t.positions.extend([tip, tip]);
            t.normals.extend([t.normals[a], t.normals[b]]);
            let (ta, tb) = ((t.positions.len() - 2) as u32, (t.positions.len() - 1) as u32);
            t.indices[c * 3 + k] = ta;
            slivers.extend([ta, b as u32, tb]);
        }
    }
    t.indices.extend(slivers);
    let idx = std::mem::take(&mut t.indices);
    t.indices = idx
        .chunks_exact(3)
        .filter(|tri| tri.iter().filter(|&&i| (i as usize) < n && pole[i as usize]).count() < 2)
        .flatten()
        .copied()
        .collect();
}

type EdgeKey = ([i64; 3], [i64; 3], [i64; 3]);

/// Direction-independent identity of an edge polyline: quantized ends + midpoint.
fn edge_key(pts: &[[f32; 3]]) -> Option<EdgeKey> {
    let q = |p: [f32; 3]| p.map(|c| (c * 1e4).round() as i64);
    let (a, b) = (q(*pts.first()?), q(*pts.last()?));
    Some((a.min(b), a.max(b), q(pts[pts.len() / 2])))
}

/// The edges worth drawing. OCC's explorer visits a shared edge once per
/// adjacent face, so they're deduped. Seams (where a face meets itself, like
/// the line down a cylinder or sphere) and degenerate edges (sphere poles,
/// cone tips) aren't part of the part's shape, so they're left out; the
/// viewport's silhouettes outline curved faces instead.
fn unique_edges(shape: &Shape, hide_smooth: bool) -> Vec<Vec<[f32; 3]>> {
    let mut seams = std::collections::HashSet::new();
    // Faces on each edge, with sample points along it (for the tangency test).
    let mut sides: std::collections::HashMap<EdgeKey, (Vec<usize>, Vec<DVec3>)> = Default::default();
    let faces: Vec<Face> = shape.faces().collect();
    for (fi, face) in faces.iter().enumerate() {
        let mut count: std::collections::HashMap<EdgeKey, usize> = Default::default();
        for e in face.edges() {
            let pts: Vec<[f32; 3]> = e.approximation_segments().map(f).collect();
            if let Some(k) = edge_key(&pts) {
                *count.entry(k).or_default() += 1;
                if hide_smooth {
                    let entry = sides.entry(k).or_default();
                    entry.0.push(fi);
                    if entry.1.is_empty() {
                        let n = pts.len();
                        entry.1 = [n / 4, n / 2, 3 * n / 4].iter().map(|&i| DVec3::from(pts[i.min(n - 1)].map(f64::from))).collect();
                    }
                }
            }
        }
        seams.extend(count.into_iter().filter(|(_, n)| *n >= 2).map(|(k, _)| k));
    }
    if hide_smooth {
        for (k, (fs, samples)) in &sides {
            let [a, b] = fs[..] else { continue };
            if a == b {
                continue;
            }
            let smooth = samples.iter().all(|p| {
                // normal_at isn't unit length (it's scaled by the surface's
                // parameterization), so normalize before comparing.
                let n = |v: OVec3| DVec3::new(v.x, v.y, v.z).normalize_or_zero();
                let (na, nb) = (n(faces[a].normal_at(o(*p))), n(faces[b].normal_at(o(*p))));
                na.dot(nb).abs() > 0.9999
            });
            if smooth {
                seams.insert(*k);
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    shape
        .edges()
        .map(|e| e.approximation_segments().map(f).collect::<Vec<_>>())
        .filter(|pts| {
            let degenerate = pts.iter().all(|p| (0..3).all(|k| (p[k] - pts[0][k]).abs() < 1e-6));
            let Some(key) = edge_key(pts) else { return false };
            !degenerate && !seams.contains(&key) && seen.insert(key)
        })
        .collect()
}

/// Build and tessellate in one go. Tolerance scales with the part's size.
pub fn tessellate_recipe(recipe: &SolidRecipe) -> anyhow::Result<Tessellation> {
    let shape = build(recipe)?;
    tessellate_with(&shape, 0.01, matches!(recipe, SolidRecipe::Boolean { .. }))
}

/// Export every solid in the document. Format from the extension: .step/.stp or .stl.
pub fn export(doc: &Document, path: &Path) -> anyhow::Result<usize> {
    let shapes: Vec<Shape> = doc
        .objects
        .iter()
        .filter_map(|o| match &o.kind {
            ObjectKind::Solid { recipe } => Some(build(recipe).with_context(|| format!("building {}", o.name))),
            _ => None,
        })
        .collect::<anyhow::Result<_>>()?;
    if shapes.is_empty() {
        bail!("no solids to export");
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "step" | "stp" => Shape::write_all_step(&shapes, path).map_err(|e| anyhow!("{e}"))?,
        "stl" => Shape::from(Compound::from_shapes(&shapes))
            .write_stl_with_tolerance(path, 0.01)
            .map_err(|e| anyhow!("{e}"))?,
        _ => bail!("unknown export format `.{ext}` (use .step or .stl)"),
    }
    Ok(shapes.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extruded_rect_is_a_box() {
        let profile = Curve::Polyline {
            points: vec![DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0), DVec3::new(10.0, 5.0, 0.0), DVec3::new(0.0, 5.0, 0.0)],
            closed: true,
        };
        let t = tessellate_recipe(&SolidRecipe::Extrude { profile, holes: vec![], direction: DVec3::new(0.0, 0.0, 3.0) }).unwrap();
        assert_eq!(t.edges.len(), 12);
        assert!(!t.indices.is_empty());
        assert_eq!(t.min, [0.0, 0.0, 0.0]);
        assert_eq!(t.max, [10.0, 5.0, 3.0]);
    }

    #[test]
    fn extruded_bezier_is_a_solid() {
        use crate::geom::BezierNode;
        let mut a = BezierNode::corner(DVec3::ZERO);
        a.h_out = DVec3::new(5.0, -5.0, 0.0);
        let mut b = BezierNode::corner(DVec3::new(10.0, 0.0, 0.0));
        b.h_in = DVec3::new(5.0, -5.0, 0.0);
        let c = BezierNode::corner(DVec3::new(5.0, 8.0, 0.0));
        let profile = Curve::Bezier { nodes: vec![a, b, c], closed: true };
        let t = tessellate_recipe(&SolidRecipe::Extrude { profile, holes: vec![], direction: DVec3::Z * 2.0 }).unwrap();
        assert!(t.min[1] < -2.0, "bulge below the x axis should be in the solid");
        assert!((t.max[2] - 2.0).abs() < 1e-4);
    }

    #[test]
    fn extruded_polycurve_d_shape() {
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        let profile = crate::curves::join(&[
            Curve::Line { a: v(0.0, 0.0), b: v(10.0, 0.0) },
            Curve::Arc { start: v(10.0, 0.0), mid: v(15.0, 5.0), end: v(10.0, 10.0) },
            Curve::Line { a: v(10.0, 10.0), b: v(0.0, 10.0) },
            Curve::Line { a: v(0.0, 10.0), b: v(0.0, 0.0) },
        ])
        .remove(0);
        let t = tessellate_recipe(&SolidRecipe::Extrude { profile, holes: vec![], direction: DVec3::Z * 3.0 }).unwrap();
        assert!((t.max[0] - 15.0).abs() < 1e-2, "arc bulge reaches x = 15");
    }

    /// The top cap's normals point up whichever way the profile was drawn.
    fn top_cap_normal_z(points: Vec<DVec3>) -> f32 {
        let profile = Curve::Polyline { points, closed: true };
        let t = tessellate_recipe(&SolidRecipe::Extrude { profile, holes: vec![], direction: DVec3::Z * 3.0 }).unwrap();
        let mut sum = 0.0;
        for tri in t.indices.chunks_exact(3) {
            if tri.iter().all(|&i| (t.positions[i as usize][2] - 3.0).abs() < 1e-5) {
                sum += tri.iter().map(|&i| t.normals[i as usize][2]).sum::<f32>();
            }
        }
        sum
    }

    #[test]
    fn caps_face_outward_for_both_windings() {
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        let ccw = vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 5.0), v(0.0, 5.0)];
        let cw: Vec<DVec3> = ccw.iter().rev().copied().collect();
        assert!(top_cap_normal_z(ccw) > 0.0);
        assert!(top_cap_normal_z(cw) > 0.0, "clockwise profile must not give an inward top cap");
    }

    #[test]
    fn plate_with_a_hole() {
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        let profile = Curve::Polyline { points: vec![v(0.0, 0.0), v(20.0, 0.0), v(20.0, 10.0), v(0.0, 10.0)], closed: true };
        // Wound the "wrong" way on purpose: the kernel orients it.
        let hole = Curve::Circle { center: v(10.0, 5.0), normal: DVec3::NEG_Z, radius: 3.0 };
        let recipe = SolidRecipe::Extrude { profile, holes: vec![hole], direction: DVec3::Z * 4.0 };
        let shape = build(&recipe).unwrap();
        let t = tessellate(&shape, 0.01).unwrap();
        // 12 box edges + 2 hole rims (the hole's seam isn't drawn).
        assert_eq!(t.edges.len(), 14, "got {}", t.edges.len());
        // A ray straight down through the hole center hits nothing.
        let hits = shape.faces_along_line(o(DVec3::new(10.0, 5.0, 10.0)), o(DVec3::NEG_Z));
        assert!(hits.is_empty(), "hole goes all the way through");
        let solid_hits = shape.faces_along_line(o(DVec3::new(2.0, 2.0, 10.0)), o(DVec3::NEG_Z));
        assert!(!solid_hits.is_empty());
    }

    #[test]
    fn primitives_build_in_place() {
        let s = tessellate_recipe(&SolidRecipe::Sphere { center: DVec3::new(10.0, 0.0, 0.0), radius: 5.0 }).unwrap();
        assert!((s.min[0] - 5.0).abs() < 0.05 && (s.max[0] - 15.0).abs() < 0.05);
        // Cone along +Y (drawn on the Front plane), truncated.
        let c = SolidRecipe::Cone { base: DVec3::ZERO, axis: DVec3::new(0.0, 8.0, 0.0), base_radius: 3.0, top_radius: 1.0 };
        let t = tessellate_recipe(&c).unwrap();
        assert!((t.max[1] - 8.0).abs() < 1e-3 && t.min[1].abs() < 1e-3, "{:?} {:?}", t.min, t.max);
        assert!((t.max[0] - 3.0).abs() < 0.05);
        // Pointed cone straight down.
        let d = SolidRecipe::Cone { base: DVec3::ZERO, axis: DVec3::new(0.0, 0.0, -6.0), base_radius: 2.0, top_radius: 0.0 };
        let t = tessellate_recipe(&d).unwrap();
        assert!((t.min[2] + 6.0).abs() < 1e-3 && t.max[2].abs() < 1e-3);
        let tor = SolidRecipe::Torus { center: DVec3::ZERO, normal: DVec3::Z, major: 10.0, minor: 2.0 };
        let t = tessellate_recipe(&tor).unwrap();
        assert!((t.max[0] - 12.0).abs() < 0.05 && (t.max[2] - 2.0).abs() < 0.05);
        assert!(build(&SolidRecipe::Torus { center: DVec3::ZERO, normal: DVec3::Z, major: 2.0, minor: 3.0 }).is_err());
    }

    #[test]
    fn seams_and_poles_are_not_drawn() {
        let edges = |r: SolidRecipe| tessellate_recipe(&r).unwrap().edges.len();
        assert_eq!(edges(SolidRecipe::Sphere { center: DVec3::ZERO, radius: 5.0 }), 0, "sphere: seam + poles only");
        let cyl = Curve::Circle { center: DVec3::ZERO, normal: DVec3::Z, radius: 4.0 };
        assert_eq!(edges(SolidRecipe::Extrude { profile: cyl, holes: vec![], direction: DVec3::Z * 10.0 }), 2, "cylinder: two rims");
        let cone = SolidRecipe::Cone { base: DVec3::ZERO, axis: DVec3::Z * 8.0, base_radius: 3.0, top_radius: 0.0 };
        assert_eq!(edges(cone), 1, "cone: base rim");
        let torus = SolidRecipe::Torus { center: DVec3::ZERO, normal: DVec3::Z, major: 10.0, minor: 2.0 };
        assert_eq!(edges(torus), 0);
    }

    #[test]
    fn revolve_rectangle_makes_a_tube() {
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        // Rectangle from radius 3 to 5, height 4, in the XY plane; revolve about Y.
        let profile = Curve::Polyline { points: vec![v(3.0, 0.0), v(5.0, 0.0), v(5.0, 4.0), v(3.0, 4.0)], closed: true };
        let r = SolidRecipe::Revolve { profile, holes: vec![], origin: DVec3::ZERO, axis: DVec3::Y, angle: std::f64::consts::TAU };
        let t = tessellate_recipe(&r).unwrap();
        assert!((t.max[0] - 5.0).abs() < 0.05 && (t.min[2] + 5.0).abs() < 0.05, "{:?} {:?}", t.min, t.max);
        assert!((t.max[1] - 4.0).abs() < 1e-3);
        // Half a turn only reaches one side.
        let half = SolidRecipe::Revolve {
            profile: Curve::Polyline { points: vec![v(3.0, 0.0), v(5.0, 0.0), v(5.0, 4.0), v(3.0, 4.0)], closed: true },
            holes: vec![],
            origin: DVec3::ZERO,
            axis: DVec3::Y,
            angle: std::f64::consts::PI,
        };
        let t = tessellate_recipe(&half).unwrap();
        assert!(t.max[2] < 0.05 || t.min[2] > -0.05, "half turn stays on one side of z: {:?} {:?}", t.min, t.max);
    }

    #[test]
    fn revolve_tip_normals_follow_the_surface() {
        // A pointed top: the profile meets the axis at an angle.
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        let profile = Curve::Polyline { points: vec![v(0.0, 0.0), v(5.0, 0.0), v(4.0, 3.0), v(0.0, 4.0)], closed: true };
        let r = SolidRecipe::Revolve { profile, holes: vec![], origin: DVec3::ZERO, axis: DVec3::Y, angle: std::f64::consts::TAU };
        let t = tessellate_recipe(&r).unwrap();
        let mut seen = 0;
        for tri in t.indices.chunks_exact(3) {
            for k in 0..3 {
                let p = t.positions[tri[k] as usize];
                if p[0].abs() < 1e-5 && p[2].abs() < 1e-5 && (p[1] - 4.0).abs() < 1e-5 {
                    seen += 1;
                    let n = t.normals[tri[k] as usize];
                    let m = t.normals[tri[(k + 1) % 3] as usize];
                    let d = n[0] * m[0] + n[1] * m[1] + n[2] * m[2];
                    assert!(d > 0.99, "tip normal {n:?} vs neighbour {m:?}");
                }
            }
        }
        assert!(seen > 8);
    }

    #[test]
    fn intersected_spheres_can_be_drawn() {
        let s = |x: f64| SolidRecipe::Sphere { center: DVec3::new(x, 10.0, 0.0), radius: 3.0 };
        let r = SolidRecipe::Boolean { operation: crate::doc::BoolOp::Intersect, target: Box::new(s(0.0)), tools: vec![s(3.0)] };
        let t = tessellate_recipe(&r).unwrap();
        assert!(!t.indices.is_empty() && (t.min[0] - 0.0).abs() < 0.05 && (t.max[0] - 3.0).abs() < 0.05, "{:?} {:?}", t.min, t.max);
        // Only the rim where the two spheres meet (the circle at x = 1.5,
        // in two halves) is drawn; the sphere's seam is hidden.
        assert!(!t.edges.is_empty() && t.edges.iter().flatten().all(|p| (p[0] - 1.5).abs() < 1e-3), "{:?}", t.edges);
    }

    #[test]
    fn extruded_circle_is_a_cylinder() {
        let profile = Curve::Circle { center: DVec3::ZERO, normal: DVec3::Z, radius: 2.0 };
        let t = tessellate_recipe(&SolidRecipe::Extrude { profile, holes: vec![], direction: DVec3::Z * 4.0 }).unwrap();
        assert!((t.max[2] - 4.0).abs() < 1e-4);
        assert!((t.max[0] - 2.0).abs() < 1e-2);
    }
}


