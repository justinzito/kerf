# Kerf

Kerf is a NURBS 3D modeler in the spirit of Rhino and MoI: draw curves on a plane, turn them into solids, then cut, combine and round them. It's written in Rust on top of the OpenCASCADE geometry kernel, and it has two front ends that share one command language: a desktop app and a command line tool.

The command line exists so that an AI assistant (Claude) can model alongside you: it reads what's on screen, tries changes on a copy, and applies them to the open document as a single undo step.

Kerf is early and changes often. It runs on macOS today; Windows, Linux and iOS are planned.

## What it does

- **Curves:** lines, polylines, rectangles, circles, arcs, Bezier curves, polygons, ellipses. Trim, join, explode, offset, and fillet or chamfer corners.
- **Solids:** extrude (inner curves become holes), revolve, pipe along a curve, and box, cylinder, sphere, cone, torus and ellipsoid primitives.
- **Wrap:** roll a flat drawing onto a tube, either a circle or any closed outline of lines and arcs, as a solid or as a curve.
- **Booleans:** union, subtract, intersect; cut, boss, holes and Torx/hex recesses.
- **Edges:** fillets and chamfers on solids.
- **Transforms:** move, copy, rotate, mirror, scale, polar array.
- **Export:** STEP (each solid a separate part, named like its object; `name` sets it) and STL.

In the app, typed values accept arithmetic (`2*pi*10`, `125/2`), and the four-pane layout (Top, Front, Right, Perspective) works with snaps, a grid and a ⌘K command box.

## Building

You'll need Rust (stable), CMake and a C++ compiler (Xcode's command line tools on macOS).

```sh
export CMAKE_POLICY_VERSION_MINIMUM=3.5
cargo build
```

The first build compiles OpenCASCADE 7.8 from source and takes a while; after that it's cached. The environment variable is needed because CMake 4 rejects the minimum version OpenCASCADE's build asks for.

Run the app, optionally opening a file:

```sh
cargo run -p kerf-app -- part.kerf
```

Run the tests:

```sh
cargo test --workspace
```

## The command line

The `kerf` binary (from `crates/kerf-cli`) speaks the same commands as the app's command box:

```sh
kerf new part.kerf
kerf run part.kerf "rect 0,0 40,20" "extrude last 10" "fillet last 2 20,0,10"
kerf list part.kerf            # objects as JSON, with bounding boxes
kerf export part.kerf part.step
kerf commands                  # every command and its arguments
```

With the app open, `kerf send` applies commands to the open document (saved or not) as one undo step, `kerf try` previews them on a copy, and `kerf look` renders the views to images. The app reloads a file when it changes on disk, so the command line can drive a live window.

## Layout

- `crates/kerf-core`: the document model, curve math, the command language, and `kernel.rs`, the only file that talks to OpenCASCADE.
- `crates/kerf-app`: the desktop app (winit, wgpu and egui).
- `crates/kerf-cli`: the `kerf` command line tool.
- `vendor/`: patched copies of the `opencascade` and `opencascade-sys` crates. Kerf adds C++ helpers (wrap, safer fillets and chamfers, meshing details) on top of upstream; see the `KERF.md` file in each.

`.kerf` files are JSON. Solids are stored as recipes (the curves and settings that made them) and rebuilt on load, so they stay exact.

## Credits

Geometry comes from [OpenCASCADE](https://dev.opencascade.org) through [opencascade-rs](https://github.com/bschwind/opencascade-rs). Both are licensed under LGPL-2.1, and the modified copies in `vendor/` keep that license.

## License

Kerf is released under the [MIT License](LICENSE). The vendored OpenCASCADE crates in `vendor/` stay under their own LGPL-2.1 license.
