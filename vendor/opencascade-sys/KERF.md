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
- `geom_api`: `GeomAPI_ProjectPointOnSurf::NbPoints` (check before `LowerDistanceParameters`, which throws).
