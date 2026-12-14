# Skyrim SE body studies

**offline-only** · Convert one skinned shape to [Backlot `.bmesh` v1](../../docs/src/content/docs/animators/custom-body-and-morph-contract.md). Use ordinary Python 3.11+ with NumPy 2.x. Blender, the game and mod executables are unnecessary. The importer never installs a pack.

## Windows picker

For a complete body, hands and feet, open [import_skyrim_parts.pyw](import_skyrim_parts.pyw) directly or choose **Import body set…** in the single-mesh window. Follow the [multipart walkthrough](skyrim-parts-picker.md) for archive selection, shared scale and checked exports. See [male parts](skyrim-male.md) for HIMBO and TNG compatibility.

Double-click [import_skyrim_body.pyw](import_skyrim_body.pyw) with Python and Tk installed, or run `python tools/blender/import_skyrim_body.pyw` from the checkout.

1. Choose a mesh NIF or a local ZIP, RAR or 7z archive. Use the dropdown to choose a body, hand or foot mesh and check the shape name. The archive stays on disk and selected NIF data is read into memory. RAR and 7z require Windows' built-in tar. If an archive name or layout is unsupported, select a loose NIF.
2. Choose the matching skeleton NIF or archive, for example XP32. Check the variant in the dropdown. Use the same skeleton for the body and hands. Hand fitting is on by default. Clear it to compare the original bind.
3. Click **Check import**. Enable helper merging or face removal only if the reported loss is acceptable. Check the exported pivot gap, surface adjustment, merged weights and unused vertices. Changing the selection or options invalidates the preview.
4. Optionally click **Choose sliders** and select a local TRI, OSD or archive. Check the member and compare the displayed pair SHA-256 with any previously reviewed fingerprint. Confirm the exact mesh and position offsets in the source project. OSD lists shape-prefixed candidates, which can include UV or zap data. Choose a source slider and a distinct target channel for each **Add**. Only explicitly added mappings are exported.
5. Click **Preview mappings** and select each mapped row. The chart shows signed X, Y and Z ranges in millimetres across the exported offsets at full strength. The centre line marks zero. Check the moved vertex count and peak displacement against the intended effect. Click **Use mappings**, then **Check import**. **Review mappings** reopens the selection. Changing the mesh or shape clears it. The picker compares the full output with the preview at check and save time. If a new skeleton or option changes the bytes, preview the mappings again. A changed slider file fails the pair check and requires a fresh selection.
6. Click **Save mesh** and choose a new `.bmesh` file. Existing files are protected. This single-mesh flow handles one skinned shape at a time. Use the CLI below for scale overrides or to enforce a previously saved fingerprint on first inspection.

## Save and replay local settings

After **Check import**, click **Save settings** to create a private JSON file.
For a command-line import, add `--save-settings` to either the single-shape or
[matching parts](skyrim-parts.md) command. For example, from the checkout with
your own files in an ignored `.cache/body` folder, run

```powershell
python -B tools/blender/import_skyrim_body.py .cache/body/body.nif --shape Body --collapse --tri .cache/body/body.tri --morph "MyCorrective=belly_bulge" --save-settings .cache/body/study.json
python -B tools/blender/skyrim_recipe.py .cache/body/study.json
python -B tools/blender/skyrim_recipe.py .cache/body/study.json --out .cache/body/repeat.bmesh
```

Use only settings and inputs you trust on your own computer. Keep settings
outside packs and version control. They contain absolute local paths, selected
member names, shape names, effective meters per unit, fitting and cleanup
options, explicit slider mappings, the reviewed pair fingerprint when present,
and SHA-256 hashes of selected inputs and outputs. They contain no mesh data
or output destinations. The picker reads the selected files again before
saving settings. The CLI can save settings without exporting a mesh.

Replay checks the bytes of each selected member. Unrelated archive contents
can change. Replay runs the importer and verifies each resulting mesh before
writing anything. Omit `--out` to verify only. Choose a new file or parts
directory to export. If an input changes or moves, review it and save fresh
settings. A changed importer or numerical environment can also change the
output hash. Review a new import before accepting that difference.

## Command line

Use matching files from the same body build. Keep downloads, extracted inputs, reports and derived meshes outside version control. The examples assume a local ignored `.cache/body` directory. Substitute your shape and dataset names.

```powershell
python -m pip install "numpy>=2,<3"
python tools/blender/import_skyrim_body.py .cache/body/body.nif
python tools/blender/import_skyrim_body.py .cache/body/body.nif --shape Body --skeleton .cache/body/skeleton_female.nif --collapse --tri .cache/body/body.tri
python tools/blender/import_skyrim_body.py .cache/body/body.nif --shape Body --collapse --tri .cache/body/body.tri --morph "MyCorrective=belly_bulge" --out .cache/body/study.bmesh
```

