# Backlot Blender Exporter (`tools/blender/backlot_export.py`)

Blender 4.x / 5.x add-on and headless CLI exporter for `rage9_biped_v1` armatures, `.bclip` binary keyframes (`BCLP` v1), IK pins, timeline markers, and `manifest.toml` packs.

## Installation (Blender GUI)

1. Open Blender **Edit → Preferences → Add-ons → Install from Disk...**
2. Select `tools/blender/backlot_export.py` and enable **Backlot Scene Pack Exporter**.
3. Follow [docs/src/content/docs/animators/blender-rig-spec.md](../../docs/src/content/docs/animators/blender-rig-spec.md) for armature naming (`22` canonical `rage9_biped_v1` bones), `z_up_rh` / `-Y` / `1.0m` unit scale, and `IKPIN_*` empties.

## Headless Demo & Validation (No Blender Required)

```bash
python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-blender-demo --lint
cargo run -p backlot-cli -- inspect-clip /tmp/backlot-blender-demo/clips/pin_enter_initiator.bclip --time 0.5 --format json
```

---

# Backlot 1-Click Tier 1 Body Kit (`tools/blender/backlot_body_kit.py`)

Dual-mode pure-Python library/CLI and Blender 4.x / 5.3 add-on for authoring Tier 1 soft-tissue & anatomical corridor body packs (`rage9_biped_v1` + 24 canonical helper bones, smooth C2 Wendland 4-bone skinning weights, `.bsdf` v1 binary local SDF grids, and shared-base-body `body_profile.toml` manifests).

## Installation (Blender GUI)

1. Open Blender **Edit → Preferences → Add-ons → Install from Disk...**
2. Select `tools/blender/backlot_body_kit.py` and enable **Backlot Tier 1 Body Kit**.
3. Open **View3D → Sidebar (`N`) → Backlot Body Kit** for 1-click operators:
   - **Build Tier 1 Rig (46 Bones)** — creates the 22 `rage9_biped_v1` core bones plus 24 standardized Tier 1 helper bones (`FACIAL_*` oral/cheek/jaw/throat, `AUX_chest_*`/`AUX_belly_*`, `AUX_glute_*`/`AUX_pelvis_anterior`, receiving corridor ring `AUX_pelvis_orifice_*` + `AUX_pelvis_canal_01/02`, and 3-segment probe chain `AUX_genital_01..03`).
   - **Build Tier 1 Test Mannequin** — builds a smooth anatomical mannequin (`dual`, `receiver`, or `initiator` variant) with real recessed oral & pelvic corridors and optional 3-segment probe geometry, auto-bound to the rig.
   - **1-Click Bind Tier 1 Weights (Max 4)** — transfers smooth C2 Wendland capsule-falloff weights strictly normalized to RAGE's 4-bone/vertex limit (`sum(w) == 1.0`, zero unweighted vertices).
   - **1-Click Export Tier 1 Body Pack** — auto-measures directional `metrics_mm`, bakes binary `sdfs/head_oral.bsdf` (`SKEL_Head`) and `sdfs/pelvis_corridor.bsdf` (`SKEL_Pelvis`), and writes a complete lint-clean `body_profile.toml` including `[body_swap]` for shared-base-body NPC component swapping.

## Headless Blender 5.3 Execution

```powershell
& "C:\Program Files\Blender Foundation\Blender 5.3\blender.exe" --background `
  --python tools\blender\backlot_body_kit.py -- `
  --build-test-pack out\tier1_body_pack `
  --variant dual `
  --save-blend out\tier1_body_pack\tier1_mannequin.blend
```

## Pure-Python CLI & Unit Tests (No Blender Required)

```bash
python tools/blender/backlot_body_kit.py --build-test-pack /tmp/tier1_body_pack --variant dual
python -m unittest -v tools/blender/test_backlot_body_kit.py
```
