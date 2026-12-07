---
title: "Backlot Animator & Pack Creator Guide"
description: "Author, export, override, and verify drop-in Backlot animation packs from Blender 4.x/5.x through Live Studio and backlot-cli."
---

This guide walks animators and pack creators through authoring, exporting, overriding, and testing drop-in animation packs for **Backlot** (`schema_version = 1`), from Blender 4.x/5.x authoring through local verification in **Backlot Live Studio** and `backlot-cli`.

Related pages: [Troubleshooting](/start/troubleshooting/) for symptoms and fixes, the [Glossary](/reference/glossary/) for terms, and the [Live QA Guide](/start/live-qa-guide/) for running a pack in the game.

---

## What Works in the Game Today

The rest of this guide describes the manifest format in full. Not all of it reaches the running game yet. Everything here can be linted, audited and simulated offline; this section says what to expect when the pack runs in RDR2 Story Mode. It is the short version of the [2026-12-06 animation and contact audit](https://github.com/fallenclocks/backlot/blob/main/docs-internal/audits/2026-12-06-animation-and-contact-audit.md), whose finding numbers (`D1`, `F3`, ...) are cited below. Nothing is labelled live-verified ([`ROADMAP.md` — Status Labels](/contributing/roadmap/#status-labels)): "seen once" means one manual session on 2026-12-06.

| What you author | In the game today |
| :--- | :--- |
| Solo standing clip, looping | Works; seen once (floss showcase) |
| Two actors standing, a held prop brought to the mouth | Works; seen once (tonic-care showcase): approach, alignment, prop attach, hand IK |
| Other corridor contact (oral, vaginal, anal) | Solver and offline tests exist; never run in the game. Sizes are authored, not measured (`F8`) |
| Kneeling | Knee planting passes `physics-test`; never run in the game |
| Seated, lying, on furniture | Not supported (`F3`) |
| Three or more roles | Not supported in practice (`F2`) |
| Carrying or attaching one actor to another | Not supported (`F4`) |
| Soft-tissue deformation on the game's own bodies | Computed, never shown (`F1`) |

### Known Limits That Lint Does Not Catch

The manifest accepts all of the following, and `backlot-cli lint` passes them, but they do not behave as an author would expect:

- **A missing `clips_dir` plays nothing.** The game session loads `.bclip` files only when `[assets] clips_dir` is set. Without it every `bclip_path` is skipped with no message (`D4`). The offline audit assumes `"clips"`, so a pack can pass offline and play nothing in the game.
- **A bone mask can drop finger and face tracks.** See the warning under [`[bone_masks.<name>]`](#bone_masksname--pack-namespaced-references) (`D1`).
- **Postures other than standing and kneeling have no support behind them.** `seated`, `prone` and `elevated` only switch foot locking off. Nothing holds the back, buttocks or hands on a surface, the collision rig is built standing, furniture height is not applied, and the game entity can only turn about the vertical axis (`F3`).
- **Staging uses the first two roles.** Approach and alignment read roles one and two. Contact state is stored per socket name, so two roles that both own a socket called `mouth_entry`, or two probes in one corridor, overwrite each other (`F2`).
- **Live IK moves hands and feet only.** A pin or contact that needs IK to move the head, pelvis or spine has no effect in the game (`F5`).
- **Consecutive non-looping nodes may show a dip.** A non-looping node fades its weight out at its end and the next fades in from zero. The transition is smoothed by decaying the pose offset, not by blending the two clips, so the game's own pose can show through briefly (`D3`). This was found by reading the code and has not been reproduced in the game. Looping nodes are not affected.
- **Root motion speed depends on frame rate.** The per-frame root delta is applied once per game tick (`D2`). No exporter writes root motion yet; do not rely on it.
- **A prop belongs to one actor and one hand.** Two-handed holds and hand-overs cannot be authored (`F12`).

---

## 1. Pack Folder Structure & Metadata

Backlot discovers packs from `<GTA6_ROOT>/Backlot/packs/` (or any `--packs-dir` passed to `backlot-cli`) where each pack lives in its own subdirectory containing a `manifest.toml`:

```text
Backlot/
└── packs/
    ├── acme.grappling-core/
    │   ├── manifest.toml
    │   └── clips/              # Optional relative clips_dir for custom clip assets
    └── acme.combat-overrides/
        └── manifest.toml
```

Every `manifest.toml` is validated against `schemas/manifest.schema.json` (`schema_version = 1`) and requires `[pack]` plus at least one `[[scenes]]` or `[[overrides]]` entry.

### `[pack]` Metadata & SemVer `[dependencies]` / `[conflicts]`

```toml
schema_version = 1

[pack]
id = "acme.grappling-core"          # Dot-namespaced lowercase ASCII, digits, and '-'
name = "Acme Multi-Scene Sample Pack"
version = "1.0.0"                   # Strict SemVer 2.0.0
authors = ["Your Name"]
min_framework_version = "0.1.0"
tags = ["combat", "grappling"]

[dependencies]
# Required packs and SemVer 2.0.0 version ranges
"acme.shared-masks" = "^1.0.0"

[conflicts]
# Incompatible packs and SemVer ranges
"legacy.incompatible-pack" = ">=0.1.0"
```

When loading a multi-pack directory (`load_packs_from_dir`), `backlot-stage::pack_loader` validates unique `pack.id` values, checks `[dependencies]` and `[conflicts]` SemVer ranges, detects dependency cycles, and topologically sorts packs deterministically so dependencies always load before dependents.

---

## 2. Core `manifest.toml` Building Blocks

### `[blender]` Coordinate Contract

Records the exported rig contract so `backlot-cli lint` warns on mismatched coordinate spaces (`W0202`):

```toml
[blender]
coordinate_space = "z_up_rh"   # "z_up_rh" | "y_up_rh"
forward_axis = "-Y"            # "-Y" | "+Y" | "-Z" | "+Z"
unit_scale = 1.0               # Must be > 0 (1.0 = meters)
fps = 30                       # 24 | 30 | 60
rig_profile = "rage9_biped_v1"
root_motion_bone = "SKEL_ROOT"
```

### `[assets]` Pack Asset Inventory

Declare the animation dictionaries, optional relative custom-clip directory, audio banks, and props used by the pack so the loader and linter can pre-validate asset references:

```toml
[assets]
anim_dicts = ["acme@cqc@wall_pin", "acme@cqc@punch_combo"]
clips_dir = "clips"                         # Optional path relative to this pack folder
audio_banks = ["ACME_CQC_IMPACTS"]
props = ["prop_cs_bottle_01"]
```

> **Set `clips_dir` whenever a clip uses `bclip_path`.** It is optional in the schema, but the game session loads `.bclip` files only when it is set; without it the clips are skipped with no message.

### `[bone_masks.<name>]` & Pack-Namespaced References

Reusable bone masks referenced by `[[scenes.nodes.clips]]` and `[[overrides.clip_replacements]]`:

```toml
[bone_masks.full_body_locomotion]
mode = "override"              # "override" | "additive"
bones = ["SKEL_ROOT"]
include_children = true
preserve_cloth_hair = true     # Keeps secondary PH_* / MH_* cloth & hair physics active

[bone_masks.upper_body_additive]
mode = "additive"
bones = ["SKEL_Spine1", "SKEL_Spine2", "SKEL_Spine3", "SKEL_L_UpperArm", "SKEL_R_UpperArm"]
preserve_cloth_hair = true
```

> **Finger and face tracks:** the mask filter treats only the 22 body bones of `rage9_biped_v1` as body animation. When a clip names a mask with `preserve_cloth_hair = true` (the default), every other track in the `.bclip` is dropped, and that includes fingers and facial bones as well as cloth and hair. A facial or custom bone named in `bones` is kept, but naming a finger bone (`SKEL_L_Finger00`, ...) does not keep it, in any mask. To keep finger and face animation today, either leave `bone_mask` off the clip, or use a full-body mask (`bones = ["SKEL_ROOT"]`, `include_children = true`) with `preserve_cloth_hair = false`; that setting also lets cloth and hair tracks in the clip through. This is a known defect (`D1` in the [audit](https://github.com/fallenclocks/backlot/blob/main/docs-internal/audits/2026-12-06-animation-and-contact-audit.md)), not intended behaviour.

* **Pack-Namespaced Keys (`<pack.id>:<mask_name>`):** Reference masks unambiguously across packs using `bone_mask = "acme.shared-masks:upper_body_additive"`.
* **Bare Name Collisions (`W0206`):** Bare mask names (e.g., `bone_mask = "upper_body_additive"`) resolve within the current pack or unambiguously across dependencies, but if multiple loaded packs define the same bare mask name, `backlot-cli lint` and the multi-pack loader emit warning `W0206` recommending `<pack.id>:<mask_name>` qualification.

### `[[scenes]]`, `[scenes.approach]`, Roles, Nodes & Edges

* **`[[scenes]]`**: Defines `id`, `display_name`, `entry_node`, `priority` (`0..=100`, default `50`), `tags` (searchable via `ManifestSnapshot::query_scenes` / `host.query_scenes`), `visibility_tags`, `allow_combat_or_downed` (`false` by default; when `true`, only `DEAD` aborts the scene), `wanted_escalation` (`"none"` | `"native_witness"` | `"silent"`), `allowed_anchors` (default `["open_ground"]`), and optional `camera_hint`.
  * Built-in spring-arm camera presets (`resolve_camera_preset` in `crates/backlot-stage/src/runner.rs`): `"tight_shoulder_orbit"`, `"dynamic_combat_orbit"`, `"close_orbit_soft"`, and `"low_ground_orbit"` (any other string uses the default framing offset `[0.80, -2.00, 0.40]`, FOV `48.0°`, blend `0.35s`).
* **`[scenes.trigger]`**: Optional declarative trigger metadata so scenes can be surfaced by Backlot's L2 focus prompt, radial wheel, or proximity detector without writing a custom plugin:
  * `mode`: `"manual"` | `"l2_prompt"` | `"radial"` | `"proximity"` (default `"manual"`).
  * `prompt_label`: Human-readable label shown in L2 prompts or radial entries.
  * `input_hint`: Optional control/action hint (e.g., `"INPUT_CONTEXT"`).
  * `radial_category`: Optional category grouping when `mode = "radial"`.
  * `max_distance_m`: Maximum trigger distance in meters.
  * `require_idle`: Boolean requiring participating actors to be idle/out of combat before triggering.
  * `cooldown_sec`: Minimum cooldown in seconds between triggers.

  ```toml
  [scenes.trigger]
  mode = "l2_prompt"
  prompt_label = "Wall Pin"
  input_hint = "INPUT_CONTEXT"
  radial_category = "Combat"
  max_distance_m = 2.5
  require_idle = true
  cooldown_sec = 4.0
  ```
* **`[scenes.approach]`**: Optional Stage 1 locomotion & spatial-clearance config:
  * `capture_radius_m` *(optional float `0.25..=3.0`)*: Omit to let `compute_capture_radius_m` derive the radius automatically from the initiator's `SkeletonMetrics` arm reach and the entry node's IK/window intent.
  * `move_speed`: `"walk"` | `"jog"` | `"sprint"` (default `"walk"`).
  * `timeout_sec`: float > 0 (default `6.0`).
  * `max_slope_deg`: float `0.0..=45.0` (default `15.0`).
  * `clearance_radius_m`: float `0.25..=3.0` (default `0.65`).
* **`[[scenes.roles]]`**: Declares `slot` (e.g., `"initiator"`, `"target"`), `required`, `skeleton_tags`, `archetype_tags`, `allow_pelvis_compensation` (default `true`), and `max_knee_flex_deg` (`0.0..=90.0`, default `45.0`).
* **`[[scenes.nodes]]`**: Defines `id`, `duration_sec` (> 0), `looping`, optional `posture_in` / `posture_out` (`"standing"` | `"kneeling"` | `"seated"` | `"prone"` | `"wall"` | `"elevated"`), `euphoria_stiffness` map (`{ initiator = 0.85, target = 0.40 }`), `clips`, `ik_pins`, `windows` (`"hit"` | `"parry"` | `"branch_input"`), `keyframes` (`"audio_cue"` | `"prop_attach"` | `"variation_swap"` | `"euphoria_pulse"`), optional `[scenes.nodes.contact_anchor]`, optional `contact_profile`, and optional `[[scenes.nodes.contact_rules]]`.
* **Posture support in the game:** only `"standing"` is exercised by a showcase scene. `"kneeling"` has knee planting that passes offline tests. `"seated"`, `"prone"` and `"elevated"` are accepted but only switch foot locking off; see [What Works in the Game Today](#what-works-in-the-game-today).
* **`[[scenes.edges]]`**: Connects `from` -> `to` with `trigger` (`"on_complete"` | `"on_input"` | `"on_window"` | `"on_meter"`), `crossfade_sec` (default `0.15`), and `conditions` (`"meter_gte"`, `"meter_lte"`, `"has_tag"`, `"lacks_tag"`, `"rel_gte"`, `"rel_lte"`).

### Author Once for Any Body Size: Regional Retargeting, Contact Anchors & Contact Profiles

Backlot automatically retargets scenes authored once on the canonical `rage9_biped_v1` rig (`z_up_rh`, `-Y` forward, Left = `+X`, Right = `-X`) across any height or build (**5'0" Skinny** through **6'5" Heavy**):

* **Asymmetric Regional Body Volumes (`SkeletonMetrics`):** Tracks 5 mm-quantized `chest_depth_mm`, `chest_width_mm`, `belly_depth_mm`, `waist_width_mm`, `pelvis_depth_mm`, `hip_width_mm`, `arm_radius_mm`, and `thigh_radius_mm` (folded into `SkeletonHash`).
* **Zero-Offset IK Pins & Limb Wrap Push-Out:** Leaving `offset_local = [0, 0, 0]` on a `role_bone` IK pin automatically pushes the hand/foot onto the target bone's front/back/side surface along the approach vector (with wrist-to-knuckle clearance), while a 2-iteration forearm/shin capsule solver bows wrapping limbs (hugs, chokeholds, grapples) cleanly around wider chests and bellies via `pole_world` adjustment.
* **Runtime Root/Pelvis Adaptation & Heading-Invariant Nudges:** Stage 1 approach pads capture radius and separation by combined torso depth (with a `dz` floor gate); Stage 2 emits `SetPelvisOffset` with clean teardown; saved `AlignmentNudgeStore` tweaks rotate into the target actor's heading automatically.
* **Named Mesh Sockets (`[sockets.<name>]`):**
  Framework packs and custom body mods can declare reusable mesh-surface points attached to any bone without hardcoding offsets in every scene. Later-loaded packs (e.g., a custom body-mesh override pack) can override a framework's socket using either its bare name or `<pack_id>:<name>` — **socket-only override packs are valid manifests** (`E0203`). For a concise zero-code body/wardrobe + `.bsdf` bake workflow, see [`body-wardrobe-override-guide.md`](/animators/body-wardrobe-override-guide/).

  ```toml
  # Framework pack (e.g. id = "my.framework")
  [sockets.mouth_center]
  parent_bone = "SKEL_Head"
  offset_local = [0.0, -0.095, -0.025] # canonical z_up_rh (-Y forward, +X left, +Z up)
  rotation_deg = [0.0, 0.0, 0.0]       # optional
  proxy_part = "head"                  # optional: maps to 16-part body proxy for audit/Studio

  # Downstream custom body-mesh pack overrides the socket without editing scenes:
  [sockets."my.framework:mouth_center"]
  parent_bone = "SKEL_Head"
  offset_local = [0.0, -0.105, -0.020]
  proxy_part = "head"
  ```

  * **Where sockets work:** Anywhere a bone name is accepted in `ik_pins.target_bone` and `contact_anchor.source_bone` / `target_bone`.
  * **Surface-clearance behavior:** When an IK pin targets a socket with a non-zero `offset_local`, Backlot treats it as an exact mesh-surface point and skips redundant torso/limb push-out.
  * **Arbitrary bone name lookup (`resolve_bone_id`):** Beyond the 22 canonical `rage9_biped_v1` bones, `ik_pins`, `contact_anchor`, `PropAttach`, `pole_hint_bone`, and `[bone_masks]` resolve arbitrary keyed bones (`FACIAL_*`, `SKEL_*_Finger*`, custom rig bones) using the same deterministic XOR-folded FNV-1a `u16` ID as `.bclip` tracks.

* **Declarative Contact Anchor (`[scenes.nodes.contact_anchor]`):**
  Supports built-in presets (`"chest_to_chest"`, `"pelvis_to_pelvis"`, `"pelvis_to_thigh"`) and generic **`"bone_to_bone"`** alignment between *any* bone or named socket on `source_role` and `target_role` (resolved at runtime into `SceneCommand::SetPelvisOffset` with clean `0.0` weight teardown):

  ```toml
  [scenes.nodes.contact_anchor]
  kind = "bone_to_bone"                      # or "chest_to_chest" | "pelvis_to_pelvis" | "pelvis_to_thigh"
  source_role = "actor_a"
  source_bone = "my.framework:mouth_center"  # required for bone_to_bone; any bone or socket
  target_role = "actor_b"
  target_bone = "SKEL_L_Foot"                # required for bone_to_bone; any bone or socket
  offset_local = [0.0, 0.0, 0.0]
  ```

  * **Respects `[contact_profiles]` / `contact_rules`:** Under `allow_overlap`, `bone_to_bone` solves directly to `target - source + offset_local` (clamped to `[-0.85, 0.85]` m) without fighting collision push-out; under `surface_contact` / default, it applies directional body-volume clearance (`region_anterior_mm` / `region_posterior_mm` / limb radius) across body builds.

* **Declarative Contact Profiles (`[contact_profiles.<name>]`) & Per-Node Rules (`contact_profile`, `[[scenes.nodes.contact_rules]]`):**
  Define reusable contact budgets once and share them across packs using `<pack_id>:<name>` namespacing (the exact same rules drive runtime IK/separation in `runner.rs`, `backlot-cli audit`, and 3D Live Studio):

  ```toml
  [contact_profiles.deep_embrace]
  rules = [
    { part_a = "chest", part_b = "chest", mode = "surface_contact", max_depth_mm = 25.0 },
    { part_a = "pelvis", part_b = "pelvis", mode = "allow_overlap" },
  ]
  ```

  * **Modes:** `"forbid"` (default), `"surface_contact"` (optional `max_depth_mm`, default `25.0`), `"allow_overlap"`.
  * **Valid Body-Proxy Parts (16 + wildcard):** `pelvis`, `belly`, `chest`, `head`, `l_upper_arm`, `l_forearm`, `l_hand`, `r_upper_arm`, `r_forearm`, `r_hand`, `l_thigh`, `l_calf`, `l_foot`, `r_thigh`, `r_calf`, `r_foot`, or `"*"`.

  See [`body-wardrobe-override-guide.md`](/animators/body-wardrobe-override-guide/) for a complete zero-code body & wardrobe override pack template.

* **Smooth Transitions & Phase Matching (`entry_match`, `inertialize_half_life_sec`, `warp_duration_sec`):**
  Every `[[scenes.nodes]]` and `[[scenes.edges]]` supports `entry_match = "none" | "best_pose" | "match_phase"` (30 Hz `.bclip` pose-feature matching) and `inertialize_half_life_sec` (default `0.15` s critically damped spring decay, eliminating mid-clip transition pops and tracking bone velocities for Euphoria handoff). `[scenes.approach]` also accepts `warp_duration_sec` (default `0.25` s) to spread Stage 2 capture-zone root-motion deltas smoothly while Foot IK grounds feet.

* **Multi-Chain Full-Body IK (`[[scenes.nodes.effectors]]`, CoM Balance & `yield_weight`):**
  In addition to Two-Bone Limb `ik_pins`, nodes can declare 6-DoF `[[scenes.nodes.effectors]]` targeting any bone or socket (`align_mode = "position_only" | "align_normal" | "full6_do_f"`, `position_weight_curve`, `orientation_weight_curve`). Backlot's prioritized Task-Priority Levenberg-Marquardt DLS solver distributes reach across `SKEL_Spine0..3`, clavicles, `SKEL_Neck_1`, and `SKEL_Head` with anatomical swing-twist limits, Priority 2.5 Center-of-Mass support-polygon projection (`<= 0.08 m` smooth pelvis bias inside grounded feet/knees), continuous null-space self/partner collision repulsion, and paired `RoleSpec.yield_weight` (`0.0..=1.0`, default `0.5`).

* **Typed Sockets (`kind`), Anisotropic Elliptical Funnels, `contact_archetype` & Sliding Corridors (`corridor_align`):**
  `[sockets.<name>]` supports `kind = "point"` (default), `"corridor"`, `"chain"`, and `"surface_patch"`, plus optional `sdf_path = "sdfs/<proxy>.bsdf"`, `anchor_landmark` (built-in `"face.mouth_center"`, `"pelvis.corridor_entry"`, or any `[custom_landmarks.<name>]`), `soft_tissue_profile`, `grasp_archetype` (`"cylinder_wrap"`, `"pinch_neck"`, `"handle_grip"`, `"palm_cup"`), and `contact_archetype` (`"hand_body_wrap"`, `"limb_capsule_wrap"`, `"surface_press"`, `"surface_slide"`, `"orifice_seal"`). Corridor sockets support Cubic Hermite `[[depth_waypoints]]`, 3-knob `[biomechanics]` (`firmness`, `friction`, `responsiveness`), and V2.1 anisotropic elliptical pre-entry funnels (`entry_radius_x_m`, `entry_radius_z_m`, `funnel_depth_m`, `funnel_flare_ratio`, `keep_out_normal_local`, `keep_out_clearance_m`, `entry_yield_threshold`). See [`custom-body-framework-guide.md`](/animators/custom-body-framework-guide/) for full details.

* **Reactive Drivers (`[[contact_drivers]]`), Spring Bones (`[[spring_bones]]`), Micro-Life & Semantic Garments (`[garment_states.*]`):**
  - `[[contact_drivers]]` maps live corridor/volume telemetry (`depth_m`, `radial_strain`, `radial_offset_x/z`, `penetration_mm`, `impact_velocity_mps`) through piecewise-linear curves onto role-scoped facial/body bones (`target_role` prevents cross-actor bleed; `local_scale` remains strictly `None` on facial/soft-tissue bones).
  - `[[spring_bones]]` runs framerate-independent second-order dynamics + XPBD chain collision projection (`soft_clamp`, `adaptive_damping`, `coupled_with`); `garment:*` sockets resolve automatically from `SkeletonMetrics`.
  - `[garment_states.<id>]` maps `slot` + `worn_drawable_id` to `open` / `displaced` / `removed` variants with `GarmentActionKind` and `GarmentRefitMode` (`natural`, `compressed`, `squished`, `rigid_armor`), triggered via `kf:garment_state:<role>:<slot>:<state>` markers.
  - Living `micro_life` (`GazeArbiter`, `AffectState`, `FullChainBreathingState`) runs automatically and yields cleanly whenever authored tracks or leases take over. Optional `content_rating = "sfw" | "mature"` and `categories = [...]` on `[pack]` / `[[scenes]]` let players filter packs cleanly.

See `templates/sample-anim-pack/manifest.toml` for a complete 2-scene reference (`cqc_wall_pin` and `cqc_punch_combo`).

---

### More Scene, Socket & Contact Keys

These keys are accepted by the manifest and read by the scene runner. `showcase/phase1-pocs/corridor-qa` uses most of them and is the reference example.

**Pair placement, in `[scenes.approach]`**

| Key | Type | Default | Effect |
| :--- | :--- | :--- | :--- |
| `pair_align_facing` | bool | `false` | When the scene starts playing, turns the two actors to face each other at the resolved separation and blends both into place over `warp_duration_sec` (default `0.35` s). |
| `pair_separation_m` | float, metres | derived from the capture radius | Nominal horizontal distance between the pair, adjusted for torso depth. It also sets how close the approach walk ends, whether or not `pair_align_facing` is set. Lint `E0209` outside `0.25`..`3.0`. |

**Playback speed, in `[[scenes]]` or `[[scenes.nodes]]`**

| Key | Type | Default | Effect |
| :--- | :--- | :--- | :--- |
| `intensity_rate_range` | `[min, max]` | `[0.70, 1.50]` | Clip playback rate at scene intensity `0.0` and `1.0`. When the range spans `1.0`, intensity `0.5` plays at normal speed. Equal bounds lock the rate, as the floss showcase does with `[1.0, 1.0]`. A node's value overrides the scene's. Must satisfy `0.1 <= min <= max <= 4.0`, or the manifest fails to parse. |

**Corridor and probe sockets, in `[sockets.<name>]`**

| Key | On | Type | Default | Effect |
| :--- | :--- | :--- | :--- | :--- |
| `approach_angle_deg` | corridor socket | degrees, `0`..`180` | `120` for candidate selection | A probe whose base lies further than this off the corridor's outward direction is not accepted as a candidate. When the key is set, the solver also fades its pull out over a 15 degree band beyond the angle. |
| `segment_lengths_m` | probe socket with `chain_bones` | list of metres, base to tip | none | Lengths of the probe's flexible segments. Giving them switches the chain to depth-aware bending, and their sum becomes the probe length. A short list repeats its last entry. |
| `bend_cone_range_deg` | probe socket with `chain_bones` | degrees, `0`..`180` | `0` | Extra bend allowed per joint, growing from none at the base to this value at the tip, on top of `max_bend_per_joint_deg`. |
| `stroke_drag` | probe or corridor socket | `0`..`1` | `0.5` if only the other key is set | How far the grip lags the stroke while the entry is in contact. |
| `stroke_follow_through` | probe or corridor socket | `0`..`1` | `0.35` if only the other key is set | Size of the damped overshoot when the stroke reverses. |

With neither stroke key set, both take their values from the socket's `biomechanics` preset, and have no effect without one. The probe socket's values win over the corridor socket's.

**Contact anchors, in `[scenes.nodes.contact_anchor]`**

| Key | Type | Default | Effect |
| :--- | :--- | :--- | :--- |
| `candidate_target_bones` | list of socket or bone names | none | For `kind = "corridor_align"` only. The runner picks the best-aligned corridor from this list each tick and tends to stay with its previous choice. With candidates listed, `target_bone` may be omitted. If none qualifies on a tick, the anchor does nothing that tick. Lint `E0229` for an unknown name. |
| `max_cone_deg` | degrees, `0`..`180` | `25` | For `corridor_align` only. The largest angle between the probe and the corridor at which alignment is applied. |

A node may also carry several anchors at once with `[[scenes.nodes.contact_anchors]]`, an array of the same table. They are evaluated together with the single `contact_anchor`. No showcase pack uses the array yet, and contact state is stored per socket name, so two anchors that share a socket name interfere ([What Works in the Game Today](#what-works-in-the-game-today)).

**Garment keyframes, in `[[scenes.nodes.keyframes]]`**

A keyframe with `kind = "garment_state"` needs `garment_slot`, one of `hat`, `eyewear`, `mask`, `outerwear`, `top`, `under_top`, `bottom`, `under_bottom`, `footwear`, `gloves`, `accessory`, and a `garment_state` (lint `E0219` when either is missing). Changing a garment's state does not reach the game yet; the keyframe works in `sim` and Studio only.

### Pack-Level World Tables

These top-level arrays are parsed and linted. Their field lists are in [`schemas/manifest.schema.json`](/schemas/manifest.schema.json); none has a showcase example, and none has been run in the game.

| Table | Purpose | Reaches the runtime? |
| :--- | :--- | :--- |
| `[[anchor_models]]` | Marks a world model as an anchor a scene can be staged on, with an offset, facing and surface height. | Parsed only. Nothing reads it at run time yet. |
| `[[vfs_mounts]]` | Mounts a pack file at a virtual game path. | Mounted in Backlot's own file table; no game hook installs it yet. |
| `[[mlo_carve_outs]]` | Declares an interior's bounds and map files. | Stored; only counted. |
| `[[world_swaps]]` | Replaces a world model with others by chance and region. | Loaded; nothing resolves a swap outside tests. |
| `[[pool_hints]]` | Asks for larger game pools. | Feeds the pool adjustment plan. |
| `[[audio_overrides]]` | Replaces a named game sound. | Resolved when Backlot plays audio. |
| `[[radio_stations]]` | Adds a radio station and its tracks. | Registered with Backlot's audio layer. |

---

## 3. Blender 4.x / 5.x V2.1 WYSIWYG Pipeline

Instead of hand-writing `[[scenes.nodes]]`, `ik_pins`, and `windows`, author scenes in **Blender 4.x / 5.x** (tested on **Blender 5.3.0**) using `tools/blender/backlot_export.py` and the **calibrated 62-bone `rage9_biped_v1` rig** documented in [`BLENDER_RIG_SPEC.md`](/animators/blender-rig-spec/).

### 1-Click V2.1 Workflow Inside Blender (`N-Panel -> Backlot`)

1. **Install & Pull Live Calibration:**
   - Install and enable `tools/blender/backlot_export.py` via **Edit -> Preferences -> Add-ons -> Install...** (**Backlot Scene Pack Exporter**), then open **3D Viewport -> Sidebar (`N`) -> Backlot**.
   - Click **1-Click Live Calibration Pull** (connects over IPC `127.0.0.1:7879` to your running RDR2/GTA VI session, or loads a saved `rig_calibration.json` from `backlot-cli live export-rig-calibration`) to spawn/sync the exact **62-bone calibrated `rage9_biped_v1` deform rig** (22 core biped bones + `PH_L_Hand`/`PH_R_Hand` prop sockets + 38 canonical finger phalanges).
2. **Animate with Layered IK/FK Controls (`CTRL_*`) or Retarget External Clips:**
   - **Layered Calibrated IK/FK Control Rig (`CTRL_*`):** Generate a non-destructive `CTRL_*` animator control layer over the 62-bone deform rig so you pose with IK hands/feet, pole targets, and spine/head FK while exports sample the exact calibrated deform bones.
   - **1-Click External Rig Retarget & Bake (`backlot.import_animation` / `backlot.quick_pack_from_fbx`):** Import and retarget **Rigify, Mixamo, DAZ, Cascadeur, Rokoko, or generic `.fbx`/`.bvh`** animations straight onto the calibrated 62-bone rig with automatic Y-up/cm normalization, 3/4-spine + finger mapping, loop detection, and foot-lock markers.
3. **Author Metadata & Visualize Interactive 3D Viewport Gizmos:**
   - **Interactive 3D Viewport Gizmos:** Preview corridor Cubic Hermite splines, anisotropic `(entry_radius_x_m, entry_radius_z_m)` elliptical openings, pre-entry funnels, keep-out clearance hyperplanes, and live `anchor_landmark` frames directly in Blender's 3D Viewport.
   - **1-Click Metadata Tools:** **Setup Actor Role**, **Export `body_profile.toml`**, **Add Contact Pin**, **Add Mesh Socket** (`point`, `corridor`, `chain`, `surface_patch`), **Bake Local SDF** (`.bsdf`), **Set Contact Anchor**, **Mark Node**, **Add Action Window**, and **Add Event Keyframe**.
4. **Preflight Parity Check, Export & 1-Click Live Push:**
   - **Preflight Check (`backlot.preflight_check`):** Validates unit scale, FPS, rig completeness, `.bsdf` checksums, loop-seam continuity, and `validate_export_against_calibration()` (**`< 1 mm` position error / `< 0.5 deg` orientation error**).
   - **Export & Lint Pack:** Exports exact calibrated swing+roll `.bclip` tracks (`BclipFlags::TPOSE_REFERENCE`, `source_pelvis_height_mm` stamped in `BclipHeader::reserved` for runtime `0.65x..=1.45x` pelvis height retargeting, rotation-only core limbs, and preserved local translations on `SKEL_ROOT`, `SKEL_Pelvis`, facial `FB_*`/`FACIAL_*`/`FACE_*`, and custom `AUX_*` bones), `manifest.toml`, and `rig_export_report.json`.
   - **1-Click Live Push & Hot-Reload / Preview in Studio:** Pushes `HotReloadPacks` over IPC `127.0.0.1:7879` directly into your running game session, or launches/hot-reloads offline Backlot Live Studio (`http://127.0.0.1:7878`).
   - **Import Studio Nudges (`backlot.import_studio_nudges`):** Pulls `.backlot_studio_nudges.json` alignment fixes back onto your Blender `IKPIN_*` Empties.

### Golden Starter Rig & CLI BVH Conversion

- **Generate the Golden Starter Rig:** Run `blender --background --python tools/blender/create_starter_rig.py -- --out starter_rig.blend` to create a ready-to-animate `rage9_biped_v1` armature (`-Y` forward, `+Z` up, `1.0` m scale, `30` fps) with pre-wired `SOCKET_chest_center`, `SOCKET_oral_cavity`, and `SOCKET_pelvic_probe` empties.
- **Convert `.bvh` Headlessly from CLI:**

```bash
python3 tools/blender/backlot_export.py --convert-bvh path/to/anim.bvh --out /tmp/bvh-pack
```

### Headless Demo Export (No Blender Required)

Test the exporter -> linter pipeline directly from the command line:

```bash
python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-blender-demo --lint
```

---

## 4. Conditional Partial Override Packs (`[[overrides]]`)

To customize an existing scene node without duplicating or overwriting another creator's pack, ship an override-only pack using `[[overrides]]` (`PartialOverrideSpec`) and declare a SemVer `[dependencies]` entry on the base pack.

Override packs can replace clips for specific roles (`clip_replacements`), append timed audio cues (`audio_cues`), override `facial_expression`, and override `camera_hint`. When multiple overrides match the same `<pack.id>:<scene_id>` and `target_node` whose `conditions` all evaluate true, `resolve_active_override` selects the highest-`priority` override (`0..=255`).

Below is a copy-pasteable example matching `templates/sample-override-pack/manifest.toml`:

```toml
schema_version = 1

[pack]
id = "acme.combat-overrides"
name = "Acme Conditional Combat Overrides"
version = "1.0.0"
authors = ["Backlot Framework"]
min_framework_version = "0.1.0"
tags = ["combat", "override", "sample"]

[dependencies]
"acme.grappling-core" = "^1.0.0"

[[overrides]]
id = "low_stamina_wall_pin"
target_scene = "acme.grappling-core:cqc_wall_pin"
target_node = "approach_grab"
priority = 80
facial_expression = "strained_grit"
camera_hint = "close_orbit_soft"
conditions = [
  { kind = "meter_lte", role = "initiator", meter = "stamina", value = 0.50 }
]

  [[overrides.clip_replacements]]
  role = "initiator"
  anim_dict = "acme@cqc@wall_fatigued"
  anim_clip = "grab_heavy_a"
  bone_mask = "full_body_locomotion"
  blend_in_sec = 0.25
  blend_out_sec = 0.20
  rate = 0.90

  [[overrides.audio_cues]]
  time_sec = 0.42
  kind = "audio_cue"
  role = "initiator"
  params = { cue = "exertion_grunt_heavy", volume = 0.85 }
```

### Supported Condition Predicates (`conditions`)

| `kind` | Required Fields | Evaluation |
| :--- | :--- | :--- |
| `"meter_gte"` / `"meter_lte"` | `role`, `meter`, `value` | Compares core meters (`"stamina"`, `"comfort"`, `"stress"`, `"engagement"`) or any custom meter key (e.g., `"needs:composure"`) against `value`. |
| `"has_tag"` / `"lacks_tag"` | `role`, `tag` | Checks whether the actor currently carries status tag `tag`. |
| `"rel_gte"` / `"rel_lte"` | `role`, `partner_role`, `meter`, `value` | Compares pairwise relationship metric (`"trust"`, `"grudge"`, or `"familiarity"` default) between `role` and `partner_role`. |

---

## 5. Local Testing & Verification Loop

Run all checks locally using `backlot-cli` (add `--format json` to any CLI command for machine-readable diagnostics):

```bash
# 1. Lint a single pack manifest or an entire multi-pack directory
cargo run --offline -p backlot-cli -- lint templates/sample-anim-pack --format human
cargo run --offline -p backlot-cli -- lint templates --format json

# 2. Audit body-size retargeting across 5 canonical builds (fast=7 pairs, full=25 pairs) + 4-panel SVG contact sheets
cargo run --offline -p backlot-cli -- audit templates/sample-anim-pack --matrix fast --profile auto --out-report /tmp/audit.json --render-sheet /tmp/audit_sheets --format json

# 3. Probe Two-Bone IK proportion alignment and export a 2D sagittal stick-figure SVG
cargo run --offline -p backlot-cli -- ik-probe --preset skinny-to-heavy --sep 0.55 --svg /tmp/ik_probe.svg

# 4. Run deterministic headless simulation (single pack or multi-pack directory)
cargo run --offline -p backlot-cli -- sim --packs-dir templates --ticks 180 --out-trace /tmp/run.trace.jsonl --out-save /tmp/slot1.simstate --format json

# 5. Inspect saved NPC memory sidecar & diff deterministic traces
cargo run --offline -p backlot-cli -- inspect-save /tmp/slot1.simstate --format human
cargo run --offline -p backlot-cli -- diff /tmp/run.trace.jsonl /tmp/run.trace.jsonl --format json

# 6. Launch 3D Backlot Live Studio (http://127.0.0.1:7878) with hot-reload, Stress Matrix & live-game IPC (port 7879)
cargo run --offline -p backlot-cli -- studio --packs-dir templates --port 7878 --ipc-port 7879

# 7. Inspect an exported .bclip keyframe file (header, canonical + extra keyed bones, and sampled pose)
cargo run --offline -p backlot-cli -- inspect-clip /tmp/backlot-blender-demo/clips/pin_enter_initiator.bclip --time 0.5 --format json
```

### Re-Fitting an Up-Sampled Clip (`smooth-clip`)

Motion that was captured or exported at a low rate and then doubled by straight-line blending (30 fps to 60 fps, for example) changes speed abruptly at every original pose. It reads as stepped motion even though no frame is repeated.

```bash
# Detects the key spacing, re-fits the frames between keys with a smooth curve, keeps a backup when writing in place
cargo run --offline -p backlot-cli -- smooth-clip pack/clips/dance_initiator.bclip --out pack/clips/dance_initiator.bclip

# Name the spacing yourself to re-fit regardless of detection: every 2nd frame is a key
cargo run --offline -p backlot-cli -- smooth-clip in.bclip --out out.bclip --key-stride 2
```

The original key poses keep their exact values, and a looping clip is fitted around its seam. A clip that is not a straight-line up-sample is refused with `E0711` and nothing is written. The floss showcase clip was re-fitted this way.

### Dual-Path `.bclip` + Native `.ycd` Clips, `BoneMaskSpec`, 3D Live Studio & `backlot-cli audit`

- **Dual-Path Custom Animations & 256-Track Passthrough:** Set `bclip_path = "clips/<node>_<role>.bclip"` on `[[scenes.nodes.clips]]` alongside `anim_dict` / `anim_clip` (and `[assets] clips_dir = "clips"`). Core humanoid spine/head/limb/finger chains export rotations only so 5'0"–6'5" rigs keep native limb lengths; `SKEL_ROOT`, `SKEL_Pelvis` (proportionally height-scaled via `BclipHeader::source_pelvis_height_mm`), facial (`FB_*`/`FACIAL_*`/`FACE_*`), and custom `AUX_*` bones preserve local translations. Up to **256** tracks per `.bclip` are supported (**62** canonical `rage9_biped_v1` core + prop-socket + finger bones plus deterministic `u16` IDs for extra keyed bones), `BoneMaskSpec` is enforced on `ApplyBonePoseOverrides` (a mask with `preserve_cloth_hair = true` drops finger and face tracks; see Section 2), and looping `.bclip`s smoothly slerp across `frame[N-1] -> frame[0]` with an angular-velocity dead-blend guard (`<= 10.0 rad/s`).
- **True 3D Bone-Space IK & `PropAttach`:** `RoleBone` IK pins resolve `target_bone` and optional `pole_hint_bone` from live 3D bone transforms (with asymmetric regional `SkeletonMetrics` surface fallback). `kind = "prop_attach"` with `params = { prop = "prop_bottle_01", bone = "SKEL_R_Hand" }` guarantees `DetachProp` teardown on node completion or abort.
- **3D Body-Size Audit (`backlot-cli audit`):** Sweeps scenes across **5 canonical builds** (`5'0" Skinny`, `5'10" Average`, `6'2" Muscular`, `5'11" Heavy`, `6'5" Average`) in `--matrix fast` (7 extreme pairs) or `--matrix full` (25 pairs) using 22-bone 3D FK/IK + 16-volume watertight body proxies (3 torso ellipsoids + 13 limb/head capsules). Pass `--render-sheet <dir>` to export dark-themed 4-panel vector SVGs (Side, Front, Top-Down, 3/4 Isometric) with penetration witness arrows.
- **3D Backlot Live Studio (`backlot-cli studio`):** 100% offline interactive 3D viewport (Orbit, Side, Front, Top-Down, Split 3D+Top) with real 22-bone rigs, translucent body volumes, red clipping markers, IK error vectors, 1-click **Body-Size Stress Matrix** tab (`POST /api/audit`), clickable SVG Scene State Graph, Parry/Branch triggers, Stamina/Tags/Wearables toggles, frame-exact `.bclip` stepper, compact AI JSON export, and persistent/live-game dX/dY/dZ/Yaw nudges (`.backlot_studio_nudges.json` & Studio IPC).

Available `--preset` values for `ik-probe`: `6ft5-to-5ft0`, `5ft0-to-6ft5`, `avg-to-avg`, `skinny-to-heavy`, `heavy-to-skinny`, `muscular-to-skinny` (reports `torso_clearance` mm and `eff_sep` m).

### Per-Pack Quarantine vs. Strict `backlot-cli lint`

* **In-Game Per-Pack Quarantine (`pack_loader`):** At runtime, Backlot isolates broken, malformed, or conflicting packs (and their dependents) instead of crashing healthy packs, logging diagnostics to `%LOCALAPPDATA%\Backlot\logs\`.
* **Creator Gate (`backlot-cli lint`):** Before releasing a pack, always run `backlot-cli lint <pack-dir> --format json` (and `backlot-cli lint <packs-dir>`) to catch all `E0200`–`E0229` errors and resolve `W0201`–`W0206` warnings.

---

## 5B. Declarative Entity Tagging (`[[distributions]]`), Conditional Layers (`[[anim_layers]]`) & Living-World Coexistence

* **`[[distributions]]` (SPID-Style Entity Tagging):** Assign runtime tags (`add_tags`) with provenance (`pack_id`, `rule_id`) to actors matching `match_archetypes`, `match_flags` (supports `!` negation), `match_wearables`, and `match_regions` with deterministic `chance` (`0.0..=1.0`). Backlot also emits built-in `rage9.native` tags for `wearable:*`, `bolo:recognized`, and `bolo:disguise_reduced`.
* **`[[anim_layers]]` (OAR-Style Always-On Conditional Layers):** Layer `.bclip` or native clips onto slots (`idle_full`, `idle_upper`, `locomotion`, `seated`, `vehicle_passenger`, `custom`) using nested `and` / `or` / `not` boolean condition trees (`has_tag`, `wearable_present`, `flag_set`, `flag_clear`, `meter_gte`, `meter_lte`, `weather_in`, `wanted_gte`, `wanted_lte`, `bolo_match_gte`, `bolo_match_lte`, `time_range`). Conditional layers automatically yield when an actor enters an active `SceneRunner` scene, and `host.trace_anim_layers` exposes structured per-layer pass/fail traces.
* **Coexistence (`EntityLeaseRegistry` & `ConsequenceRegistry`):** Plugins coordinate control over NPCs via scoped TTL leases (`observe_only`, `gaze_and_speech`, `upper_body_gesture`, `full_body_scene`, `vehicle_seat`, `appearance`) with `EmergencyReleaseMask` auto-release, and resolve defeat/outcome handoffs cleanly via prioritized/weighted `ConsequenceRegistry` bids.

### Packaging a Clean `.zip` for Distribution

Package your release archive so players and mod managers can extract it directly into `<GTA6_ROOT>/` with zero manual folder nesting:

```text
acme-grappling-core-v1.0.0.zip
└── Backlot/
    └── packs/
        └── acme.grappling-core/
            ├── manifest.toml
            └── clips/              # Only if [assets].clips_dir is used
```

Exclude `.blend` source files, `.git/`, and temporary test traces from the release `.zip`.

---

## 6. Lint, Pack-Loader & Audit Diagnostic Reference (`E0200`–`E0229`, `E1001`–`E1007`)

| Code | Severity | Meaning & Fix |
| :--- | :--- | :--- |
| `E0200` | Error | TOML syntax error or unsupported `schema_version` (expected `1`). Validate against `schemas/manifest.schema.json`. |
| `E0201` | Error | Invalid `pack.id`. Must be dot-namespaced lowercase ASCII/digits/hyphens (e.g., `acme.grappling-core`). |
| `E0202` | Error | Invalid SemVer 2.0.0 string in `pack.version`, `dependencies.*`, or `conflicts.*` (e.g., use `1.0.0`, `^1.0.0`, `>=0.1.0`). |
| `E0203` | Error | Pack defines no content (`[[scenes]]`, `[[overrides]]`, `[[distributions]]`, `[[anim_layers]]`, `[contact_profiles]`, or `[sockets]`), or `scenes[i].entry_node` does not match any node ID in `[[scenes.nodes]]`. |
| `E0204` | Error | Edge `from` or `to` references an unknown node ID. |
| `E0205` | Error | Clip, IK pin (`source_role` / `target_role`), or window references a role slot not declared under `[[scenes.roles]]`. |
| `E0206` | Error | Clip references an undefined `bone_mask` key. Define `[bone_masks.<name>]` in `manifest.toml`. |
| `E0207` | Error | IK pin with `target_kind = "role_bone"` is missing `target_role` or `target_bone`. |
| `E0208` | Error | Invalid IK `weight_curve` point: timestamps must be monotonically non-decreasing within `[0, duration_sec]` and weights within `[0.0, 1.0]`. |
| `E0209` | Error | Numeric range error: `max_knee_flex_deg` outside `[0, 90]`, `duration_sec <= 0` (or non-finite), or window has `start_sec >= end_sec` / `end_sec > duration_sec`. |
| `E0210` | Error | Duplicate `scene.id`, duplicate `role.slot` within a scene, or duplicate `node.id` within a scene. |
| `E0211` | Error | *(Legacy)* Cross-pack dependency/conflict issues now emit `E0220`–`E0224` via `resolve_pack_load_order` in both `lint_pack_set` and `load_packs_from_dir`. |
| `E0215` | Error | Duplicate `overrides[i].id` within the same pack. |
| `E0216` | Error | Invalid `overrides[i].target_scene`; must use `<pack.id>:<scene_id>` format (e.g., `acme.grappling-core:cqc_wall_pin`). |
| `E0217` | Error | Empty `overrides[i].target_node`. |
| `E0218` | Error | Empty `bone_mask` inside `overrides[i].clip_replacements`. |
| `E0219` | Error | Invalid `bclip_path` (must be relative, non-empty, `.bclip` extension, no `..`), missing clip source (`bclip_path` or `anim_dict`+`anim_clip`), or `prop_attach` keyframe missing `prop` parameter. |
| `E0220` | Error | Multi-pack loader (`load_packs_from_dir`): a pack's `[dependencies]` entry is missing from the packs directory. |
| `E0221` | Error | Multi-pack loader: invalid SemVer version/requirement or installed dependency version does not satisfy the SemVer range. |
| `E0222` | Error | Multi-pack loader: two installed packs match a `[conflicts]` SemVer range. |
| `E0223` | Error | Multi-pack loader: duplicate `pack.id` across multiple pack subdirectories. |
| `E0224` | Error | Multi-pack loader: circular `[dependencies]` cycle among packs. |
| `E0225` | Error | Multi-pack loader: no `manifest.toml` files found in directory, unreadable file, TOML parse error, or inner manifest lint error. |
| `E0226` | Error | Invalid `[[distributions]]` rule (empty `id`, `chance` outside `[0.0, 1.0]`, invalid flag/wearable/archetype token, or empty `add_tags`). |
| `E0227` | Error | Invalid `[[anim_layers]]` spec (empty `id`/clip/mask, non-positive `rate`, invalid condition operator/range, or nesting depth > 16). |
| `E0228` | Error | Unknown `contact_profile` reference or invalid body-proxy part name in `[contact_profiles.<name>]` / `[[scenes.nodes.contact_rules]]`. |
| `E0229` | Error | Invalid `[sockets.<name>]` definition (empty socket name/`parent_bone` or invalid `proxy_part`) or `kind = "bone_to_bone"` contact anchor missing `source_bone`/`target_bone`. Arbitrary non-canonical bone names and cross-pack socket references are allowed. |
| `E1001` | Audit Error | `backlot-cli audit`: Unexpected inter-body penetration or over-budget `surface_contact` squish depth. |
| `E1002` | Audit Error | `backlot-cli audit`: Ground sink violation (foot/pelvis penetrates below floor plane). |
| `E1003` | Audit Error | `backlot-cli audit`: IK tracking error / hovering pin beyond tolerance. |
| `E1004` | Audit Error | `backlot-cli audit`: Limb pole flip detected between frames. |
| `E1005` | Audit Error | `backlot-cli audit`: Joint range-of-motion (ROM) violation. |
| `E1006` | Audit Error | `backlot-cli audit`: Planted foot skate violation. |
| `E1007` | Audit Error | `backlot-cli audit`: Angular velocity spike or looping clip seam discontinuity. |
| `I1000`–`I1002` | Audit Info | `backlot-cli audit`: Summary metrics, JSON report output, and 4-panel SVG contact sheet export status. |
| `W0201` | Warning | Orphaned graph node unreachable from `entry_node` via `[[scenes.edges]]`. |
| `W0202` | Warning | Non-standard `[blender]` convention (recommended: `coordinate_space = "z_up_rh"`, `forward_axis = "-Y"`). |
| `W0205` | Warning | Override entry has an empty payload (no `clip_replacements`, `audio_cues`, `facial_expression`, or `camera_hint`). |
| `W0206` | Warning | Bare `bone_mask` name collision across multiple loaded packs; qualify with `<pack.id>:<mask_name>` (e.g., `acme.shared-masks:upper_body_additive`). |

---

## 7. Contact-Aware Motion Import & In-Game Live Pose Composer (Tier 3)

- **Headless Motion Import (`backlot-cli import-motion`):** Converts `.bvh` or SMPL / video-pose `.json` captures onto `rage9_biped_v1` with automatic `YUpRh -> ZUpRh` transform, unit scaling (`m`/`cm`/`mm`), floor/hand contact detection, analytic 2-bone leg IK foot-skate elimination, physiological ROM clamping, and Interaction-Mesh synthesis (`backlot-cli import-motion capture.bvh -o pack/clips/out.bclip --emit-manifest pack/manifest.toml`).
- **Live Pose & Spline Composer (`backlot-cli live compose`):** Poser workflow over Studio IPC (`127.0.0.1:7879`) pairing Direct Touch IK grabs (`backlot-cli live direct-touch grab ...`) with live keyframe capture, Catmull-Rom + SLERP timeline scrubbing, and atomic export to `.bclip` + `manifest.toml` + `<clip_id>.composer.json` for 1-click Blender round-trip (`backlot-cli live compose start|keyframe|scrub|export`).