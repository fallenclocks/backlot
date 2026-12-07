---
title: "Glossary"
description: "Definitions of content, staging, runtime, and verification terms used across Backlot documentation."
---

Short definitions of the terms the guides use. Where a term has a fuller description, the entry links to it.

## Player & Installation

| Term | Meaning |
| :--- | :--- |
| **`.asi` (`Backlot.asi`)** | A native Windows plugin DLL loaded into the game at startup by an ASI loader. |
| **ASI / Proxy Loader (`version.dll`)** | A small DLL placed in the game's root folder that loads `.asi` frameworks like `Backlot.asi` when the game starts. |
| **FOMOD** | Standard guided installer archive format supported by Vortex and Mod Organizer 2 (MO2). |
| **USVFS** | Mod Organizer 2's virtual filesystem that lets mods stack cleanly without copying files over the base game. |
| **MCM (`[F4]` Menu)** | Mod Configuration Menu — Backlot's pause drawer for toggling packs, changing mod sliders, and resolving hotkeys. |
| **`overrides.toml`** | The player's non-destructive settings file in `%LOCALAPPDATA%\Backlot\user\` for disabling packs/scenes or changing override priorities. |
| **Quarantine** | Isolating a single broken or conflicting pack/plugin at startup so the rest of your mods still run. |
| **Safe Mode** | Startup recovery mode (auto-triggered after 3 launch crashes) that skips third-party mods so you can still enter Story Mode. |
| **SemVer** | Semantic Versioning (`MAJOR.MINOR.PATCH`), used in `[dependencies]` so mods declare which versions they need. |
| **AddressLib (`BLAL`)** | Version-resilient table mapping game updates to internal memory addresses so plugins avoid breaking on minor patches. |

## Content

| Term | Meaning |
| :--- | :--- |
| **Pack** | A folder with a `manifest.toml` and optional clips and assets. Packs carry data only: scenes, masks, sockets, overrides. See the [Animator Guide](/animators/animator-guide/). |
| **Plugin** | A folder with a `plugin.toml` and code: a Lua 5.4 script or a native library built against the C-ABI. See the [Plugin & SDK Guide](/plugins/plugin-sdk-guide/). |
| **Manifest** | `manifest.toml`, the pack's description of everything it contains. |
| **Scene** | A staged interaction between one or more roles, made of nodes and edges. |
| **Role** | A named part in a scene (`initiator`, `target`, ...). An actor is assigned to each role when the scene starts. |
| **Node** | One stage of a scene: its clips, IK pins, contact anchors and timing. |
| **Edge** | A transition from one node to another, with the trigger and conditions that fire it. |
| **Clip** | One actor's animation for one node. Either a native game animation (`anim_dict` and `anim_clip`) or a `.bclip`. |
| **`.bclip`** | Backlot's own clip file: per-bone rotation tracks, and translation for the root, pelvis and facial bones. |
| **Bone mask** | A named set of bones a clip is allowed to drive. |
| **Canonical bones** | The 22 body bones of the `rage9_biped_v1` skeleton that every clip and solver can rely on. Fingers and facial bones are outside this set. |
| **Prop** | A game object attached to an actor's hand for a scene. |
| **Override pack** | A pack that replaces or layers clips and wardrobe under stated conditions, without editing the pack it overrides. |

## Staging and Contact

| Term | Meaning |
| :--- | :--- |
| **Approach** | The start of a scene, when actors walk to their positions. |
| **Alignment** | Placing and turning the actors relative to each other once they have arrived. |
| **Posture** | The body's support state for a node: standing, kneeling and so on. Only standing is fully supported in the game today. |
| **Socket** | A named point with an orientation on a body or prop, such as the tip of a held bottle or the entry of the mouth. |
| **Corridor** | A channel inside a body that a probe can enter, described by an entry socket, a path and a radius profile. |
| **Probe** | The thing entering a corridor: a prop or a body part. |
| **Contact anchor** | A node's instruction to bring one socket to another and keep it there. `corridor_align` is the kind that lines a probe up with a corridor. |
| **Contact profile** | Named rules for how far two body parts may touch or overlap: `forbid`, `surface_contact` with a depth limit, or `allow_overlap`. |
| **IK pin** | A request that a hand or foot stay at a target while the clip plays. |
| **Effector** | The solved target for a limb on a given tick. A 6-DoF effector fixes orientation as well as position. |
| **Grasp** | The finger pose computed around a held prop from its measured size. |
| **Scene hold** | The engine keeping a scene actor other than the player at the place the scene left them. |
| **Root motion** | Movement of the whole character carried in the clip, as opposed to movement of its limbs. |
| **Soft tissue / deform field** | The surface deformation computed from contact. Not yet visible on the game's own bodies. |
| **DLS / XPBD** | Physics/IK solvers Backlot uses for full-body reach (Damped Least Squares IK) and elastic tethers/spring chains (Extended Position Based Dynamics). |
| **LuGre / C2 Wendland** | Mathematical models used for surface skin friction/drag (`LuGre`) and smooth automatic Blender bone-weight falloff (`Wendland`). |
| **SPID / OAR / CBPC** | Popular Skyrim modding patterns Backlot mirrors declaratively: rule-based tag distribution (`SPID`), conditional animation layering (`OAR`), and spring-bone collision physics (`CBPC`). |

## Runtime

| Term | Meaning |
| :--- | :--- |
| **Safety gate** | The check that the session is single-player. It moves from `Unknown` to `Confirmed` after 30 clean probes and latches `Tripped` if the session looks online. Nothing is sent to the game unless it is confirmed. |
| **Script fiber** | The game thread on which native calls are legal. Backlot does all its game calls there. |
| **Native** | A function the game exposes to its own scripts. |
| **Snapshot** | The read-only picture of the world Backlot takes each tick: actors, positions, bones. |
| **Live backend** | The code that turns Backlot's commands into game calls (`Win32Rage9Ops`). |
| **Recording stub** | The stand-in that records a command without acting on it. Offline tests use it, and the live backend falls back to it for commands the game cannot yet perform. |
| **Capability** | A named thing the live backend can do right now, which a plugin can query before asking for it. |
| **Native trace** | The live backend's short log of what it asked the game to do. See the [Live QA Guide](/start/live-qa-guide/#4-reading-the-native-trace). |
| **Studio** | The offline 3D viewer and hot-reload server started by `backlot-cli studio`. |
| **IPC** | The local socket (default port `7879`) through which the command line and Studio talk to a running game session. |
| **C-ABI** | The versioned binary interface between the host and native plugins. |
| **`host.*`** | The functions a Lua plugin can call. |
| **Sidecar / cosave** | Backlot's own save file kept beside the game's save. |

## Project

| Term | Meaning |
| :--- | :--- |
| **offline-only** | Tested against mocks; nothing reaches the game, or the live backend forwards the call to the stub. |
| **wired-but-unverified** | A code path into the game exists, without recorded in-game evidence. |
| **live-verified** | Dated in-game evidence is committed and cited. Defined in [`ROADMAP.md`](/contributing/roadmap/#status-labels). |
| **Testbed** | RDR2 Story Mode, the game Backlot runs in today while the GTA VI PC release does not exist. |
| **`z_up_rh`** | Backlot's coordinate convention: `+Z` up, `-Y` forward, `+X` to the character's left, metres. |