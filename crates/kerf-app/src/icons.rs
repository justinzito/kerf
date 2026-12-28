//! Stroke icons drawn from the same 24×24 SVG path data as the design
//! mockup, via a tiny path parser (M L H V C S A Z, absolute and relative).

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    ZoomExtents,
    Grid,
    Ortho,
    Search,
    Select,
    Polyline,
    Circle,
    Rectangle,
    Curve,
    Extrude,
    Revolve,
    Mirror,
    Measure,
    Scale,
    Points,
    Isocurves,
    Union,
    Subtract,
    Intersect,
    Fillet,
    Chamfer,
    Trim,
    Join,
    Explode,
    Pencil,
    Eye,
    EyeOff,
    Lock,
    Unlock,
    Trash,
    Text,
    Eraser,
    ClearDone,
    Squiggle,
    MarkLine,
    MarkArrow,
    Rotate,
    Move,
    Offset,
    Wrap,
    PrimBox,
    PrimCylinder,
    PrimSphere,
    PrimCone,
    PrimTruncatedCone,
    PrimTorus,
    PrimEllipsoid,
    PolarArray,
    PrimPipe,
    PrimPipeRound,
    Polygon,
    Ellipse,
    Chevron,
}

enum Prim {
    Path(&'static str, bool),
    Circle(f32, f32, f32, bool),
    Rect(f32, f32, f32, f32),
}

use Prim::*;

fn prims(icon: Icon) -> &'static [Prim] {
    match icon {
        Icon::ZoomExtents => &[Path("M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5", false), Rect(9.0, 9.0, 6.0, 6.0)],
        Icon::Grid => &[Path("M4 4h16v16H4zM4 9.33h16M4 14.67h16M9.33 4v16M14.67 4v16", false)],
        // A sphere with a meridian and the equator: isocurves.
        Icon::Isocurves => &[
            Circle(12.0, 12.0, 8.0, false),
            Path("M12 4c-3.2 2-3.2 14 0 16M4 12c2.5 2 13.5 2 16 0", false),
        ],
        // A line with one square control point on it.
        Icon::Points => &[Path("M3 12h6M15 12h6", false), Rect(9.0, 9.0, 6.0, 6.0)],
        Icon::Ortho => &[Path("M5 4v15h15", false), Path("M5 12h4v7", false)],
        Icon::Search => &[Circle(11.0, 11.0, 7.0, false), Path("M20 20l-4-4", false)],
        Icon::Select => &[Path("M6 4l12 7-5.5 1.5L10 18z", false)],
        // Polyline with square control points at its vertices.
        Icon::Polyline => &[
            Path("M4 18L9 8l6 6 5-9", false),
            Rect(2.6, 16.6, 2.8, 2.8),
            Rect(7.6, 6.6, 2.8, 2.8),
            Rect(13.6, 12.6, 2.8, 2.8),
            Rect(18.6, 3.6, 2.8, 2.8),
        ],
        Icon::Circle => &[Circle(12.0, 12.0, 7.5, false)],
        Icon::Rectangle => &[Rect(4.0, 6.0, 16.0, 12.0)],
        // A gentle S through three square control points.
        Icon::Curve => &[
            Path("M4 18C8 18 9.5 15.5 12 12S16 6 20 6", false),
            Rect(2.6, 16.6, 2.8, 2.8),
            Rect(10.6, 10.6, 2.8, 2.8),
            Rect(18.6, 4.6, 2.8, 2.8),
        ],
        // A low slab with an arrow rising from its top face.
        Icon::Extrude => &[
            Path("M3 14.5L12 10l9 4.5L12 19z", false),
            Path("M3 14.5V18l9 4.5 9-4.5v-3.5M12 19v3.5", false),
            Path("M12 14.5V2.5M8.5 6L12 2.5 15.5 6", false),
        ],
        // Mirror: a curve and its reflection across a dashed line.
        // A small square growing into a big one from a shared corner.
        Icon::Scale => &[Rect(3.0, 13.0, 8.0, 8.0), Path("M3 21V3h18v18H11", false), Path("M11 13l6-6M13 7h4v4", false)],
        // A ruler, laid at an angle, with ticks.
        Icon::Measure => &[Path("M3 16.5L16.5 3 21 7.5 7.5 21z", false), Path("M7 12.5l2 2M10 9.5l1.5 1.5M13 6.5l2 2M5.5 15l1 1M8.5 12l1 1M11.5 9l1 1", false)],
        // Four arrows out from the middle.
        // A curve and its dashed offset.
        // A tube with a curve rolled around it.
        Icon::Wrap => &[Path("M7 5v14M17 5v14", false), Path("M7 5a5 2 0 0 0 10 0a5 2 0 0 0-10 0", false), Path("M7 16c3 1 6-6 10-5", true)],
        Icon::Offset => &[Path("M4 20C4 11 11 4 20 4", false), Path("M9 20C9 14 14 9 20 9", true)],
        Icon::Move => &[Path("M12 3v18M3 12h18", false), Path("M9 6l3-3 3 3M9 18l3 3 3-3M6 9l-3 3 3 3M18 9l3 3-3 3", false)],
        Icon::Mirror => &[Path("M12 3v18", true), Path("M8 6c-3 2-3 10 0 12M16 6c3 2 3 10 0 12", false)],
        // Revolve: an oval turn arrow around a dashed axis, its head
        // pointing right across the front.
        Icon::Revolve => &[
            Path("M12 2v20", true),
            Path("M14 16.9A9 4 0 1 0 10.3 16.94", false),
            Path("M8.4 15.1l2 1.84-2 1.86", false),
        ],
        Icon::Union => &[Path("M12 7.6a5.5 5.5 0 1 0 0 8.8a5.5 5.5 0 1 0 0-8.8z", false)],
        Icon::Subtract => &[
            Path("M12 7.6a5.5 5.5 0 1 0 0 8.8a5.5 5.5 0 0 1 0-8.8z", false),
            Path("M12 7.6a5.5 5.5 0 1 1 0 8.8", true),
        ],
        Icon::Intersect => &[
            Circle(9.0, 12.0, 5.5, true),
            Circle(15.0, 12.0, 5.5, true),
            Path("M12 7.6a5.5 5.5 0 0 1 0 8.8a5.5 5.5 0 0 1 0-8.8z", false),
        ],
        Icon::Fillet => &[Path("M5 20V12a7 7 0 0 1 7-7h7", false)],
        Icon::Chamfer => &[Path("M5 20v-9l6-6h8", false)],
        Icon::Trim => &[
            Circle(6.0, 6.0, 3.0, false),
            Circle(6.0, 18.0, 3.0, false),
            Path("M20 4L8.12 15.88M14.47 14.48L20 20M8.12 8.12L12 12", false),
        ],
        // Two puzzle pieces locked together: one outline, and a seam whose
        // tab from the left piece sits in the right piece's socket.
        Icon::Join => &[Path("M2 6H22V18H2Z", false), Path("M12 6V9.5a2.5 2.5 0 0 1 0 5V18", false)],
        // Starburst: rays flying out from an empty center.
        Icon::Explode => &[Path(
            "M12 2v5M12 17v5M2 12h5M17 12h5M4.9 4.9l3.5 3.5M15.6 15.6l3.5 3.5M4.9 19.1l3.5-3.5M15.6 8.4l3.5-3.5",
            false,
        )],
        Icon::Eye => &[Path("M2.5 12s3.5-6.5 9.5-6.5 9.5 6.5 9.5 6.5-3.5 6.5-9.5 6.5S2.5 12 2.5 12z", false), Circle(12.0, 12.0, 2.75, false)],
        Icon::EyeOff => &[
            Path("M2.5 12s3.5-6.5 9.5-6.5 9.5 6.5 9.5 6.5-3.5 6.5-9.5 6.5S2.5 12 2.5 12z", false),
            Circle(12.0, 12.0, 2.75, false),
            Path("M4 20L20 4", false),
        ],
        Icon::Pencil => &[Path("M4 20l1-4L16 5l3 3L8 19z", false), Path("M14 7l3 3", false)],
        // Padlocks: closed, and open with the shackle swung up.
        Icon::Lock => &[Path("M5 11h14v10H5Z", false), Path("M8 11V7.5a4 4 0 0 1 8 0V11", false)],
        Icon::Unlock => &[Path("M5 11h14v10H5Z", false), Path("M8 11V7.5a4 4 0 0 1 7.6-1.8", false)],
        // A serif capital T.
        Icon::Text => &[Path("M5 6V4.5h14V6M12 4.5v15M9.5 19.5h5", false)],
        Icon::Trash => &[Path("M4 7h16M9.5 7V4.5h5V7M6.5 7l1 13h9l1-13M10 11v5.5M14 11v5.5", false)],
        // A check mark sweeping away: clear the finished marks.
        Icon::ClearDone => &[Path("M3.5 12.5l4 4 8.5-9", false), Path("M14 17h6.5M16.5 20.5h4", false)],
        Icon::Eraser => &[Path("M9 20h11", false), Path("M4.5 15.5L14 6l4.5 4.5L9 20H8z", false), Path("M9.5 10.5l4.5 4.5", false)],
        Icon::MarkLine => &[Path("M5 19L19 5", false)],
        Icon::MarkArrow => &[Path("M5 19L19 5", false), Path("M10.5 5H19v8.5", false)],
        Icon::Squiggle => &[Path("M3 13c1.5-3 3-3 4.5 0s3 3 4.5 0 3-3 4.5 0 2.5 2.5 4.5 0", false)],
        // Circular arrow around a center dot.
        Icon::Rotate => &[
            Path("M20 12a8 8 0 1 1-2.34-5.66", false),
            Path("M20 4v4.5h-4.5", false),
            Circle(12.0, 12.0, 1.2, false),
        ],
        Icon::PrimBox => &[Path("M4 9l4-4h12v11l-4 4H4z", false), Path("M4 9h12v11M16 9l4-4", false)],
        Icon::PrimSphere => &[
            Circle(12.0, 12.0, 8.0, false),
            Path("M4 12a8 3 0 0 0 16 0", false),
            Path("M4 12a8 3 0 0 1 16 0", true),
        ],
        Icon::PrimCylinder => &[
            Path("M5 6a7 2.5 0 1 0 14 0a7 2.5 0 1 0 -14 0", false),
            Path("M5 6v12M19 6v12", false),
            Path("M5 18a7 2.5 0 0 0 14 0", false),
            Path("M5 18a7 2.5 0 0 1 14 0", true),
        ],
        Icon::PrimCone => &[
            Path("M12 3L5 18M12 3l7 15", false),
            Path("M5 18a7 2.5 0 0 0 14 0", false),
            Path("M5 18a7 2.5 0 0 1 14 0", true),
        ],
        Icon::PrimTruncatedCone => &[
            Path("M9 6a3 1.2 0 1 0 6 0a3 1.2 0 1 0 -6 0", false),
            Path("M9 6L5 18M15 6l4 12", false),
            Path("M5 18a7 2.5 0 0 0 14 0", false),
            Path("M5 18a7 2.5 0 0 1 14 0", true),
        ],
        Icon::PrimTorus => &[
            Path("M3 12a9 5 0 1 0 18 0a9 5 0 1 0 -18 0", false),
            Path("M8 12.5a4 1.8 0 0 0 8 0", false),
            Path("M9.2 11.6a3 1.2 0 0 1 5.6 0", false),
        ],
        Icon::PrimEllipsoid => &[Path("M3 12a9 6 0 1 0 18 0a9 6 0 1 0 -18 0", false), Path("M3 12a9 2.2 0 0 0 18 0", false), Path("M12 6a3 6 0 0 0 0 12", false)],
        // A ring of copies around a center mark.
        Icon::PolarArray => &[Path("M18.30 12.00a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0 -3.4 0", false), Path("M15.96 17.66a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0 -3.4 0", false), Path("M10.30 20.00a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0 -3.4 0", false), Path("M4.64 17.66a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0 -3.4 0", false), Path("M2.30 12.00a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0 -3.4 0", false), Path("M4.64 6.34a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0 -3.4 0", false), Path("M10.30 4.00a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0 -3.4 0", false), Path("M15.96 6.34a1.7 1.7 0 1 0 3.4 0a1.7 1.7 0 1 0 -3.4 0", false), Path("M10.5 12h3M12 10.5v3", false)],
        // A bent tube: flat ends, or round ends.
        Icon::PrimPipe => &[
            Path("M4 20V11a7 7 0 0 1 7-7h9", false),
            Path("M9 20V11a2 2 0 0 1 2-2h9", false),
            Path("M4 20a2.5 1 0 0 0 5 0a2.5 1 0 0 0 -5 0", false),
            Path("M20 4a1 2.5 0 0 1 0 5a1 2.5 0 0 1 0 -5", false),
        ],
        Icon::PrimPipeRound => &[
            Path("M4 19V11a7 7 0 0 1 7-7h8", false),
            Path("M9 19V11a2 2 0 0 1 2-2h8", false),
            Path("M4 19a2.5 2.5 0 0 0 5 0", false),
            Path("M19 4a2.5 2.5 0 0 1 0 5", false),
        ],
        Icon::Polygon => &[Path("M7.5 4.2h9L21 12l-4.5 7.8h-9L3 12z", false)],
        Icon::Ellipse => &[Path("M3 12a9 5.5 0 1 0 18 0a9 5.5 0 1 0 -18 0", false)],
        Icon::Chevron => &[Path("M6 9l6 6 6-6", false)],
    }
}

