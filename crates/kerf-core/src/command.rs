//! Text commands. The same grammar drives the GUI command box and the CLI,
//! so anything you can click, Claude can type.
//!
//! ```text
//! line 0,0 10,0
//! polyline 0,0 10,0 10,5 0,5 close
//! rect 0,0 10,5
//! circle 0,0 4
//! arc 0,0 5,5 10,0
//! bezier 0,0 10,0>15,5 10,10 close   (anchor[<in][>out]; one handle mirrors)
//! trim 3 5,2            (cut curve 3 back to its crossings; removes the piece near 5,2)
//! fillet 1 3 13,7       (round curve 1's corner nearest 13,7 with radius 3)
//! chamfer 1 3 -14,7     (cut that corner back 3 along each side; 45° on a square corner)
//! fillet 5 2 0,0,10 10,0,5   (solid 5: round the edges nearest those points, radius 2)
//! chamfer 5 1 0,0,10    (solid 5: cut those edges back 1 on both faces)
//! chamfer 5 3,1 0,0,10  (uneven, a ramp: 3 along the flat face, 1 along the other)
//!                        Inside edges (a boss meeting a base) fill in: a fillet
//!                        there is a smooth transition, a chamfer a ramp.
//! move 1 2 10,0         (move objects by dx,dy[,dz])
//! copy 1 0,20           (duplicate objects with an offset)
//! rotate 1 2 0,0 90     (objects, center, angle: degrees, or 1.5rad / pi/2;
//!                        optional axis x|y|z, default z)
//! revolve 1 0,0 0,10 [180]   (curves, two axis points, angle: default a full turn;
//!                        open curves are closed with straight lines to the axis;
//!                        the curves are kept)
//! mirror 1 2 0,0 0,10 [delete]   (objects, two points on the mirror line; copies by
//!                        default, `delete` moves the originals instead;
//!                        optional x|y|z picks the view plane's normal, default z)
//! union 1 2 3         (solids merged into one)
//! subtract 1 2 3      (cut 2 and 3 out of 1; `subtract 1 4 / 2 3` cuts from both 1 and 4)
//! intersect 1 2       (keep only what all of them share; a result that falls
//!                        apart becomes one object per separate solid)
//! split 4             (break an older boolean result that fell apart into its pieces)
//! scale 1 2 0,0 1.5     (objects, base point, factor: grows everything from the base)
//! grip 3 2 15,9         (move curve 3's control point #2 to 15,9)
//! join 1 2 3
//! explode 4
//! polygon 0,0 6 10 [flats|side]   (center, sides, size: corner radius by default)
//! ellipse 0,0 10 5 [30]  (center, two radii, optional rotation in degrees; Top plane)
//! ellipsoid 0,0,5 10 6 4 (center, radii along x, y, z)
//! cut 4 -2 [7]          (extrude curve 4 by -2 and subtract it from the solids it meets, or 7)
//! boss 4 3 [7]          (extrude curve 4 by 3 and join it to the solids it meets, or 7)
//! hole 10,6,6 5 8 [-z] [7]   (drill ⌀5, 8 deep, from a point on a surface; default straight down)
//! recess torx T6 0,0,4 1   /  recess hex 2.5 0,0,4 2   (drive socket, depth, down from the point)
//! pipe 4 1 [0.5] [round] (a tube along curve 4, which stays: radius 1, tapering to 0.5 at
//!                        the end of an open curve; flat caps unless `round`; closed curves: one radius)
//! sweep 4 5 6 [at 0,0.3,1] [up 0,0,1] [smooth]   (closed sections 5, 6 dragged along
//!                        path 4, all kept. Sections are drawn on the Top plane around 0,0
//!                        as seen looking along the path: +x to its right, +y up. Several
//!                        blend span by span, exact at each; `smooth` fits one surface)
//! loft 5 6 7            (a smooth solid through closed curves where they are, in order)
//! array 5 0,0 60 [90] [x|y|z]   (polar array: 60 copies of 5 around 0,0, about Z unless
//!                        given; all the way around, or spread over 90°. Solids become one
//!                        live array object; curves get separate copies. `explode` splits it.)
//! box 0,0 10,5 3        (corners on the Top plane, then height)
//! cylinder 0,0 4 10     (center, radius, height)
//! sphere 0,0,5 5        (center, radius)
//! cone 0,0 4 10         (center, base radius, height)
//! tcone 0,0 4 2 10      (center, base radius, top radius, height)
//! torus 0,0 10 2        (center, ring radius, tube radius)
//! extrude 3 20          (object id, or `last`; several ids extrude together, inner curves become holes)
//! delete 3 4
//! text "GR1" font "Helvetica Bold" height 3 at 0,-24 [plane top|front|right]
//!                       (one line as closed curves; height is the cap height; at is the
//!                        baseline's start; quotes for spaces; default Helvetica 5, top, at 0,0)
//! layer new Sketch      (also: rename <layer> <name>, color <layer> #RRGGBB|red..., show|hide|lock|unlock <layer>,
//!                        current <layer>, move <ids> / <layer>, delete <layer>; a layer is its id or name)
//! ```
//! Points are `x,y` (z = 0, the Top construction plane) or `x,y,z`.

use crate::doc::{BoolOp, Document, ObjectId, ObjectKind, SolidRecipe};
use crate::geom::{BezierNode, Curve};
use anyhow::{Context, anyhow, bail, ensure};
use glam::DVec3;

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    AddCurve(Curve),
    /// Extrude closed curves together: nested ones become holes.
    /// `back`: also this far the other way (two-sided), 0 for one side.
    Extrude { ids: Vec<ObjectId>, distance: f64, back: f64 },
    Delete(Vec<ObjectId>),
    /// Rename objects (shown in the app, and the part names in a STEP).
    Name { ids: Vec<ObjectId>, name: String },
    Trim { id: ObjectId, near: DVec3 },
    Join(Vec<ObjectId>),
    Explode(Vec<ObjectId>),
    Corner { id: ObjectId, near: DVec3, op: crate::curves::CornerOp },
    /// Fillet or chamfer a solid's edges, given as points on (or near) them.
    /// `second`: an uneven chamfer's distance along the edges' other face.
    EdgeFinish { id: ObjectId, edges: Vec<DVec3>, op: crate::curves::CornerOp, second: Option<f64> },
    Move { ids: Vec<ObjectId>, delta: DVec3 },
    Copy { ids: Vec<ObjectId>, delta: DVec3 },
    MoveGrip { id: ObjectId, index: usize, to: DVec3 },
    /// Revolve curves around the axis through `a` and `b` by `angle` radians.
    Revolve { ids: Vec<ObjectId>, a: DVec3, b: DVec3, angle: f64 },
    /// Union or intersect `targets` and `tools` together, or cut all the
    /// tools out of each target. Baked: the inputs are removed.
    /// `group`: a result in separate pieces stays one object (else one per piece).
    Boolean { op: BoolOp, targets: Vec<ObjectId>, tools: Vec<ObjectId>, group: bool },
    /// Break boolean results made of separate solids into one object each.
    Split(Vec<ObjectId>),
    /// Extrude a curve and subtract it from (or `join` it to) solids: the
    /// given ones, or every solid it overlaps.
    Feature { curve: ObjectId, distance: f64, join: bool, targets: Vec<ObjectId> },
    /// A cutting solid (hole, recess) subtracted from the given solids, or the
    /// ones it overlaps.
    CutWith { cutter: SolidRecipe, targets: Vec<ObjectId>, what: &'static str },
    /// Scale objects uniformly by `factor` about `center`.
    Scale { ids: Vec<ObjectId>, center: DVec3, factor: f64 },
    /// Mirror objects across the line `a`-`b` in the plane with this normal.
    /// `keep` leaves the originals and adds mirrored copies.
    Mirror { ids: Vec<ObjectId>, a: DVec3, b: DVec3, normal: DVec3, keep: bool },
    /// Polar array: `count` copies around the line through `center` along
    /// `axis`, spanning `angle` radians (2π: all the way round, evenly).
    Array { ids: Vec<ObjectId>, center: DVec3, axis: DVec3, count: usize, angle: f64 },
    /// Rotate objects by `angle` radians about the line through `center` along `axis`.
    Rotate { ids: Vec<ObjectId>, center: DVec3, axis: DVec3, angle: f64 },
    /// Paste: add these objects as new ones.
    AddObjects(Vec<ObjectKind>),
    /// A primitive solid.
    AddSolid(SolidRecipe),
    /// A pipe along a curve (the curve is kept).
    Pipe { id: ObjectId, radius: f64, end_radius: Option<f64>, cap: crate::doc::PipeCap },
    /// Closed sections swept along a path (all kept). Sections are drawn on
    /// the Top plane around 0,0 as seen looking along the path: +x to its
    /// right, +y up. `at`: where each sits, 0 (start) to 1 (end) by length.
    Sweep { path: ObjectId, sections: Vec<ObjectId>, at: Option<Vec<f64>>, up: Option<DVec3>, smooth: bool },
    /// A smooth solid through closed curves where they are, in order (kept).
    Loft { ids: Vec<ObjectId> },
    /// A flat shape rolled onto the tube a circle stands for: a cutter
    /// `depth` deep (default a quarter of the radius), or with `as_curve`
    /// the rolled curve itself. The shape is kept.
    /// Shapes wrapped together (one left edge, or a frame's), onto `circle`
    /// (a circle or any flat closed outline).
    Wrap { shapes: Vec<ObjectId>, circle: ObjectId, depth: Option<f64>, as_curve: bool, angle: f64 },
    /// A copy of a curve `distance` away, on the side `toward` is on (the curve is kept).
    Offset { id: ObjectId, distance: f64, toward: DVec3 },
    /// Layers: create, rename, recolor, show/hide, lock, make current, move
    /// objects onto one, delete.
    Layer(LayerOp),
    /// A line of text as closed curves: cap height `height`, the baseline's
    /// start at `at`, lying on the view plane `plane` (reading as seen there).
    Text { text: String, font: Option<String>, height: f64, at: DVec3, plane: TextPlane },
    /// Every solid in a STEP file, exact, named after its part (or the file).
    Import { path: String },
}

/// Which plane text lies on: Top (z = const), Front (y = const, reading
/// along +x, up +z) or Right (x = const, reading along +y, up +z).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPlane {
    Top,
    Front,
    Right,
}

impl TextPlane {
    /// The text's right and up directions in the world.
    pub fn axes(self) -> (DVec3, DVec3) {
        match self {
            TextPlane::Top => (DVec3::X, DVec3::Y),
            TextPlane::Front => (DVec3::X, DVec3::Z),
            TextPlane::Right => (DVec3::Y, DVec3::Z),
        }
    }
}

/// Text curves laid out flat (from `text::text_curves`) moved onto `plane`
/// with the baseline's start at `at`.
pub fn place_text(curves: &[Curve], at: DVec3, plane: TextPlane) -> Vec<Curve> {
    let (r, u) = plane.axes();
    let m = glam::DMat3::from_cols(r, u, r.cross(u));
    let x = crate::xform::Xform { m, t: at };
    curves.iter().map(|c| c.transformed(&x)).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub enum LayerOp {
    New { name: String },
    Rename { layer: crate::doc::LayerId, name: String },
    Color { layer: crate::doc::LayerId, color: [u8; 3] },
    Show { layer: crate::doc::LayerId, on: bool },
    Lock { layer: crate::doc::LayerId, on: bool },
    Current { layer: crate::doc::LayerId },
    Move { ids: Vec<ObjectId>, layer: crate::doc::LayerId },
    /// Its objects move to the layer before it (or after, for the first).
    Delete { layer: crate::doc::LayerId },
}

/// What a command did, for the status bar and CLI output.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Created(ObjectId),
    Deleted(Vec<ObjectId>),
    /// Objects replaced by others (trim, join, explode).
    Changed { created: Vec<ObjectId>, deleted: Vec<ObjectId> },
    /// Objects edited in place (move, control points).
    Modified(Vec<ObjectId>),
}

pub const COMMAND_NAMES: &[&str] = &["line", "polyline", "rect", "circle", "arc", "bezier", "trim", "join", "explode", "fillet", "chamfer", "move", "copy", "grip", "rotate", "array", "mirror", "revolve", "union", "subtract", "intersect", "split", "scale", "polygon", "ellipse", "ellipsoid", "pipe", "sweep", "loft", "offset", "wrap", "cut", "boss", "hole", "recess", "box", "cylinder", "sphere", "cone", "tcone", "torus", "extrude", "delete", "name", "layer", "text", "import"];

