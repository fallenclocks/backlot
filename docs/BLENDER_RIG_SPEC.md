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

### Canonical `rage9_biped_v1` Bone IDs (`u16`) & Extra-Bone Passthrough

Binary `.bclip` tracks identify each of the **22 canonical** `rage9_biped_v1` bones by its exact `u16` ID below:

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

* **Extra Keyed Non-Canonical Bones (up to `MAX_BCLIP_BONES = 256`):** Any additional pose bone with explicit transform keyframes (fingers, toes such as `SKEL_L_Toe0`/`SKEL_R_Toe0`, face, prop/attachment bones, or anatomical bones) is automatically exported using a deterministic, non-colliding `u16` ID (XOR-folded 64-bit FNV-1a hash avoiding `0` and canonical IDs). Unkeyed extra bones and secondary physics bones (`PH_*`, `MH_*`, `CLOTH_*`, `HAIR_*`) are skipped by default unless explicitly opted in via `backlot_export_physics_bones = true` on the armature or `backlot_export = true` on the bone.
* **Rotation-Only Chain Tracks:** Only root/pelvis bones (`SKEL_ROOT`, `SKEL_Pelvis`) emit `has_translation` (`track_flags = 3`). All rotational chain bones (`SKEL_Spine0..3`, `SKEL_Neck_1`, `SKEL_Head`, clavicles, arms, hands, thighs, calves, feet, and all extra non-canonical child bones) emit **rotations only** (`track_flags = 2`, `translations = None`) so height-delta retargeting never bakes the Blender rig's rest bone lengths into shorter or taller RAGE peds.

## 3. Authoring Backlot Metadata Inside Blender

Instead of hand-editing `manifest.toml` or memorizing marker strings, use the **1-Click Authoring Tools** in the 3D Viewport sidebar (`N-Panel → Backlot`). Each button opens a compact dialog and writes the exact canonical custom properties, timeline markers, and `IKPIN_*` Empties listed below:

| 1-Click Button | Operator ID | What It Authors |
| :--- | :--- | :--- |
| **Setup Actor Role** | `backlot.setup_role` | Tags the active `ARMATURE` with `backlot_role`, `backlot_anim_dict`, `backlot_bone_mask`, `backlot_allow_pelvis_comp`, and `backlot_max_knee_flex_deg` (and warns if required `rage9_biped_v1` bones are missing). |
| **Import Anim (FBX/BVH)** | `backlot.import_animation` | Imports any Mixamo, Cascadeur, Rokoko, or standard `.fbx`/`.bvh`, auto-remaps 3-spine or 4-spine rigs to `rage9_biped_v1`, and retargets cleanly into Blender 4.x and Blender 5.x (`action_slot`). |
| **Quick-Pack FBX/BVH (1-Click)** | `backlot.quick_pack_from_fbx` | Takes ANY raw `.fbx`/`.bvh` or the active armature, normalizes Y-up/cm scale & rotation, remaps 3-spine/4-spine rigs, auto-detects loop continuity and foot-lock contacts (`foot_plant_l`/`foot_plant_r` markers), and writes a complete lint-clean drop-in pack folder (`manifest.toml` + `clips/<name>.bclip`). |
| **Export `body_profile.toml`** | `backlot.export_body_profile` | Measures the selected clean base character mesh along canonical `SKEL_*` bones (95th-percentile anterior/posterior/lateral/limb thicknesses in mm), auto-classifies `@role:aux.*` bones, and writes a lint-clean `body_profile.toml`. |
| **Add Contact Pin** | `backlot.add_contact_pin` | Dropdowns for `source_role`, `limb`, `target_role`, all 22 canonical `rage9_biped_v1` `target_bone`s, `ramp_frames` (default `6`), `hold_frames` (default `18`), and `surface_offset_y` (default `-0.17` m along `-Y` forward). Creates and parents the `IKPIN_*` Empty at the target bone + canonical front offset and keys a `0.0 → 1.0 → 1.0 → 0.0` `backlot_weight` F-Curve around `scene.frame_current` (Blender 4.x & 5.x compatible). |
| **Add Mesh Socket** | `backlot.add_socket` | Dialog for `socket_name`, `target_role`, typed `kind` (`point`, `corridor`, `chain`, `surface_patch`), free-text `parent_bone` (defaults to active pose bone or `SKEL_Head`), `offset_y` (default `-0.10` m along `-Y` forward), and optional `proxy_part`. Creates a `SOCKET_<name>` Empty exported as `[sockets.<name>]`. |
| **Bake Local SDF** | `backlot.bake_local_sdf` | Samples signed distances from the active character/prop mesh around a `SOCKET_*` Empty into a quantized `.bsdf` v1 grid (`dims` `4..32`, `voxel_size_mm` `0.25..50.0`, default `16×16×16` = `4,136` bytes with FNV-1a-64 checksum) and populates `sdf_path` on the socket. |
| **Set Contact Anchor** | `backlot.set_contact_anchor` | Dialog for `kind` (`bone_to_bone`, `corridor_align`, `chest_to_chest`, `pelvis_to_pelvis`, `pelvis_to_thigh`), `source_role`, `target_role`, and free-text `source_bone` / `target_bone` (accepting any bone name OR local/namespaced socket name like `my_framework:mouth_center`). Drops the canonical `anchor:...` marker at `scene.frame_current`. |
| **Mark Node** | `backlot.mark_node` | Inserts `node:<id>:<posture_in>-><posture_out>[:loop]` at `scene.frame_current`. |
| **Add Action Window** | `backlot.add_window` | Inserts matching `win:<kind>:<role>:start[:input_action]` and `win:<kind>:<role>:end` markers spanning `duration_frames`. |
| **Add Event Keyframe** | `backlot.add_keyframe` | Inserts `kf:<kind>:<role>:<params>` or `kf:garment_state:<role>:<slot>:<state>` at `scene.frame_current`. |
| **Preflight Check (1-Click)** | `backlot.preflight_check` | Validates unit scale, FPS, armature scale/rotation, spine/root completeness, socket parent-bone/corridor bounds, `.bsdf` checksums & bounds, and foot-floor height (`Z ≈ 0`) BEFORE export with actionable one-line fix hints. |

