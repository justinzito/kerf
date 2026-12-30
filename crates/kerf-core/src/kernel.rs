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
    /// Isocurves on curved faces as short segments, at fixed parameter
    /// spacing (see `isocurves`).
    pub isos: Vec<[[f32; 3]; 2]>,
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
    Ok(curve_wire(curve))
}

/// A polyline without points that nearly repeat the one before (or, closed,
/// a last point next to the first). Imported outlines (an SVG export) can end
/// a hair short of closing; that leaves an edge under a micron long, whose
/// side face won't mesh and which can stall a boolean that cuts with it.
fn without_tiny_edges(curve: &Curve) -> Option<Curve> {
    let Curve::Polyline { points, closed } = curve else { return None };
    let tol = crate::curves::JOIN_TOL;
    let mut kept: Vec<DVec3> = Vec::with_capacity(points.len());
    for p in points {
        if kept.last().is_none_or(|q| q.distance(*p) >= tol) {
            kept.push(*p);
        }
    }
    while *closed && kept.len() > 3 && kept[0].distance(*kept.last().unwrap()) < tol {
        kept.pop();
    }
    (kept.len() != points.len() && kept.len() >= if *closed { 3 } else { 2 }).then(|| Curve::Polyline { points: kept, closed: *closed })
}

/// Any curve, open or closed, as a wire (a pipe's path).
fn curve_wire(curve: &Curve) -> Wire {
    let cleaned = without_tiny_edges(curve);
    let curve = cleaned.as_ref().unwrap_or(curve);
    let edges: Vec<Edge> = crate::curves::segments(curve)
        .iter()
        .map(|s| match *s {
            Seg::Line { a, b } => Edge::segment(o(a), o(b)),
            Seg::Arc { start, mid, end } => Edge::arc(o(start), o(mid), o(end)),
            Seg::Cubic { c } => Edge::bezier(c.iter().map(|p| o(*p))),
            Seg::Circle { center, normal, radius } => Edge::circle(o(center), o(normal), radius),
        })
        .collect();
    Wire::from_edges(edges.iter())
}

/// Round a curve's sharp corners into arcs of `bend` radius (less where the
/// sides are short: each corner may use half of each side).
fn bend_corners(c: &Curve, bend: f64) -> Curve {
    let mut out = c.clone();
    for at in crate::curves::corners(c) {
        let Some(max) = crate::curves::corner_max(&out, at, false) else { continue };
        let r = bend.min(0.5 * max);
        if r > 1e-6 {
            if let Ok(next) = crate::curves::modify_corner(&out, at, crate::curves::CornerOp::Fillet(r)) {
                out = next;
            }
        }
    }
    out
}

/// A curve's exact direction at its start and end (the end faces of a pipe
/// must sit square to the path, or its round ends won't meet them).
fn end_tangents(c: &Curve) -> Option<(DVec3, DVec3)> {
    let segs = crate::curves::segments(c);
    let first_nonzero = |v: &[DVec3]| v.iter().find_map(|d| d.try_normalize());
    let at = |s: &Seg, start: bool| -> Option<DVec3> {
        match *s {
            Seg::Line { a, b } => (b - a).try_normalize(),
            Seg::Cubic { c } if start => first_nonzero(&[c[1] - c[0], c[2] - c[0], c[3] - c[0]]),
            Seg::Cubic { c } => first_nonzero(&[c[3] - c[2], c[3] - c[1], c[3] - c[0]]),
            Seg::Arc { start: a, mid, end: b } => {
                let f = crate::geom::arc_frame(a, mid, b)?;
                let n = (mid - a).cross(b - mid).try_normalize()?;
                let p = if start { a } else { b };
                n.cross(p - f.center).try_normalize()
            }
            Seg::Circle { .. } => None,
        }
    };
    let sampled = || {
        let pts = c.sample(0.001);
        let n = pts.len();
        Some(((pts[1] - pts[0]).try_normalize()?, (pts[n - 1] - pts[n - 2]).try_normalize()?)).filter(|_| n >= 2)
    };
    match (segs.first().and_then(|s| at(s, true)), segs.last().and_then(|s| at(s, false))) {
        (Some(a), Some(b)) => Some((a, b)),
        _ => sampled(),
    }
}

/// The part of a path (as segments) from global parameter `a` to `b`
/// (segment index plus the fraction along it), wrapping past the end of a
/// closed path when `b` comes before `a`. None if it would be empty.
fn sub_path(segs: &[Seg], a: f64, mut b: f64) -> Option<Curve> {
    let n = segs.len() as f64;
    if b <= a + 1e-9 {
        b += n;
    }
    let mut out = Vec::new();
    let mut i = a.floor();
    while i < b - 1e-9 {
        let (u0, u1) = ((a - i).max(0.0), (b - i).min(1.0));
        if u1 - u0 > 1e-9 {
            out.push(segs[(i as usize) % segs.len()].sub(u0, u1));
        }
        i += 1.0;
    }
    (!out.is_empty()).then_some(Curve::PolyCurve { segs: out })
}

/// A round end for a pipe: a spherical dome on the end disc at `at`
/// (radius `r`, bulging along `out`) that meets the pipe's side
/// tangentially. `taper` is how much the radius shrinks per unit length
/// going outward (0 for a straight tube: a hemisphere).
fn pipe_dome(at: DVec3, out: DVec3, r: f64, taper: f64) -> anyhow::Result<Shape> {
    // Side line r(s) = r - taper * s; its normal at the rim meets the axis
    // at s = -taper * r: the sphere's center, through the rim.
    let c = -taper * r;
    let big = r * (1.0 + taper * taper).sqrt();
    let (side, _) = crate::geom::basis(out);
    let center = at + out * c;
    let rim = at + side * r;
    let apex = center + out * big;
    let mid = center + ((rim - center).normalize() + out).normalize() * big;
    let profile = crate::curves::from_segments(vec![
        Seg::Line { a: at, b: rim },
        Seg::Arc { start: rim, mid, end: apex },
        Seg::Line { a: apex, b: at },
    ])
    .ok_or_else(|| anyhow!("couldn't shape the pipe's end"))?;
    build(&SolidRecipe::Revolve { profile, holes: vec![], origin: at, axis: out, angle: std::f64::consts::TAU })
}

/// The smallest radius of curvature along a curve (straight pieces and
/// sharp corners don't count: corners get round elbows).
fn tightest_bend(c: &Curve) -> f64 {
    crate::curves::segments(c)
        .iter()
        .map(|s| match s {
            Seg::Line { .. } => f64::INFINITY,
            Seg::Circle { radius, .. } => *radius,
            Seg::Arc { start, mid, end } => crate::geom::arc_frame(*start, *mid, *end).map_or(f64::INFINITY, |f| f.radius),
            Seg::Cubic { .. } => {
                // Circle through three close points, all along the curve.
                let n = 200;
                (1..n)
                    .filter_map(|i| {
                        let (h, u) = (1.0 / n as f64, i as f64 / n as f64);
                        crate::geom::arc_frame(s.eval(u - h), s.eval(u), s.eval(u + h)).map(|f| f.radius)
                    })
                    .fold(f64::INFINITY, f64::min)
            }
        })
        .fold(f64::INFINITY, f64::min)
}

