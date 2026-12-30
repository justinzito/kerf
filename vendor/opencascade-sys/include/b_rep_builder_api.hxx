#include <BRepBuilderAPI_GTransform.hxx>
#include <BRepBuilderAPI_MakeEdge.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepBuilderAPI_MakeShapeOnMesh.hxx>
#include <BRepBuilderAPI_MakeSolid.hxx>
#include <BRepBuilderAPI_MakeVertex.hxx>
#include <BRepBuilderAPI_MakeWire.hxx>
#include <BRepBuilderAPI_Transform.hxx>
#include <Geom2d_Curve.hxx>
#include <Geom_Curve.hxx>
#include <Geom_Surface.hxx>
#include <bindings_common.hxx>

// Kerf: an exact similarity transform (rotation, mirror, uniform scale,
// translation) from the 3x4 matrix rows [m | t], so analytic surfaces stay
// analytic (BRepBuilderAPI_GTransform would turn them into B-splines).
// An empty shape if the matrix isn't a similarity or OCC fails.
#include <gp_Trsf.hxx>
inline std::unique_ptr<TopoDS_Shape> kerf_transform_similar(const TopoDS_Shape &shape, rust::Slice<const double> r) {
  try {
    if (r.size() != 12) return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape());
    gp_Trsf t;
    t.SetValues(r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7], r[8], r[9], r[10], r[11]);
    BRepBuilderAPI_Transform b(shape, t, Standard_True);
    if (!b.IsDone()) return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape());
    return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape(b.Shape()));
  } catch (...) {
    return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape());
  }
}
