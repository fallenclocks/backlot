---
title: "Import motion from BVH, pose JSON, GLB or HKX"
description: "Check connected chains, select paired armatures and import named HKX takes for offline analysis."
---

## Check a BVH or pose JSON capture

A partial clip can succeed even if a joint that moves has no destination. Inspect the warnings in the human or JSON report.

- **W0710** identifies an unmapped joint with changing local translation or rotation. Inherited motion from a moving parent does not count. The check runs before resampling.
- **W0711** names a duplicate destination, the source and index retained, and the discarded source and index. The first source wins by default. Check `animated=true` for discarded motion.

Supply exact source labels and canonical names. Repeat either flag to map additional labels or require another chain.

```powershell
backlot-cli --format json import-motion reach.json --out reach.bclip --map-joint segment_b=SKEL_R_UpperArm --map-joint segment_c=SKEL_R_Forearm --require-chain SKEL_R_UpperArm,SKEL_R_Forearm
```

Each listed destination must have exactly one source and descend from the preceding source. Intermediate helper joints are allowed. A missing, ambiguous or disconnected chain fails with E0703 before output is written. Omit the chain check for intentional partial captures. The check verifies hierarchy and coverage only. It cannot establish that an animation looks correct.

## Import two roles from a GLB in Blender

In Quick-Pack choose a GLB or glTF file. Enter the exact Blender armature object names in **GLB initiator armature** and **GLB target armature**. Set **Shared GLB take** to an imported NLA track name present on both armatures. For a file with multiple armatures, leaving these blank lists the available names and tracks. Single-armature files retain the existing default.

Quick-Pack samples both roles on one timeline. The clips contain per-frame root deltas starting at zero. In `rig_export_report.json`, `paired_take.initial_roots` records each role's initial offset in world axes from the initiator, in meters, and its world yaw in degrees. Add cumulative clip deltas to these starting values to reconstruct the two root paths in the same coordinate system. This is offline-only authoring data. The game does not apply those starting placements automatically.

Run the generated two-take regression from the repository root with Blender on PATH.

```powershell
blender --background --factory-startup --python-exit-code 1 --python tools/blender/check_paired_glb.py
```

## Exercise the importer with real motion

