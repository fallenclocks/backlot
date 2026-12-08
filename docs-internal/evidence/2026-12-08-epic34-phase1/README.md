# Epic #34 Phase 1 — Live Retail `RDR2.exe` Verification Evidence (2026-12-08)

- **Branch:** `feat/epic34-phase1-scene-authority` (branched from Gate 0 ADR `379d4e2`)
- **Build:** `dev-fast`, `BacklotCore.dll` hot-reloaded zero-restart (`gen 2 -> 3 -> 4 -> 5`) into retail `RDR2.exe` Story Mode (`Horseshoe Overlook`, `direct_rage`, `single_player_safe=true`)
- **Scope:** Phase 1A (`Candidate B1` Kinematic Scene Shell + Smart 1-Tick Damage Interruption + Live 4-Native `SetPedIkControl`) and Phase 1B (Contextual-First Open-World Staging, Prop-OBB Ignore, Navmesh > 1.8 m Approach, Atomic Scenario Extraction with Low-HAG Bench Step-Out)

## 1. Live Smoke Verification (`Gen 5`)

```text
Backlot Live Smoke (127.0.0.1:7879) — PASS
  [PASS] session_and_camera           22ms  attached=true sp_safe=true tick=48 player_ped=66818
  [PASS] anim_stream_play_stop       134ms  ped=66818 played+stopped
  [PASS] scripted_camera_lifecycle   123ms  cam=5910 created->exists->destroyed
  [PASS] plugin_load_errors           15ms  0 error log entries
  [PASS] latency_budget              296ms  296ms / 3000ms limit
```

## 2. Live Showcase Scene QA (`backlot.poc.tonic-care:tonic_care_feed`)

### Case A — Standing Camp Pair (`[66818, 135957]`, Gen 4)
- **Entry:** `KINEMATIC_SHELL ok=True | ped=66818 enabled=true ik_allow=false` and `ped=135957 enabled=true ik_allow=false` armed atomically at `+0.26 s` before root alignment and prop attach (`p_bottlemedicine01x`).
- **5.0 s Hold Drift (24 live snapshots, `sep = 0.712 m`):**
  - Player XY / Z drift: **`0.00 mm` / `0.00 mm`**
  - NPC XY / Z drift: **`0.00 mm` / `0.00 mm`**
- **Teardown:** `KINEMATIC_SHELL enabled=false ik_allow=true` fired cleanly for both peds; post-scene `hag = 1.000 m` (Arthur) and `1.025 m` (NPC); `0` error logs.
- **Visual QA Capture:** [`phase1_live_tonic_care.png`](phase1_live_tonic_care.png) (`1280x720` via `dx12_readback`). Both boots cleanly planted on camp terrain, kneeling partner aligned face-to-face clear of the camp chair, medicine bottle aligned at lips, zero jitter or Havok push-out.

### Case B — Seated Scenario Camp NPC Automatic Extraction (`[66818, 265505]`, Gen 4)
- **Pre-Scene State:** `ped=265505`, `hag=0.474 m`, `using_scenario=true`, `attached=false` (seated on Horseshoe Overlook camp log).
- **Live Execution Trace:**
  1. `[+0.27s]` `SCENARIO_EXTRACT ok=True | ped=265505 step_out=true` (low-HAG `< 0.78 m` seated fallback synthesized `+0.65 m` front-normal step-out clear of static log geometry).
  2. `[+0.27s .. +2.91s]` `NAV_APPROACH mode=navmesh` (`2.29 m` -> `1.96 m`) transitioning to `mode=straight` (`0.89 m`) under `1.8 m`.
  3. `[+3.17s]` `KINEMATIC_SHELL enabled=true ik_allow=false` on both `66818` and `265505`; settled headings `211.62°` vs `31.62°` (exact `180.00°` face-to-face, `sep = 0.698 m`).
  4. **3.0 s Hold Drift:** Player XY **`0.00 mm`**, NPC XY **`0.00 mm`**.
  5. **Teardown:** `KINEMATIC_SHELL enabled=false ik_allow=true` for both actors; post-scene NPC `using_scenario=false`, `attached=false`, `hag=0.962 m`, `0` error logs.

### Case C — Multi-Meter Camp Navmesh Verification (`[66818, 135957]`, Gen 3)
- Verified `SCENARIO_EXTRACT step_out=true` -> `NAV_APPROACH mode=navmesh dist=7.02m` routing cleanly around camp logs/fire -> automatic switch to `mode=straight dist=0.89m` -> atomic `KINEMATIC_SHELL` lock + `PROP_ATTACH`.

## 3. Offline Verification Summary
- `cargo clippy --workspace --all-targets -- -D warnings`: **0 errors, 0 warnings**
- `cargo test --profile dev-fast -p backlot-bridge -p backlot-menu -p backlot-native -p backlot-sdk -p backlot-stage -p backlot-runtime -p backlot-cli`: **0 failures** (`backlot-bridge` 71, `backlot-menu` 23, `backlot-native` 184 + 5, `backlot-stage` 365 + 16 + 2, `backlot-runtime` 88, `backlot-sdk` + `lua_capabilities`, `backlot-cli` 101 + 10 + 5 `workspace_layers`).
