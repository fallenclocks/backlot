---
title: "Live QA Guide"
description: "Running a Backlot build in RDR2 Story Mode, backlot-cli live commands, native trace reading, and evidence recording."
---

How to run a Backlot build inside RDR2 Story Mode, drive it from the command line, and record what you saw. `backlot-cli live cycle` automates these steps (with an initial `10/10` pass archived in [`docs-internal/evidence/2026-12-06-rdr2-live-cycle/`](https://github.com/fallenclocks/backlot/tree/main/docs-internal/evidence/2026-12-06-rdr2-live-cycle)).

Everything here is **single-player only**. Backlot issues no game call until its safety gate has confirmed a Story Mode session, and a session that looks online trips the gate for the rest of the process.

---

## 1. Build and Deploy

The game must be closed while files are copied.

```powershell
cargo build --release -p backlot-asi
```

| Copy from | To |
| :--- | :--- |
| `target\release\backlot_asi.dll` | `<GAME_ROOT>\Backlot\Backlot.asi` |
| A pack folder, for example `showcase\phase1-pocs\tonic-care\packs\backlot.poc.tonic-care` | `<GAME_ROOT>\Backlot\packs\` |
| A plugin folder, for example `showcase\phase1-pocs\tonic-care\plugins\tonic-care` | `<GAME_ROOT>\Backlot\plugins\` |

The folder layout is described in the [Player Guide](/start/player-guide/).

## 2. Launch and Wait for the Gate

1. Start the game and choose **Story**.
2. Poll until the snapshot reports `single_player_safe`:

```powershell
cargo run --release -p backlot-cli -- live status
```

The gate needs 30 consecutive clean probes. Before that, only the script-fiber foothold is installed; the crash handler, graphics hooks and skeleton hooks arm afterwards. If `status` cannot connect, the runtime is not loaded or the IPC port (default `7879`) is in use.

## 3. Commands

All commands are `backlot-cli live <command>` and accept `--port` and `--format human|json`.

| Command | What it does |
| :--- | :--- |
| `status` | Connection, snapshot summary and recent warnings and errors. |
| `smoke` | Fixed checks: snapshot, a native call, and streaming, playing and stopping an animation (`--dict`, `--clip` to choose which). |
| `screenshot` | One frame to `target/live-screenshots` (`--out-dir`, `--max-width`). |
| `capture --out-dir <dir> [--frames 60] [--fps 15] [--max-width 960]` | A frame sequence. `capture-status` and `capture-stop` manage a capture started with `--no-wait`. |
| `trace [--limit 32]` | The most recent entries of the native trace (Section 4). |
| `key <F2\|F4\|F7\|F8\|F9\|F10\|ESC\|0x..>` | Sends a key press to the runtime's hotkey queue. Any virtual-key code works as hex. |
| `start-scene <scene_id> [--actors <h1,h2>]`, `stop-scene` | Starts or stops a scene without a hotkey. |
| `call-native <NAME_OR_HASH> [args...]` | Calls one game native on the script fiber. Arguments are typed by prefix: `i:` integer, `f:` float, `b:` boolean, `s:` string. `call-native-batch --call "..."` runs up to 32 in one tick. |
| `skeleton` | Compares the skeleton Backlot reads from memory with the game's bone natives. |
| `reload` | Hot-reloads packs and plugins. |
| `direct-touch`, `tether`, `compose` | Drive Direct Touch grabs, XPBD tethers and the Pose Composer. |
| `export-rig-calibration`, `custom-body` | Rig calibration export and the debug custom-body overlay. |
| `cycle` | Unattended build, deploy, launch, check and quit (`10/10` pass archived in `docs-internal/evidence/2026-12-06-rdr2-live-cycle/`). |

The showcase plugins register these hotkeys, which `live key` can send:

| Key | Code | Showcase |
| :--- | :--- | :--- |
| `F2` | `0x71` | Freecam |
| `F5` | `0x74` | Corridor QA |
| `F7` | `0x76` | Floss emote |
| `F8` | `0x77` | Gameplay sandbox |
| `F11` | `0x7A` | Tonic care |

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

## 5. What the Game's Natives Cannot Tell You

- **Bone natives report the game's own pose, not Backlot's.** Backlot writes the pose into the skeleton after the game has animated it, so a native that returns a bone position returns the pose from before the override. Do not use one to measure an overridden limb.
- **Attached props do follow the override.** A prop's world position is a usable stand-in for the hand it is attached to.
- **Judge the pose from frames.** Use `capture`, and a scripted camera set through `call-native` for close-ups. Restore the camera afterwards.

## 6. When the Game Exits

- The exit code is in the Rockstar launcher's log under `Documents\Rockstar Games\Launcher`.
- Minidumps are under `%LOCALAPPDATA%\Rockstar Games\Red Dead Redemption 2\CrashLogs`.
- Backlot's own logs are under `%LOCALAPPDATA%\Backlot\logs`; `backlot-cli logs` tails them and `backlot-cli doctor --bundle` collects a redacted bundle.
- Other overlays hook the same graphics entry points. A crash within seconds of reaching Story Mode, before any scene runs, points at hook installation; see [Troubleshooting](/start/troubleshooting/).

## 7. Recording the Result

A change is not live-verified because someone watched it work. The labels and the promotion rule are in [`ROADMAP.md` — Status Labels](/contributing/roadmap/#status-labels).

- In `CHANGELOG.md`, end the entry with what was actually done: "Offline tests only", or "seen in one live session on `<date>`" with what was observed.
- Quote the trace lines that show the behaviour, as [the 2026-12-06 audit](https://github.com/fallenclocks/backlot/blob/main/docs-internal/audits/2026-12-06-animation-and-contact-audit.md#seen-in-the-game-on-2026-12-06) does.
- To promote a roadmap row, commit dated evidence (a report, a trimmed trace, a screenshot) and cite it in the row.
- Leave a GitHub issue that needs in-game verification open until that evidence exists.
- Nothing under `.cache/` or `target/` is committed.