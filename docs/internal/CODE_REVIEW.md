# Backlot Code Review Findings

**Scope:** Read-only audit of the Backlot Rust workspace (`crates/*`, `include/plugin_sdk.h`, `templates/*`, `docs/*`, `README.md`)  
**Commit Reviewed:** `bb52240`  
**Host Environment:** macOS (`arm64`)

## Verification Results

| Check | Command | Initial Review | Post-Remediation |
| :--- | :--- | :--- | :--- |
| Workspace unit tests | `cargo test --workspace` | 54 passed, 0 failed | **85 passed, 0 failed** (`backlot-asi` 15, `backlot-bridge` 9, `backlot-cast` 11, `backlot-cli` 4, `backlot-native` 8, `backlot-scan` 2, `backlot-sdk` 13, `backlot-stage` 23) |
| Bridge all-features tests | `cargo test -p backlot-bridge --all-features --offline` | 7 passed, 0 failed | **9 passed, 0 failed** |
| Strict Clippy | `cargo clippy --workspace --all-targets -- -D warnings` | 0 warnings | **0 warnings** |
| Release `backlot-asi` + CLI + Templates | `release` build, `lint`, `sim`, Lua/C++17/Rust `conformance` | Not run | **All passing** |

> [!TIP]
> **Remediation Status:** All **5 Critical (C1–C5)**, all **11 High (H1–H11)**, all **12 Medium (M1–M12)**, **L1**, and **L2** cleanup items (shared `backlot_bridge::fs_util` atomic-write helpers, dead `ProportionCache` removal, unified `lint_pack_set` via `resolve_pack_load_order`, `tick > 0` empty-actor abort, bounded Studio HTTP lines, and docs alignment) have been completed. Remaining open items are strictly launch-day / next-ABI work (runtime native hook registration for ABI v0.3 and GTA VI RAGE 9 native hooks).

---

## 1. Critical Findings

### C1. Stacked Borrows / `noalias` provenance UB on `Box<HostTrampolineState>` in native plugin loader
- **Location:** `crates/backlot-sdk/src/loader.rs:219-280`
- **Why it matters:** Line 225 derives raw pointer `state_ptr` from `&*state`, then line 245 moves `state: Box<HostTrampolineState>` into `LoadedLibGuard`, and line 268 accesses `guard.state` through the `Box` before line 280 passes `guard._vtable` (which contains `host_ctx: state_ptr`) to `init_fn`. Moving and accessing a `Box` asserts unique ownership (`noalias`), invalidating `state_ptr` under Rust's aliasing model before the C trampolines dereference it.
- **Concrete fix:** Allocate with `Box::into_raw(state)` (or `Arc::into_raw`), store the raw pointer in `LoadedLibGuard`, mutate `plugin_id_hash` through that raw pointer, and reclaim it with `Box::from_raw` in a custom `Drop` impl **after** `ManuallyDrop::drop(&mut self.lib)` and dropping `_vtable`.

### C2. Native plugins are unloaded immediately after `plugin_init` while templates cache `HostApiVTable`
- **Location:** `crates/backlot-sdk/src/loader.rs:191-195`, `crates/backlot-sdk/src/loader.rs:215-312`, `crates/backlot-sdk/src/plugin_dir.rs:171-183`, `templates/sample-plugin-cpp/plugin.cpp:9`
- **Why it matters:** `load_native_plugin_with_ui` drops `LoadedLibGuard` on return, immediately calling `dlclose`/`FreeLibrary` and freeing `_vtable` and `state`. Any plugin that caches `g_host = *host` (as `templates/sample-plugin-cpp/plugin.cpp:51` does) or starts background work hits use-after-free and unmapped code execution. Additionally, `HostApiVTable` has no `register_hook` function, `host_get_core_meter` returns hardcoded `0.85`, `host_queue_abort_scene` only increments an unread atomic counter, and `host_free_bytes` is a no-op.
- **Concrete fix:** Return an owned `LoadedNativePlugin` handle (keeping `LoadedLibGuard` alive) and store it inside `RuntimeHost` until teardown; wire real hook registration and live host trampolines (or explicitly restrict `load_and_verify_native_plugin` to conformance probing and document that `host` is only valid during `plugin_init`).

### C3. Windows `DllMain` `DLL_PROCESS_DETACH` unloads the DLL while `backlot_bootstrap_thread` is still executing
- **Location:** `crates/backlot-asi/src/win32_entry.rs:48-65`, `crates/backlot-asi/src/win32_entry.rs:70-89`
- **Why it matters:** `DLL_PROCESS_ATTACH` spawns `backlot_bootstrap_thread` and immediately calls `CloseHandle` without pinning the module. `DLL_PROCESS_DETACH` ignores `_lpv_reserved` and returns `1` immediately while `backlot_bootstrap_thread` is still inside `std::thread::sleep(50ms)`. On a dynamic `FreeLibrary` (`_lpv_reserved == NULL`), Windows unmaps `backlot_asi.dll` before the thread exits, causing an access violation when the thread wakes.
- **Concrete fix:** Pin the module on attach via `GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN, ...)` (standard for resident `.asi` hosts), or hold a module reference and terminate the thread via `FreeLibraryAndExitThread`; branch on `_lpv_reserved.is_null()` inside `DLL_PROCESS_DETACH`.

### C4. Lua 5.4 sandbox leaves `coroutine` enabled, allowing `pcall`-equivalent error catching and exponential budget bypass
- **Location:** `crates/backlot-sdk/src/lua_sandbox.rs:110-129`, `crates/backlot-sdk/src/lua_sandbox.rs:433-468`
- **Why it matters:** `StdLib::ALL_SAFE` includes `coroutine`, and `coroutine` is not stripped. In Lua 5.4:
  1. `coroutine.resume` acts as `pcall`, letting scripts catch and swallow `LUA_BUDGET_EXCEEDED`.
  2. Each new coroutine starts with a fresh `hookcount = 1000`, so a nested tree of coroutines each running `< 1000` instructions can execute arbitrary/exponential CPU without firing the `LUA_MASKCOUNT` hook, freezing the host.
