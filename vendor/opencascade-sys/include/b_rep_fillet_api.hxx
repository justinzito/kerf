#include <BRepFilletAPI_MakeChamfer.hxx>
#include <BRepFilletAPI_MakeFillet.hxx>
#include <BRepFilletAPI_MakeFillet2d.hxx>
#include <bindings_common.hxx>

inline std::unique_ptr<TopoDS_Edge> BRepFilletAPI_MakeFillet2d_add_fillet(BRepFilletAPI_MakeFillet2d &make_fillet,
                                                                          const TopoDS_Vertex &vertex,
                                                                          Standard_Real radius) {
  return std::unique_ptr<TopoDS_Edge>(new TopoDS_Edge(make_fillet.AddFillet(vertex, radius)));
}

// Chamfers
inline std::unique_ptr<TopoDS_Edge>
BRepFilletAPI_MakeFillet2d_add_chamfer(BRepFilletAPI_MakeFillet2d &make_fillet, const TopoDS_Edge &edge1,
                                       const TopoDS_Edge &edge2, const Standard_Real dist1, const Standard_Real dist2) {
  return std::unique_ptr<TopoDS_Edge>(new TopoDS_Edge(make_fillet.AddChamfer(edge1, edge2, dist1, dist2)));
}

inline std::unique_ptr<TopoDS_Edge>
BRepFilletAPI_MakeFillet2d_add_chamfer_angle(BRepFilletAPI_MakeFillet2d &make_fillet, const TopoDS_Edge &edge,
                                             const TopoDS_Vertex &vertex, const Standard_Real dist,
                                             const Standard_Real angle) {
  return std::unique_ptr<TopoDS_Edge>(new TopoDS_Edge(make_fillet.AddChamfer(edge, vertex, dist, angle)));
}

// Kerf: Add/Build that report OCC's exceptions as false instead of
// aborting the app (an uncaught C++ exception through cxx terminates).
inline bool kerf_fillet_add(BRepFilletAPI_MakeFillet &make, Standard_Real radius, const TopoDS_Edge &edge) {
  try {
    make.Add(radius, edge);
    return true;
  } catch (...) {
    return false;
  }
}

inline bool kerf_fillet_build(BRepFilletAPI_MakeFillet &make) {
  try {
    make.Build();
    return make.IsDone();
  } catch (...) {
    return false;
  }
}

inline bool kerf_chamfer_add(BRepFilletAPI_MakeChamfer &make, Standard_Real dist, const TopoDS_Edge &edge) {
  try {
    make.Add(dist, edge);
    return true;
  } catch (...) {
    return false;
  }
}

inline bool kerf_chamfer_add_two(BRepFilletAPI_MakeChamfer &make, Standard_Real d1, Standard_Real d2,
                                 const TopoDS_Edge &edge, const TopoDS_Face &face) {
  try {
    make.Add(d1, d2, edge, face);
    return true;
  } catch (...) {
    return false;
  }
}

inline bool kerf_chamfer_build(BRepFilletAPI_MakeChamfer &make) {
  try {
    make.Build();
    return make.IsDone();
  } catch (...) {
    return false;
  }
}
