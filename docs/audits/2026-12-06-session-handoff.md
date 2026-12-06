# Session Handoff — 2026-12-06 Live QA Fixes

What changed on the `live-qa-fixes` branch, what was seen in the game, what still needs an in-game check, and what the engine is still missing. The full gap list with file references is in [2026-12-06-animation-and-contact-audit.md](2026-12-06-animation-and-contact-audit.md); this page is the short version.

## State of the Repository

- Branch: `live-qa-fixes`, stacked on `phase7-contracts`. Local only: nothing is pushed and no pull request is open.
- Working tree: clean.
- Deployed build: the release `Backlot.asi` in the game folder was built from `75f00d7` and contains every fix below.
- Last full check run (after `75f00d7`): clippy clean, 932 tests passed with 0 failed, `conformance` passed, `physics-test` 24 of 24. The two commits after it are documentation only.
- GitHub issues were not touched.

## What Changed

| Commit | Change | Seen in game |
| --- | --- | --- |
| `7a48e10` | Graphics hooks chain onto an existing `Present` hook instead of overwriting it. Fixes a crash two seconds after the safety gate confirmed, when another overlay had already hooked `Present`. Also changes the live smoke default animation dictionary to one that streams on RDR2. | Yes: gate confirmed, hooks armed, live smoke 5 of 5, overlay visible |
| `b179c7e` | New `backlot-cli smooth-clip`: detects a clip whose frames are straight blends of fewer keys and re-fits the in-between frames with a curve, keeping key frames exact. The floss clip (48 poses doubled to 96 frames) is re-fitted. | A 30 fps capture shows no repeated or skipped frames. Whether it reads as smooth still needs a human eye. |
| `7096723` | **Thumb:** when the thumb's sweep misses a held prop, its opposition is re-aimed until it reaches the surface. | Yes: thumb closed in close-ups |
| `7096723` | **Prop sunk into the palm:** an authored attach pose is pushed out of the palm by the measured prop width; the live backend moves the existing object in place (`PROP_REATTACH`). Applies to any held prop, not one pack. | Yes: 12 mm correction traced |
| `7096723` | **Scene NPC walking off:** the live backend remembers where the scene left each locked non-player actor, re-issues stand-still after the scene clears tasks, and puts the actor back if it drifts more than 6 cm or turns more than 12° (`HOLD_SETTLE`, `HOLD_REPIN`). | Yes: NPC stayed on its anchor for over two minutes and was released after the scene |
| `7096723` | Tonic-care flask radius profile now follows the real flask. Offsets unchanged. | Yes |
| `75f00d7` | **Twisted hand:** the live arm solver now swings the elbow about the shoulder-to-wrist line by the smallest amount that brings the forearm within 22° of the hand's axis (capped at 80°). A wrist that is already comfortable keeps the authored elbow. Applies to any scene that aims a hand. | **No. Offline tests only.** |
| `d24b3be` | Animation and contact audit document. | Not applicable |

None of this is `live-verified` in the sense of [`docs/ROADMAP.md`](../ROADMAP.md#status-labels): the sightings above come from one manual session, and no automated live check or committed evidence backs them.

## Still to Check in the Game

1. **Wrist and elbow (`75f00d7`).** Launch the game, pick Story, run the tonic scene, and look at the arm holding the flask. Expected: the elbow sits higher and further out than before, and the wrist is no longer sharply bent. Watch for the elbow popping as the hand moves; the offline test covers continuity, but only on synthetic targets.
2. **Floss clip smoothness (`b179c7e`).** Judge by eye at normal speed.
3. **Scene hold in other scenes.** Only the tonic scene was watched. A scene with an approach walk or root motion should confirm the hold does not fight intended movement.

## Deliberately Left Alone

- **Child-casting block:** deferred to a separate session at the owner's request.
- **Legs:** reported as fine; the earlier oddity was most likely caused by starting the scene from a seated pose.

## Gaps Still Open

Ordered as the audit suggests tackling them. Identifiers refer to the audit's findings.

**Defects that hurt correctly authored clips (small, affect everything)**
- D1. Finger and face tracks are dropped by the default bone mask. The tonic initiator clip loses 11 of its 31 tracks this way; they happen to be static.
- D2. Root motion is applied per tick with no time scaling, so speed depends on frame rate.
- D3. The pose dips to the game's own pose between non-looping stages.
- D4. A pack that omits `clips_dir` plays nothing, with no error.

**Missing capabilities**
- F2. Staging works for two actors only. Contact state is keyed by socket name, so a third actor, or two partners with the same socket, overwrite each other.
- F3. Only standing is supported. No lying or all-fours posture, no support through back, buttocks or hands, and furniture height is never read.
- F4. One actor cannot be attached to or carried by another.
- F5. Live IK reaches hands and feet only: head, pelvis and spine targets the scene emits do nothing in game, and `align_mode` is not read live.
- F6. Overlapping bodies are detected but not pushed apart.
- F8–F10. Penetration is a straight-line solve with authored sizes; no double contact; fingers and tongue cannot act as probes.
- F1. Soft-tissue deformation is computed but nothing in the live game reads it, so only bones move on the game's own bodies. This is the largest single piece and needs a decision between helper bones and a renderer hook.
- F7. Seven actor controls end in the recording stub when run live.
- F11–F14. Thin scene flow (no cross-fade, exit stage or branching), authoring for one actor's body bones only, clothing never affects contact, and fluids, wetness and friction are not modelled.

**Process gaps**
- No automated live check exists for any fix in this branch; every sighting was manual.
- The audit's P3 list names features that are wired and only need an in-game run: other corridor scenes besides prop-to-mouth, kneeling terrain adaptation, direct touch, tethers and Pose Composer capture.