- **Concrete fix:** Add `"coroutine"` to the `forbidden` globals list (or initialize `Lua::new_with` using `StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH` instead of `ALL_SAFE`).

### C5. Lua `__gc` finalizers run unguarded during `lua_close()` and hang the host permanently
- **Location:** `crates/backlot-sdk/src/lua_sandbox.rs:457-458`
- **Why it matters:** `self.lua.remove_hook()` removes the instruction hook immediately after `load_script` / `invoke_hook`. Any script containing `setmetatable({}, { __gc = function() while true do end end })` runs its `__gc` finalizer inside `lua_close()` when `LuaPluginSandbox` is dropped—even after a failed load—permanently hanging `RuntimeHost`, `abi-check`, or `conformance`.
- **Concrete fix:** Strip `setmetatable` or replace it with a Rust wrapper that rejects metatables containing `__gc` and `__close` keys, **and** keep a persistent instruction-budget hook installed for the entire VM lifetime (resetting its counter before each call and before `Drop`).

---

## 2. High Findings

### H1. Safe-Rust soundness hole, unaligned pointer dereference, and invalid enum discriminant risk at C-ABI boundary
- **Location:** `crates/backlot-sdk/src/abi.rs:81-90`, `crates/backlot-sdk/src/abi.rs:134-153`, `crates/backlot-sdk/src/loader.rs:76-77`
- **Why it matters:**
  - `HostApiVTable` exposes safe `extern "C" fn` pointers that dereference raw pointers (`ctx`, `ptr`, `out_val`, `desc`), allowing safe Rust code to trigger UB without `unsafe`.
  - `loader.rs:77` evaluates `unsafe { &*desc }` without checking pointer alignment (unlike `out_val.write_unaligned` on line 113).
  - `HookEvent.kind` uses the Rust enum `HookKind` (`0..=4`) instead of `u32`; receiving any other discriminant across FFI is immediate UB.
- **Concrete fix:** Change `HostApiVTable` function pointers to `unsafe extern "C" fn`; check `desc.is_aligned()` (or use `ptr::read_unaligned`) in `with_trampoline_ui`; change `HookEvent.kind` to `u32` (matching `GtaHookEvent`) and convert via `HookKind::from_u32`.

### H2. `RuntimeHost::apply_deferred_actions` silently loses teardown/init commands when called outside `guarded_tick`
- **Location:** `crates/backlot-asi/src/lib.rs:731`, `:757`, `:785`, `:805`, `:817`
- **Why it matters:** `apply_deferred_actions` pushes `AbortScene` cleanup and `TriggerScene` init commands into `self.cmd_scratch`. When `dispatch_hook`, `start_scene`, or `abort_scene` is called between ticks, the next `guarded_tick` runs `self.cmd_scratch.clear()` at line 817, silently discarding all `RestoreActorAppearance`, `SetAmbientAiLock(false)`, `SetPairwiseNoCollision(false)`, `ClearCinematicCamera`, and `ReleaseAnimDict` commands. The unit test at `crates/backlot-asi/src/lib.rs:1117-1119` missed this because it did not assert zero leaked snapshots/locks on the following tick.
- **Concrete fix:** Route deferred commands into `self.pending_init_cmds` when called outside `guarded_tick` (or pass an explicit `out_cmds: &mut Vec<SceneCommand>` target).

### H3. `guarded_tick` panic discards drained `pending_init_cmds`, desynchronizing bridge and ledger
- **Location:** `crates/backlot-asi/src/lib.rs:819-821`, `:925-933`
- **Why it matters:** `guarded_tick` moves `self.pending_init_cmds` into `self.cmd_scratch` at the top of the tick. If a panic occurs inside `capture_snapshot`, `dispatch_hook`, or `runner.tick_with_nudges`, `self.cmd_scratch.clear()` wipes all lossless lifecycle commands (`RequestAnimDict`, `SnapshotActorAppearance`, `RestoreActorAppearance`, `ReleaseAnimDict`), permanently desynchronizing `AnimStreamLedger` and `SceneRunner` from `GameBridge`.
- **Concrete fix:** Keep lossless `Lifecycle` commands in a dedicated queue and only drain them once `bridge.execute_commands` succeeds (or drain `pending_init_cmds` immediately before `execute_commands`).

### H4. `CastWorker` panic deadlocks `flush_cast_worker`, `save_cast_sidecar`, and `load_cast_sidecar` forever
- **Location:** `crates/backlot-asi/src/lib.rs:278-383`, `:488-499`
- **Why it matters:** `run_cast_worker` has no `catch_unwind` and no `worker_exited` flag. If the worker thread panics, `completed_epoch` never advances and `flush_cast_worker()` blocks forever on `while ctrl.completed_epoch < ctrl.requested_epoch`, freezing the main thread on save/load.
- **Concrete fix:** Wrap worker execution in `catch_unwind` plus a drop guard that sets `ctrl.worker_exited = true` and notifies `shared.done`; exit `flush_cast_worker` immediately if `ctrl.worker_exited` is set.