// Built shapes, by recipe. Editing a part with history only changes the top
// of its recipe tree, so everything underneath (a 42-spike union under a new
// fillet) comes from here instead of being rebuilt. Shapes share geometry,
// so a hit is a cheap handle. Per thread: the app and CLI build on one.
thread_local! {
    static SHAPES: std::cell::RefCell<ShapeCache> = std::cell::RefCell::new(ShapeCache::default());
}

#[derive(Default)]
struct ShapeCache {
    shapes: std::collections::HashMap<(u8, u64), (Shape, u64)>,
    tick: u64,
}

const CACHE_SIZE: usize = 300;

fn recipe_key(kind: u8, recipe: &SolidRecipe) -> (u8, u64) {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(recipe).unwrap_or_default().hash(&mut h);
    (kind, h.finish())
}

/// `make` once per recipe (and kind: 0 built, 1 raw boolean).
fn cached(kind: u8, recipe: &SolidRecipe, make: impl FnOnce() -> anyhow::Result<Shape>) -> anyhow::Result<Shape> {
    let key = recipe_key(kind, recipe);
    let hit = SHAPES.with(|c| {
        let mut c = c.borrow_mut();
        c.tick += 1;
        let tick = c.tick;
        c.shapes.get_mut(&key).map(|(s, used)| {
            *used = tick;
            s.share()
        })
    });
    if let Some(s) = hit {
        return Ok(s);
    }
    let shape = make()?;
    SHAPES.with(|c| {
        let mut c = c.borrow_mut();
        if c.shapes.len() >= CACHE_SIZE {
            // Drop the least recently used quarter.
            let mut ticks: Vec<u64> = c.shapes.values().map(|(_, t)| *t).collect();
            ticks.sort_unstable();
            let cut = ticks[ticks.len() / 4];
            c.shapes.retain(|_, (_, t)| *t > cut);
        }
        let tick = c.tick;
        c.shapes.insert(key, (shape.share(), tick));
    });
    Ok(shape)
}

/// Unions and subtracts nested in the same operation become one boolean with
/// all the tools ((a - b) - c is a - (b + c)), so `hole` after `hole` or a
/// pattern of spikes added a few at a time is one pass.
fn flatten_boolean(recipe: &SolidRecipe) -> (SolidRecipe, Vec<SolidRecipe>) {
    use crate::doc::BoolOp;
    match recipe {
        SolidRecipe::Boolean { operation, target, tools, piece: None } if *operation != BoolOp::Intersect => {
            let mut base = (**target).clone();
            let mut all = tools.clone();
            while let SolidRecipe::Boolean { operation: inner, target: t, tools: more, piece: None } = &base {
                if inner != operation {
                    break;
                }
                let mut v = more.clone();
                v.extend(all);
                all = v;
                base = (**t).clone();
            }
            (base, all)
        }
        SolidRecipe::Boolean { target, tools, .. } => ((**target).clone(), tools.clone()),
        other => (other.clone(), vec![]),
    }
}

/// A boolean's shape before the seam merge. Nested booleans combine these
/// raw results: merging (healing) before another boolean can break it.
fn boolean_raw(recipe: &SolidRecipe) -> anyhow::Result<Shape> {
    if !matches!(recipe, SolidRecipe::Boolean { .. }) {
        return build(recipe);
    }
    cached(1, recipe, || boolean_raw_uncached(recipe))
}

fn boolean_raw_uncached(recipe: &SolidRecipe) -> anyhow::Result<Shape> {
    use crate::doc::BoolOp;
    let SolidRecipe::Boolean { operation, tools, piece, .. } = recipe else { return build(recipe) };
    anyhow::ensure!(!tools.is_empty(), "a boolean needs at least two solids");
    let (target, tools) = flatten_boolean(recipe);
    // An array used as a tool is all its copies (one pass, like any tools).
    let tools: Vec<SolidRecipe> = tools.iter().flat_map(|t| t.array_copies()).collect();
    let mut shape = boolean_raw(&target)?;
    let others = tools.iter().map(boolean_raw).collect::<anyhow::Result<Vec<_>>>()?;
    let op = match operation {
        BoolOp::Union => Some(0),
        BoolOp::Subtract => Some(1),
        // A common of many tools in one pass means "inside any of them";
        // Kerf's intersect is inside all of them, so that stays one by one.
        BoolOp::Intersect => None,
    };
    // All tools at once (and on every core); one at a time if that fails.
    let together = match (op, others.len()) {
        (Some(op), n) if n > 1 => shape.try_boolean_many(op, &others),
        _ => None,
    };
    match together {
        Some(s) => shape = s,
        None => {
            for other in &others {
                shape = match operation {
                    BoolOp::Union => shape.union(other).shape,
                    BoolOp::Subtract => shape.subtract(other).shape,
                    BoolOp::Intersect => shape.intersect(other).shape,
                };
            }
        }
    }
    match piece {
        // One of several separate solids: the one whose centroid is nearest.
        Some(at) => shape
            .solids()
            .into_iter()
            .map(|s| (o2d(s.volume_centroid()).distance(*at), s))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, s)| s)
            .ok_or_else(|| anyhow!("that piece of the boolean is gone")),
        None => Ok(shape),
    }
}

/// A fillet/chamfer result OCC returned is believable: the same number of
/// solids, and the volume changed by no more than an edge treatment of that
/// size could. Outside corners lose material, inside corners (where a boss
/// meets a base) gain it, so either direction is fine. A sharp 30° corner
/// changes by about 2.4 size² per length; 4 leaves room.
fn sane_finish(before: &Shape, after: &Shape, edges: &[Edge], size: f64) -> bool {
    let (v0, v1) = (before.volume(), after.volume());
    let length: f64 = edges.iter().map(|e| e.approximation_segments().map(o2d).collect::<Vec<_>>().windows(2).map(|w| w[0].distance(w[1])).sum::<f64>()).sum();
    after.solids().len() == before.solids().len() && v1 > 1e-9 && (v1 - v0).abs() <= 4.0 * length * size * size + 1e-6 * v0
}

/// The edge's two faces, the one a chamfer's first distance runs along first:
/// the flat one if only one is flat, else the larger. (Matched by geometry:
/// a face holds the edge if one of its edges has the same middle.)
fn edge_faces(shape: &Shape, edge: &Edge) -> anyhow::Result<(Face, Face)> {
    let mid = |e: &Edge| polyline_mid(&e.approximation_segments().map(o2d).collect::<Vec<_>>()).unwrap_or_default();
    let m = mid(edge);
    let mut faces: Vec<Face> = shape.faces().filter(|f| f.edges().any(|e| mid(&e).distance(m) < 1e-6)).collect();
    anyhow::ensure!(faces.len() == 2, "an uneven chamfer needs an edge between exactly two faces (found {})", faces.len());
    let flat = |f: &Face| f.surface_kind() == "Geom_Plane";
    let first_is_0 = match (flat(&faces[0]), flat(&faces[1])) {
        (true, false) => true,
        (false, true) => false,
        _ => faces[0].surface_area() >= faces[1].surface_area(),
    };
    let b = faces.pop().unwrap();
    let a = faces.pop().unwrap();
    Ok(if first_is_0 { (a, b) } else { (b, a) })
}

