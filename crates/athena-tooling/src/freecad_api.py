"""FreeCAD's native API for bounded parametric solids."""
import json
import math
import os
import pathlib
import re
import sqlite3
import sys


class InvalidModel(ValueError):
    pass


def _geometry(spec):
    length, width, height, diameter = (spec[key] for key in ("length", "width", "height", "diameter"))
    return length, width, height, diameter / 2


def _normal_part(doc, app, spec, editing):
    if editing:
        stock, hole, result = [doc.getObject(name) for name in ("AthenaStock", "AthenaHole", "AthenaResult")]
        if (not all((stock, hole, result)) or
                (stock.TypeId, hole.TypeId, result.TypeId) != ("Part::Box", "Part::Cylinder", "Part::Cut") or
                result.Base != stock or result.Tool != hole or len(doc.Objects) != 3):
            return None
    else:
        stock = doc.addObject("Part::Box", "AthenaStock")
        hole = doc.addObject("Part::Cylinder", "AthenaHole")
        result = doc.addObject("Part::Cut", "AthenaResult")
        result.Base, result.Tool = stock, hole
    length, width, height, radius = _geometry(spec)
    stock.Length, stock.Width, stock.Height = length, width, height
    stock.Placement = app.Placement()
    stock.Label = "Stock"
    gap = min(1, height)
    hole.Radius, hole.Height, hole.Angle = radius, height + 2 * gap, 360
    hole.Placement = app.Placement(app.Vector(length / 2, width / 2, -gap), app.Rotation())
    hole.Label = "Through hole"
    result.Label = spec["name"]
    doc.Label = spec["name"]
    doc.recompute()
    if app.GuiUp:
        stock.Visibility = hole.Visibility = False
    if result.Shape.isNull() or not result.Shape.isValid():
        raise ValueError("The FreeCAD boolean operation did not produce a valid shape.")
    return result


def _stock_shape(app, part, spec):
    boxes = [part.makeBox(*box["sizeMm"], app.Vector(*box["originMm"]))
             for box in spec["stock"]]
    shape = boxes[0].fuse(boxes[1:]).removeSplitter() if len(boxes) > 1 else boxes[0]
    if not shape.isValid() or len(shape.Solids) != 1:
        raise InvalidModel("The stock boxes must form a single connected solid.")
    return shape


def _hole_depths(app, part, stock, spec):
    expected = []
    for hole in spec["holes"]:
        x, y = hole["centerMm"]
        radius = hole["diameterMm"] / 2
        bounds = stock.BoundBox
        axis = part.makeLine(app.Vector(x, y, bounds.ZMin - 1), app.Vector(x, y, bounds.ZMax + 1))
        inside = stock.common(axis).Edges
        if not inside:
            raise InvalidModel("Each hole center must cross the stock.")
        start = min(edge.BoundBox.ZMin for edge in inside)
        end = max(edge.BoundBox.ZMax for edge in inside)
        if not math.isclose(sum(edge.Length for edge in inside), end - start, abs_tol=1e-6):
            raise InvalidModel("Each hole must cross a continuous section of the stock.")
        # Check the entire profile against the uncut solid, including clearance from stock edges.
        cylinder = part.makeCylinder(radius + 0.001, end - start, app.Vector(x, y, start))
        if not math.isclose(stock.common(cylinder).Volume, cylinder.Volume, rel_tol=1e-8, abs_tol=1e-8):
            raise InvalidModel("A through-hole profile crosses a stock edge or step.")
        expected.append((x, y, radius, start, end))
    return expected


