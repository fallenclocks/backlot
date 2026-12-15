# Scene sign-off tiers

Tier 0 automates coverage and measurement. Tier 1 adds human review of the same evidence. Both remain offline-only when run on fixtures, and neither grants live-verified status.

## Current state

[contact_matrix.py](../tools/dev/contact_matrix.py#L15) has five builds, ordered pairs and three variants. It treats any multi-role scene as a pair. [AuditBudgets](../crates/backlot-stage/src/audit.rs#L83) belongs to serialized reports. The [roadmap](../ANIMATION_ROADMAP.md#L75-L76) specifies performance, stress cases and separate holdouts.

## Plan

1. **Tier 0 coverage.** Introduce a separate versioned policy keyed by scene, role, region and contact window. Preserve serialized `AuditBudgets` and historical comparisons. Require a known-good pass and deliberate failures for every reader. Reject missing or duplicate observations, invalid transforms, dropped writes, stale generations and leaked abort ownership before comparing metrics.
2. **Enumerate the matrix.** Extend the current matrix to require all three rates. At each of 30, 60 and 120 Hz run default, stage1 (`--stage1-ik --canonical-pelvis`) and preview (stage1 plus `--blend-clearance`). Require 15 solo or 75 two-role runs per rate. That gives 5 × 3 × 3 = 45 solo runs or 25 × 3 × 3 = 225 two-role runs per scene. Check identities, clocks and each direction individually. For three or more roles require an explicit supported tuple list or the full ordered product of role choices times nine. Block claims until enumeration covers every role.
3. **Measure complete motion.** Capture all nodes and final samples, seated support and table anchors, cup pose, grip slip in prop space and support-relative drift. Fail controls with swapped tracks, transient foot slides, missing final frames or an orphaned cup. Repeat with hitches, variable playback, role reversal, mirror and origin shifts, cancel, reload, missing bones and LOD or outfit changes. Profile the full scene on named hardware at 60 Hz. Propose a 1.4 ms CPU limit per active scene at p95. Report median, p95, p99, worst, allocations and blocking. Require zero hot-path allocation or blocking.
4. **Measure surfaces.** Derive body class and region capability from engine rig and body data for each role, including mixed pairs. Apply the proposed bands below only after approval and calibration. Record signed gaps, penetration depth, area and duration. Reject thin crossings and missing measurements. Compare compression with the same pose unloaded. A rigid rest grid cannot prove final deformation.
5. **Tier 1 review.** Seed a reproducible sample per scene and body class. Start with six cases spanning ordinary passes, extremes, near-misses and failures, including reversed roles. Include seeded failures if needed. Review worst frames and transitions, log verdicts and reproduce disagreements. A reviewer cannot waive a failed gate. Tune only on calibration data, freeze the policy and run untouched holdouts. Never weaken thresholds to obtain a pass.
6. **Retail sign-off.** Keep an unrecorded game path wired-but-unverified. Require dated, committed retail Story Mode evidence per claimed scene and ordered configuration. Record build, policy, actors, outfits, rate, phase, requested and observed transforms, final surfaces for surface claims, metrics and visual review. Verify restoration after completion, cancel and shutdown, including AI, collision, leases and props. Only the demonstrated scope becomes live-verified.

All numbers below are calibration proposals awaiting owner approval. Positive gaps mean separation. Apply contact bands only inside declared regions and windows.

| Body | Non-contact clearance | Intended contact |
|---|---|---|
| Vanilla | At least 2 mm with no crossing | Gap 0 to 2 mm, no penetration |
| Custom | At least 2 mm with no crossing | Final gap 0 to 2 mm. Where compression is required, measure 1 to 6 mm displacement and at most 10 mm² residual intersection area. |

## Open decisions for the project owner

Approve or revise the initial budgets, CPU percentile and six-case sampling unit before enforcement. Decide which role tuples and surface capabilities the first release claims.
