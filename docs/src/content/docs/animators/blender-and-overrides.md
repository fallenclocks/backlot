---
title: "Blender Pipeline, Overrides & Layers"
description: "Authoring scenes in Blender 4.2+/5.x, conditional [[overrides]], SPID [[distributions]], OAR [[anim_layers]], and Tier 3 motion import."
---

See the [Animator & Pack Creator Guide](/animators/animator-guide/) for `manifest.toml` fundamentals, sockets, and contact profiles, and the [Lint & Audit Reference](/animators/lint-and-audit-reference/) for verification, Studio preview, and error codes.

> **Getting the Blender scripts:** All scripts (`backlot_export.py`, `create_starter_rig.py`, `backlot_body_kit.py`) live in `tools\blender\` inside [the Backlot repository](https://github.com/fallenclocks/backlot/tree/main/tools/blender). Download a ZIP from [GitHub Releases](https://github.com/fallenclocks/backlot/releases) (or clone the repo) before installing into Blender.

---

## 1. Offline-First Blender 4.2+ / 5.x Authoring Pipeline

Author scenes visually in **Blender 4.2+ / 5.x** (tested on **Blender 5.3.0**) using `tools/blender/backlot_export.py` and the canonical `rage9_biped_v1` rig documented in [Blender Rig & Export Spec](/animators/blender-rig-spec/).

### Step-by-Step Offline Workflow (`N-Panel -> Backlot`)

1. **Install the Add-on & Spawn an Offline Starter Rig:**
   - Install `tools\blender\backlot_export.py` via **Edit -> Preferences -> Add-ons -> Install from Disk...** (**Backlot Scene Pack Exporter**), then open **3D Viewport -> Sidebar (`N`) -> Backlot**.
   - To start completely offline with no running game, generate the starter rig `.blend` first:
     ```powershell
     blender --background --python tools\blender\create_starter_rig.py -- --out .\starter_rig.blend
     ```
     This builds a ready-to-animate `rage9_biped_v1` armature (`-Y` forward, `+Z` up, `1.0` m scale, `30` fps) with pre-wired `SOCKET_chest_center`, `SOCKET_oral_cavity`, and `SOCKET_pelvic_probe` empties.
   - *(Optional, when iterating against a live game session: click **Pull Live Rig Calibration** to connect over `127.0.0.1:7879` or load an exported `rig_calibration.json` to sync exact live bone rest frames.)*
2. **Animate with Layered IK/FK Controls (`CTRL_*`) or Retarget External Clips:**
   - **Layered IK/FK Control Rig (`CTRL_*`):** Generate a non-destructive animator control layer over the 62-bone deform rig so you pose with IK hands/feet, pole targets, and spine/head FK while exports sample the deform bones.
   - **1-Click External Rig Retarget & Bake (`backlot.import_animation` / `backlot.quick_pack_from_fbx`):** Import **Rigify, Mixamo, DAZ, Cascadeur, Rokoko, or generic `.fbx`/`.bvh`** clips straight onto `rage9_biped_v1` with automatic Y-up/cm normalization, loop detection, and foot-lock markers.
3. **Author Scene Markers, Pins & Sockets:**
   - Preview corridor curves, elliptical openings, keep-out planes, and landmarks directly in the 3D Viewport.
   - Use 1-click N-panel tools for **Setup Actor Role**, **Add Contact Pin**, **Add Mesh Socket**, **Bake Local SDF** (`.bsdf`), **Set Contact Anchor**, **Mark Node**, **Add Action Window**, and **Add Event Keyframe**.
4. **Preflight Check, Export & Preview in Live Studio:**
   - Run **Preflight Check (`backlot.preflight_check`)** to verify scale, FPS, rig completeness, `.bsdf` checksums, loop seams, and `< 1 mm` / `< 0.5 deg` parity.
   - Export `.bclip` tracks (rotation-only core spine/limbs/fingers with preserved local translations on `SKEL_Pelvis` + facial/aux bones), `manifest.toml`, and `rig_export_report.json`.
   - Preview offline in **Backlot Live Studio** (`http://127.0.0.1:7878`), or push hot-reloads to a running RDR2 QA session (`127.0.0.1:7879`) and pull `.backlot_studio_nudges.json` tweaks back via **Import Studio Nudges**.

