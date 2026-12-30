//! 3D primitive tools: box, cylinder, sphere, cone, truncated cone, torus,
//! ellipsoid, and pipes (picked along a curve rather than drawn on a plane).
//! Each is drawn on the active view's plane in a few clicks; the height
//! step reads the distance along the plane normal from the cursor ray.

use crate::camera::ViewKind;
use crate::icons::Icon;
use crate::tools::{Draft, Step, rect};
use glam::DVec3;
use kerf_core::command::Command;
use kerf_core::geom::{Curve, basis};
use kerf_core::SolidRecipe;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prim {
    Box,
    Cylinder,
    Sphere,
    Cone,
    TruncatedCone,
    Torus,
    Ellipsoid,
    /// Along a curve; flat or round caps (Tab switches while using it).
    Pipe,
    PipeRound,
}

/// What the next click sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Place a point (corner, center or radius point).
    Point,
    /// Pull the height along the plane normal.
    Height,
    /// Truncated cone: the top radius.
    TopRadius,
}

impl Prim {
    pub const ALL: [Prim; 9] =
        [Prim::Box, Prim::Cylinder, Prim::Sphere, Prim::Ellipsoid, Prim::Cone, Prim::TruncatedCone, Prim::Torus, Prim::Pipe, Prim::PipeRound];

    pub fn is_pipe(self) -> bool {
        matches!(self, Prim::Pipe | Prim::PipeRound)
    }

    pub fn cap(self) -> kerf_core::doc::PipeCap {
        if self == Prim::PipeRound { kerf_core::doc::PipeCap::Round } else { kerf_core::doc::PipeCap::Flat }
    }