The default run prints JSON after encoding and decoding in memory. Multiple shapes require an exact `--shape`. An ambiguity error lists up to 32 choices. Only `--out` writes a mesh, and the destination must be new. Read the report before using a result.

- **Skeleton and units.** The raw Skyrim basis rotates 180° around Z to Backlot meters, giving `(-x, -y, z)` and preserving winding. Default scale is 0.95 divided by bind pelvis Z, a normalization choice shared with the named HKX prototype. Supply `--meters-per-unit` to override it or to use the same measured scale across separate body parts. Without a pelvis, supply a scale or an XP32 skeleton. Coordinates stay ground-relative.
- **Bind pose.** The inverse global-to-skin transform places vertices in rest space. Compose it with each inverse skin-to-bone transform to recover the source joint frame. With `--skeleton`, hand and finger frames come from the target hierarchy. The importer blends target times inverse source transforms using each vertex's original weights, transforms normals by inverse transpose, and applies only the linear part to morph offsets. Other joints retain their mesh bind when available. Backlot stores translation-only inverse binds for rest-relative rotations. Use `--keep-source-hands` to measure without fitting. No T-pose or animation conversion occurs.
- **Measurements.** `max_source_pivot_error_mm` compares source pivots against the skeleton. `max_xp32_pivot_error_mm` compares the decoded output pivots against that same skeleton. A null maximum means there are no comparable pivots. Per-bone values in `source_pivot_error_m` and `xp32_pivot_error_m` are in meters.
- **Hand surface.** Different offsets across a knuckle can fold triangles even with correctly fitted pivots. The importer compares signed area against the same triangle transformed with constant mean weights. Below 8% it projects the corners toward 12% to allow neighboring corrections to settle. These are prototype heuristics. Failure to stabilize within 64 passes rejects the fit. `hand_faces_guarded` counts initially flagged faces and `max_hand_adjustment_mm` reports the largest displacement from the weighted fit. This local check cannot establish global non-intersection, seam compatibility across separate meshes or behavior under animation.
- **Weights.** XP32 pelvis, torso, neck, head, limbs and fingers use exact names and body-kit IDs. Skyrim Spine, Spine1 and Spine2 map to Backlot Spine0, Spine1 and Spine3. No synthetic Spine2 influences are inserted. Packed global bone slots become palette indices. Equal targets merge and weights normalize. Unknown weighted bones fail. `--collapse` explicitly projects listed twist, toe and soft-tissue helpers onto primary bones. Review `collapsed_bones`, affected vertex count and the mean fraction of weight reassigned per vertex. This loses independent helper motion.
- **Geometry.** UVs retain source ordering. Normals come from packed data or area-weighted faces. The dominant target supplies a region hint and skin or limb material. Repeated triangle indices fail. Distinct vertices can coincide at rest. By default those zero-area faces also fail. `--drop-degenerate` omits them while preserving all vertex numbers and reports dropped faces and unused vertices. This may remove faces that would open under a morph.
- **Morphs.** Supply either a RaceMenu TRIP `.tri` or a BodySlide v1 `.osd`. Inspect `position_sliders` or `osd_candidates`. OSD candidates use the full dataset key starting with the shape name. Prefix matching alone cannot establish ownership or distinguish position, zap and UV data. Check the source slider project and map only verified position offsets. For example, use `--osd .cache/body/body.osd --morph "BodyMyCorrective=belly_bulge"`. Repeat `--morph` for distinct canonical channels. The importer transforms sparse position deltas as vectors and writes zero normal deltas. Check `mapped_deltas` and `missing_channels`. Matching indices cannot prove identical topology or semantic equivalence. No mapping is inferred or certified.

### Reuse a reviewed slider pair

First check the source project or distribution for the exact mesh, shape and position sliders. Keep the report's `slider_pair_sha256` from that review. Pass this saved value to `--expect-slider-pair` on later imports. For example, if `$pair` contains the reviewed value, run

```powershell
python tools/blender/import_skyrim_body.py .cache/body/body.nif --shape Body --collapse --tri .cache/body/body.tri --expect-slider-pair $pair --morph "MyCorrective=belly_bulge" --out .cache/body/repeat.bmesh
```

The fingerprint binds the exact NIF bytes, shape name, source format and entire TRI or OSD file. A change anywhere in either file, even metadata or a different shape, requires a fresh review. A mismatch stops the import before writing. The report sets `slider_pair_checked` only when the supplied fingerprint matched. Without a pin, the original format and index checks still apply. These sparse formats contain no base vertex list. Computing a fingerprint from an unknown pair cannot establish compatibility. Review mapping choices, skeleton and scale separately.

## Limits and verification

