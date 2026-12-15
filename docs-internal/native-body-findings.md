# Native body loading: findings

Updated 2026-12-15. The offline verdict is due 2026-12-29. This note records the furthest step reached, the evidence for each step and the decision.

## Where it stands

| Step | State | Evidence |
| --- | --- | --- |
| 1. Publication feasibility | **Undecided** | Offline review of three recordings, below |
| 2. Texture consumption | Not started; blocked on step 1 | |
| 3. Drawable and metadata | Not started | |
| 4. One actor | Not started. The witnessed same-model path stays **wired-but-unverified** | |
| 5. Repeatability | Not started | |
| 6. Decision | Open | |

Furthest step reached: none passed. Go or no-go: not yet decided.

The lifecycle, the off switch and the vanilla fallback exist and are tested offline ([native-body-lifecycle.md](native-body-lifecycle.md)). Until a step 1 route is named, every first-use request in RDR2 ends in the vanilla body with a logged reason.

## Step 1: offline review on 2026-12-15

**offline-only.** Read-only review on the developer machine. Nothing was changed, launched or copied out.

The private evidence folder held no recording, so the review used the three RDR2 recordings present on the machine: two from 11 December and one from 13 December, all from the same executable, build 1.0.1491.50. Each samples call stacks every 5 ms in 100 ms windows. Times are seconds from recorder start, which is after the first presented frame. The offset from process start is not recorded.

| Recording | Length | DLC parent | Manifest child | Candidate writer | Shared-reference writer | Texture lookup | Drawable sibling |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 11 Dec A | 375.3 s | 42 windows, 1.7 to 58.9 | 13 windows, 30.1 to 35.4 | once, 34.4 | once, 34.5 | 5 windows, 95.4 to 175.3 | never |
| 11 Dec B | 399.8 s | 41 windows, 1.9 to 59.2 | 12 windows, 29.5 to 35.5 | once, 34.4 | once, 34.6 | 2 windows, 326.9 and 388.5 | never |
| 13 Dec | 684.5 s | 42 windows, 1.3 to 58.7 | 12 windows, 29.3 to 33.9 | not sampled | once, 34.0 | 4 windows, 116.2 to 646.1 | never |

`tools/dev/asset_trace.py --profile rdr2 --correlate` ran on two of the three. The oldest has no global-writes section and fails the correlate step. In both that ran, 4 of 6,991 hash targets reach the request branch and none reaches the candidate writer, the manifest child or the shared-reference writer by recorded direct calls.

What this shows: in all three launches the catalog, manifest and DLC paths were sampled only in the first minute, in the same order, and only texture lookups were sampled later.

What it cannot show:

- **When the gate confirmed.** None of the recordings contains Backlot's confirmation. The 66 to 75 second figures in [restart-registration-handoff.md](restart-registration-handoff.md) come from other launches on another clock and cannot be ordered against these samples.
- **Any file open.** The recording format has no record for file opens or lookups.
- **Whether the startup paths can run again later.** Sampling misses short calls, and absence in a sample is not absence in the game.

Verdict for step 1: **undecided.** No route is shown, and the path is not shown to stop either.

## What would decide it

Session B in the [run sheet](run-sheets/native-body-loading.md): one retail launch with the game's file opens and Backlot's confirmation on one clock.

- If archive and catalog discovery ends before confirmation, the startup catalog is closed to Backlot under the rule that nothing reaches the game before 30 clean probes. The verdict would then be no-go for first use, with the vanilla fallback, unless a registration interface that works after confirmation is evidenced on this build.
- If discovery continues after confirmation, that window is the next thing to test with one original resource.

## If the verdict is no-go

The earliest failed step would be step 1. The observation that reopens it is a game-side open or registration of a new resource after gate confirmation, on build 1.0.1491.50, with a stock control and an absent control behaving. Bodies then stay vanilla, and the off switch stays off by default.
