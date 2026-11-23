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
use serde_json::json;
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
                .map(|o| match &o.kind {
                    ObjectKind::Curve { curve } => json!({
                        "id": o.id, "name": o.name, "kind": "curve",
                        "closed": curve.is_closed(), "curve": curve,
                    }),
                    ObjectKind::Solid { recipe } => {
                        let bbox = kernel::tessellate_recipe(recipe)
                            .map(|t| json!({ "min": t.min, "max": t.max }))
                            .unwrap_or_else(|e| json!({ "error": e.to_string() }));
                        json!({ "id": o.id, "name": o.name, "kind": "solid", "bbox": bbox, "recipe": recipe })
                    }
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&objects)?);
        }
        Cmd::Export { file, out } => {
            let doc = Document::load(&file)?;
            let n = kernel::export(&doc, &out)?;
            println!("exported {n} solid(s) to {}", out.display());
        }
        Cmd::Commands => {
            println!(
                "line x,y x,y\npolyline x,y x,y ... [close]\nrect x,y x,y\ncircle x,y r\narc start through end\nbezier x,y x,y>hx,hy ... [close]  (>out handle, <in handle; one mirrors)\n\
                 trim <id> x,y   (removes the piece near x,y)\njoin <id> <id> ...\nexplode <id> ...\n\
                 extrude <id|last> distance\ndelete <id> ...\n\npoints: x,y (z=0) or x,y,z"
            );
        }
    }
    Ok(())
}
