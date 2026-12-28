//! Interactive drawing tools, object snaps and picking.

use crate::camera::{Camera, ViewKind};
use crate::icons::Icon;
use crate::prims::Prim;
use crate::scene::TessCache;
use glam::{DVec2, DVec3};
use kerf_core::command::{self, Command, extrude_normal};
use kerf_core::geom::{BezierNode, Curve, arc_frame, bezier_segments, cubic};
use kerf_core::{BoolOp, Document, ObjectId, ObjectKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Polyline,
    Circle,
    Rectangle,
    Curve,
    Trim,
    Extrude,
    Annotate,
    /// A 3D primitive; which one is the toolbar's current default.
    Primitive(Prim),
    /// Rotate the selection around a point.
    Rotate,
    /// Revolve curves around an axis into a solid.
    Revolve,
    /// Mirror the selection across a line.
    Mirror,
    /// Union, subtract or intersect solids; which one is the toolbar's current default.
    Boolean(BoolOp),
    /// Scale the selection from a base point (Rhino-style).
    Scale,
    /// Regular polygon: center, then a corner (↑/↓ sides, Tab size mode).
    Polygon,
    /// Ellipse: center, end of the first axis, then the second radius.
    Ellipse,
    /// Measure distances, angles and edges (Tab switches).
    Measure,
    /// Round a curve's corner (hover a corner, click).
    Fillet,
    /// Cut a curve's corner back.
    Chamfer,
    /// Copies of the selection spun around a center (polar array).
    Array,
    /// Move the selection from a base point (typed distance locks it).
    Move,
    /// A copy of a curve at a distance, on the cursor's side.
    Offset,
    /// A flat shape rolled onto a tube (picked by its circle) as a cutter.
    Wrap,
    /// A line of text as curves: a window to type it and pick the font,
    /// then a click to set it down.
    Text,
}

impl Tool {
    /// Tools that pick existing objects instead of placing new points.
    pub fn picks(self) -> bool {
        matches!(self, Tool::Select | Tool::Extrude | Tool::Trim | Tool::Annotate | Tool::Boolean(_) | Tool::Fillet | Tool::Chamfer)
    }

    pub fn name(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Polyline => "Polyline",
            Tool::Circle => "Circle",
            Tool::Rectangle => "Rectangle",
            Tool::Curve => "Bezier",
            Tool::Trim => "Trim",
            Tool::Extrude => "Extrude",
            Tool::Annotate => "Annotate",
            Tool::Primitive(p) => p.name(),
            Tool::Rotate => "Rotate",
            Tool::Revolve => "Revolve",
            Tool::Mirror => "Mirror",
            Tool::Boolean(op) => op.name(),
            Tool::Fillet => "Fillet",
            Tool::Scale => "Scale",
            Tool::Array => "Polar array",
            Tool::Move => "Move",
            Tool::Offset => "Offset",
            Tool::Wrap => "Wrap",
            Tool::Text => "Text",
            Tool::Polygon => "Polygon",
            Tool::Ellipse => "Ellipse",
            Tool::Measure => "Measure",
            Tool::Chamfer => "Chamfer",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Tool::Select => Icon::Select,
            Tool::Polyline => Icon::Polyline,
            Tool::Circle => Icon::Circle,
            Tool::Rectangle => Icon::Rectangle,
            Tool::Curve => Icon::Curve,
            Tool::Trim => Icon::Trim,
            Tool::Extrude => Icon::Extrude,
            Tool::Annotate => Icon::Pencil,
            Tool::Primitive(p) => p.icon(),
            Tool::Rotate => Icon::Rotate,
            Tool::Revolve => Icon::Revolve,
            Tool::Mirror => Icon::Mirror,
            Tool::Scale => Icon::Scale,
            Tool::Array => Icon::PolarArray,
            Tool::Move => Icon::Move,
            Tool::Offset => Icon::Offset,
            Tool::Wrap => Icon::Wrap,
            Tool::Text => Icon::Text,
            Tool::Polygon => Icon::Polygon,
            Tool::Ellipse => Icon::Ellipse,
            Tool::Measure => Icon::Measure,
            Tool::Boolean(op) => bool_icon(op),
            Tool::Fillet => Icon::Fillet,
            Tool::Chamfer => Icon::Chamfer,
        }
    }
}

/// Extrude in progress: the profile picked and the live distance.
#[derive(Clone, Debug)]
pub struct ExtrudeDraft {
    /// Curves extruded together; nested ones become holes.
    pub ids: Vec<ObjectId>,
    pub profiles: Vec<Curve>,
    pub normal: DVec3,
    pub origin: DVec3,
    pub distance: f64,
}

/// A placed point of a drawing in progress, for undo/redo while drawing.
#[derive(Clone, Debug)]
pub enum DraftItem {
    Point(DVec3),
    Node(BezierNode),
}

/// What a pen press is doing until the button comes up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PenAction {
    /// Placing a new anchor; dragging pulls symmetric handles.
    New,
    /// Pressed on the start anchor: closing the path; dragging shapes it.
    Close,
    /// Pressed on the last anchor: re-pull (or, with a click, remove) its out handle.
    EditLastOut,
}

#[derive(Clone, Debug)]
pub struct PenDrag {
    pub pane: usize,
    pub action: PenAction,
    pub press_px: DVec2,
}

#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub points: Vec<DVec3>,
    /// Anchors of a Bezier being drawn with the pen (Curve tool).
    pub nodes: Vec<BezierNode>,
    pub pen: Option<PenDrag>,
    /// The view whose construction plane this draft lives on.
    pub plane: Option<ViewKind>,
    pub extrude: Option<ExtrudeDraft>,
    /// Primitive tools: the live height (from the cursor or typed), and the
    /// height once a truncated cone has fixed it.
    pub height: f64,
    pub height_locked: Option<f64>,
    /// Rotate tool: the live angle in radians (from the cursor or typed).
    pub angle: f64,
    /// Scale tool: the live factor (from the cursor or typed).
    pub factor: f64,
    /// Polygon: number of sides and what the size means (set by the app).
    pub sides: usize,
    pub poly_size: Option<kerf_core::geom::PolySize>,
    /// Revolve: the curves being revolved and their shapes (for the preview).
    pub targets: Vec<ObjectId>,
    pub profiles: Vec<Curve>,
    /// Mirror: replace the originals instead of keeping them (Tab toggles).
    pub mirror_delete: bool,
    /// Subtract: the solids to cut away (`targets` are cut from), and
    /// whether we're picking those now.
    pub cutters: Vec<ObjectId>,
    pub cutting: bool,
    /// Pipe: the start and end radius once set (typed, clicked, or tabbed
    /// past); unset ones follow the cursor (the active one) or the start (the
    /// end). `pipe_field` is the one being set: 0 start (or a closed curve's
    /// radius), 1 end.
    pub pipe_r: [Option<f64>; 2],
    pub pipe_field: usize,
    /// Rotate: the angle once set (typed or stepped); unset, the cursor drives it.
    pub angle_set: Option<f64>,
    /// Scale: the factor once set (typed or stepped); unset, the cursor drives it.
    pub factor_set: Option<f64>,
    /// Polar array: how many copies (and `angle`: the turn they span).
    pub count: usize,
    /// Box primitive: the base's width and depth once set (typed or stepped).
    pub dims: [Option<f64>; 2],
    /// Move: the live offset from the base point.
    pub move_delta: DVec3,
    /// Move / Offset: the distance once set (typed or stepped); unset, the cursor drives it.
    pub dist_set: Option<f64>,
    /// Offset: the live distance, the point that picks the side, and the result.
    pub offset_dist: f64,
    /// Wrap: the live start angle (radians from the front).
    pub wrap_turn: f64,
    pub offset_toward: DVec3,
    pub offset_live: Option<Curve>,
}

pub fn bool_icon(op: BoolOp) -> Icon {
    match op {
        BoolOp::Union => Icon::Union,
        BoolOp::Subtract => Icon::Subtract,
        BoolOp::Intersect => Icon::Intersect,
    }
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.points.is_empty() && self.nodes.is_empty() && self.extrude.is_none()
    }

    pub fn last_point(&self) -> Option<DVec3> {
        self.nodes.last().map(|n| n.p).or_else(|| self.points.last().copied())
    }

    pub fn first_point(&self) -> Option<DVec3> {
        self.nodes.first().map(|n| n.p).or_else(|| self.points.first().copied())
    }

    /// Undo the last picked point (Delete while drawing).
    pub fn pop(&mut self) -> bool {
        self.pop_item().is_some()
    }

    /// Take back the last placed point or anchor (⌘Z while drawing).
    pub fn pop_item(&mut self) -> Option<DraftItem> {
        self.pen = None;
        if let Some(n) = self.nodes.pop() {
            return Some(DraftItem::Node(n));
        }
        self.points.pop().map(DraftItem::Point)
    }

    /// Put back a point taken with `pop_item` (⇧⌘Z while drawing).
    pub fn push_item(&mut self, item: DraftItem) {
        match item {
            DraftItem::Node(n) => self.nodes.push(n),
            DraftItem::Point(p) => self.points.push(p),
        }
    }

    /// The anchor whose handles are shown: the one being placed or edited.
    pub fn active_node(&self) -> Option<&BezierNode> {
        match self.pen.as_ref().map(|p| p.action) {
            Some(PenAction::Close) => self.nodes.first(),
            _ => self.nodes.last(),
        }
    }
}

pub enum Step {
    Continue,
    Done(Command),
    Invalid(String),
}

