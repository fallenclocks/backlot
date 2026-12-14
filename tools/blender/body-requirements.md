# Check a three-corridor body offline

**offline-only**. This Python 3.11+ measurement core runs independently of
[the Skyrim importer](skyrim-body.md). Run its generated fixture tests from
the repository root with `python tools/blender/test_body_requirements.py`.

From Python with `tools/blender` on the module path, call
`body_requirements.measure_body_requirements(bmesh_bytes, triangles)`.
Each row of `triangles` must contain the three exported vertex indices in
order followed by the original face material ID. Repeat the polygon material
for every triangle produced during triangulation. Preserve the rows at export.
Vertex materials lose information at boundaries and cannot recover these rows.

Reject malformed inputs on exception. Otherwise require `report["passed"]`
and surface `report["errors"]` on failure. The report includes edge incidence
counts, vertices without positive weights, referenced vertices and faces by
material, corrective delta counts, and rest and simultaneous dilation clearance
in millimeters. Missing or mismatched triangle evidence leaves both distances
null and fails the check. A missing or inactive dilation channel leaves only
the dilated distance null when the rest surfaces are available.

The [contract](../../docs/src/content/docs/animators/custom-body-and-morph-contract.md)
defines the full set of regions and channels. The kit measures the nearest
pair of canal vertices. A pass does not certify triangle intersections,
morph semantics, weight normalization, rig alignment, corridor grids,
calibration, visual appearance or runtime compatibility.
