---
title: "Backlot Player Guide"
description: "Installing Backlot.asi or standalone BacklotMenu.asi, split storage layout, overrides.toml, and single-player safety gate."
---

This guide covers installing **Backlot** for **Grand Theft Auto VI (PC, Single-Player)**, organizing packs and plugins using the split storage layout, customizing behavior non-destructively with `overrides.toml`, and understanding Backlot's per-pack quarantine and safety guarantees.

---

## 1. Installing Backlot: Full `Backlot.asi` vs. Standalone `BacklotMenu.asi`

Backlot ships in two modular `.asi` configurations so you only install what you need:

| Module | What It Includes | Best For |
| :--- | :--- | :--- |
| **`Backlot.asi`** *(Full Runtime)* | Complete scene & IK engine (`backlot-stage`), ambient NPC simulation (`backlot-cast`), C-ABI/Lua plugin host (`backlot-sdk`), and Pause Menu / settings drawer (`backlot-menu` + auto-saved `menu_settings.json`). | Players running animation packs, Living-World mods, and gameplay plugins. |
| **`BacklotMenu.asi`** *(Standalone Menu)* | Lightweight Pause Menu / MCM settings drawer (`NativeDatabindingMenuBackend` + `InputArbiter`), radial wheel, and interaction prompt host (`backlot-menu` only — zero simulation or Lua dependencies). | Players and modders who **only** want the Pause Menu / settings UI for menu-driven mods. |

### Installing with Vortex (Recommended — "Install From File")
1. Download **`Backlot-AllInOne-FOMOD.zip`** from the GitHub Release (or Nexus Mods once public).
2. In **Vortex**, go to **Mods** and drag **`Backlot-AllInOne-FOMOD.zip`** onto the **"Drop File(s)"** area (or click **Install From File**).
3. In the FOMOD installer wizard:
   - **Runtime Selection:** Keep **Backlot Core Platform (Recommended)** checked.
   - **ASI Proxy Loader:** Choose **Install Backlot Proxy Loader (`version.dll`)** if you don't already have an ASI loader, or **Skip Proxy Loader** if you already use ScriptHook / another loader.
   - **Optional Modules:** Check **Flagship Living World Showcase** to include the sample encounters and chronicle.
4. Click **Enable** and **Deploy Mods** in Vortex, then launch **Single-Player Story Mode**.

### Manual Installation Steps
1. Place `Backlot.asi` (or `BacklotMenu.asi`) in your `<GAME_ROOT>/Backlot/` folder alongside a compatible ASI loader or Backlot's proxy loader (`version.dll` + optional `BacklotLoader.toml` in `<GAME_ROOT>/`).
2. Create (or extract mod archives into) `<GAME_ROOT>/Backlot/packs/` and `<GAME_ROOT>/Backlot/plugins/`.
3. Launch **Single-Player Story Mode**.

:::note
**Using Both Together:** If you already have `BacklotMenu.asi` installed and later add `Backlot.asi`, `Backlot.asi` automatically detects the already-loaded `BacklotMenu.asi` at runtime and attaches to it rather than spawning a duplicate menu host.
:::

---

## 2. Canonical Split Folder Layout

Backlot separates **portable mod files** (installed in your game directory) from **persistent player data** (stored in `%LOCALAPPDATA%\Backlot`):

```text
<GTA6_ROOT>/
├── version.dll                          # Proxy loader (or another ASI loader)
├── BacklotLoader.toml                   # Optional loader allow/deny & AC config
└── Backlot/
    ├── Backlot.asi                      # Full runtime (or BacklotMenu.asi for menu-only)
    ├── packs/                           # Drop-in animation & override packs (1-click extract)
    │   ├── acme.grappling-core/
    │   │   └── manifest.toml
    │   └── acme.combat-overrides/
    │       └── manifest.toml
    ├── plugins/                       # Drop-in C-ABI (.dll) or Lua (.lua) plugins
    │   └── acme.my-plugin/
    │       ├── plugin.toml
    │       ├── menu.toml              # Optional declarative menu & hotkeys
    │       └── plugin.lua
    └── assets/                        # Optional shared pack assets

%LOCALAPPDATA%\Backlot\                # (Linux/macOS fallback: $HOME/.local/share/Backlot)
├── user\                              # User overrides, menu settings & IK alignment nudges
│   ├── overrides.toml
│   └── menu_settings.json
├── saves\                             # Checksummed GTASIM1 JSON sidecars (*.simstate)
├── cache\                             # Cached PE offset tables & AddressLib data
└── logs\                              # Rotating backlot.log, crash_<ts>.json & crash_<ts>.dmp
```

