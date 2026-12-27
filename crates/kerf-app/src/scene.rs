//! Turns the document into GPU-ready geometry, and builds per-pane grids.

use crate::camera::Camera;
use crate::render::{MeshVertex, SceneData, Segment, SilTri, polyline};
use crate::theme;
use glam::{DVec2, DVec3};
use kerf_core::kernel::{self, Tessellation};
use kerf_core::{Document, Object, ObjectId, ObjectKind};
use std::collections::{BTreeSet, HashMap};

pub const CURVE_TOL: f64 = 0.01;

/// Kernel tessellations keyed by object id plus a fingerprint of its recipe,
/// so undo (which can reuse ids) never shows a stale mesh.
#[derive(Default)]
pub struct TessCache {
    map: HashMap<ObjectId, (String, Result<Tessellation, String>)>,
}

impl TessCache {
    pub fn get(&mut self, obj: &Object) -> Option<&Result<Tessellation, String>> {
        let ObjectKind::Solid { recipe } = &obj.kind else { return None };
        let key = serde_json::to_string(recipe).unwrap_or_default();
        let stale = self.map.get(&obj.id).is_none_or(|(k, _)| *k != key);
        if stale {
            let t = kernel::tessellate_recipe(recipe).map_err(|e| format!("{e:#}"));
            self.map.insert(obj.id, (key, t));
        }
        self.map.get(&obj.id).map(|(_, t)| t)
    }

    /// The cached drawing of `obj`, without building it.
    pub fn peek(&self, obj: &Object) -> Option<&Tessellation> {
        self.map.get(&obj.id).and_then(|(_, t)| t.as_ref().ok())
    }

    pub fn retain(&mut self, doc: &Document) {
        self.map.retain(|id, _| doc.get(*id).is_some());
    }
}

fn f3(v: DVec3) -> [f32; 3] {
    [v.x as f32, v.y as f32, v.z as f32]
}

/// An edit in progress, drawn without touching the document or the kernel.
#[derive(Clone, Debug, Default)]
pub struct Preview {
    /// Objects being dragged and how far.
    pub offset: Option<(BTreeSet<ObjectId>, DVec3)>,
    /// A curve whose control point is being dragged, as it would become.
    pub replace: Option<(ObjectId, kerf_core::Curve)>,
    /// A solid shown as it would become (filleting its edges), built in the
    /// separate preview cache.
    pub solid: Option<(ObjectId, kerf_core::SolidRecipe)>,
    /// Objects being rotated (or otherwise transformed) and how.
    pub xform: Option<(BTreeSet<ObjectId>, kerf_core::xform::Xform)>,
    /// Draw the transformed objects as extra copies, leaving the originals
    /// in place (Mirror keeping the original).
    pub copy: bool,
    /// Extra copies of these objects, one per transform (a polar array's
    /// ghosts), drawn as ordinary unselected objects.
    pub copies: Option<(BTreeSet<ObjectId>, Vec<kerf_core::xform::Xform>)>,
}

impl Preview {
    pub fn xform_of(&self, id: ObjectId) -> Option<kerf_core::xform::Xform> {
        match &self.xform {
            Some((ids, x)) if ids.contains(&id) => Some(*x),
            _ => None,
        }
    }

    pub fn offset_of(&self, id: ObjectId) -> DVec3 {
        match &self.offset {
            Some((ids, d)) if ids.contains(&id) => *d,
            _ => DVec3::ZERO,
        }
    }
}

