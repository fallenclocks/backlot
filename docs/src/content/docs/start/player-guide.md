---
title: "Backlot Player Guide"
description: "Installing Backlot, folder layout, Vortex & MO2 tips, non-destructive overrides.toml, single-player safety, and clean uninstall."
---

:::caution[Pre-Release Status — Can I Play With This Today?]
Backlot **`0.1.0-preview`** includes offline tools and an early **Red Dead Redemption 2 Story Mode** testbed. Only `RDR2.exe` can load the runtime. GTA V and GTA VI are unsupported.
- The safety gate changes are **wired-but-unverified**. There is no turnkey Nexus Mods player release zip yet.
- **How to get a build today:** Watch [GitHub Releases](https://github.com/fallenclocks/backlot/releases) for preview `.zip` drops, or follow the [Live QA Guide](/start/live-qa-guide/) if you are comfortable building from source for RDR2 Story Mode.
- **What is not active in-game yet:** Per-save NPC memory persistence (`*.simstate` sidecars + rolling backups), automatic pre-scene outfit restoration on abort, and standalone `BacklotMenu.asi` rendering are still `offline-only` today (see [What Works Today](/reference/status/)).
:::

**Backlot** is a single-player framework you install once so other people's animation packs, custom-body profiles, gameplay plugins, and in-game pause menus work together without editing game archives (similar to **SKSE + Address Library + SkyUI** for Skyrim).

---

## 1. Requirements & Choosing a Module

### Prerequisites
- **OS:** Windows 10 / 11 (64-bit).
- **Game:** Red Dead Redemption 2 Story Mode only. Backlot ships with approval for one Steam build of `RDR2.exe` (1.0.1491.50). The file must have its original name and match an approved SHA-256. Two installations showing the same version can have different file contents.
- **Graphics API:** **DirectX 12** recommended (debug custom-body cutaway visuals only render on DX12 today, not Vulkan).
- **Antivirus note:** Because mod loaders use a proxy `version.dll` to load `.asi` mods, Windows Defender or third-party antivirus software may flag it as a false positive. Download only from official [GitHub Releases](https://github.com/fallenclocks/backlot/releases) (verify `SHA256SUMS.txt`) and add an exclusion if needed.

### If you see “unsupported game build”

Disable Backlot or restore the last approved installation before launching again. If the game just updated, leave Backlot disabled until the new build has been qualified. The proxy skips all ASIs when it cannot read or approve the game executable. Check the logs if no message appears on screen.

This check is **wired-but-unverified**. The project owner approved the refusal policy on 15 December 2026.

### Full `Backlot.asi` vs. Standalone `BacklotMenu.asi`

| Module | What It Includes | Best For |
| :--- | :--- | :--- |
| **`Backlot.asi`** *(Full Runtime)* | Complete animation & scene engine, NPC memory & simulation, Lua/C++/Rust plugin host, `[F4]` Pause Menu & hotkeys. | Players installing animation packs, Living-World mods, and gameplay plugins. |
| **`BacklotMenu.asi`** *(Menu API Only)* | Lightweight C menu API (`backlot-menu` only). **Note:** Today `BacklotMenu.asi` exports the C menu API only and installs no render or input hook on its own — use **`Backlot.asi`** to see the `[F4]` menu in-game. | Future lightweight menu-only mod setups. |

---

## 2. Installing Backlot & Mods

### Option A — Vortex (`Backlot-AllInOne-FOMOD.zip`, when published)
1. Download **`Backlot-AllInOne-FOMOD.zip`** from [GitHub Releases](https://github.com/fallenclocks/backlot/releases) (or Nexus Mods once public).
2. Drag the archive into **Vortex -> Mods -> Drop File(s)** (or click **Install From File**).
3. In the installer wizard:
   - Keep **Backlot Core Platform** checked.
   - Choose **Install Backlot Proxy Loader (`version.dll`)** unless you already have a working ASI loader / `version.dll` (such as Lenny's Mod Loader's loader — **do not overwrite an existing `version.dll`** without checking compatibility).
4. Click **Enable** and **Deploy Mods** (if Vortex manages only sub-folders, ensure root deployment is enabled or copy `version.dll` into `<GAME_ROOT>/` manually).

### Option B — Mod Organizer 2 (MO2)
1. Install mod packs and plugins normally in MO2: any mod archive structured as `Backlot/packs/<id>/` or `Backlot/plugins/<id>/` maps cleanly inside MO2's virtual filesystem (check **Set as data directory** if MO2 asks).
2. Because `version.dll` and `BacklotLoader.toml` sit directly next to the game `.exe`, either use MO2's **Root Builder** plugin or copy `version.dll`, `BacklotLoader.toml`, and `Backlot/Backlot.asi` manually into `<GAME_ROOT>/`.

### Option C — Manual Installation & Extracting Mod Archives
1. Place **`version.dll`** (or another compatible ASI loader) and optional **`BacklotLoader.toml`** in **`<GAME_ROOT>/`** (the folder containing `RDR2.exe`).
   *(Note: If you use ScriptHook's `dinput8.dll` without Backlot's `version.dll`, check your ASI loader's documentation — some `dinput8.dll` loaders only scan `<GAME_ROOT>/` or `scripts/`, not `<GAME_ROOT>/Backlot/`.)*
2. Place **`Backlot.asi`** and **`BacklotCore.dll`** inside **`<GAME_ROOT>/Backlot/`** (`Backlot.asi` is the pinned loader shim; `BacklotCore.dll` holds the hot-reloadable runtime).
3. Create **`<GAME_ROOT>/Backlot/packs/`** and **`<GAME_ROOT>/Backlot/plugins/`**.
4. **How to extract community mods:**
   - **Packs** have a `manifest.toml` (animations, overrides, body profiles). **Plugins** have a `plugin.toml` or `.lua`/`.dll` (gameplay scripts, hotkeys, HUDs).
   - If a `.zip` contains a top-level **`Backlot/`** folder, extract it directly into **`<GAME_ROOT>/`** (so it lands in `<GAME_ROOT>/Backlot/packs/<mod>/`).
   - If a `.zip` only contains `<mod_name>/manifest.toml` (no `Backlot/` folder), place that folder inside **`<GAME_ROOT>/Backlot/packs/`** (or `plugins/` for `plugin.toml`).

### Expected Folder Layout & Split Storage

Backlot keeps mod files inside your game folder and saves your settings and logs separately under `%LOCALAPPDATA%\Backlot\` so reinstalling a mod never wipes your preferences and Windows OneDrive never locks active logs:

```text
<GAME_ROOT>/                             # e.g., ...\Red Dead Redemption 2\
├── version.dll                          # Proxy ASI loader (or your existing loader)
├── BacklotLoader.toml                   # Optional loader configuration
└── Backlot/
    ├── Backlot.asi                      # Pinned permanent shim (owns DllMain + forwarding trampolines)
    ├── BacklotCore.dll                  # Hot-reloadable Backlot runtime core
    ├── packs/                           # Animation, override & body packs
    │   ├── acme.grappling-core/
    │   │   └── manifest.toml
    │   └── acme.combat-overrides/
    │       └── manifest.toml
    ├── plugins/                       # Gameplay mods (Lua scripts or native .dll)
    │   └── acme.my-plugin/
    │       ├── plugin.toml
    │       ├── menu.toml                # Optional Pause Menu settings & hotkeys
    │       └── plugin.lua
    └── assets/                          # Optional shared pack assets

%LOCALAPPDATA%\Backlot\
├── user\                                # Your overrides, keybinds & UI settings
│   ├── overrides.toml
│   └── menu_settings.json
├── saves\                               # Planned sidecar save folder (offline-only today)
├── cache\                               # Cached game offset tables
└── logs\                                # backlot.log, crash_<ts>.json & crash_<ts>.dmp
```

### First Launch Verification
1. Launch **Single-Player Story Mode** and load into free roam.
2. Wait for the single-player check to confirm Story Mode. It requires 30 consecutive clean probes.
3. Press **`F4`** to open the Backlot Pause Menu drawer. You should see built-in tabs (**Mods & Packs**, **Keybinds & Conflicts**, **Health & Diagnostics**) alongside any installed mod tabs.

---

## 3. Non-Destructive Customization (`overrides.toml`)

For everyday toggling, you can enable/disable packs and fix hotkey conflicts right inside the **`[F4]` -> Mods & Packs** menu. If you want fine-grained control without editing any creator's `manifest.toml` (which gets overwritten on updates), edit:

`%LOCALAPPDATA%\Backlot\user\overrides.toml`

| Key | Type | Purpose |
| :--- | :--- | :--- |
| `disabled_packs` | `string[]` | Pack IDs (`id` inside the pack's `manifest.toml`) to disable without deleting files. |
| `disabled_scenes` | `string[]` | Specific `<pack_id>:<scene_id>` scenes to skip while keeping the rest of the pack on. |
| `override_priority_deltas` | `table<string, int>` | Signed priority tweaks keyed by `<pack_id>:<override_id>` (open the mod's `manifest.toml` to copy the exact `id` strings) to break ties between two override mods. |
| `plugin_config` | `table<string, table>` | Per-plugin settings (matching `[plugin_config."<plugin_id>"]`) preserved across mod updates. |

```toml
# Disable an entire pack without deleting its folder
disabled_packs = [
  "acme.experimental-pack",
]

# Turn off one scene inside an active pack
disabled_scenes = [
  "acme.grappling-core:cqc_wall_pin",
]

# Flip priority between two competing override packs
[override_priority_deltas]
"acme.combat-overrides:low_stamina_wall_pin" = 25
"other.combat-tweaks:low_stamina_wall_pin" = -10

# Per-plugin user settings
[plugin_config."acme.stamina-mod"]
enable_hud_meter = true
fatigue_multiplier = 1.25
```

---

## 4. Per-Pack Quarantine (Broken Mods Don't Crash Everything)

If a pack or plugin is broken, outdated, or missing a required dependency:

1. Backlot isolates only that broken mod (and any mod that depends on it) — healthy mods keep loading in deterministic order.
2. You will see a **`[QUARANTINED]`** badge in **`[F4]` -> Mods & Packs** along with the reason in `%LOCALAPPDATA%\Backlot\logs\backlot.log`.
3. Look for missing dependencies (`E0220` — install the required mod listed in the log), version mismatches (`E0221` — update the outdated mod), or duplicate IDs (`E0223` — remove the duplicate copy).

---

## 5. Single-Player Safety Gate & Clean Teardown

### Going Online / Anti-Cheat Warning
:::caution[Never Leave `version.dll` in Your Game Folder When Playing Online]
Backlot includes an internal **Single-Player Safety Gate**, **but anti-cheat systems inspect game directories before any mod runs.** Before launching Red Dead Online or GTA Online, **always** switch to a clean Vortex/MO2 profile or move `version.dll` out of `<GAME_ROOT>/`.
:::

### How the Single-Player Safety Gate Works (Fail-Closed)
The latest safety checks are **wired-but-unverified**. They have offline test coverage.

- **Unknown** is the startup state. Missing or invalid session answers return Backlot to this state. ScriptHook must show that the game wrote a fresh answer. If its return buffer cannot establish that, mods stay paused.
- **Confirmed** requires 30 consecutive clean probes. A separate monitor tolerates 19 missed beats and withdraws confirmation on the 20th, about one second at 50 ms per beat. It keeps checking even if a reload is cancelled. Hooks pass through to the game until confirmation returns.
- **Tripped** lasts until the game exits. Online activity, anti-cheat detection, a module inspection error or unreadable launch arguments block startup or stop Backlot from making further game calls. Reloading the core cannot clear a trip.

### Clean Teardown & Save Safety
- **Native saves stay untouched:** Backlot never writes to your Rockstar save files. *(Note: Separate per-save NPC memory sidecars in `saves\` and rolling `.simstate.bak*` backups are implemented offline but are not written live yet — NPC memory resets when you exit the game today.)*
- **Clean scene exit:** When a scene ends, aborts, or gets interrupted by combat, Backlot releases AI locks, animations, collisions, and camera overrides. *(Note: exact pre-scene outfit snapshot restoration is still open work, and when the safety gate trips Backlot stops making game calls entirely.)*

---

## 6. Pause Menu (`F4`), Crashes, Safe Mode & Uninstall

### Built-In Pause Menu (`F4`)
Open **F4** and dismiss the Welcome Guide with **Enter** if it appears. Use **Tab** or **Shift+Tab** to switch tabs. The **[** and **]** keys, mouse arrows and **LB/RB** work too. Use **Up/Down** to choose a row, **Enter** or **A** to run a button, and **Left/Right** to adjust values. Press **/** to search.

- **Bodies** lets you apply proportion fits separately to the player and a nearby NPC. The original mesh stays in place. Clothing stays on by default. See [fitting and wardrobe checks](/start/skyrim-preview/) before testing an outfit change.
- **Preview** lets you select an imported scene, swap roles, play or cancel.
- **Inspector & Logs** shows runtime diagnostics.
- **Mods & Packs:** Toggle packs on/off, spot `[QUARANTINED]` / `[DISABLED]` mods, and hot-reload changes.
- **Keybinds & Conflicts:** Resolve overlapping mod hotkeys with one click or reset defaults.
- **Health & Diagnostics:** View startup health checks, toggle the **Perf HUD (`F10`)**, reopen the Welcome Guide, or arm **Safe Mode** for your next launch.

### Crashes & Finding the Blamed Mod
- If the game crashes, Backlot writes a readable report to `%LOCALAPPDATA%\Backlot\logs\crash_<timestamp>.json` (and `.dmp`).
- Open the newest `crash_*.json` file in Notepad and look at **`"blamed_source"`** — it names the mod or module that was active when the crash happened so you can disable that mod in `[F4]` or remove its folder.
- **Automatic Safe Mode:** After **3 crashes in a row on startup**, Backlot boots into **Safe Mode** (skipping all third-party packs and plugins so you can reach Story Mode). Once you've removed the bad mod, turn Safe Mode off in **`[F4]` -> Health & Diagnostics** (or delete the `safe_mode` flag file under `%LOCALAPPDATA%\Backlot\user\`).
- **Check an installation.** Run `backlot-cli doctor --game-root "<GAME_ROOT>"`. Check that `Backlot.asi` and `BacklotCore.dll` come from the same release and sit together in `Backlot/`. The loader hint is advisory if you use another ASI loader. File presence alone cannot establish compatibility. A missing runtime reply leaves session state unknown, even if the game is running.
- **Getting help:** When reporting a bug, zip the recent logs inside `%LOCALAPPDATA%\Backlot\logs\` (plus `<GAME_ROOT>\BacklotLoader.log` if the game crashed before Story Mode) and attach them to your issue. *(If you have `backlot-cli` installed, `backlot-cli doctor --game-root "<GAME_ROOT>" --bundle support.zip` automates this with paths redacted.)*

### Complete Uninstall
Removing Backlot leaves zero edits to your game or story saves:
1. Close the game completely.
2. Delete `<GAME_ROOT>/version.dll` (keep it only if another mod installed its own `version.dll` — in that case only remove Backlot below), `<GAME_ROOT>/BacklotLoader.toml`, and the entire `<GAME_ROOT>/Backlot/` folder. *(Or disable Backlot in Vortex/MO2.)*
3. *(Optional)* Delete `%LOCALAPPDATA%\Backlot\` if you also want to clear your settings and logs.
