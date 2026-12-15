# Run sheets: native body loading in retail RDR2

**wired-but-unverified.** Nobody has run these sessions yet. Each sheet says what to launch, what to press, what to capture and what decides the result. A person runs them by hand. Nothing here deploys, launches or presses a key for you.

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

## Session B: one matched publication run

**Do not run yet.** The plan asks for this session only if the private traces cannot decide publication feasibility offline. The thread will say so and fill in the capture command before asking for it.

Purpose: decide, on one timeline, whether the game reads one extra original resource through a supported route and returns to baseline without it.

Shape, three launches in one sitting with the same save and the same spot:

1. **Clean.** Story Mode with Backlot, native loading off. Capture from process start to two minutes after gate confirmation.
2. **One resource.** The same, with one original single-entry checker texture dictionary staged on the host and native loading on. Press **Check mesh assets** once after confirmation.
3. **Clean again.** The same as launch 1, with the staged package removed.

What must be captured in every launch, against one monotonic clock: process start, the DirectRage foothold, gate confirmation at probe 30, every file open by the game that names the staged resource, and the result of **Check mesh assets** for the new id, the stock control and the absent control.

What decides it:

- **Route exists** if launch 2 shows a game-side open or lookup of the new resource after gate confirmation, both controls behave (stock known, absent missing), and launch 3 matches launch 1.
- **No route** if the new resource is never opened or known in launch 2 while both controls behave. Record the last event seen before the path stops.
- **Inconclusive** if a control misbehaves in any launch. An inconclusive run does not count either way.

Earlier traces put a candidate writer near 34 seconds and gate confirmation near 66 to 75 seconds, in different runs on different clocks. That ordering is the thing this session would settle, so do not assume it.

## Session C: texture, drawable, one actor, repeatability

**Blocked** until a publication route is named. Each gate stops the session at its first failure.

| Gate | Do | Pass |
| --- | --- | --- |
| Texture consumption | Register the checker dictionary through the named route. | The game reports the new owner and entry, the stock control is known, the absent control is missing. Zero actor writes in the log. |
| Drawable and metadata | Add one sleeve drawable and its records. | The game reports the drawable. Zero actor writes. An unselected actor is unchanged. |
| One actor | **Apply player mesh** with the sleeve. | The checker sleeve is visible on the player, head and outfit unchanged, a same-model bystander unchanged, log shows `Native body verified`, then **Restore player mesh** returns the exact earlier **Check outfits** result. |
| Repeatability | Apply and restore ten times, then quit and relaunch clean. | Ten clean cycles, frame-time spike within 1.4 ms at p95, no residue in the clean relaunch. |

Evidence per gate goes in the findings note with the date and build.
