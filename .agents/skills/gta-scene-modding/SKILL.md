---
name: gta-scene-modding
description: Author, lint, simulate, and conformance-test drop-in `manifest.toml` animation packs and C-ABI v0.6 / Lua 5.4 plugins for Backlot.
---

# Backlot — Authoring Skill

Use this guide when creating or debugging drop-in animation packs (`/packs/<pack>/manifest.toml`), `[[distributions]]` / `[[anim_layers]]`, `menu.toml`, or native C-ABI v0.6 / Lua 5.4 plugins (`/plugins/`) for Backlot. See [docs/llms.txt](../../../docs/llms.txt) for the full AI agent index.

## 1. Fast Iteration & Machine-Readable CLI Workflow

Always pass `--format json` on `backlot-cli` subcommands for structured error codes, exact field paths, and fix hints:

```sh
# Validate manifest.toml pack(s) (schema, SemVer, graph reachability, distributions, anim_layers)
cargo run -p backlot-cli -- lint templates/sample-anim-pack --format json

# Probe 5'0" vs 6'5" height-delta Two-Bone IK & export a 2D sagittal SVG
cargo run -p backlot-cli -- ik-probe --preset 6ft5-to-5ft0 --svg /tmp/ik.svg --format json

# Run deterministic headless simulation + save atomic sidecar JSON
cargo run -p backlot-cli -- sim --seed 42 --ticks 180 --out-trace /tmp/a.trace.jsonl --out-save /tmp/slot.simstate --format json

# Regression-diff two simulation traces & inspect sidecars / .bclip files
cargo run -p backlot-cli -- diff /tmp/a.trace.jsonl /tmp/b.trace.jsonl --format json
cargo run -p backlot-cli -- inspect-save /tmp/slot.simstate --format json
cargo run -p backlot-cli -- inspect-clip path/to/clip.bclip --time 0.5 --format json

# Verify C-ABI v0.6 + Lua 5.4 sandbox conformance & AddressLib/Crossmap integrity
cargo run -p backlot-cli -- conformance templates/sample-plugin-lua/plugin.lua --format json
cargo run -p backlot-cli -- addresslib path/to/offsets.bin --format json
```

## 2. Authoring `manifest.toml` Packs (`schemas/manifest.schema.json`)
- `schema_version = 1`, dot-namespaced `pack.id`, SemVer `pack.version`.
- A pack may define any combination of `[[scenes]]`, `[[overrides]]`, `[[distributions]]` (SPID-style entity tagging), and `[[anim_layers]]` (OAR-style nested `and`/`or`/`not` conditional animation layers).
- Use `coordinate_space = "z_up_rh"`, `forward_axis = "-Y"`, `unit_scale = 1.0` for Blender exports (`tools/blender/backlot_export.py`).
- Define reusable `[bone_masks.<name>]` (`override` or `additive`) with `preserve_cloth_hair = true`.
- Keep all `ik_pins.weight_curve` timestamps monotonically non-decreasing within `[0.0, duration_sec]`.

## 3. Authoring Plugins (C++17, Rust, C#, Lua 5.4)
- **Schemas:** Validate `plugin.toml` against `schemas/plugin.schema.json` and optional `menu.toml` against `schemas/menu.schema.json`.
- **Native C-ABI v0.8 (`include/plugin_sdk.h`, `include/backlot_sdk.hpp`, `include/BacklotSdk.cs`, `backlot-plugin-abi`):** Export `plugin_query_info` and `plugin_init` (and optional `plugin_shutdown`). Never unwind across `extern "C"`. Use `resolve_address_id`, `resolve_native_hash`, `register_hotkey`, and v0.8 scene/corridor/garment APIs via the v0.8 vtable.
- **Lua 5.4 Sandbox (`templates/sample-plugin-lua/plugin.lua`):** Event-driven across all 19 `HookKind` callbacks (`on_scene_start` .. `on_approach_failed`, including tiered `on_tick_sim` 20 Hz and opt-in `on_frame`), with 50 `host.*` functions (including `set_scene_phase_warp`, `get_contact_telemetry`, `set_spring_bone_scale`, `set_garment_state`, `get_garment_state`, `acquire_lease`, `propose_consequence`, `set_lethal_interception`, `set_pacified`, `promote_actor_vip`, `set_game_timer`, `register_hotkey`, `get_wearables`, `get_police_bolo`, `trace_anim_layers`). `io`, `os`, `package`, `debug`, `dofile`, `loadfile`, `pcall`, `__gc`, and `__close` are blocked; return `"handled"` or `"pass_through"`.
- **Body & Wardrobe Overrides (Zero-Code):** See `docs/body-wardrobe-override-guide.md` for `[[body_proxies]]`, `[[garment_rules]]`, and 4,136-byte `.bsdf` local SDF baking.
