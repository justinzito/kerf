//! Transforms of curves and solids (rotate, mirror, uniform scale): an
//! affine map p -> M p + t, with directions mapped by M alone.

use crate::curves::Seg;
use crate::doc::{ObjectKind, SolidRecipe};
use crate::geom::{BezierNode, Curve};
use anyhow::{Context, bail};
use glam::{DMat3, DQuat, DVec3};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Xform {
    pub m: DMat3,
    pub t: DVec3,
}

impl Xform {
    /// Rotation by `angle` radians about the line through `center` along `axis`
    /// (right-handed: positive is counter-clockwise looking down the axis).
    pub fn rotation(center: DVec3, axis: DVec3, angle: f64) -> Self {
        let m = DMat3::from_quat(DQuat::from_axis_angle(axis.normalize(), angle));
        Self { m, t: center - m * center }
    }

    /// Reflection across the plane through the line `a`-`b` that contains
    /// `normal` (the view's plane normal): mirror across a line drawn in a view.
    pub fn reflection(a: DVec3, b: DVec3, normal: DVec3) -> Option<Self> {
        let n = (b - a).cross(normal).try_normalize()?;
        let m = DMat3::IDENTITY - 2.0 * DMat3::from_cols(n * n.x, n * n.y, n * n.z);
        Some(Self { m, t: 2.0 * n * n.dot(a) })
    }

    /// Uniform scale by `factor` about `center`.
    pub fn scaling(center: DVec3, factor: f64) -> Self {
        let m = DMat3::from_diagonal(DVec3::splat(factor));
        Self { m, t: center - m * center }
    }

    /// How much lengths grow (1 for rotations and mirrors). Kerf's
    /// transforms are all similarities, so any axis tells.
    pub fn scale(&self) -> f64 {
        self.m.x_axis.length()
    }

    /// A direction (normal, axis), kept unit length.
    pub fn dir(&self, v: DVec3) -> DVec3 {
        (self.m * v).normalize_or_zero()
    }

    /// True for a reflection (it turns right-handed into left-handed).
    pub fn flips(&self) -> bool {
        self.m.determinant() < 0.0
    }

    pub fn point(&self, p: DVec3) -> DVec3 {
        self.m * p + self.t
    }

    pub fn vector(&self, v: DVec3) -> DVec3 {
        self.m * v
    }

    /// From rows of [m | t] (an imported solid's placement).
    pub fn from_rows(r: &[[f64; 4]; 3]) -> Self {
        let m = DMat3::from_cols(
            DVec3::new(r[0][0], r[1][0], r[2][0]),
            DVec3::new(r[0][1], r[1][1], r[2][1]),
            DVec3::new(r[0][2], r[1][2], r[2][2]),
        );
        Self { m, t: DVec3::new(r[0][3], r[1][3], r[2][3]) }
    }

    /// As rows of [m | t].
    pub fn rows(&self) -> [[f64; 4]; 3] {
        let row = |i: usize| [self.m.x_axis[i], self.m.y_axis[i], self.m.z_axis[i], self.t[i]];
        [row(0), row(1), row(2)]
    }

    /// This after `first`: p -> self(first(p)).
    pub fn after(&self, first: &Xform) -> Xform {
        Xform { m: self.m * first.m, t: self.m * first.t + self.t }
    }
}

impl Seg {
    pub fn transformed(&self, x: &Xform) -> Seg {
        let p = |q: DVec3| x.point(q);
        match *self {
            Seg::Line { a, b } => Seg::Line { a: p(a), b: p(b) },
            Seg::Arc { start, mid, end } => Seg::Arc { start: p(start), mid: p(mid), end: p(end) },
            Seg::Cubic { c } => Seg::Cubic { c: c.map(p) },
            Seg::Circle { center, normal, radius } => Seg::Circle { center: p(center), normal: x.dir(normal), radius: radius * x.scale() },
        }
    }
}

impl Curve {
    pub fn transformed(&self, x: &Xform) -> Curve {
        let p = |q: DVec3| x.point(q);
        match self {
            Curve::Line { a, b } => Curve::Line { a: p(*a), b: p(*b) },
            Curve::Arc { start, mid, end } => Curve::Arc { start: p(*start), mid: p(*mid), end: p(*end) },
            Curve::Circle { center, normal, radius } => {
                Curve::Circle { center: p(*center), normal: x.dir(*normal), radius: *radius * x.scale() }
            }
            Curve::Polyline { points, closed } => Curve::Polyline { points: points.iter().map(|q| p(*q)).collect(), closed: *closed },
            Curve::Bezier { nodes, closed } => Curve::Bezier {
                nodes: nodes.iter().map(|n| BezierNode { p: p(n.p), h_in: p(n.h_in), h_out: p(n.h_out) }).collect(),
                closed: *closed,
            },
            Curve::PolyCurve { segs } => Curve::PolyCurve { segs: segs.iter().map(|s| s.transformed(x)).collect() },
        }
    }
}

