# Backlot review request — the game host boundary and portability

Act as an independent systems architect reviewing an existing Rust animation framework. This brief is self-contained. Give a decision we can implement incrementally. Cite evidence for external platform claims, distinguish assumptions and state which findings would reverse your recommendation.

## Priority and decision

**RDR2 Story Mode is the first milestone. GTA VI remains the primary follow-on target.** Fable may offer the first opportunity to test a second PC engine through FableExt. Compare both release orders. Treat engine capabilities, integration permissions and compatibility as unverified. We want to know where a RAGE-specific host, provisionally called `rage-ext`, earns its maintenance cost. What should be separated now, what should stay together and what should wait for a second working game?

## Starting point

Backlot currently integrates a pinned Windows loader, reloadable runtime, native bridge, virtual filesystem, menu, Lua, C plugin ABI, animation solver, tools and world services. A prior RDR2 run demonstrated core reload. That result covers a narrower case than migrating an active scene across hosts. Public builds, offline tests, the headless solver and Blender must keep working without private repositories or an installed game.

The proposed division below is open to challenge.

| Owner | Candidate responsibilities |
|---|---|
| Sledgehammer | Reusable Windows runtime, discovery tooling and reliability mechanisms. Keep animation semantics elsewhere. |
| `rage-ext` | RAGE session and plugin lifetime, frame scheduling, world observation, actor identity and generations, temporary ownership, shared game services, capability reporting and transport. |
| Backlot | Scene compiler and intermediate representation, animation-specific adapters, rig calibration, contact solving, authoring tools, animation API, performance events and timing. |
| Optional extensions | General world simulation and audio services. |
| FableExt | Separate host candidate with its own bridge, SDK and mock infrastructure. Retail animation access remains unproven. |

The existing bridge and animation crates have a one-way dependency structure. Native integration and the stage solver are siblings. The current C plugin ABI is v0.12, with existing Lua clients. Preserve compatibility while testing migration. Shared scene data uses meters, explicit frames and stable identities. Raw game pointers and engine hashes must stay out of portable scene data.

Backlot requires 30 consecutive clean single-player observations before enabling game integration beyond its scheduling entry point. Unknown stays disabled. On a latched unsafe transition, issue no further game calls. Ordinary cancellation restores only owned state. Avoid blocking locks, file access and heap allocation on the hot path. The provisional CPU target is 1.4 ms per active scene at 60 Hz. It needs measurement across the full production pipeline.

## Questions to resolve

1. Compare internal modules, a separately versioned RAGE host and a broader multi-engine interface against the same criteria. Include failure isolation, per-frame cost, compatibility, release coordination and the cost of reversing course. Which split helps RDR2 today?
2. Draw the ownership boundary for a single frame from actor observation through solving, pose submission, readback and release. Who owns time, handles, leases, skeleton mapping, VFS mounts, plugin callbacks and diagnostics? Who decides whether a capability is usable for this actor, outfit and build?
3. Specify the smallest stable service contract. Cover negotiation, memory ownership, buffer lifetime, thread affinity, cancellation, unload, pending work and recovery from stale generations. Explain how to preserve the current plugin and Lua surfaces. What should remain ordinary Rust inside a single build?
4. Pick **one service** to move first. Show a comparison between the current and proposed paths on identical recorded inputs, with only one writer in game. Define performance thresholds, regression evidence, rollback and the point at which removing the old path becomes justified.
5. What must GTA VI demonstrate afresh before we reuse a RAGE service? How should discovery evidence be tied to a build and rejected after an update? Treat unverified features as unavailable.
6. If Fable reaches PC first, propose a time-boxed FableExt experiment using the same original clip and reference trace as RDR2. What can we learn with pose reads alone? If supported, test one actor, then synchronized playback and cancellation with two actors. Define the evidence, permissions and stopping rule for each step. What would justify continued work before GTA VI on PC, and what would make us pause? Which changes belong in FableExt, which belong in Backlot, and which would you defer? Keep this experiment independent of custom mesh loading.

## Requested response

Give a one-paragraph verdict, a component diagram, an ownership table and one minimal interface sketch. Finish with an ordered migration plan, a rollback test and a short list of decisions to defer. Call out any proposal that delays the RDR2 seated cup handoff or makes Fable a prerequisite. Detailed asset ingestion and solver mathematics have their own reviews.
