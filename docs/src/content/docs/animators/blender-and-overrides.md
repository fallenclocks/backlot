---
title: "Blender Pipeline, Overrides & Layers"
description: "Authoring scenes in Blender 4.2+/5.x, conditional [[overrides]], SPID [[distributions]], OAR [[anim_layers]], and Tier 3 motion import."
---

See the [Animator & Pack Creator Guide](/animators/animator-guide/) for `manifest.toml` fundamentals, sockets, and contact profiles, and the [Lint & Audit Reference](/animators/lint-and-audit-reference/) for verification, Studio preview, and error codes.

> **Getting the Blender scripts:** All scripts (`backlot_export.py`, `create_starter_rig.py`, `backlot_body_kit.py`) live in `tools\blender\` inside [the Backlot repository](https://github.com/fallenclocks/backlot/tree/main/tools/blender). Download a ZIP from [GitHub Releases](https://github.com/fallenclocks/backlot/releases) (or clone the repo) before installing into Blender.

---

## 1. Offline-First Blender 4.2+ / 5.x Authoring Pipeline

Author scenes visually in **Blender 4.2+ / 5.x** (tested on **Blender 5.3.0**) using `tools/blender/backlot_export.py` and the canonical `rage9_biped_v1` rig documented in [Blender Rig & Export Spec](/animators/blender-rig-spec/).

> **New to Blender? Quick UI Primer**
> - **Installing a `.py` add-on (Blender 4.2+ / 5.x):** Open **Edit -> Preferences -> Add-ons**, click the **`▾`** dropdown arrow in the top-right corner of the window, choose **Install from Disk...**, pick `tools\blender\backlot_export.py`, and ensure **Backlot Scene Pack Exporter** is checked.
> - **Opening the `N`-Panel (Sidebar):** Hover your mouse over the 3D Viewport and press **`N`** (or click the small **`<`** arrow near the top-right corner of the 3D Viewport). Click the **`Backlot`** vertical tab on the side of that panel to open **Backlot Scene Pack**.
> - **Three Blender concepts Backlot uses:**
>   1. **Armature (`rage9_biped_v1`)**: the skeleton you pose and animate. Select it and switch the top-left mode menu from **Object Mode** to **Pose Mode** (`Ctrl+Tab`) to move bones and insert keyframes (`I`).
>   2. **Empties (`SOCKET_*`, `IKPIN_*`)**: non-rendering 3D helper markers used for sockets, corridor openings, and IK contact pins.
>   3. **Timeline Markers**: small named flags on the bottom Timeline bar marking scene **Nodes**, **Action Windows**, and **Event Keyframes**.

### Step-by-Step Offline Workflow (`N-Panel -> Backlot`)

1. **Install the Add-on & Spawn an Offline Starter Rig:**
   - Install `tools\blender\backlot_export.py` using the steps above, then open **3D Viewport -> Sidebar (`N`) -> Backlot**.
   - To start completely offline with no running game, generate the starter rig `.blend` first, then open it in Blender (**File -> Open**):
     ```powershell
     blender --background --python tools\blender\create_starter_rig.py -- --out .\starter_rig.blend
     ```
     This builds a ready-to-animate `rage9_biped_v1` armature (`-Y` forward, `+Z` up, `1.0` m scale, `30` fps) with pre-wired `SOCKET_chest_center`, `SOCKET_oral_cavity`, and `SOCKET_pelvic_probe` empties and a sample `<node:wave_hello:standing->standing:loop>` timeline marker.
   - *(Optional, when iterating against a live game session: click **Pull Live Calibration (IPC)** to connect over `127.0.0.1:7879` or load an exported `rig_calibration.json` to sync exact live bone rest frames.)*

![Backlot Scene Pack N-Panel alongside the starter rage9_biped_v1 rig](../../../assets/blender/blender-addon-panel.png)

   The **Backlot Scene Pack** sidebar is organized top-to-bottom into three boxes:
   - **`1. Authoring Tools (1-Click)`**: rig setup, IK/FK control generation, corridor gizmos, external retargeting, pins/sockets/SDFs, and timeline node/event markers.
   - **`2. Export & Live Studio`**: sets your output folder (`Dir`), runs **Preflight Check (1-Click)**, exports `.bclip` + `manifest.toml`, pushes hot-reloads to a live session (`127.0.0.1:7879`), or opens **Preview in Backlot Studio**.
   - **`3. Scene Summary`**: live counter showing detected actor roles, node count, IK pins / sockets / windows / keyframes, FPS (`30`), and unit scale (`1.00m`).

2. **Animate with Layered IK/FK Controls (`CTRL_*`) or Retarget External Clips:**
   - **Layered IK/FK Control Rig (`CTRL_*`):** Click **Build IK/FK Control Rig** to generate a non-destructive animator control layer over the 62-bone deform rig so you pose with IK hands/feet, elbow/knee pole targets, and spine/head FK while exports sample the deform bones.
   - **1-Click External Rig Retarget & Bake (`Retarget & Bake (FBX/BVH/Rigify/DAZ)` / `Quick-Pack FBX/BVH (1-Click)`):** Import **Rigify, Mixamo, DAZ, Cascadeur, Rokoko, or generic `.fbx`/`.bvh`** clips straight onto `rage9_biped_v1` with automatic Y-up/cm normalization, loop detection, and foot-lock markers.
3. **Author Scene Markers, Pins & Sockets:**
   - Click **Show Corridor Gizmos** to preview corridor curves, elliptical openings, keep-out planes, and landmarks directly in the 3D Viewport.
   - Use **Add Contact Pin** to lock a limb (such as `right_hand`) onto a bone or socket with keyed ramp weights (`IKPIN_*`), and **Setup Actor Role**, **Add Mesh Socket**, **Bake Local SDF**, **Set Contact Anchor**, **Mark Node**, **Add Action Window**, and **Add Event Keyframe** as needed.

![Layered CTRL_* IK/FK control rig and IKPIN_* contact pin in Blender](../../../assets/blender/blender-control-rig-and-pins.png)

   After clicking **Build IK/FK Control Rig** and **Add Contact Pin**, Blender adds `CTRL_*` bone handles around the limbs/torso and places an `IKPIN_*` gizmo sphere at the pinned contact target while updating **`IK Pins: 1`** in **`3. Scene Summary`**.

4. **Preflight Check, Export & Preview in Live Studio:**
   - Run **Preflight Check (1-Click)** (`backlot.preflight_check`) to verify scale, FPS, rig completeness, `.bsdf` checksums, loop seams, and `< 1 mm` / `< 0.5 deg` parity.
   - Click **Export & Lint Pack** to write `.bclip` tracks (rotation-only core spine/limbs/fingers with preserved local translations on `SKEL_Pelvis` + facial/aux bones), `manifest.toml`, and `rig_export_report.json` to your chosen **`Dir`**.
   - Click **Preview in Backlot Studio** (`http://127.0.0.1:7878`) to inspect the exported pack offline, or **Push & Live Hot-Reload (IPC)** to push to a running RDR2 QA session (`127.0.0.1:7879`) and pull `.backlot_studio_nudges.json` tweaks back via **Import Studio Nudges**.