### H5. `Rage9Bridge` script-fiber guard is fail-open, incomplete, and checks OS `ThreadId` rather than Windows fiber / RAGE `scrThread`
- **Location:** `crates/backlot-native/src/lib.rs:963`, `:1020-1038`, `:1301-1375`
- **Why it matters:**
  - `fiber_thread` defaults to `None` (fail-open if `bind_current_thread_as_script_fiber()` is never called).
  - `capture_snapshot`, `anim_dict_status`, `raycast_surface`, and `check_spatial_clearance` do not check `fiber_thread` at all, even though all four invoke native engine ops.
  - Checking `std::thread::current().id()` does not distinguish a RAGE script fiber from another callback on the same OS thread (e.g., DX12 `Present` or `WndProc` on the main thread).
- **Concrete fix:** Enforce the guard in all `GameBridge` methods touching `self.ops`, default fail-closed for `Win32Rage9Ops`, and check both OS thread ID and `GetCurrentFiber()` / active RAGE `scrThread` TLS on Windows.

### H6. Permanent `OutfitPoolHandle` / appearance-snapshot leak when an actor despawns mid-scene
- **Location:** `crates/backlot-native/src/lib.rs:1070-1078`, `crates/backlot-bridge/src/mock.rs:334-340`
- **Why it matters:** When an actor despawns, `SceneRunner` aborts and emits `RestoreActorAppearance`. `Rage9Bridge` drops the command at `if !self.is_valid_entity(*actor)` **before** removing `(*actor, *scene)` from `self.outfit_pool` and calling `free_outfit_snapshot`. Every mid-scene despawn permanently leaks a pooled native outfit handle (and leaks `active_appearance_snapshots` in `MockBridge`).
- **Concrete fix:** Always remove `(*actor, *scene)` from `self.outfit_pool` and free the `OutfitPoolHandle`; only restore wardrobe components onto the ped if `self.is_valid_entity(*actor)` is true (splitting `restore_outfit_snapshot` from `free_outfit_snapshot` on `Rage9NativeOps`).

### H7. `SceneRunner` pre-stream gate treats empty `loaded_anim_dicts` as ready (causing T-posing) and skips streaming wait for solo scenes
- **Location:** `crates/backlot-stage/src/runner.rs:553-557`, `:566-602`
- **Why it matters:** `world.loaded_anim_dicts.is_empty() || ...` evaluates to `true` on tick 1 when no dicts have finished streaming yet, completely defeating the pre-stream readiness gate. Solo (1-actor) scenes also return `None` from `resolve_approach_pair`, entering `Playing` immediately even when `!dicts_ready`.
- **Concrete fix:** Remove the `world.loaded_anim_dicts.is_empty()` bypass for live ticks (`tick > 0 || !world.actors.is_empty()`); wait for `dicts_ready` before entering `Playing` for 1-actor scenes as well.

### H8. `SceneRunner` leaks layered clips, Euphoria stiffness, and IK pins across node transitions and aborts
- **Location:** `crates/backlot-stage/src/runner.rs:854-874`, `:1013`, `:1180-1183`
- **Why it matters:**
  - `emit_node_start` calls `active_clips.clear()` without emitting `StopLayeredClip` for previous-node `(actor, bone_mask)` layers not overwritten by the next node.
  - `end_scene_internal` only resets `SetEuphoriaStiffness` for roles in `current_node_id`'s `euphoria_stiffness` map, leaking stiffness set by earlier nodes or `KeyframeKind::EuphoriaPulse`.
  - `emit_node_ik_pins` skips emitting when `weight <= 1e-4` instead of sending `weight: 0.0`, and `end_scene_internal` / node transitions never clear active IK pins.
- **Concrete fix:** Diff previous vs. next `active_clips` on node transition and stop unreplaced layers; track all `(EntityHandle, LimbSlot)` IK pins and `EntityHandle`s touched by Euphoria on `ActiveScene` and zero them on node exit and `end_scene_internal`.

### H9. Lua callback UI updates are never drained into `RuntimeHost.ui_registry` after startup
- **Location:** `crates/backlot-sdk/src/plugin_dir.rs:124-146`, `crates/backlot-asi/src/lib.rs:633-639`
- **Why it matters:** `sandbox.drain_ui_into(ui)` runs only once during `load_plugins_from_dir`. Dynamic UI updates from `on_tick_1hz` / `on_scene_start` (as demonstrated in `templates/sample-plugin-lua/plugin.lua:29`) remain stranded in `sandbox.committed_ui` and never reach `RuntimeHost.ui_registry`.
- **Concrete fix:** Retain references to loaded `LuaPluginSandbox` instances in `LoadedPluginSet` / `RuntimeHost` and drain committed UI updates after hook dispatch.

### H10. Unbounded file reads across manifest, Lua plugin, sidecar, and nudge parsers
- **Location:** `crates/backlot-stage/src/pack_loader.rs:294`, `crates/backlot-sdk/src/plugin_dir.rs:119`, `crates/backlot-cast/src/persistence.rs:140`, `crates/backlot-stage/src/nudge.rs:117`, `crates/backlot-cast/src/sim.rs:103`
- **Why it matters:** Every parser reads whole files into memory with `fs::read` / `fs::read_to_string` without checking size, allowing a hostile or corrupt multi-GB file to OOM the host before sandbox/parser limits engage. In addition, `load_from_sidecar` expands `ProfileRegistry` capacity unboundedly to `env.payload.profiles.len()`.
- **Concrete fix:** Enforce explicit byte caps via `File::metadata()?.len()` + `Read::take(MAX_BYTES + 1)` and cap profile counts loaded from sidecars.