pub fn parse(input: &str, doc: &Document) -> anyhow::Result<Command> {
    if input.trim_start().get(..5).is_some_and(|w| w.eq_ignore_ascii_case("text ")) {
        return parse_text(input.trim_start()[5..].trim());
    }
    if input.trim_start().get(..7).is_some_and(|w| w.eq_ignore_ascii_case("import ")) {
        let path = input.trim_start()[7..].trim().trim_matches(|c| c == '"' || c == '\'');
        ensure!(!path.is_empty(), "import needs a STEP file: import part.step");
        return Ok(Command::Import { path: path.to_string() });
    }
    let mut words = input.split_whitespace();
    let name = words.next().ok_or_else(|| anyhow!("empty command"))?.to_ascii_lowercase();
    let args: Vec<&str> = words.collect();
    let pts = |args: &[&str]| args.iter().map(|a| parse_point(a)).collect::<anyhow::Result<Vec<_>>>();

    Ok(match name.as_str() {
        "line" => {
            let p = pts(&args)?;
            ensure!(p.len() == 2, "line needs 2 points: line x,y x,y");
            Command::AddCurve(Curve::Line { a: p[0], b: p[1] })
        }
        "polyline" | "pl" => {
            let closed = args.last().is_some_and(|a| a.eq_ignore_ascii_case("close"));
            let p = pts(if closed { &args[..args.len() - 1] } else { &args })?;
            ensure!(p.len() >= 2, "polyline needs at least 2 points");
            ensure!(!closed || p.len() >= 3, "a closed polyline needs at least 3 points");
            Command::AddCurve(Curve::Polyline { points: p, closed })
        }
        "rect" | "rectangle" => {
            let p = pts(&args)?;
            ensure!(p.len() == 2, "rect needs 2 opposite corners: rect x,y x,y");
            ensure!((p[0].z - p[1].z).abs() < 1e-12, "rect corners must share a z (draw on the Top plane)");
            let (a, c) = (p[0], p[1]);
            ensure!((a.x - c.x).abs() > 1e-12 && (a.y - c.y).abs() > 1e-12, "rect has zero width or height");
            Command::AddCurve(Curve::Polyline {
                points: vec![a, DVec3::new(c.x, a.y, a.z), c, DVec3::new(a.x, c.y, a.z)],
                closed: true,
            })
        }
        "circle" => {
            ensure!(args.len() == 2, "circle needs a center and radius: circle x,y r");
            let center = parse_point(args[0])?;
            let radius: f64 = args[1].parse().context("radius must be a number")?;
            ensure!(radius > 0.0, "radius must be positive");
            Command::AddCurve(Curve::Circle { center, normal: DVec3::Z, radius })
        }
        "arc" => {
            let p = pts(&args)?;
            ensure!(p.len() == 3, "arc needs start, point on arc, end: arc x,y x,y x,y");
            ensure!(crate::geom::arc_frame(p[0], p[1], p[2]).is_some(), "arc points are collinear");
            Command::AddCurve(Curve::Arc { start: p[0], mid: p[1], end: p[2] })
        }
        "bezier" | "curve" => {
            let closed = args.last().is_some_and(|a| a.eq_ignore_ascii_case("close"));
            let toks = if closed { &args[..args.len() - 1] } else { &args[..] };
            let nodes = toks.iter().map(|t| parse_node(t)).collect::<anyhow::Result<Vec<_>>>()?;
            ensure!(nodes.len() >= 2, "bezier needs at least 2 anchors");
            Command::AddCurve(Curve::Bezier { nodes, closed })
        }
        "extrude" | "ext" => {
            // `extrude 3 20 back 5`: 20 one way and 5 the other.
            let (args, back) = match args.iter().position(|a| a.eq_ignore_ascii_case("back")) {
                Some(k) => {
                    ensure!(k + 2 == args.len(), "back takes one distance at the end: extrude <id> 20 back 5");
                    let b: f64 = args[k + 1].parse().context("back distance must be a number")?;
                    ensure!(b >= 0.0, "back distance can't be negative");
                    (&args[..k], b)
                }
                None => (&args[..], 0.0),
            };
            ensure!(args.len() >= 2, "extrude needs curves and a distance: extrude <id|last> [<id> ...] 10 [back 5]");
            let distance: f64 = args[args.len() - 1].parse().context("distance must be a number")?;
            ensure!(distance.abs() > 1e-9, "distance can't be zero");
            let ids = args[..args.len() - 1].iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            Command::Extrude { ids, distance, back }
        }
        "trim" => {
            ensure!(args.len() == 2, "trim needs a curve and a point near the piece to remove: trim <id> x,y");
            Command::Trim { id: parse_id(args[0], doc)?, near: parse_point(args[1])? }
        }
        "fillet" | "chamfer" => {
            ensure!(
                args.len() >= 3,
                "{name} needs an object, a size and a point: {name} <curve> 3 x,y (corner) or {name} <solid> 3 x,y,z ... (edges)"
            );
            let id = parse_id(args[0], doc)?;
            // A chamfer may be uneven: `3,1` is 3 along the first face, 1 along the other.
            let (size, second) = match args[1].split_once(',') {
                Some((a, b)) if name == "chamfer" => {
                    (a.parse::<f64>().context("chamfer distances must be numbers: 3,1")?, Some(b.parse::<f64>().context("chamfer distances must be numbers: 3,1")?))
                }
                _ => (args[1].parse::<f64>().context("size must be a number")?, None),
            };
            ensure!(size > 0.0 && second.is_none_or(|s| s > 0.0), "size must be positive");
            let op = if name == "fillet" {
                crate::curves::CornerOp::Fillet(size)
            } else {
                crate::curves::CornerOp::Chamfer(size)
            };
            let points = args[2..].iter().map(|a| parse_point(a)).collect::<anyhow::Result<Vec<_>>>()?;
            if matches!(doc.get(id).map(|o| &o.kind), Some(ObjectKind::Solid { .. })) {
                Command::EdgeFinish { id, edges: points, op, second }
            } else {
                ensure!(second.is_none(), "uneven chamfers work on solid edges");
                ensure!(points.len() == 1, "a curve takes one point near the corner");
                Command::Corner { id, near: points[0], op }
            }
        }
        "move" | "copy" => {
            ensure!(args.len() >= 2, "{name} needs objects and an offset: {name} <id> ... dx,dy");
            let delta = parse_point(args[args.len() - 1])?;
            let ids = args[..args.len() - 1].iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            if name == "move" { Command::Move { ids, delta } } else { Command::Copy { ids, delta } }
        }
        "revolve" => {
            // revolve <id> ... ax,ay bx,by [angle]
            let pts_at = args.iter().position(|a| a.contains(',')).ok_or_else(|| anyhow!("revolve needs curves and two axis points: revolve <id> x,y x,y [angle]"))?;
            ensure!(pts_at >= 1 && args.len() >= pts_at + 2, "revolve needs curves and two axis points: revolve <id> x,y x,y [angle]");
            let ids = args[..pts_at].iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            let (a, b) = (parse_point(args[pts_at])?, parse_point(args[pts_at + 1])?);
            let angle = match args.get(pts_at + 2) {
                Some(t) => crate::xform::parse_angle(t)?,
                None => std::f64::consts::TAU,
            };
            Command::Revolve { ids, a, b, angle }
        }
        "union" | "subtract" | "intersect" => {
            let op = match name.as_str() { "union" => BoolOp::Union, "subtract" => BoolOp::Subtract, _ => BoolOp::Intersect };
            // `group`: keep a result in separate pieces as one object.
            let group = args.iter().any(|a| a.eq_ignore_ascii_case("group"));
            let args: Vec<&str> = args.iter().copied().filter(|a| !a.eq_ignore_ascii_case("group")).collect();
            let ids = |xs: &[&str]| xs.iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>();
            let (targets, tools) = match args.iter().position(|a| *a == "/") {
                Some(k) => (ids(&args[..k])?, ids(&args[k + 1..])?),
                None => {
                    ensure!(args.len() >= 2, "{name} needs at least two solids: {name} <id> <id> ...");
                    (ids(&args[..1])?, ids(&args[1..])?)
                }
            };
            ensure!(!(group && op == BoolOp::Union), "union doesn't group (join will, later)");
            Command::Boolean { op, targets, tools, group }
        }
        "pipe" => {
            ensure!(args.len() >= 2, "pipe needs a curve and a radius: pipe <curve> 1 [end radius] [flat|round]");
            let id = parse_id(args[0], doc)?;
            let mut cap = crate::doc::PipeCap::Flat;
            let mut radii = Vec::new();
            for a in &args[1..] {
                match a.to_ascii_lowercase().as_str() {
                    "round" => cap = crate::doc::PipeCap::Round,
                    "flat" => cap = crate::doc::PipeCap::Flat,
                    v => radii.push(v.parse::<f64>().with_context(|| format!("`{v}` isn't a radius (or flat/round)"))?),
                }
            }
            ensure!(!radii.is_empty() && radii.len() <= 2, "pipe takes a radius, and for an open curve an end radius");
            ensure!(radii.iter().all(|r| *r > 0.0), "radius must be positive");
            Command::Pipe { id, radius: radii[0], end_radius: radii.get(1).copied(), cap }
        }
        "layer" | "layers" => parse_layer(&args, doc)?,
        "sweep" => {
            // sweep <path> <section> ... [at 0,0.2,1] [up x,y,z] [smooth]
            let smooth = args.iter().any(|a| a.eq_ignore_ascii_case("smooth"));
            let mut args: Vec<&str> = args.iter().copied().filter(|a| !a.eq_ignore_ascii_case("smooth")).collect();
            let mut at = None;
            let mut up = None;
            while let Some(k) = args.iter().position(|a| a.eq_ignore_ascii_case("at") || a.eq_ignore_ascii_case("up")) {
                let v = *args.get(k + 1).ok_or_else(|| anyhow!("`{}` needs a value: sweep <path> <section> ... at 0,0.5,1 up 0,0,1", args[k]))?;
                if args[k].eq_ignore_ascii_case("at") {
                    let ts = v.split(',').map(|t| t.trim().parse::<f64>().with_context(|| format!("`{t}` isn't a place along the path (0 to 1)"))).collect::<anyhow::Result<Vec<_>>>()?;
                    ensure!(ts.iter().all(|t| (0.0..=1.0).contains(t)), "places along the path run from 0 (start) to 1 (end)");
                    ensure!(ts.windows(2).all(|w| w[1] > w[0]), "places along the path must increase");
                    at = Some(ts);
                } else {
                    up = Some(parse_point(v)?);
                }
                args.drain(k..k + 2);
            }
            ensure!(args.len() >= 2, "sweep needs a path and at least one closed section: sweep <path> <section> ... [at 0,1] [up x,y,z]");
            let ids = args.iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            if let Some(ts) = &at {
                ensure!(ts.len() == ids.len() - 1, "give one place per section ({} sections, {} places)", ids.len() - 1, ts.len());
            }
            Command::Sweep { path: ids[0], sections: ids[1..].to_vec(), at, up, smooth }
        }
        "loft" => {
            ensure!(args.len() >= 2, "loft needs at least two closed curves: loft <curve> <curve> ...");
            Command::Loft { ids: args.iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()? }
        }
        "wrap" => {
            // wrap <shape> <circle> [depth] [at <degrees>] [curve], or with
            // several shapes: wrap <shape> ... / <outline> [depth] ...
            let as_curve = args.iter().any(|a| a.eq_ignore_ascii_case("curve"));
            let mut args: Vec<&str> = args.iter().copied().filter(|a| !a.eq_ignore_ascii_case("curve")).collect();
            let mut angle = 0.0;
            if let Some(k) = args.iter().position(|a| a.eq_ignore_ascii_case("at")) {
                let v = args.get(k + 1).context("`at` needs an angle in degrees: wrap 3 4 at 90")?;
                angle = crate::xform::parse_angle(v)?;
                args.drain(k..k + 2);
            }
            let (shapes, args) = match args.iter().position(|a| *a == "/") {
                Some(k) => {
                    let shapes = args[..k].iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
                    (shapes, args[k + 1..].to_vec())
                }
                None => {
                    ensure!(!args.is_empty(), "wrap needs a flat shape and an outline");
                    (vec![parse_id(args[0], doc)?], args[1..].to_vec())
                }
            };
            ensure!(
                !shapes.is_empty() && (args.len() == 1 || args.len() == 2),
                "wrap needs flat shapes and an outline: wrap <shape> <outline> [depth] [at <deg|%>] [curve], or wrap <shape> ... / <outline> ..."
            );
            let circle = parse_id(args[0], doc)?;
            let depth = match args.get(1) {
                Some(d) => Some(d.parse::<f64>().context("depth must be a number")?),
                None => None,
            };
            ensure!(depth.is_none_or(|d| d > 0.0), "depth must be positive");
            Command::Wrap { shapes, circle, depth, as_curve, angle }
        }
        "offset" => {
            ensure!(args.len() == 3, "offset needs a curve, a distance and a point on the side to go: offset <curve> 2 x,y[,z]");
            let id = parse_id(args[0], doc)?;
            let distance: f64 = args[1].parse().context("distance must be a number")?;
            ensure!(distance > 0.0, "distance must be positive");
            Command::Offset { id, distance, toward: parse_point(args[2])? }
        }
        "cut" | "boss" => {
            ensure!(args.len() >= 2, "{name} needs a curve and a distance: {name} <curve> -2 [<solid> ...]");
            let curve = parse_id(args[0], doc)?;
            let distance: f64 = args[1].parse().context("distance must be a number")?;
            let targets = args[2..].iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            Command::Feature { curve, distance, join: name == "boss", targets }
        }
        "hole" => {
            ensure!(args.len() >= 3, "hole needs a point on a surface, a diameter and a depth: hole x,y,z 5 8 [-z] [<solid>]");
            let at = parse_point(args[0])?;
            let dia: f64 = args[1].parse().context("diameter must be a number")?;
            let depth: f64 = args[2].parse().context("depth must be a number")?;
            ensure!(dia > 0.0 && depth > 0.0, "diameter and depth must be positive");
            let (axis, rest) = axis_arg(&args[3..]);
            let targets = rest.iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            let profile = Curve::Circle { center: at - axis * OVERSHOOT, normal: axis, radius: dia / 2.0 };
            Command::CutWith { cutter: SolidRecipe::Extrude { profile, holes: vec![], direction: axis * (depth + OVERSHOOT) }, targets, what: "hole" }
        }
        "recess" => {
            ensure!(args.len() >= 4, "recess needs a kind, size, point and depth: recess torx T6 x,y,z 1 | recess hex 2.5 x,y,z 2");
            let at = parse_point(args[2])?;
            let depth: f64 = args[3].parse().context("depth must be a number")?;
            ensure!(depth > 0.0, "depth must be positive");
            let (axis, rest) = axis_arg(&args[4..]);
            let targets = rest.iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            let top = at - axis * OVERSHOOT;
            let profile = match args[0].to_ascii_lowercase().as_str() {
                "torx" => {
                    let size = args[1].to_ascii_uppercase();
                    let (_, a, b) = crate::geom::TORX
                        .iter()
                        .find(|t| t.0 == size)
                        .ok_or_else(|| anyhow!("unknown Torx size {size} (T5-T60)"))?;
                    crate::geom::torx(top, axis, *a, *b)
                }
                "hex" => {
                    // Hex socket sized across flats, a flat along the first axis.
                    let af: f64 = args[1].parse().context("hex size (across flats) must be a number")?;
                    let (u, _) = crate::geom::basis(axis);
                    let r = crate::geom::PolySize::Flats.circumradius(6, af);
                    crate::geom::regular_polygon(top, axis, u, 6, r)
                }
                k => bail!("unknown recess `{k}` (torx or hex)"),
            };
            Command::CutWith { cutter: SolidRecipe::Extrude { profile, holes: vec![], direction: axis * (depth + OVERSHOOT) }, targets, what: "recess" }
        }
        "polygon" => {
            ensure!(args.len() >= 3, "polygon needs a center, sides and a size: polygon x,y 6 10 [flats|side]");
            let center = parse_point(args[0])?;
            let sides: usize = args[1].parse().context("sides must be a whole number")?;
            ensure!((3..=200).contains(&sides), "a polygon needs 3 to 200 sides");
            let size: f64 = args[2].parse().context("size must be a number")?;
            ensure!(size > 0.0, "size must be positive");
            let mode = match args.get(3).map(|a| a.to_ascii_lowercase()) {
                Some(m) if m.starts_with("flat") || m == "af" => crate::geom::PolySize::Flats,
                Some(m) if m.starts_with("side") => crate::geom::PolySize::Side,
                _ => crate::geom::PolySize::Corner,
            };
            // A flat side along the bottom.
            let a0 = -std::f64::consts::FRAC_PI_2 + std::f64::consts::PI / sides as f64;
            let first = DVec3::new(a0.cos(), a0.sin(), 0.0);
            let r = mode.circumradius(sides, size);
            Command::AddCurve(crate::geom::regular_polygon(center, DVec3::Z, first, sides, r))
        }
        "ellipse" => {
            ensure!(args.len() >= 3, "ellipse needs a center and two radii: ellipse x,y 10 5 [angle]");
            let center = parse_point(args[0])?;
            let (a, b): (f64, f64) = (args[1].parse().context("radius must be a number")?, args[2].parse().context("radius must be a number")?);
            ensure!(a > 0.0 && b > 0.0, "radii must be positive");
            let ang = match args.get(3) {
                Some(t) => crate::xform::parse_angle(t)?,
                None => 0.0,
            };
            Command::AddCurve(crate::geom::ellipse(center, DVec3::Z, DVec3::new(ang.cos(), ang.sin(), 0.0) * a, b))
        }
        "ellipsoid" => {
            ensure!(args.len() == 4, "ellipsoid needs a center and three radii: ellipsoid x,y[,z] 10 6 4");
            let center = parse_point(args[0])?;
            let r: Vec<f64> = args[1..].iter().map(|a| a.parse::<f64>().context("radius must be a number")).collect::<anyhow::Result<_>>()?;
            ensure!(r.iter().all(|v| *v > 0.0), "radii must be positive");
            Command::AddSolid(SolidRecipe::Ellipsoid { center, axes: [DVec3::X * r[0], DVec3::Y * r[1], DVec3::Z * r[2]] })
        }
        "scale" => {
            ensure!(args.len() >= 3, "scale needs objects, a base point and a factor: scale <id> ... x,y 1.5");
            let factor: f64 = args[args.len() - 1].parse().context("factor must be a number (1.5 = 150%)")?;
            let center = parse_point(args[args.len() - 2])?;
            let ids = args[..args.len() - 2].iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            Command::Scale { ids, center, factor }
        }
        "split" => {
            ensure!(!args.is_empty(), "split needs objects: split <id> ...");
            Command::Split(args.iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?)
        }
        "mirror" => {
            let mut args: Vec<&str> = args.to_vec();
            let mut keep = true;
            let mut normal = DVec3::Z;
            while let Some(last) = args.last().map(|a| a.to_ascii_lowercase()) {
                match last.as_str() {
                    "delete" => keep = false,
                    "keep" => keep = true,
                    "x" => normal = DVec3::X,
                    "y" => normal = DVec3::Y,
                    "z" => normal = DVec3::Z,
                    _ => break,
                }
                args.pop();
            }
            ensure!(args.len() >= 3, "mirror needs objects and two points on the line: mirror <id> ... x,y x,y [delete]");
            let (a, b) = (parse_point(args[args.len() - 2])?, parse_point(args[args.len() - 1])?);
            let ids = args[..args.len() - 2].iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            Command::Mirror { ids, a, b, normal, keep }
        }
        "array" => {
            let axis = match args.last().map(|a| a.to_ascii_lowercase()) {
                Some(a) if a == "x" => Some(DVec3::X),
                Some(a) if a == "y" => Some(DVec3::Y),
                Some(a) if a == "z" => Some(DVec3::Z),
                _ => None,
            };
            let args = if axis.is_some() { &args[..args.len() - 1] } else { &args[..] };
            let at = args.iter().position(|a| a.contains(',')).ok_or_else(|| anyhow!("array needs objects, a center and a count: array <id> ... x,y 60 [angle]"))?;
            ensure!(at >= 1 && args.len() > at + 1, "array needs objects, a center and a count: array <id> ... x,y 60 [angle]");
            let ids = args[..at].iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            let center = parse_point(args[at])?;
            let count: usize = args[at + 1].parse().context("count must be a whole number")?;
            let angle = match args.get(at + 2) {
                Some(t) => crate::xform::parse_angle(t)?,
                None => std::f64::consts::TAU,
            };
            Command::Array { ids, center, axis: axis.unwrap_or(DVec3::Z), count, angle }
        }
        "rotate" => {
            let axis = match args.last().map(|a| a.to_ascii_lowercase()) {
                Some(a) if a == "x" => Some(DVec3::X),
                Some(a) if a == "y" => Some(DVec3::Y),
                Some(a) if a == "z" => Some(DVec3::Z),
                _ => None,
            };
            let args = if axis.is_some() { &args[..args.len() - 1] } else { &args[..] };
            ensure!(args.len() >= 3, "rotate needs objects, a center and an angle: rotate <id> ... x,y 90");
            let angle = crate::xform::parse_angle(args[args.len() - 1])?;
            let center = parse_point(args[args.len() - 2])?;
            let ids = args[..args.len() - 2].iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            Command::Rotate { ids, center, axis: axis.unwrap_or(DVec3::Z), angle }
        }
        "grip" => {
            ensure!(args.len() == 3, "grip needs a curve, a control point index and a target: grip <id> <index> x,y");
            let index = args[1].parse().context("control point index must be a whole number")?;
            Command::MoveGrip { id: parse_id(args[0], doc)?, index, to: parse_point(args[2])? }
        }
        "box" | "cylinder" | "sphere" | "cone" | "tcone" | "torus" => {
            let num = |i: usize, what: &str| -> anyhow::Result<f64> {
                let v: f64 = args.get(i).ok_or_else(|| anyhow!("{name} needs a {what}"))?.parse().with_context(|| format!("{what} must be a number"))?;
                ensure!(v > 0.0, "{what} must be positive");
                Ok(v)
            };
            let p0 = parse_point(args.first().ok_or_else(|| anyhow!("{name} needs a point first"))?)?;
            let recipe = match name.as_str() {
                "box" => {
                    ensure!(args.len() == 3, "box needs two corners and a height: box x,y x,y h");
                    let c = parse_point(args[1])?;
                    ensure!((p0.x - c.x).abs() > 1e-9 && (p0.y - c.y).abs() > 1e-9, "box base has zero width or depth");
                    let profile = Curve::Polyline {
                        points: vec![p0, DVec3::new(c.x, p0.y, p0.z), DVec3::new(c.x, c.y, p0.z), DVec3::new(p0.x, c.y, p0.z)],
                        closed: true,
                    };
                    SolidRecipe::Extrude { profile, holes: vec![], direction: DVec3::Z * num(2, "height")? }
                }
                "cylinder" => SolidRecipe::Extrude {
                    profile: Curve::Circle { center: p0, normal: DVec3::Z, radius: num(1, "radius")? },
                    holes: vec![],
                    direction: DVec3::Z * num(2, "height")?,
                },
                "sphere" => SolidRecipe::Sphere { center: p0, radius: num(1, "radius")? },
                "cone" => SolidRecipe::Cone { base: p0, axis: DVec3::Z * num(2, "height")?, base_radius: num(1, "radius")?, top_radius: 0.0 },
                "tcone" => SolidRecipe::Cone {
                    base: p0,
                    axis: DVec3::Z * num(3, "height")?,
                    base_radius: num(1, "base radius")?,
                    top_radius: num(2, "top radius")?,
                },
                _ => {
                    let (major, minor) = (num(1, "ring radius")?, num(2, "tube radius")?);
                    ensure!(major > minor, "ring radius must be bigger than tube radius");
                    SolidRecipe::Torus { center: p0, normal: DVec3::Z, major, minor }
                }
            };
            Command::AddSolid(recipe)
        }
        "join" => {
            ensure!(args.len() >= 2, "join needs at least two curves or solids: join <id> <id> ...");
            Command::Join(args.iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<_>>()?)
        }
        "explode" => {
            ensure!(!args.is_empty(), "explode needs at least one curve or array");
            Command::Explode(args.iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<_>>()?)
        }
        "delete" | "del" => {
            ensure!(!args.is_empty(), "delete needs at least one object id");
            Command::Delete(args.iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<_>>()?)
        }
        // `name 3 Top cap`, or several at once: `name 3 4 5 / Engraving`.
        "name" | "rename" => {
            let (ids, words): (&[&str], &[&str]) = match args.iter().position(|a| *a == "/") {
                Some(at) => (&args[..at], &args[at + 1..]),
                None => (args.get(..1).unwrap_or(&[]), args.get(1..).unwrap_or(&[])),
            };
            let name = words.join(" ");
            ensure!(!ids.is_empty() && !name.trim().is_empty(), "name needs an object and a name: name <id> <name>, or name <id> <id> ... / <name>");
            Command::Name { ids: ids.iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<_>>()?, name: name.trim().to_string() }
        }
        other => bail!("unknown command `{other}`. Try: {}", COMMAND_NAMES.join(", ")),
    })
}

/// Apply a command. Validates against the document; the kernel isn't touched
/// here, so a bad profile is caught when the solid is built and shown.
/// Run one command. Results of operations that replace objects (booleans,
/// trims, joins) land on the layer of what they replaced; copies (copy, kept
/// mirrors, arrays of curves) on their originals' layers; anything else new
/// on the current layer.
pub fn apply(cmd: Command, doc: &mut Document) -> anyhow::Result<Outcome> {
    if let Command::Layer(op) = cmd {
        return apply_layer(op, doc);
    }
    doc.ensure_layers();
    let sources: Vec<ObjectId> = match &cmd {
        Command::Copy { ids, .. } | Command::Mirror { ids, keep: true, .. } | Command::Array { ids, .. } => ids.clone(),
        _ => vec![],
    };
    let before: std::collections::HashMap<ObjectId, crate::doc::LayerId> = doc.objects.iter().map(|o| (o.id, o.layer)).collect();
    let outcome = apply_inner(cmd, doc)?;
    if let Outcome::Changed { created, deleted } = &outcome {
        let from_replaced = deleted.iter().find_map(|id| before.get(id)).copied();
        for (k, id) in created.iter().enumerate() {
            let layer = from_replaced.or_else(|| (!sources.is_empty()).then(|| sources[k % sources.len()]).and_then(|s| before.get(&s).copied()));
            if let (Some(layer), Some(o)) = (layer, doc.get_mut(*id)) {
                o.layer = layer;
            }
        }
    }
    Ok(outcome)
}

