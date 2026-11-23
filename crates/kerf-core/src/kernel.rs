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

pub fn build(recipe: &SolidRecipe) -> anyhow::Result<Shape> {
    match recipe {
        SolidRecipe::Extrude { profile, direction } => {
            let face = Face::from_wire(&profile_wire(profile)?);
            Ok(Shape::from(face.extrude(o(*direction))))
        }
    }
}

pub fn tessellate(shape: &Shape, tolerance: f64) -> anyhow::Result<Tessellation> {
    let mesh = shape.mesh_with_tolerance(tolerance).map_err(|e| anyhow!("{e}"))?;
    let mut t = Tessellation {
        positions: mesh.vertices.iter().map(|v| f(*v)).collect(),
        normals: mesh.normals.iter().map(|v| f(*v)).collect(),
        indices: mesh.indices.iter().map(|&i| i as u32).collect(),
        edges: unique_edges(shape),
        min: [f32::MAX; 3],
        max: [f32::MIN; 3],
    };
    for p in &t.positions {
        for k in 0..3 {
            t.min[k] = t.min[k].min(p[k]);
            t.max[k] = t.max[k].max(p[k]);
        }
    }
    Ok(t)
}

/// OCC's explorer visits a shared edge once per adjacent face. Key each
/// polyline by its quantized endpoints and midpoint, direction-independent.
fn unique_edges(shape: &Shape) -> Vec<Vec<[f32; 3]>> {
    let q = |p: [f32; 3]| p.map(|c| (c * 1e4).round() as i64);
    let mut seen = std::collections::HashSet::new();
    shape
        .edges()
        .map(|e| e.approximation_segments().map(f).collect::<Vec<_>>())
        .filter(|pts| {
            let (Some(a), Some(b)) = (pts.first(), pts.last()) else { return false };
            let (a, b) = (q(*a), q(*b));
            let m = q(pts[pts.len() / 2]);
            seen.insert((a.min(b), a.max(b), m))
        })
        .collect()
}

/// Build and tessellate in one go. Tolerance scales with the part's size.
pub fn tessellate_recipe(recipe: &SolidRecipe) -> anyhow::Result<Tessellation> {
    let shape = build(recipe)?;
    tessellate(&shape, 0.01)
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
        let t = tessellate_recipe(&SolidRecipe::Extrude { profile, direction: DVec3::new(0.0, 0.0, 3.0) }).unwrap();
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
        let t = tessellate_recipe(&SolidRecipe::Extrude { profile, direction: DVec3::Z * 2.0 }).unwrap();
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
        let t = tessellate_recipe(&SolidRecipe::Extrude { profile, direction: DVec3::Z * 3.0 }).unwrap();
        assert!((t.max[0] - 15.0).abs() < 1e-2, "arc bulge reaches x = 15");
    }

    #[test]
    fn extruded_circle_is_a_cylinder() {
        let profile = Curve::Circle { center: DVec3::ZERO, normal: DVec3::Z, radius: 2.0 };
        let t = tessellate_recipe(&SolidRecipe::Extrude { profile, direction: DVec3::Z * 4.0 }).unwrap();
        assert!((t.max[2] - 4.0).abs() < 1e-4);
        assert!((t.max[0] - 2.0).abs() < 1e-2);
    }
}
