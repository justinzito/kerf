//! Top-level app state and layout: toolbar, tool bar, panes, status bar.

use crate::annotate::{self, Annotation, ClaudeMark, Collab, Ink, MarkTarget, Shape, StrokeDraft};
use crate::camera::{Camera, ViewKind};
use crate::live;
use crate::measure::{self, Measurement};
use crate::input_box;
use crate::prims::{Prim, Stage};
use crate::icons::{self, Icon};
use crate::render::{self, DisplayMode, PaneFrame, Renderer, Segment};
use crate::scene::{self, GridSpec, Preview, TessCache};
use crate::theme;
use crate::tools::{self, Draft, DraftItem, SnapKind, Snaps, Step, Tool};
use crate::widgets::{self, IconButton, SegItem};
use eframe::egui::{self, Align2, Color32, FontId, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, vec2};
use glam::{DVec2, DVec3};
use kerf_core::BoolOp;
use kerf_core::command::{self, Command, Outcome};
use kerf_core::{Document, ObjectId, ObjectKind};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

/// The ⌘K command box in the middle of the top bar (click or ⌘K to type a
/// text command). Typed numbers go to the tools' size/length readouts, not here.
const SHOW_COMMAND_BAR: bool = true;
/// The Ortho lock button in the top bar. Hidden for now (Shift covers it);
/// the lock itself still works if turned on.
const SHOW_ORTHO_TOGGLE: bool = false;
/// Top bar height; the macOS traffic lights are centered in it (macos.rs).
const TOP_BAR_HEIGHT: f32 = 44.0;

/// Toolbar buttons with a hold-for-more flyout.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    Prim,
    Bool,
    /// Rectangle / Circle / Polygon / Ellipse.
    Rect,
    /// Fillet / Chamfer.
    Edge,
    /// Join / Offset / Explode (Join and Explode act on the selection; Offset is a tool).
    Ops,
    /// Move / Scale.
    Xform,
    /// Rotate / Mirror / Polar array.
    Turn,
    /// Extrude / Revolve.
    Sweep,
    /// Polyline / Bezier.
    Line,
}

impl Group {
    /// The tools in a simple tool group (not primitives or booleans).
    fn tools(self) -> &'static [Tool] {
        match self {
            Group::Rect => &[Tool::Rectangle, Tool::Circle, Tool::Polygon, Tool::Ellipse],
            Group::Edge => &[Tool::Fillet, Tool::Chamfer],
            Group::Xform => &[Tool::Move, Tool::Scale],
            Group::Turn => &[Tool::Rotate, Tool::Mirror, Tool::Array],
            Group::Sweep => &[Tool::Extrude, Tool::Revolve, Tool::Wrap],
            Group::Line => &[Tool::Polyline, Tool::Curve],
            Group::Prim | Group::Bool | Group::Ops => &[],
        }
    }

    fn index(self) -> usize {
        match self {
            Group::Rect => 0,
            Group::Xform => 3,
            Group::Turn => 4,
            Group::Sweep => 5,
            Group::Line => 6,
            _ => 2,
        }
    }
}

/// One undo step: the document as it was, or the annotations as they were.
#[derive(Clone)]
enum Snap {
    Doc(Document),
    Notes(Vec<Annotation>),
}

/// A left-drag in the Select tool.
#[derive(Clone, Debug)]
enum Drag {
    /// Moving the selection on the view's plane through the grab point.
    Move {
        pane: usize,
        ids: BTreeSet<ObjectId>,
        origin: DVec3,
        delta: DVec3,
        /// Shift lock: the axis chosen by the first movement while Shift is
        /// held (true = the view's horizontal axis), until Shift is released.
        axis: Option<bool>,
    },
    /// Dragging a curve's control point.
    Grip { pane: usize, id: ObjectId, index: usize, start: DVec3, to: DVec3, original: kerf_core::Curve, current: kerf_core::Curve },
    /// Window selection: a rectangle in pane pixels; selects what's fully inside.
    Box { pane: usize, start: DVec2, end: DVec2, additive: bool, cam: Camera, size: DVec2 },
}

impl Drag {
    fn pane(&self) -> usize {
        match self {
            Drag::Move { pane, .. } | Drag::Grip { pane, .. } | Drag::Box { pane, .. } => *pane,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Four,
    Single(usize),
}

struct Message {
    text: String,
    error: bool,
    at: Instant,
}

/// Rhino-style navigation (trying it, 2026-11-28; false restores the old
/// scheme): left drag selects in every view; Perspective orbits with a
/// two-finger swipe (Shift pans); right drag pans.
const RHINO_NAV: bool = true;
/// How fast a two-finger swipe turns the Perspective camera, relative to
/// the old right-drag orbit (1.0 is the same speed). Lower is gentler.
const SWIPE_ORBIT: f64 = 0.4;

pub struct KerfApp {
    render_state: egui_wgpu::RenderState,
    renderer: Renderer,

    doc: Document,
    path: Option<PathBuf>,
    disk_mtime: Option<SystemTime>,
    last_disk_check: Instant,
    dirty: bool,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    revision: u64,
    /// Curve crossings for the Int snap, worked out once per document change.
    crossings: (u64, Vec<DVec3>),
    cache: TessCache,
    /// Tessellations of previewed solids (a fillet before it's applied).
    preview_cache: TessCache,
    /// Tessellations for off-screen renders of other documents (`kerf try`).
    render_cache: TessCache,
    /// Fillet/Chamfer on a solid: the edges picked so far (points on them).
    edge_pick: Option<(ObjectId, Vec<DVec3>)>,
    /// The solid edge under the cursor: (pane, solid, edge polyline).
    edge_hover: Option<(usize, ObjectId, Vec<DVec3>)>,
    /// The picked edges don't take the current size (the preview failed):
    /// show the solid as it is, with the edges and size in red.
    edge_preview_bad: bool,
    /// Pipe tool: the live pipe's recipe (as JSON), and whether it builds
    /// (else why not, and the largest radius that does, if found).
    pipe_check: Option<(String, Option<(String, Option<f64>)>)>,
    /// Polar array: the last count and spread used (the next starts there).
    array_count: usize,
    array_angle: f64,
    /// Polar array: typing goes to the angle (else the count). Tab or a click
    /// on the tag's field switches.
    array_field_angle: bool,
    /// Wrap: make the rolled curve instead of a solid (kept between uses).
    wrap_curve: bool,
    /// Wrap's input box: typing goes to Angle (else Depth), and the angle
    /// set (radians; 0: the left edge at the front).
    wrap_field_angle: bool,
    wrap_angle_set: f64,
    /// Polygon's input box: typing goes to Sides (else Size).
    poly_field_sides: bool,
    /// Polygon: the size the cursor gives right now (for the input box).
    poly_live: f64,
    /// Subtract / intersect: a result in separate pieces stays one object (kept between uses).
    bool_group: bool,
    /// Primitives: the box base's typing goes to Depth (else Width).
    prim_field2: bool,
    /// Primitives: what the cursor gives the current step (box: width, depth).
    prim_live: [f64; 2],
    /// Scale, after the reference point: typing goes to the factor (else the
    /// reference's new length).
    scale_on_factor: bool,
    /// The typed entry was backspaced to empty: its tag stays up (showing an
    /// empty field) until Esc, more typing, or the value being used.
    typed_open: bool,
    /// The command box's widget id (the one thing that keeps keyboard focus).
    command_id: Option<egui::Id>,
    /// The command box was asked for (a click, ⌘K, or staying after a
    /// command), so it may keep focus.
    command_wanted: bool,
    /// Where the input box sits: its bottom-left corner on screen (remembered
    /// across runs). None: the bottom-left corner of the views.
    input_box_at: Option<Pos2>,
    /// The largest radius that fits, per curve/stage/ends (found once).
    pipe_max: Option<(String, Option<f64>)>,
    selection: BTreeSet<ObjectId>,
    hover: Option<ObjectId>,
    scene_key: Option<(u64, BTreeSet<ObjectId>, Option<ObjectId>, u64, bool, BTreeSet<ObjectId>)>,
    /// Candidate outline edges of curved solids; each pane picks its silhouette.
    sil_edges: Vec<crate::render::SilTri>,
    /// Bumped whenever the scene (and so `sil_edges`) is rebuilt.
    sil_gen: u64,
    /// Each pane's outline, kept until its camera, size or the scene changes
    /// (it walks every curved triangle, too slow to redo every frame).
    sil_cache: [(u64, Vec<Segment>); 4],
    drag: Option<Drag>,
    /// Objects copied with ⌘C/⌘X (also on the system clipboard as JSON).
    clipboard: Vec<ObjectKind>,
    clipboard_out: Option<String>,

    cameras: [Camera; 4],
    layout: Layout,
    active: usize,
    /// Display mode per pane (Top, Front, Right, Perspective by index).
    modes: [DisplayMode; 4],
    show_grid: bool,
    /// Show (and allow dragging) control points on selected curves.
    show_points: bool,
    /// Isocurves on curved solids.
    show_isos: bool,
    grid: GridSpec,
    snaps: Snaps,
    frame_keys: [u64; 4],

    tool: Tool,
    /// The primitive the toolbar button makes (its flyout changes it).
    prim: Prim,
    /// The tool each two-tool toolbar button shows (Rect, Round, Edge groups).
    group_pick: [Tool; 7],
    /// Join/Explode button: which action it shows (false = Join).
    ops_explode: bool,
    /// The Join / Offset / Explode button shows this tool (Offset), else Join or Explode.
    ops_tool: Option<Tool>,
    /// The flyout button the primary button went down on (until it's released).
    flyout_press_on: Option<Group>,
    /// The boolean the toolbar's boolean button runs (its flyout picks another).
    bool_op: BoolOp,
    /// Which toolbar flyout `prim_menu` is showing.
    menu_group: Group,
    prim_menu: Option<Pos2>,
    /// Several objects under one Select click: pick which (see `pick_menu`).
    pick_menu: Option<PickMenu>,
    /// What the Select tool picks: all, curves only or solids only.
    select_filter: SelectFilter,
    /// Layers dropdown: the layer being renamed and its text so far.
    layer_rename: Option<(kerf_core::LayerId, String)>,
    /// Layers dropdown: the layer whose color swatches are showing.
    layer_palette: Option<kerf_core::LayerId>,
    /// Layers dropdown open (its own state: the button changes width as the
    /// current layer's name does, which loses egui's popup state).
    layers_open: bool,
    /// The rename field still needs to take the keyboard (once, when renaming starts).
    layer_rename_focus: bool,
    /// Text tool: its window, the text being placed, the last font and
    /// height used, and font-list previews (outline polylines at cap height
    /// 1, by font name and text).
    text_dialog: Option<TextDialog>,
    text_place: Option<TextPlace>,
    text_last: (String, f64),
    text_previews: std::collections::HashMap<(String, String), Vec<Vec<[f32; 2]>>>,
    /// The menu was opened by holding the button: releasing over an item picks it.
    prim_menu_held: bool,
    draft: Draft,
    /// Points taken back with ⌘Z while drawing, for ⇧⌘Z.
    draft_redo: Vec<DraftItem>,
    /// A length or coordinate being typed while drawing (shown at the cursor).
    typed: String,
    cursor: Option<(usize, DVec3, Option<SnapKind>)>,

    command_text: String,
    focus_command: bool,
    /// Highlighted suggestion in the command box (↑/↓).
    suggest_index: usize,
    message: Option<Message>,
    fit_pending: bool,
    frames: u64,
    /// Trim tool hover: (pane, curve, point near the piece, piece to remove).
    trim_preview: Option<(usize, ObjectId, DVec3, Vec<DVec3>)>,
    /// Fillet/Chamfer: the corner under the cursor (pane, curve, corner) and
    /// the curve as it would become, or why it can't.
    corner_preview: Option<(usize, ObjectId, DVec3, Result<kerf_core::Curve, String>)>,
    /// Last fillet radius and chamfer distance (typing a number changes them).
    fillet_size: f64,
    chamfer_size: f64,
    /// Measure tool: mode, points clicked so far, the pinned results, and
    /// the edge under the cursor in edge mode.
    measure_mode: measure::Mode,
    measure_pts: Vec<DVec3>,
    measures: Vec<Measurement>,
    measure_hover: Option<(usize, Measurement)>,
    /// Claude is working (its note is fresh): what it says it's doing.
    claude_busy: Option<String>,
    /// `kerf try --show`: Claude's proposed version (stamp, document, the
    /// changed objects), drawn as a violet ghost until applied or cleared.
    ghost: Option<(u64, Document, Vec<ObjectId>)>,
    /// Polygon tool: sides and what the size means, kept between uses.
    poly_sides: usize,
    poly_size: kerf_core::geom::PolySize,
    /// The size is being typed (or was backspaced away): show what's typed,
    /// "-" when empty, instead of the remembered size.
    corner_editing: bool,
    /// The last uneven chamfer's second distance (solid edges).
    chamfer_size2: Option<f64>,
    /// Chamfer's input box: typing goes to the second distance (solid edges).
    corner_field2: bool,
    /// Dragging from a corner sets the size live: (pane, curve, corner).
    corner_drag: Option<(usize, ObjectId, DVec3)>,
    /// The corner last dragged stays picked (for typing, then click/Enter)
    /// while the cursor isn't over another corner.
    corner_pinned: Option<(usize, ObjectId, DVec3)>,
    /// Where the size tag has been dragged to (pane, screen spot). It stays
    /// there across applies; cleared when leaving Fillet/Chamfer.
    corner_tag_pos: Option<(usize, Pos2)>,
    /// The pointer is on the tag's grip: keep the hovered corner meanwhile.
    corner_tag_held: bool,
    /// `corner_tag_held` from the last frame (the cursor is on the tag's
    /// grip): sizes that follow the cursor hold still meanwhile.
    tag_held_before: bool,
    /// The floating readout tag (distance, radius, angle, copies...): where it
    /// sits (pane, top-left on screen). Placed where it first appears, moved
    /// only by its grip, reset when the tool changes.
    float_tag_at: Option<(usize, Pos2)>,
    /// What it says this frame and last frame (kept on screen while the
    /// cursor is on its grip, where the view doesn't see the cursor).
    float_text: Option<(usize, String, Color32)>,
    float_text_before: Option<(usize, String, Color32)>,
    float_tool: Option<Tool>,

    // Annotations (markup for Claude) and the live state they feed.
    annotations: Vec<Annotation>,
    annot_next: u32,
    annot_shape: Shape,
    annot_ink: Ink,
    annot_stroke: Option<StrokeDraft>,
    annot_version: u64,
    /// Annotation clicked on (Select or Annotate tool); Delete removes it.
    annot_selected: Option<u32>,
    /// Claude's own marks (`kerf send "mark #3 ..."`), lettered A, B, ...
    claude_marks: Vec<ClaudeMark>,
    mark_next: u32,
    /// Marks (Justin's and Claude's) drawn in the views. A view setting,
    /// not saved; the pen and new Claude marks turn it back on.
    show_marks: bool,
    /// The floating Marks palette (shapes, colors, show/clear), opened by the pencil.
    marks_palette: bool,
    /// Bottom center of the pencil button: the palette opens centered under it.
    palette_at: Option<Pos2>,
    /// Put the palette back under the pencil the next time it's drawn (on open).
    palette_reset: bool,
    pane_rects: [Option<Rect>; 4],
    ppp: f32,
    live_key: u64,
    live_written: Instant,
    look_checked: Instant,
    /// Last check for `kerf send` commands (in `App::logic`).
    cmd_checked: Instant,
    shot_pending: bool,
    shot_last: Instant,
    shot_rev: u64,
}

impl KerfApp {
    pub fn new(cc: &eframe::CreationContext, path: Option<PathBuf>) -> anyhow::Result<Self> {
        theme::install(&cc.egui_ctx);
        if RHINO_NAV {
            // Shift + two-finger swipe pans in Perspective; egui would turn
            // it into horizontal-only scrolling.
            cc.egui_ctx.options_mut(|o| o.input_options.horizontal_scroll_modifier = Modifiers::NONE);
        }
        let render_state = cc.wgpu_render_state.clone().ok_or_else(|| anyhow::anyhow!("wgpu is required"))?;
        let renderer = Renderer::new(&render_state.device);
        let mut app = Self {
            render_state,
            renderer,
            doc: Document::new(),
            path: None,
            disk_mtime: None,
            last_disk_check: Instant::now(),
            dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 1,
            crossings: (0, Vec::new()),
            cache: TessCache::default(),
            preview_cache: TessCache::default(),
            render_cache: TessCache::default(),
            edge_pick: None,
            edge_hover: None,
            edge_preview_bad: false,
            pipe_check: None,
            pipe_max: None,
            array_count: 6,
            array_angle: std::f64::consts::TAU,
            array_field_angle: false,
            poly_field_sides: false,
            wrap_curve: false,
            wrap_field_angle: false,
            wrap_angle_set: 0.0,
            poly_live: 0.0,
            bool_group: false,
            prim_field2: false,
            prim_live: [0.0; 2],
            scale_on_factor: false,
            typed_open: false,
            command_id: None,
            command_wanted: false,
            input_box_at: live::ui_settings()["input_box_corner"].as_array().and_then(|a| Some(Pos2::new(a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32))),
            selection: BTreeSet::new(),
            hover: None,
            scene_key: None,
            sil_edges: Vec::new(),
            sil_gen: 0,
            sil_cache: Default::default(),
            drag: None,
            clipboard: Vec::new(),
            clipboard_out: None,
            cameras: ViewKind::ALL.map(Camera::new),
            layout: Layout::Four,
            active: 3,
            modes: [DisplayMode::Wireframe, DisplayMode::Wireframe, DisplayMode::Wireframe, DisplayMode::Shaded],
            show_grid: true,
            show_points: false,
            show_isos: true,
            grid: GridSpec::default(),
            snaps: Snaps::default(),
            frame_keys: [0; 4],
            tool: Tool::Select,
            prim: Prim::Box,
            group_pick: [Tool::Rectangle, Tool::Circle, Tool::Fillet, Tool::Move, Tool::Rotate, Tool::Extrude, Tool::Polyline],
            ops_explode: false,
            ops_tool: None,
            flyout_press_on: None,
            bool_op: BoolOp::Union,
            menu_group: Group::Prim,
            prim_menu: None,
            pick_menu: None,
            select_filter: SelectFilter::All,
            layer_rename: None,
            layer_palette: None,
            layers_open: false,
            layer_rename_focus: false,
            text_dialog: None,
            text_place: None,
            // The font list loads on first use (reading every installed font takes a moment).
            text_last: (String::new(), 5.0),
            text_previews: std::collections::HashMap::new(),
            prim_menu_held: false,
            draft: Draft::default(),
            draft_redo: Vec::new(),
            typed: String::new(),
            cursor: None,
            command_text: String::new(),
            focus_command: false,
            suggest_index: 0,
            message: None,
            fit_pending: false,
            frames: 0,
            trim_preview: None,
            corner_preview: None,
            fillet_size: 1.0,
            chamfer_size: 1.0,
            measure_mode: measure::Mode::Distance,
            measure_pts: Vec::new(),
            measures: Vec::new(),
            measure_hover: None,
            claude_busy: None,
            ghost: None,
            poly_sides: 6,
            poly_size: kerf_core::geom::PolySize::Corner,
            corner_editing: false,
            chamfer_size2: None,
            corner_field2: false,
            corner_drag: None,
            corner_pinned: None,
            corner_tag_pos: None,
            corner_tag_held: false,
            tag_held_before: false,
            float_tag_at: None,
            float_text: None,
            float_text_before: None,
            float_tool: None,
            annotations: Vec::new(),
            annot_next: 1,
            annot_shape: Shape::Free,
            annot_ink: Ink::Red,
            annot_stroke: None,
            annot_version: 0,
            annot_selected: None,
            claude_marks: Vec::new(),
            mark_next: 1,
            show_marks: true,
            marks_palette: false,
            palette_at: None,
            palette_reset: true,
            pane_rects: [None; 4],
            ppp: 2.0,
            live_key: 0,
            live_written: Instant::now(),
            look_checked: Instant::now(),
            cmd_checked: Instant::now(),
            shot_pending: true,
            shot_last: Instant::now(),
            shot_rev: 0,
        };
        let recovered = live::crashed_session().is_some_and(|state| app.recover(&state, path.as_ref()));
        if let (false, Some(p)) = (recovered, path) {
            if p.exists() {
                app.open(p);
            } else {
                app.path = Some(p);
            }
        }
        Ok(app)
    }

    // ---- document ------------------------------------------------------

    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.message = Some(Message { text: text.into(), error, at: Instant::now() });
    }

    fn changed(&mut self) {
        self.revision += 1;
        self.dirty = true;
        self.selection.retain(|id| self.doc.get(*id).is_some());
        self.cache.retain(&self.doc);
    }

    /// Run a command with undo. Solids are built right away so kernel
    /// failures roll back instead of leaving a broken object.
    fn run(&mut self, cmd: Command) -> Option<Outcome> {
        let verb = match &cmd {
            Command::Trim { .. } => "Trimmed",
            Command::Join(_) => "Joined",
            Command::Explode(_) => "Exploded",
            Command::Corner { op: kerf_core::curves::CornerOp::Fillet(_), .. } => "Rounded",
            Command::Corner { .. } => "Chamfered",
            Command::Move { .. } => "Moved",
            Command::Rotate { .. } => "Rotated",
            Command::Scale { .. } => "Scaled",
            Command::Mirror { keep: true, .. } => "Mirrored a copy of",
            Command::Mirror { .. } => "Mirrored",
            Command::Revolve { .. } => "Revolved",
            Command::Boolean { op: BoolOp::Union, .. } => "Unioned",
            Command::Boolean { op: BoolOp::Subtract, .. } => "Subtracted",
            Command::Boolean { .. } => "Intersected",
            Command::MoveGrip { .. } => "Edited",
            Command::Copy { .. } => "Copied",
            Command::AddObjects(_) => "Pasted",
            Command::Extrude { .. } => "Extruded",
            _ => "Changed",
        };
        let before = self.doc.clone();
        match command::apply(cmd, &mut self.doc) {
            Ok(outcome) => {
                if let Outcome::Created(id) = &outcome {
                    let id = *id;
                    let obj = self.doc.get(id).cloned();
                    if let Some(obj) = obj {
                        if let Some(Err(e)) = self.cache.get(&obj) {
                            let e = e.clone();
                            self.doc = before;
                            self.say(format!("Kernel couldn't build that: {e}"), true);
                            return None;
                        }
                        self.say(format!("Created {}", obj.name), false);
                    }
                }
                if let Outcome::Deleted(ids) = &outcome {
                    self.say(format!("Deleted {} object(s)", ids.len()), false);
                }
                if let Outcome::Changed { created, deleted } = &outcome {
                    // What was made: curves, solids, and the parts in any groups.
                    let solid = |id: &ObjectId| matches!(self.doc.get(*id).map(|o| &o.kind), Some(ObjectKind::Solid { .. }));
                    let made_solids = created.iter().filter(|id| solid(id)).count();
                    let made_curves = created.len() - made_solids;
                    let grouped: usize = created
                        .iter()
                        .filter_map(|id| match self.doc.get(*id).map(|o| &o.kind) {
                            Some(ObjectKind::Solid { recipe: kerf_core::SolidRecipe::Group { parts } }) => Some(parts.len()),
                            _ => None,
                        })
                        .sum();
                    let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
                    let msg = match (verb, created.len()) {
                        ("Trimmed", 0) => "Trimmed: curve removed (no crossings)".to_string(),
                        ("Joined", _) if grouped > 0 && made_curves == 0 => format!("Grouped {grouped} solids into one"),
                        ("Joined", _) if grouped > 0 => {
                            format!("Grouped {grouped} solids into one; joined curves into {}", plural(made_curves, "curve", "curves"))
                        }
                        ("Joined", n) => format!("Joined {} curves into {n}", deleted.len()),
                        ("Pasted", n) => format!("Pasted {n} object(s) in place. Drag to move them."),
                        ("Copied", n) => format!("Copied {n} object(s)"),
                        ("Extruded", n) => format!("Extruded {} curve(s) into {n} solid(s)", deleted.len()),
                        ("Exploded", _) if made_curves == 0 => format!("Exploded into {}", plural(made_solids, "solid", "solids")),
                        ("Exploded", _) if made_solids == 0 => format!("Exploded into {}", plural(made_curves, "curve", "curves")),
                        ("Exploded", _) => format!("Exploded into {} and {}", plural(made_solids, "solid", "solids"), plural(made_curves, "curve", "curves")),
                        (v, n) => format!("{v}: {n} curve(s) left"),
                    };
                    self.say(msg, false);
                }
                if let Outcome::Modified(ids) = &outcome {
                    let msg = match verb {
                        "Edited" => "Moved control point".to_string(),
                        v => format!("{v} {} object(s)", ids.len()),
                    };
                    self.say(msg, false);
                }
                self.undo.push(Snap::Doc(before));
                self.redo.clear();
                self.changed();
                Some(outcome)
            }
            Err(e) => {
                self.say(format!("{e:#}"), true);
                None
            }
        }
    }

    fn undo(&mut self) {
        // While drawing, undo takes back the last point instead.
        if !self.draft.points.is_empty() || !self.draft.nodes.is_empty() {
            if let Some(item) = self.draft.pop_item() {
                self.draft_redo.push(item);
                self.say("Removed last point", false);
            }
            return;
        }
        if self.draft.extrude.is_some() {
            self.cancel_draft();
            return;
        }
        match self.undo.pop() {
            Some(Snap::Doc(prev)) => {
                self.redo.push(Snap::Doc(std::mem::replace(&mut self.doc, prev)));
                self.cancel_draft();
                self.changed();
                self.say("Undo", false);
            }
            Some(Snap::Notes(prev)) => {
                self.redo.push(Snap::Notes(std::mem::replace(&mut self.annotations, prev)));
                self.annot_selected = None;
                self.annotations_changed();
                self.say("Undo annotation", false);
            }
            None => {}
        }
    }

    fn redo(&mut self) {
        if let Some(item) = self.draft_redo.pop() {
            self.draft.push_item(item);
            self.say("Restored point", false);
            return;
        }
        match self.redo.pop() {
            Some(Snap::Doc(next)) => {
                self.undo.push(Snap::Doc(std::mem::replace(&mut self.doc, next)));
                self.cancel_draft();
                self.changed();
                self.say("Redo", false);
            }
            Some(Snap::Notes(next)) => {
                self.undo.push(Snap::Notes(std::mem::replace(&mut self.annotations, next)));
                self.annot_selected = None;
                self.annotations_changed();
                self.say("Redo annotation", false);
            }
            None => {}
        }
    }

    /// The views to save with the document: every camera, the layout and
    /// the active view.
    fn saved_views(&self) -> serde_json::Value {
        let layout = match self.layout {
            Layout::Four => serde_json::json!("four"),
            Layout::Single(i) => serde_json::json!({ "single": i }),
        };
        serde_json::json!({ "cameras": self.cameras, "layout": layout, "active": self.active })
    }

    /// Take a document's saved views into the app. False when there are
    /// none (or they don't read), leaving the views as they are.
    fn load_views(&mut self, v: &serde_json::Value) -> bool {
        let Ok(cameras) = serde_json::from_value::<[Camera; 4]>(v["cameras"].clone()) else { return false };
        // Only if each view is the kind it should be.
        if cameras.iter().zip(ViewKind::ALL).any(|(c, k)| c.kind != k) {
            return false;
        }
        self.cameras = cameras;
        self.layout = match v["layout"]["single"].as_u64() {
            Some(i) if i < 4 => Layout::Single(i as usize),
            _ => Layout::Four,
        };
        self.active = v["active"].as_u64().filter(|i| *i < 4).unwrap_or(0) as usize;
        true
    }

    /// After a crash: bring back what was on screen (the document with its
    /// unsaved edits, the markup and the views), keeping a copy of it in
    /// ~/.kerf. If the last launch crashed right after recovering, start
    /// empty instead (the copy is still kept), so a document that crashes
    /// Kerf can't trap it in a loop.
    fn recover(&mut self, state: &serde_json::Value, launch: Option<&PathBuf>) -> bool {
        let live_doc = live::dir().join("document.kerf");
        let Ok(mut doc) = Document::load(&live_doc) else { return false };
        if doc.objects.is_empty() && doc.annotations.is_null() {
            return false;
        }
        let crashed_path = state["document"]["path"].as_str().map(PathBuf::from);
        if launch.is_some() && launch != crashed_path.as_ref() {
            return false;
        }
        let stamp = std::process::Command::new("date")
            .arg("+%Y-%m-%d-%H%M%S")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| (live::now_ms() / 1000).to_string());
        let backup = live::dir().parent().map(|d| d.join(format!("recovered-{stamp}.kerf")));
        if let Some(b) = &backup {
            let _ = std::fs::copy(&live_doc, b);
        }
        let shown = backup.as_ref().and_then(|b| b.file_name()).map(|n| format!("~/.kerf/{}", n.to_string_lossy())).unwrap_or_default();
        // A crash right after the last recovery: don't load it again.
        let crashed_pid = state["pid"].as_u64();
        let again = live::read_json("recovering.json").is_some_and(|r| {
            r["by"].as_u64() == crashed_pid && state["updated_ms"].as_u64().unwrap_or(0).saturating_sub(r["at_ms"].as_u64().unwrap_or(0)) < 60_000
        });
        if again {
            self.say(format!("Crashed right after recovering, so started empty (your work: {shown})"), true);
            return false;
        }
        let _ = live::write_json(
            "recovering.json",
            &serde_json::json!({ "from": crashed_pid, "by": std::process::id(), "at_ms": live::now_ms() as u64 }),
        );
        let views = std::mem::take(&mut doc.views);
        self.load_notes(&mut doc);
        self.doc = doc;
        self.selection.clear();
        self.changed();
        self.dirty = state["document"]["dirty"].as_bool().unwrap_or(true);
        self.disk_mtime = crashed_path.as_ref().and_then(|p| mtime(p));
        self.path = crashed_path;
        self.fit_pending = !self.load_views(&views);
        self.say(format!("Recovered after a crash (copy: {shown})"), false);
        true
    }

    /// Markup to write into the document on save.
    fn saved_notes(&self) -> serde_json::Value {
        annotate::Saved {
            marks: self.annotations.clone(),
            next: self.annot_next,
            claude_marks: self.claude_marks.clone(),
            claude_next: self.mark_next,
        }
        .to_value()
    }

    /// Take a loaded document's markup into the app (replacing what's there).
    fn load_notes(&mut self, doc: &mut Document) {
        let s = annotate::Saved::from_value(&std::mem::take(&mut doc.annotations));
        self.annotations = s.marks;
        self.annot_next = s.next;
        self.claude_marks = s.claude_marks;
        self.mark_next = s.claude_next;
        self.annot_selected = None;
        self.annot_stroke = None;
        self.annot_version += 1;
        self.shot_pending = true;
    }

    fn open(&mut self, p: PathBuf) {
        match Document::load(&p) {
            Ok(mut doc) => {
                let views = std::mem::take(&mut doc.views);
                self.load_notes(&mut doc);
                self.doc = doc;
                self.undo.clear();
                self.redo.clear();
                self.selection.clear();
                self.disk_mtime = mtime(&p);
                self.say(format!("Opened {}", file_name(&p)), false);
                self.path = Some(p);
                self.changed();
                self.dirty = false;
                // The views it was saved with, else fit the model.
                self.fit_pending = !self.load_views(&views);
            }
            Err(e) => self.say(format!("Couldn't open {}: {e:#}", p.display()), true),
        }
    }

    fn save(&mut self, save_as: bool) {
        let path = match (&self.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => match rfd::FileDialog::new().add_filter("Kerf", &["kerf"]).set_file_name("untitled.kerf").save_file() {
                Some(p) => p,
                None => return,
            },
        };
        let mut doc = self.doc.clone();
        doc.annotations = self.saved_notes();
        doc.views = self.saved_views();
        match doc.save(&path) {
            Ok(()) => {
                self.disk_mtime = mtime(&path);
                self.dirty = false;
                self.say(format!("Saved {}", file_name(&path)), false);
                self.path = Some(path);
            }
            Err(e) => self.say(format!("Save failed: {e:#}"), true),
        }
    }

    fn export(&mut self, ext: &str) {
        let name = self.path.as_ref().and_then(|p| p.file_stem()).and_then(|s| s.to_str()).unwrap_or("untitled");
        let Some(out) = rfd::FileDialog::new().add_filter(ext, &[ext]).set_file_name(format!("{name}.{ext}")).save_file()
        else {
            return;
        };
        match kerf_core::kernel::export(&self.doc, &out) {
            Ok(n) => self.say(format!("Exported {n} solid(s) to {}", out.display()), false),
            Err(e) => self.say(format!("Export failed: {e:#}"), true),
        }
    }

    /// Reload when another process (the CLI, Claude) changes the file.
    fn watch_disk(&mut self, ctx: &egui::Context) {
        let Some(path) = self.path.clone() else { return };
        ctx.request_repaint_after(Duration::from_millis(400));
        if self.last_disk_check.elapsed() < Duration::from_millis(350) {
            return;
        }
        self.last_disk_check = Instant::now();
        let now = mtime(&path);
        if now.is_some() && now != self.disk_mtime {
            if self.dirty {
                self.disk_mtime = now;
                self.say("File changed on disk; you have unsaved edits, so it wasn't reloaded", true);
                return;
            }
            match Document::load(&path) {
                Ok(mut doc) => {
                    // Reloading keeps the views as they are.
                    doc.views = serde_json::Value::Null;
                    self.load_notes(&mut doc);
                    self.undo.push(Snap::Doc(std::mem::replace(&mut self.doc, doc)));
                    self.redo.clear();
                    self.disk_mtime = now;
                    self.cancel_draft();
                    self.changed();
                    self.dirty = false;
                    self.say("Reloaded: file changed on disk", false);
                }
                Err(_) => {} // mid-write; try again next tick
            }
        }
    }

    // ---- tools ---------------------------------------------------------

    fn set_tool(&mut self, tool: Tool) {
        if tool == Tool::Text {
            if self.text_last.0.is_empty() {
                self.text_last.0 = kerf_core::text::default_font().map(|f| f.name.clone()).unwrap_or_default();
            }
            self.text_place = None;
            self.text_dialog = Some(TextDialog {
                text: String::new(),
                font: self.text_last.0.clone(),
                height: scene::format_mm(self.text_last.1).trim_end_matches(" mm").to_string(),
                list_open: false,
                search: String::new(),
                focus_text: true,
                focus_search: false,
            });
        } else {
            self.text_dialog = None;
            self.text_place = None;
        }
        // The primitive tool always makes the toolbar's current primitive.
        if tool == Tool::Annotate && !self.show_marks {
            self.show_marks = true;
            self.annot_version += 1;
        }
        // The pen always comes with its palette (N or the pencil).
        for g in [Group::Rect, Group::Edge, Group::Xform, Group::Turn, Group::Sweep, Group::Line] {
            if g.tools().contains(&tool) {
                self.group_pick[g.index()] = tool;
            }
        }
        if tool == Tool::Offset {
            self.ops_tool = Some(tool);
        }
        self.corner_editing = false;
        self.corner_pinned = None;
        self.edge_pick = None;
        self.corner_field2 = false;
        self.edge_hover = None;
        if !matches!(tool, Tool::Fillet | Tool::Chamfer) {
            self.corner_tag_pos = None;
        }
        self.float_tag_at = None;
        if matches!(tool, Tool::Fillet | Tool::Chamfer) {
            self.selection.clear();
        }
        if tool == Tool::Annotate && !self.marks_palette {
            self.marks_palette = true;
            self.palette_reset = true;
        }
        let tool = match tool {
            Tool::Primitive(_) => Tool::Primitive(self.prim),
            Tool::Boolean(_) => Tool::Boolean(self.bool_op),
            t => t,
        };
        if let Tool::Boolean(op) = tool {
            self.tool = tool;
            self.cancel_draft();
            self.start_boolean(op);
            return;
        }
        if tool == Tool::Revolve {
            self.tool = tool;
            self.cancel_draft();
            let selected: Vec<ObjectId> = self.selection.iter().copied().collect();
            self.start_revolve(&selected);
            return;
        }
        if tool == Tool::Scale && self.selection.is_empty() {
            self.say("Select what to scale first, then pick Scale", true);
            return;
        }
        if tool == Tool::Move && self.selection.is_empty() {
            self.say("Select what to move first, then pick Move", true);
            return;
        }
        if tool == Tool::Array && self.selection.is_empty() {
            self.say("Select what to array first, then pick Polar array", true);
            return;
        }
        self.array_field_angle = false;
        self.scale_on_factor = false;
        if tool == Tool::Rotate && self.selection.is_empty() {
            self.say("Select what to rotate first, then pick Rotate", true);
            return;
        }
        if tool == Tool::Mirror && self.selection.is_empty() {
            self.say("Select what to mirror first, then pick Mirror", true);
            return;
        }
        self.tool = tool;
        self.cancel_draft();
        if matches!(tool, Tool::Primitive(p) if p.is_pipe()) {
            // One selected curve skips the pick step.
            let curves: Vec<ObjectId> = self
                .selection
                .iter()
                .copied()
                .filter(|id| matches!(self.doc.get(*id).map(|o| &o.kind), Some(ObjectKind::Curve { .. })))
                .collect();
            if let [one] = curves.as_slice() {
                self.start_pipe(*one);
            }
        }
        if tool == Tool::Wrap {
            // Selected curves: the tube is a circle, else the one lying
            // flattest; the rest are shapes to wrap together.
            let curves: Vec<ObjectId> = self
                .selection
                .iter()
                .copied()
                .filter(|id| matches!(self.doc.get(*id).map(|o| &o.kind), Some(ObjectKind::Curve { .. })))
                .collect();
            // Which of two is the tube: a circle, else the one lying flattest
            // (outlines are usually drawn on the Top plane, drawings standing up).
            let tubeness = |s: &Self, id: &ObjectId| match s.doc.get(*id).map(|o| &o.kind) {
                Some(ObjectKind::Curve { curve: kerf_core::Curve::Circle { .. } }) => 2.0,
                Some(ObjectKind::Curve { curve }) => curve.plane_normal().map_or(0.0, |n| n.z.abs()),
                _ => 0.0,
            };
            // Shapes first, likeliest tube last: picking them in that order,
            // curves in the first one's plane become shapes, and one standing
            // square to them (or a circle) the tube. All in one plane: all
            // shapes, and a click picks the tube.
            let mut order = curves.clone();
            order.sort_by(|a, b| tubeness(self, a).total_cmp(&tubeness(self, b)));
            for id in order {
                self.wrap_pick(id);
            }
        }
        if tool == Tool::Offset {
            // One selected curve skips the pick step.
            let curves: Vec<ObjectId> = self
                .selection
                .iter()
                .copied()
                .filter(|id| matches!(self.doc.get(*id).map(|o| &o.kind), Some(ObjectKind::Curve { .. })))
                .collect();
            if let [one] = curves.as_slice() {
                self.start_offset(*one);
            }
        }
        if tool == Tool::Extrude {
            // Selected closed curves skip the pick step; selected ones inside others become holes.
            let selected: Vec<ObjectId> = self.selection.iter().copied().collect();
            let ids = tools::extrude_set(&self.doc, &selected);
            if !ids.is_empty() {
                match tools::start_extrude(&self.doc, &ids) {
                    Ok(e) => {
                        self.selection = ids.into_iter().collect();
                        self.draft.extrude = Some(e);
                    }
                    Err(msg) => self.say(msg, true),
                }
            }
        }
    }