def _model(doc, app, part, spec):
    _hole_depths(app, part, _stock_shape(app, part, spec), spec)
    stock = []
    for number, box in enumerate(spec["stock"], 1):
        feature = doc.addObject("Part::Box", f"Stock{number}")
        feature.Length, feature.Width, feature.Height = box["sizeMm"]
        feature.Placement = app.Placement(app.Vector(*box["originMm"]), app.Rotation())
        stock.append(feature)
    if len(stock) == 1:
        result = stock[0]
    else:
        result = doc.addObject("Part::MultiFuse", "StockUnion")
        result.Shapes, result.Refine = stock, True
    for number, hole in enumerate(spec["holes"], 1):
        cutter = doc.addObject("Part::Cylinder", f"Hole{number}")
        cutter.Radius, cutter.Height = hole["diameterMm"] / 2, 3002
        # Cover the entire allowed Z span so editing the stock thickness keeps the cut through.
        cutter.Placement = app.Placement(app.Vector(*hole["centerMm"], -1001), app.Rotation())
        cut = doc.addObject("Part::Cut", f"Cut{number}")
        cut.Base, cut.Tool, cut.Refine = result, cutter, True
        result = cut
    doc.Label = result.Label = spec["name"]
    doc.recompute()
    if app.GuiUp:
        for feature in doc.Objects:
            feature.Visibility = feature == result
    if result.Shape.isNull() or not result.Shape.isValid() or len(result.Shape.Solids) != 1:
        raise InvalidModel("The cuts must leave one valid solid.")
    return result


def _author(app, part, workspace, spec):
    original = workspace / ".athena-source.FCStd"
    editing = original.is_file()
    doc = app.openDocument(str(original)) if editing else app.newDocument("AthenaPart")
    try:
        result = _model(doc, app, part, spec) if "stock" in spec else _normal_part(doc, app, spec, editing)
        if result is None:
            return {"status": "unsupported", "message": "The source is not an Athena parametric FreeCAD part."}
        native, step = _paths(workspace, spec)
        if native.exists() or step.exists():
            raise ValueError("The new FreeCAD output location is occupied.")
        doc.saveAs(str(native))
        part.export([result], str(step))
        return {"status": "ok"}
    finally:
        app.closeDocument(doc.Name)


def _locked_author(app, part, workspace, spec, writer):
    if writer is None:
        return _author(app, part, workspace, spec)
    uri = pathlib.Path(writer["lock"]).as_uri() + "?mode=rw"
    db = sqlite3.connect(uri, timeout=0, uri=True)
    try:
        db.execute("BEGIN EXCLUSIVE")
        with open(writer["marker"], encoding="utf-8") as file:
            if json.load(file)["attemptId"] != writer["attemptId"]:
                return {"status": "denied", "message": "The FreeCAD write grant is inactive."}
        return _author(app, part, workspace, spec)
    finally:
        db.close()


def _paths(workspace, spec):
    return (workspace / (spec["name"] + ".FCStd"), workspace / (spec["name"] + ".step"))


def _step_units(path):
    source = path.read_text(encoding="ascii", errors="replace")
    # The direct FreeCAD exporter declares physical length units independently
    # of OCC's conversion to internal millimetres when the file is reopened.
    assignments = re.findall(r"GLOBAL_UNIT_ASSIGNED_CONTEXT\s*\(\(([^()]+)\)\)", source)
    records = dict(re.findall(r"#(\d+)\s*=\s*(.*?);", source, flags=re.S))
    if not assignments:
        raise ValueError("The STEP file has no declared length units.")
    length_units = re.compile(r"SI_UNIT\s*\(\s*\.MILLI\.\s*,\s*\.METRE\.\s*\)")
    for assignment in assignments:
        length = [records.get(ref, "") for ref in re.findall(r"#(\d+)", assignment)
                  if "LENGTH_UNIT" in records.get(ref, "")]
        if len(length) != 1 or not length_units.search(length[0]):
            raise ValueError("The STEP geometry is not explicitly declared in millimetres.")
    return "mm"