#### Which Button Do I Click?

| Goal | Sidebar (`N`) -> Backlot Button | What It Creates / Does |
| :--- | :--- | :--- |
| Tag an armature as `initiator` or `target` | **Setup Actor Role** | Sets `backlot_role` custom property so the exporter knows which actor plays which role |
| Pose limbs without fighting deform bones | **Build IK/FK Control Rig** | Adds `CTRL_*` IK hand/foot, pole, and spine/head controls over `rage9_biped_v1` |
| Convert a Mixamo / Rigify / DAZ `.fbx` or `.bvh` | **Retarget & Bake (FBX/BVH/Rigify/DAZ)** | Retargets external clips to `rage9_biped_v1` with unit/axis normalization |
| Lock a hand or foot to another actor's surface | **Add Contact Pin** | Spawns a keyed `IKPIN_*` Empty linking a limb to a bone/socket |
| Add a contact or anatomical anchor | **Add Mesh Socket** | Spawns a `SOCKET_*` Empty exported into `manifest.toml` |
| Mark start/end of a looping or transition node | **Mark Node** / **Add Action Window** | Inserts Timeline markers exported as `[[nodes]]` and action windows |
| Validate before leaving Blender | **Preflight Check (1-Click)** | Checks `30` fps, `1.00m` scale, required bones, seams, and parity |
| Build `.bclip` + `manifest.toml` on disk | **Export & Lint Pack** | Writes the pack to **`Dir`** and runs `backlot-cli lint` if available |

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