/// Distance from `p` to a polyline.
fn polyline_distance(pts: &[DVec3], p: DVec3) -> f64 {
    pts.windows(2)
        .map(|w| {
            let ab = w[1] - w[0];
            let t = ((p - w[0]).dot(ab) / ab.length_squared().max(1e-18)).clamp(0.0, 1.0);
            p.distance(w[0] + ab * t)
        })
        .fold(f64::MAX, f64::min)
}

/// Halfway along a polyline by length (a straight edge's polyline is just
/// its two ends, which other edges share).
pub fn polyline_mid(pts: &[DVec3]) -> Option<DVec3> {
    let total: f64 = pts.windows(2).map(|w| w[0].distance(w[1])).sum();
    let mut left = total / 2.0;
    for w in pts.windows(2) {
        let len = w[0].distance(w[1]);
        if len >= left && len > 0.0 {
            return Some(w[0].lerp(w[1], left / len));
        }
        left -= len;
    }
    pts.first().copied()
}

/// The shape's edges nearest each reference point (one per point). An edge
/// the base no longer has is an error rather than a silent miss.
fn find_edges(shape: &Shape, refs: &[DVec3]) -> anyhow::Result<Vec<Edge>> {
    anyhow::ensure!(!refs.is_empty(), "no edges picked");
    let all: Vec<(Vec<DVec3>, Edge)> = shape
        .edges()
        .map(|e| (e.approximation_segments().map(o2d).collect::<Vec<_>>(), e))
        .filter(|(p, _)| p.len() >= 2)
        .collect();
    let mut used: Vec<usize> = Vec::new();
    for r in refs {
        // The polylines are rough (their chords sit up to 0.1 off a curved
        // edge, and differ once the solid is moved or turned), so they only
        // shortlist: the exact distance to each close edge decides.
        // Points saved earlier sit on those rough polylines (a chord's middle
        // can be a few thousandths off the true edge), so allow 0.02: an edge
        // that's really gone leaves its nearest neighbour much further off.
        let (k, d) = all
            .iter()
            .enumerate()
            .filter(|(_, (pts, _))| polyline_distance(pts, *r) < 0.25)
            .map(|(k, (pts, e))| (k, e.kerf_distance_to(o(*r)).min(polyline_distance(pts, *r))))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or_else(|| anyhow!("an edge picked earlier isn't there anymore"))?;
        anyhow::ensure!(d < 0.02, "an edge picked earlier isn't there anymore (nearest is {d:.3} away)");
        // Each edge appears twice in the explorer (once per face); add it once.
        let key = polyline_mid(&all[k].0).unwrap_or_default();
        if !used.iter().any(|&u| polyline_mid(&all[u].0).unwrap_or_default().distance(key) < 1e-6) {
            used.push(k);
        }
    }
    let mut all: Vec<Option<Edge>> = all.into_iter().map(|(_, e)| Some(e)).collect();
    Ok(used.into_iter().filter_map(|k| all[k].take()).collect())
}

/// Snap rough points to the solid's nearest edges, returning a point on each
/// (the edge's middle), within `within` of the given point.
pub fn snap_to_edges(recipe: &SolidRecipe, pts: &[DVec3], within: f64) -> anyhow::Result<Vec<DVec3>> {
    let shape = build(recipe)?;
    let polys: Vec<Vec<DVec3>> = unique_edges(&shape, matches!(recipe, SolidRecipe::Boolean { .. }))
        .into_iter()
        .map(|e| e.into_iter().map(|p| DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64)).collect())
        .collect();
    pts.iter()
        .map(|p| {
            let (d, mid) = polys
                .iter()
                .map(|e| (polyline_distance(e, *p), polyline_mid(e)))
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .ok_or_else(|| anyhow!("the solid has no edges"))?;
            anyhow::ensure!(d <= within, "no edge within {within} of {:?} (nearest is {d:.2} away)", p.to_array());
            mid.ok_or_else(|| anyhow!("empty edge"))
        })
        .collect()
}

/// One position of a swing check: the angle (degrees), how much the moving
/// solid overlaps the fixed ones there (mm³, 0 when clear) and the gap
/// between them (0 when they touch or overlap).
#[derive(Debug, Clone, Copy)]
pub struct SwingStep {
    pub angle: f64,
    pub overlap: f64,
    pub gap: f64,
}

/// Turn `moving` about the line through `a` and `b` (right-handed, degrees)
/// to each angle, and measure it against the `fixed` solids: overlap volume
/// and the smallest gap. The solids are built once and turned exactly, so
/// fillets and every other feature come along.
pub fn swing(moving: &SolidRecipe, fixed: &[SolidRecipe], a: DVec3, b: DVec3, angles: &[f64]) -> anyhow::Result<Vec<SwingStep>> {
    let dir = (b - a).try_normalize().ok_or_else(|| anyhow!("the two axis points are the same"))?;
    let m = build(moving)?;
    let fixed = fixed.iter().map(build).collect::<anyhow::Result<Vec<_>>>()?;
    anyhow::ensure!(!fixed.is_empty(), "give at least one solid to check against");
    let others = if fixed.len() == 1 { fixed[0].share() } else { Shape::from(Compound::from_shapes(&fixed)) };
    angles
        .iter()
        .map(|&deg| {
            let turned = m.kerf_rotated(o(a), o(dir), deg.to_radians()).ok_or_else(|| anyhow!("couldn't turn the solid to {deg}°"))?;
            let gap = turned.kerf_distance(&others).ok_or_else(|| anyhow!("couldn't measure the gap at {deg}°"))?;
            let overlap = if gap > 1e-7 {
                0.0
            } else {
                turned.try_boolean_many(2, &fixed.iter().map(|f| f.share()).collect::<Vec<_>>()).map(|s| s.volume().max(0.0)).unwrap_or(0.0)
            };
            Ok(SwingStep { angle: deg, overlap, gap })
        })
        .collect()
}

