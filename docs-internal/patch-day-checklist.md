# Patch-day checklist

Backlot owns build approval until rage-ext can enforce it independently. Qualify unknown builds read-only. Run animation checks only on an approved build in confirmed retail Story Mode.

## Current state

[Profile selection](../crates/backlot-runtime/src/lib.rs#L12238) defaults non-RDR2 names to GTA VI. The [RDR2 profile](../crates/backlot-native/src/lib.rs#L275) has no address library. [OffsetCache](../crates/backlot-scan/src/lib.rs#L254) uses PE identity, and [core startup](../crates/backlot-core/src/win32_core.rs#L839) can fall back to a stub. The [13 December baseline](evidence/2026-12-13-issue42-tonic-recheck/README.md) on 1.0.1491.50 passed smoke 5/5 but strict tonic replay 0/7.

## Plan

Each row names the check, evidence and exit condition. Build missing checks in order. Stop at the first failed dependency.

### A. Engine checks (rage-ext candidate)

| Step | Command or evidence | Pass criteria |
|---|---|---|
| A1 exists-today | Run `Get-FileHash -Algorithm SHA256 -LiteralPath $exe` on the installed executable. Record name, version, PE timestamp and image size. | Identity is readable and reproducible. Version alone cannot approve a build. |
| A2 to-build | Test a Backlot allowlist by target profile and SHA-256 at proxy, ASI, core, runtime tables, cycle preflight, reload and rollback. | Unknown, renamed, unreadable or changed binaries refuse before attach, even with identical PE fields. No GTA VI default, stub session, plugin, hook, native call or write. Log and display the unsupported build with instructions to disable Backlot or restore the last approved installation. |
| A3 exists-today | Compare the rage-ext offline checker report and Sledgehammer directions check, plan and brief against pinned profiles. | Profile bytes and revisions agree. Diagnose CRLF drift separately and pin LF for engine packs and run directions. These reports are offline-only. |
| A4 to-build | Cold read-only qualification report with digest-keyed discovery and offset cache. | Changed digest invalidates all prior results. Each required signature resolves uniquely. Crossmap and table revisions match. No detours, game calls or skeleton writes in qualification. |
| A5 to-build | Compare independent build-specific layout observations against the skeleton, crFrame and ragdoll bounds specs. | Sizes, offsets, counts and relations agree for all three, even when signatures still match. Require explicit digest approval before live tests. |
| A6 to-build | Replay DirectRage and ScriptHook startup traces with missing, dirty and clean probes. | Only the fiber foothold precedes 30 consecutive clean probes. No early DirectRage gameplay call. A trip latches and allows zero further game calls, including cleanup. |
| A7 exists-today | Run `backlot-cli live cycle` three times from cold start on the approved testbed. Retain cycle JSON and screenshots. | Three clean launches, confirmed sessions, smoke 5/5 each, valid captures and clean exits. |

### B. Backlot animation contracts

Compare `backlot-cli audit --stage1-ik` against main on identical inputs first. Require no loss of coverage or new failures. Use IPC to drive matched scenes and capture the same actor generations, ticks and evaluation phases on both builds.

| Step | Command or evidence | Pass criteria |
|---|---|---|
| B1 to-build | Compare evaluation traces from input pose through PRE_EXPR_IK and final readback. | Phase order matches and every requested tick is observed. |
| B2 to-build | Diff writable channels by rig, LOD and outfit. | Required joints accept writes and independent observations show no unrelated changes. |
| B3 to-build | Capture helper response at baseline, under one change and after clear. | Expected response and neutral hand sockets return to baseline. |
| B4 to-build | Record handoff at 30/60/120 Hz. | Continuous support, one holder at transfer and no timing regression. |
| B5 exists-today | Replay the seven strict tonic windows using the baseline protocol. | Compare individual metrics and coverage. Track 0/7 as a standing defect separately from patch regressions. Matching 0/7 cannot sign off the scene. |
| B6 to-build | Compare before and after cancel, normal stop, reload and shutdown. | Restore layers, collision, AI, props and leases with independent readback. No stale actor writes. |
| B7 to-build | Attach the [sign-off matrix and reviewed sample](sign-off-tiers.md). | Every claimed ordered configuration meets its frozen body and contact policy. Commit dated sanitized evidence for each claim. |

## Open decisions for the project owner

The project owner approved the refusal policy on 15 December 2026, with retail 1.0.1491.50 as the baseline build. Approve each later locally measured candidate digest. Choose the retained baseline and retail QA windows.
