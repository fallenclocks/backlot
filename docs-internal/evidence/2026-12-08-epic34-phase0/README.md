# Evidence Archive — Epic #34 Phase 0 Gate Verification (`2026-12-08`)

- **Branch:** `spike/epic34-phase0`
- **Build / Session:** Retail `RDR2.exe` Story Mode (`direct_rage`, `single_player_safe=true`, `BacklotCore.dll` hot-reload `Gen 1 -> Gen 2`, `live smoke` `5/5 PASS`, `0` crashes, `0` SEH faults)
- **ADR:** [`docs-internal/adr/ADR_EPIC34_GATE0_NATIVE_SCENE_AUTHORITY.md`](../../adr/ADR_EPIC34_GATE0_NATIVE_SCENE_AUTHORITY.md)

## Files in This Archive
- [`spike02_yed_closeup.png`](spike02_yed_closeup.png) — Live retail `RDR2.exe` DX12 readback close-up (`1280×720`) of Arthur's right arm, wrist, undershirt cuff, and leather jacket sleeve driven purely via Stage-1 pre-expression `crFrame` injection (`SKEL_R_UpperArm=[15,25,40]°`, `SKEL_R_Forearm=[0,0,80]°` strict 1-DoF flexion, `SKEL_R_Hand=[80,10,0]°` pronation, `stage2_written=0`). Demonstrates smooth `.yed`-driven forearm & sleeve twist (`RB_R_ForeArmRoll=-40.05°`, `RB_R_Wrist01=-79.21°`, `RB_R_Wrist02=-39.71°`, `RB_R_Wrist03=-19.86°`) with zero candy-wrapper pinching.

## Key Recorded Metrics
- **Spike 0.1 (`Candidate B1`, 3 actors at `0.45 m`, 15 s):** XY drift `[0.01, 0.00, 0.01] mm`, Z drift `[0.00, 0.00, 0.00] mm`, heading drift `[0.0, 0.0, 0.0]°`, final pair sep `0.450 m`, collision ON, post-teardown `hag = 1.000 m`.
- **Spike 0.1C (Attached seated NPC `292890`):** `CLEAR_PED_TASKS_IMMEDIATELY` transitioned `using_scenario: true -> false` and `attached: true -> false` at `t = 0.0 s` (`hag = 0.489 m` until stepped out).
- **Spike 0.2 (`crFrame` unioned 1,280-bone census):** Player Arthur `62/62` canonical rot, `24/24` core trans, mover tracks `5 & 6` writable (`frame_size=31568`, `num_dofs=2251`); live NPC `236802` `62/62` canonical rot, `24/24` core trans, mover tracks `5 & 6` writable (`frame_size=16768`, `num_dofs=1258`).
- **Spike 0.3 (`island_solver_proto`, `dev-fast` `opt-level=1`):**
  - Archetype 1 (25 build pairs): `125.5 µs`, `0.00 mm` tip, `0.00 mm` foot, `0.00 mm` self-pen, `0.000°` elbow twist, `0` wrist clamps.
  - Archetype 2 (Seated + 5-OBB table): `277.3 µs`, `0.00 mm` hand, `0.00 mm` OBB pen, `0.00 mm` pin, `0.000°` elbow twist.
  - Archetype 3 (3-actor Vaginal/Anal + Wrap + Oral): `249.4 µs`, `2.54 mm` corridor, `0.00 mm` wrap, `2.40 mm` knee/hand pin, `20.7 mm` min dilated septum, `0.00 mm` torso pen, `0.000°` elbow twist.
