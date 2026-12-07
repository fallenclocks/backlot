---
title: "Testing, Lint & Audit Diagnostic Reference"
description: "Local backlot-cli verification loop (lint, audit, ik-probe, smooth-clip, studio), per-pack quarantine, and E0200-E1007 diagnostic codes."
---

Related guides: [Animator & Pack Creator Guide](/animators/animator-guide/) (`manifest.toml` schema) and [Blender Pipeline, Overrides & Layers](/animators/blender-and-overrides/).

---

## 1. Local Testing & Verification Loop

Run all checks locally using `backlot-cli` (add `--format json` to any CLI command for machine-readable diagnostics):

```bash
# 1. Lint a single pack manifest or an entire multi-pack directory
cargo run --offline -p backlot-cli -- lint templates/sample-anim-pack --format human
cargo run --offline -p backlot-cli -- lint templates --format json

# 2. Audit body-size retargeting across 5 canonical builds (fast=7 pairs, full=25 pairs) + 4-panel SVG contact sheets
cargo run --offline -p backlot-cli -- audit templates/sample-anim-pack --matrix fast --profile auto --out-report /tmp/audit.json --render-sheet /tmp/audit_sheets --format json

# 3. Probe Two-Bone IK proportion alignment and export a 2D sagittal stick-figure SVG
cargo run --offline -p backlot-cli -- ik-probe --preset skinny-to-heavy --sep 0.55 --svg /tmp/ik_probe.svg

# 4. Run deterministic headless simulation (single pack or multi-pack directory)
cargo run --offline -p backlot-cli -- sim --packs-dir templates --ticks 180 --out-trace /tmp/run.trace.jsonl --out-save /tmp/slot1.simstate --format json

# 5. Inspect saved NPC memory sidecar & diff deterministic traces
cargo run --offline -p backlot-cli -- inspect-save /tmp/slot1.simstate --format human
cargo run --offline -p backlot-cli -- diff /tmp/run.trace.jsonl /tmp/run.trace.jsonl --format json

# 6. Launch 3D Backlot Live Studio (http://127.0.0.1:7878) with hot-reload, Stress Matrix & live-game IPC (port 7879)
cargo run --offline -p backlot-cli -- studio --packs-dir templates --port 7878 --ipc-port 7879

# 7. Inspect an exported .bclip keyframe file (header, canonical + extra keyed bones, and sampled pose)
cargo run --offline -p backlot-cli -- inspect-clip /tmp/backlot-blender-demo/clips/pin_enter_initiator.bclip --time 0.5 --format json
```

### Re-Fitting an Up-Sampled Clip (`smooth-clip`)

Motion that was captured or exported at a low rate and then doubled by straight-line blending (30 fps to 60 fps, for example) changes speed abruptly at every original pose. It reads as stepped motion even though no frame is repeated.

```bash
# Detects the key spacing, re-fits the frames between keys with a smooth curve, keeps a backup when writing in place
cargo run --offline -p backlot-cli -- smooth-clip pack/clips/dance_initiator.bclip --out pack/clips/dance_initiator.bclip

# Name the spacing yourself to re-fit regardless of detection: every 2nd frame is a key
cargo run --offline -p backlot-cli -- smooth-clip in.bclip --out out.bclip --key-stride 2
```

The original key poses keep their exact values, and a looping clip is fitted around its seam. A clip that is not a straight-line up-sample is refused with `E0711` and nothing is written. The floss showcase clip was re-fitted this way.

### Dual-Path `.bclip` + Native `.ycd` Clips, `BoneMaskSpec`, 3D Live Studio & `backlot-cli audit`