### H11. Sidecar checksum omits envelope metadata, lacks `.bak` fallback, and `.tmp` names collide within one process
- **Location:** `crates/backlot-cast/src/persistence.rs:48-56`, `:113-128`, `:139-177`
- **Why it matters:** `compute_payload_checksum` hashes only `payload`, leaving `save_slot_hash`, `schema_version`, and `saved_at_sim_sec` unprotected. `.tmp` filenames use only `std::process::id()` (same in `nudge.rs:102` and `backlot-asi/src/lib.rs:599`), causing collisions on concurrent writes within one process. `.bak` is truncated in-place before the rename, and `load_sidecar` / `recover_after_load` never attempt `.bak` recovery on checksum/parse error.
- **Concrete fix:** Hash envelope metadata alongside `payload`, include an atomic sequence number in `.tmp` names, rotate `.bak` atomically, and add a `load_sidecar_with_backup` path.

---

## 3. Medium Findings

### M1. `discover_manifest_paths` follows symlinks (path traversal out of `/packs`)
- **Location:** `crates/backlot-stage/src/pack_loader.rs:222-246`
- **Why it matters:** Uses `path.is_dir()` and `candidate.is_file()`, which follow symlinks (unlike `plugin_dir.rs`), allowing a symlinked directory or file inside `/packs` to traverse outside the packs folder.
- **Concrete fix:** Use `entry.file_type()` and `fs::symlink_metadata(&candidate)` to reject symlinks.

### M2. Cross-pack shared `bone_masks` fail linting in `load_packs_from_dir`
- **Location:** `crates/backlot-stage/src/pack_loader.rs:326`, `crates/backlot-stage/src/linter.rs:173-181`
- **Why it matters:** `load_packs_from_dir` runs single-pack `lint_manifest` before resolving dependencies, so a pack whose `[[scenes]]` references a `bone_mask` defined in a dependency pack (as illustrated in [`docs/animator-guide.md`](../animator-guide.md)) fails with `E0206`.
- **Concrete fix:** Sort packs in dependency order first, accumulate `bone_masks` across dependencies, and validate scene bone-mask references against the merged mask table.

### M3. Linter lets `NaN` and out-of-range numeric fields pass validation
- **Location:** `crates/backlot-stage/src/linter.rs:224`, `:247`
- **Why it matters:** Comparisons `t < prev_t || t < 0.0 || t > node.duration_sec` and `win.start_sec >= win.end_sec || win.end_sec > node.duration_sec` all evaluate `false` for `NaN`, letting `NaN` timestamps pass linting. `win.start_sec < 0.0`, `clip.rate`, `blend_*_sec`, `approach.*`, `euphoria_stiffness`, `keyframes`, and `conditions` are also unvalidated despite bounds documented in [`docs/animator-guide.md`](../animator-guide.md).
- **Concrete fix:** Check `.is_finite()` explicitly on all float fields and validate documented bounds for `approach`, `clips`, `windows`, `euphoria_stiffness`, `keyframes`, and `conditions`.

### M4. `set_scene_intensity` accepts `NaN` (stalling scenes forever) and ignores active overrides / `ScenePhase`
- **Location:** `crates/backlot-stage/src/runner.rs:323-366`, `:677-678`
- **Why it matters:** `f32::NAN.clamp(0.0, 1.0)` returns `NaN`, turning `scene.node_elapsed_sec` into `NaN` so `node_elapsed_sec >= node.duration_sec` never triggers. It also iterates base `node.clips` instead of `scene.active_clips` and emits commands during `PendingEntry`/`Approaching`.
- **Concrete fix:** Reject non-finite `intensity`; record active clip base rates in `scene.active_clips`; only emit playback/expression commands while in `ScenePhase::Playing`.

### M5. Mid-node override changes split clip/facial state from camera/audio and miskey `fired_override_keyframes`
- **Location:** `crates/backlot-stage/src/runner.rs:685-735`, `:1144-1154`
- **Why it matters:** Re-evaluating `resolve_active_override` each tick changes camera hints and audio cues mid-node while leaving clips and facial expressions on the entry override. Keying `fired_override_keyframes` by bare `usize` suppresses cues at matching indices when switching between two overrides.
- **Concrete fix:** Latch the winning override on node entry for the node's duration (or key `fired_override_keyframes` by `(override_id, usize)` and reconcile clips/facial expressions on switch).

### M6. `SceneRunner::start_scene` permits missing required roles and overlapping actors across concurrent scenes
- **Location:** `crates/backlot-stage/src/runner.rs:373-468`
- **Why it matters:** Two concurrent scenes sharing an actor clobber each other's outfits, AI locks, and collision suppressions when the first scene ends; missing `required` roles silently break clips/approach.
- **Concrete fix:** Validate all `role.required` slots are present and reject actors already bound in another active scene.

### M7. 3D IK math & numerical edge cases (unrotated poles/offsets, unchecked `u16` additions, `ground_z != 0`)
- **Location:** `crates/backlot-stage/src/runner.rs:548`, `:1159-1161`, `:1208-1287`, `crates/backlot-stage/src/ik.rs:81-87`, `:166-220`
- **Why it matters:**
  - `emit_node_ik_pins` adds `pole_world` and `offset_local` in world space without rotating by `actor.root.rotation_quat()`, flipping joints whenever an actor doesn't face `+Y`. `IkTargetKind::WorldGround` uses `pin.offset_local[2]` directly as world Z, ignoring terrain elevation.
  - `runner.rs:548` takes `ground_normal[2].acos()` without normalizing `ground_normal`.
  - Unchecked `u16` additions (`pelvis_height_mm + heel_offset_mm`, `shoulder_height_mm + 260`, `+ 240`) panic in debug / wrap in release on crafted `SkeletonMetrics`.
  - `ik.rs:200` computes `knee_pole` Z as `adjusted_pelvis_z * 0.5` instead of `ground_z + (adjusted_pelvis_z - ground_z) * 0.5` (breaks when `ground_z != 0`), and line 195 omits `(a_pelvis_z - standing_pelvis_z)` from `adjusted_shoulder_z`.
  - `solve_pair_alignment_probe` does not guard `NaN`/`Inf` inputs; `solve_two_bone_ik` can overflow `target - root` to `Inf`/`NaN` for huge finite coords and violates triangle inequality when `|upper_len - lower_len| > max_reach`.
