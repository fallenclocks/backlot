# Implementation order after the four reviews

14 December 2026 · RDR2 Story Mode · Planning baseline `9f62554`

## Release decision

Keep one RDR2 build, one game writer and one solver shared with headless tests and Blender. Prove a reversible interaction on vanilla actors while working independently on native imports. Include the [day-one adult scene and recovery checks](day-one-cast-and-recovery.md) in the first release. An ordinary bundled scene can teach the controls. It covers neither adult-scene admission nor wardrobe recovery.

The four reviews describe different parts of the same failure. A file can convert, a command can be submitted and a collision check can pass while the player sees the wrong motion or no visible change. Report each result separately. Never infer success from an earlier step.

## Work in order

1. **Preserve actor and session ownership.** Revoke pending actions before cleanup. Reject stale completions and never substitute a nearby actor. On ordinary shutdown, require positive restoration and successful draining of callbacks, workers and reads before transferring ownership. Cover a timed-out preparation, an outfit still pending and a stalled callback. On a latched unsafe transition, make zero game calls, including cleanup. Keep unresolved state visible. The current core and shim need a coordinated change before active reload can meet this contract.
2. **Make failures reproducible offline.** Record the first unexpected collision exceeding the configured budget and the worst one, with the same sample supplying both depth and body parts. Track both role assignments and cumulative drift during planted intervals. The reviewer's exchanged head tracks and 100 mm displacement each passed the existing collision matrix. Add independent gates for the correct actor performing each beat, planted support, required contacts and both final samples at 30, 60 and 120 Hz. Preserve the existing collision budgets.
3. **Find the first divergent stage before tuning.** Compare the same timestamp in source FK, encoded readback, target FK, entry placement, fit, pose blend, floor correction and final evaluation. Record invocation, weight, skipped goals and actual corrections. Distinguish a missing T-pose rejection from a reimport that plays and collides. The first threshold crossing is a search window. Only a comparison against earlier stages can identify a cause.
4. **Start the host boundary with observations.** Define one internal Rust service for post-command transform readback. Give each batch a session, scene, cancellation generation, actor incarnation, binding revision, tick and evaluation phase. Keep the current tonic-specific checks. Add paired capture without a prop and a cup path with one logical cup, explicit holder changes and continuous support. Replay the same captured samples through both readers before any live cutover. Only one path owns leases, calls plugins or writes. Preserve Lua and C v0.12.
5. **Join the workflow in Cast.** The companion manages files and background conversion. F4 confirms actors and their independent selections, swaps tracks, requests wardrobe choices for one play, and keeps recovery reachable after a toast disappears. Label untested pairs separately and block known-incompatible combinations. Run the timing control, a supported private import and the opted-in wardrobe route in one planned session. Score each independently. The seated cup handoff remains the first complete reference interaction.
6. **Advance native imports only on evidence.** Continue private validation without installing a loader. Require a supported activation path consistent with Story Mode confirmation, independent YDD and YTD owner and entry resolution, typed registry membership, exact appearance recovery and visible proof on one actor at a time with an unchanged bystander. The asset review found no qualifying consumer. Keep the [registration experiments](asset-consumption-88.md) separate from release evidence.

## Portability decisions

Keep the RAGE host boundary internal for now. A separately released `rage-ext` becomes worthwhile when a second RAGE consumer can use the same tested service and independent updates reduce the work. Backlot keeps animation semantics and rig calibration. Sledgehammer can provide replaceable Windows tooling. Keep public builds independent of private projects.

GTA VI remains the primary follow-on. If Fable is available and permitted first, time-box an optional FableExt study to five engineer-days after the RDR2 reference is recorded. Start with offline replay, then one actor's measured motion, reversible application, two-actor synchronization and cancellation. Stop at the first missing prerequisite. Neither Fable nor a binary host split blocks RDR2.

## Offline evidence from the combined checkout

The F4 Preview tests reproduced a pending coat request surviving Cancel before Play. Cancel now clears it. A fresh opt-in still works. An outstanding recovery blocks another request. These tests use mock actors. They do not establish full wardrobe recovery in the game.

For each private take, run `backlot-cli audit <pack> --matrix full --fps 60 --contact-trace --out-report <report> --format json`, then repeat with only `--stage1-ik` added. Neither run enables canonical pelvis or blend clearance. The historical reports call the second mode “raw”.

| Take | Default | Stage 1 IK | Interpretation |
|---|---:|---:|---|
| 253 · Headpats 1_1 | 25/25 | 25/25 | Collision control. Contact accuracy remains unproved. |
| 254 · Headpats 1_2 | 12/25 | 11/25 | Role order changes the result. |
| 241 · reimport | 0/25 | 0/25 | The earlier archived input failed a missing T-pose check separately. |

All 150 ordered-pair results, budgets and numerical metrics matched the prior reports. No explicit IK pin samples were judged. The new `first_unexpected_penetration_over_budget` flag identified 77 crossings of the 15 mm limit. Each flag and its corresponding `worst_penetration` matched the depth and parts of a contact in its saved frame. These are proxy measurements.

- Take 254, average 5 ft 10 in to muscular 6 ft 2 in, default mode. The first excessive overlap at tick 34 involved the initiator's chest and the partner's right hand (24.168 mm). The worst at tick 35 involved the left hand (28.536 mm). Reversing the cast reduced the peak to 0.383 mm. Start the next comparison before tick 34.
- Take 241, two heavy actors, default mode. The first belly overlap over budget was 29.527 mm at tick 35. It peaked at 240.804 mm at tick 246. With Stage 1 IK the peak was 240.716 mm at tick 122. Trace this separately from the hand case.

### Checks the current audit misses

In the supplied synthetic control and two deliberately corrupted variants, the collision checks passed 25/25 for each. A separate 60 Hz check of head rotation relative to the neck at fixture ticks 80 and 200 matched the intended roles in 25/25 controls and 0/25 exchanged tracks. Sampling foot displacement from tick 40 every 20 ticks through tick 240 showed a maximum of about 0.006 mm in the control and 100 mm in the shifted variant. These are exploratory measurements. Production checks need authored beats and support intervals for each take.

The host review replayed the [tonic recheck](evidence/2026-12-13-issue42-tonic-recheck/summary.json). Both readers agreed on the first failure category in all seven negative windows. There were 1,896 of 1,900 samples and zero strict passes. Require a positive control before accepting the new reader. The ScriptHook shutdown path currently discards a restoration result and the shim can advance after the preparation timeout. A separate callback drain cannot prove successful restoration.
