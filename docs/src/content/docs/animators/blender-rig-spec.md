---
title: "Backlot Blender-to-RAGE 8/9 Rig & Export Spec (`rage9_biped_v1` — V2.1 WYSIWYG)"
description: "Canonical rage9_biped_v1 skeleton, z_up_rh coordinate contract, timeline markers, and Blender export spec."
---

This specification defines how animators and body-mod authors author multi-actor scenes in **Blender 4.x / 5.x** (tested on **Blender 5.3.0**, Windows & macOS) and export validated, 1:1 WYSIWYG `manifest.toml` packs for **Backlot V2.1** across **RDR2 (`RAGE 8`)** and **Grand Theft Auto VI (`RAGE 9`)**.

See also: [`animator-guide.md`](/animators/animator-guide/), [`custom-body-framework-guide.md`](/animators/custom-body-framework-guide/), [`ARCHITECTURE_V2_ALGORITHMS.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ARCHITECTURE_V2_ALGORITHMS.md), and [`ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md).

---

## 1. Scene & Coordinate Space Settings

Every exported pack records its Blender coordinate contract in `[blender]` inside `manifest.toml` so `backlot-cli lint` can catch mismatched scales or frame rates before an animation touches the game:

| Setting | Required Value | Notes |
| :--- | :--- | :--- |
| Coordinate Space | `z_up_rh` | Native Blender right-handed Z-up (matches RAGE world Z-up). |
| Forward Axis | `-Y` | Character faces `-Y` in rest pose (standard Blender front view; Left = `+X`, Right = `-X`). |
| Unit Scale | `1.0` (Meters) | `1 Blender unit = 1.0 m`. Non-`1.0` scales fail export validation. |
| Frame Rate | `30` (or `24` / `60`) | `30 fps` recommended for RAGE clips; `backlot-stage` interpolates smoothly at any game tick rate. |
| Rig Profile | `rage9_biped_v1` | Calibrated 62-bone extended canonical registry below. |
| Root Motion Bone | `SKEL_ROOT` | Ground-projected root bone driving horizontal locomotion and anchor alignment. |

---

## 2. Calibrated 62-Bone Canonical Hierarchy (`rage9_biped_v1`)

Backlot V2 / V2.1 shares one **62-bone extended canonical registry** (`RAGE9_BIPED_V1_EXTENDED_BONES`) identically between Rust (`backlot-bridge`, `backlot-native`) and Python (`tools/blender/backlot_export.py`):

- **22 Core Biped Bones (`RAGE9_BIPED_V1_BONES`):**
  - **Root & Spine:** `SKEL_ROOT` -> `SKEL_Pelvis` -> `SKEL_Spine0` -> `SKEL_Spine1` -> `SKEL_Spine2` -> `SKEL_Spine3` -> `SKEL_Neck_1` -> `SKEL_Head`
  - **Left Arm:** `SKEL_L_Clavicle` -> `SKEL_L_UpperArm` -> `SKEL_L_Forearm` -> `SKEL_L_Hand`
  - **Right Arm:** `SKEL_R_Clavicle` -> `SKEL_R_UpperArm` -> `SKEL_R_Forearm` -> `SKEL_R_Hand`
  - **Left Leg:** `SKEL_L_Thigh` -> `SKEL_L_Calf` -> `SKEL_L_Foot` *(optional child: `SKEL_L_Toe0`)*
  - **Right Leg:** `SKEL_R_Thigh` -> `SKEL_R_Calf` -> `SKEL_R_Foot` *(optional child: `SKEL_R_Toe0`)*
- **2 Prop Hand Sockets (`RAGE9_BIPED_V1_PROP_SOCKETS`):** `PH_L_Hand` (`60309`) and `PH_R_Hand` (`28422`), parented to `SKEL_L_Hand` and `SKEL_R_Hand` for exact palm-frame prop attachment and grasp synthesis.
- **38 Canonical Finger Phalanges (`RAGE9_BIPED_V1_FINGER_BONES`):** 19 per hand (`SKEL_{L,R}_Finger00..02` thumb + `10..13` index, `20..23` middle, `30..33` ring, `40..43` pinky).
- **Cloth & Hair Preservation:** Secondary physics bones (`MH_*`, `CLOTH_*`, `HAIR_*`) remain unkeyed on standard animation layers; Backlot sets `preserve_cloth_hair = true` by default on bone masks so live RAGE cloth/hair simulation stays active.

### Canonical `rage9_biped_v1` Core & Prop-Socket Bone IDs (`u16`)