/// A solid's real faces and edges, for `kerf inspect`: what each face is
/// (plane, cylinder...), where it is and which way it faces; each edge's
/// kind, ends, length and radius. Plus overall size and volume.
pub fn inspect(recipe: &SolidRecipe) -> anyhow::Result<serde_json::Value> {
    use serde_json::json;
    let r3 = |p: DVec3| [p.x, p.y, p.z].map(|v| (v * 1000.0).round() / 1000.0 + 0.0);
    let shape = build(recipe)?;
    let t = tessellate_with(&shape, 0.01, matches!(recipe, SolidRecipe::Boolean { .. }))?;
    let kind = |k: &str| {
        match k {
            "Geom_Plane" => "plane",
            "Geom_CylindricalSurface" => "cylinder",
            "Geom_ConicalSurface" => "cone",
            "Geom_SphericalSurface" => "sphere",
            "Geom_ToroidalSurface" => "torus",
            "Geom_SurfaceOfRevolution" => "revolved",
            "Geom_SurfaceOfLinearExtrusion" => "extruded",
            "Geom_BSplineSurface" => "freeform",
            _ => "other",
        }
        .to_string()
    };
    let faces: Vec<_> = shape
        .faces()
        .enumerate()
        .map(|(i, f)| {
            let k = kind(&f.surface_kind());
            let mut v = json!({ "face": i + 1, "kind": k, "center": r3(o2d(f.center_of_mass())), "area": (f.surface_area() * 1000.0).round() / 1000.0 });
            // Only planes: a round face's center of mass is off the surface (a
            // hole wall's is on its axis), where OCC's projection throws.
            if k == "plane" {
                if let Some(n) = f.try_normal_at(f.center_of_mass()) {
                    v["normal"] = json!(r3(o2d(n).normalize_or_zero()));
                }
            }
            v
        })
        .collect();
    let edges: Vec<_> = t
        .edges
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let pts: Vec<DVec3> = e.iter().map(|p| DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64)).collect();
            let length: f64 = pts.windows(2).map(|w| w[0].distance(w[1])).sum();
            let closed = pts.len() > 2 && pts[0].distance(*pts.last().unwrap()) < 1e-6;
            // Circular if every point is on one circle (and so are the segment middles).
            let radius = (pts.len() >= 8)
                .then(|| {
                    let n = pts.len();
                    let f = crate::geom::arc_frame(pts[0], pts[n / 3], pts[2 * n / 3])?;
                    let on = |p: DVec3, tol: f64| (p.distance(f.center) - f.radius).abs() < tol;
                    (pts.iter().all(|p| on(*p, 1e-3 * f.radius.max(1.0))) && pts.windows(2).all(|w| on((w[0] + w[1]) * 0.5, (0.02 * f.radius).max(0.02))))
                        .then_some((f.radius, f.center))
                })
                .flatten();
            let mut v = json!({
                "edge": i + 1,
                "kind": if radius.is_some() { if closed { "circle" } else { "arc" } } else if pts.len() == 2 { "line" } else { "curve" },
                "start": r3(pts[0]),
                "end": r3(*pts.last().unwrap()),
                "middle": r3(polyline_mid(&pts).unwrap_or_default()),
                "length": (length * 1000.0).round() / 1000.0,
            });
            if let Some((r, c)) = radius {
                v["radius"] = json!((r * 1000.0).round() / 1000.0);
                v["center"] = json!(r3(c));
            }
            v
        })
        .collect();
    Ok(json!({
        "bbox": { "min": t.min, "max": t.max },
        "size": [t.max[0] - t.min[0], t.max[1] - t.min[1], t.max[2] - t.min[2]],
        "volume": (shape.volume() * 1000.0).round() / 1000.0,
        "faces": faces,
        "edges": edges,
    }))
}

fn o2d(v: OVec3) -> DVec3 {
    DVec3::new(v.x, v.y, v.z)
}

/// The separate solids a boolean recipe (without a piece) leaves, as
/// centroids. More than one means the result fell apart.
pub fn boolean_pieces(recipe: &SolidRecipe) -> anyhow::Result<Vec<DVec3>> {
    let shape = boolean_raw(recipe)?;
    Ok(shape.solids().iter().map(|s| o2d(s.volume_centroid())).collect())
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
    cached(0, recipe, || build_uncached(recipe))
}

