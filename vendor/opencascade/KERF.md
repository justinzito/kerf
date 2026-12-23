# Kerf patch to opencascade 0.3.0

Copied from crates.io (LGPL-2.1) and patched in via `[patch.crates-io]` in the
workspace Cargo.toml. Changes, all in `src/mesh.rs`:

- `Mesh::raw_uvs`: surface parameters per vertex before the crate normalizes them.
- `Mesh::face_ids` and `Mesh::face_kinds`: the face each vertex belongs to and
  that face's Geom surface type name.

Kerf uses these to draw isocurves at fixed parameter spacing.

- `Shape::solids()` and `Shape::volume_centroid()` (src/primitives/shape.rs):
  split a boolean result into its separate solids, in a stable order.
- `Shape::try_fillet_edges()` / `try_chamfer_edges()`: build, check
  `IsDone`, return None on failure (the stock versions read `Shape()`
  unconditionally, which throws when the fillet fails).
- `Shape::volume()`: sanity check for fillet/chamfer results.
- `Shape::try_general_transform()`: non-uniform scaling (ellipsoids).
- `Face::surface_kind()`: surface type name, for `kerf inspect`.
- `Shape::try_chamfer_two_distances()`: uneven chamfers (ramps); needs the binding added in `vendor/opencascade-sys` (see its KERF.md).
- `Shape::share()`, `Shape::try_boolean_many()`; `Mesher` meshes in parallel.
- `Shape::clean_mesh()`.
- `Wire::kerf_pipe()`.
- `Wire::kerf_pipe_sections()`.
- `Wire::kerf_sweep()`: closed sections along a path (needs `kerf_sweep` in `vendor/opencascade-sys`).
- `Shape::kerf_rotated()`: an exact rotated copy (`gp_Trsf` + `BRepBuilderAPI_Transform`); `Shape::kerf_distance()`.
- `Edge::kerf_distance_to()`: distance from a point to the edge's exact curve (sampled, then refined), for finding fillet edges again after a move.
- `Face::try_normal_at()`; `normal_at` panics instead of aborting when the point doesn't project.
- `Shape::write_all_step_named()`: each shape as its own named part (needs `kerf_write_step_named` in `vendor/opencascade-sys`).