    /// Pipe along curve `id`: next, the radii.
    fn start_pipe(&mut self, id: ObjectId) {
        let Some(ObjectKind::Curve { curve }) = self.doc.get(id).map(|o| &o.kind) else { return };
        self.draft.targets = vec![id];
        self.draft.profiles = vec![curve.clone()];
        self.draft.pipe_r = [None, None];
        self.draft.pipe_field = 0;
        self.selection = [id].into_iter().collect();
    }

    /// Wrap: the shapes first (curves in the drawing's plane; one around
    /// all the others is a frame), then the tube's outline (a circle, or
    /// any flat closed curve of lines and arcs, standing square to them).
    fn wrap_pick(&mut self, id: ObjectId) {
        let Some(ObjectKind::Curve { curve }) = self.doc.get(id).map(|o| &o.kind) else {
            return self.say("Wrap works with curves: flat shapes, then the tube's outline", true);
        };
        let curve = curve.clone();
        if self.draft.targets.is_empty() {
            self.draft.targets = vec![id];
            self.draft.profiles = vec![curve];
            self.selection = [id].into_iter().collect();
        } else if self.draft.cutters.is_empty() {
            // In the drawing's plane: another shape (or off again); else the tube.
            let drawing = self.draft.profiles[0].plane_normal();
            let same_plane = !matches!(curve, kerf_core::Curve::Circle { .. })
                && match (drawing, curve.plane_normal()) {
                    (Some(a), Some(b)) => a.cross(b).length() < 1e-6,
                    _ => true,
                };
            if let Some(k) = self.draft.targets.iter().position(|t| *t == id) {
                if self.draft.targets.len() > 1 {
                    self.draft.targets.remove(k);
                    self.draft.profiles.remove(k);
                    self.selection.remove(&id);
                }
                return;
            }
            if same_plane {
                self.draft.targets.push(id);
                self.draft.profiles.push(curve);
                self.selection.insert(id);
                let n = self.draft.targets.len();
                return self.say(format!("{n} shapes; pick more, or the tube's outline"), false);
            }
            self.wrap_outline(id);
        }
    }

    /// Wrap: `id` is the tube's outline.
    fn wrap_outline(&mut self, id: ObjectId) {
        let Some(ObjectKind::Curve { curve }) = self.doc.get(id).map(|o| &o.kind) else { return };
        let curve = curve.clone();
        if self.draft.targets.is_empty() || !self.draft.cutters.is_empty() {
            return;
        }
        {
            // A circle's radius, or an outline's equivalent (perimeter / 2π).
            let radius = match &curve {
                kerf_core::Curve::Circle { radius, .. } => *radius,
                c => {
                    use kerf_core::wrap;
                    let o = wrap::outline_axis(c)
                        .ok_or_else(|| "The outline must be a flat closed curve".to_string())
                        .and_then(|axis| {
                            let f0 = wrap::frame_for_circle(DVec3::ZERO, axis, 1.0).ok_or("no plane")?;
                            wrap::Outline::new(c, axis, f0.front, f0.side, 0.0)
                        });
                    match o {
                        Ok(o) => o.perimeter() / std::f64::consts::TAU,
                        Err(e) => return self.say(e, true),
                    }
                }
            };
            self.draft.cutters = vec![id];
            self.draft.profiles.push(curve);
            self.selection.insert(id);
            self.wrap_field_angle = false;
            self.wrap_angle_set = 0.0;
            self.draft.wrap_turn = 0.0;
            if self.draft.dist_set.is_none() {
                self.draft.offset_dist = radius / 4.0;
            }
        }
    }

    fn wrap_depth(&self) -> f64 {
        let typed = if self.wrap_field_angle { None } else { self.typed.trim().num().ok().filter(|v| *v > 0.0) };
        typed.or(self.draft.dist_set).unwrap_or(self.draft.offset_dist)
    }

    /// Where the drawing's left edge lands (radians from the front): typed,
    /// else set, else 0.
    fn wrap_angle(&self) -> f64 {
        let t = self.typed.trim();
        let typed = if self.wrap_field_angle && !t.is_empty() {
            // On an outline the field is a percentage of the way around.
            let pct = self.wrap_on_outline() && !t.ends_with('%') && !t.ends_with('°');
            kerf_core::xform::parse_angle(&if pct { format!("{t}%") } else { t.to_string() }).ok()
        } else {
            None
        };
        typed.unwrap_or(self.wrap_angle_set)
    }

    /// Wrapping onto an outline that isn't a circle (Start is a percentage).
    fn wrap_on_outline(&self) -> bool {
        !self.draft.cutters.is_empty() && self.draft.profiles.last().is_some_and(|c| !matches!(c, kerf_core::Curve::Circle { .. }))
    }

    /// Keep what's typed in the active field before switching or stepping.
    fn commit_wrap_typed(&mut self) {
        if !self.typed.trim().is_empty() {
            if self.wrap_field_angle {
                self.wrap_angle_set = self.wrap_angle();
            } else {
                self.draft.dist_set = Some(self.wrap_depth());
            }
        }
        self.typed.clear();
    }

    fn set_wrap_field(&mut self, angle: bool) {
        self.commit_wrap_typed();
        self.typed_open = false;
        self.wrap_field_angle = angle;
    }

    /// Arrows: depth by 0.5 (Shift 5), angle by 15° (Shift 90°).
    fn step_wrap(&mut self, by: f64) {
        self.commit_wrap_typed();
        let next = |cur: f64, step: f64| if by > 0.0 { ((cur / step + 1e-9).floor() + 1.0) * step } else { ((cur / step - 1e-9).ceil() - 1.0) * step };
        if self.wrap_field_angle && self.wrap_on_outline() {
            // 5% (Shift 25%) of the way around.
            let step = if by.abs() >= 5.0 { 25.0 } else { 5.0 };
            let pct = self.wrap_angle_set / std::f64::consts::TAU * 100.0;
            self.wrap_angle_set = next(pct, step).clamp(-100.0, 100.0) / 100.0 * std::f64::consts::TAU;
        } else if self.wrap_field_angle {
            let step = if by.abs() >= 5.0 { 90.0 } else { 15.0 };
            self.wrap_angle_set = next(self.wrap_angle_set.to_degrees(), step).clamp(-360.0, 360.0).to_radians();
        } else {
            let step = by.abs();
            self.draft.dist_set = Some(next(self.wrap_depth(), step).max(step));
        }
    }

    fn wrap_done(&mut self) {
        let (shapes, Some(&circle)) = (self.draft.targets.clone(), self.draft.cutters.first()) else { return };
        if shapes.is_empty() {
            return;
        }
        let depth = self.wrap_depth();
        let angle = self.wrap_angle();
        self.typed.clear();
        let as_curve = self.wrap_curve;
        self.handle_step(Step::Done(Command::Wrap { shapes, circle, depth: Some(depth), as_curve, angle }));
    }

    fn start_offset(&mut self, id: ObjectId) {
        let Some(ObjectKind::Curve { curve }) = self.doc.get(id).map(|o| &o.kind) else { return };
        self.draft.targets = vec![id];
        self.draft.profiles = vec![curve.clone()];
        self.draft.offset_live = None;
        self.selection = [id].into_iter().collect();
    }

    /// Offset: the distance typed, else the one set, else none (the cursor).
    fn offset_dist(&self) -> Option<f64> {
        self.typed.trim().num().ok().filter(|v| *v > 0.0).or(self.draft.dist_set)
    }

    /// Offset: rebuild the live result for this distance and side.
    fn offset_update(&mut self, dist: f64, toward: DVec3) {
        self.draft.offset_dist = dist;
        self.draft.offset_toward = toward;
        self.draft.offset_live = self.draft.profiles.first().and_then(|c| kerf_core::offset::offset(c, dist, toward).ok());
    }

    /// Offset: arrows step the distance to the next whole step.
    fn step_offset(&mut self, by: f64) {
        let cur = self.offset_dist().unwrap_or(self.draft.offset_dist);
        self.typed.clear();
        let step = by.abs();
        let next = if by > 0.0 { ((cur / step + 1e-9).floor() + 1.0) * step } else { ((cur / step - 1e-9).ceil() - 1.0) * step };
        let next = next.max(step);
        self.draft.dist_set = Some(next);
        self.offset_update(next, self.draft.offset_toward);
    }

    /// Offset: make the curve at the live distance and side.
    fn offset_done(&mut self) {
        if let Some(d) = self.offset_dist() {
            self.offset_update(d, self.draft.offset_toward);
        }
        self.typed.clear();
        let Some(&id) = self.draft.targets.first() else { return };
        if self.draft.offset_live.is_none() {
            return self.say("Can't offset that far on that side", true);
        }
        let (distance, toward) = (self.draft.offset_dist, self.draft.offset_toward);
        self.handle_step(Step::Done(Command::Offset { id, distance, toward }));
    }

    /// Pipe: set the next radius (typed, or the live one) and maybe finish.
    fn pipe_click(&mut self, view: ViewKind) {
        let Tool::Primitive(prim) = self.tool else { return };
        if let Ok(v) = self.typed.trim().num() {
            self.draft.height = v;
        }
        self.check_pipe();
        if let Some((_, max)) = self.pipe_bad().cloned() {
            let hint = max.map(|m| format!(": {} or less fits", trim_num((m * 100.0).floor() / 100.0))).unwrap_or_default();
            return self.say(format!("Too big for that curve{hint}"), true);
        }
        self.typed.clear();
        let step = prim.click(&mut self.draft, DVec3::ZERO, view);
        self.handle_step(step);
    }

    /// Polar array: what's typed (`8`, or `8,90` for count,angle) sets the
    /// live count and spread; nothing typed means the last ones used.
    fn sync_array_draft(&mut self) {
        if self.tool != Tool::Array {
            return;
        }
        let t = self.typed.trim();
        let (mut count, mut angle) = (self.array_count, self.array_angle);
        if let Some((c, a)) = t.split_once(',') {
            // `8,90`: both at once.
            count = c.trim().parse().unwrap_or(0);
            angle = kerf_core::xform::parse_angle(a).ok().filter(|v| v.abs() > 1e-9).unwrap_or(std::f64::consts::TAU);
        } else if !t.is_empty() && self.array_field_angle {
            if let Some(a) = kerf_core::xform::parse_angle(t).ok().filter(|v| v.abs() > 1e-9) {
                angle = a;
            }
        } else if !t.is_empty() {
            count = t.parse().unwrap_or(0);
        }
        self.draft.count = count;
        self.draft.angle = angle;
    }

    /// Polar array: keep what's typed as the working value (before switching
    /// fields or stepping the count).
    fn commit_array_typed(&mut self) {
        self.sync_array_draft();
        if self.draft.count >= 2 {
            self.array_count = self.draft.count;
        }
        self.array_angle = self.draft.angle;
        self.typed.clear();
    }

    /// Arrows step the active field: the count by 1 (Shift: 10), the angle
    /// by 15° (Shift: 90°), between 15° and a full turn.
    fn step_array_field(&mut self, by: i64) {
        self.commit_array_typed();
        if self.array_field_angle {
            let step = if by.abs() >= 10 { 90.0 } else { 15.0 };
            let cur = self.array_angle.to_degrees();
            // The next multiple of the step up or down (37° goes to 45° or 30°).
            let deg = if by > 0 { ((cur / step + 1e-9).floor() + 1.0) * step } else { ((cur / step - 1e-9).ceil() - 1.0) * step };
            self.array_angle = deg.clamp(15.0, 360.0).to_radians();
        } else {
            self.array_count = (self.array_count as i64 + by).clamp(2, 10_000) as usize;
        }
        self.sync_array_draft();
    }

    /// Make `angle` (else the count) the field typing goes to; what was
    /// typed in the other one is kept.
    fn set_array_field(&mut self, angle: bool) {
        self.commit_array_typed();
        self.typed_open = false;
        self.array_field_angle = angle;
        self.sync_array_draft();
    }

