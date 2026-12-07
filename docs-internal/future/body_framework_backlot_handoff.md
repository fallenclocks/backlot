# Backlot & Companion Body/Anatomy Framework — Architecture & Implementation Handoff

**Document Purpose:** Engineering handoff guide enabling another model or developer to implement (1) the minimal appearance, surface-offset, and two-phase micro-solver extension hooks inside **Backlot** (`C:\dev\backlot`, reconciled against `main` at `e806a06`), and (2) the standalone **Body & Anatomy Companion Framework** (OBody-style appearance distribution, adult aging, orthogonal regional proportions, enhanced clothed-to-nude switching, and extended procedural soft-tissue/contact physics) targeting **GTA VI (RAGE 9)** with **Red Dead Redemption 2 (RAGE 8)** as a thin validation harness.

> **Reconciliation Note (vs. `main`):** Backlot's current `main` branch already implements core 4-tier body profiles (`BodyProfileRegistry` / `SkeletonMetrics` / `DirectionalBodyMetricsMm`), multi-chain 6-DoF & whole-body IK, `.bsdf` / `DepthWaypoint` corridors, `.bmesh` v1 with 15 `MORPH_CHANNELS`, generalized `AnatomicalSoftTissueSolver`, `ActorSpringBoneRuntime` + XPBD chains, `GarmentRegistry` / `BodySwapPlanner` / `npc_graft`, and `Tier2DeformQueue` (`VS2`) / `BacklotFiDevice` (`VS3`) scaffolding. Per [`docs/ROADMAP.md`](../ROADMAP.md#status-labels), nothing is **live-verified** today (`VS1` pose path and 3 RDR2 garment actions are **wired-but-unverified**; `VS2` G-buffer, `VS3` `fiDevice`/body-swap, `T2A` material feedback, and `.bmesh` custom rendering beyond `DebugCutawayOnly` are **offline-only**). This document aligns the companion-framework boundary and proposed C-ABI extensions (`v0.12`) with the actual crates, types, coordinate frame, and guardrails on `main`.

---

## 1. Architectural Split & Design Principles

Keeping open-world NPC preset distribution, continuous adult aging, user body-customization menus, and optional companion anatomy solvers **outside** Backlot's core keeps both systems composable:

- **Backlot stays general-purpose and declarative by default:** Users running Backlot without a companion body plugin get full scene orchestration, Multi-Chain 6-DoF / Whole-Body IK, declarative `body_profile.toml` / `.bsdf` / `.bmesh` support, and zero OBody distribution or aging overhead.
- **The Body Framework works world-wide:** OBody-style NPC diversity, adult aging (`age_norm`), and open-world clothed/nude appearance management operate across the entire open world—not only inside active Backlot scenes.
- **Zero-allocation C-ABI v0.12 boundary (`backlot-plugin-abi` + `backlot-sdk`):** Both systems communicate strictly through flat, explicitly padded `#[repr(C)]` POD structs appended to Backlot's existing `HostApiVTable` (`ABI_MAJOR = 0`, `ABI_MINOR = 12`), preserving zero-allocation FFI crossings across 1–10 concurrent high-fidelity scenes on the single RAGE script fiber.
- **Adult-only scope (`age_norm: 0.0..=1.0`):** Because GTA VI's native ped roster consists exclusively of adults, the aging curve is normalized across the adult span (~20 to ~95 years old). No youth-rig branching or age-gating logic is required.
- **Canonical Coordinate System (`z_up_rh`, meters):** All Backlot crates and Blender scripts use right-handed Z-up meters: **`+X` = character left**, **`-Y` = character forward / anterior**, **`+Z` = up**, world gravity = `(0, 0, -1)`. For corridors and sockets (`backlot-stage/src/corridor.rs`), **local `+Y` is the inward canal axis** and **local `-Y` is the outward entry surface normal**.

| Subsystem | Owner & Real Crate(s) | Responsibilities |
| :--- | :--- | :--- |
| Scene orchestration & pose/IK | **Backlot (`backlot-stage`, T2; `backlot-runtime`, T4)** | `SceneRunner` stage progression, `intensity` (`0.0..=1.0`), `posture_in`/`posture_out`, moving anchors (`AnchorSnapshot::parent_entity`), `AlignmentNudgeStore`, Two-Bone / Multi-Chain 6-DoF / Whole-Body IK, `InteractionMesh`, `BodyProfileRegistry` (`AnatomyIdentityKey` + `SkeletonMetrics` / `SkeletonHash`), `GarmentRegistry`, built-in `DepthWaypoint` corridors, `.bsdf`, `.bmesh` / `MORPH_CHANNELS`, `AnatomicalSoftTissueSolver`, `ActorSpringBoneRuntime` |
| Living World sim & escalation | **Backlot (`backlot-cast`, T3)** | Off-thread 1 Hz `ActorSim` (`LodRing`, `SimProposal`), `ProfileRegistry`, `WorldChronicle`, `QuestGraphRuntime`, `ScheduleEvaluator`, witness/wanted escalation (`WantedEscalation`), cosave (`SidecarEnvelope`) |
| Bridge & native RAGE hooks | **Backlot (`backlot-bridge`, T0; `backlot-vfs`, T1; `backlot-native`, T2)** | `GameBridge` trait, `MockBridge` (`feature = "mock"`), `WorldSnapshot`, `SceneCommand`, SPSC `CommandQueue` (for 1 Hz `backlot-cast`), `BacklotFiDevice`, `Rage9Bridge`, `CrSkeletonWriteQueue` (`PostAnimPreSkinning` / `PostFacialAndHelper`), `Tier2DeformQueue` |
| Extension bridge | **Backlot (`backlot-plugin-abi`, T0; `backlot-sdk`, T1)** | Versioned C-ABI (`ABI_MAJOR = 0`, `ABI_MINOR = 12` extending `HostApiVTable`), `HookDispatcher`, sandboxed Lua 5.4 `host.*`, companion surface/socket ingestion, scene-intent broadcasts, two-phase `PreIk` / `PostIk` script-fiber callbacks |
| Appearance & distribution | **Body Framework (Companion)** | OBody-style `.toml` preset library, deterministic contextual NPC distributor, orthogonal regional sliders + jitter, adult aging curves (`age_norm`), player/NPC customization menu, Native-Mirror vs. OBody Override crowd modes, clothed-to-nude coordination |
| Skin & aging visuals | **Body Framework (Companion) + Backlot `VS2`/`T2A`** | Native RAGE head/body overlays & `grmShaderGroup` uniform drivers (companion / future `backlot-native` hook), optional RGBA aging detail masks on custom nude materials, interop with Backlot `VS2` G-buffer `DeformFieldPod` & `MaterialFeedbackSpec` |
| Extended micro-physics & contact | **Body Framework (Companion) or Backlot `backlot-stage`** | Fixed 120 Hz chest-local gravity-projected breast springs (supine splay / prone hang) + directional breast squish morphs, extended pelvic-floor clench / residual gape channels, optional overrides over Backlot's built-in `ActorSpringBoneRuntime` / `corridor.rs` / `body_mesh.rs` |

---

## 2. What Backlot Needs to Support (What, How, and Why)

Backlot must **never** hardcode OBody preset schemas, aging tables, or companion-specific genital rig layouts into core crates. To interoperate cleanly with a companion Body Framework without duplicating existing `backlot-stage` capabilities, `backlot-plugin-abi`, `backlot-sdk`, `backlot-stage`, and `backlot-runtime` need four clean, generic extensions.

### 2.1 Dynamic Surface-Offset & Socket Ingestion Into `BodyProfileRegistry`

