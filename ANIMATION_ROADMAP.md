# Backlot animation roadmap

[Track the first release candidate in #38](https://github.com/fallenclocks/backlot/issues/38) · Decision record, 13 December 2026 · Baseline [729b764](https://github.com/fallenclocks/backlot/tree/729b764)

An animator authors a performance once. Backlot adapts it to the cast and setting, preserves intent, explains infeasible choices and plays it in a single-player game. The release criterion is **an interaction a player can finish and interrupt safely in RDR2 Story Mode**. Blender previews and headless tests must exercise the same solver.

This document sets implementation order. The [December 14 review decisions](docs-internal/review-decisions-2026-12-14.md) connect release checks with the current runtime and audit work. The [stage tracker](docs/src/content/docs/contributing/roadmap.md) records implementation and evidence. Older epics remain useful inventories. Their numbering does not imply release order.

## Product decisions

- Prioritize reliable in-game animation. Grow authoring, gameplay APIs and simulation alongside a working reference scene. Support a headless runtime and Blender without an installed game.
- Preserve authored timing, style, weight transfer, gaze and expressions. Let artists set authority per chain and contact. Support clip-driven, procedural and hybrid scenes. Infer contact windows from distance, normals, velocity and persistence, then let the author edit them.
- Give the integrating developer a policy for infeasibility. They can choose among approved repositioning, a compatible variation, relaxing an optional goal or declining. Default to decline when a required constraint cannot be satisfied. Never relax eligibility, skeletal integrity or forbidden intersections. Return the failing contact, limiting constraint, measured residual and smallest feasible adjustment where known.
- Support vanilla characters at the fidelity their rigs can demonstrate. Report standard vanilla, calibrated enhanced vanilla and custom-body capabilities separately, per region and outfit. Let a pack require a minimum tier.
- Support [opt-in adult scenes from day one](docs-internal/day-one-cast-and-recovery.md), including private import, paired playback, temporary wardrobe choices and verified restoration on completion, failure or cancellation. Keep adult content optional, consensual and restricted to positively verified adult humans. Unknown identities fail closed for those scenes. Enforce at every admission path and recheck after replacement. Creatures participate exclusively in SFW scenes. Ship original or licensed assets only.
- Use original reference performances, scripted Blender generation and visual review during development. Seek voluntary feedback through a small SFW Nexus preview once install, upgrade, teardown and distribution checks pass. The public sample can stay SFW while the first release supports authorized private imports.
- Fable is an optional portability experiment through FableExt and Sledgehammer. Establish its actual pose access, timing, available tooling and distribution permissions before committing to a release. Keep RDR2 as the first target. GTA VI requires independent evidence for every capability.

## What the baseline proves

The [Gen 21 report](docs-internal/evidence/2026-12-08-epic34-phase3-phase4/gen21_qa_summary.json) has 120 captured frames and ten contact probes for one target. Mean radial error was 9.707 mm, p95 and max 19.51 mm. Preserve the original ten-gate result as historical evidence. The 15-second three-actor lock was a separate [Gate 0 experiment](docs-internal/adr/ADR_EPIC34_GATE0_NATIVE_SCENE_AUTHORITY.md). Neither measures final skin geometry.

At the baseline the QA parser ignores strict flags, two gates are optional, failed samples can disappear and the visual collector sets the obstacle count to zero. Missing observations must become explicit failures in strict mode. [Draft #37](https://github.com/fallenclocks/backlot/pull/37) reports that the default audit discards Stage-1 IK. Reproduce its stale hip, partially blended pose and hand-clearance failures against the actual branch before revising a solver. Keep open live issues open.

Build on existing [generic FK](crates/backlot-stage/src/rig_profile.rs), [pose search](crates/backlot-stage/src/pose_match.rs), [contact transitions](crates/backlot-stage/src/auto_transition.rs), interval root integration, crossfades, extended masks and missing clip diagnostics. Verify those paths in-game. The [prototype](crates/backlot-stage/src/island_solver_proto.rs) times a different algorithm from the [production solver](crates/backlot-stage/src/island_solver.rs). Benchmark the full pipeline.

## First release scenario

A standing giver offers a cup across a table. A seated recipient reaches with both hands, takes the cup, drinks and places it on the table. Both actors leave cleanly. Do this on short, average, tall and previously unseen rigs without editing the pack per pair.

| Beat | Required invariant | Deliberate failure test |
| --- | --- | --- |
| Approach | Reserve every participant, prop and support together. Check paths in and out. | A blocked chair or extra role prevents entry with no leaked lease. |
| Seat and reach | Seat supports pelvis, feet meet floor. Backrest, table and arms retain collision. | Alter seat height and add thick clothing. Replan or explain why infeasible. |
| Transfer | One continuous cup transform, overlapping grips, explicit release order. | Cancel before, during and after the shared grip. No jump, duplicate prop or orphan. |
| Drink and set down | Preserve gaze, timing and wrist limits. Transfer support to the tabletop. | Change speed, handedness, distance and table height. Detect slip and forbidden contact. |
| Exit | Restore only state the scene owns. Normal abort releases leases and temporary props. | Exercise damage, despawn, reload and stale handles. On unsafe session transition discard queued work with no game writes. |

## Implementation sequence

Effort ranges are planning estimates for one experienced engineer, excluding substantial content production. Work overlaps. Treat each gate as a claim requiring evidence.

| Phase | Work and dependencies | Exit evidence |
| --- | --- | --- |
| A · 3–6 weeks | Versioned strict QA, trace provenance, regression tapes, baseline replay, admission checks, production profiling. Start host boundary and helper controllability experiments. | Reproduce a real defect offline. Show the correction in a new dated RDR2 run. Missing inputs fail. |
| B · 6–10 weeks | Scene compiler, all-role planner, coupled prop, offline Blender preview. Start with the handoff above. | One pack across the build matrix in Blender and retail, including clean cancellation. |
| C · 8–16 weeks | Coupled contacts, swept clearance, transitions, clothing, mixed rigs, explicit infeasibility. | Held-out bodies perform handshake, embrace, kneel, recline, assisted lift, eligible adult-human close contact and SFW grooming. |
| D · 8–20+ weeks | Measured helper response, custom native rendering, volume, secondary motion and recovery. | Show requested versus displayed surface changes on supported models. Document unsupported cases. |
| E · ongoing | Creator tools, reusable packages, diagnostics, public developer samples, accessible installation. | A fresh installation can build and play an original reference interaction from documentation alone. |
| F · research | Moving rider, additional adapters, authorized library conversion, pose priors, motion matching and active physics. | Adopt only after held-out improvements over the existing path and a documented fallback. |

### Compiler and execution contracts

1. Keep editable manifests separate from a portable compiled representation and a dense execution plan. Lower v2 and future authoring formats to one IR. Migrate existing showcases with golden comparisons before retiring compatibility. Keep schema, ABI and calibration versions independent.
2. Define rig topology, rest transforms, joint limits, support patches, landmarks, articulation, motion authority and affordances. Keep meters, right-handed Z-up, explicit reference frames and typed local/world transformations. Convert game specifics at the adapter. No engine hashes or runtime pointers in IR.
3. Give every contact a stable ID independent of bindings. Preserve both endpoint frames, direction, allowed translation and rotation, phase window, friction, slip, compliance, preferred trajectory, priority, release and fallback. Preserve grip, tether, wrap and directional contact semantics through lowering. Two contacts between the same actors at the same target must coexist.
4. The planner searches placements for all roles, props, furniture and moving supports. Check reach, balance, path clearance, clothing, camera, entry and exit. Try contextual staging, permitted extraction or decline. Keep a region of furniture usable for support while testing other regions for collision.
5. Plan trajectories and transitions ahead of the frame solve. Preserve shared contacts, route relocating limbs around obstacles and release intentionally. Use authored transitions, pose search, inertialization and motion warping before building a large search database.
6. Compose all authored layers into one base pose. Resolve coupled goals against both movable endpoints. Combine full-body IK, analytic limb solves, XPBD compliance and bounded refinement. Recheck all contacts after refinement. Publish one authoritative solution per step. Allow idempotent application across engine tasks and prevent duplicate additive contributions.
7. Support native, shared and fully controlled participants. Test a moving reference frame early with horse grooming, leading, mounting and riding. Let the horse retain locomotion and adapt the rider where feasible. Family-specific support and motion are separate from skeletal topology.

### Geometry and visible deformation

Use conservative bounds, articulated volumes, local distance fields and detailed surface patches near contact. Track clothing, footwear and equipment as distinct layers. Use swept tests or smaller steps for fast movement. Distinguish forbidden intersection, permitted compression and directional interior occupancy. Coordinate simultaneous contacts through shared deforming geometry. A rigidly transformed rest grid cannot measure final deformation by itself.

Before investing in simulation, perturb bounded helper channels on a representative dense and sparse rig. Estimate the displacement basis, fit a held-out localized press, then measure residual, off-target motion, pose dependence, outfit and LOD changes. Fall back visibly where influence is insufficient. For custom bodies combine corrective shapes, localized compression, volume retention and viscoelastic recovery. Let exertion influence breathing while artists retain emotional intent.

Track counts from requested through generated, accepted, published, consumed, rendered and measured. Report capacity truncation and rejected snapshots. Depth and screenshots reveal visible defects. Use measured final surfaces for geometric claims. Treat fixed iteration counts as a reproducibility aid. Discrete contact selection still complicates gradients.

### Evidence, performance and unattended work

- Record scenario and dependency revisions, game build, capabilities, calibration, body and outfit IDs, timestep sequence, seed, world geometry, input pose, plugin edits, contact state, commands, accepted writes and observed results. Keep raw proprietary assets and private captures out of source control.
- Replay exactly for pinned deterministic solver inputs and use tolerances for integration. Keep solver residuals, applied transforms, evaluated geometry, pixels and human assessment distinct. Report coverage, missing samples, error duration, tails, support drift, joint limits, pose deviation and release behavior.
- Initial hypotheses for calibration include under 5 mm planted-foot drift, under 3 mm rigid grip slip, precision p95 under 5 mm and general p95 under 10 mm. Investigate sustained forbidden intersection above 3–5 mm. Hard failures include invalid transforms, missing required observations, silent dropped writes and leaked normal-abort ownership. Calibrate thresholds against physical scale, source precision and reviewed captures before enforcement.
- Profile the complete scene on a named machine. Initial 60 Hz target is 1.4 ms CPU per active scene across snapshot (0.15), clip composition (0.15), coupled solve (0.60), secondary motion (0.25), submission (0.15) and diagnostics (0.10). Report median, p95, p99, worst, allocations and synchronization. Preallocate hot storage. Reduce cosmetic detail before sacrificing required contact.
- Exercise reordered roles, mirror and origin shifts, 30/60/120 Hz, hitches, variable playback, missing bones, outfit changes, LOD, simultaneous contacts, saturation, reload, cancellation and impossible goals. Vary reach, seated height, width, depth, proportions, mobility and equipment independently. Keep holdouts separate from tuning.
- Run targeted cases on each change, workspace CI per PR and an active-development matrix on a trusted Windows machine. Never run arbitrary fork code on the game machine. Bound retries, preserve the minimum failing tape, classify failures and stop on an unsafe session, unknown build or missing evidence. Revalidate evaluation order, channel writability, helper response, timing, teardown and rendering per patch.
- Each agent takes one unclaimed issue and branch, reads active PRs, records the exact base, adds a failing case, changes one behavior, reruns checks and reports evidence plus the next blocker. Use separate worktrees for concurrent owners. A coordinator reconciles interfaces and orders dependent PRs. Never weaken thresholds, fabricate samples, auto-publish releases or promote offline results to live evidence.

### Repository migration

| Owner | Responsibility |
| --- | --- |
| Sledgehammer | Generic Windows runtime plumbing and common reliability primitives. No game animation concepts. |
| RAGE host | Plugin and session lifetime, frame scheduling, world observation, entity generations, leases, game services, capability negotiation and shared transport. |
| Backlot | Scene compiler, IR, solver, animation-specific game adapters, rig calibration, Blender, Studio, animation API and tests. |
| Optional extensions | World simulation and general audio. Keep performance events, visemes and timing in Backlot. |

Establish interfaces inside Backlot, stage one service and its tests with source provenance, compare outputs and run both hosts on the same baseline before deleting the old path. Public builds must remain independent of private repositories. Separate C-compatible services with explicit ownership, version negotiation and unload rules. Keep a compatibility adapter for existing plugins and Lua while migration is tested. Maintain offline headless execution permanently. A general mod manager or developer console can wait for a second consumer.

### Creator experience

Show original and solved motion, synchronized timelines, contact markers, variations across body types, failing frames and suggested corrections. Sequence offline preview, export, one-click reload, game capture and finally bidirectional editing. Let Studio explain resource provenance, pack conflicts, selected clips, active constraints, capability fallbacks and plugin adjustments. Version reusable performances, postures, props, camera, contact presets and body profiles. Keep declarative packs separate from scripts and trusted native code.

### Technical references

- [Gleicher on retargeting](https://research.cs.wisc.edu/graphics/Papers/Gleicher/California/retarget-preprint.pdf), [Ho et al. on interaction meshes](https://eprints.gla.ac.uk/276398/) and [Villegas et al. on contact-aware retargeting](https://openaccess.thecvf.com/content/ICCV2021/papers/Villegas_Contact-Aware_Retargeting_of_Skinned_Motion_ICCV_2021_paper.pdf)
- [Unreal Smart Objects](https://dev.epicgames.com/documentation/en-us/unreal-engine/smart-objects-in-unreal-engine---overview), [Motion Warping](https://dev.epicgames.com/documentation/en-us/unreal-engine/motion-warping-in-unreal-engine) and [ozz-animation](https://github.com/guillaumeblanc/ozz-animation)
- [Small Steps](https://www.physicsbasedanimation.com/2019/08/01/small-steps-in-physics-simulation/), [IPC](https://ipc-sim.github.io/), [helper-bone rigs](https://mukai-lab.org/publications/i3d2015/) and [contact gradients](https://arxiv.org/abs/2305.00092)
- [Rockstar on RDR2 horses](https://media.gdcvault.com/GDC%2B2021/making_horses_gdc2021.pdf), [Naughty Dog on motion matching](https://www.gdcvault.com/play/1027118/Motion-Matching-in-The) and [Open Animation Replacer](https://www.nexusmods.com/skyrimspecialedition/mods/92109)