    /// What the input box shows for the current tool, if it takes values.
    fn input_spec(&self) -> Option<input_box::Spec> {
        use input_box::{Field, Spec};
        match self.tool {
            Tool::Array if !self.draft.points.is_empty() => {
                let typing = (!self.typed.is_empty() || self.typed_open) && !self.typed.contains(',');
                let count = if typing && !self.array_field_angle { format!("{}▏", self.typed) } else { self.draft.count.to_string() };
                let angle = if typing && self.array_field_angle { format!("{}▏°", self.typed) } else { format!("{}°", trim_num(self.draft.angle.to_degrees())) };
                Some(Spec {
                    title: "Polar array",
                    fields: vec![
                        Field { label: "Copies", value: count, active: !self.array_field_angle, bad: false },
                        Field { label: "Angle", value: angle, active: self.array_field_angle, bad: false },
                    ],
                    chips: vec![],
                    hint: if self.array_field_angle { "↑↓ angle".into() } else { "↑↓ count".into() },
                })
            }
            Tool::Scale if !self.draft.points.is_empty() => {
                let typing = !self.typed.is_empty() || self.typed_open;
                let f = self.draft.factor_set.unwrap_or(self.draft.factor);
                let r = self.scale_ref();
                let on_factor = r.is_none() || self.scale_on_factor;
                let factor = if typing && on_factor { format!("×{}▏", self.typed) } else { format!("×{}", trim_num(f)) };
                let mut fields = Vec::new();
                if let Some(r) = r {
                    let len = if typing && !on_factor { format!("{}▏", self.typed) } else { trim_num(r * f) };
                    fields.push(Field { label: "Length", value: len, active: !on_factor, bad: false });
                }
                fields.push(Field { label: "Factor", value: factor, active: on_factor, bad: false });
                let hint = if r.is_none() { "or click a reference point".into() } else { "↑↓ steps".into() };
                Some(Spec { title: "Scale", fields, chips: vec![], hint })
            }
            Tool::Polygon if self.draft.points.len() == 1 => {
                use kerf_core::geom::PolySize;
                let typing = !self.typed.is_empty() || self.typed_open;
                let sides = if typing && self.poly_field_sides { format!("{}▏", self.typed) } else { self.poly_sides.to_string() };
                let size_now = self.draft.dist_set.unwrap_or(self.poly_live);
                let size = if typing && !self.poly_field_sides { format!("{}▏", self.typed) } else { trim_num((size_now * 1000.0).round() / 1000.0) };
                let label = match self.poly_size {
                    PolySize::Corner => "Corner r",
                    PolySize::Flats => "Across flats",
                    PolySize::Side => "Side",
                };
                Some(Spec {
                    title: "Polygon",
                    fields: vec![
                        Field { label, value: size, active: !self.poly_field_sides, bad: false },
                        Field { label: "Sides", value: sides, active: self.poly_field_sides, bad: false },
                    ],
                    chips: vec![
                        input_box::Chip { label: "corner r", on: self.poly_size == PolySize::Corner },
                        input_box::Chip { label: "across flats", on: self.poly_size == PolySize::Flats },
                        input_box::Chip { label: "side", on: self.poly_size == PolySize::Side },
                    ],
                    hint: "↑↓ steps".into(),
                })
            }
            Tool::Boolean(op) if op != BoolOp::Union => Some(Spec {
                title: op.name(),
                fields: vec![],
                chips: vec![
                    input_box::Chip { label: "separate", on: !self.bool_group },
                    input_box::Chip { label: "group", on: self.bool_group },
                ],
                hint: "pieces that don't touch".into(),
            }),
            Tool::Rectangle if self.draft.points.len() == 1 => {
                let typing = !self.typed.is_empty() || self.typed_open;
                let k = self.prim_field2 as usize;
                let num = |v: f64| trim_num((v * 1000.0).round() / 1000.0);
                let field = |i: usize, label: &'static str| Field {
                    label,
                    value: if typing && i == k { format!("{}▏", self.typed) } else { num(self.draft.dims[i].unwrap_or(self.prim_live[i])) },
                    active: i == k,
                    bad: false,
                };
                Some(Spec { title: "Rectangle", fields: vec![field(0, "Width"), field(1, "Height")], chips: vec![], hint: "Tab switches · 2*pi*10 works".into() })
            }
            Tool::Primitive(p) if !p.is_pipe() && !self.draft.points.is_empty() => {
                let typing = !self.typed.is_empty() || self.typed_open;
                let labels = p.field_labels();
                let set = p.set_values(&self.draft);
                let cur = p.step_field(&self.draft);
                let base = p == Prim::Box && self.draft.points.len() == 1;
                let active = if base { self.prim_field2 as usize } else { cur };
                let num = |v: f64| trim_num((v * 1000.0).round() / 1000.0);
                let fields = labels
                    .iter()
                    .enumerate()
                    .map(|(k, label)| {
                        let now = k == cur || (base && k == 1);
                        let value = if k == active && typing {
                            format!("{}▏", self.typed)
                        } else if now {
                            let v = if base {
                                self.draft.dims[k].unwrap_or(self.prim_live[k])
                            } else if p.stage(&self.draft) == Stage::Height {
                                self.draft.height
                            } else {
                                self.draft.dist_set.unwrap_or(self.prim_live[0])
                            };
                            num(v)
                        } else {
                            set.get(k).copied().flatten().map_or("–".to_string(), num)
                        };
                        Field { label, value, active: k == active, bad: false }
                    })
                    .collect();
                let hint = if base { "Tab: width / depth".into() } else { "↑↓ steps".into() };
                Some(Spec { title: p.name(), fields, chips: vec![], hint })
            }
            Tool::Fillet | Tool::Chamfer => {
                let typing = !self.typed.is_empty() || self.typed_open || self.corner_editing;
                let chamfer = self.tool == Tool::Chamfer;
                let two = chamfer && self.edge_pick.is_some();
                let bad = self.edge_preview_bad || self.corner_preview.as_ref().is_some_and(|c| c.3.is_err());
                let first = if typing && !self.corner_field2 { format!("{}▏", self.typed) } else { trim_num(self.corner_size()) };
                let mut fields = vec![Field { label: if chamfer { "Distance" } else { "Radius" }, value: first, active: !self.corner_field2, bad: bad && !self.corner_field2 }];
                let mut chips = vec![];
                if two {
                    let second = if typing && self.corner_field2 {
                        format!("{}▏", self.typed)
                    } else {
                        self.chamfer_second().map_or("same".to_string(), trim_num)
                    };
                    fields.push(Field { label: "Other side", value: second, active: self.corner_field2, bad: bad && self.corner_field2 });
                    chips.push(input_box::Chip { label: "swap", on: false });
                }
                // Too big for a curve corner: the most it takes.
                let max = self.corner_preview.as_ref().filter(|c| c.3.is_err()).and_then(|(_, id, at, _)| match self.doc.get(*id).map(|o| &o.kind) {
                    Some(ObjectKind::Curve { curve }) => kerf_core::curves::corner_max(curve, *at, chamfer),
                    _ => None,
                });
                let hint = match max {
                    Some(m) => format!("≤{} fits", trim_num((m * 100.0 + 1e-9).floor() / 100.0)),
                    None if bad => "too big".into(),
                    None if self.edge_pick.is_some() => "Enter applies".into(),
                    None => "↑↓ steps".into(),
                };
                Some(Spec { title: if chamfer { "Chamfer" } else { "Fillet" }, fields, chips, hint })
            }
            Tool::Revolve if self.draft.points.len() == 2 => {
                let typing = !self.typed.is_empty() || self.typed_open;
                let value = if typing { format!("{}▏°", self.typed) } else { format!("{}°", trim_num((self.draft.angle.to_degrees() * 10.0).round() / 10.0)) };
                Some(Spec { title: "Revolve", fields: vec![Field { label: "Angle", value, active: true, bad: false }], chips: vec![], hint: "↑↓ 15°".into() })
            }
            Tool::Extrude if self.draft.extrude.is_some() => {
                let typing = !self.typed.is_empty() || self.typed_open;
                let d = self.draft.extrude.as_ref().map_or(0.0, |e| e.distance);
                let value = if typing { format!("{}▏", self.typed) } else { trim_num((d * 1000.0).round() / 1000.0) };
                Some(Spec { title: "Extrude", fields: vec![Field { label: "Distance", value, active: true, bad: false }], chips: vec![], hint: "↑↓ steps".into() })
            }
            Tool::Wrap if !self.draft.cutters.is_empty() => {
                let typing = !self.typed.is_empty() || self.typed_open;
                let depth = if typing && !self.wrap_field_angle { format!("{}▏", self.typed) } else { trim_num((self.wrap_depth() * 1000.0).round() / 1000.0) };
                let outline = self.wrap_on_outline();
                let unit = if outline { "%" } else { "°" };
                let shown = if outline { self.wrap_angle_set / std::f64::consts::TAU * 100.0 } else { self.wrap_angle_set.to_degrees() };
                let angle = if typing && self.wrap_field_angle { format!("{}▏{unit}", self.typed) } else { format!("{}{unit}", trim_num((shown * 1000.0).round() / 1000.0)) };
                let mut fields = vec![];
                // The rolled curve has no depth.
                if !self.wrap_curve {
                    fields.push(Field { label: "Depth", value: depth, active: !self.wrap_field_angle, bad: false });
                }
                fields.push(Field { label: if outline { "Start" } else { "Angle" }, value: angle, active: self.wrap_field_angle || self.wrap_curve, bad: false });
                Some(Spec {
                    title: "Wrap",
                    fields,
                    chips: vec![input_box::Chip { label: "solid", on: !self.wrap_curve }, input_box::Chip { label: "curve", on: self.wrap_curve }],
                    hint: if outline { "Start: how far around the left edge lands, 0% at the front · Tab switches".into() } else { "Angle: where the left edge lands, 0° at the front · Tab switches".into() },
                })
            }
            Tool::Offset if !self.draft.targets.is_empty() => {
                let typing = !self.typed.is_empty() || self.typed_open;
                let value = if typing { format!("{}▏", self.typed) } else { trim_num((self.draft.offset_dist * 1000.0).round() / 1000.0) };
                let bad = self.draft.offset_live.is_none() && self.draft.offset_dist > 0.0;
                let hint = if bad { "too far on that side".into() } else { "↑↓ 0.5".into() };
                Some(Spec { title: "Offset", fields: vec![Field { label: "Distance", value, active: true, bad }], chips: vec![], hint })
            }
            Tool::Move if self.draft.points.len() == 1 => {
                let typing = !self.typed.is_empty() || self.typed_open;
                let d = self.draft.move_delta;
                let value = if typing { format!("{}▏", self.typed) } else { trim_num((d.length() * 1000.0).round() / 1000.0) };
                let r = |v: f64| trim_num((v * 1000.0).round() / 1000.0);
                let hint = format!("dx {}  dy {}  dz {}", r(d.x), r(d.y), r(d.z));
                Some(Spec { title: "Move", fields: vec![Field { label: "Distance", value, active: true, bad: false }], chips: vec![], hint })
            }
            Tool::Rotate if self.draft.points.len() == 2 => {
                let typing = !self.typed.is_empty() || self.typed_open;
                let value = if typing { format!("{}▏°", self.typed) } else { format!("{}°", trim_num((self.draft.angle.to_degrees() * 10.0).round() / 10.0)) };
                Some(Spec { title: "Rotate", fields: vec![Field { label: "Angle", value, active: true, bad: false }], chips: vec![], hint: "↑↓ 15°".into() })
            }
            Tool::Primitive(p) if p.is_pipe() && !self.draft.targets.is_empty() => {
                let closed = self.draft.profiles.first().is_some_and(|c| c.is_closed());
                let (r0, r1) = crate::prims::pipe_radii(&self.draft);
                let typing = !self.typed.is_empty() || self.typed_open;
                let bad = self.pipe_bad().cloned();
                let show = |k: usize, v: f64| {
                    if typing && self.draft.pipe_field == k { format!("{}▏", self.typed) } else { format!("{v:.2}") }
                };
                let field = |label, k: usize, v: f64| Field { label, value: show(k, v), active: self.draft.pipe_field == k, bad: bad.is_some() && self.draft.pipe_field == k };
                let mut fields = vec![field(if closed { "Radius" } else { "Start r" }, 0, r0)];
                if let (false, Some(r1)) = (closed, r1) {
                    fields.push(field("End r", 1, r1));
                }
                let chips = if closed {
                    vec![]
                } else {
                    vec![input_box::Chip { label: "flat ends", on: p == Prim::Pipe }, input_box::Chip { label: "round ends", on: p == Prim::PipeRound }]
                };
                let hint = match bad {
                    Some((_, Some(m))) => format!("≤{} fits", trim_num((m * 100.0).floor() / 100.0)),
                    Some((_, None)) => "too big".into(),
                    None => "↑↓ radius".into(),
                };
                Some(Spec { title: "Pipe", fields, chips, hint })
            }
            _ => None,
        }
    }

    /// The floating input box for the current tool's values: above every
    /// view, staying where it was put; fields take clicks, X cancels.
    fn input_box(&mut self, ctx: &egui::Context) {
        let Some(spec) = self.input_spec() else { return };
        let Some(views) = self.pane_rects.iter().flatten().copied().reduce(|a, b| a.union(b)) else { return };
        let bounds = views.shrink(6.0);
        let anchor = self.input_box_at.unwrap_or(views.left_bottom() + vec2(12.0, -12.0));
        let (ev, moved) = input_box::show(ctx, anchor, bounds, &spec);
        if ev.moved {
            self.input_box_at = Some(moved);
            live::save_ui_setting("input_box_corner", serde_json::json!([moved.x, moved.y]));
        }
        if let Some(k) = ev.field {
            match self.tool {
                Tool::Array => self.set_array_field(k == 1),
                Tool::Primitive(p) if p.is_pipe() => self.set_pipe_field(k),
                // Length comes first once there's a reference point.
                Tool::Scale => self.set_scale_field(self.scale_ref().is_none() || k == 1),
                Tool::Polygon => self.set_poly_field(k == 1),
                Tool::Primitive(p) if !p.is_pipe() => self.set_prim_field(k == 1),
                Tool::Rectangle => self.set_prim_field(k == 1),
                Tool::Fillet | Tool::Chamfer => self.set_corner_field(k == 1),
                Tool::Wrap => self.set_wrap_field(k == 1 || self.wrap_curve),
                _ => {}
            }
        }
        if let (Some(k), Tool::Wrap) = (ev.chip, self.tool) {
            self.commit_wrap_typed();
            self.wrap_curve = k == 1;
            // The curve has no depth: its one field is the angle.
            self.wrap_field_angle = self.wrap_curve || self.wrap_field_angle;
        }
        if let (Some(k), Tool::Boolean(_)) = (ev.chip, self.tool) {
            self.bool_group = k == 1;
        }
        if let (Some(_), Tool::Chamfer) = (ev.chip, self.tool) {
            self.swap_chamfer();
        }
        // Reaching for the box keeps the corner under the cursor picked.
        if ev.hovered && matches!(self.tool, Tool::Fillet | Tool::Chamfer) {
            if let Some((p, id, at, _)) = &self.corner_preview {
                self.corner_pinned = Some((*p, *id, *at));
            }
        }
        if let (Some(k), Tool::Polygon) = (ev.chip, self.tool) {
            self.set_poly_mode(k);
        }
        if let (Some(k), Tool::Primitive(p)) = (ev.chip, self.tool) {
            if p.is_pipe() {
                self.set_pipe_cap(k == 1);
            }
        }
        if ev.close {
            self.cancel_tool();
        }
    }

    /// Esc or the input box's X: drop the operation and go back to Select.
    fn cancel_tool(&mut self) {
        let name = self.tool.name();
        self.typed.clear();
        self.typed_open = false;
        self.set_tool(Tool::Select);
        self.say(format!("{name} cancelled"), false);
    }

    /// The live pipe, if the tool has one.
    fn pipe_recipe(&self) -> Option<kerf_core::SolidRecipe> {
        let Tool::Primitive(p) = self.tool else { return None };
        if !p.is_pipe() {
            return None;
        }
        p.recipe(&self.draft, self.draft.plane.unwrap_or(ViewKind::Top), None)
    }

    /// Would the live pipe build? Checked once per size (a pipe builds in a
    /// few ms); when it wouldn't, find the largest radius that does for the
    /// radius being set, so the tag can say so.
    fn check_pipe(&mut self) {
        let Some(recipe) = self.pipe_recipe() else {
            self.pipe_check = None;
            return;
        };
        let key = serde_json::to_string(&recipe).unwrap_or_default();
        if self.pipe_check.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        let stage_key = format!("{:?}{:?}{}{:?}", self.draft.targets, self.draft.pipe_r, self.draft.pipe_field, self.tool);
        let cached_max = self.pipe_max.as_ref().filter(|(k, _)| *k == stage_key).map(|(_, m)| *m);
        let bad = kerf_core::kernel::build(&recipe).err().map(|e| {
            if let Some(max) = cached_max {
                return (format!("{e:#}"), max);
            }
            let live = self.draft.height.abs();
            let with = |r: f64| {
                let mut d = self.draft.clone();
                d.height = r;
                let Tool::Primitive(p) = self.tool else { return false };
                p.recipe(&d, d.plane.unwrap_or(ViewKind::Top), None).is_some_and(|rc| kerf_core::kernel::build(&rc).is_ok())
            };
            // Bisect between 0 and the live radius, to 0.01.
            let max = if with(live * 0.01) {
                let (mut lo, mut hi) = (live * 0.01, live);
                while hi - lo > 0.005 {
                    let m = (lo + hi) / 2.0;
                    if with(m) { lo = m } else { hi = m }
                }
                Some(lo)
            } else {
                None
            };
            (format!("{e:#}"), max)
        });
        if let Some((_, max)) = &bad {
            self.pipe_max = Some((stage_key, *max));
        }
        self.pipe_check = Some((key, bad));
    }

    fn pipe_bad(&self) -> Option<&(String, Option<f64>)> {
        self.pipe_check.as_ref().and_then(|(_, b)| b.as_ref()).filter(|_| self.pipe_recipe().is_some())
    }

    /// Flat or round ends (the input box's chips), keeping the draft.
    fn set_pipe_cap(&mut self, round: bool) {
        self.prim = if round { Prim::PipeRound } else { Prim::Pipe };
        self.tool = Tool::Primitive(self.prim);
    }

    /// Keep the active pipe field's value (typed, or where the cursor has
    /// it) before moving off it.
    fn commit_pipe_field(&mut self) {
        let f = self.draft.pipe_field;
        if let Some(v) = self.typed.trim().num().ok().filter(|v| *v > 1e-9) {
            self.draft.pipe_r[f] = Some(v);
        } else if self.draft.pipe_r[f].is_none() && self.draft.height > 1e-9 {
            self.draft.pipe_r[f] = Some(self.draft.height);
        }
        self.typed.clear();
    }

    fn set_pipe_field(&mut self, k: usize) {
        let closed = self.draft.profiles.first().is_some_and(|c| c.is_closed());
        if closed || k == self.draft.pipe_field {
            return;
        }
        self.commit_pipe_field();
        self.draft.pipe_field = k;
        if let Some(v) = self.draft.pipe_r[k] {
            self.draft.height = v;
        }
    }

    fn step_pipe_field(&mut self, by: f64) {
        self.commit_pipe_field();
        let f = self.draft.pipe_field;
        let v = self.draft.pipe_r[f].unwrap_or(self.draft.height);
        // Onto the next multiple of the step (1.23 goes to 1.3 or 1.2).
        let next = if by > 0.0 { ((v / by + 1e-9).floor() + 1.0) * by } else { ((v / -by - 1e-9).ceil() - 1.0) * -by };
        let next = (next.max(0.01) * 1000.0).round() / 1000.0;
        self.draft.pipe_r[f] = Some(next);
        self.draft.height = next;
    }

    /// Rotate: arrows step the angle to the next multiple of `by` degrees.
    /// Move: the distance typed, else the one set, else none (the cursor).
    fn move_dist(&self) -> Option<f64> {
        self.typed.trim().num().ok().or(self.draft.dist_set)
    }

    /// Move: arrows step the distance to the next whole step.
    fn step_move(&mut self, by: f64) {
        let cur = self.move_dist().unwrap_or(self.draft.move_delta.length());
        self.typed.clear();
        let step = by.abs();
        let next = if by > 0.0 { ((cur / step + 1e-9).floor() + 1.0) * step } else { ((cur / step - 1e-9).ceil() - 1.0) * step };
        let next = next.max(0.0);
        self.draft.dist_set = Some(next);
        self.draft.move_delta = tools::move_lock(self.draft.move_delta, next, self.draft.plane.unwrap_or(ViewKind::Top));
    }

    /// Move: place the selection at the live offset.
    fn move_done(&mut self) {
        if let Some(d) = self.move_dist() {
            self.draft.move_delta = tools::move_lock(self.draft.move_delta, d, self.draft.plane.unwrap_or(ViewKind::Top));
        }
        self.typed.clear();
        if self.draft.move_delta.length() < 1e-9 {
            self.say("Move away from the base point first (or type a distance)", true);
            return;
        }
        self.handle_step(Step::Done(Command::Move { ids: vec![], delta: self.draft.move_delta }));
    }

    /// Polygon: whatever's typed goes into its field (Sides or Size).
    fn commit_poly_typed(&mut self) {
        let t = std::mem::take(&mut self.typed);
        if t.trim().is_empty() {
            return;
        }
        if self.poly_field_sides {
            if let Ok(n) = t.trim().parse::<usize>() {
                self.poly_sides = n.clamp(3, 64);
                self.draft.sides = self.poly_sides;
            }
        } else if let Ok(v) = t.trim().num() {
            if v > 0.0 {
                self.draft.dist_set = Some(v);
            }
        }
    }

    fn set_poly_field(&mut self, sides: bool) {
        self.commit_poly_typed();
        self.typed_open = false;
        self.poly_field_sides = sides;
    }

    fn set_poly_mode(&mut self, k: usize) {
        use kerf_core::geom::PolySize;
        self.commit_poly_typed();
        self.poly_size = [PolySize::Corner, PolySize::Flats, PolySize::Side][k.min(2)];
        self.draft.poly_size = Some(self.poly_size);
    }

    /// Polygon: arrows step the active field (sides by 1; size to the next 0.5, Shift 5).
    fn step_poly(&mut self, up: bool, big: bool) {
        if self.poly_field_sides {
            let cur = self.typed.trim().parse::<usize>().unwrap_or(self.poly_sides);
            self.typed.clear();
            self.poly_sides = if up { (cur + 1).min(64) } else { cur.saturating_sub(1).max(3) };
            self.draft.sides = self.poly_sides;
            return;
        }
        let cur = self.typed.trim().num().ok().or(self.draft.dist_set).unwrap_or(self.poly_live);
        self.typed.clear();
        let step = if big { 5.0 } else { 0.5 };
        let next = if up { ((cur / step + 1e-9).floor() + 1.0) * step } else { ((cur / step - 1e-9).ceil() - 1.0) * step };
        self.draft.dist_set = Some(next.max(step));
    }

    /// Polygon: place it (Enter, or a click).
    fn poly_place(&mut self, at: Option<DVec3>) {
        self.commit_poly_typed();
        self.draft.sides = self.poly_sides;
        self.draft.poly_size = Some(self.poly_size);
        let view = self.cameras[self.active].kind;
        if let Some(p) = self.typed_target().or(at) {
            let step = tools::add_point(Tool::Polygon, &mut self.draft, p, view, 0.0);
            self.point_placed();
            self.handle_step(step);
        }
    }

    /// Extrude: arrows step the distance to the next whole step (never 0).
    fn step_extrude(&mut self, by: f64) {
        let Some(e) = &self.draft.extrude else { return };
        let cur = self.typed.trim().num().ok().or(self.draft.dist_set).unwrap_or(e.distance);
        self.typed.clear();
        let step = by.abs();
        let mut next = if by > 0.0 { ((cur / step + 1e-9).floor() + 1.0) * step } else { ((cur / step - 1e-9).ceil() - 1.0) * step };
        if next.abs() < 1e-9 {
            next = by;
        }
        self.draft.dist_set = Some(next);
        if let Some(e) = self.draft.extrude.as_mut() {
            e.distance = next;
        }
    }

    /// Extrude: make the solid at the typed, set or live distance.
    fn extrude_done(&mut self) {
        let typed = self.typed.trim().num().ok().filter(|v| v.abs() > 1e-9);
        let d = typed.or(self.draft.dist_set);
        if let (Some(d), Some(e)) = (d, self.draft.extrude.as_mut()) {
            e.distance = d;
        }
        self.typed.clear();
        if self.draft.extrude.as_ref().is_some_and(|e| e.distance.abs() < 1e-9) {
            return self.say("Move to set a distance first (or type one)", true);
        }
        let step = tools::finish(Tool::Extrude, &self.draft);
        self.handle_step(step);
    }

    /// Revolve: the angle typed, else the one set, else a full turn.
    fn revolve_angle(&self) -> f64 {
        let typed = (!self.typed.trim().is_empty()).then(|| kerf_core::xform::parse_angle(&self.typed).ok()).flatten();
        typed.or(self.draft.angle_set).filter(|a| a.abs() > 1e-9).unwrap_or(std::f64::consts::TAU)
    }

    /// Revolve: arrows step the angle by 15° (Shift 90°), between 15° and a full turn.
    fn step_revolve(&mut self, by: f64) {
        let cur = self.revolve_angle().to_degrees();
        self.typed.clear();
        let step = by.abs();
        let next = if by > 0.0 { ((cur / step + 1e-9).floor() + 1.0) * step } else { ((cur / step - 1e-9).ceil() - 1.0) * step };
        let next = next.clamp(step.min(15.0), 360.0);
        self.draft.angle_set = Some(next.to_radians());
        self.draft.angle = next.to_radians();
    }

    /// Revolve: make it at the typed, set or full angle.
    fn revolve_done(&mut self) {
        self.draft.angle = self.revolve_angle();
        self.typed.clear();
        let step = tools::finish(Tool::Revolve, &self.draft);
        self.handle_step(step);
    }

    /// Primitives: the current step's value as text (typed, or set by the
    /// arrows); a box's base is `width,depth`. None: the cursor drives it.
    fn prim_text(&self) -> Option<String> {
        let typed = self.typed.trim();
        if self.wd_base() {
            // `40,20` typed: both at once.
            if typed.contains(',') {
                return Some(typed.to_string());
            }
            let k = self.prim_field2 as usize;
            let get = |f: usize| {
                if f == k && !typed.is_empty() {
                    typed.num().ok().map(f64::abs)
                } else {
                    self.draft.dims[f]
                }
            };
            let (w, d) = (get(0), get(1));
            if w.is_none() && d.is_none() {
                return None;
            }
            return Some(format!("{},{}", w.unwrap_or(self.prim_live[0]), d.unwrap_or(self.prim_live[1])));
        }
        let Tool::Primitive(_) = self.tool else { return None };
        if !typed.is_empty() {
            return Some(typed.to_string());
        }
        self.draft.dist_set.map(|v| format!("{v}"))
    }

    /// Primitives: a box base's typing goes into Width or Depth.
    fn commit_prim_typed(&mut self) {
        if !self.wd_base() {
            return;
        }
        let t = std::mem::take(&mut self.typed);
        if let Some((w, d)) = t.split_once(',') {
            self.draft.dims = [w.trim().num().ok().map(f64::abs), d.trim().num().ok().map(f64::abs)];
        } else if let Ok(v) = t.trim().num() {
            if v.abs() > 1e-9 {
                self.draft.dims[self.prim_field2 as usize] = Some(v.abs());
            }
        }
    }

    fn set_prim_field(&mut self, second: bool) {
        self.commit_prim_typed();
        self.typed_open = false;
        self.prim_field2 = second && self.wd_base();
    }

    /// Primitives: arrows step the current size by 1 (Shift 10); a height
    /// can go negative (it skips 0), sizes stay positive.
    fn step_prim(&mut self, up: bool, big: bool) {
        let base = self.wd_base();
        let height = matches!(self.tool, Tool::Primitive(p) if p.stage(&self.draft) == Stage::Height);
        if !base && !matches!(self.tool, Tool::Primitive(_)) {
            return;
        }
        let k = self.prim_field2 as usize;
        let typed = self.typed.trim().num().ok();
        let cur = if base {
            typed.or(self.draft.dims[k]).unwrap_or(self.prim_live[k])
        } else if height {
            typed.or(self.draft.dist_set).unwrap_or(self.draft.height)
        } else {
            typed.or(self.draft.dist_set).unwrap_or(self.prim_live[0])
        };
        self.typed.clear();
        let step = if big { 10.0 } else { 1.0 };
        let mut next = if up { ((cur / step + 1e-9).floor() + 1.0) * step } else { ((cur / step - 1e-9).ceil() - 1.0) * step };
        if height {
            if next.abs() < 1e-9 {
                next = if up { step } else { -step };
            }
            self.draft.height = next;
        } else {
            next = next.max(step);
        }
        if base {
            self.draft.dims[k] = Some(next);
        } else {
            self.draft.dist_set = Some(next);
        }
    }

    /// Primitives: place the current step (Enter), like a click.
    fn prim_place(&mut self) {
        self.commit_prim_typed();
        if let Tool::Primitive(p) = self.tool {
            if p.stage(&self.draft) != Stage::Height {
                return self.place_at_typed();
            }
            if let Some(v) = self.prim_text().and_then(|t| t.num().ok()).filter(|v| v.abs() > 1e-9) {
                self.draft.height = v;
            }
        }
        self.place_at_typed();
    }

    /// A rectangle's (or a box's) base being sized: Width and Depth fields.
    fn wd_base(&self) -> bool {
        self.draft.points.len() == 1 && matches!(self.tool, Tool::Rectangle | Tool::Primitive(Prim::Box))
    }

    /// Place the next point where what's typed puts it (else the cursor).
    fn place_at_typed(&mut self) {
        let base = match self.tool {
            Tool::Primitive(p) => p.base_center(&self.draft),
            _ => None,
        };
        let at = self.typed_target().or(self.cursor.map(|c| c.1)).or(base);
        let view = self.cameras[self.active].kind;
        if let Some(q) = at {
            let step = tools::add_point(self.tool, &mut self.draft, q, view, 0.0);
            self.point_placed();
            self.typed.clear();
            self.handle_step(step);
        }
    }

    fn step_rotate(&mut self, by: f64) {
        let cur = match kerf_core::xform::parse_angle(&self.typed) {
            Ok(a) if !self.typed.trim().is_empty() => a,
            _ => self.draft.angle,
        }
        .to_degrees();
        self.typed.clear();
        let step = by.abs();
        let next = if by > 0.0 { ((cur / step + 1e-9).floor() + 1.0) * step } else { ((cur / step - 1e-9).ceil() - 1.0) * step };
        self.draft.angle_set = Some(next.to_radians());
        self.draft.angle = next.to_radians();
    }

    /// Enter: make the pipe with what's set (the end follows the start if unset).
    fn pipe_enter(&mut self) {
        let Tool::Primitive(prim) = self.tool else { return };
        if let Ok(v) = self.typed.trim().num() {
            self.draft.height = v;
        } else if self.draft.pipe_field == 1 && self.draft.pipe_r[1].is_none() {
            // An end radius never set: the same as the start.
            if let Some(r0) = self.draft.pipe_r[0] {
                self.draft.height = r0;
            }
        }
        self.check_pipe();
        if let Some((_, max)) = self.pipe_bad().cloned() {
            let hint = max.map(|m| format!(": {} or less fits", trim_num((m * 100.0).floor() / 100.0))).unwrap_or_default();
            return self.say(format!("Too big for that curve{hint}"), true);
        }
        self.typed.clear();
        let step = prim.pipe_done(&self.draft);
        self.handle_step(step);
    }

    fn cancel_draft(&mut self) {
        self.typed_open = false;
        if self.tool == Tool::Text && self.text_place.is_some() {
            self.text_place = None;
            self.tool = Tool::Select;
        }
        self.draft = Draft::default();
        self.draft_redo.clear();
        self.typed.clear();
    }

    /// A point was placed by hand or by typing: the redo trail is stale.
    fn point_placed(&mut self) {
        self.draft_redo.clear();
        self.typed_open = false;
        if matches!(self.tool, Tool::Primitive(p) if !p.is_pipe()) || self.tool == Tool::Rectangle {
            self.draft.dist_set = None;
            self.draft.dims = [None; 2];
            self.prim_field2 = false;
        }
    }

    /// The tool is showing a tag of values being set (not just drawing points).
    fn value_tag_tool(&self) -> bool {
        let n = self.draft.points.len();
        match self.tool {
            Tool::Array | Tool::Scale => n >= 1,
            Tool::Move | Tool::Polygon | Tool::Rectangle => n == 1,
            Tool::Offset => !self.draft.targets.is_empty(),
            Tool::Wrap => !self.draft.cutters.is_empty(),
            Tool::Rotate | Tool::Revolve => n == 2,
            Tool::Primitive(p) if p.is_pipe() => !self.draft.targets.is_empty(),
            Tool::Primitive(_) => !self.draft.points.is_empty(),
            Tool::Extrude => self.draft.extrude.is_some(),
            _ => false,
        }
    }

    /// Tools that take a typed value.
    fn takes_typing(&self) -> bool {
        match self.tool {
            Tool::Polyline | Tool::Curve => true,
            Tool::Rectangle | Tool::Circle => !self.draft.points.is_empty(),
            Tool::Extrude => self.draft.extrude.is_some(),
            Tool::Primitive(p) if p.is_pipe() => !self.draft.targets.is_empty(),
            Tool::Primitive(_) => !self.draft.points.is_empty(),
            Tool::Rotate | Tool::Revolve => self.draft.points.len() == 2,
            Tool::Scale => !self.draft.points.is_empty(),
            Tool::Move => self.draft.points.len() == 1,
            Tool::Offset => !self.draft.targets.is_empty(),
            Tool::Wrap => !self.draft.cutters.is_empty(),
            Tool::Array => !self.draft.points.is_empty(),
            Tool::Polygon | Tool::Ellipse => !self.draft.points.is_empty(),
            Tool::Fillet | Tool::Chamfer => true,
            _ => false,
        }
    }

    /// Where the typed value puts the next point. It constrains the preview
    /// (length toward the cursor, an exact x,y, a rectangle size, a radius);
    /// a click places it. Enter doesn't.
    fn typed_target(&self) -> Option<DVec3> {
        if self.tool == Tool::Polygon && self.draft.points.len() == 1 {
            // The size typed into the Size field, else the one set.
            let text = if !self.poly_field_sides && !self.typed.trim().is_empty() {
                self.typed.clone()
            } else {
                format!("{}", self.draft.dist_set?)
            };
            return tools::typed_point(self.tool, &self.draft, &text, self.cursor.map(|c| c.1), self.cameras[self.active].kind).ok();
        }
        if self.tool == Tool::Rectangle && self.draft.points.len() == 1 {
            let text = self.prim_text()?;
            return tools::typed_point(self.tool, &self.draft, &text, self.cursor.map(|c| c.1), self.cameras[self.active].kind).ok();
        }
        if let Tool::Primitive(p) = self.tool {
            if !p.is_pipe() && !self.draft.points.is_empty() && p.stage(&self.draft) != Stage::Height {
                let text = self.prim_text()?;
                return tools::typed_point(self.tool, &self.draft, &text, self.cursor.map(|c| c.1), self.cameras[self.active].kind).ok();
            }
        }
        if self.typed.trim().is_empty()
            || matches!(self.tool, Tool::Primitive(p) if p.is_pipe())
            || !matches!(self.tool, Tool::Polyline | Tool::Curve | Tool::Rectangle | Tool::Circle | Tool::Primitive(_) | Tool::Polygon | Tool::Ellipse)
        {
            return None;
        }
        tools::typed_point(self.tool, &self.draft, &self.typed, self.cursor.map(|c| c.1), self.cameras[self.active].kind).ok()
    }

    fn handle_step(&mut self, step: Step) {
        // Rotate's command applies to the current selection.
        let step = match step {
            Step::Done(Command::Scale { ids, center, factor }) if ids.is_empty() => {
                Step::Done(Command::Scale { ids: self.selection.iter().copied().collect(), center, factor })
            }
            Step::Done(Command::Move { ids, delta }) if ids.is_empty() => Step::Done(Command::Move { ids: self.selection.iter().copied().collect(), delta }),
            Step::Done(Command::Rotate { ids, center, axis, angle }) if ids.is_empty() => {
                Step::Done(Command::Rotate { ids: self.selection.iter().copied().collect(), center, axis, angle })
            }
            Step::Done(Command::Array { ids, center, axis, count, angle }) if ids.is_empty() => {
                self.array_count = count;
                self.array_angle = angle;
                Step::Done(Command::Array { ids: self.selection.iter().copied().collect(), center, axis, count, angle })
            }
            Step::Done(Command::Mirror { ids, a, b, normal, keep }) if ids.is_empty() => {
                Step::Done(Command::Mirror { ids: self.selection.iter().copied().collect(), a, b, normal, keep })
            }
            s => s,
        };
        match step {
            Step::Continue => {}
            Step::Done(cmd) => {
                let outcome = self.run(cmd);
                self.cancel_draft();
                // Drawing tools are one-shot: hand back to Select with the new
                // object selected (ready to drag, or E to extrude). Trim and
                // Annotate stay on for repeated use. A failed command keeps
                // the tool so you can try again.
                let one_shot =
                    matches!(self.tool, Tool::Polyline | Tool::Circle | Tool::Rectangle | Tool::Curve | Tool::Polygon | Tool::Ellipse | Tool::Extrude | Tool::Primitive(_) | Tool::Rotate | Tool::Revolve | Tool::Mirror | Tool::Boolean(_) | Tool::Scale | Tool::Move | Tool::Offset | Tool::Wrap);
                if let (Tool::Array, Some(outcome)) = (self.tool, &outcome) {
                    // The originals stay selected, with any curve copies added.
                    if let Outcome::Changed { created, .. } = outcome {
                        self.selection.extend(created.iter().copied());
                    }
                    self.tool = Tool::Select;
                } else if let (true, Some(outcome)) = (one_shot, outcome) {
                    match outcome {
                        Outcome::Created(id) => self.selection = [id].into(),
                        Outcome::Changed { created, .. } => self.selection = created.into_iter().collect(),
                        _ => {}
                    }
                    self.tool = Tool::Select;
                }
            }
            Step::Invalid(msg) => self.say(msg, true),
        }
    }

    fn submit_command(&mut self) {
        let text = std::mem::take(&mut self.command_text);
        let t = text.trim();
        if t.is_empty() {
            let step = tools::finish(self.tool, &self.draft);
            self.handle_step(step);
            return;
        }
        let lower = t.to_ascii_lowercase();
        // Typed input for the active tool.
        if self.tool != Tool::Select {
            if let Ok(v) = t.num() {
                if let Some(step) = tools::typed_number(self.tool, &mut self.draft, v) {
                    self.handle_step(step);
                    return;
                }
            }
            if let Ok(p) = command::parse_point(t) {
                let view = self.cameras[self.active].kind;
                let step = tools::add_point(self.tool, &mut self.draft, p, view, 1e-9);
                self.handle_step(step);
                return;
            }
        }
        // A bare word that names a tool starts it (sphere, revolve, union...).
        if let Some(tool) = command_entries().iter().find(|e| e.word == lower).and_then(|e| e.tool) {
            match tool {
                Tool::Primitive(p) => self.prim = p,
                Tool::Boolean(op) => self.bool_op = op,
                _ => {}
            }
            self.set_tool(tool);
            return;
        }
        match lower.as_str() {
            "undo" => return self.undo(),
            "redo" => return self.redo(),
            "join" => return self.join_selection(),
            "explode" => return self.explode_selection(),
            "zoom" | "zoom extents" | "ze" | "fit" => {
                self.fit_pending = true;
                return;
            }
            "save" => return self.save(false),
            _ => {}
        }
        match command::parse(t, &self.doc) {
            Ok(cmd) => {
                self.run(cmd);
            }
            Err(e) => self.say(format!("{e:#}"), true),
        }
    }

    fn selected_curves(&self) -> Vec<ObjectId> {
        self.selection
            .iter()
            .copied()
            .filter(|id| matches!(self.doc.get(*id).map(|o| &o.kind), Some(ObjectKind::Curve { .. })))
            .collect()
    }

    /// Join or Explode the selected curves; the toolbar button then shows it.
    fn run_op(&mut self, explode: bool) {
        self.ops_explode = explode;
        self.ops_tool = None;
        if explode {
            self.explode_selection();
        } else {
            self.join_selection();
        }
    }

    fn join_selection(&mut self) {
        // Curves join end to end; solids group into one object.
        let ids: Vec<ObjectId> = self.selection.iter().copied().collect();
        let solids = ids.iter().filter(|id| matches!(self.doc.get(**id).map(|o| &o.kind), Some(ObjectKind::Solid { .. }))).count();
        if ids.len() - solids < 2 && solids < 2 {
            return self.say("Select two or more curves (or solids, to group them) to join", true);
        }
        if let Some(Outcome::Changed { created, .. }) = self.run(Command::Join(ids)) {
            self.selection = created.into_iter().collect();
        }
    }

    fn explode_selection(&mut self) {
        let mut ids = self.selected_curves();
        // Arrays and grouped booleans split into their pieces.
        ids.extend(self.selection.iter().copied().filter(|id| {
            matches!(
                self.doc.get(*id).map(|o| &o.kind),
                Some(ObjectKind::Solid { recipe: kerf_core::SolidRecipe::Array { .. } | kerf_core::SolidRecipe::Group { .. } | kerf_core::SolidRecipe::Boolean { piece: None, .. } })
            )
        }));
        if ids.is_empty() {
            return self.say("Select curves, an array or a group to explode", true);
        }
        if let Some(Outcome::Changed { created, .. }) = self.run(Command::Explode(ids)) {
            self.selection = created.into_iter().collect();
        }
    }

    fn delete_selection(&mut self) {
        if !self.selection.is_empty() {
            let ids: Vec<_> = self.selection.iter().copied().collect();
            self.run(Command::Delete(ids));
            self.selection.clear();
        }
    }

    // ---- input -----------------------------------------------------------

    fn shortcuts(&mut self, ctx: &egui::Context) {
        // Renaming a layer: its field has the keyboard (Enter saves, Esc
        // cancels), so no shortcuts and no typing into the command box.
        if self.layer_rename.is_some() || self.text_dialog.is_some() {
            return;
        }
        // Only the command box takes keyboard focus. egui's Tab moves focus
        // between widgets (toolbar buttons, tag fields), which would swallow
        // typed values; Tab means something to the tools instead.
        if let Some(f) = ctx.memory(|m| m.focused()) {
            if Some(f) != self.command_id {
                ctx.memory_mut(|m| m.surrender_focus(f));
            }
        }
        let typing = ctx.egui_wants_keyboard_input();
        let has_typed = !self.typed.is_empty();
        let takes_typing = self.takes_typing();
        if !takes_typing {
            self.typed_open = false;
        }
        // Rotate/Revolve angles can be words: pi/2, 1.5rad, 90deg.
        let angle_input = (matches!(self.tool, Tool::Rotate | Tool::Revolve) || (self.tool == Tool::Array && self.array_field_angle) || (self.tool == Tool::Wrap && self.wrap_field_angle)) && takes_typing;
        let cmd = Modifiers::COMMAND;
        let shift_cmd = Modifiers::COMMAND | Modifiers::SHIFT;
        let mut actions: Vec<Box<dyn FnOnce(&mut Self)>> = Vec::new();
        ctx.input_mut(|i| {
            if SHOW_COMMAND_BAR && i.consume_key(cmd, Key::K) {
                actions.push(Box::new(|s| s.focus_command = true));
            }
            if i.consume_key(shift_cmd, Key::Z) {
                actions.push(Box::new(|s| s.redo()));
            }
            if i.consume_key(cmd, Key::Z) {
                actions.push(Box::new(|s| s.undo()));
            }
            if i.consume_key(shift_cmd, Key::S) {
                actions.push(Box::new(|s| s.save(true)));
            }
            if i.consume_key(cmd, Key::S) {
                actions.push(Box::new(|s| s.save(false)));
            }
            if i.consume_key(cmd, Key::O) {
                actions.push(Box::new(|s| {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Kerf", &["kerf"]).pick_file() {
                        s.open(p);
                    }
                }));
            }
            if i.consume_key(cmd, Key::A) && !typing {
                actions.push(Box::new(|s| {
                    s.selection = s.doc.objects.iter().filter(|o| s.select_filter.allows(&o.kind) && s.doc.is_pickable(o)).map(|o| o.id).collect()
                }));
            }
            if typing {
                return;
            }
            for e in &i.events {
                match e {
                    egui::Event::Copy => actions.push(Box::new(|s| s.copy_selection(false))),
                    egui::Event::Cut => actions.push(Box::new(|s| s.copy_selection(true))),
                    egui::Event::Paste(text) => {
                        let text = text.clone();
                        actions.push(Box::new(move |s| s.paste(&text)));
                    }
                    _ => {}
                }
            }
            // A value typed while drawing: digits, '.', '-', ',' go to the
            // cursor readout; Backspace edits it, Enter applies, Esc clears.
            if takes_typing {
                for e in &i.events {
                    if let egui::Event::Text(t) = e {
                        // Values can be calculations (2*pi*10); once a value is
                        // started, letters continue it (pi) instead of opening
                        // the command box.
                        let ok = |c: char| {
                            c.is_ascii_digit()
                                || matches!(c, '.' | '-' | ',' | '+' | '*' | '/' | '(' | ')' | 'π' | ' ')
                                || ((angle_input || has_typed) && c.is_ascii_alphabetic())
                                || (angle_input && c == '°')
                        };
                        if !t.is_empty() && t.chars().all(ok) {
                            let t = t.clone();
                            actions.push(Box::new(move |s| {
                                s.typed.push_str(&t);
                                s.typed_open = false;
                            }));
                        }
                    }
                }
            }
            // Polar array's tag, all its keys in one place (before anything
            // generic can take them): Tab / Shift+Tab switch count <-> angle,
            // typing goes to the active field, Backspace edits it (never
            // closes anything), arrows step the count, Enter places, Esc
            // cancels the whole operation.
            if self.tool == Tool::Array && !self.draft.points.is_empty() {
                if i.consume_key(Modifiers::SHIFT, Key::Tab) || i.consume_key(Modifiers::NONE, Key::Tab) {
                    actions.push(Box::new(|s| s.set_array_field(!s.array_field_angle)));
                }
                // Shift first: a plain arrow match would also take Shift+arrow.
                for (mods, key, by) in [
                    (Modifiers::SHIFT, Key::ArrowUp, 10),
                    (Modifiers::SHIFT, Key::ArrowDown, -10),
                    (Modifiers::NONE, Key::ArrowUp, 1),
                    (Modifiers::NONE, Key::ArrowDown, -1),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_array_field(by)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        s.typed.pop();
                        s.typed_open = s.typed.is_empty();
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| {
                        s.sync_array_draft();
                        s.typed.clear();
                        s.typed_open = false;
                        let step = tools::array_step(&s.draft);
                        s.handle_step(step);
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            // Scale's input box: Factor (and, after a reference point, the
            // reference's new Length). Same keys as the others.
            if self.tool == Tool::Scale && !self.draft.points.is_empty() {
                if i.consume_key(Modifiers::SHIFT, Key::Tab) || i.consume_key(Modifiers::NONE, Key::Tab) {
                    actions.push(Box::new(|s| s.set_scale_field(!s.scale_on_factor)));
                }
                for (mods, key, up, big) in [
                    (Modifiers::SHIFT, Key::ArrowUp, true, true),
                    (Modifiers::SHIFT, Key::ArrowDown, false, true),
                    (Modifiers::NONE, Key::ArrowUp, true, false),
                    (Modifiers::NONE, Key::ArrowDown, false, false),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_scale(up, big)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        if s.typed.pop().is_none() {
                            s.draft.factor_set = None;
                        }
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| s.scale_typed()));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            // Move's input box (one field, the distance): typing locks it
            // (the cursor still aims), arrows step 1 (Shift 10), Backspace
            // edits (on an empty field: back to the cursor), Enter moves,
            // Esc cancels.
            if self.tool == Tool::Move && self.draft.points.len() == 1 {
                i.consume_key(Modifiers::SHIFT, Key::Tab);
                i.consume_key(Modifiers::NONE, Key::Tab);
                for (mods, key, by) in [
                    (Modifiers::SHIFT, Key::ArrowUp, 10.0),
                    (Modifiers::SHIFT, Key::ArrowDown, -10.0),
                    (Modifiers::NONE, Key::ArrowUp, 1.0),
                    (Modifiers::NONE, Key::ArrowDown, -1.0),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_move(by)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        if s.typed.pop().is_none() {
                            s.draft.dist_set = None;
                        }
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| s.move_done()));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            // A primitive's input box: typing goes to the current step's size
            // (a box's base: Tab switches Width / Depth), arrows step it 1
            // (Shift 10), Backspace edits (on an empty field: back to the
            // cursor), Enter places the step, Esc cancels.
            if (matches!(self.tool, Tool::Primitive(p) if !p.is_pipe()) && !self.draft.points.is_empty()) || (self.tool == Tool::Rectangle && self.draft.points.len() == 1) {
                if i.consume_key(Modifiers::SHIFT, Key::Tab) || i.consume_key(Modifiers::NONE, Key::Tab) {
                    actions.push(Box::new(|s| s.set_prim_field(!s.prim_field2)));
                }
                for (mods, key, up, big) in [
                    (Modifiers::SHIFT, Key::ArrowUp, true, true),
                    (Modifiers::SHIFT, Key::ArrowDown, false, true),
                    (Modifiers::NONE, Key::ArrowUp, true, false),
                    (Modifiers::NONE, Key::ArrowDown, false, false),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_prim(up, big)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        if s.typed.pop().is_none() {
                            let k = s.prim_field2 as usize;
                            if s.wd_base() {
                                s.draft.dims[k] = None;
                            } else {
                                s.draft.dist_set = None;
                            }
                        }
                        s.typed_open = s.typed.is_empty();
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| s.prim_place()));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            // Fillet/Chamfer's input box: typing goes to the active size,
            // Tab / Shift+Tab switch to a chamfer's Other side (solid edges),
            // arrows step 0.1 (Shift 1), Backspace edits (on an empty Other
            // side: back to even), Enter applies, Esc cancels.
            if matches!(self.tool, Tool::Fillet | Tool::Chamfer) {
                if i.consume_key(Modifiers::SHIFT, Key::Tab) || i.consume_key(Modifiers::NONE, Key::Tab) {
                    actions.push(Box::new(|s| s.set_corner_field(!s.corner_field2)));
                }
                for (mods, key, up, big) in [
                    (Modifiers::SHIFT, Key::ArrowUp, true, true),
                    (Modifiers::SHIFT, Key::ArrowDown, false, true),
                    (Modifiers::NONE, Key::ArrowUp, true, false),
                    (Modifiers::NONE, Key::ArrowDown, false, false),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_corner(up, big)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        if s.typed.pop().is_none() && s.corner_field2 {
                            s.chamfer_size2 = None;
                        }
                        s.typed_open = s.typed.is_empty();
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| if s.edge_pick.is_some() { s.apply_edges() } else { s.apply_corner() }));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            // Revolve's input box (one field, the angle): typing sets it,
            // arrows step 15° (Shift 90°), Backspace edits (on an empty field:
            // back to a full turn), Enter revolves, Esc cancels.
            if self.tool == Tool::Revolve && self.draft.points.len() == 2 {
                i.consume_key(Modifiers::SHIFT, Key::Tab);
                i.consume_key(Modifiers::NONE, Key::Tab);
                for (mods, key, by) in [
                    (Modifiers::SHIFT, Key::ArrowUp, 90.0),
                    (Modifiers::SHIFT, Key::ArrowDown, -90.0),
                    (Modifiers::NONE, Key::ArrowUp, 15.0),
                    (Modifiers::NONE, Key::ArrowDown, -15.0),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_revolve(by)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        if s.typed.pop().is_none() {
                            s.draft.angle_set = None;
                        }
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| s.revolve_done()));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            // Extrude's input box (one field, the distance): typing locks it,
            // arrows step 1 (Shift 10), Backspace edits (on an empty field:
            // back to the cursor), Enter extrudes, Esc cancels.
            if self.tool == Tool::Extrude && self.draft.extrude.is_some() {
                i.consume_key(Modifiers::SHIFT, Key::Tab);
                i.consume_key(Modifiers::NONE, Key::Tab);
                for (mods, key, by) in [
                    (Modifiers::SHIFT, Key::ArrowUp, 10.0),
                    (Modifiers::SHIFT, Key::ArrowDown, -10.0),
                    (Modifiers::NONE, Key::ArrowUp, 1.0),
                    (Modifiers::NONE, Key::ArrowDown, -1.0),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_extrude(by)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        if s.typed.pop().is_none() {
                            s.draft.dist_set = None;
                        }
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| s.extrude_done()));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            // Polygon's input box: Tab / Shift+Tab switch Sides <-> Size,
            // typing goes to the active one, arrows step it, Backspace edits
            // (on an empty Size: back to the cursor), Enter places, Esc cancels.
            if self.tool == Tool::Polygon && self.draft.points.len() == 1 {
                if i.consume_key(Modifiers::SHIFT, Key::Tab) || i.consume_key(Modifiers::NONE, Key::Tab) {
                    actions.push(Box::new(|s| s.set_poly_field(!s.poly_field_sides)));
                }
                for (mods, key, up, big) in [
                    (Modifiers::SHIFT, Key::ArrowUp, true, true),
                    (Modifiers::SHIFT, Key::ArrowDown, false, true),
                    (Modifiers::NONE, Key::ArrowUp, true, false),
                    (Modifiers::NONE, Key::ArrowDown, false, false),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_poly(up, big)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        if s.typed.pop().is_none() && !s.poly_field_sides {
                            s.draft.dist_set = None;
                        }
                        s.typed_open = s.typed.is_empty();
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| {
                        let at = s.cursor.map(|c| c.1);
                        s.poly_place(at);
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            // Wrap's input box (the depth): typing sets it, arrows step 0.5
            // (Shift 5), Backspace edits, Enter wraps, Esc cancels.
            if self.tool == Tool::Wrap && !self.draft.cutters.is_empty() {
                if i.consume_key(Modifiers::SHIFT, Key::Tab) || i.consume_key(Modifiers::NONE, Key::Tab) {
                    actions.push(Box::new(|s| s.set_wrap_field(!s.wrap_field_angle || s.wrap_curve)));
                }
                // The preview follows the angle as it's typed.
                actions.push(Box::new(|s| s.draft.wrap_turn = s.wrap_angle()));
                for (mods, key, by) in [
                    (Modifiers::SHIFT, Key::ArrowUp, 5.0),
                    (Modifiers::SHIFT, Key::ArrowDown, -5.0),
                    (Modifiers::NONE, Key::ArrowUp, 0.5),
                    (Modifiers::NONE, Key::ArrowDown, -0.5),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_wrap(by)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        if s.typed.pop().is_none() {
                            if s.wrap_field_angle {
                                s.wrap_angle_set = 0.0;
                            } else {
                                s.draft.dist_set = None;
                            }
                        }
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| s.wrap_done()));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            // Offset's input box (one field, the distance): typing locks it
            // (the cursor picks the side), arrows step 0.5 (Shift 5),
            // Backspace edits (on an empty field: back to the cursor), Enter
            // makes it, Esc cancels.
            if self.tool == Tool::Offset && !self.draft.targets.is_empty() {
                i.consume_key(Modifiers::SHIFT, Key::Tab);
                i.consume_key(Modifiers::NONE, Key::Tab);
                for (mods, key, by) in [
                    (Modifiers::SHIFT, Key::ArrowUp, 5.0),
                    (Modifiers::SHIFT, Key::ArrowDown, -5.0),
                    (Modifiers::NONE, Key::ArrowUp, 0.5),
                    (Modifiers::NONE, Key::ArrowDown, -0.5),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_offset(by)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        if s.typed.pop().is_none() {
                            s.draft.dist_set = None;
                        }
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| s.offset_done()));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            // Rotate's input box (one field, the angle): typing sets it,
            // arrows step 15° (Shift 90°), Backspace edits (on an empty field:
            // back to the cursor), Enter rotates, Esc cancels.
            if self.tool == Tool::Rotate && self.draft.points.len() == 2 {
                i.consume_key(Modifiers::SHIFT, Key::Tab);
                i.consume_key(Modifiers::NONE, Key::Tab);
                for (mods, key, by) in [
                    (Modifiers::SHIFT, Key::ArrowUp, 90.0),
                    (Modifiers::SHIFT, Key::ArrowDown, -90.0),
                    (Modifiers::NONE, Key::ArrowUp, 15.0),
                    (Modifiers::NONE, Key::ArrowDown, -15.0),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_rotate(by)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        if s.typed.pop().is_none() {
                            s.draft.angle_set = None;
                        }
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| {
                        if let Ok(a) = kerf_core::xform::parse_angle(&s.typed) {
                            s.draft.angle = a;
                        }
                        s.typed.clear();
                        let step = tools::rotate_step(&s.draft);
                        s.handle_step(step);
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            // Pipe's input box, the same keys as the array's: Tab / Shift+Tab
            // switch start <-> end radius, arrows step the active one (0.1,
            // Shift 1), Backspace edits (on an empty field: let the cursor
            // drive it again), Enter makes the pipe, Esc cancels.
            if matches!(self.tool, Tool::Primitive(p) if p.is_pipe()) && !self.draft.targets.is_empty() {
                if i.consume_key(Modifiers::SHIFT, Key::Tab) || i.consume_key(Modifiers::NONE, Key::Tab) {
                    actions.push(Box::new(|s| s.set_pipe_field(1 - s.draft.pipe_field)));
                }
                for (mods, key, by) in [
                    (Modifiers::SHIFT, Key::ArrowUp, 1.0),
                    (Modifiers::SHIFT, Key::ArrowDown, -1.0),
                    (Modifiers::NONE, Key::ArrowUp, 0.1),
                    (Modifiers::NONE, Key::ArrowDown, -0.1),
                ] {
                    if i.consume_key(mods, key) {
                        actions.push(Box::new(move |s| s.step_pipe_field(by)));
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        if s.typed.pop().is_none() {
                            let f = s.draft.pipe_field;
                            s.draft.pipe_r[f] = None;
                        }
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| s.pipe_enter()));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| s.cancel_tool()));
                }
            }
            if has_typed {
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|s| {
                        s.typed.pop();
                        // Emptied: keep the tag up with an empty field (Esc closes it).
                        s.typed_open = s.typed.is_empty();
                        // Fillet/Chamfer: emptying the entry shows "-", not the old size.
                        if matches!(s.tool, Tool::Fillet | Tool::Chamfer) {
                            s.corner_editing = true;
                        }
                    }));
                }
                // A typed value only constrains the preview; clicking places it.
                // Revolve and Fillet/Chamfer are the exceptions: Enter applies them.
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    actions.push(Box::new(|s| {
                        if matches!(s.tool, Tool::Fillet | Tool::Chamfer) {
                            if s.edge_pick.is_some() { s.apply_edges() } else { s.apply_corner() }
                        } else if s.tool == Tool::Revolve && s.draft.points.len() == 2 {
                            if let Ok(a) = kerf_core::xform::parse_angle(&s.typed) {
                                s.draft.angle = a;
                            }
                            s.typed.clear();
                            let step = tools::finish(s.tool, &s.draft);
                            s.handle_step(step);
                        } else {
                            s.say("Click to place it", false);
                        }
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| {
                        s.typed.clear();
                        s.typed_open = false;
                        s.corner_editing = false;
                        s.corner_drag = None;
                        s.corner_pinned = None;
                    }));
                }
            }
            // A tool showing a value tag: Backspace on its empty field opens
            // it for typing; it never takes back points or deletes things.
            if !has_typed && !self.typed_open && self.value_tag_tool() && i.consume_key(Modifiers::NONE, Key::Backspace) {
                actions.push(Box::new(|s| s.typed_open = true));
            }
            // An entry backspaced to empty: Backspace does nothing more (it
            // mustn't delete the selection), Esc closes the entry only.
            if !has_typed && self.typed_open {
                if i.consume_key(Modifiers::NONE, Key::Backspace) {
                    actions.push(Box::new(|_| {}));
                }
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    actions.push(Box::new(|s| {
                        s.typed_open = false;
                        s.corner_editing = false;
                    }));
                }
            }
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                actions.push(Box::new(|s| {
                    if s.drag.is_some() {
                        s.drag = None;
                    } else if s.tool == Tool::Measure && !s.measure_pts.is_empty() {
                        s.measure_pts.clear();
                    } else if s.tool == Tool::Measure && !s.measures.is_empty() {
                        s.measures.clear();
                        s.annot_version += 1;
                    } else if s.edge_pick.is_some() {
                        s.edge_pick = None;
                        s.typed.clear();
                        s.corner_editing = false;
                    } else if s.corner_drag.is_some() || s.corner_editing || s.corner_pinned.is_some() {
                        s.corner_drag = None;
                        s.corner_pinned = None;
                        s.corner_editing = false;
                        s.typed.clear();
                    } else if s.annot_stroke.is_some() {
                        s.annot_stroke = None;
                    } else if s.annot_selected.is_some() {
                        s.annot_selected = None;
                    } else if !s.draft.is_empty() {
                        s.cancel_draft();
                    } else if s.tool != Tool::Select {
                        s.tool = Tool::Select;
                    } else {
                        s.selection.clear();
                    }
                }));
            }
            if i.consume_key(Modifiers::NONE, Key::Enter) {
                actions.push(Box::new(|s| {
                    if let Tool::Boolean(op) = s.tool {
                        return s.boolean_next(op);
                    }
                    if matches!(s.tool, Tool::Fillet | Tool::Chamfer) {
                        return if s.edge_pick.is_some() { s.apply_edges() } else { s.apply_corner() };
                    }
                    let step = tools::finish(s.tool, &s.draft);
                    s.handle_step(step);
                }));
            }
            // Fillet/Chamfer: Backspace on an empty entry clears the shown size
            // to "-" rather than deleting the selection.
            if matches!(self.tool, Tool::Fillet | Tool::Chamfer) && i.consume_key(Modifiers::NONE, Key::Backspace) {
                actions.push(Box::new(|s| s.corner_editing = true));
            }
            if i.consume_key(Modifiers::NONE, Key::Delete) || i.consume_key(Modifiers::NONE, Key::Backspace) {
                actions.push(Box::new(|s| {
                    // While drawing, Delete takes back the last point.
                    if let Some(id) = s.annot_selected {
                        s.remove_annotation(id);
                    } else if s.tool == Tool::Annotate {
                        if let Some(id) = s.annotations.last().map(|a| a.id) {
                            s.remove_annotation(id);
                        }
                    } else if !s.draft.pop() {
                        s.delete_selection();
                    }
                }));
            }
            // Letter shortcuts are off while a value is being typed (or an
            // angle can be), so `pi/2` doesn't switch tools.
            if has_typed || angle_input {
                return;
            }
            if self.tool == Tool::Measure {
                if i.consume_key(Modifiers::NONE, Key::Tab) {
                    actions.push(Box::new(|s| {
                        s.measure_mode = s.measure_mode.next();
                        s.measure_pts.clear();
                        s.say(format!("Measure {}", s.measure_mode.name()), false);
                    }));
                }
                if i.consume_key(Modifiers::NONE, Key::Backspace) || i.consume_key(Modifiers::NONE, Key::Delete) {
                    actions.push(Box::new(|s| {
                        if s.measure_pts.pop().is_none() {
                            s.measures.pop();
                            s.annot_version += 1;
                        }
                    }));
                }
            }
            if self.tool == Tool::Polygon && self.draft.points.is_empty() {
                if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    actions.push(Box::new(|s| s.poly_sides = (s.poly_sides + 1).min(64)));
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    actions.push(Box::new(|s| s.poly_sides = s.poly_sides.saturating_sub(1).max(3)));
                }
                if i.consume_key(Modifiers::NONE, Key::Tab) {
                    actions.push(Box::new(|s| {
                        use kerf_core::geom::PolySize;
                        s.poly_size = match s.poly_size {
                            PolySize::Corner => PolySize::Flats,
                            PolySize::Flats => PolySize::Side,
                            PolySize::Side => PolySize::Corner,
                        };
                    }));
                }
            }
            // Uneven chamfer on solid edges: Tab swaps which face gets which distance.
            if self.tool == Tool::Chamfer && self.edge_pick.is_some() && i.consume_key(Modifiers::NONE, Key::Tab) {
                actions.push(Box::new(|s| s.swap_chamfer()));
            }
            if self.tool == Tool::Mirror && i.consume_key(Modifiers::NONE, Key::Tab) {
                actions.push(Box::new(|s| s.draft.mirror_delete = !s.draft.mirror_delete));
            }
            // No single-letter shortcuts: typing a letter starts a command
            // in the command box (unless the active field takes letters, like
            // an angle's pi/2), so `rot` + Enter is Rotate.
            if !(takes_typing && (angle_input || has_typed)) {
                for e in &i.events {
                    if let egui::Event::Text(t) = e {
                        if t.chars().next().is_some_and(|c| c.is_alphabetic()) {
                            let t = t.clone();
                            actions.push(Box::new(move |s| {
                                s.command_text = t;
                                s.focus_command = true;
                                s.suggest_index = 0;
                            }));
                            break;
                        }
                    }
                }
            }
        });
        for a in actions {
            a(self);
        }
        if let Some(text) = self.clipboard_out.take() {
            ctx.copy_text(text);
        }
    }

    fn fit_all(&mut self, sizes: &[DVec2; 4]) {
        let b = scene::bounds(&self.doc, &mut self.cache);
        for (i, cam) in self.cameras.iter_mut().enumerate() {
            match b {
                Some((min, max)) => cam.fit(min, max, sizes[i]),
                None => {
                    let kind = cam.kind;
                    *cam = Camera::new(kind);
                }
            }
        }
    }

    // ---- layout ----------------------------------------------------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let bar = ui.max_rect();
        // Empty bar space drags the window (the title bar is hidden).
        let drag = ui.interact(bar, ui.scope_id().with("titlebar"), Sense::click_and_drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            let max = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
        }

        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(86.0); // macOS traffic lights (placed by macos.rs)

            let menu_btn = ui.add(
                egui::Button::new(egui::RichText::new("Kerf").font(FontId::new(12.0, theme::semibold())))
                    .frame(false)
                    .min_size(vec2(0.0, 32.0)),
            );
            egui::Popup::menu(&menu_btn).show(|ui| {
                ui.set_min_width(180.0);
                if ui.button("New").clicked() {
                    self.undo.push(Snap::Doc(std::mem::replace(&mut self.doc, Document::new())));
                    self.load_notes(&mut Document::new());
                    self.path = None;
                    // A new project starts with the default views.
                    self.cameras = ViewKind::ALL.map(Camera::new);
                    self.layout = Layout::Four;
                    self.changed();
                    self.dirty = false;
                }
                if ui.button("Open…            ⌘O").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Kerf", &["kerf"]).pick_file() {
                        self.open(p);
                    }
                }
                if ui.button("Save               ⌘S").clicked() {
                    self.save(false);
                }
                if ui.button("Save As…        ⇧⌘S").clicked() {
                    self.save(true);
                }
                ui.separator();
                if ui.button("Import STEP…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("STEP", &["step", "stp", "STEP", "STP"]).pick_file() {
                        self.import_step(p);
                    }
                }
                if ui.button("Export STEP…").clicked() {
                    self.export("step");
                }
                if ui.button("Export STL…").clicked() {
                    self.export("stl");
                }
            });

            let title = self
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("Untitled")
                .to_string();
            ui.label(egui::RichText::new(title).font(FontId::new(12.0, theme::medium())));
            if self.dirty {
                ui.label(egui::RichText::new("· Edited").color(theme::MUTED));
            }

            // Right cluster, built right to left so it reads:
            // | marks | zoom, isocurves, points, grid, [Wireframe Shaded X-ray]
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(10.0);
                // Display mode of the active pane (each keeps its own), as tall
                // as the 32px buttons.
                let modes = [DisplayMode::Wireframe, DisplayMode::Shaded, DisplayMode::XRay];
                let sel = modes.iter().position(|m| *m == self.modes[self.active]).unwrap_or(1);
                if let Some(i) =
                    widgets::segmented_sized(ui, &[SegItem::Text("Wireframe"), SegItem::Text("Shaded"), SegItem::Text("X-ray")], sel, 28.0)
                {
                    self.modes[self.active] = modes[i];
                }
                ui.add_space(8.0);
                self.layers_button(ui);
                ui.add_space(4.0);
                if SHOW_ORTHO_TOGGLE && IconButton::new(Icon::Ortho, "Ortho: lock to plane axes").active(self.snaps.ortho).show(ui).clicked() {
                    self.snaps.ortho = !self.snaps.ortho;
                }
                if IconButton::new(Icon::Grid, "Show grid").active(self.show_grid).show(ui).clicked() {
                    self.show_grid = !self.show_grid;
                }
                if IconButton::new(Icon::Points, "Control points on selected curves").active(self.show_points).show(ui).clicked() {
                    self.show_points = !self.show_points;
                }
                if IconButton::new(Icon::Isocurves, "Isocurves on curved solids").active(self.show_isos).show(ui).clicked() {
                    self.show_isos = !self.show_isos;
                }
                if IconButton::new(Icon::ZoomExtents, "Zoom extents  F").show(ui).clicked() {
                    self.fit_pending = true;
                }
                widgets::divider(ui);
                // Marks: the pencil opens the floating palette.
                self.annotation_bar(ui);

                // The command box sits just left of the pencil (this cluster
                // lays out right to left), not centered in the gap.
                if SHOW_COMMAND_BAR {
                    ui.add_space(8.0);
                    // Its own scope: the text field inside is placed by hand,
                    // which would otherwise drag the layout cursor into the box.
                    ui.scope(|ui| self.command_box(ui));
                }
                // Claude at work: a pulsing violet dot and what it's doing.
                if let Some(label) = self.claude_busy.clone() {
                    ui.add_space(14.0);
                    let text = if label.is_empty() { "Claude is working".to_string() } else { format!("Claude: {label}") };
                    let text: String = if text.chars().count() > 48 { text.chars().take(47).chain(['…']).collect() } else { text };
                    let galley = ui.painter().layout_no_wrap(text, FontId::proportional(12.0), annotate::CLAUDE_INK);
                    let (r, _) = ui.allocate_exact_size(vec2(galley.size().x + 22.0, 24.0), Sense::hover());
                    let t = ui.input(|i| i.time);
                    let pulse = (0.5 + 0.5 * (t * 4.0).sin()) as f32;
                    let dot = r.left_center() + vec2(6.0, 0.0);
                    ui.painter().circle_filled(dot, 4.0 + 3.0 * pulse, annotate::CLAUDE_INK.gamma_multiply(0.25 * (1.0 - pulse)));
                    ui.painter().circle_filled(dot, 4.0, annotate::CLAUDE_INK);
                    ui.painter().galley(Pos2::new(r.left() + 18.0, r.center().y - galley.size().y / 2.0), galley, annotate::CLAUDE_INK);
                    ui.ctx().request_repaint_after(Duration::from_millis(33));
                }
            });
        });
    }

    /// Outline polylines of `text` in `font` at cap height 1 (baseline at
    /// 0, y up), cached for the font list and the window's preview.
    fn text_preview(&mut self, font: &str, text: &str) -> Option<&Vec<Vec<[f32; 2]>>> {
        let key = (font.to_string(), text.to_string());
        if !self.text_previews.contains_key(&key) {
            if self.text_previews.len() > 4000 {
                self.text_previews.clear();
            }
            let lines = kerf_core::text::find_font(font)
                .and_then(|f| kerf_core::text::text_curves(text, f, 1.0).ok())
                .map(|cs| cs.iter().map(|c| c.sample(0.004).iter().map(|p| [p.x as f32, p.y as f32]).collect()).collect())
                .unwrap_or_default();
            self.text_previews.insert(key.clone(), lines);
        }
        self.text_previews.get(&key).filter(|l| !l.is_empty())
    }

    /// Draw a cached preview in `rect`: cap height `cap` points, baseline at
    /// `base` (left), clipped to the rect.
    /// Drawn as separate segments, like the viewport draws curves: a joined
    /// path gets miter spikes wherever an outline doubles back sharply
    /// (rough display fonts do this constantly), which looked like stray
    /// lines though the curves were fine. Points under 0.4 px apart are
    /// skipped, so busy fonts stay quick.
    fn paint_preview(painter: &egui::Painter, lines: &[Vec<[f32; 2]>], base: Pos2, cap: f32, color: Color32) {
        let stroke = Stroke::new(1.0, color);
        let to = |p: &[f32; 2]| Pos2::new(base.x + p[0] * cap, base.y - p[1] * cap);
        let mut segs = Vec::new();
        for l in lines {
            let Some(first) = l.first() else { continue };
            let mut prev = to(first);
            for p in l.iter().skip(1).chain(std::iter::once(first)) {
                let q = to(p);
                if q.distance(prev) >= 0.4 {
                    segs.push(egui::Shape::line_segment([prev, q], stroke));
                    prev = q;
                }
            }
        }
        painter.extend(segs);
    }

    /// The Text tool's window: font (a searchable list, each font previewing
    /// the text), cap height, the text itself and a large preview. OK lays
    /// the text out and hands it to the cursor to place.
    fn text_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.text_dialog.clone() else { return };
        let mut ok = false;
        let mut cancel = false;
        let mut btn_rect: Option<Rect> = None;
        let mut btn_clicked = false;
        let sample = if d.text.trim().is_empty() { "Abc 123".to_string() } else { d.text.clone() };
        egui::Window::new("Text Tool")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, -40.0))
            .fixed_size(vec2(420.0, 0.0))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                // Font: a button showing the choice, opening the list.
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Font").size(12.0).color(theme::MUTED));
                    // A field-like button: the name left-aligned, a chevron on the right.
                    let (br, b) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                    let fill = if b.hovered() || d.list_open { theme::HOVER } else { theme::FIELD };
                    ui.painter().rect(br, 6, fill, Stroke::new(1.0, theme::BORDER), StrokeKind::Inside);
                    let name: String = if d.font.chars().count() > 40 { d.font.chars().take(39).chain(['…']).collect() } else { d.font.clone() };
                    ui.painter().text(br.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(12.5), theme::TEXT);
                    icons::paint(ui.painter(), Rect::from_center_size(br.right_center() - vec2(14.0, 0.0), vec2(11.0, 11.0)), Icon::Chevron, theme::MUTED, 1.6);
                    if b.clicked() {
                        d.list_open = !d.list_open;
                        // Opening: type to search straight away. Closing: back to the text.
                        d.focus_search = d.list_open;
                        d.focus_text = !d.list_open;
                        btn_clicked = true;
                    }
                    btn_rect = Some(b.rect);
                });
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Height").size(12.0).color(theme::MUTED));
                    ui.add_sized(vec2(70.0, 22.0), egui::TextEdit::singleline(&mut d.height));
                    ui.label(egui::RichText::new("mm (capital letters)").size(11.5).color(theme::MUTED));
                });
                let text_edit = ui.add_sized(vec2(ui.available_width(), 26.0), egui::TextEdit::singleline(&mut d.text).hint_text("Type the text"));
                if d.focus_text {
                    text_edit.request_focus();
                    d.focus_text = false;
                }
                // Large preview of the text in the chosen font, scaled to fit.
                let (pr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 84.0), Sense::hover());
                ui.painter().rect_filled(pr, 6, theme::FIELD);
                if let Some(lines) = self.text_preview(&d.font, &sample).cloned() {
                    let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
                    for p in lines.iter().flatten() {
                        x0 = x0.min(p[0]);
                        x1 = x1.max(p[0]);
                        y0 = y0.min(p[1]);
                        y1 = y1.max(p[1]);
                    }
                    let inner = pr.shrink(12.0);
                    let cap = (inner.width() / (x1 - x0).max(1e-3)).min(inner.height() / (y1 - y0).max(1e-3)).min(48.0);
                    let w = (x1 - x0) * cap;
                    let base = Pos2::new(inner.center().x - w / 2.0 - x0 * cap, inner.center().y + (y1 + y0) / 2.0 * cap);
                    let color = if d.text.trim().is_empty() { theme::DISABLED } else { theme::TEXT };
                    Self::paint_preview(&ui.painter().with_clip_rect(pr), &lines, base, cap, color);
                } else {
                    ui.painter().text(pr.center(), Align2::CENTER_CENTER, "No preview for this font", FontId::proportional(12.0), theme::MUTED);
                }
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let can = !d.text.trim().is_empty();
                        if ui.add_enabled(can, egui::Button::new("  OK  ")).clicked() {
                            ok = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            });
        // The font list: a popup under the Font button, over the window, so
        // the window keeps its size.
        if let (true, Some(br)) = (d.list_open, btn_rect) {
            let area = egui::Area::new(egui::Id::unique("text-fonts")).fixed_pos(br.left_bottom() + vec2(0.0, 4.0)).order(egui::Order::Tooltip).show(ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| {
                    ui.set_width(br.width());
                    let search = ui.add_sized(vec2(br.width(), 22.0), egui::TextEdit::singleline(&mut d.search).hint_text("Search fonts"));
                    if d.focus_search {
                        search.request_focus();
                        d.focus_search = false;
                    }
                    ui.add_space(4.0);
                    let q = d.search.trim().to_lowercase();
                    let list: Vec<&'static kerf_core::text::FontFace> =
                        kerf_core::text::fonts().iter().filter(|f| q.is_empty() || f.name.to_lowercase().contains(&q)).collect();
                    let row_h = 30.0;
                    // A set height (up to 10 rows), not shrink-to-fit: egui's
                    // popup kept the shrunk size after a search, so clearing
                    // it still showed two rows.
                    let list_h = (list.len().max(1) as f32 * row_h).min(300.0);
                    let mut scroll = egui::ScrollArea::vertical();
                    // A new search starts the list from the top.
                    if search.changed() {
                        scroll = scroll.vertical_scroll_offset(0.0);
                    }
                    scroll
                        .id_salt("text-font-list")
                        .min_scrolled_height(list_h)
                        .max_height(list_h)
                        .auto_shrink([false, false])
                        .show_rows(ui, row_h, list.len(), |ui, range| {
                        for f in &list[range] {
                            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                            let on = f.name == d.font;
                            if on {
                                ui.painter().rect_filled(r, 5, theme::ACCENT_SOFT);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(r, 5, theme::HOVER);
                            }
                            let name_w = 150.0;
                            let name: String = if f.name.chars().count() > 22 { f.name.chars().take(21).chain(['…']).collect() } else { f.name.clone() };
                            ui.painter().text(r.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(12.0), theme::TEXT);
                            let clip = Rect::from_min_max(Pos2::new(r.left() + name_w + 8.0, r.top()), r.max);
                            if let Some(lines) = self.text_preview(&f.name, &sample).cloned() {
                                // Right-aligned: its right edge 10 in from the row's.
                                let cap = 14.0;
                                let (x0, x1) = lines.iter().flatten().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
                                let left = r.right() - 10.0 - (x1 - x0) * cap - x0 * cap;
                                let painter = ui.painter().with_clip_rect(clip);
                                Self::paint_preview(&painter, &lines, Pos2::new(left, r.center().y + 7.0), cap, theme::TEXT);
                            }
                            if resp.clicked() {
                                d.font = f.name.clone();
                                d.list_open = false;
                                d.focus_text = true;
                            }
                        }
                    });
                });
            });
            if area.response.clicked_elsewhere() && !btn_clicked {
                d.list_open = false;
                d.focus_text = true;
            }
        }
        let (enter, esc) = ctx.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if esc {
            if d.list_open {
                d.list_open = false;
                d.focus_text = true;
            } else {
                cancel = true;
            }
        }
        if enter && !d.text.trim().is_empty() && !d.list_open {
            ok = true;
        }
        if cancel {
            self.text_dialog = None;
            self.tool = Tool::Select;
            return;
        }
        if ok {
            let height = d.height.trim().num().ok().filter(|h| *h > 0.0);
            let Some(height) = height else {
                self.say("Type a letter height above 0", true);
                self.text_dialog = Some(d);
                return;
            };
            let laid = kerf_core::text::find_font(&d.font).ok_or_else(|| format!("No font called {}", d.font)).and_then(|f| kerf_core::text::text_curves(&d.text, f, height).map_err(|e| e.to_string()));
            match laid {
                Ok(flat) => {
                    self.text_last = (d.font.clone(), height);
                    self.text_place = Some(TextPlace { text: d.text.clone(), font: d.font.clone(), height, flat });
                    self.text_dialog = None;
                }
                Err(e) => {
                    self.say(e, true);
                    self.text_dialog = Some(d);
                }
            }
            return;
        }
        self.text_dialog = Some(d);
    }

    /// Set the text being placed down at the cursor, on the view's plane.
    fn text_click(&mut self, at: Option<DVec3>, view: ViewKind) {
        let (Some(tp), Some(at)) = (self.text_place.clone(), at) else { return };
        let cmd = Command::Text { text: tp.text, font: Some(tp.font), height: tp.height, at, plane: text_plane(view) };
        if let Some(Outcome::Changed { created, .. }) = self.run(cmd) {
            self.selection = created.into_iter().collect();
            self.text_place = None;
            self.tool = Tool::Select;
        }
    }

    /// Bring every solid in a STEP file into the document (one undo step),
    /// selected, named after their parts.
    fn import_step(&mut self, path: std::path::PathBuf) {
        let cmd = Command::Import { path: path.to_string_lossy().to_string() };
        if let Some(Outcome::Changed { created, .. }) = self.run(cmd) {
            let n = created.len();
            self.selection = created.into_iter().collect();
            self.say(format!("Imported {n} solid(s) from {}", path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()), false);
        }
    }

    /// The layers dropdown in the top bar: the current layer's color and
    /// name; the popup lists every layer (color, name, eye, lock, delete),
    /// moves the selection, and makes new ones. Every change is a command,
    /// so it undoes and `kerf send` can do the same.
    fn layers_button(&mut self, ui: &mut egui::Ui) {
        use kerf_core::command::{Command as C, LayerOp, LAYER_COLORS};
        self.doc.ensure_layers();
        let c32 = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
        let current = self.doc.layer(self.doc.current_layer).cloned().unwrap_or_else(|| self.doc.layers[0].clone());
        let label = if current.name.chars().count() > 18 { current.name.chars().take(17).chain(['…']).collect() } else { current.name.clone() };
        let galley = ui.painter().layout_no_wrap(label, FontId::proportional(12.0), theme::TEXT);
        let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 46.0, 28.0), Sense::click());
        let resp = resp.on_hover_text("Layers");
        ui.painter().rect_filled(rect, 7, if resp.hovered() { theme::HOVER } else { theme::SEGMENTED });
        ui.painter().circle_filled(rect.left_center() + vec2(13.0, 0.0), 5.0, c32(current.color));
        ui.painter().galley(Pos2::new(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0), galley, theme::TEXT);
        icons::paint(ui.painter(), Rect::from_center_size(rect.right_center() - vec2(11.0, 0.0), vec2(10.0, 10.0)), Icon::Chevron, theme::MUTED, 1.5);

        let mut cmds: Vec<C> = Vec::new();
        if resp.clicked() {
            self.layers_open = !self.layers_open;
            self.layer_palette = None;
            self.layer_rename = None;
        }
        if !self.layers_open {
            return;
        }
        // Right-aligned under the button, kept on screen.
        const PANEL_W: f32 = 360.0;
        let screen = ui.ctx().content_rect();
        let pos = Pos2::new((rect.right() - PANEL_W - 12.0).clamp(screen.left() + 8.0, screen.right() - PANEL_W - 20.0), rect.bottom() + 6.0);
        let area = egui::Area::new(egui::Id::unique("layers-panel")).fixed_pos(pos).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
          egui::Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| {
            // Dot, name, eye, lock, delete.
            ui.set_min_width(PANEL_W);
            ui.set_max_width(PANEL_W);
            ui.spacing_mut().item_spacing.y = 2.0;
            // The selection: move it to a layer.
            if !self.selection.is_empty() {
                let n = self.selection.len();
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("{n} item{} selected", if n == 1 { "" } else { "s" })).size(12.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::ComboBox::from_id_salt("move-to-layer").selected_text("Move to…").width(150.0).show_ui(ui, |ui| {
                            for l in &self.doc.layers {
                                if ui.selectable_label(false, &l.name).clicked() {
                                    cmds.push(C::Layer(LayerOp::Move { ids: self.selection.iter().copied().collect(), layer: l.id }));
                                }
                            }
                        });
                    });
                });
                ui.separator();
            }
            let many = self.doc.layers.len() > 1;
            for l in self.doc.layers.clone() {
                let is_current = l.id == self.doc.current_layer;
                let (row, row_resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                if is_current {
                    ui.painter().rect_filled(row, 6, theme::ACCENT_SOFT);
                } else if row_resp.hovered() {
                    ui.painter().rect_filled(row, 6, theme::HOVER);
                }
                let mut x = row.left() + 6.0;
                let mut place = |w: f32| {
                    let r = Rect::from_min_size(Pos2::new(x, row.top() + 2.0), vec2(w, 24.0));
                    x += w + 2.0;
                    r
                };
                // Color dot: opens the swatches under the row.
                let dot = place(22.0);
                let dot_resp = ui.interact(dot, ui.scope_id().with(("layer-dot", l.id)), Sense::click()).on_hover_text("Color");
                ui.painter().circle_filled(dot.center(), 6.0, c32(l.color));
                if dot_resp.clicked() {
                    self.layer_palette = if self.layer_palette == Some(l.id) { None } else { Some(l.id) };
                }
                // Name, or the rename field.
                let right_w = 3.0 * 26.0;
                let name_rect = Rect::from_min_max(Pos2::new(x, row.top() + 2.0), Pos2::new(row.right() - right_w - 6.0, row.bottom() - 2.0));
                match &mut self.layer_rename {
                    Some((id, text)) if *id == l.id => {
                        // No box: the text edits in place, where the name sits.
                        // A child ui on the name's rect, so the row (already
                        // allocated at 28) keeps its height: `ui.put` would
                        // advance the layout and make the rows jump.
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(name_rect));
                        let edit = child.add(
                            egui::TextEdit::singleline(text)
                                .font(FontId::proportional(12.0))
                                .frame(egui::Frame::NONE)
                                .margin(egui::Margin::ZERO)
                                .align(Align2::LEFT_CENTER)
                                .min_size(name_rect.size())
                                .desired_width(name_rect.width())
                                .text_color(theme::TEXT),
                        );
                        if self.layer_rename_focus {
                            edit.request_focus();
                            self.layer_rename_focus = false;
                        }
                        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
                        if enter || esc || edit.lost_focus() {
                            // Enter (or clicking away) saves; Esc keeps the old name.
                            if !esc && !text.trim().is_empty() && text.trim() != l.name {
                                cmds.push(C::Layer(LayerOp::Rename { layer: l.id, name: text.trim().to_string() }));
                            }
                            edit.surrender_focus();
                            self.layer_rename = None;
                        }
                    }
                    _ => {
                        let color = if l.visible { theme::TEXT } else { theme::MUTED };
                        let font = if is_current { FontId::new(12.0, theme::medium()) } else { FontId::proportional(12.0) };
                        ui.painter().text(name_rect.left_center(), Align2::LEFT_CENTER, &l.name, font, color);
                        let name_resp = ui.interact(name_rect, ui.scope_id().with(("layer-name", l.id)), Sense::click());
                        if name_resp.double_clicked() {
                            self.layer_rename = Some((l.id, l.name.clone()));
                            self.layer_rename_focus = true;
                        } else if name_resp.clicked() && !is_current {
                            cmds.push(C::Layer(LayerOp::Current { layer: l.id }));
                        }
                        name_resp.on_hover_text(if is_current { "Current layer. Double-click to rename" } else { "Click to make current. Double-click to rename" });
                    }
                }
                // Eye, lock, delete.
                let icon_btn = |slot: usize, icon: Icon, tip: &str, enabled: bool| -> bool {
                    let r = Rect::from_center_size(Pos2::new(row.right() - 6.0 - 13.0 - 26.0 * (2 - slot) as f32, row.center().y), vec2(24.0, 24.0));
                    let resp = ui.interact(r, ui.scope_id().with(("layer-btn", l.id, slot)), if enabled { Sense::click() } else { Sense::hover() }).on_hover_text(tip);
                    if resp.hovered() && enabled {
                        ui.painter().rect_filled(r, 5, theme::BORDER);
                    }
                    icons::paint(ui.painter(), r.shrink(5.0), icon, if enabled { theme::TEXT } else { theme::DISABLED }, 1.5);
                    resp.clicked()
                };
                if icon_btn(0, if l.visible { Icon::Eye } else { Icon::EyeOff }, if l.visible { "Hide" } else { "Show" }, true) {
                    cmds.push(C::Layer(LayerOp::Show { layer: l.id, on: !l.visible }));
                }
                if icon_btn(1, if l.locked { Icon::Lock } else { Icon::Unlock }, if l.locked { "Unlock" } else { "Lock" }, true) {
                    cmds.push(C::Layer(LayerOp::Lock { layer: l.id, on: !l.locked }));
                }
                if icon_btn(2, Icon::Trash, if many { "Delete (its objects move to the layer above)" } else { "A document keeps at least one layer" }, many) {
                    cmds.push(C::Layer(LayerOp::Delete { layer: l.id }));
                }
                if row_resp.clicked() && !is_current {
                    cmds.push(C::Layer(LayerOp::Current { layer: l.id }));
                }
                // The palette, under its row.
                if self.layer_palette == Some(l.id) {
                    ui.horizontal(|ui| {
                        ui.add_space(30.0);
                        for (name, c) in LAYER_COLORS {
                            let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                            ui.painter().circle_filled(r.center(), 7.0, c32(c));
                            if c == l.color {
                                ui.painter().circle_stroke(r.center(), 9.5, Stroke::new(1.5, theme::ACCENT));
                            }
                            if resp.on_hover_text(name).clicked() {
                                cmds.push(C::Layer(LayerOp::Color { layer: l.id, color: c }));
                                self.layer_palette = None;
                            }
                        }
                    });
                }
            }
            ui.separator();
            if ui.button("+ New layer").clicked() {
                let mut k = self.doc.layers.len() + 1;
                while self.doc.layers.iter().any(|l| l.name.eq_ignore_ascii_case(&format!("Layer {k}"))) {
                    k += 1;
                }
                cmds.push(C::Layer(LayerOp::New { name: format!("Layer {k}") }));
            }
          });
        });
        // Closes on a click outside it (not the button, which toggles it) or
        // Esc (unless that Esc is cancelling a rename).
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if (area.response.clicked_elsewhere() && !resp.clicked()) || (esc && self.layer_rename.is_none()) {
            self.layers_open = false;
            self.layer_palette = None;
        }
        // The name and its row can both report one click.
        cmds.dedup();
        let made_layer = cmds.iter().any(|c| matches!(c, C::Layer(LayerOp::New { .. })));
        for c in cmds {
            self.run(c);
        }
        // A new layer opens for naming straight away.
        if made_layer {
            if let Some(l) = self.doc.layers.last() {
                self.layer_rename = Some((l.id, l.name.clone()));
                self.layer_rename_focus = true;
            }
        }
    }

    fn command_box(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width().min(340.0);
        let (rect, _) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
        ui.painter().rect_filled(rect, 7, theme::FIELD);
        let icon_rect = Rect::from_center_size(rect.left_center() + vec2(17.0, 0.0), vec2(14.0, 14.0));
        icons::paint(ui.painter(), icon_rect, Icon::Search, theme::MUTED, 2.0);

        let chip_w = 26.0;
        let chip = Rect::from_min_size(rect.right_center() + vec2(-chip_w - 10.0, -9.0), vec2(chip_w, 18.0));
        ui.painter().rect_stroke(chip, 4, Stroke::new(1.0, theme::BORDER_STRONG), StrokeKind::Inside);
        ui.painter().text(chip.center(), Align2::CENTER_CENTER, "⌘K", FontId::proportional(11.0), theme::MUTED);

        let edit_rect = Rect::from_min_max(rect.min + vec2(32.0, 0.0), Pos2::new(chip.min.x - 6.0, rect.max.y));
        let id = ui.scope_id().with("command");
        self.command_id = Some(id);
        // Suggestions for the word being typed (before any arguments).
        let focused = ui.memory(|m| m.has_focus(id));
        let word = self.command_text.trim_start().to_ascii_lowercase();
        let suggestions: Vec<&'static CommandEntry> = if focused && !word.is_empty() && !word.contains(' ') {
            suggest(&word)
        } else {
            Vec::new()
        };
        if self.suggest_index >= suggestions.len() {
            self.suggest_index = 0;
        }
        let mut picked: Option<&'static CommandEntry> = None;
        if !suggestions.is_empty() {
            ui.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    self.suggest_index = (self.suggest_index + 1) % suggestions.len();
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    self.suggest_index = (self.suggest_index + suggestions.len() - 1) % suggestions.len();
                }
                if i.consume_key(Modifiers::NONE, Key::Tab) {
                    picked = Some(suggestions[self.suggest_index]);
                }
                // Enter on a partial word takes the highlighted suggestion: a
                // tool starts, a command waits for its arguments.
                let e = suggestions[self.suggest_index];
                if e.word != word && i.key_pressed(Key::Enter) {
                    if e.tool.is_some() || e.usage.is_empty() {
                        self.command_text = e.word.to_string();
                    } else {
                        i.consume_key(Modifiers::NONE, Key::Enter);
                        picked = Some(e);
                    }
                }
            });
        }
        let resp = ui.put(
            edit_rect,
            egui::TextEdit::singleline(&mut self.command_text)
                .id(id)
                .frame(egui::Frame::NONE)
                .hint_text(egui::RichText::new("Type a command").color(theme::MUTED))
                .align(Align2::LEFT_CENTER)
                .margin(egui::Margin::ZERO),
        );
        // Focus only by a click or ⌘K, never by egui's Tab (Tab belongs to
        // the tools: typing after it must reach the tool's tag).
        let pointer = ui.input(|i| i.pointer.any_pressed() || i.pointer.any_down());
        if resp.clicked() || self.focus_command {
            self.command_wanted = true;
        }
        if resp.gained_focus() && !self.command_wanted && !pointer {
            resp.surrender_focus();
        }
        if resp.lost_focus() {
            self.command_wanted = false;
        }
        if self.focus_command {
            resp.request_focus();
            // Put the caret after any seeded text.
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                let end = egui::text::CCursor::new(self.command_text.chars().count());
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(ui.ctx(), id);
            }
            self.focus_command = false;
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            let before = self.tool;
            self.submit_command();
            // Stay in the box for more commands, unless a tool just started
            // (then keys go to it: typed lengths, Esc...).
            if self.tool == before {
                self.command_wanted = true;
                resp.request_focus();
            }
        }
        if resp.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.command_text.clear();
            resp.surrender_focus();
        }

        // The suggestion list: name, what it does, and the typed form.
        if !suggestions.is_empty() {
            egui::Area::new(id.with("suggest"))
                .fixed_pos(rect.left_bottom() + vec2(0.0, 4.0))
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).fill(theme::BG).inner_margin(4).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        let w = width.max(380.0) - 8.0;
                        for (k, e) in suggestions.iter().enumerate() {
                            let h = if e.usage.is_empty() { 24.0 } else { 36.0 };
                            let (row, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
                            let on = k == self.suggest_index;
                            if on || resp.hovered() {
                                ui.painter().rect_filled(row, 5, if on { theme::ACCENT_SOFT } else { theme::HOVER });
                            }
                            let p = ui.painter();
                            p.text(row.left_top() + vec2(10.0, 5.0), Align2::LEFT_TOP, e.word, FontId::new(12.5, theme::semibold()), theme::TEXT);
                            p.text(row.left_top() + vec2(110.0, 5.0), Align2::LEFT_TOP, e.what, FontId::proportional(12.0), theme::MUTED);
                            if !e.usage.is_empty() {
                                p.text(row.left_top() + vec2(10.0, 21.0), Align2::LEFT_TOP, e.usage, FontId::monospace(10.5), theme::MUTED);
                            }
                            if resp.clicked() {
                                picked = Some(*e);
                            }
                        }
                    });
                });
        }
        // Picking fills the word; a tool name with nothing else to type starts it.
        if let Some(e) = picked {
            self.suggest_index = 0;
            if e.tool.is_some() && e.usage.is_empty() {
                self.command_text = e.word.to_string();
                self.submit_command();
            } else {
                self.command_text = format!("{} ", e.word);
                self.focus_command = true;
            }
        }
    }

    fn left_bar(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(8.0);
            let tool_btn = |s: &mut Self, ui: &mut egui::Ui, tool: Tool| {
                let tip = tool.name().to_string();
                if IconButton::new(tool.icon(), tip).tool().strong(s.tool == tool).show(ui).clicked() {
                    s.set_tool(tool);
                }
            };
            tool_btn(self, ui, Tool::Select);
            widgets::hdivider(ui);
            self.flyout_button(ui, Group::Line);
            self.flyout_button(ui, Group::Rect);
            tool_btn(self, ui, Tool::Text);
            self.primitive_button(ui);
            self.flyout_button(ui, Group::Edge);
            widgets::hdivider(ui);
            tool_btn(self, ui, Tool::Trim);
            self.flyout_button(ui, Group::Ops);
            widgets::hdivider(ui);
            self.flyout_button(ui, Group::Xform);
            self.flyout_button(ui, Group::Turn);
            widgets::hdivider(ui);
            self.flyout_button(ui, Group::Sweep);
            widgets::hdivider(ui);
            self.flyout_button(ui, Group::Bool);
            widgets::hdivider(ui);
            tool_btn(self, ui, Tool::Measure);
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(6.0);
                // Fixed-width slot with padded numbers, so the snap chips beside
                // it never shift as digits and signs change.
                let font = FontId::monospace(11.5);
                let coords = match self.cursor {
                    Some((_, p, _)) => format!("x {:>9.3}  y {:>9.3}  z {:>9.3}", p.x, p.y, p.z),
                    None => format!("x {:>9}  y {:>9}  z {:>9}", "–", "–", "–"),
                };
                let widest = ui.painter().layout_no_wrap("x -9999.999  y -9999.999  z -9999.999".into(), font.clone(), theme::MUTED);
                let (slot, _) = ui.allocate_exact_size(vec2(widest.size().x, 18.0), Sense::hover());
                ui.painter().text(slot.right_center(), Align2::RIGHT_CENTER, coords, font, theme::MUTED);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    // Right-to-left, so in reverse visual order.
                    // What Select picks; lit when it's narrowed from All.
                    let sel_label = format!("Select {}", self.select_filter.name());
                    let sel_chip = widgets::chip_response(ui, &sel_label, self.select_filter != SelectFilter::All, true)
                        .on_hover_text("What the Select tool picks (clicks, box selection, ⌘A)");
                    egui::Popup::menu(&sel_chip).show(|ui| {
                        ui.set_min_width(150.0);
                        for f in SelectFilter::ALL {
                            if ui.selectable_label(self.select_filter == f, f.name()).clicked() {
                                self.select_filter = f;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    // Shows the grid spacing; click for snap on/off and spacing.
                    let label = format!("Grid {}", if self.grid.adaptive { "auto".to_string() } else { scene::format_mm(self.grid.minor) });
                    let chip = widgets::chip_response(ui, &label, self.snaps.grid, true).on_hover_text("Grid spacing and snap");
                    egui::Popup::menu(&chip).show(|ui| {
                        ui.set_min_width(170.0);
                        ui.checkbox(&mut self.snaps.grid, "Snap to grid");
                        ui.separator();
                        for v in [0.1, 0.5, 1.0, 5.0, 10.0] {
                            let on = !self.grid.adaptive && (self.grid.minor - v).abs() < 1e-9;
                            if ui.selectable_label(on, format!("{} lines", scene::format_mm(v))).clicked() {
                                self.grid = GridSpec { minor: v, adaptive: false };
                            }
                        }
                        if ui.selectable_label(self.grid.adaptive, "Adaptive (rescales with zoom)").clicked() {
                            self.grid.adaptive = true;
                        }
                    });
                    // Object snaps live here only; hold ⌥ while placing a point to skip them.
                    let tip = "Object snap. Hold ⌥ to ignore object snaps for a click";
                    if widgets::chip_response(ui, "Int", self.snaps.int, true).on_hover_text("Where curves cross. Hold ⌥ to ignore object snaps for a click").clicked() {
                        self.snaps.int = !self.snaps.int;
                    }
                    if widgets::chip_response(ui, "Cen", self.snaps.cen, true).on_hover_text(tip).clicked() {
                        self.snaps.cen = !self.snaps.cen;
                    }
                    if widgets::chip_response(ui, "Mid", self.snaps.mid, true).on_hover_text(tip).clicked() {
                        self.snaps.mid = !self.snaps.mid;
                    }
                    if widgets::chip_response(ui, "End", self.snaps.end, true).on_hover_text(tip).clicked() {
                        self.snaps.end = !self.snaps.end;
                    }
                });
                // The tool and its prompt fill what's left, cut short with an
                // ellipsis before they reach the snap chips.
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(self.tool.name()).font(FontId::new(11.5, theme::medium())));
                    let fresh = self.message.as_ref().filter(|m| m.at.elapsed() < Duration::from_secs(if m.error { 8 } else { 3 }));
                    match fresh {
                        Some(m) => {
                            let color = if m.error { theme::ERROR } else { theme::MUTED };
                            ui.add(egui::Label::new(egui::RichText::new(&m.text).size(11.5).color(color)).truncate());
                            ui.ctx().request_repaint_after(Duration::from_millis(500));
                        }
                        None => {
                            // Picking solid edges: how many, and what's next.
                            let prompt = match (&self.edge_pick, self.tool) {
                                _ if self.pipe_bad().is_some() => {
                                    let (why, _) = self.pipe_bad().unwrap();
                                    why.clone()
                                }
                                (Some(_), Tool::Fillet | Tool::Chamfer) if self.edge_preview_bad => {
                                    let what = if self.tool == Tool::Chamfer { "distance" } else { "radius" };
                                    format!("Too big for those edges: type a smaller {what}")
                                }
                                (Some((_, e)), Tool::Fillet | Tool::Chamfer) => {
                                    let what = if self.tool == Tool::Chamfer { "distance" } else { "radius" };
                                    format!(
                                        "{} edge{} picked. Click more to add or remove, type a {what}, Enter to apply, Esc to clear",
                                        e.len(),
                                        if e.len() == 1 { "" } else { "s" }
                                    )
                                }
                                _ => tools::prompt(self.tool, &self.draft).to_string(),
                            };
                            ui.add(egui::Label::new(egui::RichText::new(prompt).size(11.5).color(theme::MUTED)).truncate());
                        }
                    }
                });
            });
        });
    }

    fn panes(&mut self, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0, theme::DIVIDER);
        let gap = 4.0;
        let rects: Vec<(usize, Rect)> = match self.layout {
            Layout::Single(i) => vec![(i, full)],
            Layout::Four => {
                let w = (full.width() - gap) / 2.0;
                let h = (full.height() - gap) / 2.0;
                // Top | Perspective / Front | Right, as in the design.
                let cell = |c: f32, r: f32| {
                    Rect::from_min_size(full.min + vec2(c * (w + gap), r * (h + gap)), vec2(w, h))
                };
                vec![(0, cell(0.0, 0.0)), (3, cell(1.0, 0.0)), (1, cell(0.0, 1.0)), (2, cell(1.0, 1.0))]
            }
        };

        if self.fit_pending {
            let mut sizes = [DVec2::new(full.width() as f64, full.height() as f64); 4];
            for (i, r) in &rects {
                sizes[*i] = DVec2::new(r.width() as f64, r.height() as f64);
            }
            self.fit_all(&sizes);
            self.fit_pending = false;
        }

        // Scene geometry is shared by every pane.
        // Does the solid preview build at this size? (cached by recipe)
        self.edge_preview_bad = match (self.edge_recipe(), &self.edge_pick) {
            (Some(recipe), Some((id, _))) => {
                let obj = kerf_core::Object { id: *id, name: String::new(), kind: ObjectKind::Solid { recipe }, layer: 0 };
                !matches!(self.preview_cache.get(&obj), Some(Ok(_)))
            }
            _ => false,
        };
        self.check_pipe();
        self.sync_array_draft();
        let preview = self.preview();
        let preview_key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            format!("{preview:?}").hash(&mut h);
            h.finish()
        };
        let marked: BTreeSet<ObjectId> = self
            .claude_marks
            .iter()
            .filter(|_| self.show_marks)
            .filter_map(|m| match m.target {
                MarkTarget::Object(id) => Some(id),
                MarkTarget::Point(_) => None,
            })
            .collect();
        // Hovering a row of the pick list: only that object is highlighted
        // (painted on top in the overlay); the others in the list, the
        // selected one included, draw plain until the pointer leaves the list.
        let (shown_selection, shown_hover) = match (&self.pick_menu, self.hover) {
            (Some(menu), Some(_)) => (self.selection.iter().copied().filter(|id| !menu.ids.contains(id)).collect(), None),
            _ => (self.selection.clone(), self.hover),
        };
        let key = (self.revision, shown_selection.clone(), shown_hover, preview_key, self.show_isos, marked.clone());
        if self.scene_key.as_ref() != Some(&key) {
            let (mut data, errors) = scene::build(&self.doc, &mut self.cache, &shown_selection, shown_hover, &preview, self.show_isos, &marked, &mut self.preview_cache);
            self.sil_edges = std::mem::take(&mut data.silhouette);
            self.sil_gen += 1;
            self.renderer.set_scene(&self.render_state.device, &data);
            if let Some(e) = errors.first() {
                self.say(e.clone(), true);
            }
            self.scene_key = Some(key);
            self.frame_keys = [0; 4];
        }

        let mut any_hover = false;
        self.tag_held_before = self.corner_tag_held;
        self.corner_tag_held = false;
        self.float_text_before = self.float_text.take();
        if self.float_tool != Some(self.tool) {
            self.float_tool = Some(self.tool);
            self.float_tag_at = None;
        }
        self.pane_rects = [None; 4];
        self.ppp = ui.ctx().pixels_per_point();
        for (i, r) in &rects {
            self.pane_rects[*i] = Some(*r);
        }
        for (i, rect) in rects {
            any_hover |= self.pane(ui, i, rect);
        }
        if !any_hover {
            self.cursor = None;
            self.trim_preview = None;
            if !self.corner_tag_held {
                self.corner_preview = None;
            }
            if self.hover.is_some() {
                self.hover = None;
            }
        }
    }

    /// One viewport. Returns true if the pointer is over it.
    fn pane(&mut self, ui: &mut egui::Ui, i: usize, rect: Rect) -> bool {
        let ppp = ui.ctx().pixels_per_point();
        let size = DVec2::new(rect.width() as f64, rect.height() as f64);
        let id = ui.scope_id().with(("pane", i));
        let resp = ui.interact(rect, id, Sense::click_and_drag());
        let pointer = ui.input(|inp| inp.pointer.hover_pos());
        let hovered = pointer.is_some_and(|p| rect.contains(p)) && resp.hovered();
        let local = |p: Pos2| DVec2::new((p.x - rect.min.x) as f64, (p.y - rect.min.y) as f64);

        // --- navigation
        // RHINO_NAV (Rhino on a Mac): left drag always selects; in
        // Perspective a two-finger swipe orbits and Shift
        // with it pans; flat views pan. Pinch zooms everywhere. Otherwise the
        // old scheme: left drag orbits Perspective, ⌘-drag selects there,
        // two-finger swipe pans.
        let (scroll, zoom, shift) = ui.input(|inp| (inp.smooth_scroll_delta, inp.zoom_delta(), inp.modifiers.shift));
        // Two-finger scroll pans (content follows the fingers); pinch zooms
        // at the cursor. egui reports ⌘ + scroll wheel as zoom too, so mouse
        // users can still zoom. Right/middle drag also pans.
        if hovered {
            let px = pointer.map(local).unwrap_or(size * 0.5);
            if (zoom as f64 - 1.0).abs() > 1e-4 {
                self.cameras[i].zoom_at(zoom as f64, px, size);
            }
            if scroll != egui::Vec2::ZERO {
                let d = DVec2::new(scroll.x as f64, scroll.y as f64);
                let cam = &mut self.cameras[i];
                if RHINO_NAV && !cam.is_ortho() && !shift {
                    cam.orbit(d * SWIPE_ORBIT);
                } else {
                    cam.pan_pixels(d, size);
                }
            }
        }
        // Select tool: a drag that starts on a control point or an object edits it.
        if self.tool == Tool::Select && resp.drag_started_by(egui::PointerButton::Primary) && self.drag.is_none() {
            if let Some(origin) = ui.input(|inp| inp.pointer.press_origin()) {
                let cam0 = self.cameras[i].clone();
                let cmd_held = ui.input(|inp| inp.modifiers.command);
                self.drag = self.start_drag(i, &cam0, size, local(origin), shift, cmd_held);
            }
        }
        // Fillet/Chamfer: drag from the hovered corner to set the size; let go to apply.
        if matches!(self.tool, Tool::Fillet | Tool::Chamfer) {
            if resp.drag_started_by(egui::PointerButton::Primary) && self.corner_drag.is_none() {
                if let Some((_, id, at, _)) = self.corner_preview.clone().filter(|c| c.0 == i) {
                    self.corner_drag = Some((i, id, at));
                    self.corner_editing = true;
                }
            }
            if let Some((_, id, at)) = self.corner_drag.filter(|c| c.0 == i) {
                if let (true, Some(pp)) = (resp.dragged_by(egui::PointerButton::Primary), pointer) {
                    let cam0 = self.cameras[i].clone();
                    if let Some(q) = cam0.plane_point_at(local(pp), size, at) {
                        if let Some(v) = self.corner_drag_size(id, at, q) {
                            let text = format!("{v:.2}");
                            self.typed = text.trim_end_matches('0').trim_end_matches('.').to_string();
                            self.corner_preview = Some(self.corner_result(i, id, at));
                        }
                    }
                }
                if resp.drag_stopped() {
                    // Keep the size (not applied) so it can be rounded off by
                    // typing; click or Enter applies.
                    self.corner_pinned = self.corner_drag.take();
                    self.say("Type to adjust the size, then click or press Enter", false);
                }
            }
        }
        let delta = resp.drag_delta();
        let d = DVec2::new(delta.x as f64, delta.y as f64);
        let cam = &mut self.cameras[i];
        // Right or middle drag pans in every view. (Old scheme only: in Perspective a left drag
        // orbits (clicks still select and draw), except while the pen is
        // pulling Bezier handles.
        if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
            cam.pan_pixels(d, size);
        } else if !RHINO_NAV
            && resp.dragged_by(egui::PointerButton::Primary)
            && !cam.is_ortho()
            && self.drag.is_none()
            && self.corner_drag.is_none()
            && !matches!(self.tool, Tool::Curve | Tool::Annotate)
        {
            if shift {
                cam.pan_pixels(d, size);
            } else {
                cam.orbit(d);
            }
        }
        if resp.drag_started() || resp.clicked() || resp.secondary_clicked() {
            self.active = i;
        }

        // --- cursor and snapping
        let cam = self.cameras[i].clone();
        let step = scene::grid_step(&cam, size, self.grid);
        if self.drag.as_ref().is_some_and(|dr| dr.pane() == i) {
            if let (true, Some(pp)) = (resp.dragged_by(egui::PointerButton::Primary), pointer) {
                let alt = ui.input(|inp| inp.modifiers.alt);
                self.update_drag(&cam, size, local(pp), step, alt, shift);
            }
            if resp.drag_stopped() {
                self.finish_drag();
            }
        }
        let mut cursor_point = None;
        if hovered && !resp.dragged() {
            let px = local(pointer.unwrap());
            let drawing = !self.tool.picks();
            if drawing {
                let extra: Vec<DVec3> = self.draft.first_point().into_iter().collect();
                // ⌥ held: ignore object snaps for this point (grid/ortho/Shift still apply).
                let alt = ui.input(|inp| inp.modifiers.alt);
                let snaps = Snaps { angle_lock: shift, osnap: self.snaps.osnap && !alt, ..self.snaps.clone() };
                if self.snaps.int && self.crossings.0 != self.revision {
                    let curves: Vec<kerf_core::Curve> = self
                        .doc
                        .objects
                        .iter()
                        .filter(|o| self.doc.is_visible(o))
                        .filter_map(|o| match &o.kind {
                            ObjectKind::Curve { curve } => Some(curve.clone()),
                            _ => None,
                        })
                        .collect();
                    self.crossings = (self.revision, kerf_core::curves::crossing_points(&curves));
                }
                let ints = std::mem::take(&mut self.crossings.1);
                let snapped = tools::snap(
                    &cam,
                    size,
                    px,
                    &self.doc,
                    &mut self.cache,
                    &snaps,
                    step,
                    self.draft.last_point(),
                    &extra,
                    &ints,
                    DVec3::ZERO,
                );
                self.crossings.1 = ints;
                if let Some(s) = snapped {
                    cursor_point = Some(s.point);
                    self.cursor = Some((i, s.point, s.kind));
                }
                if self.tool == Tool::Scale && !self.draft.points.is_empty() {
                    self.draft.factor = self.scale_factor(cursor_point);
                }
                if self.tool == Tool::Polygon && self.draft.points.len() == 1 {
                    if let Some(p) = cursor_point {
                        use kerf_core::geom::PolySize;
                        let c = self.draft.points[0];
                        let n = self.draft.plane.unwrap_or(cam.kind).plane_normal().abs();
                        let dist = ((p - c) - n * (p - c).dot(n)).length();
                        let k = self.poly_sides.max(3);
                        let r = if self.poly_size == PolySize::Flats { dist / (std::f64::consts::PI / k as f64).cos() } else { dist };
                        self.poly_live = self.poly_size.from_circumradius(k, r);
                    }
                }
                if let (Tool::Offset, Some(curve)) = (self.tool, self.draft.profiles.first().cloned()) {
                    let near = curve.sample(0.05)[0];
                    if let Some(q) = cursor_point.or_else(|| cam.plane_point_at(px, size, near)) {
                        let dist = match self.offset_dist() {
                            Some(d) => d,
                            None => {
                                let d = kerf_core::offset::distance_to(&curve, q);
                                if self.snaps.grid { ((d / step).round() * step).max(step) } else { d.max(1e-3) }
                            }
                        };
                        if (dist - self.draft.offset_dist).abs() > 1e-9 || q.distance(self.draft.offset_toward) > 1e-9 || self.draft.offset_live.is_none() {
                            self.offset_update(dist, q);
                        }
                    }
                }
                if self.tool == Tool::Move && self.draft.points.len() == 1 {
                    let base = self.draft.points[0];
                    let plane = self.draft.plane.unwrap_or(cam.kind);
                    // Aim at the snapped cursor (so you can land on a point);
                    // with Shift, the raw cursor locked to an axis or 45°.
                    let aim = if shift { None } else { cursor_point };
                    if let Some(q) = aim.or_else(|| cam.plane_point_at(px, size, base)) {
                        let mut d = q - base;
                        if shift {
                            d = tools::move_snap45(d, plane);
                        }
                        self.draft.move_delta = match self.move_dist() {
                            Some(dist) => tools::move_lock(d, dist, plane),
                            None => d,
                        };
                    }
                }
                if self.tool == Tool::Measure {
                    self.measure_hover = if self.measure_mode == measure::Mode::Edge {
                        let occlude = self.modes[i] == DisplayMode::Shaded;
                        self.edge_measure_at(&cam, size, px, occlude).map(|m| (i, m))
                    } else {
                        None
                    };
                }
                if self.tool == Tool::Revolve && self.draft.points.len() == 2 {
                    self.draft.angle = self.revolve_angle();
                }
                if self.tool == Tool::Rotate && self.draft.points.len() == 2 {
                    let axis = self.draft.plane.unwrap_or(cam.kind).plane_normal();
                    let typed = (!self.typed.trim().is_empty()).then(|| kerf_core::xform::parse_angle(&self.typed).ok()).flatten();
                    self.draft.angle = match typed.or(self.draft.angle_set) {
                        Some(a) => a,
                        None => {
                            // Aim at the snapped cursor (so you can rotate onto a
                            // point); with Shift, the raw cursor and 15° steps.
                            let aim = if shift { None } else { cursor_point };
                            let raw = aim.or_else(|| cam.plane_point_at(px, size, self.draft.points[0])).map_or(0.0, |q| {
                                tools::rotation_angle(self.draft.points[0], self.draft.points[1], q, axis)
                            });
                            if shift { (raw / 15f64.to_radians()).round() * 15f64.to_radians() } else { raw }
                        }
                    };
                }
                if let (Tool::Primitive(p), Some(path)) = (self.tool, self.draft.profiles.first().cloned()) {
                    if p.is_pipe() {
                        self.draft.plane.get_or_insert(cam.kind);
                        // Distance from the end being sized (the start first,
                        // then the end; anywhere on a closed curve's path).
                        let pts = path.sample(0.01);
                        let field = self.draft.pipe_field;
                        let anchor = if field == 0 { pts.first().copied() } else { pts.last().copied() };
                        let typed = self.typed.trim().num().ok().filter(|v| *v > 1e-9);
                        if let Some(v) = typed {
                            self.draft.height = v;
                        } else if let Some(set) = self.draft.pipe_r[field] {
                            // Set already: the cursor doesn't move it.
                            self.draft.height = set;
                        } else if let Some(a) = anchor {
                            let q = cursor_point.or_else(|| cam.plane_point_at(px, size, a));
                            if let Some(q) = q {
                                let d = if path.is_closed() { pts.iter().map(|p| p.distance(q)).fold(f64::MAX, f64::min) } else { q.distance(a) };
                                self.draft.height = if self.snaps.grid { ((d / step).round() * step).max(step) } else { d };
                            }
                        }
                    }
                }
                if let (Tool::Primitive(p), Some(q)) = (self.tool, cursor_point) {
                    if !p.is_pipe() && !self.draft.points.is_empty() {
                        self.prim_live = p.live_values(&self.draft, q);
                    }
                }
                if let (Tool::Rectangle, Some(q), 1) = (self.tool, cursor_point, self.draft.points.len()) {
                    // Same as a box's base: width and depth along the view's axes.
                    let mut d = self.draft.clone();
                    d.plane.get_or_insert(cam.kind);
                    self.prim_live = Prim::Box.live_values(&d, q);
                }
                if let Tool::Primitive(p) = self.tool {
                    if p.stage(&self.draft) == Stage::Height {
                        let n = self.draft.plane.unwrap_or(cam.kind).plane_normal().abs();
                        let typed = self.prim_text().and_then(|t| t.trim().num().ok()).filter(|v| v.abs() > 1e-9);
                        if let Some(v) = typed {
                            self.draft.height = v;
                        } else if let Some(o) = p.base_center(&self.draft) {
                            if let Some(h) = tools::axis_distance(o, n, cam.ray(px, size)) {
                                self.draft.height = if self.snaps.grid { (h / step).round() * step } else { h };
                            }
                        }
                    }
                }
            } else {
                let p = cam.plane_point(px, size);
                self.cursor = p.map(|p| (i, p, None));
                let over = match self.tool {
                    // The Select filter: hover the nearest object it allows.
                    Tool::Select if self.select_filter != SelectFilter::All => {
                        let filter = self.select_filter;
                        tools::pick_candidates_where(&cam, size, px, &self.doc, &mut self.cache, &|o| filter.allows(&o.kind)).into_iter().next()
                    }
                    _ => tools::pick(&cam, size, px, &self.doc, &mut self.cache),
                };
                let over = match self.tool {
                    Tool::Extrude if self.draft.extrude.is_none() => over.filter(|id| {
                        matches!(self.doc.get(*id).map(|o| &o.kind), Some(ObjectKind::Curve { curve }) if curve.is_closed())
                    }),
                    Tool::Extrude => None,
                    Tool::Trim => over.filter(|id| matches!(self.doc.get(*id).map(|o| &o.kind), Some(ObjectKind::Curve { .. }))),
                    Tool::Annotate | Tool::Fillet | Tool::Chamfer => None,
                    _ => over,
                };
                if self.hover != over && self.pick_menu.is_none() {
                    self.hover = over;
                }
                if self.tool == Tool::Trim {
                    self.trim_preview = over.and_then(|id| self.trim_at(id, &cam, size, px)).map(|(id, near, pts)| (i, id, near, pts));
                }
                if matches!(self.tool, Tool::Fillet | Tool::Chamfer) {
                    self.edge_hover = None;
                }
                if matches!(self.tool, Tool::Fillet | Tool::Chamfer) {
                    let near = self.corner_at(&cam, size, px).map(|(id, at)| (i, id, at));
                    if near.is_none() && self.corner_pinned.is_none() {
                        let occlude = self.modes[i] == DisplayMode::Shaded;
                        self.edge_hover = self.edge_at(&cam, size, px, occlude).map(|(id, e)| (i, id, e));
                    }
                    if near.is_some() && near != self.corner_pinned {
                        self.corner_pinned = None;
                    }
                    self.corner_preview = near.or(self.corner_pinned.filter(|c| c.0 == i)).map(|(p, id, at)| self.corner_result(p, id, at));
                }
                let typed_distance = self.typed.trim().num().ok().filter(|v| v.abs() > 1e-9);
                let set_distance = self.draft.dist_set;
                if let Some(e) = self.draft.extrude.as_mut() {
                    if let Some(v) = typed_distance.or(set_distance) {
                        e.distance = v;
                    } else if let Some(t) = tools::extrude_distance(e, cam.ray(px, size)) {
                        let t = if self.snaps.grid { (t / step).round() * step } else { t };
                        e.distance = t;
                    }
                }
            }
        }

        // --- clicks
        if resp.clicked_by(egui::PointerButton::Primary) {
            let px = local(resp.interact_pointer_pos().unwrap_or(rect.center()));
            match self.tool {
                Tool::Select if self.pick_annotation(&cam, size, px).is_some() => {
                    self.annot_selected = self.pick_annotation(&cam, size, px);
                    if !shift {
                        self.selection.clear();
                    }
                }
                Tool::Select => {
                    self.annot_selected = None;
                    let filter = self.select_filter;
                    let hits = tools::pick_candidates_where(&cam, size, px, &self.doc, &mut self.cache, &|o| filter.allows(&o.kind));
                    if hits.len() > 1 {
                        // Overlapping: the nearest is picked below, as a normal
                        // click would; the list lets the user switch to another.
                        self.pick_menu = Some(PickMenu {
                            pos: resp.interact_pointer_pos().unwrap_or(rect.center()),
                            ids: hits.clone(),
                            shift,
                            opened: self.frames,
                            before: self.selection.clone(),
                        });
                    } else {
                        self.pick_menu = None;
                    }
                    let hit = hits.first().copied();
                    match (hit, shift) {
                        (Some(id), true) => {
                            if !self.selection.remove(&id) {
                                self.selection.insert(id);
                            }
                        }
                        (Some(id), false) => {
                            self.selection.clear();
                            self.selection.insert(id);
                        }
                        (None, false) => self.selection.clear(),
                        (None, true) => {}
                    }
                }
                Tool::Boolean(op) => {
                    let hit = tools::pick(&cam, size, px, &self.doc, &mut self.cache);
                    match hit.map(|id| (id, self.doc.get(id).map(|o| matches!(o.kind, ObjectKind::Solid { .. })))) {
                        Some((_, Some(false))) => self.say("Booleans work on solids; extrude curves first", true),
                        Some((id, _)) if self.draft.cutting && self.draft.targets.contains(&id) => {
                            self.say("That one is being cut from; pick the solids to cut away", true)
                        }
                        Some((id, _)) => {
                            let set = if op == BoolOp::Subtract && self.draft.cutting { &mut self.draft.cutters } else { &mut self.draft.targets };
                            match set.iter().position(|x| *x == id) {
                                Some(k) => {
                                    set.remove(k);
                                }
                                None => set.push(id),
                            }
                            self.selection = set.iter().copied().collect();
                        }
                        None => {}
                    }
                }
                Tool::Revolve if self.draft.targets.is_empty() => {
                    if let Some(id) = tools::pick(&cam, size, px, &self.doc, &mut self.cache) {
                        let base: Vec<ObjectId> =
                            if self.selection.contains(&id) { self.selection.iter().copied().collect() } else { vec![id] };
                        self.start_revolve(&base);
                    }
                }
                Tool::Extrude => {
                    if self.draft.extrude.is_some() {
                        self.extrude_done();
                    } else if let Some(id) = tools::pick(&cam, size, px, &self.doc, &mut self.cache) {
                        // Picking one of several selected curves extrudes them all.
                        let base: Vec<ObjectId> =
                            if self.selection.contains(&id) { self.selection.iter().copied().collect() } else { vec![id] };
                        let ids = tools::extrude_set(&self.doc, &base);
                        match tools::start_extrude(&self.doc, &ids) {
                            Ok(e) => {
                                self.selection = ids.into_iter().collect();
                                self.draft.extrude = Some(e);
                            }
                            Err(msg) => self.say(msg, true),
                        }
                    }
                }
                Tool::Text => self.text_click(cursor_point, cam.kind),
                Tool::Curve => {} // handled by the pen below (press/drag/release)
                Tool::Primitive(p) if p.is_pipe() => {
                    if self.draft.targets.is_empty() {
                        match tools::pick(&cam, size, px, &self.doc, &mut self.cache) {
                            Some(id) if matches!(self.doc.get(id).map(|o| &o.kind), Some(ObjectKind::Curve { .. })) => self.start_pipe(id),
                            Some(_) => self.say("A pipe runs along a curve; pick a curve", true),
                            None => {}
                        }
                    } else {
                        self.pipe_click(cam.kind);
                    }
                }
                Tool::Fillet | Tool::Chamfer => {
                    if self.corner_preview.is_some() {
                        self.apply_corner();
                    } else if let Some((_, id, edge)) = self.edge_hover.clone() {
                        self.toggle_edge(id, &edge);
                    } else if self.edge_pick.is_none() {
                        self.apply_corner();
                    }
                }
                Tool::Trim => {
                    if let Some((_, id, near, _)) = self.trim_preview.take() {
                        self.run(Command::Trim { id, near });
                        self.hover = None;
                    }
                }
                Tool::Scale if self.draft.points.len() == 1 && (!self.typed.trim().is_empty() || self.draft.factor_set.is_some()) => self.scale_typed(),
                Tool::Measure => self.measure_click(cursor_point),
                Tool::Move if self.draft.points.len() == 1 => self.move_done(),
                Tool::Revolve if self.draft.points.len() == 2 => self.revolve_done(),
                Tool::Polygon if self.draft.points.len() == 1 => self.poly_place(cursor_point),
                Tool::Wrap => {
                    if self.draft.cutters.is_empty() {
                        if let Some(id) = tools::pick(&cam, size, px, &self.doc, &mut self.cache) {
                            self.wrap_pick(id);
                        }
                    } else {
                        self.wrap_done();
                    }
                }
                Tool::Offset => {
                    if self.draft.targets.is_empty() {
                        match tools::pick(&cam, size, px, &self.doc, &mut self.cache) {
                            Some(id) if matches!(self.doc.get(id).map(|o| &o.kind), Some(ObjectKind::Curve { .. })) => self.start_offset(id),
                            Some(_) => self.say("Offset works on curves; pick a curve", true),
                            None => {}
                        }
                    } else {
                        self.offset_done();
                    }
                }
                tool => {
                    if let Some(p) = self.typed_target().or(cursor_point) {
                        let close_tol = cam.units_per_pixel(size) * 10.0;
                        let step = tools::add_point(tool, &mut self.draft, p, cam.kind, close_tol);
                        self.point_placed();
                        self.typed.clear();
                        self.handle_step(step);
                    }
                }
            }
        }
        if resp.secondary_clicked() {
            if let Tool::Boolean(op) = self.tool {
                self.boolean_next(op);
            } else {
                let step = tools::finish(self.tool, &self.draft);
                self.handle_step(step);
            }
        }

        // --- annotate: drag draws with the shape and color picked in the top bar
        if self.tool == Tool::Annotate {
            let (pressed, down, released, ppos, hpos, shift_held) = ui.input(|inp| {
                (
                    inp.pointer.primary_pressed(),
                    inp.pointer.primary_down(),
                    inp.pointer.primary_released(),
                    inp.pointer.interact_pos(),
                    inp.pointer.hover_pos(),
                    inp.modifiers.shift,
                )
            });
            let two_click = matches!(self.annot_shape, Shape::Line | Shape::Arrow);
            let mut finished = None;
            // Line and arrow: click the start, click the end (Shift: 15° steps).
            let open_line = self.annot_stroke.as_ref().is_some_and(|s| s.two_click && s.pane == i);
            if open_line {
                let st = self.annot_stroke.as_mut().unwrap();
                if let Some(hp) = hpos.filter(|_| hovered) {
                    let raw = local(hp);
                    let end = if shift_held { annotate::snap_15(st.start, raw) } else { raw };
                    st.pts = vec![st.start, end];
                    st.moved = end.distance(st.start) > 4.0;
                }
                if pressed && hovered {
                    finished = self.annot_stroke.take();
                }
                ui.ctx().request_repaint();
            } else if pressed && hovered {
                if let Some(pp) = ppos {
                    let p = local(pp);
                    self.annot_stroke = Some(StrokeDraft { pane: i, start: p, pts: vec![p], moved: false, two_click });
                }
            }
            if let Some(st) = self.annot_stroke.as_mut().filter(|s| s.pane == i && !s.two_click) {
                if down {
                    if let Some(pp) = ppos {
                        let p = local(pp);
                        if !st.moved && p.distance(st.start) > 4.0 {
                            st.moved = true;
                        }
                        if st.moved && st.pts.last().is_none_or(|l| l.distance(p) > 1.5) {
                            st.pts.push(p);
                        }
                    }
                    ui.ctx().request_repaint();
                } else if released || !down {
                    finished = self.annot_stroke.take();
                }
            }
            if let Some(st) = finished.as_ref().filter(|s| !s.moved) {
                self.annot_selected = self.pick_annotation(&cam, size, st.start);
            }
            if let Some(st) = finished.filter(|s| s.moved) {
                let id = self.annot_next;
                if let Some(a) = annotate::build(
                    id,
                    i,
                    &cam,
                    size,
                    ui.ctx().pixels_per_point(),
                    self.annot_shape,
                    self.annot_ink,
                    &st,
                    &self.doc,
                    &mut self.cache,
                ) {
                    self.annot_next += 1;
                    self.snapshot_notes();
                    self.annotations.push(a);
                    self.annotations_changed();
                    self.say(format!("Annotation #{id} added. Ask Claude about it."), false);
                }
            }
        }

        // --- pen (Curve tool): press places an anchor, dragging pulls its handles
        if self.tool == Tool::Curve {
            let (pressed, down, released, alt, ppos) = ui.input(|inp| {
                (
                    inp.pointer.primary_pressed(),
                    inp.pointer.primary_down(),
                    inp.pointer.primary_released(),
                    inp.modifiers.alt,
                    inp.pointer.interact_pos(),
                )
            });
            if pressed && hovered && self.draft.pen.is_none() {
                let typed = self.typed_target();
                if let Some(p) = typed.or(cursor_point) {
                    self.typed.clear();
                    let px = local(ppos.unwrap_or(rect.center()));
                    let near = |q: Option<DVec3>| q.and_then(|q| cam.project(q, size)).is_some_and(|s| s.distance(px) < 10.0);
                    let action = if typed.is_some() {
                        tools::PenAction::New
                    } else if self.draft.nodes.len() >= 2 && near(self.draft.first_point()) {
                        tools::PenAction::Close
                    } else if near(self.draft.last_point()) {
                        tools::PenAction::EditLastOut
                    } else {
                        tools::PenAction::New
                    };
                    tools::pen_press(&mut self.draft, p, cam.kind, i, px, action);
                    self.point_placed();
                }
            }
            if let Some(pen) = self.draft.pen.clone().filter(|p| p.pane == i) {
                if let (true, Some(pp)) = (down, ppos) {
                    let px = local(pp);
                    let anchor = self.draft.active_node().map(|n| n.p).unwrap_or_default();
                    let h = if px.distance(pen.press_px) < 3.0 { None } else { cam.plane_point_at(px, size, anchor) };
                    // Shift locks the handle to 45° steps, like Illustrator.
                    let h = h.map(|h| if shift { tools::lock_45(anchor, h, cam.kind, None) } else { h });
                    tools::pen_drag(&mut self.draft, h, alt);
                }
                if released || !down {
                    let step = tools::pen_release(&mut self.draft);
                    self.handle_step(step);
                }
            }
        }

        // --- render
        let grid = scene::grid(&cam, size, self.show_grid, self.grid);
        let sil_key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.sil_gen.hash(&mut h);
            bytemuck::cast_slice::<f32, u8>(&cam.view_proj_f32(size).to_cols_array()).hash(&mut h);
            h.finish()
        };
        if self.sil_cache[i].0 != sil_key {
            self.sil_cache[i] = (sil_key, scene::silhouettes(&self.sil_edges, &cam));
        }
        let silhouette = self.sil_cache[i].1.clone();
        let mut overlay: Vec<Segment> = Vec::new();
        let cursor_here = self.cursor.filter(|c| c.0 == i).map(|c| c.1);
        // Claude's proposed change (`kerf try --show`), as a violet ghost, at
        // the selection stroke weights (scene.rs: curves 1.5, edges 1.25, isos 0.5).
        if let Some((_, gdoc, ids)) = &self.ghost {
            let f = |p: &[f32; 3]| *p;
            for id in ids {
                let Some(obj) = gdoc.get(*id) else { continue };
                match &obj.kind {
                    ObjectKind::Curve { curve } => {
                        let pts: Vec<[f32; 3]> = curve.sample(0.01).iter().map(|p| [p.x as f32, p.y as f32, p.z as f32]).collect();
                        render::polyline(&mut overlay, &pts, theme::CLAUDE, 1.5);
                    }
                    ObjectKind::Solid { .. } => {
                        if let Some(Ok(t)) = self.render_cache.get(obj) {
                            for e in &t.edges {
                                render::polyline(&mut overlay, &e.iter().map(f).collect::<Vec<_>>(), theme::CLAUDE, 1.25);
                            }
                            for seg in &t.isos {
                                overlay.push(Segment::new(seg[0], seg[1], theme::CLAUDE, 0.5));
                            }
                        }
                    }
                }
            }
        }
        // Text being placed: follows the cursor in this pane, on its plane.
        if let (Some(tp), Some(at)) = (&self.text_place, cursor_here) {
            for c in kerf_core::command::place_text(&tp.flat, at, text_plane(self.cameras[i].kind)) {
                let pts: Vec<[f32; 3]> = c.sample(scene::CURVE_TOL).iter().map(|p| [p.x as f32, p.y as f32, p.z as f32]).collect();
                render::polyline(&mut overlay, &pts, theme::SELECTED, 1.25);
            }
        }
        // The pick list's hovered row: drawn on top of everything, so it
        // shows even where it lies exactly over the objects it's listed with.
        if let (Some(_), Some(id)) = (&self.pick_menu, self.hover) {
            if let Some(obj) = self.doc.get(id) {
                match &obj.kind {
                    ObjectKind::Curve { curve } => {
                        let pts: Vec<[f32; 3]> = curve.sample(scene::CURVE_TOL).iter().map(|p| [p.x as f32, p.y as f32, p.z as f32]).collect();
                        render::polyline(&mut overlay, &pts, theme::HOVERED, 2.0);
                    }
                    ObjectKind::Solid { .. } => {
                        if let Some(Ok(t)) = self.cache.get(obj) {
                            for e in &t.edges {
                                render::polyline(&mut overlay, e, theme::HOVERED, 2.0);
                            }
                        }
                    }
                }
            }
        }
        // Measurements: pinned ones, the one in progress, the hovered edge.
        {
            let f = |p: &DVec3| [p.x as f32, p.y as f32, p.z as f32];
            for m in &self.measures {
                for l in m.lines() {
                    render::polyline(&mut overlay, &l.iter().map(f).collect::<Vec<_>>(), theme::MEASURE, 1.5);
                }
            }
            if self.tool == Tool::Measure {
                if let Some(m) = self.measure_live(cursor_point) {
                    for l in m.lines() {
                        render::polyline(&mut overlay, &l.iter().map(f).collect::<Vec<_>>(), theme::MEASURE, 1.5);
                    }
                }
                if let Some((pi, m)) = &self.measure_hover {
                    if *pi == i {
                        for l in m.lines() {
                            render::polyline(&mut overlay, &l.iter().map(f).collect::<Vec<_>>(), theme::MEASURE, 2.5);
                        }
                    }
                }
            }
        }
        // Fillet/Chamfer on solids: the hovered edge, and the picked ones.
        if matches!(self.tool, Tool::Fillet | Tool::Chamfer) {
            let f = |p: &DVec3| [p.x as f32, p.y as f32, p.z as f32];
            if let Some((pi, _, e)) = &self.edge_hover {
                if *pi == i {
                    render::polyline(&mut overlay, &e.iter().map(f).collect::<Vec<_>>(), theme::HOVERED, 2.0);
                }
            }
            if let Some((id, picked)) = &self.edge_pick {
                let edges = self.doc.get(*id).cloned().and_then(|o| self.cache.get(&o).and_then(|r| r.as_ref().ok()).map(|t| t.edges.clone()));
                if let Some(edges) = edges {
                    for e in &edges {
                        let pts: Vec<DVec3> = e.iter().map(|p| DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64)).collect();
                        let on = kerf_core::kernel::polyline_mid(&pts).is_some_and(|m| picked.iter().any(|q| q.distance(m) < 1e-6));
                        if on {
                            let c = if self.edge_preview_bad { theme::AXIS_X } else { theme::SELECTED };
                            render::polyline(&mut overlay, e, c, 2.5);
                        }
                    }
                }
            }
        }
        if let Some((pi, _, _, pts)) = &self.trim_preview {
            if *pi == i && self.tool == Tool::Trim {
                let pts: Vec<[f32; 3]> = pts.iter().map(|p| [p.x as f32, p.y as f32, p.z as f32]).collect();
                render::polyline(&mut overlay, &pts, theme::AXIS_X, 1.5);
            }
        }
        let preview_cursor = self.typed_target().or(cursor_here).or(cursor_point);
        let preview_color = if self.pipe_bad().is_some() { theme::AXIS_X } else { theme::PREVIEW };
        for pl in tools::preview(self.tool, &self.draft, preview_cursor) {
            let pts: Vec<[f32; 3]> = pl.iter().map(|p| [p.x as f32, p.y as f32, p.z as f32]).collect();
            render::polyline(&mut overlay, &pts, preview_color, 0.75);
        }
        let vp = cam.view_proj_f32(size);
        let eye = if cam.is_ortho() {
            let b = cam.back();
            [b.x as f32, b.y as f32, b.z as f32, 0.0]
        } else {
            let e = cam.eye();
            [e.x as f32, e.y as f32, e.z as f32, 1.0]
        };
        let size_px = [(rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32];

        // Skip GPU work when nothing in this pane changed.
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            bytemuck::cast_slice::<f32, u8>(&vp.to_cols_array()).hash(&mut h);
            size_px.hash(&mut h);
            (self.modes[i] as u8).hash(&mut h);
            bytemuck::cast_slice::<Segment, u8>(&grid).hash(&mut h);
            bytemuck::cast_slice::<Segment, u8>(&overlay).hash(&mut h);
            bytemuck::cast_slice::<Segment, u8>(&silhouette).hash(&mut h);
            h.finish().max(1)
        };
        let tex = {
            let rs = &self.render_state;
            let mut egui_renderer = rs.renderer.write();
            let frame = PaneFrame {
                size_px,
                pixels_per_point: ppp,
                view_proj: vp,
                eye,
                mode: self.modes[i],
                grid: &grid,
                overlay: &overlay,
                silhouette: &silhouette,
            };
            if self.frame_keys[i] == key {
                self.renderer.texture_for(i)
            } else {
                self.frame_keys[i] = key;
                Some(self.renderer.render_pane(&rs.device, &rs.queue, &mut egui_renderer, i, &frame))
            }
        };
        if let Some(tex) = tex {
            ui.painter().image(tex, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }

        self.pane_overlays(ui, i, rect, &cam, size);
        hovered
    }

    fn pane_overlays(&mut self, ui: &mut egui::Ui, i: usize, rect: Rect, cam: &Camera, size: DVec2) {
        let painter = ui.painter_at(rect);
        let to_screen = |p: DVec3| cam.project(p, size).map(|s| rect.min + vec2(s.x as f32, s.y as f32));

        // Control points on selected curves: squares for points, dots on
        // stalks for Bezier handles. They follow live moves and edits.
        let preview = self.preview();
        let pointer_px = ui.input(|inp| inp.pointer.hover_pos());
        for id in self.selection.iter().filter(|_| self.show_points) {
            let Some(ObjectKind::Curve { curve }) = self.doc.get(*id).map(|o| &o.kind) else { continue };
            let curve = match &preview.replace {
                Some((rid, c)) if rid == id => c,
                _ => curve,
            };
            let off = preview.offset_of(*id);
            for g in kerf_core::curves::grips(curve) {
                let Some(s) = to_screen(g.pos + off) else { continue };
                let hot = pointer_px.is_some_and(|p| p.distance(s) < 8.0);
                match g.anchor.and_then(|a| to_screen(a + off)) {
                    Some(a) => {
                        painter.line_segment([a, s], Stroke::new(1.0, theme::ACCENT));
                        painter.circle_filled(s, if hot { 4.5 } else { 3.5 }, theme::ACCENT);
                    }
                    None => {
                        let r = Rect::from_center_size(s, vec2(if hot { 9.0 } else { 7.0 }, if hot { 9.0 } else { 7.0 }));
                        let fill = if hot { theme::ACCENT } else { Color32::WHITE };
                        painter.rect(r, 0, fill, Stroke::new(1.5, theme::ACCENT), StrokeKind::Middle);
                    }
                }
            }
        }
        // Window selection box.
        if let Some(Drag::Box { pane, start, end, .. }) = &self.drag {
            if *pane == i {
                let r = Rect::from_two_pos(
                    rect.min + vec2(start.x as f32, start.y as f32),
                    rect.min + vec2(end.x as f32, end.y as f32),
                );
                painter.rect(r, 0, theme::ACCENT.gamma_multiply(0.08), Stroke::new(1.0, theme::ACCENT), StrokeKind::Middle);
            }
        }
        // How far a move has gone.
        if let (Some(Drag::Move { pane, delta, .. }), Some(p)) = (&self.drag, pointer_px) {
            if *pane == i && delta.length() > 1e-9 {
                let (r, u) = cam.kind.plane_axes();
                tag(&painter, p, &format!("{:.2}, {:.2}", delta.dot(r), delta.dot(u)));
            }
        }
        // Picked points of the current draft.
        for p in &self.draft.points {
            if let Some(s) = to_screen(*p) {
                painter.circle_filled(s, 3.5, theme::TEXT);
            }
        }
        // Pen anchors as squares (the active one solid), handles on the active anchor.
        let active = self.draft.active_node().copied();
        if let Some(n) = active {
            if let Some(a) = to_screen(n.p) {
                for h in [n.h_in, n.h_out] {
                    if h.distance(n.p) > 1e-9 {
                        if let Some(hs) = to_screen(h) {
                            painter.line_segment([a, hs], Stroke::new(1.0, theme::ACCENT));
                            painter.circle_filled(hs, 3.5, theme::ACCENT);
                        }
                    }
                }
            }
        }
        for n in &self.draft.nodes {
            if let Some(s) = to_screen(n.p) {
                let r = Rect::from_center_size(s, vec2(7.0, 7.0));
                let fill = if active.is_some_and(|a| a.p == n.p) { theme::ACCENT } else { Color32::WHITE };
                painter.rect(r, 0, fill, Stroke::new(1.25, theme::ACCENT), StrokeKind::Middle);
            }
        }
        // Snap marker and live measurement.
        if let Some((ci, p, kind)) = self.cursor {
            if ci == i && !self.tool.picks() {
                if let Some(s) = to_screen(p) {
                    match kind {
                        Some(SnapKind::Grid) | None => {
                            painter.circle_stroke(s, 3.0, Stroke::new(1.5, theme::ACCENT));
                        }
                        Some(k) => {
                            let r = Rect::from_center_size(s, vec2(12.0, 12.0));
                            painter.rect(r, 0, Color32::WHITE, Stroke::new(2.0, theme::ACCENT), StrokeKind::Middle);
                            let lr = Rect::from_min_size(s + vec2(10.0, 8.0), vec2(30.0, 17.0));
                            painter.rect_filled(lr, 4, theme::ACCENT_SOFT);
                            painter.text(lr.center(), Align2::CENTER_CENTER, k.label(), FontId::proportional(10.5), theme::ACCENT_TEXT);
                        }
                    }
                    let height_step = matches!(self.tool, Tool::Primitive(p) if p.stage(&self.draft) == Stage::Height);
                    if (matches!(self.tool, Tool::Scale | Tool::Move | Tool::Polygon) && !self.draft.points.is_empty()) || matches!(self.tool, Tool::Offset | Tool::Wrap) {
                        // Its values are in the input box.
                    } else if let (Tool::Primitive(_), false) = (self.tool, self.draft.targets.is_empty()) {
                        // Pipe: its values are in the input box.
                    } else if (matches!(self.tool, Tool::Primitive(_)) && !self.draft.points.is_empty()) || (self.tool == Tool::Rectangle && self.draft.points.len() == 1) {
                        // Its sizes are in the input box.
                    } else if self.tool == Tool::Array && !self.draft.points.is_empty() {
                        // Its values are in the input box.
                    } else if (!self.typed.is_empty() || self.typed_open) && self.input_spec().is_none() {
                        // (Tools with an input box show what's typed there.)
                        self.float_tag(i, s, format!("{}▏  click to place", self.typed));
                    } else if self.tool == Tool::Revolve && self.draft.points.len() == 2 {
                        // Its angle is in the input box.
                    } else if self.tool == Tool::Rotate && self.draft.points.len() == 2 {
                        // Its angle is in the input box.
                    } else if self.tool == Tool::Mirror && self.draft.points.len() == 1 {
                        self.float_tag(i, s, if self.draft.mirror_delete { "delete original  ⇥" } else { "keep original  ⇥" }.to_string());
                    } else if height_step {
                        self.float_tag(i, s, format!("h {:.2}", self.draft.height));
                    } else if let Some(last) = self.draft.last_point().as_ref() {
                        let text = match self.tool {
                            // Rectangles and a box's base read as width × height.
                            Tool::Rectangle | Tool::Primitive(Prim::Box) => {
                                let (r, u) = self.draft.plane.unwrap_or(cam.kind).plane_axes();
                                let d = p - *last;
                                format!("{:.2} × {:.2}", d.dot(r).abs(), d.dot(u).abs())
                            }
                            // Other primitives: the step here is a radius.
                            Tool::Primitive(Prim::Ellipsoid) if self.draft.points.len() == 2 => {
                                let n = self.draft.plane.unwrap_or(cam.kind).plane_normal().abs();
                                let c = self.draft.points[0];
                                let v = n.cross((self.draft.points[1] - c).normalize_or_zero());
                                format!("r {:.2}", (p - c).dot(v).abs())
                            }
                            Tool::Primitive(_) => format!("r {:.2}", last.distance(p)),
                            Tool::Polygon => {
                                use kerf_core::geom::PolySize;
                                let c = self.draft.points[0];
                                let n = self.draft.plane.unwrap_or(cam.kind).plane_normal().abs();
                                let dist = ((p - c) - n * (p - c).dot(n)).length();
                                let k = self.poly_sides;
                                let r = if self.poly_size == PolySize::Flats { dist / (std::f64::consts::PI / k as f64).cos() } else { dist };
                                let (label, next) = match self.poly_size {
                                    PolySize::Corner => ("r", "across flats"),
                                    PolySize::Flats => ("across flats", "side"),
                                    PolySize::Side => ("side", "corner r"),
                                };
                                format!("{k} sides  {label} {:.2}   ↑↓ sides · Tab {next}", self.poly_size.from_circumradius(k, r))
                            }
                            Tool::Ellipse if self.draft.points.len() == 2 => {
                                let n = self.draft.plane.unwrap_or(cam.kind).plane_normal().abs();
                                let c = self.draft.points[0];
                                let v = n.cross((self.draft.points[1] - c).normalize_or_zero());
                                format!("r {:.2}", (p - c).dot(v).abs())
                            }
                            Tool::Ellipse => format!("r {:.2}", last.distance(p)),
                            _ => format!("{:.2}", last.distance(p)),
                        };
                        self.float_tag(i, s, text);
                    }
                }
            }
        }
        // (Extrude's distance is in the input box.)

        // Annotations drawn in this view, pinned to the model.
        for a in self.annotations.iter().filter(|a| a.view == cam.kind && self.show_marks) {
            let pts: Vec<Pos2> = a.world.iter().filter_map(|p| to_screen(*p)).collect();
            if pts.len() < 2 {
                continue;
            }
            let selected = self.annot_selected == Some(a.id);
            // Done marks fade back so open ones stand out.
            let ink = if a.done { a.ink.color().gamma_multiply(0.35) } else { a.ink.color() };
            let strokes = if selected {
                vec![Stroke::new(8.0, ink.gamma_multiply(0.22)), Stroke::new(2.5, ink)]
            } else {
                vec![Stroke::new(2.0, ink)]
            };
            for stroke in strokes {
                if a.closed && a.shape != Shape::Free {
                    painter.add(egui::Shape::closed_line(pts.clone(), stroke));
                } else {
                    painter.add(egui::Shape::line(pts.clone(), stroke));
                }
            }
            if a.shape == Shape::Arrow {
                arrowhead(&painter, pts[pts.len() - 2], pts[pts.len() - 1], ink);
            }
            let tag = pts[0] + vec2(-9.0, -9.0);
            painter.circle_filled(tag, 8.0, ink);
            painter.text(tag, Align2::CENTER_CENTER, a.id.to_string(), FontId::new(10.0, theme::semibold()), Color32::WHITE);
            if a.done {
                // A check beside the number.
                let c = tag + vec2(13.0, 0.0);
                painter.circle_filled(c, 6.0, Color32::WHITE);
                let check = Stroke::new(1.75, a.ink.color());
                painter.line_segment([c + vec2(-3.0, 0.0), c + vec2(-1.0, 2.5)], check);
                painter.line_segment([c + vec2(-1.0, 2.5), c + vec2(3.5, -2.5)], check);
            }
        }
        // Fillet/Chamfer: a ring on the corner under the cursor, red when
        // the size doesn't fit (the size itself is in the input box).
        if let Some((_, _, at, result)) = self.corner_preview.as_ref().filter(|c| c.0 == i) {
            if let Some(s) = to_screen(*at) {
                let ring = if result.is_ok() { theme::ACCENT } else { theme::ERROR };
                painter.circle_stroke(s, 7.0, Stroke::new(2.0, ring));
            }
        }
        // Measurement labels.
        {
            let mut labels: Vec<(DVec3, String)> = self.measures.iter().map(|m| (m.anchor(), m.label())).collect();
            if self.tool == Tool::Measure {
                if let Some(m) = self.measure_live(self.cursor.filter(|c| c.0 == i).map(|c| c.1)) {
                    labels.push((m.anchor(), m.label()));
                }
                if let Some((pi, m)) = &self.measure_hover {
                    if *pi == i {
                        labels.push((m.anchor(), m.label()));
                    }
                }
            }
            let mut placed: Vec<Rect> = Vec::new();
            for (at, text) in labels {
                if let Some(s) = to_screen(at) {
                    measure_label(&painter, s, &text, &mut placed);
                }
            }
        }
        // The floating readout, on a tag with a grip: shown while there's
        // something to say (and while the cursor is on its grip, where the
        // view stops seeing the cursor).
        let text = self.float_text.clone().filter(|t| t.0 == i).or_else(|| self.float_text_before.clone().filter(|t| t.0 == i && self.tag_held_before));
        if let (Some((_, text, color)), Some((p, at))) = (text, self.float_tag_at) {
            if p == i {
                let (_, moved) = self.grip_tag(ui, &painter, i, at, text.clone(), color);
                self.float_tag_at = Some((i, moved));
                if self.float_text.is_none() {
                    self.float_text = Some((i, text, color));
                }
            }
        }
        // Claude's marks: in every view, violet, lettered.
        let mut placed: Vec<Rect> = Vec::new();
        for m in self.claude_marks.iter().filter(|_| self.show_marks) {
            let anchor = match &m.target {
                MarkTarget::Point(p) => to_screen(*p).map(|s| {
                    painter.circle_stroke(s, 5.0, Stroke::new(2.0, annotate::CLAUDE_INK));
                    painter.circle_filled(s, 1.75, annotate::CLAUDE_INK);
                    s
                }),
                // The top-right of the object as seen in this view.
                MarkTarget::Object(id) => self.doc.get(*id).and_then(|obj| {
                    let pts: Vec<DVec3> = match &obj.kind {
                        ObjectKind::Curve { curve } => curve.sample(0.05),
                        ObjectKind::Solid { .. } => match self.cache.get(obj) {
                            Some(Ok(t)) => {
                                let (lo, hi) = (DVec3::from(t.min.map(f64::from)), DVec3::from(t.max.map(f64::from)));
                                (0..8).map(|k| DVec3::new([lo.x, hi.x][k & 1], [lo.y, hi.y][(k >> 1) & 1], [lo.z, hi.z][k >> 2])).collect()
                            }
                            _ => vec![],
                        },
                    };
                    let s: Vec<Pos2> = pts.into_iter().filter_map(to_screen).collect();
                    let (x, y) = s.iter().fold((f32::MIN, f32::MAX), |(x, y), p| (x.max(p.x), y.min(p.y)));
                    (!s.is_empty()).then(|| Pos2::new(x, y))
                }),
            };
            if let Some(a) = anchor {
                claude_tag(&painter, rect, a, &annotate::letter(m.id), &m.label, &mut placed);
            }
        }
        if let Some(st) = self.annot_stroke.as_ref().filter(|s| s.pane == i && s.moved) {
            let end = *st.pts.last().unwrap();
            let pts: Vec<Pos2> = annotate::outline(self.annot_shape, st.start, end, &st.pts)
                .into_iter()
                .map(|p| rect.min + vec2(p.x as f32, p.y as f32))
                .collect();
            let stroke = Stroke::new(2.0, self.annot_ink.color());
            match self.annot_shape {
                Shape::Free | Shape::Line => {
                    painter.add(egui::Shape::line(pts, stroke));
                }
                Shape::Arrow => {
                    arrowhead(&painter, pts[0], pts[1], self.annot_ink.color());
                    painter.add(egui::Shape::line(pts, stroke));
                }
                Shape::Circle | Shape::Rect => {
                    painter.add(egui::Shape::closed_line(pts, stroke));
                }
            }
        }

        // Scale bar, bottom right: a round length and how long it is on screen.
        // In Perspective it's measured at the camera's focus point.
        {
            let (len, px) = scene::scale_bar(cam, size);
            let right = rect.right_bottom() + vec2(-16.0, -14.0);
            let left = right - vec2(px as f32, 0.0);
            let stroke = Stroke::new(1.25, theme::MUTED);
            painter.line_segment([left, right], stroke);
            for x in [left, right] {
                painter.line_segment([x - vec2(0.0, 4.0), x + vec2(0.0, 1.0)], stroke);
            }
            let label = if cam.is_ortho() { scene::format_mm(len) } else { format!("~{}", scene::format_mm(len)) };
            painter.text(right - vec2(0.0, 7.0), Align2::RIGHT_BOTTOM, label, FontId::proportional(11.0), theme::MUTED);
        }

        // Axis triad in Perspective.
        if !cam.is_ortho() {
            let c = rect.left_bottom() + vec2(40.0, -38.0);
            let (r, u) = cam.screen_axes();
            for (axis, color, label) in [
                (DVec3::X, theme::LABEL_X, "X"),
                (DVec3::Y, theme::LABEL_Y, "Y"),
                (DVec3::Z, theme::LABEL_Z, "Z"),
            ] {
                let v = vec2(axis.dot(r) as f32, -axis.dot(u) as f32) * 18.0;
                painter.line_segment([c, c + v], Stroke::new(1.5, color));
                painter.text(c + v * 1.35, Align2::CENTER_CENTER, label, FontId::new(9.0, theme::semibold()), color);
            }
        }

        // Pane label (switch view) and maximize.
        let font = FontId::new(12.0, theme::medium());
        let label = cam.kind.label();
        let text_w = ui.painter().layout_no_wrap(label.to_string(), font.clone(), theme::TEXT).size().x;
        let lrect = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(text_w + 33.0, 26.0));
        // The active viewport is marked by its label, not a border.
        let active = i == self.active && self.layout == Layout::Four;
        let lresp = widgets::pane_button_styled(ui, lrect, ui.scope_id().with(("label", i)), active);
        let (text_color, chev_color) = if active { (theme::ACCENT_INK, theme::ACCENT_TEXT) } else { (theme::TEXT, theme::MUTED) };
        ui.painter().text(lrect.left_center() + vec2(9.0, 0.0), Align2::LEFT_CENTER, label, font, text_color);
        let chev = Rect::from_center_size(lrect.right_center() - vec2(13.0, 0.0), vec2(9.0, 9.0));
        icons::paint(ui.painter(), chev, Icon::Chevron, chev_color, 2.5);
        egui::Popup::menu(&lresp).show(|ui| {
            for kind in ViewKind::ALL {
                if ui.selectable_label(kind == cam.kind, kind.label()).clicked() {
                    let mut c = Camera::new(kind);
                    c.target = self.cameras[i].target;
                    self.cameras[i] = c;
                    self.fit_pending = self.doc.objects.is_empty();
                }
            }
        });
        if lresp.double_clicked() {
            self.toggle_max(i);
        }


    }

    /// The piece of curve `id` a trim at pixel `px` would remove.
    fn trim_at(&self, id: ObjectId, cam: &Camera, size: DVec2, px: DVec2) -> Option<(ObjectId, DVec3, Vec<DVec3>)> {
        let ObjectKind::Curve { curve } = &self.doc.get(id)?.kind else { return None };
        let near = tools::nearest_on_curve(curve, cam, size, px)?;
        let cutters: Vec<_> = self
            .doc
            .objects
            .iter()
            .filter(|o| o.id != id)
            .filter_map(|o| match &o.kind {
                ObjectKind::Curve { curve } => Some(curve.clone()),
                _ => None,
            })
            .collect();
        let split = kerf_core::curves::trim_split(curve, &cutters, near).ok()?;
        let mut pts: Vec<DVec3> = split.removed.first().map(|s| s.start()).into_iter().collect();
        for sg in &split.removed {
            pts.extend(sg.sample(0.01).into_iter().skip(1).map(|(_, p)| p));
        }
        Some((id, near, pts))
    }

    /// Primitive button: shows the current primitive; click to use it, press
    /// and hold (or right-click) for the others.
    fn primitive_button(&mut self, ui: &mut egui::Ui) {
        self.flyout_button(ui, Group::Prim);
    }

    /// A toolbar button that runs its group's current tool on click, and
    /// opens the group's menu when held or right-clicked.
    fn flyout_button(&mut self, ui: &mut egui::Ui, group: Group) {
        // No tooltip while the mouse is down (the menu may be about to open) or the menu is up.
        let show_tip = self.prim_menu.is_none() && !ui.input(|i| i.pointer.primary_down());
        if let (Group::Ops, Some(t)) = (group, self.ops_tool) {
            let tip = format!("{}\nHold or right-click for Join, Offset, Explode", t.name());
            let resp = IconButton::new(t.icon(), tip).tool().tip_shown(show_tip).strong(self.tool == t).show(ui);
            if self.flyout_press(ui, &resp, group) {
                self.set_tool(t);
            }
            return;
        }
        if group == Group::Ops {
            let (icon, tip) = if self.ops_explode {
                (Icon::Explode, "Explode the selection (curves, arrays, groups)\nHold or right-click for Join, Offset")
            } else {
                (Icon::Join, "Join the selection (curves end to end; solids into a group)\nHold or right-click for Offset, Explode")
            };
            let resp = IconButton::new(icon, tip).tool().tip_shown(show_tip).show(ui);
            if self.flyout_press(ui, &resp, group) {
                self.run_op(self.ops_explode);
            }
            return;
        }
        let (tool, on) = match group {
            Group::Prim => (Tool::Primitive(self.prim), matches!(self.tool, Tool::Primitive(_))),
            Group::Bool => (Tool::Boolean(self.bool_op), matches!(self.tool, Tool::Boolean(_))),
            g => (self.group_pick[g.index()], g.tools().contains(&self.tool)),
        };
        let tip = format!("{}\nHold or right-click for more", tool.name());
        let resp = IconButton::new(tool.icon(), tip).tool().tip_shown(show_tip).strong(on).show(ui);
        if self.flyout_press(ui, &resp, group) {
            self.set_tool(tool);
        }
    }

    /// Shared by the flyout buttons: the corner mark, and hold or right-click
    /// to open the group's menu beside the button. True for a plain click.
    fn flyout_press(&mut self, ui: &egui::Ui, resp: &egui::Response, group: Group) -> bool {
        // Flyout mark in the corner, like Illustrator's tool groups.
        let r = resp.rect;
        ui.painter().add(egui::Shape::convex_polygon(
            vec![r.right_bottom() + vec2(-4.0, -10.0), r.right_bottom() + vec2(-4.0, -4.0), r.right_bottom() + vec2(-10.0, -4.0)],
            theme::MUTED,
            Stroke::NONE,
        ));
        // A press on this button is remembered while the button stays down:
        // egui stops counting it as "down on" the button once the pointer
        // leaves, and dragging off to the right should open the menu at once.
        let down = ui.input(|i| i.pointer.primary_down());
        if resp.is_pointer_button_down_on() && self.flyout_press_on.is_none() {
            self.flyout_press_on = Some(group);
        }
        if !down {
            self.flyout_press_on = None;
        }
        if self.flyout_press_on == Some(group) && down {
            let held = ui.input(|i| i.pointer.press_start_time().map(|t| i.time - t)).unwrap_or(0.0);
            let dragged_right = ui.input(|i| match (i.pointer.press_origin(), i.pointer.latest_pos()) {
                (Some(o), Some(p)) => p.x - o.x > 8.0,
                _ => false,
            });
            if (held > 0.4 || dragged_right) && self.prim_menu.is_none() {
                self.prim_menu = Some(r.right_top() + vec2(6.0, 0.0));
                self.prim_menu_held = true;
                self.menu_group = group;
            }
            ui.ctx().request_repaint();
        }
        if resp.secondary_clicked() {
            self.prim_menu = Some(r.right_top() + vec2(6.0, 0.0));
            self.prim_menu_held = false;
            self.menu_group = group;
        }
        resp.clicked() && self.prim_menu.is_none()
    }

    /// Whether the Select filter lets this object be picked.
    fn selectable(&self, id: ObjectId) -> bool {
        self.doc.get(id).is_some_and(|o| self.select_filter.allows(&o.kind) && self.doc.is_pickable(o))
    }

    /// The pick list: objects under the click. The nearest is already
    /// selected when it opens, so the next click can just carry on; hover a
    /// row to highlight it, click to switch to it (Shift adds or removes, as a
    /// normal click would). Esc or a click elsewhere closes it, keeping the pick.
    fn pick_menu(&mut self, ctx: &egui::Context) {
        let Some(menu) = self.pick_menu.clone() else { return };
        let close = |app: &mut Self| {
            app.pick_menu = None;
            app.hover = None;
        };
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return close(self);
        }
        let rows: Vec<(ObjectId, String, &str)> = menu
            .ids
            .iter()
            .filter_map(|id| {
                self.doc.get(*id).map(|o| (*id, o.name.clone(), if matches!(o.kind, ObjectKind::Solid { .. }) { "solid" } else { "curve" }))
            })
            .collect();
        let (mut chosen, mut hovered) = (None, None);
        let area = egui::Area::new(egui::Id::unique("pick-menu")).fixed_pos(menu.pos + vec2(10.0, 10.0)).order(egui::Order::Foreground).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(egui::RichText::new("Multiple items").size(11.0).color(theme::MUTED));
                for (id, name, kind) in &rows {
                    let (rect, resp) = ui.allocate_exact_size(vec2(210.0, 26.0), Sense::click());
                    let on = self.selection.contains(id);
                    let bg = if resp.hovered() {
                        theme::HOVER
                    } else if on {
                        theme::ACCENT_SOFT
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter().rect_filled(rect, 6, bg);
                    ui.painter().text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(12.0), theme::TEXT);
                    ui.painter().text(rect.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, *kind, FontId::proportional(11.0), theme::MUTED);
                    if resp.hovered() {
                        hovered = Some(*id);
                    }
                    if resp.clicked() {
                        chosen = Some(*id);
                    }
                }
            });
        });
        if self.hover != hovered {
            self.hover = hovered;
            ctx.request_repaint();
        }
        if let Some(id) = chosen {
            // Redo the click's pick with this one instead of the nearest.
            self.selection = menu.before.clone();
            if menu.shift {
                if !self.selection.remove(&id) {
                    self.selection.insert(id);
                }
            } else {
                self.selection.clear();
                self.selection.insert(id);
            }
            return close(self);
        }
        if self.frames > menu.opened && area.response.clicked_elsewhere() {
            close(self);
        }
    }

    fn primitive_menu(&mut self, ctx: &egui::Context) {
        let Some(pos) = self.prim_menu else { return };
        let mut chosen = None;
        let released = ctx.input(|i| i.pointer.primary_released());
        let held = self.prim_menu_held;
        let group = self.menu_group;
        let (items, current): (Vec<(Icon, &str)>, usize) = match group {
            Group::Prim => (Prim::ALL.iter().map(|p| (p.icon(), p.name())).collect(), Prim::ALL.iter().position(|p| *p == self.prim).unwrap_or(0)),
            Group::Bool => (
                BoolOp::ALL.iter().map(|o| (tools::bool_icon(*o), o.name())).collect(),
                BoolOp::ALL.iter().position(|o| *o == self.bool_op).unwrap_or(0),
            ),
            Group::Ops => (
                vec![(Icon::Join, "Join"), (Icon::Offset, "Offset"), (Icon::Explode, "Explode")],
                match self.ops_tool {
                    Some(_) => 1,
                    None if self.ops_explode => 2,
                    None => 0,
                },
            ),
            g => (
                g.tools().iter().map(|t| (t.icon(), t.name())).collect(),
                g.tools().iter().position(|t| *t == self.group_pick[g.index()]).unwrap_or(0),
            ),
        };
        let area = egui::Area::new(egui::Id::unique("primitive-menu")).fixed_pos(pos).order(egui::Order::Foreground).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (k, (icon, name)) in items.iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(vec2(170.0, 30.0), Sense::click());
                    // While the button is still held, hover follows the pointer
                    // and letting go over an item picks it.
                    let under = ui.rect_contains_pointer(rect);
                    if held && released && under {
                        chosen = Some(k);
                    }
                    let bg = if held && under {
                        theme::ACCENT_FILL
                    } else if k == current {
                        theme::ACCENT_SOFT
                    } else if resp.hovered() {
                        theme::HOVER
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter().rect_filled(rect, 6, bg);
                    let icon_rect = Rect::from_center_size(rect.left_center() + vec2(17.0, 0.0), vec2(18.0, 18.0));
                    icons::paint(ui.painter(), icon_rect, *icon, theme::TEXT, 1.5);
                    ui.painter().text(rect.left_center() + vec2(36.0, 0.0), Align2::LEFT_CENTER, *name, FontId::proportional(12.0), theme::TEXT);
                    if resp.clicked() {
                        chosen = Some(k);
                    }
                }
            });
        });
        if let Some(k) = chosen {
            self.prim_menu = None;
            match group {
                Group::Prim => {
                    self.prim = Prim::ALL[k];
                    self.set_tool(Tool::Primitive(self.prim));
                }
                Group::Bool => {
                    self.bool_op = BoolOp::ALL[k];
                    self.set_tool(Tool::Boolean(self.bool_op));
                }
                Group::Ops if k == 1 => self.set_tool(Tool::Offset),
                Group::Ops => self.run_op(k == 2),
                g => self.set_tool(g.tools()[k]),
            }
            return;
        }
        if released {
            self.prim_menu_held = false;
        }
        // Close on a click elsewhere (not the release of the press that opened it) or Esc.
        let clicked_outside = ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer();
        if clicked_outside || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.prim_menu = None;
        }
    }

    /// Selected solids become the first set. Union and intersect with two
    /// or more selected run at once; subtract with a selection goes
    /// straight to picking what to cut away.
    fn start_boolean(&mut self, op: BoolOp) {
        let solids: Vec<ObjectId> = self
            .selection
            .iter()
            .copied()
            .filter(|id| matches!(self.doc.get(*id).map(|o| &o.kind), Some(ObjectKind::Solid { .. })))
            .collect();
        self.selection = solids.iter().copied().collect();
        self.draft.targets = solids;
        match op {
            BoolOp::Union | BoolOp::Intersect if self.draft.targets.len() >= 2 => self.boolean_next(op),
            BoolOp::Subtract if !self.draft.targets.is_empty() => {
                self.draft.cutting = true;
                self.selection.clear();
            }
            _ => {}
        }
    }

    /// Enter / right-click in a boolean: move to the cutters, or run it.
    fn boolean_next(&mut self, op: BoolOp) {
        let d = &mut self.draft;
        let cmd = match op {
            BoolOp::Subtract if !d.cutting => {
                if d.targets.is_empty() {
                    return self.say("Pick the solid to cut from first", true);
                }
                d.cutting = true;
                self.selection.clear();
                return;
            }
            BoolOp::Subtract if d.cutters.is_empty() => return self.say("Pick the solids to cut away", true),
            BoolOp::Subtract => Command::Boolean { op, targets: d.targets.clone(), tools: d.cutters.clone(), group: self.bool_group },
            _ if d.targets.len() < 2 => return self.say("Pick at least two solids", true),
            _ => Command::Boolean { op, targets: d.targets[..1].to_vec(), tools: d.targets[1..].to_vec(), group: op == BoolOp::Intersect && self.bool_group },
        };
        self.handle_step(Step::Done(cmd));
    }

    /// Revolve targets: the given curves (selected closed curves inside
    /// others become holes). Open curves stay in; the core closes them along
    /// the axis if both ends sit on it.
    fn start_revolve(&mut self, ids: &[ObjectId]) {
        let curves: Vec<ObjectId> = ids
            .iter()
            .copied()
            .filter(|id| matches!(self.doc.get(*id).map(|o| &o.kind), Some(ObjectKind::Curve { .. })))
            .collect();
        if curves.is_empty() {
            if !ids.is_empty() {
                self.say("Revolve works on curves; pick a curve", true);
            }
            return;
        }
        let mut targets = tools::extrude_set(&self.doc, &curves);
        for id in curves {
            if !targets.contains(&id) {
                targets.push(id);
            }
        }
        self.draft.profiles = targets
            .iter()
            .filter_map(|id| match self.doc.get(*id).map(|o| &o.kind) {
                Some(ObjectKind::Curve { curve }) => Some(curve.clone()),
                _ => None,
            })
            .collect();
        self.selection = targets.iter().copied().collect();
        self.draft.targets = targets;
    }

    fn annotations_changed(&mut self) {
        // Marks are saved with the file, so changing them is an unsaved edit.
        self.dirty = true;
        self.annot_version += 1;
        self.shot_pending = true;
    }

    /// Make the current annotations an undo step before changing them.
    fn snapshot_notes(&mut self) {
        self.undo.push(Snap::Notes(self.annotations.clone()));
        self.redo.clear();
    }

    fn remove_annotation(&mut self, id: u32) {
        if self.annotations.iter().any(|a| a.id == id) {
            self.snapshot_notes();
            self.annotations.retain(|a| a.id != id);
            self.annot_selected = None;
            self.annotations_changed();
            self.say(format!("Annotation #{id} deleted"), false);
        }
    }

    /// The annotation drawn in this view nearest the pixel, within 8 px.
    fn pick_annotation(&self, cam: &Camera, size: DVec2, px: DVec2) -> Option<u32> {
        if !self.show_marks {
            return None;
        }
        let mut best: Option<(f64, u32)> = None;
        for a in self.annotations.iter().filter(|a| a.view == cam.kind) {
            let mut pts: Vec<DVec2> = a.world.iter().filter_map(|p| cam.project(*p, size)).collect();
            if a.closed && a.shape != Shape::Free && !pts.is_empty() {
                pts.push(pts[0]);
            }
            for w in pts.windows(2) {
                let ab = w[1] - w[0];
                let t = ((px - w[0]).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
                let d = px.distance(w[0] + ab * t);
                if d < 8.0 && best.is_none_or(|b| d < b.0) {
                    best = Some((d, a.id));
                }
            }
        }
        best.map(|b| b.1)
    }

    fn clear_annotations(&mut self) {
        if !self.claude_marks.is_empty() {
            self.claude_marks.clear();
            self.annotations_changed();
        }
        if !self.annotations.is_empty() {
            self.snapshot_notes();
            self.annot_selected = None;
            self.annotations.clear();
            self.annotations_changed();
            self.say("Annotations cleared", false);
        }
    }

    /// Remove the marks Claude has checked off (one undo step).
    fn clear_done(&mut self) {
        let n = self.annotations.iter().filter(|a| a.done).count();
        if n > 0 {
            self.snapshot_notes();
            self.annotations.retain(|a| !a.done);
            self.annot_selected = self.annot_selected.filter(|id| self.annotations.iter().any(|a| a.id == *id));
            self.annotations_changed();
            self.say(format!("Cleared {n} finished mark{}", if n == 1 { "" } else { "s" }), false);
        }
    }

    /// `mark`, `unmark`, `done`, `reopen` from Claude.
    fn run_collab(&mut self, cmd: &str) -> Result<String, String> {
        let result = match Collab::parse(cmd)? {
            Collab::Mark(target, label) => {
                if let MarkTarget::Object(id) = target {
                    if self.doc.get(id).is_none() {
                        return Err(format!("no object {id}"));
                    }
                }
                let id = self.mark_next;
                self.mark_next += 1;
                self.claude_marks.push(ClaudeMark { id, target, label });
                self.show_marks = true;
                format!("{cmd} -> mark {}", annotate::letter(id))
            }
            Collab::Unmark(None) => {
                let n = self.claude_marks.len();
                self.claude_marks.clear();
                self.mark_next = 1;
                format!("{cmd} -> removed {n}")
            }
            Collab::Unmark(Some(n)) => {
                let before = self.claude_marks.len();
                self.claude_marks.retain(|m| m.id != n);
                if self.claude_marks.len() == before {
                    return Err(format!("no mark {}", annotate::letter(n)));
                }
                format!("{cmd} -> removed")
            }
            Collab::Done(ids, done) => {
                for id in &ids {
                    if !self.annotations.iter().any(|a| a.id == *id) {
                        return Err(format!("no annotation #{id}"));
                    }
                }
                for a in self.annotations.iter_mut().filter(|a| ids.contains(&a.id)) {
                    a.done = done;
                }
                format!("{cmd} -> {} {}", ids.len(), if done { "done" } else { "reopened" })
            }
        };
        self.annotations_changed();
        Ok(result)
    }

    /// The hovered corner with the curve as the current size would make it.
    fn corner_result(&self, pane: usize, id: ObjectId, at: DVec3) -> (usize, ObjectId, DVec3, Result<kerf_core::Curve, String>) {
        let zero = self.corner_size() <= 0.0;
        let result = match self.doc.get(id).map(|o| &o.kind) {
            // Nothing typed yet: preview the curve unchanged.
            Some(ObjectKind::Curve { curve }) if zero => Ok(curve.clone()),
            Some(ObjectKind::Curve { curve }) => kerf_core::curves::modify_corner(curve, at, self.corner_op()),
            _ => Err("not a curve".into()),
        };
        (pane, id, at, result)
    }

    /// Size from dragging into the corner: only the distance in along the
    /// line halfway between the sides counts. A fillet's arc (or the
    /// chamfer's cut) passes under the cursor, up to the most the corner
    /// takes; dragging outward gives 0. Grid snap rounds to 0.1.
    fn corner_drag_size(&self, id: ObjectId, at: DVec3, cursor: DVec3) -> Option<f64> {
        let Some(ObjectKind::Curve { curve }) = self.doc.get(id).map(|o| &o.kind) else { return None };
        let (_, theta, into) = kerf_core::curves::corner_info(curve, at)?;
        let depth = (cursor - at).dot(into).max(0.0);
        let half = theta / 2.0;
        let size = if self.tool == Tool::Chamfer {
            // The cut crosses the middle line at t·cos(half).
            depth / half.cos()
        } else {
            // The arc's middle sits r/sin(half) - r in from the corner.
            depth * half.sin() / (1.0 - half.sin()).max(1e-9)
        };
        // Straight sides: from the shorter side. Curved: the most that works.
        let max = kerf_core::curves::corner_max(curve, at, self.tool == Tool::Chamfer).unwrap_or(0.0);
        let size = size.min(max);
        let step = if self.snaps.grid { 0.1 } else { 0.01 };
        let snapped = (size / step).round() * step;
        Some(if snapped > max + 1e-9 { (max / step).floor() * step } else { snapped })
    }

    /// The visible solid edge nearest the pixel (within 8 px). In shaded
    /// views an edge behind a surface doesn't count.
    fn edge_at(&mut self, cam: &Camera, size: DVec2, px: DVec2, occlude: bool) -> Option<(ObjectId, Vec<DVec3>)> {
        let hit = if occlude { tools::surface_hit(cam, size, px, &self.doc, &mut self.cache).map(|h| h.1) } else { None };
        // Depths are measured along the cursor's ray.
        let (ro, rd) = cam.ray(px, size);
        let depth = |p: DVec3| (p - ro).dot(rd);
        let mut best: Option<(f64, ObjectId, Vec<DVec3>)> = None;
        for obj in &self.doc.objects {
            let Some(Ok(t)) = self.cache.get(obj) else { continue };
            for e in &t.edges {
                let pts: Vec<DVec3> = e.iter().map(|p| DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64)).collect();
                for w in pts.windows(2) {
                    let (Some(sa), Some(sb)) = (cam.project(w[0], size), cam.project(w[1], size)) else { continue };
                    let ab = sb - sa;
                    let t = ((px - sa).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
                    let d = px.distance(sa + ab * t);
                    if d > 8.0 || best.as_ref().is_some_and(|b| d >= b.0) {
                        continue;
                    }
                    // The edge point actually under the cursor (in 3D, along its ray).
                    let q = tools::closest_on_segment_to_ray(w[0], w[1], ro, rd);
                    if let Some(h) = hit {
                        // About 10 px of slack at that depth, so faces meeting
                        // at the edge don't hide it.
                        let (o2, d2) = cam.ray(px + DVec2::new(1.0, 0.0), size);
                        let dq = depth(q);
                        let px_world = (o2 + d2 * dq).distance(ro + rd * dq);
                        let tol = 10.0 * px_world + 1e-3;
                        if depth(q) > depth(h) + tol {
                            continue;
                        }
                    }
                    best = Some((d, obj.id, pts.clone()));
                }
            }
        }
        best.map(|(_, id, e)| (id, e))
    }

    /// The floating readout of the current tool: `at` is where it would
    /// first appear (beside the cursor or the thing being sized).
    fn float_tag(&mut self, pane: usize, at: Pos2, text: String) {
        let at = at + vec2(14.0, -34.0);
        match self.float_tag_at {
            Some((p, _)) if p == pane => {}
            _ => self.float_tag_at = Some((pane, at)),
        }
        self.float_text = Some((pane, text, Color32::WHITE));
    }

    /// A dark tag with a grip at `min` (top-left). Returns whether its grip
    /// is being dragged and where the tag is now.
    fn grip_tag(&mut self, ui: &egui::Ui, painter: &egui::Painter, pane: usize, min: Pos2, text: String, color: Color32) -> (bool, Pos2) {
        let galley = painter.layout_no_wrap(text, FontId::monospace(12.0), color);
        let r = Rect::from_min_size(min, galley.size() + vec2(28.0, 8.0));
        painter.rect_filled(r, 6, theme::TEXT);
        painter.galley(r.min + vec2(20.0, 4.0), galley, Color32::WHITE);
        let grip = Rect::from_min_size(r.min, vec2(16.0, r.height()));
        let gresp = ui.interact(grip, ui.scope_id().with(("size-tag", pane)), Sense::DRAG).on_hover_cursor(egui::CursorIcon::Grab);
        let dot = if gresp.hovered() || gresp.dragged() { Color32::WHITE } else { Color32::from_white_alpha(110) };
        for row in -1..=1 {
            for col in [-1.0, 1.0] {
                painter.circle_filled(grip.center() + vec2(2.0 + col * 2.0, row as f32 * 4.0), 1.1, dot);
            }
        }
        self.corner_tag_held |= gresp.hovered() || gresp.dragged();
        (gresp.dragged(), if gresp.dragged() { r.min + gresp.drag_delta() } else { r.min })
    }

    /// Add or remove an edge from the pick; a different solid starts over.
    fn toggle_edge(&mut self, id: ObjectId, edge: &[DVec3]) {
        let Some(mid) = kerf_core::kernel::polyline_mid(edge) else { return };
        let picked = match &mut self.edge_pick {
            Some((pid, pts)) if *pid == id => pts,
            _ => {
                self.edge_pick = Some((id, Vec::new()));
                &mut self.edge_pick.as_mut().unwrap().1
            }
        };
        match picked.iter().position(|p| p.distance(mid) < 1e-6) {
            Some(k) => {
                picked.remove(k);
            }
            None => picked.push(mid),
        }
        if picked.is_empty() {
            self.edge_pick = None;
        }
        // No object highlight while picking edges: it hides which are picked.
        self.selection.clear();
    }

    /// The picked solid as the current size would make it.
    fn edge_recipe(&self) -> Option<kerf_core::SolidRecipe> {
        let (id, edges) = self.edge_pick.as_ref()?;
        let ObjectKind::Solid { recipe } = &self.doc.get(*id)?.kind else { return None };
        let base = Box::new(recipe.clone());
        let edges = edges.clone();
        match self.corner_op() {
            kerf_core::curves::CornerOp::Fillet(r) if r > 0.0 => Some(kerf_core::SolidRecipe::Fillet { base, edges, radius: r }),
            kerf_core::curves::CornerOp::Chamfer(d) if d > 0.0 => {
                Some(kerf_core::SolidRecipe::Chamfer { base, edges, distance: d, distance2: self.chamfer_second() })
            }
            _ => None,
        }
    }

    /// Fillet or chamfer the picked solid edges (Enter).
    fn apply_edges(&mut self) {
        let Some((id, edges)) = self.edge_pick.clone() else { return };
        if self.corner_size() <= 0.0 {
            return self.say("Type a size first", true);
        }
        let op = self.corner_op();
        let second = self.chamfer_second();
        if self.run(Command::EdgeFinish { id, edges, op, second }).is_some() {
            match op {
                kerf_core::curves::CornerOp::Fillet(r) => self.fillet_size = r,
                kerf_core::curves::CornerOp::Chamfer(d) => {
                    self.chamfer_size = d;
                    self.chamfer_size2 = second;
                }
            }
            self.edge_pick = None;
            self.typed.clear();
            self.corner_editing = false;
            self.corner_field2 = false;
        }
    }

    /// Scale factor now: after the base, a typed number is the factor; after
    /// the reference, a typed number is the reference's new length, else
    /// the cursor's distance from the base over the reference's.
    fn scale_factor(&self, cursor: Option<DVec3>) -> f64 {
        let d = &self.draft;
        let typed = self.typed.trim().num().ok().filter(|v| *v > 0.0);
        let on_length = d.points.len() >= 2 && !self.scale_on_factor;
        match (d.points.as_slice(), typed) {
            ([c, r, ..], Some(len)) if on_length => len / c.distance(*r).max(1e-12),
            (_, Some(f)) => f,
            _ if d.factor_set.is_some() => d.factor_set.unwrap(),
            ([_], None) => 1.0,
            ([c, r, ..], None) => cursor.map_or(d.factor, |q| q.distance(*c) / c.distance(*r).max(1e-12)),
            _ => 1.0,
        }
    }

    /// The scale's reference length (base to reference point), once picked.
    fn scale_ref(&self) -> Option<f64> {
        match self.draft.points.as_slice() {
            [c, r, ..] => Some(c.distance(*r)),
            _ => None,
        }
    }

    /// Keep what's typed in the active scale field as the set factor.
    fn commit_scale_field(&mut self) {
        if self.typed.trim().num().ok().filter(|v| *v > 0.0).is_some() {
            self.draft.factor_set = Some(self.scale_factor(None));
        }
        self.typed.clear();
    }

    fn set_scale_field(&mut self, factor: bool) {
        if self.draft.points.len() < 2 {
            return;
        }
        self.commit_scale_field();
        self.scale_on_factor = factor;
    }

    /// Arrows: the factor by 0.1 (Shift 1), the length by 1 (Shift 10),
    /// onto the next multiple of the step.
    fn step_scale(&mut self, up: bool, big: bool) {
        self.commit_scale_field();
        let f = self.draft.factor_set.unwrap_or(self.draft.factor);
        let next = |v: f64, step: f64| if up { ((v / step + 1e-9).floor() + 1.0) * step } else { ((v / step - 1e-9).ceil() - 1.0) * step };
        let f = match self.scale_ref() {
            Some(r) if !self.scale_on_factor => {
                let len = next(f * r, if big { 10.0 } else { 1.0 }).max(0.001);
                len / r.max(1e-12)
            }
            _ => next(f, if big { 1.0 } else { 0.1 }).max(0.001),
        };
        self.draft.factor_set = Some((f * 1e6).round() / 1e6);
        self.draft.factor = self.draft.factor_set.unwrap();
    }

    /// Apply the typed factor (after the base) or length (after the reference).
    fn scale_typed(&mut self) {
        let f = self.scale_factor(None);
        let typed = self.typed.trim().num().ok().filter(|v| *v > 0.0).is_some();
        if !typed && self.draft.factor_set.is_none() && self.draft.points.len() < 2 {
            return self.say("Type a factor above 0, or click a reference point", true);
        }
        if (f - 1.0).abs() < 1e-12 {
            return self.say("That's the same size: type or move to a different scale", true);
        }
        self.typed.clear();
        let ids = self.selection.iter().copied().collect();
        let center = self.draft.points[0];
        self.handle_step(Step::Done(Command::Scale { ids, center, factor: f }));
    }

    /// The measurement the clicks so far would make with the cursor next.
    fn measure_live(&self, cursor: Option<DVec3>) -> Option<Measurement> {
        let q = cursor?;
        match (self.measure_mode, self.measure_pts.as_slice()) {
            (measure::Mode::Distance, [a]) => Some(Measurement::Distance { a: *a, b: q }),
            (measure::Mode::Angle, [a, v]) => Some(Measurement::Angle { a: *a, v: *v, c: q }),
            (measure::Mode::Angle, [a]) => Some(Measurement::Distance { a: *a, b: q }),
            _ => None,
        }
    }

    fn measure_click(&mut self, cursor: Option<DVec3>) {
        let pinned = match self.measure_mode {
            measure::Mode::Edge => match self.measure_hover.take() {
                Some((_, m)) => Some(m),
                None => return self.say("Hover a curve or an edge of a solid", false),
            },
            _ => {
                let Some(p) = cursor else { return };
                self.measure_pts.push(p);
                let need = if self.measure_mode == measure::Mode::Angle { 3 } else { 2 };
                if self.measure_pts.len() < need {
                    return;
                }
                let pts = std::mem::take(&mut self.measure_pts);
                Some(match pts.as_slice() {
                    [a, b] => Measurement::Distance { a: *a, b: *b },
                    [a, v, c] => Measurement::Angle { a: *a, v: *v, c: *c },
                    _ => return,
                })
            }
        };
        if let Some(m) = pinned {
            self.say(format!("Measured: {}", m.label()), false);
            self.measures.push(m);
            self.annot_version += 1;
        }
    }

    /// The curve or visible solid edge under the cursor, measured.
    fn edge_measure_at(&mut self, cam: &Camera, size: DVec2, px: DVec2, occlude: bool) -> Option<Measurement> {
        if let Some(id) = tools::pick(cam, size, px, &self.doc, &mut self.cache) {
            if let Some(ObjectKind::Curve { curve }) = self.doc.get(id).map(|o| &o.kind) {
                return Some(Measurement::Edge { pts: curve.sample(0.01), info: measure::EdgeInfo::of_curve(curve) });
            }
        }
        let (_, pts) = self.edge_at(cam, size, px, occlude)?;
        let info = measure::EdgeInfo::of_points(&pts);
        Some(Measurement::Edge { pts, info })
    }

    /// Round or cut the corner under the cursor (click or Enter).
    fn apply_corner(&mut self) {
        match self.corner_preview.take() {
            Some(_) if self.corner_size() <= 0.0 => self.say("Type a size first", true),
            Some((_, id, at, Ok(_))) => {
                // A typed size sticks for the next corners too.
                let op = self.corner_op();
                self.corner_editing = false;
                self.corner_pinned = None;
                match op {
                    kerf_core::curves::CornerOp::Fillet(r) => self.fillet_size = r,
                    kerf_core::curves::CornerOp::Chamfer(d) => self.chamfer_size = d,
                }
                self.typed.clear();
                self.run(Command::Corner { id, near: at, op });
                self.hover = None;
            }
            Some((_, _, _, Err(e))) => self.say(e, true),
            None => self.say("Hover a corner of a curve (where two straight sides meet)", false),
        }
    }

    /// Fillet radius or chamfer distance in use: the typed number if any,
    /// else the last one used.
    fn corner_op(&self) -> kerf_core::curves::CornerOp {
        let stored = if self.tool == Tool::Chamfer { self.chamfer_size } else { self.fillet_size };
        let size = if self.corner_field2 {
            stored
        } else if self.corner_editing || !self.typed.is_empty() {
            // `3,1` (an uneven chamfer): the first number.
            let first = if self.tool == Tool::Chamfer { self.typed.split(',').next().unwrap_or("") } else { self.typed.as_str() };
            first.trim().num().unwrap_or(0.0).max(0.0)
        } else {
            stored
        };
        if self.tool == Tool::Chamfer {
            kerf_core::curves::CornerOp::Chamfer(size)
        } else {
            kerf_core::curves::CornerOp::Fillet(size)
        }
    }

    /// An uneven chamfer's second distance (`3,1` typed, or the last used),
    /// solid edges only.
    fn chamfer_second(&self) -> Option<f64> {
        if self.tool != Tool::Chamfer || self.edge_pick.is_none() {
            return None;
        }
        if self.corner_field2 {
            // Typing into Other side: what's typed (empty: even).
            if self.typed.trim().is_empty() && !self.corner_editing {
                return self.chamfer_size2;
            }
            return self.typed.trim().num().ok().filter(|v| *v > 0.0);
        }
        match self.typed.split_once(',') {
            Some((_, b)) => b.trim().num().ok().filter(|v| *v > 0.0),
            None => self.chamfer_size2,
        }
    }

    /// `3,1` becomes `1,3`; an even chamfer stays as it is.
    fn swap_chamfer(&mut self) {
        self.commit_corner_typed();
        let (Some(b), a) = (self.chamfer_size2, self.chamfer_size) else {
            return self.say("Set Other side for a ramp first; swap then flips which face gets which", false);
        };
        self.chamfer_size = b;
        self.chamfer_size2 = Some(a);
    }

    /// Fillet/Chamfer: what's typed goes into its field (the size, or a
    /// chamfer's Other side), and sticks as the size in use.
    fn commit_corner_typed(&mut self) {
        let t = std::mem::take(&mut self.typed);
        let editing = std::mem::replace(&mut self.corner_editing, false);
        let t = t.trim();
        if self.corner_field2 {
            if t.is_empty() {
                if editing {
                    self.chamfer_size2 = None;
                }
            } else if let Ok(v) = t.num() {
                self.chamfer_size2 = (v > 0.0).then_some(v);
            }
            return;
        }
        let (first, second) = match t.split_once(',') {
            Some((a, b)) => (a, Some(b)),
            None => (t, None),
        };
        if let Ok(v) = first.trim().num() {
            if v > 0.0 {
                if self.tool == Tool::Chamfer { self.chamfer_size = v } else { self.fillet_size = v }
            }
        }
        if let Some(b) = second {
            self.chamfer_size2 = b.trim().num().ok().filter(|v| *v > 0.0);
        }
    }

    fn set_corner_field(&mut self, second: bool) {
        self.commit_corner_typed();
        self.typed_open = false;
        self.corner_field2 = second && self.tool == Tool::Chamfer && self.edge_pick.is_some();
    }

    /// Fillet/Chamfer: arrows step the active size to the next 0.1 (Shift 1).
    fn step_corner(&mut self, up: bool, big: bool) {
        let step = if big { 1.0 } else { 0.1 };
        let cur = if self.corner_field2 { self.chamfer_second().unwrap_or(self.corner_size()) } else { self.corner_size() };
        self.commit_corner_typed();
        let next = if up { ((cur / step + 1e-9).floor() + 1.0) * step } else { ((cur / step - 1e-9).ceil() - 1.0) * step };
        let next = (next.max(step) * 1e6).round() / 1e6;
        if self.corner_field2 {
            self.chamfer_size2 = Some(next);
        } else if self.tool == Tool::Chamfer {
            self.chamfer_size = next;
        } else {
            self.fillet_size = next;
        }
    }

    fn corner_size(&self) -> f64 {
        match self.corner_op() {
            kerf_core::curves::CornerOp::Fillet(v) | kerf_core::curves::CornerOp::Chamfer(v) => v,
        }
    }

    /// The curve corner nearest the pixel, within 20 px.
    fn corner_at(&self, cam: &Camera, size: DVec2, px: DVec2) -> Option<(ObjectId, DVec3)> {
        let mut best: Option<(f64, ObjectId, DVec3)> = None;
        for obj in &self.doc.objects {
            let ObjectKind::Curve { curve } = &obj.kind else { continue };
            for c in kerf_core::curves::corners(curve) {
                let Some(s) = cam.project(c, size) else { continue };
                let d = s.distance(px);
                if d < 20.0 && best.is_none_or(|b| d < b.0) {
                    best = Some((d, obj.id, c));
                }
            }
        }
        best.map(|(_, id, c)| (id, c))
    }

    /// Annotate toggle, shape, color and clear, in the top bar.
    fn annotation_bar(&mut self, ui: &mut egui::Ui) {
        // The pencil opens (or puts away) the floating Marks palette.
        let resp = IconButton::new(Icon::Pencil, "Annotate").strong(self.marks_palette).show(ui);
        self.palette_at = Some(resp.rect.center_bottom());
        if resp.clicked() {
            if self.marks_palette {
                self.close_marks_palette();
            } else {
                self.set_tool(Tool::Annotate);
            }
        }
    }

    fn close_marks_palette(&mut self) {
        self.marks_palette = false;
        self.annot_stroke = None;
        if self.tool == Tool::Annotate {
            self.set_tool(Tool::Select);
        }
    }

    /// Floating, movable palette: shapes on top; colors, show/hide and
    /// clearing below. Closing it puts the pen away.
    fn marks_palette(&mut self, ctx: &egui::Context) {
        if !self.marks_palette {
            return;
        }
        let mut open = true;
        let mut win = egui::Window::new("Marks")
            .id(egui::Id::unique("marks-palette"))
            .title_bar(false)
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin { left: 4, right: 4, top: 4, bottom: 4 }))
            .collapsible(false)
            .resizable(false)
            .movable(true)
            .pivot(Align2::CENTER_TOP);
        // Keep it over the viewports: not on the top bar, status bar or toolbar.
        let area = self.pane_rects.iter().flatten().copied().reduce(|a, b| a.union(b)).map(|a| a.shrink(4.0));
        if let Some(area) = area {
            win = win.constrain_to(area);
        }
        // Opens centered under the pencil, tucked against the top of the views;
        // after that it stays wherever it's dragged.
        if let Some(p) = self.palette_at {
            let at = Pos2::new(p.x, area.map_or(p.y + 6.0, |a| a.top()));
            win = if std::mem::take(&mut self.palette_reset) { win.current_pos(at) } else { win.default_pos(at) };
        }
        win.show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                // Grip on the left (drag anywhere on the palette to move it).
                let (r, resp) = ui.allocate_exact_size(vec2(12.0, 32.0), Sense::hover());
                let dot = if resp.hovered() { theme::MUTED } else { theme::DISABLED };
                for row in -1..=1 {
                    for col in [-1.0, 1.0] {
                        ui.painter().circle_filled(r.center() + vec2(col * 2.5, row as f32 * 5.0), 1.25, dot);
                    }
                }
                let shapes = [Shape::Free, Shape::Line, Shape::Arrow, Shape::Circle, Shape::Rect];
                let sel = shapes.iter().position(|s| *s == self.annot_shape).unwrap_or(0);
                if let Some(k) = widgets::segmented(
                    ui,
                    &[
                        SegItem::Icon(Icon::Squiggle, "Free draw"),
                        SegItem::Icon(Icon::MarkLine, "Line"),
                        SegItem::Icon(Icon::MarkArrow, "Arrow (points where you click the end)"),
                        SegItem::Icon(Icon::Circle, "Circle"),
                        SegItem::Icon(Icon::Rectangle, "Rectangle"),
                    ],
                    sel,
                ) {
                    self.annot_shape = shapes[k];
                    self.set_tool(Tool::Annotate);
                }
                ui.add_space(4.0);
                for ink in Ink::ALL {
                    let (r, resp) = ui.allocate_exact_size(vec2(24.0, 32.0), Sense::click());
                    let c = r.center();
                    if self.annot_ink == ink {
                        ui.painter().circle_stroke(c, 10.0, Stroke::new(1.5, theme::TEXT));
                    } else if resp.hovered() {
                        ui.painter().circle_stroke(c, 10.0, Stroke::new(1.0, theme::BORDER_STRONG));
                    }
                    ui.painter().circle_filled(c, 7.0, ink.color());
                    if resp.on_hover_text(ink.name()).clicked() {
                        self.annot_ink = ink;
                        self.set_tool(Tool::Annotate);
                    }
                }
                ui.add_space(4.0);
                let (icon, tip) = if self.show_marks { (Icon::Eye, "Hide marks") } else { (Icon::EyeOff, "Show marks") };
                if IconButton::new(icon, tip).show(ui).clicked() {
                    self.show_marks = !self.show_marks;
                    if !self.show_marks && self.tool == Tool::Annotate {
                        self.set_tool(Tool::Select);
                    }
                    self.annot_selected = None;
                    self.annot_version += 1;
                    self.shot_pending = true;
                }
                let any_done = self.annotations.iter().any(|a| a.done);
                if IconButton::new(Icon::ClearDone, "Clear finished marks (the ones Claude checked off)").enabled(any_done).show(ui).clicked() {
                    self.clear_done();
                }
                let any = !self.annotations.is_empty() || !self.claude_marks.is_empty();
                if IconButton::new(Icon::Eraser, "Clear all marks, yours and Claude's").enabled(any).show(ui).clicked() {
                    self.clear_annotations();
                }
                // Close on the right.
                let (r, resp) = ui.allocate_exact_size(vec2(24.0, 32.0), Sense::click());
                let c = if resp.hovered() { theme::TEXT } else { theme::MUTED };
                if resp.hovered() {
                    ui.painter().rect_filled(Rect::from_center_size(r.center(), vec2(22.0, 22.0)), 4, theme::HOVER);
                }
                let k = 4.0;
                ui.painter().line_segment([r.center() + vec2(-k, -k), r.center() + vec2(k, k)], Stroke::new(1.25, c));
                ui.painter().line_segment([r.center() + vec2(-k, k), r.center() + vec2(k, -k)], Stroke::new(1.25, c));
                if resp.on_hover_text("Close (puts the pen away)").clicked() {
                    open = false;
                }
            });
        });
        if !open {
            self.close_marks_palette();
        }
    }

    /// Answer `kerf send` and keep `~/.kerf/live/` current for Claude. Runs
    /// from `App::logic`, which eframe keeps calling while the window isn't
    /// drawn (covered, in another space, minimized). macOS stops asking a
    /// hidden window to draw, so in `ui` this used to stall until the window
    /// was touched again.
    fn live_logic(&mut self, ctx: &egui::Context) {
        ctx.request_repaint_after(Duration::from_millis(300));
        if self.cmd_checked.elapsed() > Duration::from_millis(250) {
            self.cmd_checked = Instant::now();
            self.claude_busy = live::claude_busy();
            // The ghost file comes and goes with `kerf try --show` / `--clear` / `kerf send`.
            match std::fs::read_to_string(live::dir().join("ghost.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) {
                Some(g) => {
                    let at = g["at_ms"].as_u64().unwrap_or(0);
                    if self.ghost.as_ref().is_none_or(|(a, _, _)| *a != at) {
                        let ids = g["ids"].as_array().map(|a| a.iter().filter_map(|v| v.as_u64()).collect()).unwrap_or_default();
                        self.ghost = g["doc"].as_str().and_then(|p| Document::load(std::path::Path::new(p)).ok()).map(|d| (at, d, ids));
                    }
                }
                None => self.ghost = None,
            }
            if let Some((id, cmds)) = live::take_commands() {
                let result = match self.run_batch(&cmds) {
                    Ok(lines) => serde_json::json!({ "id": id, "ok": true, "results": lines }),
                    Err(e) => serde_json::json!({ "id": id, "ok": false, "error": e }),
                };
                let _ = live::write_json("commands-result.json", &result);
                self.live_key = 0;
            }
        }
        if self.shot_rev != self.revision {
            self.shot_rev = self.revision;
            self.shot_pending = true;
        }

        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (self.revision, self.annot_version, self.dirty, self.active).hash(&mut h);
            self.selection.iter().for_each(|id| id.hash(&mut h));
            self.path.hash(&mut h);
            for c in &self.cameras {
                [c.target.x, c.target.y, c.target.z, c.scale, c.distance, c.yaw, c.pitch].map(f64::to_bits).hash(&mut h);
            }
            for r in self.pane_rects.iter().flatten() {
                [r.min.x, r.min.y, r.max.x, r.max.y].map(f32::to_bits).hash(&mut h);
            }
            h.finish()
        };
        if key != self.live_key && self.live_written.elapsed() > Duration::from_millis(250) {
            let state = self.live_state();
            // The exact document (unsaved edits too) for `kerf inspect` / `kerf try`.
            // With its markup and views too, so a crash can bring it all back.
            let mut doc = self.doc.clone();
            doc.annotations = self.saved_notes();
            doc.views = self.saved_views();
            if let Ok(doc) = serde_json::to_value(&doc) {
                let _ = live::write_json("document.kerf", &doc);
            }
            if live::write_json("state.json", &state).is_ok() {
                self.live_key = key;
                self.live_written = Instant::now();
            }
        }
    }

    /// Answer `kerf look` (screenshots and off-screen renders). These need
    /// the window drawn, so they stay in `ui`.
    fn live_tick(&mut self, ctx: &egui::Context) {
        if self.look_checked.elapsed() > Duration::from_millis(250) {
            self.look_checked = Instant::now();
            if live::take_look_request() {
                self.shot_pending = true;
                self.live_key = 0;
            }
            if let Some(req) = live::take_render_request() {
                let result = self.render_offscreen(&req);
                let _ = live::write_json("render-result.json", &result);
            }
        }

        let drawing = self.annot_stroke.as_ref().is_some_and(|s| s.moved);
        if self.shot_pending && !drawing && self.shot_last.elapsed() > Duration::from_millis(400) {
            let views = (0..4)
                .filter_map(|i| self.pane_rects[i].map(|r| (self.cameras[i].kind.label().to_ascii_lowercase(), r)))
                .collect();
            live::capture(ctx, views);
            self.shot_pending = false;
            self.shot_last = Instant::now();
        }
    }

    /// Apply commands from Claude (`kerf send`) as one undoable step.
    /// All or nothing: any failure restores the document.
    fn run_batch(&mut self, cmds: &[String]) -> Result<Vec<String>, String> {
        // Marks and done/reopen ride along with model commands: the model
        // part runs first (all or nothing), then these.
        let (collab, model): (Vec<String>, Vec<String>) = cmds.iter().cloned().partition(|c| Collab::is_collab(c));
        let mut lines = if model.is_empty() { Vec::new() } else { self.run_model_batch(&model)? };
        for c in &collab {
            lines.push(self.run_collab(c)?);
        }
        Ok(lines)
    }

    fn run_model_batch(&mut self, cmds: &[String]) -> Result<Vec<String>, String> {
        match cmds {
            [one] if one.trim() == "undo" => {
                let ok = !self.undo.is_empty();
                self.undo();
                return if ok { Ok(vec!["undo -> ok".into()]) } else { Err("nothing to undo".into()) };
            }
            // `select 1 2`, `select all`, `select none`: lets Claude point things out.
            [one] if one.trim().starts_with("select") => {
                let args: Vec<&str> = one.split_whitespace().skip(1).collect();
                let ids: BTreeSet<ObjectId> = match args.as_slice() {
                    ["all"] => self.doc.objects.iter().map(|o| o.id).collect(),
                    ["none"] | [] => BTreeSet::new(),
                    list => {
                        let mut ids = BTreeSet::new();
                        for a in list {
                            let id: ObjectId = a.trim_start_matches('#').parse().map_err(|_| format!("`{a}` is not an object id"))?;
                            if self.doc.get(id).is_none() {
                                return Err(format!("no object {id}"));
                            }
                            ids.insert(id);
                        }
                        ids
                    }
                };
                let n = ids.len();
                self.selection = ids;
                return Ok(vec![format!("{one} -> {n} selected")]);
            }
            [one] if one.trim() == "redo" => {
                let ok = !self.redo.is_empty();
                self.redo();
                return if ok { Ok(vec!["redo -> ok".into()]) } else { Err("nothing to redo".into()) };
            }
            _ => {}
        }
        let before = self.doc.clone();
        // `$1`, `$last`… refer back to what earlier lines made (one undo step).
        let lines = match command::run_batch(&mut self.doc, cmds) {
            Ok(lines) => lines,
            Err(e) => {
                self.doc = before;
                let msg = format!("{e:#}");
                self.say(format!("Claude's change failed: {msg}"), true);
                return Err(msg);
            }
        };
        self.undo.push(Snap::Doc(before));
        self.redo.clear();
        self.cancel_draft();
        self.changed();
        self.say(format!("Claude made {} change(s). ⌘Z undoes them.", cmds.len()), false);
        Ok(lines)
    }

    /// Render a view with its own camera, off screen, without touching the
    /// user's views: `{id, view, fit: [ids], size: [w,h], doc: path?, mode}`.
    /// The doc is the open one unless a path is given (`kerf try`'s copy).
    fn render_offscreen(&mut self, req: &serde_json::Value) -> serde_json::Value {
        use serde_json::json;
        let id = req["id"].as_str().unwrap_or("").to_string();
        let fail = |e: String| json!({ "id": id, "ok": false, "error": e });
        let other = match req["doc"].as_str() {
            Some(p) => match Document::load(std::path::Path::new(p)) {
                Ok(d) => Some(d),
                Err(e) => return fail(format!("couldn't open {p}: {e:#}")),
            },
            None => None,
        };
        let doc = other.clone().unwrap_or_else(|| self.doc.clone());
        let cache = if other.is_some() { &mut self.render_cache } else { &mut self.cache };
        let view = match req["view"].as_str().unwrap_or("iso") {
            "top" => ViewKind::Top,
            "front" => ViewKind::Front,
            "right" => ViewKind::Right,
            _ => ViewKind::Perspective,
        };
        let w = req["size"][0].as_u64().unwrap_or(1200).clamp(64, 4096) as u32;
        let h = req["size"][1].as_u64().unwrap_or(900).clamp(64, 4096) as u32;
        let ppp = 2.0f32;
        let size = DVec2::new(w as f64 / ppp as f64, h as f64 / ppp as f64);
        // Fit the asked-for objects (or everything).
        let fit: Vec<ObjectId> = req["fit"].as_array().map(|a| a.iter().filter_map(|v| v.as_u64()).collect()).unwrap_or_default();
        let mut sub = doc.clone();
        if !fit.is_empty() {
            sub.objects.retain(|o| fit.contains(&o.id));
            if sub.objects.is_empty() {
                return fail(format!("no objects {fit:?}"));
            }
        }
        let mut cam = Camera::new(view);
        match scene::bounds(&sub, cache) {
            Some((lo, hi)) => cam.fit(lo, hi, size),
            None if !doc.objects.is_empty() => return fail("nothing to fit".into()),
            None => {}
        }
        if let (Some(y), Some(p)) = (req["yaw"].as_f64(), req["pitch"].as_f64()) {
            cam.yaw = y.to_radians();
            cam.pitch = p.to_radians();
            if let Some((lo, hi)) = scene::bounds(&sub, cache) {
                cam.fit(lo, hi, size);
            }
        }
        let mode = match req["mode"].as_str() {
            Some("wireframe") => DisplayMode::Wireframe,
            Some("xray") => DisplayMode::XRay,
            _ => DisplayMode::Shaded,
        };
        // Highlight objects (try: what changed) in Claude's violet.
        let marked: BTreeSet<ObjectId> = req["highlight"].as_array().map(|a| a.iter().filter_map(|v| v.as_u64()).collect()).unwrap_or_default();
        let (mut data, errors) = scene::build(&doc, cache, &BTreeSet::new(), None, &Preview::default(), self.show_isos, &marked, &mut self.preview_cache);
        if let Some(e) = errors.first() {
            return fail(e.clone());
        }
        let sil_tris = std::mem::take(&mut data.silhouette);
        let silhouette = scene::silhouettes(&sil_tris, &cam);
        let grid = scene::grid(&cam, size, self.show_grid, self.grid);
        let vp = cam.view_proj_f32(size);
        let eye = if cam.is_ortho() {
            let b = cam.back();
            [b.x as f32, b.y as f32, b.z as f32, 0.0]
        } else {
            let e = cam.eye();
            [e.x as f32, e.y as f32, e.z as f32, 1.0]
        };
        let rs = &self.render_state;
        self.renderer.set_scene(&rs.device, &data);
        let frame = PaneFrame { size_px: [w, h], pixels_per_point: ppp, view_proj: vp, eye, mode, grid: &grid, overlay: &[], silhouette: &silhouette };
        const OFFSCREEN: usize = 6;
        {
            let mut egui_renderer = rs.renderer.write();
            self.renderer.render_pane(&rs.device, &rs.queue, &mut egui_renderer, OFFSCREEN, &frame);
        }
        let pixels = self.renderer.read_pane(&rs.device, &rs.queue, OFFSCREEN);
        // Put the user's scene back on the next frame.
        self.scene_key = None;
        self.frame_keys = [0; 4];
        let Some((w, h, px)) = pixels else { return fail("couldn't read the render back".into()) };
        let colors: Vec<Color32> = px.chunks_exact(4).map(|c| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])).collect();
        let name = format!("render-{}.png", id.replace(|c: char| !c.is_ascii_alphanumeric() && c != '-', "_"));
        match live::write_png(&live::dir().join(&name), w as usize, h as usize, &colors) {
            Ok(()) => json!({ "id": id, "ok": true, "file": live::dir().join(&name).display().to_string() }),
            Err(e) => fail(format!("{e:#}")),
        }
    }

    fn live_state(&mut self) -> serde_json::Value {
        use serde_json::json;
        let r3 = |p: DVec3| [(p.x * 1000.0).round() / 1000.0, (p.y * 1000.0).round() / 1000.0, (p.z * 1000.0).round() / 1000.0];
        let objects: Vec<_> = self
            .doc
            .objects
            .clone()
            .iter()
            .map(|o| {
                let bbox = match self.cache.get(o) {
                    Some(Ok(t)) => Some((t.min, t.max)),
                    _ => None,
                };
                kerf_core::report::object_json(o, bbox)
            })
            .collect();
        let panes: Vec<_> = (0..4)
            .map(|i| {
                let c = &self.cameras[i];
                let rect = self.pane_rects[i].map(|r| {
                    let k = self.ppp;
                    [(r.min.x * k).round(), (r.min.y * k).round(), (r.width() * k).round(), (r.height() * k).round()]
                });
                json!({
                    "index": i,
                    "view": c.kind.label(),
                    "visible": rect.is_some(),
                    "display": format!("{:?}", self.modes[i]),
                    "rect_in_window_px": rect,
                    "screenshot": format!("view-{}.png", c.kind.label().to_ascii_lowercase()),
                    "camera": {
                        "ortho": c.is_ortho(),
                        "target": r3(c.target),
                        "looking_from": r3(c.back()),
                        "units_per_logical_px": if c.is_ortho() { json!(c.scale) } else { json!(null) },
                        "distance": if c.is_ortho() { json!(null) } else { json!(c.distance) },
                        "yaw_deg": c.yaw.to_degrees(),
                        "pitch_deg": c.pitch.to_degrees(),
                    },
                })
            })
            .collect();
        let annotations: Vec<_> = self
            .annotations
            .clone()
            .iter()
            .map(|a| {
                let mut v = annotate::analyze(a, &self.doc, &mut self.cache);
                v["status"] = json!(if a.done { "done" } else { "open" });
                v
            })
            .collect();
        let claude_marks: Vec<_> = self
            .claude_marks
            .iter()
            .map(|m| {
                let target = match &m.target {
                    MarkTarget::Point(p) => json!({ "point": r3(*p) }),
                    MarkTarget::Object(id) => json!({ "object": id }),
                };
                json!({ "tag": annotate::letter(m.id), "target": target, "label": m.label })
            })
            .collect();
        let note = if self.path.is_none() {
            Some("Untitled document: edit it with `kerf send` (goes to the running app), not `kerf run`.")
        } else if self.dirty {
            Some("The app has unsaved edits: use `kerf send` (edits the open document), not `kerf run` on the file.")
        } else {
            None
        };
        json!({
            "updated_ms": live::now_ms() as u64,
            "pid": std::process::id(),
            "document": {
                "path": self.path.as_ref().map(|p| p.display().to_string()),
                "dirty": self.dirty,
                "note": note,
                "objects": objects,
                "layers": self.doc.layers,
                "current_layer": self.doc.current_layer,
            },
            "units": "mm",
            "grid": { "minor_spacing": self.grid.minor, "major_every": 10, "adaptive": self.grid.adaptive, "snap": self.snaps.grid },
            "selection": self.selection.iter().collect::<Vec<_>>(),
            "active_view": self.cameras[self.active].kind.label(),
            "panes": panes,
            "annotations": annotations,
            "claude_marks": claude_marks,
            "measurements": self.measures.iter().map(|m| m.json()).collect::<Vec<_>>(),
            "marks_visible": self.show_marks,
        })
    }

    /// A polar array's ghost copies (the original is the first, so not here),
    /// capped so a heavy part times many copies stays quick to draw.
    fn array_ghosts(&self) -> Option<(BTreeSet<ObjectId>, Vec<kerf_core::xform::Xform>)> {
        let &center = self.draft.points.first()?;
        let n = self.draft.count;
        if self.tool != Tool::Array || n < 2 {
            return None;
        }
        let axis = self.draft.plane.unwrap_or(ViewKind::Top).plane_normal().abs();
        let a = self.draft.angle;
        let full = (a.abs() - std::f64::consts::TAU).abs() < 1e-9;
        let step = if full { a / n as f64 } else { a / (n - 1) as f64 };
        // Triangles per copy, from what's already drawn.
        let tris: usize = self
            .selection
            .iter()
            .filter_map(|id| self.cache_peek(*id))
            .sum::<usize>()
            .max(1);
        let budget = 3_000_000 / tris;
        let shown = (n - 1).min(budget.max(1));
        // Spread the shown ones across the whole array if capped.
        let xs = (0..shown)
            .map(|j| 1 + j * (n - 1) / shown)
            .map(|k| kerf_core::xform::Xform::rotation(center, axis, step * k as f64))
            .collect();
        Some((self.selection.clone(), xs))
    }

    /// How many triangles an object's current drawing has (0 if not built).
    fn cache_peek(&self, id: ObjectId) -> Option<usize> {
        let obj = self.doc.get(id)?;
        match &obj.kind {
            ObjectKind::Solid { .. } => self.cache.peek(obj).map(|t| t.indices.len() / 3),
            ObjectKind::Curve { .. } => Some(1),
        }
    }

    fn preview(&self) -> Preview {
        if let Some(copies) = self.array_ghosts() {
            return Preview { copies: Some(copies), ..Preview::default() };
        }
        match &self.drag {
            Some(Drag::Move { ids, delta, .. }) => Preview { offset: Some((ids.clone(), *delta)), ..Preview::default() },
            Some(Drag::Grip { id, current, .. }) => Preview { replace: Some((*id, current.clone())), ..Preview::default() },
            Some(Drag::Box { .. }) | None if self.tool == Tool::Scale && !self.draft.points.is_empty() && (self.draft.factor - 1.0).abs() > 1e-9 => {
                let x = kerf_core::xform::Xform::scaling(self.draft.points[0], self.draft.factor);
                Preview { xform: Some((self.selection.clone(), x)), ..Preview::default() }
            }
            Some(Drag::Box { .. }) | None if self.tool == Tool::Move && self.draft.points.len() == 1 && self.draft.move_delta.length() > 1e-9 => {
                Preview { offset: Some((self.selection.clone(), self.draft.move_delta)), ..Preview::default() }
            }
            Some(Drag::Box { .. }) | None if self.tool == Tool::Rotate && self.draft.points.len() == 2 => {
                let axis = self.draft.plane.unwrap_or(ViewKind::Top).plane_normal();
                let x = kerf_core::xform::Xform::rotation(self.draft.points[0], axis, self.draft.angle);
                Preview { xform: Some((self.selection.clone(), x)), ..Preview::default() }
            }
            Some(Drag::Box { .. }) | None if self.tool == Tool::Mirror && self.draft.points.len() == 1 => {
                let normal = self.draft.plane.unwrap_or(ViewKind::Top).plane_normal();
                let x = self.cursor.and_then(|c| kerf_core::xform::Xform::reflection(self.draft.points[0], c.1, normal));
                match x {
                    Some(x) => Preview { xform: Some((self.selection.clone(), x)), copy: !self.draft.mirror_delete, ..Preview::default() },
                    None => Preview::default(),
                }
            }
            Some(Drag::Box { .. }) | None if matches!(self.tool, Tool::Fillet | Tool::Chamfer) && self.edge_pick.is_some() => {
                match (self.edge_recipe(), &self.edge_pick) {
                    (Some(r), Some((id, _))) if !self.edge_preview_bad => Preview { solid: Some((*id, r)), ..Preview::default() },
                    _ => Preview::default(),
                }
            }
            Some(Drag::Box { .. }) | None if matches!(self.tool, Tool::Fillet | Tool::Chamfer) => match &self.corner_preview {
                Some((_, id, _, Ok(c))) => Preview { replace: Some((*id, c.clone())), ..Preview::default() },
                _ => Preview::default(),
            },
            Some(Drag::Box { .. }) | None => Preview::default(),
        }
    }

    /// Control point under the cursor first, then an object (selecting it
    /// if needed). Empty space starts a selection box in flat views, or in
    /// Perspective with ⌘ held (a plain drag there orbits), or anywhere with
    /// RHINO_NAV.
    fn start_drag(&mut self, pane: usize, cam: &Camera, size: DVec2, px: DVec2, shift: bool, cmd: bool) -> Option<Drag> {
        for id in self.selection.clone().into_iter().filter(|_| self.show_points) {
            let Some(ObjectKind::Curve { curve }) = self.doc.get(id).map(|o| o.kind.clone()) else { continue };
            for (index, g) in kerf_core::curves::grips(&curve).into_iter().enumerate() {
                if cam.project(g.pos, size).is_some_and(|s| s.distance(px) < 8.0) {
                    return Some(Drag::Grip { pane, id, index, start: g.pos, to: g.pos, original: curve.clone(), current: curve });
                }
            }
        }
        let Some(hit) = tools::pick_preferring(cam, size, px, &self.doc, &mut self.cache, &self.selection) else {
            return (RHINO_NAV || cam.is_ortho() || cmd).then(|| Drag::Box {
                pane,
                start: px,
                end: px,
                additive: shift,
                cam: cam.clone(),
                size,
            });
        };
        if !self.selection.contains(&hit) {
            if !shift {
                self.selection.clear();
            }
            self.selection.insert(hit);
        }
        let origin = tools::surface_hit(cam, size, px, &self.doc, &mut self.cache)
            .filter(|h| self.selection.contains(&h.0))
            .map(|h| h.1)
            .or_else(|| cam.plane_point(px, size))?;
        Some(Drag::Move { pane, ids: self.selection.clone(), origin, delta: DVec3::ZERO, axis: None })
    }

    fn update_drag(&mut self, cam: &Camera, size: DVec2, px: DVec2, step: f64, alt: bool, shift: bool) {
        let (r, u) = cam.kind.plane_axes();
        let snaps = Snaps { osnap: self.snaps.osnap && !alt, ..self.snaps.clone() };
        match self.drag.as_mut() {
            Some(Drag::Move { origin, delta, axis, .. }) => {
                let Some(p) = cam.plane_point_at(px, size, *origin) else { return };
                let mut d = p - *origin;
                let (mut dr, mut du) = (d.dot(r), d.dot(u));
                if shift {
                    (dr, du) = tools::shift_axis_lock((dr, du), (delta.dot(r), delta.dot(u)), axis, cam.units_per_pixel(size) * 4.0);
                } else {
                    *axis = None;
                    if snaps.ortho {
                        if dr.abs() >= du.abs() { du = 0.0 } else { dr = 0.0 }
                    }
                }
                if snaps.grid {
                    dr = (dr / step).round() * step;
                    du = (du / step).round() * step;
                }
                d = r * dr + u * du;
                *delta = d;
            }
            Some(Drag::Grip { id, index, start, to, original, current, .. }) => {
                let (id, index, start) = (*id, *index, *start);
                // Snap to other objects' points, not this curve's own old ones.
                let mut others = self.doc.clone();
                others.remove(id);
                let snapped = tools::snap(cam, size, px, &others, &mut self.cache, &snaps, step, Some(start), &[], &[], start);
                if let Some(sn) = snapped {
                    if let Some(c) = kerf_core::curves::move_grip(original, index, sn.point) {
                        *to = sn.point;
                        *current = c;
                    }
                }
            }
            Some(Drag::Box { end, .. }) => *end = px,
            None => {}
        }
    }

    fn finish_drag(&mut self) {
        match self.drag.take() {
            Some(Drag::Move { ids, delta, .. }) if delta.length() > 1e-9 => {
                self.run(Command::Move { ids: ids.into_iter().collect(), delta });
            }
            Some(Drag::Grip { id, index, start, to, .. }) if to.distance(start) > 1e-9 => {
                self.run(Command::MoveGrip { id, index, to });
            }
            Some(Drag::Box { start, end, additive, cam, size, .. }) => {
                let mut hits = tools::objects_inside(&cam, size, start, end, &self.doc, &mut self.cache);
                hits.retain(|id| self.selectable(*id));
                if !additive {
                    self.selection.clear();
                }
                let n = hits.len();
                self.selection.extend(hits);
                self.say(
                    match n {
                        0 => "Nothing fully inside the box".to_string(),
                        n => format!("Selected {n} object(s)"),
                    },
                    false,
                );
            }
            _ => {}
        }
    }

    fn copy_selection(&mut self, cut: bool) {
        let kinds: Vec<ObjectKind> =
            self.doc.objects.iter().filter(|o| self.selection.contains(&o.id)).map(|o| o.kind.clone()).collect();
        if kinds.is_empty() {
            return self.say("Nothing selected to copy", true);
        }
        let json = serde_json::json!({ "kerf_clipboard": 1, "objects": kinds });
        self.clipboard_out = serde_json::to_string(&json).ok();
        let n = kinds.len();
        self.clipboard = kinds;
        if cut {
            self.delete_selection();
            self.say(format!("Cut {n} object(s)"), false);
        } else {
            self.say(format!("Copied {n} object(s)"), false);
        }
    }

    /// Paste from the system clipboard if it holds Kerf objects, else from
    /// the last copy in this session. Lands in place, selected.
    fn paste(&mut self, text: &str) {
        let from_system = serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .filter(|v| v["kerf_clipboard"].is_number())
            .and_then(|v| serde_json::from_value::<Vec<ObjectKind>>(v["objects"].clone()).ok());
        let kinds = from_system.unwrap_or_else(|| self.clipboard.clone());
        if kinds.is_empty() {
            return self.say("Nothing to paste", true);
        }
        if let Some(Outcome::Changed { created, .. }) = self.run(Command::AddObjects(kinds)) {
            self.selection = created.into_iter().collect();
        }
    }

    fn toggle_max(&mut self, i: usize) {
        self.layout = match self.layout {
            Layout::Single(_) => Layout::Four,
            Layout::Four => Layout::Single(i),
        };
        self.active = i;
    }
}

