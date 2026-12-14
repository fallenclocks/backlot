# Backlot Blender Tooling (`tools/blender/`)

Python add-ons and headless CLI utilities for authoring Backlot animations, starter rigs, custom bodies, `.bclip` clips, and `.bsdf` SDF volumes in **Blender 4.2+ / 5.x** (tested on **Blender 5.3.0**).

## Script Index

| Script | Mode | Purpose |
| :--- | :--- | :--- |
| `handoff_study.py` | Background Blender | Generates and verifies the seated handoff target tracks for #38. |
| `backlot_export.py` | Blender N-panel add-on & CLI | Exports `manifest.toml`, `.bclip` v1 keyframes, `.bsdf` SDFs, IK pins, markers, and FBX/BVH retargets (`N-Panel -> Backlot`). |
| `create_starter_rig.py` | Headless Blender CLI | Generates a clean `rage9_biped_v1` starter rig `.blend` (`-Y` forward, `+Z` up, `1.0m` scale, `30 fps`) with pre-wired sockets. |
| `backlot_body_kit.py` | Blender N-panel add-on, library & pure-Python CLI | Authors Tier 1 46-bone rigs, 4-bone/vertex weights, 3-orifice `.bmesh` meshes, `.bsdf` SDFs, and `body_profile.toml` packs (`N-Panel -> Backlot Body Kit`). |
| [`import_skyrim_body.py`](skyrim-body.md) | Offline Python and NumPy | Imports one Skyrim SE skinned shape with XP32 pivot checks and explicit TRI or OSD morph mappings. |
| `build_studio_custom_bodies.py` | Blender CLI (`CC0 Human Base Meshes v1.4.1`) | Builds high-resolution custom studio character `.bmesh` / `.blend` assets with ray-occluded mouth bags, septum clearance guards, and offscreen OpenGL QA renders. |
| `test_backlot_body_kit.py` | Offline `unittest` suite | Tests 15 morphs, 8 materials, rectovaginal septum clearance, `.bmesh`/`.bsdf` binary roundtrips, and tamper guards. |

---

## Handoff reference scene

From a checkout, run this in a fresh background process. Choose a new output path. Omit `--save` for verification only.

```sh
blender --background --factory-startup --python-exit-code 1 --python tools/blender/handoff_study.py -- --self-test --save seated-cup-handoff.blend
```

Scrub the timeline in solid mode with material colors. Blue represents the standing giver, green the seated recipient, and orange the cup. These are blocking references and editable grip targets. There are no character rigs, calculated joint angles, surface guarantees, or runtime pack in this study.

At 30 fps the recipient joins at frames 52 and 60. All three targets track a single cup through frame 72. The recipient sets it on the table at 156 and releases after 165. The self-test evaluates the actual Blender object matrices, injects three faults into the generated scene, requires the correct failures, restores the original keys and rechecks every frame. The 1 mm grip and table tolerances and 40 mm per-frame jump limit only apply to this fixture. Use these target trajectories as a reference for the future shared Rust solver.

## 1. Scene Pack Exporter (`backlot_export.py` & `create_starter_rig.py`)

### Installation (Blender GUI)
1. Open Blender **Edit → Preferences → Add-ons → Install from Disk...**
2. Select `tools\blender\backlot_export.py` and enable **Backlot Scene Pack Exporter**.
3. Follow the [Blender Rig Spec](https://backlot-docs.clocks.workers.dev/animators/blender-rig-spec/) (`rage9_biped_v1` bone naming, `z_up_rh` / `-Y` / `1.0m` scale, and `IKPIN_*` empties).

### Generate a Starter Rig & Run Headless Demo (Windows PowerShell)

```powershell
# Generate an offline starter rig .blend
blender --background --python tools\blender\create_starter_rig.py -- --out .\out\starter_rig.blend

# Headless demo export -> lint -> clip inspect (no Blender install needed)
python tools\blender\backlot_export.py --demo-export .\out\blender-demo --lint; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo run -p backlot-cli -- inspect-clip .\out\blender-demo\clips\pin_enter_initiator.bclip --time 0.5 --format json
```

---

## 2. Tier 1 Custom Body Kit (`backlot_body_kit.py`)

### Installation (Blender GUI)
1. Open Blender **Edit → Preferences → Add-ons → Install from Disk...**
2. Select `tools\blender\backlot_body_kit.py` and enable **Backlot Tier 1 Body Kit**.
3. Open **View3D → Sidebar (`N`) → Backlot Body Kit** for 1-click operators (**Build Tier 1 Rig**, **Build Tier 1 Test Mannequin**, **Bind Tier 1 Weights**, **Export Tier 1 Body Pack**).

### Headless Blender 5.3 & Pure-Python CLI Tests (Windows PowerShell)

```powershell
# Inside Blender (full 8 materials, UVMap & 15 live Shape Keys)
& "C:\Program Files\Blender Foundation\Blender 5.3\blender.exe" --background `
  --python tools\blender\backlot_body_kit.py -- `
  --build-test-pack .\out\tier1_body_pack --variant dual --save-blend .\out\tier1_body_pack\tier1_mannequin.blend

# Pure-Python headless build & unit tests (no Blender required)
python tools\blender\backlot_body_kit.py --build-test-pack .\out\tier1_body_pack --variant dual; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
python tools\blender\test_backlot_body_kit.py
```
