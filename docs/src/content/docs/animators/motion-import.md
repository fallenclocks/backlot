---
title: "Check motion mapping and import a paired GLB"
description: "Require a connected chain, recover unmapped motion and choose two Blender armatures on the same take."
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
