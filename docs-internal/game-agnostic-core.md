# Game-agnostic animation core

Keep the shared solver and authoring path headless. Bind rigs and execute animation through narrow internal interfaces. Preserve existing RDR2 behavior at each step before claiming portability.

## Current state

The [workspace tiers](../crates/backlot-cli/tests/workspace_layers.rs) constrain dependencies. This classification describes responsibilities, not new crate boundaries. All names have the `backlot-` prefix.

| Classification | Crates and responsibilities |
|---|---|
| Reusable core | `audio` spatial processing, `menu` UI model, `plugin-abi` stable interface, `sdk` plugin sandbox |
| Mixed core and host assumptions | `bridge` command types and game operations, `stage` solver and rig assumptions, `runtime` orchestration and live integration, `cast` world semantics, `cli` offline authoring and live tools |
| Adapter infrastructure | `scan` executable discovery, `loader` Windows bootstrap, `vfs` storage and game device integration |
| RAGE integration | `native` engine calls, `asi` loader shim, `core` live session, `menu-asi` in-game menu entry |

[Bridge bones](../crates/backlot-bridge/src/bones.rs#L75) are Backlot canonical `rage9_biped_v1` IDs, distinct from RDR2 engine IDs. The folded name mapping is shared with the Blender exporter. [Stage snapshots](../crates/backlot-stage/src/snapshot.rs#L157) hash animation dictionaries with JOAAT. [Manifest lowering](../crates/backlot-stage/src/manifest.rs#L719) maps SurfaceWrap, Kiss, Grip and Tether to BoneToBone. The [island solver](../crates/backlot-stage/src/island_solver.rs) and [runner](../crates/backlot-stage/src/runner.rs) assume particular chains and twist evaluation.

## Plan

For every PR compare default and `audit --stage1-ik` reports against main on identical inputs before and after the change. Require unchanged accepted manifests, coverage and RDR2 outcomes. Repeat retail IPC reference checks before live cutover. Offline replay cannot establish live parity.

1. **Bind arms and torso.** Resolve both clavicle, upper arm, forearm and hand chains plus spine parents to joint indices. Build the legacy binding from canonical tables. Consolidate manifest `paired_hands` validation, runner rejection and shared-fit test expectations with matching acceptance and errors. Cover shared fit, audit, runner, island solver, IK and the pose composer parent map. Inspect inertialization, micro-life, motion import and spatial graph consumers too. Require an end-to-end synthetic rig with unrelated IDs, reordered storage and an extra spine joint. A validator-only fixture misses the solver.
2. **Stabilize the frame clock.** Separate simulation and presentation deltas, session, step and pause. Preserve the [0.0005–0.25 s clamp](../crates/backlot-native/src/lib.rs#L8414) and [rewind reset](../crates/backlot-runtime/src/lib.rs#L10363). Require equivalent 30/60/120 Hz replay with pauses, duplicates, hitches and rewinds plus retail IPC timing evidence.
3. **Add a compatibility compiler.** Keep manifest and `.bclip` syntax unchanged. Round-trip existing assets and Blender exports, including folded IDs and sockets, before changing internal identifiers.
4. **Preserve semantics.** Lower to typed motion, asset, layer and contact IDs. Resolve dictionary hashes only in the RAGE adapter. Require distinct contact kinds to survive snapshot, corridor, island IK and audit processing while legacy assets retain results.
5. **Calibrate chains and layers.** Supply axes, limits, helpers and twist distribution to grounding, grasp, shared fit and the solver. Test the same code with two profiles. Map semantic base, constraint and additive layers to engine phases in the adapter. Keep PRE_EXPR_IK and PH hand socket zeroing RDR2-specific.
6. **Separate execution.** Add internal rig binding and animation execution interfaces for sampling, submission, independent observation and release. Start with mock and RDR2 implementations behind the existing bridge. Replay both readers with one writer through seated cup cancellation and restoration. Keep Stage and native as tier-two siblings and preserve C and Lua APIs. Require actual host sampling before treating a second game as proof.

## Open decisions for the project owner

Choose the reference captures and alternate rig fixture. Decide when evidence from another host justifies a public boundary. Streaming migration is independent of this work.
