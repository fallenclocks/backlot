# Backlot Blender-to-RAGE 9 Rig & Export Spec (`rage9_biped_v1`)

This specification defines how animators author multi-actor scenes in **Blender 4.x / 5.x** (tested on **Blender 5.3.0**, macOS & Windows) and export validated `manifest.toml` packs for **Backlot** targeting **Grand Theft Auto VI (RAGE 9 on Windows PC)**.

## 1. Scene & Coordinate Space Settings

Every exported pack records its Blender coordinate contract in `[blender]` inside `manifest.toml` so `backlot-cli lint` can catch mismatched scales or frame rates before an animation ever touches the game:

| Setting | Required Value | Notes |
| :--- | :--- | :--- |
| Coordinate Space | `z_up_rh` | Native Blender right-handed Z-up (matches RAGE world Z-up). |
| Forward Axis | `-Y` | Character faces `-Y` in rest pose (standard Blender front view). |
| Unit Scale | `1.0` (Meters) | `1 Blender unit = 1.0 m`. Non-`1.0` scales fail export validation. |
| Frame Rate | `30` (or `24` / `60`) | `30 fps` recommended for RAGE clips; `backlot-stage` interpolates smoothly at any game tick rate. |
| Rig Profile | `rage9_biped_v1` | Canonical biped bone naming below. |
| Root Motion Bone | `SKEL_ROOT` | Ground-projected root bone driving horizontal locomotion and anchor alignment. |

## 2. Canonical Biped Hierarchy (`rage9_biped_v1`)

Backlot's Two-Bone IK solver, pelvis compensation, and bone masks reference these canonical bone names:

* **Root & Spine:** `SKEL_ROOT` → `SKEL_Pelvis` → `SKEL_Spine0` → `SKEL_Spine1` → `SKEL_Spine2` → `SKEL_Spine3` → `SKEL_Neck_1` → `SKEL_Head`
* **Left Arm:** `SKEL_L_Clavicle` → `SKEL_L_UpperArm` → `SKEL_L_Forearm` → `SKEL_L_Hand`
* **Right Arm:** `SKEL_R_Clavicle` → `SKEL_R_UpperArm` → `SKEL_R_Forearm` → `SKEL_R_Hand`
* **Left Leg:** `SKEL_L_Thigh` → `SKEL_L_Calf` → `SKEL_L_Foot` *(optional child: `SKEL_L_Toe0`)*
* **Right Leg:** `SKEL_R_Thigh` → `SKEL_R_Calf` → `SKEL_R_Foot` *(optional child: `SKEL_R_Toe0`)*
* **Cloth & Hair Preservation:** Secondary physics bones (`PH_*`, `MH_*`, cloth/hair chains) should remain unkeyed on standard animation layers; Backlot sets `preserve_cloth_hair = true` by default on bone masks so RAGE 9's live cloth/hair simulation stays active.

### Canonical `rage9_biped_v1` Bone IDs (`u16`)

Binary `.bclip` tracks identify each of the **22 canonical** `rage9_biped_v1` bones by its `u16` ID (`SKEL_L_Toe0`/`SKEL_R_Toe0` are optional Blender child bones not exported as `.bclip` tracks):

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

## 3. Authoring Backlot Metadata Inside Blender

Instead of hand-editing `manifest.toml`, tag your Blender scene using these conventions and let `tools/blender/backlot_export.py` generate and lint the pack automatically.

### A. Armature Custom Properties (Roles)
Add these custom properties on each participating `ARMATURE` object:
* `backlot_role` *(string, required)*: Role slot name (e.g., `initiator`, `target`).
* `backlot_anim_dict` *(string)*: Target RAGE anim dictionary name (e.g., `acme@cqc@wall`).
* `backlot_bone_mask` *(string, default `full_body_locomotion`)*: Bone mask key.
* `backlot_allow_pelvis_comp` *(bool, default `true`)*: Allow automatic height-delta pelvis drop.
* `backlot_max_knee_flex_deg` *(float, default `48.0`)*: Maximum knee bend allowed during IK compensation.

### B. Timeline Markers (Nodes, Postures, Windows & Keyframes)
Place Blender timeline markers (`M` in Timeline / Dope Sheet) to slice a multi-stage animation into scene graph nodes:

* **Node boundary + posture tags:**
  `node:<id>:<posture_in>-><posture_out>[:loop]`
  *Example:* `node:pin_enter:standing->wall` at frame 1, `node:pin_hold:wall->wall:loop` at frame 31.
  *Supported postures:* `standing`, `kneeling`, `seated`, `prone`, `wall`, `elevated`.
* **Action windows (Hit / Parry / Branch Input):**
  `win:<hit|parry|branch_input>:<role>:<start|end>[:input_action]`
  *Example:* `win:parry:target:start:melee_counter` and `win:parry:target:end`.
* **Event keyframes (Audio / Outfit Swap / Prop / Euphoria):**
  `kf:<audio_cue|variation_swap|prop_attach|euphoria_pulse>:<role>:<k=v,...>`
  *Example:* `kf:audio_cue:target:cue=impact_wall_heavy,volume=0.9`

### C. Contact-Pin Empties (Two-Bone IK Pins)
Create an `EMPTY` object parented to the target bone (or positioned at the contact offset) named:
`IKPIN_<source_role>_<limb>_to_<target_role>_<target_bone>`
*Example:* `IKPIN_initiator_right_hand_to_target_SKEL_Spine3`