fn tag(painter: &egui::Painter, at: Pos2, text: &str) {
    tag_colored(painter, at, text, Color32::WHITE);
}

/// `tag` with its text in another color (red for an out-of-range size).
fn tag_colored(painter: &egui::Painter, at: Pos2, text: &str, color: Color32) {
    let font = FontId::monospace(12.0);
    let galley = painter.layout_no_wrap(text.to_string(), font, color);
    let r = Rect::from_min_size(at + vec2(14.0, -34.0), galley.size() + vec2(16.0, 8.0));
    painter.rect_filled(r, 6, theme::TEXT);
    painter.galley(r.min + vec2(8.0, 4.0), galley, Color32::WHITE);
}

/// One thing the command box knows: a tool to start, a text command, or both.
struct CommandEntry {
    word: &'static str,
    what: &'static str,
    /// The typed form, empty when it's only a tool or action.
    usage: &'static str,
    tool: Option<Tool>,
}

/// Everything the command box can do. A bare word starts the tool; with
/// arguments it runs the text command (same grammar as `kerf send`).
fn command_entries() -> &'static [CommandEntry] {
    use std::sync::OnceLock;
    static ENTRIES: OnceLock<Vec<CommandEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let e = |word, what, usage, tool| CommandEntry { word, what, usage, tool };
        vec![
            e("polyline", "draw lines point to point", "polyline x,y x,y … [close]", Some(Tool::Polyline)),
            e("line", "a single line", "line x,y x,y", None),
            e("rect", "rectangle from two corners", "rect x,y x,y", Some(Tool::Rectangle)),
            e("circle", "circle from center and radius", "circle x,y radius", Some(Tool::Circle)),
            e("arc", "arc through three points", "arc start through end", None),
            e("polygon", "regular polygon (hexagon...)", "polygon x,y sides size [flats|side]", Some(Tool::Polygon)),
            e("ellipse", "ellipse from center and two radii", "ellipse x,y rx ry [angle]", Some(Tool::Ellipse)),
            e("ellipsoid", "ellipsoid primitive", "ellipsoid x,y[,z] rx ry rz", Some(Tool::Primitive(Prim::Ellipsoid))),
            e("bezier", "smooth curve (pen)", "bezier x,y x,y>hx,hy … [close]", Some(Tool::Curve)),
            e("trim", "cut a curve back to where others cross it", "trim <curve> x,y (piece to remove)", Some(Tool::Trim)),
            e("join", "join the selection: curves end to end, solids into a group", "", None),
            e("explode", "break the selection into pieces (curves, arrays, groups)", "", None),
            e("extrude", "pull a closed curve into a solid", "extrude <id|last> distance", Some(Tool::Extrude)),
            e("revolve", "spin a curve around an axis", "revolve <ids> x,y x,y [angle]", Some(Tool::Revolve)),
            e("box", "box primitive", "box x,y x,y height", Some(Tool::Primitive(Prim::Box))),
            e("cylinder", "cylinder primitive", "cylinder x,y radius height", Some(Tool::Primitive(Prim::Cylinder))),
            e("sphere", "sphere primitive", "sphere x,y[,z] radius", Some(Tool::Primitive(Prim::Sphere))),
            e("cone", "cone primitive", "cone x,y radius height", Some(Tool::Primitive(Prim::Cone))),
            e("tcone", "truncated cone primitive", "tcone x,y r1 r2 height", Some(Tool::Primitive(Prim::TruncatedCone))),
            e("torus", "torus primitive", "torus x,y ring tube", Some(Tool::Primitive(Prim::Torus))),
            e("pipe", "tube along a curve (taper, flat/round ends)", "pipe <curve> radius [end radius] [round]", Some(Tool::Primitive(Prim::Pipe))),
            e("sweep", "drag closed shapes along a path, blending between them", "sweep <path> <section> … [at 0,0.5,1] [up x,y,z] [smooth]", None),
            e("loft", "skin a solid through closed curves", "loft <curve> <curve> …", None),
            e("union", "merge solids", "union <id> <id> …", Some(Tool::Boolean(BoolOp::Union))),
            e("subtract", "cut solids out of a solid", "subtract <target> <cutters…>", Some(Tool::Boolean(BoolOp::Subtract))),
            e("intersect", "keep only what solids share", "intersect <id> <id> …", Some(Tool::Boolean(BoolOp::Intersect))),
            e("split", "separate a boolean result's pieces", "split <id> …", None),
            e("cut", "extrude a curve and cut it from the solid", "cut <curve> -depth [<solid>]", None),
            e("boss", "extrude a curve and join it to the solid", "boss <curve> height [<solid>]", None),
            e("hole", "drill a hole from a point on a surface", "hole x,y,z diameter depth [-z]", None),
            e("recess", "Torx or hex drive socket", "recess torx T6 x,y,z depth | recess hex 2.5 x,y,z depth", None),
            e("fillet", "round a corner or solid edges", "fillet <id> r x,y | x,y,z …", Some(Tool::Fillet)),
            e("chamfer", "cut a corner or solid edges back", "chamfer <id> d x,y | x,y,z …", Some(Tool::Chamfer)),
            e("wrap", "roll a flat shape onto a tube (solid or curve)", "wrap <shape> [...] [/] <outline> [depth] [at <deg|%>] [curve]", Some(Tool::Wrap)),
            e("offset", "copy a curve at a distance", "offset <curve> d x,y[,z]", Some(Tool::Offset)),
            e("move", "move objects", "move <ids> dx,dy[,dz]", Some(Tool::Move)),
            e("copy", "copy objects with an offset", "copy <ids> dx,dy[,dz]", None),
            e("rotate", "rotate around a point", "rotate <ids> x,y angle [x|y|z]", Some(Tool::Rotate)),
            e("mirror", "mirror across a line", "mirror <ids> x,y x,y [x|y|z] [delete]", Some(Tool::Mirror)),
            e("scale", "scale from a base point", "scale <ids> x,y factor", Some(Tool::Scale)),
            e("array", "polar array: copies around a center", "array <ids> x,y count [angle]", Some(Tool::Array)),
            e("grip", "move a curve's control point", "grip <curve> <index> x,y", None),
            e("delete", "delete objects", "delete <id> …", None),
            e("name", "name objects (parts in a STEP)", "name <id> <name>  |  name <id> … / <name>", None),
            e("text", "a line of text as curves, in any installed font", "text \"words\" [font \"name\"] [height 5] [at x,y]", Some(Tool::Text)),
            e("import", "every solid in a STEP file, exact, named after its parts", "import part.step", None),
            e("layer", "layers: new, rename, color, show/hide, lock, current, move, delete", "layer new <name> | move <ids> / <layer> | hide <layer> …", None),
            e("annotate", "mark up the views", "", Some(Tool::Annotate)),
            e("measure", "distances, angles, edge lengths and radii", "", Some(Tool::Measure)),
            e("select", "select tool", "", Some(Tool::Select)),
            e("undo", "undo the last change", "", None),
            e("redo", "redo", "", None),
            e("zoom", "zoom to fit everything", "", None),
            e("fit", "zoom to fit everything", "", None),
            e("save", "save the file", "", None),
        ]
    })
}

