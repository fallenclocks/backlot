---
title: "Testing, Lint & Audit Diagnostic Reference"
description: "Local backlot-cli verification loop (lint, audit, ik-probe, smooth-clip, studio), pack/QA troubleshooting, and diagnostic codes for pack loading, clip editing and audit."
---

[Review your first pair](/animators/first-pair/) walks through `new pair`, the `--expect` TOML format and a local `--review` HTML report. Use it to test a pose change without Blender or a game.

`--expect` also checks single-node facing-aligned pairs, including loops, with matching clip durations and playback rates. For these pairs, keep checks within the first pass `[0, duration)` and use a positive time for rotations because alignment has no weighted sample at zero.

Related guides: [Animator & Pack Creator Guide](/animators/animator-guide/) (`manifest.toml` schema), [Blender Pipeline, Overrides & Layers](/animators/blender-and-overrides/), and [Player Troubleshooting](/start/troubleshooting/).

---

## 1. Local Testing & Verification Loop (Windows PowerShell)

Run checks locally using `backlot-cli` (add `--format json` for machine-readable output; replace `cargo run -p backlot-cli --` with `backlot-cli` if using a prebuilt binary):

```powershell
# 1. Lint a single pack manifest or an entire multi-pack directory
cargo run -p backlot-cli -- lint templates\sample-anim-pack --format human
cargo run -p backlot-cli -- lint templates --format json

# 2. Audit body-size retargeting across 5 canonical builds (fast=7 pairs, full=25 pairs) + 4-panel SVG contact sheets
cargo run -p backlot-cli -- audit templates\sample-anim-pack --matrix fast --profile auto --out-report .\out\audit.json --render-sheet .\out\audit_sheets --format json

# 3. Probe Two-Bone IK proportion alignment and export a 2D sagittal stick-figure SVG
cargo run -p backlot-cli -- ik-probe --preset skinny-to-heavy --sep 0.55 --svg .\out\ik_probe.svg

# 4. Run deterministic headless simulation (single pack or multi-pack directory)
cargo run -p backlot-cli -- sim --packs-dir templates --ticks 180 --out-trace .\out\run.trace.jsonl --out-save .\out\slot1.simstate --format json

# 5. Inspect saved NPC memory sidecar & diff deterministic traces
cargo run -p backlot-cli -- inspect-save .\out\slot1.simstate --format human
cargo run -p backlot-cli -- diff .\out\run.trace.jsonl .\out\run.trace.jsonl --format json

# 6. Launch 3D Backlot Live Studio (http://127.0.0.1:7878) with hot-reload, Stress Matrix & live-game IPC (port 7879)
cargo run -p backlot-cli -- studio --packs-dir templates --port 7878 --ipc-port 7879

# 7. Inspect an exported .bclip keyframe file (header, canonical + extra keyed bones, and sampled pose)
cargo run -p backlot-cli -- inspect-clip .\out\blender-demo\clips\pin_enter_initiator.bclip --time 0.5 --format json
```

### Re-Fitting an Up-Sampled Clip (`smooth-clip`)

Motion exported at a low rate and doubled by straight-line blending (e.g., 30 fps doubled to 60 fps) changes speed abruptly at every original key and looks stepped even with no repeated frames:

```powershell
# Detects key spacing, fits intermediate frames with Catmull-Rom splines, keeps a backup when overwriting
cargo run -p backlot-cli -- smooth-clip pack\clips\dance_initiator.bclip --out pack\clips\dance_initiator.bclip

# Or specify stride manually (every 2nd frame is a key)
cargo run -p backlot-cli -- smooth-clip in.bclip --out out.bclip --key-stride 2
```

Original key poses keep their exact values, and looping clips smooth cleanly across the loop seam. Non-linearly-upsampled clips return `E0711` without overwriting.

### What `studio` & `audit` Preview vs. Blender OpenGL

