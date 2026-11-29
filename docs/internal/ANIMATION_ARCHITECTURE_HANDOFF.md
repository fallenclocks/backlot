# Backlot Animation & Complex Contact Architecture Handoff

> **Status:** Research & Architectural Blueprint (Ready for Phased Implementation)  
> **Scope:** Next-generation procedural animation, dynamic transitions, complex mesh/anatomical collisions, and clothing interactions for **Backlot** targeting **RDR2 (RAGE 8)** and **GTA VI (RAGE 9)** via direct `crSkeleton` memory hooking.  
> **Design Principle:** Build **neutral, mathematically unified primitives** in `backlot-stage` / `backlot-bridge` so the exact same engine subsystems power dynamic melee/grappling, prop & world interactions, clothing physics, and third-party NSFW frameworks built on top of Backlot.

---

## 1. Current Baseline & Why We Are Upgrading

Backlot already has a strong Stage 7–10C foundation:
- **Binary `.bclip` Pipeline (`crates/backlot-stage/src/bclip.rs`):** 256-bone rotation-only chain tracks + pelvis/root translation + root motion + markers.
- **Layered FK & Two-Bone Limb IK (`crates/backlot-stage/src/pose_eval.rs`, `ik.rs`):** Analytic Law-of-Cosines Two-Bone IK with `0.995` soft-stretch clamping, pole hints, and regional surface clearance (`SkeletonMetrics`).
- **16-Part Body Proxy Volumes (`crates/backlot-stage/src/body_proxy.rs`):** 3 asymmetric torso ellipsoids (`pelvis`, `belly`, `chest`) + 13 limb/head capsules, `ExpectedContact` allowlists, and 2-iteration forearm/shin pole push-out.
- **Named Sockets & Generic Anchors (`crates/backlot-stage/src/manifest.rs`):** Cross-pack overridable `[sockets.<name>]` (`SocketSpec`) and `ContactAnchorKind::BoneToBone` supporting `surface_contact` vs. `allow_overlap`.

### The 5 Architectural Ceilings to Break Through
1. **Linear Cross-Fades & Posture BFS:** Switching between loops, combat branches, or interaction stages linearly causes limbs to swim through bodies and requires authoring many bridge clips.
2. **Limb-Only IK:** `evaluate_actor_rig_pose_with_layers` currently shifts `SKEL_Pelvis` rigidly and solves Two-Bone IK only for `LimbSlot` (hands/feet). Spine (`SKEL_Spine0..3`), clavicles, neck, and head cannot bend to satisfy contacts across height/proportion gaps.
3. **Point-Only Contacts (`SocketSpec` + `BoneToBone`):** A single point lock cannot express **sliding-axis / cavity / insertion / wrapping** contacts (e.g., anatomical insertion, oral contacts, weapon sheathing/impaling, grappling headlocks, hands inside pockets/clothing) where motion must slide freely along a bounded axis while staying radially centered.
4. **No Local Surface Geometry or Collision-Driven Deformation:** Rigid binary overlap checks (`Forbid` / `AllowOverlap`) ignore local anatomy curves (jaw, lips, cheeks, torso/pelvic contours) and cannot drive reactive jaw opening, cheek/soft-tissue displacement, or velocity-based secondary jiggle/recoil.
5. **Binary Clothing Swaps (`WearableFlags` / `SwapVariation`):** Raw drawable swaps lack semantic garment states (`Worn → Open → Displaced → Removed`), garment interaction sockets, clothing thickness padding, and cross-actor cloth collision coupling.

---

## 2. Core Strategy: What Fits Memory-Hooked RAGE 8 / RAGE 9

- **Do NOT replace RAGE's native locomotion with full-body Motion Matching.** RAGE 8 (RDR2) and RAGE 9 (GTA VI, per Take-Two patent `US11620781B1`) already have industry-leading locomotion + Euphoria (`NM`).
- **DO adopt a 6-stage Hybrid Procedural Pipeline** running synchronously on the hooked post-animation / pre-render `crSkeleton` write pass (`< 0.3 ms` budget per active scene):
  1. **Mini Motion Matching (Transition Phase Search)** + **Critically Damped Spring Inertialization** for zero-pop entry, stage switching, and exit.
  2. **Multi-Chain Full-Body IK** (Spine + Clavicle + Neck/Head + Limb IK) with anatomical swing-twist limits and 6-DoF socket effectors.
  3. **Typed Contact Geometry (`Point`, `Corridor`, `Chain`, `SurfacePatch`)** + **Sliding-Axis Rail Solver** for bounded insertion, grappling, and prop contacts.
  4. **Hierarchical Local Collision (Analytical Proxies + Optional Pre-Baked Local SDF Grids)** — smooth, O(1) CPU-side surface distance/normals without GPU vertex-buffer readbacks or expensive triangle-triangle FEM.
  5. **Contact-Driven Reactive Deformations (`[[contact_drivers]]`)** + **Second-Order Spring Bones** + **Phase-Warped Intensity**.
  6. **3-Tier Clothing Interaction Layer** (Semantic Garment State Graph + Thickness Padding + Cross-Actor Cloth Collider Injection).