/// Entries for a partly typed word: names that start with it first, then
/// names or descriptions that contain it. At most 8.
fn suggest(word: &str) -> Vec<&'static CommandEntry> {
    let all = command_entries();
    let mut out: Vec<&CommandEntry> = all.iter().filter(|e| e.word.starts_with(word)).collect();
    for e in all {
        if !out.iter().any(|o| o.word == e.word) && (e.word.contains(word) || (word.len() >= 3 && e.what.contains(word))) {
            out.push(e);
        }
    }
    // An exact match with nothing more to show needs no list.
    if out.len() == 1 && out[0].word == word {
        return Vec::new();
    }
    out.truncate(8);
    out
}

/// `KERF_SCREENSHOT=out.png` saves the window after startup, so scripts (and
/// Claude) can see the GUI. `KERF_SCREENSHOT_EXIT=1` quits after saving.
fn screenshot_hook(ctx: &egui::Context, frame: u64) {
    let Some(path) = std::env::var_os("KERF_SCREENSHOT").map(PathBuf::from) else { return };
    if frame < 12 {
        ctx.request_repaint();
    }
    if frame != 12 {
        return;
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
        let save = || -> anyhow::Result<()> {
            let file = std::io::BufWriter::new(std::fs::File::create(&path)?);
            let mut enc = png::Encoder::new(file, img.size[0] as u32, img.size[1] as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header()?;
            w.write_image_data(bytemuck::cast_slice(&img.pixels))?;
            Ok(())
        };
        match save() {
            Ok(()) => eprintln!("kerf: saved screenshot to {}", path.display()),
            Err(e) => eprintln!("kerf: screenshot failed: {e:#}"),
        }
        if std::env::var_os("KERF_SCREENSHOT_EXIT").is_some() {
            std::process::exit(0);
        }
    })));
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn mtime(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// What the Select tool can pick (the bottom bar's Select chip). Only the
/// Select tool, box selection, its hover and ⌘A follow it; other tools pick
/// what they need regardless. Not saved between launches.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SelectFilter {
    All,
    Curves,
    Solids,
}

