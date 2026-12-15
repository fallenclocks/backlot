# Animation engine review

[Review brief](animation-engine-review-prompt.md) · 14 December 2026 · Reviewed revision `9f62554f`

## First experiment tomorrow

**Find the first frame where Headpats 1_2 diverges from its authored motion, before changing any solver parameters.**

Take one failing ordered build combination, its reverse, and a passing combination. Replay the same three combinations with Headpats 1_1. Run take 241 separately as the severe failure case.

Freeze the input files, reference poses, build measurements, initial placement, timestep sequence and executable hash. Capture every intermediate pose from import through final forward kinematics (FK). Record the previous clean frame, first unexpected penetration exceeding 15 mm, and peak penetration independently.

The first question is whether the characters were already incorrectly positioned **before the solver attempted a correction**.

## What I verified

I reviewed the `night-combine88` worktree at `9f62554f`, ran 32 synthetic Python tests and performed eight offline audits using its existing `dev-fast` executable.

| Experiment | Result |
|---|---:|
| Timing control, default, 30/60/120 Hz | 75/75 |
| Timing control, Stage-1 IK, 30/60/120 Hz | 75/75 |
| Deliberately exchange the two head-animation tracks | **25/25** |
| Introduce 100 mm of lateral pelvis displacement | **25/25** |

The last two results are particularly revealing.

- **Role inversion escaped detection.** In the modified control, the wrong actor performed the 34.95° turn and the other performed the 21.97° nod. Every build combination passed.
- **Both feet slid 100 mm.** The introduced pelvis displacement appeared exactly once in the reconstructed pose. Both actor roots stayed fixed. The unchanged leg rotations carried the feet along, with peak skate around 60 mm/s, below the existing 85 mm/s budget.

The current audit can therefore pass materially incorrect performances.

Local evidence includes the [measured results](../../../../visualizations/2026/12/14/01a276fb-9b07-7841-8ea4-e2e64941b8c4/pair-review-evidence.json) and [synthetic packs and all eight audit reports](../../../../visualizations/2026/12/14/01a276fb-9b07-7841-8ea4-e2e64941b8c4/pair-review-offline.zip). These files are stored outside the repository on the review machine.

These experiments are **offline-only**. I did not have the private imports or run RDR2. The review experiments left the repository unchanged.

## 1. Ranked hypotheses

The raw/default peak differences are 1.40 mm for Headpats 1_2 and 0.08 mm for 241. Those differences suggest the dominant failure survives the tested intervention. They cannot establish that the solver ran, that it affected the failing body parts, or that the peaks occurred on the same frame.

