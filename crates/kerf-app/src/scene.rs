//! Turns the document into GPU-ready geometry, and builds per-pane grids.

use crate::camera::Camera;
use crate::render::{MeshVertex, SceneData, Segment, polyline};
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
}

impl Preview {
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
) -> (SceneData, Vec<String>) {
    let mut s = SceneData::default();
    let mut errors = Vec::new();
    for obj in &doc.objects {
        let selected = selection.contains(&obj.id);
        let hovered = hover == Some(obj.id) && !selected;
        let off = preview.offset_of(obj.id);
        let shift = |p: &[f32; 3]| [p[0] + off.x as f32, p[1] + off.y as f32, p[2] + off.z as f32];
        match &obj.kind {
            ObjectKind::Curve { curve } => {
                let curve = match &preview.replace {
                    Some((id, c)) if *id == obj.id => c,
                    _ => curve,
                };
                let pts: Vec<[f32; 3]> = curve.sample(CURVE_TOL).into_iter().map(|p| shift(&f3(p))).collect();
                let (color, width) = if selected {
                    (theme::SELECTED, 1.5)
                } else if hovered {
                    (theme::HOVERED, 1.0)
                } else {
                    (theme::CURVE, 0.75)
                };
                polyline(&mut s.lines, &pts, color, width);
            }
            ObjectKind::Solid { .. } => match cache.get(obj) {
                Some(Ok(t)) => {
                    let base = s.vertices.len() as u32;
                    let tint = if selected {
                        theme::FACE_SELECTED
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
                    } else if hovered {
                        (theme::HOVERED, 0.875)
                    } else {
                        (theme::EDGE, 0.625)
                    };
                    for e in &t.edges {
                        let e: Vec<[f32; 3]> = e.iter().map(shift).collect();
                        polyline(&mut s.lines, &e, color, width);
                    }
                }
                Some(Err(e)) => errors.push(format!("{}: {e}", obj.name)),
                None => {}
            },
        }
    }
    (s, errors)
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

/// Grid spacing for a camera: a power of ten giving minor lines ≥ ~8px apart.
pub fn grid_step(cam: &Camera, size: DVec2) -> f64 {
    let upp = cam.units_per_pixel(size);
    10f64.powf((upp * 8.0).log10().ceil()).max(1e-4)
}

pub fn grid(cam: &Camera, size: DVec2, show: bool) -> Vec<Segment> {
    let mut out = Vec::new();
    let (ax_r, ax_u) = cam.kind.plane_axes();
    let step = grid_step(cam, size);
    let major = step * 10.0;

    // Visible extent along each plane axis.
    let (lo_r, hi_r, lo_u, hi_u) = if cam.is_ortho() {
        let hw = size.x * 0.5 * cam.scale;
        let hh = size.y * 0.5 * cam.scale;
        let c = cam.target;
        (c.dot(ax_r) - hw, c.dot(ax_r) + hw, c.dot(ax_u) - hh, c.dot(ax_u) + hh)
    } else {
        // Finite ground grid around the target, sized to the view distance.
        let half = (major * 5.0).max(step * 50.0);
        let c = DVec2::new(cam.target.x, cam.target.y);
        let c = (c / major).round() * major;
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
        for (along_r, lo, hi) in [(false, lo_r, hi_r), (true, lo_u, hi_u)] {
            let first = (lo / step).ceil() as i64;
            let last = (hi / step).floor() as i64;
            if last - first > 4000 {
                continue;
            }
            for i in first..=last {
                if i == 0 {
                    continue; // axis drawn below
                }
                let v = i as f64 * step;
                let is_major = i % 10 == 0;
                let (color, width) = if is_major { (theme::GRID_MAJOR, 1.0) } else { (theme::GRID_MINOR, 1.0) };
                line(&mut out, along_r, v, color, width);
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