pub fn prompt(tool: Tool, d: &Draft) -> &'static str {
    let n = d.points.len();
    match tool {
        Tool::Primitive(p) => p.prompt(d),
        Tool::Revolve if d.targets.is_empty() => "Pick the curve to revolve (or select curves first)",
        Tool::Revolve => match n {
            0 => "Pick the first point of the axis",
            1 => "Pick the second point of the axis (Shift locks 45°)",
            _ => "A full turn is shown. Type an angle for less (degrees, or pi/2); ↑↓ steps 15° (Shift 90°). Click or Enter revolves, Esc cancels",
        },
        Tool::Fillet => "Curves: hover a corner and click (or drag from it to size it). Solids: click edges, then Enter. The radius is in the box: type it, ↑↓ steps 0.1 (Shift 1). Esc cancels",
        Tool::Chamfer => "Curves: hover a corner and click (or drag from it to size it). Solids: click edges, then Enter; Tab to Other side for a ramp. Sizes are in the box: ↑↓ steps 0.1 (Shift 1). Esc cancels",
        Tool::Boolean(BoolOp::Union) => "Pick the solids to union (click again to drop one), then Enter or right-click",
        Tool::Boolean(BoolOp::Intersect) => "Pick the solids to intersect (click again to drop one), then Enter or right-click",
        Tool::Boolean(BoolOp::Subtract) if !d.cutting => "Pick the solid(s) to cut from, then Enter or right-click",
        Tool::Boolean(BoolOp::Subtract) => "Pick the solids to cut away, then Enter or right-click to subtract",
        Tool::Mirror => match (n, d.mirror_delete) {
            (0, false) => "Pick the first point of the mirror line. Tab: delete the original (now keeping it)",
            (0, true) => "Pick the first point of the mirror line. Tab: keep the original (now deleting it)",
            (_, false) => "Pick the second point (Shift: vertical, horizontal or 45°). Tab: delete the original",
            (_, true) => "Pick the second point (Shift: vertical, horizontal or 45°). Tab: keep the original",
        },
        Tool::Measure => "Distance: click two points. Tab switches to angle (three points) and edge (hover, click). Backspace removes the last, Esc clears",
        Tool::Array => match n {
            0 => "Pick the center to spin copies around (the axis points out of this view)",
            _ => "Type into the active field; ↑↓ steps it (count by 1, angle by 15°; Shift: 10 / 90°). Tab or click switches fields. Enter places, Esc cancels",
        },
        Tool::Scale => match n {
            0 => "Pick the base point (what stays put)",
            1 => "Type a factor (1.5 = 150%) and click or Enter, or click a reference point",
            _ => "Move to scale, or type the reference's new length (or Tab to the factor). Click or Enter scales, Esc cancels",
        },
        Tool::Wrap if d.targets.is_empty() => "Pick the flat shapes to wrap: the tube unrolled (across goes around from the left edge at the front; up stays up). A shape around all the others is a frame: its left edge is 0",
        Tool::Wrap if d.cutters.is_empty() => "Pick more shapes in the drawing's plane (again to drop one), or the tube's outline: a circle, or any flat closed curve of lines and arcs",
        Tool::Text => "Move to place the text (it lies on this view's plane), click to set it down, Esc cancels",
        Tool::Wrap => "Depth is from the wall in. The line shows where the left edge lands, the tick where 0 is (the front); Angle or Start % moves it. ↑↓ steps (Shift more). Click or Enter wraps, Esc cancels",
        Tool::Offset if d.targets.is_empty() => "Pick the curve to offset (or select it first)",
        Tool::Offset => "Move to the side and distance you want, or type a distance (the cursor picks the side). ↑↓ steps 0.5 (Shift 5). Click or Enter makes it, Esc cancels",
        Tool::Move => match n {
            0 => "Pick the base point (snaps to points)",
            _ => "Move to place (Shift: straight along an axis or 45°), or type a distance to lock it and aim with the cursor. ↑↓ steps 1 (Shift 10). Click or Enter moves, Esc cancels",
        },
        Tool::Rotate => match n {
            0 => "Pick the center of rotation",
            1 => "Pick a reference point (the starting direction)",
            _ => "Move to rotate (Shift: 15° steps) or type the angle (degrees, or 1.5rad / pi/2); ↑↓ steps 15°. Click or Enter rotates, Esc cancels",
        },
        Tool::Select => "Click to select, Shift adds. Drag a box to select what's fully inside. Drag objects to move, Shift keeps it on one axis. Perspective: swipe two fingers to orbit, Shift to pan",
        Tool::Polyline => match n {
            0 => "Pick start point",
            1 => "Pick next point, or type a length (or x,y) and click",
            _ => "Pick next point or type a length (Shift locks 45°), click the start to close, Enter to finish",
        },
        Tool::Circle => ["Pick center", "Pick radius, or type it"][n.min(1)],
        Tool::Polygon => ["Pick center (↑↓ change the sides)", "Pick a corner (across flats: the middle of a side), or type into the box. Tab switches Size / Sides, ↑↓ steps it. Click or Enter places, Esc cancels"][n.min(1)],
        Tool::Ellipse => ["Pick center", "Pick the end of the first axis, or type its radius", "Pick the second radius, or type it"][n.min(2)],
        Tool::Rectangle => ["Pick first corner", "Pick opposite corner, or type width,height and click"][n.min(1)],
        Tool::Curve => match d.nodes.len() {
            0 => "Click for a corner point, drag for a smooth point",
            1 => "Click or drag the next point",
            _ => "Click or drag the next point. Click the start to close, Enter to finish, ⌥-drag breaks a handle",
        },
        Tool::Trim => "Hover a piece of a curve to preview, click to cut it away",
        Tool::Annotate => "Drag to mark up the view. Shape and color are in the top bar",
        Tool::Extrude => {
            if d.extrude.is_some() {
                "Move to set the distance, or type it (negative goes the other way); ↑↓ steps 1 (Shift 10). Click or Enter extrudes, Esc cancels"
            } else {
                "Pick a closed curve to extrude"
            }
        }
    }
}

pub fn rect(a: DVec3, c: DVec3, plane: ViewKind) -> Option<Curve> {
    let (r, u) = plane.plane_axes();
    let d = c - a;
    let (w, h) = (d.dot(r), d.dot(u));
    if w.abs() < 1e-9 || h.abs() < 1e-9 {
        return None;
    }
    Some(Curve::Polyline { points: vec![a, a + r * w, a + r * w + u * h, a + u * h], closed: true })
}

fn circle(center: DVec3, radius: f64, plane: ViewKind) -> Option<Curve> {
    (radius > 1e-9).then(|| Curve::Circle { center, normal: plane.plane_normal().abs(), radius })
}

/// Move: an offset `dist` long, aimed along `d` (along the view's right
/// axis when `d` has no direction yet).
pub fn move_lock(d: DVec3, dist: f64, plane: ViewKind) -> DVec3 {
    d.try_normalize().unwrap_or(plane.plane_axes().0) * dist
}

/// Move with Shift: keep the offset on the view's plane, straight along an
/// axis or at 45°.
pub fn move_snap45(d: DVec3, plane: ViewKind) -> DVec3 {
    let (r, u) = plane.plane_axes();
    let (a, b) = (d.dot(r), d.dot(u));
    let step = std::f64::consts::FRAC_PI_4;
    let ang = (b.atan2(a) / step).round() * step;
    let dir = r * ang.cos() + u * ang.sin();
    dir * (a * ang.cos() + b * ang.sin())
}

/// Add a clicked point. Returns a command when the tool has what it needs.
pub fn add_point(tool: Tool, d: &mut Draft, p: DVec3, view: ViewKind, close_tol: f64) -> Step {
    if let Tool::Primitive(prim) = tool {
        return prim.click(d, p, view);
    }
    if tool == Tool::Revolve {
        d.plane.get_or_insert(view);
        return match d.points.len() {
            0 => {
                d.points.push(p);
                Step::Continue
            }
            1 if p.distance(d.points[0]) < 1e-9 => Step::Invalid("The axis needs two different points".into()),
            1 => {
                d.points.push(p);
                d.angle = std::f64::consts::TAU;
                Step::Continue
            }
            _ => Step::Done(Command::Revolve { ids: d.targets.clone(), a: d.points[0], b: d.points[1], angle: d.angle }),
        };
    }
    if tool == Tool::Mirror {
        let view = *d.plane.get_or_insert(view);
        return match d.points.len() {
            0 => {
                d.points.push(p);
                Step::Continue
            }
            _ if p.distance(d.points[0]) < 1e-9 => Step::Invalid("The mirror line needs two different points".into()),
            // ids are filled in from the selection by the app.
            _ => Step::Done(Command::Mirror { ids: vec![], a: d.points[0], b: p, normal: view.plane_normal(), keep: !d.mirror_delete }),
        };
    }
    if tool == Tool::Array {
        d.plane.get_or_insert(view);
        if d.points.is_empty() {
            d.points.push(p);
            return Step::Continue;
        }
        return array_step(d);
    }
    if tool == Tool::Scale {
        d.plane.get_or_insert(view);
        return match d.points.len() {
            0 => {
                d.points.push(p);
                d.factor = 1.0;
                Step::Continue
            }
            1 if p.distance(d.points[0]) < 1e-9 => Step::Invalid("Pick a reference point away from the base".into()),
            1 => {
                d.points.push(p);
                Step::Continue
            }
            _ if d.factor <= 1e-9 => Step::Invalid("Move away from the base to set a size".into()),
            // ids are filled in from the selection by the app.
            _ => Step::Done(Command::Scale { ids: vec![], center: d.points[0], factor: d.factor }),
        };
    }
    if tool == Tool::Move {
        d.plane.get_or_insert(view);
        if d.points.is_empty() {
            d.points.push(p);
            d.move_delta = DVec3::ZERO;
            return Step::Continue;
        }
        let delta = p - d.points[0];
        if delta.length() < 1e-9 {
            return Step::Invalid("Move away from the base point first".into());
        }
        // ids are filled in from the selection by the app.
        return Step::Done(Command::Move { ids: vec![], delta });
    }
    if tool == Tool::Rotate {
        let view = *d.plane.get_or_insert(view);
        return match d.points.len() {
            0 => {
                d.points.push(p);
                Step::Continue
            }
            1 if p.distance(d.points[0]) < 1e-9 => Step::Invalid("Pick a point away from the center".into()),
            1 => {
                d.points.push(p);
                Step::Continue
            }
            _ if d.angle.abs() < 1e-12 => Step::Invalid("Move to set an angle first".into()),
            // ids are filled in from the selection by the app.
            _ => Step::Done(Command::Rotate { ids: vec![], center: d.points[0], axis: view.plane_normal(), angle: d.angle }),
        };
    }
    let plane = *d.plane.get_or_insert(view);
    match tool {
        Tool::Polyline => {
            if d.points.len() >= 3 && p.distance(d.points[0]) < close_tol {
                return Step::Done(Command::AddCurve(Curve::Polyline { points: d.points.clone(), closed: true }));
            }
            if d.points.last().is_some_and(|l| l.distance(p) < 1e-9) {
                return Step::Continue;
            }
            d.points.push(p);
        }
        Tool::Polygon => {
            d.points.push(p);
            if d.points.len() == 2 {
                return match polygon(d, d.points[0], p, plane) {
                    Some(c) => Step::Done(Command::AddCurve(c)),
                    None => {
                        d.points.pop();
                        Step::Invalid("The polygon needs a size".into())
                    }
                };
            }
        }
        Tool::Ellipse => {
            if d.points.len() == 1 && p.distance(d.points[0]) < 1e-9 {
                return Step::Invalid("Pick a point away from the center".into());
            }
            d.points.push(p);
            if d.points.len() == 3 {
                return match ellipse_of(d.points[0], d.points[1], p, plane) {
                    Some(c) => Step::Done(Command::AddCurve(c)),
                    None => {
                        d.points.pop();
                        Step::Invalid("The second radius can't be zero".into())
                    }
                };
            }
        }
        Tool::Circle => {
            d.points.push(p);
            if d.points.len() == 2 {
                let c = circle(d.points[0], d.points[0].distance(p), plane);
                return match c {
                    Some(c) => Step::Done(Command::AddCurve(c)),
                    None => {
                        d.points.pop();
                        Step::Invalid("Radius can't be zero".into())
                    }
                };
            }
        }
        Tool::Rectangle => {
            d.points.push(p);
            if d.points.len() == 2 {
                return match rect(d.points[0], p, plane) {
                    Some(c) => Step::Done(Command::AddCurve(c)),
                    None => {
                        d.points.pop();
                        Step::Invalid("Rectangle has zero width or height".into())
                    }
                };
            }
        }
        Tool::Curve => {
            // Typed coordinates add corner anchors.
            d.nodes.push(BezierNode::corner(p));
        }
        Tool::Select | Tool::Extrude | Tool::Trim | Tool::Annotate | Tool::Primitive(_) | Tool::Rotate | Tool::Revolve | Tool::Mirror | Tool::Boolean(_) | Tool::Fillet | Tool::Chamfer | Tool::Scale | Tool::Measure | Tool::Array | Tool::Move | Tool::Offset | Tool::Wrap | Tool::Text => {}
    }
    Step::Continue
}

