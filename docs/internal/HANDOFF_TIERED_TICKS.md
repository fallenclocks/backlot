# Session Handoff: Tiered Plugin Tick Rates (`OnTick1Hz` + `OnTickSim` + `OnFrame`)

**Goal:** Eliminate the 1 Hz responsiveness ceiling for gameplay plugins (combat parries, magic aiming/charging, dodge rolls, smooth photo-mode/camera updates) **without** hurting baseline FPS or changing the off-thread 1 Hz ambient NPC simulation (`backlot-cast`).

---

## 1. Current Architecture (Baseline Audit)

* **Engine core already runs at full frame rate (60+ Hz):**
  * `SceneRunner::tick_with_clips` and `AnimLayerRunner::tick` execute synchronously every main tick in [`crates/backlot-asi/src/lib.rs`](../../crates/backlot-asi/src/lib.rs#L2020-L2040).
* **What currently runs at 1 Hz:**
  1. **Off-thread ambient NPC sim (`ActorSim::tick_1hz_with_actor_tags`):** Triggered via `due_1hz` (`sim_time_sec - prev >= 1.0`, or every 60 ticks when `sim_time_sec` is stationary) in [`crates/backlot-asi/src/lib.rs`](../../crates/backlot-asi/src/lib.rs#L1990-L2013). **Keep this at 1 Hz**—it is intentionally low-cost for crowd meters, witness cooldowns, and game timers.
  2. **Plugin periodic hook (`HookKind::OnTick1Hz = 3`):** Dispatched immediately after `due_1hz` at [`crates/backlot-asi/src/lib.rs`](../../crates/backlot-asi/src/lib.rs#L2015-L2016). Currently this is the *only* periodic hook available to Lua and native plugins.

### Key Files Involved
* `crates/backlot-plugin-abi/src/lib.rs` — `HookKind` (`#[repr(u32)]`) & C-ABI constants (`ABI_MINOR` bump `6 -> 7`, or trailing enum values).
* `include/plugin_sdk.h`, `include/backlot_sdk.hpp`, `include/BacklotSdk.cs`, `templates/sample-plugin-rust/src/backlot_wrapper.rs` — C/C++/C#/Rust hook kind constants.
* `crates/backlot-sdk/src/hooks.rs` — `HookDispatcher`, `HookKind`, per-hook registration checks (`has_listeners(kind)`), and `PluginProfileStats`.
* `crates/backlot-sdk/src/lua_sandbox.rs` — Lua callback name mapping (`on_tick_sim`, optional `on_frame`) and per-hook instruction budget override.
* `crates/backlot-sdk/src/plugin_dir.rs` — auto-binding Lua global functions on load.
* `crates/backlot-asi/src/lib.rs` — `RuntimeHost` tick loop, fixed-timestep accumulator, zero-cost idle skipping, and lightweight `HookQueryState` refresh.
* `crates/backlot-cli/src/conformance.rs` — conformance checks for new hook budgets & circuit breakers.

---

## 2. Proposed Design: 3-Tier Tick Model

| Tier | HookKind | Lua Callback | Frequency | Intended Use Cases | Lua Instruction Budget |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Tier 1 (Existing)** | `OnTick1Hz = 3` | `on_tick_1hz(ev)` | `1 Hz` (`1.0s`) | Survival/needs decay, rumor checks, economy, slow ambient AI, UI polling | `50,000` (existing default) |
| **Tier 2 (New)** | `OnTickSim = 15` | `on_tick_sim(ev)` | Fixed `20 Hz` (`50ms`, configurable `10–30 Hz` in `RuntimeHost`) | Combat parries, spell charging, telekinesis, dodge windows, active companion micro-AI | `10,000` (tighter cap to protect 16.6ms frame budget) |
| **Tier 3 (New, Opt-In)** | `OnFrame = 16` | `on_frame(ev)` *(opt-in / capability-gated for Lua; native always allowed)* | Every main tick (`60+ Hz`, passes `delta_ms` in `param_hash` or view) | Native C++/Rust/C# physics/render helpers, smooth camera/bone tracking, aim-ray reticles | `3,000` (Lua, if enabled; native profiled via `HookDispatcher`) |

---

## 3. Performance Guardrails (Non-Negotiable)

1. **Zero-Cost Idle Skipping:**
   * Add `HookDispatcher::has_active_listeners(kind: HookKind) -> bool` (ignoring auto-disabled/circuit-broken plugins).
   * If zero plugins register `OnTickSim` or `OnFrame`, skip `HookQueryState` construction and dispatch completely—0 ns overhead when unused.
2. **Avoid Full World Cloning at 20–60 Hz:**
   * Audit `refresh_hook_query_state()` in `crates/backlot-asi/src/lib.rs`. On `OnTick1Hz` a full snapshot copy is fine; on `OnTickSim` / `OnFrame`, only refresh hot fields (player handle, lock-on target, active scenes, nearby actors, tick/sim_time/delta) or share an `Arc`/borrowed read-only view so 20–60 Hz dispatch does zero heap allocations per frame.
3. **Accumulator Catch-Up Cap (No Spiral of Death):**
   * Use a fixed-timestep accumulator for `OnTickSim` (`dt_accum += delta_sec.min(0.1)`), firing **at most 1 `OnTickSim` dispatch per frame** (never loops 10 times after a loading-screen hitch).
4. **Per-Hook Instruction Budgets & Circuit Breaker:**
   * `LuaPluginSandbox::invoke_hook_event` selects instruction budget by `HookKind` (`50_000` for `OnTick1Hz`, `10_000` for `OnTickSim`, `3_000` for `OnFrame`).
   * Existing `HookDispatcher` circuit breaker + `PluginProfileStats` tracks per-plugin `OnTickSim` and `OnFrame` latency separately so `backlot-cli profile` immediately highlights any plugin burning frame time.
5. **Pass `delta_sec` Cleanly to Callbacks:**
   * Either pack quantized `delta_ms` (`u32`) into `ev.param_hash` or expose `ev.delta_sec` on `HookEventView` / `HookQueryState` so plugins can do framerate-independent interpolation cleanly.

---

## 4. Implementation Checklist (Completed)

- [x] Add `HookKind::OnTickSim = 15` and `HookKind::OnFrame = 16` to `backlot-plugin-abi` (bumped `ABI_MINOR` `6 -> 7`, keeping full backward compatibility with v0.1–v0.6 plugins) and mirror in `include/plugin_sdk.h`, `backlot_sdk.hpp`, `BacklotSdk.cs`, and `backlot_wrapper.rs`.
- [x] Add `HookDispatcher::has_active_listeners(HookKind)` and per-hook-tier profiling (`HookProfileStats`) in `crates/backlot-sdk/src/hooks.rs`.
- [x] Add `on_tick_sim` (10k budget) and capability-gated `on_frame` (3k budget, `capabilities = ["on_frame"]` in `plugin.toml`) with per-hook instruction budgets in `crates/backlot-sdk/src/lua_sandbox.rs`, `plugin_manifest.rs`, and `plugin_dir.rs`.
- [x] Wire fixed-timestep `OnTickSim` (20 Hz default, configurable 10–30 Hz, max 1 fire/frame) and zero-cost-skipped `OnFrame` into `RuntimeHost::guarded_tick` in `crates/backlot-asi/src/lib.rs`, sharing `Arc<HookQueryState>` and refreshing hot fields in place without per-frame cold allocations.
- [x] Add unit & integration tests:
  - 20 Hz accumulator cadence test (including lag-spike clamping to max 1 fire/frame).
  - Zero-listener fast path test (`hook_query_counters() == (0, 0)`).
  - Tight instruction-budget trip + circuit breaker isolation for runaway `on_tick_sim` / `on_frame` Lua callbacks.
  - Conformance test update (`I0615`/`E0615`) in `crates/backlot-cli/src/conformance.rs`.
- [x] Update `docs/plugin-sdk-guide.md`, `docs/llms.txt`, `docs/sdk-primitives-roadmap.md`, `include/README.md`, and `schemas/plugin.schema.json`.
- [x] Verify unit, integration, conformance, C++17 header syntax, Rust template build, and `clippy --no-deps --all-targets -- -D warnings`.