pub fn build(
    doc: &Document,
    cache: &mut TessCache,
    selection: &BTreeSet<ObjectId>,
    hover: Option<ObjectId>,
    preview: &Preview,
    isos: bool,
    marked: &BTreeSet<ObjectId>,
    preview_cache: &mut TessCache,
) -> (SceneData, Vec<String>) {
    let mut s = SceneData::default();
    let mut errors = Vec::new();
    // Lines of highlighted objects (selected, hovered, marked), drawn after
    // all the others: lines don't hide each other, so the last one drawn wins
    // where two coincide, and a highlight should never sit under a plain line.
    let mut highlighted: Vec<Segment> = Vec::new();
    for obj in &doc.objects {
        // Hidden layers don't draw. Locked ones draw faded.
        if !doc.is_visible(obj) {
            continue;
        }
        let layer = doc.layer_of(obj);
        let locked = layer.is_some_and(|l| l.locked);
        let fade = |c: [f32; 4]| if locked { mix(c, theme::VIEWPORT_BG_RGB, 0.55) } else { c };
        // Lines draw in the layer's color; the Default layer's near-black
        // keeps the usual curve and edge greys.
        let tinted = layer.filter(|l| l.color != kerf_core::doc::DEFAULT_LAYER_COLOR).map(|l| rgb8(l.color));
        let curve_color = fade(tinted.unwrap_or(theme::CURVE));
        let edge_color = fade(tinted.unwrap_or(theme::EDGE));
        let iso_color = fade(tinted.map(|c| mix(c, theme::VIEWPORT_BG_RGB, 0.45)).unwrap_or(theme::ISO));
        let mut passes = match preview.xform_of(obj.id) {
            Some(x) if preview.copy => vec![None, Some(x)],
            xf => vec![xf],
        };
        let mut ghosts_from = usize::MAX;
        if let Some((ids, xs)) = &preview.copies {
            if ids.contains(&obj.id) {
                ghosts_from = passes.len();
                passes.extend(xs.iter().map(|x| Some(*x)));
            }
        }
        for (pass, xf) in passes.into_iter().enumerate() {
            // Copies (a mirror kept beside its original, an array's ghosts)
            // look like ordinary objects, not more of the selection.
            let ghost = pass >= ghosts_from || (preview.copy && xf.is_some());
            let selected = selection.contains(&obj.id) && !ghost;
            let hovered = hover == Some(obj.id) && !selected;
            let marked = marked.contains(&obj.id) && !selected;
            let first_line = s.lines.len();
            let off = preview.offset_of(obj.id);
            let shift = |p: &[f32; 3]| [p[0] + off.x as f32, p[1] + off.y as f32, p[2] + off.z as f32];
            match &obj.kind {
                ObjectKind::Curve { curve } => {
                    let curve = match &preview.replace {
                        Some((id, c)) if *id == obj.id => c,
                        _ => curve,
                    };
                    let transformed;
                    let curve = match xf {
                        Some(x) => {
                            transformed = curve.transformed(&x);
                            &transformed
                        }
                        None => curve,
                    };
                    let pts: Vec<[f32; 3]> = curve.sample(CURVE_TOL).into_iter().map(|p| shift(&f3(p))).collect();
                    let (color, width) = if selected {
                        (theme::SELECTED, 1.5)
                    } else if marked {
                        (theme::CLAUDE, 1.5)
                    } else if hovered {
                        (theme::HOVERED, 1.0)
                    } else {
                        (curve_color, 0.75)
                    };
                    polyline(&mut s.lines, &pts, color, width);
                }
                ObjectKind::Solid { .. } => match match &preview.solid {
                    Some((pid, recipe)) if *pid == obj.id => {
                        preview_cache.get(&kerf_core::Object { id: obj.id, name: obj.name.clone(), kind: ObjectKind::Solid { recipe: recipe.clone() }, layer: obj.layer })
                    }
                    _ => cache.get(obj),
                } {
                    Some(Ok(t)) => {
                        let transformed;
                        let t = match xf {
                            Some(x) => {
                                transformed = transform_tess(t, &x);
                                &transformed
                            }
                            None => t,
                        };
                        let base = s.vertices.len() as u32;
                        let tint = if selected {
                            theme::FACE_SELECTED
                        } else if marked {
                            theme::FACE_CLAUDE
                        } else if hovered {
                            theme::FACE_HOVERED
                        } else {
                            theme::FACE
                        };
                        let face = [tint[0], tint[1], tint[2]];
                        s.vertices.extend(
                            t.positions.iter().zip(&t.normals).map(|(p, n)| MeshVertex { pos: shift(p), normal: *n, color: face }),
                        );
                        s.indices.extend(t.indices.iter().map(|i| i + base));
                        let (color, width) = if selected {
                            (theme::SELECTED, 1.25)
                        } else if marked {
                            (theme::CLAUDE, 1.25)
                        } else if hovered {
                            (theme::HOVERED, 0.875)
                        } else {
                            (edge_color, 0.625)
                        };
                        for e in &t.edges {
                            let e: Vec<[f32; 3]> = e.iter().map(shift).collect();
                            polyline(&mut s.lines, &e, color, width);
                        }
                        if isos {
                            let iso = if selected || hovered || marked { color } else { iso_color };
                            for seg in &t.isos {
                                s.lines.push(Segment::new(shift(&seg[0]), shift(&seg[1]), iso, 0.5));
                            }
                        }
                        silhouette_tris(t, &shift, color, width, &mut s.silhouette);
                    }
                    Some(Err(e)) => errors.push(format!("{}: {e}", obj.name)),
                    None => {}
                },
            }
            if selected || hovered || marked {
                highlighted.extend(s.lines.drain(first_line..));
            }
        }
    }
    s.lines.extend(highlighted);
    (s, errors)
}

