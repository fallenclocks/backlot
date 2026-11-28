---
name: gta-scene-modding
description: Author, lint, simulate, and conformance-test drop-in `manifest.toml` animation packs and C-ABI/Lua 5.4 plugins for the GTA Scene & Simulation Framework.
---

# GTA Scene & Simulation Framework — Authoring Skill

Use this guide when creating or debugging drop-in animation packs (`/packs/<pack>/manifest.toml`) or native/Lua plugins (`/plugins/`) for this workspace.

## 1. Fast Iteration & Machine-Readable CLI Workflow

Always pass `--format json` on `backlot-cli` subcommands for structured error codes, exact field paths, and fix hints:

```sh
# Validate a manifest.toml pack (schema, SemVer, graph reachability, IK curves, Blender axes)
cargo run -p backlot-cli -- lint templates/sample-anim-pack --format json

# Probe 5'0" vs 6'5" height-delta Two-Bone IK & export a 2D sagittal SVG
cargo run -p backlot-cli -- ik-probe --preset 6ft5-to-5ft0 --svg /tmp/ik.svg --format json

# Run deterministic headless simulation + save atomic sidecar JSON
cargo run -p backlot-cli -- sim --seed 42 --ticks 180 --out-trace /tmp/a.trace.jsonl --out-save /tmp/slot.simstate --format json

# Regression-diff two simulation traces frame-by-frame
cargo run -p backlot-cli -- diff /tmp/a.trace.jsonl /tmp/b.trace.jsonl --format json

# Inspect and checksum-verify a sidecar NPC memory save
cargo run -p backlot-cli -- inspect-save /tmp/slot.simstate --format json

# Verify ABI + Lua 5.4 sandbox conformance for a plugin
cargo run -p backlot-cli -- conformance templates/sample-plugin-lua/plugin.lua --format json
```

## 2. Authoring `manifest.toml` Packs
- Conform strictly to `schemas/manifest.schema.json` (`schema_version = 1`, dot-namespaced `pack.id`, SemVer `pack.version`).
- Use `coordinate_space = "z_up_rh"`, `forward_axis = "-Y"`, `unit_scale = 1.0` for Blender exports.
- Define reusable `[bone_masks.<name>]` (`override` or `additive`) with `preserve_cloth_hair = true`.
- Keep all `ik_pins.weight_curve` timestamps monotonically non-decreasing within `[0.0, duration_sec]`.

## 3. Authoring Plugins (Rust, C++, C#, Lua 5.4)
- **Native C-ABI (`include/plugin_sdk.h`):** Export `plugin_query_info(GtaPluginInfo* out_info, size_t out_size)` and `plugin_init(const GtaHostApiVTable* host)`. Always check `abi_major` and `struct_size`. Never dereference opaque `uint64_t` handles as pointers.
- **Lua 5.4 Sandbox (`templates/sample-plugin-lua/plugin.lua`):** Strictly event-driven (`on_scene_start`, `on_scene_end`, `on_input_override`, `on_tick_1hz`, `on_l2_prompt`). `io`, `os`, `package`, `debug`, `dofile`, `loadfile` are stripped; memory and instruction budgets are enforced per callback; return `"handled"` to stop propagation or `"pass_through"` to continue.
