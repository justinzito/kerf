#include <BRepAlgoAPI_BuilderAlgo.hxx>
#include <BRepAlgoAPI_Common.hxx>
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepAlgoAPI_Fuse.hxx>
#include <BRepAlgoAPI_Section.hxx>
#include <bindings_common.hxx>
#include <TopTools_ListOfShape.hxx>
#include <BRepTools.hxx>
#include <BRepExtrema_DistShapeShape.hxx>

// Kerf: the smallest distance between two shapes (0 if they touch or
// overlap), or -1 if OCC can't tell.
inline double kerf_distance(const TopoDS_Shape &a, const TopoDS_Shape &b) {
  try {
    BRepExtrema_DistShapeShape d(a, b);
    if (!d.IsDone()) return -1.0;
    return d.Value();
  } catch (...) {
    return -1.0;
  }
}

// Kerf: drop meshes and edge polygons stored on a shape's faces and edges.
inline void kerf_clean_mesh(const TopoDS_Shape &shape) { BRepTools::Clean(shape); }

// Kerf: one boolean of `target` with many tools in a single pass (op 0 fuse,
// 1 cut, 2 common), optionally multi-threaded. Null if it fails.
inline std::unique_ptr<TopoDS_Shape> kerf_boolean_many(int32_t op, const TopoDS_Shape &target,
                                                       const TopTools_ListOfShape &tools, bool parallel,
                                                       double fuzzy, bool glue) {
  std::unique_ptr<BRepAlgoAPI_BooleanOperation> b;
  if (op == 0) b.reset(new BRepAlgoAPI_Fuse());
  else if (op == 1) b.reset(new BRepAlgoAPI_Cut());
  else b.reset(new BRepAlgoAPI_Common());
  TopTools_ListOfShape args;
  args.Append(target);
  b->SetArguments(args);
  b->SetTools(tools);
  b->SetRunParallel(parallel);
  if (fuzzy > 0.0) b->SetFuzzyValue(fuzzy);
  if (glue) b->SetGlue(BOPAlgo_GlueShift);
  b->Build();
  if (!b->IsDone() || b->HasErrors()) return nullptr;
  return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape(b->Shape()));
}