| Bone Name | `u16` ID | Bone Name | `u16` ID |
| :--- | :--- | :--- | :--- |
| `SKEL_ROOT` | `0` | `SKEL_L_Hand` | `18905` |
| `SKEL_Pelvis` | `11816` | `SKEL_R_Clavicle` | `10706` |
| `SKEL_Spine0` | `23553` | `SKEL_R_UpperArm` | `40269` |
| `SKEL_Spine1` | `24816` | `SKEL_R_Forearm` | `28252` |
| `SKEL_Spine2` | `24817` | `SKEL_R_Hand` | `57005` |
| `SKEL_Spine3` | `24818` | `SKEL_L_Thigh` | `58271` |
| `SKEL_Neck_1` | `39317` | `SKEL_L_Calf` | `63931` |
| `SKEL_Head` | `31086` | `SKEL_L_Foot` | `14201` |
| `SKEL_L_Clavicle` | `64729` | `SKEL_R_Thigh` | `51826` |
| `SKEL_L_UpperArm` | `45509` | `SKEL_R_Calf` | `36864` |
| `SKEL_L_Forearm` | `61163` | `SKEL_R_Foot` | `52301` |
| `PH_L_Hand` | `60309` | `PH_R_Hand` | `28422` |

*Canonical finger IDs (`38` bones):*
- **Left Hand:** `Finger00..02` = `26610, 4089, 4090`; `Finger10..13` = `26611, 4169, 4170, 4171`; `Finger20..23` = `26612, 4185, 4186, 4187`; `Finger30..33` = `26613, 4137, 4138, 4139`; `Finger40..43` = `26614, 4153, 4154, 4155`.
- **Right Hand:** `Finger00..02` = `58866, 64016, 64017`; `Finger10..13` = `58867, 64096, 64097, 64098`; `Finger20..23` = `58868, 64112, 64113, 64114`; `Finger30..33` = `58869, 64064, 64065, 64066`; `Finger40..43` = `58870, 64080, 64081, 64082`.

### Exact Swing+Roll Bijection & Translation Track Rules (V2.1)

1. **Calibrated `rig_calibration.json` Bijection:** When a `rig_calibration.json` exported from a live game session is bound to the Blender armature, `backlot_export.py` samples pose deltas using the exact calibrated swing+roll frame (`retarget_obj_rot * inv(rest_obj_rot)`) rather than a swing-only geometric approximation, and stamps `BclipFlags::TPOSE_REFERENCE` (`bit 3`). This guarantees `Write -> Read -> 6-DoF Solve` identity across both A-pose (RAGE 8/9) and T-pose rigs.
2. **Extra Keyed Bones (up to `MAX_BCLIP_BONES = 256`):** Any additional keyed bone (toes, facial `FB_*`/`FACIAL_*`/`FACE_*`, custom `AUX_*` soft-tissue/orifice bones, or prop bones) exports with a deterministic non-colliding `u16` ID (XOR-folded FNV-1a-64 avoiding `0` and canonical IDs).
3. **Facial & Aux Local Translation Preservation:**
   - **Root & Pelvis (`SKEL_ROOT`, `SKEL_Pelvis`):** Emit `has_translation | has_rotation` (`track_flags = 3`). `SKEL_Pelvis` local translations scale automatically at runtime via `source_pelvis_height_mm`.
   - **Core Humanoid Limbs & Spine (`SKEL_Spine0..3`, `SKEL_Neck_1`, `SKEL_Head`, clavicles, arms, hands, fingers, thighs, calves, feet):** Emit **rotations only** (`track_flags = 2`, `translations = None`) so height-delta retargeting never bakes Blender bone lengths into taller or shorter RAGE peds.
   - **Facial & Custom Aux Bones (`FB_*`, `FACIAL_*`, `FACE_*`, `AUX_*`):** Preserve **local translations alongside rotations** (`track_flags = 3` when translated) so jaw slides, lip parting, cheek pushout, and orifice spreader displacements round-trip 1:1 into the runtime without scale hacks.

---

## 3. V2.1 Blender 1:1 WYSIWYG Studio Workflow

Open **3D Viewport -> Sidebar (`N`) -> Backlot** (`VIEW3D_PT_backlot_export`). V2.1 adds end-to-end live calibration, animator control rigs, external rig retargeting, interactive 3D gizmos, strict parity preflight, and live hot-reload:

### 3.1 Live Calibration Pull & Layered IK/FK Control Rig (`CTRL_*`)

