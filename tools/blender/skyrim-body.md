# Skyrim SE body studies

**offline-only** · Convert one skinned shape to [Backlot `.bmesh` v1](../../docs/src/content/docs/animators/custom-body-and-morph-contract.md). Use ordinary Python 3.11+ with NumPy 2.x. Blender, the game and mod executables are unnecessary. The importer reads individual files and never installs a pack.

## Try a local mesh

Use matching files from the same body build. Keep downloads, extracted inputs, reports and derived meshes outside version control. The examples assume a local ignored `.cache/body` directory. Substitute your shape and dataset names.

```powershell
python -m pip install "numpy>=2,<3"
python tools/blender/import_skyrim_body.py .cache/body/body.nif
python tools/blender/import_skyrim_body.py .cache/body/body.nif --shape Body --skeleton .cache/body/skeleton_female.nif --collapse --tri .cache/body/body.tri
python tools/blender/import_skyrim_body.py .cache/body/body.nif --shape Body --collapse --tri .cache/body/body.tri --morph "MyCorrective=belly_bulge" --out .cache/body/study.bmesh
```

The default run prints JSON after encoding and decoding in memory. Multiple shapes require an exact `--shape`. An ambiguity error lists up to 32 choices. Only `--out` writes a mesh, and the destination must be new. Read the report before using a result.

- **Skeleton and units.** The raw Skyrim basis rotates 180° around Z to Backlot meters, giving `(-x, -y, z)` and preserving winding. Default scale is 0.95 divided by bind pelvis Z, a normalization choice shared with the named HKX prototype. Supply `--meters-per-unit` to override it or to use the same measured scale across separate body parts. Without a pelvis, supply a scale or an XP32 skeleton. Coordinates stay ground-relative.
- **Bind pose.** The inverse global-to-skin transform places vertices in rest space. Compose it with each inverse skin-to-bone transform to recover the pivot. Export translation-only inverse binds for Backlot's rest-relative rotations. No T-pose conversion or animation retargeting occurs. `--skeleton` resolves the XP32 node hierarchy, checks that target names exist and reports pivot differences. The skin bind wins when both exist. A skeleton can supply a missing helper target pivot. Inspect `max_xp32_pivot_error_mm` and per-bone errors in meters. A null maximum means there were no comparable pivots. There is no automatic fit threshold.
- **Weights.** XP32 pelvis, torso, neck, head, limbs and fingers use exact names and body-kit IDs. Skyrim Spine, Spine1 and Spine2 map to Backlot Spine0, Spine1 and Spine3. No synthetic Spine2 influences are inserted. Packed global bone slots become palette indices. Equal targets merge and weights normalize. Unknown weighted bones fail. `--collapse` explicitly projects listed twist, toe and soft-tissue helpers onto primary bones. Review `collapsed_bones`, affected vertex count and the mean fraction of weight reassigned per vertex. This loses independent helper motion.
- **Geometry.** UVs retain source ordering. Normals come from packed data or area-weighted faces. The dominant target supplies a region hint and skin or limb material. Repeated triangle indices fail. Distinct vertices can coincide at rest. By default those zero-area faces also fail. `--drop-degenerate` omits them while preserving all vertex numbers and reports dropped faces and unused vertices. This may remove faces that would open under a morph.
- **Morphs.** Supply either a RaceMenu TRIP `.tri` or a BodySlide v1 `.osd`. Inspect `position_sliders` or `osd_candidates`. OSD candidates use the full dataset key starting with the shape name. Prefix matching alone cannot establish ownership or distinguish position, zap and UV data. Check the source slider project and map only verified position offsets. For example, use `--osd .cache/body/body.osd --morph "BodyMyCorrective=belly_bulge"`. Repeat `--morph` for distinct canonical channels. The importer transforms sparse position deltas as vectors and writes zero normal deltas. Check `mapped_deltas` and `missing_channels`. Matching indices cannot prove identical topology or semantic equivalence. No mapping is inferred or certified.

## Limits and verification

The [NIF reader](skyrim_nif.py) accepts little-endian Gamebryo 20.2.0.7, user 12, stream 100, skinned BSTriShape with NiSkinInstance or BSDismemberSkinInstance, NiSkinData and triangle-list NiSkinPartition. Supported packed strides are 32, 40 and 44 bytes with the exact descriptors in the reader. Inputs are capped at 64 MiB each. See the [NIF schema](https://github.com/niftools/nifxml/blob/develop/nif.xml) and [BodySlide dataset format](https://github.com/ousnius/BodySlide-and-Outfit-Studio/blob/dev/src/components/DiffData.cpp).

Unsupported features include classic Skyrim NiTriShape, inline or static geometry, strip partitions, other vertex layouts, joining shapes, weight endpoint interpolation, head TRI, UV morph export, preset or OSP evaluation, texture and shader conversion, and CBPC/SMP simulation. The tool neither reads HKX nor depends on the motion importer.

A successful round trip establishes binary compatibility only. A complete body pack still needs rig and pose checks, watertight geometry, authored material regions and correctives, measured septum clearance, corridor grids, calibration and visual review. This tool produces no pack, body profile or live verification.

Run the generated binary fixtures and existing contract tests from the repository root.

```powershell
python -B tools/blender/test_import_skyrim_body.py
python -B tools/blender/test_backlot_body_kit.py
```
