---
title: "Your First Mod in 5 Minutes"
description: "Prerequisites, scaffolding, offline testing, hot-reloading, installing, and packaging your first Backlot animation pack or plugin."
---

Build, test offline, hot-reload, and package your first **Backlot** animation pack or plugin.

---

## 0. Getting the Tools

Today (`0.1.0-preview`), mod creators run `backlot-cli` either from a prebuilt binary (watch [GitHub Releases](https://github.com/fallenclocks/backlot/releases)) or from a local clone of the repo with [Rust (stable)](https://rustup.rs/) installed:

```powershell
git clone https://github.com/fallenclocks/backlot.git
cd backlot
# Optional: build backlot-cli once so you can invoke target\release\backlot-cli.exe directly
cargo build --release -p backlot-cli; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
```

*(Commands below use `cargo run -p backlot-cli -- ...` inside the repo root; if you downloaded `backlot-cli.exe` or added `target\release` to `PATH`, replace `cargo run -p backlot-cli --` with `backlot-cli`.)*

---

## 1. Editor Setup (Autocomplete & Schema Validation)

Open this repository (or a scaffolded `lua-plugin`) in **VS Code** — the workspace presets in [`.luarc.json`](https://github.com/fallenclocks/backlot/blob/main/.luarc.json) and [`.vscode/settings.json`](https://github.com/fallenclocks/backlot/blob/main/.vscode/settings.json) automatically enable:

- **Lua 5.4 IntelliSense (`sumneko.lua`):** Reads [`types/backlot.lua`](https://github.com/fallenclocks/backlot/blob/main/types/backlot.lua) for full `host.*` autocomplete and type checking. *(If working outside the repo, copy `types/backlot.lua` into a `types/` folder inside your plugin workspace.)*
- **TOML Validation (`tamasfe.even-better-toml`):** Validates `manifest.toml`, `body_profile.toml`, `plugin.toml`, and `menu.toml` inline against [the 5 JSON Schemas](/reference/ai-and-schemas/).

---

## 2. Scaffold a New Mod

Pick any of the five starter templates (Windows PowerShell 5.1):

```powershell
# Lua 5.4 gameplay/behavior plugin (no compiler needed)
cargo run -p backlot-cli -- new lua-plugin acme.my-first-mod --dir .\mods

# Animation pack (manifest.toml + starter 2-actor scene; Blender scripts live under tools\blender\)
cargo run -p backlot-cli -- new anim-pack acme.starter-anims --dir .\mods

# Conditional override / wardrobe pack
cargo run -p backlot-cli -- new override-pack acme.starter-overrides --dir .\mods

# Native C++17 or Rust cdylib plugin (C-ABI v0.12)
cargo run -p backlot-cli -- new cpp-plugin acme.native-cpp --dir .\mods
cargo run -p backlot-cli -- new rust-plugin acme.native-rust --dir .\mods
```

*(If creating a C++ or Rust plugin outside `.\mods`, point `CMakeLists.txt` / `Cargo.toml` at your local copy of `include/` or `crates/backlot-plugin-abi`.)*

---

## 3. Test Offline Without Launching the Game

### Lua Plugins (`sim-plugin`)

Run your Lua plugin inside Backlot's isolated mock harness (2 seeded actors, simulated ticks, hook profiler, and menu inspection):

```powershell
cargo run -p backlot-cli -- sim-plugin .\mods\acme.my-first-mod --ticks 60
```

### Native C++17 / Rust Plugins (Build -> Stage `.dll` -> `conformance` / `sim-plugin`)

Compile first, copy the built `.dll` next to `plugin.toml` (matching `entry = "<name>.dll"`), then verify:

```powershell
# Example for Rust plugin:
Push-Location .\mods\acme.native-rust; cargo build --release; Pop-Location
Copy-Item .\mods\acme.native-rust\target\release\acme_native_rust.dll .\mods\acme.native-rust\
cargo run -p backlot-cli -- conformance .\mods\acme.native-rust\acme_native_rust.dll --format json
cargo run -p backlot-cli -- sim-plugin .\mods\acme.native-rust --ticks 60
```

### Packs (`lint --fix` & `sim`)

Lint manifests with source-span highlights and optional deterministic autofixes (creates a `.bak` backup):

```powershell
cargo run -p backlot-cli -- lint .\mods\acme.starter-anims\manifest.toml --fix; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo run -p backlot-cli -- sim --pack .\mods\acme.starter-anims\manifest.toml --ticks 120
```

---

## 4. Watch, Hot-Reload & 3D Live Studio (`watch` + `studio`)

Auto-lint `.toml`/`.lua` edits and push instant hot-reloads to a running game (`127.0.0.1:7879`):

```powershell
cargo run -p backlot-cli -- watch .\mods
```

Launch the 100% offline **Backlot Live Studio** web UI (`http://127.0.0.1:7878`) to inspect 22-bone rigs, body-size matrices, **Profiler**, **Logs**, and **Streaming** telemetry live:

```powershell
cargo run -p backlot-cli -- studio --packs-dir .\mods
```

---

## 5. Where to Install Your Mod & Package for Sharing

| Mod Type | Target Install Folder | Required Root File |
| :--- | :--- | :--- |
| **Animation / Override / Body Pack** | `<GAME_ROOT>\Backlot\packs\<mod_id>\` | `manifest.toml` (plus `clips\`, `sdfs\`, `body_profile.toml`) |
| **Lua 5.4 or Native Plugin** | `<GAME_ROOT>\Backlot\plugins\<mod_id>\` | `plugin.toml` + `plugin.lua` or `<entry>.dll` (+ optional `menu.toml`) |

Use `backlot-cli package` to generate a ready-to-upload Nexus Mods / MO2 / Vortex `.zip` for **either** a pack (`manifest.toml`) or a plugin (`plugin.toml`), and check for conflicts across a modlist:

```powershell
# Convert BVH or SMPL JSON to .bclip + lint-clean manifest.toml
cargo run -p backlot-cli -- import-motion walk.bvh -o .\mods\acme.walk\clips\walk.bclip --emit-manifest .\mods\acme.walk\manifest.toml

# Package any pack OR plugin directory into a Nexus/MO2/Vortex ZIP (--pack works for both!)
cargo run -p backlot-cli -- package --pack .\mods\acme.walk --out .\dist --zip
cargo run -p backlot-cli -- package --pack .\mods\acme.my-first-mod --out .\dist --zip

# Verify no ID or dependency conflicts in a packs directory
cargo run -p backlot-cli -- package --check-conflicts "<GAME_ROOT>\Backlot\packs"
```

See **[Packaging & Publishing Your Mod](/start/packaging-your-mod/)** for the full release checklist, and **[Live QA Guide](/start/live-qa-guide/)** for testing live in RDR2 Story Mode (`F4` Pause Menu, `F9` Creator Overlay, `F10` Perf HUD).
