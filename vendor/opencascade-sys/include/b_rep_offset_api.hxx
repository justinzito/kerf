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
#include <BRepBuilderAPI_MakeEdge.hxx>
#include <BRepBuilderAPI_MakeWire.hxx>
#include <BRepLib.hxx>
#include <Geom2d_BezierCurve.hxx>
#include <Geom_CylindricalSurface.hxx>
#include <TColgp_Array1OfPnt2d.hxx>
#include <gp_Ax3.hxx>
#include <BRepAlgoAPI_Common.hxx>
#include <BRepAlgoAPI_Fuse.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepTools.hxx>
#include <BRepTools_WireExplorer.hxx>
#include <BRep_Tool.hxx>
#include <GeomAPI.hxx>
#include <Geom2d_TrimmedCurve.hxx>
#include <Geom_BezierCurve.hxx>
#include <ShapeUpgrade_UnifySameDomain.hxx>
#include <TColgp_Array1OfPnt.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <gp_Pln.hxx>
#include <vector>
#include <rust/cxx.h>

// Kerf: lofts a closed loop of 2D curves (angle, height) on the two cylinders.
inline TopoDS_Shape kerf_wrap_loop(const gp_Ax3 &ax, double r_out, double r_in,
                                   const std::vector<Handle(Geom2d_Curve)> &curves) {
  auto wire_at = [&](double r) -> TopoDS_Wire {
    Handle(Geom_CylindricalSurface) surf = new Geom_CylindricalSurface(ax, r);
    BRepBuilderAPI_MakeWire mw;
    for (const auto &c : curves) {
      BRepBuilderAPI_MakeEdge me(c, surf);
      if (!me.IsDone()) throw Standard_Failure("edge");
      mw.Add(me.Edge());
      if (!mw.IsDone()) throw Standard_Failure("wire");
    }
    TopoDS_Wire w = mw.Wire();
    BRepLib::BuildCurves3d(w);
    return w;
  };
  BRepOffsetAPI_ThruSections loft(Standard_True, Standard_True);
  loft.AddWire(wire_at(r_out));
  loft.AddWire(wire_at(r_in));
  loft.CheckCompatibility(Standard_False);
  loft.Build();
  if (!loft.IsDone()) throw Standard_Failure("loft");
  return loft.Shape();
}

// Kerf: a flat drawing rolled onto a cylinder, as the solid between radii
// `r_out` and `r_in`. `frame`: center, axis, front (9 numbers). `segs`:
// each piece its degree (1 or 3) then that many + 1 points (angle radians,
// height along the axis from the center). The pieces are exact 2D curves on
// each cylinder; the loft joins them square to the wall. A drawing that goes
// exactly once around has its left and right edges on the same line, which
// makes a solid that touches itself; that one is cut into two halves, each
// wrapped, then fused into a ring. Null if OCC can't.
inline std::unique_ptr<TopoDS_Shape> kerf_wrap(rust::Slice<const double> frame, double r_out, double r_in,
                                               rust::Slice<const double> segs) {
  try {
    if (frame.size() != 9) return nullptr;
    gp_Ax3 ax(gp_Pnt(frame[0], frame[1], frame[2]), gp_Dir(frame[3], frame[4], frame[5]),
              gp_Dir(frame[6], frame[7], frame[8]));
    std::vector<Handle(Geom2d_Curve)> curves;
    std::vector<Handle(Geom_Curve)> flat;
    double lo = 1e300, hi = -1e300, bot = 1e300, top = -1e300;
    size_t i = 0;
    while (i < segs.size()) {
      int deg = (int)segs[i++];
      if (deg < 1 || i + 2 * (deg + 1) > segs.size()) return nullptr;
      TColgp_Array1OfPnt2d poles(1, deg + 1);
      TColgp_Array1OfPnt poles3(1, deg + 1);
      for (int k = 0; k <= deg; k++) {
        poles.SetValue(k + 1, gp_Pnt2d(segs[i], segs[i + 1]));
        poles3.SetValue(k + 1, gp_Pnt(segs[i], segs[i + 1], 0.0));
        lo = std::min(lo, segs[i]);
        hi = std::max(hi, segs[i]);
        bot = std::min(bot, segs[i + 1]);
        top = std::max(top, segs[i + 1]);
        i += 2;
      }
      curves.push_back(new Geom2d_BezierCurve(poles));
      flat.push_back(new Geom_BezierCurve(poles3));
    }
    if (hi - lo < 2.0 * M_PI - 1e-7) {
      return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape(kerf_wrap_loop(ax, r_out, r_in, curves)));
    }
    // Once around: split the flat drawing at the middle, in its own plane.
    BRepBuilderAPI_MakeWire mw;
    for (const auto &c : flat) {
      mw.Add(BRepBuilderAPI_MakeEdge(c).Edge());
      if (!mw.IsDone()) return nullptr;
    }
    TopoDS_Face face = BRepBuilderAPI_MakeFace(mw.Wire(), Standard_True).Face();
    gp_Pln plane(gp::XOY());
    double mid = 0.5 * (lo + hi), pad = 1.0 + (top - bot);
    std::vector<TopoDS_Shape> halves;
    for (int side = 0; side < 2; side++) {
      double a = side == 0 ? lo - pad : mid, b = side == 0 ? mid : hi + pad;
      TopoDS_Face rect = BRepBuilderAPI_MakeFace(plane, a, b, bot - pad, top + pad).Face();
      BRepAlgoAPI_Common common(face, rect);
      if (!common.IsDone()) return nullptr;
      for (TopExp_Explorer fx(common.Shape(), TopAbs_FACE); fx.More(); fx.Next()) {
        TopoDS_Face f = TopoDS::Face(fx.Current());
        std::vector<Handle(Geom2d_Curve)> part;
        for (BRepTools_WireExplorer wx(BRepTools::OuterWire(f), f); wx.More(); wx.Next()) {
          double f0, f1;
          Handle(Geom_Curve) c3 = BRep_Tool::Curve(wx.Current(), f0, f1);
          if (c3.IsNull()) continue;
          Handle(Geom2d_Curve) c2 = GeomAPI::To2d(c3, plane);
          Handle(Geom2d_Curve) t = new Geom2d_TrimmedCurve(c2, f0, f1);
          if (wx.Current().Orientation() == TopAbs_REVERSED) t->Reverse();
          part.push_back(t);
        }
        halves.push_back(kerf_wrap_loop(ax, r_out, r_in, part));
      }
    }
    if (halves.size() < 2) return nullptr;
    TopTools_ListOfShape args, tools;
    args.Append(halves[0]);
    for (size_t k = 1; k < halves.size(); k++) tools.Append(halves[k]);
    BRepAlgoAPI_Fuse fuse;
    fuse.SetArguments(args);
    fuse.SetTools(tools);
    fuse.Build();
    if (!fuse.IsDone()) return nullptr;
    ShapeUpgrade_UnifySameDomain unify(fuse.Shape(), Standard_True, Standard_True, Standard_False);
    unify.Build();
    return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape(unify.Shape()));
  } catch (...) {
    return nullptr;
  }
}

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