fn build_uncached(recipe: &SolidRecipe) -> anyhow::Result<Shape> {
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
                // The failed attempt leaves coarse edge polygons on the
                // topology both share; wipe them so the next mesh is fresh.
                shape.clean_mesh();
                Ok(shape)
            }
        }
        SolidRecipe::Ellipsoid { center, axes } => {
            anyhow::ensure!(axes.iter().all(|a| a.length() > 1e-9), "ellipsoid radii must be positive");
            // A unit sphere mapped onto the three semi-axes.
            let unit = build(&SolidRecipe::Sphere { center: DVec3::ZERO, radius: 1.0 })?;
            let rows = [0, 1, 2].map(|r| [axes[0][r], axes[1][r], axes[2][r], center[r]]);
            unit.try_general_transform(rows).ok_or_else(|| anyhow!("couldn't build that ellipsoid"))
        }
        SolidRecipe::Fillet { base, edges, radius } => {
            anyhow::ensure!(*radius > 0.0, "fillet radius must be positive");
            let shape = build(base)?;
            let picked = find_edges(&shape, edges)?;
            shape
                .try_fillet_edges(*radius, &picked)
                .filter(|r| sane_finish(&shape, r, &picked, *radius))
                .ok_or_else(|| anyhow!("a {radius} radius doesn't fit those edges (try smaller)"))
        }
        SolidRecipe::Chamfer { base, edges, distance, distance2 } => {
            anyhow::ensure!(*distance > 0.0 && distance2.is_none_or(|d| d > 0.0), "chamfer distance must be positive");
            let shape = build(base)?;
            let picked = find_edges(&shape, edges)?;
            let size = distance.max(distance2.unwrap_or(0.0));
            let what = match distance2 {
                Some(d2) => format!("a {distance} x {d2} chamfer"),
                None => format!("a {distance} chamfer"),
            };
            let result = match distance2 {
                Some(d2) if (d2 - distance).abs() > 1e-12 => {
                    let faces = picked.iter().map(|e| edge_faces(&shape, e)).collect::<anyhow::Result<Vec<_>>>()?;
                    let pairs: Vec<(&Edge, &Face)> = picked.iter().zip(&faces).map(|(e, f)| (e, &f.0)).collect();
                    shape.try_chamfer_two_distances(*distance, *d2, &pairs)
                }
                _ => shape.try_chamfer_edges(*distance, &picked),
            };
            result.filter(|r| sane_finish(&shape, r, &picked, size)).ok_or_else(|| anyhow!("{what} doesn't fit those edges (try smaller)"))
        }
        SolidRecipe::Wrap { profile, center, axis, front, side, radius, depth, angle, left } => {
            let f = crate::wrap::Frame { center: *center, axis: *axis, front: *front, side: *side, radius: *radius, start: 0.0, across: *side };
            let f = match left {
                Some(l) => crate::wrap::Frame { start: *l, ..f },
                None => f.starting_at(profile),
            }
            .turned(*angle);
            anyhow::ensure!(profile.is_closed(), "wrap needs a closed shape to make a solid (or choose curve)");
            anyhow::ensure!(*depth > 0.0, "the wrap depth must be positive");
            crate::wrap::check(profile, &f).map_err(|e| anyhow!(e))?;
            // From the circle's radius to `depth` in from it, built
            // from exact curves on the two cylinders.
            let outer = *radius;
            let inner = (radius - depth).max(0.02 * radius);
            let f = f.away_from_seam(profile);
            let frame = [center.x, center.y, center.z, axis.x, axis.y, axis.z, f.front.x, f.front.y, f.front.z];
            let mut segs = crate::wrap::surface_pieces(profile, &f);
            // The kernel's cylinder turns from front toward axis × front; a
            // mirrored wrap turns the other way, so its angles flip.
            if f.side.dot(axis.cross(f.front)) < 0.0 {
                crate::wrap::flip_angles(&mut segs);
            }
            Shape::try_wrap(&frame, outer, inner, &segs).ok_or_else(|| anyhow!("couldn't build the wrapped solid"))
        }
        SolidRecipe::WrapOutline { profile, outline, axis, front, across, depth, shift, left } => {
            anyhow::ensure!(profile.is_closed(), "wrap needs a closed shape to make a solid (or choose curve)");
            anyhow::ensure!(*depth > 0.0, "the wrap depth must be positive");
            let o = crate::wrap::Outline::new(outline, *axis, *front, *across, *shift).map_err(|e| anyhow!(e))?;
            let f = o.drawing_frame(*across, *left, profile);
            crate::wrap::check_outline(profile, &f, o.perimeter()).map_err(|e| anyhow!(e))?;
            let segs = crate::wrap::surface_pieces(profile, &f);
            let (lo, hi) = crate::wrap::span(profile, &f);
            let walls = o.walls(lo, hi, *depth);
            Shape::try_wrap_walls(&walls, &segs).ok_or_else(|| anyhow!("couldn't build the wrapped solid"))
        }
        SolidRecipe::Group { parts } => {
            anyhow::ensure!(!parts.is_empty(), "an empty group");
            let shapes = parts.iter().map(build).collect::<anyhow::Result<Vec<_>>>()?;
            Ok(Shape::from(Compound::from_shapes(&shapes)))
        }
        SolidRecipe::Array { count, axis, .. } => {
            anyhow::ensure!(*count >= 1, "an array needs at least one copy");
            anyhow::ensure!(axis.length() > 1e-12, "an array needs an axis");
            let shapes = recipe.array_copies().iter().map(build).collect::<anyhow::Result<Vec<_>>>()?;
            Ok(Shape::from(Compound::from_shapes(&shapes)))
        }
        SolidRecipe::Pipe { path, radius, end_radius, cap } => {
            let r0 = *radius;
            let r1 = if path.is_closed() { r0 } else { end_radius.unwrap_or(r0) };
            anyhow::ensure!(r0 > 0.0 && r1 > 0.0, "pipe radius must be positive");
            // A taper can't take OCC's elbows at sharp corners (the tube
            // comes out unusable), so bend the path there instead, like
            // bent tubing: 1.5 x the radius where the sides allow.
            let tapered = !path.is_closed() && (r1 - r0).abs() > 1e-12;
            let smoothed;
            let path = if tapered && !crate::curves::corners(path).is_empty() {
                smoothed = bend_corners(path, 1.5 * r0.max(r1));
                &smoothed
            } else {
                path
            };
            let pts = path.sample(0.001);
            anyhow::ensure!(pts.len() >= 2, "the path is too short");
            let start = pts[0];
            let (tangent, end_dir) = end_tangents(path).ok_or_else(|| anyhow!("the path is too short"))?;
            // Fatter than the tightest bend, the tube folds through itself
            // (OCC still reports success), so refuse.
            let bend = tightest_bend(path);
            anyhow::ensure!(r0.max(r1) < bend * 0.999, "a {} radius is too big for the tightest bend in that curve (radius {bend:.3}); try smaller", r0.max(r1));
            let spine = curve_wire(path);
            let profile = curve_wire(&Curve::Circle { center: start, normal: tangent, radius: r0 });
            let end = *pts.last().unwrap();
            // A taper blends a start circle into an end circle, evenly along
            // the length (a scaling law follows the curve's parameter, uneven
            // on pen curves, and leaves a tube booleans choke on). Round
            // elbows at sharp corners; failing that mitred, then OCC's own.
            let end_profile = curve_wire(&Curve::Circle { center: end, normal: end_dir, radius: r1 });
            let tube = (0..3)
                .find_map(|corners| {
                    let s = if tapered { spine.kerf_pipe_sections(&profile, &end_profile, corners) } else { spine.kerf_pipe(&profile, 1.0, 1.0, corners) };
                    s.filter(|s| s.volume() > 1e-9)
                })
                .ok_or_else(|| anyhow!("couldn't sweep a pipe that size along that curve (try a smaller radius)"))?;
            if path.is_closed() || *cap == crate::doc::PipeCap::Flat {
                return Ok(tube);
            }
            // Round ends: a dome on each end face, meeting the side
            // tangentially even when the pipe tapers (a plain ball would
            // leave a crease, and only touch a shrinking end along its rim,
            // which OCC's booleans can't take).
            let length: f64 = pts.windows(2).map(|w| w[0].distance(w[1])).sum();
            let taper = (r1 - r0) / length.max(1e-9);
            let start_dome = pipe_dome(start, -tangent, r0, taper)?;
            let end_dome = pipe_dome(end, end_dir, r1, -taper)?;
            let shape = tube
                .try_boolean_many(0, &[start_dome.share(), end_dome.share()])
                .unwrap_or_else(|| tube.union(&start_dome).shape.union(&end_dome).shape);
            anyhow::ensure!(shape.solids().len() == 1, "couldn't round the ends of that pipe");
            Ok(shape.clean())
        }
        SolidRecipe::Sweep { path, sections, at, up, smooth } => {
            anyhow::ensure!(!sections.is_empty() && sections.len() == at.len(), "a sweep needs a section and its place on the path");
            anyhow::ensure!(sections.iter().all(|c| c.is_closed()), "sweep sections must be closed curves");
            let fail = || anyhow!("couldn't sweep those sections along that path (sections too big for a bend, or too different to blend?)");
            // Round elbows at sharp corners; failing that mitred, then OCC's own.
            let sweep = |spine: &Curve, secs: &[&Curve], at: &[DVec3]| {
                let spine = curve_wire(spine);
                let wires: Vec<Wire> = secs.iter().map(|c| curve_wire(c)).collect();
                let at: Vec<_> = at.iter().map(|p| o(*p)).collect();
                (0..3).find_map(|corners| spine.kerf_sweep(&wires, &at, up.map(o), corners).filter(|s| s.volume() > 1e-9))
            };
            let n = sections.len();
            if *smooth || n == 1 {
                return sweep(path, &sections.iter().collect::<Vec<_>>(), at).ok_or_else(fail);
            }
            // Span by span: each pair of neighbouring sections blended on its
            // own (exact at both), then the spans joined at their shared faces.
            let segs = crate::curves::segments(path);
            let params: Vec<f64> = at.iter().map(|p| crate::curves::closest_param(&segs, *p)).collect();
            let spans = if path.is_closed() { n } else { n - 1 };
            let mut pieces = Vec::with_capacity(spans);
            for k in 0..spans {
                let (a, b) = (params[k], params[(k + 1) % n]);
                let piece = sub_path(&segs, a, b).ok_or_else(|| anyhow!("two sweep sections sit at the same place on the path"))?;
                let (s0, s1) = (&sections[k], &sections[(k + 1) % n]);
                pieces.push(sweep(&piece, &[s0, s1], &[at[k], at[(k + 1) % n]]).ok_or_else(fail)?);
            }
            let first = pieces.remove(0);
            let shape = if pieces.is_empty() { first } else { first.try_boolean_many_with(0, &pieces, 0.0, true).ok_or_else(fail)?.clean() };
            anyhow::ensure!(shape.solids().len() == 1, "the sweep's spans didn't join into one solid");
            Ok(shape)
        }
        SolidRecipe::Loft { sections } => {
            anyhow::ensure!(sections.len() >= 2, "a loft needs at least two sections");
            anyhow::ensure!(sections.iter().all(|c| c.is_closed()), "loft sections must be closed curves");
            let wires: Vec<Wire> = sections.iter().map(curve_wire).collect();
            Shape::try_loft(wires.iter())
                .filter(|s| s.volume() > 1e-9)
                .ok_or_else(|| anyhow!("couldn't loft through those sections (do they cross, or twist?)"))
        }
        SolidRecipe::Imported { brep, xform } => {
            let shape = brep_from_text(brep)?;
            if crate::doc::is_identity_rows(xform) {
                Ok(shape)
            } else {
                shape.try_similar_transform(*xform).ok_or_else(|| anyhow!("couldn't place that imported solid"))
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
        isos: isocurves(&mesh),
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

/// Isocurves: lines of constant surface parameter on curved faces, at
/// fixed spacing in the surface's own parameters so they're even and
/// consistent (every face cut from the same sphere gets the same lines).
/// Around an axis (cylinders, cones, spheres, tori, revolves) every 90°,
/// so two full crosses; spheres also get the equator, tori the inner and
/// outer rings of the tube.
/// Planes and freeform faces get none; their edges and outline show them.
fn isocurves(mesh: &opencascade::mesh::Mesh) -> Vec<[[f32; 3]; 2]> {
    use std::f64::consts::{FRAC_PI_2, PI};
    let steps: Vec<[Option<f64>; 2]> = mesh
        .face_kinds
        .iter()
        .map(|k| match k.as_str() {
            // Sphere latitude runs -90..90°: every 90° leaves the equator (the poles are points).
            "Geom_SphericalSurface" => [Some(FRAC_PI_2), Some(FRAC_PI_2)],
            "Geom_ToroidalSurface" => [Some(FRAC_PI_2), Some(PI)],
            "Geom_CylindricalSurface" | "Geom_ConicalSurface" | "Geom_SurfaceOfRevolution" => [Some(FRAC_PI_2), None],
            _ => [None, None],
        })
        .collect();
    // Faces turning around an axis: lines of constant angle lie in flat
    // planes through the axis, so cut each triangle with that plane exactly
    // (interpolating the angle along a triangle edge would wobble).
    let frames: Vec<Option<AxisFrame>> = (0..mesh.face_kinds.len())
        .map(|fi| if steps[fi][0].is_some() { AxisFrame::fit(mesh, fi) } else { None })
        .collect();
    // Points on the axis (a sphere's poles, a cone's tip) have every angle
    // at once, but the mesh gives each copy some arbitrary one, which bends
    // lines into hooks. They're wildcards for the angle (see below).
    let on_axis: Vec<bool> = (0..mesh.vertices.len())
        .map(|i| frames[mesh.face_ids[i]].as_ref().is_some_and(|fr| fr.radius(mesh.vertices[i]) < 1e-6))
        .collect();
    let mut out = Vec::new();
    for tri in mesh.indices.chunks_exact(3) {
        let Some(face_steps) = steps.get(mesh.face_ids[tri[0]]) else { continue };
        for (axis, step) in face_steps.iter().enumerate() {
            let Some(step) = *step else { continue };
            let val = |k: usize| if axis == 0 { mesh.raw_uvs[tri[k]].x } else { mesh.raw_uvs[tri[k]].y };
            let mut vals = [val(0), val(1), val(2)];
            // A tip takes whatever angle is asked of it, so each line runs
            // straight into the tip.
            let mut wild = None;
            if axis == 0 {
                for k in 0..3 {
                    if on_axis[tri[k]] {
                        wild = Some(k);
                        vals[k] = (vals[(k + 1) % 3] + vals[(k + 2) % 3]) / 2.0;
                    }
                }
            }
            let (lo, hi) = (vals.iter().cloned().fold(f64::MAX, f64::min), vals.iter().cloned().fold(f64::MIN, f64::max));
            let first = (lo / step - 1e-9).ceil() as i64;
            let last = (hi / step + 1e-9).floor() as i64;
            for i in first..=last {
                let c = i as f64 * step;
                // Same rule as silhouettes: zero counts as "above", so a line
                // running along a triangle edge is drawn once, not twice.
                let mut g = vals.map(|x| if (x - c).abs() < 1e-9 { 0.0 } else { x - c });
                if let Some(k) = wild {
                    g[k] = 0.0;
                }
                let side = g.map(|x| x >= 0.0);
                if side[0] == side[1] && side[1] == side[2] {
                    continue;
                }
                let mut pts = Vec::with_capacity(2);
                for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                    if side[a] != side[b] {
                        let (pa, pb) = (mesh.vertices[tri[a]], mesh.vertices[tri[b]]);
                        let frame = if axis == 0 { frames[mesh.face_ids[tri[0]]].as_ref() } else { None };
                        let t = frame.and_then(|fr| fr.crossing(pa, pb, c)).unwrap_or(g[a] / (g[a] - g[b]));
                        pts.push(f(pa + (pb - pa) * t));
                    }
                }
                if let [a, b] = pts[..] {
                    if a != b {
                        out.push([a, b]);
                    }
                }
            }
        }
    }
    out
}

/// A face's axis of rotation, found from a ring of mesh points at one
/// height (same v), and how its angle parameter u maps to the angle
/// measured around that axis.
struct AxisFrame {
    center: OVec3,
    e1: OVec3,
    e2: OVec3,
    /// u = u0 + sign * (angle - angle0)
    u0: f64,
    angle0: f64,
    sign: f64,
}

impl AxisFrame {
    fn fit(mesh: &opencascade::mesh::Mesh, face: usize) -> Option<Self> {
        let mut rows: std::collections::HashMap<i64, Vec<usize>> = Default::default();
        for (i, &fi) in mesh.face_ids.iter().enumerate() {
            if fi == face {
                rows.entry((mesh.raw_uvs[i].y * 1e6).round() as i64).or_default().push(i);
            }
        }
        let mut rows: Vec<Vec<usize>> = rows.into_values().filter(|r| r.len() >= 3).collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.len()));
        for row in rows {
            let u = |i: usize| mesh.raw_uvs[i].x;
            let a = *row.iter().min_by(|x, y| u(**x).total_cmp(&u(**y)))?;
            let last = *row.iter().max_by(|x, y| u(**x).total_cmp(&u(**y)))?;
            let spread = u(last) - u(a);
            if spread < 0.3 {
                continue;
            }
            // B and C about a quarter and half turn past A (or a third and
            // two thirds of a shorter arc): well apart, and never the full
            // turn's end, which is A again.
            let near = |want: f64| *row.iter().min_by(|x, y| (u(**x) - want).abs().total_cmp(&(u(**y) - want).abs())).unwrap();
            let b = near(u(a) + (spread / 3.0).min(1.5));
            let c = near(u(a) + (2.0 * spread / 3.0).min(3.0));
            let (pa, pb, pc) = (mesh.vertices[a], mesh.vertices[b], mesh.vertices[c]);
            let n = (pb - pa).cross(pc - pa);
            if n.length() < 1e-9 {
                continue;
            }
            // Circumcenter of A, B, C.
            let (ab, ac) = (pb - pa, pc - pa);
            let center = pa + (n.cross(ab) * ac.length_squared() + ac.cross(n) * ab.length_squared()) / (2.0 * n.length_squared());
            let axis = n.normalize();
            let e1 = (pa - center).normalize();
            let e2 = axis.cross(e1);
            let ang = |p: OVec3| (p - center).dot(e2).atan2((p - center).dot(e1));
            let d = ang(pb) - ang(pa);
            let d = (d + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
            let sign = if d * (u(b) - u(a)) >= 0.0 { 1.0 } else { -1.0 };
            return Some(Self { center, e1, e2, u0: u(a), angle0: ang(pa), sign });
        }
        None
    }

    /// Distance from the axis.
    fn radius(&self, p: OVec3) -> f64 {
        let d = p - self.center;
        (d.dot(self.e1).powi(2) + d.dot(self.e2).powi(2)).sqrt()
    }

    /// Where the segment pa-pb crosses the half-plane at parameter `u`.
    fn crossing(&self, pa: OVec3, pb: OVec3, u: f64) -> Option<f64> {
        let ang = self.angle0 + self.sign * (u - self.u0);
        let dir = (ang.cos(), ang.sin());
        let q = |p: OVec3| ((p - self.center).dot(self.e1), (p - self.center).dot(self.e2));
        let (qa, qb) = (q(pa), q(pb));
        let cross = |x: (f64, f64), y: (f64, f64)| x.0 * y.1 - x.1 * y.0;
        let den = cross((qa.0 - qb.0, qa.1 - qb.1), dir);
        if den.abs() < 1e-12 {
            return None;
        }
        let t = cross(qa, dir) / den;
        (-1e-6..=1.0 + 1e-6).contains(&t).then(|| t.clamp(0.0, 1.0))
    }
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
                // parameterization), so normalize before comparing. A point
                // that won't project counts as a real edge (kept).
                let n = |v: OVec3| DVec3::new(v.x, v.y, v.z).normalize_or_zero();
                match (faces[a].try_normal_at(o(*p)), faces[b].try_normal_at(o(*p))) {
                    (Some(na), Some(nb)) => n(na).dot(n(nb)).abs() > 0.9999,
                    _ => false,
                }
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
    let hide_smooth = |r: &SolidRecipe| matches!(r, SolidRecipe::Boolean { .. } | SolidRecipe::Pipe { .. } | SolidRecipe::Sweep { .. } | SolidRecipe::Loft { .. });
    let smooth = match recipe {
        SolidRecipe::Array { base, .. } => hide_smooth(base),
        SolidRecipe::Group { parts } => parts.iter().any(|p| hide_smooth(p) || matches!(p, SolidRecipe::Array { base, .. } if hide_smooth(base))),
        r => hide_smooth(r),
    };
    let mut t = tessellate_with(&shape, 0.01, smooth)?;
    // An ellipsoid's surface is a B-spline whose parameters aren't angles, so
    // draw its isocurves from the shape: the three ellipses in its main
    // planes (equator and two meridians), like a sphere's two crosses.
    if let SolidRecipe::Ellipsoid { center, axes } = recipe {
        t.isos.clear();
        for (i, j) in [(0, 1), (0, 2), (1, 2)] {
            let e = crate::geom::ellipse(*center, axes[i].cross(axes[j]), axes[i], axes[j].length());
            let pts = e.sample(0.005);
            t.isos.extend(pts.windows(2).map(|w| [f(o(w[0])), f(o(w[1]))]));
        }
    }
    Ok(t)
}