impl SolidRecipe {
    pub fn transformed(&self, x: &Xform) -> SolidRecipe {
        match self {
            SolidRecipe::Extrude { profile, holes, direction } => SolidRecipe::Extrude {
                profile: profile.transformed(x),
                holes: holes.iter().map(|h| h.transformed(x)).collect(),
                direction: x.vector(*direction),
            },
            SolidRecipe::Sphere { center, radius } => SolidRecipe::Sphere { center: x.point(*center), radius: *radius * x.scale() },
            SolidRecipe::Cone { base, axis, base_radius, top_radius } => SolidRecipe::Cone {
                base: x.point(*base),
                axis: x.vector(*axis),
                base_radius: *base_radius * x.scale(),
                top_radius: *top_radius * x.scale(),
            },
            SolidRecipe::Torus { center, normal, major, minor } => {
                SolidRecipe::Torus { center: x.point(*center), normal: x.dir(*normal), major: *major * x.scale(), minor: *minor * x.scale() }
            }
            SolidRecipe::Revolve { profile, holes, origin, axis, angle } => SolidRecipe::Revolve {
                profile: profile.transformed(x),
                holes: holes.iter().map(|h| h.transformed(x)).collect(),
                origin: x.point(*origin),
                axis: x.dir(*axis),
                // A mirrored turn runs the other way about the mirrored axis.
                angle: if x.flips() { -*angle } else { *angle },
            },
            SolidRecipe::Boolean { operation, target, tools, piece } => SolidRecipe::Boolean {
                operation: *operation,
                target: Box::new(target.transformed(x)),
                tools: tools.iter().map(|t| t.transformed(x)).collect(),
                piece: piece.map(|p| x.point(p)),
            },
            SolidRecipe::Ellipsoid { center, axes } => {
                SolidRecipe::Ellipsoid { center: x.point(*center), axes: axes.map(|a| x.vector(a)) }
            }
            SolidRecipe::Fillet { base, edges, radius } => SolidRecipe::Fillet {
                base: Box::new(base.transformed(x)),
                edges: edges.iter().map(|p| x.point(*p)).collect(),
                radius: *radius * x.scale(),
            },
            SolidRecipe::Group { parts } => SolidRecipe::Group { parts: parts.iter().map(|p| p.transformed(x)).collect() },
            SolidRecipe::Wrap { profile, center, axis, front, side, radius, depth, angle, left } => SolidRecipe::Wrap {
                left: left.map(|l| l * x.scale()),
                // Measured from `front` toward `side`, which move with it.
                angle: *angle,
                profile: profile.transformed(x),
                center: x.point(*center),
                axis: x.dir(*axis),
                front: x.dir(*front),
                side: x.dir(*side),
                radius: *radius * x.scale(),
                depth: *depth * x.scale(),
            },
            SolidRecipe::WrapOutline { profile, outline, axis, front, across, depth, shift, left } => SolidRecipe::WrapOutline {
                left: left.map(|l| l * x.scale()),
                profile: profile.transformed(x),
                outline: outline.transformed(x),
                axis: x.dir(*axis),
                front: x.dir(*front),
                across: x.dir(*across),
                depth: *depth * x.scale(),
                shift: *shift,
            },
            SolidRecipe::Array { base, center, axis, count, angle } => SolidRecipe::Array {
                base: Box::new(base.transformed(x)),
                center: x.point(*center),
                axis: x.dir(*axis),
                count: *count,
                // A mirrored array turns the other way about the mirrored axis.
                angle: if x.flips() { -*angle } else { *angle },
            },
            SolidRecipe::Pipe { path, radius, end_radius, cap } => SolidRecipe::Pipe {
                path: path.transformed(x),
                radius: *radius * x.scale(),
                end_radius: end_radius.map(|r| r * x.scale()),
                cap: *cap,
            },
            SolidRecipe::Sweep { path, sections, at, up, smooth } => SolidRecipe::Sweep {
                path: path.transformed(x),
                sections: sections.iter().map(|c| c.transformed(x)).collect(),
                at: at.iter().map(|p| x.point(*p)).collect(),
                up: up.map(|u| x.dir(u)),
                smooth: *smooth,
            },
            SolidRecipe::Loft { sections } => SolidRecipe::Loft { sections: sections.iter().map(|c| c.transformed(x)).collect() },
            SolidRecipe::Imported { brep, xform } => {
                SolidRecipe::Imported { brep: brep.clone(), xform: x.after(&Xform::from_rows(xform)).rows() }
            }
            SolidRecipe::Chamfer { base, edges, distance, distance2 } => SolidRecipe::Chamfer {
                base: Box::new(base.transformed(x)),
                edges: edges.iter().map(|p| x.point(*p)).collect(),
                distance: *distance * x.scale(),
                distance2: distance2.map(|d| d * x.scale()),
            },
        }
    }
}

