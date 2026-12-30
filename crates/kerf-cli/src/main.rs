//! `kerf`: drive the modeler from the shell. Every edit goes through the same
//! text command grammar as the GUI's command box.
//!
//!   kerf new part.kerf
//!   kerf run part.kerf "rect 0,0 40,20" "extrude last 10"
//!   kerf list part.kerf
//!   kerf export part.kerf part.step

use anyhow::Context;
use clap::{Parser, Subcommand};
use kerf_core::{Document, ObjectKind, command, kernel};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "kerf", version, about = "Kerf 3D modeler, command line")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

/// An off-screen camera for `look` and `try`.
#[derive(clap::Args, Clone, Default)]
struct CamArgs {
    /// iso (default when any option is given), top, front or right.
    #[arg(long)]
    view: Option<String>,
    /// Fit these objects (ids); default everything.
    #[arg(long, num_args = 1.., value_delimiter = ',')]
    fit: Vec<u64>,
    /// Image size, like 1200x900.
    #[arg(long)]
    size: Option<String>,
    /// Orbit for iso: degrees around Z and above the ground.
    #[arg(long, allow_hyphen_values = true)]
    yaw: Option<f64>,
    #[arg(long, allow_hyphen_values = true)]
    pitch: Option<f64>,
    /// shaded (default), wireframe or xray.
    #[arg(long)]
    mode: Option<String>,
}

