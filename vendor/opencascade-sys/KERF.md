# opencascade-sys 0.3.0, patched for Kerf

Copied from crates.io and patched in via `[patch.crates-io]` in the workspace `Cargo.toml`.
OCCT itself still comes from `occt-sys` (built once into `target/<profile>/OCCT`), so editing
these bindings only recompiles the small C++ bridge.

Changes:
- `b_rep_fillet_api.rs`: `BRepFilletAPI_MakeChamfer::Add(dis1, dis2, edge, face)` as
  `add_edge_two_distances` (uneven chamfers: ramps).
- `b_rep_algo_api`: `kerf_boolean_many` (C++ in `include/b_rep_algo_api.hxx`): one boolean with
  many tools in a single pass, `SetRunParallel`.
- `b_rep_mesh`: `kerf_incremental_mesh_parallel`: `BRepMesh_IncrementalMesh` with `isInParallel`.
- `kerf_clean_mesh`: `BRepTools::Clean` (drop stored meshes and edge polygons).
- `b_rep_offset_api`: `kerf_pipe` (C++): `MakePipeShell` with a linear scale law and round-corner transitions, as a solid.
  `kerf_boolean_many` also takes a fuzzy value and glue (`BOPAlgo_GlueShift`).
- `kerf_pipe_sections` (C++): `MakePipeShell` blending a start section to an end section.
- `kerf_sweep` (C++): `MakePipeShell` through any number of placed sections (a compound of wires), optional fixed binormal, exceptions caught. Sections are added without a location vertex: `Add(profile, location, ...)` with a vertex that isn't one of the spine's crashes OCC 7.8 (stack overflow in `TopLoc_SListOfItemLocation::Assign`). `BRepFill_CompatibleWires` is tried first but rejects sweep sections with different edge counts, so Kerf matches them itself.
- `b_rep_algo_api`: `kerf_distance` (C++): `BRepExtrema_DistShapeShape` value, -1 on failure (swing checks).
- `geom_api`: `GeomAPI_ProjectPointOnSurf::NbPoints` (check before `LowerDistanceParameters`, which throws).
- `kerf_wrap` (C++): a flat drawing as exact 2D Bezier pieces on two `Geom_CylindricalSurface`s (outer and inner radius), `BuildCurves3d`, ruled `ThruSections` into a solid; exceptions caught.
  A drawing exactly once around is split at its middle in its own plane (`BRepAlgoAPI_Common` with two rectangles), each half wrapped, then fused and `UnifySameDomain`ed into a ring; otherwise its left and right edges coincide and the solid touches itself (won't mesh).
- `kerf_fillet_add/build`, `kerf_chamfer_add/add_two/build` (C++): `Add`/`Build` with exceptions caught (return false). An OCC exception through a plain cxx call aborts the app.
- `build.rs`: also `rerun-if-changed=include`, so edits to the C++ helpers rebuild.
- `step_control`: `kerf_write_step_named` (C++): shapes into an XCAF document (`XCAFDoc_ShapeTool::AddShape`, `TDataStd_Name`) and out through `STEPCAFControl_Writer`, so each part keeps its name; exceptions caught.
  `build.rs` links `TKVCAF`, `TKV3d`, `TKService`, `TKCDF` and `TKHLR` for it (XCAF documents pull them in).
- `step_control`: `kerf_read_step_parts` (C++): `STEPCAFControl_Reader` into an XCAF document, assemblies walked with their locations, one solid per part with its product (or instance) name; shells not in a solid and loose faces are sewn (`BRepBuilderAPI_Sewing`), closed (`MakeSolid`) and fixed (`ShapeFix_Solid`); exceptions caught.
- `b_rep_builder_api`: `kerf_transform_similar` (C++): `gp_Trsf::SetValues` + `BRepBuilderAPI_Transform` from 3x4 rows, so imported analytic faces stay analytic under move/rotate/mirror/scale; exceptions caught.