/// Pen press: start an anchor, close the path, or edit the last anchor.
pub fn pen_press(d: &mut Draft, p: DVec3, view: ViewKind, pane: usize, press_px: DVec2, action: PenAction) {
    d.plane.get_or_insert(view);
    if action == PenAction::New {
        d.nodes.push(BezierNode::corner(p));
    }
    d.pen = Some(PenDrag { pane, action, press_px });
}

/// Pen drag: `h` is the handle point under the cursor, or None while the
/// pointer is still within a few pixels of the press (a plain click).
pub fn pen_drag(d: &mut Draft, h: Option<DVec3>, alt: bool) {
    let Some(pen) = d.pen.clone() else { return };
    let idx = match pen.action {
        PenAction::Close => 0,
        _ => d.nodes.len().saturating_sub(1),
    };
    let Some(n) = d.nodes.get_mut(idx) else { return };
    let mirror = |n: &BezierNode, h: DVec3| n.p * 2.0 - h;
    match (pen.action, h) {
        (PenAction::New, None) => {
            n.h_out = n.p;
            n.h_in = n.p;
        }
        (PenAction::New, Some(h)) => {
            // Drag points the way the path is heading; ⌥ leaves the in handle where it was.
            if !alt {
                n.h_in = mirror(n, h);
            }
            n.h_out = h;
        }
        (PenAction::Close, Some(h)) => {
            n.h_in = mirror(n, h);
            if !alt {
                n.h_out = h;
            }
        }
        (PenAction::Close, None) => {}
        (PenAction::EditLastOut, h) => n.h_out = h.unwrap_or(n.p),
    }
}

pub fn pen_release(d: &mut Draft) -> Step {
    match d.pen.take().map(|p| p.action) {
        Some(PenAction::Close) if d.nodes.len() >= 2 => {
            Step::Done(Command::AddCurve(Curve::Bezier { nodes: d.nodes.clone(), closed: true }))
        }
        _ => Step::Continue,
    }
}

/// Enter / right-click: finish what can be finished.
/// The rotation the draft describes (ids are filled in by the app).
pub fn rotate_step(d: &Draft) -> Step {
    if d.points.len() < 2 {
        return Step::Continue;
    }
    if d.angle.abs() < 1e-12 {
        return Step::Invalid("Move or type to set an angle first".into());
    }
    let axis = d.plane.unwrap_or(ViewKind::Top).plane_normal();
    Step::Done(Command::Rotate { ids: vec![], center: d.points[0], axis, angle: d.angle })
}

/// The polar array the draft describes (ids are filled in by the app).
pub fn array_step(d: &Draft) -> Step {
    let Some(&center) = d.points.first() else { return Step::Continue };
    if d.count < 2 {
        return Step::Invalid("Type how many copies (2 or more)".into());
    }
    let axis = d.plane.unwrap_or(ViewKind::Top).plane_normal().abs();
    Step::Done(Command::Array { ids: vec![], center, axis, count: d.count, angle: d.angle })
}

pub fn finish(tool: Tool, d: &Draft) -> Step {
    match tool {
        Tool::Array if !d.points.is_empty() => array_step(d),
        Tool::Polyline if d.points.len() >= 2 => {
            Step::Done(Command::AddCurve(Curve::Polyline { points: d.points.clone(), closed: false }))
        }
        Tool::Revolve if d.points.len() == 2 => {
            Step::Done(Command::Revolve { ids: d.targets.clone(), a: d.points[0], b: d.points[1], angle: d.angle })
        }
        Tool::Curve if d.nodes.len() >= 2 => {
            Step::Done(Command::AddCurve(Curve::Bezier { nodes: d.nodes.clone(), closed: false }))
        }
        Tool::Extrude => match &d.extrude {
            Some(e) if e.distance.abs() > 1e-9 => Step::Done(Command::Extrude { ids: e.ids.clone(), distance: e.distance, back: 0.0 }),
            Some(_) => Step::Invalid("Distance can't be zero".into()),
            None => Step::Continue,
        },
        _ => Step::Continue,
    }
}

/// Direction for a typed length: toward the cursor, else along the last
/// segment drawn, else the plane's right axis.
pub fn typed_direction(d: &Draft, last: DVec3, cursor: Option<DVec3>, view: ViewKind) -> DVec3 {
    if let Some(c) = cursor.filter(|c| c.distance(last) > 1e-9) {
        return (c - last).normalize();
    }
    let pts: Vec<DVec3> = if d.nodes.is_empty() { d.points.clone() } else { d.nodes.iter().map(|n| n.p).collect() };
    if let [.., a, b] = pts[..] {
        if a.distance(b) > 1e-9 {
            return (b - a).normalize();
        }
    }
    d.plane.unwrap_or(view).plane_axes().0
}

/// The point a typed value places: a length toward the cursor or an `x,y`
/// point (polyline, curve), or `w,h` from the first corner (rectangle,
/// growing toward the cursor's side). Plain numbers for other tools go
/// through `typed_number`.
pub fn typed_point(tool: Tool, d: &Draft, text: &str, cursor: Option<DVec3>, view: ViewKind) -> Result<DVec3, String> {
    let t = text.trim();
    let view = d.plane.unwrap_or(view);
    match tool {
        Tool::Polyline | Tool::Curve if t.contains(',') => command::parse_point(t).map_err(|e| e.to_string()),
        Tool::Polyline | Tool::Curve => {
            let len: f64 = kerf_core::expr::eval(t).map_err(|_| format!("`{t}` isn't a length"))?;
            if len <= 0.0 {
                return Err("Length must be positive".into());
            }
            let last = d.last_point().ok_or("Click the first point, then type a length")?;
            Ok(last + typed_direction(d, last, cursor, view) * len)
        }
        Tool::Circle if d.points.len() == 1 => {
            let r: f64 = kerf_core::expr::eval(t).map_err(|_| format!("`{t}` isn't a radius"))?;
            if r <= 0.0 {
                return Err("Radius must be positive".into());
            }
            let c = d.points[0];
            Ok(c + typed_direction(d, c, cursor, view) * r)
        }
        Tool::Primitive(Prim::Box) if d.points.len() == 1 => typed_point(Tool::Rectangle, d, text, cursor, view),
        Tool::Ellipse if d.points.len() == 1 => typed_point(Tool::Circle, d, text, cursor, view),
        Tool::Primitive(Prim::Ellipsoid) | Tool::Ellipse if d.points.len() == 2 => {
            // Second radius: square to the first axis, on the cursor's side.
            let b: f64 = kerf_core::expr::eval(t).map_err(|_| format!("`{t}` isn't a radius"))?;
            if b <= 0.0 {
                return Err("Radius must be positive".into());
            }
            let (c, n) = (d.points[0], view.plane_normal().abs());
            let u = (d.points[1] - c).normalize_or_zero();
            let v = n.cross(u);
            let side = cursor.map_or(1.0, |q| if (q - c).dot(v) < 0.0 { -1.0 } else { 1.0 });
            Ok(c + v * b * side)
        }
        Tool::Polygon if d.points.len() == 1 => {
            // The cursor point that gives this size in the current mode.
            let s: f64 = kerf_core::expr::eval(t).map_err(|_| format!("`{t}` isn't a size"))?;
            if s <= 0.0 {
                return Err("Size must be positive".into());
            }
            let mode = d.poly_size.unwrap_or(kerf_core::geom::PolySize::Corner);
            let sides = d.sides.max(3);
            let r = mode.circumradius(sides, s);
            let dist = if mode == kerf_core::geom::PolySize::Flats { r * (std::f64::consts::PI / sides as f64).cos() } else { r };
            let c = d.points[0];
            Ok(c + typed_direction(d, c, cursor, view) * dist)
        }
        Tool::Primitive(p) if d.points.len() == 1 && p != Prim::Box => typed_point(Tool::Circle, d, text, cursor, view),
        // Torus tube radius: out past the ring by that much.
        Tool::Primitive(Prim::Torus) if d.points.len() == 2 => {
            let t: f64 = kerf_core::expr::eval(t).map_err(|_| format!("`{t}` isn't a radius"))?;
            if t <= 0.0 {
                return Err("Radius must be positive".into());
            }
            let (c, n) = (d.points[0], view.plane_normal().abs());
            let ring = ((d.points[1] - c) - n * (d.points[1] - c).dot(n)).length();
            Ok(c + typed_direction(d, c, cursor, view) * (ring + t))
        }
        // Truncated cone's top radius.
        Tool::Primitive(Prim::TruncatedCone) if d.points.len() == 2 && d.height_locked.is_some() => {
            let t: f64 = kerf_core::expr::eval(t).map_err(|_| format!("`{t}` isn't a radius"))?;
            if t < 0.0 {
                return Err("Radius can't be negative".into());
            }
            let c = d.points[0];
            Ok(c + typed_direction(d, c, cursor, view) * t)
        }
        Tool::Rectangle if d.points.len() == 1 => {
            let wh: Vec<f64> = t.split(',').filter_map(|v| kerf_core::expr::eval(v).ok()).collect();
            let [w, h] = wh[..] else { return Err("Type width,height (like 40,20)".into()) };
            let a = d.points[0];
            let (r, u) = view.plane_axes();
            let c = cursor.unwrap_or(a + r + u);
            let side = |v: f64| if v < 0.0 { -1.0 } else { 1.0 };
            Ok(a + r * w.abs() * side((c - a).dot(r)) + u * h.abs() * side((c - a).dot(u)))
        }
        _ => Err(format!("`{t}` doesn't fit this step")),
    }
}

/// The polygon with its center at `c` and the cursor at `q`: the cursor
/// sits on a corner (corner and side modes) or the middle of a side
/// (across-flats mode), which also sets the turn.
pub fn polygon(d: &Draft, c: DVec3, q: DVec3, plane: ViewKind) -> Option<Curve> {
    use kerf_core::geom::PolySize;
    let n = plane.plane_normal().abs();
    let dir = (q - c) - n * (q - c).dot(n);
    let dist = dir.length();
    if dist < 1e-9 {
        return None;
    }
    let sides = d.sides.max(3);
    let half = std::f64::consts::PI / sides as f64;
    let (r, first) = match d.poly_size.unwrap_or(PolySize::Corner) {
        PolySize::Flats => (dist / half.cos(), kerf_core::xform::Xform::rotation(DVec3::ZERO, n, half).vector(dir)),
        _ => (dist, dir),
    };
    Some(kerf_core::geom::regular_polygon(c, n, first, sides, r))
}

/// The ellipse with center `c`, first axis ending at `a`, and the second
/// radius from `q`'s distance off that axis.
pub fn ellipse_of(c: DVec3, a: DVec3, q: DVec3, plane: ViewKind) -> Option<Curve> {
    let n = plane.plane_normal().abs();
    let u = (a - c) - n * (a - c).dot(n);
    if u.length() < 1e-9 {
        return None;
    }
    let v = n.cross(u.normalize());
    let b = (q - c).dot(v).abs();
    (b > 1e-9).then(|| kerf_core::geom::ellipse(c, n, u, b))
}

