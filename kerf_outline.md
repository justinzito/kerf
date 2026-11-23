# Kerf

Kerf is a simple NURBS-style 3D modeler in the spirit of Rhino3d and MoI, built by justin with Claude.

## Goals
- Both a CLI and a GUI. The CLI exists so Claude can drive the modeler.
- Native Mac desktop first. Later iOS, Windows and Linux.
- UX: snappy, minimal UI, no choppiness or flicker, no browser quirks.

## Naming
- App and CLI command: `kerf`. The crates.io name `kerf` is taken by an unrelated crate, so use workspace crate names like `kerf-core`, `kerf-cli` and `kerf-app`, and don't publish under plain `kerf`.

## Stack
- Rust core (geometry, document model, commands)
- wgpu viewport; can prototype via WebGPU, but the target is native
- Geometry kernel: OpenCascade (OCCT) wrapped from Rust (opencascade-rs or a thin cxx bridge), isolated behind `kerf-core` so it can be swapped later
- UI shell: all Rust, winit + wgpu + egui, with a custom egui theme to match the mockup (Inter, warm-grey chrome, beige accent)

## Phases
1. Draw 2D curves (line, arc, polyline) on a construction plane and extrude them
2. Booleans: union, subtract, intersect
3. Fillets and chamfers
4. Later: primitives (box, sphere, cone) and revolve

## UI reference
Design canvas (main window mockup): https://claude.ai/artifact/4GxJcHPw8f6H1QUKTwpgX8
Read it with the Artifact tool's read action, not WebFetch.

- Rhino-like layout, modernized and cleaner, Figma style. Light chrome, Inter font.
- Four panes by default: Top, Front, Right, and a rotatable Perspective. 4px warm-grey dividers (#D6D2CA) between them.
- Grid in every pane. In Perspective, the grid is only the ground plane at z = 0.
- Top toolbar: undo/redo, pan/orbit/zoom/zoom extents, display mode (Wireframe/Shaded/X-ray), a ⌘K command box, grid/snap/ortho toggles, a four-pane/single-pane switch, units, settings.
- Left bar: design tools (select, curves, extrude/revolve, booleans, fillet/chamfer).
- Bottom status bar: command prompt, snap chips, cursor coordinates.
- Accent: warm beige #B8905A for selection, the active pane outline and the active tool. No blue.
