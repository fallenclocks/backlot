# Day-one scope for Cast, imports and recovery

Decision for the first RDR2 Story Mode release, 14 December 2026. This records product requirements and evidence gaps. It does not assert retail readiness.

**Optional adult scenes are a day-one requirement.** The included clothed scene remains a convenient first run and a control for troubleshooting. Passing that control alone cannot qualify the release. Keep source material private and ship only original or licensed content. Adult import, playback, wardrobe changes and recovery must be independently testable on vanilla actors while the mesh loader is being developed.

## Release checks

| Player action | Required outcome | Test that should fail safely |
|---|---|---|
| Import a paired take | Allow explicit classification and show both roles, compatibility by role order and whether the author allows temporary wardrobe changes. | Unknown or conflicting ratings never grant adult privileges. A zero-pass take stays visible with a reason and no Play action. |
| Choose the cast | Confirm the player and a specific nearby NPC. Validate consenting adult humans for adult playback through every entry point. An unknown identity cannot participate. | Replace the selected NPC or reuse a handle before Play. Never substitute a bystander. |
| Play with outfits unchanged | Adult playback is independent of the wardrobe request. Require explicit approval for the selected scene and cast. | Rated content alone never changes clothing. Ordinary and unclassified scenes issue zero scene-driven wardrobe writes. |
| Request temporary clothing changes | Show exactly which items will change for each actor. Require an explicitly adult pack and scene, the exact adult tag, configured items and fresh per-play permission. Capture and validate both outfits before the first change. | Cancel before Play, change the scene, swap roles, reselect a partner or fail startup. Each consumes or clears the request. Manual fitting never grants scene permission. |
| Finish or interrupt | On completion, cancellation, failed start or partial failure, verify the exact pre-scene outfit for each still-owned actor. Preserve each actor’s chosen body. | Fail the second capture, then separately the second change and a restore. Expect zero changes on capture failure, independent recovery after partial writes and a visible unresolved state when verification fails. |
| Recover | Keep unresolved results visible and block new playback. Retry only with the original verified identity while safe. | A lost identity receives no writes. A latched unsafe session makes no more game calls, including recovery. Never carry a retry into a different session. |

Day one should offer a choice of individual supported clothing categories or all supported clothing. Exclude native body layers and unowned equipment. The existing scene transaction only handles coats. Its tests cannot establish that other garments restore. Manual fitting has separate controls and coverage. An unavailable wardrobe operation keeps both outfits intact and shows why. A clothed fallback is available only if the scene is independently eligible. Record the wardrobe test as blocked in that case.

## What goes where

- **Companion** handles detection, installation, backups, repair, uninstall and conversion. Keep the last good library active, publish only validated results and avoid doing conversion or file reads on the game thread. Late jobs never start playback or apply a body.
- **F4 Cast** brings together the player, confirmed NPC, independent body choices, scene, role order, wardrobe choices, Play and Cancel. A role swap changes tracks. Each body stays with its actor. Preserve the first original across multiple switches and capture separate outfit baselines at each play.
- **Activity** keeps outcomes after toasts disappear. Distinguish converted, inspected, proportions confirmed, mesh unavailable, tags read back and visible result. Clear pending permission on Cancel even while idle. Show the affected actor, next action and unresolved recovery. Omit paths, content titles and identifiers from shared reports by default.

## Asset-loading decision

The startup tool prepares a private experiment. A matching local catalog and two texture dictionary results cannot establish drawable ownership, typed MetaPed registration or visible output. The experimental prepared-body path also requires an independent same-model actor already wearing the complete pair. That permits testing existing appearances. First use of fresh imports remains blocked pending independent evidence. Do not suggest restarting to solve missing platform support.

Require a supported Story Mode activation path after confirmation, or platform-enforced isolation with activation deferred until then. For each slot, distinguish the owner, dictionary entry, registry GUID, compatibility tags, shader reference and optional HD binding. Test stock, fresh and absent IDs independently. Check one original clothed fixture with distinct geometry and texture markers, then both actors and an unchanged bystander. Test a partial write, a gate trip between writes and stale completions in mocks. A two-write transaction cannot promise automatic reversal after a trip that prohibits all calls.

## Evidence still needed

The importer, F4 Preview and temporary-coat transaction already expose portions of this flow. Verify adult eligibility across all playback routes, current outfit capture and independent recovery in retail. Check both role orders, press Cancel before and during playback, then run to completion. Record each action separately for the vanilla control, the opted-in adult import and native replacement. A successful fallback cannot promote the unavailable feature. Keep [the asset investigation](asset-consumption-88.md) and [the animation roadmap](../ANIMATION_ROADMAP.md) as separate evidence and product references.