impl CamArgs {
    fn any(&self) -> bool {
        self.view.is_some() || !self.fit.is_empty() || self.size.is_some() || self.yaw.is_some() || self.pitch.is_some() || self.mode.is_some()
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// Create an empty document.
    New { file: PathBuf },
    /// Run one or more modeling commands against a document, in order.
    /// All-or-nothing: if any command fails, the file is left unchanged.
    Run {
        file: PathBuf,
        #[arg(required = true)]
        commands: Vec<String>,
    },
    /// List objects as JSON (ids, kinds, bounding boxes).
    List { file: PathBuf },
    /// Export solids to .step or .stl.
    Export { file: PathBuf, out: PathBuf },
    /// Print the command grammar.
    Commands,
    /// List the installed fonts (names for `text ... font "<name>"`).
    Fonts,
    /// What the running app shows: annotations and what they point at,
    /// cameras, the model (including unsaved edits) and screenshot paths.
    Live {
        /// Print the raw state.json instead of a summary.
        #[arg(long)]
        json: bool,
    },
    /// Ask the running app for fresh screenshots of every view, then print their
    /// paths. With --view/--fit/..., render one view with its own camera instead
    /// (off screen; the user's views don't move).
    Look {
        #[command(flatten)]
        cam: CamArgs,
    },
    /// Try commands on a copy of the running app's document: report what
    /// changes and render it (changed objects in violet), leaving the user's
    /// document alone. --show also ghosts the result in the user's views
    /// until `kerf send` applies something or `kerf try --clear`.
    Try {
        commands: Vec<String>,
        #[command(flatten)]
        cam: CamArgs,
        #[arg(long)]
        show: bool,
        /// Remove a --show ghost.
        #[arg(long)]
        clear: bool,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Time rebuilding a solid (cold), then after an edit, in one process like the app.
    #[command(hide = true)]
    Bench {
        file: PathBuf,
        id: String,
        /// Edit commands to time afterwards (the edited solid is the last one made, or <id>).
        edits: Vec<String>,
    },
    /// A solid's real faces and edges: kind, position, normal, length, radius.
    /// Reads the running app's document (or --file).
    Inspect {
        /// Object id (3 or #3).
        id: String,
        #[arg(long)]
        file: Option<PathBuf>,
        /// Print JSON instead of a summary.
        #[arg(long)]
        json: bool,
    },
    /// Turn a solid about an axis (a hinge) and check it against others at
    /// each angle: how much they overlap and the gap between them. The solids
    /// are turned exactly, fillets included. Reads the running app's document
    /// (or --file). Angles are right-handed about the axis from its first
    /// point to its second.
    Swing {
        /// The solid that turns (3 or #3).
        moving: String,
        /// The solids it must clear.
        #[arg(required = true)]
        fixed: Vec<String>,
        /// Two points on the axis: --axis x,y,z x,y,z
        #[arg(long, num_args = 2, required = true, allow_hyphen_values = true)]
        axis: Vec<String>,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        from: f64,
        #[arg(long, default_value_t = 180.0, allow_hyphen_values = true)]
        to: f64,
        /// Degrees between checks.
        #[arg(long, default_value_t = 5.0)]
        step: f64,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Run commands in the running app's open document (works unsaved/untitled).
    /// One undo step; all or nothing.
    Send {
        #[arg(required = true)]
        commands: Vec<String>,
    },
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().cmd {
        Cmd::New { file } => {
            anyhow::ensure!(!file.exists(), "{} already exists", file.display());
            Document::new().save(&file)?;
            println!("created {}", file.display());
        }
        Cmd::Run { file, commands } => {
            let mut doc = Document::load(&file).with_context(|| format!("opening {}", file.display()))?;
            for line in command::run_batch(&mut doc, &commands)? {
                println!("{line}");
            }
            doc.save(&file)?;
        }
        Cmd::List { file } => {
            let doc = Document::load(&file)?;
            let objects: Vec<_> = doc
                .objects
                .iter()
                .map(|o| {
                    let bbox = match &o.kind {
                        ObjectKind::Solid { recipe } => kernel::tessellate_recipe(recipe).ok().map(|t| (t.min, t.max)),
                        _ => None,
                    };
                    kerf_core::report::object_json(o, bbox)
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&objects)?);
        }
        Cmd::Export { file, out } => {
            let doc = Document::load(&file)?;
            let n = kernel::export(&doc, &out)?;
            println!("exported {n} solid(s) to {}", out.display());
        }
        Cmd::Live { json } => live(json)?,
        Cmd::Look { cam } if cam.any() => println!("{}", render(&cam, None, &[])?),
        Cmd::Look { .. } => look()?,
        Cmd::Inspect { id, file, json } => inspect(&id, file, json)?,
        Cmd::Bench { file, id, edits } => bench(&file, &id, &edits)?,
        Cmd::Try { clear: true, .. } => {
            let _ = std::fs::remove_file(live_dir().join("ghost.json"));
            println!("ghost cleared");
        }
        Cmd::Try { commands, cam, show, file, .. } => try_commands(commands, cam, show, file)?,
        Cmd::Send { commands } => send(commands)?,
        Cmd::Swing { moving, fixed, axis, from, to, step, file } => swing(&moving, &fixed, &axis, from, to, step, file)?,
        Cmd::Commands => println!("{COMMANDS_HELP}"),
        Cmd::Fonts => {
            for f in kerf_core::text::fonts() {
                println!("{}", f.name);
            }
        }
    }
    Ok(())
}

/// `kerf commands`: the command grammar (kept in step with kerf_core::command::parse).
const COMMANDS_HELP: &str = "\
Curves
  line x,y x,y
  polyline x,y x,y ... [close]
  rect x,y x,y                        (opposite corners)
  circle x,y r
  arc x,y x,y x,y                     (start, a point on it, end)
  bezier x,y x,y>hx,hy ... [close]    (>out handle, <in handle; one mirrors)
  polygon x,y sides size [flats|side] (size is center-to-corner unless flats/side)
  ellipse x,y rx ry [angle]
  offset <curve> d x,y[,z]            (copy d away, on the side x,y is on)

Editing curves
  trim <curve> x,y                    (removes the piece near x,y)
  join <id> <id> ...                  (curves end to end; solids into one group)
  explode <id> ...                    (curves into pieces; arrays and groups into solids)
  fillet <curve> r x,y                chamfer <curve> d x,y      (corner nearest x,y)
  grip <curve> <index> x,y            (move a control point)

Solids
  extrude <id|last> [<id> ...] d [back b]   (closed curves; inner ones become holes;
                                             back: also b the other way)
  revolve <id> ... x,y x,y [angle]    (around the axis through the two points; 360 default)
  pipe <curve> r [end r] [flat|round]
  sweep <path> <section> ... [at t,t,...] [up x,y,z] [smooth]
                                      (closed sections drawn on the Top plane around 0,0, as seen
                                       looking along the path: +x its right side, +y up. One
                                       section: constant. Several: blended span by span, exact at
                                       each; at: where each sits, 0 start to 1 end (default evenly;
                                       open paths start at 0 and end at 1). up: which way is up
                                       (default the flat path's plane normal, else Z). smooth: one
                                       surface through all of them (can bulge between sections))
  loft <curve> <curve> ...            (a smooth solid through closed curves where they are, in order)
  wrap <shape> <outline> [depth] [at <deg>|at <pct>%] [curve]   (roll a flat shape onto the tube a
                                       circle or flat closed outline stands for: across is around
                                       from the left edge, which lands at the front, or that far
                                       around from it; up stays up)
  wrap <shape> ... / <outline> ...     (several shapes together; one around all the others is a
                                       frame: its left edge is 0 and it isn't wrapped)
  box x,y x,y h                       cylinder x,y r h          sphere x,y[,z] r
  cone x,y r h                        tcone x,y base_r top_r h  torus x,y ring_r tube_r
  ellipsoid x,y[,z] rx ry rz

Booleans and features
  union <id> <id> ...
  subtract <id> ... / <id> ... [group]   (targets / cutters)
  intersect <id> ... / <id> ... [group]  (group: pieces that don't touch stay one object)
  split <id> ...                      (a boolean in separate pieces into one object each)
  cut <curve> -d [<solid> ...]        boss <curve> d [<solid> ...]  (extrude and subtract / join)
  hole x,y,z dia depth [-z|x|...] [<solid>]
  recess torx T6 x,y,z depth  |  recess hex 2.5 x,y,z depth
  fillet <solid> r x,y,z ...          chamfer <solid> d[,d2] x,y,z ...   (edges near the points)

Moving and copying
  move <id> ... dx,dy[,dz]            copy <id> ... dx,dy[,dz]
  rotate <id> ... x,y angle [x|y|z]   (degrees, or 1.5rad / pi/2)
  mirror <id> ... x,y x,y [delete] [x|y|z]
  scale <id> ... x,y factor
  array <id> ... x,y count [angle] [x|y|z]   (polar, around the axis through x,y)
  import <file.step>                  (every solid in it, exact, named after its parts; quote a path with spaces)
  delete <id> ...
  name <id> <name>                    name <id> <id> ... / <name>   (shown in the app; the part
                                       names in a STEP export)
  text \"<words>\" [font \"<name>\"] [height 5] [at x,y[,z]] [plane top|front|right]
                                      (one line as closed curves; height is the cap height, at the
                                       baseline's start; kerf fonts lists fonts; default Helvetica)
  layer new <name>                    layer rename <layer> <name>   layer color <layer> red|#RRGGBB|r,g,b
  layer show|hide|lock|unlock <layer> layer current <layer>         layer move <id> ... / <layer>
  layer delete <layer>                (a layer is its id or name; new objects go on the current layer;
                                       results stay on their source's layer; deleting moves its objects up)

Points: x,y (z = 0) or x,y,z. Ids: a number, or last.
In one `run` / `send` / `try`: $1, $2 ... are the objects made earlier in it, $last the latest.";

fn live_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    home.join(".kerf").join("live")
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// Claude-at-work indicator: `claude-busy.json` with a timestamp and an
/// optional "what I'm doing". The app pulses a dot while it's under 30 s old.
/// `label` None keeps the label already there (looks and sends just refresh).
/// `busy <what>` turns the indicator on; every other command only keeps an
/// indicator that's already on alive (reading the model isn't "working").
fn touch_busy(label: Option<&str>) {
    let dir = live_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("claude-busy.json");
    let keep = read_json(&path).ok().and_then(|v| v["label"].as_str().map(String::from));
    if label.is_none() && keep.is_none() {
        return;
    }
    let label = label.map(String::from).or(keep).unwrap_or_default();
    let _ = std::fs::write(path, serde_json::json!({ "at_ms": now_ms() as u64, "label": label }).to_string());
}

fn busy_off() {
    let _ = std::fs::remove_file(live_dir().join("claude-busy.json"));
}

fn read_json(path: &std::path::Path) -> anyhow::Result<Value> {
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

fn live(raw: bool) -> anyhow::Result<()> {
    touch_busy(None);
    let dir = live_dir();
    let state = read_json(&dir.join("state.json")).context("no live state; is the Kerf app running?")?;
    if raw {
        println!("{}", serde_json::to_string_pretty(&state)?);
        return Ok(());
    }
    let age = (now_ms() as f64 - state["updated_ms"].as_f64().unwrap_or(0.0)) / 1000.0;
    let doc = &state["document"];
    println!(
        "Kerf live, updated {age:.0}s ago. Document: {}{}",
        doc["path"].as_str().unwrap_or("(untitled, not saved)"),
        if doc["dirty"].as_bool() == Some(true) { "  [UNSAVED EDITS in the app]" } else { "" }
    );
    if let Some(note) = doc["note"].as_str() {
        println!("  note: {note}");
    }
    let sel = state["selection"].as_array().map(|a| a.len()).unwrap_or(0);
    println!("Active view: {}. Selected objects: {sel}.", state["active_view"].as_str().unwrap_or("?"));

    let anns = state["annotations"].as_array().cloned().unwrap_or_default();
    if anns.is_empty() {
        println!("\nNo annotations.");
    } else {
        println!("\nAnnotations:");
    }
    for a in &anns {
        println!("  #{} {}", a["id"], a["summary"].as_str().unwrap_or(""));
        if let Some(sp) = a["surface_point"].as_object() {
            println!("     on the surface of {} at {}", sp["name"].as_str().unwrap_or(""), sp["point"]);
        } else {
            println!("     center (pinned on a plane facing the view): {}", a["center_world"]);
        }
        if let Some(t) = a.get("tip_world").filter(|t| !t.is_null()) {
            println!("     stroke ends at {t}");
        }
        for key in ["vertices_inside", "edges_inside"] {
            if let Some(v) = a[key].as_array().filter(|v| !v.is_empty()) {
                println!("     {}: {}", key.replace('_', " "), v.len());
            }
        }
        for key in ["nearest_vertex", "nearest_edge_at_tip"] {
            if !a[key].is_null() {
                println!("     {}: {}", key.replace('_', " "), a[key]);
            }
        }
        let view = a["view"].as_str().unwrap_or("").to_ascii_lowercase();
        println!("     screenshot: {} region px {}", dir.join(format!("view-{view}.png")).display(), a["screen_region_px"]);
    }
    if let Ok(shots) = read_json(&dir.join("shots.json")) {
        let age = (now_ms() as f64 - shots["at_ms"].as_f64().unwrap_or(0.0)) / 1000.0;
        println!("\nScreenshots ({age:.0}s old, `kerf look` refreshes):");
        for f in shots["files"].as_array().into_iter().flatten() {
            println!("  {}", dir.join(f.as_str().unwrap_or("")).display());
        }
    }
    println!("\nFull detail: kerf live --json  ({})", dir.join("state.json").display());
    Ok(())
}

/// The document to read: a file, or the running app's (unsaved edits included).
fn doc_of(file: Option<PathBuf>) -> anyhow::Result<Document> {
    match file {
        Some(f) => Document::load(&f).with_context(|| format!("opening {}", f.display())),
        None => {
            touch_busy(None);
            Document::load(&live_dir().join("document.kerf")).context("no live document; is the Kerf app running (new build)?")
        }
    }
}

fn try_commands(commands: Vec<String>, mut cam: CamArgs, show: bool, file: Option<PathBuf>) -> anyhow::Result<()> {
    anyhow::ensure!(!commands.is_empty(), "give commands to try, or --clear");
    let before = doc_of(file)?;
    let mut doc = before.clone();
    let lines = command::run_batch(&mut doc, &commands)?;
    for l in &lines {
        println!("{l}");
    }
    // What changed: new objects and ones whose shape differs.
    let key = |o: &kerf_core::Object| serde_json::to_string(&o.kind).unwrap_or_default();
    let changed: Vec<u64> = doc
        .objects
        .iter()
        .filter(|o| before.get(o.id).is_none_or(|b| key(b) != key(o)))
        .map(|o| o.id)
        .collect();
    let removed: Vec<u64> = before.objects.iter().filter(|o| doc.get(o.id).is_none()).map(|o| o.id).collect();
    for id in &changed {
        let o = doc.get(*id).unwrap();
        match &o.kind {
            ObjectKind::Solid { recipe } => {
                let j = kernel::inspect(recipe)?;
                let size = j["size"].as_array().map(|a| a.iter().map(|v| format!("{:.3}", v.as_f64().unwrap_or(0.0))).collect::<Vec<_>>().join(" x ")).unwrap_or_default();
                println!("  #{id} {}: size {size}, volume {}, {} faces, {} edges", o.name, j["volume"], j["faces"].as_array().map_or(0, |a| a.len()), j["edges"].as_array().map_or(0, |a| a.len()));
            }
            ObjectKind::Curve { .. } => println!("  #{id} {} (curve)", o.name),
        }
    }
    if !removed.is_empty() {
        println!("  removed {removed:?}");
    }
    // Render the copy, fitted to what changed.
    let path = live_dir().join("try.kerf");
    doc.save(&path)?;
    // Fitting an object the try replaced (a boolean's input) means its result.
    cam.fit.retain(|id| doc.get(*id).is_some());
    if cam.fit.is_empty() {
        cam.fit = changed.clone();
    }
    match render(&cam, Some(&path), &changed) {
        Ok(png) => println!("render: {png}"),
        Err(e) => println!("render: skipped ({e})"),
    }
    if show {
        std::fs::write(live_dir().join("ghost.json"), serde_json::json!({ "doc": path.display().to_string(), "ids": changed, "at_ms": now_ms() as u64 }).to_string())?;
        println!("shown as a ghost in the app (kerf try --clear removes it)");
    }
    Ok(())
}

fn swing(moving: &str, fixed: &[String], axis: &[String], from: f64, to: f64, step: f64, file: Option<PathBuf>) -> anyhow::Result<()> {
    anyhow::ensure!(step > 0.0, "--step must be positive");
    let doc = doc_of(file)?;
    let solid = |id: &str| -> anyhow::Result<kerf_core::doc::SolidRecipe> {
        let n: u64 = id.trim_start_matches('#').parse().with_context(|| format!("`{id}` isn't an object id"))?;
        match doc.get(n).map(|o| &o.kind) {
            Some(ObjectKind::Solid { recipe }) => Ok(recipe.clone()),
            Some(_) => anyhow::bail!("object {n} is a curve"),
            None => anyhow::bail!("no object {n}"),
        }
    };
    let m = solid(moving)?;
    let f = fixed.iter().map(|id| solid(id)).collect::<anyhow::Result<Vec<_>>>()?;
    let (a, b) = (command::parse_point(&axis[0])?, command::parse_point(&axis[1])?);
    let dir = if to >= from { 1.0 } else { -1.0 };
    let count = ((to - from).abs() / step).floor() as usize;
    let mut angles: Vec<f64> = (0..=count).map(|k| from + dir * step * k as f64).collect();
    if (angles.last().copied().unwrap_or(from) - to).abs() > 1e-9 {
        angles.push(to);
    }
    let steps = kernel::swing(&m, &f, a, b, &angles)?;
    for s in &steps {
        if s.overlap > 1e-6 || s.gap <= 1e-7 {
            println!("{:>8.1}°  HITS  overlap {:.4} mm³", s.angle, s.overlap);
        } else {
            println!("{:>8.1}°  clear gap {:.3}", s.angle, s.gap);
        }
    }
    let hits: Vec<f64> = steps.iter().filter(|s| s.overlap > 1e-6 || s.gap <= 1e-7).map(|s| s.angle).collect();
    let tightest = steps.iter().filter(|s| s.gap > 1e-7).min_by(|x, y| x.gap.total_cmp(&y.gap));
    match hits.first() {
        Some(first) => println!("hits at {} of {} angles, first at {first}°", hits.len(), steps.len()),
        None => println!("clear at all {} angles", steps.len()),
    }
    if let Some(t) = tightest {
        println!("tightest gap {:.3} at {}°", t.gap, t.angle);
    }
    Ok(())
}

fn bench(file: &std::path::Path, id: &str, edits: &[String]) -> anyhow::Result<()> {
    let mut doc = Document::load(file)?;
    let id: u64 = id.trim_start_matches('#').parse()?;
    let recipe_of = |d: &Document, id: u64| match d.get(id).map(|o| &o.kind) {
        Some(ObjectKind::Solid { recipe }) => Ok(recipe.clone()),
        _ => Err(anyhow::anyhow!("no solid {id}")),
    };
    let time = |label: &str, f: &mut dyn FnMut() -> anyhow::Result<()>| -> anyhow::Result<()> {
        let t = std::time::Instant::now();
        f()?;
        println!("{label:<28} {:>8.3} s", t.elapsed().as_secs_f64());
        Ok(())
    };
    let r = recipe_of(&doc, id)?;
    time("build (cold)", &mut || kernel::build(&r).map(|_| ()))?;
    time("tessellate (display)", &mut || kernel::tessellate_recipe(&r).map(|_| ()))?;
    time("build again", &mut || kernel::build(&r).map(|_| ()))?;
    if !edits.is_empty() {
        time("edit: apply (validates)", &mut || command::run_batch(&mut doc, edits).map(|_| ()))?;
        let id = if doc.get(id).is_some() { id } else { doc.last_id().unwrap_or(id) };
        let r = recipe_of(&doc, id)?;
        time("edit: tessellate (display)", &mut || kernel::tessellate_recipe(&r).map(|_| ()))?;
    }
    Ok(())
}

fn inspect(id: &str, file: Option<PathBuf>, raw: bool) -> anyhow::Result<()> {
    let doc = doc_of(file)?;
    let id: u64 = id.trim_start_matches('#').parse().context("object id must be a number")?;
    let obj = doc.get(id).ok_or_else(|| anyhow::anyhow!("no object {id}"))?;
    let ObjectKind::Solid { recipe } = &obj.kind else {
        anyhow::bail!("object {id} is a curve; `kerf live --json` shows its points");
    };
    let j = kernel::inspect(recipe)?;
    if raw {
        println!("{}", serde_json::to_string_pretty(&j)?);
        return Ok(());
    }
    let f = |v: &Value| v.as_array().map(|a| a.iter().map(|x| format!("{}", x.as_f64().unwrap_or(0.0))).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    println!("#{id} {}: size [{}], volume {}", obj.name, f(&j["size"]).replace(", ", " x "), j["volume"]);
    println!("faces:");
    for face in j["faces"].as_array().into_iter().flatten() {
        let normal = if face["normal"].is_null() { String::new() } else { format!(", facing [{}]", f(&face["normal"])) };
        println!("  {:>3} {:<9} center [{}]{normal}, area {}", face["face"], face["kind"].as_str().unwrap_or(""), f(&face["center"]), face["area"]);
    }
    println!("edges:");
    for e in j["edges"].as_array().into_iter().flatten() {
        let round = if e["radius"].is_null() { String::new() } else { format!(", r {} around [{}]", e["radius"], f(&e["center"])) };
        println!("  {:>3} {:<6} [{}] to [{}], length {}{round}", e["edge"], e["kind"].as_str().unwrap_or(""), f(&e["start"]), f(&e["end"]), e["length"]);
    }
    println!("(edge middles: --json; pass them to fillet/chamfer to pick edges)");
    Ok(())
}

/// Ask the app to render one view off screen (of `doc`, else the open
/// document), highlighting `highlight` in violet. Returns the PNG path.
fn render(cam: &CamArgs, doc: Option<&std::path::Path>, highlight: &[u64]) -> anyhow::Result<String> {
    touch_busy(None);
    let dir = live_dir();
    std::fs::create_dir_all(&dir)?;
    let id = format!("{}-{}", now_ms(), std::process::id());
    let size: Vec<u64> = cam.size.as_deref().unwrap_or("1200x900").split('x').filter_map(|v| v.parse().ok()).collect();
    let mut req = serde_json::json!({
        "id": id,
        "view": cam.view.as_deref().unwrap_or("iso"),
        "fit": cam.fit,
        "size": size,
        "mode": cam.mode,
        "highlight": highlight,
        "doc": doc.map(|d| d.display().to_string()),
    });
    if let (Some(y), Some(p)) = (cam.yaw, cam.pitch) {
        req["yaw"] = y.into();
        req["pitch"] = p.into();
    }
    let tmp = dir.join("render-request.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&req)?)?;
    std::fs::rename(&tmp, dir.join("render-request.json"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let Ok(res) = read_json(&dir.join("render-result.json")) else { continue };
        if res["id"].as_str() != Some(id.as_str()) {
            continue;
        }
        if res["ok"].as_bool() == Some(true) {
            return Ok(res["file"].as_str().unwrap_or("").to_string());
        }
        anyhow::bail!("{}", res["error"].as_str().unwrap_or("render failed"));
    }
    let _ = std::fs::remove_file(dir.join("render-request.json"));
    anyhow::bail!("the Kerf app didn't answer; is it running (new build)?")
}

fn look() -> anyhow::Result<()> {
    touch_busy(None);
    let dir = live_dir();
    std::fs::create_dir_all(&dir)?;
    let asked = now_ms();
    std::fs::write(dir.join("look-request"), asked.to_string())?;
    // Heavy solids (dozens of fillets) can take the app a while to rebuild.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if let Ok(shots) = read_json(&dir.join("shots.json")) {
            if shots["at_ms"].as_f64().unwrap_or(0.0) as u128 >= asked {
                for f in shots["files"].as_array().into_iter().flatten() {
                    println!("{}", dir.join(f.as_str().unwrap_or("")).display());
                }
                return Ok(());
            }
        }
    }
    let _ = std::fs::remove_file(dir.join("look-request"));
    anyhow::bail!("the Kerf app didn't answer; is it running?")
}

fn send(commands: Vec<String>) -> anyhow::Result<()> {
    // `busy <what I'm doing>` / `busy off` are handled here, not by the app.
    let (busy, commands): (Vec<String>, Vec<String>) =
        commands.into_iter().partition(|c| c.split_whitespace().next() == Some("busy"));
    for b in &busy {
        let rest = b.trim_start_matches("busy").trim();
        if rest == "off" {
            busy_off();
            println!("{b} -> indicator off");
        } else {
            touch_busy(Some(rest));
            println!("{b} -> indicator on");
        }
    }
    if commands.is_empty() {
        return Ok(());
    }
    // Applying something: a tried ghost has served its purpose.
    let _ = std::fs::remove_file(live_dir().join("ghost.json"));
    if !busy.iter().any(|b| b.trim_end().ends_with("off")) {
        touch_busy(None);
    }
    let dir = live_dir();
    std::fs::create_dir_all(&dir)?;
    let id = format!("{}-{}", now_ms(), std::process::id());
    let req = serde_json::json!({ "id": id, "commands": commands });
    let tmp = dir.join("commands.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&req)?)?;
    std::fs::rename(&tmp, dir.join("commands.json"))?;
    // Heavy solids (dozens of fillets) can take the app a while to rebuild.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let Ok(res) = read_json(&dir.join("commands-result.json")) else { continue };
        if res["id"].as_str() != Some(id.as_str()) {
            continue;
        }
        if res["ok"].as_bool() == Some(true) {
            for line in res["results"].as_array().into_iter().flatten() {
                println!("{}", line.as_str().unwrap_or(""));
            }
            return Ok(());
        }
        anyhow::bail!("{}", res["error"].as_str().unwrap_or("command failed"));
    }
    let _ = std::fs::remove_file(dir.join("commands.json"));
    anyhow::bail!("the Kerf app didn't answer; is it running (and the new build)?")
}
