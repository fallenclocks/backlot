---
title: "Packaging & Publishing Your Mod"
description: "Package, conflict-check, and distribute Backlot animation packs and Lua/C++/Rust plugins for Nexus Mods, MO2, and Vortex."
---

Every Backlot animation pack and plugin installs into `<GAME_ROOT>/Backlot/packs/<mod_id>/` or `<GAME_ROOT>/Backlot/plugins/<mod_id>/` so players can enable, disable, or uninstall mods in Vortex or MO2 without overwriting game files.

---

## 1. Before You Package

<details>
<summary>Pre-flight checks by mod type</summary>

* **Animation & Override Packs (`manifest.toml`):**
  ```powershell
  backlot-cli lint .\my-pack\manifest.toml --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  backlot-cli audit .\my-pack --matrix full --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  backlot-cli sim --packs-dir .\mods --ticks 120 --format json
  ```
* **Lua 5.4 Plugins (`plugin.toml` + `plugin.lua`):**
  ```powershell
  backlot-cli sim-plugin .\my-plugin --ticks 60 --format human; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  backlot-cli conformance .\my-plugin\plugin.lua --format json
  ```
* **Native C++17 / Rust Plugins (`plugin.toml` + `<name>.dll`):**
  1. Compile in `Release` (`sample_plugin.dll`).
  2. Copy the built `.dll` next to `plugin.toml` (matching `entry = "<name>.dll"`).
  3. Run conformance:
  ```powershell
  backlot-cli conformance .\my-plugin\my_plugin.dll --format json
  ```

</details>

---

## 2. Generate a Nexus Mods / MO2 / Vortex ZIP (`backlot-cli package`)

`backlot-cli package` works for **both** `manifest.toml` packs and `plugin.toml` plugins (passing `--pack` for either directory):

```powershell
backlot-cli package --pack .\mods\acme.my-mod --out .\dist --zip
```

This creates `<OUT>/<mod_id>-v<version>.zip` and `<OUT>/<mod_id>/` with the canonical folder structure:

```text
<mod_id>-v<version>.zip
├── Backlot/
│   ├── packs/<mod_id>/      # (for animation / override / body packs)
│   │   ├── manifest.toml
│   │   ├── clips/*.bclip
│   │   └── sdfs/*.bsdf
│   └── plugins/<mod_id>/    # (for Lua / C++ / Rust plugins)
│       ├── plugin.toml
│       ├── menu.toml        # optional pause menu & hotkeys
│       └── plugin.lua       # or <entry>.dll
├── fomod/
│   ├── info.xml
│   └── ModuleConfig.xml
└── NEXUS_INSTALL_MANIFEST.json
```

:::tip[Don't ship build artifacts or Backlot itself]
- Never bundle `Backlot.asi`, `version.dll`, or Backlot core files inside your mod archive — list Backlot as a required mod so players stay compatible across updates.
- For C++/Rust plugins, verify your final `.zip` contains only `plugin.toml`, optional `menu.toml`/assets, and your Release `.dll` (exclude intermediate `src/`, `build/`, or `target/` folders before uploading).
:::

---

## 3. Declare Dependencies Instead of Copying Assets

* **Packs (`manifest.toml`):** Declare `[dependencies]` with SemVer ranges (e.g. `"acme.grappling-core" = "^1.0.0"`) and write `[[overrides]]` to tweak another pack cleanly without duplicating `.bclip` files.
* **Plugins (`plugin.toml`):** Declare `dependencies = ["acme.core-mod"]` so Backlot loads prerequisites first. If another plugin fails or is missing, Backlot quarantines only your mod and warns the player cleanly.

---

## 4. Check Multi-Mod Conflicts Across a Modlist

Before uploading or testing inside a larger modlist, run conflict detection against a staging `Backlot/packs` directory:

```powershell
backlot-cli package --check-conflicts "<GAME_ROOT>\Backlot\packs"
```

This verifies deterministic load order, SemVer dependency satisfaction (`E0913`), unique `[pack].id` (`E0910`), scene ID collisions (`W0911`), and clean `[sockets]` / `[[overrides]]` layering (`I0912`).