### Target Per-Frame Execution Pipeline

```mermaid
flowchart TD
    A["1. Read Live RAGE crSkeleton Pose<br/>(WorldSnapshot + Actor Velocities)"] --> B["2. Pose-Matched Clip Sampling<br/>(.bclip + Phase Warp + Additive Layers)"]
    B --> C["3. Spring Inertialization<br/>(Decay Residual Pos/Rot/Vel Offset)"]
    C --> D["4. Multi-Chain & Corridor Contact Solve<br/>(3–5 Iterations: Pelvis/Spine/Neck + Sliding Rails + 2-Bone Limb IK)"]
    D --> E["5. Hierarchical Collision & Yielding<br/>(16-Part Proxies + Local SDFs + Bidirectional Soft-Tissue Push + World Raycasts)"]
    E --> F["6. Reactive Drivers & Secondary Dynamics<br/>(Contact Telemetry -> Jaw/Cheek/Squish Bones + Spring Bones + Gaze)"]
    F --> G["7. Cloth & Physics Coupling<br/>(Garment State Swaps, Partner Cloth Colliders, Euphoria Stiffness / Vel Handoff)"]
    G --> H["8. Write Final Local/Model Matrices<br/>to RAGE crSkeleton Buffer"]
```

---

## 3. Detailed Subsystem Specifications

### Subsystem A: Spring Inertialization & Pose-Feature Transition Matching

**New modules:** `crates/backlot-stage/src/inertialize.rs`, `crates/backlot-stage/src/pose_match.rs`

#### A.1 Critically Damped Spring Inertialization
When an actor enters a scene from live RAGE gameplay, switches nodes (`A → B`), swaps roles, or aborts back to RAGE:
- Capture per-bone pose discontinuity once at the transition tick:
  - `pos_offset = prev_pos - new_pos`, `pos_vel = prev_pos_vel - new_pos_vel`
  - `rot_offset = prev_rot * new_rot.inverse()` (converted to shortest-arc axis-angle / rotation vector `Vec3`), `ang_vel = prev_ang_vel - new_ang_vel`
- Decay both offsets every tick using an analytic critically damped spring (`damper_exact`, parameterized solely by `half_life_sec`, default `0.15s`, configurable per edge/node).
- **Benefits:** Zero double-clip evaluation cost, smooth interruption from *any* arbitrary frame (combat parries, grapple reversals, sudden stage switches), and exact tracked bone velocities ready for Euphoria ragdoll handoff.

#### A.2 Pose-Feature Phase Matcher ("Mini Motion Matching")
For looping or multi-branch nodes (combat combos, grappling holds, rhythmic NSFW stages):
- Precompute a lightweight `PoseFeature` array (30 Hz) when loading each `.bclip` in `BclipLibrary`:
  - Pelvis height & local velocity (3 floats)
  - Left/Right hand, Left/Right foot, and Head positions + velocities in pelvis-local space (30 floats)
  - Normalized cycle phase `0.0..1.0` (1 float)
- On transition into a target node with `entry_match = "best_pose"` (or `"match_phase"`):
  - Scan candidate frames (or stride-2 coarse + local refine) minimizing weighted squared L2 feature distance against the actor's live skeleton pose.
  - Start the target clip at the winning timestamp and inertialize the tiny residual delta.
  - Completely eliminates jarring "jump to frame 0" snaps when transitioning between compatible animations.

---

### Subsystem B: Multi-Chain Full-Body IK & 6-DoF Socket Effectors

**Modified modules:** `crates/backlot-stage/src/ik.rs`, `crates/backlot-stage/src/pose_eval.rs`

Upgrade from limb-only Two-Bone IK to an iterative **Multi-Chain Constraint Pass** (3–5 iterations per tick):