### Headless CLI Export & BVH Conversion (No Blender Window Required)

```powershell
# Convert a .bvh clip directly into a pack folder
python tools\blender\backlot_export.py --convert-bvh path\to\anim.bvh --out .\out\bvh-pack; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# Test the headless exporter -> linter pipeline using the built-in demo export
python tools\blender\backlot_export.py --demo-export .\out\blender-demo --lint
```

---

## 2. Conditional Partial Override Packs (`[[overrides]]`)

To customize an existing scene node without duplicating or overwriting another creator's pack, ship an override-only pack using `[[overrides]]` and declare a SemVer `[dependencies]` entry on the base pack.

Override packs can swap clips (`clip_replacements`), add timed audio cues (`audio_cues`), override `facial_expression`, and override `camera_hint`. When multiple overrides match the same `<pack.id>:<scene_id>` and `target_node`, the highest-`priority` match (`0..=255`) wins:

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

## 3. Conditional Entity Tagging (`[[distributions]]`) & Layering (`[[anim_layers]]`)

* **`[[distributions]]` (rule-based entity tagging, like Skyrim SPID):** Assign runtime tags (`add_tags`) to actors matching `match_archetypes`, `match_flags` (`!` negates), `match_wearables`, and `match_regions` with deterministic `chance` (`0.0..=1.0`). Backlot also emits built-in tags for `wearable:*`, `bolo:recognized`, and `bolo:disguise_reduced`. *(Note: wearable and BOLO snapshot fields are `offline-only` today in live RDR2 captures.)*
* **`[[anim_layers]]` (conditional idle/locomotion layers, like Skyrim OAR):** Layer `.bclip` or native clips onto slots (`idle_full`, `idle_upper`, `locomotion`, `seated`, `vehicle_passenger`, `custom`) using `and` / `or` / `not` conditions (`has_tag`, `wearable_present`, `flag_set`, `flag_clear`, `meter_gte`, `meter_lte`, `weather_in`, `wanted_gte`, `wanted_lte`, `bolo_match_gte`, `bolo_match_lte`, `time_range`). Layers yield automatically during active scenes, and plugins can inspect why a layer won or lost via `host.trace_anim_layers`.
* *Need NPC control leases or defeat-outcome arbitration? Those are plugin APIs documented in the [Plugin SDK Guide](/plugins/plugin-sdk-guide/).*

---

## 4. Packaging & Distribution

Ready to share your animation or override pack? Package it cleanly with `backlot-cli package --pack .\mods\<pack> --out .\dist --zip` so players don't accidentally double-nest `Backlot\packs\` folders. See **[Packaging & Publishing Your Mod](/start/packaging-your-mod/)** for the full release & conflict checklist.

---

## 5. Contact-Aware Motion Import & Live Pose Composer (Tier 3)

- **Headless Motion Import (`backlot-cli import-motion`):** Converts `.bvh` or SMPL / video-pose `.json` captures onto `rage9_biped_v1` with automatic Y-up to Z-up conversion, unit scaling (`m`/`cm`/`mm`), floor/hand contact detection, 2-bone leg IK foot-skate cleanup, joint ROM clamping, and Interaction-Mesh synthesis (`backlot-cli import-motion capture.bvh -o pack\clips\out.bclip --emit-manifest pack\manifest.toml`). *(Offline tool — passes clips cleanly to the runtime.)*
- **Live Pose & Spline Composer (`backlot-cli live compose`):** In-game poser workflow (`wired-but-unverified` over Studio IPC `127.0.0.1:7879`) pairing Direct Touch IK grabs with keyframe capture, Catmull-Rom + SLERP scrubbing, and atomic export to `.bclip` + `manifest.toml` + `<clip_id>.composer.json` (`backlot-cli live compose start|keyframe|scrub|export`).