### Underlying Conventions (Generated Automatically by the 1-Click Tools)

#### A. Armature Custom Properties (Roles)
Written on each participating `ARMATURE` object by **Setup Actor Role** (or manually):
* `backlot_role` *(string, required)*: Role slot name (e.g., `initiator`, `target`).
* `backlot_anim_dict` *(string)*: Target RAGE anim dictionary name (e.g., `acme@cqc@wall`).
* `backlot_bone_mask` *(string, default `full_body_locomotion`)*: Bone mask key.
* `backlot_allow_pelvis_comp` *(bool, default `true`)*: Allow automatic height-delta pelvis drop.
* `backlot_max_knee_flex_deg` *(float, default `48.0`)*: Maximum knee bend allowed during IK compensation.

#### B. Timeline Markers (Nodes, Postures, Windows, Keyframes & Contact Anchors)
Placed at Blender timeline frames by **Mark Node**, **Add Action Window**, **Add Event Keyframe**, or manually (`M` in Timeline / Dope Sheet):

* **Node boundary + posture tags:**
  `node:<id>:<posture_in>-><posture_out>[:loop]`
  *Example:* `node:pin_enter:standing->wall` at frame 1, `node:pin_hold:wall->wall:loop` at frame 31.
  *Supported postures:* `standing`, `kneeling`, `seated`, `prone`, `wall`, `elevated`.
* **Action windows (Hit / Parry / Branch Input):**
  `win:<hit|parry|branch_input>:<role>:<start|end>[:input_action]`
  *Example:* `win:parry:target:start:melee_counter` and `win:parry:target:end`.
* **Event keyframes (Audio / Outfit Swap / Prop / Euphoria / Garment State):**
  * Generic: `kf:<audio_cue|variation_swap|prop_attach|euphoria_pulse>:<role>:<k=v,...>`
    *Example:* `kf:audio_cue:target:cue=impact_wall_heavy,volume=0.9`
  * Semantic garment transitions: `kf:garment_state:<role>:<slot>:<worn|open|displaced|removed>`
    *Example:* `kf:garment_state:target:outerwear:open` (exports `kind = "garment_state"`, `garment_slot = "outerwear"`, `garment_state = "open"`).
* **Contact anchors (Optional body-to-body, bone/socket, or sliding corridor alignment):**
  * **Preset anchors:** `anchor:<chest_to_chest|pelvis_to_pelvis|pelvis_to_thigh>:<source_role>-><target_role>[:ox,oy,oz]`
    *Example:* `anchor:chest_to_chest:initiator->target`
  * **Generic `bone_to_bone` & `corridor_align` anchors:** `anchor:<bone_to_bone|corridor_align>:<source_role>:<source_bone>-><target_role>:<target_bone>[:ox,oy,oz]`
    Placed by **Set Contact Anchor** (`backlot.set_contact_anchor`) or manually. `<source_bone>` and `<target_bone>` accept any canonical/custom bone name (e.g. `SKEL_Head`, `SKEL_Pelvis`) **or** local/namespaced named mesh socket (e.g. `mouth_center`, `my_framework:mouth_center`).
    *Examples:* `anchor:bone_to_bone:initiator:SKEL_Head->target:SKEL_Pelvis`, `anchor:corridor_align:initiator:pelvic_probe->target:oral_cavity`.
  * Exports `[scenes.nodes.contact_anchor]` in `manifest.toml` (including `source_bone`, `target_bone`, and optional `max_cone_deg`/`min_depth_m`/`max_depth_m`). A scene or source-armature custom property `backlot_contact_anchor` acts as a fallback for nodes without an explicit `anchor:` marker.

