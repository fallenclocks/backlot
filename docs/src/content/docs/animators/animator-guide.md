---
title: "Backlot Animator & Pack Creator Guide"
description: "Author, export, override, and verify drop-in Backlot animation packs from Blender 4.x/5.x through Live Studio and backlot-cli."
---

This guide walks animators and pack creators through authoring, exporting, overriding, and testing drop-in animation packs for **Backlot** (`schema_version = 1`), from a minimal working `manifest.toml` through Blender 4.2+/5.x authoring, local verification in **Backlot Live Studio**, and `backlot-cli`.

Related pages: [Blender Pipeline, Overrides & Layers](/animators/blender-and-overrides/), [Testing, Lint & Audit Reference](/animators/lint-and-audit-reference/), [Packaging & Publishing Your Mod](/start/packaging-your-mod/), and the [Live QA Guide](/start/live-qa-guide/) for running a pack in RDR2 Story Mode.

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

## Minimal Working Animation Pack (`manifest.toml`)

If you just want a single clean starting file before diving into IK, sockets, and corridors below, save this as `<GAME_ROOT>\Backlot\packs\acme.hello-scene\manifest.toml` (with your `.bclip` inside `clips\`) or generate one with `backlot-cli new anim-pack acme.hello-scene --dir .\mods`:

```toml
schema_version = 1

[pack]
id = "acme.hello-scene"
name = "Acme Hello Scene"
version = "0.1.0"
authors = ["Your Name"]
min_framework_version = "0.1.0"
tags = ["social"]

[blender]
coordinate_space = "z_up_rh"
forward_axis = "-Y"
unit_scale = 1.0
fps = 30
rig_profile = "rage9_biped_v1"

[assets]
clips_dir = "clips"                 # Required so the live game loads .bclip files

[bone_masks.full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
preserve_cloth_hair = false         # false keeps finger & face tracks until defect D1 is fixed

[[scenes]]
id = "wave_hello"
display_name = "Wave Hello"
entry_node = "wave"

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.nodes]]
id = "wave"
duration_sec = 2.0
looping = false

  [[scenes.nodes.clips]]
  role = "initiator"
  bclip_path = "clips/wave_hello.bclip"
  bone_mask = "full_body"

[[scenes.edges]]
from = "wave"
to = "wave"
trigger = "on_complete"
conditions = []
```

---

## 1. Pack Folder Structure & Metadata

Backlot discovers packs from `<GAME_ROOT>/Backlot/packs/` (or any `--packs-dir` passed to `backlot-cli`) where each pack lives in its own subdirectory containing a `manifest.toml`:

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

When loading a multi-pack directory, Backlot validates unique `pack.id` values, checks `[dependencies]` and `[conflicts]` SemVer ranges, detects dependency cycles, and sorts packs deterministically so dependencies always load before dependents.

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
  Every `[[scenes.nodes]]` and `[[scenes.edges]]` supports `entry_match = "none" | "best_pose" | "match_phase"` (30 Hz `.bclip` pose-feature matching) and `inertialize_half_life_sec` (default `0.15` s critically damped spring decay, eliminating mid-clip transition pops and tracking bone velocities for Euphoria handoff). `[scenes.approach]` also accepts `warp_duration_sec` (defaults to `0.25` s for Stage 2 capture-zone approach warp, or `0.35` s when `pair_align_facing = true` blends both actors into place) to spread root-motion deltas smoothly while Foot IK grounds feet.

* **Multi-Chain Full-Body IK (`[[scenes.nodes.effectors]]`, CoM Balance & `yield_weight`):**
  In addition to Two-Bone Limb `ik_pins`, nodes can declare 6-DoF `[[scenes.nodes.effectors]]` targeting any bone or socket (`align_mode = "position_only" | "align_normal" | "full6_do_f"`, `position_weight_curve`, `orientation_weight_curve`). Backlot's prioritized Task-Priority Levenberg-Marquardt DLS solver distributes reach across `SKEL_Spine0..3`, clavicles, `SKEL_Neck_1`, and `SKEL_Head` with anatomical swing-twist limits, Priority 2.5 Center-of-Mass support-polygon projection (`<= 0.08 m` smooth pelvis bias inside grounded feet/knees), continuous null-space self/partner collision repulsion, and paired `RoleSpec.yield_weight` (`0.0..=1.0`, default `0.5`).

* **Typed Sockets (`kind`), Anisotropic Elliptical Funnels, `contact_archetype` & Sliding Corridors (`corridor_align`):**
  `[sockets.<name>]` supports `kind = "point"` (default), `"corridor"`, `"chain"`, and `"surface_patch"`, plus optional `sdf_path = "sdfs/<proxy>.bsdf"`, `anchor_landmark` (built-in `"face.mouth_center"`, `"pelvis.corridor_entry"`, or any `[custom_landmarks.<name>]`), `soft_tissue_profile`, `grasp_archetype` (`"cylinder_wrap"`, `"pinch_neck"`, `"handle_grip"`, `"palm_cup"`), and `contact_archetype` (`"hand_body_wrap"`, `"limb_capsule_wrap"`, `"surface_press"`, `"surface_slide"`, `"orifice_seal"`). Corridor sockets support Cubic Hermite `[[depth_waypoints]]`, 3-knob `[biomechanics]` (`firmness`, `friction`, `responsiveness`), and V2.1 anisotropic elliptical pre-entry funnels (`entry_radius_x_m`, `entry_radius_z_m`, `funnel_depth_m`, `funnel_flare_ratio`, `keep_out_normal_local`, `keep_out_clearance_m`, `entry_yield_threshold`). See [`custom-body-framework-guide.md`](/animators/custom-body-framework-guide/) for full details.

* **Reactive Drivers (`[[contact_drivers]]`), Spring Bones (`[[spring_bones]]`), Micro-Life & Semantic Garments (`[garment_states.*]`):**
  - `[[contact_drivers]]` maps live corridor/volume telemetry (`depth_m`, `radial_strain`, `radial_offset_x/z`, `penetration_mm`, `impact_velocity_mps`) through piecewise-linear curves onto role-scoped facial/body bones (`target_role` prevents cross-actor bleed; bone scale stays strictly locked to `1.0` on facial and soft-tissue bones).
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

## Next Steps

- **[Blender Pipeline, Overrides & Layers](/animators/blender-and-overrides/)** — 1-click Blender add-on, `[[overrides]]`, `[[distributions]]`, `[[anim_layers]]`, `import-motion`, and Live Pose Composer.
- **[Testing, Lint & Audit Diagnostic Reference](/animators/lint-and-audit-reference/)** — `lint`, `audit`, `ik-probe`, `smooth-clip`, 3D Live Studio, and `E0200`–`E1007` diagnostic codes.
