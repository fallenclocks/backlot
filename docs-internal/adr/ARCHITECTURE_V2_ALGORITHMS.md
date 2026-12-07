# Architecture Decision Record: Backlot V2 Algorithms & Cross-Engine Contracts

- **Status:** Accepted (Phase 0 Lock — Epic #17)
- **Baseline Commit:** `aaf161c` (`main`)
- **Target Engines:** RDR2 (`RAGE 8`), GTA VI Day-1 (`RAGE 9`), Headless/Mock, Blender 5.3+

---

## 1. Core Architectural Mandate: Engine-Agnostic Brain vs. Thin Engine Adapter

All core algorithmic intelligence lives exclusively in `backlot-bridge` (semantic contracts) and `backlot-stage` (solvers):
- `RigCalibration`, `CalibratedBone`, `CalibratedPropSocket`, `SemanticLandmark`, `PropGeometry`
- `WorldPerceptionSnapshot`, `ActorTerrainPerception`, `WorldObstacle`, `PerceivedAffordance`, `PerceivedActorDimensions`

**Invariants:**
1. **Zero engine leakage in core crates or Blender tooling:** `crates/backlot-stage`, `crates/backlot-bridge`, and `tools/blender/*.py` contain **zero** RDR2 bone indices, RAGE 8 bone tag IDs, RDR2 model names, or hardcoded memory offsets/RVAs.
2. **GTA VI Day-1 Portability:** Porting to GTA VI (`RAGE 9`) requires only:
   - Exporting a live `rig_calibration.json` via `ExportRigCalibration` / `backlot-cli live export-rig-calibration`, and
   - Implementing the thin `GameBridge` + `WorldPerceptionProvider` native adapter for `RAGE 9`.
3. **Hard Binary/Safety Guardrails:** Zero hardcoded RVAs (AoB signature scanning + PE disassembly only), zero `ScriptHookRDR2.dll` dependency, and zero static `d3d12.dll` / `dxgi.dll` / `vulkan-1.dll` imports.

---

## 2. Unified Bijective Retargeting & Prop Basis Contract

### 2.1 Problem Statement
Prior to V2, `compute_live_tpose_retarget_frames` straightened A-pose limbs (`39.3 deg` shoulder droop, `28.5 deg` elbow bend) into virtual T-pose frames (`retarget_rest_local_rot`, `retarget_parent_rest_obj_rot`) for **writes**, while `sample_live_world_bones_fast` (**reads**) and `apply_live_six_dof_effectors` (**6-DoF solves**) stripped raw A-pose `rest_obj_rot`. That mismatch introduced a ~45 deg hand-orientation error (swinging a 19 cm prop lever arm by ~14 cm).

### 2.2 Bijective Transform Equations
Every `LiveRestBone` stores:
- `default_rot`, `rest_obj_rot`, `parent_rest_obj_rot` (raw engine rest pose), AND
- `retarget_rest_local_rot`, `retarget_parent_rest_obj_rot`, **`retarget_obj_rot`** (virtual canonical T-pose rest frame).

Let:
- $Q_{\text{align}} = \text{detect\_canon\_to\_rest\_obj\_rot}(p_L, p_R) \in \{I, R_z(\pm\pi/2), R_z(\pi)\}$
- $Q_{\text{rest\_to\_live}} = R_z(\pi) \cdot Q_{\text{align}}^{-1}$
- $Q_{\text{live\_retarget\_obj}}[i] = \text{norm}(Q_{\text{rest\_to\_live}} \cdot Q_{\text{virt\_obj}}[i])$

Then:
1. **Write (`crSkeleton::Update`):**
   $$Q_{\text{target\_local}}[i] = Q_{\text{virt\_parent\_obj}}[i]^{-1} \cdot \text{conj}_{Q_{\text{align}}}(\Delta_{\text{canon}}) \cdot Q_{\text{virt\_parent\_obj}}[i] \cdot Q_{\text{virt\_local}}[i]$$
   which produces live object orientation:
   $$Q_{\text{live\_obj}}[i] = \text{conj}_{R_z(\pi)}(\Delta_{\text{canon}}) \cdot Q_{\text{live\_retarget\_obj}}[i]$$
2. **Read (`sample_live_world_bones_fast`):**
   $$\Delta_{\text{rage}} = Q_{\text{live\_obj}}[i] \cdot Q_{\text{live\_retarget\_obj}}[i]^{-1}, \quad \Delta_{\text{canon}} = \text{conj}_{R_z(\pi)}(\Delta_{\text{rage}}), \quad Q_{\text{canon\_world}} = Q_{\text{canon\_root}} \cdot \Delta_{\text{canon}}$$
3. **6-DoF Inverse (`apply_live_six_dof_effectors`):**
   $$\Delta_{\text{canon}} = Q_{\text{canon\_root}}^{-1} \cdot Q_{\text{target\_canon\_world}}, \quad Q_{\text{target\_live\_obj}} = \text{conj}_{R_z(\pi)}(\Delta_{\text{canon}}) \cdot Q_{\text{live\_retarget\_obj}}[i]$$

Composition of Write $\to$ Read $\to$ 6-DoF Solve yields exact mathematical identity ($< 0.1\text{ mm}$ position error, $< 0.05^\circ$ orientation error) on both A-pose and T-pose rigs.

### 2.3 Prop Attachment Basis & Pivot Compensation
Prop attachments prefer Rockstar's palm prop-socket `PH_R_Hand` (`28422`) / `PH_L_Hand` (`60309`), falling back to `SKEL_{R,L}_Hand` if absent.
Given canonical offset $t_{\text{canon}}$ and rotation $R_{\text{canon}}$ (XYZ deg) plus measured `GET_MODEL_DIMENSIONS` `(min, max)` pivot $p_{\text{pivot}} = \frac{1}{2}(\text{min} + \text{max})$:
$$Q_{\text{canon\_to\_eng}}[B] = Q_{\text{live\_retarget\_obj}}[B]^{-1} \cdot R_z(\pi)$$
$$t_{\text{eng}} = Q_{\text{canon\_to\_eng}}[B] \cdot (t_{\text{canon}}) - Q_{\text{eng}} \cdot p_{\text{pivot}}$$
$$Q_{\text{eng}} = Q_{\text{canon\_to\_eng}}[B] \cdot Q_{\text{canon}} \quad (\text{converted to RAGE } YXZ \text{ order } 2)$$

### 2.4 Extended Canonical Finger & Socket Registry
`RAGE9_BIPED_V1_BONES` remains 22 core bones for strict backward compatibility.
`RAGE9_BIPED_V1_PROP_SOCKETS` adds `PH_L_Hand` (`60309`) and `PH_R_Hand` (`28422`).
`RAGE9_BIPED_V1_FINGER_BONES` adds all 38 canonical phalanx bones (`SKEL_{L,R}_Finger00..02`, `10..13`, `20..23`, `30..33`, `40..43`).
`RAGE9_BIPED_V1_EXTENDED_BONES` provides all 62 canonical IDs shared identically between Rust (`backlot-bridge`, `backlot-native`) and Python (`tools/blender/backlot_export.py`).

---

## 3. General Grasp Synthesis (`backlot-stage::grasp`)

### 3.1 Algorithm Selection (Real-Time Budget `< 0.05 ms/hand`)
| Candidate | Pros | Cons | Decision |
| --- | --- | --- | --- |
| Pure Eigengrasp / PCA Synergies | Biological realism, 2–3 DoF search space | Poor surface conformance on varying prop radii without residual solve | Prior only |
| Pure Analytic Contact-SDF Wrap | Exact collision clearance on arbitrary geometry | Can appear robotic without thumb opposition & ulnar taper | Refiner only |
| Neural / Large LUT Prior | Handles complex shapes | Heavy inference / brittle out-of-distribution generalization | Rejected |
| **Hybrid Synergy Prior + Analytic SDF Wrap** | **Natural posture + exact millimeter contact + `< 0.04 ms` CPU + zero ML assets** | Requires analytic SDF approximation of `PropGeometry` | **Selected** |

### 3.2 Synthesis Pipeline
1. **Palm Placement (`PH_{R,L}_Hand` frame):** Compute palm contact offset and prop orientation for each `GraspArchetype` (`CylinderWrap`, `PinchNeck`, `HandleGrip`, `PalmCup`) directly from `PropGeometry` (`radius_m`, `length_m`, `half_extents`, `pivot_offset_local`, `principal_axis_local`).
2. **Analytic Prop SDF:** Represent prop in hand-local space as a capsule/cylinder (for `CylinderWrap`, `PinchNeck`, `HandleGrip`) or rounded box/ellipsoid (for `PalmCup`).
3. **Synergy + Bisection Phalanx Wrap:** Seed thumb opposition abduction + ulnar-to-radial splay prior, then run 10-step bisection per digit (`[Thumb, Index, Middle, Ring, Pinky]`) on the anatomical flexion axis until distal phalanges contact `SDF(tip) == phalanx_radius - compliance` (`>= 0` interpenetration). Emit `BonePoseOverride`s for all 19 canonical finger bones per hand (`>= 12` curled active bones).

---

## 4. Prioritized Whole-Body Constrained IK & Penetration Compliance

### 4.1 Whole-Body IK Selection (`< 0.15 ms/actor`)
| Candidate | Pros | Cons | Decision |
| --- | --- | --- | --- |
| Full-Skeleton Matrix DLS | Global exactness | $O(N^3)$ matrix inversion too heavy for full skeleton | Too slow |
| Pure Constrained FABRIK | Fast $O(N)$ | Weak strict task hierarchy & orientation coupling | Insufficient alone |
| **Hybrid Task-Priority Levenberg-Marquardt DLS (7-joint upper chain) + Analytic Two-Bone Legs** | **Strict task hierarchy, exact 6-DoF convergence, 6x6 Cholesky dual solve `< 0.06 ms`, singularity safe** | Needs explicit posture-aware leg pinning | **Selected** |

**Task Priority Stack:**
1. **Priority 1:** 6-DoF effector tip position + corridor axis orientation (`Spine2 -> Spine3 -> Clavicle -> UpperArm -> Forearm -> Hand -> Tip`).
2. **Priority 2:** Posture-aware grounding consistency (`Standing` feet locked, `Kneeling` knees planted on terrain, `Seated` pelvis locked).
3. **Priority 3:** Ergonomic elbow pole bias (including obstacle avoidance) + swing-twist anatomical ROM limits + null-space comfort posture regularization:
   $$\Delta\theta = J^\top (J J^\top + \lambda^2 I)^{-1} \Delta x + (I - J^\# J) k_{\text{reg}}(\theta_{\text{ref}} - \theta)$$
   Plus cooperative target `SKEL_Neck_1 -> SKEL_Head` counter-aim clamped to `<= 18 deg`.

### 4.2 Landmark-Anchored Corridors & Penetration Physics (`backlot-stage::corridor`)
- **Live Semantic Landmarks:** `anchor_landmark = "face.mouth_center"` resolves live to `midpoint(@role:face.lip_upper, @role:face.lip_lower)`, with lateral axis from `@role:face.lip_corner_r - @role:face.lip_corner_l` and orthogonalized inward axis avoiding `@role:face.nose_tip`. `"pelvis.corridor_entry"` and `"hand.prop_socket_{r,l}"` resolve identically across RDR2, GTA VI, and mocks.
- **Pre-Entry Funnel (`d in [-0.08 m, 0.0 m]`):** Smooth quadratic radial funnel (`C^1` smoothstep weight) guides the probe tip into alignment before lip touch, eliminating nose/chin grazing.
- **XPBD Compliance Radial Centering:** Effective radial stiffness $k = \frac{1}{1 + \tilde{\alpha}}$, $\tilde{\alpha} = \alpha / \Delta t^2$, derived from `CorridorBiomechanics::firmness` for framerate-independent compliance (`30..120 Hz`).

---

## 5. Anatomical Facial Synergies & Soft-Tissue Penetration

### 5.1 Strict Sub-Skeleton Facial Role Classification (`backlot-native::facial_map`)
- **Mandatory `sub1` Gate:** Facial role mapping only inspects bones belonging to the head-attached facial sub-skeleton (`sub_i > 0` attached to `SKEL_Head`, or strict descendant of `SKEL_Head` on single-hierarchy rigs). Body/coat helper bones (`sub0` traps like `FACIAL_C_Chin`, `FACIAL_L_Jaw`, `FACIAL_R_CheekLowerSkin`) are excluded.
- **Hard Trap Exclusion:** Any bone containing `EYE`, `BROW`, `LID`, `LASH`, `PUPIL`, `CORNEA`, `ORBIT`, or `SKIN` is unconditionally excluded from lip/cheek/jaw semantic roles.

### 5.2 Anatomical Facial Synergy Solver (`backlot-stage::facial`) + Tier 2 GPU Deform
1. **Rigid Jaw Hinge:** `@role:face.jaw` rotates smoothly around local `+X` (`[0 deg, 38 deg]`) driven by incoming object radius and `anticipated_radial_strain`.
2. **Orbicularis-Oris Lip Ring:** Cosine-weighted parting and corner widening distributed across `lip_upper[_l/_r]`, `lip_lower[_l/_r]`, `lip_corner_{l,r}`, plus LuGre axial skin drag (`<= 10 mm`).
3. **Distributed Cheek Pushout + Tier 2 GPU `DeformFieldPod`:** Smooth outward displacement across `cheek_lower_{l,r}`, `cheek_inner_{l,r}`, `cheek_outer_{l,r}`, `masseter_{l,r}` (`<= 6 mm`) paired with `RadialStretch` + `CorridorBulge` primitives on `DEFORM_REGION_HEAD_FACE` executed in `backlot_tier2_deform.hlsl`.
4. **Hard Unity Scale Invariant:** `local_scale` is strictly `None` (`scale_uniform == 1.0`) on all `@role:face.*` bones; `spring_bones` and `contact_drivers` are strictly scoped to their declared `target_role` in `runner.rs`.

---

## 6. Low-Latency Engine-Agnostic World Perception (`WorldPerceptionSnapshot`)

To stay well under `0.35 ms` at 60 Hz across all backends:
- **Fast Per-Tick Tier (`60 Hz`):** Up to 5 downward ground rays (`WorldProbeMask::GROUND_DEFAULT`) per active scene actor (`pelvis`, `SKEL_L_Foot`, `SKEL_R_Foot`, `SKEL_L_Calf` knee, `SKEL_R_Calf` knee) producing `ActorTerrainPerception`.
- **Throttled Spatial Tier (`10 Hz` or `> 0.15 m` actor displacement):**
  - 8-azimuth horizontal swept spheres (`r = 0.25 m`, `range = 2.0 m`) detecting walls, furniture, boulders, props.
  - Nearby entity AABBs (`WorldSnapshot::vehicles`, nearby peds, hit objects via `GET_MODEL_DIMENSIONS`).
  - Ledge/bench/wall/vehicle `PerceivedAffordance` extraction + `PerceivedActorDimensions`.
- **Runtime Adaptation:** `grounding.rs` plants both standing feet and both kneeling knees within `+/- 15 mm` on uneven terrain; `solve_obstacle_free_paired_staging` selects collision-free yaw/offsets; `ik.rs` biases elbow poles away from nearby `WorldObstacle` AABBs.
