#include <STEPControl_Reader.hxx>
#include <STEPControl_Writer.hxx>
#include <bindings_common.hxx>

inline IFSelect_ReturnStatus read_step(STEPControl_Reader &reader, rust::String theFileName) {
  return reader.ReadFile(theFileName.c_str());
}

inline std::unique_ptr<TopoDS_Shape> one_shape_step(const STEPControl_Reader &reader) {
  return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape(reader.OneShape()));
}

inline IFSelect_ReturnStatus transfer_shape(STEPControl_Writer &writer, const TopoDS_Shape &theShape) {
  return writer.Transfer(theShape, STEPControl_AsIs);
}

inline IFSelect_ReturnStatus write_step(STEPControl_Writer &writer, rust::String theFileName) {
  return writer.Write(theFileName.c_str());
}

// Kerf: write shapes as separate named parts (an XCAF document, so each
// solid's name lands in the STEP's PRODUCT entries). One name per shape, in
// order; a missing or empty name leaves OCC's default. False on any failure.
#include <STEPCAFControl_Writer.hxx>
#include <TDataStd_Name.hxx>
#include <TDocStd_Document.hxx>
#include <TopTools_ListOfShape.hxx>
#include <XCAFApp_Application.hxx>
#include <XCAFDoc_DocumentTool.hxx>
#include <XCAFDoc_ShapeTool.hxx>
#include <string>

inline bool kerf_write_step_named(const TopTools_ListOfShape &shapes, const rust::Vec<rust::String> &names,
                                  rust::String theFileName) {
  try {
    Handle(XCAFApp_Application) app = XCAFApp_Application::GetApplication();
    Handle(TDocStd_Document) doc;
    app->NewDocument("MDTV-XCAF", doc);
    Handle(XCAFDoc_ShapeTool) tool = XCAFDoc_DocumentTool::ShapeTool(doc->Main());
    size_t i = 0;
    for (TopTools_ListIteratorOfListOfShape it(shapes); it.More(); it.Next(), ++i) {
      TDF_Label label = tool->AddShape(it.Value(), Standard_False);
      if (i < names.size() && names[i].size() > 0) {
        std::string name(names[i]);
        TDataStd_Name::Set(label, TCollection_ExtendedString(name.c_str(), Standard_True));
      }
    }
    STEPCAFControl_Writer writer;
    writer.SetNameMode(Standard_True);
    bool ok = writer.Transfer(doc, STEPControl_AsIs) && writer.Write(theFileName.c_str()) == IFSelect_RetDone;
    app->Close(doc);
    return ok;
  } catch (...) {
    return false;
  }
}

// Kerf: read a STEP as separate named solids, in order, into one compound
// (`names` gets one entry per solid). Assemblies are walked with their
// placements; part names come from the product (or instance) names. Open
// shells (surface models, as Pro/E often exports) are sewn and closed into
// solids. False on any failure.
#include <STEPCAFControl_Reader.hxx>
#include <TDF_LabelSequence.hxx>
#include <TopLoc_Location.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Compound.hxx>
#include <BRep_Builder.hxx>
#include <BRepBuilderAPI_Sewing.hxx>
#include <BRepBuilderAPI_MakeSolid.hxx>
#include <ShapeFix_Solid.hxx>

inline std::string kerf_label_name(const TDF_Label &label) {
  Handle(TDataStd_Name) n;
  if (label.FindAttribute(TDataStd_Name::GetID(), n)) {
    TCollection_AsciiString a(n->Get());
    return std::string(a.ToCString());
  }
  return std::string();
}