1. **6-DoF Effector Targets (Any Bone or Socket):**
   - Extend `IkPinSpec` (or add generalized `[[scenes.nodes.effectors]]`) so the source effector is no longer restricted to `LimbSlot` — it can be any canonical/custom bone or `[sockets.<name>]` (e.g., `mouth_center`, `SKEL_Head`, `SKEL_Spine3`, `SKEL_Pelvis`, `SKEL_L_Hand`).
   - Each effector carries separate `position_weight: f32` and `orientation_weight: f32` (plus `align_mode: PositionOnly | AlignNormal | Full6DoF`).
2. **Spine + Clavicle + Neck/Head Redistribution Pass:**
   - Before solving arms/legs, run a damped FABRIK / CCD pass over:
     - **Upper Reach Chain:** `SKEL_Pelvis → SKEL_Spine0 → SKEL_Spine1 → SKEL_Spine2 → SKEL_Spine3 → (Clavicle)` distributing `20–35%` of over-reach error smoothly down the spine so reaching across a 5'0" vs. 6'5" height gap curves the back naturally instead of hyperextending arms.
     - **Head / Oral / Gaze Chain:** `SKEL_Spine1 → SKEL_Spine2 → SKEL_Spine3 → SKEL_Neck_1 → SKEL_Head` so mouth/head/chin contacts lock cleanly onto partner sockets without rigid whole-body levitation.
3. **Anatomical Swing-Twist Joint Limits:**
   - Decompose every local bone delta quaternion into `q = q_swing * q_twist` and clamp swing cone (`max_pitch_deg`, `max_yaw_deg`) and twist (`min_twist_deg..max_twist_deg`) per canonical bone (`SKEL_Spine0..3`, `SKEL_Neck_1`, `SKEL_Head`, elbows, knees).
   - Prevents grotesque neck twists, backward elbows, or spine folding during extreme proportion mismatches or aggressive alignment nudges.

---

### Subsystem C: Complex Mesh & Anatomical Collisions (Unified Geometry Model)

**Modified/new modules:** `crates/backlot-stage/src/manifest.rs`, `crates/backlot-stage/src/body_proxy.rs`, `crates/backlot-stage/src/corridor.rs`, `crates/backlot-stage/src/local_sdf.rs`

#### Why Not Real-Time Triangle-vs-Triangle Mesh Collision?
In RAGE, skinned character meshes live on the GPU and have 30k–100k+ triangles; reading them back to the CPU stalls the render pipeline, triangle edges cause normal jitter, and raw triangle collision cannot distinguish *forbidden clipping* from *intentional anatomical insertion or soft-tissue compression*.

Instead, solve complex contacts cleanly with **three composable layers**:

#### C.1 Typed Contact Geometry (`SocketKind` on `SocketSpec`)
Extend `[sockets.<name>]` backwards-compatibly (defaulting to `kind = "point"`):

```toml
# 1. Point socket (existing behavior — kisses, palm grips, impact points)
[sockets.chest_center]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.14, 0.02]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "chest"
kind = "point"

# 2. Corridor / Channel socket (insertion axes, oral cavity, holsters, sheaths, pockets)
[sockets.oral_cavity]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.095, -0.038]
rotation_deg = [0.0, 0.0, 0.0]   # defines local +Y inward entry axis & up vector
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.028
max_depth_m = 0.14
curve_bend_deg = [12.0, 0.0]     # optional smooth internal bend (e.g., throat curve)

# 3. Articulated Probe / Chain socket (anatomical bone chains, fingers, tongues, blades)
[sockets.pelvic_probe]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.08, -0.04]
proxy_part = "pelvis"
kind = "chain"
chain_bones = ["GEN_Base", "GEN_Mid", "GEN_Tip"]   # mapped by body-override packs
segment_radii_m = [0.020, 0.019, 0.016]
max_bend_per_joint_deg = 22.0

# 4. Deformable Surface Patch (soft tissue regions, neck for chokeholds, torso/glutes)
[sockets.upper_chest_soft]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.13, 0.0]
proxy_part = "chest"
kind = "surface_patch"
patch_radii_m = [0.11, 0.06, 0.09]
compliance = 0.75                 # 0.0 = rigid bone, 1.0 = high soft-tissue yield
max_squish_mm = 28.0
```

