#include <BRepMesh_IncrementalMesh.hxx>
#include <bindings_common.hxx>

// Kerf: mesh faces on several threads.
inline std::unique_ptr<BRepMesh_IncrementalMesh> kerf_incremental_mesh_parallel(const TopoDS_Shape &shape,
                                                                                double deflection) {
  return std::unique_ptr<BRepMesh_IncrementalMesh>(
      new BRepMesh_IncrementalMesh(shape, deflection, Standard_False, 0.5, Standard_True));
}
