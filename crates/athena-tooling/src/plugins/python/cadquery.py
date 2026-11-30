"""Build a measured solid with the installed OpenCascade-backed CadQuery."""
import math

import cadquery as cq


def execute(tool, p):
    if tool != "drilled_block":
        raise ValueError("unknown recipe")
    length, width = p["lengthMm"], p["widthMm"]
    height, diameter = p["heightMm"], p["diameterMm"]
    if diameter >= min(length, width):
        raise ValueError("the hole must fit inside the block")
    model = cq.Workplane("XY").box(length, width, height).faces(">Z").workplane().hole(diameter)
    solid = model.val()
    if not solid.isValid():
        raise ValueError("invalid solid")
    box = solid.BoundingBox()
    cq.exporters.export(model, "part.step")
    cq.exporters.export(model, "part.stl")
    reopened = cq.importers.importStep("part.step").solids().vals()
    if len(reopened) != 1 or not reopened[0].isValid():
        raise ValueError("invalid reopened solid")
    actual = solid.Volume()
    expected = length * width * height - math.pi * (diameter / 2)**2 * height
    tolerance = max(1e-6, expected * 1e-8)
    return {"volumeMm3": actual, "reopenedVolumeMm3": reopened[0].Volume(), "surfaceAreaMm2": solid.Area(),
            "dimensionsMm": [box.xlen, box.ylen, box.zlen]}, [
        {"metric": "analytic volume (mm³)", "actual": actual, "expected": expected, "absoluteTolerance": tolerance},
        {"metric": "reopened STEP volume (mm³)", "actual": reopened[0].Volume(), "expected": actual, "absoluteTolerance": tolerance},
    ]
