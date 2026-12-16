# Streaming caller comparison

**offline-only** · Backlot against rage-ext `d460614`. Run from the workspace root with a read-only checkout of that revision.

```powershell
powershell -ExecutionPolicy Bypass -File tools/dev/check-rage-ext.ps1 -RageExtRoot C:/dev/rage-ext
```

The stock `check --json` command runs a fixed model replay and reports only
`"ledger_replay":"passed"`. It accepts no caller trace. The script runs the
stock checker through its synthetic project test, then builds a separate
adapter against the external ledger. Both builds reuse a cache under
`%TEMP%` and use the external lockfile's dependency versions. Backlot uses
its own target directory. No workspace manifest needs the external source.
`BACKLOT_RAGE_EXT_CHECKER` points to the adapter executable.

The adapter reads a JSON array on stdin and returns the same rows on stdout.
Each event carries `op`, `owner`, `class`, `hash`, `name` and `session`. The
result adds `refs`, `readiness`, `loaded`, `requests`, `unloads`, `residual`
and `outstanding`. Counts accumulate per class and hash across resets.
`residual` sums active ledger refs. `outstanding` sums requests minus
unloads across all keys, including earlier sessions. It measures unmatched
calls, not physical memory use. The reference counts ledger decisions.
Backlot counts native calls. Owners label actions in both traces.

The adapter starts in session 1, replaces the ledger on reset and accepts
readiness only for an active key in the current session. This extends the
stock model replay to all three classes. A retry polls without acquiring.
Session filtering alone cannot distinguish two acquisitions of the same key
within one session. The Backlot recorder accepts every completion, even
after release or reset. It polls the real status method at zero refs too.
`loaded` measures ledger membership independently of the poll.

## Results

The 2026-12-15 run passed the stock fixture and all 13 case assertions.
The test pins known differences across the full trace and checks shared
ownership failures even when both sides agree. Event numbers start at one.
Requests and releases go through the bridge's native commands or scene
dictionary commands. The harness checks dictionary polls against
`dict_states`. Prop cases call the attachment and cleanup methods directly.

| Case | First difference | Expected behavior and follow-up |
| --- | --- | --- |
| Known good | None | Two model hashes each receive one request and one unload. Both residual and outstanding end at zero. |
| Two owners and partial cancel | 4 | One dictionary request and one final unload. Repetition sends no extra unload. Backlot still reports loading after final release. Backlot should clear unowned dictionary state. |
| Repeated cancel with surviving owner | 4 shared | Owner 2 releases twice. Both ledgers unload while owner 1 still holds the model. Both hosts need idempotent per-acquisition release. |
| Late readiness | 4 | Both polls report loaded, but Backlot omits the model from loaded membership. At event 6 Backlot reports loaded with zero refs while the reference ignores the completion. Backlot should reconcile owned polls and reject unowned completions. |
| Unknown dictionary | 1 | Backlot's fallback reports loaded without a native call. The reference expects loading and one request. Backlot should report unresolved names explicitly. |
| Unknown particle asset | 1 | Backlot stays loading without sending the expected request. Both unknown-name cases also omit the reference unload. Backlot should resolve or reject before acquisition. Never issue a nameless native call. |
| Cross-class explicit releases | 4 | The same hash has three independent requests and unloads. No refs remain, but Backlot again reports loading for the released dictionary. |
| Reset and stale completion | 2 shared, 4 between sides | Reset drops the active ref without unloading on both sides. After reacquisition the old completion makes Backlot report loaded while the reference stays loading. Both end with two requests, one unload and zero refs. Backlot needs session-scoped ownership and acquisition tokens. |
| Same-session reacquire | 4 | The reference accepts completion for the new active key. Backlot polls loaded but membership stays false. Apply the same Backlot reconciliation as for late readiness. |
| Prop retry | 1 | Backlot requests with zero refs, requests again on retry and never unloads on cancel. Backlot should own one ref, poll on retry and release on cancellation. |
| Delete entity after retry | 1 | At event 3 `delete_entity` clears the queue but leaves two requests and zero unloads. Backlot should release pending model ownership during entity teardown. |
| Forget scene ped after retry | 1 | At event 3 `forget_scene_ped` also clears the queue with two requests and zero unloads. Backlot should apply the same owner cleanup on retirement. |
| Deliberately skipped release | 2 | The negative control retains one ref and sends no unload. The comparison catches both. No production change for this control. |

**Reset decision.** Treat a discarded ledger with outstanding requests as
a shared ownership leak. Both hosts should drain owned keys before replacing
the ledger while the backend is available. Replacing the ledger alone is
insufficient evidence of engine cleanup. The comparison records this choice
without changing either runtime.