1. **1-Click Live Calibration Pull (IPC `127.0.0.1:7879`):** Connects to a running RDR2/GTA VI Backlot session (or loads an exported `rig_calibration.json` from `backlot-cli live export-rig-calibration`) and builds/updates the exact 62-bone calibrated `rage9_biped_v1` deform rig with live bone rest frames, palm prop sockets (`PH_L_Hand`/`PH_R_Hand`), and pelvis rest height.
2. **Layered Calibrated IK/FK Control Rig (`CTRL_*`):** Builds a non-destructive animator control layer (`CTRL_Pelvis`, `CTRL_IK_Hand_L/R`, `CTRL_IK_Foot_L/R`, elbow/knee pole targets, spine/head FK, and IK/FK blend switches) driving the underlying 62-bone calibrated deform rig via constraints. Animators pose with familiar IK/FK controls while `backlot_export.py` bakes and samples directly from the calibrated deform bones.
3. **1-Click External Rig Retarget & Bake (Rigify / Mixamo / DAZ / Cascadeur / FBX):** Automatically detects source bone hierarchies (Rigify, Mixamo, DAZ Genesis 8/9, Cascadeur, Rokoko, generic `.fbx`/`.bvh`), normalizes Y-up/cm scale, maps 3-spine or 4-spine chains plus fingers onto the calibrated 62-bone rig, and bakes clean rotation-only limb tracks + height-normalized pelvis motion.
4. **Interactive 3D Viewport Gizmos:** Toggle real-time 3D overlays inside Blender's viewport for:
   - **Corridor Splines & Elliptical Openings:** Visualizes `[[depth_waypoints]]` Cubic Hermite curves, anisotropic `(entry_radius_x_m, entry_radius_z_m)` ellipses, and pre-entry capture funnels (`funnel_depth_m`, `funnel_flare_ratio`).
   - **Keep-Out Clearance Hyperplanes:** Renders `keep_out_normal_local` / `keep_out_clearance_m` stop planes so animators can verify nose/chin/pubis clearance visually.
   - **Semantic & Custom Landmarks:** Displays live `anchor_landmark` frames (`face.mouth_center`, `pelvis.corridor_entry`, and `[custom_landmarks.<name>]`).
5. **Preflight `< 1 mm` / `< 0.5 deg` Parity Check (`backlot.preflight_check`):** Validates unit scale, FPS, armature transforms, spine/root completeness, socket/corridor bounds, `.bsdf` checksums, foot-floor contact (`Z ≈ 0`), loop-seam continuity on looping clips, and runs `validate_export_against_calibration()` to enforce **`< 1 mm` position error** and **`< 0.5 deg` orientation error** before export.
6. **1-Click Live Push & Hot-Reload:** Exports `manifest.toml` + `.bclip` + `rig_export_report.json`, runs `backlot-cli lint`, and pushes a `HotReloadPacks` request over Studio IPC (`127.0.0.1:7879`) so the live game session reloads your clip and sockets in place without restarting.

### 3.2 Authoring Operators Reference (`N-Panel -> Backlot`)

