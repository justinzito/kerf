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