    pub fn name(self) -> &'static str {
        match self {
            Prim::Box => "Box",
            Prim::Cylinder => "Cylinder",
            Prim::Sphere => "Sphere",
            Prim::Cone => "Cone",
            Prim::TruncatedCone => "Truncated cone",
            Prim::Torus => "Torus",
            Prim::Ellipsoid => "Ellipsoid",
            Prim::Pipe => "Pipe",
            Prim::PipeRound => "Pipe, round ends",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Prim::Box => Icon::PrimBox,
            Prim::Cylinder => Icon::PrimCylinder,
            Prim::Sphere => Icon::PrimSphere,
            Prim::Cone => Icon::PrimCone,
            Prim::TruncatedCone => Icon::PrimTruncatedCone,
            Prim::Torus => Icon::PrimTorus,
            Prim::Ellipsoid => Icon::PrimEllipsoid,
            Prim::Pipe => Icon::PrimPipe,
            Prim::PipeRound => Icon::PrimPipeRound,
        }
    }

    pub fn stage(self, d: &Draft) -> Stage {
        let n = d.points.len();
        match self {
            Prim::Sphere | Prim::Torus => Stage::Point,
            Prim::Ellipsoid if n >= 3 => Stage::Height,
            Prim::Box | Prim::Cylinder | Prim::Cone if n >= 2 => Stage::Height,
            Prim::TruncatedCone if n >= 2 && d.height_locked.is_some() => Stage::TopRadius,
            Prim::TruncatedCone if n >= 2 => Stage::Height,
            _ => Stage::Point,
        }
    }

    pub fn prompt(self, d: &Draft) -> &'static str {
        let n = d.points.len();
        if self.is_pipe() {
            return match d.profiles.first() {
                None => "Pick the curve to run the pipe along (or select it first)",
                Some(_) => "Move away from the curve or type the radius. Tab or click switches fields; a click sets it, Enter makes the pipe, Esc cancels",
            };
        }
        match (self, self.stage(d)) {
            (Prim::Ellipsoid, Stage::Height) => "Move to set the third radius (out of the plane), or type it, then click",
            (Prim::Ellipsoid, _) => {
                ["Pick center", "Pick the first radius (its direction too), or type it", "Pick the second radius, square to the first, or type it"]
                    [n.min(2)]
            }
            (_, Stage::Height) => "Move to set the height (or type it), click to place",
            (_, Stage::TopRadius) => "Pick the top radius",
            (Prim::Box, _) => ["Pick first corner", "Pick opposite corner, or type width,height"][n.min(1)],
            (Prim::Sphere, _) => ["Pick center", "Pick radius, or type it"][n.min(1)],
            (Prim::Torus, _) => ["Pick center", "Pick ring radius, or type it", "Pick tube radius"][n.min(2)],
            (Prim::TruncatedCone, _) => ["Pick base center", "Pick base radius, or type it"][n.min(1)],
            (_, _) => ["Pick base center", "Pick radius, or type it"][n.min(1)],
        }
    }

    /// The sizes its input box shows, in the order they're set.
    pub fn field_labels(self) -> &'static [&'static str] {
        match self {
            Prim::Box => &["Width", "Depth", "Height"],
            Prim::Cylinder | Prim::Cone => &["Radius", "Height"],
            Prim::TruncatedCone => &["Base r", "Height", "Top r"],
            Prim::Sphere => &["Radius"],
            Prim::Torus => &["Ring r", "Tube r"],
            Prim::Ellipsoid => &["Radius 1", "Radius 2", "Radius 3"],
            Prim::Pipe | Prim::PipeRound => &[],
        }
    }

    /// The field the current step sets (a box's base sets Width and Depth).
    pub fn step_field(self, d: &Draft) -> usize {
        let n = d.points.len();
        match (self, self.stage(d)) {
            (Prim::Box | Prim::Ellipsoid, Stage::Height) => 2,
            (_, Stage::Height) => 1,
            (_, Stage::TopRadius) => 2,
            (Prim::Torus | Prim::Ellipsoid, _) if n >= 2 => 1,
            _ => 0,
        }
    }

    /// The sizes the placed points have already set, by field.
    pub fn set_values(self, d: &Draft) -> Vec<Option<f64>> {
        let p = &d.points;
        let n = d.plane.unwrap_or(ViewKind::Top).plane_normal().abs();
        let r0 = (p.len() >= 2).then(|| flat(p[1] - p[0], n).length());
        match self {
            Prim::Box => {
                let (r, u) = d.plane.unwrap_or(ViewKind::Top).plane_axes();
                let wd = (p.len() >= 2).then(|| (p[1] - p[0]).dot(r).abs());
                let dd = (p.len() >= 2).then(|| (p[1] - p[0]).dot(u).abs());
                vec![wd, dd, None]
            }
            Prim::Cylinder | Prim::Cone => vec![r0, None],
            Prim::TruncatedCone => vec![r0, d.height_locked, None],
            Prim::Sphere => vec![None],
            Prim::Torus => vec![r0, None],
            Prim::Ellipsoid => {
                let r1 = (p.len() >= 3).then(|| {
                    let v = n.cross(flat(p[1] - p[0], n).normalize_or_zero());
                    (p[2] - p[0]).dot(v).abs()
                });
                vec![r0, r1, None]
            }
            Prim::Pipe | Prim::PipeRound => vec![],
        }
    }

    /// What the cursor at `q` gives the current step (a box's base: width
    /// and depth).
    pub fn live_values(self, d: &Draft, q: DVec3) -> [f64; 2] {
        let p = &d.points;
        let Some(&c) = p.first() else { return [0.0; 2] };
        let plane = d.plane.unwrap_or(ViewKind::Top);
        let n = plane.plane_normal().abs();
        let dist = flat(q - c, n).length();
        match (self, p.len()) {
            (Prim::Box, 1) => {
                let (r, u) = plane.plane_axes();
                [(q - c).dot(r).abs(), (q - c).dot(u).abs()]
            }
            (Prim::Torus, 2) => [(dist - flat(p[1] - c, n).length()).abs(), 0.0],
            (Prim::Ellipsoid, 2) => {
                let v = n.cross(flat(p[1] - c, n).normalize_or_zero());
                [(q - c).dot(v).abs(), 0.0]
            }
            _ => [dist, 0.0],
        }
    }

    /// Origin of the height axis: the base's center.
    pub fn base_center(self, d: &Draft) -> Option<DVec3> {
        match (self, d.points.as_slice()) {
            (Prim::Box, [a, c, ..]) => Some((*a + *c) * 0.5),
            (_, [c, ..]) => Some(*c),
            _ => None,
        }
    }

    /// The solid as it would be with `cursor` setting the current step.
    pub fn recipe(self, d: &Draft, view: ViewKind, cursor: Option<DVec3>) -> Option<SolidRecipe> {
        let n = view.plane_normal().abs();
        let p = &d.points;
        let h = d.height_locked.unwrap_or(d.height);
        let radius = |c: DVec3, q: DVec3| flat(q - c, n).length();
        if self.is_pipe() {
            // The live radius (`height`, set by the app from the cursor or what's typed).
            let path = d.profiles.first()?.clone();
            let (r0, r1) = pipe_radii(d);
            let r1 = r1.filter(|_| !path.is_closed());
            return (r0 > 1e-9 && r1.is_none_or(|r| r > 1e-9)).then_some(SolidRecipe::Pipe { path, radius: r0, end_radius: r1, cap: self.cap() });
        }
        match self {
            Prim::Box => {
                let profile = rect(*p.first()?, *p.get(1)?, view)?;
                (h.abs() > 1e-9).then(|| SolidRecipe::Extrude { profile, holes: vec![], direction: n * h })
            }
            Prim::Cylinder => {
                let r = radius(p[0], *p.get(1)?);
                (h.abs() > 1e-9 && r > 1e-9).then(|| SolidRecipe::Extrude {
                    profile: Curve::Circle { center: p[0], normal: n, radius: r },
                    holes: vec![],
                    direction: n * h,
                })
            }
            Prim::Cone | Prim::TruncatedCone => {
                let r = radius(p[0], *p.get(1)?);
                let top = match (self, d.height_locked) {
                    (Prim::Cone, _) => 0.0,
                    // Height step of a truncated cone: preview it as a pointed
                    // cone until the next step sets the top radius.
                    (_, None) => 0.0,
                    (_, Some(_)) => cursor.or_else(|| p.get(2).copied()).map(|q| radius(p[0], q))?,
                };
                (h.abs() > 1e-9 && r > 1e-9).then_some(SolidRecipe::Cone { base: p[0], axis: n * h, base_radius: r, top_radius: top })
            }
            Prim::Sphere => {
                let r = cursor.or_else(|| p.get(1).copied()).map(|q| (q - p[0]).length())?;
                (r > 1e-9).then_some(SolidRecipe::Sphere { center: *p.first()?, radius: r })
            }
            Prim::Ellipsoid => {
                let c = *p.first()?;
                let ua = flat(*p.get(1)? - c, n);
                let a = ua.length();
                if a < 1e-9 {
                    return None;
                }
                let u = ua / a;
                let v = n.cross(u);
                let q = p.get(2).copied().or(cursor)?;
                let b = flat(q - c, n).dot(v).abs();
                // Until the third radius is pulled, show it as round as the second.
                let cz = if p.len() >= 3 { h.abs() } else { b };
                (b > 1e-9 && cz > 1e-9).then_some(SolidRecipe::Ellipsoid { center: c, axes: [u * a, v * b, n * cz] })
            }
            Prim::Pipe | Prim::PipeRound => None,
            Prim::Torus => {
                let major = radius(*p.first()?, *p.get(1)?);
                let q = cursor.or_else(|| p.get(2).copied())?;
                let minor = (radius(p[0], q) - major).abs();
                (minor > 1e-9 && major > minor).then_some(SolidRecipe::Torus { center: p[0], normal: n, major, minor })
            }
        }
    }

    /// A click (or a typed value placed with a click).
    pub fn click(self, d: &mut Draft, p: DVec3, view: ViewKind) -> Step {
        d.plane.get_or_insert(view);
        let view = d.plane.unwrap();
        if self.is_pipe() {
            // Picking the curve is the app's job (it needs the scene); here a
            // click sets the active radius, then moves to the end radius (or
            // makes the pipe once nothing's left to set).
            let Some(path) = d.profiles.first() else { return Step::Continue };
            let live = d.height.abs();
            if live < 1e-9 {
                return Step::Invalid("Radius can't be zero".into());
            }
            d.pipe_r[d.pipe_field] = Some(live);
            if !path.is_closed() && d.pipe_field == 0 && d.pipe_r[1].is_none() {
                d.pipe_field = 1;
                return Step::Continue;
            }
            return self.pipe_done(d);
        }
        match self.stage(d) {
            Stage::Point => {
                d.points.push(p);
                let needed = match self {
                    Prim::Sphere => 2,
                    Prim::Torus => 3,
                    _ => usize::MAX,
                };
                if self == Prim::Box && d.points.len() == 2 && rect(d.points[0], d.points[1], view).is_none() {
                    d.points.pop();
                    return Step::Invalid("Box base has zero width or depth".into());
                }
                if d.points.len() == needed {
                    return match self.recipe(d, view, None) {
                        Some(r) => Step::Done(Command::AddSolid(r)),
                        None => {
                            d.points.pop();
                            Step::Invalid(match self {
                                Prim::Torus => "Tube radius must be smaller than the ring radius".into(),
                                _ => "Radius can't be zero".into(),
                            })
                        }
                    };
                }
                Step::Continue
            }
            Stage::Height => {
                if d.height.abs() < 1e-9 {
                    return Step::Invalid("Height can't be zero".into());
                }
                if self == Prim::TruncatedCone {
                    d.height_locked = Some(d.height);
                    return Step::Continue;
                }
                match self.recipe(d, view, None) {
                    Some(r) => Step::Done(Command::AddSolid(r)),
                    None => Step::Invalid("That shape has no size".into()),
                }
            }
            Stage::TopRadius => match self.recipe(d, view, Some(p)) {
                Some(r) => Step::Done(Command::AddSolid(r)),
                None => Step::Invalid("Top radius can't be negative".into()),
            },
        }
    }
}

