---
title: "Native RAGE G-Buffer Deformation & Debug-Only Post-Present Rendering (VS2)"
description: "Native RAGE G-buffer GPU soft-tissue deformation pipeline (VS2) and debug-only post-Present cutaway boundaries."
---

> **Status:** Core shaders, temporal velocity buffers, native `CPed*` entity-pointer resolution, shadow-to-G-buffer transient VB caching, and debug-only post-`Present` cutaway demotion are implemented in the Rust/C++/HLSL workspace (`VS2 #20`, `[-]`). Live retail `RDR2.exe` G-buffer command-list hook QA remains tracked on [Issue #20](https://github.com/fallenclocks/backlot/issues/20).

---

## 1. Architecture Overview: Inside RAGE vs. Post-Present Overlay

Previously, `crates/backlot-native/c_src/dx12_overlay_renderer.cpp` rendered custom body meshes **after `IDXGISwapChain::Present`** against a cleared `D32_FLOAT` depth buffer using flat Blinn-Phong lighting. That caused post-Present clay overlays to draw through walls, foliage, and clothing without native shadow casting or deferred PBR shading.

VS2 splits the rendering architecture cleanly into two paths:

1. **Shipping Character Path (Inline RAGE Command-List Hook):**
   - `RuntimeHost` publishes a lock-free, double-buffered `Tier2DeformSnapshot` carrying both the current tick (`actors`, `primitives`) and previous tick (`prev_actors`, `prev_primitives`), with real native `(actor_entity_ptr, vertex_buffer_hash)` resolved via `GameBridge::resolve_actor_native_binding`.
   - When RAGE records ped draws on its graphics command list (across `RageRenderPassKind::ShadowCascade`, `GBufferOpaque`, and `GBufferAlpha`), `NativeGBufferDeformCache::evaluate_draw` matches the `CPed*` entity pointer (`actor_entity_ptr`) in $O(1)$, skips non-scene background pedestrians (`SkipBackgroundPed`), and dispatches `CSMainVelocity` (`crates/backlot-native/shaders/backlot_tier2_deform.hlsl`) into a per-actor-slot ring-buffered transient `ALLOW_UNORDERED_ACCESS` vertex buffer + `NativeDeformVelocityPod` velocity buffer.
   - Subsequent passes in the same tick (`GBufferOpaque` after `ShadowCascade`) hit `GBufferDeformDecision::ReuseTransientVb`, reusing the already-deformed transient VB without re-running compute and guaranteeing identical shadow silhouette and G-buffer geometry.
   - Shared quantized archetype `grmGeometry` vertex buffers are **never** mutated in place, so background NPC clones sharing the same `.ydd` never inherit deformation from an active scene actor.
2. **Debug Cutaway Path (Demoted Post-Present Pass):**
   - `CustomMeshQueue` defaults to `PostPresentMeshPolicy::DebugCutawayOnly`.
   - Under `DebugCutawayOnly`, `RuntimeHost::publish_custom_meshes` and `dx12_overlay.rs::render_custom_meshes_from_packet` strictly reject any actor without `CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE`.
   - `dx12_overlay.rs` validates direct queues against the swapchain device (`backlot_dx12_queue_matches_swapchain`) via `DIRECT_QUEUE_RING`, and `dx12_overlay_renderer.cpp` uses non-blocking fence checks (`is_fence_slot_ready_locked`) in `Present` so overlay submits never stall the game swapchain on `WaitForSingleObject`.

---

## 2. Continuous $C^2$ Saturation, Rolled-Rim Normals & TAA/DLSS Motion Vectors

### $C^2$ Knee Saturation (`0.75 * max_disp_m` -> `max_disp_m`)
To prevent vertex self-intersection while eliminating $C^0$ tangent crease rings at the clamp boundary, both HLSL (`backlot_tier2_deform.hlsl`, `backlot_tier2_material_feedback.hlsl`) and CPU evaluators (`backlot_stage::deform_field::smooth_saturate_displacement`, `backlot_native::tier2_deform::cpu_evaluate_total_displacement`) apply:

```text
knee     = 0.75 * max_disp_m   (48.75 mm at default 65 mm cap)
headroom = 0.25 * max_disp_m   (16.25 mm)
if disp_len > knee:
    u       = min((disp_len - knee) / headroom, 10.0)
    sat_len = knee + headroom * tanh(u)
    disp   *= sat_len / disp_len
```

- Exact identity below `48.75 mm`.
- Strictly smooth and monotonic (`sech^2 > 0`) above the knee so finite-difference tangents remain non-zero.

### Rolled Orifice Rim Normals
Both GPU shaders and CPU evaluators remove the legacy `dot(raw_n, unit_n) > 0.0` freeze guard on tangent-frame finite differences (`DEFAULT_NORMAL_EPS_M = 0.002` m), allowing rolled lip/orifice rim normals rotating past `90°` to stay smooth without sudden shading snaps.

### Temporal Velocity Output (`CSMainVelocity`)
Compiled from `crates/backlot-native/shaders/backlot_tier2_deform.hlsl` with `-DBACKLOT_VELOCITY_PASS=1` into both DXIL (`TIER2_DEFORM_VELOCITY_DXIL_BYTES`) and Vulkan 1.3 SPIR-V (`TIER2_DEFORM_VELOCITY_SPIRV_BYTES`):

- Reads current primitives (`t0`) and previous-tick primitives (`t2`, indexed via `prev_primitive_offset` / `prev_primitive_count` in 48-byte `NativeDeformVelocityDispatchParams`).
- Writes deformed `(pos, normal)` to `u0` and 16-byte `float4(d_curr - d_prev, length(d_curr - d_prev))` (`NativeDeformVelocityPod`) to `u1` for G-buffer motion-vector compensation during TAA / DLSS / FSR.
- Even when an actor's current primitive count drops to `0` on release back to rest, `NativeGBufferDeformCache` still runs a release velocity pass whenever `prev_primitive_count > 0` so trailing disocclusion smears vanish cleanly.

---

## 3. Region Masking, Tier 1 Cooperation & Performance Budgets

- **Region Bitmasks (`backlot_stage::deform_field`):**
  - `DEFORM_REGION_HEAD_FACE` (`1 << 0`)
  - `DEFORM_REGION_TORSO_CHEST` (`1 << 1`)
  - `DEFORM_REGION_BELLY` (`1 << 2`)
  - `DEFORM_REGION_PELVIS_LOWER` (`1 << 3`)
  - `DEFORM_REGION_LIMB` (`1 << 4`)
  - `DEFORM_REGION_ALL` (`0xFFFF_FFFF`)
- **Tier 1 + Tier 2 Hybrid Attenuation:** Regions already covered by active Tier 1 helper/physics bones are automatically tagged `DEFORM_FLAG_MICRO_SURFACE_ONLY` and attenuated by `TIER1_COVERED_MICRO_SURFACE_GAIN` (`0.25`) so helper bones and GPU vertex fields never double-stack.
- **Hard Frame Budgets:**
  - `MAX_TIER2_ACTORS = 8` active scene actors
  - `MAX_TIER2_PRIMITIVES_PER_ACTOR = 24` primitives (`MAX_TIER2_TOTAL_PRIMITIVES = 192`)
  - `DEFORM_THREADGROUP_SIZE = 64` threads/group
  - `TARGET_GPU_BUDGET_US = 100` microseconds (`< 0.1 ms`)

---

## 4. Debug Cutaway QA Workflow

During animation or corridor inspection in Live Studio / F9 Creator Overlay:
1. Bind a debug custom body with `cutaway_mode = true` (`CUSTOM_MESH_FLAG_CUTAWAY_ACTIVE`).
2. `RuntimeHost::publish_custom_meshes` and DX12 `Present` permit **only** cutaway-flagged slices under `PostPresentMeshPolicy::DebugCutawayOnly`.
3. Disabling cutaway (or clearing custom body) immediately clears the post-Present queue while native RAGE G-buffer rendering continues uninterrupted.