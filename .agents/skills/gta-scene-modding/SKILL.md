---
name: gta-scene-modding
description: Author, lint, audit, simulate, and conformance-test drop-in `manifest.toml` animation packs and C-ABI v0.12 / Lua 5.4 plugins for Backlot.
---

# Backlot — Authoring Skill

Use this guide when creating or debugging drop-in animation packs (`/packs/<pack>/manifest.toml`), `[[distributions]]` / `[[anim_layers]]`, `menu.toml`, or native C-ABI v0.12 / Lua 5.4 plugins (`/plugins/`) for Backlot. See [docs/llms.txt](../../../docs/llms.txt) for the full AI agent index and [docs/src/content/docs/contributing/discovery-playbook.md](../../../docs/src/content/docs/contributing/discovery-playbook.md) for RAGE 8/9 discovery workflows.

## 1. Fast Iteration & Machine-Readable CLI Workflow

Always pass `--format json` on `backlot-cli` subcommands for structured error codes, exact field paths, and fix hints:

```sh
# Validate manifest.toml pack(s) & audit multi-build IK contact geometry
cargo run -p backlot-cli -- lint templates/sample-anim-pack --format json
cargo run -p backlot-cli -- audit templates/sample-anim-pack --matrix fast --format json

# Probe 5'0" vs 6'5" height-delta Two-Bone IK & export a 2D sagittal SVG
cargo run -p backlot-cli -- ik-probe --preset 6ft5-to-5ft0 --svg /tmp/ik.svg --format json

# Run deterministic headless simulation + save atomic sidecar JSON
cargo run -p backlot-cli -- sim --seed 42 --ticks 180 --out-trace /tmp/a.trace.jsonl --out-save /tmp/slot.simstate --format json

# Regression-diff two simulation traces & inspect sidecars / .bclip files
cargo run -p backlot-cli -- diff /tmp/a.trace.jsonl /tmp/b.trace.jsonl --format json
cargo run -p backlot-cli -- inspect-save /tmp/slot.simstate --format json
cargo run -p backlot-cli -- inspect-clip path/to/clip.bclip --time 0.5 --format json

# Verify C-ABI v0.12 + Lua 5.4 sandbox conformance & run offline PE discovery
cargo run -p backlot-cli -- conformance templates/sample-plugin-lua/plugin.lua --format json
cargo run -p backlot-cli -- addresslib path/to/offsets.bin --format json
cargo run -p backlot-cli -- auto-sig path/to/dump.bin 0x123450 --symbol target_fn --format json
cargo run -p backlot-cli -- dump-anchors path/to/dump.bin --base 0x7ff700000000 --domains all --format json
```

## 2. Authoring `manifest.toml` Packs (`schemas/manifest.schema.json`)
- `schema_version = 1`, dot-namespaced `pack.id`, SemVer `pack.version`.
- A pack may define any combination of `[[scenes]]`, `[[overrides]]`, `[[distributions]]` (SPID-style entity tagging), and `[[anim_layers]]` (OAR-style nested `and`/`or`/`not` conditional animation layers).
- Use `coordinate_space = "z_up_rh"`, `forward_axis = "-Y"`, `unit_scale = 1.0` for Blender exports (`tools/blender/backlot_export.py`).
- Define reusable `[bone_masks.<name>]` (`override` or `additive`) with `preserve_cloth_hair = true`.
- Keep all `ik_pins.weight_curve` timestamps monotonically non-decreasing within `[0.0, duration_sec]`.

## 3. Authoring Plugins (C++17, Rust, Lua 5.4)
- **Schemas:** Validate `plugin.toml` against `schemas/plugin.schema.json` and optional `menu.toml` against `schemas/menu.schema.json`.
- **Native C-ABI v0.12 (`include/plugin_sdk.h`, `include/backlot_sdk.hpp`, `backlot-plugin-abi`):** Export `plugin_query_info` and `plugin_init` (and optional `plugin_shutdown`). Never unwind across `extern "C"`. Use `resolve_address_id`, `resolve_native_hash`, `register_hotkey`, sync RPC (`export_rpc`/`call_export`), 1-line `play_clip`, mutable pre-resolution hooks, and v0.9–v0.12 scene/corridor/garment/body-surface APIs via the 39-fn vtable.
- **Lua 5.4 Sandbox (`templates/sample-plugin-lua/plugin.lua`):** Event-driven across all 27 `HookKind` callbacks (`on_scene_start` .. `on_world_event`, including tiered `on_tick_sim` 20 Hz, opt-in `on_frame`, and mutable combat/event hooks), with `93` `host.*` functions (including `log`, `supports`, `export`/`call_export`/`has_export`, `play_clip`/`stop_clip`/`is_playing_clip`, `register_native_prompt`, `remove_prompt`, `set_prompt_state`, `get_menu_toggle`/`get_menu_slider`/`get_menu_choice`, `inject_game_event`, `set_scene_phase_warp`, `get_contact_telemetry`, `set_spring_bone_scale`, `set_garment_state`, `get_garment_state`, `acquire_lease`, `propose_consequence`, `set_lethal_interception`, `set_pacified`, `promote_actor_vip`, `set_game_timer`, `register_hotkey`, `get_wearables`, `get_police_bolo`, `trace_anim_layers`). `io`, `os`, `package`, `debug`, `dofile`, `loadfile`, `pcall`, `__gc`, and `__close` are blocked; return `"handled"` or `"pass_through"` (`"allow"`/`"modify"`/`"cancel"` for mutable hooks).
- **Body & Wardrobe Overrides (Zero-Code):** See `docs/src/content/docs/animators/body-wardrobe-override-guide.md` for `[[body_proxies]]`, `[[garment_rules]]`, and 4,136-byte `.bsdf` local SDF baking.
