# Backlot review request — from installation to a reversible in-game scene

Act as a product designer and QA lead for a Windows single-player game mod. Work from this brief alone. Design a workflow a player can use without a terminal, Blender or knowledge of game file formats. Give exact labels, failure messages and acceptance tests. Separate observed problems from your predictions.

## The player’s goal

In RDR2 Story Mode, import an authorized body and a paired animation, select the player and one nearby adult NPC, choose their bodies independently, swap roles and play. After completion or cancellation, each actor keeps the selected body and gets their own outfit back. The player can restore either original body independently. A player using vanilla characters should be able to try a bundled original, fully clothed scene immediately.

RDR2 is the first testbed. GTA VI comes later. Show how the same workflow can hide or explain unavailable features on a future host. Fable is an optional thought experiment. Keep the design centered on the RDR2 player.

## What exists and where people get stuck

- Standalone Windows pickers import matching body, hands, feet, skeleton and texture inputs for UBE and HIMBO, and convert supported paired Skyrim motion. They currently need local dependencies. Archive choices, weight endpoints, scale conversion, export and copying a pack can confuse first-time users. The player prefers a friendly app or F4 entry point. Heavy conversion must run outside the game thread.
- F4 has separate Bodies and Preview tabs. Players cycle fits and NPCs, choose **Use selected pair**, select a scene, assign roles, play or cancel. A temporary generic test actor can be spawned and removed. The tool may remove only actors it owns and can still identify. A saved player fit is a manual bookmark. Persistent NPC selection across saves needs a defensible identity policy.
- A tester reported unreliable Tab and Shift+Tab navigation, a fit that appeared to do nothing and no noticeable feedback after requesting a clothing change. Bracket keys are another navigation route. Treat these as observations to reproduce.
- Proportions, an isolated textured limb inspector and a native mesh replacement are three distinct features. The experimental catalog can be built offline. Backlot still lacks a verified way to load it into retail RDR2 by itself. A successful import, a queued command, confirmed bone scales, matching body tags and visible changes answer different questions.
- Two-person playback requires a stable selected pair and measured poses. Some imports pass every offline build pairing, others pass only a subset. Conversion can succeed for a take that fails every pairing. Warnings need a useful next action.
- Ordinary, unclassified and conflicting scenes must leave clothing alone. Only explicitly classified, approved adult scenes with positively verified adult human participants, per-play consent and complete outfit restoration for both may temporarily change configured clothing. The current scene experiment covers coats only. Incomplete recovery support leaves both dressed. Manual fitting controls are separate and must never carry consent into a scene.

## Questions to resolve

1. Sketch the shortest first-run and repeat-use workflows. Compare a small companion app, an F4 launcher and a hybrid. Where do dependency checks, game detection, backup, upgrade, repair and uninstall belong? What can a player safely try before importing anything?
2. Design imports for a user with two body archives and a folder of paired takes. Handle mismatched parts, missing textures, duplicate builds, variant names, unsupported clips, interrupted conversion, safe retries and a catalog that requires a restart. Explain how a job gets from F4 to an external worker and back without blocking play.
3. Sketch a keyboard- and controller-friendly cast screen. Include player and highlighted NPC, independent searchable body choices, vanilla restore, searchable scenes, favorites, role swap, Play and Cancel. Explain focus, tab fallback, confirmation of the actual target, and what happens when a selected NPC leaves or a handle is reused.
4. Define what stays with the actor, role, scene, save and installation. Walk through body A → B → original, swapped roles, cancellation during startup, failed outfit recovery and removal of a temporary test actor. How do we prevent a stale selection from affecting a bystander?
5. Write the actual player-facing messages for a successful proportions change, unavailable native registration, partial scene compatibility, missing pose, an unsafe session, and a failed restore. Make important failures retrievable after a toast disappears. What belongs in a shareable diagnostics report? Keep private paths, names, content and machine details out by default.

## Requested response

Provide a recommended flow, two compact text wireframes, a state and recovery table, and a prioritized first-release scope. Finish with one combined Story Mode usability session a first-time tester can complete without developer help. Include success criteria for targeting, visible feedback, recovery, wardrobe preservation and uninstall. Mark which steps require capabilities that still lack retail evidence. Leave the underlying loader and retargeting algorithms to the engineering reviews.
