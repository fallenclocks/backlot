# Backlot Animator & Pack Creator Guide

This guide walks animators and pack creators through authoring, exporting, overriding, and testing drop-in animation packs for **Backlot** (`schema_version = 1`), from Blender 4.x/5.x authoring through local verification in **Backlot Live Studio** and `backlot-cli`.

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
* **`[[scenes.nodes]]`**: Defines `id`, `duration_sec` (> 0), `looping`, optional `posture_in` / `posture_out` (`"standing"` | `"kneeling"` | `"seated"` | `"prone"` | `"wall"` | `"elevated"`), `euphoria_stiffness` map (`{ initiator = 0.85, target = 0.40 }`), `clips`, `ik_pins`, `windows` (`"hit"` | `"parry"` | `"branch_input"`), and `keyframes` (`"audio_cue"` | `"prop_attach"` | `"variation_swap"` | `"euphoria_pulse"`).
* **`[[scenes.edges]]`**: Connects `from` -> `to` with `trigger` (`"on_complete"` | `"on_input"` | `"on_window"` | `"on_meter"`), `crossfade_sec` (default `0.15`), and `conditions` (`"meter_gte"`, `"meter_lte"`, `"has_tag"`, `"lacks_tag"`, `"rel_gte"`, `"rel_lte"`).

See `templates/sample-anim-pack/manifest.toml` for a complete 2-scene reference (`cqc_wall_pin` and `cqc_punch_combo`).

---

## 3. Blender 4.x / 5.x Export Pipeline

Instead of hand-writing `[[scenes.nodes]]`, `ik_pins`, and `windows` by hand, author scenes in **Blender 4.x / 5.x** using `tools/blender/backlot_export.py` and the canonical `rage9_biped_v1` rig documented in [docs/BLENDER_RIG_SPEC.md](BLENDER_RIG_SPEC.md).

### Quick Workflow Inside Blender

1. Install and enable `tools/blender/backlot_export.py` via **Edit -> Preferences -> Add-ons -> Install...** (**Backlot Scene Pack Exporter**).
2. Tag each participating `ARMATURE` with custom properties (`backlot_role`, `backlot_anim_dict`, `backlot_bone_mask`, `backlot_allow_pelvis_comp`, `backlot_max_knee_flex_deg`).
3. Add **Timeline Markers** (`M`) to slice nodes, action windows, and event keyframes:
   - Node boundary & postures:
     `node:<id>:<posture_in>-><posture_out>[:loop]`
     *(e.g., `node:approach_grab:standing->wall` and `node:pin_hold:wall->wall:loop`)*
   - Action windows:
     `win:<hit|parry|branch_input>:<role>:<start|end>[:input_action]`
     *(e.g., `win:parry:target:start:melee_counter` and `win:parry:target:end`)*
   - Keyframe events:
     `kf:<audio_cue|variation_swap|prop_attach|euphoria_pulse>:<role>:<k=v,...>`
     *(e.g., `kf:audio_cue:target:cue=impact_wall_heavy,volume=0.9`)*
4. Add **Contact-Pin Empties** (`EMPTY`) for Two-Bone IK:
   - Name the empty `IKPIN_<source_role>_<limb>_to_<target_role>_<target_bone>`
     *(e.g., `IKPIN_initiator_right_hand_to_target_SKEL_Spine3`; `<limb>` is one of `left_hand`, `right_hand`, `left_foot`, `right_foot`).*
   - Animate the empty's custom property `backlot_weight` (`0.0` to `1.0`). The exporter samples F-Curves across both Blender 4.x `Action.fcurves` and Blender 5.x slotted/layered Action channelbags into `weight_curve = [[t_sec, weight], ...]` and writes its local position as `offset_local`.
5. **Root-motion telemetry (`SKEL_ROOT`)**: During export, `backlot_export.py` samples each role's `SKEL_ROOT` bone over every node range and writes `displacement_m`, `horizontal_distance_m`, `avg_speed_mps`, `peak_speed_mps`, and `yaw_delta_deg` into `rig_export_report.json`.
6. Open **3D Viewport -> Sidebar (`N`) -> Backlot** (or **File -> Export -> Backlot Scene Pack (manifest.toml)**) and click **Export & Lint Pack** or **Preview in Backlot Studio** (which auto-launches `backlot-cli studio` on `http://127.0.0.1:7878`).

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

# 2. Probe Two-Bone IK proportion alignment and export a 2D sagittal stick-figure SVG
cargo run --offline -p backlot-cli -- ik-probe --preset 6ft5-to-5ft0 --sep 0.55 --svg /tmp/ik_probe.svg

# 3. Run deterministic headless simulation (single pack or multi-pack directory)
cargo run --offline -p backlot-cli -- sim --packs-dir templates --ticks 180 --out-trace /tmp/run.trace.jsonl --out-save /tmp/slot1.simstate --format json

# 4. Inspect saved NPC memory sidecar & diff deterministic traces
cargo run --offline -p backlot-cli -- inspect-save /tmp/slot1.simstate --format human
cargo run --offline -p backlot-cli -- diff /tmp/run.trace.jsonl /tmp/run.trace.jsonl --format json

# 5. Launch Backlot Live Studio (http://127.0.0.1:7878) with live manifest.toml hot-reload
cargo run --offline -p backlot-cli -- studio --packs-dir templates --port 7878

