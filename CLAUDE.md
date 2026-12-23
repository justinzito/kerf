# Kerf

Rhino/MoI-style NURBS modeler. Spec, phases and UI reference: `kerf_outline.md`.

Running notes live in the Obsidian vault at `/Users/jzito/dev/jz/kerf/` (`log.md`, `todo.md`, `decisions/`). After any meaningful change, append a log entry and update `todo.md` there as part of finishing the task.

## Layout
- `crates/kerf-core`: document model (`doc.rs`), curve math (`geom.rs`), text command grammar (`command.rs`), OpenCascade wrapper (`kernel.rs`, the only file that touches OCC).
- `crates/kerf-cli`: `kerf` binary. Same command grammar as the GUI command box.
- `crates/kerf-app`: winit + wgpu + egui (eframe). `render.rs` offscreen per-pane renderer, `camera.rs`, `tools.rs` (drawing, snaps, picking), `scene.rs`, `theme.rs` (colors from the design canvas), `icons.rs` (SVG paths from the mockup).

## Build
- `export CMAKE_POLICY_VERSION_MINIMUM=3.5` before the first build: occt-sys builds OCCT 7.8 from source and CMake 4 rejects its old minimum version. The first build takes a while; afterwards it's cached.
- `vendor/opencascade` is opencascade 0.3.0 patched in via `[patch.crates-io]`: its mesh also returns raw surface parameters and each face's surface type (used for isocurves). See `vendor/opencascade/KERF.md`.
- `cargo test --workspace`, `cargo run -p kerf-app -- part.kerf`.

## Driving it as Claude
- `kerf new p.kerf`, `kerf run p.kerf "rect 0,0 40,20" "extrude last 10"`, `kerf list p.kerf` (JSON with bboxes), `kerf export p.kerf p.step`, `kerf commands`.
- The GUI reloads the open file when it changes on disk (if it has no unsaved edits), so the CLI can drive a live window.
- See the GUI: `KERF_SCREENSHOT=out.png KERF_SCREENSHOT_EXIT=1 target/debug/kerf-app p.kerf`, then read the PNG. (Terminal `screencapture` lacks Screen Recording permission.)

