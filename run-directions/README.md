# Run directions

`rdr2-story.json` is backlot's run directions for Red Dead Redemption 2 in Story Mode (`sledgehammer.run-directions/1`): the screens an AI model can tell apart on a screenshot, the key presses that move between them, the actions backlot wants named, and what a session must never do. With them an AI model runs a discovery session in place of a person who plays and narrates: it sends one listed action at a time, looks at a picture of the game after each, and the recording carries an exact label and time for every action. The file holds no addresses and no game bytes. The format, the checker, the planner and the session tools live in [Sledgehammer](https://github.com/fallenclocks/sledgehammer) (`sledgehammer-discover` and `sledgehammer-mcp`, see its `run-directions/README.md`); a game's directions live with the framework that wants the game explored, so RDR2's live here, next to its engine pack.

- **Story Mode only.** The directions name the engine pack `rage` and the title `rdr2`, and Sledgehammer refuses to check them or to start a session without `engine-packs/rage.json`, whose hazard `rdr2-online-mode` then prints its warning. The `never` rules forbid every online entry, every choice in the pause menu, saves, weapons, horses, people and the use of anything in the satchel. No action clicks or confirms anything: the listed input opens a screen, closes it, jumps, cycles the camera or waits.
- **Not yet tried in the game (`offline-only`).** The keys are the game's defaults for keyboard and mouse as public key lists give them, and the screen descriptions were written without the game in front of the writer. No session has run yet. A session is what confirms them: a trial counts only when the picture after the action shows the screen the directions expect, so a wrong key or a wrong description shows up as trials that do not count. Correct the file after the first session and raise `version`.
- **Keys left out.** Home opens the launcher's overlay, so no action uses it. Sledgehammer refuses the keys that leave any game (the Windows keys, Alt+Tab, Pause and the rest of its list).
- **Wishes with no action yet.** `player.crouch`, `player.whistle` and `ui.weapon_wheel.open` are on the wish list with the reason nobody has written their input. Plans leave them out until someone does.

## Running a session

The developer starts the session, and only the developer can. From the Sledgehammer self-test bundle, with the game set to borderless or windowed and to DirectX 12, and with Backlot and every other mod moved out of the game folder as that bundle's README asks:

```text
.\Record-RDR2.cmd -AiSession -RecordMinutes 60
```

When the window says so, load a Story Mode save, get off the horse, stand on flat open ground away from people, animals, camps, roads and water with no weapon in hand, and leave the game in front. The AI model works through `sledgehammer-mcp`, started with the game's EXE and these two files added to its command (the whole command is in the bundle's README, under "Run the whole discovery pipeline on a game"):

```text
--directions "<backlot>\run-directions\rdr2-story.json" --pack "<backlot>\engine-packs\rage.json"
```

`<backlot>` is a checkout of this repository. The model then has the seven `session_*` tools and sends nothing of its own making. Press Pause in the game to hold its input, and switch to another window to make it wait. Pictures, the trace and the session's journal stay on that PC.

To see the plan a session follows, or to read the brief the model gets:

```text
sledgehammer-discover directions plan run-directions/rdr2-story.json --pack engine-packs/rage.json --seed 1
sledgehammer-discover directions brief run-directions/rdr2-story.json --pack engine-packs/rage.json
```

CI checks every file here with `sledgehammer-discover directions check` and plans it with `directions plan` at a pinned Sledgehammer commit (`.github/workflows/run-directions.yml`). A check proves the file is consistent; it cannot prove a key does what the file says in the game.