fn flat(v: DVec3, n: DVec3) -> DVec3 {
    v - n * v.dot(n)
}

fn circle(c: DVec3, n: DVec3, r: f64) -> Vec<DVec3> {
    let (u, v) = basis(n);
    (0..=64).map(|i| i as f64 / 64.0 * std::f64::consts::TAU).map(|t| c + (u * t.cos() + v * t.sin()) * r).collect()
}

/// The pipe's start radius and (open curves) end radius as the draft has
/// them: the active field is the live value (`height`: cursor, typed, or its
/// set value); the end follows the start until it's set.
pub fn pipe_radii(d: &Draft) -> (f64, Option<f64>) {
    let live = d.height.abs();
    let get = |k: usize| if d.pipe_field == k { Some(live) } else { d.pipe_r[k] };
    let r0 = get(0).unwrap_or(live);
    let closed = d.profiles.first().is_some_and(|c| c.is_closed());
    let r1 = (!closed).then(|| get(1).unwrap_or(r0));
    (r0, r1)
}

impl Prim {
    /// Make the pipe from what the draft has now (Enter).
    pub fn pipe_done(self, d: &Draft) -> Step {
        let (r0, r1) = pipe_radii(d);
        if r0 < 1e-9 || r1.is_some_and(|r| r < 1e-9) {
            return Step::Invalid("Radius can't be zero".into());
        }
        Step::Done(Command::Pipe { id: d.targets[0], radius: r0, end_radius: r1, cap: self.cap() })
    }
}