- **Concrete fix:** Rotate local offsets and pole vectors by `root.rotation_quat()`; widen `u16` sums to `u32`/`f32`; anchor `knee_pole` to `ground_z`; validate finiteness in `solve_pair_alignment_probe` and `to_target.is_finite()` in `solve_two_bone_ik`.

### M8. Witness filtering bugs: cross-scene tag bleed, ignored `wanted_escalation`, and nonexistent witness acceptance
- **Location:** `crates/backlot-cast/src/sim.rs:250-271`, `crates/backlot-stage/src/runner.rs:302-311`
- **Why it matters:** `active_flag_tag()` broadcasts one scene's visibility tag onto all concurrent scenes' actors, ignores `SceneSpec.wanted_escalation` (`None`/`Silent`), and `sim.rs:261` uses `is_some_and` instead of `is_none_or` (treating missing/despawned witness handles as valid).
- **Concrete fix:** Pass `(EntityHandle, Option<InternedId>)` per active scene actor gated on `WantedEscalation::NativeWitness`, and change `is_some_and` to `is_none_or`.

### M9. Save/load recovery leaves stale `handle_to_seed`, queued `cast_cmd_consumer` commands, and `proposals`
- **Location:** `crates/backlot-cast/src/sim.rs:98-114`, `crates/backlot-asi/src/lib.rs:662-708`
- **Why it matters:** `load_from_sidecar` does not clear `handle_to_seed` (stale pre-load entity mappings remain in `CastReadView` until the next 1Hz tick), and `recover_after_load` does not drain `cast_cmd_consumer` or `worker_shared.proposals` from the previous save.
- **Concrete fix:** Clear `self.handle_to_seed` in `load_from_sidecar`, and drain/discard `cast_cmd_consumer` and `worker_shared.proposals` in `prepare_for_save_or_load` / `recover_after_load`.

### M10. Unbounded retired `ManifestSnapshot` generations (violates locked invariant 7.5)
- **Location:** `crates/backlot-stage/src/snapshot.rs:142`, `:181-192`
- **Why it matters:** [`docs/internal/ARCHITECTURE_HANDOFF.md`](ARCHITECTURE_HANDOFF.md) Section 7.5 locks a bounded retired-generation list with a max-drain grace timeout for looping scenes; currently `retired` grows without bound and looping scenes on old generations never drain.
- **Concrete fix:** Enforce a maximum retired-generation count and retirement grace window so `SceneRunner` gracefully ends looping scenes pinned to expired generations.