- **What already exists:** `SkeletonMetrics` (`crates/backlot-bridge/src/types.rs`) already tracks 23 5 mm-quantized `u16` fields (including `torso_depth_mm`, `chest_depth_mm`, `belly_depth_mm`, `pelvis_depth_mm`, `hip_width_mm`, and anterior/posterior directional splits) plus `hash: SkeletonHash`. `BodyProfileRegistry` (`crates/backlot-stage/src/body_profile.rs`) is a 4-tier bounded LRU cache (`UserCalibration` > `AuthorBodyProfile` > `AutoCapsuleCalibration` > `RestPoseFallback`, capacity 128) keyed by `(AnatomyIdentityKey, subkey)` returning `Arc<ResolvedBodyProfile>` with `DirectionalBodyMetricsMm` (12 directional anterior `-Y` / posterior `+Y` and breadth fields; posterior glute depth is `pelvis_posterior_mm`) and `GarmentRefitMode`.
- **What is missing:** There is no runtime C-ABI ingestion path for an external companion plugin to push per-actor directional surface deltas, `age_norm`, `garment_support` (`0.0..=1.0`), or local-space socket overrides (`SocketPoseDesc`) into `BodyProfileRegistry`.
- **Why:** When a companion framework modifies a ped's body shape or age dynamically at runtime (e.g., OBody preset swap, passive fitness/aging drift, or clothed-to-nude swap), static `.toml` `[[body_profiles]]` packs cannot reflect per-instance runtime changes. Without fresh directional offsets, an animation authored for a baseline body leaves hands floating over a petite chest or clipping into a fuller belly, hip, or glute volume.
- **How:** Append `upsert_appearance_surface` and `clear_appearance_surface` to `HostApiVTable` (ABI `v0.12`). `RuntimeHost` queues updates on the script fiber and applies them to `SceneRunner::body_profiles_mut()` *before* `resolve_scene_actor_profiles` runs (avoiding mid-tick borrow conflicts), invalidating that actor's cached `ResolvedBodyProfile` entry and refreshing `DirectionalBodyMetricsMm`, `garment_support` attenuation, and socket overrides. When no companion plugin pushes data, Backlot falls back to its existing 4-tier `BodyProfileRegistry` resolution unchanged.

### 2.2 Scene Intent & Garment-State Broadcasts

- **What already exists:** `HookKind` (`crates/backlot-plugin-abi/src/lib.rs`) currently defines 27 variants (`0..=26`), including `OnSceneStart`, `OnSceneEnd`, and `OnGarmentStateChanged`. `NodeSpec` (`crates/backlot-stage/src/manifest.rs`) carries `posture_in`/`posture_out` (`PostureState`), `contact_anchors` (`ContactAnchorKind`), `contact_rules`, and `KeyframeKind::GarmentState` (`GarmentSlot` 0..=10, `GarmentState`). `ActiveScene` tracks continuous `intensity: f32` (`0.0..=1.0`).
- **What is missing:** No stage/node transition observer carrying active interaction intent flags, participating actor roles, `intensity`, and `posture_in`/`posture_out`, and no explicit manifest distinction between non-penetrative foreplay (`rubbing`/`tease`) and active penetration.
- **Why:** The companion framework needs explicit *intent* (e.g., vaginal vs. anal vs. oral vs. foreplay-only rubbing, or upper/lower strip intent) without brittle proximity guesswork that causes wrong-orifice snapping or premature penetration.
- **How:** Add `MicroSolveContext` (`interaction_flags` bitmask including `INTERACT_FLAG_FOREPLAY_ONLY`, `scene_handle`, `node_hash`, `actor_a_handle`, `actor_b_handle`, `dt_sec`, `intensity`, `lod_tier`, `posture_in`, `posture_out`, `phase_event`) dispatched via `on_scene_intent` at `on_scene_enter_playing`, `transition_to_edge`, `jump_to_node`, `end_scene_internal`, and garment-state keyframes in `crates/backlot-stage/src/runner.rs`. Derive default `interaction_flags` from `NodeSpec` contact anchors, `SoftTissueRegionPreset`, garment keyframes, and optional explicit manifest intent tags.

### 2.3 Two-Phase Frame Negotiation (`on_pre_ik` + `on_post_ik`)

- **What:** Expose two deterministic script-fiber hook points around `SceneRunner`'s macro alignment and IK emission inside `SceneRunner::tick_with_ground_probes` (`crates/backlot-stage/src/runner.rs`):
  1. **`on_pre_ik` (Negotiation Pass):** Runs on the script fiber *after* `emit_node_bclip_overrides` (base clip evaluation) and *before* `emit_node_pelvis_offsets`, `emit_node_ik_pins`, `emit_node_effectors`, and `emit_node_corridors`. Allows the companion plugin to submit dynamic contact target overrides (up to 4 `SocketPoseDesc`) and bounded pelvis alignment delta hints (`PreIkAlignmentHint`), clamped host-side to `±40.0 mm` per axis and `±0.21 rad` (~`±12°`) pitch so a plugin can never destabilize macro IK.
  2. **`on_post_ik` (Micro-Solve Pass):** Runs on the script fiber *after* `emit_level0_grounding_and_ik_control` (and ordered cleanly relative to `emit_reactive_and_spring_overrides`, `direct_clips`, `layer_runner`, and `lipsync`) and *before* `RuntimeHost` flushes `cmd_scratch` into `GameBridge::execute_commands`.
- **Critical RAGE Execution Constraint (`ARCHITECTURE.md` Guardrail #5):**
  - On live RAGE (`backlot-native`), `SceneRunner` emits `SceneCommand::{SetTwoBoneIkPin, SetSixDofEffector, SetPelvisOffset}`, while actual live IK executes asynchronously on RAGE's `sysTaskManager` worker threads inside `crSkeleton::Update` (`crates/backlot-native/src/cr_skeleton.rs`).
  - **External plugin callbacks MUST NEVER be invoked on `sysTaskManager` worker threads.** Therefore, script-fiber `on_post_ik` operates using **1-frame-lagged post-IK live bones** from `WorldSnapshot::bones_for(actor)` combined with the current tick's emitted IK targets and `CorridorContactTelemetry` (identical to Backlot's own `emit_reactive_and_spring_overrides` and `emit_node_corridors`), with an optional future shadow-FK/IK evaluation path in `backlot-stage` if same-frame approximation is needed. Bone overrides emitted from `on_post_ik` route to `CrSkeletonPassOrder::PostFacialAndHelper`.
- **Crate DAG & Zero-Alloc Fast Path:**
  - `backlot-stage` (T2) intentionally does not depend on `backlot-sdk` (T1) or `backlot-runtime` (T4). Wire the hooks via a pure-Rust `MicroSolveHooks` trait in `backlot-stage` (following the existing `ActorContextView` pattern in `crates/backlot-stage/src/lib.rs`), implemented by `RuntimeHost` (T4) and passed into `SceneRunner::tick_with_ground_probes`.
  - **Important allocation note:** Standard `HookDispatcher::dispatch` in `crates/backlot-sdk/src/hooks.rs` currently allocates `order: Vec<usize>`, refreshes `HookQueryState` (`BTreeMap`s), and locks `Mutex<Vec<DeferredPluginAction>>` in `run_native_trampoline_scope`. To guarantee **zero heap allocations and zero mutex contention** on the per-frame `PreIk` / `PostIk` hot path, `RuntimeHost` / `backlot-sdk` must dispatch registered `MicroSolveHookDesc` callbacks through a dedicated pre-sorted, lock-free slice with stack-allocated `MicroSolveContext` / `PreIkAlignmentHint`, wrapped in `enter_plugin_veh_scope` + `catch_unwind` + the panic circuit breaker (with snapshot/rollback on panic or non-`Ok` status). Note also that `SceneRunner::tick_with_ground_probes` itself currently builds several per-tick local `BTreeMap`/`Vec` temporaries; zero-allocation verification should target the FFI boundary and pre-allocated dispatch slice (and incrementally eliminate scratch allocations in `SceneRunner` as a follow-up).

