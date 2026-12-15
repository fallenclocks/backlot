# Fast asset loading: what applies to Backlot

15 December 2026 · public sources only · research step of the [native body loading plan](native-body-loading-plan.md) (that file and `sign-off-tiers.md` arrive with pull request #99)

This note records the loading practices that shaped the [body-loading lifecycle](native-body-lifecycle.md), the measurement that goes with each, and where else Backlot should use them. Every external claim links its source. Claims about Backlot link the code. Nothing here is retail evidence.

## Practices

### Loading

| # | Practice | What the source says | What Backlot does |
|---|---|---|---|
| L1 | Never load on the game thread. Request, then poll or get a callback. | Unreal's blocking load "could potentially stall your main thread for too long", and the async route should give "far fewer stalls and much lower memory usage" ([Epic, asynchronous asset loading](https://dev.epicgames.com/documentation/en-us/unreal-engine/asynchronous-asset-loading-in-unreal-engine)). | Verification and file reads happen once at cold load. The script fiber only advances a fixed-size state machine. |
| L2 | Cap the loading work per frame. | Unreal exposes "Maximum amount of time to spend doing asynchronous loading, in miliseconds per frame" ([Epic, streaming settings](https://dev.epicgames.com/documentation/unreal-engine/streaming-settings-of-the-unreal-engine-project-settings)). MTA's fibered loader yields when a slice exceeds its time budget and resumes next frame ([MTA wiki, GTA:SA resource streaming](https://wiki.multitheftauto.com/wiki/GTA:SA_Resource_Streaming)). | At most one adapter step per tick. Deadlines count ticks, never wall-clock waits. |
| L3 | Load an asset as one batch with one completion signal. Avoid chains where one read tells you what to read next. | DirectStorage: enqueue all reads for one asset with one status entry, read at least 32 KiB per request, and do not use it for dependency chains ([Microsoft, DirectStorage developer guidance](https://github.com/microsoft/DirectStorage/blob/main/Docs/DeveloperGuidance.md)). | A body set is one unit. Its full resource list is known when it is staged, so nothing is discovered during play. |
| L4 | Count references and release explicitly. Memory returns per container, not per item. | Addressables: every load is mirrored by a release, and "you can't unload part of an AssetBundle" ([Unity, Addressables memory management](https://docs.unity3d.com/Packages/com.unity.addressables@2.2/manual/MemoryManagement.html)). | One count per set, held by bound actors. The set is withdrawn only at zero, and only as a whole. |
| L5 | Give loading a memory budget and decide what happens at the limit. | Unreal's texture pool is a fixed size in MB (`r.Streaming.PoolSize`), and a mip bias is "used to accommodate a low streaming pool" ([Epic, texture streaming configuration](https://dev.epicgames.com/documentation/en-us/unreal-engine/texture-streaming-configuration-in-unreal-engine)). | Staging has a byte budget. Unreferenced sets are evicted oldest first. A set that still does not fit is refused and the actor keeps its vanilla body. |
| L6 | Load ahead of need. | Sunset Overdrive kept "as many as 10-11 'zones' loaded", and its load-order bugs were players reaching content before it had finished loading ([Game Developer on Elan Ruskin's GDC 2015 talk](https://gamedeveloper.com/design/how-insomniac-squeezed-last-gen-tech-to-build-the-open-world-i-sunset-overdrive-i-)). | Stage at startup and register as soon as Story Mode is confirmed. An actor is bound only after its set is registered and observed, so first use cannot wait on a read. |
| L7 | Order work by urgency, and do not rely on priority alone for ordering. | Unreal gives high-priority loads extra time per frame (same streaming settings page). DirectStorage warns that requests "can complete in any order". | Restores run before registrations, and registrations before binds. Completion is always confirmed by observation, never assumed from order. |

### Layout

| # | Practice | What the source says | What Backlot does |
|---|---|---|---|
| Y1 | Work out dependencies offline. | Unreal's Zen Loader moved dependency tracking to the staging step, cutting it "from seconds down to milliseconds" ([Epic, Zen Loader](https://dev.epicgames.com/documentation/en-us/unreal-engine/zen-loader-in-unreal-engine)). | The converter writes the catalog, names and digests. The runtime only checks them. |
| Y2 | Ship the bytes in the form the consumer uses, so loading is a pointer cast and not a parse. | rkyv "guarantees that no data is copied during deserialization", at the price of alignment padding ([rkyv, zero-copy deserialization](https://rkyv.org/zero-copy-deserialization.html)). | For the game, emit its own baked resource so its loader does no conversion. On the host, the device already serves shared `Arc<[u8]>` slices without copying ([`fi_device.rs`](../crates/backlot-vfs/src/fi_device.rs)). |
| Y3 | Compress each independently loadable piece by itself, with a codec chosen for decode speed. | DirectStorage: compress each section independently, since each request decompresses alone. meshoptimizer's vertex codec decodes at "3-6 GB/s" for about 2 to 4 times smaller data ([meshoptimizer](https://github.com/zeux/meshoptimizer)). | RDR2 fixes this for native resources: one raw DEFLATE stream per resource ([texture notes](rsc8-texture.md)). The choice is open only for Backlot's own formats. |
| Y4 | Store textures in the GPU's format. | DirectStorage: store textures unswizzled because the driver decides the memory layout. | Already done: the converter copies BC7 mips verbatim with no re-encode ([texture notes](rsc8-texture.md)). |
| Y5 | Split by level of detail, coarsest first. | meshoptimizer: build each level from the previous one and lay the index buffer out from the coarsest level. | The converter builds three levels by edge collapse ([asset report](asset-consumption-88.md)). RDR2 keeps all three in one drawable, so a partial load is not available there. |

### Hooking into a game's own loading

A mod has three places to join, and it needs all three for the engine to treat the asset as its own.

1. **The file layer**: where bytes come from.
2. **The catalog**: which names exist and who owns them.
3. **The request and lifetime layer**: who is using an asset and when it may unload.

| # | Finding | Source |
|---|---|---|
| H1 | Engines read their catalogs through fixed mount points, mostly at startup. FiveM's data files are entries that reference "a file to load in the game extra content mounting system", and only the engine's existing mounters are available ([FiveM data files](https://docs.fivem.net/docs/game-references/data-files/), [Cfx.re forum](https://forum.cfx.re/t/more-data-file-mounters/2497561)). Unreal mods hit the same wall: a mounted pak's registry is not loaded automatically and scanning "only happens at startup" ([Unreal forum primer](https://forums.unrealengine.com/t/knowledge-base-primer-loading-content-and-pak-files-at-runtime/536669)). | Late registration needs a mounter the engine itself supports. A catalog file on disk proves nothing. |
| H2 | Additive data only works where the engine's parser merges. The RDR2 reference loader's notes say its data file loading "only works for files whose parser supports additions", and that streaming files load "when the game loads" ([reference loader release notes](https://www.rdr2mods.com/downloads/rdr2/tools/76-lennys-mod-loader-rdr/page/16/)). | This is a third-party loader active before the Story Mode check, so Backlot cannot depend on it. It shows that the game has an additive route, not that Backlot may use it. |
| H3 | Supplying bytes on the engine's own request works better than patching call sites. MTA fixed custom models "by offering model resources on base model info request" (MTA wiki above). | Join the request layer so the engine's own counts and unloads apply. |
| H4 | Hooking file opens is engine-neutral but only swaps bytes for paths the game already asks for. Sledgehammer's file hooks cover `CreateFileW` and DirectStorage `OpenFile` (the `sledgehammer-io` crate documentation). | It cannot add a catalog entry, and RDR2 reads archives, so the device layer is the equivalent there. |
| H5 | RDR2 body components are catalog entries keyed by GUID with property and match tags, applied per actor by tag ([Cfx.re MetaPed overview](https://forum.cfx.re/t/ped-modification-and-metadata-overview-outfits-assets-expressions-shop-items-overlays-etc/5124046)). | For RDR2 the catalog join is the typed MetaPed registry plus the dictionary owner map. Both remain unproven for an original asset. |

**Observing that the game consumed the asset.** Each of these is a separate fact. None implies the next.

| Level | Observation | How |
|---|---|---|
| Source read | The game opened and read our bytes. | For real files, kernel file events carry the offset, size and thread of each read ([Microsoft, FileIo_ReadWrite](https://learn.microsoft.com/en-us/windows/win32/etw/fileio-readwrite)). For a virtual device, count opens, bytes and reader threads in the device. |
| Catalog | The game's own lookup knows the name. | A read-only status query with a stock control and an absent control. |
| Actor | The actor's rendered slots name our asset. | Tag readback on that actor and on a same-model bystander. |
| Pixels | The player can see it. | A screenshot with debug drawing off and a checker texture. Never automated. |

Unity documents the same trap from the other side: a released asset shows as released while it is still in memory until its bundle unloads. A status is not a measurement.

## Measurements

Record these for every step that reaches the game. Offline numbers come from the mock and are labelled offline-only.

| Metric | How to measure | Limit |
|---|---|---|
| Load time | Ticks and milliseconds from request to registered, and from request to bound. | Report only. No limit until a retail baseline exists. |
| Frame-time spike | Scene CPU on every tick where the loader took a step, against the same scene without it. Report median, p95, p99 and worst. | The whole scene stays at or under 1.4 ms CPU at p95 ([sign-off tiers](sign-off-tiers.md)). |
| Fiber cost of the loader | Time and allocations per loader tick. | Zero allocations and zero blocking calls. Offline result is in the [lifecycle note](native-body-lifecycle.md#offline-measurements). |
| Memory | Staged bytes on the host. Process working set before registering, after binding and after release. | Staged bytes within the budget. Working set returns to the baseline after release. |
| I/O | Opens, reads, bytes and largest read per resource, and which thread read. | Every byte served matches the staged digest. No read on the script fiber. |
| Residue | Open handles, catalog entries and bound actors after release and after a clean relaunch. | All zero. |

## Where else Backlot should use this

| Area | Today | Change |
|---|---|---|
| Virtual file device | Opens normalise a path string and take a write lock. Reads take a read lock and a map lookup ([`fi_device.rs`](../crates/backlot-vfs/src/fi_device.rs)). The asset report already calls this unfit for a hot callback. | Publish an immutable snapshot that readers load without a lock, and keep handles in fixed slots (L1, Y2). Needed before any game thread reads from it. |
| Clip loading | `load_loose_clips_dir` walks directories and parses every clip in one synchronous pass ([`bclip.rs`](../crates/backlot-stage/src/bclip.rs)). | Keep it at startup. Confirm that no F4 or IPC reload reaches it on the tick path, and move it to a worker if one does (L1). Read `.bclip` through a validated in-place view (Y2). |
| Pack loading | Manifests are parsed and checked at load. | Keep a digest index written by `package`, so load only compares (Y1). |
| Animation dictionaries and props | Two counters can disagree, and prop model requests retry without a count ([rage-ext needs](rage-ext-needs.md)). | One count per resource with release at zero (L4), and a counted, capped retry (L2). The dictionary release fix is already in review. |
| Body packages | Cold load has a 64 MiB read budget ([`native_assets.rs`](../crates/backlot-runtime/src/bodies/native_assets.rs)). | Keep the budget and add eviction order for when imports outgrow it (L5). |

## Limits of this research

- The GDC Vault recordings of the Insomniac streaming talks were not readable, so the Sunset Overdrive row rests on a press summary and has no numbers.
- No public source describes a supported way to add a catalog entry to retail RDR2 after startup. That question stays with step 1 of the plan and with private traces.
- Third-party loader pages are cited for facts about behaviour only. No code was read or copied.
