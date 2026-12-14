# Check a three-corridor body offline

**offline-only**. Use Python 3.11+ from the repository root. These read-only
checks accept a [single export](skyrim-body.md) or the directory produced by
[the matching parts importer](skyrim-parts.md). Keep local assets and reports
under `.cache/`.

```powershell
python -B tools/blender/body_requirements.py .cache/body/study.bmesh
python -B tools/blender/body_requirements.py .cache/body/matched
python -B tools/blender/body_requirements.py .cache/body/full.bmesh --face-materials .cache/body/faces.json
```

Read the JSON on stdout. Exit 0 requires top-level `passed` to be true.
Exit 1 indicates failed checks or unreadable input. Exit 2 indicates invalid
arguments. Look under `parts.body` for full measurements. For directories,
the checker reads exactly `body.bmesh`, `hands.bmesh` and `feet.bmesh`. Each
unreadable or missing part is null with a diagnostic in `errors`. Hands and
feet have separate topology, weight, vertex material and corrective counts.
Open edges include intentional part boundaries. Even three individually
closed meshes cannot prove closure after assembly. Directory reports always
fail the full check. Check a joined export to establish closure.

Supply `--face-materials` as a UTF-8 JSON array of integer rows
`[a, b, c, material_id]` for the body only. Use zero-based vertex indices.
The Skyrim importers do not export this evidence. The first two commands
therefore give diagnostics and fail even if slider mapping or boundary
matching succeeded. Run `python -B tools/blender/test_body_requirements.py`
for a generated example with authored face materials.

## Python API

From Python with `tools/blender` on the module path, call
`body_requirements.measure_body_requirements(bmesh_bytes, triangles)`.
Each row of `triangles` must contain the three exported vertex indices in
order followed by the original face material ID. Repeat the polygon material
for every triangle produced during triangulation. Preserve the rows at export.
Vertex materials lose information at boundaries and cannot recover these rows.

Reject malformed inputs on exception. Otherwise require `report["passed"]`
and surface `report["errors"]` on failure. The report includes edge incidence
counts, vertices without positive weights, referenced vertices and faces by
material, corrective counts, and rest and simultaneous dilation clearance
in millimeters. Each corrective count is the number of distinct referenced
vertices with nonzero net position change after adding repeated offsets.
For dilated clearance, `vaginal_dilate` and `anal_dilate` must each move
vertices on their own canal and `vaginal_labia_spread` must move the vaginal
rim. Surface membership comes from authored faces. Missing or mismatched triangle evidence leaves both distances
null and fails the check. A missing or inactive dilation channel leaves only
the dilated distance null when the rest surfaces are available.

The [contract](../../docs/src/content/docs/animators/custom-body-and-morph-contract.md)
defines the full set of regions and channels. The kit measures the nearest
pair of canal vertices. A pass does not certify triangle intersections,
morph semantics, weight normalization, rig alignment, corridor grids,
calibration, visual appearance or runtime compatibility.