/// A tessellation moved by a transform, for live previews (no kernel work).
fn transform_tess(t: &Tessellation, x: &kerf_core::xform::Xform) -> Tessellation {
    let p = |v: &[f32; 3]| f3(x.point(DVec3::from(v.map(f64::from))));
    let n = |v: &[f32; 3]| f3(x.dir(DVec3::from(v.map(f64::from))));
    Tessellation {
        positions: t.positions.iter().map(p).collect(),
        normals: t.normals.iter().map(n).collect(),
        indices: t.indices.clone(),
        edges: t.edges.iter().map(|e| e.iter().map(p).collect()).collect(),
        isos: t.isos.iter().map(|s| [p(&s[0]), p(&s[1])]).collect(),
        min: t.min,
        max: t.max,
    }
}

/// Triangles on curved faces (vertex normals differ). Flat faces have one
/// normal everywhere, so they can never carry a silhouette; their outlines
/// are B-rep edges, already drawn.
fn silhouette_tris(t: &Tessellation, shift: &dyn Fn(&[f32; 3]) -> [f32; 3], color: [f32; 4], width: f32, out: &mut Vec<SilTri>) {
    for tri in t.indices.chunks_exact(3) {
        let n = [0, 1, 2].map(|k| t.normals[tri[k] as usize]);
        let curved = n.iter().any(|v| (0..3).any(|c| (v[c] - n[0][c]).abs() > 1e-5));
        if curved {
            out.push(SilTri { p: [0, 1, 2].map(|k| shift(&t.positions[tri[k] as usize])), n, color, width });
        }
    }
}

/// The silhouette for one camera: in each curved triangle, the segment
/// where the interpolated normal is perpendicular to the view direction.
pub fn silhouettes(tris: &[SilTri], cam: &Camera) -> Vec<Segment> {
    let back = cam.back();
    let eye = cam.eye();
    let ortho = cam.is_ortho();
    let bias = if ortho { 2e-6 } else { 5e-6 };
    let mut out = Vec::new();
    for t in tris {
        let f: [f64; 3] = [0, 1, 2].map(|k| {
            let p = DVec3::from(t.p[k].map(f64::from));
            let v = if ortho { back } else { (eye - p).normalize_or_zero() };
            let d = DVec3::from(t.n[k].map(f64::from)).dot(v);
            // Seam vertices computed at 0 and 360 degrees differ by ~1e-16;
            // treat that as exactly edge-on so both copies agree.
            if d.abs() < 1e-6 { 0.0 } else { d }
        });
        // Zero counts as "facing": a vertex exactly on the outline then
        // belongs to the line instead of flickering with rounding.
        let side = f.map(|x| x >= 0.0);
        if side[0] == side[1] && side[1] == side[2] {
            continue;
        }
        let mut pts = Vec::with_capacity(2);
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            if side[a] != side[b] {
                let s = f[a] / (f[a] - f[b]);
                let pa = DVec3::from(t.p[a].map(f64::from));
                let pb = DVec3::from(t.p[b].map(f64::from));
                let q = pa + (pb - pa) * s;
                pts.push([q.x as f32, q.y as f32, q.z as f32]);
            }
        }
        if let [a, b] = pts[..] {
            out.push(Segment::new(a, b, t.color, t.width).with_bias(bias));
        }
    }
    out
}

