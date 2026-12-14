---
title: Preview a cast and inspect hand contacts
description: Choose an open-ground pair in F4 and inspect recent hand measurements in F9.
---

## F4 Preview

Choose an eligible open-ground scene with initiator and target roles. Cycle the actors or swap the pair. The current snapshot supplies distances and handle labels such as **Player** and **NPC #42**. The cast is local to the session. Play checks the identities and availability again. If a character disappears, reselect the role. Cancel ends only the preview.

## F9 inspection

During a preview, the inspector keeps up to 512 recent ticks for both hands on each actor. The gap comes from a **pre-command snapshot**. The IK residual describes the solver prediction. Neither proves where the game applied the pose. Use a synchronized post-command recording for strict evidence.

| Key | Action |
| --- | --- |
| Tab | Cycle the four hands |
| Page Up / Page Down | Freeze the recorded window and step one sample |
| Home | Jump to the largest measured gap error for the selected hand |
| End | Resume recording or dismiss a finished recording |

Scrubbing only moves the cursor. Pausing, stepping gameplay and changing speed are disabled when another scene is running. The weight strip uses `+` for approach, `=` for hold, `-` for release, `.` for no weight and `?` for a discontinuity. Brackets mark the selected interval.

**Inactive** means there was no positional request. **Missing** means a solve or bone is unavailable. **Stale** marks a mismatched observation. **Invalid** rejects malformed data. **Unreachable** means the wrist request exceeded the solver's reach bounds. A measured gap can remain even without a clamp.

The in-game path is **wired-but-unverified**. The preview lifecycle and cursor have mock coverage.