/// Export every solid in the document. Format from the extension: .step/.stp or .stl.
/// In a STEP, each solid is its own part named like the object.
pub fn export(doc: &Document, path: &Path) -> anyhow::Result<usize> {
    let named: Vec<(Shape, String)> = doc
        .objects
        .iter()
        .filter_map(|o| match &o.kind {
            ObjectKind::Solid { recipe } => Some(build(recipe).with_context(|| format!("building {}", o.name)).map(|s| (s, o.name.clone()))),
            _ => None,
        })
        .collect::<anyhow::Result<_>>()?;
    if named.is_empty() {
        bail!("no solids to export");
    }
    let shapes: Vec<&Shape> = named.iter().map(|(s, _)| s).collect();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "step" | "stp" => Shape::write_all_step_named(named.iter().map(|(s, n)| (s, n.clone())), path).map_err(|e| anyhow!("{e}"))?,
        "stl" => Shape::from(Compound::from_shapes(&shapes))
            .write_stl_with_tolerance(path, 0.01)
            .map_err(|e| anyhow!("{e}"))?,
        _ => bail!("unknown export format `.{ext}` (use .step or .stl)"),
    }
    Ok(shapes.len())
}

#[cfg(test)]
mod tests {

    #[test]
    fn swing_finds_hits_and_gaps() {
        use glam::DVec3;
        // A 10 x 10 x 1 lid hinged along its edge x = 0 (z 5), beside a block
        // 4.5 tall: folded over (180°) it lands in the block, up it clears.
        let lid = SolidRecipe::Extrude {
            profile: Curve::Polyline { points: vec![DVec3::new(0.0, 0.0, 5.0), DVec3::new(10.0, 0.0, 5.0), DVec3::new(10.0, 10.0, 5.0), DVec3::new(0.0, 10.0, 5.0)], closed: true },
            holes: vec![],
            direction: DVec3::new(0.0, 0.0, 1.0),
        };
        let block = SolidRecipe::Extrude {
            profile: Curve::Polyline { points: vec![DVec3::new(-10.0, 0.0, 0.0), DVec3::new(-1.0, 0.0, 0.0), DVec3::new(-1.0, 10.0, 0.0), DVec3::new(-10.0, 10.0, 0.0)], closed: true },
            holes: vec![],
            direction: DVec3::new(0.0, 0.0, 4.5),
        };
        let (a, b) = (DVec3::new(0.0, 0.0, 5.0), DVec3::new(0.0, 10.0, 5.0));
        let s = swing(&lid, &[block], a, b, &[0.0, 90.0, 180.0, -90.0]).unwrap();
        assert!(s[0].overlap == 0.0 && (s[0].gap - 1.25f64.sqrt()).abs() < 1e-6, "{:?}", s[0]);
        assert!(s[2].overlap > 1.0, "folded over onto the block: {:?}", s[2]);
        assert!(s[3].overlap == 0.0 && (s[3].gap - 0.5).abs() < 1e-6, "raised, 0.5 above the block: {:?}", s[3]);
    }