| 1-Click Button | Operator ID | What It Authors |
| :--- | :--- | :--- |
| **Setup Actor Role** | `backlot.setup_role` | Tags the active `ARMATURE` with `backlot_role`, `backlot_anim_dict`, `backlot_bone_mask`, `backlot_allow_pelvis_comp`, and `backlot_max_knee_flex_deg`. |
| **Import Anim (FBX/BVH)** | `backlot.import_animation` | Imports Rigify, Mixamo, DAZ, Cascadeur, Rokoko, or standard `.fbx`/`.bvh` clips, remaps 3/4-spine + fingers to `rage9_biped_v1`, and retargets cleanly into Blender 4.x/5.x (`action_slot`). |
| **Quick-Pack FBX/BVH (1-Click)** | `backlot.quick_pack_from_fbx` | Normalizes Y-up/cm scale & rotation, remaps bones, auto-detects loops and foot-lock contacts (`foot_plant_l`/`foot_plant_r`), and writes a complete lint-clean pack (`manifest.toml` + `clips/*.bclip`). |
| **Export `body_profile.toml`** | `backlot.export_body_profile` | Measures the selected clean base character mesh along canonical `SKEL_*` bones (95th-percentile anterior/posterior/lateral/limb thicknesses in mm), auto-classifies `@role:aux.*` bones, and writes a lint-clean `body_profile.toml`. |
| **Add Contact Pin** | `backlot.add_contact_pin` | Creates/parents an `IKPIN_*` Empty with `0.0 -> 1.0 -> 1.0 -> 0.0` `backlot_weight` F-Curve (Blender 4.x & 5.x compatible). |
| **Add Mesh Socket** | `backlot.add_socket` | Creates a `SOCKET_<name>` Empty exported as `[sockets.<name>]` (`point`, `corridor`, `chain`, `surface_patch`, with optional anisotropic funnel, `anchor_landmark`, `contact_archetype`, and `soft_tissue_profile`). |
| **Bake Local SDF** | `backlot.bake_local_sdf` | Samples signed distances around a `SOCKET_*` Empty into a quantized `.bsdf` v1 grid (`4,136` bytes, FNV-1a-64 checksum) and populates `sdf_path`. |
| **Set Contact Anchor** | `backlot.set_contact_anchor` | Drops `anchor:<kind>:...` timeline marker (`bone_to_bone`, `corridor_align`, `chest_to_chest`, `pelvis_to_pelvis`, `pelvis_to_thigh`). |
| **Mark Node** | `backlot.mark_node` | Inserts `node:<id>:<posture_in>-><posture_out>[:loop]` at `scene.frame_current`. |
| **Add Action Window** | `backlot.add_window` | Inserts matching `win:<kind>:<role>:start[:input_action]` and `win:<kind>:<role>:end` markers. |
| **Add Event Keyframe** | `backlot.add_keyframe` | Inserts `kf:<kind>:<role>:<params>` or `kf:garment_state:<role>:<slot>:<state>`. |
| **Preflight Check (1-Click)** | `backlot.preflight_check` | Runs full scene, `.bsdf`, loop-seam, and `< 1 mm` / `< 0.5 deg` calibration parity checks with actionable fix hints. |
| **Import Studio Nudges** | `backlot.import_studio_nudges` | Pulls `.backlot_studio_nudges.json` alignment tweaks directly back onto Blender `IKPIN_*` Empties. |

---

## 4. Underlying Metadata Conventions (Generated Automatically)

### A. Armature Custom Properties
* `backlot_role` *(string, required)*: Role slot name (e.g., `initiator`, `target`, `receiver`).
* `backlot_anim_dict` *(string)*: Optional target RAGE anim dictionary name.
* `backlot_bone_mask` *(string, default `full_body_locomotion`)*: Bone mask key.
* `backlot_allow_pelvis_comp` *(bool, default `true`)*: Allow automatic height-delta pelvis drop.
* `backlot_max_knee_flex_deg` *(float, default `48.0`)*: Maximum knee bend allowed during IK compensation.

### B. Timeline Markers
* **Node boundary + posture tags:** `node:<id>:<posture_in>-><posture_out>[:loop]` (`standing`, `kneeling`, `seated`, `prone`, `wall`, `elevated`).
* **Action windows:** `win:<hit|parry|branch_input>:<role>:<start|end>[:input_action]`.
* **Event keyframes:** `kf:<audio_cue|variation_swap|prop_attach|euphoria_pulse>:<role>:<k=v,...>` and `kf:garment_state:<role>:<slot>:<worn|open|displaced|removed>`.
* **Contact anchors:** `anchor:<bone_to_bone|corridor_align>:<source_role>:<source_bone>-><target_role>:<target_bone>[:ox,oy,oz]` (or presets `chest_to_chest`, `pelvis_to_pelvis`, `pelvis_to_thigh`).

### C. Contact-Pin (`IKPIN_*`) & Typed Socket (`SOCKET_*`) Empties
* `IKPIN_<source_role>_<limb>_to_<target_role>_<target_bone>` with animated `backlot_weight` (`0.0..1.0`).
* `SOCKET_<name>` with `backlot_socket_kind` (`point`, `corridor`, `chain`, `surface_patch`). Corridor sockets support `[[depth_waypoints]]`, `[biomechanics]` (`firmness`, `friction`, `responsiveness`), anisotropic funnel fields (`entry_radius_x_m`, `entry_radius_z_m`, `funnel_depth_m`, `funnel_flare_ratio`, `keep_out_normal_local`, `keep_out_clearance_m`, `entry_yield_threshold`), `anchor_landmark`, `contact_archetype`, and `soft_tissue_profile`.
* During export, `extract_from_blender_scene` evaluates each node's frame range in a **unified single-pass loop** (calling `scene.frame_set` + `depsgraph.update` once per frame across root motion, `.bclip` tracks, auto contact anchors, IK pins, and socket transforms) and writes `SKEL_ROOT` displacement/speed/yaw telemetry into `rig_export_report.json`.

### D. Headless CLI / CI Mode (No Blender Required)
```bash
python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-blender-demo --lint
cargo run -p backlot-cli -- studio --pack /tmp/backlot-blender-demo/manifest.toml
```