/// Wireframe of a recipe for the live preview (no kernel work).
pub fn wire(recipe: &SolidRecipe) -> Vec<Vec<DVec3>> {
    let mut out = Vec::new();
    match recipe {
        SolidRecipe::Extrude { profile, direction, .. } => {
            let base = profile.sample(0.02);
            out.push(base.iter().map(|p| *p + *direction).collect());
            out.push(base);
            let rails: Vec<DVec3> = match profile {
                Curve::Circle { center, normal, radius } => {
                    let (u, v) = basis(*normal);
                    [u, -u, v, -v].iter().map(|d| *center + *d * *radius).collect()
                }
                c => c.grips(),
            };
            for r in rails {
                out.push(vec![r, r + *direction]);
            }
        }
        SolidRecipe::Sphere { center, radius } => {
            for n in [DVec3::X, DVec3::Y, DVec3::Z] {
                out.push(circle(*center, n, *radius));
            }
        }
        SolidRecipe::Cone { base, axis, base_radius, top_radius } => {
            let n = axis.normalize();
            out.push(circle(*base, n, *base_radius));
            let top = *base + *axis;
            if *top_radius > 1e-9 {
                out.push(circle(top, n, *top_radius));
            }
            let (u, v) = basis(n);
            for d in [u, -u, v, -v] {
                out.push(vec![*base + d * *base_radius, top + d * *top_radius]);
            }
        }
        SolidRecipe::Ellipsoid { center, axes } => {
            for (i, j) in [(0, 1), (1, 2), (2, 0)] {
                let n = axes[i].cross(axes[j]);
                out.push(kerf_core::geom::ellipse(*center, n, axes[i], axes[j].length()).sample(0.02));
            }
        }
        SolidRecipe::Boolean { target, .. } => out.extend(wire(target)),
        // The rolled outline on the tube's surface.
        SolidRecipe::Wrap { profile, center, axis, front, side, radius, angle, left, .. } => {
            let f = kerf_core::wrap::Frame { center: *center, axis: *axis, front: *front, side: *side, radius: *radius, start: 0.0, across: *side };
            let f = match left {
                Some(l) => kerf_core::wrap::Frame { start: *l, ..f },
                None => f.starting_at(profile),
            }
            .turned(*angle);
            out.push(profile.sample(0.05).into_iter().map(|p| f.map(p, *radius)).collect());
        }
        SolidRecipe::WrapOutline { profile, outline, axis, front, across, shift, left, .. } => {
            if let Ok(o) = kerf_core::wrap::Outline::new(outline, *axis, *front, *across, *shift) {
                let f = o.drawing_frame(*across, *left, profile);
                out.push(profile.sample(0.05).into_iter().map(|p| o.map(f.angle(p), (p - o.centroid).dot(*axis), 0.0)).collect());
            }
        }
        SolidRecipe::Array { .. } | SolidRecipe::Group { .. } => {
            for copy in recipe.array_copies() {
                out.extend(wire(&copy));
            }
        }
        SolidRecipe::Fillet { base, .. } | SolidRecipe::Chamfer { base, .. } => out.extend(wire(base)),
        // Primitives never produce a revolve; drawn as its profile for completeness.
        SolidRecipe::Revolve { profile, .. } => out.push(profile.sample(0.05)),
        // The path and rings along it, tapering if the radius does.
        SolidRecipe::Pipe { path, radius, end_radius, .. } => {
            let pts = path.sample(0.02);
            let r1 = end_radius.filter(|_| !path.is_closed()).unwrap_or(*radius);
            let total: f64 = pts.windows(2).map(|w| w[0].distance(w[1])).sum::<f64>().max(1e-9);
            let rings = 12usize;
            let mut along = 0.0;
            let mut next = 0usize;
            for (k, w) in pts.windows(2).enumerate() {
                let t = along / total;
                if t * rings as f64 >= next as f64 || k == 0 {
                    if let Some(n) = (w[1] - w[0]).try_normalize() {
                        out.push(circle(w[0], n, radius + (r1 - radius) * t));
                    }
                    next += 1;
                }
                along += w[0].distance(w[1]);
            }
            if let [.., a, b] = pts.as_slice() {
                if let Some(n) = (*b - *a).try_normalize() {
                    out.push(circle(*b, n, r1));
                }
            }
            out.push(pts);
        }
        // The path and its sections; a loft's sections.
        SolidRecipe::Sweep { path, sections, .. } => {
            out.push(path.sample(0.02));
            out.extend(sections.iter().map(|c| c.sample(0.02)));
        }
        SolidRecipe::Loft { sections } => out.extend(sections.iter().map(|c| c.sample(0.02))),
        SolidRecipe::Torus { center, normal, major, minor } => {
            let n = normal.normalize();
            out.push(circle(*center, n, major + minor));
            out.push(circle(*center, n, major - minor));
            out.push(circle(*center + n * *minor, n, *major));
            out.push(circle(*center - n * *minor, n, *major));
        }
        // An imported solid has no recipe to sketch without the kernel.
        SolidRecipe::Imported { .. } => {}
    }
    out
}