    use super::*;

    #[test]
    fn nearly_closed_outline_meshes_as_a_clean_box() {
        // Like a letter from an SVG export: the last point stops 0.0006 short
        // of the first. That sliver edge used to leave a side face that
        // wouldn't mesh (and stalled cutting many such letters at once).
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        let profile = Curve::Polyline { points: vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 5.0), v(10.0, 5.0002), v(0.0, 5.0), v(0.0, 0.0006)], closed: true };
        let t = tessellate_recipe(&SolidRecipe::Extrude { profile, holes: vec![], direction: DVec3::Z * 0.02 }).unwrap();
        assert_eq!(t.edges.len(), 12);
        assert!(!t.indices.is_empty());
    }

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
    fn cone_isocurves_are_straight() {
        // Lines every 90° around the axis at (24, 8): each lies in the plane
        // x = 24 or y = 8, all the way to the tip.
        let r = SolidRecipe::Cone { base: DVec3::new(24.0, 8.0, 0.0), axis: DVec3::Z * 12.0, base_radius: 6.0, top_radius: 0.0 };
        let t = tessellate_recipe(&r).unwrap();
        assert!(!t.isos.is_empty());
        let worst = t.isos.iter().flatten().map(|p| (p[0] as f64 - 24.0).abs().min((p[1] as f64 - 8.0).abs())).fold(0.0, f64::max);
        assert!(worst < 1e-3, "isocurve strays {worst} from its plane");
    }

    #[test]
    fn ellipsoid_isocurves_lie_in_its_main_planes() {
        let r = SolidRecipe::Ellipsoid { center: DVec3::ZERO, axes: [DVec3::X * 10.0, DVec3::Y * 6.0, DVec3::Z * 4.0] };
        let t = tessellate_recipe(&r).unwrap();
        assert!(!t.isos.is_empty());
        // Every iso point is on one of the planes x=0, y=0 or z=0, and on the surface.
        for p in t.isos.iter().flatten() {
            let (x, y, z) = (p[0] as f64, p[1] as f64, p[2] as f64);
            assert!(x.abs().min(y.abs()).min(z.abs()) < 1e-4, "{p:?}");
            assert!(((x / 10.0).powi(2) + (y / 6.0).powi(2) + (z / 4.0).powi(2) - 1.0).abs() < 1e-4, "{p:?}");
        }
    }

    #[test]
    fn booleans_in_one_pass_match_one_at_a_time() {
        use crate::doc::BoolOp;
        let cube = |x: f64, y: f64, z: f64, s: f64| {
            let v = |a: f64, b: f64| DVec3::new(a, b, z);
            SolidRecipe::Extrude {
                profile: Curve::Polyline { points: vec![v(x, y), v(x + s, y), v(x + s, y + s), v(x, y + s)], closed: true },
                holes: vec![],
                direction: DVec3::Z * s,
            }
        };
        let boolean = |operation, target: SolidRecipe, tools: Vec<SolidRecipe>| SolidRecipe::Boolean { operation, target: Box::new(target), tools, piece: None };
        let vol = |r: &SolidRecipe| build(r).unwrap().volume();
        // Three holes subtracted one by one (nested) and all at once agree.
        let holes = [cube(1.0, 1.0, -1.0, 2.0), cube(5.0, 1.0, -1.0, 2.0), cube(1.0, 5.0, -1.0, 2.0)];
        let plate = SolidRecipe::Extrude {
            profile: Curve::Polyline { points: vec![DVec3::ZERO, DVec3::X * 10.0, DVec3::new(10.0, 10.0, 0.0), DVec3::Y * 10.0], closed: true },
            holes: vec![],
            direction: DVec3::Z,
        };
        let nested = holes.iter().fold(plate.clone(), |acc, h| boolean(BoolOp::Subtract, acc, vec![h.clone()]));
        let flat = boolean(BoolOp::Subtract, plate, holes.to_vec());
        assert!((vol(&nested) - (100.0 - 12.0)).abs() < 1e-6 && (vol(&flat) - vol(&nested)).abs() < 1e-6);
        // Overlapping cubes unioned in one pass: pair overlaps 4, 4 and 2,
        // all three share 2, so 24 - 10 + 2.
        let u = boolean(BoolOp::Union, cube(0.0, 0.0, 0.0, 2.0), vec![cube(1.0, 0.0, 0.0, 2.0), cube(0.0, 1.0, 0.0, 2.0)]);
        assert!((vol(&u) - 16.0).abs() < 1e-6, "{}", vol(&u));
        // Intersect keeps "inside all of them": the corner all three share.
        let i = boolean(BoolOp::Intersect, cube(0.0, 0.0, 0.0, 2.0), vec![cube(1.0, 0.0, 0.0, 2.0), cube(0.0, 1.0, 0.0, 2.0)]);
        assert!((vol(&i) - 2.0).abs() < 1e-6, "{}", vol(&i));
        // Built again: from the cache, the same shape.
        assert!((vol(&u) - 16.0).abs() < 1e-6);
    }

    #[test]
    fn inspect_a_box_with_a_hole() {
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        let profile = Curve::Polyline { points: vec![v(0.0, 0.0), v(20.0, 0.0), v(20.0, 12.0), v(0.0, 12.0)], closed: true };
        let hole = Curve::Circle { center: v(10.0, 6.0), normal: DVec3::Z, radius: 3.0 };
        let r = SolidRecipe::Extrude { profile, holes: vec![hole], direction: DVec3::Z * 6.0 };
        let j = inspect(&r).unwrap();
        let faces = j["faces"].as_array().unwrap();
        // 6 box faces + the hole wall.
        assert_eq!(faces.iter().filter(|f| f["kind"] == "plane").count(), 6, "{j:#}");
        assert!(faces.iter().any(|f| f["kind"] == "cylinder"));
        let top = faces.iter().find(|f| f["kind"] == "plane" && f["normal"][2].as_f64().unwrap().abs() > 0.9 && f["center"][2].as_f64().unwrap() > 5.0).unwrap();
        assert!((top["area"].as_f64().unwrap() - (240.0 - std::f64::consts::PI * 9.0)).abs() < 0.01);
        // The hole's rims are circles of radius 3.
        let circles: Vec<_> = j["edges"].as_array().unwrap().iter().filter(|e| e["kind"] == "circle").collect();
        assert_eq!(circles.len(), 2, "{j:#}");
        assert!(circles.iter().all(|e| (e["radius"].as_f64().unwrap() - 3.0).abs() < 1e-3));
        assert!((j["volume"].as_f64().unwrap() - (1440.0 - std::f64::consts::PI * 9.0 * 6.0)).abs() < 0.05);
    }

    #[test]
    fn intersected_spheres_can_be_drawn() {
        let s = |x: f64| SolidRecipe::Sphere { center: DVec3::new(x, 10.0, 0.0), radius: 3.0 };
        let r = SolidRecipe::Boolean { operation: crate::doc::BoolOp::Intersect, target: Box::new(s(0.0)), tools: vec![s(3.0)], piece: None };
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









/// A scratch file for OCC's file-based B-rep reader and writer.
fn scratch_path(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!("kerf-{}-{}-{tag}.brep", std::process::id(), N.fetch_add(1, Ordering::Relaxed)))
}