/// Bounding box of everything in the document.
pub fn bounds(doc: &Document, cache: &mut TessCache) -> Option<(DVec3, DVec3)> {
    let mut min = DVec3::splat(f64::MAX);
    let mut max = DVec3::splat(f64::MIN);
    let mut any = false;
    for obj in &doc.objects {
        let mut add = |p: DVec3| {
            min = min.min(p);
            max = max.max(p);
            any = true;
        };
        match &obj.kind {
            ObjectKind::Curve { curve } => curve.sample(0.1).into_iter().for_each(&mut add),
            ObjectKind::Solid { .. } => {
                if let Some(Ok(t)) = cache.get(obj) {
                    add(DVec3::from(t.min.map(f64::from)));
                    add(DVec3::from(t.max.map(f64::from)));
                }
            }
        }
    }
    any.then_some((min, max))
}

/// Grid settings. Fixed by default: lines every `minor` (1 mm) with majors
/// every 10, and coarser tiers fading in as you zoom out, so a line always
/// means the same distance. Adaptive rescales by 10x with zoom instead.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridSpec {
    pub minor: f64,
    pub adaptive: bool,
}

impl Default for GridSpec {
    fn default() -> Self {
        Self { minor: 1.0, adaptive: false }
    }
}

/// Grid spacing snapping uses: the minor spacing when fixed, the zoom-
/// dependent power of ten when adaptive.
pub fn grid_step(cam: &Camera, size: DVec2, spec: GridSpec) -> f64 {
    if spec.adaptive {
        let upp = cam.units_per_pixel(size);
        10f64.powf((upp * 8.0).log10().ceil()).max(1e-4)
    } else {
        spec.minor
    }
}

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Visible grid tiers, fine to coarse: (spacing, opacity, majorness). A tier
/// fades out as its lines crowd below ~14px apart and is gone under 5px.
/// Majorness (0 = light minor color, 1 = darker major color) follows the
/// finer tier's opacity, so as 1 mm lines fade out the 10 mm lines lighten
/// into the minor role and 100 mm lines take over as majors, without a pop.
pub fn grid_levels(cam: &Camera, size: DVec2, spec: GridSpec) -> Vec<(f64, f32, f32)> {
    let upp = cam.units_per_pixel(size);
    let base = grid_step(cam, size, spec);
    let alpha: Vec<f32> = (0..6).map(|k| smoothstep(5.0, 14.0, base * 10f64.powi(k) / upp) as f32).collect();
    (0..6)
        .filter(|&k| alpha[k] > 0.01)
        .map(|k| (base * 10f64.powi(k as i32), alpha[k], if k == 0 { 0.0 } else { alpha[k - 1] }))
        .take(3)
        .collect()
}

/// A round length (1, 2 or 5 x 10^n mm) about 60-150 px long, for scale bars.
pub fn scale_bar(cam: &Camera, size: DVec2) -> (f64, f64) {
    let upp = cam.units_per_pixel(size);
    let raw = upp * 100.0;
    let p = 10f64.powf(raw.log10().floor());
    let len = [1.0, 2.0, 5.0, 10.0].iter().map(|m| m * p).min_by(|a, b| (a / raw).ln().abs().total_cmp(&(b / raw).ln().abs())).unwrap();
    (len, len / upp)
}

pub fn format_mm(v: f64) -> String {
    let s = if v >= 1.0 && v.fract().abs() < 1e-9 { format!("{v:.0}") } else { format!("{v:.3}").trim_end_matches('0').trim_end_matches('.').to_string() };
    format!("{s} mm")
}

