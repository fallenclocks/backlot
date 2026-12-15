---
title: "Review your first paired animation"
description: "Generate a turn and nod, inspect both roles in a local HTML review and catch a wrong pose with the Backlot CLI."
---

Build a four-second scene from a Backlot checkout with Rust and Cargo. You can run the whole exercise without Blender or a game. This is **offline-only** evidence of the simulated poses. In-game playback still needs a separate test.

## Create and review the pair

Start PowerShell in the repository root. Use a fresh output folder so the starter can create `hello`. Keep this PowerShell session open.

```powershell
cargo build --profile dev-fast -p backlot-cli
if ($LASTEXITCODE -ne 0) { throw "CLI build failed" }
$cli = (Resolve-Path ".\target\dev-fast\backlot-cli.exe").Path
& $cli new pair hello --dir "./motion-demo"
if ($LASTEXITCODE -ne 0) { throw "Could not create the pair" }
Set-Location "./motion-demo"
& $cli audit hello --expect "hello/expectations.toml" --review "review.html" --matrix full --fps 60 --format json
$LASTEXITCODE
Invoke-Item ".\review.html"
```

Stay in `motion-demo` for every rerun. The seven files in `hello` are `README.md`, `manifest.toml`, `expectations.toml`, two editable key files in `keys/` (`initiator.toml` and `target.toml`) and two baked `.bclip` files in `clips/`. The audit writes `review.html` beside the pack. Open it in a browser. It needs no network connection. Omit `--format json` for readable console messages or add `--out-report "audit.json"` to save the detailed report.

## Read the motion

Expect exit code `0`. Choose a pair in the browser and select a head check under **Motion checks** to jump to its sample. The full matrix assigns five builds to each role in all 25 ordered combinations. Look for **10 / 10** on each pair.

| Clip time | Initiator head | Target head |
| --- | --- | --- |
| 1 s | Turns +35° around Z | Neutral |
| 3 s | Neutral | Nods +22° around X |
| 4 s | Holds +8° around Z | Holds −6° around X |

These six local rotations have a 1° tolerance. The distinct final angles catch a wrap back to frame zero. The other four checks allow each foot up to 5 mm of horizontal drift across the take.

### Compare versions and save metrics

Give each run a separate HTML filename. In the newer review, choose **Open reference** and select the earlier HTML file locally. The ghost overlay requires matching pack, scene, ordered builds, roles, clip duration and IK mode. It uses the nearest positive clip time. Each run labels its own peak, so two peak values can describe different moments.

For a smaller JSON file, add `--out-report "audit.json" --metrics-only`. The report sets `keyframes_omitted` to `true` and leaves `keyframes` arrays empty. It keeps scalar metrics, issues, `motion_checks`, ticks and available world-space evidence points in meters (`witness_m`). Sampling fps and the HTML review stay unchanged. This option requires `--out-report` and cannot be combined with `--contact-trace`.

## Edit the turn and catch the change

Open `hello/keys/initiator.toml`. At frame 30, change the Z angle from `35.0` to `20.0` and save. Leave `hello/expectations.toml` unchanged. From `motion-demo`, bake the new angles into the binary clip and rerun the audit.

```powershell
& $cli key-clip "hello/clips/turn_and_nod_initiator.bclip" --keys "hello/keys/initiator.toml" --out "hello/clips/turn_and_nod_initiator.bclip" --format json
if ($LASTEXITCODE -ne 0) { throw "Clip edit failed" }
& $cli audit hello --expect "hello/expectations.toml" --review "review.html" --matrix full --fps 60 --format json
$LASTEXITCODE
```

Expect a nonzero exit code and `E1009`. Refresh the browser and select the failed initiator head check at 1 s. At one second the head turns 20°, about 15° short of the expected 35°. Restore `35.0` in the key file and run both commands again. Check for exit code `0` and refresh to see all ten checks pass.

Each successful in-place edit saves the previous clip as `hello/clips/turn_and_nod_initiator.bclip.bak`. The next edit replaces that backup. Use a separate `.bclip` output path to keep the original intact.

### How the keys work

Here is a minimal example for a four-second turn and return at 30 fps. The starter adds keys at frames 60 and 90 and ends at +8°.

```toml
schema_version = 1

[[rotation]]
bone = "SKEL_Head"
interpolation = "smooth"
keys = [
    { frame = 0, degrees_xyz = [0.0, 0.0, 0.0] },
    { frame = 30, degrees_xyz = [0.0, 0.0, 35.0] },
    { frame = 120, degrees_xyz = [0.0, 0.0, 0.0] },
]
```

- Use a non-looping, non-additive T-pose clip. A UTF-8 key file can hold 1–64 distinct canonical bones in up to 1 MiB. Each needs exactly one existing rotation track covering every frame.
- Give each bone at least two keys in strictly increasing order from frame 0 to the last frame. Use the clip’s frame rate even when auditing at a higher rate. Angles are finite local intrinsic XYZ degrees.
- The default `smooth` eases into and out of each pose. `linear` keeps angular speed constant between keys. Both interpolate orientations along the shortest quaternion arc. Repeat a pose to hold it still.