# 6. Inspect an exported .bclip keyframe file (header, canonical bones, and sampled pose)
cargo run --offline -p backlot-cli -- inspect-clip /tmp/backlot-blender-demo/clips/pin_enter_initiator.bclip --time 0.5 --format json
```

### Dual-Path `.bclip` + Native `.ycd` Clips, `PropAttach`, and 3D `pole_hint_bone`

- **Dual-Path Custom Animations:** Set `bclip_path = "clips/<node>_<role>.bclip"` on `[[scenes.nodes.clips]]` alongside `anim_dict` / `anim_clip` (and `[assets] clips_dir = "clips"`). Backlot emits `ApplyBonePoseOverrides` per frame from the `.bclip` track while keeping native `.ycd` streaming 100% supported.
- **True 3D Bone-Space IK:** When `WorldSnapshot.bones` is populated, `RoleBone` IK pins resolve `target_bone` and optional `pole_hint_bone` directly from live 3D bone transforms (with `SkeletonMetrics` fallback when bone slices are absent).
- **`PropAttach` Keyframes:** Use `kind = "prop_attach"` with `params = { prop = "prop_bottle_01", bone = "SKEL_R_Hand" }` (and optional `detach = true`). `SceneRunner` guarantees `DetachProp` teardown on node completion or abort.

Available `--preset` values for `ik-probe`: `6ft5-to-5ft0`, `5ft0-to-6ft5`, `avg-to-avg`.

### Per-Pack Quarantine vs. Strict `backlot-cli lint`

* **In-Game Per-Pack Quarantine (`pack_loader`):** At runtime, Backlot isolates broken, malformed, or conflicting packs (and their dependents) instead of crashing healthy packs, logging diagnostics to `%LOCALAPPDATA%\Backlot\logs\`.
* **Creator Gate (`backlot-cli lint`):** Before releasing a pack, always run `backlot-cli lint <pack-dir> --format json` (and `backlot-cli lint <packs-dir>`) to catch all `E0200`–`E0227` errors and resolve `W0201`–`W0206` warnings.

---

## 5B. Declarative Entity Tagging (`[[distributions]]`), Conditional Layers (`[[anim_layers]]`) & Living-World Coexistence

* **`[[distributions]]` (SPID-Style Entity Tagging):** Assign runtime tags (`add_tags`) with provenance (`pack_id`, `rule_id`) to actors matching `match_archetypes`, `match_flags` (supports `!` negation), `match_wearables`, and `match_regions` with deterministic `chance` (`0.0..=1.0`). Backlot also emits built-in `rage9.native` tags for `wearable:*`, `bolo:recognized`, and `bolo:disguise_reduced`.
* **`[[anim_layers]]` (OAR-Style Always-On Conditional Layers):** Layer `.bclip` or native clips onto slots (`idle_full`, `idle_upper`, `locomotion`, `seated`, `vehicle_passenger`, `custom`) using nested `and` / `or` / `not` boolean condition trees (`has_tag`, `wearable_present`, `flag_set`, `flag_clear`, `meter_gte`, `meter_lte`, `weather_in`, `wanted_gte`, `wanted_lte`, `bolo_match_gte`, `bolo_match_lte`, `time_range`). Conditional layers automatically yield when an actor enters an active `SceneRunner` scene, and `host.trace_anim_layers` exposes structured per-layer pass/fail traces.
* **Coexistence (`EntityLeaseRegistry` & `ConsequenceRegistry`):** Plugins coordinate control over NPCs via scoped TTL leases (`observe_only`, `gaze_and_speech`, `upper_body_gesture`, `full_body_scene`, `vehicle_seat`) with `EmergencyReleaseMask` auto-release, and resolve defeat/outcome handoffs cleanly via prioritized/weighted `ConsequenceRegistry` bids.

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

## 6. Lint & Pack-Loader Diagnostic Reference (`E0200`–`E0227`)

| Code | Severity | Meaning & Fix |
| :--- | :--- | :--- |
| `E0200` | Error | TOML syntax error or unsupported `schema_version` (expected `1`). Validate against `schemas/manifest.schema.json`. |
| `E0201` | Error | Invalid `pack.id`. Must be dot-namespaced lowercase ASCII/digits/hyphens (e.g., `acme.grappling-core`). |
| `E0202` | Error | Invalid SemVer 2.0.0 string in `pack.version`, `dependencies.*`, or `conflicts.*` (e.g., use `1.0.0`, `^1.0.0`, `>=0.1.0`). |
| `E0203` | Error | Pack defines neither `[[scenes]]` nor `[[overrides]]`, or `scenes[i].entry_node` does not match any node ID in `[[scenes.nodes]]`. |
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
| `W0201` | Warning | Orphaned graph node unreachable from `entry_node` via `[[scenes.edges]]`. |
| `W0202` | Warning | Non-standard `[blender]` convention (recommended: `coordinate_space = "z_up_rh"`, `forward_axis = "-Y"`). |
| `W0205` | Warning | Override entry has an empty payload (no `clip_replacements`, `audio_cues`, `facial_expression`, or `camera_hint`). |
| `W0206` | Warning | Bare `bone_mask` name collision across multiple loaded packs; qualify with `<pack.id>:<mask_name>` (e.g., `acme.shared-masks:upper_body_additive`). |
