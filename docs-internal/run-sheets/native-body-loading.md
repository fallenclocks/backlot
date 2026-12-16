# Run sheets: native body loading in retail RDR2

**wired-but-unverified.** Session B has been run once. Sessions A and C have not. Each sheet says what to launch, what to press, what to capture and what decides the result. A person runs them by hand. Nothing here deploys, launches or presses a key for you.

Background is in [native-body-lifecycle.md](../native-body-lifecycle.md) and [asset-loading-research.md](../asset-loading-research.md).

## Rules for every session

- Story Mode only, retail build **1.0.1491.50**, DirectX 12, a spare save. If the build differs, stop and record the build.
- The only thing added to the game is Backlot's own RDR2 adapter, deployed the usual way from [the live QA guide](../../docs/src/content/docs/start/live-qa-guide.md). No other loader, no archive edit, no replaced stock file, no mod folder from another tool.
- Do nothing in F4 until `backlot-cli live status` shows the safety gate confirmed (30 consecutive clean probes).
- If the gate trips, stop. Do not press restore or cleanup rows. Quit the game from its own menu and record the session as tripped.
- Game files, converted RSC8, YDD and YTD assets, traces and unredacted logs stay on the machine. Only sanitized log lines and screenshots go under `docs-internal/evidence/<date>-native-body-<session>/`. Read every line before copying it, because `native_body` lines carry a ten-character set id and `body_fit` lines can carry fit names.
- Use an original test package only (the checker sleeve from [sleeve-control.md](../sleeve-control.md)). Keep it and anything from the local reference folder out of Git.

What to send back after any session: the build number, the session letter, the sanitized `native_body` and `native_mesh` lines from `%LOCALAPPDATA%\Backlot\logs\backlot.log`, the screenshots named below, and whether the gate confirmed or tripped.

## Session A: off switch and vanilla fallback

Ready to run once this change is deployed. About 15 minutes, two launches. It needs no publication route, because it checks that native loading does nothing harmful.

### A1. Off (default)

1. Make sure `%LOCALAPPDATA%\Backlot\user\native-bodies.toml` does not exist.
2. Launch Story Mode, load the spare save, stand on open ground, wait for the gate to confirm.
3. Open **F4**, go to **Bodies**, press **Check outfits** and take screenshot `a1-before.png`.
4. Press **Check mesh assets**. Expected toast: `Native bodies are off`.
5. Press **Apply player mesh**. Expected: the row shows `Native bodies are off` and the player does not change.
6. Press **Check outfits** again and take screenshot `a1-after.png`.
7. Quit from the game menu.

Pass when both toasts match, the two **Check outfits** results are identical, and the log has no `native_body` line for this launch.

### A2. On, with nothing publishable

1. Create `%LOCALAPPDATA%\Backlot\user\native-bodies.toml` with the single line `enabled = true`.
2. Stage one original package on the host. This writes only under the Backlot user folder:

   ```powershell
   cargo run --offline --profile dev-fast -p backlot-runtime --example prepare_body_startup -- --user $env:BACKLOT_TEST_USER --native $env:BACKLOT_RSC8_BODIES --stage
   ```

3. Launch Story Mode, load the spare save, stand on open ground with one idle adult NPC within 8 m, wait for the gate to confirm.
4. **F4**, **Bodies**, cycle **Next fit** to the staged package, press **Check outfits**, screenshot `a2-before.png`.
5. Press **Apply player mesh**. Expected: the row shows `First use queued`, then within about ten seconds a `Native body` toast and the same row both show a reason, and the log has a `native_body` line `Vanilla body kept` with that reason. The reason should be `No qualified publication route`, `Drawable and registry unproven` or `Texture controls inconclusive`.
6. Press **Check outfits**, screenshot `a2-after.png`. Take one normal screenshot of the player and the NPC, `a2-actors.png`.
7. Press **Restore player mesh**. Expected: no change and no error.
8. Quit from the game menu. Delete `native-bodies.toml`.
9. Launch once more without the file and confirm A1 step 4 still says `Native bodies are off`.

