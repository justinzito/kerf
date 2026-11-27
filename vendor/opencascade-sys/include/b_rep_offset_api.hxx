#include <BRepOffsetAPI_MakeOffset.hxx>
#include <BRepOffsetAPI_MakePipe.hxx>
#include <BRepOffsetAPI_MakePipeShell.hxx>
#include <BRepOffsetAPI_MakeThickSolid.hxx>
#include <BRepOffsetAPI_ThruSections.hxx>
#include <Law_Function.hxx>
#include <TopTools_ListOfShape.hxx>
#include <TopoDS_Shape.hxx>
#include <bindings_common.hxx>
#include <Law_Linear.hxx>

// Kerf: sweep `profile` along `spine` as a solid, scaling it linearly from
// `s0` at the start to `s1` at the end. Corners: 0 round elbows, 1 mitred,
// 2 OCC's default. Null if OCC can't.
inline std::unique_ptr<TopoDS_Shape> kerf_pipe(const TopoDS_Wire &spine, const TopoDS_Wire &profile, double s0,
                                               double s1, int32_t corners) {
  try {
    BRepOffsetAPI_MakePipeShell mk(spine);
    mk.SetMode(Standard_False);
    mk.SetTransitionMode(corners == 0   ? BRepBuilderAPI_RoundCorner
                         : corners == 1 ? BRepBuilderAPI_RightCorner
                                        : BRepBuilderAPI_Transformed);
    if (std::abs(s0 - s1) < 1e-12) {
      mk.Add(profile, Standard_False, Standard_True);
    } else {
      Handle(Law_Linear) law = new Law_Linear();
      law->Set(0.0, s0, 1.0, s1);
      mk.SetLaw(profile, law, Standard_False, Standard_True);
    }
    mk.Build();
    if (!mk.IsDone()) return nullptr;
    if (!mk.MakeSolid()) return nullptr;
    return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape(mk.Shape()));
  } catch (...) {
    return nullptr;
  }
}

// Kerf: a sweep blending from `start` (a closed wire at the spine's start)
// to `end` (at its end). Corners as in kerf_pipe. Null if OCC can't.
inline std::unique_ptr<TopoDS_Shape> kerf_pipe_sections(const TopoDS_Wire &spine, const TopoDS_Wire &start,
                                                        const TopoDS_Wire &end, int32_t corners) {
  try {
    BRepOffsetAPI_MakePipeShell mk(spine);
    mk.SetMode(Standard_False);
    mk.SetTransitionMode(corners == 0   ? BRepBuilderAPI_RoundCorner
                         : corners == 1 ? BRepBuilderAPI_RightCorner
                                        : BRepBuilderAPI_Transformed);
    mk.Add(start, Standard_False, Standard_True);
    mk.Add(end, Standard_False, Standard_True);
    mk.Build();
    if (!mk.IsDone()) return nullptr;
    if (!mk.MakeSolid()) return nullptr;
    return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape(mk.Shape()));
  } catch (...) {
    return nullptr;
  }
}
