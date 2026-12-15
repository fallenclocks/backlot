# Native body lifecycle

**offline-only** for the game-neutral lifecycle and its mock. **wired-but-unverified** for the RDR2 route, which today stages on the host and then stops at registration with a logged reason. Nothing here has run in retail RDR2. No body has been published to the game by this code.

This note describes the interface every native body goes through, the off switch, which parts are RDR2-only, and what the offline measurements were. The practices behind the design are in [asset-loading-research.md](asset-loading-research.md). The sessions that would move a label are in [run-sheets/native-body-loading.md](run-sheets/native-body-loading.md).

## The six steps

| Step | What it means | Who is touched |
| --- | --- | --- |
| Stage | The host holds verified bytes for one body set and can serve them. | Host only. Allowed before the safety gate confirms. |
| Register | The game's own catalog learns the set. Success needs the game to answer for the new set, for a stock control and for an absent control. | Game catalog. No actor. |
| Bind | One actor is asked to wear a registered set. Success needs the actor to wear every part, every other slot to be unchanged, a bystander to be unchanged and the game to have read the staged source. | One actor. |
| Observe | Read-only facts about a set or an actor. Each fact is `Yes`, `No` or `Unknown`, and `Unknown` never counts as proof. | Nobody is changed. |
| Restore | The actor goes back to the body it had before the bind. Vanilla is reported only after a read confirms it. | One actor. |
| Release | The set is withdrawn from the catalog once no actor uses it. | Game catalog. |

`backlot_bridge::body_loading` holds the state machine (`BodyLoader`) and the adapter trait a game implements (`BodyLoadAdapter`). `backlot_bridge::body_loading::mock::MockBodyGame` is a headless game for tests, behind the crate's `mock` feature. The RDR2 adapter is `Rdr2Route` in `crates/backlot-runtime/src/bodies/native_assets/lifecycle.rs`.

## Rules the loader enforces

- **Off by default.** A loader that is off makes no adapter call and answers every request with `Fallback::Disabled`.
- **Nothing in the game before confirmation.** Only staging may run before the safety gate has confirmed single-player. A tripped gate abandons all work with zero further adapter calls except `abandon`, which must itself make no game call. Actors that were mid-change are reported `Unresolved`, never vanilla.
- **Catalog before actors.** An actor is bound only after its set is registered and observed with controls. A failed registration causes zero actor writes.
- **One mutating step per tick.** Each `tick` starts or polls at most one game-changing adapter step, so the cost of a tick is bounded and later work waits its turn.
- **No blocking and no heap.** The loader has fixed capacity (8 sets, 4 actors, 32 queued events), no locks, no file access and no allocation. A unit test rejects those types in the source, and an integration test counts allocations.
- **Deadlines.** Registration, bind and restore each have a tick deadline. A step that does not finish in time is undone and falls back.
- **Evidence, not return codes.** A bind that returns success but cannot show the set on the actor, or that changed another slot or a bystander, is restored and reported as a fallback.
- **Vanilla is a claim that needs proof.** If a restore cannot be confirmed the actor is `Unresolved` with the reason, and stays that way until a later restore succeeds.
- **Reference counts and a byte budget.** A set is released only when its last actor leaves. Staged bytes are capped (64 MiB by default) and the least recently used unreferenced set is evicted first.
- **Stale handles.** An actor is identified by handle and incarnation. A replaced or despawned actor receives no write.

## Off switch and fallback

Native loading is off unless `%LOCALAPPDATA%\Backlot\user\native-bodies.toml` contains exactly:

```toml
enabled = true
```

A missing file, an unknown key, a file over 4 KiB, a link, or anything that does not parse leaves native loading off. Deleting the file or setting `enabled = false` turns it off at the next launch. While off, the host does not read `native-bodies/`, the startup texture probe does not run, **Check mesh assets** answers "Native bodies are off", and **Apply player mesh** and **Apply NPC mesh** refuse before any game call. Safe mode and a disabled test actor also keep it off.

This changes existing behaviour: before this change the host loaded `native-bodies/` whenever the folder existed.

Every runtime failure keeps or restores the vanilla body and writes one `native_body` line to `logs/backlot.log` with the short set id and the reason, for example `Vanilla body kept / No qualified publication route`. The F4 row shows the same reason.

## RDR2-only and reusable

