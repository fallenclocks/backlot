# Backlot Blender Exporter (`tools/blender/backlot_export.py`)

Blender 4.x / 5.x add-on and headless CLI exporter for `rage9_biped_v1` armatures, `.bclip` binary keyframes (`BCLP` v1), IK pins, timeline markers, and `manifest.toml` packs.

## Installation (Blender GUI)

1. Open Blender **Edit → Preferences → Add-ons → Install from Disk...**
2. Select `tools/blender/backlot_export.py` and enable **Backlot Scene Pack Exporter**.
3. Follow [docs/BLENDER_RIG_SPEC.md](../../docs/BLENDER_RIG_SPEC.md) for armature naming (`22` canonical `rage9_biped_v1` bones), `z_up_rh` / `-Y` / `1.0m` unit scale, and `IKPIN_*` empties.

## Headless Demo & Validation (No Blender Required)

```bash
python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-blender-demo --lint
cargo run -p backlot-cli -- inspect-clip /tmp/backlot-blender-demo/clips/pin_enter_initiator.bclip --time 0.5 --format json
```