/// A typed number while drawing: radius for circles, distance for extrude.
pub fn typed_number(tool: Tool, d: &mut Draft, v: f64) -> Option<Step> {
    match tool {
        Tool::Circle if d.points.len() == 1 => {
            let plane = d.plane.unwrap_or(ViewKind::Top);
            Some(match circle(d.points[0], v, plane) {
                Some(c) => Step::Done(Command::AddCurve(c)),
                None => Step::Invalid("Radius must be positive".into()),
            })
        }
        Tool::Extrude => {
            let e = d.extrude.as_mut()?;
            e.distance = v;
            Some(finish(tool, d))
        }
        _ => None,
    }
}

/// The closed curves among `ids`, and only those: a curve inside another
/// becomes a hole only when it's selected too (select just the outer circle
/// of two and you get a disc; select both and you get a ring).
pub fn extrude_set(doc: &Document, ids: &[ObjectId]) -> Vec<ObjectId> {
    ids.iter()
        .copied()
        .filter(|id| matches!(doc.get(*id).map(|o| &o.kind), Some(ObjectKind::Curve { curve }) if curve.is_closed()))
        .collect()
}

#[cfg(test)]
mod extrude_set_tests {
    use super::*;

    #[test]
    fn only_selected_curves_are_extruded() {
        let mut doc = Document::new();
        kerf_core::command::run_batch(&mut doc, &["circle 0,0 10".to_string(), "circle 0,0 5".to_string(), "line 0,0 1,1".to_string()]).unwrap();
        let ids: Vec<ObjectId> = doc.objects.iter().map(|o| o.id).collect();
        let (outer, inner, open) = (ids[0], ids[1], ids[2]);
        assert_eq!(extrude_set(&doc, &[outer]), vec![outer], "the inner circle wasn't selected, so it isn't a hole");
        assert_eq!(extrude_set(&doc, &[outer, inner]), vec![outer, inner]);
        assert_eq!(extrude_set(&doc, &[outer, open]), vec![outer], "open curves drop out");
    }

    #[test]
    fn overlapping_lines_are_both_candidates() {
        use crate::camera::{Camera, ViewKind};
        let mut doc = Document::new();
        let cmds = ["line -10,0 10,0", "line -10,0 10,0", "line -10,30 10,30"].map(String::from);
        kerf_core::command::run_batch(&mut doc, &cmds).unwrap();
        let ids: Vec<ObjectId> = doc.objects.iter().map(|o| o.id).collect();
        let cam = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        let mut cache = TessCache::default();
        let at = |p: DVec3| cam.project(p, size).unwrap();
        // On the two lines drawn on top of each other: both, so the app asks.
        let mut both = pick_candidates(&cam, size, at(DVec3::new(2.0, 0.0, 0.0)), &doc, &mut cache);
        both.sort();
        assert_eq!(both, vec![ids[0], ids[1]]);
        // On the lone line: just it, picked straight away.
        assert_eq!(pick_candidates(&cam, size, at(DVec3::new(2.0, 30.0, 0.0)), &doc, &mut cache), vec![ids[2]]);
        assert_eq!(pick(&cam, size, at(DVec3::new(2.0, 30.0, 0.0)), &doc, &mut cache), Some(ids[2]));
        // Empty space: nothing.
        assert!(pick_candidates(&cam, size, at(DVec3::new(2.0, 15.0, 0.0)), &doc, &mut cache).is_empty());
    }

    #[test]
    fn hidden_and_locked_layers_cant_be_picked() {
        use crate::camera::{Camera, ViewKind};
        let mut doc = Document::new();
        let cmds = ["line -10,0 10,0", "layer new Ref", "line -10,0 10,0"].map(String::from);
        kerf_core::command::run_batch(&mut doc, &cmds).unwrap();
        let (a, b) = (doc.objects[0].id, doc.objects[1].id);
        let cam = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        let mut cache = TessCache::default();
        let px = cam.project(DVec3::new(2.0, 0.0, 0.0), size).unwrap();
        let mut both = pick_candidates(&cam, size, px, &doc, &mut cache);
        both.sort();
        assert_eq!(both, vec![a, b]);
        for hide in ["layer lock Ref", "layer unlock Ref", "layer hide Ref"] {
            kerf_core::command::run_batch(&mut doc, &[hide.to_string()]).unwrap();
            let want = if hide.contains("unlock") { vec![a, b] } else { vec![a] };
            let mut got = pick_candidates(&cam, size, px, &doc, &mut cache);
            got.sort();
            assert_eq!(got, want, "after `{hide}`");
        }
    }

    #[test]
    fn a_filter_skips_other_kinds_before_choosing() {
        use crate::camera::{Camera, ViewKind};
        // A box whose top-left edge runs along y = 0, and a line 0.3 above it:
        // the edge is nearer, but with only curves allowed the line is picked.
        let mut doc = Document::new();
        kerf_core::command::run_batch(&mut doc, &["box -10,-10 10,0 2".to_string(), "line -10,0.3,2 10,0.3,2".to_string()]).unwrap();
        let (solid, line) = (doc.objects[0].id, doc.objects[1].id);
        let cam = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        let mut cache = TessCache::default();
        let px = cam.project(DVec3::new(2.0, 0.0, 2.0), size).unwrap();
        let curves = |o: &kerf_core::Object| matches!(o.kind, ObjectKind::Curve { .. });
        let solids = |o: &kerf_core::Object| matches!(o.kind, ObjectKind::Solid { .. });
        assert_eq!(pick_candidates_where(&cam, size, px, &doc, &mut cache, &curves), vec![line]);
        assert_eq!(pick_candidates_where(&cam, size, px, &doc, &mut cache, &solids), vec![solid]);
    }
}

pub fn start_extrude(doc: &Document, ids: &[ObjectId]) -> Result<ExtrudeDraft, String> {
    if ids.is_empty() {
        return Err("Pick a closed curve to extrude".into());
    }
    let mut profiles = Vec::new();
    let mut normal = None;
    for id in ids {
        let obj = doc.get(*id).ok_or("No such object")?;
        let ObjectKind::Curve { curve } = &obj.kind else { return Err("Pick curves, not solids".into()) };
        if !curve.is_closed() {
            return Err(format!("{} is open; extrude needs closed curves", obj.name));
        }
        let n = extrude_normal(curve).ok_or_else(|| format!("{} isn't planar", obj.name))?;
        match normal {
            None => normal = Some(n),
            Some(m) if m.dot(n) < 1.0 - 1e-6 => return Err("Those curves face different ways; extrude them separately".into()),
            _ => {}
        }
        profiles.push(curve.clone());
    }
    let pts: Vec<DVec3> = profiles.iter().flat_map(|c| c.sample(0.05)).collect();
    let origin = pts.iter().copied().sum::<DVec3>() / pts.len() as f64;
    Ok(ExtrudeDraft { ids: ids.to_vec(), profiles, normal: normal.unwrap(), origin, distance: 0.0 })
}

/// Distance along the extrude axis closest to the cursor ray.
pub fn extrude_distance(e: &ExtrudeDraft, ray: (DVec3, DVec3)) -> Option<f64> {
    axis_distance(e.origin, e.normal, ray)
}

/// Parameter along the line `origin + t * normal` closest to a ray.
pub fn axis_distance(origin: DVec3, normal: DVec3, ray: (DVec3, DVec3)) -> Option<f64> {
    let (o, d) = ray;
    let w0 = origin - o;
    let (a, b, c) = (normal.dot(normal), normal.dot(d), d.dot(d));
    let (dd, ee) = (normal.dot(w0), d.dot(w0));
    let den = a * c - b * b;
    if den.abs() < 1e-9 {
        return None; // looking straight down the axis
    }
    Some((b * ee - c * dd) / den)
}

/// Rubber-band preview polylines for the current draft.
/// Signed angle (radians) from `reference` to `target` around `center`,
/// counter-clockwise looking down `axis`.
pub fn rotation_angle(center: DVec3, reference: DVec3, target: DVec3, axis: DVec3) -> f64 {
    let n = axis.normalize();
    let flat = |v: DVec3| v - n * v.dot(n);
    let (a, b) = (flat(reference - center), flat(target - center));
    if a.length() < 1e-12 || b.length() < 1e-12 {
        return 0.0;
    }
    n.dot(a.cross(b)).atan2(a.dot(b))
}

/// Wrap's preview (see `preview`) of `shapes` (a frame among them is a
/// guide: its left edge is 0 and it isn't wrapped); `turn` is the start as
/// a turn (radians; on an outline, that fraction of the way around).
fn wrap_preview(shapes: &[Curve], outline: &Curve, turn: f64) -> Option<Vec<Vec<DVec3>>> {
    use kerf_core::wrap;
    let frame = wrap::find_frame(shapes);
    let reference: Vec<&Curve> = match frame {
        Some(i) => vec![&shapes[i]],
        None => shapes.iter().collect(),
    };
    let wrapped: Vec<&Curve> = shapes.iter().enumerate().filter(|(i, _)| Some(*i) != frame).map(|(_, c)| c).collect();
    // Where each shape lands, where 0 and the start are (point, the way it
    // runs, outward), the tube's axis, its size and the drawing's frame.
    let (rolled, zero, start, axis, size, f): (Vec<Vec<DVec3>>, _, _, _, _, _) = match *outline {
        Curve::Circle { center, normal, radius } => {
            let f0 = wrap::frame_for_circle(center, normal, radius)?;
            let left = wrap::left_edge(&reference, f0.center, f0.side);
            let f = wrap::Frame { start: left, ..f0 }.turned(turn);
            let rolled = wrapped.iter().map(|c| c.sample(0.02).into_iter().map(|p| f.map(p, radius)).collect()).collect();
            let zero = (center + f0.front * radius, f0.side, f0.front);
            let start = (center + f.front * radius, f.side, f.front);
            (rolled, zero, start, f.axis, radius, f)
        }
        _ => {
            let axis = wrap::outline_axis(outline)?;
            let f0 = wrap::frame_for_circle(DVec3::ZERO, axis, 1.0)?;
            let o = wrap::Outline::new(outline, axis, f0.front, f0.side, turn / std::f64::consts::TAU).ok()?;
            let left = wrap::left_edge(&reference, o.centroid, f0.side);
            let f = o.drawing_frame(f0.side, Some(left), &shapes[0]);
            let rolled = wrapped.iter().map(|c| c.sample(0.02).into_iter().map(|p| o.map(f.angle(p), (p - o.centroid).dot(axis), 0.0)).collect()).collect();
            let at = |s: f64| {
                let (p, dir) = o.point(s);
                (p, dir, dir.cross(o.turn))
            };
            (rolled, at(o.zero), at(o.start), axis, o.perimeter() / std::f64::consts::TAU, f)
        }
    };
    // Heights the drawing spans, relative to the outline's plane.
    let hs: Vec<f64> = reference.iter().flat_map(|c| c.sample(0.05)).map(|p| (p - f.center).dot(axis)).collect();
    let (lo, hi) = hs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), h| (a.min(*h), b.max(*h)));
    let plane = |p: DVec3| p - axis * (p - f.center).dot(axis);
    let m = size * 0.12;
    let (sp, sdir, sout) = start;
    let sp = plane(sp) + sout * (m * 0.15);
    let mid = sp + axis * ((lo + hi) / 2.0);
    let mut out = rolled;
    out.push(vec![sp + axis * lo, sp + axis * hi]);
    out.push(vec![mid, mid + sdir * m]);
    out.push(vec![mid + sdir * m - sdir * (m * 0.35) + sout * (m * 0.25), mid + sdir * m, mid + sdir * m - sdir * (m * 0.35) - sout * (m * 0.25)]);
    let (zp, _, zout) = zero;
    let zp = plane(zp) + axis * lo;
    out.push(vec![zp, zp + zout * (m * 0.6)]);
    Some(out)
}