There is also a provenance problem. The [audit CLI](../crates/backlot-cli/src/audit_cli.rs#L47) has no `--raw` option in this revision. Recover the exact configuration or patch that produced those results before assigning meaning to that comparison.

| Rank | Hypothesis | Predicted observation | Falsifier |
|---|---|---|---|
| 1 | Shared placement becomes infeasible on target proportions | Source spacing is correct. Target FK introduces torso overlap before corrective IK. | Independent target FK remains clear until a later stage. |
| 2 | Contact intent is missing or the fitter addresses the wrong region | Important contacts have zero active goals, or corrections affect unrelated limbs. | Required goals are active, correctly positioned and cover the failing regions. |
| 3 | Import loses relevant reference-frame, scale or helper motion | Independent source FK disagrees with clip readback before target adaptation. | Both roles and their directed relative vectors agree across the entire take. |
| 4 | Collision proxies overstate penetration | Independent surface measurements disagree with proxy depth or its contact location. | Evaluated surfaces reproduce the same intersection. |
| 5 | Solver correction is ineffective or subsequently invalidated | An active correction improves its intermediate residual, then blending, grounding or partner motion reopens it. | The final composed pose preserves the correction and passes the intended constraint. |
| 6 | Native application overwrites or misinterprets the pose | Offline output is correct and retail bone observations diverge after submission. | Synchronized native observations match the submitted pose. |

For 241, I would prioritize placement and torso geometry particularly strongly.

**A useful geometric deduction** follows from the largest capsule radius I measured in the canonical audit matrix, 110 mm. Capsule–capsule penetration cannot exceed the sum of the radii, or 220 mm here. Assuming the December 14 run used the same presets and collision implementation, a 240.8 mm penetration necessarily involves at least one pelvis, belly or chest ellipsoid.

That substantially narrows the investigation. A wrist-to-head adjustment alone cannot directly resolve that collision.

[Collision implementation](../crates/backlot-stage/src/body_proxy.rs#L1024) · [Tested volume combinations](../crates/backlot-stage/src/body_proxy.rs#L1864)

The archived 241 rejection remains a separate admission failure. The reimport's zero ROM violations establish little about inter-character clearance.

## 2. Three important implementation findings

### The shared fitter is narrower than the product requires

[shared_fit.rs](../crates/backlot-stage/src/shared_fit.rs#L299) calculates a wrist-to-partner-head residual, fading its influence from full strength at 210 mm to zero at 340 mm. It assists reach through the spine and clavicle, then projects the hand and forearm away from the skull.

That is a useful specialized correction. It does not solve general two-person contact.

It also samples the partner's original head before the partner's final corrections. Measure the difference between that predicted head and the final composed head.

The [timing control](../tools/dev/pair_control.py#L23) omits child translations required by this fitter. Its successful playback cannot validate the fitter.

### The audit has two distinct solver paths

The [default audit](../crates/backlot-stage/src/audit.rs#L353) discards `PRE_EXPR_IK` and evaluates explicit pins separately. The shared fitter executes earlier during [entry](../crates/backlot-stage/src/runner.rs#L13608) and [normal playback](../crates/backlot-stage/src/runner.rs#L7260).

Instrument each stage with eligibility, invocation count, active goals, weight, skip reason, input/output pose hash and measured correction magnitude.

Disable one stage at a time in both entry and playback. Compare identical frames and body-part pairs across runs.

### The audit can misidentify the offending parts

In [audit.rs](../crates/backlot-stage/src/audit.rs#L1888), the penetration score can come from the deepest unexpected collision while the displayed part names come from the deepest collision of either classification.

Fix that diagnostic first. Also separate approach, alignment and playback statistics. Preserve the underlying budgets.

## 3. First-divergence trace

Use one immutable sample identifier across the following boundaries.

| Boundary | Capture and invariant |
|---|---|
| Decoded source | Parent indices, bind transforms, local TRS, full affine world matrices, units and helper hierarchy. Preserve independently computed joint centers. |
| Encoded clip | Read actual bytes back. Compare translation, rotation and directed inter-role vectors against frozen references. |
| Retarget | Record target rest offsets, limb lengths, pelvis height, discarded translations and resulting FK. Verify bone lengths remain native. |
| Placement | Record both initial pelvis positions and headings, common placement transform, commanded actor roots and measured roots. |
| Solver | Capture pre-fit, post-fit, entry blend, guard, floor adjustment and final composed pose. Include each constraint residual. |
| Native application | Record requested, resolved, published and consumed bone transforms with actor generation and sample identity. |
| Observation | Capture independently evaluated bones, visible surfaces and presentation frame. Link them to the originating sample. |

Use meters, normalized XYZW quaternions and explicit parent-local, actor-local and world spaces throughout. Preserve Backlot's right-handed Z-up convention.

The [importer](../tools/blender/import_hkx.py#L342) changes basis and computes reference-relative rotations. Its [affine calculation](../tools/blender/import_hkx.py#L164) can preserve joint centers while losing information about stretched or sheared surfaces. Validate those claims separately.

### Root-motion invariant

Let $a_i$ be actor $i$'s first-frame planar pelvis position, $H_i$ its initial heading, $p_i(t)$ its encoded pelvis displacement, $C$ the common staging rotation, and $T$ the target actor's staged origin.

Before subsequent corrections, expect

$$
R_i=T+C(a_i-a_{\text{target}})
$$

$$
P_i(t)=R_i+C H_iH_i^{-1}(p_i(t)-a_i)+h_i\hat z
$$

where $h_i$ is the target's rest pelvis height.

The initial planar offset must cancel exactly once. A 100 mm authored displacement should yield 100 mm reconstructed displacement. A 200 mm result indicates duplication.

The current [localization](../crates/backlot-stage/src/runner.rs#L978) and [placement](../crates/backlot-stage/src/runner.rs#L13834) support this invariant. The synthetic displacement experiment confirmed it offline for the tested direction.

Track the head relative to the neck, both palms relative to their intended contact patches, and heel and toe positions relative to their supporting surfaces.

Record simulation tick, source time, shared clip time, interpolation indices and presentation frame separately. The [clip sampler](../crates/backlot-stage/src/bclip.rs#L710) uses normalized duration across $N-1$ intervals for non-looping clips.

### Example trace record

This abbreviated record uses the deliberately reversed control experiment. Missing fields are explicit.

```json
{
  "scenario": "reversed-heads",
  "mode": "offline-only",
  "simulation_tick": 80,
  "simulation_time_s": 1.3333334,
  "clip_time_s": null,
  "role": "initiator",
  "actor": {"id": 1, "generation": 1},
  "space": "head_relative_to_neck",
  "units": "degrees",
  "control_rotation_xyz": [0, 0, 34.95162],
  "observed_rotation_xyz": [0, 0, 0],
  "partner_rotation_xyz": [0, 0, 34.95162],
  "native_consumed_frame": null,
  "presented_frame": null,
  "result": "role_motion_mismatch"
}
```

For retail, a correct submitted pose followed by an incorrect consumed pose indicates an application failure. A correct consumed pose followed by an incorrect final observation indicates a later overwrite, provided the sample identities match.

The existing [live capture query](../crates/backlot-runtime/src/pose_capture.rs#L253) requires a particular player-held prop interaction. It needs a prop-independent observation path for these imports.

## 4. Preserve the performance while adapting reach

I recommend the following execution order.

1. **Placement.** Search bounded common staging adjustments using the entire take, including entry and exit clearance.
2. **Motion warping.** Distribute necessary trajectory corrections over unconstrained intervals. Preserve beat timing, anticipation, asymmetry and authored weight transfer.
3. **Support.** Establish heel, toe and seat contact windows. Measure accumulated displacement from the original support point.
4. **Coupled IK.** Resolve both contact endpoints against the same predicted pose. Allow weighted contributions from shoulders, spine and pelvis while respecting native lengths and limits.
5. **Final validation.** Recompute FK and all contact distances after blending, grounding and corrections.

This follows established work on [constraint-preserving motion retargeting](https://research.cs.wisc.edu/graphics/Papers/Gleicher/California/retarget-preprint.pdf), [footplant continuity](https://pages.cs.wisc.edu/~kovar/footskateCleanup.pdf) and [geometry-aware contact preservation](https://arxiv.org/abs/2109.07431).

One additional assumption needs challenging. The [canonical target skeleton](../crates/backlot-bridge/src/bones.rs#L650) derives upper-arm and forearm lengths from arm span. Two actors with identical spans can have different segment ratios. Test those independently against measured native rest offsets.

**Fallback policy.** Reposition when a bounded adjustment satisfies every required constraint. Select another authored variation when the original trajectory is incompatible. Decline when required contact, support, skeletal integrity or clearance remains infeasible.

A failure report should identify the role, actor, phase, timestamp, limiting constraint, measured residual, affected body parts, attempted corrections and smallest known feasible adjustment.

## 5. Compact regression matrix

| Test | Coverage | Required evidence |
|---|---|---|
| Timing control | Both role assignments, 30/60/120 Hz | Correct actor performs each authored peak |
| Headpats 1_1 | All 25 ordered pairs | Palm contact, timing, clearance and support |
| Headpats 1_2 | Passing, failing and reversed pairs | First divergence and measured correction |
| Take 241 | Original and reimport | Original rejected before acquisition, reimport diagnosed independently |
| Held-out rigs | Equal height with unequal reach, different torso depth and leg ratios | Correct adaptation or explicit decline |
| Timing faults | Uneven steps, 100–250 ms hitches, endpoint crossing | One shared phase, no skipped endpoint |
| Lifecycle faults | Missing reference, lost pose, cancellation, actor replacement | No stale writes or leaked ownership |

Report four independent outcomes for every run.

- Authored target error.
- Actual evaluated bone motion.
- Visible surface contact.
- Actor restoration and release.

Record expected and observed sample counts, p95, maximum, duration above budget and cumulative planted-foot drift. Missing required observations fail the corresponding gate.

Keep the existing 15 mm unexpected-overlap budget and all other current thresholds.

## 6. Carry the same solution into the cup handoff

The existing [handoff study](../crates/backlot-stage/src/prop_tracks/handoff_study.json#L185) already provides an excellent regression fixture.

| Contact | Full-strength ticks at 30 Hz |
|---|---:|
| Giver right hand | 1–72 |
| Recipient left hand | 52–165 |
| Recipient right hand | 60–165 |
| Table support | 156–180 |

That provides **13 ticks of simultaneous three-hand grip** and **10 ticks of overlapping hand and table support**.

Maintain one continuous cup transform. Define each grip in cup-local coordinates with position, orientation, compliance and permitted slip. Release the giver only after both recipient grips are established. Maintain chair and foot supports throughout drinking. Release the recipient after stable tabletop support is measured.

Cancellation should preserve whichever support is currently established, resolve the prop safely and release scene-owned state exactly once.

The [existing prop-track implementation](../crates/backlot-stage/src/prop_tracks.rs#L1) supplies offline targets. The [shared-origin validator](../crates/backlot-stage/src/manifest.rs#L1150) currently restricts these imports to one open-ground node. Extend the shared scene representation for furniture and contact scheduling while retaining one headless solver.

## 7. Three small implementation steps

| Priority | Change | Acceptance check |
|---|---|---|
| **P0** | Add stage provenance and first-divergence tracing. Correct worst-contact attribution. | Identify the exact first unexpected pair and frame. Deliberately exchanged head tracks fail the motion check. |
| **P1** | Add a translated, asymmetric synthetic pair with explicit palm contact, support windows and a distinctive final pose. | Detect doubled displacement, missed contact, cumulative foot drift and skipped endpoints at all three rates. |
| **P2** | Add prop-independent paired native observations, correlated with presentation and release. | Both actor generations and final poses are observed. Cancellation restores ownership. Missing observations fail. |

Only after P0 and P1 identify the failing boundary would I change the production solver. Keep the trace and comparison logic portable between headless execution and Blender.

## Story Mode acceptance checklist

Use the original timing control and Headpats 1_1 as the first supported import candidate. Both remain **wired-but-unverified** for this retail workflow. GTA VI requires independent validation.

- [ ] Confirm Story Mode safety and select the player and one nearby adult NPC in their ordinary native outfits.
- [ ] Record actor identities, generations, models, outfits, body measurements and starting transforms.
- [ ] Capture synchronized wide, side, opposite three-quarter and contact-closeup views with paired pose telemetry.
- [ ] Play the timing control. Verify the initiator's 35° turn at clip time 1 s and the target's 22° nod at 3 s.
- [ ] Reverse roles and repeat. Confirm identities, bodies and outfits remain attached to their original actors.
- [ ] Play Headpats 1_1 in both role assignments. Verify palm placement, contact duration, head clearance and weight transfer, and check foot stability.
- [ ] Compare submitted transforms, consumed bone transforms and visible motion using matching sample identities.
- [ ] Verify both final poses reach a presented frame before normal release.
- [ ] Cancel during approach, active contact and recovery. Exercise pose loss and actor replacement.
- [ ] Confirm player control, NPC behavior, collision, appearance and scene-owned resources recover correctly.
- [ ] Archive dated evidence with exact coverage counts. Fail missing observations and keep the feature open until retail evidence supports every required claim.