/// Icons with control-point squares read better with a lighter line.
fn weight(icon: Icon) -> f32 {
    match icon {
        Icon::Polyline | Icon::Curve => 0.7,
        _ => 1.0,
    }
}

/// Paint `icon` into `rect` (square), stroke width in 24-unit icon space.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32, stroke_width: f32) {
    let s = rect.width() / 24.0;
    let map = |p: Pos2| rect.min + vec2(p.x * s, p.y * s);
    let stroke = Stroke::new(stroke_width * weight(icon) * s, color);
    for prim in prims(icon) {
        let (polys, dashed): (Vec<(Vec<Pos2>, bool)>, bool) = match *prim {
            Path(d, dashed) => (parse_path(d), dashed),
            Circle(cx, cy, r, dashed) => (vec![(ellipse(cx, cy, r, r), true)], dashed),
            Rect(x, y, w, h) => {
                (vec![(vec![pos2(x, y), pos2(x + w, y), pos2(x + w, y + h), pos2(x, y + h)], true)], false)
            }
        };
        for (pts, closed) in polys {
            let mut pts: Vec<Pos2> = pts.into_iter().map(map).collect();
            if dashed {
                if closed {
                    pts.push(pts[0]);
                }
                painter.extend(Shape::dashed_line(&pts, stroke, 2.0 * s, 2.0 * s));
            } else if closed {
                painter.add(Shape::closed_line(pts, stroke));
            } else {
                painter.add(Shape::line(pts, stroke));
            }
        }
    }
}

fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<Pos2> {
    (0..48)
        .map(|i| {
            let t = i as f32 / 48.0 * std::f32::consts::TAU;
            pos2(cx + rx * t.cos(), cy + ry * t.sin())
        })
        .collect()
}

fn tokens(d: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let b = d.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_ascii_alphabetic() {
            out.push(Tok::Cmd(c));
            i += 1;
        } else if c == '-' || c == '.' || c.is_ascii_digit() {
            let start = i;
            i += 1;
            let mut seen_dot = c == '.';
            while i < b.len() {
                let c = b[i] as char;
                if c.is_ascii_digit() {
                    i += 1;
                } else if c == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            out.push(Tok::Num(d[start..i].parse().unwrap_or(0.0)));
        } else {
            i += 1;
        }
    }
    out
}

enum Tok {
    Cmd(char),
    Num(f32),
}

fn parse_path(d: &str) -> Vec<(Vec<Pos2>, bool)> {
    let toks = tokens(d);
    let mut polys = Vec::new();
    let mut cur: Vec<Pos2> = Vec::new();
    let mut p = pos2(0.0, 0.0);
    let mut start = p;
    let mut last_ctrl: Option<Pos2> = None;
    let mut cmd = 'M';
    let mut i = 0;
    let num = |i: &mut usize| -> f32 {
        while let Some(Tok::Cmd(_)) = toks.get(*i) {
            *i += 1;
        }
        let v = match toks.get(*i) {
            Some(Tok::Num(n)) => *n,
            _ => 0.0,
        };
        *i += 1;
        v
    };
    while i < toks.len() {
        if let Tok::Cmd(c) = toks[i] {
            cmd = c;
            i += 1;
            if c == 'z' || c == 'Z' {
                if cur.len() > 1 {
                    polys.push((std::mem::take(&mut cur), true));
                }
                p = start;
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { p } else { pos2(0.0, 0.0) };
        let off = |x: f32, y: f32| pos2(base.x + x, base.y + y);
        match cmd.to_ascii_uppercase() {
            'M' => {
                if cur.len() > 1 {
                    polys.push((std::mem::take(&mut cur), false));
                }
                cur.clear();
                let (x, y) = (num(&mut i), num(&mut i));
                p = off(x, y);
                start = p;
                cur.push(p);
                // Further pairs after M are implicit L.
                cmd = if rel { 'l' } else { 'L' };
                last_ctrl = None;
            }
            'L' => {
                let (x, y) = (num(&mut i), num(&mut i));
                p = off(x, y);
                cur.push(p);
                last_ctrl = None;
            }
            'H' => {
                let x = num(&mut i);
                p = pos2(if rel { p.x + x } else { x }, p.y);
                cur.push(p);
                last_ctrl = None;
            }
            'V' => {
                let y = num(&mut i);
                p = pos2(p.x, if rel { p.y + y } else { y });
                cur.push(p);
                last_ctrl = None;
            }
            'C' | 'S' => {
                let c1 = if cmd.eq_ignore_ascii_case(&'C') {
                    let (x, y) = (num(&mut i), num(&mut i));
                    off(x, y)
                } else {
                    last_ctrl.map_or(p, |c| pos2(2.0 * p.x - c.x, 2.0 * p.y - c.y))
                };
                let (x2, y2) = (num(&mut i), num(&mut i));
                let (x, y) = (num(&mut i), num(&mut i));
                let (c2, e) = (off(x2, y2), off(x, y));
                for k in 1..=16 {
                    let t = k as f32 / 16.0;
                    let u = 1.0 - t;
                    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                    cur.push(pos2(
                        w[0] * p.x + w[1] * c1.x + w[2] * c2.x + w[3] * e.x,
                        w[0] * p.y + w[1] * c1.y + w[2] * c2.y + w[3] * e.y,
                    ));
                }
                last_ctrl = Some(c2);
                p = e;
            }
            'A' => {
                let (rx, ry, rot) = (num(&mut i), num(&mut i), num(&mut i));
                let (large, sweep) = (num(&mut i) != 0.0, num(&mut i) != 0.0);
                let (x, y) = (num(&mut i), num(&mut i));
                let e = off(x, y);
                cur.extend(arc_points(p, e, rx, ry, rot, large, sweep));
                p = e;
                last_ctrl = None;
            }
            _ => {
                i += 1;
            }
        }
    }
    if cur.len() > 1 {
        polys.push((cur, false));
    }
    polys
}

/// SVG endpoint arc to points (SVG spec, appendix F.6.5).
fn arc_points(p0: Pos2, p1: Pos2, rx: f32, ry: f32, rot_deg: f32, large: bool, sweep: bool) -> Vec<Pos2> {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-6 || ry < 1e-6 {
        return vec![p1];
    }
    let phi = rot_deg.to_radians();
    let (sn, cs) = phi.sin_cos();
    let dx = (p0.x - p1.x) / 2.0;
    let dy = (p0.y - p1.y) / 2.0;
    let x1 = cs * dx + sn * dy;
    let y1 = -sn * dx + cs * dy;
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut coef = (num / den).max(0.0).sqrt();
    if large == sweep {
        coef = -coef;
    }
    let cx1 = coef * rx * y1 / ry;
    let cy1 = -coef * ry * x1 / rx;
    let cx = cs * cx1 - sn * cy1 + (p0.x + p1.x) / 2.0;
    let cy = sn * cx1 + cs * cy1 + (p0.y + p1.y) / 2.0;
    let ang = |ux: f32, uy: f32, vx: f32, vy: f32| {
        let a = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        a
    };
    let t1 = ang(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut dt = ang((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    if !sweep && dt > 0.0 {
        dt -= std::f32::consts::TAU;
    } else if sweep && dt < 0.0 {
        dt += std::f32::consts::TAU;
    }
    let n = ((dt.abs() / std::f32::consts::TAU) * 48.0).ceil().max(4.0) as usize;
    (1..=n)
        .map(|k| {
            let t = t1 + dt * k as f32 / n as f32;
            let (x, y) = (rx * t.cos(), ry * t.sin());
            pos2(cs * x - sn * y + cx, sn * x + cs * y + cy)
        })
        .collect()
}
