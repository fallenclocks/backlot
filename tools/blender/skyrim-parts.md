# Import a matching Skyrim SE body, hands and feet

**offline-only** · Use Python 3.11+ and NumPy 2.x. Choose three loose NIFs
from the same build and weight endpoint plus one compatible skeleton. Keep
all inputs, derived meshes and reports private and outside version control.

From the repository root, check the selection first. Substitute the exact
shape names for your files. You can omit a shape when its NIF has only one.

```powershell
$files = @(".cache/body/body.nif", ".cache/body/hands.nif", ".cache/body/feet.nif")
$options = @("--skeleton", ".cache/body/rig.nif", "--body-shape", "3BA", "--hand-shape", "Hands", "--foot-shape", "Feet", "--collapse")
python -B tools/blender/skyrim_parts.py @files @options
```

To repeat the checked selection, save
[private local settings](skyrim-body.md#save-and-replay-local-settings) and
replay into a new directory. All three shapes use the saved body scale and
skeleton. Replay verifies all three mesh hashes before creating the directory.

```powershell
python -B tools/blender/skyrim_parts.py @files @options --save-settings .cache/body/parts.json
python -B tools/blender/skyrim_recipe.py .cache/body/parts.json --out .cache/body/repeated-parts
```

Review the JSON under `parts` for each shape's fitted pivots, helper weights
merged by `--collapse`, and surface changes. Add `--drop-degenerate` only
if omitting zero-area faces is acceptable. Use `--keep-source-hands` to
disable hand fitting. Default scale normalizes the body's pelvis height to
0.95 m once. Use `--meters-per-unit` to set a common scale explicitly.

To save, choose a **new directory** under an existing folder.

```powershell
python -B tools/blender/skyrim_parts.py @files @options --out .cache/body/matched
```

All conversions and boundary checks finish before the directory is created.
Expect `body.bmesh`, `hands.bmesh` and `feet.bmesh`. A disk error during
writing may leave a partial set. To reproduce individual files with the
[single-shape importer](skyrim-body.md), supply the same options and skeleton,
the corresponding `--shape`, and the exact reported `meters_per_unit` value
for **each** file.

## What compatibility means

The [boundary matcher](skyrim-wrist-seams.md) checks both wrists and ankles
in source rest space using the triangles retained after export. A separate
hand shape must have no leg weights and a foot shape must have no arm
weights on those triangles. Unused palette entries are ignored. Each ring
must match uniquely within 0.25 mm and preserve cyclic connectivity.
`boundary_pairs` counts original vertex pairs per side, including UV splits.
If a ring fails, check the part, build, endpoint and units. Matching rings
alone cannot establish provenance or guarantee closure during motion.
The meshes stay separate. This command does no welding, endpoint blending,
morph transfer or complete body pack validation. Run the
[body requirements check](body-requirements.md) on the output directory
to measure each mesh and see which requirements remain unmet.

For Python callers, `skyrim_parts.convert_parts(body, hands, feet, skeleton)`
takes four NIF byte strings and returns `(meshes, report)`. Keyword options
are `body_shape`, `hand_shape`, `foot_shape`, `meters_per_unit`, `collapse`,
`drop_degenerate` and `fit_hands`. Use `save_parts(directory, meshes)` with
a new `pathlib.Path` to save the checked bytes.

## Offline checks

Run `python -B tools/blender/test_skyrim_parts.py` for generated fixtures.
Local comparison used CBBE 3BA endpoints 0 and 1 and UBE Release, each
fitted against XP32, ygNord and BodySlide SSE. A fourth run per set used
XP32 with `--keep-source-hands --meters-per-unit 0.009`. All runs used
`--collapse`, with `--drop-degenerate` for UBE. All 36 saved meshes and
their per-part reports matched separate CLI exports. Swapping only hands or
only feet across the three sets with XP32 rejected all 12 mismatches before
creating output.