- **3D Backlot Live Studio (`studio --packs-dir <dir>`, or `--pack <manifest.toml>` for one pack):** Renders interactive **22-bone proxy rigs**, 16-volume body proxies, red clipping markers, IK error vectors, **Body-Size Stress Matrix**, SVG scene graphs, `.bclip` frame stepping, and alignment nudges (`.backlot_studio_nudges.json`).
- **Custom `.bmesh` Meshes, 15 Corrective Morphs & `.bsdf` Deformation:** Previewed directly via **Blender OpenGL renders** (`tools/blender/build_studio_custom_bodies.py`) or in-game DX12 `DebugCutawayOnly` visualization — Studio itself uses 22-bone proxy rigs rather than custom `.bmesh` meshes.
- **3D Body-Size Audit (`backlot-cli audit`):** Sweeps `5'0" Skinny` through `6'5" Heavy` in `--matrix fast` (7 pairs) or `--matrix full` (25 pairs) and exports dark-themed 4-panel SVG contact sheets with `--render-sheet`.
- **Stage-1 IK audit (`backlot-cli audit --stage1-ik`, opt-in, offline-only):** Evaluates the island solver's Stage-1 `PRE_EXPR_IK` layer the way the live game composes it (after base layers, before additive layers) instead of re-solving hands and feet offline, then measures pins on the layer-driven pose (tracking error judged at full pin weight). The summary line reads `stage-1 IK layer` and the JSON report sets `stage1_ik_layer: true`. Hand orientation and angular velocity while an arm blends in are unreliable offline in this mode; full-weight positions are not affected. The showcase packs do not pass it yet, so it is not the default.
- **Compare the current pelvis during blend-in** by adding `--canonical-pelvis` to `--stage1-ik`. The offline runner blends the clip's pelvis translation from the role's declared posture. The leg solver uses that position before applying pelvis compensation. The ordinary Stage 1 command remains the baseline. Save both reports to different paths and compare identical scenes and body pairs.

  ```sh
  backlot-cli audit showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care --matrix fast --stage1-ik --out-report baseline.json
  backlot-cli audit showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care --matrix fast --stage1-ik --canonical-pelvis --out-report canonical.json
  ```

  Both runs may exit with failed gates. Compare ground penetration, IK error, hand clearance and unintended collisions separately. The `canonical_pelvis` field marks the selected mode in the report and each scene. It does not guarantee that every pin used a clip translation. Missing or ambiguous tracks, overlapping root writers and unsupported root transforms retain the measured anchor. This experiment covers a single non-additive pelvis writer. It cannot establish the native game's pose before blending or verify live foot contact.
- **Preview hand clearance during blending** with `--stage1-ik --blend-clearance`. You can also include `--canonical-pelvis`. Run the same command without `--blend-clearance` and save a separate baseline report.

  ```sh
  backlot-cli audit showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care --scene tonic_care_feed --matrix full --stage1-ik --canonical-pelvis --blend-clearance --out-report preview.json
  ```

  The preview handles one measured `AlignNormal` grasp per giver. It tests the blended hand capsule against the recipient’s chest and the hand surface against the entry plane. On approach it tapers the shoulder correction near first contact and eases the hand into the grip. The shoulder adjustment is limited to about eight degrees and preserves authored weights, expected contacts and local wrist roll. Ambiguous plans and unsupported effectors keep the original layer.

  **To check withdrawal**, copy the entire tonic-care pack to a separate directory, set `looping = false` on `tonic_feed_loop` in the copy, and repeat both commands on that copy. Keep the authored fade durations. The original loop holds contact throughout the audit, so a passing loop alone cannot establish a clean release.

  For a standing actor facing a partner on a terminal node, the preview can guide the elbow back before lowering the hand. This uses an extra additive arm layer during the fade, after the grip has been seated and its weight is falling. It assumes one contributing base clip and a return to standing rest. Check other rest poses, overlapping arm animations, short fades and scene transitions separately. An aborted scene uses the runner’s teardown path.

  The report and each scene record the requested mode in `blend_clearance`. Compare unexpected overlap, hand clearance and tracking across the same pairs. A missing clearance measurement leaves that contact unverified. This offline-only preview uses body proxies and cannot verify rendered surfaces or live game behavior.
- **Available `ik-probe --preset` values:** `6ft5-to-5ft0`, `5ft0-to-6ft5`, `avg-to-avg`, `skinny-to-heavy`, `heavy-to-skinny`, `muscular-to-skinny`.

### Per-Pack Quarantine vs. Strict `backlot-cli lint`