def _inspect(app, part, shape, units, spec):
    if shape.isNull() or not shape.isValid() or not shape.isClosed() or len(shape.Solids) != 1:
        raise ValueError("A reopened file did not contain one closed, valid solid.")
    solid = shape.Solids[0]
    length, width, height, radius = _geometry(spec)
    bounds = solid.BoundBox
    dimensions = [bounds.XLength, bounds.YLength, bounds.ZLength]
    close = lambda a, b: math.isclose(a, b, rel_tol=0, abs_tol=0.0001)
    if not all(close(a, b) for a, b in zip(dimensions, (length, width, height))):
        raise ValueError("A reopened file has unexpected external dimensions.")
    x, y = bounds.XMin + length / 2, bounds.YMin + width / 2
    holes = []
    for face in solid.Faces:
        surface = face.Surface
        if not isinstance(surface, part.Cylinder):
            continue
        if (close(x, surface.Center.x) and close(y, surface.Center.y) and close(radius, surface.Radius)
                and close(abs(surface.Axis.z), 1) and close(bounds.ZMin, face.BoundBox.ZMin)
                and close(bounds.ZMax, face.BoundBox.ZMax)):
            holes.append(surface)
    if len(holes) != 1 or any(solid.isInside(app.Vector(x, y, bounds.ZMin + height * f), 1e-6, False)
                             for f in (0.1, 0.5, 0.9)):
        raise ValueError("A reopened file is missing the specified central through-hole.")
    expected = length * width * height - math.pi * radius * radius * height
    if not math.isclose(solid.Volume, expected, abs_tol=0.001, rel_tol=1e-9):
        raise ValueError("A reopened file has unexpected solid volume.")
    return {"units": units, "dimensionsMm": dimensions, "throughHole": {
        "diameterMm": 2 * holes[0].Radius, "centerMm": [x - bounds.XMin, y - bounds.YMin],
        "depthMm": bounds.ZLength}, "closed": True, "valid": True, "solids": 1,
        "volumeMm3": solid.Volume, "expectedVolumeMm3": expected}


def _inspect_model(app, part, shape, units, stock, expected_holes):
    if shape.isNull() or not shape.isValid() or not shape.isClosed() or len(shape.Solids) != 1:
        raise ValueError("A reopened file did not contain one closed, valid solid.")
    solid = shape.Solids[0]
    bounds = solid.BoundBox
    attributes = ("XMin", "YMin", "ZMin", "XMax", "YMax", "ZMax")

    def close(a, b):
        return math.isclose(a, b, rel_tol=0, abs_tol=0.0001)

    if not all(close(getattr(bounds, attr), getattr(stock.BoundBox, attr)) for attr in attributes):
        raise ValueError("A reopened file has unexpected external bounds.")
    cylinders = [face for face in solid.Faces if isinstance(face.Surface, part.Cylinder)]
    holes = []
    expected_volume = stock.Volume
    for x, y, radius, start, end in expected_holes:
        matching = []
        for face in cylinders:
            surface, wall = face.Surface, face.BoundBox
            u_start, u_end, _, _ = face.ParameterRange
            if (close(x, surface.Center.x) and close(y, surface.Center.y)
                    and close(radius, surface.Radius) and close(abs(surface.Axis.z), 1)
                    and close(start, wall.ZMin) and close(end, wall.ZMax)
                    and close(u_end - u_start, 2 * math.pi)):
                matching.append(face)
        if len(matching) != 1:
            raise ValueError("A reopened file lacks the full cylindrical wall of a specified through-hole.")
        for fraction in (0, 0.1, 0.5, 0.9, 1):
            probe = app.Vector(x, y, start + fraction * (end - start))
            if solid.isInside(probe, 1e-6, True):
                raise ValueError("A reopened file has an obstructed through-hole.")
        measured = matching[0]
        cylinders.remove(measured)
        center = measured.Surface.Center
        holes.append({"centerMm": [center.x, center.y], "diameterMm": 2 * measured.Surface.Radius,
                      "depthMm": measured.BoundBox.ZLength,
                      "zRangeMm": [measured.BoundBox.ZMin, measured.BoundBox.ZMax]})
        expected_volume -= math.pi * radius * radius * (end - start)
    if cylinders or not math.isclose(solid.Volume, expected_volume, abs_tol=0.001, rel_tol=1e-9):
        raise ValueError("A reopened file has an unexpected hole count or solid volume.")
    if solid.cut(stock).Volume > 0.001:
        raise ValueError("A reopened file has geometry outside the specified stock.")
    return {"units": units, "dimensionsMm": [bounds.XLength, bounds.YLength, bounds.ZLength],
            "boundsMm": [getattr(bounds, attr) for attr in attributes], "throughHoleCount": len(holes),
            "throughHoles": holes, "closed": True, "valid": True, "solids": 1,
            "volumeMm3": solid.Volume, "stockVolumeMm3": stock.Volume, "expectedVolumeMm3": expected_volume}