> **Cross-Pack Body Compatibility:** Because `[sockets.<name>]` already supports cross-pack overrides (`E0203`), **animation packs never hardcode custom body bones**. Animation packs reference canonical semantic socket names (e.g., `framework:oral_cavity`, `framework:pelvic_corridor`, `framework:pelvic_probe`, `framework:neck_grip`), while third-party body/anatomy mods ship a tiny **socket-override pack** supplying their exact `chain_bones`, `offset_local`, `entry_radius_m`, and `max_depth_m`.

#### C.2 The Sliding-Axis Corridor Solver (`corridor.rs`)
Add `ContactAnchorKind::CorridorAlign` (alongside `BoneToBone`) for any `Probe/Point ↔ Corridor` pairing (oral, vaginal, anal, sword impale/sheath, hand-in-pocket):

1. **Frame Projection:** Transform the probe's base and tip into the receiving corridor's local space (entry at `0`, inward axis along `+Y`, radial plane `X/Z`).
2. **Lateral Centering (2 DoF):** Compute radial offset `(dx, dz)` from the corridor centerline. Apply weighted correction through the **Multi-Chain IK Solver** (pelvis/spine/neck) so the probe stays centered within `entry_radius_m` regardless of actor height/build differences.
3. **Angular Cone Alignment (2 DoF):** Clamp the angle between the probe's axis and the corridor's `axis_dir` to an ergonomic cone (`max_cone_deg`), smoothly distributing angular correction across both actors' pelvis/spine/neck according to role `yield_weight`.
4. **Bounded Axial Slide (1 DoF):** Allow the `.bclip`'s natural thrust/stroke/insertion motion to slide freely along the corridor axis, **clamping penetration depth strictly to `[min_depth_m, max_depth_m]`** (accounting for partner build/anatomy length) so aggressive tempo scaling or mismatched proportions never clip through the back of a head or hip!
5. **Multi-Bone Chain Conformance:** For `kind = "chain"` probes, project each joint `(Base → Mid → Tip)` along the corridor's internal spline (`curve_bend_deg`) clamped by `max_bend_per_joint_deg`. If the probe is external (before entry, `depth < 0`), fall back smoothly to spring-bone physics.
6. **Emit Live Contact Telemetry:** Output a deterministic `CorridorContactTelemetry` struct every tick:
   ```rust
   pub struct CorridorContactTelemetry {
       pub depth_m: f32,           // < 0 approaching, >= 0 engaged
       pub normalized_depth: f32,  // depth_m / max_depth_m (0.0..1.0)
       pub radial_offset_m: [f32; 2], // [lateral_x, vertical_z] wall pressure
       pub radial_strain: f32,     // probe_radius / entry_radius ratio
       pub axial_velocity_mps: f32,// signed stroke/insertion speed
       pub entry_contact: bool,
   }
   ```

#### C.3 Pre-Baked Local SDF Grids for Complex Meshes (`local_sdf.rs`)
For regions where coarse ellipsoids/capsules aren't accurate enough (face/jaw/lips, pelvic/glute contour, muscular shoulders, intricate furniture props, or custom modded body meshes):
- **Offline Export from Blender (`backlot_export.py`):** Add an optional 1-click **"Bake Local SDF"** step that samples a tiny bone-local 3D signed-distance grid (e.g., `16 × 16 × 16` `i8` quantized to `1 mm` = **4 KB per region!**) around a selected mesh region (`SKEL_Head`, `SKEL_Pelvis`, `SKEL_Spine3`, or a prop) and embeds it in a `.bsdf` sidecar referenced by a body-override pack.
- **Runtime Evaluation (O(1) Trilinear Lookup):**
  - Transform any query point (hand, finger tip, knee, forearm, probe segment) into the bone's local grid space.
  - One trilinear lookup gives exact **signed distance (`< 0` inside mesh, `> 0` outside)** and finite-difference **smooth surface normal** in ~30 nanoseconds—with zero triangle-edge jitter and zero GPU readback!
  - Combine with **Analytical `ActorBodyVolume`** as Tier 1 broad-phase: if a pair's bounding capsules overlap, refine with Tier 2 Local SDF when present, otherwise use the existing ellipsoid/capsule math.
- **Bidirectional Soft-Tissue Yielding:** When two volumes penetrate beyond `max_squish_mm`, split the push-out impulse across both actors inversely proportional to their regional `compliance` / mass (and feed world/furniture raycasts into the same solver so backs stay flush against walls and knees stay on top of beds/hoods).

---

