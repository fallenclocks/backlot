---
title: "Backlot RAGE 8 / RAGE 9 Discovery & Interception Playbook"
description: "Anchor-first RAGE 8 to RAGE 9 discovery, auto-sig, dump-anchors, 10-domain hook map, and live struct-diff probing."
---

This playbook defines Backlot's **anchor-first reverse-engineering workflow** for finding, mapping, and hooking every major subsystem on **Red Dead Redemption 2 (`rdr2_testbed`, RAGE 8)** today and carrying those patterns cleanly to **Grand Theft Auto VI (`gta6`, RAGE 9)** on Day 1.

> **Related Docs:** [Roadmap & Stage Tracker](/contributing/roadmap/) · [Plugin & SDK Guide](/plugins/plugin-sdk-guide/) · [Crate Map](https://github.com/fallenclocks/backlot/blob/main/crates/README.md)

---

## 1. End-to-End Discovery Pipeline (RDR2 Testbed → GTA VI Day 1)

```text
Live Process Dump (backlot-scan::dump_pe_module, up to 1 GiB)
   │
   ▼
backlot-cli dump-anchors <pe_dump> --base <0x...> --domains all --out anchors.json
   │  ├── .rdata strings + RIP-relative xrefs (LEA / MOV / CMP / CALL / JMP)
   │  ├── 1-hop CALL rel32 callees around every xref (iced-x86 aligned decode)
   │  └── MSVC x64 RTTI CompleteObjectLocator vtables (ASLR-relocated)
   │
   ├──▶ Ghidra / Binary Ninja / IDA MCP + Cross-Gen RDR2→GTA6 BinDiff
   │
   ▼
backlot-cli auto-sig <pe_dump> <rva_hex> --symbol <name> --out-blal <sig.blal>
   │  └── iced-x86 constant-offset wildcarding + executable uniqueness check
   │
   ▼
GameTargetProfile (AddressLib BLAL + NativeCrossmap BLCM + BoneIdMap)
```

### Offline CLI Commands (Windows PowerShell)

```powershell
# 1. Sweep all 10 RAGE domains in a dumped PE32+ module
cargo run -p backlot-cli -- dump-anchors path\to\RDR2_dump.bin `
  --base 0x7ff712340000 --domains all --out .\out\anchors.json --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 2. Synthesize the shortest unique wildcarded AoB signature at a target RVA
cargo run -p backlot-cli -- auto-sig path\to\RDR2_dump.bin 0x123450 `
  --symbol rdr2_cr_skeleton_update --out-blal .\out\rdr2_sigs.blal --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 3. Inspect or validate AddressLib / NativeCrossmap binaries
cargo run -p backlot-cli -- addresslib .\out\rdr2_sigs.blal --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 4. Verify crSkeleton (Stage-2) and crFrame (Stage-1) hook symbols directly on an offline PE dump
cargo run -p backlot-cli -- disasm-pe path\to\RDR2_dump.bin --verify-cr-skeleton --verify-cr-frame
```

> **ASLR Rule:** Always pass `--base <runtime_image_base>` when running `dump-anchors` against a memory-mapped process dump, because MSVC `RTTICompleteObjectLocator` back-pointers and vtable method slots store relocated virtual addresses (`runtime_base + rva`), not the PE header's link-time `ImageBase`.

---

## 2. Domain-by-Domain Hook Map (`DiscoveryDomain::ALL`)

| Domain (`--domains`) | `.rdata` String & RTTI Anchors | Primary Hook / Table Target | Backlot Purpose & Invariant |
| :--- | :--- | :--- | :--- |
| **`script_vm`** | `"main"`, `"startup"`, `scrThread`, `GtaThread`, `scrProgram` | `scrThread::Run`, `scrNativeRegistrationTable` | Run `RuntimeHost` on the host script fiber (`ScriptFiberToken`), detect VM reset via `GetCurrentFiber()` change, dump `(hash, handler_rva)` native table. |
| **`ui`** | `"pause_menu"`, `"settings_menu"`, `"DATABINDING"`, `"UI_PROMPT"`, `"UIFEED"`, `"LITERAL_STRING"`, `CFrontendMenuManager`, `fwUi` | `DATABINDING` container/list mutators, `UIAPPS::LAUNCH_UIAPP`, `UIEVENTS`, `HUD::_UI_PROMPT_*` | Capture live Pause Menu `DATABINDING` paths/template aliases; inject native MCM rows (`NativeDatabindingMenuBackend`) and attach custom L2 NPC prompts (`SyncNativePrompt`). |
| **`animation`** | `"SKEL_ROOT"`, `"SKEL_Pelvis"`, `"FACIAL_"`, `"FB_Jaw"`, `crSkeleton`, `crSkeletonData`, `crmtNodeExpressions`, `fwAnimDirector`, `CFragInstNM` | Stage-1 `crmtNodeExpressions::Task` / `crmtNodeExpression::Task` / `crmtMotionTree::PoseTask` (`CrFrameLayoutSpec`) + Stage-2 `crSkeleton::Update` / `crFrame::FastPoseAndUpdate` | Write `.bclip` + Multi-Chain IK directly into verified **48-byte `RageTransformV` SQT** (`rotation`/`translation`/`scale` `[f32; 4]`) local pose buffers (never 64-byte `Mat34V`!); preserve `PH_*`/`CLOTH_*`/`HAIR_*`/`SH_*`/`GC_*`/`CP_*`; route `FACIAL_*`/`FB_*`/`MH_*`/`RB_*` to `PostFacialAndHelper`. |
| **`events`** | `"CEventShocking"`, `"CEventDamage"`, `"CEventGroupScript"`, `CPedIntelligence`, `CShockingEventsManager` | `CPedIntelligence::AddEvent`, `CShockingEventsManager::AddEvent`, `CEventGroupScriptAI` | Intercept, rewrite, or drop AI/damage/shocking events *before* AI reacts (`EventInterceptionPipeline`); drain script event queues into `WorldSnapshot`; inject custom events (`InjectGameEvent`). |
| **`entities`** | `"CPed"`, `"CVehicle"`, `"CObject"`, `"fwBasePool"` | Ped / Vehicle / Object `fwBasePool` + handle-to-address resolver | Zero-alloc `WorldSnapshot` capture (`SKEL_ROOT` ground Z, never raw waist Z without capsule offset), entity metadata, safe handle-generation checks. |
| **`camera`** | `"camGameplayDirector"`, `"camCinematicDirector"`, `camBaseCamera` | `camGameplayDirector` / scripted cam update | Spring-arm cinematic cameras, `FirstPersonStabilizer`, FOV/near-clip stabilization. |
| **`audio`** | `"audSpeechAudioEntity"`, `audEntity` | `audSpeechAudioEntity` / frontend sound trigger | Scene vocal/SFX cues and menu feedback sounds (`TriggerAudioCue`). |
| **`input`** | `"CControlMgr"`, `CControl`, `ioValue` | `WndProc` / `CControlMgr` + `PAD::DISABLE_ALL_CONTROL_ACTIONS` | `InputArbiter` focus stack + **200 ms post-close suppression grace window** so `Esc` never bleeds into the native pause menu. |
| **`physics_cloth`** | `"characterCloth"`, `"phBoundComposite"`, `phInst` | `characterCloth` capsule collider injector + `SET_ENTITY_NO_COLLISION_ENTITY` | Inject interactive body capsules (`InjectClothColliders`) and per-frame `thisFrameOnly = true` pairwise ped no-collision. |
| **`appearance_wanted`** | `"CPedProp"`, `"CWanted"`, `"CShopPedApparel"` | Ped wearables / component manager & `CWanted` BOLO tracker | `WearableFlags` inspection/swaps (`SetGarmentState`, `SetWearableProp`) and `PoliceBoloSnapshot` recognition matching. |

---

## 3. Live Runtime Sniffer & Struct-Diff Workflows (Studio IPC)

Once `Backlot.asi` is attached, **Backlot Live Studio** (`127.0.0.1:7879`, NDJSON IPC) supports live domain dumps and memory struct-diff probing:

1. **Trigger Live Domain Dumps (`TriggerDump`):**
   - `natives` → `logs/natives_dump.json`
   - `skeleton` → `logs/skeleton_dump.json` (run `BoneIdMap::from_rig_dump` against it on Day 1 to auto-map every non-root bone ID!)
   - `anim_dicts` → `logs/anim_dicts_dump.json`
   - `anchors` → `logs/anchors_dump.json`
   - `databinding` → `logs/databinding_dump.json` (open the Pause Menu → Settings in-game once, then dump to inspect every container path, row template alias, and UI event ID!)
   - `events` → `logs/events_dump.json` (logs live `CEvent` / `UIEVENTS` / `ScriptAiQueue` traffic + `EventInterceptionPipeline` allow/drop/rewrite actions)

2. **Live Before/After Struct-Diff Memory Probe (`StructProbeCapture` → `StructProbeDiff`):**
   - Use `StructProbeCapture { label: "before", base_addr, len }` via SEH-guarded `try_read_process_bytes` while wearing a hat/mask (or at full health / wanted level 0).
   - Change the single target state in-game (remove mask, take damage, raise wanted level).
   - Capture `"after"` and run `StructProbeDiff { before_label: "before", after_label: "after" }`.
   - `diff_struct_snapshots` reports exact byte offsets, 4-byte/8-byte integer & pointer diffs, and finite `f32` interpretations—eliminating guesswork when finding `CPed`, `CWanted`, or wearables offsets in a new RAGE build.

### Example NDJSON Requests (`127.0.0.1:7879`)

```json
{"op":"trigger_dump","kind":"databinding"}
{"op":"trigger_dump","kind":"events"}
{"op":"struct_probe_capture","label":"before","base_addr":140698834698240,"len":512}
{"op":"struct_probe_capture","label":"after","base_addr":140698834698240,"len":512}
{"op":"struct_probe_diff","before_label":"before","after_label":"after"}
```

---

## 4. RAGE 8 → RAGE 9 Invariant & Verified Layout Checklist

Keep every game-specific detail isolated behind `GameTargetProfile` and the `backlot-native` FFI boundary:
- **Coordinate basis:** Blender/Backlot is `z_up_rh` with `-Y` forward (`XYZ` Euler, `SKEL_ROOT` ground Z); RAGE is `z_up_rh` with `+Y` forward (`YXZ = 2` Euler, `GET_ENTITY_COORDS` capsule-center Z). Convert strictly via `backlot_native::basis`.
- **Verified 48-byte `RageTransformV` SQT Skeleton Stride (NOT 64-byte `Mat34V`!):** RAGE 8/9 `crSkeleton::m_LocalMatrices` stores **48-byte `RageTransformV` SQT** records (`rotation: [f32; 4]` at `+0x00`, `translation: [f32; 4]` at `+0x10`, `scale: [f32; 4]` at `+0x20`, 16-byte aligned; `m_ObjectMatrices` uses 64-byte `Mat34V` derived by `crSkeleton::Update`). Always write local pose overrides via `RageTransformV` (`crates/backlot-native/src/cr_skeleton.rs`).
- **Verified `SkeletonLayoutSpec` (`crSkeleton` / `crBoneData`):**
  - `CPed` → `fragInst` (`+0xB8` vtable lookup) → `fragCache` (`+0x128`) → `crSkeleton` (`+0x160`)
  - `crBoneData::m_Name` at **`+0x30`** (null-terminated ASCII pointer), `crBoneData::m_Id` (`u16`) at **`+0x4A`**
- **Verified `CrFrameLayoutSpec` (Stage-1 Pre-IK DOF Hooks):**
  - Discoverable and verifiable offline via `backlot-cli disasm-pe <pe_dump> --verify-cr-frame`:
    - `crmtNodeExpressions::Task`
    - `crmtNodeExpression::Task`
    - `crmtMotionTree::PoseTask`
- **Verified `RagdollBoundsLayoutSpec` (Live Auto-Capsule Calibration):**
  - `fragCache` → `phBoundComposite` at **`+0x158`**, `phBound::m_Type` at **`+0x10`** (`composite = 6`, `capsule = 1`)
  - `phBoundComposite::m_Bounds` at **`+0x70`**, `m_CurrentMatrices` at **`+0x78`**, `m_NumBounds` (`u16`) at **`+0x9A`**
  - `phBoundCapsule::m_CapsuleRadius` (`f32`) at **`+0x2C`**, `m_CentroidOffset` at **`+0x40`**
- **Native call context:** RAGE `scrNativeCallContext` places `m_OutVectors[4]` at `+0x20` and `m_VectorResults[4]` at `+0x40`; native `ScrVector3` is **24 bytes** (`ALIGN8 x, y, z`), `i32` arguments zero-extend to `u64`, and strings are UTF-8 (`VAR_STRING(10, "LITERAL_STRING", ...)` for unlocalized HUD/prompt text).
- **Script fiber affinity:** Natives and pool walkers must only run on the game script fiber (`ScriptFiberToken`).

---

## 5. Live Checks, Hot Core Reload (`#12`) & the Unattended Restart Loop (`live smoke`, `live screenshot`, `live reload-core`, `live cycle`)

`Backlot.asi` is pinned in the game process as a permanent loader shim, while `BacklotCore.dll` holds the hot-reloadable runtime (`#12`, **`live-verified`** `2026-12-07` in retail `RDR2.exe` Story Mode across `Gen 1 -> Gen 2 -> Gen 3` without restarting):

- **Zero-restart runtime reload:** Rebuild `backlot-core` (`cargo build --profile dev-fast -p backlot-core`) and run `backlot-cli live reload-core --game-root "<GAME_DIR>"` (or press `Ctrl+Shift+F11` in-game, or write `%LOCALAPPDATA%\Backlot\tmp\reload_core.trigger`). Failed reloads roll back to the previous generation and log details to `%LOCALAPPDATA%\Backlot\logs\backlot_shim.log`.
- **Full cold restart loop:** Changes to `Backlot.asi` itself (`crates/backlot-asi`) or the core ABI still require a game restart (`live cycle`). For day-to-day build/deploy setup, `version.dll` installation, DX12 setup, and a concrete Steam `live-cycle.toml` example, start with the **[Live QA Guide](/start/live-qa-guide/)**. All `backlot-cli live` subcommands talk to the Studio IPC server (`127.0.0.1:7879`, override with `--port`), accept `--format json`, and exit non-zero on failure.

> **Verification status:** On `2026-12-06`, an unattended `live cycle` run passed `10/10` steps (`5/5` `live smoke` checks, `dx12_readback` screenshot, `boot selftest` 10/10, clean quit) against retail Steam `RDR2.exe` Story Mode ([archived evidence](https://github.com/fallenclocks/backlot/tree/main/docs-internal/evidence/2026-12-06-rdr2-live-cycle)). Individual gameplay and animation features remain `wired-but-unverified` or `offline-only` until verified per feature.

### `live smoke` and `live screenshot`

- **`backlot-cli live smoke [--dict <anim_dict>] [--clip <clip>] [--timeout-sec 3]`** runs five checks against an attached Story Mode session: `session_and_camera` (attached, `single_player_safe`, valid player ped, finite camera pose), `anim_stream_play_stop`, `scripted_camera_lifecycle`, `plugin_load_errors` (zero `ERROR` log entries), and `latency_budget` (whole suite under `--timeout-sec`).
- **`backlot-cli live screenshot [--out-dir target/live-screenshots] [--max-width 1280] [--timeout-sec 10]`** asks the in-process frame capture for one frame and waits for `frame_0000.png` to be written.

`single_player_safe` is `true` only after the in-game safety gate has proved single-player (about 30 script ticks after the script starts). Until then Backlot is inert and `live smoke` fails its first check.

### `live cycle`: build → deploy → launch → wait → check → quit

```powershell
backlot-cli live cycle `
  --game-root "<GAME_DIR>" `
  --launch "<PROGRAM_THAT_STARTS_STORY_MODE>" --launch-arg "<ARG>" `
  --process-name "<GAME_IMAGE>.exe" `
  --repeat 3 --format json
```

Run it from the workspace root (or pass `--repo-root`). Add `--dry-run` first: it validates every input and prints the plan without building, copying, launching, or contacting anything.

One cycle is a small state machine. Before the launch a failed step ends the cycle; after the launch every path ends in `quit`.

| Step | What it does | Failure kinds (`failure.kind`) |
| :--- | :--- | :--- |
| `preflight` | Refuses to start if a `--process-name` process is already running or something already answers on the IPC port. | `game_already_running`, `ipc_port_busy`, `process_query_failed` |
| `build` | `cargo build --release -p backlot-asi -p backlot-core` in the repo root (`--no-build` skips it). | `build_failed` |
| `deploy` | Copies `target/release/backlot_asi.dll` -> `<GAME_DIR>/Backlot/Backlot.asi` and `target/release/backlot_core.dll` -> `<GAME_DIR>/Backlot/BacklotCore.dll` via temp file + rename; the previous modules are kept as `.bak`. Identical bytes are not rewritten. | `deploy_failed` |
| `launch` | Spawns the launch command directly (no shell). | `launch_failed`, `forbidden_online_flag`, `game_already_running` |
| `wait_process` | Waits for the game process (`--process-timeout-sec`, default 120). | `process_timeout` ("process not up"), `process_exited` |
| `wait_ipc` | Polls `GetStatus` until the session answers (`--ipc-timeout-sec`, default 300). | `ipc_timeout` ("IPC not up"), `process_exited` |
| `wait_gate` | Polls until `single_player_safe` is `true` (`--gate-timeout-sec`, default 120), then waits `--settle-sec`. | `gate_timeout` ("gate never confirmed": Backlot stayed inert; a failed cycle, not a hang), `process_exited` |
| `smoke` | The `live smoke` suite. A failure still takes the screenshot. | `smoke_failed` |
| `screenshot` | One `live screenshot` into the cycle's report directory. | `screenshot_failed` |
| `quit` | Terminates the game this cycle launched and confirms it is gone. | `quit_failed` |

A game process that stays gone for 10 seconds during `wait_ipc` or `wait_gate` fails the step as `process_exited` instead of running out the timeout.

**Launch command and Story Mode only.** The launch command is never guessed: pass `--launch <program>` plus `--launch-arg <arg>` (repeatable), or set `launch = ["<program>", "<arg>"]` in the config file. It is spawned without a shell, so use a real executable or script path, and it must bring the game into Story Mode without input. Any launch token that is a `-flag` containing `online` or `multiplayer` (a superset of the runtime gate's `-online`, `--online`, `-multiplayer`, `--multiplayer`, `-gtaonline`, `-rdronline`, `-sconlineonly`), the `/flag` spelling of those names, or a URL-style target mentioning either word is refused before anything is built; there is no override. The tool cannot see what a launcher does after it is started, so the in-game safety gate stays the authority: if it does not confirm single-player the cycle fails at `wait_gate`.

**Deploy safety.** Nothing outside `--game-root` is written. `--asi-dest` must be a relative `.asi` path with no `..`, and the destination's nearest existing directory must resolve inside the game root (a junction pointing elsewhere is refused). The plan warns when another `Backlot.asi` exists in a second loader directory (`.`, `Backlot`, `scripts`).

**How quitting works, and its limits.** The Studio IPC protocol has no quit request, so `quit` is a forced termination (`taskkill /PID <pid> /T /F`), never a clean in-game exit.

- With `--process-name`, the cycle stops every process of that image name. `preflight` and `launch` both refuse to proceed while one already exists, so only processes that appeared after the launch are touched. The launch command's own process is left running if the game showed up, and terminated if the game never did.
- Without `--process-name`, only the spawned process and its descendants are tracked. If the launch command is a launcher or stub that hands off to another process, the cycle cannot see or stop the game; pass `--process-name`.
- The step passes only when no tracked PID is alive **and** the IPC port has gone silent within `--quit-timeout-sec` (default 30). A session that still answers is reported as `quit_failed`.
- After `quit_failed` the run stops even with `--keep-going`: the module is still pinned, so no further cycle could deploy.
- Interrupting `backlot-cli` (Ctrl+C) does not stop a game it already launched.
- A forced termination can interrupt an autosave. Use a save you can afford to lose.

**Flags**

| Flag | Default | Meaning |
| :--- | :--- | :--- |
| `--game-root <dir>` | required | Game install directory and deploy root. |
| `--launch <program>`, `--launch-arg <arg>`, `--launch-cwd <dir>` | required | Launch command, extra arguments (repeatable), working directory. |
| `--process-name <image.exe>` | none | Game image name to wait for and stop. |
| `--config <file.toml>` | `<data-root>/user/live-cycle.toml` if present | Config file; flags win over it. |
| `--no-build` | off | Skip the cargo build. |
| `--repo-root <dir>`, `--artifact <file>`, `--asi-dest <rel>` | `.`, `target/release/backlot_asi.dll`, `Backlot/Backlot.asi` | Build and deploy locations. |
| `--process-timeout-sec`, `--ipc-timeout-sec`, `--gate-timeout-sec`, `--quit-timeout-sec` | `120`, `300`, `120`, `30` | One timeout per wait. |
| `--settle-sec`, `--poll-ms` | `0`, `1000` | Pause after the gate confirms; poll interval. |
| `--smoke-timeout-sec`, `--dict`, `--clip`, `--screenshot-timeout-sec` | `3`, smoke defaults, `10` | Passed to the two checks. |
| `--repeat <n>`, `--keep-going` | `1`, off | Run `n` cycles; stop at the first failure unless `--keep-going`. |
| `--dry-run` | off | Validate inputs and print the plan; touch nothing. |
| `--report-dir <dir>`, `--log-tail-lines <n>`, `--data-root <dir>`, `--port <n>` | `target/live-cycle`, `40`, `%LOCALAPPDATA%\Backlot`, `7879` | Report location, log tail size, data root, IPC port. |

The config file takes the same names with underscores (`game_root`, `launch`, `launch_cwd`, `process_name`, `data_root`, `repo_root`, `artifact`, `asi_dest`, `report_dir`, `port`, the `*_timeout_sec` keys, `settle_sec`, `poll_ms`, `log_tail_lines`). Unknown keys are errors. Relative paths resolve against the current directory.

**Report.** Each cycle writes `<report-dir>/run-<unix_seconds>/cycle-NNN/report.json` (screenshot in `cycle-NNN/screenshot/`), and the run writes `summary.json`. `--format json` prints the summary document: `ok`, `dry_run`, `diagnostics`, `plan`, `cycles_requested`, `cycles_passed`, `cycles`, `aborted`, `summary_path`. Progress lines go to stderr.

```json
{
  "schema": "backlot.live_cycle.v1",
  "cycle": 1, "of": 3, "ok": false,
  "started_unix_ms": 0, "elapsed_ms": 0,
  "failure": { "step": "wait_gate", "kind": "gate_timeout", "message": "..." },
  "game_left_running": false,
  "steps": [ { "step": "preflight", "status": "passed", "elapsed_ms": 0, "detail": "..." } ],
  "checks": { "smoke": { "ok": true, "elapsed_ms": 0, "timeout_ms": 3000, "checks": [] }, "screenshot": null },
  "session": { "attached": true, "single_player_safe": false, "game_build": "...", "tick": 0 },
  "game": { "tracking": "process_name", "process_name": "...", "launched_pid": 0, "pids": [] },
  "deploy": { "bytes": 0, "unchanged": false, "backup": "..." },
  "paths": { "report": "...", "cycle_dir": "...", "screenshot_dir": "...", "screenshots": [], "backlot_log": "...", "loader_log": "...", "artifact": "...", "deployed_asi": "..." },
  "log_tail": []
}
```

`steps` always lists all ten steps in order; `status` is `passed`, `failed`, `skipped`, or `not_run`. `failure` is the first failed step. `log_tail` holds the last lines `logs/backlot.log` gained during this cycle: an empty array means Backlot wrote nothing (it was never loaded), `null` means the game was never launched or the log is unreadable.