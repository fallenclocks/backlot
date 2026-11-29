# Backlot Living-World Showcase

Flagship reference mod built **strictly on Backlot's public pack format and Lua 5.4 SDK** (zero internal engine hooks).

## Contents

- `packs/backlot.living-world/manifest.toml` — Multi-role social & encounter scenes with `[scenes.trigger]` (`l2_prompt`, `radial`), posture routing, and `visibility_tags`.
- `plugins/living-world/plugin.toml` & `plugin.lua` — Registers menus, queries nearby actors, reacts to `on_tick_1hz`, `on_scene_start`, `on_witness_alert`, and persists state via `host.set_save_data`.

## Verify Locally

```bash
cargo run -p backlot-cli -- lint showcase/living-world/packs --format json
cargo run -p backlot-cli -- conformance showcase/living-world/plugins/living-world/plugin.lua --format json
cargo run -p backlot-cli -- studio --packs-dir showcase/living-world/packs
```