inline void kerf_add_solids(const TopoDS_Shape &s, const std::string &name, BRep_Builder &b, TopoDS_Compound &out,
                            rust::Vec<rust::String> &names) {
  for (TopExp_Explorer e(s, TopAbs_SOLID); e.More(); e.Next()) {
    b.Add(out, e.Current());
    names.push_back(rust::String(name));
  }
  // Shells that aren't in a solid: sew and close each one.
  for (TopExp_Explorer e(s, TopAbs_SHELL, TopAbs_SOLID); e.More(); e.Next()) {
    BRepBuilderAPI_Sewing sew(1e-3);
    sew.Add(e.Current());
    sew.Perform();
    for (TopExp_Explorer sh(sew.SewedShape(), TopAbs_SHELL); sh.More(); sh.Next()) {
      BRepBuilderAPI_MakeSolid ms(TopoDS::Shell(sh.Current()));
      if (!ms.IsDone()) continue;
      ShapeFix_Solid fix;
      fix.Init(ms.Solid());
      fix.Perform();
      b.Add(out, fix.Solid());
      names.push_back(rust::String(name));
    }
  }
  // Loose faces (no shell at all): sew them together and close the result.
  bool loose = false;
  BRepBuilderAPI_Sewing sew(1e-3);
  for (TopExp_Explorer e(s, TopAbs_FACE, TopAbs_SHELL); e.More(); e.Next()) {
    sew.Add(e.Current());
    loose = true;
  }
  if (loose) {
    sew.Perform();
    for (TopExp_Explorer sh(sew.SewedShape(), TopAbs_SHELL); sh.More(); sh.Next()) {
      BRepBuilderAPI_MakeSolid ms(TopoDS::Shell(sh.Current()));
      if (!ms.IsDone()) continue;
      ShapeFix_Solid fix;
      fix.Init(ms.Solid());
      fix.Perform();
      b.Add(out, fix.Solid());
      names.push_back(rust::String(name));
    }
  }
}

inline void kerf_walk_label(const Handle(XCAFDoc_ShapeTool) &tool, const TDF_Label &label, const TopLoc_Location &loc,
                            BRep_Builder &b, TopoDS_Compound &out, rust::Vec<rust::String> &names) {
  TDF_Label ref = label;
  TopLoc_Location here = loc;
  std::string name = kerf_label_name(label);
  if (XCAFDoc_ShapeTool::IsReference(label)) {
    XCAFDoc_ShapeTool::GetReferredShape(label, ref);
    here = loc * XCAFDoc_ShapeTool::GetLocation(label);
    std::string product = kerf_label_name(ref);
    if (!product.empty()) name = product;
  }
  if (XCAFDoc_ShapeTool::IsAssembly(ref)) {
    TDF_LabelSequence comps;
    XCAFDoc_ShapeTool::GetComponents(ref, comps);
    for (Standard_Integer i = 1; i <= comps.Length(); ++i) kerf_walk_label(tool, comps.Value(i), here, b, out, names);
    return;
  }
  TopoDS_Shape s = XCAFDoc_ShapeTool::GetShape(ref);
  if (!here.IsIdentity()) s = s.Moved(here);
  kerf_add_solids(s, name, b, out, names);
}

inline std::unique_ptr<TopoDS_Shape> kerf_read_step_parts(rust::String theFileName, rust::Vec<rust::String> &names) {
  BRep_Builder b;
  TopoDS_Compound out;
  b.MakeCompound(out);
  try {
    STEPCAFControl_Reader reader;
    reader.SetNameMode(Standard_True);
    if (reader.ReadFile(theFileName.c_str()) != IFSelect_RetDone) return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape());
    Handle(XCAFApp_Application) app = XCAFApp_Application::GetApplication();
    Handle(TDocStd_Document) doc;
    app->NewDocument("MDTV-XCAF", doc);
    if (!reader.Transfer(doc)) {
      app->Close(doc);
      return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape());
    }
    Handle(XCAFDoc_ShapeTool) tool = XCAFDoc_DocumentTool::ShapeTool(doc->Main());
    TDF_LabelSequence free_shapes;
    tool->GetFreeShapes(free_shapes);
    for (Standard_Integer i = 1; i <= free_shapes.Length(); ++i)
      kerf_walk_label(tool, free_shapes.Value(i), TopLoc_Location(), b, out, names);
    app->Close(doc);
  } catch (...) {
    names.clear();
    return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape());
  }
  return std::unique_ptr<TopoDS_Shape>(new TopoDS_Shape(out));
}
