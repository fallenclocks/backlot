---
title: "Blender Pipeline, Overrides & Layers"
description: "Authoring scenes in Blender 4.x/5.x, conditional [[overrides]], SPID [[distributions]], OAR [[anim_layers]], and Tier 3 motion import."
---

See the [Animator & Pack Creator Guide](/animators/animator-guide/) for `manifest.toml` fundamentals, sockets, and contact profiles, and the [Lint & Audit Reference](/animators/lint-and-audit-reference/) for verification and error codes.

---

## 1. Blender 4.x / 5.x V2.1 WYSIWYG Pipeline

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

## 2. Conditional Partial Override Packs (`[[overrides]]`)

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

## 3. Declarative Entity Tagging (`[[distributions]]`), Conditional Layers (`[[anim_layers]]`) & Living-World Coexistence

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

## 4. Contact-Aware Motion Import & In-Game Live Pose Composer (Tier 3)

- **Headless Motion Import (`backlot-cli import-motion`):** Converts `.bvh` or SMPL / video-pose `.json` captures onto `rage9_biped_v1` with automatic `YUpRh -> ZUpRh` transform, unit scaling (`m`/`cm`/`mm`), floor/hand contact detection, analytic 2-bone leg IK foot-skate elimination, physiological ROM clamping, and Interaction-Mesh synthesis (`backlot-cli import-motion capture.bvh -o pack/clips/out.bclip --emit-manifest pack/manifest.toml`).
- **Live Pose & Spline Composer (`backlot-cli live compose`):** Poser workflow over Studio IPC (`127.0.0.1:7879`) pairing Direct Touch IK grabs (`backlot-cli live direct-touch grab ...`) with live keyframe capture, Catmull-Rom + SLERP timeline scrubbing, and atomic export to `.bclip` + `manifest.toml` + `<clip_id>.composer.json` for 1-click Blender round-trip (`backlot-cli live compose start|keyframe|scrub|export`).
