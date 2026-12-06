# Session Handoff — 2026-12-06 Live QA Fixes

What changed on the `live-qa-fixes` branch, what was seen in the game, what still needs an in-game check, and what the engine is still missing. The full gap list with file references is in [2026-12-06-animation-and-contact-audit.md](2026-12-06-animation-and-contact-audit.md); this page is the short version.

## State of the Repository

- Branch: `live-qa-fixes`, since merged into `main` by fast-forward and pushed. `main`, `live-qa-fixes` and the four `phase*` branches are on the remote; no pull request was opened.
- `backup/sprint-abcd` exists only on the owner's machine and is deliberately unmerged: it predates a rework of `main`, a trial merge gives 57 conflicts, and it would restore 22 files `main` removed.
- Working tree: clean.
- Deployed build: the release `Backlot.asi` in the game folder was built from `75f00d7` and contains every fix below.
- Last full check run (after `75f00d7`): clippy clean, 932 tests passed with 0 failed, `conformance` passed, `physics-test` 24 of 24. Every commit after it is documentation only.
- GitHub issues were not touched.
- **CI on `main` is red, and was before this work was merged.** The Windows job passes. The Linux job fails strict clippy in `backlot-native` with 18 unused-import and dead-code errors, because Windows-only code leaves items unused on Linux. Read for commit `3f24bc1`; the five earlier runs on `main` also failed. The docs build passes.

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

## Notes for Whoever Picks This Up

**Do first**
1. Run the tonic scene in the game and look at the wrist and elbow. The deployed build already contains the fix; it is the only code change on this branch that has never been seen running.
2. Make the Linux clippy job pass: gate the Windows-only items in `backlot-native` with `#[cfg(windows)]`, or allow dead code on other targets. Small, and it restores a working CI signal on `main`.
3. Then the clip defects `D1` to `D4` below.

**Decisions waiting on the owner**
- Whether the written note from 2026-12-06 is enough to relabel anything live-verified, or whether evidence files must be committed first. Labels were left unchanged.
- Soft tissue on game bodies (`F1`): bone-driven first, or straight to the renderer hook.
- Lying postures (`F3`): tilt the game entity, or keep it upright and tilt through the root bone.

**Working agreements from this session**
- Fix a defect that any pack could hit in the engine, not in one pack's data. The first flask fix was pack-only and was replaced for that reason.
- Third-party code is read for facts only and never copied.
- Nothing is pushed, merged or opened as a pull request without the owner asking for it.
- The child-casting block and the legs are out of scope until the owner raises them.

**Things that are easy to get wrong**
- The game's bone natives return the game's own pose, not Backlot's override, so they cannot measure an overridden limb. Use frame captures; an attached prop's position is a usable stand-in for its hand.
- An earlier diagnosis in this session was wrong and was withdrawn: there is no forearm pop at the floss clip's loop seam. The loop is continuous; the dance reverses direction there.
- `D2` and `D3` were found by reading the code and have not been reproduced.
- The helper scripts used for close-ups and contact sheets were temporary files and are not in the repository. The method is in the [Live QA Guide](../live-qa-guide.md).
- Source files are CRLF. Stream editors that rewrite line endings will produce whole-file diffs.
- This machine has no git identity configured; commits were made with the repository's existing author passed on the command line.

**Documentation work left**
- Merge or scope the three architecture documents and the two roadmaps.
- Reduce the ABI version strings scattered through the docs to one current statement.
- `CHANGELOG.md` has two "Unreleased" sections.
- `sdk-primitives-roadmap.md` lists field names for `[[anchor_models]]` that do not match the code.
- Add CI checks for broken links, unindexed pages and undocumented manifest keys.

## Gaps Still Open, With Proposed Solutions

Ordered as the audit suggests tackling them. Identifiers refer to the audit's findings, which hold the file references. Each proposal is a starting design, not a decided one; none has been prototyped. Size is a rough guess: **S** is days, **M** is one to two weeks, **L** is more.

### 1. Defects that hurt correctly authored clips

| Gap | Proposed solution | Size |
| :--- | :--- | :--- |
| **D1.** A bone mask drops finger and face tracks. Naming a finger in the mask does not keep it. | Add an "animation bone" test that covers the 22 body bones, the finger bones in the extended bone table and the facial prefixes (`FB_`, `FACIAL_`, `FACE_`), and use it in the mask filter in place of the 22-bone test. `preserve_cloth_hair` then strips only cloth, hair and physics helper bones, which is what its name says. Honour a finger named in `bones` the same way a body bone is. Test: a finger track and a jaw track survive the default full-body mask and a hand mask that names them. | S |
| **D2.** Root motion speed depends on frame rate. | Stop adding the per-frame delta once per tick. Each tick, take the root pose at the clip time before and after the tick and apply the difference, so distance follows clip time and playback rate. Test: the same clip covers the same distance at 30 and at 60 ticks a second. | S |
| **D3.** The pose dips between non-looping stages. | Hold a non-looping node's last frame at full weight until its successor has faded in, and blend from one to the other over the transition window, so the two weights always sum to one. Test: no tick in a two-node sequence has a combined clip weight below one. | S to M |
| **D4.** A pack without `clips_dir` plays nothing, silently. | Default `clips_dir` to `"clips"` in the runtime, as the offline audit already does. Log each missing clip file once. Make `lint` fail when a `bclip_path` does not resolve to a file. | S |