pub fn preview(tool: Tool, d: &Draft, cursor: Option<DVec3>) -> Vec<Vec<DVec3>> {
    if tool == Tool::Offset {
        return d.offset_live.iter().map(|c| c.sample(0.01)).collect();
    }
    // Wrap: the shape's outline rolled onto the tube, a line up the wall
    // where its left edge lands with an arrow the way it runs, and a tick
    // at 0.
    if tool == Tool::Wrap && !d.cutters.is_empty() {
        if let Some((outline, shapes)) = d.profiles.split_last() {
            return wrap_preview(shapes, outline, d.wrap_turn).unwrap_or_default();
        }
    }
    if tool == Tool::Revolve {
        let mut out = Vec::new();
        match d.points.as_slice() {
            [a] => {
                if let Some(q) = cursor {
                    out.push(vec![*a, q]);
                }
            }
            [a, b, ..] => {
                out.push(vec![*a, *b]);
                // The profile at a few stations around the sweep, plus the
                // circles its control points trace.
                let axis = *b - *a;
                // Open curves get their imaginary closing lines to the axis.
                let profiles: Vec<Curve> = d
                    .profiles
                    .iter()
                    .map(|p| if p.is_closed() { p.clone() } else { kerf_core::command::close_on_axis(p, *a, axis).unwrap_or_else(|| p.clone()) })
                    .collect();
                let steps = 4;
                for k in 0..=steps {
                    let x = kerf_core::xform::Xform::rotation(*a, axis, d.angle * k as f64 / steps as f64);
                    for p in &profiles {
                        out.push(p.sample(0.05).into_iter().map(|q| x.point(q)).collect());
                    }
                }
                for p in &profiles {
                    for g in p.grips() {
                        out.push((0..=48).map(|i| kerf_core::xform::Xform::rotation(*a, axis, d.angle * i as f64 / 48.0).point(g)).collect());
                    }
                }
            }
            _ => {}
        }
        return out;
    }
    if tool == Tool::Mirror {
        // The mirror line, run long past both points so it reads as a line.
        return match (d.points.first(), cursor) {
            (Some(&a), Some(b)) if a.distance(b) > 1e-9 => {
                let dir = (b - a).normalize() * (a.distance(b).max(10.0) * 2.0);
                vec![vec![a - dir, b + dir]]
            }
            _ => vec![],
        };
    }
    if tool == Tool::Scale {
        // Base to reference, and base to where it's scaled to.
        let mut out = Vec::new();
        if let Some(&c) = d.points.first() {
            if let Some(&r) = d.points.get(1) {
                out.push(vec![c, r]);
                out.push(vec![c, c + (r - c) * d.factor]);
            } else if let Some(q) = cursor {
                out.push(vec![c, q]);
            }
        }
        return out;
    }
    if tool == Tool::Rotate {
        // Spokes from the center: reference, and where it's swung to.
        let mut out = Vec::new();
        if let Some(&c) = d.points.first() {
            if let Some(&r) = d.points.get(1) {
                out.push(vec![c, r]);
                let x = kerf_core::xform::Xform::rotation(c, d.plane.unwrap_or(ViewKind::Top).plane_normal(), d.angle);
                out.push(vec![c, x.point(r)]);
            } else if let Some(q) = cursor {
                out.push(vec![c, q]);
            }
        }
        return out;
    }
    if let Tool::Primitive(p) = tool {
        return match d.plane {
            Some(view) => crate::prims::preview(p, d, view, cursor),
            None => vec![],
        };
    }
    let mut out = Vec::new();
    let plane = d.plane.unwrap_or(ViewKind::Top);
    if let Some(e) = &d.extrude {
        let off = e.normal * e.distance;
        for profile in &e.profiles {
            out.push(profile.sample(0.02).iter().map(|p| *p + off).collect());
            let rails: Vec<DVec3> = match profile {
                Curve::Circle { center, normal, radius } => {
                    let (u, v) = kerf_core::geom::basis(*normal);
                    vec![*center + u * *radius, *center - u * *radius, *center + v * *radius, *center - v * *radius]
                }
                c => c.grips(),
            };
            for r in rails {
                out.push(vec![r, r + off]);
            }
        }
        return out;
    }
    if tool == Tool::Curve {
        if d.nodes.is_empty() {
            return out;
        }
        let closing = d.pen.as_ref().is_some_and(|p| p.action == PenAction::Close);
        let mut nodes = d.nodes.clone();
        // Rubber band to the cursor only between presses.
        if let (None, Some(c)) = (&d.pen, cursor) {
            nodes.push(BezierNode::corner(c));
        }
        out.push(Curve::Bezier { nodes, closed: closing }.sample(0.01));
        return out;
    }
    let Some(c) = cursor else {
        if d.points.len() > 1 {
            out.push(d.points.clone());
        }
        return out;
    };
    let pts = &d.points;
    match tool {
        Tool::Polyline if !pts.is_empty() => {
            let mut v = pts.clone();
            v.push(c);
            out.push(v);
        }
        Tool::Rectangle if pts.len() == 1 => {
            if let Some(r) = rect(pts[0], c, plane) {
                out.push(r.sample(0.0));
            }
        }
        Tool::Circle if pts.len() == 1 => {
            if let Some(ci) = circle(pts[0], pts[0].distance(c), plane) {
                out.push(ci.sample(0.01));
            }
            out.push(vec![pts[0], c]);
        }
        Tool::Polygon if pts.len() == 1 => {
            if let Some(pg) = polygon(d, pts[0], c, plane) {
                out.push(pg.sample(0.0));
            }
            out.push(vec![pts[0], c]);
        }
        Tool::Ellipse if pts.len() == 1 => {
            if let Some(ci) = circle(pts[0], pts[0].distance(c), plane) {
                out.push(ci.sample(0.01));
            }
            out.push(vec![pts[0], c]);
        }
        Tool::Ellipse if pts.len() == 2 => {
            if let Some(e) = ellipse_of(pts[0], pts[1], c, plane) {
                out.push(e.sample(0.01));
            }
            out.push(vec![pts[0], pts[1]]);
        }
        _ => {}
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapKind {
    End,
    Mid,
    Cen,
    /// Where two curves cross.
    Int,
    Grid,
}

impl SnapKind {
    pub fn label(self) -> &'static str {
        match self {
            SnapKind::End => "End",
            SnapKind::Mid => "Mid",
            SnapKind::Cen => "Cen",
            SnapKind::Int => "Int",
            SnapKind::Grid => "Grid",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Snaps {
    /// Object snaps master toggle (toolbar).
    pub osnap: bool,
    pub end: bool,
    pub mid: bool,
    pub cen: bool,
    /// Curve crossings (the app passes them in, cached per document change).
    pub int: bool,
    pub grid: bool,
    pub ortho: bool,
    /// Shift held: lock to 0/45/90° from the last point (set per event, not a setting).
    pub angle_lock: bool,
}

impl Default for Snaps {
    fn default() -> Self {
        Self { osnap: true, end: true, mid: false, cen: true, int: true, grid: true, ortho: false, angle_lock: false }
    }
}

/// Snap candidates from every object, tagged by kind.
fn candidates(doc: &Document, cache: &mut TessCache, s: &Snaps) -> Vec<(DVec3, SnapKind)> {
    let mut out = Vec::new();
    let seg = |out: &mut Vec<_>, a: DVec3, b: DVec3| {
        if s.end {
            out.push((a, SnapKind::End));
            out.push((b, SnapKind::End));
        }
        if s.mid {
            out.push(((a + b) * 0.5, SnapKind::Mid));
        }
    };
    // Hidden layers don't snap; locked ones do (they're there to draw against).
    for obj in doc.objects.iter().filter(|o| doc.is_visible(o)) {
        match &obj.kind {
            ObjectKind::Curve { curve } => match curve {
                Curve::Line { a, b } => seg(&mut out, *a, *b),
                Curve::Polyline { points, closed } => {
                    for w in points.windows(2) {
                        seg(&mut out, w[0], w[1]);
                    }
                    if *closed && points.len() > 2 {
                        seg(&mut out, *points.last().unwrap(), points[0]);
                    }
                }
                Curve::Arc { start, mid, end } => {
                    if s.end {
                        out.push((*start, SnapKind::End));
                        out.push((*end, SnapKind::End));
                    }
                    if s.mid {
                        out.push((*mid, SnapKind::Mid));
                    }
                    if s.cen {
                        if let Some(f) = arc_frame(*start, *mid, *end) {
                            out.push((f.center, SnapKind::Cen));
                        }
                    }
                }
                Curve::Circle { center, .. } => {
                    if s.cen {
                        out.push((*center, SnapKind::Cen));
                    }
                }
                Curve::PolyCurve { segs } => {
                    use kerf_core::curves::Seg;
                    for sg in segs {
                        if s.end {
                            out.push((sg.start(), SnapKind::End));
                            out.push((sg.end(), SnapKind::End));
                        }
                        if s.mid {
                            out.push((sg.eval(0.5), SnapKind::Mid));
                        }
                        if s.cen {
                            if let Seg::Arc { start, mid, end } = *sg {
                                if let Some(f) = arc_frame(start, mid, end) {
                                    out.push((f.center, SnapKind::Cen));
                                }
                            }
                        }
                    }
                }
                Curve::Bezier { nodes, closed } => {
                    if s.end {
                        out.extend(nodes.iter().map(|n| (n.p, SnapKind::End)));
                    }
                    if s.mid {
                        out.extend(bezier_segments(nodes, *closed).iter().map(|c| (cubic(c, 0.5), SnapKind::Mid)));
                    }
                }
            },
            ObjectKind::Solid { .. } => {
                if let Some(Ok(t)) = cache.get(obj) {
                    for e in &t.edges {
                        if let (Some(a), Some(b)) = (e.first(), e.last()) {
                            let (a, b) = (DVec3::from(a.map(f64::from)), DVec3::from(b.map(f64::from)));
                            if a.distance(b) > 1e-9 {
                                seg(&mut out, a, b);
                            } else if s.end {
                                out.push((a, SnapKind::End));
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

pub struct SnapResult {
    pub point: DVec3,
    pub kind: Option<SnapKind>,
}

/// Shift while moving: keep to the axis of the first movement after Shift
/// went down. `now` is the free offset (horizontal, vertical) on the view
/// plane, `base` the offset when the lock started; `axis` remembers the
/// choice (true = horizontal) until Shift is released. Below `threshold`
/// nothing moves yet, so a jittery start doesn't pick the wrong axis.
pub fn shift_axis_lock(now: (f64, f64), base: (f64, f64), axis: &mut Option<bool>, threshold: f64) -> (f64, f64) {
    if axis.is_none() {
        let (mr, mu) = (now.0 - base.0, now.1 - base.1);
        if mr.abs().max(mu.abs()) <= threshold {
            return base;
        }
        *axis = Some(mr.abs() >= mu.abs());
    }
    match *axis {
        Some(true) => (now.0, base.1),
        _ => (base.0, now.1),
    }
}

/// `p` swung onto the nearest 45° direction from `origin` in the view's
/// plane (keeping its reach along that direction). With `step` (grid snap),
/// the end lands on the nearest grid line it crosses: a horizontal move ends
/// on a vertical grid line and keeps the start's height, and so on. It
/// doesn't need to hit an intersection.
/// The point on segment `a`-`b` closest to the ray `o` + t·`d` (`d` unit).
/// Use this rather than the on-screen fraction along the segment: under
/// perspective the two differ.
pub fn closest_on_segment_to_ray(a: DVec3, b: DVec3, o: DVec3, d: DVec3) -> DVec3 {
    let u = b - a;
    let w = a - o;
    let (uu, ud) = (u.dot(u), u.dot(d));
    let den = uu - ud * ud;
    if den.abs() < 1e-12 {
        return a;
    }
    let s = ((ud * w.dot(d) - w.dot(u)) / den).clamp(0.0, 1.0);
    a + u * s
}

/// The point on `curve` nearest the pixel, measured on screen: along each
/// sampled piece, not just at the samples (a straight side is sampled only
/// at its two ends).
pub fn nearest_on_curve(curve: &Curve, cam: &Camera, size: DVec2, px: DVec2) -> Option<DVec3> {
    let pts = curve.sample(0.01);
    let mut best: Option<(f64, DVec3)> = None;
    for w in pts.windows(2) {
        let (Some(sa), Some(sb)) = (cam.project(w[0], size), cam.project(w[1], size)) else { continue };
        let ab = sb - sa;
        let t = ((px - sa).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
        let d = px.distance(sa + ab * t);
        if best.is_none_or(|b| d < b.0) {
            let (o, dir) = cam.ray(px, size);
            best = Some((d, closest_on_segment_to_ray(w[0], w[1], o, dir)));
        }
    }
    best.map(|b| b.1)
}

pub fn lock_45(origin: DVec3, p: DVec3, view: ViewKind, step: Option<f64>) -> DVec3 {
    let (r, u) = view.plane_axes();
    let d = p - origin;
    let (dr, du) = (d.dot(r), d.dot(u));
    if dr.abs() < 1e-12 && du.abs() < 1e-12 {
        return origin;
    }
    // Exact unit vectors for the eight directions, so straight lines stay exactly straight.
    const H: f64 = std::f64::consts::FRAC_1_SQRT_2;
    const DIRS: [(f64, f64); 8] = [(1.0, 0.0), (H, H), (0.0, 1.0), (-H, H), (-1.0, 0.0), (-H, -H), (0.0, -1.0), (H, -H)];
    let k = (du.atan2(dr) / std::f64::consts::FRAC_PI_4).round().rem_euclid(8.0) as usize;
    let (c, sn) = DIRS[k];
    let dir = r * c + u * sn;
    let mut len = dr * c + du * sn;
    if let Some(s) = step.filter(|s| *s > 0.0) {
        // Along the locked direction, each plane coordinate that changes
        // crosses grid lines; take the crossing nearest the cursor.
        let raw = len;
        let mut best: Option<f64> = None;
        for (o, k) in [(origin.dot(r), c), (origin.dot(u), sn)] {
            if k.abs() > 1e-9 {
                let t = (((o + k * raw) / s).round() * s - o) / k;
                if best.is_none_or(|b| (t - raw).abs() < (b - raw).abs()) {
                    best = Some(t);
                }
            }
        }
        len = best.unwrap_or(raw);
    }
    origin + dir * len
}

/// Resolve the cursor to a model point: object snaps, then ortho, then grid.
#[allow(clippy::too_many_arguments)]
pub fn snap(
    cam: &Camera,
    size: DVec2,
    px: DVec2,
    doc: &Document,
    cache: &mut TessCache,
    s: &Snaps,
    grid_step: f64,
    last: Option<DVec3>,
    extra: &[DVec3],
    ints: &[DVec3],
    plane_origin: DVec3,
) -> Option<SnapResult> {
    const RADIUS: f64 = 10.0;
    // Shift: direction locked to 45° steps from the last point; the length
    // still snaps to the grid. Object snaps would fight the lock, so skip them.
    if let (true, Some(l)) = (s.angle_lock, last) {
        let p = cam.plane_point_at(px, size, l)?;
        let step = s.grid.then_some(grid_step);
        return Some(SnapResult { point: lock_45(l, p, cam.kind, step), kind: None });
    }
    if s.osnap {
        let mut best: Option<(f64, DVec3, SnapKind)> = None;
        let mut cands = candidates(doc, cache, s);
        // Points of the curve being drawn snap too (to close a polyline).
        cands.extend(extra.iter().map(|p| (*p, SnapKind::End)));
        if s.int {
            cands.extend(ints.iter().map(|p| (*p, SnapKind::Int)));
        }
        for (p, kind) in cands {
            if let Some(sp) = cam.project(p, size) {
                let dist = sp.distance(px);
                if dist < RADIUS && best.is_none_or(|b| dist < b.0) {
                    best = Some((dist, p, kind));
                }
            }
        }
        if let Some((_, p, kind)) = best {
            return Some(SnapResult { point: p, kind: Some(kind) });
        }
    }

    let mut p = cam.plane_point_at(px, size, plane_origin)?;
    let view = cam.kind;
    let (r, u) = view.plane_axes();
    let mut kind = None;
    if s.ortho {
        if let Some(l) = last {
            let d = p - l;
            p = if d.dot(r).abs() >= d.dot(u).abs() { l + r * d.dot(r) } else { l + u * d.dot(u) };
        }
    }
    if s.grid {
        let q = |v: f64| (v / grid_step).round() * grid_step;
        let n = view.plane_normal().abs();
        let snapped = r * q(p.dot(r)) + u * q(p.dot(u)) + n * p.dot(n);
        // With ortho on, only snap along the free axis.
        p = if s.ortho && last.is_some() {
            let l = last.unwrap();
            let d = p - l;
            if d.dot(r).abs() >= d.dot(u).abs() {
                l + r * (q(p.dot(r)) - l.dot(r))
            } else {
                l + u * (q(p.dot(u)) - l.dot(u))
            }
        } else {
            snapped
        };
        kind = Some(SnapKind::Grid);
    }
    Some(SnapResult { point: p, kind })
}

fn seg_dist(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Object under the cursor: nearest curve/edge within a few pixels, else the
/// frontmost solid face hit by the ray.
/// Like `pick`, but a selected object under the cursor wins over an
/// unselected one. Pasted copies sit exactly on their originals, so without
/// this a drag right after paste would grab an original.
pub fn pick_preferring(
    cam: &Camera,
    size: DVec2,
    px: DVec2,
    doc: &Document,
    cache: &mut TessCache,
    prefer: &std::collections::BTreeSet<ObjectId>,
) -> Option<ObjectId> {
    if !prefer.is_empty() {
        let mut subset = doc.clone();
        subset.objects.retain(|o| prefer.contains(&o.id));
        if let Some(id) = pick(cam, size, px, &subset, cache) {
            return Some(id);
        }
    }
    pick(cam, size, px, doc, cache)
}

pub fn pick(cam: &Camera, size: DVec2, px: DVec2, doc: &Document, cache: &mut TessCache) -> Option<ObjectId> {
    pick_candidates(cam, size, px, doc, cache).into_iter().next()
}

/// Everything under the cursor that's tied for nearest, nearest first:
/// curves and solid edges within a few pixels, keeping those about as close
/// as the closest (lines drawn on top of each other, a curve on a solid's
/// edge); failing that, solid faces the ray hits at the same depth
/// (coincident faces). One entry when there's no doubt, none for a miss.
pub fn pick_candidates(cam: &Camera, size: DVec2, px: DVec2, doc: &Document, cache: &mut TessCache) -> Vec<ObjectId> {
    pick_candidates_where(cam, size, px, doc, cache, &|_| true)
}

/// `pick_candidates` among the objects `allow` accepts only (the Select
/// filter): others are skipped before nearest is decided, so a curve stays
/// clickable beside a nearer solid edge when only curves are wanted.
pub fn pick_candidates_where(
    cam: &Camera,
    size: DVec2,
    px: DVec2,
    doc: &Document,
    cache: &mut TessCache,
    allow: &dyn Fn(&kerf_core::Object) -> bool,
) -> Vec<ObjectId> {
    const RADIUS: f64 = 6.0;
    // Pixels: closer than this to the nearest counts as the same spot.
    const TIE: f64 = 1.5;
    let nearest = |pts: &mut dyn Iterator<Item = DVec3>| -> f64 {
        let proj: Vec<Option<DVec2>> = pts.map(|p| cam.project(p, size)).collect();
        proj.windows(2)
            .filter_map(|w| match (w[0], w[1]) {
                (Some(a), Some(b)) => Some(seg_dist(px, a, b)),
                _ => None,
            })
            .fold(f64::MAX, f64::min)
    };
    let mut near: Vec<(f64, ObjectId)> = Vec::new();
    for obj in doc.objects.iter().filter(|o| allow(o) && doc.is_pickable(o)) {
        let d = match &obj.kind {
            ObjectKind::Curve { curve } => nearest(&mut curve.sample(0.05).into_iter()),
            ObjectKind::Solid { .. } => match cache.get(obj) {
                Some(Ok(t)) => t.edges.iter().map(|e| nearest(&mut e.iter().map(|p| DVec3::from(p.map(f64::from))))).fold(f64::MAX, f64::min),
                _ => f64::MAX,
            },
        };
        if d < RADIUS {
            near.push((d, obj.id));
        }
    }
    let ties = |mut v: Vec<(f64, ObjectId)>, tol: &dyn Fn(f64) -> f64| -> Vec<ObjectId> {
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        let Some(&(best, _)) = v.first() else { return vec![] };
        v.into_iter().filter(|(d, _)| *d <= best + tol(best)).map(|(_, id)| id).collect()
    };
    if !near.is_empty() {
        return ties(near, &|_| TIE);
    }

    let (o, d) = cam.ray(px, size);
    let mut hits: Vec<(f64, ObjectId)> = Vec::new();
    for obj in doc.objects.iter().filter(|o| allow(o) && doc.is_pickable(o)) {
        if let Some(Ok(t)) = cache.get(obj) {
            // Skip solids the ray misses entirely before testing triangles.
            if !ray_hits_box(o, d, t.min, t.max) {
                continue;
            }
            let v = |i: u32| DVec3::from(t.positions[i as usize].map(f64::from));
            let best = t.indices.chunks_exact(3).filter_map(|tri| ray_tri(o, d, v(tri[0]), v(tri[1]), v(tri[2]))).fold(f64::MAX, f64::min);
            if best < f64::MAX {
                hits.push((best, obj.id));
            }
        }
    }
    // Faces at the same depth (a mesh's worth of slack: 0.01 mm).
    ties(hits, &|best| 0.01 + best.abs() * 1e-6)
}

/// Objects lying entirely inside the screen rectangle (window selection).
pub fn objects_inside(cam: &Camera, size: DVec2, a: DVec2, b: DVec2, doc: &Document, cache: &mut TessCache) -> Vec<ObjectId> {
    let (lo, hi) = (a.min(b), a.max(b));
    let inside = |p: DVec3| cam.project(p, size).is_some_and(|s| s.cmpge(lo).all() && s.cmple(hi).all());
    doc.objects
        .iter()
        .filter(|obj| doc.is_pickable(obj))
        .filter(|obj| {
            let pts: Vec<DVec3> = match &obj.kind {
                ObjectKind::Curve { curve } => curve.sample(0.05),
                ObjectKind::Solid { .. } => match cache.get(obj) {
                    Some(Ok(t)) => t.positions.iter().map(|p| DVec3::from(p.map(f64::from))).collect(),
                    _ => vec![],
                },
            };
            !pts.is_empty() && pts.into_iter().all(inside)
        })
        .map(|o| o.id)
        .collect()
}

/// The nearest solid surface point under a pixel.
pub fn surface_hit(cam: &Camera, size: DVec2, px: DVec2, doc: &Document, cache: &mut TessCache) -> Option<(ObjectId, DVec3)> {
    let (o, d) = cam.ray(px, size);
    let mut hit: Option<(f64, ObjectId)> = None;
    for obj in doc.objects.iter().filter(|o| doc.is_visible(o)) {
        if let Some(Ok(t)) = cache.get(obj) {
            // Skip solids the ray misses entirely before testing triangles.
            if !ray_hits_box(o, d, t.min, t.max) {
                continue;
            }
            let v = |i: u32| DVec3::from(t.positions[i as usize].map(f64::from));
            for tri in t.indices.chunks_exact(3) {
                if let Some(dist) = ray_tri(o, d, v(tri[0]), v(tri[1]), v(tri[2])) {
                    if hit.is_none_or(|h| dist < h.0) {
                        hit = Some((dist, obj.id));
                    }
                }
            }
        }
    }
    hit.map(|(t, id)| (id, o + d * t))
}

/// Does the ray pass through the (slightly padded) box?
fn ray_hits_box(o: DVec3, d: DVec3, min: [f32; 3], max: [f32; 3]) -> bool {
    let (mut t0, mut t1) = (f64::MIN, f64::MAX);
    for k in 0..3 {
        let (lo, hi) = (min[k] as f64 - 1e-3, max[k] as f64 + 1e-3);
        if d[k].abs() < 1e-12 {
            if o[k] < lo || o[k] > hi {
                return false;
            }
            continue;
        }
        let (a, b) = ((lo - o[k]) / d[k], (hi - o[k]) / d[k]);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
    }
    t0 <= t1 && t1 >= 0.0
}

fn ray_tri(o: DVec3, d: DVec3, a: DVec3, b: DVec3, c: DVec3) -> Option<f64> {
    let (e1, e2) = (b - a, c - a);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t > 0.0).then_some(t)
}

#[cfg(test)]
mod window_select_tests {
    use super::*;
    use kerf_core::command;

    #[test]
    fn selected_copy_wins_over_the_original_underneath() {
        let mut d = Document::new();
        for c in ["rect 0,0 10,10", "copy 1 0,0"] {
            let cmd = command::parse(c, &d).unwrap();
            command::apply(cmd, &mut d).unwrap();
        }
        let mut cache = TessCache::default();
        let mut cam = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        cam.fit(DVec3::ZERO, DVec3::new(10.0, 10.0, 0.0), size);
        let on_edge = cam.project(DVec3::new(5.0, 0.0, 0.0), size).unwrap();
        let pasted: std::collections::BTreeSet<ObjectId> = [2].into();
        assert_eq!(pick_preferring(&cam, size, on_edge, &d, &mut cache, &pasted), Some(2));
        assert_eq!(pick_preferring(&cam, size, on_edge, &d, &mut cache, &Default::default()), Some(1));
    }

    #[test]
    fn only_fully_enclosed_objects_are_selected() {
        let mut d = Document::new();
        for c in ["rect 0,0 10,10", "extrude last 4", "circle 30,5 3", "line 15,0 40,0"] {
            let cmd = command::parse(c, &d).unwrap();
            command::apply(cmd, &mut d).unwrap();
        }
        let mut cache = TessCache::default();
        let mut cam = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        cam.fit(DVec3::new(0.0, 0.0, 0.0), DVec3::new(40.0, 10.0, 4.0), size);
        let px = |x: f64, y: f64| cam.project(DVec3::new(x, y, 0.0), size).unwrap();
        // Box around the solid and the circle, cutting through the line.
        let hits = objects_inside(&cam, size, px(-1.0, 11.0), px(34.0, -1.0), &d, &mut cache);
        // (1 is the rectangle the box was extruded from: extrude keeps it.)
        assert_eq!(hits, vec![1, 2, 3], "profile, solid and circle fully inside; the line pokes out");
        // Dragged the other way round: same result.
        assert_eq!(objects_inside(&cam, size, px(34.0, -1.0), px(-1.0, 11.0), &d, &mut cache), vec![1, 2, 3]);
        // Box clipping the solid selects nothing.
        assert!(objects_inside(&cam, size, px(-1.0, 11.0), px(5.0, -1.0), &d, &mut cache).is_empty());
    }
}

#[cfg(test)]
mod pen_tests {
    use super::*;

    fn v(x: f64, y: f64) -> DVec3 {
        DVec3::new(x, y, 0.0)
    }

    fn press(d: &mut Draft, p: DVec3, action: PenAction) {
        pen_press(d, p, ViewKind::Top, 0, DVec2::ZERO, action);
    }

    #[test]
    fn click_is_corner_drag_is_smooth() {
        let mut d = Draft::default();
        press(&mut d, v(0.0, 0.0), PenAction::New);
        pen_drag(&mut d, None, false);
        assert!(matches!(pen_release(&mut d), Step::Continue));
        assert_eq!(d.nodes[0], BezierNode::corner(v(0.0, 0.0)));

        press(&mut d, v(10.0, 0.0), PenAction::New);
        pen_drag(&mut d, Some(v(14.0, 3.0)), false);
        pen_release(&mut d);
        assert_eq!(d.nodes[1].h_out, v(14.0, 3.0));
        assert_eq!(d.nodes[1].h_in, v(6.0, -3.0), "in handle mirrors the drag");
    }

    #[test]
    fn alt_breaks_the_handle() {
        let mut d = Draft::default();
        press(&mut d, v(0.0, 0.0), PenAction::New);
        pen_drag(&mut d, Some(v(2.0, 2.0)), false);
        pen_drag(&mut d, Some(v(5.0, 0.0)), true);
        assert_eq!(d.nodes[0].h_out, v(5.0, 0.0));
        assert_eq!(d.nodes[0].h_in, v(-2.0, -2.0), "in handle stays put while ⌥ is held");
    }

    #[test]
    fn click_on_last_anchor_removes_out_handle() {
        let mut d = Draft::default();
        press(&mut d, v(0.0, 0.0), PenAction::New);
        pen_drag(&mut d, Some(v(3.0, 3.0)), false);
        pen_release(&mut d);
        press(&mut d, v(0.0, 0.0), PenAction::EditLastOut);
        pen_drag(&mut d, None, false);
        pen_release(&mut d);
        assert_eq!(d.nodes.len(), 1);
        assert_eq!(d.nodes[0].h_out, v(0.0, 0.0));
        assert_eq!(d.nodes[0].h_in, v(-3.0, -3.0));
    }

    #[test]
    fn pressing_start_closes_the_path() {
        let mut d = Draft::default();
        for p in [v(0.0, 0.0), v(10.0, 0.0), v(5.0, 8.0)] {
            press(&mut d, p, PenAction::New);
            pen_release(&mut d);
        }
        press(&mut d, v(0.0, 0.0), PenAction::Close);
        pen_drag(&mut d, Some(v(0.0, -4.0)), false);
        let Step::Done(Command::AddCurve(Curve::Bezier { nodes, closed })) = pen_release(&mut d) else {
            panic!("expected a closed curve")
        };
        assert!(closed);
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[0].h_out, v(0.0, -4.0));
        assert_eq!(nodes[0].h_in, v(0.0, 4.0));
    }

    #[test]
    fn revolve_tool_steps() {
        let mut d = Draft { targets: vec![7], ..Default::default() };
        assert!(matches!(add_point(Tool::Revolve, &mut d, v(0.0, 0.0), ViewKind::Top, 1e-9), Step::Continue));
        assert!(matches!(add_point(Tool::Revolve, &mut d, v(0.0, 0.0), ViewKind::Top, 1e-9), Step::Invalid(_)));
        assert!(matches!(add_point(Tool::Revolve, &mut d, v(0.0, 10.0), ViewKind::Top, 1e-9), Step::Continue));
        assert_eq!(d.angle, std::f64::consts::TAU, "a full turn by default");
        let Step::Done(Command::Revolve { ids, a, b, angle }) = add_point(Tool::Revolve, &mut d, v(3.0, 3.0), ViewKind::Top, 1e-9) else {
            panic!()
        };
        assert_eq!((ids, a, b, angle), (vec![7], v(0.0, 0.0), v(0.0, 10.0), std::f64::consts::TAU));
    }

    #[test]
    fn ray_closest_point_on_a_segment() {
        // Ray straight down at x = 3 crosses the segment along x at (3, 0, 0).
        let p = closest_on_segment_to_ray(DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0), DVec3::new(3.0, 0.0, 5.0), DVec3::NEG_Z);
        assert!(p.distance(DVec3::new(3.0, 0.0, 0.0)) < 1e-12);
        // Past the end it stops at the end.
        let p = closest_on_segment_to_ray(DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0), DVec3::new(14.0, 0.0, 5.0), DVec3::NEG_Z);
        assert!(p.distance(DVec3::new(10.0, 0.0, 0.0)) < 1e-12);
    }

    #[test]
    fn nearest_point_lies_along_a_long_side() {
        // A long straight side from y=8 down to y=-18: hovering at y=4.5 must
        // land at y=4.5, not snap to the side's end (Justin's trim bug).
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        let c = Curve::Polyline { points: vec![v(-10.0, 8.0), v(0.0, 8.0), v(0.0, -18.0), v(-10.0, -18.0)], closed: true };
        let mut cam = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        cam.fit(v(-10.0, -18.0), v(0.0, 8.0), size);
        let px = cam.project(v(0.0, 4.5), size).unwrap();
        let p = nearest_on_curve(&c, &cam, size, px).unwrap();
        assert!(p.distance(v(0.0, 4.5)) < 1e-6, "{p:?}");
    }

    #[test]
    fn scale_takes_base_reference_then_size() {
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        let mut d = Draft::default();
        assert!(matches!(add_point(Tool::Scale, &mut d, v(0.0, 0.0), ViewKind::Top, 1e-9), Step::Continue));
        assert!(matches!(add_point(Tool::Scale, &mut d, v(0.0, 0.0), ViewKind::Top, 1e-9), Step::Invalid(_)));
        assert!(matches!(add_point(Tool::Scale, &mut d, v(4.0, 0.0), ViewKind::Top, 1e-9), Step::Continue));
        d.factor = 1.5; // the app sets it from the cursor or typed length
        let Step::Done(Command::Scale { center, factor, .. }) = add_point(Tool::Scale, &mut d, v(6.0, 0.0), ViewKind::Top, 1e-9) else {
            panic!()
        };
        assert!(center == v(0.0, 0.0) && (factor - 1.5).abs() < 1e-12);
    }

    #[test]
    fn polygon_modes_and_ellipse_clicks() {
        use kerf_core::geom::PolySize;
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        // Across flats: the cursor sits on a side's middle, 5 from the center,
        // so opposite sides are 10 apart.
        let d = Draft { sides: 6, poly_size: Some(PolySize::Flats), ..Draft::default() };
        let Some(Curve::Polyline { points, .. }) = polygon(&d, v(0.0, 0.0), v(5.0, 0.0), ViewKind::Top) else { panic!() };
        let xs = points.iter().map(|p| p.x).fold((f64::MAX, f64::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)));
        assert!((xs.1 - 5.0).abs() < 1e-9 && (xs.0 + 5.0).abs() < 1e-9, "{xs:?}");
        // Corner mode: the cursor is a corner.
        let d = Draft { sides: 5, poly_size: Some(PolySize::Corner), ..Draft::default() };
        let Some(Curve::Polyline { points, .. }) = polygon(&d, v(0.0, 0.0), v(0.0, 7.0), ViewKind::Top) else { panic!() };
        assert!(points.len() == 5 && points[0].distance(v(0.0, 7.0)) < 1e-9);
        // Ellipse: center, axis end, second radius.
        let mut d = Draft::default();
        assert!(matches!(add_point(Tool::Ellipse, &mut d, v(0.0, 0.0), ViewKind::Top, 1e-9), Step::Continue));
        assert!(matches!(add_point(Tool::Ellipse, &mut d, v(10.0, 0.0), ViewKind::Top, 1e-9), Step::Continue));
        let Step::Done(Command::AddCurve(e)) = add_point(Tool::Ellipse, &mut d, v(3.0, 4.0), ViewKind::Top, 1e-9) else { panic!() };
        let ys = e.sample(0.01).iter().map(|p| p.y).fold(f64::MIN, f64::max);
        assert!((ys - 4.0).abs() < 1e-3, "second radius 4, got {ys}");
    }

    #[test]
    fn mirror_takes_two_points() {
        let v = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        let mut d = Draft::default();
        assert!(matches!(add_point(Tool::Mirror, &mut d, v(0.0, 0.0), ViewKind::Top, 1e-9), Step::Continue));
        assert!(matches!(add_point(Tool::Mirror, &mut d, v(0.0, 0.0), ViewKind::Top, 1e-9), Step::Invalid(_)));
        let Step::Done(Command::Mirror { keep, normal, b, .. }) = add_point(Tool::Mirror, &mut d, v(0.0, 5.0), ViewKind::Top, 1e-9) else {
            panic!()
        };
        assert!(keep && normal == DVec3::Z && b == v(0.0, 5.0));
        let mut d = Draft { mirror_delete: true, ..Draft::default() };
        add_point(Tool::Mirror, &mut d, v(0.0, 0.0), ViewKind::Front, 1e-9);
        let Step::Done(Command::Mirror { keep, .. }) = add_point(Tool::Mirror, &mut d, DVec3::new(0.0, 0.0, 5.0), ViewKind::Front, 1e-9) else {
            panic!()
        };
        assert!(!keep);
    }

    #[test]
    fn move_steps() {
        let mut d = Draft::default();
        assert!(matches!(add_point(Tool::Move, &mut d, v(1.0, 1.0), ViewKind::Top, 1e-9), Step::Continue));
        assert!(matches!(add_point(Tool::Move, &mut d, v(1.0, 1.0), ViewKind::Top, 1e-9), Step::Invalid(_)));
        let Step::Done(Command::Move { delta, .. }) = add_point(Tool::Move, &mut d, v(4.0, 5.0), ViewKind::Top, 1e-9) else { panic!() };
        assert!(delta.distance(DVec3::new(3.0, 4.0, 0.0)) < 1e-12);
        // A typed distance keeps the cursor's direction.
        assert!(move_lock(DVec3::new(3.0, 4.0, 0.0), 10.0, ViewKind::Top).distance(DVec3::new(6.0, 8.0, 0.0)) < 1e-12);
        assert!(move_lock(DVec3::ZERO, 2.0, ViewKind::Top).distance(DVec3::new(2.0, 0.0, 0.0)) < 1e-12);
        // Shift: nearly along x becomes exactly along x.
        let s = move_snap45(DVec3::new(10.0, 0.5, 0.0), ViewKind::Top);
        assert!(s.distance(DVec3::new(10.0, 0.0, 0.0)) < 1e-12, "{s:?}");
    }

    #[test]
    fn rotate_tool_steps() {
        let mut d = Draft::default();
        assert!(matches!(add_point(Tool::Rotate, &mut d, v(0.0, 0.0), ViewKind::Top, 1e-9), Step::Continue));
        assert!(matches!(add_point(Tool::Rotate, &mut d, v(0.0, 0.0), ViewKind::Top, 1e-9), Step::Invalid(_)));
        assert!(matches!(add_point(Tool::Rotate, &mut d, v(10.0, 0.0), ViewKind::Top, 1e-9), Step::Continue));
        d.angle = rotation_angle(d.points[0], d.points[1], v(0.0, 5.0), DVec3::Z);
        assert!((d.angle - std::f64::consts::FRAC_PI_2).abs() < 1e-12, "counter-clockwise is positive");
        assert!(rotation_angle(v(0.0, 0.0), v(1.0, 0.0), v(0.0, -1.0), DVec3::Z) < 0.0);
        let Step::Done(Command::Rotate { angle, axis, .. }) = add_point(Tool::Rotate, &mut d, v(0.0, 5.0), ViewKind::Top, 1e-9) else {
            panic!()
        };
        assert_eq!(axis, DVec3::Z);
        assert!((angle - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    }

    #[test]
    fn shift_move_keeps_the_first_axis() {
        let mut axis = None;
        // Small jitter: nothing decided, nothing moves.
        assert_eq!(shift_axis_lock((0.1, 0.2), (0.0, 0.0), &mut axis, 1.0), (0.0, 0.0));
        assert!(axis.is_none());
        // First real movement is upward: locked vertical.
        assert_eq!(shift_axis_lock((0.5, 3.0), (0.0, 0.0), &mut axis, 1.0), (0.0, 3.0));
        assert_eq!(axis, Some(false));
        // Later sideways movement doesn't switch axes while Shift is held.
        assert_eq!(shift_axis_lock((20.0, 4.0), (0.0, 0.0), &mut axis, 1.0), (0.0, 4.0));
        // Shift pressed mid-drag at (5, 2): the other axis stays where it was.
        let mut axis = None;
        assert_eq!(shift_axis_lock((9.0, 2.5), (5.0, 2.0), &mut axis, 1.0), (9.0, 2.0));
    }

    #[test]
    fn shift_locks_to_45_degree_steps() {
        let o = v(0.0, 0.0);
        assert_eq!(lock_45(o, v(10.0, 1.0), ViewKind::Top, None), v(10.0, 0.0));
        let d = lock_45(o, v(9.0, 11.0), ViewKind::Top, None);
        assert!((d.x - d.y).abs() < 1e-9 && d.x > 0.0, "diagonal: {d:?}");
        assert_eq!(lock_45(o, v(-0.5, -7.2), ViewKind::Top, Some(1.0)), v(0.0, -7.0));
        // Off-grid start: horizontal end lands on a vertical grid line, height kept.
        let off = v(0.3, 0.4);
        assert!(lock_45(off, v(5.6, 0.9), ViewKind::Top, Some(1.0)).distance(v(6.0, 0.4)) < 1e-9);
        // Diagonal from off-grid: the end sits on some grid line.
        let dg = lock_45(off, v(3.0, 3.3), ViewKind::Top, Some(1.0));
        assert!((dg.x - dg.x.round()).abs() < 1e-9 || (dg.y - dg.y.round()).abs() < 1e-9, "{dg:?}");
        assert!(((dg - off).x - (dg - off).y).abs() < 1e-9, "still 45°");
        // Front view locks in X/Z.
        let f = lock_45(o, DVec3::new(0.2, 0.0, 6.0), ViewKind::Front, None);
        assert!(f.distance(DVec3::new(0.0, 0.0, 6.0)) < 1e-9);
    }

    #[test]
    fn typed_length_goes_toward_the_cursor() {
        let mut d = Draft::default();
        add_point(Tool::Polyline, &mut d, v(0.0, 0.0), ViewKind::Top, 1e-9);
        let p = typed_point(Tool::Polyline, &d, "25", Some(v(3.0, 4.0)), ViewKind::Top).unwrap();
        assert!(p.distance(v(15.0, 20.0)) < 1e-9, "25 along (3,4) is (15,20)");
        // No cursor: keep going along the last segment.
        add_point(Tool::Polyline, &mut d, v(10.0, 0.0), ViewKind::Top, 1e-9);
        let p = typed_point(Tool::Polyline, &d, "5", None, ViewKind::Top).unwrap();
        assert!(p.distance(v(15.0, 0.0)) < 1e-9);
        assert_eq!(typed_point(Tool::Polyline, &d, "7,3", None, ViewKind::Top).unwrap(), v(7.0, 3.0));
        assert!(typed_point(Tool::Polyline, &d, "-2", None, ViewKind::Top).is_err());
        assert!(typed_point(Tool::Polyline, &Draft::default(), "5", None, ViewKind::Top).is_err());
    }

    #[test]
    fn typed_rect_size_grows_toward_the_cursor() {
        let mut d = Draft::default();
        add_point(Tool::Rectangle, &mut d, v(10.0, 10.0), ViewKind::Top, 1e-9);
        let p = typed_point(Tool::Rectangle, &d, "40,20", Some(v(0.0, 0.0)), ViewKind::Top).unwrap();
        assert_eq!(p, v(-30.0, -10.0));
        assert!(typed_point(Tool::Rectangle, &d, "40", None, ViewKind::Top).is_err());
    }

    #[test]
    fn undo_while_drawing_pops_and_restores() {
        let mut d = Draft::default();
        for p in [v(0.0, 0.0), v(5.0, 0.0), v(5.0, 5.0)] {
            add_point(Tool::Polyline, &mut d, p, ViewKind::Top, 1e-9);
        }
        let item = d.pop_item().unwrap();
        assert_eq!(d.points.len(), 2);
        d.push_item(item);
        assert_eq!(d.points.last(), Some(&v(5.0, 5.0)));
    }

    #[test]
    fn enter_finishes_open_and_delete_pops() {
        let mut d = Draft::default();
        press(&mut d, v(0.0, 0.0), PenAction::New);
        pen_release(&mut d);
        assert!(matches!(finish(Tool::Curve, &d), Step::Continue), "one anchor isn't a curve yet");
        press(&mut d, v(5.0, 0.0), PenAction::New);
        pen_release(&mut d);
        press(&mut d, v(9.0, 2.0), PenAction::New);
        pen_release(&mut d);
        assert!(d.pop());
        let Step::Done(Command::AddCurve(Curve::Bezier { nodes, closed })) = finish(Tool::Curve, &d) else { panic!() };
        assert!(!closed);
        assert_eq!(nodes.len(), 2);
    }
}
