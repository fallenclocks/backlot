---
title: "Player Troubleshooting"
description: "Common player fixes for launches, F4 menu, antivirus false positives, version.dll conflicts, crashes, and Safe Mode."
---

:::tip[Pack Author or Live QA Tester?]
Looking for `.bclip` / Blender playback issues (`D1`–`D4`), prop offsets (`PROP_REATTACH`), `backlot-cli lint` / `smooth-clip`, or `live smoke` traces? See:
- [Lint, Audit & Pack Troubleshooting](/animators/lint-and-audit-reference/#2-pack-and-qa-troubleshooting)
- [Live QA Guide — Troubleshooting & Logs](/start/live-qa-guide/#6-troubleshooting-and-logs)
:::

---

## Launching & Menu Issues

| Symptom | Likely Cause | Fix |
| :--- | :--- | :--- |
| **Game crashes immediately on launch before the menu appears** | Two mods trying to use `version.dll` (e.g., Lenny's Mod Loader + Backlot), or an outdated loader build. | Check `<GAME_ROOT>\BacklotLoader.log`. Keep only one ASI loader `version.dll`, verify `Backlot.asi` sits in `<GAME_ROOT>\Backlot\Backlot.asi`, and temporarily disable third-party overlays (Discord, GeForce Experience, RivaTuner). |
| **Game exits a few seconds after loading into Story Mode (`0xC0000096`)** | Another overlay hooked graphics (`Present`) first and an older Backlot build conflicted with it. | Update Backlot to the latest build (current builds chain onto existing hooks), or test with external overlays disabled. |
| **Windows Defender deleted or blocked `version.dll` / `Backlot.asi`** | Proxy DLL mod loaders commonly trigger false positives. | Verify your download came from official [GitHub Releases](https://github.com/fallenclocks/backlot/releases), restore the file from Windows Security Protection History, and add `<GAME_ROOT>` to exclusions if needed. |
| **Pressing `F4` does nothing in-game** | Backlot isn't loaded, the safety gate hasn't finished (~3–5 seconds after loading Story Mode), or you installed `BacklotMenu.asi` alone. | Wait 5 seconds in single-player free roam and retry `F4`. Confirm `<GAME_ROOT>\BacklotLoader.log` shows `Backlot.asi` loaded, and make sure you installed full **`Backlot.asi`** (standalone `BacklotMenu.asi` has no live UI hook yet). |
| **Mods don't work in Red Dead Online / GTA Online** | Intentional fail-closed safety gate. | Backlot disables itself permanently whenever Online or anti-cheat is detected. Remove `version.dll` via your mod manager profile before launching Online. |

---

## Installing, Updating & Broken Mods

| Symptom | Likely Cause | Fix |
| :--- | :--- | :--- |
| **A pack or plugin shows `[QUARANTINED]` in `F4 -> Mods & Packs`** | Missing prerequisite mod, version mismatch, duplicate ID, or broken `manifest.toml` / `plugin.toml`. | Open `%LOCALAPPDATA%\Backlot\logs\backlot.log` and search for the mod's name. Install any missing dependency listed there, update both mods, or remove duplicate folders (check you didn't nest `Backlot/packs/Backlot/packs/...`). |
| **My mod installed as `Backlot/packs/Backlot/packs/<mod>/`** | Mod archive already had a `Backlot/` root folder and was extracted inside `Backlot/packs/`. | Move `<mod>/` so the manifest lives at `<GAME_ROOT>/Backlot/packs/<mod>/manifest.toml` (or `<GAME_ROOT>/Backlot/plugins/<mod>/plugin.toml` for plugins). See [Player Guide — Folder Layout](/start/player-guide/#2-installing-backlot--mods). |
| **Two mods want the same hotkey** | Keybind collision between plugins. | Press `F4` -> **Keybinds & Conflicts** and click **Auto-Resolve Conflicts** (or rebind manually). |
| **Custom body cutaway looks missing in RDR2** | Game is running on Vulkan instead of DirectX 12, or custom-body draw is disabled. | Switch RDR2's Graphics API setting to **DirectX 12** and restart. Note that custom bodies currently render as a debug cutaway visualizer only. |
| **NPC memory or outfits didn't persist after restarting the game** | Pre-release `0.1.0-preview` limitation (`offline-only` feature). | Save-file NPC persistence (`*.simstate`) and exact outfit snapshot restore on abort are not wired in-game yet (see [What Works Today](/reference/status/)). |

---

## Crashes & Safe Mode Recovery

1. **Find which mod crashed:** Open the newest `%LOCALAPPDATA%\Backlot\logs\crash_<timestamp>.json` in Notepad and check `"blamed_source"`. Disable or remove that mod's folder under `Backlot/packs/` or `Backlot/plugins/`, or add its ID to `disabled_packs` in `%LOCALAPPDATA%\Backlot\user\overrides.toml`.
2. **Test mods with 50/50 testing:** If `"blamed_source"` is unclear, move half your community mods into a backup folder and launch Story Mode to isolate the culprit.
3. **Exit Safe Mode:** Backlot enters Safe Mode automatically after 3 startup crashes in a row. Turn Safe Mode back off inside **`[F4]` -> Health & Diagnostics** once you remove the bad mod (or delete the Safe Mode flag under `%LOCALAPPDATA%\Backlot\user\`).
4. **Report a bug:** Zip the newest files in `%LOCALAPPDATA%\Backlot\logs\` alongside `<GAME_ROOT>\BacklotLoader.log` and attach them to your GitHub/Nexus bug report. *(See [What Works in the Game Today](/animators/animator-guide/#what-works-in-the-game-today) and [Known Gaps](/contributing/roadmap/#known-gaps) to check if the issue is a known pre-release gap.)*
