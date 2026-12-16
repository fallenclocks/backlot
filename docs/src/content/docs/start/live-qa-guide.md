---
title: "Live QA Guide"
description: "Building Backlot.asi + version.dll for RDR2 Story Mode, backlot-cli live commands, native trace reading, and automated live cycle."
---

How to build and deploy Backlot into **RDR2 Story Mode (`RDR2.exe`)**, drive it from `backlot-cli live`, run the unattended `live cycle` runner, and record verifiable evidence. For reverse-engineering signatures, live struct-diff probing, and the 10-domain RAGE hook map, see the [Discovery Playbook](/contributing/discovery-playbook/).

> **Archived `live cycle` pass:** An unattended `10/10` pass (`5/5` `live smoke` checks, `dx12_readback` screenshot, `boot selftest` 10/10) against retail Steam `RDR2.exe` Story Mode on `2026-12-06` is archived in [`docs-internal/evidence/2026-12-06-rdr2-live-cycle/`](https://github.com/fallenclocks/backlot/tree/main/docs-internal/evidence/2026-12-06-rdr2-live-cycle).
>
> Everything here is **single-player only**. Before confirmation, Backlot limits game access to the script-fiber foothold and safety checks. The proxy loads no ASIs outside `RDR2.exe`. The shim and core also check the executable name independently. Renamed executables, GTA V and GTA VI are unsupported.

---

## 1. Prerequisites, Build and Deploy

### Prerequisites
- **Windows 10/11 (x64)** with **Rust (stable)** and **Visual Studio Build Tools** (*Desktop development with C++* + Windows SDK, required by `crates/backlot-native/build.rs` for `seh_shim.c` and `dx12_overlay_renderer.cpp`).
- **RDR2 Graphics API:** Set RDR2 to **DirectX 12** in in-game Graphics settings (DX12 is required for `live screenshot` readback and custom-body cutaway rendering; Vulkan has overlay-only support without readback/custom bodies).
- **Disable competing overlays while diagnosing:** Temporarily turn off Discord, GeForce Experience, Steam Overlay, or RivaTuner if a build crashes on hook install.
- **DirectRage vs. ScriptHookRDR2:** `Win32Rage9Ops` supports both `ScriptHookRDR2.dll` (classic script fiber) and `DirectRage` (no ScriptHook required; Backlot hooks its own fiber). `ProcessHooksGate` serializes graphics hook installation and teardown across threads on both backends, and `Backlot.asi` acts as a permanent pinned loader shim for the hot-reloadable `BacklotCore.dll` runtime (`#12`, **`live-verified`** `2026-12-07`).

### Check the executable before deployment

The build gate is **wired-but-unverified**. The project owner approved the refusal policy on 15 December 2026. The single bundled approval for `rdr2_testbed` was measured read-only on Steam. Record these fields again after any update.

| Field | Bundled build |
| --- | --- |
| Executable | `RDR2.exe` |
| File version | `1.0.1491.50` |
| PE TimeDateStamp | `1710147886` |
| PE SizeOfImage | `121206272` bytes |
| SHA-256 | `B56C9548F670654A9B73BF25DEF3CD73AF12E269F6E47DBA28A34079ADAF465E` |

```powershell
$exe = 'C:\Program Files (x86)\Steam\steamapps\common\Red Dead Redemption 2\RDR2.exe'
Get-FileHash -Algorithm SHA256 -LiteralPath $exe
(Get-Item -LiteralPath $exe).VersionInfo.FileVersion
```

Matching version and PE fields alone cannot authorize a build. On “unsupported game build”, disable Backlot or restore the last approved installation. Check the logs if no display is available. The proxy, shim, core, runtime table loader and cycle preflight all require approval. Hot reload and rollback also require it. Approval leaves all Story Mode checks in force.

The proxy, shim and core each check the executable. To avoid hashing about 90 MB three times per launch, the first check writes an advisory record to `<GAME_ROOT>\Backlot\build-digest.cache`. A later check reuses its digest only when the path, size, last-write time, PE timestamp and Windows volume and file ID all still match, and only while it holds the executable open read-only. Any mismatch or unreadable record forces a fresh hash. The reused digest must still appear in the bundled or local approvals, so the record alone grants nothing. Delete the file to force a full hash.

For `live reload-core`, pass `--game-root` pointing to the installation containing the approved executable. For `live cycle` through an external launcher, set `--process-name RDR2.exe`. A direct launch must point to the executable in the deployment directory.

#### Local approval after qualification

Only after independently qualifying a new executable, create `<GAME_ROOT>\approved-builds.txt` beside `RDR2.exe`. Save it as UTF-8 without a BOM. Each line contains the exact profile ID, a space and a full 64-digit hexadecimal SHA-256. The following example repeats the bundled approval so it grants no additional access.

```text
rdr2_testbed B56C9548F670654A9B73BF25DEF3CD73AF12E269F6E47DBA28A34079ADAF465E
```

Use the qualified digest for the new entry. Never automatically approve the output of a hash command after a patch. Keep this file under local control, outside mod packs. To withdraw a local approval, close the game, remove its line and restart. No rebuild is required.

### Build and Copy Files (Game Must Be Closed for Initial Install)

Use `--profile dev-fast` for fast local iteration, or `--release` for shipping/cycle runs:

```powershell
cargo build --profile dev-fast -p backlot-asi -p backlot-core -p backlot-loader -p backlot-cli; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
# (Use target\dev-fast\ below, or swap --profile dev-fast for --release -> target\release\)
```

After editing runtime code (`backlot-core`, `backlot-runtime`, `backlot-stage`, etc.), rebuild only `backlot-core` and hot-reload without restarting:

```powershell
cargo build --profile dev-fast -p backlot-core; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
backlot-cli live reload-core --game-root "<GAME_ROOT>" --profile dev-fast
```

| Copy from (`target\dev-fast\` or `target\release\`) | To | Required? |
| :--- | :--- | :--- |
| `backlot_loader.dll` | `<GAME_ROOT>\version.dll` | **Yes** (unless another ASI loader is already loading `<GAME_ROOT>\Backlot\Backlot.asi`) |
| `backlot_asi.dll` | `<GAME_ROOT>\Backlot\Backlot.asi` | **Yes** (permanent pinned shim; game restart required to update) |
| `backlot_core.dll` | `<GAME_ROOT>\Backlot\BacklotCore.dll` | **Yes** (hot-reloadable without restarting the game) |
| Showcase pack, e.g. `showcase\phase1-pocs\tonic-care\packs\backlot.poc.tonic-care` | `<GAME_ROOT>\Backlot\packs\` | Optional |
| Showcase plugin, e.g. `showcase\phase1-pocs\tonic-care\plugins\tonic-care` | `<GAME_ROOT>\Backlot\plugins\` | Optional |

See the [Player Guide](/start/player-guide/#2-installing-backlot--mods) for the full folder layout.

---

## 2. Launch and Wait for the Gate

1. Start **RDR2** and load **Story Mode**.
2. Poll until the snapshot reports `single_player_safe`:

```powershell
cargo run --profile dev-fast -p backlot-cli -- live status
```

The gate needs **30 consecutive clean probes**. Before that, only the script-fiber foothold is installed; the crash handler, graphics hooks, and skeleton hooks arm afterwards.

The following changes are **wired-but-unverified**. The tests use offline hosts.

- All three session probes must explicitly return zero. DirectRage seeds each result with an invalid value. ScriptHook uses `GET_FRAME_COUNT` before each query and accepts zero only if a frame count above one survived initialization in the same return slot. A ScriptHook build that clears or rotates that slot can stay in `Unknown`.
- Null, unresolved, unwritten, invalid or faulting answers reset the streak. A positive answer wins even if another answer is missing. An independent worker tolerates 19 missed beats and expires confirmation on the 20th without a clean probe, about one second at 50 ms per beat. Preparing to unload pauses hook installation while monitoring continues, including after an aborted reload. The hooks forward to the originals after expiry until 30 clean probes restore confirmation.
- Online evidence, a detected anti-cheat module, an unexpected module inspection error or unreadable launch arguments block startup or permanently trip the running process. Reloading `BacklotCore.dll` cannot reset the shim latch. Restart the game in a clean Story Mode session.

If `live status` fails with connection refused, inspect **`<GAME_ROOT>\BacklotLoader.log`** first to verify `version.dll` loaded `Backlot.asi`, and confirm IPC port `7879` is free.

---

## 3. Commands

All commands follow `backlot-cli live <command>` (`--port 7879`, `--format human|json`). Run either `cargo run --profile dev-fast -p backlot-cli -- live ...` or `target\dev-fast\backlot-cli.exe live ...`:

| Command | What it does |
| :--- | :--- |
| `status` | Connection, snapshot summary and recent warnings and errors. |
| `smoke` | Fixed checks: snapshot, a native call, and streaming, playing and stopping an animation (`--dict`, `--clip` to choose which). |
| `screenshot` | One frame to `target/live-screenshots` (`--out-dir`, `--max-width`). |
| `capture --out-dir <dir> [--frames 60] [--fps 15] [--max-width 960]` | A frame sequence. `capture-status` and `capture-stop` manage a capture started with `--no-wait`. |
| `trace [--limit 32]` | The most recent entries of the native trace (Section 4). |
| `key <F2\|F4\|F7\|F8\|F9\|F10\|ESC\|0x..>` | Sends a key press to the runtime's hotkey queue. Use hex (`0x74` for `F5`, `0x7A` for `F11`) for keys without a named alias. |
| `start-scene <scene_id> [--actors <h1,h2>]`, `stop-scene` | Starts or stops a scene without a hotkey. |
| `call-native <NAME_OR_HASH> [args...]` | Calls one game native on the script fiber (`i:` int, `f:` float, `b:` bool, `s:` string). `call-native-batch --call "..."` runs up to 32 in one tick. |
| `skeleton` | Compares the skeleton Backlot reads from memory with the game's bone natives. |
| `reload` | Hot-reloads packs and plugins. |
| `reload-core` | Rebuilds/stages a new `BacklotCore.dll` and hot-reloads the runtime inside the running game without restarting (`Ctrl+Shift+F11` hotkey or `%LOCALAPPDATA%\Backlot\tmp\reload_core.trigger` fallback; rolls back on failure). |
| `direct-touch`, `tether`, `compose` | Drive Direct Touch grabs, XPBD tethers and the Pose Composer. |
| `export-rig-calibration`, `custom-body` | Rig calibration export and the debug custom-body overlay. |
| `cycle` | Unattended build, deploy, launch, check and quit (Section 7). |

Showcase hotkeys (`showcase/phase1-pocs/`):

| Key | Hex for `live key` | Showcase |
| :--- | :--- | :--- |
| `F2` | `F2` (`0x71`) | Freecam (`showcase/phase1-pocs/freecam`) |
| `F5` | `0x74` | Corridor QA (`showcase/phase1-pocs/corridor-qa`) |
| `F7` | `F7` (`0x76`) | Floss emote (`showcase/phase1-pocs/floss-emote`) |
| `F8` | `F8` (`0x77`) | Gameplay sandbox (`showcase/phase1-pocs/gameplay-sandbox`) |
| `F11` | `0x7A` | Tonic care (`showcase/phase1-pocs/tonic-care`) |

---

## 4. Reading the Native Trace

The live backend keeps a short ring of what it asked the game to do. Each entry has a sequence number, the tick, an operation name, a detail string and whether it succeeded.

| Operation | Meaning |
| :--- | :--- |
| `NAV_APPROACH` | An actor was sent walking to its scene anchor. |
| `REQUEST_ANIM_DICT`, `TASK_PLAY_ANIM`, `STOP_ANIM_TASK` | A native animation dictionary was requested, a clip task was issued, or one was stopped. |
| `PROP_ATTACH` | A prop was created and attached. The detail carries the offset, and the radius and length measured from the model. |
| `PROP_REATTACH` | An existing prop was moved in place. This is the engine pushing a prop out of the palm after measuring it (at most 45 mm). |
| `PROP_DETACH` | A prop was detached and released. |
| `HOLD_SETTLE` | A scene actor other than the player stopped moving and was anchored at that position and heading. |
| `HOLD_REPIN` | An anchored actor drifted more than 6 cm or turned more than 12 degrees and was put back. One or two per scene is normal; a steady stream means something else is driving that actor. |
| `CALL_NATIVE` | A native called through `live call-native`. |

Other entries are named after the command they record (`APPLY_GARMENT_ACTION`, `RESTORE_PED_COMPONENTS`, `RESET_ACTOR_CLOTH`, `ADJUST_CASH`, `CR_SKELETON_HOOK`, `SKELETON_REST_ALIGN`, `EXPORT_RIG_CALIBRATION`).

A healthy two-actor prop scene reads, in order: approach, attach, optionally one re-attach, a settle for the non-player actor, and a detach at the end.

---

## 5. What the Game's Natives Cannot Tell You

- **Bone natives report the game's own pose, not Backlot's.** Backlot writes the pose into the skeleton after the game has animated it, so a native that returns a bone position returns the pose from before the override. Do not use one to measure an overridden limb.
- **Attached props do follow the override.** A prop's world position is a usable stand-in for the hand it is attached to.
- **Judge poses from frames (close-up camera pattern):** Use `live capture` alongside a temporary scripted camera or Freecam (`F2`). Toggle Freecam (`backlot-cli live key F2`) or use `call-native` with `CREATE_CAM` / `SET_CAM_COORD` / `POINT_CAM_AT_ENTITY` / `RENDER_SCRIPT_CAMS` and restore with `RENDER_SCRIPT_CAMS false` + `DESTROY_CAM` afterwards:

```powershell
# Example: check live camera/pose status around a close-up, then release scripted cams
backlot-cli live key F2
backlot-cli live capture --out-dir target\live-capture --frames 45 --fps 15
backlot-cli live call-native RENDER_SCRIPT_CAMS b:false b:false i:0 b:true b:false
```

---

## 6. Troubleshooting and Logs

Check logs in this exact order when diagnosing a live session:
1. **`<GAME_ROOT>\BacklotLoader.log`** — Confirms `version.dll` loaded `Backlot.asi` and shows early anti-cheat / loader checks.
2. **`%LOCALAPPDATA%\Backlot\logs\backlot.log`, `backlot_shim.log`, and `crash_*.json`** — Runtime session logs, `#12` shim reload/rollback logs (`backlot_shim.log`), and VEH crash blame (`backlot-cli logs` tails `backlot.log`; `backlot-cli doctor --game-root "<GAME_ROOT>" --bundle support.zip` collects a redacted archive).
3. **Launcher & RDR2 logs** — Rockstar Launcher exit code under `Documents\Rockstar Games\Launcher`; game minidumps under `%LOCALAPPDATA%\Rockstar Games\Red Dead Redemption 2\CrashLogs`.
4. **Hook & overlay crashes:** If the game crashes within seconds of entering Story Mode before any scene starts, test with Discord/Steam/RTSS overlays off, or check [Pack & QA Troubleshooting](/animators/lint-and-audit-reference/#2-pack-and-qa-troubleshooting) and [Player Troubleshooting](/start/troubleshooting/).

---

## 7. Automated `live cycle` & Recording Results

`backlot-cli live cycle` automates **build -> deploy -> launch -> `wait_process` -> `wait_ipc` -> `wait_gate` -> `live smoke` -> `live screenshot` -> forced `quit` (`taskkill /T /F`)** into JSON reports.

### Preparing RDR2 for Unattended `live cycle`
- Turn **Landing Page = Off** inside RDR2's Settings -> Saving and Startup so the game boots straight into **Story Mode** without user input (otherwise `wait_gate` times out at the main menu).
- Keep a dedicated Story Mode autosave/manual save slot you don't mind interrupting during forced quit.

Create `%LOCALAPPDATA%\Backlot\user\live-cycle.toml` (or pass `--config <file.toml>`):

```toml
# Concrete Steam RDR2 Story Mode example (never pass online/multiplayer launch flags)
game_root = "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Red Dead Redemption 2"
launch = ["C:\\Program Files (x86)\\Steam\\steamapps\\firefox\\..\\..\\steam.exe", "-applaunch", "1174180"]
process_name = "RDR2.exe"
settle_sec = 5
```

*(Replace the `launch` path with your real `steam.exe` or Rockstar launcher executable; run `backlot-cli live cycle --dry-run` first to validate your plan without launching anything. See [Discovery Playbook — Section 5](/contributing/discovery-playbook/#5-live-checks-hot-core-reload-12--the-unattended-restart-loop-live-smoke-live-screenshot-live-reload-core-live-cycle) for all flags and report fields.)*

### Recording Verification Evidence
A change is not `live-verified` because someone watched it work. Follow the promotion rules in [`ROADMAP.md` — Status Labels](/contributing/roadmap/#status-labels):
- In `CHANGELOG.md`, end the entry with what ran (`"Offline tests only"`, or `"seen in one live session on <date>"` with exact trace quotes).
- To promote a roadmap row to **`live-verified`**, commit dated evidence (trimmed report, trace, or screenshot) under `docs-internal/evidence/` and cite it on the row.
- Keep GitHub issues requiring in-game checks open until that evidence is committed. Never commit `.cache/` or `target/`.

## Tonic-care evidence contract

**Offline-only.** Run `backlot-cli qa evaluate-live-report report.json --scenario tonic-care --strict --format json` for evidence version 2. Check the exit code and the JSON `ok` field. E0002 indicates bad arguments. E1212 means the observations cannot support a pass. The original ten gates still apply.

The December 8 Gen 21 summary, the old PowerShell collector and preliminary v1 reports are legacy inputs. Use `backlot-cli qa evaluate-live-report report.json --format json` to inspect them. Adding only `--scenario tonic-care` checks the scene name while retaining legacy evaluation. Never upgrade old reports by padding traces, duplicating measurements or filling unknowns with zero.

### Capture one uninterrupted window

Record all attempts, including failures. This profile covers a fixed environment, one attached tonic prop, a giver and a recipient. Begin before contact and continue through release. Preserve both end markers of the original trace window. Use observed poses from the same simulation phase throughout. Do not use a command submitted in the same tick as proof that the pose was applied.

| Input | Required evidence |
| --- | --- |
| Header | Integer `evidence_version` of 2, `scenario` equal to `backlot.poc.tonic-care:tonic_care_feed`, nonblank `session_id` and `game_build` strings, positive integer `scene_id`, `target_raw` and `target_generation`. |
| Attempts | Top-level `sample_count` equals the length of `probe_samples`. Both `dropped_samples` and `stale_samples` must be zero. Require consecutive ticks with at least 11 contacts. Contact means `prop_axial_depth_mm` is at least −5 mm. |
| Trace | `native_trace` has inclusive `start_seq`, `end_seq` and an ordered `entries` array. Require contiguous unsigned `seq`, nondecreasing unsigned `tick`, nonblank trimmed `op`, true `ok`, false `fault` and false `seh_fault`. |
| Join | One `tonic_probe` trace event per attempt, in order. Match the probe's `trace_seq` to the event's `seq`. Both records share `tick`, true `ok` and the header's session, scene, target and generation fields. |
| Rig | Record boolean `skeleton_player.has_forearm_roll_helper` and consistent copies if supplied. List resolved bone names in both skeletons' `facial_roles` arrays. The target requires at least one binding. |
| Each probe | Record finite axial depth, nonnegative `prop_tip_to_mouth_error_mm` and `prop_grip_to_ph_hand_error_mm`, boolean `wrist_clamped`, `elbow_twist_deg`, `terrain_clearance_error_mm` and `facial_max_scale_deviation`. Count distinct active finger bones from both hands in `active_curled_fingers` and list them in `active_finger_bones` (e.g. `SKEL_L_Finger22`). This measures layer activity. Verifying actual curl requires pose data. |

Keep `metrics` for all ten gates. Compute `contact_sample_count`, minimum active finger count, mean grip error, and tip error (mean), mean, nearest-rank p95 and maximum over contacts. Over **all** probes count wrist clamps and negative clearances, and take maximum absolute elbow twist, terrain error and facial scale deviation. Rounding tolerance of 0.005001 in the reported units applies only to summary agreement. The measurements must independently meet the limits.

### Replay a capsule against fixed boxes

Use the world frame in meters. Supply a top-level `geometry` object with a nonblank calibration `source`, `frame` set to `world_m`, positive `radius_m` and 1–32 static `obstacles`. Each box needs a unique positive `id`, three-component `center_world`, positive `half_extents` and a unit `rotation` quaternion in xyzw order (local to world). Keep the player, recipient and attached prop out of the obstacle set. Include every forbidden region. Document the intended support patches and any exclusions with the capture. Moving supports and changing obstacle sets are outside this profile.

- In both geometry and every probe, repeat positive integer `player_raw`, `player_generation`, `prop_raw` and `attachment_seq`. The three raw handles must differ.
- Record each probe's `axis_world_m` as two ordered capsule centerline endpoints. Keep the nonzero length constant within 0.5 mm. Set `pose_tick` and `obstacle_scan_tick` to their actual observation ticks. They must both match the probe tick. Require explicit `coverage_complete` from a provider able to verify the entire set.
- Record `obstacle_clearance_mm` as the minimum signed distance along the axis to any box surface, less the radius, converted to millimeters. The evaluator recomputes it and checks agreement within 0.005001 mm. It rejects contact with a forbidden box, including tangency, and unresolved sweeps. Each interval assumes linear motion of corresponding endpoints and constant radius. Curved motion, rotating rigid-body arcs and rendered mesh clearance require separate evidence.

The legacy PowerShell collector cannot produce this report. A scan timestamp dates an attempt. The evaluator checks internal consistency. It cannot authenticate a recording, verify unobserved frames outside its window or certify that a proxy represents the visible mesh.

**Obstacle observations** · The native scanner is **wired-but-unverified**. `WorldPerceptionSnapshot.obstacle_scan_evidence` keeps the original sweep and top-probe counts alongside `obstacle_scan_tick` when boxes are cached. The counts distinguish hits, confirmed misses, failures, degraded queries such as a ray substituted for a sweep, unsupported requests, budget skips and unknown outcomes. Truncation records omitted actors or obstacle candidates. Per-tick terrain probes are separate.

Even successful directional sweeps leave gaps. `strict_obstacles_at(tick)` requires the snapshot and scan to match that tick and a provider to independently verify the complete fixed set. It rejects missing, empty, malformed or count-mismatched sets. The ordinary scanner never promotes a sweep to verified coverage.

### Capture a surveyed set and an attached prop

The opt-in IPC provider is **wired-but-unverified**. Its tests are **offline-only**. Use it only in a controlled scene where an independent survey identifies every forbidden object and establishes the expected count. Save the survey, intended support patches, exclusions and model-local capsule calibration with the recording. The provider verifies each listed object. It cannot discover omitted scenery, prove that a model box matches the visible mesh or certify that a survey is complete.

1. Wait for `single_player_safe` and a playing scene. Use `get_live_telemetry` leases to identify the scene instance, node, roles and both actor handles including generations. Confirm the player with `get_live_snapshot`. The zero-based `contact_index` indexes the node's semantic `contacts` array. The source must be the player and the selected corridor must match the named target socket.
2. Send one JSON line to Studio IPC on localhost (default port 7879). The following example uses **synthetic** handles, model hashes and dimensions. Replace them with your survey and calibration. Use meters relative to the native model pivot for the ordered centerline endpoints. Use 1–32 distinct unattached objects and a window of 1–3600 ticks.

```json
{"op":"start_pose_capture","plan":{"session_id":"offline-a","scenario":"backlot.poc.tonic-care:tonic_care_feed","scene_id":1,"node_id":"tonic_feed_loop","contact_index":0,"source_socket":"tonic_vial_tip","target_socket":"mouth_entry","player":{"raw":1,"gen":1},"target":{"raw":2,"gen":1},"prop_model":"p_bottlemedicine01x","calibration_source":"synthetic capsule","axis_local_m":[[0,0,0],[0.125,0,0]],"radius_m":0.02,"coverage_source":"two surveyed mock blocks","expected_boxes":2,"objects":[{"raw":8,"model_hash":88},{"raw":9,"model_hash":99}],"max_ticks":240}}
```

3. Use the returned `capture_id` for reads. Start with `{"op":"read_pose_capture","capture_id":1,"after_seq":0}` and pass each `next_cursor` as the next `after_seq`. Each page contains up to 32 attempts and fits in 64 KiB including the newline. Keep 64-bit IDs and hashes exact. `{"op":"stop_pose_capture","capture_id":1}` stops early and returns the first retained page. Continue from your saved cursor until it reaches `latest_seq`. Starting a new capture replaces the stopped window.

The start acknowledgement reserves a window. The first pre-command snapshot that sees the plan arms it. A request arriving partway through a tick waits for the next snapshot. Once armed, the first attempt counts even if it fails, and missed publications reserve sequence numbers.

Each `after_commands` event has a dedicated `trace_seq`. The solver's `solver_contact` describes the selected contact on that tick. The native reader checks the registered attachment, model and actual parent, reads the object frame and both reference bone positions, then transforms the calibrated endpoints into `axis_world_m`. A bone position alone cannot establish surface contact. The provider re-reads each fixed object's identity, orientation and model bounds every tick. The shared `boxes` retain the first complete observation and its original tick. Subsequent successful attempts require unchanged geometry and carry their own `obstacle_scan_tick`.

Reject a recording if any attempt has a failure, lacks `coverage_complete`, or has mismatched ticks. Check `failed`, `stale`, `gaps` and `dropped` across the entire window. Gaps reserve sequence numbers and count toward drops. Overwriting the oldest of 512 retained attempts also counts as a drop. Losing single-player confirmation stops the window with `safety`. A tick rollback invalidates it.

### Collect and replay a tonic-care v2 report

The CLI and native reader are **wired-but-unverified**. Fixtures and replay checks are **offline-only**.

1. Save just the inner `plan` object from the example above as UTF-8 JSON. Use a unique session ID, the live scene and actor generations, and the complete fixed-box survey. For the stock `tonic_feed_loop` use contact 0, `tonic_vial_tip`, `mouth_entry` and `p_bottlemedicine01x`. Calibrate the capsule from base to tip in model-local meters. Choose `max_ticks` from 13 to 512 to fit the retained history.
2. In confirmed Story Mode, let the player stand idle on the ground for footwear calibration before starting the scene. Leave the IPC slot free. The command starts its own capture during playback. Allow for the initial blend, when the bottle can be attached before the right-arm solver engages. Cover approach, at least 11 contact ticks and release with the bottle attached and the Stage 1 right-arm layer active throughout. Both the first and last probes must have depth below −5 mm. The collector waits for the planned tick limit.
3. Supply the executable version from the tested installation. IPC identifies the adapter and core generation. The operator supplies the build string. Choose a new report path in an existing directory. The default port is 7879 and the default polling timeout is 30,000 ms.

```powershell
$exe = 'C:\Program Files (x86)\Steam\steamapps\common\Red Dead Redemption 2\RDR2.exe'
$build = (Get-Item -LiteralPath $exe).VersionInfo.FileVersion
backlot-cli qa collect-tonic-care plan.json --game-build "$build" --out run-01.json --port 7879 --timeout-ms 30000 --format json
backlot-cli qa evaluate-live-report run-01.json --scenario tonic-care --strict --format json
```

The collector runs strict evaluation on the saved file. The second command repeats that evaluation independently. Check each exit code and JSON `ok`. A failed start can leave a diagnostic file. A failed recording keeps the attempts received under `probe_samples[].observation`. Any `collection_error` invalidates the report. On timeout the collector tries to stop and drain only its own window, checking the core identity, capture ID and plan. If the connection is lost, verify the capture state before starting again.

**Interpreting the measurements**

- The lip midpoint defines the mouth surface. Project the tip relative to that midpoint onto the ordered capsule axis for depth. Contact requires an axis pointing into the hemisphere toward the head. Tip error measures distance from the tip to the allowed 0–65 mm segment along that axis from the mouth. Grip error measures the distance from `PH_R_Hand` to the capsule centerline segment, less the radius, floored at zero. These are proxy measurements.
- Wrist clamp activity comes from the selected Stage 1 right-arm solve before blending. Elbow twist uses the observed forearm local rotation relative to neutral. Finger counts measure active layer writes. Facial scale measures the largest deviation from unity on resolved target facial bones. Terrain error takes the larger absolute difference between the player's ankle-to-ground distances and calibrated heel height. If the synchronous surface probe returns a zero handle, the capture reader queries ground height and normal at the same XY on that tick. It requires a finite height within the two-meter downward segment and an upward normal. A dispatch failure, pending result, miss or participant hit cannot use this fallback. Missing terrain invalidates the rig sample.
- Trace flags use differences in traced native failures, skeleton hook errors and caught structured exceptions across probes. Missing measurements, regressing counters, changes in rig identity and incomplete windows cannot pass. Keep the original survey and calibration with any dated retail evidence.

Run `cargo test -p backlot-native -p backlot-runtime --lib pose_capture` for capture fixtures and `cargo test -p backlot-cli qa_cli::` for replay regressions. Keep the [live capture task](https://github.com/fallenclocks/backlot/issues/42) open until a fresh Story Mode recording, normal exit and cancellation have been verified.