impl SelectFilter {
    const ALL: [SelectFilter; 3] = [SelectFilter::All, SelectFilter::Curves, SelectFilter::Solids];

    fn name(self) -> &'static str {
        match self {
            SelectFilter::All => "All",
            SelectFilter::Curves => "Curves",
            SelectFilter::Solids => "Solids",
        }
    }

    fn allows(self, kind: &ObjectKind) -> bool {
        match self {
            SelectFilter::All => true,
            SelectFilter::Curves => matches!(kind, ObjectKind::Curve { .. }),
            SelectFilter::Solids => matches!(kind, ObjectKind::Solid { .. }),
        }
    }
}

/// The plane text lies on in a view: Top and Perspective on z = 0's plane,
/// Front and Right standing up facing the viewer.
fn text_plane(view: ViewKind) -> kerf_core::command::TextPlane {
    use kerf_core::command::TextPlane;
    match view {
        ViewKind::Front => TextPlane::Front,
        ViewKind::Right => TextPlane::Right,
        _ => TextPlane::Top,
    }
}

/// The Text tool's window: what to write, in which font, how tall.
#[derive(Clone)]
struct TextDialog {
    text: String,
    font: String,
    /// The cap height as typed (arithmetic allowed).
    height: String,
    /// The font list: open, and its search filter.
    list_open: bool,
    search: String,
    /// The text field still needs to take the keyboard (once, on opening).
    focus_text: bool,
    /// The font search still needs to take the keyboard (once, as the list opens).
    focus_search: bool,
}

