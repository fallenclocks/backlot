# Tonic care in retail Story Mode · 2026-12-13

[Issue #42](https://github.com/fallenclocks/backlot/issues/42) remains **wired-but-unverified**. Strict replay passed **0 of 3** windows. The complete 150-tick window isolates missing rig measurements even with no stale or dropped rows. No valid contact interval was established.

## Tested setup

- Windows retail `RDR2.exe` 1.0.1491.50, Story Mode, single-player gate confirmed. Live smoke passed 5/5. The three reports used the unmodified `dev-fast` build of [#51](https://github.com/fallenclocks/backlot/pull/51) at [0e8dfb5](https://github.com/fallenclocks/backlot/commit/0e8dfb5275b0c936638dd14c20a745364a28f5cb). [summary.json](summary.json) records full revisions, checksums, actor generations, calibration, controls and teardown.
- Started the stock `tonic_care_feed` loop with player 69634 and a temporary local rancher 148289. Both were generation 1. The attachment trace identifies bottle 88920 on socket 28422. The calibration came from a same-session rig export for `p_bottlemedicine01x` (model `0x8D9AD9F0`). Its local capsule follows +Z at the exported pivot XY from 0 to 217.645 mm. The larger transverse half-extent gives a conservative 34.1132 mm radius.
- The known inventory consisted of one frozen, unattached `p_crate01x` (131905, model 78404028) on the hillside. Repeated checks agreed on identity, position and rotation. Every retained row matched the pose, solver, arm and scan tick. Ground support and participant attachments were excluded. The wider survey returned invalid handles. Clearance applies only to this box and capsule with linear endpoint sweeps. It cannot establish full scenery coverage or rendered surface separation.

## Unmodified captures

| File | Retained / requested | Ticks | Sequence | Dropped / stale | Min sampled clearance | First strict error |
| --- | ---: | --- | --- | ---: | ---: | --- |
| [Run 1](run01-report.json.gz) | 419 / 420 | 16912–17330 | 2–420 | 1 / 0 | 974.04 mm | Incomplete window |
| [Run 2](run02-report.json.gz) | 319 / 320 | 18163–18481 | 2–320 | 1 / 0 | 960.17 mm | Incomplete window |
| [Run 3](run03-report.json.gz) | 150 / 150 | 20681–20830 | 1–150 | 0 / 0 | 960.56 mm | Missing rig bindings or signatures |

All windows reached their requested limit. Each collector and separate strict replay exited 1 with `E1212`. The saved JSON stayed byte-identical across replays. Across the 888 retained rows, the native failure, hook error and caught SEH counters stayed at zero. All 888 lacked a complete rig sample. No missing observation was filled in.

### Wrist and contact

- The selected Stage 1 right arm had `observation.arm.wrist_clamped = true` on **888/888** rows. The [solver](../../../crates/backlot-stage/src/island_solver.rs) records whether the winning candidate exceeded a twist or swing limit. The flag does not distinguish those components.
- [96 independent skeleton reads](wrist.jsonl) covered side and front views, 48 each. Each line contains the bounding ticks and local `SKEL_R_Hand` quaternion in XYZW order. The default rotation was identity. Wrapping `degrees(2 * atan2(x, w))` to [−180°, 180°) gave 154.999997° to 155.000043° about local +X. The magnitude matches the 155° limit. The solver uses canonical −X for the right hand. These separate reads cannot determine pre-clamp demand, prove an axis conversion error or supply missing synchronized data. Inactive Stage 2 counters stayed zero.
- The solver reported `entry_contact` on **0/888** rows. The radial offset norm ranged from 84.00 to 166.90 mm. This is corridor telemetry. Strict contact needs the measured tip and lip midpoint. Neither the required 11 contact observations nor approach and release could be verified. The clamp during valid contact remains untested.

### Temporary diagnostic builds

Two subsequent local builds marked early returns in [rig capture](../../../crates/backlot-native/src/pose_capture/rig.rs) and [surface sampling](../../../crates/backlot-native/src/lib.rs). They kept the single-player gate and all thresholds intact. Their samples are separate from the three reports.

1. Generation 2 retained 95/96 rows. All 95 reached the left-foot surface query after the arm, face, lip, heel and ankle checks, then returned no hit record (marker 42). The function commits rig bindings only after both terrain checks succeed.
2. Generation 3 used a new temporary rancher of the same model after the previous one despawned. All 96/96 rows returned marker 61. The downward query received a zero shape-test handle. An unavailable call had its own marker 62. The result lookup was never reached. The cause of the zero handle remains unknown.

### Controls and teardown

Full CLI evaluation stopped at the existing rig error for each modified copy of run 3. A separate offline harness compiled the merged [clearance](../../../crates/backlot-cli/src/qa_cli/strict/clearance.rs) and [replay](../../../crates/backlot-cli/src/qa_cli/strict/replay.rs) modules with the same `ROUNDING` constant and called `replay::validate(root, samples)`. All three retained sequences passed this geometry check. It cannot detect an omitted leading sequence number. The full collector detected both such omissions.

| Independent change to a copy, zero-based | Geometry validator |
| --- | --- |
| Set the box center to the first observed tip | Rejected overlap with 131905 at sample 0 |
| Remove sample 75 | Rejected discontinuity at sample 75 |
| Decrement the scan tick at sample 74 | Rejected mismatched ticks at sample 74 |

Guarded cancellation of a separate capture stopped at sequence 18 with one initial gap. At tick 28219 a further read returned zero new rows and the same sequence. Explicitly stopping the looping scene in each generation produced successful `PROP_DETACH` and `AI_RELEASE` events and zero active scenes. This tested requested stop and normal capture limits. The loop has no observed natural scene ending in this run. The game exited via its quit prompt without a manual save. The temporary deployment and diagnostic DLLs were removed from their live locations and the prior Backlot safe-mode file restored. Source edits for diagnostics were reverted.

## Replay from the repository root

The gzip files preserve the original JSON bytes and contain no local paths, memory addresses or game assets. The SHA-256 values in [summary.json](summary.json) refer to the decompressed files. This PowerShell example uses a new temporary directory and the clean CLI.

```powershell
cargo build --locked --profile dev-fast -p backlot-cli
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$evidence = 'docs-internal/evidence/2026-12-13-issue42-tonic-story'
$replayDir = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ([guid]::NewGuid().ToString()))
foreach ($run in (Get-Content "$evidence/summary.json" -Raw | ConvertFrom-Json).runs) {
    $path = Join-Path $replayDir.FullName $run.report
    python -c "import gzip, pathlib, sys; pathlib.Path(sys.argv[2]).write_bytes(gzip.open(sys.argv[1], 'rb').read())" "$evidence/$($run.report).gz" $path
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if ((Get-FileHash -LiteralPath $path).Hash -ne $run.sha256) { throw 'Report hash mismatch' }
    $output = & ./target/dev-fast/backlot-cli.exe qa evaluate-live-report $path --scenario tonic-care --strict --format json
    $rc = $LASTEXITCODE
    $result = $output | ConvertFrom-Json
    if ($rc -ne 1 -or $result.ok -or $result.diagnostics[0].code -ne 'E1212' -or $result.diagnostics[0].message -ne $run.diagnostic.message) { throw 'Replay changed' }
    $result.diagnostics
}
```

Strict workspace Clippy passed and all 1,141 workspace tests passed with zero ignored on the restored source. The unchanged historical Gen 21 report passed legacy evaluation and failed strict evaluation as expected.

## Next checks

Trace why the surface probe starts with a zero handle on this build. Compare requested and applied wrist twist and swing, the grip frame and target corridor alignment on the same tick. Exercise the capture start between plan sampling and publication to reproduce the leading gap. Keep the missing-data and wrist checks intact. Repeat the full retail window and negative controls after the rig and contact measurements are available.