/// A shape's exact B-rep (OCC binary) as base64 text, for a document.
fn brep_to_text(shape: &Shape) -> anyhow::Result<String> {
    let path = scratch_path("out");
    shape.write_brep_bin(&path).map_err(|e| anyhow!("couldn't store the shape: {e:?}"))?;
    let bytes = std::fs::read(&path).context("couldn't read the stored shape back");
    let _ = std::fs::remove_file(&path);
    Ok(crate::b64::encode(&bytes?))
}

fn brep_from_text(text: &str) -> anyhow::Result<Shape> {
    let bytes = crate::b64::decode(text).context("the imported solid's data is damaged")?;
    let path = scratch_path("in");
    std::fs::write(&path, bytes).context("couldn't write a scratch file")?;
    let shape = Shape::read_brep_bin(&path).map_err(|e| anyhow!("couldn't read the imported solid: {e:?}"));
    let _ = std::fs::remove_file(&path);
    shape
}

/// The solids in a STEP file, each with its part name (empty if the file
/// has none), as Imported recipes, in the file's order. Assemblies arrive
/// placed; open surface models are sewn into solids.
pub fn import_step(path: &Path) -> anyhow::Result<Vec<(String, SolidRecipe)>> {
    anyhow::ensure!(path.exists(), "no file at {}", path.display());
    let parts = Shape::read_step_parts(path).map_err(|_| anyhow!("couldn't read {} as STEP (or it has no solids)", path.display()))?;
    parts
        .into_iter()
        .map(|(shape, name)| {
            anyhow::ensure!(shape.volume() > 0.0, "{}: a part didn't close into a solid", path.display());
            Ok((name, SolidRecipe::Imported { brep: brep_to_text(&shape)?, xform: crate::doc::identity_rows() }))
        })
        .collect()
}