/// Text laid out and following the cursor until a click sets it down.
#[derive(Clone)]
struct TextPlace {
    text: String,
    font: String,
    height: f64,
    /// The curves flat at the origin (baseline start at 0,0).
    flat: Vec<kerf_core::Curve>,
}

/// The list shown when a Select click lands on several objects at once.
#[derive(Clone)]
struct PickMenu {
    /// Where the click was (screen points).
    pos: Pos2,
    /// The objects there, nearest first.
    ids: Vec<ObjectId>,
    /// Shift was held: the choice is added to (or taken from) the selection.
    shift: bool,
    /// The frame it opened on (that click doesn't count as clicking away).
    opened: u64,
    /// The selection before the click. The nearest item is picked as soon as
    /// the list opens; choosing another row redoes the pick from here.
    before: BTreeSet<ObjectId>,
}

impl eframe::App for KerfApp {
    /// A normal quit: the next launch won't recover this session as a crash.
    fn on_exit(&mut self) {
        live::mark_closed();
    }

    /// Runs every frame, and also while the window is hidden (no `ui` then).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.live_logic(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Closing the window is a normal quit too (not a crash).
        if ctx.input(|i| i.viewport().close_requested()) {
            live::mark_closed();
        }
        // Traffic lights centered in the 44 pt top bar.
        #[cfg(target_os = "macos")]
        crate::macos::place_traffic_lights(frame, TOP_BAR_HEIGHT as f64, 20.0);
        // The polygon tool reads its sides and size mode from the draft.
        self.draft.sides = self.poly_sides;
        self.draft.poly_size = Some(self.poly_size);
        #[cfg(not(target_os = "macos"))]
        let _ = frame;
        self.frames += 1;
        screenshot_hook(&ctx, self.frames);
        self.watch_disk(&ctx);
        self.shortcuts(&ctx);