> **Diagnostics & Profiling:** Fatal crashes produce `crash_<timestamp_unix_ms>.json` (with lock-free VEH breadcrumbs, stack frames, and `blamed_source`) plus `.dmp` minidumps. You can inspect live per-plugin hook latency anytime via `backlot-cli profile`.

### Why Split Storage?
- **1-Click Mod Archive Drop-In:** Well-packaged mod `.zip` archives mirror `Backlot/packs/<pack-name>/` and `Backlot/plugins/<plugin-name>/`, so extracting directly into `<GTA6_ROOT>/` works out of the box with manual installs and mod managers.
- **Survives Game & Mod Reinstalls:** Your `overrides.toml`, IK nudges, and `*.simstate` NPC memory sidecars live in `%LOCALAPPDATA%\Backlot\`, so updating or reinstalling packs in `<GTA6_ROOT>/Backlot/` never wipes your settings or save state.
- **Zero OneDrive File Locks:** Avoiding `Documents\` prevents Windows OneDrive sync locks and file-corruption races on active logs and sidecars.
- **Native Saves Untouched:** Backlot never modifies GTA VI's native save files. NPC memory and custom meters are stored in atomic, checksummed JSON sidecars in `%LOCALAPPDATA%\Backlot\saves\` synchronized with your native save slots.

---

## 3. Non-Destructive Customization (`overrides.toml`)

Never edit a creator's `manifest.toml` inside `<GTA6_ROOT>/Backlot/packs/`—your edits will be lost when the pack updates. Instead, customize packs and plugins non-destructively in:

`%LOCALAPPDATA%\Backlot\user\overrides.toml`

### Supported Fields

| Key | Type | Purpose |
| :--- | :--- | :--- |
| `disabled_packs` | `string[]` | List of `pack.id` values to disable completely without deleting files from `Backlot/packs/`. |
| `disabled_scenes` | `string[]` | List of `<pack.id>:<scene_id>` entries to turn off specific scenes while keeping the rest of the pack active. |
| `override_priority_deltas` | `table<string, int>` | Signed priority adjustments keyed by `<pack.id>:<override_id>` (or `<override_id>`) to resolve or flip precedence between competing `[[overrides]]` packs. |
| `plugin_config` | `table<string, table>` | Per-plugin configuration tables (e.g., `[plugin_config."acme.my-plugin"]`) preserved across plugin updates. |

### Example `overrides.toml`

```toml
# Disable an entire pack without removing its folder
disabled_packs = [
  "acme.experimental-pack",
]

# Turn off a specific scene inside an active pack
disabled_scenes = [
  "acme.grappling-core:cqc_wall_pin",
]

# Adjust priority between competing conditional override packs
[override_priority_deltas]
"acme.combat-overrides:low_stamina_wall_pin" = 25
"other.combat-tweaks:low_stamina_wall_pin" = -10