## Write your own checks

Keep the three header fields at the top of the file. This example shows one check of each kind. The hand contact is for a different take where the hands meet. The starter never asks the actors to touch.

```toml
schema_version = 1
pack_id = "mod.hello"
scene_id = "turn_and_nod"

[[rotation]]
id = "initiator_head_1s"
role = "initiator"
bone = "SKEL_Head"
at_sec = 1.0
degrees_xyz = [0.0, 0.0, 35.0]
tolerance_deg = 1.0

[[plant]]
id = "initiator_L_foot"
role = "initiator"
bone = "SKEL_L_Foot"
from_sec = 0.0
to_sec = 4.0
max_drift_mm = 5.0

[[contact]]
id = "palm_markers"
role = "initiator"
bone = "SKEL_R_Hand"
other_role = "target"
other_bone = "SKEL_L_Hand"
offset_m = [-0.12, 0.0, 0.0]
other_offset_m = [0.12, 0.0, 0.0]
from_sec = 1.6
to_sec = 2.4
max_gap_mm = 20.0
```

Use 1–256 checks with unique, nonblank IDs, declared roles and canonical bone names. All numbers must be finite. Limits are nonnegative. Times must lie inside the clip, including its endpoints. The audit rejects out-of-range windows instead of clipping them.

- **Rotation** compares the bone relative to its parent with the XYZ Euler target in degrees. The tolerance applies to the total angular error and can be at most 180°. Use one authored rotation track on a non-root bone, even for a neutral pose. Time zero is unweighted alignment. The first weighted sample at 60 fps is about 0.0167 s. Pick a positive time within half a tick of a weighted sample.
- **Plant** measures the greatest XY distance from the first sampled position in the window. A foot that slides out and returns still counts.
- **Contact** measures the greatest 3D gap between points on two distinct roles. Each optional XYZ offset is in meters along that bone’s local axes and defaults to its origin. Both window checks need `from_sec < to_sec` and at least two weighted samples. A window ending at clip duration must include the final pose.

## Fit a paired reach

Start with the [paired reach exercise](https://github.com/fallenclocks/backlot/tree/main/tools/dev/paired-reach). Bake its two arm and head key sheets first. The original starter only animates the heads, so asking the solver to bring the resting arms together can pull them into unnatural poses.

The exercise adds this optional table to the schema v2 `shared_origin` node in `manifest.toml`. Keep the matching `[[contact]]` check above in the separate expectations file. It measures the gap independently of the correction.

```toml
[scenes.nodes.paired_hands]
role = "initiator"
bone = "SKEL_R_Hand"
offset_m = [-0.12, 0.0, 0.0]
other_role = "target"
other_bone = "SKEL_L_Hand"
other_offset_m = [0.12, 0.0, 0.0]
from_sec = 1.6
to_sec = 2.4
blend_sec = 1.1
max_correction_m = 0.22
```

- Choose two distinct scene roles and one `SKEL_L_Hand` or `SKEL_R_Hand` per role. Each hand-local offset must have length at most 0.25 m. Leave the selected arm chains free of competing IK pins and effectors.
- Use a positive hold interval and positive blends in clip seconds. Both blends must fit inside the take. Here the correction starts at 0.5 s, holds from 1.6 through 2.4 s and ends at 3.5 s.
- Set `max_correction_m` above zero and at most 0.35 m. The solver preserves limb lengths and wrist directions. A limited or unreachable correction can leave enough gap to fail the check. Adjust the authored reach before increasing the limit.

During the blend, automatic breathing and sway ease out on the torso and participating clavicle, then return smoothly. Unrelated effects continue. Runtime support is **wired-but-unverified**. The exercise provides **offline-only** measurements.

## Replace the takes

Keep the generated manifest as a template. Replace the files under `hello/clips` or edit their `bclip_path` values. The starter uses 121 keys at 30 fps including both endpoints. Author both roles around one origin in meters with +X to the character’s left, −Y forward and +Z up. Use local T-pose rotations.

- Select exactly one `shared_origin` scene matching the pack and scene IDs. Use two distinct required roles, one non-looping node with a positive duration, no edges and only `open_ground`. Give each role an open-ground posture with zero surface offset and no facing override.
- Keep `pair_align_facing = false`. Optional capture radius is 0.25–2 m and warp duration is 0.05–1 s. Use one pack-local non-looping `.bclip` per role with `shared_origin_full_body`, equal positive durations and matching positive rates. Leave native animation dictionary and clip names empty.
- Allow time for alignment and playback within the 10-second simulation cap per pair. A gap or a missing final sample fails the checks even if an earlier pose matched. Shorten the take if playback runs out of time.

Next, [import two roles from a GLB](/animators/motion-import/#import-two-roles-from-a-glb-in-blender), [check BVH or pose JSON](/animators/motion-import/#check-a-bvh-or-pose-json-capture) or [import a named HKX take](/animators/motion-import/#import-a-named-hkx-take-offline). Update the checks to match the new motion before comparing builds.