### M11. Lua sandbox CPU amplification via `host.intern`, opt-in `verify_view_epoch`, and memory-cap mismatch
- **Location:** `crates/backlot-sdk/src/lua_sandbox.rs:145-179`, `:392-398`, `crates/backlot-sdk/src/plugin_dir.rs:15`, `crates/backlot-cli/src/conformance.rs:88`
- **Why it matters:** `host.intern` copies and hashes up to 2–4 MiB per 1 Lua VM instruction (enabling multi-second freezes within the 50k budget); `ev_tbl` is a plain Lua table so `verify_view_epoch` is purely voluntary (diverging from locked invariant 7.4's epoch-stamped userdata); `plugin_dir.rs` uses 2 MiB while `conformance.rs` uses 4 MiB.
- **Concrete fix:** Cap `host.intern` and UI key lengths (e.g. `<= 1024` bytes); pass event views as `mlua::UserData` whose field getters enforce `active_tick == self.tick`; unify `DEFAULT_LUA_MEMORY_BYTES`.

### M12. `CommandQueue` channel ordering hazard for `ClearCinematicCamera` vs. `SetCinematicCamera`
- **Location:** `crates/backlot-bridge/src/command_queue.rs:159-172`, `:298-303`
- **Why it matters:** `ClearCinematicCamera` routes to `Lifecycle` while `SetCinematicCamera` routes to `PerFrame`. Because `drain_into` executes all `Lifecycle` commands strictly before `PerFrame`, if both pass through a `CommandQueue` in one cycle, `ClearCinematicCamera` runs before an older `SetCinematicCamera`, leaving the camera stuck active. (Benign today only because `SceneRunner` bypasses `CommandQueue`.)
- **Concrete fix:** Filter `PerFrame` commands against active scene IDs or discard `SetCinematicCamera` commands with `issued_tick <= clear_tick` for the same scene.

---

## 4. Low Findings

### L1. Forward-compatibility trap in `validate_plugin_abi` for `PluginInfo::struct_size`
- **Location:** `crates/backlot-sdk/src/abi.rs:156-167`
- **Why it matters:** Checking `(info.struct_size as usize) < size_of::<PluginInfo>()` works only while `PluginInfo` stays at its v0.1 size; appending fields in a future v0.3 will reject v0.1/v0.2 plugins despite matching `abi_major`.
- **Concrete fix:** Compare against `MIN_PLUGIN_INFO_SIZE_V0_1` and gate reads of newly appended fields on `info.struct_size` / `info.abi_minor`.

### L2. Maintainability, dead code, duplicated logic, and documentation drift
- **Locations & details:**
  - **Docs vs. code:** [`README.md`](../../README.md) and [`docs/plugin-sdk-guide.md`](../plugin-sdk-guide.md) imply native DLL plugin panics are caught by a circuit breaker; only Rust closures on `HookDispatcher` and Lua callbacks are caught, and `templates/sample-plugin-rust/src/lib.rs` / `templates/sample-plugin-cpp/plugin.cpp` do not trap panics/exceptions before crossing `extern "C"`.
  - **Dead/unwired code:** `ProportionCache` (`ik.rs:9-38`), `ActorSim::classify_lod` / `LodRing` (`sim.rs:14-18, 159-168`), `find_posture_transition_path` (`runner.rs:76`), `KeyframeKind::PropAttach` (`runner.rs:1124`), `SceneCommand::SetPelvisOffset` & `SetGazeTarget` (never emitted by `SceneRunner`), `ApproachSpec.clearance_radius_m`, `EdgeSpec.crossfade_sec`, `PackMeta.min_framework_version`, `IkPinSpec.pole_hint_bone`, `BoneMaskSpec.include_children` / `preserve_cloth_hair`, `WorldSnapshot.bones` (never read by `SceneRunner`).
  - **Duplicated logic:** Atomic `.tmp` write logic duplicated in 3 places (`nudge.rs`, `persistence.rs`, `backlot-asi/src/lib.rs`); pack dependency/conflict checking duplicated between `linter.rs::lint_pack_set` (missing cycle & dup-ID checks) and `pack_loader.rs::resolve_pack_load_order`; `sim` loop duplicated between `backlot-cli/src/main.rs` and `studio.rs` (neither exercises `RuntimeHost`).
  - **Minor edge cases:** `studio.rs:764-784` has no per-line byte cap on HTTP headers; `runner.rs:522` treats empty `world.actors` as healthy; `runner.rs:1313` `EdgeTrigger::OnInput` ignores role/action; `profile.rs:193-206` LRU eviction is O(N) and `key_intern_table` is never pruned; `hash_canonical_str` uses FNV-1a rather than the xxHash3-64 + `lasso::ThreadedRodeo` noted in [`docs/internal/ARCHITECTURE_HANDOFF.md`](ARCHITECTURE_HANDOFF.md).
- **Concrete fix:** Sync docs with actual native-plugin behavior, remove or wire dead fields/types, extract shared atomic-write and pack-validation helpers, and add regression tests for the gaps above.

---

## 5. Priority 5: Backlot vs. RAGE 9 Engine ("Extend, Don't Replace")

> [!NOTE]
> Comparisons below are based on publicly documented RAGE 7 (GTA V) and RAGE 8 (RDR2) engine/native behavior. All GTA VI / RAGE 9 internal structures, exact native signatures, and hook points are marked **unknown until launch**.

| Subsystem | Engine already has it? | Our implementation | Recommendation (delegate / extend / keep) | Confidence |
| :--- | :--- | :--- | :--- | :--- |
| **Two-Bone IK & pelvis/height compensation** | **Partially** — RAGE 7/8 has internal `CIkManager` leg/arm/look IK, automatic terrain leg IK, and coarse `SET_IK_TARGET` / `TASK_LOOK_AT_*`, but no multi-actor height-delta retargeting or nudge cache. RAGE 9 IK internals: **unknown until launch**. | Analytic solver in `ik.rs` (CLI/Studio only); `SceneRunner` emits approximate `SetTwoBoneIkPin` (never emits `SetPelvisOffset` or `SetGazeTarget`). | **Extend** — delegate ground foot IK and gaze (`set_gaze_target`) to RAGE; keep proportion-pair retargeting, pelvis-drop computation, and `AlignmentNudgeStore` in Backlot via `set_two_bone_ik_pin` and `set_pelvis_offset` (suppressing conflicting native leg IK during Stage 2). | Medium-High (RAGE 7/8); **unknown until launch** (RAGE 9) |
| **Euphoria stiffness & ragdoll handling** | **Yes** — RAGE 7/8 integrates NaturalMotion Euphoria (`nm` behaviors & ragdoll physics). Continuous active-ragdoll stiffness API during layered clips in RAGE 9: **unknown until launch**. | Emits `SetEuphoriaStiffness(body_part_mask, stiffness, damping)` per node/keyframe; aborts scenes on `ActorStateFlags::RAGDOLL`. | **Delegate** physics/ragdoll to RAGE; **extend** thinly via `set_euphoria_stiffness` (guarding against intentional active-ragdoll blends flipping `RAGDOLL` and self-aborting). | Medium (RAGE 7/8); **unknown until launch** (RAGE 9) |
| **Animation streaming & dict refcounting (`AnimStreamLedger`)** | **Partially** — `CStreaming` / `REQUEST_ANIM_DICT` / `REMOVE_ANIM_DICT` handles loading, but single-script-thread callers lack multi-scene / hot-reload refcounting. RAGE 9 native signature (string vs. hash): **unknown until launch**. | `AnimStreamLedger` tracks `(manifest_refs, active_scene_refs)` and emits `RequestAnimDict` / `ReleaseAnimDict` on `0↔1` transitions. | **Extend** — keep host-side `AnimStreamLedger`; delegate actual streaming I/O to `request_anim_dict` / `anim_dict_status` / `release_anim_dict` (store string names alongside JOAAT hashes in case RAGE 9 requires strings). | High (RAGE 7/8); **unknown until launch** (RAGE 9) |
| **Locomotion & navigation (Stage 1 approach)** | **Yes** — RAGE 7/8 has full navmesh pathfinding, crowd steering, and `TASK_FOLLOW_NAV_MESH_TO_COORD` / `TASK_GO_TO_ENTITY` / `TASK_ACHIEVE_HEADING`. RAGE 9 task natives: **unknown until launch**. | `SceneRunner` computes dynamic capture radius + static target coord, delegates walking to `NavigateToAnchor` / `CancelNavigation`, polls arrival/timeout. | **Delegate** pathfinding, steering, and moving-target tracking to RAGE via `navigate_to_anchor` / `cancel_navigation`; keep only capture-radius & Stage 1→2 handoff gate. | High (RAGE 7/8); **unknown until launch** (RAGE 9) |
| **Camera control (spring-arm)** | **Partially** — RAGE 7/8 `camManager` handles scripted cameras & blending; gameplay follow cams have spring-arm collision, while custom scripted cams required manual shapetests. RAGE 9 camera director: **unknown until launch**. | `SceneRunner` maps presets to offset/FOV/blend and emits `SetCinematicCamera(..., spring_arm_collision: true)` each tick + `ClearCinematicCamera` on exit. | **Delegate** rendering, easing, and spring-arm collision to RAGE via `set_cinematic_camera` / `clear_cinematic_camera` (plus `raycast_surface` if needed); keep declarative preset/override hints (rotate offsets by actor heading). | High (RAGE 7/8); **unknown until launch** (RAGE 9) |
| **Witness, wanted & law-enforcement reactions** | **Yes** — GTA V shocking events + dispatch/wanted; RDR2 full eyewitness/reporting/lawmen pipeline. RAGE 9 witness natives: **unknown until launch**. | `ActorSim` filters `WorldSnapshot.witnesses` (LOS, ≤30 m, 10 s cooldown) and emits `TriggerNativeWitnessAlert` without spawning police or managing wanted stars. | **Delegate** perception, witness behavior, and law-enforcement escalation to RAGE via `trigger_witness_alert` (prefer native shocking/crime events over per-frame manual LOS scans); keep only scene-level `wanted_escalation` / `visibility_tags` policy gating. | High (RAGE 7/8); **unknown until launch** (RAGE 9) |
| **NPC memory & needs (`backlot-cast`)** | **Partially / No** — GTA V had minimal per-ped memory; RDR2 had transient reactions/grudges and player cores, but no mod-extensible custom meter/tag/relationship API. RAGE 9 NPC memory & persistent ped IDs: **unknown until launch**. | `ProfileRegistry` (LRU), SplitMix64 traits, core & `CustomMeterState`, timed `status_tags`, pairwise `RelationshipMemory`, `evaluate_willingness`. | **Keep** custom for mod-extensible meters/tags/relationships; **delegate** native vitals/flags via `capture_snapshot` (verify at launch whether RAGE 9 provides a stable cross-save `actor_seed` for ambient peds). | High (RAGE 7/8); **unknown until launch** (RAGE 9) |
| **Outfit & variation snapshot/restore** | **Partially** — RAGE 7/8 provides component/prop getters & setters, but no transactional pre-scene snapshot/restore on abort. RAGE 9 wardrobe model (GTA V integer slots vs. RDR2 hashes): **unknown until launch**. | Emits `SnapshotActorAppearance`, `SwapVariation(slot, drawable, texture)`, `RestoreActorAppearance`; `Rage9Bridge` pools `OutfitPoolHandle`. | **Extend** — keep transactional snapshot/restore lifecycle in Backlot; delegate wardrobe I/O to `alloc_outfit_snapshot` / new `restore_outfit_snapshot` / `free_outfit_snapshot` / `swap_variation` (consider supporting hash-based wearable IDs alongside integer slots). | High (RAGE 7 vs. 8); **unknown until launch** (RAGE 9) |
| **Collision suppression & AI locks** | **Yes** — `SET_ENTITY_NO_COLLISION_ENTITY`, `SET_BLOCKING_OF_NON_TEMPORARY_EVENTS`, ragdoll/flee flags in RAGE 7/8. RAGE 9 multi-pair persistence: **unknown until launch**. | Emits one-shot `SetPairwiseNoCollision(a, b, bool)` and `SetAmbientAiLock(actor, bool)` on scene start/end. | **Delegate** via `set_pairwise_no_collision` and `set_ambient_ai_lock` (track active pairs in `Rage9Bridge` in case RAGE 9 requires per-frame `thisFrameOnly` refresh for `N > 2` actors, as GTA V did). | High (RAGE 7/8); **unknown until launch** (RAGE 9) |
| **Save handling** | **Yes for world state; No for mod state** — RAGE owns native save files and provides no third-party mod section. RAGE 9 save/load hook signatures: **unknown until launch**. | Isolated JSON sidecars (`persistence.rs`), nudge store (`nudge.rs`), `prepare_for_save_or_load` & `recover_after_load`. | **Keep** custom sidecar persistence and pre/post-load scene teardown; **delegate** all native game state to RAGE; add save-slot query / save-load event hooks to `Rage9NativeOps`. | High (principle); **unknown until launch** (RAGE 9 hooks) |

### Key Engine-Assumption Risks to Track Before Launch
1. **Wardrobe model:** `SwapVariation(slot: u16, drawable: i32, texture: i32)` assumes GTA V (RAGE 7) integer slots, whereas RDR2 (RAGE 8) moved to hash-based shop items / wearable tags.
2. **IK pole/pelvis injection:** `set_two_bone_ik_pin(..., pole_world, ...)` and `set_pelvis_offset(...)` assume script-fiber hooks can inject arbitrary pole vectors and pelvis deltas without fighting native leg IK (`CIkManager`).
3. **Euphoria vs. `RAGDOLL` flag:** `set_euphoria_stiffness` assumes continuous muscle stiffness works over layered clips without setting `ActorStateFlags::RAGDOLL` (which currently aborts scenes).
4. **Anim dict hash vs. string:** `request_anim_dict(AnimDictHash)` assumes RAGE 9 accepts raw JOAAT hashes; GTA V's `REQUEST_ANIM_DICT` took `const char*`.
5. **Persistent ambient `actor_seed`:** `backlot-cast` assumes RAGE 9 provides a stable `actor_seed: u64` across ped stream-out and save/load; generic ambient peds in GTA V / RDR2 did not have persistent cross-save IDs.
6. **Missing `Rage9NativeOps` hooks:** No save/load lifecycle hooks and no separate `restore_outfit_snapshot` vs. `free_outfit_snapshot`.

---

## 6. Checked and Found Sound

- **Workspace safety & panic config:** `unsafe_code = "deny"` at the workspace root (only `crates/backlot-sdk/src/loader.rs` and `crates/backlot-asi/src/win32_entry.rs` opt in); `panic = "unwind"` in both `[profile.dev]` and `[profile.release]`.
- **C-ABI struct layouts & padding:** `PluginInfo` (32 B), `HookEvent` (40 B), `PromptDesc` (56 B), `RadialEntryDesc` (48 B), `HudMeterDesc` (40 B), and `HostApiVTable` (72 B) match byte-for-byte across `crates/backlot-sdk/src/abi.rs`, `include/plugin_sdk.h`, and `templates/sample-plugin-csharp/SamplePlugin.cs` on 64-bit targets (aside from `HookEvent.kind` enum discriminant soundness in H1).
- **Triple-buffered `WorldSnapshot`:** `crates/backlot-bridge/src/snapshot_buffer.rs` disjoint `{0, 1, 2}` slot permutation with `Acquire`/`AcqRel` atomic swaps and `!Sync` markers is race-free and zero-allocation after init.
- **Dual-channel SPSC `CommandQueue`:** `crates/backlot-bridge/src/command_queue.rs` cleanly isolates lossless `Lifecycle` commands from droppable `PerFrame` commands with atomic telemetry.
- **PE parser & AoB scanner:** `crates/backlot-scan/src/lib.rs` uses checked arithmetic throughout `parse_pe_identity` and `resolve_rel32`, rejects ambiguous matches (`scan_unique`), and uses zero `unsafe`.
- **Topological pack dependency resolution:** `crates/backlot-stage/src/pack_loader.rs` Kahn's sort with `BTreeMap`/`BTreeSet` produces deterministic ordering and reports duplicate IDs (`E0223`), missing deps (`E0220`), SemVer mismatches (`E0221`), conflicts (`E0222`), and cycles including self-dependencies (`E0224`).
- **`HookDispatcher`:** `crates/backlot-sdk/src/hooks.rs` enforces deterministic priority + `plugin_id_hash` tie-breaking, `in_dispatch` re-entrancy guard, per-callback `catch_unwind`, and consecutive-error circuit breaking.
- **`discover_plugin_paths`:** `crates/backlot-sdk/src/plugin_dir.rs` uses `entry.file_type()` (does not follow symlinks), deterministic sorting, and fault-isolated error collection.
- **Fail-closed Windows single-player gate:** `is_online_or_anticheat_active()` defaults to `true` on Windows (`crates/backlot-asi/src/lib.rs:107-117`), keeping hooks dormant until official detection is wired.
- **Acyclic crate DAG:** Workspace dependencies form a strict DAG, and `MockBridge` is excluded from non-test builds of `backlot-asi`.

---

## 7. Could Not Verify

- **Windows-only compilation and runtime behavior:** Reviewed on macOS (`arm64`), so `#[cfg(target_os = "windows")]` code (`crates/backlot-asi/src/win32_entry.rs`, `Win32Rage9Ops` in `crates/backlot-native/src/lib.rs`, and the Windows branch of `is_online_or_anticheat_active`) was inspected statically only and not compiled or executed (`dumpbin /exports` not run).
- **Compiled native plugin templates (C++, Rust, C# NativeAOT):** Not built or executed under `backlot-cli conformance` during this read-only review to avoid mutating the workspace; C# NativeAOT also requires the .NET 8 SDK.
- **Miri / sanitizer execution:** `cargo miri` was not executed on `loader.rs` (`libloading` FFI is unsupported by Miri; the `Box` provenance UB in C1 was verified by inspection).
- **GTA VI / RAGE 9 internals:** Engine signatures, memory layouts, `scrThread` fiber TLS, IK/Euphoria/wardrobe/witness/save hooks, and `rage9_biped_v1` skeleton dumps are not public and remain **unknown until launch**.

---

## 8. Suggested Remediation Order

1. **Phase 1 — FFI Soundness & Sandbox Hardening (Critical):** Fix C1 (`Box::into_raw` provenance), C2 (retain `LoadedNativePlugin` / clarify vtable lifetime), C3 (`DllMain` module pinning / detach safety), C4 (strip `coroutine`), C5 (block `__gc`/`__close` + persistent hook), and H1 (`unsafe extern "C" fn`, alignment checks, `HookEvent.kind: u32`).
2. **Phase 2 — Core Runtime & Resource Leak Fixes (High):** Fix H2 (`apply_deferred_actions` command loss), H3 (`guarded_tick` panic command loss), H4 (`CastWorker` panic deadlock), H5 (complete script-fiber guard), H6 (despawned-actor `OutfitPoolHandle` leak), H7 (`dicts_ready` empty bypass & solo streaming), H8 (`SceneRunner` clip/Euphoria/IK cleanup), and H9 (drain dynamic Lua UI updates).
3. **Phase 3 — Parsers, Persistence & Edge Cases (High/Medium):** Fix H10 (file size caps), H11 (envelope checksum, `.tmp` uniqueness, `.bak` fallback), M1–M12 (symlink guard, cross-pack bone masks, linter `NaN`/range checks, 3D IK rotation & `u16` widening, witness tag scoping, save/load stale state, retired generation cap).
4. **Phase 4 — Pre-Launch RAGE 9 Interface Prep (Low / Priority 5):** Split `restore_outfit_snapshot` / `free_outfit_snapshot`, add save-slot hooks to `Rage9NativeOps`, preserve anim-dict strings alongside JOAAT hashes, and clean up dead code and doc drift.