def _verify(app, part, workspace, spec):
    native, step = _paths(workspace, spec)
    if "stock" in spec:
        stock = _stock_shape(app, part, spec)
        holes = _hole_depths(app, part, stock, spec)

        def inspect(shape, units):
            return _inspect_model(app, part, shape, units, stock, holes)
    else:
        def inspect(shape, units):
            return _inspect(app, part, shape, units, spec)

    doc = app.openDocument(str(native))
    try:
        roots = [obj.Shape for obj in doc.RootObjects if hasattr(obj, "Shape") and not obj.Shape.isNull()]
        if len(roots) != 1:
            raise ValueError("The native FreeCAD document has an unexpected shape hierarchy.")
        if app.Units.Quantity("1 mm").Value != 1:
            raise ValueError("The FreeCAD API did not use internal millimetres.")
        native_result = inspect(roots[0], "mm")
    finally:
        app.closeDocument(doc.Name)
    return {"status": "ok", "files": {native.name: native_result,
                                      step.name: inspect(part.read(str(step)), _step_units(step))}}


def main():
    request_path = pathlib.Path(os.environ["ATHENA_FREECAD_REQUEST"])
    with request_path.open(encoding="utf-8") as file:
        request = json.load(file)
    if request.get("modules"):
        sys.path.insert(0, request["modules"])
    workspace = pathlib.Path(request["workspace"])
    mode = request["mode"]
    try:
        import FreeCAD as app
        import Part as part
    except (ImportError, OSError):
        return {"status": "unsupported", "message": "The approved process could not load the FreeCAD Python API."}
    try:
        if mode == "author":
            output = _locked_author(app, part, workspace, request["spec"], request.get("writer"))
        elif mode == "verify":
            output = _verify(app, part, workspace, request["spec"])
        else:
            raise ValueError("Unregistered FreeCAD API operation.")
        return dict(output, version=".".join(app.Version()[:3]))
    except PermissionError:
        return {"status": "denied", "message": "FreeCAD could not access a scoped file."}
    except InvalidModel as error:
        return {"status": "invalid_model", "message": str(error)}
    except Exception as error:
        status = "indeterminate" if mode == "author" else "invalid_result" if isinstance(error, ValueError) else "failed"
        return {"status": status,
                "message": str(error).splitlines()[0][:400] if isinstance(error, ValueError) else "FreeCAD could not complete the scoped operation."}


def _emit_result():
    # On platforms without a standalone FreeCAD Python host this file runs in
    # the Athena-owned FreeCAD app, via a fixed bootstrap macro.
    owner = os.environ.get("ATHENA_FREECAD_OWNER_FILE")
    if not owner or pathlib.Path(owner).read_text(encoding="ascii") == str(os.getpid()):
        output = "ATHENA_CAD_RESULT " + json.dumps(main(), allow_nan=False) + "\n"
        os.write(1, output.encode("utf-8"))
        if owner:
            os._exit(0)


if __name__ == "__main__":
    # FreeCAD's startup removes its imports from __main__, which may share our names.
    import runpy
    runpy.run_path(__file__)["_emit_result"]()