Download the GLB archive from [KinemIQ v1.0](https://github.com/Kinemiq/free-game-animations/releases/tag/v1.0) and keep it outside source control. These motions originate in the Quaternius Universal Animation Library and are distributed under CC0. The optional check verifies the archive hash and licence notice before reading eight motion-only takes. Run it with a built CLI and Blender in background mode.

```powershell
blender --background --factory-startup --python-exit-code 1 --python tools/blender/check_motion_corpus.py -- C:\motions\KinemIQ_Free_Animations_CC0_GLB.zip --cli target/dev-fast/backlot-cli.exe
```

Blender samples the animated nodes at 30 fps. The test maps 20 body joints relative to each take's first frame. It compares the Python and Rust encoders to the sampled rotations and pelvis positions, then separately checks that normal import processing retains arm and leg motion. It rejects a deliberately frozen control. It writes temporary clips beside the archive and removes them after the run.

This check covers walking, carrying, crouching, dancing, a pickup, sitting, standing and landing. It does not evaluate visual retargeting, fingers, toes or motion in a game. For Skyrim animations, use the [HKX conversion steps](#import-a-named-hkx-take-offline) with the matching bind skeleton.

## Import a named HKX take offline

Use ordinary Python with NumPy and SciPy. Supply a trusted, separately installed [PyNifly HKX reader](https://github.com/BadDogSkyrim/PyNifly/tree/c100d12c2226c3662764f2a54e25785c7969865e/io_scene_nifly/hkx) and your own motion and bind skeleton. The reader directory must contain `anim_skyrim.py` and its dependencies. The adapter runs its public loaders in a separate Python process and receives JSON. That process executes local Python code with your permissions. Backlot includes no decoder or game assets.

The command accepts one named, non-additive animation in a little-endian `hk_2010.2.0-r1` binary packfile. Keep source files and generated bundles local. For two synchronized roles, import each into a new folder using the same reference and options.

```powershell
$reader = "D:\tools\PyNifly\io_scene_nifly\hkx"
python -B tools/blender/import_hkx.py lead.hkx --skeleton skeleton.hkx --decoder $reader --out .cache/motion/lead
python -B tools/blender/import_hkx.py follow.hkx --skeleton skeleton.hkx --decoder $reader --out .cache/motion/follow
```

The default `--mode reference` retains animated joint offsets. Each folder appears after the clip passes readback. Existing folders are refused.

- **motion.bclip** contains 21 local transforms in the 22-bone hierarchy. The implicit root stays fixed. The pelvis carries the authored displacement from its bind position, including the first frame. Recentering each role at frame zero would lose their original separation.
- **centers.npz** contains the source joint centers before clip quantization. Each decimal Backlot bone ID indexes a frames-by-3 array in meters. The default map supplies 20 measured joints. Load with `numpy.load(path, allow_pickle=False)`.
- **report.json** records hashes, mapping, clock, unit conversion, scale counts and peak readback errors. Compare `fps`, `frames`, `source_duration` and units before combining roles. Matching clocks alone cannot establish intended contact.

Use `--mode rotations` for rotation transfer and pelvis translation only. It omits `centers.npz`. Reference clips can override target body proportions, so compare them at full weight on a rig with matching pelvis height before applying IK or grounding. Neither mode imports scene placement metadata, props, fingers, face channels, annotations or skinning.

### Mapping, timing and scale

To adapt the default Skyrim biped map, export a template from the repository root. Edit the source names in the JSON file and pass `--mapping my-rig.json`.

```powershell
python -B -c "import json, sys; sys.path.insert(0, 'tools/blender'); import import_hkx; print(json.dumps(import_hkx.SKYRIM, indent=2))" | Set-Content -Encoding utf8 my-rig.json
```

- Match source names exactly, including spaces inside brackets. Use one canonical name per source, such as `"SKEL_Pelvis": "Hips"`. Include every canonical joint except `SKEL_ROOT` and optionally `SKEL_Spine2`. With no measured Spine2, the importer places it midway from Spine1 to Spine3 with identity local rotation. A mapped Spine2 adds a 21st measured center.
- Every selected joint and ancestor needs a unique named track. Unmapped helpers contribute to world transforms. The mapped body must share a single root. Separate prop and camera roots are allowed. The importer checks connected chains and allows the pelvis and first spine joint to share a parent. It removes bind rotations in world space before deriving Backlot local rotations. Use `--blender-suffixes` only for labels such as `NPC Hand [Hnd].L`. Ambiguous or unnamed tracks fail.
- The default basis turns both horizontal axes by 180 degrees around Z and normalizes the bind pelvis to 950 mm. Use `--basis backlot` for data already in Backlot axes. Set `--meters-per-unit 0.01` for centimeters. Use the same physical units across roles if their bind heights differ.
- Without `--fps`, the source samples must already fit an integer rate. To resample, choose a rate from 1 to 240 that preserves duration within 0.5 ms. For example, `--fps 30` yields 301 samples across ten seconds, including both endpoints. The importer interpolates local translations and scales linearly and uses quaternion SLERP before composing the hierarchy.
- By default, reference conversion accepts positive uniform scale. Add `--bake-affine` for positive nonuniform scale. The importer composes full affine transforms through helpers and bakes their effect on joint centers into translations. BCLP retains articulated quaternion rotations but cannot encode scale or shear for skinning. The same 5 mm decoded joint error limit applies. Local scales must stay strictly between 0.000001 and 10. With `--bake-affine`, the same bounds apply to world principal stretches.
- The report records `bake_affine` and `max_anisotropy`, the largest ratio of longest to shortest local scale axes across used bind and motion samples. The ratio is null when scale loss is allowed.
- Rotation analysis with reflected, singular or nonuniform scale requires `--mode rotations --allow-scale-loss`. This deliberately discards scale effects on orientation and body shape. Absolute local or world translation components at or above 10,000 source units and scale magnitudes at or above 10 still fail. Use these clips only for rotation analysis.

The encoded pelvis height offset must stay strictly between -1.2 and 0.45 m after rounding. Outside that range playback interprets it as absolute height.

Readback checks the checksum, track descriptors and sampled transforms. Peak local and accumulated rotation errors must stay below 0.01 and 0.05 degrees respectively. Each encoded translation must be within 0.434 mm and reconstructed reference centers within 5 mm. These limits measure encoding accuracy only. Run the synthetic regressions without a decoder or private inputs.

```powershell
python -B tools/blender/test_import_hkx.py
```
