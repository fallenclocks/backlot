---
name: backlot-visual-qa
description: Autonomous self-watching visual QA and iterative refinement loop for Backlot animations across Blender (multi-angle OpenGL MP4 + biomechanical telemetry) and live RDR2 / GTA VI sessions (hands-free IPC trigger, hot-reload, script camera, MP4 capture, and skeleton/trace correlation).
---

# Backlot — Autonomous Visual QA & Self-Improvement Skill

Use this skill whenever authoring, polishing, or debugging Backlot animations so you **watch the actual motion across multiple camera angles** via `read_file` on rendered `.mp4` videos instead of guessing from bone math or single static frames.

## Optional Stage 0 — Static Pose / Grip Concept Reference (`image-generator`)
When designing a brand-new pose, hand grip, or two-actor staging from scratch, you may optionally invoke the `image-generator` subagent (Nano Banana) to generate an anatomical reference board (e.g., side + 3/4 hand grip reference) before blocking keyframes in Blender. For reviewing motion, clipping, pacing, and alignment, always use **Loop A** and **Loop B** below.

---

## Loop A — Blender Autonomous Visual QA (`scripts/blender_visual_qa.py`)

### 1. Capture Multi-Angle MP4s + Biomechanical Metrics
Inside a connected Blender session (`blender` MCP `execute_blender_code`) or headless Blender, run:

```python
import sys
sys.path.insert(0, r"c:\dev\backlot\.agents\skills\backlot-visual-qa\scripts")
import importlib, blender_visual_qa
importlib.reload(blender_visual_qa)

result = blender_visual_qa.run_visual_qa(
    scene_name="TonicCare",          # None = active scene
    out_dir=r"<artifact_scratch>\qa_pass1",
    frame_step=4,                    # 240 frames @ step 4 -> 60 frames @ 15fps (4.0s realtime)
    fps_out=15,
    res=(640, 480),
)
```

This automatically:
- Discovers all armatures, meshes, and attached props in the scene (zero hardcoded coordinates).
- Computes framing bounds for **4 camera angles**:
  1. `qa_wide_3q.mp4` — Full-body 3/4 establishing view (overall silhouette, posture, spacing, weight, pacing).
  2. `qa_side_profile.mp4` — Strict side profile (knee flexion/hyperextension/blur, spine curvature, foot grounding, approach angle, nose/face clearance).
  3. `qa_front_3q.mp4` — Opposite/front 3/4 view (left/right symmetry, shoulder/elbow twist, off-hand posture, lateral centering).
  4. `qa_contact_closeup.mp4` — Tight close-up on the active prop/hand/face contact zone (finger wrap, palm contact, wrist bend, cap-to-mouth/nose clearance).
- Exports `qa_metrics.json` across every frame (`1..N`):
  - Per-actor foot height `min/max`, planted horizontal foot skate (`mm/s`), knee flexion `min/max deg` and peak angular velocity (`deg/s`), elbow flexion `min/max deg`, wrist bend `max deg`, torso/pelvis sway, and loop seam continuity (`frame_start` vs `frame_end` delta).
  - Prop grip clearances (palm, thumb, fingers) and prop/hand-to-target-face clearances when a prop + partner head exist.
- Restores the user's Blender camera, overlays, fps, and frame step cleanly.

### 2. Watch Every MP4 Directly via `read_file`
Call `read_file` on **all** generated `.mp4` clips (`qa_wide_3q.mp4`, `qa_side_profile.mp4`, `qa_front_3q.mp4`, `qa_contact_closeup.mp4`) and `qa_metrics.json`, then grade against the **7-Point Animator Critique Rubric**:

1. **Feet & Grounding (side + wide)**: Any floor penetration, hovering, toe stabbing, or planted foot sliding (`> 40 mm/s`)? Are knees within comfortable ROM (`<= 90°` kneeling, `<= 48°` standing) and smooth (`< 400 deg/s`, zero knee blur)?
2. **Silhouette, Weight & Off-Limb Life (wide + front 3/4)**: Does the non-acting arm/hand look alive and balanced, or frozen/robotic? Does the spine/pelvis/head shift naturally with the action?
3. **Elbow, Wrist & Forearm Anatomy (side + front 3/4)**: Any locked elbows (`< 12°` bend), awkward chicken-wing elevation, candy-wrapper twist, or extreme wrist bend (`> 40°`)?
4. **Prop Grip & Contact (closeup)**: Does the prop sit flush inside the palm with fingers and thumb wrapping naturally (no floating gaps, no mesh poke-through, no stiff splayed digits)?
5. **Target Clearance & Alignment (side + closeup)**: Does the prop/effector follow the target's natural approach corridor without grazing the nose, chin, cheeks, or chest? Does the target's head/torso respond organically (breathing, subtle anticipation/recoil)?
6. **Pacing, Arcs & Loop Seam (all MP4s)**: Are motions smooth (`C1`/`C2`) with natural anticipation, hold, and recovery? Does frame `end -> 1` wrap seamlessly with zero pop?
7. **Engine Parity**: Before exporting, confirm canonical `z_up_rh` socket offsets, oriented `+Y` insertion axis (`rotation_deg`), `segment_radii_m` taper, and `backlot-cli audit --matrix fast` (`0` errors, `0` ROM violations, `0` pole flips).

### 3. Iterate -> Export -> Audit
Fix the highest-impact defects in Blender, re-run `blender_visual_qa.run_visual_qa(...)` to a new pass folder (`qa_pass2`), re-watch the `.mp4`s to verify the fix actually improved what you see, then export `.bclip`s via `tools/blender/backlot_export.py` and run `backlot-cli lint` + `backlot-cli audit --matrix fast`.

---

## Loop B — Live In-Game Capture & Hot-Reload Self-Iteration (`scripts/game_visual_qa.ps1`)

When RDR2 (RAGE 8) or GTA VI (RAGE 9) is already running in Story Mode with `Backlot.asi` loaded (IPC port `7879`), run hands-free live visual QA without restarting the game for `.bclip` / `manifest.toml` iterations:

```powershell
powershell -ExecutionPolicy Bypass -File .\.agents\skills\backlot-visual-qa\scripts\game_visual_qa.ps1 `
  -OutDir "<appDataDir>\brain\<conv-id>\scratch\game_qa_pass1" `
  -PackDir "showcase\phase1-pocs\tonic-care\packs\backlot.poc.tonic-care" `
  -TriggerKey "F11" `
  -CameraAngle "side" `
  -CaptureMode "auto" `
  -DurationSec 5 `
  -Fps 15 `
  -HotReload `
  -StopAfter
```

What this script automates in one command:
1. **Optional Pack Sync + Hot Reload (`-HotReload`)**: Copies updated `manifest.toml` + `clips/*.bclip` into `<GameRoot>\Backlot\packs\<pack_id>\` and calls `backlot-cli live reload` (`HotReloadPacks`) — no game restart required! *(Rust `Backlot.asi` rebuilds still require closing the game and running `tools/dev/iterate.ps1`.)*
2. **Hands-Free Scene Trigger (`-TriggerKey F11`)**: Sends `backlot-cli live key F11`, waits `-WarmupSec` (default `1.2s` for Stage-1 approach + blend-in).
3. **Optional Script QA Camera (`-CameraAngle side|closeup|front|none`)**: Reads live player + target actor coordinates from `backlot-cli live status --format json`, places a RAGE script camera (`CREATE_CAM_WITH_PARAMS`, `POINT_CAM_AT_COORD`, `RENDER_SCRIPT_CAMS`) via `backlot-cli live call-native`, and **always** destroys it in a `finally` block.
4. **Live Viewport MP4 Recording**: Captures the game window client area at `-Fps` for `-DurationSec` and encodes H.264 `.mp4` via `ffmpeg` if present on `PATH`, or falls back automatically to Blender 5.3's bundled H.264 VSE encoder (`scripts/encode_mp4_blender.py`) — zero external installs required.
5. **Synchronized Engine Telemetry (`game_qa_report.json`)**: Mid-capture, records `backlot-cli live status --format json`, `backlot-cli live skeleton --format json` (both player and focused target NPC: `six_dof_solved`, `post_facial_written`, `@role:face.*` live angles), and `backlot-cli live trace --limit 48 --format json` (`PROP_ATTACH` `GET_MODEL_DIMENSIONS` bounds).
6. **Watch & Iterate**: Open `game_capture.mp4` via `read_file` alongside `game_qa_report.json`, diagnose any live-only discrepancy (RAGE rest-frame offset, bottle `prop_attach` orientation, jaw/lip deformation amplitude, terrain grounding, knee smoothing), adjust Blender / `manifest.toml`, and re-run with `-HotReload`!
