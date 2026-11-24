# Kerf patch to opencascade 0.3.0

Copied from crates.io (LGPL-2.1) and patched in via `[patch.crates-io]` in the
workspace Cargo.toml. Changes, all in `src/mesh.rs`:

- `Mesh::raw_uvs`: surface parameters per vertex before the crate normalizes them.
- `Mesh::face_ids` and `Mesh::face_kinds`: the face each vertex belongs to and
  that face's Geom surface type name.

Kerf uses these to draw isocurves at fixed parameter spacing.

- `Shape::solids()` and `Shape::volume_centroid()` (src/primitives/shape.rs):
  split a boolean result into its separate solids, in a stable order.
