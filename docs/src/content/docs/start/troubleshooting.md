---
title: "Troubleshooting"
description: "Symptoms, causes, and fixes for pack authoring, props, scene actors, and live in-game sessions."
---

Symptoms seen while authoring packs and running Backlot in the game, with the cause and what to do. Finding numbers such as `D1` refer to the [2026-12-06 animation and contact audit](https://github.com/fallenclocks/backlot/blob/main/docs-internal/audits/2026-12-06-animation-and-contact-audit.md). For reading the trace mentioned below, see the [Live QA Guide](/start/live-qa-guide/).

---

## Animations and Packs

| Symptom | Cause | What to do |
| :--- | :--- | :--- |
| The pack lints clean and the scene starts, but no custom animation plays. | `[assets] clips_dir` is missing. The game session loads `.bclip` files only when it is set, and skips them silently otherwise (`D4`). | Add `clips_dir = "clips"` under `[assets]`. |
| Body animation plays but fingers and face stay still. | The clip names a bone mask with `preserve_cloth_hair = true`, which drops every track outside the 22 body bones (`D1`). | Remove `bone_mask` from the clip, or use a full-body mask with `preserve_cloth_hair = false`. See the [Animator Guide](/animators/animator-guide/#bone_masksname--pack-namespaced-references). |
| Motion looks stepped, as if at half the frame rate. | The clip was up-sampled by straight-line blending, for example 30 fps doubled to 60 fps, so velocity jumps at every original key. | `backlot-cli smooth-clip clip.bclip --out clip.bclip`. Key frames keep their exact values. |
| The pose dips toward the game's idle between two stages. | Consecutive non-looping nodes fade out and in separately, and the two clips are not blended with each other (`D3`; found by reading the code, not reproduced). | Make the first node loop until the edge fires. |
| A seated or lying scene floats, sinks or slides. | Only standing is supported. Other postures switch foot locking off and nothing else (`F3`). | Not fixable in a pack today. |
| A third actor ignores approach and alignment. | Staging reads the first two roles (`F2`). | Not fixable in a pack today. |
| A character moves at a different speed on another machine. | Root motion is applied once per tick, so it follows frame rate (`D2`). | Do not author root motion yet. |
| The pack is listed as quarantined. | The loader rejected its manifest. | Run `backlot-cli lint <pack>`; see the [Player Guide](/start/player-guide/), Per-Pack Quarantine. |

## Props and Hands

| Symptom | Cause | What to do |
| :--- | :--- | :--- |
| A held prop sits partly inside the hand. | The attach pose was authored against a narrower prop than the game's model. The engine measures the model and pushes the prop out of the palm by up to 45 mm; a larger overlap is taken as intended. | Look for `PROP_REATTACH` in the trace. If the overlap is larger than 45 mm, correct the attach offset in the pack. |
| The thumb hangs beside the prop. | Fixed in the engine: the thumb's opposition is re-aimed when its sweep misses. | Update the build. If it persists, the prop's measured size is probably wrong; check `r=` and `len=` on the `PROP_ATTACH` line. |
| The wrist bends sharply when a hand is aimed at a target. | The solve moved the hand far from the clip's pose. The live solver now swings the elbow to relieve the wrist. | Update the build. Not yet seen in the game; report what you see. |
| A prop held outside a contact scene has open fingers. | The finger grasp runs only inside a contact anchor (`F10`). | Not fixable in a pack today. |

## Scene Actors

| Symptom | Cause | What to do |
| :--- | :--- | :--- |
| The other character walks off mid-scene while the pose keeps playing on them. | Another game script gave them a task. The engine now anchors each scene actor and puts them back. | Update the build. The trace should show `HOLD_SETTLE` once; a constant stream of `HOLD_REPIN` means something keeps driving that actor. |
| Two characters overlap. | Overlap is measured but bodies are not pushed apart (`F6`). | Adjust `pair_separation_m` or the approach offsets. |

## Running in the Game

| Symptom | Cause | What to do |
| :--- | :--- | :--- |
| `live status` never reports `single_player_safe`. | The safety gate needs 30 clean probes in Story Mode. A session that looked online trips it for the rest of the process. | Wait at least a few seconds after loading into Story Mode. If it tripped, restart the game. |
| The game exits a couple of seconds after reaching Story Mode, with exit code `0xC0000096`. | Another overlay had hooked the same graphics entry point and an older Backlot build overwrote it. | Update the build; hooks now chain onto an existing one. |
| `live smoke` fails `anim_stream_play_stop`. | The animation dictionary did not stream in. | Pass a dictionary and clip known to exist with `--dict` and `--clip`. |
| A plugin call such as `host.set_garment_state` returns `false`. | The live backend cannot perform it yet. | Check `host.supports(name)` first; see [Live Backend Capabilities](/plugins/plugin-sdk-guide/#live-backend-capabilities-query_capability-v011). |
| Something worked offline in `sim` or Studio but not in the game. | Several controls end in a recording stub in the live backend. | See [What Works in the Game Today](/animators/animator-guide/#what-works-in-the-game-today) and [Known Gaps](/contributing/roadmap/#known-gaps). |

## Getting Help

Collect a bundle before reporting a problem:

```powershell
cargo run -p backlot-cli -- doctor --game-root "<GAME_ROOT>" --bundle support.zip
```

Include the last lines of `backlot-cli live trace --limit 64` if the game was still running.