### Subsystem D: Contact-Driven Reactive Deformations & Secondary Dynamics

**New module:** `crates/backlot-stage/src/spring_bones.rs` + driver evaluator in `pose_eval.rs`

Realism in close-body interactions comes from **how the receiving body visibly reacts to contact**. Because Backlot already computes exact `CorridorContactTelemetry` and `VolumePairContact` every tick and writes directly to `crSkeleton`, we can drive reactive deformations declaratively with zero custom shaders:

#### D.1 Declarative Contact Drivers (`[[contact_drivers]]`)
Map live contact telemetry (depth, radial offset, squish depth, impact velocity) through smooth response curves onto bone offsets, facial bones, or blend-shape/expression weights:

```toml
# Example 1: Automatic jaw opening & cheek bulge driven by oral corridor telemetry
[[contact_drivers]]
id = "oral_jaw_and_cheek"
source_socket = "framework:oral_cavity"
inputs = ["depth_m", "radial_strain", "radial_offset_x", "radial_offset_z"]
# Drives FACIAL_jaw pitch open proportional to probe radius when depth > -0.02m,
# and pushes FACIAL_L_Cheek / FACIAL_R_Cheek outward proportional to lateral wall pressure.
targets = [
  { bone = "FACIAL_jaw", channel = "rot_x_deg", curve = [[-0.02, 0.0], [0.01, 24.0], [0.10, 32.0]], scale_by = "radial_strain" },
  { bone = "FACIAL_L_Cheek", channel = "pos_x_mm", source = "radial_offset_x_pos", gain = 0.85, clamp = [0.0, 14.0] },
  { bone = "FACIAL_R_Cheek", channel = "pos_x_mm", source = "radial_offset_x_neg", gain = 0.85, clamp = [0.0, 14.0] },
]

# Example 2: Soft-tissue compression & recoil (works for chest/thigh/glute grab OR melee gut punch)
[[contact_drivers]]
id = "torso_impact_recoil"
source_part = "belly"
inputs = ["penetration_mm", "impact_velocity_mps"]
targets = [
  { bone = "SKEL_Spine1", channel = "rot_x_deg", gain = 0.45, clamp = [0.0, 18.0], spring_freq_hz = 4.5, damping = 0.65 }
]
```

#### D.2 Second-Order Spring Bones (`spring_bones.rs`)
A lightweight, framerate-independent **second-order dynamics solver** (`f` natural frequency, `ζ` damping ratio, `r` initial response) applied to any tagged secondary bones:
- **Combat & World:** Head/neck snapback on strikes, weapon sway, torso recoil when shoved against walls.
- **Anatomical & Soft Tissue:** Breast/glute/belly/anatomical secondary bones (`MH_*` or custom modded rig bones) automatically react to parent pelvis/chest acceleration and collision impulses—with zero hand-keyframing!
- **Auto-Damped Breathing & Micro-Motion:** Procedural additive `SKEL_Spine2`/`SKEL_Spine3` chest expansion and subtle weight shifts scaled continuously by `actor-sim` `stamina` / `stress` / `engagement` meters.

#### D.3 Non-Linear Phase Warping
Extend `set_scene_playback_rate` with an optional **Phase Warp Profile** (`linear`, `snap_apex`, `heavy_impact`, `beat_synced`):
- Remaps normalized cycle time `u ∈ [0, 1)` through a smooth monotonic easing curve `u' = warp(u, intensity)` so rhythmic strokes, martial-arts combos, or dance beats accelerate naturally into contact and linger organically at turnaround points—turning 1 authored clip into a full continuum of intensities.

---

### Subsystem E: 3-Tier Clothing Interaction Architecture

RAGE characters wear segmented component drawables (`uppr`, `lowr`, `jbib`, `accs`, etc.) + `charCloth` / `PH_*` physics chains, not tearable cloth meshes. Support rich clothing interactions cleanly across three tiers:

1. **Tier 1 — Semantic Garment State Graph (above `WearableFlags`):**
   - Introduce `GarmentSlot` (`Hat`, `Eyewear`, `Mask`, `Outerwear`, `Top`, `UnderTop`, `Bottom`, `UnderBottom`, `Footwear`, `Gloves`, `Accessory`) and `GarmentState` (`Worn`, `Open`, `Displaced`, `Removed`).
   - Clothing/wardrobe packs register declarative state-transition tables mapping `(model_hash, slot, drawable_id)` → target `(drawable_id, texture_id, thickness_mm, exposes_flags)` for `Open` / `Displaced` / `Removed`.
   - Plugins simply call `host.set_garment_state(actor, "bottom", "displaced")` (automatically snapshotted and restored on scene exit/abort via `LeaseScope::Appearance`, and synchronized with `WearableFlags` + `PoliceBoloSnapshot`).