## Annotations: when Justin points at something
Justin marks up viewports with the Annotate tool (N) and then asks about "this", "the red circle", "#2", etc.
1. `target/debug/kerf live` for the summary: each annotation's view, color, shape, the objects it circles or points at (with coverage), corners and edges inside it, the surface point under it, and the doc path plus whether the app has unsaved edits.
2. `target/debug/kerf look` for fresh screenshots, then Read `~/.kerf/live/view-<view>.png` (the annotation's `screen_region_px` is in that image's pixels). `kerf live --json` has full detail: cameras, every object, annotation paths in world space.
3. Combine the two: the screenshot shows intent, the JSON gives exact ids and coordinates. If it's ambiguous (two objects equally covered, a stroke between features), say what you think he means and confirm before editing.
3b. While working on Justin's marks or making changes, say so: `kerf send "busy rounding the top edges"` shows a pulsing violet "Claude: ..." in his top bar. Other kerf commands keep an indicator that's already on alive but never turn it on (just looking isn't working). Always end with `kerf send "busy off"`; if that's missed it lapses 20 s after the last kerf command, so during long builds re-send `busy`.
3c. Tools for getting changes right the first time:
   - `kerf inspect <id>`: a solid's real faces (plane/cylinder/..., center, facing, area) and edges (line/circle/arc, ends, length, radius), plus size and volume. Use it instead of guessing face heights or edge positions; edge middles from `--json` feed `fillet`/`chamfer`.
   - `kerf try "<cmd>" ...`: runs on a copy of the open document, prints what changed (size, volume, faces/edges) and renders it with changes in violet. `--show` also ghosts it in Justin's views (cleared by the next `kerf send` or `kerf try --clear`). Try first, then `kerf send` the same commands.
   - `kerf look --view iso|top|front|right --fit <ids> [--size WxH] [--yaw/--pitch] [--mode wireframe]`: an off-screen render with its own camera; Justin's views don't move.
   - In any batch (`send`, `try`, `run`), `$1`, `$2`... are the objects made earlier in that batch and `$last` the latest, so multi-step builds are one command and one undo: `kerf send "rect 2,2,6 6,6,6" "cut $1 -2"`.
   - `kerf swing <moving> <fixed...> --axis x,y,z x,y,z [--from 0 --to 180 --step 5]`: turns a solid about a hinge axis (exactly, fillets included) and reports overlap and gap at each angle, the first hit and the tightest gap. Use it for any hinged part instead of rotate + intersect by hand.
   - `sweep <path> <section> ... [at 0,0.3,1] [up x,y,z] [smooth]` and `loft <curve> ...`: sections for a sweep are drawn on the Top plane around 0,0 as seen looking along the path (+x its right side, +y up).
   - Feature commands: `cut <curve> -depth [<solid>]`, `boss <curve> height [<solid>]`, `hole x,y,z dia depth [-z]`, `recess torx T6 x,y,z depth`, `recess hex 2.5 x,y,z depth` (cutters start 0.05 above the surface; targets default to the solids they overlap).
4. Edit with `kerf send "<cmd>" ...` while the app is running: it applies to the open document (unsaved or untitled is fine) as one undo step, all or nothing. Use `kerf run <doc>` only when the app isn't running. After editing, `kerf look` again and check the result.
5. Useful edit commands: `move <ids> dx,dy`, `copy <ids> dx,dy`, `rotate <ids> cx,cy angle [x|y|z]` (degrees, or `1.5rad` / `pi/2`), `scale <ids> cx,cy[,z] factor` (uniform, from the base point; radii and fillets scale too), `revolve <ids> ax,ay bx,by [angle]` (full turn by default; open curves close with straight lines to the axis; curves are kept), `mirror <ids> a b [x|y|z] [delete]` (copies by default; points are 3D off the Top plane, e.g. Front: `mirror 3 0,0,0 0,0,10 y`), `union <ids>`, `subtract <target> <cutters>` (or `subtract t1 t2 / c1 c2`), `intersect <ids>` (baked: inputs are removed, kept inside the result's recipe; a result that falls apart becomes one object per separate solid), `split <ids>` (break up an older boolean result that fell apart), `grip <id> <index> x,y` (control point indexes are in `kerf live --json` under each curve's `grips`), `fillet`/`chamfer` (curve: `fillet <id> r x,y` near a corner; solid: `fillet <id> r x,y,z ...` with points on or within 2 mm of edges, baked with the base inside, edges stored as points so they follow moves), `trim`/`join`/`explode`, curves `polygon x,y sides size [flats|side]`, `ellipse x,y rx ry [angle]`, primitives `ellipsoid x,y[,z] rx ry rz`, `box x,y x,y h`, `cylinder x,y r h`, `sphere x,y[,z] r`, `cone x,y r h`, `tcone x,y r1 r2 h`, `torus x,y R r` (Top plane, +Z). `kerf send undo` / `kerf send redo` work too.
6. Justin's measurements (Measure tool) appear in `kerf live --json` under `measurements` (distance, angle, edge length/radius).
7. Point back and close the loop (these ride along in `kerf send`, no undo step):
   - `mark #3 <note>` outlines object 3 in violet in every view with a lettered tag (A, B, ...) and the note; `mark x,y,z <note>` pins a point. Use it to ask "this edge?" before changing something, or to show what you changed. `unmark B` / `unmark all`.
   - `done 1 2` checks off Justin's annotations once acted on (they fade, with a check); `reopen 1` undoes that. `kerf live` shows each annotation's `status` and the current `claude_marks`.
   - Typical round: read annotation 1, make the change and `done 1` in the same `kerf send`, add a `mark` if something needs his eyes.
6. Sizes he doesn't give: infer from the mark (how far it reaches into the corner or edge), pick a round number, and say what you used so he can adjust.

## Rules
- OCC rules: never heal before booleans, cut first and chamfer last, model by extrude-then-cut.
- OCC's edge explorer returns shared edges once per face; `kernel::unique_edges` dedupes.
- opencascade 0.3 uses glam 0.24 (`glam_occ`); convert at the kernel boundary only.
- Accent is #B8905A, no blue in the chrome.