| Reusable for any game | RDR2 only |
| --- | --- |
| `BodyLoader`, its states, fallback reasons, events and counters | `Rdr2Route` and everything it calls |
| `BodyLoadAdapter` and the `Fact` evidence model | RSC8 YDD and YTD checks in `native_assets/payload.rs` |
| The off switch, the byte budget, reference counts and deadlines | The texture dictionary lookup with stock and absent controls in `native_assets/probe.rs` |
| `MockBodyGame` and the loader tests | Upper and lower body slots and the four ids read by `rendered_body_slots` |
| The offline budget test | The witnessed same-model path in `native_mesh.rs` and `backlot-native/src/body_slots.rs` |
| Content identity by SHA-256 of the package manifest | The startup catalog experiment in `native_assets/startup.rs`, which writes an external loader's layout and is not a route Backlot may use in retail |

The witnessed path is unchanged. When it reports "No matching wearer" or "Startup texture missing" and a package is staged, the F4 action now hands the request to the lifecycle. On RDR2 that ends in a vanilla fallback with the reason, because no publication route is qualified.

## RDR2 assumptions, named

Each of these is an assumption of the RDR2 adapter and not a property of the lifecycle.

1. A body is two drawables (upper and lower) and two single-entry texture dictionaries, addressed by four 32-bit ids.
2. A texture dictionary lookup that answers for the new id, answers for the stock control `generic_textures` and does not answer for an unused id shows the texture is known. It shows nothing about a drawable or the MetaPed registry.
3. No supported way is known to publish a new resource to retail RDR2 after the safety gate confirms. `Rdr2Route::register` therefore always fails, with "Texture controls inconclusive", "Drawable and registry unproven" or "No qualified publication route".
4. `source_read` cannot be observed today, because the host file device has no verified retail mount and takes locks. The route reports `Unknown`.
5. Actor identity is the entity handle plus the fit binding's incarnation.
6. The approved build is 1.0.1491.50. Any other build keeps native loading in fallback.

## Check against fable-ext and Sledgehammer today

This compares interfaces only. It makes no claim about how Fable loads assets.

| Lifecycle step | What fable-ext offers now | Fit |
| --- | --- | --- |
| Stage and register | `EngineBridge::mount_virtual_override` and `mount_virtual_overrides` (all or nothing), with `unmount_virtual_override` returning by handle | Maps to stage plus register. Staging and registration may be one call there, which the adapter can model by finishing `register` immediately. |
| Bind | `ActorWorld::set_body_override(handle, Option<&VPath>)`, default unsupported under the capability `bodies.assign`; `FableCharacterBridge::set_slot_mesh_override` per slot | Maps to bind. `None` maps to restore. |
| Observe | `actor.model_ready` event; slot override getters | Gives "actor wears it" only. There is no source-read or bystander fact today, so a Fable adapter would report `Unknown` and the loader would refuse to call the bind verified. That is the intended outcome until such a fact exists. |
| Restore and release | Clear the override, then unmount by handle | Maps directly. |
| Identity | `ActorHandle` and `PersistentActorId` | Maps to `ActorKey`. |

Sledgehammer's `sledgehammer-io::files` offers `CreateFileW` and DirectStorage `IDStorageFactory::OpenFile` hooks with a swappable `RedirectPolicy` behind a lock-free multiplexer. That is a file-layer join point and could supply the `source_read` fact for any game. Backlot does not use it for RDR2 today, and whether it is an acceptable route in retail RDR2 is a publication-feasibility question, not a settled one.

## Offline measurements

Measured by `crates/backlot-bridge/tests/body_loading_budget.rs` against the mock, so the numbers cover the loader's own bookkeeping and exclude any game call. Container with 4 cores of an Intel Xeon at 2.30 GHz, `dev-fast` profile, three runs, 80,000 ticks and 40,008 lifecycle steps per run.

| Measure | Result | Budget |
| --- | --- | --- |
| Heap allocations during ticks | 0 | 0 |
| Locks or blocking calls in the loader | 0 (source check) | 0 |
| Tick time, median | 72 to 74 ns | |
| Tick time, p95 | 85 to 117 ns | 1.4 ms per scene at p95; the test fails above 14,000 ns, which is 1% of it |
| Tick time, p99 | 100 to 138 ns | |
| Tick time, worst | 13.8 to 51.9 µs, from the test thread being preempted | |
| Mutating adapter steps per tick | at most 1 (asserted in every unit test) | |

Run it with:

```powershell
cargo test --profile dev-fast -p backlot-bridge --features mock --test body_loading_budget -- --nocapture
```

Not measured: load time, frame-time spike and memory in the game. Those need a route that publishes, and the retail sessions in the run sheet.

## What would change the labels

- The lifecycle stays **offline-only** until a real adapter completes a bind in a game.
- The RDR2 route stays **wired-but-unverified** until session A in the run sheet shows the off switch and the fallback behave in retail as they do in tests.
- Registration in RDR2 stays closed until step 1 of the plan (publication feasibility) names a supported route. That verdict is due on 2026-12-29 and is tracked in [native-body-findings.md](native-body-findings.md).