pub fn grid(cam: &Camera, size: DVec2, show: bool, spec: GridSpec) -> Vec<Segment> {
    let mut out = Vec::new();
    let (ax_r, ax_u) = cam.kind.plane_axes();
    let levels = grid_levels(cam, size, spec);
    let coarsest = levels.last().map(|l| l.0).unwrap_or(spec.minor * 10.0);
    let finest = levels.first().map(|l| l.0).unwrap_or(spec.minor);

    // Visible extent along each plane axis.
    let (lo_r, hi_r, lo_u, hi_u) = if cam.is_ortho() {
        let hw = size.x * 0.5 * cam.scale;
        let hh = size.y * 0.5 * cam.scale;
        let c = cam.target;
        (c.dot(ax_r) - hw, c.dot(ax_r) + hw, c.dot(ax_u) - hh, c.dot(ax_u) + hh)
    } else {
        // Finite ground grid around the target, sized to the view.
        let half = (finest * 60.0).max(coarsest * 5.0);
        let c = DVec2::new(cam.target.x, cam.target.y);
        let c = (c / coarsest).round() * coarsest;
        (c.x - half, c.x + half, c.y - half, c.y + half)
    };

    let line = |out: &mut Vec<Segment>, along_r: bool, v: f64, color, width| {
        let (a, b) = if along_r {
            (ax_r * lo_r + ax_u * v, ax_r * hi_r + ax_u * v)
        } else {
            (ax_r * v + ax_u * lo_u, ax_r * v + ax_u * hi_u)
        };
        out.push(Segment::new(f3(a), f3(b), color, width));
    };

    if show {
        for (k, (spacing, alpha, majorness)) in levels.iter().enumerate() {
            let coarser_drawn = k + 1 < levels.len();
            let m = *majorness;
            let mut color: [f32; 4] = std::array::from_fn(|c| theme::GRID_MINOR[c] * (1.0 - m) + theme::GRID_MAJOR[c] * m);
            color[3] = *alpha;
            for (along_r, lo, hi) in [(false, lo_r, hi_r), (true, lo_u, hi_u)] {
                let first = (lo / spacing).ceil() as i64;
                let last = (hi / spacing).floor() as i64;
                if last - first > 4000 {
                    continue;
                }
                for i in first..=last {
                    // Axis drawn below; every 10th line belongs to the next tier.
                    if i == 0 || (coarser_drawn && i % 10 == 0) {
                        continue;
                    }
                    line(&mut out, along_r, i as f64 * spacing, color, 1.0);
                }
            }
        }
    }

    // World axes lying in this plane.
    let axis_color = |a: DVec3| {
        if a == DVec3::X {
            theme::AXIS_X
        } else if a == DVec3::Y {
            theme::AXIS_Y
        } else {
            theme::AXIS_Z
        }
    };
    let soften = |mut c: [f32; 4]| {
        c[3] = 0.7;
        c
    };
    line(&mut out, true, 0.0, soften(axis_color(ax_r)), 1.25);
    line(&mut out, false, 0.0, soften(axis_color(ax_u)), 1.25);
    out
}

#[cfg(test)]
mod silhouette_tests {
    use super::*;
    use crate::camera::ViewKind;
    use kerf_core::SolidRecipe;

    #[test]
    fn sphere_has_an_outline_from_the_front() {
        let t = kernel::tessellate_recipe(&SolidRecipe::Sphere { center: DVec3::ZERO, radius: 5.0 }).unwrap();
        let mut tris = Vec::new();
        silhouette_tris(&t, &|p| *p, [0.0; 4], 1.0, &mut tris);
        let cam = Camera::new(ViewKind::Front);
        let sil = silhouettes(&tris, &cam);
        assert!(sil.len() > 20, "a ring of outline segments, got {}", sil.len());
        // Front view looks along Y: the outline is the circle where y ~ 0,
        // on both the left and right halves.
        assert!(sil.iter().all(|s| s.a[1].abs() < 0.2 && s.b[1].abs() < 0.2));
        assert!(sil.iter().any(|s| s.a[0] < -4.0) && sil.iter().any(|s| s.a[0] > 4.0));
    }

    #[test]
    fn cylinder_from_the_front_has_both_sides() {
        let profile = kerf_core::Curve::Circle { center: DVec3::ZERO, normal: DVec3::Z, radius: 8.0 };
        let t = kernel::tessellate_recipe(&SolidRecipe::Extrude { profile, holes: vec![], direction: DVec3::Z * 15.0 }).unwrap();
        let mut tris = Vec::new();
        silhouette_tris(&t, &|p| *p, [0.0; 4], 1.0, &mut tris);
        let sil = silhouettes(&tris, &Camera::new(ViewKind::Front));
        let height = |x: f32| sil.iter().filter(|s| (s.a[0] - x).abs() < 0.1).map(|s| (s.b[2] - s.a[2]).abs()).sum::<f32>();
        assert!((height(-8.0) - 15.0).abs() < 0.1, "left side {}", height(-8.0));
        assert!((height(8.0) - 15.0).abs() < 0.1, "right side {}", height(8.0));
    }