        let bar = egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(0, 6));
        egui::Panel::top("top").exact_size(TOP_BAR_HEIGHT).frame(bar).show_separator_line(false).show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").exact_size(28.0).frame(egui::Frame::new().fill(theme::BG)).show_separator_line(false).show(ui, |ui| {
            self.status_bar(ui)
        });
        egui::Panel::left("tools").exact_size(52.0).resizable(false).frame(egui::Frame::new().fill(theme::BG)).show_separator_line(false).show(ui, |ui| {
            self.left_bar(ui)
        });
        // Hidden or locked objects can't stay selected.
        if self.selection.iter().any(|id| self.doc.get(*id).is_some_and(|o| !self.doc.is_pickable(o))) {
            let doc = &self.doc;
            self.selection.retain(|id| doc.get(*id).is_none_or(|o| doc.is_pickable(o)));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.panes(ui));
        self.primitive_menu(&ctx);
        self.pick_menu(&ctx);
        self.text_window(&ctx);
        self.marks_palette(&ctx);
        self.input_box(&ctx);
        self.live_tick(&ctx);

        // Hairlines between chrome and content, as in the design.
        let r = ctx.content_rect();
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("chrome-lines")));
        let line = Stroke::new(1.0, theme::BORDER);
        p.hline(r.x_range(), r.min.y + 44.0, line);
        p.hline(r.x_range(), r.max.y - 28.0, line);
        p.vline(r.min.x + 52.0, (r.min.y + 44.0)..=(r.max.y - 28.0), line);
    }
}

/// Claude's lettered tag: a leader from the anchor to a violet badge and
/// its note on a white pill. Up and to the right, flipping left near the
/// pane's right edge and below near its top so the note stays readable.
/// Tags already `placed` in this pane push a new one down so none overlap.
fn claude_tag(painter: &egui::Painter, pane: Rect, at: Pos2, letter: &str, label: &str, placed: &mut Vec<Rect>) {
    let ink = annotate::CLAUDE_INK;
    let text: String = if label.chars().count() > 60 { label.chars().take(59).chain(['…']).collect() } else { label.to_string() };
    let galley = (!text.is_empty()).then(|| painter.layout_no_wrap(text, FontId::proportional(12.0), theme::TEXT));
    let pill_w = galley.as_ref().map_or(0.0, |g| g.size().x + 26.0);
    let left = at.x + 16.0 + pill_w > pane.right() - 8.0;
    let down = at.y - 16.0 < pane.top() + 48.0;
    let size = galley.as_ref().map_or(vec2(0.0, 0.0), |g| g.size()) + vec2(22.0, 6.0);
    // The pill runs away from the anchor, starting under the badge.
    let pill = |badge: Pos2| {
        let min = if left { badge + vec2(-4.0 - size.x, -11.0) } else { badge + vec2(4.0, -11.0) };
        Rect::from_min_size(min, size).union(Rect::from_center_size(badge, vec2(18.0, 18.0)))
    };
    let mut badge = at + vec2(if left { -16.0 } else { 16.0 }, if down { 16.0 } else { -16.0 });
    for _ in 0..8 {
        if !placed.iter().any(|p| p.expand(2.0).intersects(pill(badge))) {
            break;
        }
        badge.y += size.y.max(18.0) + 4.0;
    }
    placed.push(pill(badge));
    painter.line_segment([at, badge], Stroke::new(1.5, ink));
    if let Some(galley) = galley {
        let min = if left { badge + vec2(-4.0 - size.x, -11.0) } else { badge + vec2(4.0, -11.0) };
        let r = Rect::from_min_size(min, size);
        painter.rect(r, 11, Color32::WHITE, Stroke::new(1.0, ink), StrokeKind::Middle);
        let text_x = if left { r.min.x + 8.0 } else { r.min.x + 14.0 };
        painter.galley(Pos2::new(text_x, r.min.y + 3.0), galley, theme::TEXT);
    }
    painter.circle_filled(badge, 9.0, ink);
    painter.text(badge, Align2::CENTER_CENTER, letter, FontId::new(10.0, theme::semibold()), Color32::WHITE);
}

/// A filled arrowhead at `tip`, pointing away from `from`.
fn arrowhead(painter: &egui::Painter, from: Pos2, tip: Pos2, color: Color32) {
    let d = tip - from;
    if d.length() < 1.0 {
        return;
    }
    let d = d.normalized();
    let side = vec2(-d.y, d.x);
    let (len, half) = (12.0, 5.5);
    let back = tip - d * len;
    painter.add(egui::Shape::convex_polygon(vec![tip + d * 1.5, back + side * half, back - side * half], color, Stroke::NONE));
}

#[cfg(test)]
mod command_box_tests {
    use super::*;

    #[test]
    fn suggestions_rank_prefix_matches_first() {
        let words = |w: &str| suggest(w).iter().map(|e| e.word).collect::<Vec<_>>();
        assert_eq!(words("sph")[0], "sphere");
        assert_eq!(words("rev")[0], "revolve");
        assert!(words("cyl").contains(&"cylinder"));
        // "round" finds fillet by its description.
        assert!(words("round").contains(&"fillet"));
        // An exact word with nothing else to offer shows no list.
        assert!(suggest("sphere").is_empty());
        // Every text command the core knows is in the box.
        for c in command::COMMAND_NAMES {
            assert!(command_entries().iter().any(|e| e.word == *c), "{c} missing from the command box");
        }
    }
}

/// A pinned measurement's label: dark text on a white pill with a thin
/// border. Labels already `placed` in this view push it down so none overlap.
fn measure_label(painter: &egui::Painter, at: Pos2, text: &str, placed: &mut Vec<Rect>) {
    let galley = painter.layout_no_wrap(text.to_string(), FontId::monospace(11.5), theme::TEXT);
    let mut r = Rect::from_min_size(at + vec2(8.0, -26.0), galley.size() + vec2(14.0, 8.0));
    for _ in 0..12 {
        if !placed.iter().any(|p| p.expand(2.0).intersects(r)) {
            break;
        }
        r = r.translate(vec2(0.0, r.height() + 3.0));
    }
    placed.push(r);
    painter.rect(r, 5, Color32::WHITE, Stroke::new(1.0, Color32::from_rgb(0x2E, 0x7D, 0x9A)), StrokeKind::Middle);
    painter.galley(r.min + vec2(7.0, 4.0), galley, theme::TEXT);
}

/// A size without trailing zeros: 3, 1.5, 0.25.
/// Typed values allow arithmetic (`2*pi*10`): see kerf_core::expr.
trait Num {
    fn num(&self) -> Result<f64, String>;
}

impl Num for str {
    fn num(&self) -> Result<f64, String> {
        kerf_core::expr::eval(self)
    }
}

fn trim_num(v: f64) -> String {
    let t = format!("{v:.3}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}
