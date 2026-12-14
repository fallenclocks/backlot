---
title: Edit a shared prop track
description: Trim hand and support intervals, recover local drafts and inspect a handoff without starting the game.
---

Open **Prop tracks** in web Studio and load the handoff study. Select a contact, change its interval, fades or mode, then apply the batch. The giver's right hand, the receiver's two hands and the table share one world transform. All three hands grip the cup together on ticks 60 through 72 of the 180-frame study.

Start and end are inclusive. Fades extend outside the full-weight interval. Keep at least one full-weight contact at every tick and an overlap when passing between hands. **Leader** assigns the correction to the follower. **Shared** splits it equally. **Spacing** only pushes out penetration. These are offline correction requests. The editor does not move game objects.

## Keep an override

Each accepted batch adds one undo step. A no-op keeps redo. Browser autosave is scoped to the Studio origin and track identity. If saving fails, retry or download the override and confirm the download before switching. Reopen the JSON and compare the same tick. The source pack stays unchanged.

## Compare the tools

```powershell
backlot-cli sample-prop-track crates/backlot-stage/src/prop_tracks/handoff_study.json --tick 60
blender --background --factory-startup --python-exit-code 1 --python tools/blender/handoff_study.py -- --prop-track crates/backlot-stage/src/prop_tracks/handoff_study.json --self-test
```

Substitute your exported JSON to inspect an edit. The Blender study uses the included cup and its 180-frame timeline. The CLI and Studio sample validated v1 tracks without launching Blender or the game.