### 2. Staging

| Gap | Proposed solution | Size |
| :--- | :--- | :--- |
| **F2.** Two actors only; contact state keyed by socket name. | Key corridor smoothing, depth history, telemetry and ownership by source actor, target actor and socket together. Stage approach and alignment for every role against the scene anchor instead of reading roles one and two. Let a role name its gaze target. Size the live foot-probe and bone budgets from the scene's actors. Add a three-actor showcase pack and runner tests with three and four actors. | M to L |
| **F3.** Standing only. | Add lying (face up, face down, side) and all-fours postures. Give each posture a set of support points (back, buttocks, knees, hands) that are planted on the surface the way feet are planted now. Read `surface_height_m` and wire the existing affordance scanner into staging. Build the collision rig from the posture. Decide whether the game entity is tilted, or stays upright while the root bone carries the tilt; the second avoids fighting the game's physics and is the recommended first try. | L |
| **F4.** No actor-to-actor attachment. | Add a bridge command that attaches one actor to a bone of another with an offset, and its release, backed by the game's entity-attach native, with teardown guaranteed on scene end like props. Author it per node in the manifest. Where the native misbehaves for two peds, fall back to a per-tick relative root constraint. | M |
| **F11.** Thin scene flow. | After D3: an exit node kind that plays on any scene end, weighted and random edges, re-alignment when a node with a contact anchor is entered, and honour `posture_out` through the existing transition path. | M |

### 3. Contact and IK

| Gap | Proposed solution | Size |
| :--- | :--- | :--- |
| **F5.** Live IK reaches hands and feet only. | Accept head, pelvis and spine effectors in the live backend: the pelvis as a root offset, the head and spine as an orientation spread along the spine chain. Read `align_mode` so a symmetric prop is aimed by its axis only. Configure the game's own IK-disable flags for real (they are set in a test only) so the two solvers do not fight. | M |
| **F6.** Overlap is detected but not separated. | Call the existing push-out each tick as a capped correction to the root and the offending limb. Add body parts for the neck, hands, breasts and glutes. Extend self-collision beyond arm against torso. | M |
| **F8.** Straight-line solve with authored sizes; no "missed" state. | Measure depth and centring along the corridor spline. Add a capture radius, with missed and disengaged states outside it. Take probe and opening sizes from the body profile or the model's bounds, and keep authored numbers as an override. | M |
| **F9.** No double contact. | Needs F2 first. Combine two probes in one corridor into an effective radius, add probe-to-probe contact, and couple adjacent corridors through a shared wall that respects the septum minimums in the body kit. | M to L |
| **F10.** Fingers and tongue cannot be probes. | Add a three-joint finger chain to the solver, reusing the grasp solver's joint limits, with the fingertip as the probe tip. Treat the tongue as a short flexible probe driven by its bones. Run the finger grasp for any held prop, not only inside a corridor anchor. | M |
| **F13.** Clothing never affects contact. | Needs garment state live (F7). Let a garment slot's state gate a corridor: blocked while covered, open when moved aside or removed. | S to M |

### 4. Visible results in the game

| Gap | Proposed solution | Size |
| :--- | :--- | :--- |
| **F1.** Soft tissue is computed but never shown on the game's own bodies. | Two routes, not exclusive. **Bone-driven:** fill the helper-bone allow-list, which is always empty today, and drive the game's existing physics and helper bones from the deformation field. Coarse, but it works on vanilla bodies and is weeks rather than months. **Renderer hook:** read the deformation queue in a skinning hook, which is the `VS2` epic and gives full fidelity. Recommended: bone-driven first for a visible result, renderer hook as the long-term path. | L |
| **F7.** Seven actor controls end in the recording stub. | Take them one at a time: implement each with a native where the game has one, and otherwise report `Unsupported` through the capability table so a pack can branch. Playback rate and facial expression first, because animation packs need them. | S each |

### 5. Authoring

| Gap | Proposed solution | Size |
| :--- | :--- | :--- |
| **F12.** Authoring covers one actor's body bones. | Carry finger and face tracks through `import-motion`. Accept several actors in one import. Add a glTF importer. Have the Blender exporter write sockets, contact anchors and IK pins from markers, and the Pose Composer export the props it records. | M to L |
| **F14.** Fluids, wetness, friction, non-circular objects. | Leave until the items above land. One small piece can go early: make the stretch limit authorable in place of the fixed 1.45 times entry radius. | S for the limit |

### 6. Process

| Gap | Proposed solution | Size |
| :--- | :--- | :--- |
| No automated live check for any fix on this branch. | Add a `live` subcommand that runs a named showcase scene and asserts on the native trace: prop attached, actors settled on their anchors, no repeated re-pinning, scene released at the end. Run it from `live cycle`. | S to M |
| No committed evidence, so nothing can be labelled live-verified. | Commit the `live cycle` JSON report and a trimmed trace for each verified item under `docs/evidence/`, cite it in the roadmap row, and only then change the label. Decide whether screenshots of the game belong in the repository. | S |
| Features that are wired and only need an in-game run. | Work through the audit's P3 list in one session: the wrist fix, a corridor scene other than prop-to-mouth, kneeling, direct touch, tethers and Pose Composer capture. | S |