    #[test]
    fn box_faces_add_nothing_beyond_its_edges() {
        let profile = kerf_core::Curve::Polyline {
            points: vec![DVec3::ZERO, DVec3::new(4.0, 0.0, 0.0), DVec3::new(4.0, 4.0, 0.0), DVec3::new(0.0, 4.0, 0.0)],
            closed: true,
        };
        let t = kernel::tessellate_recipe(&SolidRecipe::Extrude { profile, holes: vec![], direction: DVec3::Z * 4.0 }).unwrap();
        let mut tris = Vec::new();
        silhouette_tris(&t, &|p| *p, [0.0; 4], 1.0, &mut tris);
        assert!(tris.is_empty(), "flat faces never carry a silhouette");
    }
}

#[cfg(test)]
mod grid_tests {
    use super::*;
    use crate::camera::ViewKind;

    #[test]
    fn fixed_grid_keeps_its_spacing_when_zoomed_out() {
        let size = DVec2::new(800.0, 600.0);
        let spec = GridSpec::default();
        let mut cam = Camera::new(ViewKind::Top);
        cam.scale = 0.05; // 20 px per mm: 1 mm lines fully visible
        assert_eq!(grid_levels(&cam, size, spec)[0], (1.0, 1.0, 0.0));
        assert_eq!(grid_levels(&cam, size, spec)[1].2, 1.0, "10 mm lines are majors up close");
        assert_eq!(grid_step(&cam, size, spec), 1.0);
        cam.scale = 0.5; // 2 px per mm: 1 mm lines gone, 10 mm fully visible
        let lv = grid_levels(&cam, size, spec);
        assert_eq!(lv[0].0, 10.0);
        assert!(lv[0].2 < 0.01, "10 mm lines become the light tier");
        assert_eq!(lv[1], (100.0, 1.0, 1.0), "100 mm lines become the majors");
        assert_eq!(grid_step(&cam, size, spec), 1.0, "snap stays 1 mm");
        let adaptive = GridSpec { adaptive: true, ..spec };
        cam.scale = 1.0;
        assert_eq!(grid_step(&cam, size, adaptive), 10.0);
    }

    #[test]
    fn scale_bar_picks_round_lengths() {
        let size = DVec2::new(800.0, 600.0);
        let mut cam = Camera::new(ViewKind::Top);
        cam.scale = 0.1;
        let (len, px) = scale_bar(&cam, size);
        assert_eq!(len, 10.0);
        assert!((px - 100.0).abs() < 1e-9);
        cam.scale = 0.37;
        let (len, _) = scale_bar(&cam, size);
        assert!([20.0, 50.0].contains(&len), "{len}");
        assert_eq!(format_mm(0.5), "0.5 mm");
        assert_eq!(format_mm(10.0), "10 mm");
    }
}

#[cfg(test)]
mod copies_tests {
    use super::*;

    #[test]
    fn array_ghosts_are_shaded_copies() {
        let mut d = Document::new();
        let cmd = kerf_core::command::parse("sphere 10,0 2", &d).unwrap();
        kerf_core::command::apply(cmd, &mut d).unwrap();
        let id = d.objects[0].id;
        let mut cache = TessCache::default();
        let mut pc = TessCache::default();
        let sel: BTreeSet<ObjectId> = [id].into();
        let one = build(&d, &mut cache, &sel, None, &Preview::default(), false, &BTreeSet::new(), &mut pc).0;
        let xs: Vec<_> = (1..5).map(|k| kerf_core::xform::Xform::rotation(DVec3::ZERO, DVec3::Z, k as f64 * 1.2)).collect();
        let p = Preview { copies: Some((sel.clone(), xs)), ..Preview::default() };
        let five = build(&d, &mut cache, &sel, None, &p, false, &BTreeSet::new(), &mut pc).0;
        // A sphere has no edges to draw, so the ghosts must be meshes.
        assert_eq!(five.indices.len(), 5 * one.indices.len());
        // Only the original looks selected.
        let selected = five.vertices.iter().filter(|v| v.color == [theme::FACE_SELECTED[0], theme::FACE_SELECTED[1], theme::FACE_SELECTED[2]]).count();
        assert_eq!(selected, one.vertices.len());
    }
}

/// sRGB bytes to the renderer's color.
fn rgb8(c: [u8; 3]) -> [f32; 4] {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0]
}

/// `a` moved `t` of the way toward `b`.
fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3]]
}
