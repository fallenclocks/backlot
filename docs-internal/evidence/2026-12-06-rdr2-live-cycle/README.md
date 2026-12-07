# Live Evidence — Unattended `RDR2.exe` Story Mode `live cycle` (2026-12-06)

- **Date:** 2026-12-06
- **Git Commit:** `5f84c03` (`main`)
- **Target Build:** Retail Steam `RDR2.exe` Story Mode (`rdr2_testbed:rage8`)
- **Command:** `backlot-cli live cycle --format json` (release `backlot_asi.dll`, `14,706,176` bytes deployed to `Backlot/Backlot.asi`)
- **Result:** **PASS (10/10 cycle steps, 5/5 `live smoke` checks, 1/1 `dx12_readback` screenshot, clean quit, `204.7s` total)**

## Archived Artifacts
- [`report.json`](report.json) — Per-cycle `backlot.live_cycle.v1` JSON report (local username redacted to `<USER_HOME>`).
- [`summary.json`](summary.json) — Full run summary including validated `CyclePlan`.
- [`frame_0000.png`](frame_0000.png) — `1280x720` `dx12_readback` screenshot captured `3s` after `single_player_safe` confirmed (shows Backlot DX12 HUD overlay rendering cleanly over the save-load fade-in; `live-cycle.toml` subsequently raised to `settle_sec = 15` for post-fade 3D world frames).

## Verified Live Runtime Facts
- `DirectRage` script-fiber foothold installed without `ScriptHookRDR2` (`natives=7040`, `target=PLAYER_PED_ID`).
- Fail-closed single-player safety gate stayed inert until `30` consecutive clean probes (`single-player confirmed at tick 30; runtime active`).
- Post-gate hooks armed cleanly: crash handler, DX12/Vulkan graphics hooks (`dx12=true, vulkan=true`), `crSkeleton::Update` (`rva=0x264a278`), `crFrame::FastPoseAndUpdate` (`rva=0x266c294`), `handle_to_entity` (`rva=0xf89740`), and `crFrame` expressions (`rva=0x295b948` / `0x29586e8` / `0x295bbfc`).
- `boot selftest`: `passed=true checks=10 elapsed_us=4302`; loaded `6` packs and `8` plugins with `0` quarantined and `0` error log entries.
- `live smoke` (`299ms / 3000ms`):
  - `session_and_camera`: `attached=true sp_safe=true tick=257 player_ped=70658`
  - `anim_stream_play_stop`: `amb_misc@world_human_wash_face_bucket@ground@male_a@idle_a` / `idle_a` played + stopped (`155ms`)
  - `scripted_camera_lifecycle`: `cam=1026 created->exists->destroyed` (`99ms`)
  - `plugin_load_errors`: `0 error log entries` (`15ms`)
  - `latency_budget`: `299ms / 3000ms limit`