#### C. Contact-Pin Empties (Two-Bone IK Pins)
Created by **Add Contact Pin** (or manually as an `EMPTY` object parented to the target bone/armature) named:
`IKPIN_<source_role>_<limb>_to_<target_role>_<target_bone>`
*Example:* `IKPIN_initiator_right_hand_to_target_SKEL_Spine3`

Animate the Empty's custom property `backlot_weight` (`0.0` to `1.0`) over the node's frame range; the exporter samples its F-Curve keyframes (supporting both Blender 4.x `Action.fcurves` and Blender 5.x slotted/layered Action channelbags) directly into `weight_curve = [[t_sec, weight], ...]`. `offset_local` is computed in the target armature's canonical (character-root-aligned) frame relative to `target_bone`'s world position at peak contact weight, so pins work identically whether parented to a bone, parented to the armature, or unparented in world space. On multi-node timelines, pins are emitted only on nodes where their sampled weight curve reaches `> 1e-4` (falling back to all nodes when given a constant non-zero weight).

#### D. Typed Named Mesh Sockets (`SOCKET_*` Empties → `[sockets.<name>]`)
Created by **Add Mesh Socket** (`backlot.add_socket`) or manually as an `EMPTY` object named `SOCKET_<socket_name>` (e.g. `SOCKET_oral_cavity`). Supports four typed socket kinds via `backlot_socket_kind`:
* **`point`** *(default)* — single anatomical/prop contact frame (`offset_local`, `rotation_deg`, optional `proxy_part`).
* **`corridor`** — 5-DoF constrained sliding contact (`entry_radius_m`, `min_depth_m`, `max_depth_m`, `curve_bend_deg`, `hold_aim_angle_deg`, optional `[[sockets.<name>.depth_waypoints]]` Cubic Hermite spline waypoints, `stroke_drag`, `stroke_follow_through`, and **3-knob biomechanics** `[sockets.<name>.biomechanics]` with `firmness`, `friction`, and `responsiveness` in `0.0..=1.0`, auto-deriving compliance, spring frequency/damping, and angular hysteresis cones).
* **`chain`** — multi-bone conforming probe (`chain_bones`, `segment_radii_m`, `max_bend_per_joint_deg`).
* **`surface_patch`** — compliant soft-tissue ellipsoid patch (`patch_radii_m`, `compliance`, `max_squish_mm`, optional `sdf_path` baked via **Bake Local SDF**).

```toml
[sockets.oral_cavity]
parent_bone = "SKEL_Head"
offset_local = [0.0000, -0.1000, -0.0400]
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.028
min_depth_m = 0.0
max_depth_m = 0.14
hold_aim_angle_deg = 32.0
sdf_path = "sdfs/oral_cavity.bsdf"

[sockets.oral_cavity.biomechanics]
firmness = 0.45
friction = 0.35
responsiveness = 0.65

[[sockets.oral_cavity.depth_waypoints]]
depth_m = 0.0
offset_local = [0.0, 0.0, 0.0]
radius_m = 0.028

[[sockets.oral_cavity.depth_waypoints]]
depth_m = 0.12
offset_local = [0.0, 0.0, 0.02]
radius_m = 0.024
```

Named sockets can be referenced directly as `source_bone` or `target_bone` in `bone_to_bone` and `corridor_align` contact anchors (either bare within the same pack, e.g. `oral_cavity`, or cross-pack namespaced, e.g. `my_framework:oral_cavity`). During export, `extract_from_blender_scene` evaluates each node's frame range in a **unified single-pass loop** (calling `scene.frame_set` + `depsgraph.update` once per frame across root motion, `.bclip` tracks, auto contact anchors, IK pins, and socket transforms).

