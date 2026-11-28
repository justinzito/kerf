//! Markup drawn on a viewport so Justin can point at things and Claude can
//! work out what he means. Strokes are captured in screen space, then pinned
//! to the model on a plane facing the camera at the depth of what's under
//! them, so they follow pan/zoom/orbit. `analyze` turns one annotation into
//! a description of the objects, corners and edges it refers to.

use crate::camera::{Camera, ViewKind};
use crate::scene::TessCache;
use crate::tools;
use eframe::egui::Color32;
use glam::{DVec2, DVec3};
use kerf_core::{Document, Object, ObjectId, ObjectKind, curves};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Free,
    /// Straight line from press to release.
    Line,
    /// Straight line with an arrowhead where it was released (the tip is
    /// what it points at).
    Arrow,
    Circle,
    Rect,
}

impl Shape {
    pub fn name(self) -> &'static str {
        match self {
            Shape::Free => "freehand",
            Shape::Line => "line",
            Shape::Arrow => "arrow",
            Shape::Circle => "circle",
            Shape::Rect => "rectangle",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ink {
    Red,
    Orange,
    Green,
    Blue,
}

impl Ink {
    pub const ALL: [Ink; 4] = [Ink::Red, Ink::Orange, Ink::Green, Ink::Blue];

    pub fn name(self) -> &'static str {
        match self {
            Ink::Red => "red",
            Ink::Orange => "orange",
            Ink::Green => "green",
            Ink::Blue => "blue",
        }
    }

    pub fn color(self) -> Color32 {
        match self {
            Ink::Red => Color32::from_rgb(0xE5, 0x48, 0x4D),
            Ink::Orange => Color32::from_rgb(0xF7, 0x6B, 0x15),
            Ink::Green => Color32::from_rgb(0x30, 0xA4, 0x6C),
            Ink::Blue => Color32::from_rgb(0x3E, 0x63, 0xDD),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Annotation {
    pub id: u32,
    pub pane: usize,
    pub view: ViewKind,
    pub shape: Shape,
    pub ink: Ink,
    pub closed: bool,
    /// Pane-local logical pixels at the time it was drawn.
    pub screen: Vec<DVec2>,
    /// The same points pinned into the model.
    pub world: Vec<DVec3>,
    /// Camera and pane size it was drawn with, so the analysis is stable.
    pub camera: Camera,
    pub size: DVec2,
    pub pixels_per_point: f32,
    /// What sits under the middle of the mark, if it's on a solid.
    pub anchor_hit: Option<(ObjectId, DVec3)>,
    /// Claude has acted on it (`kerf send "done 1"`): drawn faded with a check.
    #[serde(default)]
    pub done: bool,
}

/// Claude's color for its own marks: violet, apart from Justin's four inks.
pub const CLAUDE_INK: Color32 = Color32::from_rgb(0x7C, 0x4D, 0xE0);

/// A mark Claude puts in the views to point something out, shown in every
/// view and tagged with a letter (Justin's marks are numbered).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClaudeMark {
    pub id: u32,
    pub target: MarkTarget,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkTarget {
    Point(DVec3),
    Object(ObjectId),
}

/// What's saved in a document's `annotations`: Justin's marks, Claude's
/// marks, and the next numbers to hand out.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub marks: Vec<Annotation>,
    #[serde(default)]
    pub next: u32,
    #[serde(default)]
    pub claude_marks: Vec<ClaudeMark>,
    #[serde(default)]
    pub claude_next: u32,
}

impl Saved {
    /// Null when there's nothing to save, so plain files stay plain.
    pub fn to_value(&self) -> Value {
        if self.marks.is_empty() && self.claude_marks.is_empty() {
            Value::Null
        } else {
            serde_json::to_value(self).unwrap_or(Value::Null)
        }
    }

    /// Unreadable markup is dropped rather than failing the open.
    pub fn from_value(v: &Value) -> Saved {
        let mut s: Saved = serde_json::from_value(v.clone()).unwrap_or_default();
        s.next = s.next.max(s.marks.iter().map(|a| a.id + 1).max().unwrap_or(1));
        s.claude_next = s.claude_next.max(s.claude_marks.iter().map(|m| m.id + 1).max().unwrap_or(1));
        s
    }
}

/// 1 -> A, 26 -> Z, 27 -> AA.
pub fn letter(mut n: u32) -> String {
    let mut s = Vec::new();
    while n > 0 {
        n -= 1;
        s.push(b'A' + (n % 26) as u8);
        n /= 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

/// Letter tag back to its number: "B" -> 2.
pub fn from_letter(s: &str) -> Option<u32> {
    let s = s.trim().to_ascii_uppercase();
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    Some(s.bytes().fold(0u32, |n, b| n * 26 + (b - b'A' + 1) as u32))
}

/// Commands for working together, sent with `kerf send` alongside model
/// commands but not part of the document (no undo step).
#[derive(Clone, Debug, PartialEq)]
pub enum Collab {
    /// `mark #3 note` or `mark x,y[,z] note`
    Mark(MarkTarget, String),
    /// `unmark B` / `unmark all`
    Unmark(Option<u32>),
    /// `done 1 2` / `reopen 1`
    Done(Vec<u32>, bool),
}

impl Collab {
    pub fn is_collab(cmd: &str) -> bool {
        matches!(cmd.split_whitespace().next(), Some("mark" | "unmark" | "done" | "reopen"))
    }

    pub fn parse(cmd: &str) -> Result<Collab, String> {
        let mut words = cmd.split_whitespace();
        let name = words.next().unwrap_or_default();
        let rest: Vec<&str> = words.collect();
        match name {
            "mark" => {
                let usage = "mark #<object> note, or mark x,y[,z] note";
                let first = rest.first().ok_or(usage)?;
                let target = if let Some(id) = first.strip_prefix('#') {
                    MarkTarget::Object(id.parse().map_err(|_| format!("`{first}` is not an object id ({usage})"))?)
                } else {
                    MarkTarget::Point(kerf_core::command::parse_point(first).map_err(|_| format!("`{first}` is not a point or #id ({usage})"))?)
                };
                let label = rest[1..].join(" ").trim_matches('"').to_string();
                Ok(Collab::Mark(target, label))
            }
            "unmark" => match rest.as_slice() {
                ["all"] => Ok(Collab::Unmark(None)),
                [tag] => from_letter(tag).map(|n| Collab::Unmark(Some(n))).ok_or_else(|| format!("`{tag}` is not a mark letter (A, B, ...)")),
                _ => Err("unmark <letter> or unmark all".into()),
            },
            "done" | "reopen" => {
                let ids = rest
                    .iter()
                    .map(|a| a.trim_start_matches('#').parse::<u32>().map_err(|_| format!("`{a}` is not an annotation number")))
                    .collect::<Result<Vec<_>, _>>()?;
                if ids.is_empty() {
                    return Err(format!("{name} <annotation number> ..."));
                }
                Ok(Collab::Done(ids, name == "done"))
            }
            _ => Err(format!("`{name}` is not a collaboration command")),
        }
    }
}

/// A stroke being drawn.
#[derive(Clone, Debug)]
pub struct StrokeDraft {
    pub pane: usize,
    pub start: DVec2,
    pub pts: Vec<DVec2>,
    pub moved: bool,
    /// Line and arrow: placed with two clicks (start, then end) instead of
    /// a drag; the end follows the cursor in between.
    pub two_click: bool,
}

/// Line/arrow end with Shift: the angle from `start` snapped to 15° steps,
/// keeping the length.
pub fn snap_15(start: DVec2, end: DVec2) -> DVec2 {
    let d = end - start;
    let step = 15f64.to_radians();
    let ang = (d.y.atan2(d.x) / step).round() * step;
    start + DVec2::new(ang.cos(), ang.sin()) * d.length()
}

/// Screen outline for a shape dragged from `a` to `b`.
pub fn outline(shape: Shape, a: DVec2, b: DVec2, free: &[DVec2]) -> Vec<DVec2> {
    match shape {
        Shape::Free => free.to_vec(),
        Shape::Line | Shape::Arrow => vec![a, b],
        Shape::Rect => vec![a, DVec2::new(b.x, a.y), b, DVec2::new(a.x, b.y)],
        Shape::Circle => {
            let c = (a + b) * 0.5;
            let r = (b - a).abs() * 0.5;
            (0..64)
                .map(|i| {
                    let t = i as f64 / 64.0 * std::f64::consts::TAU;
                    c + DVec2::new(r.x * t.cos(), r.y * t.sin())
                })
                .collect()
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build(
    id: u32,
    pane: usize,
    cam: &Camera,
    size: DVec2,
    ppp: f32,
    shape: Shape,
    ink: Ink,
    draft: &StrokeDraft,
    doc: &Document,
    cache: &mut TessCache,
) -> Option<Annotation> {
    let end = *draft.pts.last()?;
    let screen = outline(shape, draft.start, end, &draft.pts);
    if screen.len() < 2 {
        return None;
    }
    let closed = match shape {
        Shape::Free => screen.len() > 8 && screen[0].distance(*screen.last().unwrap()) < 30.0,
        Shape::Line | Shape::Arrow => false,
        Shape::Circle | Shape::Rect => true,
    };
    let centroid = screen.iter().copied().sum::<DVec2>() / screen.len() as f64;
    let anchor_hit = tools::surface_hit(cam, size, centroid, doc, cache);
    // Pin to a plane facing the camera through whatever's under the mark.
    let anchor = anchor_hit
        .map(|h| h.1)
        .or_else(|| cam.plane_point(centroid, size))
        .unwrap_or(cam.target);
    let n = cam.back();
    let world = screen
        .iter()
        .map(|px| {
            let (o, d) = cam.ray(*px, size);
            let den = d.dot(n);
            if den.abs() < 1e-12 { anchor } else { o + d * ((anchor - o).dot(n) / den) }
        })
        .collect();
    Some(Annotation {
        id,
        pane,
        view: cam.kind,
        shape,
        ink,
        closed,
        screen,
        world,
        camera: cam.clone(),
        size,
        pixels_per_point: ppp,
        anchor_hit,
        done: false,
    })
}

fn r3(p: DVec3) -> [f64; 3] {
    [(p.x * 1000.0).round() / 1000.0, (p.y * 1000.0).round() / 1000.0, (p.z * 1000.0).round() / 1000.0]
}

fn f64v(p: &[f32; 3]) -> DVec3 {
    DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64)
}

/// An object's outline as polylines: curves as sampled, solids as B-rep edges.
fn object_polylines(obj: &Object, cache: &mut TessCache) -> Vec<Vec<DVec3>> {
    match &obj.kind {
        ObjectKind::Curve { curve } => vec![curve.sample(0.05)],
        ObjectKind::Solid { .. } => match cache.get(obj) {
            Some(Ok(t)) => t.edges.iter().map(|e| e.iter().map(f64v).collect()).collect(),
            _ => vec![],
        },
    }
}

/// Outline points every few screen pixels, as (screen, world) pairs, so
/// coverage and distance tests don't depend on how sparsely a curve samples.
fn dense_screen(polys: &[Vec<DVec3>], cam: &Camera, size: DVec2) -> Vec<(DVec2, DVec3)> {
    let mut out = Vec::new();
    for pl in polys {
        for w in pl.windows(2) {
            let (Some(sa), Some(sb)) = (cam.project(w[0], size), cam.project(w[1], size)) else { continue };
            let n = (sa.distance(sb) / 4.0).ceil().clamp(1.0, 400.0) as usize;
            for k in 0..n {
                let t = k as f64 / n as f64;
                let p = w[0].lerp(w[1], t);
                if let Some(s) = cam.project(p, size) {
                    out.push((s, p));
                }
            }
        }
        if let Some(last) = pl.last() {
            if let Some(s) = cam.project(*last, size) {
                out.push((s, *last));
            }
        }
    }
    out
}

/// Corners: curve anchors/ends, solid edge endpoints (deduped).
fn object_vertices(obj: &Object, cache: &mut TessCache) -> Vec<DVec3> {
    let mut v: Vec<DVec3> = match &obj.kind {
        ObjectKind::Curve { curve } => curve.grips(),
        ObjectKind::Solid { .. } => match cache.get(obj) {
            Some(Ok(t)) => t.edges.iter().flat_map(|e| [e.first(), e.last()]).flatten().map(f64v).collect(),
            _ => vec![],
        },
    };
    v.dedup_by(|a, b| a.distance(*b) < 1e-6);
    let mut out: Vec<DVec3> = Vec::new();
    for p in v {
        if !out.iter().any(|q| q.distance(p) < 1e-6) {
            out.push(p);
        }
    }
    out
}

/// Edges as (start, end, midpoint, kind).
fn object_edges(obj: &Object, cache: &mut TessCache) -> Vec<(DVec3, DVec3, DVec3, &'static str)> {
    match &obj.kind {
        ObjectKind::Curve { curve } => curves::segments(curve)
            .iter()
            .map(|s| {
                let kind = match s {
                    curves::Seg::Line { .. } => "line",
                    curves::Seg::Arc { .. } => "arc",
                    curves::Seg::Cubic { .. } => "bezier",
                    curves::Seg::Circle { .. } => "circle",
                };
                (s.start(), s.end(), s.eval(0.5), kind)
            })
            .collect(),
        ObjectKind::Solid { .. } => match cache.get(obj) {
            Some(Ok(t)) => t
                .edges
                .iter()
                .filter(|e| e.len() >= 2)
                .map(|e| {
                    let kind = if e.len() == 2 { "straight edge" } else { "curved edge" };
                    (f64v(&e[0]), f64v(e.last().unwrap()), f64v(&e[e.len() / 2]), kind)
                })
                .collect(),
            _ => vec![],
        },
    }
}

fn inside(poly: &[DVec2], p: DVec2) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + n - 1) % n]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            c = !c;
        }
    }
    c
}

fn dist_to_path(path: &[DVec2], p: DVec2) -> f64 {
    path.windows(2)
        .map(|w| {
            let ab = w[1] - w[0];
            let t = ((p - w[0]).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
            p.distance(w[0] + ab * t)
        })
        .fold(f64::MAX, f64::min)
}

/// What this annotation refers to, for Claude.
pub fn analyze(a: &Annotation, doc: &Document, cache: &mut TessCache) -> Value {
    const NEAR_PX: f64 = 24.0;
    let cam = &a.camera;
    let size = a.size;
    let proj = |p: DVec3| cam.project(p, size);
    let tip_px = *a.screen.last().unwrap();

    let mut objects: Vec<(f64, Value)> = Vec::new();
    let mut vertices = Vec::new();
    let mut edges = Vec::new();
    let mut nearest_vertex: Option<(f64, Value)> = None;
    let mut nearest_edge: Option<(f64, Value)> = None;

    for obj in &doc.objects {
        let kind = if matches!(obj.kind, ObjectKind::Solid { .. }) { "solid" } else { "curve" };
        let screen = dense_screen(&object_polylines(obj, cache), cam, size);
        if screen.is_empty() {
            continue;
        }
        if a.closed {
            let hits = screen.iter().filter(|(s, _)| inside(&a.screen, *s)).count();
            if hits > 0 {
                let coverage = hits as f64 / screen.len() as f64;
                objects.push((
                    coverage,
                    json!({
                        "id": obj.id, "name": obj.name, "kind": kind,
                        "relation": if hits == screen.len() { "fully inside" } else { "partly inside" },
                        "coverage": (coverage * 100.0).round() / 100.0,
                    }),
                ));
            }
        } else {
            let (d, p) = screen
                .iter()
                .map(|(s, w)| (dist_to_path(&a.screen, *s), *w))
                .min_by(|x, y| x.0.total_cmp(&y.0))
                .unwrap();
            let tip = screen.iter().map(|(s, w)| (s.distance(tip_px), *w)).min_by(|x, y| x.0.total_cmp(&y.0)).unwrap();
            if d <= NEAR_PX || tip.0 <= NEAR_PX * 1.5 {
                objects.push((
                    -d.min(tip.0),
                    json!({
                        "id": obj.id, "name": obj.name, "kind": kind,
                        "relation": if tip.0 <= NEAR_PX * 1.5 { "at the end of the stroke" } else { "touched by the stroke" },
                        "distance_px": d.min(tip.0).round(),
                        "nearest_point": r3(if tip.0 <= d { tip.1 } else { p }),
                    }),
                ));
            }
        }

        for v in object_vertices(obj, cache) {
            let Some(s) = proj(v) else { continue };
            if a.closed && inside(&a.screen, s) {
                vertices.push(json!({ "object": obj.id, "point": r3(v) }));
            } else if !a.closed {
                let d = s.distance(tip_px).min(s.distance(a.screen[0]));
                if d < 30.0 && nearest_vertex.as_ref().is_none_or(|n| d < n.0) {
                    nearest_vertex = Some((d, json!({ "object": obj.id, "point": r3(v), "distance_px": d.round() })));
                }
            }
        }
        for (s0, s1, mid, ekind) in object_edges(obj, cache) {
            let Some(ms) = proj(mid) else { continue };
            let item = json!({ "object": obj.id, "type": ekind, "from": r3(s0), "to": r3(s1), "mid": r3(mid) });
            if a.closed && inside(&a.screen, ms) {
                edges.push(item);
            } else if !a.closed {
                let pts: Vec<DVec2> = [s0, mid, s1].iter().filter_map(|p| proj(*p)).collect();
                let d = dist_to_path(&pts, tip_px);
                if d < NEAR_PX && nearest_edge.as_ref().is_none_or(|n| d < n.0) {
                    nearest_edge = Some((d, item));
                }
            }
        }
    }
    // Circling the middle of a face has no edges inside it: sample the
    // inside of closed marks against solid surfaces too.
    if a.closed {
        let (lo, hi) = a.screen.iter().fold((DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)), |(l, h), p| (l.min(*p), h.max(*p)));
        let mut counts: std::collections::BTreeMap<ObjectId, (usize, DVec3)> = Default::default();
        let mut total = 0usize;
        for iy in 0..7 {
            for ix in 0..7 {
                let p = lo + (hi - lo) * DVec2::new((ix as f64 + 0.5) / 7.0, (iy as f64 + 0.5) / 7.0);
                if !inside(&a.screen, p) {
                    continue;
                }
                total += 1;
                if let Some((id, w)) = tools::surface_hit(cam, size, p, doc, cache) {
                    counts.entry(id).or_insert((0, w)).0 += 1;
                }
            }
        }
        for (id, (n, w)) in counts {
            let listed = objects.iter().any(|(_, o)| o["id"] == json!(id));
            if !listed {
                let name = doc.get(id).map(|o| o.name.clone()).unwrap_or_default();
                let share = n as f64 / total.max(1) as f64;
                objects.push((
                    share * 0.5,
                    json!({ "id": id, "name": name, "kind": "solid", "relation": "surface inside the mark",
                            "share_of_mark": (share * 100.0).round() / 100.0, "sample_point": r3(w) }),
                ));
            }
        }
    }
    objects.sort_by(|x, y| y.0.total_cmp(&x.0));
    vertices.truncate(24);
    edges.truncate(24);

    let names: Vec<String> = objects
        .iter()
        .take(4)
        .map(|(_, o)| {
            let rel = o["relation"].as_str().unwrap_or("");
            match o["coverage"].as_f64() {
                Some(c) if rel == "partly inside" => format!("{} ({}% inside)", o["name"].as_str().unwrap_or(""), (c * 100.0).round()),
                _ => format!("{} ({rel})", o["name"].as_str().unwrap_or("")),
            }
        })
        .collect();
    let verb = if a.closed { "around" } else { "pointing at" };
    let summary = format!(
        "{} {} in {} {}",
        a.ink.name(),
        a.shape.name(),
        a.view.label(),
        if names.is_empty() { "empty space".to_string() } else { format!("{verb} {}", names.join(", ")) }
    );

    let centroid = a.world.iter().copied().sum::<DVec3>() / a.world.len() as f64;
    let (min, max) = a.screen.iter().fold((DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    let k = a.pixels_per_point as f64;
    let step = (a.world.len() / 40).max(1);
    let surface = a.anchor_hit.map(|(id, p)| {
        let name = doc.get(id).map(|o| o.name.clone()).unwrap_or_default();
        json!({ "object": id, "name": name, "point": r3(p) })
    });
    let mut v = json!({
        "id": a.id,
        "summary": summary,
        "view": a.view.label(),
        "pane": a.pane,
        "color": a.ink.name(),
        "shape": a.shape.name(),
        "closed": a.closed,
        "center_world": r3(centroid),
        "surface_point": surface,
        "objects": objects.into_iter().map(|(_, o)| o).collect::<Vec<_>>(),
        "screen_region_px": [(min.x * k).round(), (min.y * k).round(), (max.x * k).round(), (max.y * k).round()],
        "path_world": a.world.iter().step_by(step).map(|p| r3(*p)).collect::<Vec<_>>(),
    });
    if a.closed {
        v["vertices_inside"] = json!(vertices);
        v["edges_inside"] = json!(edges);
    } else {
        v["tip_world"] = json!(r3(*a.world.last().unwrap()));
        v["nearest_vertex"] = nearest_vertex.map(|n| n.1).unwrap_or(Value::Null);
        v["nearest_edge_at_tip"] = nearest_edge.map(|n| n.1).unwrap_or(Value::Null);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use kerf_core::command;

    fn doc_with_box_and_line() -> Document {
        let mut d = Document::new();
        // The extruded rectangle is removed (extrude keeps it) so the box
        // and the line are the only objects.
        for c in ["rect 0,0 10,10", "extrude last 5", "delete 1", "line 20,0 30,0"] {
            let cmd = command::parse(c, &d).unwrap();
            command::apply(cmd, &mut d).unwrap();
        }
        d
    }

    fn draft(pts: Vec<DVec2>) -> StrokeDraft {
        StrokeDraft { pane: 0, start: pts[0], pts, moved: true, two_click: false }
    }

    #[test]
    fn collab_commands_parse() {
        assert_eq!(letter(1), "A");
        assert_eq!(letter(27), "AA");
        assert_eq!(from_letter("aa"), Some(27));
        assert_eq!(Collab::parse("mark #3 this edge?").unwrap(), Collab::Mark(MarkTarget::Object(3), "this edge?".into()));
        assert_eq!(
            Collab::parse("mark 1,2,3 \"too thin\"").unwrap(),
            Collab::Mark(MarkTarget::Point(DVec3::new(1.0, 2.0, 3.0)), "too thin".into())
        );
        assert_eq!(Collab::parse("unmark b").unwrap(), Collab::Unmark(Some(2)));
        assert_eq!(Collab::parse("done 1 #2").unwrap(), Collab::Done(vec![1, 2], true));
        assert_eq!(Collab::parse("reopen 4").unwrap(), Collab::Done(vec![4], false));
        assert!(Collab::parse("mark").is_err() && Collab::parse("done").is_err());
        assert!(Collab::is_collab("mark #1") && !Collab::is_collab("move 1 2,0"));
    }

    #[test]
    fn circle_around_box_in_top_finds_the_solid() {
        let doc = doc_with_box_and_line();
        let mut cache = TessCache::default();
        let mut cam = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        cam.fit(DVec3::new(0.0, 0.0, 0.0), DVec3::new(30.0, 10.0, 5.0), size);
        // Drag a circle around the box's screen footprint.
        let a = cam.project(DVec3::new(-4.0, 14.0, 0.0), size).unwrap();
        let b = cam.project(DVec3::new(14.0, -4.0, 0.0), size).unwrap();
        let ann = build(1, 0, &cam, size, 2.0, Shape::Circle, Ink::Red, &draft(vec![a, b]), &doc, &mut cache).unwrap();
        let v = analyze(&ann, &doc, &mut cache);
        let objs = v["objects"].as_array().unwrap();
        assert_eq!(objs.len(), 1, "{v:#}");
        assert_eq!(objs[0]["kind"], "solid");
        assert!(v["summary"].as_str().unwrap().starts_with("red circle in Top around Solid"));
        assert!(!v["vertices_inside"].as_array().unwrap().is_empty());
    }

    #[test]
    fn small_circle_on_a_face_finds_the_surface() {
        let doc = doc_with_box_and_line();
        let mut cache = TessCache::default();
        let mut cam = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        cam.fit(DVec3::new(0.0, 0.0, 0.0), DVec3::new(30.0, 10.0, 5.0), size);
        let a = cam.project(DVec3::new(4.0, 6.0, 0.0), size).unwrap();
        let b = cam.project(DVec3::new(6.0, 4.0, 0.0), size).unwrap();
        let ann = build(3, 0, &cam, size, 2.0, Shape::Circle, Ink::Green, &draft(vec![a, b]), &doc, &mut cache).unwrap();
        let v = analyze(&ann, &doc, &mut cache);
        assert_eq!(v["objects"][0]["relation"], "surface inside the mark", "{v:#}");
        assert_eq!(v["surface_point"]["point"], json!([5.0, 5.0, 5.0]));
    }

    #[test]
    fn stroke_ending_at_line_points_at_it() {
        let doc = doc_with_box_and_line();
        let mut cache = TessCache::default();
        let mut cam = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        cam.fit(DVec3::new(0.0, 0.0, 0.0), DVec3::new(30.0, 10.0, 5.0), size);
        let start = cam.project(DVec3::new(25.0, 8.0, 0.0), size).unwrap();
        let end = cam.project(DVec3::new(25.0, 0.3, 0.0), size).unwrap();
        let ann = build(2, 0, &cam, size, 2.0, Shape::Free, Ink::Blue, &draft(vec![start, end]), &doc, &mut cache).unwrap();
        let v = analyze(&ann, &doc, &mut cache);
        assert_eq!(v["objects"][0]["name"], "Line 3", "{v:#}");
        assert_eq!(v["closed"], false);
        assert!(v["nearest_edge_at_tip"]["type"] == "line");
    }

    #[test]
    fn annotations_round_trip_through_a_file() {
        let doc = doc_with_box_and_line();
        let mut cache = TessCache::default();
        let mut cam = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        cam.fit(DVec3::new(0.0, 0.0, 0.0), DVec3::new(30.0, 10.0, 5.0), size);
        let (a, b) = (DVec2::new(100.0, 100.0), DVec2::new(300.0, 250.0));
        let mut ann = build(7, 2, &cam, size, 2.0, Shape::Arrow, Ink::Green, &draft(vec![a, b]), &doc, &mut cache).unwrap();
        ann.done = true;
        let saved = Saved {
            marks: vec![ann],
            next: 8,
            claude_marks: vec![ClaudeMark { id: 2, target: MarkTarget::Object(1), label: "this one?".into() }],
            claude_next: 3,
        };
        let mut d = doc.clone();
        d.annotations = saved.to_value();
        let text = serde_json::to_string(&d).unwrap();
        let back: Document = serde_json::from_str(&text).unwrap();
        let s = Saved::from_value(&back.annotations);
        let m = &s.marks[0];
        assert_eq!((m.id, m.pane, m.shape, m.ink, m.done, m.view), (7, 2, Shape::Arrow, Ink::Green, true, ViewKind::Top));
        assert_eq!(m.world.len(), 2);
        assert_eq!((s.next, s.claude_next, s.claude_marks[0].label.as_str()), (8, 3, "this one?"));
        // Nothing to save writes nothing.
        assert!(Saved::default().to_value().is_null());
        assert!(!serde_json::to_string(&doc).unwrap().contains("annotations"));
    }

    #[test]
    fn shift_snaps_lines_to_15_degrees() {
        let o = DVec2::new(10.0, 10.0);
        let e = snap_15(o, o + DVec2::new(100.0, 3.0));
        assert!((e - (o + DVec2::new(100.045, 0.0))).length() < 0.01, "{e:?}");
        // 40° is nearest 45°, length kept.
        let d = DVec2::new(40f64.to_radians().cos(), 40f64.to_radians().sin()) * 50.0;
        let e = snap_15(o, o + d) - o;
        assert!((e.y.atan2(e.x).to_degrees() - 45.0).abs() < 1e-9 && (e.length() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn arrow_points_at_what_its_tip_touches() {
        let doc = doc_with_box_and_line();
        let mut cache = TessCache::default();
        let mut cam = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        cam.fit(DVec3::new(0.0, 0.0, 0.0), DVec3::new(30.0, 10.0, 5.0), size);
        // Dragged from open space down onto the line; only the two ends matter.
        let start = cam.project(DVec3::new(25.0, 8.0, 0.0), size).unwrap();
        let end = cam.project(DVec3::new(25.0, 0.3, 0.0), size).unwrap();
        let mid = (start + end) * 0.5 + DVec2::new(40.0, 0.0);
        let mut d = draft(vec![mid, end]);
        d.start = start;
        let ann = build(4, 0, &cam, size, 2.0, Shape::Arrow, Ink::Red, &d, &doc, &mut cache).unwrap();
        assert_eq!(ann.screen, vec![start, end]);
        let v = analyze(&ann, &doc, &mut cache);
        assert_eq!((v["shape"].as_str(), v["closed"].as_bool()), (Some("arrow"), Some(false)));
        assert!(v["nearest_edge_at_tip"]["type"] == "line", "{v:#}");
    }
}