/// Preview while drawing: the full solid once it has a size, otherwise
/// the base so far (rectangle or circle).
pub fn preview(prim: Prim, d: &Draft, view: ViewKind, cursor: Option<DVec3>) -> Vec<Vec<DVec3>> {
    let view = d.plane.unwrap_or(view);
    if prim.is_pipe() {
        return prim.recipe(d, view, cursor).map(|r| wire(&r)).unwrap_or_default();
    }
    let n = view.plane_normal().abs();
    let p = &d.points;
    let stage = prim.stage(d);
    // Ellipsoid's second radius: the cursor is that radius, live (as a
    // placed point it would jump ahead to the third-radius step).
    if prim == Prim::Ellipsoid && stage == Stage::Point && p.len() == 2 {
        if let Some(r) = prim.recipe(d, view, cursor) {
            return wire(&r);
        }
    }
    // Fill in the point the cursor is about to place.
    let mut probe = d.clone();
    if stage == Stage::Point {
        if let Some(c) = cursor {
            probe.points.push(c);
        }
    }
    let solid_ready = match prim {
        Prim::Sphere => probe.points.len() >= 2,
        Prim::Torus => probe.points.len() >= 3,
        Prim::Ellipsoid => probe.points.len() >= 3,
        _ => stage != Stage::Point,
    };
    if solid_ready {
        let c = if stage == Stage::TopRadius { cursor } else { None };
        if let Some(r) = prim.recipe(&probe, view, c) {
            return wire(&r);
        }
    }
    match (prim, probe.points.as_slice()) {
        (Prim::Box, [a, c, ..]) => rect(*a, *c, view).map(|r| vec![r.sample(0.0)]).unwrap_or_default(),
        (_, [c, q, ..]) => vec![circle(*c, n, flat(*q - *c, n).length()), vec![*c, *q]],
        _ => {
            let _ = p;
            vec![]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f64, y: f64) -> DVec3 {
        DVec3::new(x, y, 0.0)
    }

    #[test]
    fn ellipsoid_previews_while_picking_the_second_radius() {
        let mut d = Draft::default();
        Prim::Ellipsoid.click(&mut d, v(0.0, 0.0), ViewKind::Top);
        Prim::Ellipsoid.click(&mut d, v(10.0, 0.0), ViewKind::Top);
        // Cursor 4 off the first axis: a 10 x 4 x 4 preview, three ellipses.
        let wires = preview(Prim::Ellipsoid, &d, ViewKind::Top, Some(v(3.0, 4.0)));
        assert_eq!(wires.len(), 3);
        let max_y = wires.iter().flatten().map(|p| p.y).fold(f64::MIN, f64::max);
        assert!((max_y - 4.0).abs() < 1e-3, "{max_y}");
    }

    #[test]
    fn box_in_three_clicks() {
        let mut d = Draft::default();
        assert!(matches!(Prim::Box.click(&mut d, v(0.0, 0.0), ViewKind::Top), Step::Continue));
        assert!(matches!(Prim::Box.click(&mut d, v(10.0, 5.0), ViewKind::Top), Step::Continue));
        assert_eq!(Prim::Box.stage(&d), Stage::Height);
        d.height = 4.0;
        let Step::Done(Command::AddSolid(SolidRecipe::Extrude { direction, .. })) = Prim::Box.click(&mut d, v(0.0, 0.0), ViewKind::Top)
        else {
            panic!()
        };
        assert_eq!(direction, DVec3::Z * 4.0);
    }

    #[test]
    fn truncated_cone_locks_height_then_takes_top_radius() {
        let mut d = Draft::default();
        Prim::TruncatedCone.click(&mut d, v(0.0, 0.0), ViewKind::Front);
        Prim::TruncatedCone.click(&mut d, DVec3::new(5.0, 0.0, 0.0), ViewKind::Front);
        d.height = 8.0;
        let during_height = preview(Prim::TruncatedCone, &d, ViewKind::Front, Some(DVec3::new(9.0, 0.0, 0.0)));
        assert!(during_height.len() > 2, "height step previews the full shape, not just the base circle");
        assert!(matches!(Prim::TruncatedCone.click(&mut d, v(0.0, 0.0), ViewKind::Front), Step::Continue));
        assert_eq!(Prim::TruncatedCone.stage(&d), Stage::TopRadius);
        let Step::Done(Command::AddSolid(SolidRecipe::Cone { axis, base_radius, top_radius, .. })) =
            Prim::TruncatedCone.click(&mut d, DVec3::new(2.0, 0.0, 0.0), ViewKind::Front)
        else {
            panic!()
        };
        assert_eq!(axis, DVec3::Y * 8.0, "Front plane: height goes along Y");
        assert_eq!((base_radius, top_radius), (5.0, 2.0));
    }

    #[test]
    fn sphere_and_torus_finish_on_their_last_point() {
        let mut d = Draft::default();
        Prim::Sphere.click(&mut d, v(0.0, 0.0), ViewKind::Top);
        assert!(matches!(Prim::Sphere.click(&mut d, v(3.0, 4.0), ViewKind::Top), Step::Done(_)));
        let mut d = Draft::default();
        Prim::Torus.click(&mut d, v(0.0, 0.0), ViewKind::Top);
        Prim::Torus.click(&mut d, v(10.0, 0.0), ViewKind::Top);
        assert!(matches!(Prim::Torus.click(&mut d, v(25.0, 0.0), ViewKind::Top), Step::Invalid(_)), "tube bigger than ring");
        let Step::Done(Command::AddSolid(SolidRecipe::Torus { major, minor, .. })) = Prim::Torus.click(&mut d, v(12.0, 0.0), ViewKind::Top)
        else {
            panic!()
        };
        assert_eq!((major, minor), (10.0, 2.0));
    }
}

#[cfg(test)]
mod pipe_tests {
    use super::*;
    use glam::DVec3;

    #[test]
    fn pipe_fields() {
        let mut d = Draft::default();
        d.targets = vec![1];
        d.profiles = vec![Curve::Polyline { points: vec![DVec3::ZERO, DVec3::X * 10.0], closed: false }];
        // Start radius follows the cursor; the end follows the start.
        d.height = 2.0;
        assert_eq!(pipe_radii(&d), (2.0, Some(2.0)));
        // A click sets the start and moves to the end.
        assert!(matches!(Prim::Pipe.click(&mut d, DVec3::ZERO, ViewKind::Top), Step::Continue));
        assert_eq!((d.pipe_r, d.pipe_field), ([Some(2.0), None], 1));
        d.height = 0.5;
        assert_eq!(pipe_radii(&d), (2.0, Some(0.5)));
        // The second click makes it.
        assert!(matches!(Prim::PipeRound.click(&mut d, DVec3::ZERO, ViewKind::Top), Step::Done(Command::Pipe { radius, end_radius: Some(e), cap: kerf_core::doc::PipeCap::Round, .. }) if radius == 2.0 && e == 0.5));
        // A closed curve has one radius: one click makes it.
        let mut c = Draft::default();
        c.targets = vec![1];
        c.profiles = vec![Curve::Circle { center: DVec3::ZERO, normal: DVec3::Z, radius: 5.0 }];
        c.height = 1.0;
        assert_eq!(pipe_radii(&c), (1.0, None));
        assert!(matches!(Prim::Pipe.click(&mut c, DVec3::ZERO, ViewKind::Top), Step::Done(Command::Pipe { end_radius: None, .. })));
    }
    #[test]
    fn input_box_fields_follow_the_steps() {
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        let mut d = Draft::default();
        d.plane = Some(ViewKind::Top);
        d.points = vec![v(0.0, 0.0)];
        assert_eq!(Prim::Box.field_labels(), &["Width", "Depth", "Height"]);
        assert_eq!(Prim::Box.step_field(&d), 0);
        assert_eq!(Prim::Box.live_values(&d, v(4.0, -3.0)), [4.0, 3.0]);
        d.points.push(v(4.0, -3.0));
        assert_eq!(Prim::Box.step_field(&d), 2);
        assert_eq!(Prim::Box.set_values(&d), vec![Some(4.0), Some(3.0), None]);
        // Torus: ring set, the tube is the cursor's distance past the ring.
        let mut t = Draft::default();
        t.plane = Some(ViewKind::Top);
        t.points = vec![v(0.0, 0.0), v(10.0, 0.0)];
        assert_eq!(Prim::Torus.step_field(&t), 1);
        assert!((Prim::Torus.live_values(&t, v(0.0, 12.0))[0] - 2.0).abs() < 1e-12);
    }

}
