# Adult content boundary

Keep eligibility enforcement in the engine across all playback routes. An optional extension could provide restricted content through public interfaces. Mature playback stays enabled during development while Backlot is unpublished (project owner decision, 15 December 2026). No trusted verifier exists yet; one is required before any public release.

## Current state

[Pack and scene ratings](../crates/backlot-stage/src/manifest.rs#L115) classify content separately. The [roadmap](../ANIMATION_ROADMAP.md#L15) requires opt-in and verified adult humans. Neither a catalog rating nor a model choice proves eligibility. No shared admission decision covers all of these routes.

| Route | Gap |
|---|---|
| [Scene start](../crates/backlot-stage/src/runner.rs) | A check in `start_scene_internal` alone comes too late for preview preparation. |
| [F4 preview](../crates/backlot-runtime/src/preview.rs#L413) | Preparation can acquire leases before scene start. Decide before wardrobe or lease changes. |
| [IPC](../crates/backlot-runtime/src/ipc_server.rs) | Validate at entry and recheck resolved actors at execution. |
| [Deferred Lua and native actions](../crates/backlot-runtime/src/lib.rs#L9163) | Scene, multi-role and clip commands can outlive the original cast. |
| [Direct playback](../crates/backlot-runtime/src/lib.rs#L5315) | Loose and library clips need classification independent of scene manifests. |

The [body contract](../docs/src/content/docs/animators/custom-body-and-morph-contract.md) includes anatomical geometry, signed distance fields and corrective morphs. Importers, wardrobe logic, QA fixtures and profile-specific controls also need review. Generic constraints, deformation math and recovery belong in the engine.

## Plan

1. **Define trusted evidence first.** Give Stage a neutral verifier interface. The host adapter supplies identity, incarnation, human classification and adult eligibility bound to the current session. Reject absent, stale or conflicting evidence. Use neutral positive and negative fixtures and update Mature tests to request explicit verification.
2. **Resolve one effective requirement.** Use the stricter pack or scene rating in either direction. Preserve clip provenance through imports, aliases and direct playback. Keep restricted clips out of the unrestricted library. Reject ambiguous restricted provenance. Require explicit opt-in, consent and verification for every Mature participant. Creatures are SFW-only. Exercise mixed ratings, unknown actors and swapped roles.
3. **Call the same decision on every route.** Check before any preparation, lease, command or write and again when deferred work runs. Invalidate on replacement before Play or during playback. Stop on lost eligibility. Follow [recovery rules](day-one-cast-and-recovery.md) by blocking new playback while restoration is unresolved and retrying only the original verified identity. Refused starts must leave state untouched. Preserve SFW scenes, freecam, floss and tonic-care behavior.
4. **Collect retail evidence.** In confirmed Story Mode exercise every route with both role orders, allowed and refused starts, replacement, Cancel before and during playback and recovery. Commit dated sanitized logs showing decisions, zero unauthorized effects and restored state. Fixtures are offline-only. Without trustworthy positive evidence, do not ship the restricted route in a public release.
5. **Only after approval, isolate content.** Propose `extensions/backlot-adult/` for specialized profiles, authoring presets, documentation and restricted fixtures. Depend solely on the published SDK and manifest API. Keep engine admission mandatory and the core independently buildable. Verify an external build and an extension-free SFW install. Preserve ABI bits and Lua names. Keep reference imports clean-room and separate private material from distribution.

## Open decisions for the project owner

Choose a trusted verifier and its evidence lifetime before any public release. Decide whether to isolate the extension in-tree or separately and whether to exclude restricted QA fixtures from all development deployments or only the default set.