# Per-plugin user settings
[plugin_config."acme.stamina-mod"]
enable_hud_meter = true
fatigue_multiplier = 1.25
```

---

## 4. Per-Pack Quarantine

If you install a broken, outdated, or conflicting pack into `<GTA6_ROOT>/Backlot/packs/`, Backlot does **not** crash the game or disable your entire load order. Instead, `backlot-stage::pack_loader` performs **per-pack quarantine**:

1. **Isolation:** Any pack with a malformed `manifest.toml`, lint error (`E0200`–`E0229`), missing `[dependencies]` requirement (`E0220`), SemVer mismatch (`E0221`), `[conflicts]` collision (`E0222`), duplicate `pack.id` (`E0223`), or dependency cycle (`E0224`) is quarantined along with any packs that depend on it.
2. **Healthy Packs Keep Running:** All remaining valid packs are topologically sorted and loaded normally. Menu toggles, sliders, and hotkey overrides auto-save atomically to `%LOCALAPPDATA%\Backlot\user\menu_settings.json`.
3. **Clear Diagnostics:** Quarantine reasons and exact error codes are logged to `%LOCALAPPDATA%\Backlot\logs\` (and surfaced in the Pause Menu / Backlot Live Studio) so you can see exactly which pack was quarantined and why, or disable it in `overrides.toml`.

---

## 5. Single-Player Safety Gate & Clean Teardown

### Single-Player Safety Gate (Fail-Closed)
Backlot is strictly a **single-player** framework. Its safety gate has three states and treats "cannot tell" as unsafe:

- **Unknown (the starting state).** Only the script-fiber foothold is installed. Backlot asks the game's three session natives each tick and does nothing else: no plugins run, no commands are sent, and the crash handler, graphics hooks and skeleton hooks are not installed.
- **Confirmed.** All three session natives have answered "not online" for 30 consecutive ticks and no anti-cheat module is loaded. Only now are the remaining hooks installed and the runtime started. If a native later stops answering, the gate drops back to Unknown and Backlot pauses until proof is re-established.
- **Tripped.** An Online session or anti-cheat module was seen. This is permanent until the game restarts. Every hook becomes a pass-through on its next call, queued commands are discarded, and Backlot issues **no** native calls, not even to restore actors it had changed.

The Studio/CLI status field `single_player_safe` reports the gate: it is `true` only while the gate is Confirmed.

### Clean Teardown & State Restoration
Whenever a scene finishes, is aborted by combat/ragdoll/wanted escalation, loses an actor to despawn, or transitions across a save/load boundary, Backlot executes a guaranteed cleanup sequence:
- **Outfits & Variations:** Restores each actor's pre-scene wardrobe and props (`final_unclosed_outfits == 0`).
- **Animation Dictionaries:** Releases all scene-retained streaming references via `AnimStreamLedger` (`final_leaked_dicts == 0`).
- **AI & Collisions:** Unlocks ambient ped AI and clears pairwise collision suppression.
- **Camera & IK:** Clears any active spring-arm `SetCinematicCamera` override, IK pins, and Euphoria stiffness overrides.

---

## 6. In-Game Pause Menu (`F4`), Toasts, Safe Mode & Support Bundles

- **Built-in Pause Menu Tabs (`F4`):** Press `F4` (or use mouse click / scroll wheel / XInput D-Pad & A/B/LB/RB) to browse mod menus alongside three built-in Backlot tabs:
  - **Mods & Packs:** Toggle installed packs on/off (persisted in `overrides.toml`), view `[QUARANTINED]` or `[DISABLED]` badges, and trigger hot-reloads.
  - **Keybinds & Conflicts:** Inspect colliding mod keybinds and click **Auto-Resolve Conflicts** or **Reset Keybind Overrides**.
  - **Health & Diagnostics:** View Safe Mode status, `boot_selftest` checks, `.simstate.bak*` recovery state, toggle **Perf HUD (`F10`)**, reopen the **Welcome Guide**, or arm Safe Mode for the next boot.
  - Press `/` inside the `[F4]` drawer to live-filter options cleanly.
- **In-Game Toasts & Rolling Save Recovery:** Self-healing toast alerts notify you on quarantined packs, tripped plugin circuit breakers, hotkey collisions, `AddressLib` build mismatches, and automatic fallback through up to **5 rolling cosave backups** (`.simstate.bak`..`.simstate.bak.5`).
- **Safe Mode, Uninstalling & Redacted Support Bundles:**
  - After 3 consecutive unclean boots, Backlot automatically enters **Safe Mode** cleanly skipping third-party packs and plugins, or manage Safe Mode & O(log N) mod bisection anytime via `backlot-cli safe-mode <status|on|off|bisect-start|bisect-good|bisect-bad>`.
  - Cleanly remove an installed mod with `backlot-cli uninstall <mod_id> --game-root "<GAME_DIR>"`.
  - Generate a privacy-redacted ZIP bundle for bug reports with `backlot-cli doctor --game-root "<GAME_DIR>" --bundle support.zip`.