The [NIF reader](skyrim_nif.py) accepts little-endian Gamebryo 20.2.0.7, user 12, stream 100, skinned BSTriShape with NiSkinInstance or BSDismemberSkinInstance, NiSkinData and triangle-list NiSkinPartition. Supported packed strides are 32, 36, 40 and 44 bytes with the exact descriptors in the reader. The 36-byte color layout discards vertex colors and derives normals from geometry. Inputs are capped at 64 MiB each. See the [NIF schema](https://github.com/niftools/nifxml/blob/develop/nif.xml) and [BodySlide dataset format](https://github.com/ousnius/BodySlide-and-Outfit-Studio/blob/dev/src/components/DiffData.cpp).

Unsupported features include classic Skyrim NiTriShape, inline or static geometry, strip partitions, other vertex layouts, joining shapes, weight endpoint interpolation, head TRI, UV morph export, preset or OSP evaluation, texture and shader conversion, and CBPC/SMP simulation. The tool neither reads HKX nor depends on the motion importer.

A successful round trip establishes binary compatibility only. A complete body pack still needs rig and pose checks, watertight geometry, authored material regions and correctives, measured septum clearance, corridor grids, calibration and visual review. This tool produces no pack, body profile or live verification. Run the [body requirements check](body-requirements.md) on saved exports to identify missing measurements.

Run the generated binary fixtures and existing contract tests from the repository root.

```powershell
python -B tools/blender/test_import_skyrim_body.py
python -B tools/blender/test_backlot_body_kit.py
# Requires Cargo. Compare every index, position and normal offset after Rust decoding.
python -B tools/blender/test_skyrim_slider_readback.py
```

## Check both hands in motion

Use loose hand and skeleton NIFs with the [offline replay](skyrim_hand_motion.py).
It fits the hands with helper collapse enabled, then reads the exported
`.bmesh` back for linear blend skinning. Supply a new output folder per pair.
Use `--shape Hands` for an ambiguous mesh if that is the exact shape name.
Keep the entire output private because it includes derived geometry.

```powershell
python -B tools/blender/test_skyrim_hand_motion.py
foreach ($hand in "cbbe0","cbbe1","ube") {
    foreach ($rig in "xp32","ygNord","sse") {
        python -B tools/blender/skyrim_hand_motion.py ".cache/body/$hand.nif" ".cache/body/$rig.nif" --out ".cache/body/replay/$hand-$rig"
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
}
```

Here the hand files are the two CBBE 3BA third-person weight endpoints
and UBE Release Hands. The rigs are XP32 female, ygNord female and
BodySlide SSE female. Both hands need all fifteen weighted finger joints.
The script drives one side at a time from fitted rest to open palm, fist
and pinch in ten equal steps, including both endpoints. The wrist stays
fixed. The pinch aims the curled thumb at an estimated index tip. The
reported tip gap uses one extrapolated distal segment per digit. It cannot
establish skin contact or exclude intersections.

Inspect `report.json` for input hashes, fitting options and per-frame counts.
Each face has a moving reference obtained by applying its three corners'
mean skinning matrix to both rest edges. The projected area ratio is one
under rigid motion. Negative values flag local reversals and zero indicates
no projected area. A missing reference stops the run. Counts are diagnostic,
so a completed run can still report reversals. No motion repair is applied.

Each sweep saves its worst frame alongside `hands.bmesh`, for example
`L-fist.npz`. Rank by most reversed faces, most zero projections, then
lowest ratio, retaining the first frame on ties. Load with `numpy.load`
to inspect `step`, the complete `posed` vertex array in meters, and the
triangle array `faces`. Both `reversed_ids` and `zero_ids` index that array
from zero. The opposite hand remains at rest.

### Inspect the fit and worst poses

Add `--preview` to a replay with a fresh output folder. This offline-only
option uses NumPy and writes a self-contained `preview.html`. Keep it private.
Its vector drawings contain derived geometry.

```powershell
python -B tools/blender/skyrim_hand_motion.py .cache/body/ube.nif .cache/body/xp32.nif --out .cache/body/inspect --preview
python -B tools/blender/test_skyrim_hand_preview.py
```

Open the HTML locally. Each hand uses one camera and scale for six views.

- Compare source rest, the weighted fit before correction, and the decoded
  export. Amber tracks the same initially flagged faces in all three panels.
  The count excludes neighboring triangles affected indirectly by the guard.
- Check palm, fist and pinch at their respective worst steps. The minimum
  is the signed area ratio. Red marks reversed triangles and cyan marks zero
  projections. Each panel uses the same snapshot saved to its `.npz` file.
- Toggle highlights to inspect the surface. Hover for a zero-based ID or
  expand the counts to see all IDs, including hidden and overlapping faces.
  Browser zoom preserves the outlines. Visibility uses approximate centroid
  depth sorting. The images cannot establish contact or rule out collisions.

The preview reads the current fit and replay in memory. It never combines
an existing folder with new inputs. Match the displayed mesh SHA-256 to
`report.json` when comparing runs.
