//! `kerf`: drive the modeler from the shell. Every edit goes through the same
//! text command grammar as the GUI's command box.
//!
//!   kerf new part.kerf
//!   kerf run part.kerf "rect 0,0 40,20" "extrude last 10"
//!   kerf list part.kerf
//!   kerf export part.kerf part.step

use anyhow::Context;
use clap::{Parser, Subcommand};
use kerf_core::{Document, ObjectKind, Outcome, command, kernel};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "kerf", version, about = "Kerf 3D modeler, command line")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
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
    /// What the running app shows: annotations and what they point at,
    /// cameras, the model (including unsaved edits) and screenshot paths.
    Live {
        /// Print the raw state.json instead of a summary.
        #[arg(long)]
        json: bool,
    },
    /// Ask the running app for fresh screenshots of every view, then print their paths.
    Look,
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
            for line in &commands {
                let cmd = command::parse(line, &doc).with_context(|| format!("in `{line}`"))?;
                let outcome = command::apply(cmd, &mut doc).with_context(|| format!("in `{line}`"))?;
                // Build solids now so a bad profile fails here, not later in the GUI.
                if let Outcome::Created(id) = outcome {
                    if let Some(ObjectKind::Solid { recipe }) = doc.get(id).map(|o| &o.kind) {
                        kernel::build(recipe).with_context(|| format!("in `{line}`: kernel failed"))?;
                    }
                }
                match outcome {
                    Outcome::Created(id) => println!("{line} -> created #{id}"),
                    Outcome::Deleted(ids) => println!("{line} -> deleted {ids:?}"),
                    Outcome::Modified(ids) => println!("{line} -> modified {ids:?}"),
                    Outcome::Changed { created, deleted } => {
                        println!("{line} -> created {created:?}, removed {deleted:?}")
                    }
                }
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
        Cmd::Look => look()?,
        Cmd::Send { commands } => send(commands)?,
        Cmd::Commands => {
            println!(
                "line x,y x,y\npolyline x,y x,y ... [close]\nrect x,y x,y\ncircle x,y r\narc start through end\nbezier x,y x,y>hx,hy ... [close]  (>out handle, <in handle; one mirrors)\n\
                 trim <id> x,y   (removes the piece near x,y)\nmove <id> ... dx,dy   copy <id> ... dx,dy   grip <id> <index> x,y\nfillet <id> radius x,y   chamfer <id> distance x,y   (corner nearest x,y)\njoin <id> <id> ...\nexplode <id> ...\n\
                 extrude <id|last> distance\ndelete <id> ...\n\npoints: x,y (z=0) or x,y,z"
            );
        }
    }
    Ok(())
}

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
fn touch_busy(label: Option<&str>) {
    let dir = live_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("claude-busy.json");
    let keep = read_json(&path).ok().and_then(|v| v["label"].as_str().map(String::from));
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

fn look() -> anyhow::Result<()> {
    touch_busy(None);
    let dir = live_dir();
    std::fs::create_dir_all(&dir)?;
    let asked = now_ms();
    std::fs::write(dir.join("look-request"), asked.to_string())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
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
