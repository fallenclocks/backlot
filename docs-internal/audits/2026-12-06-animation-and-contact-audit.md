# Animation and Penetration Physics Audit — 2026-12-06

Scope: how well the engine handles character animation and insertion contact today, and what is missing before it can support every kind of SFW and NSFW scene. Audited at commit `75f00d7` on branch `live-qa-fixes`.

## Verdict

The engine handles one shape of scene well: **one or two standing actors on open ground, with hand, prop and mouth contact**. That shape has now been seen working in the game. Everything outside it is either untested, works only offline, or is missing.

The four biggest gaps, in order of how much content they block:

1. **Only two actors are ever staged.** A third actor is never walked into place or aligned, and contact state is stored per socket name, so two receivers or two probes overwrite each other.
2. **Only standing is supported in practice.** There is no lying or all-fours posture, no support against a bed, seat or floor, and the game entity cannot be tilted.
3. **Soft tissue is invisible on the game's own bodies.** The deformation the engine computes is published to a queue that nothing in the live game reads. Only bones move.
4. **Three defects corrupt clips that are authored correctly**: finger and face tracks are dropped by default, root motion speed depends on frame rate, and the pose drops out between scene stages.

The single largest risk is that every test and every showcase pack is a standing pair. Nothing else has been exercised, so the list below is a floor, not a ceiling.

## Method

