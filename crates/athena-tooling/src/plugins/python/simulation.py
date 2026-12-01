"""Meshing and a bounded steady-state heat reference."""
import csv
from pathlib import Path

import numpy as np


def mesh(size):
    import gmsh

    # The staged file is immutable and has no name chosen by the caller.
    Path("input").rename("part.step")
    gmsh.initialize([], readConfigFiles=False, interruptible=False)
    try:
        gmsh.option.setNumber("General.Terminal", 0)
        gmsh.option.setNumber("General.NumThreads", 1)
        gmsh.option.setNumber("Mesh.MeshSizeMin", size / 2)
        gmsh.option.setNumber("Mesh.MeshSizeMax", size)
        gmsh.model.add("part")
        gmsh.model.occ.importShapes("part.step")
        gmsh.model.occ.synchronize()
        volumes = gmsh.model.getEntities(3)
        if not volumes or len(volumes) > 32:
            raise ValueError("requires a bounded closed solid")
        bounds = gmsh.model.getBoundingBox(-1, -1)
        extents = [bounds[i+3] - bounds[i] for i in range(3)]
        if max(extents) / size > 100 or np.prod(extents) / size**3 > 50_000:
            raise ValueError("mesh resolution exceeds the bounded domain")
        gmsh.model.mesh.generate(3)
        nodes, _, _ = gmsh.model.mesh.getNodes()
        _, tag_groups, _ = gmsh.model.mesh.getElements(3)
        tags = np.concatenate(tag_groups)
        if not 1 <= len(tags) <= 500_000 or not 1 <= len(nodes) <= 500_000:
            raise ValueError("mesh data outside the bounded range")
        quality = float(np.min(gmsh.model.mesh.getElementQualities(tags, "minSICN")))
        if not 0 < quality <= 1:
            raise ValueError("invalid or inverted mesh")
        gmsh.option.setNumber("Mesh.Binary", 0)
        gmsh.write("mesh.msh")
    finally:
        gmsh.finalize()
    return {"nodes": len(nodes), "elements": len(tags), "minimumQuality": quality}, [
        {"metric": "positive signed inverse condition number", "actual": float(quality > 0), "expected": 1,
         "absoluteTolerance": 0}
    ]


def heat(p):
    from scipy.sparse import diags
    from scipy.sparse.linalg import spsolve

    nodes = int(p["nodes"])
    left, right = p["leftCelsius"], p["rightCelsius"]
    k = nodes - 2
    matrix = diags([np.ones(k-1), -2*np.ones(k), np.ones(k-1)], [-1, 0, 1], format="csc")
    rhs = np.zeros(k)
    rhs[0] -= left
    rhs[-1] -= right
    temperature = np.concatenate(([left], spsolve(matrix, rhs), [right]))
    distance = np.linspace(0, 1, nodes)
    reference = left + distance * (right - left)
    error = float(np.max(np.abs(temperature - reference)))
    with open("temperature.csv", "w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(["position_fraction", "temperature_celsius", "analytic_celsius"])
        writer.writerows(zip(distance, temperature, reference))
    return {"nodes": nodes, "maximumAbsoluteError": error}, [
        {"metric": "maximum temperature error (°C)", "actual": error, "expected": 0, "absoluteTolerance": 1e-7}
    ]


def execute(tool, p):
    if tool == "mesh_step":
        return mesh(p["sizeMm"])
    if tool == "steady_heat_rod":
        return heat(p)
    if tool == "uniaxial_elasticity":
        return solve_elasticity(p)
    raise ValueError("unknown recipe")


def solve_elasticity(parameters):
    import meshio
    from skfem import Basis, ElementTetP1, ElementVector, MeshTet, asm, condense, solve
    from skfem.models.elasticity import lame_parameters, linear_elasticity

    original = meshio.read("input", file_format="gmsh")
    points = original.points
    tetra = original.get_cells_type("tetra")
    if not 4 <= len(points) <= 25_000 or not 1 <= len(tetra) <= 100_000:
        raise ValueError("requires a bounded first-order tetrahedral mesh")
    if not np.isfinite(points).all() or np.max(np.abs(points)) > 10_000:
        raise ValueError("mesh coordinates must be finite and in millimetres")
    mesh = MeshTet(points.T, tetra.T)
    basis = Basis(mesh, ElementVector(ElementTetP1()))
    poisson = parameters["poissonRatio"]
    strain = parameters["strain"]
    young = parameters["youngModulusMpa"]
    lam, mu = lame_parameters(young, poisson)
    matrix = asm(linear_elasticity(lam, mu), basis)
    boundary = basis.get_dofs()
    prescribed = np.zeros(basis.N)
    for axis, component in enumerate(basis.split_indices()):
        factor = strain if axis == 0 else -poisson * strain
        prescribed[component] = factor * basis.doflocs[axis, component]
    solution = solve(*condense(matrix, x=prescribed, D=boundary))
    free = basis.complement_dofs(boundary)
    if not len(free) or not np.isfinite(solution).all():
        raise ValueError("requires interior degrees of freedom and a finite solve")
    residual = np.max(np.abs((matrix @ solution)[free]))
    displacement = np.column_stack([solution[i] for i in basis.split_indices()])
    gradient = basis.interpolate(solution).grad
    stress_x = (2 * mu * gradient[0,0] + lam * np.trace(gradient)).mean(axis=-1)
    error = np.max(np.abs(stress_x - young * strain))
    displacement_error = np.max(np.abs(solution - prescribed))
    meshio.write("field.vtu", meshio.Mesh(mesh.p.T, [("tetra",mesh.t.T)],
                 point_data={"displacement_mm":displacement},cell_data={"axial_stress_mpa":[stress_x]}))
    return {"nodes":len(points),"elements":len(tetra),"peakDisplacementMm":float(np.linalg.norm(displacement,axis=1).max()),
            "meanAxialStressMpa":float(np.mean(stress_x)),"maximumAxialStressErrorMpa":float(error)}, [
        {"metric":"maximum affine displacement error (mm)","actual":float(displacement_error),
         "expected":0,"absoluteTolerance":max(1e-10,float(np.max(np.abs(prescribed)))*1e-9)},
        {"metric":"maximum axial stress error (MPa)","actual":float(error),
         "expected":0,"absoluteTolerance":max(1e-7,young*strain*1e-8)},
        {"metric":"free degrees of freedom residual (N)","actual":float(residual),"expected":0,
         "absoluteTolerance":max(1e-6,float(np.max(np.abs(matrix @ prescribed)))*1e-8)},
    ]