fn apply_inner(cmd: Command, doc: &mut Document) -> anyhow::Result<Outcome> {
    match cmd {
        Command::Layer(op) => apply_layer(op, doc),
        Command::Text { text, font, height, at, plane } => {
            let face = match &font {
                Some(name) => crate::text::find_font(name).ok_or_else(|| anyhow!("no font called {name} (kerf fonts lists them)"))?,
                None => crate::text::default_font().ok_or_else(|| anyhow!("no fonts installed"))?,
            };
            let flat = crate::text::text_curves(&text, face, height)?;
            let created = place_text(&flat, at, plane).into_iter().map(|c| add_curve(doc, c)).collect();
            Ok(Outcome::Changed { created, deleted: vec![] })
        }
        Command::AddCurve(curve) => Ok(Outcome::Created(add_curve(doc, curve))),
        Command::Wrap { shapes, circle, depth, as_curve, angle } => {
            ensure!(!shapes.is_empty(), "wrap needs a flat shape");
            let all: Vec<Curve> = shapes.iter().map(|id| curve_of(doc, *id).cloned()).collect::<anyhow::Result<_>>()?;
            let outline = curve_of(doc, circle)?.clone();
            ensure!(!shapes.contains(&circle), "the outline can't also be a shape to wrap");
            // A shape around all the others is a frame: its left edge is 0
            // and its width is once around; it isn't wrapped itself.
            let frame = crate::wrap::find_frame(&all);
            let wrapped: Vec<Curve> = all.iter().enumerate().filter(|(i, _)| Some(*i) != frame).map(|(_, c)| c.clone()).collect();
            let reference: Vec<&Curve> = match frame {
                Some(i) => vec![&all[i]],
                None => all.iter().collect(),
            };
            // One shape alone keeps its own left edge (stored as none).
            let shared = all.len() > 1;
            let mut recipes = Vec::new();
            let mut curves = Vec::new();
            if let Curve::Circle { center, normal, radius } = outline {
                let f0 = crate::wrap::frame_for_circle(center, normal, radius).ok_or_else(|| anyhow!("that circle has no size"))?;
                let left = crate::wrap::left_edge(&reference, f0.center, f0.side);
                let f = crate::wrap::Frame { start: left, ..f0 };
                crate::wrap::check_set(&reference, &f, std::f64::consts::TAU, radius).map_err(|e| anyhow!(e))?;
                for profile in wrapped {
                    if as_curve {
                        let f = f.turned(angle);
                        curves.push(crate::wrap::wrap_curve(&profile, &f, radius).ok_or_else(|| anyhow!("couldn't roll that curve"))?);
                        continue;
                    }
                    recipes.push(SolidRecipe::Wrap {
                        profile,
                        center: f0.center,
                        axis: f0.axis,
                        front: f0.front,
                        side: f0.side,
                        radius,
                        depth: depth.unwrap_or(radius / 4.0),
                        angle,
                        left: shared.then_some(left),
                    });
                }
            } else {
                // Any other closed flat outline: the tube is it run along its normal.
                let axis = crate::wrap::outline_axis(&outline).ok_or_else(|| anyhow!("object {circle} isn't a flat closed outline to wrap onto"))?;
                let f0 = crate::wrap::frame_for_circle(DVec3::ZERO, axis, 1.0).ok_or_else(|| anyhow!("that outline has no plane"))?;
                let o = crate::wrap::Outline::new(&outline, axis, f0.front, f0.side, angle / std::f64::consts::TAU).map_err(|e| anyhow!(e))?;
                let left = crate::wrap::left_edge(&reference, o.centroid, f0.side);
                let f = o.drawing_frame(f0.side, Some(left), &all[0]);
                crate::wrap::check_set(&reference, &f, o.perimeter(), 1.0).map_err(|e| anyhow!(e))?;
                for profile in wrapped {
                    if as_curve {
                        curves.push(
                            crate::wrap::wrap_curve_with(&profile, &|p| o.map(f.angle(p), (p - o.centroid).dot(axis), 0.0))
                                .ok_or_else(|| anyhow!("couldn't roll that curve"))?,
                        );
                        continue;
                    }
                    recipes.push(SolidRecipe::WrapOutline {
                        profile,
                        outline: outline.clone(),
                        axis,
                        front: f0.front,
                        across: f0.side,
                        depth: depth.unwrap_or(o.perimeter() / std::f64::consts::TAU / 4.0),
                        shift: angle / std::f64::consts::TAU,
                        left: shared.then_some(left),
                    });
                }
            }
            if as_curve {
                let created: Vec<ObjectId> = curves.into_iter().map(|c| add_curve(doc, c)).collect();
                return Ok(match created.as_slice() {
                    [one] => Outcome::Created(*one),
                    _ => Outcome::Changed { created, deleted: vec![] },
                });
            }
            let recipe = match recipes.len() {
                1 => recipes.pop().unwrap(),
                _ => SolidRecipe::Group { parts: recipes },
            };
            crate::kernel::build(&recipe).map_err(|e| anyhow!("{e}"))?;
            Ok(Outcome::Created(doc.add("Wrap", ObjectKind::Solid { recipe })))
        }
        Command::Offset { id, distance, toward } => {
            let curve = curve_of(doc, id)?.clone();
            let out = crate::offset::offset(&curve, distance, toward).map_err(|e| anyhow!(e))?;
            Ok(Outcome::Created(add_curve(doc, out)))
        }
        Command::Trim { id, near } => {
            let target = curve_of(doc, id)?.clone();
            let cutters: Vec<Curve> = doc
                .objects
                .iter()
                .filter(|o| o.id != id)
                .filter_map(|o| match &o.kind {
                    ObjectKind::Curve { curve } => Some(curve.clone()),
                    _ => None,
                })
                .collect();
            let keep = crate::curves::trim(&target, &cutters, near).map_err(|e| anyhow!(e))?;
            doc.remove(id);
            let created = keep.into_iter().map(|c| add_curve(doc, c)).collect();
            Ok(Outcome::Changed { created, deleted: vec![id] })
        }
        Command::EdgeFinish { id, edges, op, second } => {
            let base = match doc.get(id).map(|o| &o.kind) {
                Some(ObjectKind::Solid { recipe }) => recipe.clone(),
                Some(_) => bail!("object {id} is a curve; use a point near a corner"),
                None => bail!("no object {id}"),
            };
            // Rough points (from the CLI) snap to the nearest edges.
            let edges = crate::kernel::snap_to_edges(&base, &edges, 2.0).map_err(|e| anyhow!("{e}"))?;
            // An extrude's edges along its direction are its outline's corners:
            // round the outline instead, so it stays an editable extrude.
            if let (SolidRecipe::Extrude { profile, direction, .. }, [one], None) = (&base, edges.as_slice(), second) {
                let n = direction.normalize();
                let p0 = profile.sample(0.5)[0];
                let flat = *one - n * (*one - p0).dot(n);
                if crate::curves::corners(profile).iter().any(|c| c.distance(flat) < 1e-6) {
                    return apply(Command::Corner { id, near: *one, op }, doc);
                }
            }
            let recipe = match op {
                crate::curves::CornerOp::Fillet(radius) => SolidRecipe::Fillet { base: Box::new(base), edges, radius },
                crate::curves::CornerOp::Chamfer(distance) => SolidRecipe::Chamfer { base: Box::new(base), edges, distance, distance2: second },
            };
            crate::kernel::build(&recipe).map_err(|e| anyhow!("{e}"))?;
            doc.get_mut(id).unwrap().kind = ObjectKind::Solid { recipe };
            Ok(Outcome::Modified(vec![id]))
        }
        Command::Corner { id, near, op } => {
            // An extruded solid's edges along the extrude direction are its
            // outline's corners: round/cut the outline and keep the extrude.
            if let Some(ObjectKind::Solid { recipe: SolidRecipe::Extrude { profile, holes, direction } }) =
                doc.get(id).map(|o| &o.kind)
            {
                let n = direction.normalize();
                let base = profile.sample(0.5)[0];
                let flat = near - n * (near - base).dot(n);
                let profile = crate::curves::modify_corner(profile, flat, op)
                    .map_err(|e| anyhow!("{e} (solids: only edges running along the extrude direction for now)"))?;
                let recipe = SolidRecipe::Extrude { profile, holes: holes.clone(), direction: *direction };
                crate::kernel::build(&recipe).map_err(|e| anyhow!("kernel couldn't rebuild the solid: {e}"))?;
                doc.get_mut(id).unwrap().kind = ObjectKind::Solid { recipe };
                return Ok(Outcome::Modified(vec![id]));
            }
            let changed = crate::curves::modify_corner(curve_of(doc, id)?, near, op).map_err(|e| anyhow!(e))?;
            doc.remove(id);
            let created = vec![add_curve(doc, changed)];
            Ok(Outcome::Changed { created, deleted: vec![id] })
        }
        Command::Move { ids, delta } => {
            for id in &ids {
                ensure!(doc.get(*id).is_some(), "no object {id}");
            }
            for id in &ids {
                let obj = doc.get_mut(*id).unwrap();
                obj.kind = obj.kind.translated(delta);
            }
            Ok(Outcome::Modified(ids))
        }
        Command::Copy { ids, delta } => {
            let kinds = ids
                .iter()
                .map(|id| doc.get(*id).map(|o| o.kind.translated(delta)).ok_or_else(|| anyhow!("no object {id}")))
                .collect::<anyhow::Result<Vec<_>>>()?;
            apply(Command::AddObjects(kinds), doc)
        }
        Command::Pipe { id, radius, end_radius, cap } => {
            let path = curve_of(doc, id)?.clone();
            ensure!(end_radius.is_none() || !path.is_closed(), "a closed curve's pipe has one radius");
            let recipe = SolidRecipe::Pipe { path, radius, end_radius: end_radius.filter(|r| (r - radius).abs() > 1e-12), cap };
            crate::kernel::build(&recipe).map_err(|e| anyhow!("{e}"))?;
            // The curve stays, to pipe again or reuse.
            Ok(Outcome::Created(doc.add("Pipe", ObjectKind::Solid { recipe })))
        }
        Command::Sweep { path: path_id, sections, at, up, smooth } => {
            let path = curve_of(doc, path_id)?.clone();
            let n = sections.len();
            let ts = at.unwrap_or_else(|| match n {
                1 => vec![0.0],
                _ if path.is_closed() => (0..n).map(|k| k as f64 / n as f64).collect(),
                _ => (0..n).map(|k| k as f64 / (n - 1) as f64).collect(),
            });
            if !path.is_closed() && n >= 2 {
                ensure!(ts[0] < 1e-9 && ts[n - 1] > 1.0 - 1e-9, "on an open path the first section goes at 0 and the last at 1");
            }
            let pts = path.sample(0.001);
            ensure!(pts.len() >= 2, "the path is too short");
            let up = match up {
                Some(u) => Some(u.try_normalize().ok_or_else(|| anyhow!("up can't be 0,0,0"))?),
                None => flat_normal(&pts),
            };
            let mut drawn = Vec::with_capacity(n);
            for id in &sections {
                let c = curve_of(doc, *id)?;
                ensure!(c.is_closed(), "sweep sections must be closed curves (object {id} isn't)");
                drawn.push(c.clone());
            }
            // Blending sections must match up (same segment count, same start).
            if n > 1 {
                drawn = match_sections(&drawn)?;
            }
            let mut placed = Vec::with_capacity(n);
            let mut spots = Vec::with_capacity(n);
            for (c, t) in drawn.iter().zip(&ts) {
                let (p, tangent) = along(&pts, *t);
                // Up square to the path here; with no fixed up, world Z (or Y
                // where the path runs vertically).
                let u0 = up.unwrap_or(DVec3::Z);
                let u0 = if u0.cross(tangent).length() < 1e-6 { DVec3::Y } else { u0 };
                let u = (u0 - tangent * u0.dot(tangent)).normalize();
                let right = tangent.cross(u);
                // Drawn on the Top plane around 0,0: x to the right, y up.
                let z0 = c.sample(0.5)[0].z;
                let m = glam::DMat3::from_cols(right, u, -tangent);
                let x = crate::xform::Xform { m, t: p - m * DVec3::new(0.0, 0.0, z0) };
                placed.push(c.transformed(&x));
                spots.push(p);
            }
            let recipe = SolidRecipe::Sweep { path, sections: placed, at: spots, up, smooth };
            crate::kernel::build(&recipe).map_err(|e| anyhow!("{e}"))?;
            Ok(Outcome::Created(doc.add("Sweep", ObjectKind::Solid { recipe })))
        }
        Command::Loft { ids } => {
            let sections = ids.iter().map(|id| curve_of(doc, *id).cloned()).collect::<anyhow::Result<Vec<_>>>()?;
            ensure!(sections.iter().all(|c| c.is_closed()), "loft sections must be closed curves");
            let recipe = SolidRecipe::Loft { sections };
            crate::kernel::build(&recipe).map_err(|e| anyhow!("{e}"))?;
            Ok(Outcome::Created(doc.add("Loft", ObjectKind::Solid { recipe })))
        }
        Command::Import { path } => {
            let expanded = match path.strip_prefix("~/") {
                Some(rest) => std::env::var("HOME").map(|h| format!("{h}/{rest}")).unwrap_or_else(|_| path.clone()),
                None => path.clone(),
            };
            let file = std::path::Path::new(&expanded);
            let parts = crate::kernel::import_step(file)?;
            let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Imported".into());
            let mut created = Vec::new();
            for (name, recipe) in parts {
                let id = doc.add("Imported", ObjectKind::Solid { recipe });
                // OCC's default product name means the file had none.
                let named = !name.trim().is_empty() && !name.starts_with("Open CASCADE");
                if let Some(o) = doc.get_mut(id) {
                    o.name = if named { name.trim().to_string() } else { stem.clone() };
                }
                created.push(id);
            }
            Ok(Outcome::Changed { created, deleted: vec![] })
        }
        Command::AddSolid(recipe) => {
            crate::kernel::build(&recipe).map_err(|e| anyhow!("kernel couldn't build it: {e}"))?;
            let prefix = match &recipe {
                SolidRecipe::Extrude { profile: Curve::Circle { .. }, holes, .. } if holes.is_empty() => "Cylinder",
                SolidRecipe::Extrude { .. } => "Box",
                SolidRecipe::Sphere { .. } => "Sphere",
                SolidRecipe::Cone { top_radius, .. } if *top_radius > 0.0 => "Truncated cone",
                SolidRecipe::Cone { .. } => "Cone",
                SolidRecipe::Torus { .. } => "Torus",
                SolidRecipe::Ellipsoid { .. } => "Ellipsoid",
                SolidRecipe::Revolve { .. } => "Revolve",
                SolidRecipe::Pipe { .. } => "Pipe",
                SolidRecipe::Sweep { .. } => "Sweep",
                SolidRecipe::Loft { .. } => "Loft",
                SolidRecipe::WrapOutline { .. } => "Wrap",
                SolidRecipe::Array { .. } => "Array",
                SolidRecipe::Group { .. } => "Group",
                SolidRecipe::Wrap { .. } => "Wrap",
                SolidRecipe::Boolean { operation: BoolOp::Union, .. } => "Union",
                SolidRecipe::Boolean { operation: BoolOp::Intersect, .. } => "Intersection",
                SolidRecipe::Boolean { .. } | SolidRecipe::Fillet { .. } | SolidRecipe::Chamfer { .. } => "Solid",
                SolidRecipe::Imported { .. } => "Imported",
            };
            Ok(Outcome::Created(doc.add(prefix, ObjectKind::Solid { recipe })))
        }
        Command::AddObjects(kinds) => {
            ensure!(!kinds.is_empty(), "nothing to add");
            let created = kinds
                .into_iter()
                .map(|k| match k {
                    ObjectKind::Curve { curve } => add_curve(doc, curve),
                    solid => doc.add("Solid", solid),
                })
                .collect();
            Ok(Outcome::Changed { created, deleted: vec![] })
        }
        Command::Revolve { ids, a, b, angle } => {
            let dir = b - a;
            ensure!(dir.length() > 1e-9, "the two axis points are the same");
            ensure!(angle.abs() > 1e-9, "revolve angle can't be zero");
            let mut curves = Vec::new();
            for id in &ids {
                let c = curve_of(doc, *id)?;
                let c = if c.is_closed() {
                    c.clone()
                } else {
                    close_on_axis(c, a, dir).ok_or_else(|| anyhow!("object {id} can't be closed against that axis"))?
                };
                check_revolve_profile(&c, a, dir).map_err(|e| anyhow!("object {id}: {e}"))?;
                curves.push(c);
            }
            let planes = crate::regions::regions(&curves).map_err(|e| anyhow!(e))?;
            let mut recipes = Vec::new();
            for (_, regions) in planes {
                for r in regions {
                    let recipe = SolidRecipe::Revolve { profile: r.outer, holes: r.holes, origin: a, axis: dir.normalize(), angle };
                    crate::kernel::build(&recipe).map_err(|e| anyhow!("kernel couldn't revolve it: {e}"))?;
                    recipes.push(recipe);
                }
            }
            // The profile curves stay, so the revolve can be redone or tweaked.
            let created = recipes.into_iter().map(|r| doc.add("Revolve", ObjectKind::Solid { recipe: r })).collect::<Vec<_>>();
            Ok(match created.as_slice() {
                [one] => Outcome::Created(*one),
                _ => Outcome::Changed { created, deleted: vec![] },
            })
        }
        Command::Boolean { op, targets, tools, group } => {
            ensure!(!targets.is_empty() && !tools.is_empty(), "{} needs at least two solids", op.name().to_lowercase());
            let recipe_of = |id: &ObjectId| match doc.get(*id).map(|o| &o.kind) {
                Some(ObjectKind::Solid { recipe }) => Ok(recipe.clone()),
                Some(_) => Err(anyhow!("object {id} is a curve; booleans work on solids (extrude it first)")),
                None => Err(anyhow!("no object {id}")),
            };
            let mut all: Vec<ObjectId> = targets.clone();
            for id in &tools {
                ensure!(!all.contains(id), "object {id} is listed twice");
                all.push(*id);
            }
            let tool_recipes = tools.iter().map(recipe_of).collect::<anyhow::Result<Vec<_>>>()?;
            // Subtract makes one result per target; union and intersect make one in all.
            let mut results = Vec::new();
            if op == BoolOp::Subtract {
                for id in &targets {
                    let r = SolidRecipe::Boolean { operation: op, target: Box::new(recipe_of(id)?), tools: tool_recipes.clone(), piece: None };
                    let name = doc.get(*id).map(|o| o.name.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ').to_string());
                    results.push((r, name.filter(|n| !n.is_empty()).unwrap_or_else(|| "Solid".into())));
                }
            } else {
                let mut rest = targets[1..].iter().map(recipe_of).collect::<anyhow::Result<Vec<_>>>()?;
                rest.extend(tool_recipes);
                let r = SolidRecipe::Boolean { operation: op, target: Box::new(recipe_of(&targets[0])?), tools: rest, piece: None };
                results.push((r, if op == BoolOp::Union { "Union".into() } else { "Intersection".into() }));
            }
            // A result that fell apart (a slot cut right through) becomes one
            // object per separate solid, each keeping the whole history;
            // grouped, it stays one object (Explode splits it later).
            let mut split = Vec::new();
            for (r, name) in results {
                let pieces = crate::kernel::boolean_pieces(&r).map_err(|e| anyhow!("{} failed: {e}", op.name().to_lowercase()))?;
                if pieces.len() > 1 && !group {
                    for c in pieces {
                        let SolidRecipe::Boolean { operation, target, tools, .. } = &r else { unreachable!() };
                        let p = SolidRecipe::Boolean { operation: *operation, target: target.clone(), tools: tools.clone(), piece: Some(c) };
                        split.push((p, name.clone()));
                    }
                } else {
                    split.push((r, name));
                }
            }
            let results = split;
            for (r, _) in &results {
                crate::kernel::build(r).map_err(|e| anyhow!("{} failed: {e}", op.name().to_lowercase()))?;
            }
            for id in &all {
                doc.remove(*id);
            }
            let created = results.into_iter().map(|(r, name)| doc.add(&name, ObjectKind::Solid { recipe: r })).collect();
            Ok(Outcome::Changed { created, deleted: all })
        }
        Command::Feature { curve, distance, join, targets } => {
            ensure!(distance.abs() > 1e-9, "distance can't be zero");
            curve_of(doc, curve)?;
            let made = apply(Command::Extrude { ids: vec![curve], distance, back: 0.0 }, doc)?;
            let tools: Vec<ObjectId> = match made {
                Outcome::Created(id) => vec![id],
                Outcome::Changed { created, .. } => created,
                _ => bail!("extrude made nothing"),
            };
            let targets = if targets.is_empty() { overlapping(doc, &tools) } else { targets };
            ensure!(!targets.is_empty(), "the {} doesn't touch any solid; name one: {} {curve} {distance} <solid>", if join { "boss" } else { "cut" }, if join { "boss" } else { "cut" });
            let op = if join { BoolOp::Union } else { BoolOp::Subtract };
            apply(Command::Boolean { op, targets, tools, group: false }, doc)
        }
        Command::CutWith { cutter, targets, what } => {
            crate::kernel::build(&cutter).map_err(|e| anyhow!("couldn't build the {what}: {e}"))?;
            let tool = doc.add("Cutter", ObjectKind::Solid { recipe: cutter });
            let targets = if targets.is_empty() { overlapping(doc, &[tool]) } else { targets };
            if targets.is_empty() {
                doc.remove(tool);
                bail!("the {what} doesn't reach any solid (is the point on a surface?)");
            }
            apply(Command::Boolean { op: BoolOp::Subtract, targets, tools: vec![tool], group: false }, doc)
        }
        Command::Scale { ids, center, factor } => {
            ensure!(factor > 1e-9, "the factor must be more than 0");
            ensure!(!ids.is_empty(), "nothing to scale");
            let x = crate::xform::Xform::scaling(center, factor);
            let kinds = ids
                .iter()
                .map(|id| doc.get(*id).map(|o| o.kind.transformed(&x)).ok_or_else(|| anyhow!("no object {id}")))
                .collect::<anyhow::Result<Vec<_>>>()?;
            for k in &kinds {
                if let ObjectKind::Solid { recipe } = k {
                    crate::kernel::build(recipe).map_err(|e| anyhow!("kernel couldn't scale it: {e}"))?;
                }
            }
            for (id, k) in ids.iter().zip(kinds) {
                doc.get_mut(*id).unwrap().kind = k;
            }
            Ok(Outcome::Modified(ids))
        }
        Command::Split(ids) => {
            let (mut created, mut deleted) = (Vec::new(), Vec::new());
            for id in ids {
                let obj = doc.get(id).ok_or_else(|| anyhow!("no object {id}"))?.clone();
                let ObjectKind::Solid { recipe: SolidRecipe::Boolean { operation, target, tools, piece: None } } = &obj.kind else { continue };
                let pieces = crate::kernel::boolean_pieces(&obj_recipe(&obj)).map_err(|e| anyhow!("{e}"))?;
                if pieces.len() < 2 {
                    continue;
                }
                let prefix = obj.name.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ').to_string();
                doc.remove(id);
                deleted.push(id);
                for c in pieces {
                    let r = SolidRecipe::Boolean { operation: *operation, target: target.clone(), tools: tools.clone(), piece: Some(c) };
                    created.push(doc.add(if prefix.is_empty() { "Solid" } else { &prefix }, ObjectKind::Solid { recipe: r }));
                }
            }
            ensure!(!created.is_empty(), "nothing to split: those are already single solids");
            Ok(Outcome::Changed { created, deleted })
        }
        Command::Mirror { ids, a, b, normal, keep } => {
            ensure!(!ids.is_empty(), "nothing to mirror");
            let x = crate::xform::Xform::reflection(a, b, normal)
                .ok_or_else(|| anyhow!("the mirror line needs two different points in the view's plane"))?;
            let kinds = ids
                .iter()
                .map(|id| doc.get(*id).map(|o| o.kind.transformed(&x)).ok_or_else(|| anyhow!("no object {id}")))
                .collect::<anyhow::Result<Vec<_>>>()?;
            for k in &kinds {
                if let ObjectKind::Solid { recipe } = k {
                    crate::kernel::build(recipe).map_err(|e| anyhow!("kernel couldn't mirror it: {e}"))?;
                }
            }
            if keep {
                // Copies take the original's kind of name (Revolve 3 -> Revolve 7).
                let mut created = Vec::new();
                for (id, k) in ids.iter().zip(kinds) {
                    let name = doc.get(*id).map(|o| o.name.clone()).unwrap_or_default();
                    let prefix = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ').to_string();
                    created.push(match k {
                        ObjectKind::Curve { curve } => add_curve(doc, curve),
                        solid => doc.add(if prefix.is_empty() { "Solid" } else { &prefix }, solid),
                    });
                }
                return Ok(match created.as_slice() {
                    [one] => Outcome::Created(*one),
                    _ => Outcome::Changed { created, deleted: vec![] },
                });
            }
            for (id, k) in ids.iter().zip(kinds) {
                doc.get_mut(*id).unwrap().kind = k;
            }
            Ok(Outcome::Modified(ids))
        }
        Command::Array { ids, center, axis, count, angle } => {
            ensure!(!ids.is_empty(), "nothing to array");
            ensure!(count >= 2, "an array needs at least 2 copies");
            ensure!(count <= 10_000, "that's a lot of copies; 10,000 at most");
            ensure!(angle.abs() > 1e-9, "the array's angle can't be zero");
            let axis = axis.try_normalize().ok_or_else(|| anyhow!("an array needs an axis"))?;
            let mut created = Vec::new();
            let mut modified = Vec::new();
            for id in &ids {
                let obj = doc.get(*id).ok_or_else(|| anyhow!("no object {id}"))?.clone();
                let array = |base: SolidRecipe| SolidRecipe::Array { base: Box::new(base), center, axis, count, angle };
                match &obj.kind {
                    // A solid becomes one live array (the original is its first copy).
                    ObjectKind::Solid { recipe } => {
                        let recipe = array(recipe.clone());
                        crate::kernel::build(&recipe).map_err(|e| anyhow!("object {id}: {e}"))?;
                        let o = doc.get_mut(*id).unwrap();
                        o.kind = ObjectKind::Solid { recipe };
                        o.name = format!("Array {id}");
                        modified.push(*id);
                    }
                    // Curves: separate copies beside the original, spaced the
                    // same way as a solid array's.
                    ObjectKind::Curve { curve } => {
                        let n = count;
                        let full = (angle.abs() - std::f64::consts::TAU).abs() < 1e-9;
                        let step = if full { angle / n as f64 } else { angle / (n - 1) as f64 };
                        for k in 1..n {
                            let x = crate::xform::Xform::rotation(center, axis, step * k as f64);
                            created.push(add_curve(doc, curve.transformed(&x)));
                        }
                    }
                }
            }
            Ok(if created.is_empty() { Outcome::Modified(modified) } else { Outcome::Changed { created, deleted: vec![] } })
        }
        Command::Rotate { ids, center, axis, angle } => {
            ensure!(axis.length() > 1e-12, "rotation axis can't be zero");
            for id in &ids {
                ensure!(doc.get(*id).is_some(), "no object {id}");
            }
            let x = crate::xform::Xform::rotation(center, axis, angle);
            for id in &ids {
                let obj = doc.get_mut(*id).unwrap();
                obj.kind = obj.kind.transformed(&x);
            }
            Ok(Outcome::Modified(ids))
        }
        Command::MoveGrip { id, index, to } => {
            let curve = curve_of(doc, id)?;
            let count = crate::curves::grips(curve).len();
            ensure!(index < count, "curve {id} has control points 0..{}", count.saturating_sub(1));
            let moved = crate::curves::move_grip(curve, index, to)
                .ok_or_else(|| anyhow!("moving that point there would break the curve"))?;
            doc.get_mut(id).unwrap().kind = ObjectKind::Curve { curve: moved };
            Ok(Outcome::Modified(vec![id]))
        }
        Command::Join(ids) => {
            // Solids join into one group (a group joined in adds its parts);
            // curves join end to end.
            let (solid_ids, curve_ids): (Vec<ObjectId>, Vec<ObjectId>) =
                ids.iter().partition(|id| matches!(doc.get(**id).map(|o| &o.kind), Some(ObjectKind::Solid { .. })));
            let mut created = Vec::new();
            let mut deleted = Vec::new();
            if solid_ids.len() >= 2 {
                let mut parts = Vec::new();
                for id in &solid_ids {
                    match doc.get(*id).map(|o| &o.kind) {
                        Some(ObjectKind::Solid { recipe: SolidRecipe::Group { parts: inner } }) => parts.extend(inner.iter().cloned()),
                        Some(ObjectKind::Solid { recipe }) => parts.push(recipe.clone()),
                        _ => {}
                    }
                }
                let recipe = SolidRecipe::Group { parts };
                crate::kernel::build(&recipe).map_err(|e| anyhow!("{e}"))?;
                for id in &solid_ids {
                    doc.remove(*id);
                }
                deleted.extend(solid_ids.iter().copied());
                created.push(doc.add("Group", ObjectKind::Solid { recipe }));
            } else {
                ensure!(solid_ids.is_empty() || curve_ids.len() >= 2, "join groups two or more solids (one solid has nothing to join)");
            }
            if curve_ids.len() >= 2 {
                let curves = curve_ids.iter().map(|id| curve_of(doc, *id).cloned()).collect::<anyhow::Result<Vec<_>>>()?;
                let joined = crate::curves::join(&curves);
                if joined.len() < curves.len() {
                    for id in &curve_ids {
                        doc.remove(*id);
                    }
                    deleted.extend(curve_ids.iter().copied());
                    created.extend(joined.into_iter().map(|c| add_curve(doc, c)));
                } else {
                    ensure!(!created.is_empty(), "nothing to join: none of those curves' ends touch");
                }
            }
            ensure!(!created.is_empty(), "join needs two or more curves or solids");
            Ok(Outcome::Changed { created, deleted })
        }
        Command::Explode(ids) => {
            let mut created = Vec::new();
            let mut deleted = Vec::new();
            for id in ids {
                // An array splits into its copies, each its own solid.
                if let Some(ObjectKind::Solid { recipe: array @ SolidRecipe::Array { .. } }) = doc.get(id).map(|o| o.kind.clone()) {
                    doc.remove(id);
                    deleted.push(id);
                    created.extend(array.array_copies().into_iter().map(|r| doc.add("Solid", ObjectKind::Solid { recipe: r })));
                    continue;
                }
                // A group splits into its parts (an array in it stays an array).
                if let Some(ObjectKind::Solid { recipe: SolidRecipe::Group { parts } }) = doc.get(id).map(|o| o.kind.clone()) {
                    doc.remove(id);
                    deleted.push(id);
                    created.extend(parts.into_iter().map(|r| {
                        let name = match &r {
                            SolidRecipe::Array { .. } => "Array",
                            _ => "Solid",
                        };
                        doc.add(name, ObjectKind::Solid { recipe: r })
                    }));
                    continue;
                }
                // A grouped boolean result splits into its pieces.
                if let Some(ObjectKind::Solid { recipe: r @ SolidRecipe::Boolean { piece: None, .. } }) = doc.get(id).map(|o| o.kind.clone()) {
                    let pieces = crate::kernel::boolean_pieces(&r).map_err(|e| anyhow!("{e}"))?;
                    if pieces.len() > 1 {
                        let name = doc.get(id).map(|o| o.name.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ').to_string()).unwrap_or_default();
                        let name = if name.is_empty() { "Solid".to_string() } else { name };
                        doc.remove(id);
                        deleted.push(id);
                        let SolidRecipe::Boolean { operation, target, tools, .. } = &r else { unreachable!() };
                        for c in pieces {
                            let p = SolidRecipe::Boolean { operation: *operation, target: target.clone(), tools: tools.clone(), piece: Some(c) };
                            created.push(doc.add(&name, ObjectKind::Solid { recipe: p }));
                        }
                        continue;
                    }
                }
                if matches!(doc.get(id).map(|o| &o.kind), Some(ObjectKind::Solid { .. })) {
                    continue;
                }
                if let Some(parts) = crate::curves::explode(curve_of(doc, id)?) {
                    doc.remove(id);
                    deleted.push(id);
                    created.extend(parts.into_iter().map(|c| add_curve(doc, c)));
                }
            }
            ensure!(!deleted.is_empty(), "nothing to explode: those are already single pieces (explode splits curves, arrays and groups)");
            Ok(Outcome::Changed { created, deleted })
        }
        Command::Extrude { ids, distance, back } => {
            let mut curves = Vec::new();
            for id in &ids {
                let curve = curve_of(doc, *id)?;
                ensure!(curve.is_closed(), "object {id} is an open curve; extrude needs closed ones");
                ensure!(extrude_normal(curve).is_some(), "object {id} isn't planar");
                curves.push(curve.clone());
            }
            let planes = crate::regions::regions(&curves).map_err(|e| anyhow!(e))?;
            // The curves stay, to extrude again or reuse.
            let mut created = Vec::new();
            for (normal, regions) in planes {
                for r in regions {
                    // Two-sided: start `back` behind the curve, going the whole way.
                    let dir = normal * distance.signum();
                    let shift = -dir * back;
                    let (profile, holes) = if back > 0.0 {
                        (r.outer.translated(shift), r.holes.iter().map(|h| h.translated(shift)).collect())
                    } else {
                        (r.outer, r.holes)
                    };
                    let recipe = SolidRecipe::Extrude { profile, holes, direction: dir * (distance.abs() + back) };
                    created.push(doc.add("Solid", ObjectKind::Solid { recipe }));
                }
            }
            Ok(match created.as_slice() {
                [one] => Outcome::Created(*one),
                _ => Outcome::Changed { created, deleted: vec![] },
            })
        }
        Command::Delete(ids) => {
            for id in &ids {
                ensure!(doc.get(*id).is_some(), "no object {id}");
            }
            for id in &ids {
                doc.remove(*id);
            }
            Ok(Outcome::Deleted(ids))
        }
        Command::Name { ids, name } => {
            for id in &ids {
                ensure!(doc.get(*id).is_some(), "no object {id}");
            }
            for id in &ids {
                if let Some(o) = doc.get_mut(*id) {
                    o.name = name.clone();
                }
            }
            Ok(Outcome::Modified(ids))
        }
    }
}

/// Distance from `p` to the line through `a` along `dir`.
fn axis_distance(p: DVec3, a: DVec3, dir: DVec3) -> f64 {
    let d = dir.normalize();
    let v = p - a;
    (v - d * v.dot(d)).length()
}

/// An open curve closed against the axis: straight lines from each end
/// square to the axis, joined along it. Ends already on the axis just get
/// the stretch of axis between them (a vase or bottle half-section).
pub fn close_on_axis(c: &Curve, a: DVec3, dir: DVec3) -> Option<Curve> {
    let segs = crate::curves::segments(c);
    let (start, end) = (segs.first()?.start(), segs.last()?.end());
    let d = dir.normalize();
    let foot = |p: DVec3| a + d * (p - a).dot(d);
    let mut segs = segs;
    let mut push = |from: DVec3, to: DVec3| {
        if from.distance(to) > 1e-9 {
            segs.push(crate::curves::Seg::Line { a: from, b: to });
        }
    };
    let (fe, fs) = (foot(end), foot(start));
    push(end, fe);
    push(fe, fs);
    push(fs, start);
    let closed = crate::curves::from_segments(segs)?;
    (closed.is_closed() && axis_distance(start, a, dir) + axis_distance(end, a, dir) + fe.distance(fs) > 1e-9).then_some(closed)
}

/// The axis must lie in the profile's plane, and the profile must stay on one
/// side of it (touching is fine).
pub fn check_revolve_profile(c: &Curve, a: DVec3, dir: DVec3) -> Result<(), String> {
    let n = c.plane_normal().ok_or("it isn't planar")?;
    let d = dir.normalize();
    let p0 = c.sample(0.5)[0];
    if n.dot(d).abs() > 1e-6 || n.dot(a - p0).abs() > 1e-4 {
        return Err("the axis must lie in the curve's plane (draw it in the same view)".into());
    }
    let side = |p: DVec3| (p - a).cross(d).dot(n);
    let s: Vec<f64> = c.sample(0.02).into_iter().map(side).collect();
    let tol = 1e-6 * (1.0 + s.iter().fold(0.0f64, |m, v| m.max(v.abs())));
    if s.iter().any(|v| *v > tol) && s.iter().any(|v| *v < -tol) {
        return Err("it crosses the axis; move the axis to one side of the profile".into());
    }
    Ok(())
}

/// Cutters start this far above the surface so they don't share a face with it.
const OVERSHOOT: f64 = 0.05;

/// An optional direction word (x, -x, y, -y, z, -z) at the front of `args`;
/// straight down by default.
fn axis_arg<'a>(args: &'a [&'a str]) -> (DVec3, &'a [&'a str]) {
    let axis = match args.first().map(|a| a.to_ascii_lowercase()) {
        Some(a) if a == "x" || a == "+x" => Some(DVec3::X),
        Some(a) if a == "-x" => Some(DVec3::NEG_X),
        Some(a) if a == "y" || a == "+y" => Some(DVec3::Y),
        Some(a) if a == "-y" => Some(DVec3::NEG_Y),
        Some(a) if a == "z" || a == "+z" => Some(DVec3::Z),
        Some(a) if a == "-z" => Some(DVec3::NEG_Z),
        _ => None,
    };
    match axis {
        Some(d) => (d, &args[1..]),
        None => (DVec3::NEG_Z, args),
    }
}

/// Solids (other than `tools`) whose bounding box overlaps any tool's.
fn overlapping(doc: &mut Document, tools: &[ObjectId]) -> Vec<ObjectId> {
    let bbox = |doc: &Document, id: ObjectId| -> Option<(DVec3, DVec3)> {
        let ObjectKind::Solid { recipe } = &doc.get(id)?.kind else { return None };
        let t = crate::kernel::tessellate_recipe(recipe).ok()?;
        Some((DVec3::from(t.min.map(f64::from)), DVec3::from(t.max.map(f64::from))))
    };
    let tool_boxes: Vec<_> = tools.iter().filter_map(|t| bbox(doc, *t)).collect();
    doc.objects
        .iter()
        .filter(|o| !tools.contains(&o.id) && matches!(o.kind, ObjectKind::Solid { .. }))
        .map(|o| o.id)
        .collect::<Vec<_>>()
        .into_iter()
        .filter(|id| {
            bbox(doc, *id).is_some_and(|(lo, hi)| tool_boxes.iter().any(|(tl, th)| lo.cmple(*th + 1e-6).all() && tl.cmple(hi + 1e-6).all()))
        })
        .collect()
}

fn obj_recipe(obj: &crate::doc::Object) -> SolidRecipe {
    match &obj.kind {
        ObjectKind::Solid { recipe } => recipe.clone(),
        ObjectKind::Curve { .. } => unreachable!("only called on solids"),
    }
}

fn curve_of(doc: &Document, id: ObjectId) -> anyhow::Result<&Curve> {
    match doc.get(id).map(|o| &o.kind) {
        Some(ObjectKind::Curve { curve }) => Ok(curve),
        Some(_) => bail!("object {id} is not a curve"),
        None => bail!("no object {id}"),
    }
}

fn add_curve(doc: &mut Document, curve: Curve) -> ObjectId {
    let prefix = match &curve {
        Curve::Line { .. } => "Line",
        Curve::Arc { .. } => "Arc",
        Curve::Circle { .. } => "Circle",
        Curve::Polyline { .. } => "Polyline",
        Curve::Bezier { .. } => "Curve",
        Curve::PolyCurve { .. } => "Polycurve",
    };
    doc.add(prefix, ObjectKind::Curve { curve })
}

/// Direction a positive extrude distance goes: the profile's plane normal,
/// flipped so it points up (+Z, else +Y, else +X) regardless of winding.
pub fn extrude_normal(curve: &Curve) -> Option<DVec3> {
    let n = curve.plane_normal()?;
    let key = if n.z.abs() > 1e-9 { n.z } else if n.y.abs() > 1e-9 { n.y } else { n.x };
    Some(if key < 0.0 { -n } else { n })
}

pub fn parse_point(s: &str) -> anyhow::Result<DVec3> {
    let v: Vec<f64> = s
        .split(',')
        .map(|c| c.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .with_context(|| format!("`{s}` is not a point (use x,y or x,y,z)"))?;
    match v[..] {
        [x, y] => Ok(DVec3::new(x, y, 0.0)),
        [x, y, z] => Ok(DVec3::new(x, y, z)),
        _ => bail!("`{s}` is not a point (use x,y or x,y,z)"),
    }
}

/// `x,y` corner; `x,y>ox,oy` out handle (in mirrors); `x,y<ix,iy` in handle
/// (out mirrors); `x,y<ix,iy>ox,oy` both, independent.
pub fn parse_node(s: &str) -> anyhow::Result<BezierNode> {
    let (head, out) = match s.split_once('>') {
        Some((h, o)) => (h, Some(parse_point(o)?)),
        None => (s, None),
    };
    let (anchor, inn) = match head.split_once('<') {
        Some((a, i)) => (a, Some(parse_point(i)?)),
        None => (head, None),
    };
    let p = parse_point(anchor)?;
    let mirror = |h: DVec3| p * 2.0 - h;
    let (h_in, h_out) = match (inn, out) {
        (Some(i), Some(o)) => (i, o),
        (Some(i), None) => (i, mirror(i)),
        (None, Some(o)) => (mirror(o), o),
        (None, None) => (p, p),
    };
    Ok(BezierNode { p, h_in, h_out })
}

/// Run lines in order as one batch. `$1`, `$2`, … stand for the objects
/// created earlier in the batch (in order) and `$last` for the latest, so a
/// multi-step build needs no ids up front. New solids are built right away
/// so a bad one fails here. Returns one report line per command; on error
/// the document may be part-way (callers keep a copy to restore).
pub fn run_batch(doc: &mut Document, lines: &[String]) -> anyhow::Result<Vec<String>> {
    let mut made: Vec<ObjectId> = Vec::new();
    let mut out = Vec::new();
    for line in lines {
        let line = line
            .split_whitespace()
            .map(|w| match w.strip_prefix('$') {
                Some("last") => made.last().map(|id| id.to_string()).ok_or_else(|| anyhow!("`$last`: nothing created yet in this batch")),
                Some(n) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => {
                    let k: usize = n.parse().unwrap();
                    made.get(k.wrapping_sub(1)).map(|id| id.to_string()).ok_or_else(|| anyhow!("`${k}`: only {} object(s) created so far in this batch", made.len()))
                }
                _ => Ok(w.to_string()),
            })
            .collect::<anyhow::Result<Vec<_>>>()
            .with_context(|| format!("in `{line}`"))?
            .join(" ");
        let outcome = parse(&line, doc).and_then(|c| apply(c, doc)).with_context(|| format!("in `{line}`"))?;
        let created: Vec<ObjectId> = match &outcome {
            Outcome::Created(id) => vec![*id],
            Outcome::Changed { created, .. } => created.clone(),
            _ => vec![],
        };
        for id in &created {
            if let Some(ObjectKind::Solid { recipe }) = doc.get(*id).map(|o| &o.kind) {
                crate::kernel::build(recipe).with_context(|| format!("in `{line}`: kernel couldn't build it"))?;
            }
        }
        made.extend(created);
        out.push(match outcome {
            Outcome::Created(id) => format!("{line} -> created #{id}"),
            Outcome::Deleted(ids) => format!("{line} -> deleted {ids:?}"),
            Outcome::Modified(ids) => format!("{line} -> modified {ids:?}"),
            Outcome::Changed { created, deleted } => format!("{line} -> created {created:?}, removed {deleted:?}"),
        });
    }
    Ok(out)
}

fn parse_id(s: &str, doc: &Document) -> anyhow::Result<ObjectId> {
    if s.eq_ignore_ascii_case("last") {
        return doc.last_id().ok_or_else(|| anyhow!("document is empty"));
    }
    s.trim_start_matches('#').parse().with_context(|| format!("`{s}` is not an object id"))
}

/// Sweep sections drawn on the Top plane, made to match for blending: each
/// runs counter-clockwise, has as many segments as the busiest one, and
/// starts at the corner facing the busiest one's first corner. A circle is
/// cut into arcs where the busiest section has its corners, so a circle
/// blending into a D shape meets the D's corners instead of twisting.
fn match_sections(sections: &[Curve]) -> anyhow::Result<Vec<Curve>> {
    use crate::curves::{Seg, segments};
    let flat = |p: DVec3| glam::DVec2::new(p.x, p.y);
    let centroid = |segs: &[Seg]| {
        let pts: Vec<DVec3> = segs.iter().flat_map(|s| s.sample(0.01).into_iter().map(|(_, p)| p)).collect();
        pts.iter().fold(DVec3::ZERO, |a, p| a + *p) / pts.len().max(1) as f64
    };
    let area = |segs: &[Seg]| {
        let pts: Vec<DVec3> = segs.iter().flat_map(|s| s.sample(0.01).into_iter().map(|(_, p)| p)).collect();
        pts.iter().zip(pts.iter().cycle().skip(1)).map(|(a, b)| a.x * b.y - b.x * a.y).sum::<f64>()
    };
    let angle_of = |c: DVec3, p: DVec3| {
        let d = flat(p - c);
        d.y.atan2(d.x)
    };
    let gap = |a: f64, b: f64| {
        let d = (a - b).rem_euclid(std::f64::consts::TAU);
        d.min(std::f64::consts::TAU - d)
    };
    // Counter-clockwise loops of segments.
    let mut loops: Vec<Vec<Seg>> = sections
        .iter()
        .map(|c| {
            let mut segs = segments(c);
            if area(&segs) < 0.0 {
                segs = segs.iter().rev().map(|s| s.reversed()).collect();
            }
            segs
        })
        .collect();
    let is_circle = |segs: &[Seg]| matches!(segs, [Seg::Circle { .. }]);
    let busiest = (0..loops.len()).max_by_key(|&k| if is_circle(&loops[k]) { 0 } else { loops[k].len() }).unwrap();
    let n = if is_circle(&loops[busiest]) { 4 } else { loops[busiest].len().max(2) };
    let rc = centroid(&loops[busiest]);
    let ref_angles: Vec<f64> = if is_circle(&loops[busiest]) {
        (0..n).map(|k| k as f64 * std::f64::consts::TAU / n as f64).collect()
    } else {
        loops[busiest].iter().map(|s| angle_of(rc, s.start())).collect()
    };
    for segs in loops.iter_mut() {
        if let [Seg::Circle { center, radius, .. }] = segs.as_slice() {
            // Arcs from corner direction to corner direction.
            let (c, r) = (*center, *radius);
            let at = |a: f64| c + DVec3::new(a.cos(), a.sin(), 0.0) * r;
            *segs = (0..n)
                .map(|k| {
                    let (a0, mut a1) = (ref_angles[k], ref_angles[(k + 1) % n]);
                    while a1 <= a0 {
                        a1 += std::f64::consts::TAU;
                    }
                    Seg::Arc { start: at(a0), mid: at(0.5 * (a0 + a1)), end: at(a1) }
                })
                .collect();
            continue;
        }
        // Split at the reference corners' directions this loop lacks.
        let c = centroid(segs);
        while segs.len() < n {
            let have: Vec<f64> = segs.iter().map(|s| angle_of(c, s.start())).collect();
            let missing = ref_angles
                .iter()
                .copied()
                .max_by(|a, b| {
                    let da = have.iter().map(|h| gap(*a, *h)).fold(f64::MAX, f64::min);
                    let db = have.iter().map(|h| gap(*b, *h)).fold(f64::MAX, f64::min);
                    da.total_cmp(&db)
                })
                .unwrap();
            let (k, u) = segs
                .iter()
                .enumerate()
                .flat_map(|(k, s)| s.sample(0.002).into_iter().map(move |(u, p)| (k, u, p)))
                .filter(|(_, u, _)| *u > 1e-3 && *u < 1.0 - 1e-3)
                .min_by(|a, b| gap(angle_of(c, a.2), missing).total_cmp(&gap(angle_of(c, b.2), missing)))
                .map(|(k, u, _)| (k, u))
                .ok_or_else(|| anyhow!("couldn't match the sweep sections up"))?;
            let s = segs[k];
            segs.splice(k..=k, [s.sub(0.0, u), s.sub(u, 1.0)]);
        }
        ensure!(segs.len() == n, "sweep sections have different numbers of corners ({} and {n}); give the simpler one corners too", segs.len());
        // Start at the corner facing the reference's first.
        let first = (0..n).min_by(|&a, &b| gap(angle_of(c, segs[a].start()), ref_angles[0]).total_cmp(&gap(angle_of(c, segs[b].start()), ref_angles[0]))).unwrap();
        segs.rotate_left(first);
    }
    Ok(loops.into_iter().map(|segs| Curve::PolyCurve { segs }).collect())
}

/// `text "<words>" [font "<name>"] [height h] [at x,y[,z]] [plane top|front|right]`.
fn parse_text(rest: &str) -> anyhow::Result<Command> {
    let usage = r#"text "<words>" [font "<name>"] [height 5] [at x,y[,z]] [plane top|front|right]"#;
    // Tokens: "quoted strings" stay whole.
    let mut toks: Vec<String> = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut t = String::new();
            loop {
                match chars.next() {
                    Some('"') => break,
                    Some(ch) => t.push(ch),
                    None => bail!("a quote isn't closed: {usage}"),
                }
            }
            toks.push(t);
        } else {
            let mut t = String::new();
            while let Some(&ch) = chars.peek() {
                if ch.is_whitespace() {
                    break;
                }
                t.push(ch);
                chars.next();
            }
            toks.push(t);
        }
    }
    let text = toks.first().cloned().filter(|t| !t.trim().is_empty()).ok_or_else(|| anyhow!("{usage}"))?;
    let (mut font, mut height, mut at, mut plane) = (None, 5.0, DVec3::ZERO, TextPlane::Top);
    let mut k = 1;
    while k < toks.len() {
        let key = toks[k].to_ascii_lowercase();
        let val = toks.get(k + 1).ok_or_else(|| anyhow!("`{key}` needs a value: {usage}"))?;
        match key.as_str() {
            "font" => font = Some(val.clone()),
            "height" | "size" => {
                height = crate::expr::eval(val).map_err(|e| anyhow!("`{val}` isn't a height: {e}"))?;
                ensure!(height > 0.0, "letter height must be positive");
            }
            "at" => at = parse_point(val)?,
            "plane" | "on" => {
                plane = match val.to_ascii_lowercase().as_str() {
                    "top" | "perspective" => TextPlane::Top,
                    "front" => TextPlane::Front,
                    "right" => TextPlane::Right,
                    other => bail!("`{other}` isn't a plane (top, front or right)"),
                }
            }
            other => bail!("`{other}`? {usage}"),
        }
        k += 2;
    }
    Ok(Command::Text { text, font, height, at, plane })
}

/// A layer by id or by name (case-insensitive).
fn layer_ref(s: &str, doc: &Document) -> anyhow::Result<crate::doc::LayerId> {
    let s = s.trim();
    if let Ok(id) = s.trim_start_matches('#').parse::<u64>() {
        if doc.layer(id).is_some() {
            return Ok(id);
        }
    }
    doc.layers
        .iter()
        .find(|l| l.name.eq_ignore_ascii_case(s))
        .map(|l| l.id)
        .ok_or_else(|| anyhow!("no layer `{s}` (layers: {})", doc.layers.iter().map(|l| format!("{} {}", l.id, l.name)).collect::<Vec<_>>().join(", ")))
}

/// The basic layer palette, by name.
pub const LAYER_COLORS: [(&str, [u8; 3]); 8] = [
    ("black", [0x1E, 0x1E, 0x1E]),
    ("red", [0xD6, 0x3B, 0x3B]),
    ("orange", [0xE0, 0x7B, 0x1F]),
    ("yellow", [0xC9, 0xA2, 0x00]),
    ("green", [0x2E, 0x9E, 0x5B]),
    ("blue", [0x2F, 0x6F, 0xD6]),
    ("violet", [0x7C, 0x4D, 0xE0]),
    ("gray", [0x8A, 0x8A, 0x8A]),
];

fn parse_color(s: &str) -> anyhow::Result<[u8; 3]> {
    let t = s.trim().to_ascii_lowercase();
    if let Some((_, c)) = LAYER_COLORS.iter().find(|(n, _)| *n == t) {
        return Ok(*c);
    }
    if let Some(h) = t.strip_prefix('#') {
        ensure!(h.len() == 6, "a hex color has 6 digits: #2F6FD6");
        let v = u32::from_str_radix(h, 16).context("not a hex color")?;
        return Ok([(v >> 16) as u8, (v >> 8) as u8, v as u8]);
    }
    let parts: Vec<u8> = t.split(',').map(|p| p.trim().parse::<u8>()).collect::<Result<_, _>>().context("a color is a name, #RRGGBB or r,g,b")?;
    ensure!(parts.len() == 3, "a color is a name, #RRGGBB or r,g,b");
    Ok([parts[0], parts[1], parts[2]])
}

fn parse_layer(args: &[&str], doc: &Document) -> anyhow::Result<Command> {
    let usage = "layer new <name> | rename <layer> <name> | color <layer> <color> | show|hide|lock|unlock <layer> | current <layer> | move <ids> / <layer> | delete <layer>";
    let sub = args.first().map(|a| a.to_ascii_lowercase()).ok_or_else(|| anyhow!("{usage}"))?;
    let rest = &args[1..];
    let joined = || rest.join(" ");
    Ok(Command::Layer(match sub.as_str() {
        "new" | "add" => {
            ensure!(!rest.is_empty(), "layer new <name>");
            LayerOp::New { name: joined() }
        }
        "rename" => {
            ensure!(rest.len() >= 2, "layer rename <layer> <new name>");
            LayerOp::Rename { layer: layer_ref(rest[0], doc)?, name: rest[1..].join(" ") }
        }
        "color" | "colour" => {
            ensure!(rest.len() == 2, "layer color <layer> <name|#RRGGBB|r,g,b>");
            LayerOp::Color { layer: layer_ref(rest[0], doc)?, color: parse_color(rest[1])? }
        }
        "show" | "hide" => LayerOp::Show { layer: layer_ref(&joined(), doc)?, on: sub == "show" },
        "lock" | "unlock" => LayerOp::Lock { layer: layer_ref(&joined(), doc)?, on: sub == "lock" },
        "current" | "use" => LayerOp::Current { layer: layer_ref(&joined(), doc)? },
        "move" => {
            let k = rest.iter().position(|a| *a == "/").ok_or_else(|| anyhow!("layer move <ids> / <layer>"))?;
            let ids = rest[..k].iter().map(|a| parse_id(a, doc)).collect::<anyhow::Result<Vec<_>>>()?;
            ensure!(!ids.is_empty(), "layer move <ids> / <layer>");
            LayerOp::Move { ids, layer: layer_ref(&rest[k + 1..].join(" "), doc)? }
        }
        "delete" | "remove" => LayerOp::Delete { layer: layer_ref(&joined(), doc)? },
        _ => bail!("{usage}"),
    }))
}

fn apply_layer(op: LayerOp, doc: &mut Document) -> anyhow::Result<Outcome> {
    doc.ensure_layers();
    Ok(match op {
        LayerOp::New { name } => {
            let name = name.trim().to_string();
            ensure!(!name.is_empty(), "a layer needs a name");
            ensure!(!doc.layers.iter().any(|l| l.name.eq_ignore_ascii_case(&name)), "there's already a layer called {name}");
            let id = doc.layers.iter().map(|l| l.id).max().unwrap_or(0) + 1;
            // The next palette color not yet taken (after black), for a quick tell-apart.
            let color = LAYER_COLORS
                .iter()
                .skip(1)
                .map(|(_, c)| *c)
                .find(|c| !doc.layers.iter().any(|l| l.color == *c))
                .unwrap_or(LAYER_COLORS[(id as usize) % LAYER_COLORS.len()].1);
            doc.layers.push(crate::doc::Layer { id, name, color, visible: true, locked: false });
            doc.current_layer = id;
            Outcome::Modified(vec![])
        }
        LayerOp::Rename { layer, name } => {
            let name = name.trim().to_string();
            ensure!(!name.is_empty(), "a layer needs a name");
            ensure!(!doc.layers.iter().any(|l| l.id != layer && l.name.eq_ignore_ascii_case(&name)), "there's already a layer called {name}");
            doc.layer_mut(layer).ok_or_else(|| anyhow!("no layer {layer}"))?.name = name;
            Outcome::Modified(vec![])
        }
        LayerOp::Color { layer, color } => {
            doc.layer_mut(layer).ok_or_else(|| anyhow!("no layer {layer}"))?.color = color;
            Outcome::Modified(vec![])
        }
        LayerOp::Show { layer, on } => {
            doc.layer_mut(layer).ok_or_else(|| anyhow!("no layer {layer}"))?.visible = on;
            Outcome::Modified(vec![])
        }
        LayerOp::Lock { layer, on } => {
            doc.layer_mut(layer).ok_or_else(|| anyhow!("no layer {layer}"))?.locked = on;
            Outcome::Modified(vec![])
        }
        LayerOp::Current { layer } => {
            let l = doc.layer_mut(layer).ok_or_else(|| anyhow!("no layer {layer}"))?;
            // Drawing onto a hidden layer would make things vanish as they're made.
            l.visible = true;
            doc.current_layer = layer;
            Outcome::Modified(vec![])
        }
        LayerOp::Move { ids, layer } => {
            ensure!(doc.layer(layer).is_some(), "no layer {layer}");
            for id in &ids {
                ensure!(doc.get(*id).is_some(), "no object {id}");
            }
            for id in &ids {
                doc.get_mut(*id).unwrap().layer = layer;
            }
            Outcome::Modified(ids)
        }
        LayerOp::Delete { layer } => {
            let k = doc.layers.iter().position(|l| l.id == layer).ok_or_else(|| anyhow!("no layer {layer}"))?;
            ensure!(doc.layers.len() > 1, "that's the only layer; a document always keeps one");
            let to = if k > 0 { doc.layers[k - 1].id } else { doc.layers[1].id };
            let moved: Vec<ObjectId> = doc.objects.iter().filter(|o| o.layer == layer).map(|o| o.id).collect();
            for o in doc.objects.iter_mut().filter(|o| o.layer == layer) {
                o.layer = to;
            }
            doc.layers.remove(k);
            if doc.current_layer == layer {
                doc.current_layer = to;
            }
            Outcome::Modified(moved)
        }
    })
}

/// The point and direction `t` of the way along a sampled path (by length).
fn along(pts: &[DVec3], t: f64) -> (DVec3, DVec3) {
    let total: f64 = pts.windows(2).map(|w| w[0].distance(w[1])).sum();
    let mut left = (t * total).clamp(0.0, total);
    let last = pts.len() - 2;
    for (k, w) in pts.windows(2).enumerate() {
        let len = w[0].distance(w[1]);
        if len > 0.0 && (left <= len || k == last) {
            return (w[0].lerp(w[1], (left / len).min(1.0)), (w[1] - w[0]) / len);
        }
        left -= len;
    }
    (pts[last + 1], (pts[last + 1] - pts[last]).normalize_or_zero())
}

/// The normal of the plane a sampled path lies in (pointing up, +Z side
/// first), or none if it isn't flat or is a straight line.
fn flat_normal(pts: &[DVec3]) -> Option<DVec3> {
    let a = pts[0];
    let b = *pts.iter().max_by(|p, q| p.distance(a).total_cmp(&q.distance(a)))?;
    let c = *pts.iter().max_by(|p, q| (**p - a).cross(b - a).length().total_cmp(&(**q - a).cross(b - a).length()))?;
    let mut n = (b - a).cross(c - a).try_normalize()?;
    if pts.iter().any(|p| (*p - a).dot(n).abs() > 1e-6) {
        return None;
    }
    if n.z < -1e-9 || (n.z.abs() <= 1e-9 && (n.y < -1e-9 || (n.y.abs() <= 1e-9 && n.x < 0.0))) {
        n = -n;
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(doc: &mut Document, s: &str) -> anyhow::Result<Outcome> {
        let c = parse(s, doc)?;
        apply(c, doc)
    }

    #[test]
    fn named_parts_keep_their_names_in_a_step() {
        let mut d = Document::new();
        run(&mut d, "box 0,0 10,10 5").unwrap(); // 1
        run(&mut d, "cylinder 20,0 3 8").unwrap(); // 2
        run(&mut d, "cylinder 30,0 3 8").unwrap(); // 3
        run(&mut d, "name 1 Top cap").unwrap();
        run(&mut d, "name 2 3 / Engraving").unwrap();
        assert_eq!(d.get(1).unwrap().name, "Top cap");
        assert_eq!(d.get(3).unwrap().name, "Engraving");
        assert!(run(&mut d, "name 1").is_err());
        let path = std::env::temp_dir().join(format!("kerf-named-{}.step", std::process::id()));
        assert_eq!(crate::kernel::export(&d, &path).unwrap(), 3);
        let step = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(step.contains("PRODUCT('Top cap'"), "{}", step.lines().filter(|l| l.contains("PRODUCT(")).collect::<Vec<_>>().join("\n"));
        assert_eq!(step.matches("PRODUCT('Engraving'").count(), 2);
    }

    #[test]
    fn join_groups_solids_and_explode_splits_them() {
        let mut d = Document::new();
        run(&mut d, "box 0,0 2,2 2").unwrap(); // 1
        run(&mut d, "box 5,0 7,2 2").unwrap(); // 2
        let Outcome::Changed { created, deleted } = run(&mut d, "join 1 2").unwrap() else { panic!() };
        assert_eq!((created.len(), deleted.len()), (1, 2));
        let g = created[0];
        assert!(matches!(&d.get(g).unwrap().kind, ObjectKind::Solid { recipe: SolidRecipe::Group { parts } } if parts.len() == 2));
        // A group moves as one and cuts as all its parts.
        run(&mut d, &format!("move {g} 0,0,1")).unwrap();
        run(&mut d, "box -1,-1,-1 8,3 5").unwrap();
        let block = d.objects.last().unwrap().id;
        let Outcome::Changed { created, .. } = run(&mut d, &format!("subtract {block} / {g}")).unwrap() else { panic!() };
        let ObjectKind::Solid { recipe } = &d.get(created[0]).unwrap().kind else { panic!() };
        let vol = crate::kernel::build(recipe).unwrap().volume();
        assert!((vol - (9.0 * 4.0 * 5.0 - 2.0 * 8.0)).abs() < 1e-6, "{vol}");
        // Joining a group with another solid adds to it; explode gives the parts back.
        let mut e = Document::new();
        run(&mut e, "box 0,0 2,2 2").unwrap();
        run(&mut e, "box 5,0 7,2 2").unwrap();
        run(&mut e, "box 10,0 12,2 2").unwrap();
        let Outcome::Changed { created, .. } = run(&mut e, "join 1 2").unwrap() else { panic!() };
        let Outcome::Changed { created, .. } = run(&mut e, &format!("join {} 3", created[0])).unwrap() else { panic!() };
        let Outcome::Changed { created, .. } = run(&mut e, &format!("explode {}", created[0])).unwrap() else { panic!() };
        assert_eq!(created.len(), 3);
        assert!(run(&mut e, &format!("join {}", created[0])).is_err());
    }

    #[test]
    fn grouped_boolean_stays_one_object() {
        // A thin box right through a block leaves two halves.
        let setup = |d: &mut Document| {
            run(d, "box 0,0 10,10 5").unwrap();
            run(d, "box 4.5,-1 5.5,11 5").unwrap();
        };
        let mut d = Document::new();
        setup(&mut d);
        let Outcome::Changed { created, .. } = run(&mut d, "subtract 1 / 2").unwrap() else { panic!() };
        assert_eq!(created.len(), 2, "separate by default");
        let mut g = Document::new();
        setup(&mut g);
        let Outcome::Changed { created, .. } = run(&mut g, "subtract 1 / 2 group").unwrap() else { panic!() };
        assert_eq!(created.len(), 1, "grouped");
        // Explode splits the group.
        let Outcome::Changed { created, .. } = run(&mut g, &format!("explode {}", created[0])).unwrap() else { panic!() };
        assert_eq!(created.len(), 2);
        assert!(run(&mut g, "union 4 5 group").is_err(), "union doesn't group");
    }

    fn solid(d: &Document, id: ObjectId) -> &SolidRecipe {
        match &d.get(id).unwrap().kind {
            ObjectKind::Solid { recipe } => recipe,
            _ => panic!("{id} isn't a solid"),
        }
    }

    #[test]
    fn wrap_cuts_a_window_through_a_tube_wall() {
        let mut d = Document::new();
        run(&mut d, "cylinder 0,0 20 40").unwrap(); // 1
        run(&mut d, "cylinder 0,0,-1 18 42").unwrap(); // 2
        run(&mut d, "subtract 1 / 2").unwrap(); // 3
        run(&mut d, "circle 0,0 20").unwrap(); // 4
        // 20 across (1 radian at r 20) by 20 up, drawn in the Front plane.
        run(&mut d, "polyline -10,0,10 10,0,10 10,0,30 -10,0,30 close").unwrap(); // 5
        let before = crate::kernel::build(solid(&d, 3)).unwrap().volume();
        let Outcome::Created(w) = run(&mut d, "wrap 5 4 5").unwrap() else { panic!() };
        let Outcome::Changed { created, .. } = run(&mut d, &format!("subtract 3 / {w}")).unwrap() else { panic!() };
        assert_eq!(created.len(), 1);
        let after = crate::kernel::build(solid(&d, created[0])).unwrap().volume();
        // The window: 1 radian of the wall (r 18 to 20) by 20 tall.
        let window = 1.0 * (20.0f64.powi(2) - 18.0f64.powi(2)) / 2.0 * 20.0;
        assert!((before - after - window).abs() < 0.5, "{}", before - after);
        // The rolled outline comes out as a curve too.
        let Outcome::Created(c) = run(&mut d, "wrap 5 4 curve").unwrap() else { panic!() };
        assert!(matches!(d.get(c).unwrap().kind, ObjectKind::Curve { .. }));
        assert!(run(&mut d, "polyline -100,0,0 100,0,0 100,0,5 -100,0,5 close").is_ok());
        let wide = d.objects.last().unwrap().id;
        assert!(run(&mut d, &format!("wrap {wide} 4")).is_err(), "wider than once around");
    }

    #[test]
    fn wrap_exactly_once_around_makes_a_clean_ring() {
        let mut d = Document::new();
        run(&mut d, "circle 0,0 10").unwrap(); // 1
        // Exactly once around (r 10), 20 tall, with a V notch 10 deep in the top.
        let (l, r) = (-10.0, -10.0 + std::f64::consts::TAU * 10.0);
        let m = (l + r) / 2.0;
        run(&mut d, &format!("polyline {l},0,0 {r},0,0 {r},0,20 {},0,20 {m},0,10 {},0,20 {l},0,20 close", m + 10.0, m - 10.0)).unwrap(); // 2
        let Outcome::Created(w) = run(&mut d, "wrap 2 1").unwrap() else { panic!() };
        // The left and right edges meet: still one solid, and it meshes.
        let recipe = solid(&d, w);
        let t = crate::kernel::tessellate_recipe(recipe).unwrap();
        assert!(!t.indices.is_empty());
        // Volume: the drawing's area in (angle, height) times (R^2 - r^2) / 2,
        // between r 10 (the circle) and 7.5 (depth 2.5).
        let area = std::f64::consts::TAU * 20.0 - 0.5 * 2.0 * 10.0;
        let want = area * (10.0f64.powi(2) - 7.5f64.powi(2)) / 2.0;
        let got = crate::kernel::build(recipe).unwrap().volume();
        assert!((got - want).abs() < 0.5, "{got} vs {want}");
    }

    #[test]
    fn wrap_at_an_angle_turns_the_start() {
        let mut d = Document::new();
        run(&mut d, "circle 0,0 10").unwrap(); // 1
        // A small square anywhere on the page: 2 wide, 2 tall.
        run(&mut d, "polyline 40,0,5 42,0,5 42,0,7 40,0,7 close").unwrap(); // 2
        let center_of = |d: &Document, id| {
            let t = crate::kernel::tessellate_recipe(solid(d, id)).unwrap();
            DVec3::new((t.min[0] + t.max[0]) as f64, (t.min[1] + t.max[1]) as f64, (t.min[2] + t.max[2]) as f64) / 2.0
        };
        // Default: the left edge at the front (-y), so it sits just right of front.
        let Outcome::Created(a) = run(&mut d, "wrap 2 1 1").unwrap() else { panic!() };
        let c = center_of(&d, a);
        assert!(c.y < -8.0 && c.x > 0.0 && c.x < 2.0, "{c}");
        // at 90: the left edge lands at +x (the right side, seen from the front).
        let Outcome::Created(b) = run(&mut d, "wrap 2 1 1 at 90").unwrap() else { panic!() };
        let c = center_of(&d, b);
        assert!(c.x > 8.0 && c.y > 0.0 && c.y < 2.0, "{c}");
        // The rolled curve takes the angle too.
        let Outcome::Created(k) = run(&mut d, "wrap 2 1 at 180 curve").unwrap() else { panic!() };
        let ObjectKind::Curve { curve } = &d.get(k).unwrap().kind else { panic!() };
        assert!(curve.sample(0.01).iter().all(|p| p.y > 9.0), "the back");
    }

    #[test]
    fn wrap_onto_a_rounded_rectangle() {
        use std::f64::consts::PI;
        let vol = |d: &Document, id| crate::kernel::build(solid(d, id)).unwrap().volume();
        let mut d = Document::new();
        // 40 x 20 on the Top plane, corners r 5: perimeter 2*30 + 2*10 + 2*pi*5.
        run(&mut d, "rect -20,-10 20,10").unwrap(); // 1
        for c in ["-20,-10", "20,-10", "20,10", "-20,10"] {
            let id = d.objects.last().unwrap().id;
            run(&mut d, &format!("fillet {id} 5 {c}")).unwrap();
        }
        let outline = d.objects.last().unwrap().id;
        let per = 80.0 + 10.0 * PI;
        // A 10 x 10 square drawn anywhere in the Front plane: its left edge
        // lands at 0, the middle of the front side (0,-10), running toward +x.
        run(&mut d, "polyline 100,0,5 110,0,5 110,0,15 100,0,15 close").unwrap();
        let sq = d.objects.last().unwrap().id;
        let Outcome::Created(a) = run(&mut d, &format!("wrap {sq} {outline} 2")).unwrap() else { panic!() };
        assert!((vol(&d, a) - 200.0).abs() < 0.01, "{}", vol(&d, a));
        let t = crate::kernel::tessellate_recipe(solid(&d, a)).unwrap();
        let mid = |i: usize| (t.min[i] + t.max[i]) as f64 / 2.0;
        assert!((mid(0) - 5.0).abs() < 1e-3 && (mid(1) + 9.0).abs() < 1e-3 && (mid(2) - 10.0).abs() < 1e-3, "{:?} {:?}", t.min, t.max);
        // 20 wide, shifted 10 along: 5 on the front side, the corner, then
        // the rest on the right side.
        run(&mut d, "polyline 0,0,5 20,0,5 20,0,15 0,0,15 close").unwrap();
        let wide = d.objects.last().unwrap().id;
        let Outcome::Created(b) = run(&mut d, &format!("wrap {wide} {outline} 2 at {}%", 1000.0 / per)).unwrap() else { panic!() };
        let arc = 2.5 * PI;
        let want = 5.0 * 10.0 * 2.0 + (PI / 2.0) / 2.0 * (25.0 - 9.0) * 10.0 + (15.0 - arc) * 10.0 * 2.0;
        assert!((vol(&d, b) - want).abs() < 0.05, "{} vs {want}", vol(&d, b));
        crate::kernel::tessellate_recipe(solid(&d, b)).unwrap();
        // Once around: a band, the outline's ring 2 deep (P*d - pi*d^2) x 10.
        run(&mut d, &format!("polyline 0,0,0 {per},0,0 {per},0,10 0,0,10 close")).unwrap();
        let band = d.objects.last().unwrap().id;
        let Outcome::Created(c) = run(&mut d, &format!("wrap {band} {outline} 2")).unwrap() else { panic!() };
        let want = (per * 2.0 - PI * 4.0) * 10.0;
        assert!((vol(&d, c) - want).abs() < 0.05, "{} vs {want}", vol(&d, c));
        crate::kernel::tessellate_recipe(solid(&d, c)).unwrap();
        // Too wide is refused; the curve option lands on the wall.
        run(&mut d, &format!("polyline 0,0,0 {},0,0 {},0,10 0,0,10 close", per + 1.0, per + 1.0)).unwrap();
        let over = d.objects.last().unwrap().id;
        assert!(run(&mut d, &format!("wrap {over} {outline}")).is_err());
        let Outcome::Created(k) = run(&mut d, &format!("wrap {sq} {outline} curve")).unwrap() else { panic!() };
        let ObjectKind::Curve { curve } = &d.get(k).unwrap().kind else { panic!() };
        assert!(curve.sample(0.01).iter().all(|p| (p.y + 10.0).abs() < 1e-6 && p.x > -1e-6 && p.x < 10.0 + 1e-6), "on the front side");
    }

    #[test]
    fn wrap_several_shapes_with_a_frame() {
        let mut d = Document::new();
        run(&mut d, "rect -10,-10 10,10").unwrap(); // 1: 80 around
        run(&mut d, "polyline 0,0,0 80,0,0 80,0,20 0,0,20 close").unwrap(); // 2: the frame
        run(&mut d, "polyline 4,0,10 6,0,10 6,0,12 4,0,12 close").unwrap(); // 3: at 4..6
        run(&mut d, "polyline 24,0,10 26,0,10 26,0,12 24,0,12 close").unwrap(); // 4: at 24..26
        let Outcome::Created(w) = run(&mut d, "wrap 2 3 4 / 1 1").unwrap() else { panic!() };
        // Two 2 x 2 x 1 pieces; the frame isn't wrapped.
        let SolidRecipe::Group { parts } = solid(&d, w) else { panic!("a group") };
        assert_eq!(parts.len(), 2);
        assert!((crate::kernel::build(solid(&d, w)).unwrap().volume() - 8.0).abs() < 1e-6);
        // Placed from the frame's left edge: 5 along is the front face, 25
        // along is 15 up the right face.
        let Outcome::Changed { created, .. } = run(&mut d, "wrap 2 3 4 / 1 curve").unwrap() else { panic!() };
        let mid = |d: &Document, id| {
            let ObjectKind::Curve { curve } = &d.get(id).unwrap().kind else { panic!() };
            let p = curve.sample(0.01);
            p.iter().fold(DVec3::ZERO, |a, b| a + *b) / p.len() as f64
        };
        assert!(mid(&d, created[0]).distance(DVec3::new(5.0, -10.0, 11.0)) < 0.2, "{}", mid(&d, created[0]));
        assert!(mid(&d, created[1]).distance(DVec3::new(10.0, 5.0, 11.0)) < 0.2, "{}", mid(&d, created[1]));
        // Without the frame the leftmost shape's edge is 0.
        let Outcome::Changed { created, .. } = run(&mut d, "wrap 3 4 / 1 curve").unwrap() else { panic!() };
        assert!(mid(&d, created[0]).distance(DVec3::new(1.0, -10.0, 11.0)) < 0.2, "{}", mid(&d, created[0]));
        // A frame wider than once around is refused.
        run(&mut d, "polyline 0,0,0 81,0,0 81,0,20 0,0,20 close").unwrap();
        let wide = d.objects.last().unwrap().id;
        assert!(run(&mut d, &format!("wrap {wide} 3 / 1")).is_err());
    }

    #[test]
    fn two_sided_extrude() {
        let mut d = Document::new();
        run(&mut d, "circle 0,0 5").unwrap();
        let Outcome::Created(id) = run(&mut d, "extrude 1 20 back 5").unwrap() else { panic!() };
        let ObjectKind::Solid { recipe: SolidRecipe::Extrude { profile: Curve::Circle { center, .. }, direction, .. } } = &d.get(id).unwrap().kind else { panic!() };
        assert!((center.z + 5.0).abs() < 1e-9 && (direction.z - 25.0).abs() < 1e-9, "{center} {direction}");
        // Downward: 10 down and 2 up.
        let Outcome::Created(id) = run(&mut d, "extrude 1 -10 back 2").unwrap() else { panic!() };
        let ObjectKind::Solid { recipe: SolidRecipe::Extrude { profile: Curve::Circle { center, .. }, direction, .. } } = &d.get(id).unwrap().kind else { panic!() };
        assert!((center.z - 2.0).abs() < 1e-9 && (direction.z + 12.0).abs() < 1e-9, "{center} {direction}");
        assert!(run(&mut d, "extrude 1 10 back").is_err());
    }

    #[test]
    fn rect_then_extrude() {
        let mut d = Document::new();
        assert_eq!(run(&mut d, "rect 0,0 10,5").unwrap(), Outcome::Created(1));
        assert_eq!(run(&mut d, "extrude last 3").unwrap(), Outcome::Created(2));
        assert_eq!(d.objects.len(), 2, "the rectangle stays beside the solid");
        assert!(matches!(d.get(1).unwrap().kind, ObjectKind::Curve { .. }));
        let ObjectKind::Solid { recipe: SolidRecipe::Extrude { direction, .. } } = &d.get(2).unwrap().kind else {
            panic!()
        };
        assert!((*direction - DVec3::new(0.0, 0.0, 3.0)).length() < 1e-9);
    }

    #[test]
    fn bezier_command_mirrors_handles() {
        let mut d = Document::new();
        run(&mut d, "bezier 0,0 10,0>15,5 10,10 close").unwrap();
        let ObjectKind::Curve { curve: Curve::Bezier { nodes, closed } } = &d.objects[0].kind else { panic!() };
        assert!(*closed);
        assert_eq!(nodes[1].h_in, DVec3::new(5.0, -5.0, 0.0));
        assert_eq!(nodes[0].h_in, nodes[0].p);
        assert_eq!(run(&mut d, "extrude last 4").unwrap(), Outcome::Created(2));
    }

    #[test]
    fn trim_join_explode_commands() {
        let mut d = Document::new();
        run(&mut d, "line 0,0 10,0").unwrap();
        run(&mut d, "line 5,-5 5,5").unwrap();
        let Outcome::Changed { created, deleted } = run(&mut d, "trim 1 8,0").unwrap() else { panic!() };
        assert_eq!((created.len(), deleted), (1, vec![1]));
        run(&mut d, "line 5,0 5,8").unwrap();
        assert!(run(&mut d, "join 3 2").is_err(), "line 2 crosses but its ends don't touch line 3's");
        run(&mut d, "join 3 4").unwrap();
        let Outcome::Changed { created, .. } = run(&mut d, "explode last").unwrap() else { panic!() };
        assert_eq!(created.len(), 2);
    }

    #[test]
    fn move_copy_grip_commands() {
        let mut d = Document::new();
        run(&mut d, "rect 0,0 10,5").unwrap();
        run(&mut d, "extrude 1 3").unwrap();
        run(&mut d, "circle 20,0 2").unwrap();
        assert_eq!(run(&mut d, "move 2 3 0,10").unwrap(), Outcome::Modified(vec![2, 3]));
        let ObjectKind::Curve { curve: Curve::Circle { center, .. } } = &d.get(3).unwrap().kind else { panic!() };
        assert_eq!(*center, DVec3::new(20.0, 10.0, 0.0));
        let Outcome::Changed { created, .. } = run(&mut d, "copy 3 5,0").unwrap() else { panic!() };
        assert_eq!(created, vec![4]);
        assert_eq!(run(&mut d, "grip 4 1 25,15").unwrap(), Outcome::Modified(vec![4]));
        let ObjectKind::Curve { curve: Curve::Circle { radius, .. } } = &d.get(4).unwrap().kind else { panic!() };
        assert!((*radius - 5.0).abs() < 1e-9);
        assert!(run(&mut d, "grip 4 9 0,0").is_err());
    }

    #[test]
    fn extrude_several_with_a_hole() {
        let mut d = Document::new();
        run(&mut d, "rect 0,0 20,10").unwrap();
        run(&mut d, "circle 10,5 3").unwrap();
        run(&mut d, "circle 40,5 3").unwrap();
        let Outcome::Changed { created, deleted } = run(&mut d, "extrude 1 2 3 4").unwrap() else { panic!() };
        assert!(deleted.is_empty(), "the curves stay");
        assert_eq!(created.len(), 2, "plate with a hole + separate cylinder");
        let holes: usize = d
            .objects
            .iter()
            .map(|o| match &o.kind {
                ObjectKind::Solid { recipe: SolidRecipe::Extrude { holes, .. } } => holes.len(),
                _ => 0,
            })
            .sum();
        assert_eq!(holes, 1);
    }

    #[test]
    fn fillet_vertical_edge_of_extruded_plate() {
        let mut d = Document::new();
        run(&mut d, "rect -16,6 3,-9").unwrap();
        run(&mut d, "circle -8,-2 4").unwrap();
        run(&mut d, "extrude 1 2 15").unwrap();
        let id = d.last_id().unwrap();
        // A point on the vertical edge at the outline's corner (3,6).
        assert_eq!(run(&mut d, &format!("fillet {id} 3 2.9,5.9,7.5")).unwrap(), Outcome::Modified(vec![id]));
        let ObjectKind::Solid { recipe: SolidRecipe::Extrude { profile, holes, .. } } = &d.get(id).unwrap().kind else { panic!() };
        assert!(matches!(profile, Curve::PolyCurve { .. }), "outline gained an arc");
        assert_eq!(holes.len(), 1, "hole kept");
        assert!(run(&mut d, &format!("fillet {id} 30 -16,-9,7.5")).is_err(), "too big for the corner");
    }

    #[test]
    fn primitive_commands() {
        let mut d = Document::new();
        for c in ["box 0,0 10,5 3", "cylinder 20,0 4 10", "sphere 0,20,5 5", "cone 20,20 4 10", "tcone 40,0 4 2 10", "torus 40,20 10 2"] {
            assert!(matches!(run(&mut d, c).unwrap(), Outcome::Created(_)), "{c}");
        }
        let names: Vec<_> = d.objects.iter().map(|o| o.name.split(' ').next().unwrap().to_string()).collect();
        assert_eq!(names, ["Box", "Cylinder", "Sphere", "Cone", "Truncated", "Torus"]);
        assert!(run(&mut d, "torus 0,0 2 3").is_err());
        assert!(run(&mut d, "sphere 0,0 -1").is_err());
    }

    #[test]
    fn rotate_command() {
        let mut d = Document::new();
        run(&mut d, "rect 10,0 20,5").unwrap();
        run(&mut d, "extrude 1 3").unwrap();
        run(&mut d, "circle 15,0 1").unwrap();
        assert_eq!(run(&mut d, "rotate 2 3 0,0 90").unwrap(), Outcome::Modified(vec![2, 3]));
        let ObjectKind::Curve { curve: Curve::Circle { center, .. } } = &d.get(3).unwrap().kind else { panic!() };
        assert!(center.distance(DVec3::new(0.0, 15.0, 0.0)) < 1e-9);
        let ObjectKind::Solid { recipe } = &d.get(2).unwrap().kind else { panic!() };
        let t = crate::kernel::tessellate_recipe(recipe).unwrap();
        assert!((t.max[1] - 20.0).abs() < 1e-4 && (t.min[0] + 5.0).abs() < 1e-4, "{:?} {:?}", t.min, t.max);
        run(&mut d, "rotate 3 0,0 pi/2 x").unwrap();
        let ObjectKind::Curve { curve: Curve::Circle { center, normal, .. } } = &d.get(3).unwrap().kind else { panic!() };
        assert!(center.distance(DVec3::new(0.0, 0.0, 15.0)) < 1e-9 && normal.distance(DVec3::NEG_Y) < 1e-9);
    }

    #[test]
    fn boolean_commands() {
        use crate::kernel::tessellate_recipe;
        let bbox = |d: &Document, id: ObjectId| match &d.get(id).unwrap().kind {
            ObjectKind::Solid { recipe } => {
                let t = tessellate_recipe(recipe).unwrap();
                (t.min, t.max)
            }
            _ => panic!("not a solid"),
        };
        let mut d = Document::new();
        run(&mut d, "box 0,0 10,10 10").unwrap();
        run(&mut d, "box 5,0 15,10 10").unwrap();
        let Outcome::Changed { created, deleted } = run(&mut d, "union 1 2").unwrap() else { panic!() };
        assert_eq!((created.len(), deleted.len(), d.objects.len()), (1, 2, 1));
        let (min, max) = bbox(&d, created[0]);
        assert!(min[0].abs() < 1e-4 && (max[0] - 15.0).abs() < 1e-4);
        // A hole through a box keeps the box's name.
        run(&mut d, "box 20,0 30,10 5").unwrap();
        let b = d.last_id().unwrap();
        run(&mut d, "cylinder 25,5 2 5").unwrap();
        let c = d.last_id().unwrap();
        let Outcome::Changed { created, .. } = run(&mut d, &format!("subtract {b} {c}")).unwrap() else { panic!() };
        assert!(d.get(created[0]).unwrap().name.starts_with("Box"));
        // Intersect: only the overlap is left.
        run(&mut d, "box 40,0 50,10 10").unwrap();
        let p = d.last_id().unwrap();
        run(&mut d, "box 45,0 55,10 10").unwrap();
        let q = d.last_id().unwrap();
        let Outcome::Changed { created, .. } = run(&mut d, &format!("intersect {p} {q}")).unwrap() else { panic!() };
        let (min, max) = bbox(&d, created[0]);
        assert!((min[0] - 45.0).abs() < 1e-4 && (max[0] - 50.0).abs() < 1e-4);
        // Moving a baked result moves its inputs with it.
        run(&mut d, &format!("move {} 0,20", created[0])).unwrap();
        let (min, _) = bbox(&d, created[0]);
        assert!((min[1] - 20.0).abs() < 1e-4);
        // Disjoint intersect and curves are refused, leaving the document alone.
        run(&mut d, "box 100,0 101,1 1").unwrap();
        let far = d.last_id().unwrap();
        let n = d.objects.len();
        assert!(run(&mut d, &format!("intersect {far} {}", created[0])).is_err());
        run(&mut d, "circle 0,50 3").unwrap();
        let circle = d.last_id().unwrap();
        assert!(run(&mut d, &format!("union {far} {circle}")).unwrap_err().to_string().contains("curve"));
        assert_eq!(d.objects.len(), n + 1);
    }

    #[test]
    fn cut_through_splits_into_separate_solids() {
        use crate::kernel::tessellate_recipe;
        let mut d = Document::new();
        run(&mut d, "box 0,0 10,4 3").unwrap();
        run(&mut d, "box 4.5,-1 5.5,5 5").unwrap();
        let Outcome::Changed { created, .. } = run(&mut d, "subtract 1 2").unwrap() else { panic!() };
        assert_eq!(created.len(), 2, "two halves");
        let spans: Vec<(f32, f32)> = created
            .iter()
            .map(|id| match &d.get(*id).unwrap().kind {
                ObjectKind::Solid { recipe } => {
                    let t = tessellate_recipe(recipe).unwrap();
                    (t.min[0], t.max[0])
                }
                _ => panic!(),
            })
            .collect();
        let mut spans = spans;
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!((spans[0].0 - 0.0).abs() < 1e-3 && (spans[0].1 - 4.5).abs() < 1e-3, "{spans:?}");
        assert!((spans[1].0 - 5.5).abs() < 1e-3 && (spans[1].1 - 10.0).abs() < 1e-3, "{spans:?}");
        // Each half still knows which it is after moving and mirroring.
        let right = created.iter().find(|id| match &d.get(**id).unwrap().kind {
            ObjectKind::Solid { recipe } => tessellate_recipe(recipe).unwrap().min[0] > 5.0,
            _ => false,
        });
        let right = *right.unwrap();
        run(&mut d, &format!("move {right} 0,20")).unwrap();
        run(&mut d, &format!("mirror {right} 20,0 20,10 delete")).unwrap();
        let ObjectKind::Solid { recipe } = &d.get(right).unwrap().kind else { panic!() };
        let t = tessellate_recipe(recipe).unwrap();
        // x 5.5..10 mirrored across x = 20 -> 30..34.5, moved up 20.
        assert!((t.min[0] - 30.0).abs() < 1e-3 && (t.max[0] - 34.5).abs() < 1e-3 && t.min[1] > 19.0, "{:?} {:?}", t.min, t.max);
        // `split` breaks up an older result made before this rule.
        let mut old = Document::new();
        run(&mut old, "box 0,0 10,4 3").unwrap();
        let solid = |op, t: &str, c: &str| {
            let (mut tmp, mut q) = (Document::new(), Vec::new());
            run(&mut tmp, t).unwrap();
            run(&mut tmp, c).unwrap();
            for o in &tmp.objects {
                if let ObjectKind::Solid { recipe } = &o.kind {
                    q.push(recipe.clone());
                }
            }
            SolidRecipe::Boolean { operation: op, target: Box::new(q[0].clone()), tools: vec![q[1].clone()], piece: None }
        };
        old.add("Box", ObjectKind::Solid { recipe: solid(BoolOp::Subtract, "box 0,0 10,4 3", "box 4.5,-1 5.5,5 5") });
        let id = old.last_id().unwrap();
        let Outcome::Changed { created, deleted } = run(&mut old, &format!("split {id}")).unwrap() else { panic!() };
        assert_eq!((created.len(), deleted), (2, vec![id]));
        assert!(run(&mut old, "split 1").is_err());
        // A cut that doesn't go through stays one object.
        run(&mut d, "box 0,10 10,14 3").unwrap();
        let b = d.last_id().unwrap();
        run(&mut d, "box 4.5,12 5.5,15 5").unwrap();
        let c = d.last_id().unwrap();
        let Outcome::Changed { created, .. } = run(&mut d, &format!("subtract {b} {c}")).unwrap() else { panic!() };
        assert_eq!(created.len(), 1);
    }

    #[test]
    fn fillet_and_chamfer_solid_edges() {
        use crate::kernel::tessellate_recipe;
        let solid = |d: &Document, id| match &d.get(id).unwrap().kind {
            ObjectKind::Solid { recipe } => recipe.clone(),
            _ => panic!(),
        };
        let mut d = Document::new();
        run(&mut d, "box 0,0 10,10 10").unwrap();
        // The top front edge (y = 0, z = 10), picked roughly.
        assert!(matches!(run(&mut d, "fillet 1 2 5,0.3,9.8").unwrap(), Outcome::Modified(_)));
        let t = tessellate_recipe(&solid(&d, 1)).unwrap();
        // Still a 10 mm box overall, now with a rounded edge (more triangles than 12).
        assert!((t.max[2] - 10.0).abs() < 1e-3 && t.indices.len() / 3 > 12);
        // Chamfer another edge of the filleted solid, then move: edges follow.
        run(&mut d, "chamfer 1 1 10,5,10").unwrap();
        run(&mut d, "move 1 0,0,5").unwrap();
        let t = tessellate_recipe(&solid(&d, 1)).unwrap();
        assert!((t.max[2] - 15.0).abs() < 1e-3, "{:?}", t.max);
        // Too big fails and leaves the solid alone; no edge near the point fails.
        let before = solid(&d, 1);
        assert!(run(&mut d, "fillet 1 20 0,5,15").unwrap_err().to_string().contains("doesn't fit"));
        assert!(run(&mut d, "fillet 1 1 5,5,30").is_err());
        assert_eq!(solid(&d, 1), before);
        // Curves still use the corner form.
        run(&mut d, "rect 20,0 30,10").unwrap();
        let r = d.last_id().unwrap();
        assert!(run(&mut d, &format!("fillet {r} 2 30,10")).is_ok());
    }

    #[test]
    fn transitions_on_inside_edges() {
        // The one solid (the boss's curve stays around too).
        let volume = |d: &Document| {
            let recipe = d.objects.iter().find_map(|o| match &o.kind {
                ObjectKind::Solid { recipe } => Some(recipe),
                _ => None,
            });
            crate::kernel::inspect(recipe.unwrap()).unwrap()["volume"].as_f64().unwrap()
        };
        let solid_id = |d: &Document| d.objects.iter().find(|o| matches!(o.kind, ObjectKind::Solid { .. })).unwrap().id;
        // A 6x6 boss on a box: the edge where they meet is an inside corner.
        let mut d = Document::new();
        run_batch(&mut d, &["box 0,0 20,20 4".into(), "rect 7,7,4 13,13,4".into(), "boss $2 6".into()]).unwrap();
        let id = solid_id(&d);
        let v0 = volume(&d);
        // A fillet there adds r²(1 - π/4) per length; a chamfer d²/2; a ramp d1·d2/2.
        let mut f = d.clone();
        run(&mut f, &format!("fillet {id} 1.5 10,7,4")).unwrap();
        assert!((volume(&f) - v0 - 1.5 * 1.5 * (1.0 - std::f64::consts::FRAC_PI_4) * 6.0).abs() < 0.01, "{}", volume(&f) - v0);
        let mut c = d.clone();
        run(&mut c, &format!("chamfer {id} 1.5 10,7,4")).unwrap();
        assert!((volume(&c) - v0 - 1.125 * 6.0).abs() < 0.01);
        // Ramp: 3 out along the flat base, 1 up the boss wall (both faces are
        // flat here, so the larger, the base, comes first).
        let mut r = d.clone();
        run(&mut r, &format!("chamfer {id} 3,1 10,7,4")).unwrap();
        assert!((volume(&r) - v0 - 1.5 * 6.0).abs() < 0.01, "{}", volume(&r) - v0);
        let ObjectKind::Solid { recipe } = &r.get(solid_id(&r)).unwrap().kind else { panic!() };
        let t = crate::kernel::tessellate_recipe(recipe).unwrap();
        assert!(t.max[2] > 9.99, "the boss is still there");
        // Swapped: 1 along the base, 3 up the wall.
        let mut s = d.clone();
        run(&mut s, &format!("chamfer {id} 1,3 10,7,4")).unwrap();
        assert!((volume(&s) - v0 - 1.5 * 6.0).abs() < 0.01);
        assert_ne!(volume(&s), 0.0);
        // Round boss on a face: the circular joint takes a fillet and a ramp.
        let mut d = Document::new();
        run_batch(&mut d, &["box -10,-10 10,10 4".into(), "circle 0,0,4 3".into(), "boss $2 6".into()]).unwrap();
        let id = solid_id(&d);
        let v0 = volume(&d);
        let mut f = d.clone();
        run(&mut f, &format!("fillet {id} 1 3,0,4")).unwrap();
        assert!(volume(&f) > v0);
        let mut r = d.clone();
        run(&mut r, &format!("chamfer {id} 2,1 3,0,4")).unwrap();
        // A cone ring: area 1 (= 2·1/2) swept around radius ~3.67.
        let ring = 2.0 * std::f64::consts::PI * (3.0 + 2.0 / 3.0) * 1.0;
        assert!((volume(&r) - v0 - ring).abs() < 0.05, "{} vs {ring}", volume(&r) - v0);
        // Outside edges still trim, and curves refuse uneven chamfers.
        run(&mut d, "rect 30,0 40,10").unwrap();
        let rc = d.last_id().unwrap();
        assert!(run(&mut d, &format!("chamfer {rc} 2,1 40,10")).unwrap_err().to_string().contains("solid edges"));
    }

    #[test]
    fn step_import_round_trip() {
        // A named box with a hole, out to STEP and back in.
        let dir = std::env::temp_dir().join(format!("kerf-import-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("plate with hole.step");
        let mut src = Document::new();
        run(&mut src, "box 0,0 20,10 4").unwrap();
        run(&mut src, "cylinder 10,5 2 6").unwrap();
        run(&mut src, "move 2 0,0,-1").unwrap();
        run(&mut src, "subtract 1 / 2").unwrap();
        let id = src.last_id().unwrap();
        run(&mut src, &format!("name {id} Plate")).unwrap();
        crate::kernel::export(&src, &file).unwrap();
        let v_src = crate::kernel::build(match &src.get(id).unwrap().kind {
            ObjectKind::Solid { recipe } => recipe,
            _ => unreachable!(),
        })
        .unwrap()
        .volume();

        let mut d = Document::new();
        let out = run(&mut d, &format!("import \"{}\"", file.display())).unwrap();
        let Outcome::Changed { created, .. } = out else { panic!("{out:?}") };
        assert_eq!(created.len(), 1);
        let obj = d.get(created[0]).unwrap();
        assert_eq!(obj.name, "Plate", "the part's name comes through");
        let shape = |d: &Document, id| match &d.get(id).unwrap().kind {
            ObjectKind::Solid { recipe } => crate::kernel::build(recipe).unwrap(),
            _ => unreachable!(),
        };
        let v = shape(&d, created[0]).volume();
        assert!((v - v_src).abs() < 1e-6 && (v - (800.0 - std::f64::consts::PI * 4.0 * 4.0)).abs() < 1e-3, "{v}");

        // Moves, rotations and mirrors stay exact (the hole stays a cylinder).
        let pid = created[0];
        run(&mut d, &format!("rotate {pid} 0,0 90")).unwrap();
        run(&mut d, &format!("move {pid} 5,5,5")).unwrap();
        let s = shape(&d, pid);
        assert!((s.volume() - v).abs() < 1e-6);
        let ObjectKind::Solid { recipe } = &d.get(pid).unwrap().kind else { unreachable!() };
        let info = crate::kernel::inspect(recipe).unwrap();
        let kinds: Vec<String> = info["faces"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap().to_string()).collect();
        assert!(kinds.iter().any(|k| k == "cylinder") && kinds.iter().all(|k| k == "plane" || k == "cylinder"), "{kinds:?}");

        // Booleans work on it, and it survives a save and load.
        run(&mut d, "box -100,-100 100,100 3").unwrap();
        let cutter = d.last_id().unwrap();
        run(&mut d, &format!("move {cutter} 0,0,6")).unwrap();
        run(&mut d, &format!("subtract {pid} / {cutter}")).unwrap();
        let cut = d.last_id().unwrap();
        assert!(shape(&d, cut).volume() < v);
        let json = serde_json::to_string(&d).unwrap();
        let back: Document = serde_json::from_str(&json).unwrap();
        assert!((shape(&back, cut).volume() - shape(&d, cut).volume()).abs() < 1e-9);

        // Unnamed parts take the file's name; a missing file is an error.
        assert!(run(&mut d, "import /no/such/file.step").unwrap_err().to_string().contains("no file"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn text_command() {
        if crate::text::default_font().is_none() {
            return;
        }
        let mut d = Document::new();
        run_batch(&mut d, &[r#"text "Ho" height 4 at 10,20"#.to_string()]).unwrap();
        assert!(d.objects.len() >= 3, "H plus the o's outer and inner contours");
        let pts: Vec<DVec3> = d.objects.iter().flat_map(|o| match &o.kind { ObjectKind::Curve { curve } => curve.sample(0.05), _ => vec![] }).collect();
        let miny = pts.iter().map(|p| p.y).fold(f64::MAX, f64::min);
        let maxy = pts.iter().map(|p| p.y).fold(f64::MIN, f64::max);
        // The H sits on the baseline and is the cap height; the o's round
        // bottom dips a hair below it, as round letters do in any font.
        assert!((maxy - 24.0).abs() < 0.05 && miny < 20.0 && miny > 19.8, "baseline at y 20, cap height 4: {miny}..{maxy}");
        assert!(pts.iter().all(|p| p.z.abs() < 1e-9));
        // On the Front plane it stands up: x along, z up, y constant.
        let mut f = Document::new();
        run_batch(&mut f, &[r#"text "H" height 2 at 0,5,0 plane front"#.to_string()]).unwrap();
        let pts: Vec<DVec3> = f.objects.iter().flat_map(|o| match &o.kind { ObjectKind::Curve { curve } => curve.sample(0.05), _ => vec![] }).collect();
        assert!(pts.iter().all(|p| (p.y - 5.0).abs() < 1e-9));
        assert!((pts.iter().map(|p| p.z).fold(f64::MIN, f64::max) - 2.0).abs() < 0.05);
        // The letters extrude, holes and all.
        let mut e = Document::new();
        run_batch(&mut e, &[r#"text "o" height 5"#.to_string()]).unwrap();
        let ids: Vec<String> = e.objects.iter().map(|o| o.id.to_string()).collect();
        run_batch(&mut e, &[format!("extrude {} 1", ids.join(" "))]).unwrap();
        assert_eq!(e.objects.iter().filter(|o| matches!(o.kind, ObjectKind::Solid { .. })).count(), 1, "one ring, not a disc plus a disc");
        assert!(run_batch(&mut e, &[r#"text "x" font "No Such Font""#.to_string()]).is_err());
        assert!(run_batch(&mut e, &[r#"text "unclosed"#.to_string()]).is_err());
    }

    #[test]
    fn layers() {
        let run = |d: &mut Document, cmds: &[&str]| run_batch(d, &cmds.iter().map(|c| c.to_string()).collect::<Vec<_>>());
        let mut d = Document::new();
        assert_eq!(d.layers.len(), 1);
        assert_eq!(d.layers[0].name, "Default");
        // New objects land on the current layer; a new layer becomes current.
        run(&mut d, &["circle 0,0 5"]).unwrap();
        let on_default = d.objects[0].id;
        run(&mut d, &["layer new Sketch", "rect 0,0 10,5"]).unwrap();
        let sketch = d.layers[1].id;
        let rect = d.last_id().unwrap();
        assert_eq!(d.current_layer, sketch);
        assert_eq!(d.get(rect).unwrap().layer, sketch);
        assert_eq!(d.get(on_default).unwrap().layer, 1);
        assert_ne!(d.layers[1].color, d.layers[0].color, "a new layer picks the next palette color");
        // By name or id, case-insensitive; rename, recolor, hide, lock.
        run(&mut d, &["layer rename sketch Outline", "layer color 2 #2F6FD6", "layer hide outline", "layer lock 2"]).unwrap();
        let l = d.layer(sketch).unwrap();
        assert_eq!((l.name.as_str(), l.color, l.visible, l.locked), ("Outline", [0x2F, 0x6F, 0xD6], false, true));
        assert!(!d.is_visible(d.get(rect).unwrap()) && !d.is_pickable(d.get(rect).unwrap()));
        assert!(run(&mut d, &["layer new outline"]).is_err(), "names are unique");
        // Making a hidden layer current shows it again.
        run(&mut d, &["layer current Outline"]).unwrap();
        assert!(d.layer(sketch).unwrap().visible);
        // Results stay with what they replaced; copies with their originals.
        run(&mut d, &["layer current Default", "extrude 2 3", "box 2,1 4,3 5", "subtract $1 / $2"]).unwrap();
        let cut = d.last_id().unwrap();
        assert_eq!(d.get(cut).unwrap().layer, 1, "the extrude went on the current layer, and the subtract stayed there");
        run(&mut d, &[&format!("layer move {cut} / Outline"), &format!("copy {cut} 20,0")]).unwrap();
        assert_eq!(d.get(d.last_id().unwrap()).unwrap().layer, sketch, "a copy sits with its original");
        // Deleting a layer moves its objects to the one above; the last one stays.
        run(&mut d, &["layer delete Outline"]).unwrap();
        assert_eq!(d.layers.len(), 1);
        assert!(d.objects.iter().all(|o| o.layer == 1));
        assert!(run(&mut d, &["layer delete Default"]).is_err());
        // A file from before layers opens on one Default layer.
        let mut old: Document = serde_json::from_str(r#"{"version":1,"next_id":2,"objects":[{"id":1,"name":"Circle 1","kind":{"kind":"curve","curve":{"type":"circle","center":[0,0,0],"normal":[0,0,1],"radius":3}}}]}"#).unwrap();
        old.ensure_layers();
        assert_eq!(old.layers.len(), 1);
        assert_eq!(old.objects[0].layer, old.layers[0].id);
    }

    #[test]
    fn sweeps_and_lofts() {
        use std::f64::consts::PI;
        let one = |cmds: &[&str]| {
            let mut d = Document::new();
            run_batch(&mut d, &cmds.iter().map(|c| c.to_string()).collect::<Vec<_>>()).map(|_| d)
        };
        let shape = |d: &Document| match &d.objects.last().unwrap().kind {
            ObjectKind::Solid { recipe } => crate::kernel::build(recipe).unwrap(),
            _ => panic!("not a solid"),
        };
        let bbox = |d: &Document| match &d.objects.last().unwrap().kind {
            ObjectKind::Solid { recipe } => crate::kernel::tessellate_recipe(recipe).unwrap(),
            _ => panic!("not a solid"),
        };
        // One section: a 2 x 2 square along a half circle of radius 20.
        let d = one(&["arc 20,0 0,20 -20,0", "rect -1,-1 1,1", "sweep $1 $2"]).unwrap();
        assert!((shape(&d).volume() - 4.0 * PI * 20.0).abs() < 0.05);
        assert_eq!(d.objects.len(), 3, "the path and section stay");
        // A closed path makes a ring.
        let d = one(&["circle 0,0 20", "rect -1,-1 1,1", "sweep $1 $2"]).unwrap();
        assert!((shape(&d).volume() - 4.0 * 2.0 * PI * 20.0).abs() < 0.1);
        // Round into a D and back: different edge counts match up, and the D
        // span between two D sections is exact (no bulge past 2.3 tall).
        let d = one(&[
            "line 0,0,1.15 30,0,1.15",
            "circle 0,0 1.15",
            "polyline -1.25,-1.15 0,-1.15 0,1.15 -1.25,1.15 close",
            "sweep $1 $2 $3 $3 $2 at 0,0.3,0.7,1",
        ])
        .unwrap();
        let t = bbox(&d);
        assert!(t.max[2] <= 2.3 + 1e-3 && t.min[2] >= -1e-3, "z {:?}..{:?}", t.min, t.max);
        assert!(t.max[1] <= 1.25 + 1e-3, "the D's flat side stays put: {:?}", t.max);
        // `smooth` fits one surface through all the sections instead.
        assert!(one(&["line 0,0 30,0", "circle 0,0 1", "circle 0,0 2", "sweep $1 $2 $3 $2 smooth"]).is_ok());
        // Mistakes say so.
        assert!(one(&["line 0,0 30,0", "line 0,0 1,1", "sweep $1 $2"]).is_err(), "open section");
        assert!(one(&["line 0,0 30,0", "circle 0,0 1", "circle 0,0 2", "sweep $1 $2 $3 at 0.2,1"]).is_err(), "open path ends");
        assert!(one(&["line 0,0 30,0", "circle 0,0 1", "sweep $1 $2 at 0,1"]).is_err(), "one place per section");
        // A loft from a 10 x 10 square up to a circle 10 above.
        let d = one(&["rect -5,-5 5,5", "circle 0,0,10 3", "loft $1 $2"]).unwrap();
        let v = shape(&d).volume();
        assert!(v > PI * 9.0 * 10.0 && v < 1000.0, "loft volume {v}");
        assert!(one(&["rect -5,-5 5,5", "loft $1"]).is_err());
    }

    #[test]
    fn filleted_solids_survive_turns_and_moves() {
        // A ring with a filleted inner edge, turned and moved: the fillet's
        // edge is found again on the moved ring (it used to be lost to the
        // rough edge polylines shifting).
        let mut d = Document::new();
        let cmds = [
            "polyline 0,-20,2 0,-18,2 0,-18,0 0,-20,0 close",
            "revolve $1 0,0,0 0,0,1",
            "fillet $2 0.4 0,-18,2",
            "rotate $2 0,20,1 -30 x",
            "move $2 3.3,1.7,0.2",
            "rotate $2 5,5 17",
        ];
        run_batch(&mut d, &cmds.iter().map(|c| c.to_string()).collect::<Vec<_>>()).unwrap();
        let ObjectKind::Solid { recipe } = &d.objects.last().unwrap().kind else { panic!() };
        crate::kernel::build(recipe).unwrap();
    }

    #[test]
    fn pipes() {
        use std::f64::consts::PI;
        let vol = |d: &Document| match &d.objects.last().unwrap().kind {
            ObjectKind::Solid { recipe } => crate::kernel::build(recipe).unwrap().volume(),
            _ => panic!("not a solid"),
        };
        let one = |cmds: &[&str]| {
            let mut d = Document::new();
            run_batch(&mut d, &cmds.iter().map(|c| c.to_string()).collect::<Vec<_>>()).map(|_| d)
        };
        // Straight, radius 1: a cylinder; tapering 1 -> 2: a frustum.
        let d = one(&["polyline 0,0 10,0", "pipe $1 1"]).unwrap();
        assert!((vol(&d) - PI * 10.0).abs() < 1e-3, "{}", vol(&d));
        assert_eq!(d.objects.len(), 2, "the curve stays beside the pipe");
        let d = one(&["polyline 0,0 10,0", "pipe $1 1 2"]).unwrap();
        assert!((vol(&d) - PI * 10.0 / 3.0 * (1.0 + 2.0 + 4.0)).abs() < 1e-3, "{}", vol(&d));
        // Round caps add a half ball at each end.
        let d = one(&["polyline 0,0 10,0", "pipe $1 1 round"]).unwrap();
        assert!((vol(&d) - (PI * 10.0 + 4.0 / 3.0 * PI)).abs() < 1e-2, "{}", vol(&d));
        // Sharp corners get round elbows: an L of two 10 mm legs, a bit more
        // than the two straight cylinders minus the overlap.
        let d = one(&["polyline 0,0 10,0 10,10", "pipe $1 1"]).unwrap();
        let v = vol(&d);
        assert!(v > PI * 18.0 && v < PI * 21.0, "{v}");
        // A closed rectangle: a ring with four elbows.
        let d = one(&["rect 0,0 20,10", "pipe $1 1"]).unwrap();
        let v = vol(&d);
        assert!(v > PI * 50.0 && v < PI * 62.0, "{v}");
        // A circle: a torus, 2π²Rr².
        let d = one(&["circle 0,0 10", "pipe $1 1"]).unwrap();
        assert!((vol(&d) - 2.0 * PI * PI * 10.0).abs() < 0.05, "{}", vol(&d));
        // Tapering with round ends, both ways, along an arc and a pen curve:
        // the tube is kept (not just the end domes).
        for c in ["arc 0,0 5,4 10,0", "bezier 0,0 8,12 16,-6 24,4"] {
            let flat = vol(&one(&[c, "pipe $1 1 2"]).unwrap());
            for p in ["pipe $1 1 2 round", "pipe $1 2 1 round"] {
                let v = vol(&one(&[c, p]).unwrap());
                assert!(v > flat && v < flat + 4.0 / 3.0 * PI * 9.0, "{c} {p}: {v} vs {flat}");
            }
        }
        // A straight taper's domes: the ends add between the two half balls.
        let v = vol(&one(&["polyline 0,0 10,0", "pipe $1 1 2 round"]).unwrap()) - PI * 70.0 / 3.0;
        assert!(v > 2.0 / 3.0 * PI * 1.0 && v < 2.0 / 3.0 * PI * 9.0 * 1.2, "{v}");
        // Tapering around a sharp corner works too.
        assert!(one(&["polyline 0,0 10,0 10,10", "pipe $1 1 2"]).is_ok());
        assert!(one(&["polyline 0,0 10,0 10,10", "pipe $1 2 1 round"]).is_ok());
        // Justin's crash: a zig-zag polyline at a constant radius. Drawing it
        // (which hides smooth seams by projecting points onto faces) threw
        // an OCC exception that aborted the app.
        let d = one(&["polyline -14,-8 -8,-15 0,-10 17,-14 28,-9", "pipe $1 1"]).unwrap();
        let ObjectKind::Solid { recipe } = &d.objects[1].kind else { panic!() };
        assert!(crate::kernel::tessellate_recipe(recipe).is_ok());
        // Refusals: closed curves take one radius; too big for the bend.
        let err = one(&["circle 0,0 10", "pipe $1 1 2"]).unwrap_err();
        assert!(format!("{err:#}").contains("one radius"), "{err:#}");
        let err = one(&["circle 0,0 2", "pipe $1 3"]).unwrap_err();
        assert!(format!("{err:#}").contains("tightest bend"), "{err:#}");
    }

    #[test]
    fn polar_arrays() {
        use std::f64::consts::PI;
        let solid = |d: &Document, id: ObjectId| match &d.get(id).unwrap().kind {
            ObjectKind::Solid { recipe } => recipe.clone(),
            _ => panic!("not a solid"),
        };
        let vol = |r: &SolidRecipe| crate::kernel::build(r).unwrap().volume();
        // A groove cutter: a vertical round-ended pipe on a 20 mm circle.
        let mut d = Document::new();
        run_batch(&mut d, &["polyline 20,0,2 20,0,18".into(), "pipe $1 1 round".into()]).unwrap();
        let groove = d.last_id().unwrap();
        let one = vol(&solid(&d, groove));
        // 60 around the Z axis: still one object, 60 separate pieces.
        assert!(matches!(run(&mut d, &format!("array {groove} 0,0 60")).unwrap(), Outcome::Modified(_)));
        assert_eq!(d.objects.len(), 2, "curve + one array object");
        let r = solid(&d, groove);
        assert_eq!(crate::kernel::build(&r).unwrap().solids().len(), 60);
        assert!((vol(&r) - 60.0 * one).abs() < 1e-3 * one);
        // Evenly spaced: copy k sits at 6k degrees.
        let copies = r.array_copies();
        let at = |c: &SolidRecipe| match c {
            SolidRecipe::Pipe { path, .. } => path.sample(0.5)[0],
            _ => panic!(),
        };
        let p1 = at(&copies[1]);
        assert!((p1.y.atan2(p1.x).to_degrees() - 6.0).abs() < 1e-9);
        // Subtract the whole array from a tube wall in one go.
        run_batch(&mut d, &["cylinder 0,0 21 20".into(), "cylinder 0,0 19 20".into(), format!("subtract $1 $2")]).unwrap();
        let wall = d.last_id().unwrap();
        let before = vol(&solid(&d, wall));
        run(&mut d, &format!("subtract {wall} {groove}")).unwrap();
        let wall = d.last_id().unwrap();
        let after = vol(&solid(&d, wall));
        assert!(after < before - 10.0 && after > before - 60.0 * one, "{before} -> {after}");
        assert!(d.get(groove).is_none(), "the array was used up by the subtract");
        // Explode: an array splits into its copies.
        let mut e = Document::new();
        run(&mut e, "sphere 10,0 1").unwrap();
        run(&mut e, "array 1 0,0 8").unwrap();
        let out = run(&mut e, "explode 1").unwrap();
        assert!(matches!(out, Outcome::Changed { ref created, .. } if created.len() == 8));
        assert_eq!(e.objects.len(), 8);
        // A partial angle puts the first and last copies at its ends.
        let mut f = Document::new();
        run(&mut f, "sphere 10,0 1").unwrap();
        run(&mut f, "array 1 0,0 4 90").unwrap();
        let ends: Vec<DVec3> = solid(&f, 1).array_copies().iter().map(|c| match c { SolidRecipe::Sphere { center, .. } => *center, _ => panic!() }).collect();
        assert!(ends[3].distance(DVec3::new(0.0, 10.0, 0.0)) < 1e-9 && ends[1].distance(DVec3::new(10.0 * (PI / 6.0).cos(), 10.0 * (PI / 6.0).sin(), 0.0)) < 1e-9);
        // Moving or mirroring an array moves all of it (it stays an array).
        run(&mut f, "move 1 0,0,5").unwrap();
        assert!(matches!(solid(&f, 1), SolidRecipe::Array { center, .. } if center.z == 5.0));
        // Curves get separate copies; the original stays.
        let mut g = Document::new();
        run(&mut g, "circle 10,0 1").unwrap();
        run(&mut g, "array 1 0,0 6").unwrap();
        assert_eq!(g.objects.len(), 6);
        // Refusals.
        assert!(run(&mut g, "array 1 0,0 1").is_err());
        assert!(run(&mut g, "array 1 0,0 6 0").is_err());
    }

    #[test]
    fn scale_command() {
        use crate::kernel::tessellate_recipe;
        let bbox = |d: &Document, id: ObjectId| match &d.get(id).unwrap().kind {
            ObjectKind::Solid { recipe } => {
                let t = tessellate_recipe(recipe).unwrap();
                (t.min, t.max)
            }
            _ => panic!(),
        };
        let mut d = Document::new();
        run(&mut d, "circle 10,0 2").unwrap();
        run(&mut d, "sphere 0,0,5 5").unwrap();
        run(&mut d, "box 20,0 30,10 4").unwrap();
        run(&mut d, "fillet 3 1 25,0,4").unwrap();
        assert!(matches!(run(&mut d, "scale 1 2 3 0,0 2").unwrap(), Outcome::Modified(_)));
        // The circle moves out from the base and its radius doubles.
        let Curve::Circle { center, radius, normal } = curve_of(&d, 1).unwrap().clone() else { panic!() };
        assert!(center.distance(DVec3::new(20.0, 0.0, 0.0)) < 1e-9 && (radius - 4.0).abs() < 1e-9 && (normal.length() - 1.0).abs() < 1e-9);
        // Sphere: radius 10 around (0,0,10).
        let (min, max) = bbox(&d, 2);
        assert!((max[2] - 20.0).abs() < 0.05 && (min[2] - 0.0).abs() < 0.05, "{min:?} {max:?}");
        // Filleted box: 40..60 by 0..20 by 0..8, the fillet scaled with it.
        let (min, max) = bbox(&d, 3);
        assert!((min[0] - 40.0).abs() < 1e-3 && (max[0] - 60.0).abs() < 1e-3 && (max[2] - 8.0).abs() < 1e-3, "{min:?} {max:?}");
        let ObjectKind::Solid { recipe: SolidRecipe::Fillet { radius, .. } } = &d.get(3).unwrap().kind else { panic!() };
        assert!((radius - 2.0).abs() < 1e-9);
        assert!(run(&mut d, "scale 1 0,0 0").is_err());
    }

    #[test]
    fn polygon_ellipse_and_ellipsoid() {
        use crate::geom::PolySize;
        let mut d = Document::new();
        // Hex across flats 10: opposite sides 10 apart, flat at the bottom.
        run(&mut d, "polygon 0,0 6 10 flats").unwrap();
        let Curve::Polyline { points, closed: true } = curve_of(&d, 1).unwrap().clone() else { panic!() };
        assert_eq!(points.len(), 6);
        let (lo, hi) = points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.y), hi.max(p.y)));
        assert!((hi - lo - 10.0).abs() < 1e-9, "{lo} {hi}");
        assert!((PolySize::Side.from_circumradius(6, 5.0) - 5.0).abs() < 1e-12, "a hexagon's side equals its radius");
        // Ellipse: radii 10 and 4, the curve passes through (±10,0) and (0,±4).
        run(&mut d, "ellipse 0,0 10 4").unwrap();
        let e = curve_of(&d, 2).unwrap().clone();
        let pts = e.sample(0.001);
        let worst = pts.iter().map(|p| ((p.x / 10.0).powi(2) + (p.y / 4.0).powi(2) - 1.0).abs()).fold(0.0, f64::max);
        assert!(worst < 1e-5, "off the true ellipse by {worst}");
        assert!(e.is_closed());
        // Extrudes like any closed curve.
        assert!(run(&mut d, "extrude 2 3").is_ok());
        // Ellipsoid with radii 10, 6, 4.
        run(&mut d, "ellipsoid 0,0,5 10 6 4").unwrap();
        let ObjectKind::Solid { recipe } = &d.get(d.last_id().unwrap()).unwrap().kind else { panic!() };
        let t = crate::kernel::tessellate_recipe(recipe).unwrap();
        let ok = (t.max[0] - 10.0).abs() < 0.05 && (t.max[1] - 6.0).abs() < 0.05 && (t.max[2] - 9.0).abs() < 0.05 && (t.min[2] - 1.0).abs() < 0.05;
        assert!(ok, "{:?} {:?}", t.min, t.max);
    }

    #[test]
    fn batch_refers_back_to_what_it_made() {
        let mut d = Document::new();
        run(&mut d, "box 0,0 10,10 4").unwrap();
        // Draw a square on top, join nothing, extrude it down and cut: one batch.
        let lines: Vec<String> = ["rect 3,3,4.5 7,7,4.5", "extrude $1 -1.5", "subtract 1 $last"].iter().map(|s| s.to_string()).collect();
        let out = run_batch(&mut d, &lines).unwrap();
        assert_eq!(out.len(), 3, "{out:?}");
        assert!(out[1].starts_with("extrude 2 -1.5"), "{out:?}");
        assert_eq!(d.objects.len(), 2, "the cut merged into the box; the square it was extruded from stays");
        // Bad references are clear errors.
        let bad = run_batch(&mut d, &["move $3 1,0".to_string()]).unwrap_err().to_string();
        assert!(bad.contains("$3"), "{bad}");
    }

    #[test]
    fn cut_boss_hole_and_recess() {
        let volume = |d: &Document, id: ObjectId| match &d.get(id).unwrap().kind {
            ObjectKind::Solid { recipe } => crate::kernel::inspect(recipe).unwrap()["volume"].as_f64().unwrap(),
            _ => panic!(),
        };
        let mut d = Document::new();
        run(&mut d, "box 0,0 20,12 6").unwrap();
        // Cut a 4x4 pocket 2 deep from a square drawn on the top face.
        let out = run_batch(&mut d, &["rect 2,2,6 6,6,6".into(), "cut $1 -2".into()]).unwrap();
        assert!(out[1].contains("removed"), "{out:?}");
        let id = d.last_id().unwrap();
        assert!((volume(&d, id) - (1440.0 - 32.0)).abs() < 0.01);
        // Boss: a 2x2 block 3 tall on top, joined.
        run_batch(&mut d, &["rect 14,4,6 16,6,6".into(), "boss $1 3".into()]).unwrap();
        let id = d.last_id().unwrap();
        assert!((volume(&d, id) - (1440.0 - 32.0 + 12.0)).abs() < 0.01);
        // Hole ⌀4, 5 deep, from the top face.
        run(&mut d, "hole 10,8,6 4 5").unwrap();
        let id = d.last_id().unwrap();
        let hole = std::f64::consts::PI * 4.0 * 5.0;
        assert!((volume(&d, id) - (1420.0 - hole)).abs() < 0.05, "{}", volume(&d, id));
        // Torx T6 recess and a hex socket; unknown sizes are clear errors.
        assert!(run(&mut d, "recess torx T6 4,10,6 1").is_ok());
        assert!(run(&mut d, "recess hex 2.5 16,10,6 2").is_ok());
        assert!(run(&mut d, "recess torx T99 4,10,6 1").unwrap_err().to_string().contains("T99"));
        // Far from any solid: refused.
        assert!(run(&mut d, "hole 100,100,0 2 2").unwrap_err().to_string().contains("doesn't reach"));
        // One solid; the cut's and boss's curves stay.
        assert_eq!(d.objects.iter().filter(|o| matches!(o.kind, ObjectKind::Solid { .. })).count(), 1);
    }

    #[test]
    fn mirror_command() {
        let mut d = Document::new();
        run(&mut d, "rect 2,0 6,4").unwrap();
        // Copy across x = 0: the original stays, the copy lands on the other side.
        assert!(matches!(run(&mut d, "mirror 1 0,0 0,10").unwrap(), Outcome::Created(_)));
        assert_eq!(d.objects.len(), 2);
        let copy = d.last_id().unwrap();
        let xs: Vec<f64> = curve_of(&d, copy).unwrap().sample(0.5).iter().map(|p| p.x).collect();
        assert!(xs.iter().all(|x| *x <= -2.0 + 1e-9 && *x >= -6.0 - 1e-9), "{xs:?}");
        // `delete` flips the original in place.
        assert!(matches!(run(&mut d, "mirror 1 0,0 10,0 delete").unwrap(), Outcome::Modified(_)));
        assert_eq!(d.objects.len(), 2);
        // Solids mirror too, and a partial revolve keeps its shape.
        run(&mut d, "rect 3,0 5,4").unwrap();
        let r = d.last_id().unwrap();
        run(&mut d, &format!("revolve {r} 0,0 0,10 90")).unwrap();
        let s = d.last_id().unwrap();
        assert!(run(&mut d, &format!("mirror {s} 10,0 10,10")).is_ok());
        let t = crate::kernel::tessellate_recipe(match &d.get(d.last_id().unwrap()).unwrap().kind {
            ObjectKind::Solid { recipe } => recipe,
            _ => panic!(),
        })
        .unwrap();
        // The original spans x 0..5, z -5..0; mirrored across x = 10 it must
        // span x 15..20 on the same z side (the turn direction flips too).
        let ok = (t.min[0] - 15.0).abs() < 0.05 && (t.max[0] - 20.0).abs() < 0.05 && (t.min[2] + 5.0).abs() < 0.05 && t.max[2].abs() < 0.05;
        assert!(ok, "{:?} {:?}", t.min, t.max);
        assert!(run(&mut d, "mirror 1 0,0 0,0").is_err());
    }

    #[test]
    fn revolve_command() {
        let mut d = Document::new();
        run(&mut d, "rect 3,0 5,4").unwrap();
        assert!(matches!(run(&mut d, "revolve 1 0,0 0,10").unwrap(), Outcome::Created(_)));
        // Open half-section with both ends on the axis closes itself.
        run(&mut d, "polyline 0,0 4,0 4,6 0,9").unwrap();
        let id = d.last_id().unwrap();
        assert!(run(&mut d, &format!("revolve {id} 0,0 0,10 180")).is_ok());
        // An open arc off the axis: closed with lines square to the axis.
        run(&mut d, "arc 8,2 10,5 8,8").unwrap();
        let id = d.last_id().unwrap();
        assert!(matches!(run(&mut d, &format!("revolve {id} 0,0 0,10")).unwrap(), Outcome::Created(_)));
        assert!(d.get(id).is_some(), "profile curve kept");
        // Crossing the axis is refused.
        run(&mut d, "rect -2,0 2,3").unwrap();
        let id = d.last_id().unwrap();
        assert!(run(&mut d, &format!("revolve {id} 0,0 0,10")).unwrap_err().to_string().contains("crosses the axis"));
        // Axis out of the curve's plane is refused.
        assert!(run(&mut d, &format!("revolve {id} 10,0,0 10,0,5")).is_err());
    }

    #[test]
    fn open_curve_cannot_extrude() {
        let mut d = Document::new();
        run(&mut d, "line 0,0 1,0").unwrap();
        assert!(run(&mut d, "extrude 1 2").is_err());
    }

    #[test]
    fn bad_input_errors() {
        let d = Document::new();
        assert!(parse("circle 0,0 -1", &d).is_err());
        assert!(parse("arc 0,0 1,0 2,0", &d).is_err());
        assert!(parse("frobnicate", &d).is_err());
    }
}
