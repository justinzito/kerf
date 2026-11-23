# Kerf

Rhino/MoI-style NURBS modeler. Spec, phases and UI reference: `kerf_outline.md`.

Running notes live in the Obsidian vault at `/Users/jzito/dev/jz/kerf/` (`log.md`, `todo.md`, `decisions/`). After any meaningful change, append a log entry and update `todo.md` there as part of finishing the task.

## Layout
- `crates/kerf-core`: document model (`doc.rs`), curve math (`geom.rs`), text command grammar (`command.rs`), OpenCascade wrapper (`kernel.rs`, the only file that touches OCC).
- `crates/kerf-cli`: `kerf` binary. Same command grammar as the GUI command box.
- `crates/kerf-app`: winit + wgpu + egui (eframe). `render.rs` offscreen per-pane renderer, `camera.rs`, `tools.rs` (drawing, snaps, picking), `scene.rs`, `theme.rs` (colors from the design canvas), `icons.rs` (SVG paths from the mockup).

## Build
- `export CMAKE_POLICY_VERSION_MINIMUM=3.5` before the first build: occt-sys builds OCCT 7.8 from source and CMake 4 rejects its old minimum version. The first build takes a while; afterwards it's cached.
- `cargo test --workspace`, `cargo run -p kerf-app -- part.kerf`.

## Driving it as Claude
- `kerf new p.kerf`, `kerf run p.kerf "rect 0,0 40,20" "extrude last 10"`, `kerf list p.kerf` (JSON with bboxes), `kerf export p.kerf p.step`, `kerf commands`.
- The GUI reloads the open file when it changes on disk (if it has no unsaved edits), so the CLI can drive a live window.
- See the GUI: `KERF_SCREENSHOT=out.png KERF_SCREENSHOT_EXIT=1 target/debug/kerf-app p.kerf`, then read the PNG. (Terminal `screencapture` lacks Screen Recording permission.)

## Rules
- OCC rules: never heal before booleans, cut first and chamfer last, model by extrude-then-cut.
- OCC's edge explorer returns shared edges once per face; `kernel::unique_edges` dedupes.
- opencascade 0.3 uses glam 0.24 (`glam_occ`); convert at the kernel boundary only.
- Accent is #B8905A, no blue in the chrome.