Animate the Empty's custom property `backlot_weight` (`0.0` to `1.0`) over the node's frame range; the exporter samples its F-Curve keyframes (supporting both Blender 4.x `Action.fcurves` and Blender 5.x slotted/layered Action channelbags) directly into `weight_curve = [[t_sec, weight], ...]` and exports its local position as `offset_local`.

### D. Scene Custom Properties & Root Motion Telemetry
Optional scene-level custom properties override exported pack/approach defaults:
* `backlot_pack_id`, `backlot_pack_name`, `backlot_pack_version`
* `backlot_move_speed` (`walk` | `jog` | `sprint`), `backlot_max_slope_deg` (float), `backlot_capture_radius_m` (optional float override)
* `backlot_allowed_anchors`, `backlot_visibility_tags` (comma-separated strings)

During export, `backlot_export.py` also samples each role's `SKEL_ROOT` bone across every node's frame range (restoring the playhead afterward) and records `displacement_m`, `horizontal_distance_m`, `avg_speed_mps`, `peak_speed_mps`, and `yaw_delta_deg` into `rig_export_report.json`.

## 4. Installing & Running the Exporter

1. **Inside Blender 4.x / 5.x (macOS or Windows):**
   * `Edit → Preferences → Add-ons → Install…` → select `tools/blender/backlot_export.py` and enable **Backlot Scene Pack Exporter**.
   * *(Optional)* Set a custom `backlot-cli` path or Studio port in the Add-on Preferences; otherwise the add-on auto-discovers `backlot-cli` from `PATH`, `BACKLOT_CLI`, or the repo's `target/{release,debug}/` directory.
   * Open the 3D Viewport `N-Panel → Backlot` tab (or `File → Export → Backlot Scene Pack (manifest.toml)`).
   * Click **Export & Lint Pack** to generate `manifest.toml` + `rig_export_report.json` and run `backlot-cli lint`, or click **Preview in Backlot Studio** to export, lint, and open the pack directly in Backlot Live Studio (`http://127.0.0.1:7878`).
2. **Headless CLI / CI Mode (no Blender required):**
   ```bash
   python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-blender-demo --lint
   cargo run -p backlot-cli -- studio --pack /tmp/backlot-blender-demo/manifest.toml
   ```

## 5. Binary `.bclip` Keyframe Format (`BCLP` v1)

In addition to RAGE `.ycd` dictionary references (`anim_dict` + `anim_clip`), `backlot_export.py` exports self-contained binary `.bclip` keyframe files into `clips/<node_id>_<role>.bclip`. This enables dual-path playback across Backlot Live Studio, headless simulation, and RAGE 9 runtime loaders.

All multi-byte integers in `.bclip` are **little-endian**.

### Layout Overview

1. **Header (32 bytes):**
   * `[0..4]` `magic`: `b"BCLP"`
   * `[4..6]` `version`: `u16 = 1`
   * `[6..8]` `flags`: `u16` (`bit 0` = looping, `bit 1` = has_root_motion, `bit 2` = additive)
   * `[8..10]` `fps`: `u16` (`1..=240`, typically `30`)
   * `[10..12]` `bone_count`: `u16` (`0..=256`)
   * `[12..16]` `frame_count`: `u32` (`1..=18000`)
   * `[16..18]` `marker_count`: `u16` (`0..=512`)
   * `[18..20]` `reserved`: `u16 = 0`
   * `[20..24]` `duration_ms`: `u32`
   * `[24..32]` `clip_id_hash`: `u64` (FNV-1a 64-bit hash of clip name; offset `0xcbf29ce484222325`, prime `0x00000100000001b3`)
2. **Bone Track Descriptors (`bone_count * 4` bytes):**
   * `bone_id: u16` (from `rage9_biped_v1` above)
   * `track_flags: u16` (`bit 0` = has_translation, `bit 1` = has_rotation)
3. **Bone Track Samples (in descriptor order):**
   * If `has_translation`: `frame_count` × `[i16; 3]` (`tx, ty, tz` quantized in `0.5 mm` units: `round(meters * 2000.0).clamp(-32767, 32767)`).
   * If `has_rotation`: `frame_count` × `[i16; 4]` (`qx, qy, qz, qw` normalized quaternion quantized via `round(component * 32767.0).clamp(-32767, 32767)`).
4. **Root Motion Table (present only when `flags & 2 != 0`):**
   * `frame_count` × `[i16; 4]` (`dx_half_mm, dy_half_mm, dz_half_mm, dyaw_centideg` where `100 = 1.0 deg`).
5. **Marker Table (`marker_count` entries):**
   * `time_ms: u32`, `kind: u16` (`0`=event, `1`=audio_cue, `2`=hit, `3`=parry, `4`=prop_attach), `name_len: u16` (`<= 128`), followed by `name_len` UTF-8 bytes.
6. **Trailer (8 bytes):**
   * `checksum_fnv1a64: u64` computed over all preceding bytes `0..(len - 8)` using FNV-1a 64-bit.

### Pairing with `manifest.toml`

Exported packs declare `[assets]` and per-clip `bclip_path` entries alongside `anim_dict` and `anim_clip`:

```toml
[assets]
clips_dir = "clips"

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "studio@blender@demo"
  anim_clip = "pin_enter_initiator"
  bclip_path = "clips/pin_enter_initiator.bclip"
```
