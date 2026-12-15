# Fable portability study

GTA VI remains the primary follow-on. Fable is an optional five-engineer-day study if it becomes available and permitted first. Neither this study nor a host split blocks RDR2.

## Current state

The [portability decision](review-decisions-2026-12-14.md#L24) requires a recorded RDR2 reference first. Fable early access is scheduled for 2027-02-18 and release for 2027-02-23 (`fable-ext/engine-packs/forzatech.json:85`). The supplied research describes fable-ext with no game addresses, a mock actor world and presentation callbacks. Present timing cannot establish animation phase. Sledgehammer provides build-specific research, recording and comparison tools. Its synthetic pilot establishes no Fable capability. No probes in running games, including Fable and FH6.

| Scope | Treatment |
|---|---|
| Carries over | Headless scene evaluation, motion authoring, contact goals, audit and replay fixtures |
| Needs a Fable adapter | Fable’s runtime axes and units remain unknown (`fable-ext/docs/src/content/docs/architecture/gltf-conventions.md:26`). FableExt meshes use glTF +Y up and +Z forward (`fable-ext/crates/fablex-cli/src/mesh/model.rs:7`). Verify the runtime basis and scale before converting to Backlot `z_up_rh` with -Y forward. Map units, actor lifetimes, joints, axes, twist, simulation time, authority, evaluated pose, reversible submission and independent readback. |
| RAGE-only | Native hashes, dictionary lookup, PRE_EXPR_IK, prop socket handling, expression-driven twist and MetaPed |

[Contact lowering](../crates/backlot-stage/src/manifest.rs#L719) loses semantic distinctions. The [observation decision](review-decisions-2026-12-14.md#L16) requires per-actor evidence beyond operation results. Access to the evaluated skeleton before skinning, independent readback, safe ownership and restoration remain unknown. A motion-matching graph could select a different next pose after an override.

## Plan

1. **Before the study, allow 1–2 days for an initial reader prototype.** Define one internal Rust post-command observation service with a headless implementation. Separate requested, accepted and observed transforms by session, scene, cancellation generation, actor incarnation, binding revision, tick and phase. Replay tonic, a no-prop pair and the seated cup through both readers. Require matched results and a single writer before cutover. Keep builds independent of private host code.
2. **Check entry conditions outside the time box.** Require a recorded retail RDR2 seated cup reference, an available PC release and explicit permission for the intended work. Resolve protection and single-player policy first. Map host safe mode to Unknown, Confirmed after 30 clean probes and latched Tripped with zero further calls. Block restricted content without verified eligibility. Keep private captures out of Git and retain only clean-room facts.
3. **Day 1, offline-only.** Replay the reference at 30/60/120 Hz. Require deterministic contacts, coordinate round trips and consistent role identity. This establishes no Fable playback.
4. **Day 2, evidence review.** Require independently supplied, permitted single-actor samples with phase, timing and error controls. Stop if absent. Skeleton access and a batched pose callback may take weeks of separate host work. Track `fallenclocks/fable-ext#76` (“Skeleton access, extra bones and per-mod bone offsets”) and `fallenclocks/fable-ext#77` (“Batched pose callback and collision shapes for physics plugins”). A day-two stop is likely.
5. **Days 3–4, conditional replay.** Require host evidence of bounded one-actor application and restoration across graph reselection. Then compare synchronized pairs without a prop and with a continuously supported cup and explicit holder changes. Reject unexplained pose changes, drift or lost ownership.
6. **Day 5, verdict.** Review cancel before and during play, actor loss and restoration. Recommend further work only if each control passes. Otherwise record the first missing capability and pause. Defer native clip loading and body work.

## Open decisions for the project owner

Decide whether to spend the optional five days once prerequisites hold. Identify permitted evidence sources and who can establish host safety and actor eligibility.
