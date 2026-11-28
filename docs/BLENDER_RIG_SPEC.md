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
* **Left Leg:** `SKEL_L_Thigh` → `SKEL_L_Calf` → `SKEL_L_Foot` → `SKEL_L_Toe0`
* **Right Leg:** `SKEL_R_Thigh` → `SKEL_R_Calf` → `SKEL_R_Foot` → `SKEL_R_Toe0`
* **Cloth & Hair Preservation:** Secondary physics bones (`PH_*`, `MH_*`, cloth/hair chains) should remain unkeyed on standard animation layers; Backlot sets `preserve_cloth_hair = true` by default on bone masks so RAGE 9's live cloth/hair simulation stays active.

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