Pass when the player and the NPC look unchanged, the two **Check outfits** results are identical, the log shows `Body set / Host staged` followed by `Body set not registered` or `Vanilla body kept` with a reason, there is no `Actor / Binding` line, and there is no crash or SEH fault. Any `Unresolved` line is a failure. Record the frame-time readout before and after step 5 if the overlay shows one.

A pass moves "off switch and fallback" to **live-verified**. It says nothing about loading a body.

## Session B: file opens and the gate on one clock

**Run on 2026-12-15.** Result: no route through the startup catalog (see the findings note). Kept here so it can be repeated after a game update. One launch, about 15 minutes. It was needed because the offline review on 2026-12-15 could not decide publication feasibility: the three recordings available carry neither Backlot's gate confirmation nor file opens (see [native-body-findings.md](../native-body-findings.md)).

Purpose: learn whether the game still opens or discovers archive and catalog files after Backlot's gate confirms Story Mode, or whether all of that ends during startup.

Nothing is added to the game. The recording is made by Windows itself, outside the game process, with Windows Performance Recorder. No package is staged and native loading stays off.

1. Make sure `%LOCALAPPDATA%\Backlot\user\native-bodies.toml` does not exist.
2. Open PowerShell as administrator. Run `wpr -profiles` and confirm the list has a file I/O profile (shown as `FileIO`, "File I/O activity").
3. Start recording to a file:

   ```powershell
   wpr -start FileIO -filemode
   ```

4. Launch Story Mode the usual way, load the spare save and stand on open ground.
5. Wait until `backlot-cli live status` shows the gate confirmed. Note the wall-clock time.
6. Stand idle for two minutes. Then walk for one minute, open **F4** once and close it.
7. Quit from the game menu.
8. Stop recording into an existing private folder outside every repository (set `BACKLOT_PRIVATE_EVIDENCE` to its parent):

   ```powershell
   wpr -stop $env:BACKLOT_PRIVATE_EVIDENCE\session-b\b1.etl
   ```

9. Keep `%LOCALAPPDATA%\Backlot\logs\backlot.log` from this launch beside it.

The recording lists file paths for every program on the PC, so it never leaves the machine and never enters Git. The review reads it in place and reports times and counts only.

What the review extracts, all relative to the start of `RDR2.exe`: the first frame if visible, the DirectRage foothold and the probe-30 confirmation from `backlot.log` (its lines carry wall-clock milliseconds), and for `RDR2.exe` every new file open and every folder listing, grouped as game archives, catalog and manifest files, and everything else.

What decides it:

- **No route through the startup catalog** if the last new open or folder listing of an archive or catalog file comes before confirmation and none follows in the three minutes after. Reads from archives that were already open do not count, because that is ordinary streaming.
- **A window exists** if the game newly opens or lists archive or catalog files after confirmation. Record which group, how many and when. That becomes the thing to test with one original resource in a follow-up launch.
- **Inconclusive** if the gate did not confirm, the build differs, or the log and the recording do not overlap.

This session cannot show a route by itself. It can close the startup route under the gate rule, or point at the window worth testing.

## Session C: texture, drawable, one actor, repeatability

**Blocked** until a publication route is named. Each gate stops the session at its first failure.

| Gate | Do | Pass |
| --- | --- | --- |
| Texture consumption | Register the checker dictionary through the named route. | The game reports the new owner and entry, the stock control is known, the absent control is missing. Zero actor writes in the log. |
| Drawable and metadata | Add one sleeve drawable and its records. | The game reports the drawable. Zero actor writes. An unselected actor is unchanged. |
| One actor | **Apply player mesh** with the sleeve. | The checker sleeve is visible on the player, head and outfit unchanged, a same-model bystander unchanged, log shows `Native body verified`, then **Restore player mesh** returns the exact earlier **Check outfits** result. |
| Repeatability | Apply and restore ten times, then quit and relaunch clean. | Ten clean cycles, frame-time spike within 1.4 ms at p95, no residue in the clean relaunch. |

Evidence per gate goes in the findings note with the date and build.