- **Dual-Path Custom Animations & 256-Track Passthrough:** Set `bclip_path = "clips/<node>_<role>.bclip"` on `[[scenes.nodes.clips]]` alongside `anim_dict` / `anim_clip` (and `[assets] clips_dir = "clips"`). Core humanoid spine/head/limb/finger chains export rotations only so 5'0"–6'5" rigs keep native limb lengths; `SKEL_ROOT`, `SKEL_Pelvis` (proportionally height-scaled via `BclipHeader::source_pelvis_height_mm`), facial (`FB_*`/`FACIAL_*`/`FACE_*`), and custom `AUX_*` bones preserve local translations. Up to **256** tracks per `.bclip` are supported (**62** canonical `rage9_biped_v1` core + prop-socket + finger bones plus deterministic `u16` IDs for extra keyed bones), `BoneMaskSpec` is enforced on `ApplyBonePoseOverrides` (a mask with `preserve_cloth_hair = true` drops finger and face tracks; see [`[bone_masks.<name>]`](/animators/animator-guide/#bone_masksname--pack-namespaced-references)), and looping `.bclip`s smoothly slerp across `frame[N-1] -> frame[0]` with an angular-velocity dead-blend guard (`<= 10.0 rad/s`).
- **True 3D Bone-Space IK & `PropAttach`:** `RoleBone` IK pins resolve `target_bone` and optional `pole_hint_bone` from live 3D bone transforms (with asymmetric regional `SkeletonMetrics` surface fallback). `kind = "prop_attach"` with `params = { prop = "prop_bottle_01", bone = "SKEL_R_Hand" }` guarantees `DetachProp` teardown on node completion or abort.
- **3D Body-Size Audit (`backlot-cli audit`):** Sweeps scenes across **5 canonical builds** (`5'0" Skinny`, `5'10" Average`, `6'2" Muscular`, `5'11" Heavy`, `6'5" Average`) in `--matrix fast` (7 extreme pairs) or `--matrix full` (25 pairs) using 22-bone 3D FK/IK + 16-volume watertight body proxies (3 torso ellipsoids + 13 limb/head capsules). Pass `--render-sheet <dir>` to export dark-themed 4-panel vector SVGs (Side, Front, Top-Down, 3/4 Isometric) with penetration witness arrows.
- **3D Backlot Live Studio (`backlot-cli studio`):** 100% offline interactive 3D viewport (Orbit, Side, Front, Top-Down, Split 3D+Top) with real 22-bone rigs, translucent body volumes, red clipping markers, IK error vectors, 1-click **Body-Size Stress Matrix** tab (`POST /api/audit`), clickable SVG Scene State Graph, Parry/Branch triggers, Stamina/Tags/Wearables toggles, frame-exact `.bclip` stepper, compact AI JSON export, and persistent/live-game dX/dY/dZ/Yaw nudges (`.backlot_studio_nudges.json` & Studio IPC).

Available `--preset` values for `ik-probe`: `6ft5-to-5ft0`, `5ft0-to-6ft5`, `avg-to-avg`, `skinny-to-heavy`, `heavy-to-skinny`, `muscular-to-skinny` (reports `torso_clearance` mm and `eff_sep` m).

### Per-Pack Quarantine vs. Strict `backlot-cli lint`

