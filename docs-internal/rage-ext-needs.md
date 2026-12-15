# What Backlot needs from rage-ext

Backlot retains live RDR2 ownership until each replacement passes its own retail gate. Streaming is the first comparison because the callers already make ownership decisions. A synthetic ledger replay alone cannot establish parity.

## Current state

The supplied rage-ext review describes a streaming ledger, an offline project checker with `ledger_replay`, and RAGE research metadata. The checker and its `ledger_replay` result are in `src/bin/rage-ext.rs`, committed in rage-ext `d460614` on 2026-12-15. Its session filtering wraps the ledger. No live loader or animation service is established. Recheck pinned profile bytes on both sides when engine packs or run directions change.

| Backlot service | Evidence and gap |
|---|---|
| Streaming | [Bridge ledger](../crates/backlot-bridge/src/streaming.rs#L117) can receive status without an acquisition. Clearing entries retains cached names. Establish intended lifetime before changing either copy. |
| Native ownership | [Dictionary requests](../crates/backlot-native/src/lib.rs#L8860) maintain parallel refcounts and ignore ledger decisions. [Release](../crates/backlot-native/src/lib.rs#L8927) treats a missing count as unload and falls through to the inner backend for unknown names. Count `REQUEST_MODEL` retries in the [prop attachment queue](../crates/backlot-native/src/lib.rs#L8252) at the [retry branch](../crates/backlot-native/src/lib.rs#L8270-L8273). |
| Animation accounting | [Stage snapshot](../crates/backlot-stage/src/snapshot.rs#L157) resolves clip dictionaries. Keep scene and direct clip policy in Backlot. |
| Identity and safety | [Profile selection](../crates/backlot-runtime/src/lib.rs#L12238), [offset cache](../crates/backlot-scan/src/lib.rs#L254) and [core startup](../crates/backlot-core/src/win32_core.rs#L425) remain local. Fix unknown-host fallback in Backlot under the [patch checklist](patch-day-checklist.md). |
| Observation and ownership | [Preview leases](../crates/backlot-runtime/src/preview.rs#L413) and [post-command readback requirements](review-decisions-2026-12-14.md#L16) need actor generations, phase and restoration evidence. |

## Plan

1. **Capture behavior before changing it.** After approval, extend or consume the existing `ledger_replay` traces in an optional external test harness. Drive actual Backlot request, release and prop retry paths with a mock native recorder. Compare with the checker including session filtering. Keep both public builds independent. Require per-event owner, class, hash, refs, readiness, loaded membership, backend request and unload counts and residual ownership.
2. **Exercise failure cases.** Replay two owners, partial cancel, late readiness, repeated final release, unknown names, cross-class hash reuse, session reset, stale completion, same-session reacquire and teardown. Record the first divergence and expected semantics. Require a known-good sequence and a deliberately broken caller that the comparison catches. This is offline-only.
3. **Fix at the responsible layer.** A separate Backlot PR addresses the animation dictionary double release. Require exactly one unload at final release and none on repetition. Resolve competing counters and prop retry behavior in Backlot. For shared ledger discrepancies, document the choice before applying matched fixes or declaring a deliberate fork.
4. **Migrate one service at a time.** Start with session-scoped streaming ownership, idempotent acquisition tokens and owner teardown. Then consider identity and resolution, actor generations and observation, leases and prop operations, and only necessary scheduling and guarded execution. Keep the boundary internal until a second RAGE consumer justifies extraction. Defer loader, VFS, SDK and UI restructuring.
5. **Repeat the gate per service.** Require matched offline traces and fault handling. Wire a shadow path recording intended operations with only one live writer (wired-but-unverified). Compare separate retail Story Mode runs on the same build, scene and cancellation sequence. Require matching independent readback, restoration and zero leaks. Commit dated evidence before calling that service live-verified or retiring its predecessor. Retain rollback on any discrepancy.

## Open decisions for the project owner

Approve the optional caller comparison, select a reproducible checker revision and decide how to treat cached names and unsolicited readiness. Confirm the retail baseline for each proposed transfer.