2. **Tier 2 — Garment Interaction Sockets & Volume Thickness Padding:**
   - Standardize garment anchor sockets (`garment:collar`, `garment:zipper`, `garment:waistband_front`, `garment:waistband_back`, `garment:hem`) derived from `SkeletonMetrics` + active garment metadata.
   - Add active `garment_thickness_mm` directly into `ActorBodyVolume` radii so hands rest *on* a heavy RDR2 coat instead of sinking into the torso.
   - Support choreographed undressing/adjusting: IK pin hand → garment socket → trigger `Open`/`Displaced`/`Removed` state swap at peak pull velocity (masked by hand occlusion) → optional dropped-garment prop spawn.
3. **Tier 3 — Cross-Actor Cloth Collision Injection (Memory-Hook Layer):**
   - Preserve RAGE's native `charCloth` / `PH_*` updates (`preserve_cloth_hair = true`).
   - During active multi-actor scenes, inject the partner actor's active hand/forearm/thigh capsules (from `ActorBodyVolume`) as temporary collision capsules into the target actor's RAGE cloth solver (or apply localized cloth-bone deflection impulses in `crSkeleton`) so skirts, coats, jackets, and long hair physically part and drape around the partner's limbs instead of clipping through.

---

### Subsystem F: Memory-Hooking Integration Contract (`rdr2_testbed` → GTA VI RAGE 9)

Keep 100% of Subsystems A–E **pure engine-agnostic Rust** in `crates/backlot-stage`, tested headlessly on macOS via `MockBridge`, `backlot-cli audit`, and 3D Live Studio. Keep the Windows `x86_64` memory-hooking layer strictly behind `backlot-native` + `GameBridge`:

| Hook Point (RAGE 8 / RAGE 9) | Direction | Purpose |
| :--- | :--- | :--- |
| **Pre-Tick / Post-Anim `crSkeleton` Update** | Read + Write | Read live bone local/object matrices into `WorldSnapshot.bones`; write Backlot's final inertialized + IK + spring-bone pose back into `crSkeleton` before skinning matrix upload. |
| **Euphoria / NaturalMotion (`NM`) Blend Hook** | Write | Pass per-bone stiffness weights (`0.0..1.0`) and inertializer bone velocities (`linear_vel`, `angular_vel`) on impacts or emergency scene aborts. |
| **Cloth Collider / `charCloth` Update Hook** | Write *(Optional Tier 2)* | Append partner `ActorBodyVolume` hand/limb capsules during active scenes for live cloth/skirt/coat parting. |
| **Appearance / Drawable Component Manager** | Read + Write | Query worn drawable IDs for `GarmentState` lookup and `thickness_mm`; execute atomic `GarmentState` swaps with snapshot/restore. |

> **Important RAGE Invariant:** Never skip RAGE's object-matrix rebuild (`crSkeleton::Update` / parent-to-child propagation) after writing local bone transforms, and always preserve unmasked physics/cloth/hair bones (`PH_*`, `MH_*` not explicitly driven by `spring_bones.rs` or `[[contact_drivers]]`) so RAGE's native cloth and hair stay alive.

---

## 4. Phased Implementation Plan (For Handoff Execution)

Each phase is independently testable via `cargo test --workspace`, `backlot-cli audit`, and Live Studio **before** touching Windows game offsets:

| Phase | Deliverables | Key Files | Verification Gate |
| :--- | :--- | :--- | :--- |
| **Phase 1: Smooth Transitions** | Critically damped spring inertializer (`inertialize.rs`) + `.bclip` pose-feature extractor & transition phase matcher (`pose_match.rs`) wired into `SceneRunner`. | `backlot-stage/src/{inertialize,pose_match,runner}.rs`, `manifest.rs` | Zero-pop pose discontinuity tests across arbitrary mid-clip switches; deterministic trace replay passes. |
| **Phase 2: Multi-Chain Full-Body IK** | 6-DoF socket/bone effectors, iterative Spine + Clavicle + Neck/Head FABRIK/CCD pass with swing-twist joint limits, and bidirectional role yield weights. | `backlot-stage/src/{ik,pose_eval}.rs` | `backlot-cli audit` 5-build (5'0" ↔ 6'5") head-to-pelvis, chest-to-chest, and grapple stress matrix with `< 5 mm` target error and `0` joint-limit/pole violations. |
| **Phase 3: Typed Sockets, Corridors & Local SDFs** | `SocketKind` (`Point`, `Corridor`, `Chain`, `SurfacePatch`), `CorridorAlign` sliding-axis rail solver + `CorridorContactTelemetry`, `.bsdf` quantized local SDF loader/evaluator + Blender "Bake Local SDF" operator. | `backlot-stage/src/{manifest,body_proxy,corridor,local_sdf}.rs`, `tools/blender/backlot_export.py` | Headless corridor insertion/stroke tests verifying depth clamping (`[min, max]`), radial centering, chain spline conformance, and 4 KB `.bsdf` round-trip accuracy. |
| **Phase 4: Reactive Drivers, Spring Bones & Phase Warp** | Declarative `[[contact_drivers]]` evaluator (jaw/cheek/squish/recoil curves), second-order `spring_bones.rs`, and non-linear phase warping exposed to Lua/C-ABI SDK. | `backlot-stage/src/{spring_bones,pose_eval,manifest}.rs`, `backlot-sdk` | Unit tests verifying jaw/cheek/squish outputs from `CorridorContactTelemetry`, framerate-independent spring stability (30/60/120 Hz), and Live Studio visualization. |
| **Phase 5: Semantic Garment System & RDR2 Hook Validation** | `GarmentSlot`/`GarmentState` registry + thickness padding in `ActorBodyVolume` + garment sockets + Lua/C-ABI `set_garment_state`; live `crSkeleton` read/write + Euphoria handoff validation on `rdr2_testbed` (Windows). | `backlot-stage`, `backlot-bridge`, `backlot-sdk`, `backlot-native`, `backlot-asi` | Full headless garment snapshot/restore tests + live RDR2 inject → `.bclip` + corridor IK + inertializer + spring-bone verification loop. |

---

## 5. Open Design Decisions for the Implementation Chat

1. **`.bclip` v1 vs. v2:** Pose features for `pose_match.rs` can be computed lazily on load in RAM (zero `.bclip` format break) or optionally cached in a `.bclip` v2 section later. Recommend **compute-on-load first** to keep `.bclip` v1 100% backwards-compatible.
2. **`.bsdf` Resolution Default:** Recommend `16 × 16 × 16` `i8` (`4 KB`) per body region with `1 mm` precision (covers a `25.6 cm` cube around head/pelvis/chest); bump to `24³` (`13.8 KB`) only if furniture/large-prop SDFs need wider bounds.
3. **Lua Exposure for Custom Drivers:** Decide whether third-party NSFW/combat plugins can also subscribe to `CorridorContactTelemetry` / `VolumePairContact` via `host.get_contact_telemetry(scene, socket_id)` in `OnTickSim` (useful for dynamic audio moans/impact SFX, stamina drain, and arousal/poise meters). **Strongly recommended** — very cheap to expose since `backlot-stage` already computes it every tick.

---

## 6. Creator Exposure, Far-Actor Rendezvous & Core vs. Plugin Boundaries

### 6.1 How Each Persona Uses These Systems (Zero Math Leakage)

| Persona | Tooling Surface | What They Author / Call | What Backlot Handles Automatically |
| :--- | :--- | :--- | :--- |
| **Animators** | Blender N-Panel (`backlot_export.py`) + `manifest.toml` | Places `SOCKET_*` empties (dropdown: `Point`, `Corridor`, `Chain`, `SurfacePatch`), `CorridorAlign` / `BoneToBone` anchors, `IKPIN_*` curves, and `kf:garment_state:...` timeline markers. | Inertialized transitions (`half_life = 0.15s`), pose-matched entry phase, spine/neck IK redistribution, swing-twist joint limits, depth clamping, and default reactive drivers. |
| **Body & Wardrobe Pack Authors** | Data-only override pack (`manifest.toml` + optional `.bsdf`) | Maps custom body rig bone chains, socket offsets/radii, 1-click Blender `Bake Local SDF` (`.bsdf`), `[[contact_drivers]]`, `[[spring_bones]]`, and `[garment_states.*]` drawable transitions. | Cross-pack resolution so *every* animation pack and gameplay plugin automatically adapts to custom bodies and outfits without re-authoring clips. |
| **Mod / Framework Developers** | Lua 5.4 (`host.*`) & C-ABI (Rust / C++ / C#) | Calls intent-level APIs: `trigger_scene`, `jump_to_node(..., { match_mode = "best_pose" })`, `set_scene_phase_warp`, `get_contact_telemetry`, `set_garment_state`, `snapshot/restore_appearance`, `set_spring_bone_scale`. | Raw quaternion math, FABRIK/CCD iterations, corridor spline math, SDF lookups, `crSkeleton` memory writes, and lease conflict arbitration. |

### 6.2 Handling Actors Far Apart (3-Stage Rendezvous Pipeline)

Backlot should **not** drive long-distance walking with `.bclip`. Instead, pair RAGE's native locomotion with Backlot's capture/warping bridge:

```mermaid
flowchart LR
    S1["Stage 1: Far (> ~1.5 m)<br/>RAGE Native Locomotion<br/>(Navmesh, Stairs, Obstacles, Pre-Stream)"] --> S2["Stage 2: Capture Zone (~0.5–1.5 m)<br/>Motion Warping + Pose-Matched Entry<br/>+ Spring Inertialization (0.25–0.45 s)"]
    S2 --> S3["Stage 3: Active Scene<br/>Corridor / Multi-Chain IK<br/>+ Reactive Drivers & Cloth Coupling"]
    S3 --> S4["Clean Exit / Abort<br/>Inertialize Back to RAGE<br/>or Velocity Handoff to Euphoria"]
```

1. **Stage 1 — Far Distance (`ScenePhase::Approaching`):**
   - Delegate pathfinding and movement 100% to RAGE native locomotion (`NavigateToAnchor`) toward a reserved meeting anchor (a nearby furniture/wall anchor, stationary partner, or dynamic midpoint).
   - Refresh target coordinates at `4–5 Hz` if the target actor is moving (e.g., combat grapple or pursuit) while pre-streaming `.bclip`/`.ycd` assets in parallel.
   - If RAGE pathfinding stalls beyond `timeout_sec` (blocked door/navmesh), fire `on_approach_failed(ev)` so the calling plugin decides whether to cancel, pick an alternate anchor, or opt into a fade-and-warp fallback.
2. **Stage 2 — Capture Zone (`compute_pair_capture_radius_m`):**
   - Once inside capture distance, Backlot takes over without snapping: **Root Motion Warping** spreads the remaining `(dx, dy, dz, dyaw)` alignment delta over the first `0.25–0.45 s` of the intro node while Foot IK keeps feet grounded, and the **Spring Inertializer** melts RAGE's final live frame seamlessly into the `.bclip`.
3. **Stage 3 — Active Scene & Exit:**
   - Full Corridor/Multi-Chain IK runs; on exit, inertialization smoothly hands control back to RAGE (or forwards tracked bone velocities to Euphoria on combat/shove aborts).

### 6.3 Clothing Removal & Complex Wardrobe Logic: Core vs. Built-On-Top Mod

Keep **Backlot Core** strictly neutral and data-driven, while letting plugins own gameplay rules and choreography:

- **Belongs in Backlot Core (Primitives):**
  - Semantic `GarmentSlot` / `GarmentState` (`Worn`, `Open`, `Displaced`, `Removed`) registry & lookup, `garment_thickness_mm` padding into `ActorBodyVolume`, standard garment sockets (`garment:collar`, `garment:waistband`, `garment:hem`), `LeaseScope::Appearance` with automatic `snapshot_appearance` / `restore_appearance`, `kf:garment_state:...` timeline keyframe execution, `on_garment_state_changed(ev)`, and cross-actor `charCloth` collision capsule injection.
- **Belongs in Community Data Packs (Zero Code):**
  - Game-specific and modded clothing tables mapping real RDR2 / GTA VI drawables to their `Open` / `Displaced` / `Removed` variants and `thickness_mm`. Shared across all mods.
- **Belongs in Plugins Built on Top (NSFW / Survival / Stealth / RP Frameworks):**
  - Deciding *when and why* garments change state, orchestrating multi-step choreographed undressing sequences (pin hand to `garment:waistband` → fire `set_garment_state(..., "removed")` at peak pull → `spawn_prop` for a dropped garment on the floor), tracking wetness/temperature/hygiene/arousal/privacy rules, or integrating disguise swaps with Police BOLO.

