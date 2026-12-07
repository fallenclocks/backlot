---
title: "Your First Mod in 5 Minutes"
description: "Scaffold, test offline, hot-reload, and profile your first Backlot animation pack or plugin in 5 minutes."
---

Build, test offline, hot-reload, and profile your first **Backlot** mod with zero boilerplate.

---

## 1. Editor Setup (Autocomplete & Schema Validation)

Open this repository (or a scaffolded `lua-plugin`) in **VS Code** — the workspace presets in [`.luarc.json`](https://github.com/fallenclocks/backlot/blob/main/.luarc.json) and [`.vscode/settings.json`](https://github.com/fallenclocks/backlot/blob/main/.vscode/settings.json) automatically enable:

- **Lua 5.4 IntelliSense (`sumneko.lua`):** Reads [`types/backlot.lua`](https://github.com/fallenclocks/backlot/blob/main/types/backlot.lua) for full `host.*` autocomplete and type checking.
- **TOML Validation (`tamasfe.even-better-toml`):** Validates `manifest.toml`, `plugin.toml`, `menu.toml`, and `body_profile.toml` inline against [the 5 JSON Schemas](/reference/ai-and-schemas/).

---

## 2. Scaffold a New Mod

Pick any of the five starter templates:

```bash
# Lua 5.4 gameplay/behavior plugin
cargo run -p backlot-cli -- new lua-plugin acme.my-first-mod --dir ./mods

# Animation pack (manifest.toml + starter 2-actor scene)
cargo run -p backlot-cli -- new anim-pack acme.starter-anims --dir ./mods

# Conditional override / wardrobe pack
cargo run -p backlot-cli -- new override-pack acme.starter-overrides --dir ./mods

# Native C++17 or Rust cdylib plugin (C-ABI v0.12)
cargo run -p backlot-cli -- new cpp-plugin acme.native-cpp --dir ./mods
cargo run -p backlot-cli -- new rust-plugin acme.native-rust --dir ./mods
```

---

## 3. Test Offline Without Launching the Game

### Lua & Native Plugins (`sim-plugin`)

Run your plugin inside an isolated `RuntimeHost<MockBridge>` harness (2 seeded actors, simulated ticks, hook profiler, and menu inspection):

```bash
cargo run -p backlot-cli -- sim-plugin ./mods/acme.my-first-mod --ticks 60
```

### Packs (`lint --fix` & `sim`)

Lint manifests with source-span highlights and optional deterministic autofixes (creates a `.bak` backup):

```bash
cargo run -p backlot-cli -- lint ./mods/acme.starter-anims/manifest.toml --fix
cargo run -p backlot-cli -- sim --pack ./mods/acme.starter-anims/manifest.toml --ticks 120
```

---

## 4. Watch, Hot-Reload & Live Telemetry (`watch` + `studio`)

Auto-lint `.toml`/`.lua` edits and push instant hot-reloads to a running game (`127.0.0.1:7879`):

```bash
cargo run -p backlot-cli -- watch ./mods
```

Launch the 100% offline **Backlot Live Studio** web UI to inspect **Profiler**, **Logs**, and **Streaming** (`animDict` refcounts, VFS mounts, pool hints) live:

```bash
cargo run -p backlot-cli -- studio --packs-dir ./mods
```

---

## 5. In-Game Hotkeys & Developer Tools

| Hotkey / Command | Feature |
| :--- | :--- |
| **`F4`** | Open/close Pause Menu drawer (`/` to search, mouse click + scroll wheel, XInput gamepad D-Pad/A/B/LB/RB, plus built-in **Mods & Packs**, **Keybinds & Conflicts**, and **Health & Diagnostics** tabs) |
| **`F9`** | Toggle **Creator Overlay** (Play/Pause, Step Frame, Speed, Phase Warp, Nudges, Physics sliders, Wireframes, Save & Hot-Reload) |
| **`F10`** (or console `perf` / `resmon`) | Toggle live DX12 **`resmon` Perf HUD** (frame budget %, subsystem `us` breakdown, top plugins by EMA/Max time) |

---

## 6. Fast Triage (`logs`, `doctor --bundle`, `safe-mode`)

For symptoms and their fixes see [Troubleshooting](/start/troubleshooting/). To run a build in the game and read what it did, see the [Live QA Guide](/start/live-qa-guide/).

```bash
# Tail live IPC logs or offline backlot.log / BacklotLoader.log
cargo run -p backlot-cli -- logs --game-root "<GAME_DIR>" --level WARN

# Create a redacted support ZIP bundle (exits non-zero if boot_selftest failed)
cargo run -p backlot-cli -- doctor --game-root "<GAME_DIR>" --bundle support.zip

# Manage crash-loop Safe Mode and O(log N) binary-search mod bisection
cargo run -p backlot-cli -- safe-mode bisect-start --game-root "<GAME_DIR>"
```

---

## 7. Import Motion, Compose Live & Package for Nexus/MO2

```bash
# Convert BVH or SMPL pose JSON directly to `.bclip` + lint-clean manifest.toml
backlot-cli import-motion walk.bvh -o mods/acme.walk/clips/walk.bclip --emit-manifest mods/acme.walk/manifest.toml

# Capture live keyframes & scrub splines over Studio IPC (`127.0.0.1:7879`)
backlot-cli live compose start --clip-id duet --fps 30
backlot-cli live compose keyframe --time 0.0
backlot-cli live compose export --out-dir ./dist/duet-pack

# Build a ready-to-upload Nexus / MO2 / Vortex ZIP + check USVFS conflicts
backlot-cli package --pack ./mods/acme.walk --out ./dist --zip
backlot-cli package --check-conflicts "<GAME_DIR>/Backlot/packs"
```