### 2.4 Zero-Allocation C-ABI v0.12 Contract (`crates/backlot-plugin-abi`)

Extend Backlot's existing versioned C-ABI from **`v0.11` -> `v0.12`** (`ABI_MAJOR = 0`, `ABI_MINOR = 12`) in `crates/backlot-plugin-abi/src/lib.rs`, rather than introducing a separate unversioned `BACKLOT_APPEARANCE_ABI_V1` or foreign-owned vtable pointer (`ARCHITECTURE.md` Guardrail #4). Follow all existing `backlot-plugin-abi` conventions:

- **`struct_size: u32`** prefix on every descriptor, validated via `desc.struct_size >= size_of::<T>()`
- **Raw `[f32; 3]` / `[f32; 4]` arrays** (never custom `Vec3F`/`QuatF` structs, matching `TransformPod`, `DirectTouchGrabDesc`, `XpbdTetherDesc`)
- **64-bit generational handles (`pack_opaque_handle(raw, gen) -> u64`)** and **64-bit FNV-1a canonical hashes (`hash_canonical_str -> u64`)** (never `u32` socket IDs)
- **Explicit padding fields (`_pad0`, `_pad1`)** with compile-time / unit-test size & offset assertions and **zero implicit compiler padding**
- **Standard callback shape:** `user_ctx: *mut c_void` as arg 0, returning `u32` (`SdkStatus` / `HookResult`)
- **Hand-maintained header parity (no `cbindgen`):** Mirror every addition into `include/plugin_sdk.h` (`GTA_SCENE_ABI_MINOR 12`, `Gta*` C structs) and `include/backlot_sdk.hpp` (`namespace backlot`), verified by `crates/backlot-sdk/tests/abi_parity.rs`, `backlot-cli abi-check`, and `backlot-cli conformance`.

```rust
// crates/backlot-plugin-abi/src/lib.rs (proposed v0.12 additions)
pub const ABI_MAJOR: u16 = 0;
pub const ABI_MINOR: u16 = 12;

/// Interaction intent bitflags (v0.12).
pub const INTERACT_FLAG_NONE: u32           = 0;
pub const INTERACT_FLAG_VAGINAL: u32        = 1 << 0;
pub const INTERACT_FLAG_ANAL: u32           = 1 << 1;
pub const INTERACT_FLAG_ORAL: u32           = 1 << 2;
pub const INTERACT_FLAG_MANUAL: u32         = 1 << 3;
pub const INTERACT_FLAG_BREAST_CONTACT: u32 = 1 << 4;
pub const INTERACT_FLAG_STRIP_UPPER: u32    = 1 << 5;
pub const INTERACT_FLAG_STRIP_LOWER: u32    = 1 << 6;
/// Set when stage is non-penetrative rubbing/tease so canal solvers do not engage lock.
pub const INTERACT_FLAG_FOREPLAY_ONLY: u32  = 1 << 7;

/// Phase event discriminants for `MicroSolveContext::phase_event`.
pub const MICRO_PHASE_TICK: u8           = 0;
pub const MICRO_PHASE_SCENE_START: u8    = 1;
pub const MICRO_PHASE_NODE_CHANGE: u8    = 2;
pub const MICRO_PHASE_SCENE_END: u8      = 3;
pub const MICRO_PHASE_GARMENT_CHANGE: u8 = 4;

/// Local-space socket pose in Backlot `z_up_rh` coordinates (40 bytes, align 8, zero implicit pad).
#[derive(Debug, Clone, Copy, Default)]
#[repr(C)]
pub struct SocketPoseDesc {
    /// 64-bit FNV-1a hash (`hash_canonical_str`) of canonical landmark or `[sockets.<name>]`
    /// (e.g. `"pelvis.corridor_entry"`, `"face.mouth_center"`, `"pelvis.anal_entry"`).
    pub socket_hash: u64,
    /// Anchor-bone local position in meters (`+X` left, `-Y` forward, `+Z` up).
    pub local_pos: [f32; 3],
    pub _pad0: u32,
    /// Anchor-bone local quaternion `[x, y, z, w]`:
    /// local `+Y` = inward canal axis, local `-Y` = outward entry surface normal, `+X` = left, `+Z` = up.
    pub local_rot: [f32; 4],
}

/// Pushed by a companion plugin whenever an actor's runtime appearance profile changes
/// (408 bytes, align 8, zero implicit pad).
///
/// Directional fields map 1:1 to `DirectionalBodyMetricsMm` in `backlot-stage/src/body_profile.rs`.
/// Any metric <= 0.0 retains Backlot's baseline `BodyProfileRegistry` measurement.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct AppearanceSurfaceDesc {
    pub struct_size: u32,
    pub flags: u32,
    pub actor_handle: u64,        // pack_opaque_handle(raw, gen)
    pub skeleton_hash: u64,       // SkeletonHash (64-bit FNV-1a over SkeletonMetrics)
    pub age_norm: f32,            // 0.0 (~20) ..= 1.0 (~95)
    pub garment_support: f32,     // 0.0 (nude) ..= 1.0 (rigid armor/corset)
    pub chest_anterior_mm: f32,   // -Y front chest radius from spine centerline
    pub chest_posterior_mm: f32,  // +Y rear chest/back radius from spine centerline
    pub chest_width_mm: f32,
    pub belly_anterior_mm: f32,   // -Y front abdomen radius
    pub belly_posterior_mm: f32,  // +Y lumbar/back radius
    pub waist_width_mm: f32,
    pub pelvis_anterior_mm: f32,  // -Y front pelvis radius
    pub pelvis_posterior_mm: f32, // +Y posterior glute depth
    pub hip_width_mm: f32,
    pub shoulder_width_mm: f32,
    pub arm_radius_mm: f32,
    pub thigh_radius_mm: f32,
    pub socket_count: u32,        // clamped to <= 8
    pub _pad0: u32,
    pub sockets: [SocketPoseDesc; 8],
}

/// Read-only context passed by Backlot into `on_scene_intent`, `on_pre_ik`, and `on_post_ik`
/// (64 bytes, align 8, zero implicit pad).
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct MicroSolveContext {
    pub struct_size: u32,
    pub interaction_flags: u32,   // INTERACT_FLAG_* bitmask
    pub scene_handle: u64,        // SceneInstanceId
    pub node_hash: u64,           // hash_canonical_str(node.id)
    pub actor_a_handle: u64,      // pack_opaque_handle(raw, gen)
    pub actor_b_handle: u64,      // pack_opaque_handle(raw, gen), or 0 if solo
    pub socket_hash: u64,         // optional target corridor/socket hash for N-actor disambiguation
    pub dt_sec: f32,
    pub intensity: f32,           // 0.0 ..= 1.0 continuous ActiveScene::intensity
    pub lod_tier: u8,             // 0 = Active Scene, 1 = Mid Ambient, 2 = Far
    pub posture_in: u8,           // PostureState discriminant
    pub posture_out: u8,          // PostureState discriminant
    pub phase_event: u8,          // MICRO_PHASE_* discriminant
    pub _pad0: u32,
}

/// Stack-allocated output populated by a companion plugin during `on_pre_ik`
/// (192 bytes, align 8, zero implicit pad).
#[derive(Debug, Clone, Copy, Default)]
#[repr(C)]
pub struct PreIkAlignmentHint {
    pub struct_size: u32,
    pub has_pelvis_delta: u8,
    pub _pad0: [u8; 3],
    pub pelvis_delta_mm: [f32; 3],         // z_up_rh; clamped by Backlot to +/- 40.0 mm per axis
    pub pelvis_pitch_delta_rad: f32,       // clamped by Backlot to +/- 0.21 rad (~12 deg)
    pub contact_override_count: u32,       // clamped to <= 4
    pub _pad1: u32,
    pub contact_overrides: [SocketPoseDesc; 4],
}

pub type NativeSceneIntentFn = unsafe extern "C" fn(
    user_ctx: *mut c_void,
    ctx: *const MicroSolveContext,
) -> u32;

pub type NativePreIkFn = unsafe extern "C" fn(
    user_ctx: *mut c_void,
    ctx: *const MicroSolveContext,
    out_hint: *mut PreIkAlignmentHint,
) -> u32;

pub type NativePostIkFn = unsafe extern "C" fn(
    user_ctx: *mut c_void,
    ctx: *const MicroSolveContext,
) -> u32;

/// Registration descriptor passed to `HostApiVTable::register_micro_solve_hooks`
/// (40 bytes on x86_64, align 8, zero implicit pad).
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct MicroSolveHookDesc {
    pub struct_size: u32,
    pub priority: i32,
    pub user_ctx: *mut c_void,
    pub on_scene_intent: Option<NativeSceneIntentFn>,
    pub on_pre_ik: Option<NativePreIkFn>,
    pub on_post_ik: Option<NativePostIkFn>,
}

// Trailing additions appended to `HostApiVTable` (after v0.11 `query_capability`):
//   pub upsert_appearance_surface:
//       Option<unsafe extern "C" fn(ctx: *mut c_void, desc: *const AppearanceSurfaceDesc) -> u32>,
//   pub clear_appearance_surface:
//       Option<unsafe extern "C" fn(ctx: *mut c_void, actor_handle: u64) -> u32>,
//   pub register_micro_solve_hooks:
//       Option<unsafe extern "C" fn(ctx: *mut c_void, desc: *const MicroSolveHookDesc) -> u32>,
```

