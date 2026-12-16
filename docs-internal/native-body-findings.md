# Native body loading: findings

Updated 2026-12-16. The offline verdict is due 2026-12-29. This note records the furthest step reached, the evidence for each step and the decision.

## Where it stands

| Step | State | Evidence |
| --- | --- | --- |
| 1. Publication feasibility | **Startup catalog route closed.** A route after confirmation is not evidenced | Offline review of three recordings and retail session B, below |
| 2. Texture consumption | Not started; blocked on step 1 | |
| 3. Drawable and metadata | Not started | |
| 4. One actor | Not started. The witnessed same-model path stays **wired-but-unverified** | |
| 5. Repeatability | Not started | |
| 6. Decision | Open | |

Furthest step reached: none passed. Go or no-go: no-go through the startup catalog under the current rules. The final decision waits on whether a registration path that works after confirmation can be evidenced by 2026-12-29.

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

## Step 1: retail session B on 2026-12-15

One retail Story Mode launch on build 1.0.1491.50, DirectX 12, spare save, no staged package, no Backlot file mount. Windows Performance Recorder captured file I/O for the whole launch from outside the game, and Backlot's own log supplied the gate times. The recording and the log stay on the developer machine. The figures below come from an analysis run there on the recording in place; this note's author did not re-derive them.

The recording holds 11,485,524 events over 375.0 s with no lost events and no lost buffers. All times are seconds from the start of the game process.

| Event | Time | Source |
| --- | --- | --- |
| First archive open | 12.2 | recording |
| DirectRage foothold active | 16.5 | Backlot log |
| Last successful archive open (a DLC archive) | 74.7 | recording |
| Last loose catalog or metadata probe | 75.0 | recording |
| **Gate confirmed at probe 30** | **80.4** | Backlot log |
| Crash handler and graphics hooks armed | 81.6 | Backlot log |
| Skeleton hook armed | 82.1 | Backlot log |
| Clean exit | 306.0 | recording |

| Group, for the game process | Before confirmation | In the 225.6 s after confirmation |
| --- | --- | --- |
| Archive opens | 22,466 attempts, 1,068 successful across 89 archives, from 12.2 to 74.7 | 0 new opens. 2 failed repeat probes at 89.0 of one archive name already probed 9 times before confirmation |
| Loose catalog, manifest and metadata opens | 4,954 attempts, 14 successful, from 11.2 to 75.0 | 0 |
| Folder listings of archive or catalog folders | 0 | 0 |
| Reads from archives already open | ongoing | 4,539 reads across 46 archives, so the recorder was live throughout |

Result by the run sheet's rule: **no route through the startup catalog.** Archive and catalog discovery ended 5.4 s before the gate confirmed, and nothing was discovered in the three minutes and 45 seconds after.

The order looks structural and not a near miss, though that is an inference from one log and not a measurement. The gate counts probes on script ticks, script ticks appear to begin once the session has loaded, and the game discovers its archives and catalogs while loading the session. If so, confirmation cannot come before discovery ends. The gap from foothold to confirmation here was 63.9 s, in line with the 66 to 75 s seen in earlier launches.

The game never lists a folder to find archives. It asks for names it already expects. A new file is found only if something the game already reads names it.

One launch is one sample. It matches the order seen in all three earlier recordings.

A side observation for the pack loader: Backlot's own watcher listed its packs and plugins folders 5,798 times during this launch, about 19 times a second. That is outside this note's scope and is worth a look against the research note's advice on polling.

## What is left

A new body can reach the game only in one of two ways.

1. **Before confirmation**, by having Backlot answer the game's startup reads with extra content. This works mechanically for third-party loaders. It breaks the rule that nothing reaches the game before 30 clean probes, because Backlot would act before it knows the session is Story Mode. It needs an explicit decision to change that rule.
2. **After confirmation**, through a registration path inside the running game. There is a public precedent in the same engine family: a multiplayer client documents that a resource, which may hold streaming assets, "can be started, stopped and restarted at any time" ([FiveM, introduction to resources](https://docs.fivem.net/docs/scripting-manual/introduction/introduction-to-resources/)). That is a different title and a different client. It is a lead for retail RDR2 and not evidence. Nothing recorded so far shows such a path on build 1.0.1491.50, and the recorded call graph shows no registered function reaching the catalog writers.

Until one of those is settled, every first-use request ends in the vanilla body with a logged reason, and native loading stays off by default.

## If the verdict is no-go

The earliest failed step is step 1. The observation that reopens it is a game-side open or registration of a new resource after gate confirmation, on build 1.0.1491.50, with a stock control and an absent control behaving. Bodies then stay vanilla, and the off switch stays off by default.