* **In-Game Per-Pack Quarantine:** At runtime, Backlot isolates broken or conflicting packs (and their dependents) instead of crashing healthy packs, logging diagnostics to `%LOCALAPPDATA%\Backlot\logs\`.
* **Creator Gate (`backlot-cli lint`):** Always run `backlot-cli lint <pack-dir> --format json` (and `backlot-cli lint <packs-dir>`) before releasing to catch all `E0200`–`E0229` errors and resolve `W0201`–`W0206` warnings.

---

## 2. Pack and QA Troubleshooting

Symptoms seen while authoring packs and verifying scenes in RDR2 Story Mode (`D1`–`D4` and `F2`–`F10` reference the [2026-12-06 animation and contact audit](https://github.com/fallenclocks/backlot/blob/main/docs-internal/audits/2026-12-06-animation-and-contact-audit.md); see the [Live QA Guide](/start/live-qa-guide/) for reading native traces):

| Symptom | Cause | What to do |
| :--- | :--- | :--- |
| Pack lints clean and scene starts, but no custom animation plays | `[assets] clips_dir` is omitted. The game session loads `.bclip` files only when `clips_dir` is set, and skips them silently otherwise (`D4`). | Add `clips_dir = "clips"` under `[assets]`. |
| Body animation plays, but fingers and face stay frozen | Clip uses a `bone_mask` with `preserve_cloth_hair = true`, which drops every track outside the 22 core body bones (`D1`). | Omit `bone_mask` on the clip, or use a full-body mask with `preserve_cloth_hair = false`. See [`[bone_masks.<name>]`](/animators/animator-guide/#bone_masksname--pack-namespaced-references). |
| Motion looks stepped / half frame rate | Linearly up-sampled `.bclip` (e.g., 30 fps doubled to 60 fps). | Run `backlot-cli smooth-clip clip.bclip --out clip.bclip`. |
| Pose dips toward idle between two non-looping nodes | Consecutive non-looping nodes fade out and in separately against the game pose (`D3`). | Make the first node `looping = true` until the edge fires. |
| Seated/lying scene floats or 3rd actor ignores alignment | Today only standing is supported (`F3`), and staging reads only roles 1–2 (`F2`). | Not fixable in pack data today ([What Works in the Game Today](/animators/animator-guide/#what-works-in-the-game-today)). |
| Held prop sits partly inside the hand | Authored attach pose was narrower than the game's prop model. Backlot pushes it out by up to 45 mm. | Check `PROP_REATTACH` in `live trace`; if overlap exceeds 45 mm, adjust the pack's attach offset. |
| Thumb hangs beside held prop or wrist bends sharply | Solver re-aims thumb sweep (`F10` / contact scenes only) and swivels the elbow for extreme hand targets. | Update build; check `r=` / `len=` on `PROP_ATTACH` in the native trace. |
| Non-player actor walks off mid-scene | Game AI script gave them a new task. | Engine anchors the actor (`HOLD_SETTLE`); frequent `HOLD_REPIN` lines indicate an external script keeps taking control. |
| Two characters overlap | Overlap is measured, not pushed apart (`F6`). | Adjust `pair_separation_m` or approach offsets. |
| `live status` never reaches `single_player_safe` or `live smoke` fails `anim_stream_play_stop` | Gate needs 30 clean Story Mode probes (or tripped on Online), or default dictionary failed to stream. | Wait 3–5s in Story Mode (restart if tripped); pass `--dict` and `--clip` known to exist in RDR2. |

---

## 3. Lint, Pack-Loader & Audit Diagnostic Reference (`E0200`–`E0229`, `E0720`–`E0725`, `E1001`–`E1010`)

| Code | Severity | Meaning & Fix |
| :--- | :--- | :--- |
| `E0200` | Error | Check the highlighted TOML syntax or field type against `schemas/manifest.schema.json`. For semantic errors, use the reported field path. Supported `schema_version` values are `1` and `2`. Each `intensity_rate_range` must be ordered within `0.1` to `4.0`. |
| `E0201` | Error | Invalid `pack.id`. Must be dot-namespaced lowercase ASCII/digits/hyphens (e.g., `acme.grappling-core`). |
| `E0202` | Error | Invalid SemVer 2.0.0 string in `pack.version`, `dependencies.*`, or `conflicts.*` (e.g., use `1.0.0`, `^1.0.0`, `>=0.1.0`). |
| `E0203` | Error | Pack defines no content (`[[scenes]]`, `[[overrides]]`, `[[distributions]]`, `[[anim_layers]]`, `[contact_profiles]`, or `[sockets]`), or `scenes[i].entry_node` does not match any node ID in `[[scenes.nodes]]`. |
| `E0204` | Error | Edge `from` or `to` references an unknown node ID. |
| `E0205` | Error | Clip, IK pin (`source_role` / `target_role`), or window references a role slot not declared under `[[scenes.roles]]`. |
| `E0206` | Error | Clip references an undefined `bone_mask` key. Define `[bone_masks.<name>]` in `manifest.toml`. |
| `E0207` | Error | IK pin with `target_kind = "role_bone"` is missing `target_role` or `target_bone`. |
| `E0208` | Error | Invalid IK `weight_curve` point: timestamps must be monotonically non-decreasing within `[0, duration_sec]` and weights within `[0.0, 1.0]`. |
| `E0209` | Error | Numeric range error: `max_knee_flex_deg` outside `[0, 90]`, `duration_sec <= 0` (or non-finite), `pair_separation_m` outside `[0.25, 3.0]`, or window has `start_sec >= end_sec` / `end_sec > duration_sec`. |
| `E0210` | Error | Duplicate `scene.id`, duplicate `role.slot` within a scene, or duplicate `node.id` within a scene. |
| `E0211` | Error | *(Legacy)* Cross-pack dependency/conflict issues now emit `E0220`–`E0224` across both multi-pack lint and runtime pack loading. |
| `E0215` | Error | Duplicate `overrides[i].id` within the same pack. |
| `E0216` | Error | Invalid `overrides[i].target_scene`; must use `<pack.id>:<scene_id>` format (e.g., `acme.grappling-core:cqc_wall_pin`). |
| `E0217` | Error | Empty `overrides[i].target_node`. |
| `E0218` | Error | Empty `bone_mask` inside `overrides[i].clip_replacements`. |
| `E0219` | Error | Invalid `bclip_path` (must be relative, non-empty, `.bclip` extension, no `..`), missing clip source (`bclip_path` or `anim_dict`+`anim_clip`), or `prop_attach`/`garment_state` keyframe missing required fields. |
| `E0220` | Error | Multi-pack loader: a pack's `[dependencies]` entry is missing from the packs directory. |
| `E0221` | Error | Multi-pack loader: invalid SemVer requirement or installed dependency version does not satisfy the range. |
| `E0222` | Error | Multi-pack loader: two installed packs match a `[conflicts]` SemVer range. |
| `E0223` | Error | Multi-pack loader: duplicate `pack.id` across multiple pack subdirectories. |
| `E0224` | Error | Multi-pack loader: circular `[dependencies]` cycle among packs. |
| `E0225` | Error | Multi-pack loader: no `manifest.toml` files found in directory, unreadable file, TOML parse error, or inner manifest lint error. |
| `E0226` | Error | Invalid `[[distributions]]` rule (empty `id`, `chance` outside `[0.0, 1.0]`, invalid flag/wearable/archetype token, or empty `add_tags`). |
| `E0227` | Error | Invalid `[[anim_layers]]` spec (empty `id`/clip/mask, non-positive `rate`, invalid condition operator/range, or nesting depth > 16). |
| `E0228` | Error | Unknown `contact_profile` reference or invalid body-proxy part name in `[contact_profiles.<name>]` / `[[scenes.nodes.contact_rules]]`. |
| `E0229` | Error | Invalid `[sockets.<name>]` definition (empty socket name/`parent_bone` or invalid `proxy_part`) or `kind = "bone_to_bone"` / `corridor_align` contact anchor error. |
| `E0720` | Key Clip Error | Could not load the input clip. Check the path and binary format. |
| `E0721` | Key Clip Error | Could not read or resolve the key file. Check access, UTF-8 encoding and the 1 MiB limit. |
| `E0722` | Key Clip Error | Unsupported clip or invalid keys. Check the [key format and track requirements](/animators/first-pair/#how-the-keys-work). |
| `E0723` | Key Clip Error | The edited clip could not be encoded. Inspect the reported clip data error. |
| `E0724` | Key Clip Error | Choose a resolvable `.bclip` output whose path and backup both differ from the key source. |
| `E0725` | Key Clip Error | Could not write the clip or backup. Check directory permissions and file locks. |
| `E1001` | Audit Error | `backlot-cli audit`: Unexpected inter-body penetration or over-budget `surface_contact` squish depth. |
| `E1002` | Audit Error | `backlot-cli audit`: Ground sink violation (foot/pelvis penetrates below floor plane). |
| `E1003` | Audit Error | `backlot-cli audit`: IK tracking error / hovering pin beyond tolerance. |
| `E1004` | Audit Error | `backlot-cli audit`: Limb pole flip detected between frames. |
| `E1005` | Audit Error | `backlot-cli audit`: Joint range-of-motion (ROM) violation. |
| `E1006` | Audit Error | `backlot-cli audit`: Planted foot skate violation. |
| `E1007` | Audit Error | `backlot-cli audit`: Angular velocity spike or looping clip seam discontinuity. |
| `E1009` | Audit Error | A motion check exceeded its limit or lacks valid playback samples. Inspect the check ID, clip time and role in the review. |
| `E1010` | Audit Error | The expectations file could not be read or validated. Check its schema, scene selection, bone tracks and time bounds. |
| `I1000`–`I1002` | Audit Info | `backlot-cli audit`: Summary metrics, JSON report output, and 4-panel SVG contact sheet export status. |
| `I1003` | Audit Info | `backlot-cli audit`: Minimum clearance (mm) the hand holding a corridor probe keeps in front of the opening's entry plane on the solved pose, and how many pairs had the probe depth capped for hand clearance. A negative clearance fails the pair ("hand holding the probe reaches … past the opening's entry plane"). |
| `W0201` | Warning | Orphaned graph node unreachable from `entry_node` via `[[scenes.edges]]`. |
| `W0202` | Warning | Non-standard `[blender]` convention (recommended: `coordinate_space = "z_up_rh"`, `forward_axis = "-Y"`). |
| `W0205` | Warning | Override entry has an empty payload (no `clip_replacements`, `audio_cues`, `facial_expression`, or `camera_hint`). |
| `W0206` | Warning | Bare `bone_mask` name collision across multiple loaded packs; qualify with `<pack.id>:<mask_name>`. |
| `W0208` | Warning | A held prop (`grasp_archetype` socket with `prop_dimensions_m`) feeding a `corridor_align` contact is too short: even gripped as far toward its base as the prop allows, the hand would reach the opening before the contact's max depth, so the engine caps the depth at the free tip length minus a 15 mm standoff. Use a longer prop or a lower `max_depth_m`. |

## Offline contact signoff

Run from the workspace root with Python 3.11 or later and two CLI builds that
support `audit --contact-trace`.

```powershell
python tools/dev/contact_matrix.py old.exe new.exe --signoff --out-report target/contact.json --out-markdown target/contact.md
```

Signoff runs the full ordered build matrix at 30, 60 and 120 Hz in each of
`default`, `stage1` and `preview`. A partial `--fps` list is invalid. Each
direction is compared separately at each clock. Both reports must contain
every manifest role in each pose and at each playback support tick. The
ordered role tuple records the two varying build slots. The audit fixes any
additional roles at `preset_average`, so this gives no evidence for other
builds in those slots. Solo scenes vary only the first role.

The checked-in `tools/dev/contact_signoff.toml` has two parts. Its
`[surface_budgets]` table holds the **approved** body-surface budgets:
at least 2 mm clearance outside contact, a 0–2 mm gap for intended contact,
1–6 mm compression and at most 10 mm² residual overlap on custom bodies,
1.4 ms CPU per scene at p95 and a six-case review sample. They are validated
and reported, but evaluating them needs surface measurement, which the
proxy metrics here do not provide yet. Its `[[band]]` entries are
**proposed** exploratory proxy limits.
Use `--bands path.toml` with `--signoff` to supply a reviewed set. Each
`[[band]]` selects a pack, scene, node, role and region. The inclusive
`start_sec` and `end_sec` window starts from the first playing sample.
For a `pin` or `effector`, `bone` selects the source and `max_mm` bounds the
absolute error between observed and requested gap. A reachable or unreachable
solve must still supply a measurement. The `pelvis_offset` region bounds
the length of the pelvis adjustment in millimetres. Foot pins and pelvis
offsets describe support and cannot establish contact at other regions.

JSON includes both builds' per-window peaks, worst ticks, counts and role
tuples. Markdown summarizes the candidate and comparison by clock and
variant. Exit 0 means no regression, coverage change or approved breach.
Existing audit failures and proposed breaches remain visible and can coexist
with a clean comparison. Exit 1 flags a regression, changed coverage or a
candidate breach of an `approved` band. Exit 2 means evidence is invalid,
including missing or duplicate observations, malformed transforms or
incomplete coverage. Without `--signoff`, comparison defaults to 60 Hz
and does not require traces. These checks are **offline-only**.