---

## 3. Companion Body & Anatomy Framework Overview

The companion framework is a standalone Rust repository/plugin (loaded via Backlot's `plugin_query_info` / `plugin_init` native plugin loader in `crates/backlot-sdk/src/loader.rs`) structured around three core subsystems: **OBody-style Preset Distribution**, **Bone/VFS-Native Geometry + Clothed-to-Nude Coordination**, and **Tiered Material Aging**.

### 3.1 OBody-Style Preset Library & Contextual Distributor

Note that Backlot's existing `crates/backlot-stage/src/distribution.rs` distributes *semantic string tags* (`EffectiveEntityTags`) rather than body presets. The companion framework adds a dedicated body-preset distributor that composes independent parameters at runtime:

- **Face Shape Basis:** `oval`, `round`, `square`, `heart`, `diamond`, `oblong` (weighted blend; bone structure dictates where aging shows—e.g., Diamond hollows earlier at the cheeks/temples; Square holds lower-face jawline support longer; Round softens into gentler jowls).
- **Body Type Basis:**
  - Male: `ectomorph`, `mesomorph`, `endomorph`, `trapezoid`, `triangle`.
  - Female: `hourglass`, `pear`, `inverted_triangle`, `rectangle`, `apple`.
- **Adult Aging Curve (`age_norm: 0.0..=1.0`):** Modifies—rather than blindly adds to—baseline body/face weights:
  - *Skeletal Posture:* Progressive intervertebral height compression, mild forward thoracic pitch (`SKEL_Spine0–3`), and subtle hip/knee flexion above `age_norm > 0.65`.
  - *Soft-Tissue Drift:* Gradual limb muscle taper (sarcopenia), redistribution of hip/glute mass toward the midsection above `age_norm > 0.45`, and facial cheek/temple volume reduction.
  - *Hard Clamps:* Every region is clamped (`clamp(base + age_shift, 0.0, 1.0)`) so stacking Endomorph + senior age never over-inflates past clothing/rig limits.

**Example Preset Schema (`presets/female_pear_mid.toml`):**

```toml
[meta]
id = "female_pear_mid"
sex = "female"
tags = ["civilian", "average", "pear"]

[profile]
age_norm_range = [0.25, 0.55]   # ~38 to ~60 years old
face_shape = { oval = 0.6, round = 0.4 }
body_type = { pear = 0.85, hourglass = 0.15 }
muscle_mass = 0.30
body_fat = 0.55
breast_volume = 0.50

# Directional anterior (-Y) / posterior (+Y) & breadth offsets (mm),
# matching Backlot's DirectionalBodyMetricsMm & AppearanceSurfaceDesc.
[surface_offsets_mm]
chest_anterior_mm = 135.0
chest_posterior_mm = 120.0
chest_width_mm = 310.0
belly_anterior_mm = 115.0
belly_posterior_mm = 110.0
waist_width_mm = 275.0
pelvis_anterior_mm = 105.0
pelvis_posterior_mm = 145.0
hip_width_mm = 385.0
```

**Contextual NPC Distribution Rules:**
- Subscribe to `HookKind::OnEntityCreated` / `OnEntityRemoved` (existing in `backlot-plugin-abi` v0.9+) and compute a **deterministic seeded hash** from persistent ped identity (`AnatomyIdentityKey` / model hash + spawn seed) so NPCs retain their exact body/age if the camera turns away.
- Filter eligible presets by **occupation/ped group** (e.g., construction/security bias toward Mesomorph/Trapezoid; retirees bias toward `age_norm > 0.6`), **district/zone**, and **exclusion blacklists** (story characters, non-standard rigs—matching `BodySwapTemplateSpec::excluded_ped_model_hashes`).
- Expose a **player customization hotkey menu** via Backlot's `register_menu_tab` / `register_menu_item` / `register_hotkey` (`HostApiVTable` v0.3/v0.6) plus optional **passive progression** (workouts/diet/time slowly drifting muscle, fat, and `age_norm`).

### 3.2 RAGE-Native Geometry Strategy (Reconciled With Backlot's Invariants & VFS/Mesh Pipeline)

RAGE does not natively support Skyrim-style `.tri` vertex morphs across arbitrary vanilla clothing meshes. Designing around that reality must also respect Backlot's verified RAGE skeleton guardrails:

1. **Macro Body Shapes & Posture — Unity-Scale Caveat & Helper Bones:**
   - **Important guardrail on `main`:** Backlot's V2.1 docs (`docs/CUSTOM_BODY_AND_MORPH_CONTRACT.md`, `docs/custom-body-framework-guide.md`) enforce **`local_scale: None` (`scale_uniform == 1.0`)** on animated facial and soft-tissue bone overrides to prevent RAGE skeleton shear/detachment, and `backlot-native`'s helper-bone write allow-list (`MH_*` / `PH_*` / `CLOTH_*` / `HAIR_*`) is currently **empty** (`docs/audits/2026-12-06-animation-and-contact-audit.md`).
   - Therefore, Stage 2 RDR2 probes must explicitly validate: (a) whether non-uniform `crSkeleton` bone scaling is safe on macro body/helper bones under native locomotion & Euphoria ragdolls, (b) populating `backlot-native`'s helper-bone allow-list (`TIER1_HELPER_BONE_SPEC` / `@role:aux.*` / `MH_*`), and (c) wiring `crExpressions` float injection (currently stored-only in `backlot-native`).
2. **Clothed-to-Nude Component Swapping (Building on `BodySwapPlanner` & `VS3`):**
   - Backlot already defines `GarmentSlot` (11 slots), `GarmentState` (`Worn`, `Open`, `Displaced`, `Removed`), `GarmentActionKind` (`WearableState`, `ExpressionSquash`, `SubMeshMask`, `ComponentSwap`, `RemoveCategory`), `BodySwapTemplateSpec` + `BodySwapPreservationPolicy` (`crates/backlot-stage/src/body_swap.rs`), `npc_graft` (`crates/backlot-stage/src/npc_graft.rs`), and `BacklotFiDevice` (`crates/backlot-vfs/src/fi_device.rs`).
   - On `main`, 3 RDR2 MetaPed actions (`RemoveCategory`, `WearableState`, `ComponentSwap`) are **wired-but-unverified**; `BodySwapPlanner`, `npc_graft`, `ExpressionSquash`, `SubMeshMask`, and `BacklotFiDevice` mounting are **offline-only**.
   - When Backlot broadcasts `INTERACT_FLAG_STRIP_UPPER` / `INTERACT_FLAG_STRIP_LOWER` (or `OnGarmentStateChanged`, or the player toggles nudity), the Body Framework coordinates with `BodySwapPlanner` / `BacklotFiDevice` to swap exposed slots to the parametric nude mesh and immediately push updated `AppearanceSurfaceDesc` (`garment_support -> 0.0`) so the nude silhouette matches the clothed silhouette 1:1.
3. **Parametric Nude Base Mesh & Blender Export Pipeline (Aligned With `tools/blender/`):**
   - **Existing studio pipeline:** Backlot already ships [`tools/blender/build_studio_custom_bodies.py`](../../tools/blender/build_studio_custom_bodies.py) (built on **Blender Studio's CC0 Human Base Meshes Bundle `v1.4.1`**, `Multires` Level 1, ~43k quads + eyeballs, A-pose -> canonical `rage9_biped_v1` T-pose via 3-island armpit split + Discrete Harmonic Diffusion + Dual-Quaternion skinning) and [`tools/blender/backlot_body_kit.py`](../../tools/blender/backlot_body_kit.py) (pure-Python generator + CI tests).
   - **Canonical formats & contracts (`docs/CUSTOM_BODY_AND_MORPH_CONTRACT.md`, `crates/backlot-stage/src/body_mesh.rs`):**
     - Binary `.bmesh` v1 (`BMES`, sparse morph deltas, FNV-1a-64 trailer) and `.bsdf` v1 (`BSDF`, `16×16×16` signed distance grids) plus 8 semantic material IDs (`MAT_SKIN..MAT_LIMBS`).
     - **15 canonical `MORPH_CHANNELS`** (`oral_open_jaw`, `oral_dilate`, `oral_lip_seal_o`, `oral_drag_in`, `oral_evert_out`, `cheek_bulge_l`, `cheek_bulge_r`, `vaginal_dilate`, `vaginal_labia_spread`, `vaginal_drag_in`, `vaginal_evert_out`, `belly_bulge`, `anal_dilate`, `anal_drag_in`, `anal_evert_out`), all naturally closed/tucked at rest (`morph = 0.0`).
     - Strict manifold & rectovaginal septum guarantees: `open_edges == 0`, `nonman_edges == 0`, `unweighted_vertices == 0`, `SEPTUM_MIN_REST_MM = 20.0`, `SEPTUM_MIN_DILATED_MM = 10.0` (single source of truth in `tools/blender/backlot_body_kit.py`).
     - **Auto-Export Metadata:** `backlot_body_kit.py` and `backlot_export.py` **already** auto-measure directional `metrics_mm` and emit `[[sockets.<name>.depth_waypoints]]` (`DepthWaypoint`) into `body_profile.toml` / `manifest.toml`. The companion framework should extend these exporters to emit `presets/*.toml` (`surface_offsets_mm`, `age_norm`, orthogonal slider deltas, and optional breast squish morph channels) rather than building a parallel incompatible format.

### 3.3 Tiered Skin Texture & Aging Material Pipeline (Reconciled With `VS2` / `T2A`)

Avoid runtime bytecode patching of compiled Rockstar pixel shaders (`DXBC`/`DXIL`), which breaks across title updates and RAGE versions. Align with Backlot's **Native-First Rendering** guardrail (`AGENTS.md` §4.1, `docs/native-deformation-and-rendering.md`):

- **Tier 1 (Patch-Resilient Native Hooks — Missing Live Hook Today):** Drive facial/body aging, muscle sheen, and contact wetness through RAGE's native **head/body overlay layers** and **`grmShaderGroup` uniform overrides** (`Wetness`, `Roughness`, `SpecFalloff`, `Bumpiness`, hair/brow tint). *(Note: `backlot-native` does not yet hook `grmShaderGroup`; adding it is a Stage 2 probe deliverable.)*
- **Tier 2 (Inline RAGE G-Buffer Compute + Custom Nude Materials):**
  - Backlot `VS2` + `T2A` (`crates/backlot-stage/src/material_feedback.rs`, `crates/backlot-native/src/tier2_deform.rs`) already defines `DeformFieldPod` (64B) and `MaterialFeedbackSpec` (`blanch_gain`, `flush_gain`, `moisture_gain`, `crease_wrinkle_gain`, `preserve_weather_wetness`) for inline G-buffer compute (`backlot_tier2_deform.hlsl` / `backlot_tier2_material_feedback.hlsl`, currently **offline-only** pending live G-buffer hook; post-`Present` 3D rendering is strictly `DebugCutawayOnly`).
  - On custom nude meshes where the companion owns the material definition, pack localized aging/anatomy detail into a single **RGBA detail mask** (`R` = fine lines/pores, `G` = deep folds/laxity, `B` = veins/age spots/stretch marks, `A` = dryness/roughness) driven by `age_norm`, `muscle_mass`, `body_fat`, and contact pressure alongside `T2A` strain feedback.

---

## 4. In-Game Runtime Behavior & Physics Solvers

### 4.1 Per-Frame Tick Order & Distance LOD Tiers

`RuntimeHost::guarded_tick` (`crates/backlot-runtime/src/lib.rs`) executes in one deterministic single-fiber sequence:

1. **Snapshot & Entity Diff:** `bridge.capture_snapshot` → `OnEntityCreated` / `OnEntityRemoved`, inbound event interception, off-thread 1 Hz `backlot-cast` `CommandConsumer::drain_into` & `SimProposal` drain, periodic `OnTick1Hz` / `OnTickSim` / `OnFrame`.
2. **Apply Queued Companion Surface Updates:** Drain pending `AppearanceSurfaceDesc` updates into `SceneRunner::body_profiles_mut()` before `resolve_scene_actor_profiles`.
3. **Backlot Clip Evaluation (`SceneRunner` Step C):** `emit_node_keyframes` (firing `on_scene_intent` on stage/garment changes) and `emit_node_bclip_overrides` (`.bclip` sampling + phase warp + inertialization).
4. **Pre-IK Negotiation (`on_pre_ik`):** Companion framework receives stack `MicroSolveContext` and writes clamped `PreIkAlignmentHint` (`±40.0 mm`, `±0.21 rad` pitch, up to 4 dynamic `SocketPoseDesc` targets) via the zero-alloc hot-path slice.
5. **Backlot Macro Solve (`SceneRunner` Step D):** `emit_node_pelvis_offsets` (absorbing `PreIkAlignmentHint`), `emit_node_ik_pins` (`AlignmentNudgeStore`, `InteractionMesh`, `LocalSdfLibrary`, 5-finger wrap), `emit_node_effectors` (Multi-Chain 6-DoF / Whole-Body IK), `emit_node_corridors` (`DepthWaypoint` spline + cone hysteresis + `AnatomicalSoftTissueSolver` + `BodyMorphWeights`), `direct_touch` / `xpbd_tethers`, and `emit_level0_grounding_and_ik_control`.
6. **Post-IK Micro-Solve (`on_post_ik`) & Reactive Pass (`SceneRunner` Step E):** Companion runs fixed-timestep 120 Hz gravity-aware breast physics, squish morphs, and any extended orifice/audio channels on the script fiber (reading 1-frame-lagged post-IK bones from `WorldSnapshot` + current-tick targets/telemetry), coordinated with Backlot's `emit_reactive_and_spring_overrides`, `BodyMorphViscoelasticFilter`, `direct_clips`, `layer_runner`, and `lipsync`.
7. **Engine Commit:** `RuntimeHost` publishes `Tier2DeformQueue` (`global_deform_queue()`), flushes `cmd_scratch` into `GameBridge::execute_commands` (`Rage9Bridge` -> lock-free 4-slot SPMC `CrSkeletonWriteQueue`), and RAGE's `crSkeleton::Update` applies `PostAnimPreSkinning` and `PostFacialAndHelper` passes.

| LOD Tier | Scope | Active Systems |
| :--- | :--- | :--- |
| **Tier 0 (Active Scene / Close)** | 1–10 scene actors & player | Full `crSkeleton` + `crExpressions`, Two-Phase Backlot hooks (`on_pre_ik` / `on_post_ik`), 120 Hz breast springs & squish, `DepthWaypoint` / `.bsdf` corridors, 15 `MORPH_CHANNELS` + extended channels, contact audio & `T2A` wetness/strain |
| **Tier 1 (Mid-Range Ambient)** | Nearby street NPCs (~10–40 m) | Macro body profile + `age_norm` posture, native head/skin overlays, simplified clothed spring damping |
| **Tier 2 (Far / In-Vehicle)** | Distant or vehicle-occluded peds | Skip per-frame micro-solvers; retain cached `BodyProfileRegistry` / preset metadata only |

### 4.2 Gravity-Aware Breast Physics (Extending `ActorSpringBoneRuntime`)

Backlot's `crates/backlot-stage/src/spring_bones.rs` already provides unconditionally stable semi-implicit Euler springs (`k2_stable`) with bilateral coupling, squash-and-stretch, `tanh` soft-clamp, `ActorBodyVolume` collision impulses, and `GarmentRefitMode` attenuation—but currently runs once per frame `dt` with a static `gravity_bias: [f32; 3]` and no directional breast squish morphs. The companion framework (or a future `spring_bones.rs` upgrade) extends chest secondary motion (`@role:aux.chest_l` / `@role:aux.chest_r`, `AUX_chest_*`) with a **three-layer solver**:

1. **Gravity-Projected Resting Pose:**
   In Backlot's `z_up_rh` frame, project world gravity `(0, 0, -1)` into the local chest bone frame (`local_g = chest_rot.inverse() * Vec3(0, 0, -1)`). Use `local_g` to continuously drive standing droop, **lateral splay outward when supine**, and **forward hang when prone**, scaled by `breast_volume` and `elasticity(age_norm)`.
2. **Anisotropic Fixed-Timestep Spring (120 Hz):**
   Rig chest spring chains (`AUX_chest_l/r` base -> tip, plus optional lateral helper for fuller presets) with anisotropic stiffness: high resistance pushing into the ribcage (`+Y`), softer response vertically (`±Z`) and laterally (`±X`). Integrate with **fixed sub-steps (`dt_sub = 1.0 / 120.0`)** so bounce and damping stay identical from 30 FPS to 144 FPS.
3. **Volume-Preserving Contact Squish & Garment Clamping:**
   Model each breast as a soft ellipsoid tested against partner **hand/finger capsules** and **torso capsules** (`ActorBodyVolume`). Penetration depth `d > 0` blends **4–6 directional compression morphs** (front, inner, outer, underside—extension channels beyond the 15 base orifice `MORPH_CHANNELS`) so tissue flattens and bulges laterally instead of clipping. Multiply gravity splay and spring amplitude by `(1.0 - garment_support)` (complementing `GarmentRefitMode`) so bras/tops naturally restrain motion when clothed.

### 4.3 Pelvis-Anchored Canal Splines & Orifice Responsiveness (Building on `corridor.rs` & `body_mesh.rs`)

Backlot's `crates/backlot-stage/src/corridor.rs`, `local_sdf.rs`, and `body_mesh.rs` **already implement** bone-anchored Cubic Hermite `DepthWaypoint` splines, `CorridorConeHysteresisConfig` / `CorridorHysteresisState`, `ChainProbeGeometry` multi-bone projection, `TaperedProbeSpec` entry-plane radius sampling, `CorridorContactTelemetry` (smoothed axial velocity, rub/slide, impact impulse for procedural foley), and the 15 `MORPH_CHANNELS` (`oral_*`, `vaginal_*`, `anal_*`, `cheek_bulge_*`, `belly_bulge`) filtered through `BodyMorphViscoelasticFilter` (`tau_open = 45 ms`, `tau_rebound = 220 ms`, `tau_drag = 55 ms`).

The companion framework integrates cleanly with this existing stack without duplicating it:

- **Shared Landmark & Coordinate Contract:** Anchor splines to `SKEL_Pelvis` / `SKEL_Head` using Backlot's canonical `DepthWaypoint` schema and `z_up_rh` convention (**local `+Y` = inward canal axis, local `-Y` = outward entry normal**).
- **Intent-Gated Entry/Exit Hysteresis:** Gate `CorridorHysteresisState` engagement on `MicroSolveContext::interaction_flags` (blocking engagement when `INTERACT_FLAG_FOREPLAY_ONLY` is set or when the target orifice flag mismatches; preserving dual-threshold engage `< 15 mm` / release `> 35 mm` with `80–120 ms` smoothstep blend).
- **Channel Mapping & Companion Extensions:**
  - Map directly onto Backlot's 15 canonical `MORPH_CHANNELS` (`vaginal_dilate` / `anal_dilate` / `oral_dilate`, `*_drag_in` / `*_evert_out`, `vaginal_labia_spread`, `cheek_bulge_l/r`, `belly_bulge`) rather than inventing conflicting names (`orifice_dilate`, `inward_drag`, `labia_part`).
  - Layer companion-only extensions on top: thigh-abduction (`hip_spread`) baseline parting modulated by `age_norm` elasticity, leaky-integrator `gape_residual` relaxation, `wetness`-modulated axial drag amplitude, and `intensity`-synced `pelvic_clench` contractions.
- **Velocity-Tracked Procedural Audio:** Consume `CorridorContactTelemetry` (`smoothed_axial_vel_mps`, `is_sliding`, `impact_impulse`) and `HostApiVTable::get_contact_telemetry` (existing in v0.8+) to trigger impact/clap one-shots with cooldowns and velocity-scaled wet/friction loops (`0.85–1.35x` pitch).

---

## 5. Testing Strategy & Handoff Roadmap

### 5.1 Do Not Over-Build Throwaway RDR2 Tooling

RDR2's custom mesh/metadata pipeline (`.ydd`/`.yft`/`.ymt`) is clunky and RAGE 8-specific. Split development into three clean stages so **zero solver code is thrown away** when GTA VI PC launches:

1. **Stage 1 — Headless `backlot_bridge::MockBridge` & Math Verification (Immediate):**
   Build and unit-test the `backlot-plugin-abi` v0.12 C-ABI (`abi_parity.rs`, `backlot-cli abi-check`, `backlot-cli conformance`), `AppearanceProfile` aging/shape curves, OBody deterministic distributor, 120 Hz gravity-aware breast spring solver, intent-gated hysteresis, and `PreIkAlignmentHint` clamping entirely inside Rust + `RuntimeHost<MockBridge>` (`backlot-bridge` with `feature = "mock"`), plus offline `backlot-cli audit` / `physics-test` and Blender OpenGL QA renders.
2. **Stage 2 — Thin RDR2 (RAGE 8) Validation Probe:**
   Use RDR2 strictly to validate the things only live RAGE can prove (via `backlot-cli live smoke` / `live screenshot` / `live cycle` in Story Mode):
   - Runtime `crSkeleton` bone-scale & helper-bone allow-list stability under native locomotion and Euphoria ragdolls (testing the `local_scale: None` boundary for macro body bones).
   - Reliable `crExpressions` and `grmShaderGroup` uniform injection on streamed peds.
   - Frame-time and streaming stability with 20+ morphed ambient NPCs, plus live `VS2` G-buffer / `VS3` `BacklotFiDevice` verification.
3. **Stage 3 — GTA VI (RAGE 9) Binding Port:**
   Swap only the RAGE 8 -> RAGE 9 bone IDs (`bone_map.rs`), expression hashes (`facial_map.rs`), component slot IDs, and shader uniform offsets. All presets, aging curves, distribution rules, C-ABI v0.12 hooks, and micro-solvers transfer unchanged.

### 5.2 Actionable Implementation Checklist for the Next Model

**In the `backlot` repository (`C:\dev\backlot`):**
- [ ] Bump `backlot-plugin-abi` to `ABI_MINOR = 12` and add `SocketPoseDesc`, `AppearanceSurfaceDesc`, `MicroSolveContext`, `PreIkAlignmentHint`, `MicroSolveHookDesc`, `INTERACT_FLAG_*`, and trailing `HostApiVTable` entries (`upsert_appearance_surface`, `clear_appearance_surface`, `register_micro_solve_hooks`). Update hand-maintained `include/plugin_sdk.h` and `include/backlot_sdk.hpp`, plus `crates/backlot-sdk/tests/abi_parity.rs` and `crates/backlot-cli/src/conformance.rs`.
- [ ] Add runtime appearance override storage & cache invalidation to `BodyProfileRegistry` (`crates/backlot-stage/src/body_profile.rs`) accepting `DirectionalBodyMetricsMm`, `age_norm`, `garment_support`, and socket overrides with safe fallback to existing 4-tier resolution when absent.
- [ ] Define `MicroSolveHooks` trait in `crates/backlot-stage` and wire `on_scene_intent`, `on_pre_ik` (with `±40.0 mm` / `±0.21 rad` clamps), and script-fiber `on_post_ik` into `SceneRunner::tick_with_ground_probes` and `RuntimeHost::guarded_tick` via a lock-free pre-sorted native dispatch slice (zero FFI/dispatch allocations), verified under `RuntimeHost<MockBridge>`.
- [ ] Extend `schemas/manifest.schema.json` and `crates/backlot-stage/src/manifest.rs` with explicit per-node interaction/foreplay intent flags, `PostureState::{Supine, AllFours}`, and optional `override_procedural_micro: bool` (keeping `backlot-cli lint` and `docs_parity` green).

**In the new companion `body-framework` repository:**
- [ ] Create core crates: `body-profile` (`AppearanceProfile` `.toml` loader, adult `0.0..=1.0` aging curves, orthogonal regional sliders + bounded jitter, deterministic OBody distributor), `anatomy-solver` (120 Hz chest-local gravity-aware breast springs, ellipsoid/capsule squish morphs, companion orifice extensions + audio triggers), and `backlot-adapter` (`plugin_query_info` / `plugin_init` native DLL targeting Backlot C-ABI `v0.12`).
- [ ] Extend `tools/blender/build_studio_custom_bodies.py` / `backlot_body_kit.py` (or a companion Blender exporter) to emit `presets/*.toml` (`surface_offsets_mm`, `SocketPoseDesc`, `DepthWaypoint`, and optional breast squish morph channels) alongside `.bmesh` v1 / `.bsdf` v1.
- [ ] Build headless integration tests pairing `body-framework::backlot-adapter` against `RuntimeHost<backlot_bridge::MockBridge>` across contrasting body-type pairs (e.g., Ectomorph + Endomorph, Young Adult + Senior) before wiring the thin RDR2 RAGE 8 probe.

---

## 6. Creator, Animator & Ecosystem Guidelines

To ensure third-party animators, body sculptors, and plugin developers can build reliably on Backlot + the Body Framework without trial-and-error breakage, enforce the following authoring rules and tooling hooks from day one.

### 6.1 Animator Rules (Animation Pack Authors)

- **Author Against One Canonical Reference Rig:** Author all animation packs on Backlot's canonical `rage9_biped_v1` reference rig (`docs/BLENDER_RIG_SPEC.md`: `z_up_rh` meters, `-Y` forward, `+Z` up, `+X` left, neutral Mesomorph/Hourglass baseline, `age_norm = 0.15`). This gives `BodyProfileRegistry` directional offsets and `AlignmentNudgeStore` a consistent baseline across all body presets.
- **Hands-Off Procedural Bones:** Leave procedural secondary-motion bones (`TIER1_HELPER_BONE_SPEC` / `@role:aux.*`: `AUX_chest_*`, `AUX_glute_*`, `AUX_belly_*`, `AUX_genital_*`, `AUX_pelvis_*`) and `MORPH_CHANNELS` zeroed/neutral so Backlot and the Body Framework own them without double-deformation. Provide an explicit per-node opt-out flag (`override_procedural_micro = true`, to be added to `NodeSpec` in `manifest.schema.json`) only for rare stylized clips (in addition to existing `bone_masks` / `preserve_cloth_hair`).
- **Explicit Foreplay vs. Penetration Intent Tags:** Stage metadata in `manifest.toml` must distinguish non-penetrative contact (`INTERACT_FLAG_FOREPLAY_ONLY`: rubbing / tease) from active penetration (`vaginal`, `anal`, `oral`, `manual`) so corridor hysteresis never falsely snaps into penetration during foreplay.
- **Clean Loop Boundaries:** Because axial drag, pelvic clench, and procedural audio derive from smoothed axial velocity (`CorridorContactTelemetry::smoothed_axial_vel_mps`), validate loop wrap continuity with **`backlot-cli audit`** (already enforces `E1007`: `max_loop_seam_deg = 20.0`, `max_loop_seam_mm = 25.0` statically and dynamically) and Blender preflight (`backlot_export.py::check_bclip_loop_seam`).

### 6.2 Developer & Modder Tooling Requirements

- **Live In-Game Debug Wireframes & Hot-Reload:** Pair Backlot's `DebugCutawayOnly` QA overlay and F4/F9 Inspector with toggleable debug overlays rendering pelvis-anchored `DepthWaypoint` splines, inward/outward entry normals, breast ellipsoids, and `ActorBodyVolume` capsules, plus a hot-reload key (`F5`) for `.toml` presets and offset overrides.
- **Drop-In Modularity & CLI Validation:** Discover community preset packs and distribution rules automatically from drop-in folders (`<GAME_ROOT>/Backlot/packs/` and companion `presets/` / `rules/`) with deterministic load-order priority. Reuse Backlot's existing CLI tooling (**`backlot-cli lint`**, **`backlot-cli audit`**, **`backlot-cli calibrate-mesh`**, **`backlot-cli physics-test --validate-body-profile`**, **`backlot-cli package`**) and mirror it in the companion repo with a `body-lint` validator checking OBody preset schemas, bone names, safe clamp bounds, and `.bmesh` morph vertex-count parity (complementing `tools/blender/test_backlot_body_kit.py`).
- **Clamp & Alignment Telemetry:** Emit structured warnings whenever a preset or animation clip hits the `±40.0 mm` / `±0.21 rad` `PreIkAlignmentHint` ceiling or exceeds a `30°` base spline bend, reporting the exact actor/scene/node ID so authors can fix offsets immediately.
- **Graceful Degradation:** Backlot animation packs must play cleanly when the Body Framework is absent (falling back to 4-tier `BodyProfileRegistry` defaults), and Body Framework presets/distribution must run cleanly in the open world when no Backlot scene is active.

### 6.3 Developer-Friendly Canonical Reference Rig Strategy (Aligned With `tools/blender/`)

A programmer does **not** need to hand-sculpt anatomy or manually weight-paint a character to bootstrap or test the companion framework:

1. **Primary Backlot Studio Base Meshes (`tools/blender/build_studio_custom_bodies.py`):** Use Backlot's existing pipeline built on **Blender Studio's CC0 Human Base Meshes Bundle (`v1.4.1`)** (cached under `.cache/assets/human-base-meshes/`, `Multires` Level 1, ~43k quads + eyeballs, clean T-pose via 3-island harmonic diffusion) and `tools/blender/backlot_body_kit.py` (pure-Python CI mannequin). *(Third-party companion authors who want additional face/age slider variety during external prototyping may optionally generate proxy meshes with MPFB2, provided they conform to `docs/BLENDER_RIG_SPEC.md`, `rage9_biped_v1`, `z_up_rh` `-Y` forward, and the `SEPTUM_MIN_REST_MM` / `SEPTUM_MIN_DILATED_MM` contract.)*
2. **Scripted Rig Extensions via Blender Python (`bpy`):** Keep all rig setup reproducible in `bpy`: align to `rage9_biped_v1` (`SKEL_Pelvis`, `SKEL_Spine0–3`, etc.), spawn `TIER1_HELPER_BONE_SPEC` extension bones (`AUX_chest_*`, `AUX_glute_*`, `AUX_belly_*`, `AUX_pelvis_*`, `AUX_genital_01..03`), place `SOCKET_<name>` empties and `DepthWaypoint`s, and export `.bmesh` v1, `.bsdf` v1, `body_profile.toml`, and companion `presets/*.toml` sidecars automatically.
3. **Iterate on Proxy/Studio Meshes First, Swap Final Art Later:** Validate the Rust solver, `RuntimeHost<MockBridge>` test suite, and RDR2 probe against the scripted base rig; high-detail custom nude sculpts and corrective PSD shapes can target the locked bone/socket/`MORPH_CHANNELS` contract independently.

### 6.4 Named & Story NPC Support (Preserving Vanilla Faces)

Most RAGE named/story NPCs keep `head_000` in a separate drawable slot from `uppr_` and `lowr_` so Rockstar can swap outfits across missions. Align the companion's per-character overrides with Backlot's existing `BodySwapPreservationPolicy` (`crates/backlot-stage/src/body_swap.rs`) and `npc_graft` (`crates/backlot-stage/src/npc_graft.rs`):

- **Per-Character Overrides (`overrides/<npc_id>.toml`):** Exclude named/story NPCs from random OBody distribution (`excluded_ped_model_hashes` / `allow_unique_story_peds = false`) and assign explicit override profiles setting `preserve_head = true`, `preserve_hair = true`, `preserve_face_features = true`, and `preserve_voice = true`—applying body shapes and clothed-to-nude swaps strictly from the neck down.
- **Neck-Seam Geometry & Normal Matching:** Align the nude torso's top border loop to RAGE's standard neck ring and expose per-NPC `neck_radius` / `neck_height` collar adjustments on `SKEL_Neck_1`. For primary story characters, copy vanilla neck boundary vertex positions and **vertex normals** via a Blender `bpy` step so dynamic lighting crosses the seam smoothly.
- **Automatic Skin-Tone & Sheen Blending:** Sample average RGB and roughness along the lower edge of the story NPC's vanilla `head_000` texture (`preserve_skin_tone = true` / `PedNativeSkinShaderBinding`) into their override `.toml` as a body tint/roughness offset, paired with a subtle top-of-neck material gradient.
- **Merged Head+Torso Fallback:** For any rare minor NPC shipped as a single merged mesh, split cleanly along the neck edge loop in Blender—retaining the untouched vanilla head as `head_000`—and bind the parametric body below the seam.

### 6.5 Orthogonal Regional Proportions (Arbitrary Permutations)

Macro `body_type` weights (`pear`, `hourglass`, `ectomorph`, etc.) serve only as a **base silhouette prior**, never as rigid locked presets. Every major anatomical region must remain an **independent orthogonal channel (`0.0..=1.0`)** in `AppearanceProfile`:

- **Independent Channels:** `breast_volume`, `breast_sag`, `glute_volume`, `hip_width`, `thigh_thickness`, `waist_width`, `belly_fullness`, `shoulder_width`, `muscle_mass`, and `age_norm`.
- **Unrestricted Permutations:** Because regional bone adjustments, helper weights, and morph targets do not overwrite one another, any combination (e.g., petite chest + large glutes, large chest + large glutes, slim waist + wide hips, athletic upper body + fuller lower body) composes cleanly at runtime.
- **Coupled Physics & Surface Offsets:** Each region independently updates its corresponding directional `AppearanceSurfaceDesc` fields (`chest_anterior_mm`, `belly_anterior_mm`, `hip_width_mm`, `pelvis_posterior_mm`) and spring-mass parameters—so a petite-chest / large-glute character automatically runs lighter chest springs alongside fuller glute dynamics and adjusted rear-pelvis IK clearance.
- **Controlled Distributor Jitter:** OBody distribution rules may apply bounded per-region variance around a preset (e.g., `breast_volume_jitter = ±0.20`, `glute_volume_jitter = ±0.25`) to generate wide NPC diversity from a compact preset library.

### 6.6 Native-Mirror Mode & Dual-Mode Crowd Strategy

To take full advantage of GTA VI's native crowd diversity without wasting frame time on unvisited background NPCs, the Body Framework supports **two complementary operating modes** that both resolve into the exact same `AppearanceProfile` -> `AppearanceSurfaceDesc` pipeline:

- **Native-Mirror Mode (Default for Ambient Crowds):** Leave RAGE's natively spawned NPCs completely untouched while clothed. Only when an NPC strips or enters a Backlot scene does the framework swap in the parametric nude mesh—fitted 1:1 to whatever RAGE originally generated—and activate extended breast/anatomy micro-solvers.
  - **Do *not* shrink-wrap meshes via live GPU VRAM readbacks:** Reading back live GPU vertex buffers stalls the render pipeline, breaks morph target vertex order, and produces distorted shapes on clothed peds wearing coats, hoodies, or loose garments. (Matches Backlot's `VS3` `npc_graft::inspect_npc_surface_from_staged_mesh`, which inspects staged CPU mesh buffers at `BacklotFiDevice` stream-in instead.)
  - **Offline Archetype Lookup Table:** Fit `AppearanceProfile` sliders once in Blender against each native RAGE base crowd archetype and ship a compact lookup table (`AnatomyIdentityKey` / `ped_model_hash -> base AppearanceProfile`).
  - **Runtime Telemetry Capture (<0.1 ms):** On strip or scene entry, read the ped's live `SkeletonMetrics` / `crSkeleton` bone lengths (height, shoulder/pelvis span, posture), native `crExpressions` weight/build floats, and `head_000` skin-tone/roughness values (`PedNativeSkinShaderBinding`) so the fitted nude body matches the native NPC seamlessly from the neck down.
- **OBody Override Mode (Optional — Player & Custom Crowds):** Enables full player customization, per-NPC hotkey cycling, and contextual OBody preset distribution whenever the user wants body diversity beyond Rockstar's built-in crowd pool.