* **In-Game Per-Pack Quarantine (`pack_loader`):** At runtime, Backlot isolates broken, malformed, or conflicting packs (and their dependents) instead of crashing healthy packs, logging diagnostics to `%LOCALAPPDATA%\Backlot\logs\`.
* **Creator Gate (`backlot-cli lint`):** Before releasing a pack, always run `backlot-cli lint <pack-dir> --format json` (and `backlot-cli lint <packs-dir>`) to catch all `E0200`–`E0229` errors and resolve `W0201`–`W0206` warnings.

---

## 2. Lint, Pack-Loader & Audit Diagnostic Reference (`E0200`–`E0229`, `E1001`–`E1007`)

| Code | Severity | Meaning & Fix |
| :--- | :--- | :--- |
| `E0200` | Error | TOML syntax error or unsupported `schema_version` (expected `1`). Validate against `schemas/manifest.schema.json`. |
| `E0201` | Error | Invalid `pack.id`. Must be dot-namespaced lowercase ASCII/digits/hyphens (e.g., `acme.grappling-core`). |
| `E0202` | Error | Invalid SemVer 2.0.0 string in `pack.version`, `dependencies.*`, or `conflicts.*` (e.g., use `1.0.0`, `^1.0.0`, `>=0.1.0`). |
| `E0203` | Error | Pack defines no content (`[[scenes]]`, `[[overrides]]`, `[[distributions]]`, `[[anim_layers]]`, `[contact_profiles]`, or `[sockets]`), or `scenes[i].entry_node` does not match any node ID in `[[scenes.nodes]]`. |
| `E0204` | Error | Edge `from` or `to` references an unknown node ID. |
| `E0205` | Error | Clip, IK pin (`source_role` / `target_role`), or window references a role slot not declared under `[[scenes.roles]]`. |
| `E0206` | Error | Clip references an undefined `bone_mask` key. Define `[bone_masks.<name>]` in `manifest.toml`. |
| `E0207` | Error | IK pin with `target_kind = "role_bone"` is missing `target_role` or `target_bone`. |
| `E0208` | Error | Invalid IK `weight_curve` point: timestamps must be monotonically non-decreasing within `[0, duration_sec]` and weights within `[0.0, 1.0]`. |
| `E0209` | Error | Numeric range error: `max_knee_flex_deg` outside `[0, 90]`, `duration_sec <= 0` (or non-finite), or window has `start_sec >= end_sec` / `end_sec > duration_sec`. |
| `E0210` | Error | Duplicate `scene.id`, duplicate `role.slot` within a scene, or duplicate `node.id` within a scene. |
| `E0211` | Error | *(Legacy)* Cross-pack dependency/conflict issues now emit `E0220`–`E0224` via `resolve_pack_load_order` in both `lint_pack_set` and `load_packs_from_dir`. |
| `E0215` | Error | Duplicate `overrides[i].id` within the same pack. |
| `E0216` | Error | Invalid `overrides[i].target_scene`; must use `<pack.id>:<scene_id>` format (e.g., `acme.grappling-core:cqc_wall_pin`). |
| `E0217` | Error | Empty `overrides[i].target_node`. |
| `E0218` | Error | Empty `bone_mask` inside `overrides[i].clip_replacements`. |
| `E0219` | Error | Invalid `bclip_path` (must be relative, non-empty, `.bclip` extension, no `..`), missing clip source (`bclip_path` or `anim_dict`+`anim_clip`), or `prop_attach` keyframe missing `prop` parameter. |
| `E0220` | Error | Multi-pack loader (`load_packs_from_dir`): a pack's `[dependencies]` entry is missing from the packs directory. |
| `E0221` | Error | Multi-pack loader: invalid SemVer version/requirement or installed dependency version does not satisfy the SemVer range. |
| `E0222` | Error | Multi-pack loader: two installed packs match a `[conflicts]` SemVer range. |
| `E0223` | Error | Multi-pack loader: duplicate `pack.id` across multiple pack subdirectories. |
| `E0224` | Error | Multi-pack loader: circular `[dependencies]` cycle among packs. |
| `E0225` | Error | Multi-pack loader: no `manifest.toml` files found in directory, unreadable file, TOML parse error, or inner manifest lint error. |
| `E0226` | Error | Invalid `[[distributions]]` rule (empty `id`, `chance` outside `[0.0, 1.0]`, invalid flag/wearable/archetype token, or empty `add_tags`). |
| `E0227` | Error | Invalid `[[anim_layers]]` spec (empty `id`/clip/mask, non-positive `rate`, invalid condition operator/range, or nesting depth > 16). |
| `E0228` | Error | Unknown `contact_profile` reference or invalid body-proxy part name in `[contact_profiles.<name>]` / `[[scenes.nodes.contact_rules]]`. |
| `E0229` | Error | Invalid `[sockets.<name>]` definition (empty socket name/`parent_bone` or invalid `proxy_part`) or `kind = "bone_to_bone"` contact anchor missing `source_bone`/`target_bone`. Arbitrary non-canonical bone names and cross-pack socket references are allowed. |
| `E1001` | Audit Error | `backlot-cli audit`: Unexpected inter-body penetration or over-budget `surface_contact` squish depth. |
| `E1002` | Audit Error | `backlot-cli audit`: Ground sink violation (foot/pelvis penetrates below floor plane). |
| `E1003` | Audit Error | `backlot-cli audit`: IK tracking error / hovering pin beyond tolerance. |
| `E1004` | Audit Error | `backlot-cli audit`: Limb pole flip detected between frames. |
| `E1005` | Audit Error | `backlot-cli audit`: Joint range-of-motion (ROM) violation. |
| `E1006` | Audit Error | `backlot-cli audit`: Planted foot skate violation. |
| `E1007` | Audit Error | `backlot-cli audit`: Angular velocity spike or looping clip seam discontinuity. |
| `I1000`–`I1002` | Audit Info | `backlot-cli audit`: Summary metrics, JSON report output, and 4-panel SVG contact sheet export status. |
| `W0201` | Warning | Orphaned graph node unreachable from `entry_node` via `[[scenes.edges]]`. |
| `W0202` | Warning | Non-standard `[blender]` convention (recommended: `coordinate_space = "z_up_rh"`, `forward_axis = "-Y"`). |
| `W0205` | Warning | Override entry has an empty payload (no `clip_replacements`, `audio_cues`, `facial_expression`, or `camera_hint`). |
| `W0206` | Warning | Bare `bone_mask` name collision across multiple loaded packs; qualify with `<pack.id>:<mask_name>` (e.g., `acme.shared-masks:upper_body_additive`). |