- Four parallel read-only reviews of the code (animation pipeline, contact and IK, penetration physics, live wiring), each required to cite `path:line`. Docs and comments were treated as claims.
- I re-checked the findings marked ✔ against the code myself. Unmarked findings rest on a reviewer's reading alone.
- "Reaches the game" was judged from the live backend (`Win32Rage9Ops`), not from mocks.
- Labels follow [`ROADMAP.md` — Status Labels](../ROADMAP.md#status-labels): **offline-only**, **wired-but-unverified**, **live-verified**.

Path shorthand: `stage/` = `crates/backlot-stage/src/`, `native/` = `crates/backlot-native/src/`, `runtime` = `crates/backlot-runtime/src/lib.rs`, `bridge/` = `crates/backlot-bridge/src/`, `tests` = `crates/backlot-stage/tests/corridor_penetration_physics.rs`.

Terms: a **corridor** is a receiving channel on a body (mouth, vagina, anus), described by an entry point, depth and radius. A **probe** is whatever goes into it (a body part or a held prop).

## Checks run

| Command | Exit | Result |
| :--- | :--- | :--- |
| `cargo clippy --workspace --all-targets --profile dev-fast -- -D warnings` | 0 | clean |
| `cargo test --profile dev-fast --workspace` | 0 | 932 passed, 0 failed, 0 ignored (38 suites) |
| `backlot-cli conformance` | 0 | pass |
| `backlot-cli physics-test` | 0 | 24 of 24 checks |

`python tools/blender/test_backlot_body_kit.py` was not run; the Blender body kit is outside this scope.

## Seen in the game on 2026-12-06

One RDR2 Story Mode session, build from commit `7096723`. These are the only in-game observations behind this document.

| What | Evidence from the native trace | Result |
| :--- | :--- | :--- |
| Tonic-care scene: prop attach and palm seating | `PROP_ATTACH … off=[-0.015,-0.055,-0.032] … r=0.034m len=0.218m` then `PROP_REATTACH … off=[-0.015,-0.056,-0.044]` | Flask moved 12 mm out of the palm; thumb closed on it in close-ups |
| NPC held in place for the scene | `HOLD_SETTLE ped=244738 at=[-133.71,-21.15,96.11]`, then `HOLD_REPIN … drift=0.00m turn=12deg count=1` 7,000 ticks later | NPC stayed on her anchor for over two minutes; released when the scene ended |
| Floss solo emote | 60-frame capture at 30 fps | No repeated or skipped frames; smoothness not judged by eye |

The elbow-swivel wrist fix in `75f00d7` has not been run in the game. The close-ups are under `target/`, which is not committed, so no roadmap row has been relabelled; that is the owner's call.

## Scene coverage

| Scene type | Today | What blocks it |
| :--- | :--- | :--- |
| Solo emote or dance, standing | Works, seen in game | No beat sync; finger and face tracks dropped (D1) |
| Pair, standing, prop to mouth (feeding) | Works, seen in game | Prop shape is a bounding box plus a pack-authored profile |
| Hug, embrace | Partly, never run | Bodies are not pushed apart when they overlap (F6); no content |
| Caress, grope, hand on body | Partly, never run | Finger wrap exists against capsule bodies; no breast or glute collision parts (F6) |
| Kiss | Not supported | No head effector in the live game (F5); no mouth-to-mouth contact kind |
| Hand-over of an object, two-handed hold | Not supported | A prop binds to one actor and one hand (F12) |
| Carry, lift, piggyback | Not supported | No way to attach one actor to another (F4) |
| Kneeling | Partly, offline only | Knee planting exists and passes `physics-test`; no content, never run live |
| Seated, on a lap, on furniture | Not supported | No seat support; furniture height is never applied (F3) |
| Lying on a bed or the ground | Unproven | A clip can pose the skeleton lying down, but there is no surface support, the collision rig assumes standing, and the entity cannot tilt (F3) |
| Oral contact with a body part | Offline only | Solver and tests exist; never run live; sizes are authored, not measured (F8) |
| Vaginal or anal contact | Offline only | As above, plus no visible soft tissue on game bodies (F1) and standing-only staging (F3) |
| Fingers or tongue as the probe | Not supported | No finger IK, no tongue probe (F10) |
| Double contact, two probes in one corridor | Not supported | State keyed by socket name (F2); no combined dilation or shared wall (F9) |
| Three or more actors | Not supported in practice | Staging is pair-only (F2); no test or pack |
| Position change mid-scene | Partly | Graph edges exist; no re-alignment after entry; pose drops out between stages (D3) |
| Finish, aftermath, fluids | Not supported | No exit stage (F11); no fluid model (F14) |
| Expressions and lip-sync during a scene | Partly | Jaw and lips respond to oral contact; expression command ends in the stub (F7); lip-sync exists but is not tied to scenes |
| First-person | Partly | Camera stabiliser only; head hiding ends in the stub (F7) |
| Custom bodies | Debug overlay only | Drawn after Present under `DebugCutawayOnly`; not part of the game's rendering |

## Findings

Severity: **P0** corrupts content that is authored correctly. **P1** blocks a whole class of scenes, or works only in mocks. **P2** is partial, limited or untested. **P3** needs only an in-game run.

### P0 — defects in clip playback

**D1. Finger and face tracks in a clip are dropped by default.** ✔
The mask filter treats only 22 body bones as canonical (`bridge/bones.rs:363`). Any other track passes only if the mask is full-body, includes children, and sets `preserve_cloth_hair = false` (`stage/bclip.rs:1244-1262`); the default is `true` (`stage/manifest.rs:236`). Naming a finger in the mask's `bones` does not help: a known name is filed with the body bones and still fails the canonical test (`stage/bclip.rs:1215-1227`); only a raw numeric id or a name outside the bone table is kept. A clip with no `bone_mask` is not filtered at all. The tonic initiator clip carries 31 tracks; 20 are canonical and the other 11 are dropped this way (its mask sets `preserve_cloth_hair = true`). In that clip the 11 are static, so nothing visible is lost today, but an authored finger or face performance would be. Fix: treat the 38 finger bones and face bones as animation bones, separate from cloth and hair.

**D2. Root motion speed depends on frame rate.** ✔ (by reading; not reproduced)
A clip's per-frame root delta is added once per tick with no scaling by elapsed time or playback rate (`stage/direct_clip.rs:132-157`, `stage/runner.rs:4483-4491`). A 30 fps clip moves twice as fast at 60 fps. No importer or composer writes root motion yet, so nothing shows it today.

**D3. The pose drops to the game's pose between non-looping stages.** ✔ (by reading; not reproduced)
A non-looping node fades its weight to zero at its end (`stage/bclip.rs:1281-1319`), and the next node fades in from zero (`stage/runner.rs:4503-4510`). There is no cross-fade between two clips; old layers are zeroed and an inertialiser decays the offset (`stage/runner.rs:9410-9419`).

**D4. A pack that omits `clips_dir` silently plays nothing.** ✔ (P2 in impact)
The runtime loads clips only when `assets.clips_dir` is set (`runtime:5845`), while the offline audit assumes `"clips"`. `custom-body-qa` references clips and omits the field. Missing clips are skipped without a message.

### P1 — missing or mock-only capabilities

**F1. Soft-tissue deformation never reaches a game body.** ✔
The runtime publishes the deform buffer to `global_deform_queue()` (`runtime:9788`); the only readers are tests. Dilation, bulge and surface press are therefore invisible on native peds; only bone overrides (jaw, lips, cheeks) show. Custom bodies get the deformation only in the post-Present debug overlay. `docs/CUSTOM_BODY_AND_MORPH_CONTRACT.md:139` claims otherwise. Two deform emitters have test callers only (`stage/deform_field.rs:1022`, `:1162`).
Related: bones named `PH_ MH_ CLOTH_ HAIR_ RB_ SH_ OH_ GC_ CP_` cannot be written live because the allow-list is always empty (`native/lib.rs:8388`, `:4824`), which limits bone-driven jiggle too.

**F2. Scenes are staged for two actors only.** ✔
Roles are an unbounded list, but approach and alignment take `roles[0]` and `roles[1]` (`stage/runner.rs:2397-2398`, `:8945`). Corridor smoothing, depth history, telemetry and ownership are keyed by socket name alone (`stage/runner.rs:7374`, `:7466`, `:7796-7798`), so two receivers with a `mouth_entry` socket, or two probes in one corridor, overwrite each other. Gaze picks the first other role. Live foot probes cover four scene actors and live bones about twelve (`native/lib.rs:7132`). Every runner test spawns exactly two actors.

**F3. Only standing is really supported.** ✔
`PostureState` has no supine or all-fours value (`stage/manifest.rs:326-334`). Seated, prone and elevated simply turn foot locking off (`stage/grounding.rs:219-223`) with no support for back, buttocks or hands. The collision rig is built as `Standing` regardless (`stage/runner.rs:4958`). Furniture staging snaps position and facing, but `surface_height_m` is never read by the runner, and the affordance scanner has test callers only (`stage/affordance.rs:627`). Live, the entity transform applies yaw only (`native/lib.rs:9381-9427`). Every showcase scene is standing on `open_ground`.

**F4. One actor cannot be attached to or supported by another.**
There is no command for it (`bridge/command_queue.rs`), so carrying, lifting and lap scenes rely on two independent entities staying aligned by animation alone.

**F5. Live IK reaches hands and feet only.** ✔
A 6-DoF effector whose source bone is not a hand or foot fails in the live backend (`native/lib.rs:7994-8006`), so head, pelvis and spine effectors the runner emits do nothing in game. `align_mode` is carried but never read live, so a symmetric prop is still held to a full orientation instead of just its axis. The full-body multi-chain solver never runs per tick (callers are offline: `stage/pose_eval.rs:711`, `crates/backlot-runtime/src/diagnostics.rs:890`). The game's own leg, torso and head IK is not switched off, because the flag ids are only configured in a test (`native/lib.rs:4841`, `:9150`).

**F6. Overlapping bodies are detected but not separated.** ✔
Pair penetration is computed every tick and feeds telemetry and spring impulses only (`stage/runner.rs:5021-5128`). The push-out function has test callers only (`stage/body_proxy.rs:1407`). Bodies are 3 ellipsoids and 13 capsules with no neck, fingers, breasts, glutes or genitals. Self-collision covers the arm against the torso and nothing else.

**F7. Seven actor controls end in the recording stub live.** ✔
Facial expression, playback rate, Euphoria stiffness and velocity handoff, cloth colliders, garment state and first-person head visibility (`native/lib.rs:8271`, `:8280`, `:8236`, `:9203`, `:9193`, `:8939`, `:9359`). The roadmap's Known Gaps already lists these.

**F8. Penetration is solved on a straight line with authored sizes.** ✔
Depth and centring are measured on the straight entry axis; the corridor spline only shapes the bulge and a flexible probe's bend (`stage/corridor.rs:2012-2043`). Once depth is zero or more, a probe at any distance is pulled to the centre: there is no "missed" state (`stage/corridor.rs:2112-2120`), and a test asserts a 0.42 m offset is fully corrected. Scale is fixed at `1.0` (`stage/runner.rs:7476`). Probe and opening sizes are never measured from a body: they are authored numbers, or defaults of 0.02 m radius and 0.218 m length. A held prop is one bounding-box radius; cross-sections are circular only.

**F9. No double contact.**
Two probes in one corridor merge by taking the larger morph weight (`stage/runner.rs:7631-7634`). There is no combined radius, no probe-to-probe contact and no shared wall between adjacent corridors (`septum` appears nowhere under `crates/`).

**F10. Fingers and tongue cannot be probes.**
There are no finger or toe joints in any IK solver; fingers are curl synthesis only. The tongue only retracts. Finger grasp of a prop runs only inside a corridor anchor (`stage/runner.rs:7028`), so a prop held for any other reason gets no finger pose.

**F11. Scene flow is thin.**
No clip-to-clip cross-fade, no exit or aftermath stage (a terminal node just fades out), no random or weighted branching, and alignment only when the scene starts. `posture_out` and the posture transition path are parsed and unused at run time.

**F12. Authoring covers body bones for one actor.**
`import-motion` accepts BVH and a pose JSON onto 22 body bones for a single actor, with no fingers, face, root motion, FBX or glTF (`stage/motion_import.rs`). Pose Composer records props but does not export them. Sockets, IK pins, contact anchors and masks are written by hand. Retargeting scales pelvis height only (`stage/bclip.rs:137-154`); `skeleton_tags` and `archetype_tags` have no readers.

**F13. Clothing never affects contact.**
Garments add thickness to body volumes but never block or alter a corridor, and setting garment state is stub-only live (F7).

**F14. Not modelled at all.**
Fluids, wetness, stick-slip friction inside a corridor, an over-stretch or pain signal, non-circular objects. The stretch limit is a fixed 1.45 × entry radius and cannot be authored.

### P2 — partial, limited or untested

- The stage whole-body solver allows a wrist 135° of swing and ±110° of twist (`stage/ik.rs:2263-2267`). The live solver has its own 85° cone and, as of `75f00d7`, an elbow swivel that relieves the wrist.
- Live perception runs at most 16 probes per batch, truncating terrain (20 rays) and obstacle (32) scans, and scans the first four snapshot actors rather than the scene's (`native/lib.rs:9657`).
- A missing bone silently falls back to root plus height, giving a wrong corridor frame with no warning (`stage/runner.rs:739-758`).
- Lip-sync exists in `backlot-audio` and the runtime but is not tied to scene state; solo scenes get no gaze; foley parameters are computed and discarded (`stage/runner.rs:5598`).
- XPBD chains and viscoelastic tissue are implemented with test callers only.
- Doc drift: `belly_bulge` threshold is 0.45 in the contract doc and 0.55 in `stage/body_mesh.rs:1044`.
- Untested through the runner: three or more actors, two corridors on one actor from the same source, an actor that is both probe and receiver, non-unit scale, garments.

### P3 — needs only an in-game run

- The elbow-swivel wrist relief (`75f00d7`).
- Any corridor scene other than prop-to-mouth.
- Kneeling terrain adaptation, direct touch, tethers, Pose Composer capture.

## Suggested order of work

1. **Fix D1–D4.** Small, and they affect every clip authored from now on.
2. **Make scenes N-actor (F2).** Key corridor state by source, target and socket; stage every role; add a three-actor test pack.
3. **Postures and surfaces (F3, F4).** Add lying and all-fours, support against a surface, furniture height, a posture-aware collision rig, and actor-to-actor attachment.
4. **Live effectors beyond hands and feet (F5).** Head, pelvis and spine, and honour `align_mode`. This unlocks kissing and hip-driven contact.
5. **Separate overlapping bodies (F6).** Wire the existing push-out and add the missing body parts.
6. **Penetration solver (F8, F9, F10).** Follow the spline, add a missed and disengaged state, measure probe and opening sizes, then double contact and finger probes.
7. **Visible soft tissue on game bodies (F1).** The largest single piece; needs a decision between bone-driven helper bones and the renderer hook.
8. **Authoring and scene flow (F11, F12).** Fingers, face and multi-actor import; cross-fade, exit stages and variants.

Items 2 to 5 each need a new showcase pack, because today's packs cannot show whether they work.

## Not covered

- `backlot-native/c_src/` (DX12 overlay renderer) and the Vulkan path were not read.
- `backlot-audio` was checked only for the existence of lip-sync and a WASAPI output.
- Whether real RDR2 skeletons expose the finger and face bone names the resolver expects cannot be settled from code.
- The Blender body kit, cast and consent gating, Lua API parity and GitHub issue acceptance criteria were out of scope.
- "Untested" means no test or pack was found by search, not that a run failed.