#### E. Scene Custom Properties & Root Motion Telemetry
Optional scene-level custom properties override exported pack/approach defaults:
* `backlot_pack_id`, `backlot_pack_name`, `backlot_pack_version`
* `backlot_move_speed` (`walk` | `jog` | `sprint`), `backlot_max_slope_deg` (float), `backlot_capture_radius_m` (optional float override)
* `backlot_allowed_anchors`, `backlot_visibility_tags` (comma-separated strings)
* `backlot_contact_anchor` *(optional string fallback applied to nodes without an explicit `anchor:` marker; supports presets and `bone_to_bone`)*
* `backlot_auto_contact_anchor` *(optional bool, default `false`)*: when enabled on nodes without an explicit contact anchor, scans non-limb anchor bones (`SKEL_Head`, `SKEL_Spine3`, `SKEL_Spine1`, `SKEL_Pelvis`) between roles and automatically suggests a `bone_to_bone` contact anchor when two bones stay within `0.22 m` (`backlot_auto_contact_anchor_threshold_m`) across the node.

During export, `backlot_export.py` also samples each role's `SKEL_ROOT` bone across every node's frame range (restoring the playhead afterward) and records `displacement_m`, `horizontal_distance_m`, `avg_speed_mps`, `peak_speed_mps`, and `yaw_delta_deg` into `rig_export_report.json`.

## 4. Installing & Running the Exporter

1. **Inside Blender 4.x / 5.x (macOS or Windows):**
   * `Edit → Preferences → Add-ons → Install…` → select `tools/blender/backlot_export.py` and enable **Backlot Scene Pack Exporter**.
   * *(Optional)* Set a custom `backlot-cli` path or Studio port in the Add-on Preferences; otherwise the add-on auto-discovers `backlot-cli` from `PATH`, `BACKLOT_CLI`, or the repo's `target/{release,debug}/` directory.
   * Open the 3D Viewport `N-Panel → Backlot` tab (`VIEW3D_PT_backlot_export`), organized into three compact sections:
     1. **1. Authoring Tools (1-Click):** **Setup Actor Role**, **Import Anim (FBX/BVH)**, **Quick-Pack FBX/BVH (1-Click)**, **Export `body_profile.toml`**, **Add Contact Pin**, **Add Mesh Socket**, **Bake Local SDF**, **Set Contact Anchor**, **Mark Node**, **Add Action Window**, and **Add Event Keyframe**.
     2. **2. Export & Live Studio:** Set the scene **Dir** (`scene.backlot_export_dir`), run **Preflight Check (1-Click)** to validate scale, rig completeness, sockets, `.bsdf` bounds, and foot-floor height before exporting, then click **Export & Lint Pack** (or `File → Export → Backlot Scene Pack (manifest.toml)`) to generate `manifest.toml` + `rig_export_report.json` + `.bclip` files and run `backlot-cli lint`, or click **Preview in Backlot Studio** to launch/hot-reload Backlot Live Studio (`http://127.0.0.1:7878`). If Studio is already running on the configured port, the exporter writes in place so Studio's hot-reload picks up updates without respawning or opening duplicate browser tabs; lint errors are surfaced in Studio's live lint banner rather than blocking launch.
     3. **Import Studio Nudges (`backlot.import_studio_nudges`):** Reads `<export_dir>/.backlot_studio_nudges.json` saved by Backlot Studio (`AlignmentNudgeStore::save_atomic`), displays a summary of saved pair nudges in Blender's Info bar and dialog, and optionally applies the chosen `(dx_m, dy_m, dz_m)` delta (in the target armature's canonical root frame) directly onto the active `IKPIN_*` Empty so Studio alignment fixes round-trip straight back into your `.blend` scene.
     4. **3. Scene Summary:** Live pre-export checklist showing detected Backlot armatures/roles, node markers, `IKPIN_*` / `SOCKET_*` / window / keyframe counts, FPS, and unit scale validation status.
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
   * `bone_id: u16` (canonical `rage9_biped_v1` IDs for the 22 core bones; deterministic folded FNV-1a `u16` IDs avoiding `0` and canonical IDs for extra keyed bones)
   * `track_flags: u16` (`bit 0` = has_translation, `bit 1` = has_rotation; only `SKEL_ROOT` / `SKEL_Pelvis` emit `has_translation`, while rotational chain and extra child bones emit `has_rotation` only)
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

### Binary `.bsdf` Local SDF Format (v1, `4,136` Bytes)

Custom body-mesh and prop-collision proxies bake signed distances in parent-bone local space to `sdfs/<proxy>.bsdf`:
- **Header (`32` bytes):** magic `"BSDF"`, `version = 1`, `flags`, `dims = [16, 16, 16]`, `parent_bone_id`, `voxel_size_mm`, `origin_local: [f32; 3]`.
- **Payload (`4,096` bytes):** `16 × 16 × 16` quantized `i8` signed-distance voxels.
- **Trailer (`8` bytes):** FNV-1a-64 checksum over all preceding bytes (`0..4128`). See [`body-wardrobe-override-guide.md`](body-wardrobe-override-guide.md).