---

## 5. Binary `.bclip` Keyframe Format (`BCLP` v1 — V2.1 Extensions)

In addition to RAGE `.ycd` dictionary references, `backlot_export.py` exports self-contained binary `.bclip` keyframe files into `clips/<node_id>_<role>.bclip`. All multi-byte integers are **little-endian**.

### Layout Overview

1. **Header (32 bytes):**
   * `[0..4]` `magic`: `b"BCLP"`
   * `[4..6]` `version`: `u16 = 1`
   * `[6..8]` `flags`: `u16`:
     - `bit 0` (`1 << 0`): `LOOPING`
     - `bit 1` (`1 << 1`): `HAS_ROOT_MOTION`
     - `bit 2` (`1 << 2`): `ADDITIVE`
     - `bit 3` (`1 << 3`): `TPOSE_REFERENCE` — rotations are normalized to Backlot's Canonical T-Pose Reference (`L arm = +X`, `R arm = -X`, `legs = -Z`), matching the calibrated exporter and live RAGE 8/9 bijective retargeting.
   * `[8..10]` `fps`: `u16` (`1..=240`, typically `30`)
   * `[10..12]` `bone_count`: `u16` (`0..=256`)
   * `[12..16]` `frame_count`: `u32` (`1..=18000`)
   * `[16..18]` `marker_count`: `u16` (`0..=512`)
   * `[18..20]` `reserved` (`source_pelvis_height_mm`): `u16` — authored pelvis rest height in millimeters (`300..=2000`; `0` = legacy unspecified `1.0x` fallback, preserving 100% wire compatibility). At runtime, `scale_pelvis_translation_for_metrics` proportionally scales `SKEL_Pelvis` local translation by `(target_pelvis_height_mm / source_pelvis_height_mm).clamp(0.65, 1.45)` so clips authored on one rig height translate cleanly across tall and short peds.
   * `[20..24]` `duration_ms`: `u32`
   * `[24..32]` `clip_id_hash`: `u64` (FNV-1a-64 hash of clip name)
2. **Bone Track Descriptors (`bone_count * 4` bytes):**
   * `bone_id: u16` (canonical `rage9_biped_v1` IDs for all 62 extended bones; deterministic folded FNV-1a `u16` IDs for extra keyed bones)
   * `track_flags: u16` (`bit 0` = `has_translation`, `bit 1` = `has_rotation`). `SKEL_ROOT`, `SKEL_Pelvis`, facial (`FB_*`/`FACIAL_*`/`FACE_*`), and custom `AUX_*` bones may emit translations; core humanoid spine/limb/finger chains emit rotations only (`track_flags = 2`).
3. **Bone Track Samples (in descriptor order):**
   * If `has_translation`: `frame_count` x `[i16; 3]` (`tx, ty, tz` quantized in `0.5 mm` units: `round(meters * 2000.0).clamp(-32767, 32767)`).
   * If `has_rotation`: `frame_count` x `[i16; 4]` (`qx, qy, qz, qw` normalized quaternion quantized via `round(component * 32767.0).clamp(-32767, 32767)`).
4. **Root Motion Table (present only when `flags & 2 != 0`):**
   * `frame_count` x `[i16; 4]` (`dx_half_mm, dy_half_mm, dz_half_mm, dyaw_centideg`).
5. **Marker Table (`marker_count` entries):**
   * `time_ms: u32`, `kind: u16` (`0`=event, `1`=audio_cue, `2`=hit, `3`=parry, `4`=prop_attach), `name_len: u16` (`<= 128`), followed by `name_len` UTF-8 bytes.
6. **Trailer (8 bytes):**
   * `checksum_fnv1a64: u64` computed over bytes `0..(len - 8)`.

### Binary `.bsdf` Local SDF Format (v1, `4,136` Bytes)

Custom body-mesh and prop-collision proxies bake signed distances in parent-bone local space to `sdfs/<proxy>.bsdf`:
- **Header (`32` bytes):** magic `"BSDF"`, `version = 1`, `flags`, `dims = [16, 16, 16]`, `parent_bone_id`, `voxel_size_mm`, `origin_local: [f32; 3]`.
- **Payload (`4,096` bytes):** `16 x 16 x 16` quantized `i8` signed-distance voxels.
- **Trailer (`8` bytes):** FNV-1a-64 checksum over bytes `0..4128`. See [`body-wardrobe-override-guide.md`](/animators/body-wardrobe-override-guide/) and [`custom-body-framework-guide.md`](/animators/custom-body-framework-guide/).