impl ObjectKind {
    pub fn transformed(&self, x: &Xform) -> ObjectKind {
        match self {
            ObjectKind::Curve { curve } => ObjectKind::Curve { curve: curve.transformed(x) },
            ObjectKind::Solid { recipe } => ObjectKind::Solid { recipe: recipe.transformed(x) },
        }
    }
}

/// An angle in radians from text: plain numbers and `deg`/`°` are degrees;
/// `rad` is radians; `pi` forms like `pi/2`, `-3pi/4`, `2pi` are radians.
pub fn parse_angle(s: &str) -> anyhow::Result<f64> {
    let t = s.trim().to_ascii_lowercase().replace(' ', "");
    let num = |v: &str| -> anyhow::Result<f64> { v.parse::<f64>().with_context(|| format!("`{s}` is not an angle")) };
    // A percentage of a full turn: 25% is a quarter turn.
    if let Some(v) = t.strip_suffix('%') {
        return Ok(num(v)? / 100.0 * std::f64::consts::TAU);
    }
    if let Some(v) = t.strip_suffix("rad") {
        return num(v);
    }
    if t.contains("pi") || t.contains('π') {
        let t = t.replace('π', "pi");
        let (head, den) = match t.split_once('/') {
            Some((h, d)) => (h.to_string(), num(d)?),
            None => (t.clone(), 1.0),
        };
        let Some(coef) = head.strip_suffix("pi") else { bail!("`{s}` is not an angle (try pi/2)") };
        let coef = match coef {
            "" | "+" => 1.0,
            "-" => -1.0,
            c => num(c.trim_end_matches('*'))?,
        };
        if den == 0.0 {
            bail!("`{s}` divides by zero");
        }
        return Ok(coef * std::f64::consts::PI / den);
    }
    let v = t.strip_suffix("deg").or_else(|| t.strip_suffix('°')).unwrap_or(&t);
    Ok(num(v)?.to_radians())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn angles_parse_in_degrees_by_default() {
        assert!((parse_angle("90").unwrap() - PI / 2.0).abs() < 1e-12);
        assert!((parse_angle("-45deg").unwrap() + PI / 4.0).abs() < 1e-12);
        assert!((parse_angle("1.5rad").unwrap() - 1.5).abs() < 1e-12);
        assert!((parse_angle("pi/2").unwrap() - PI / 2.0).abs() < 1e-12);
        assert!((parse_angle("-3pi/4").unwrap() + 3.0 * PI / 4.0).abs() < 1e-12);
        assert!((parse_angle("2pi").unwrap() - 2.0 * PI).abs() < 1e-12);
        assert!(parse_angle("abc").is_err());
    }

    #[test]
    fn reflection_across_a_line() {
        // The vertical line x = 5 in the Top view.
        let x = Xform::reflection(DVec3::new(5.0, 0.0, 0.0), DVec3::new(5.0, 10.0, 0.0), DVec3::Z).unwrap();
        assert!(x.flips());
        assert!(x.point(DVec3::new(8.0, 3.0, 2.0)).distance(DVec3::new(2.0, 3.0, 2.0)) < 1e-12);
        // A 45° line through the origin swaps x and y.
        let d = Xform::reflection(DVec3::ZERO, DVec3::new(1.0, 1.0, 0.0), DVec3::Z).unwrap();
        assert!(d.point(DVec3::new(3.0, 1.0, 0.0)).distance(DVec3::new(1.0, 3.0, 0.0)) < 1e-12);
        assert!(Xform::reflection(DVec3::ZERO, DVec3::ZERO, DVec3::Z).is_none());
    }

    #[test]
    fn rotation_about_a_point() {
        let x = Xform::rotation(DVec3::new(10.0, 0.0, 0.0), DVec3::Z, PI / 2.0);
        assert!(x.point(DVec3::new(20.0, 0.0, 0.0)).distance(DVec3::new(10.0, 10.0, 0.0)) < 1e-12);
        let c = Curve::Circle { center: DVec3::new(20.0, 0.0, 0.0), normal: DVec3::Z, radius: 2.0 };
        let Curve::Circle { center, normal, .. } = c.transformed(&x) else { panic!() };
        assert!(center.distance(DVec3::new(10.0, 10.0, 0.0)) < 1e-12 && normal.distance(DVec3::Z) < 1e-12);
    }
}
