# Stage Director UX: Cast Picker, 3D Preview, Placement Gizmo & Queue

Design note specifying Backlot's in-game Stage Director workflow—a live two-step dock, direct world picking, live 3D point-cloud scene preview, interactive placement gizmo, furniture affordance snapping, and per-scene queued placement—mapped onto Backlot's game-agnostic architecture and safety/ownership guardrails.

> **Status:** Design proposal only (`offline-only` / not yet implemented). Nothing in this document claims live parity; every live capability remains `wired-but-unverified` until verified in a dated retail session.

---

## 1. Core UX Principles

1. **Keep the 3D world live while browsing.** Use a translucent left-hand dock (~30% width) with two top-level tabs (`PARTNERS` and `SCENE`, switched with `Q`/`E`, toggled with a configurable key such as `F8`). Holding RMB + `WASD` orbits or flies the camera inside the menu without closing it.
2. **Color-code cast roles everywhere.** Every selected actor receives a stable slot color (e.g., pink = role 0, blue = role 1, amber = role 2). The same color appears in:
   - the persistent bottom-left cast strip (`● Player`, `● NPC`),
   - the floating diamond marker above each picked actor's head in the world,
   - the live 3D point-cloud scene preview where the scene will play,
   - the 2D silhouette thumbnails in the scene list.
3. **Preview before committing.** Hovering a scene or furniture snap point renders a zero-entity-churn 3D animated point-cloud hologram retargeted to the picked actors' real `SkeletonMetrics`—so proportion fit, orientation, and furniture clearance are visible *before* acquiring leases or moving live peds.
4. **Data-driven, never hardcoded gameplay rules.** Pack, act, position, posture, furniture anchor, and stage-trigger controls are driven strictly by manifest metadata so the same UI works identically for SFW packs, social/props packs, and adult packs.

---

## 2. Feature Breakdown & Mapping to Existing Backlot Primitives

| Workflow Step | Target UX Behavior | Existing Backlot Building Blocks | New Work Required |
| :--- | :--- | :--- | :--- |
| **1. Pick partners (`PARTNERS` -> `Nearby`)** | Filter `All / Women / Men`; click an NPC in the list or directly in the 3D world (`LMB` pick, `RMB` unpick). Overhead colored diamond marker + hover tooltip (`name`, `sex/build`, `compatible scene count`, `distance`). Bottom-left colored cast strip. `P` toggles *Watch only* (player watches picked NPCs perform without occupying a role). | Explicit actor selection & identity checks in [`preview.rs`](../crates/backlot-runtime/src/preview.rs), [`bodies.rs`](../crates/backlot-runtime/src/bodies.rs), `EntityLeaseRegistry`, `WorldSnapshot::actors` | World-to-screen actor hit-testing, overhead diamond & hover card overlay rendering, `watch_only` role-binding mode, cast-compatibility scene counter |
| **2. Summon (`PARTNERS` -> `Summon`)** | Preset/portrait tile grid; click a character, then click ground to place (mouse wheel turns yaw). `Undress` toggles (`Women` / `Men`) on the left. `DEL` removes one summoned actor; `Remove all` clears all script-owned summons. | Parameterized `TestActorPreset`, `GET_SAFE_COORD_FOR_PED`, `EQUIP_META_PED_OUTFIT_PRESET`, `test_identity` + readback-verified `DELETE_PED`, reversible `ExactOuterwear` / `ExactOutfit` | Multi-slot script-owned summon manager (extending single-slot `test_actor` while keeping strict owner identity & shutdown cleanup), ground-click raycast + yaw-wheel ghost marker, `Undress` routed strictly through verified reversible wardrobe transactions |
| **3. Choose scene (`SCENE`)** | `Playable` (filtered to scenes compatible with the current cast) vs `All animations`. Filter chips for `Pack`, `Act`, `Position` (manifest-driven tags) + free-text `Search`. Hover plays a live 3D role-colored point-cloud preview where `SceneRunner` will stage the scene (the partner stays, the initiator walks over); with no partner picked it rests on the ground right of the dock. Each row shows a matching role-colored 2D thumbnail. Double-click (0.4 s) or `Enter` starts playback. | `ManifestManager`, `ScenePreview` in [`scene_preview.rs`](../crates/backlot-stage/src/runner/scene_preview.rs) (offline pose stack + `SkeletonMetrics`), `OverlayDrawList` (`push_world_line_3d`) | Headless pose-to-point-cloud sampler (fixed point budget per actor, colored by role slot), DX12/Vulkan overlay point/dot primitive batch, cached 2D silhouette thumbnail generator |
| **4. Place scene (`G` / Gizmo / `R`)** | `G` moves the scene to the cursor and keeps its facing. The ground gizmo turns with the scene: drag inside the ring to slide it, drag the ring (or wheel, `[` / `]`) to turn it, with a facing arrow and yaw readout. A click outside the ring never moves a placed scene. The anchor follows the ground under it. `R` hands the scene back to where it stages by itself. An imported shared-origin pair shows the gizmo locked, because the runner plays it where the partner stands. | `push_world_line_3d` in [`dx12_overlay.rs`](../crates/backlot-native/src/dx12_overlay.rs), `WorldProbeRequest` / `probe_world_batch`, `StagePlacementOverride` | Screen-space ray-to-arrow and ray-to-ring drag hit-testing, `StagePlacementOverride { pos, rot, anchor_ref }`, terrain-clearance validation indicator |
| **5. Furniture snapping** | Nearby compatible furniture (chairs, beds, benches, tables, counters, walls) highlights with a pink outline. Hovering highlights valid snap points in green and snaps the live 3D hologram onto that piece. Clicking a point locks placement there and filters the scene list to that furniture anchor (`R` detaches; `Back to all scenes` clears filter). | `WorldPerceptionSnapshot::affordances` (`PerceivedAffordance` in [`affordance.rs`](../crates/backlot-stage/src/affordance.rs)) | Overlay pink silhouette/wireframe highlight for detected affordances, green snap-point handles, hover-snap binding into the 3D hologram preview, temporary anchor filter chip |
| **6. Scene Queue** | `+` button on any scene row appends it to the left-side `QUEUE (N)`. Drag-and-drop reorders entries; `x` removes an entry; ring icon next to `x` re-opens the 3D placement gizmo for *that specific queued scene* so each step in a playlist can have its own world/furniture anchor. `Play` runs the queue sequentially; `Clear` empties it. | `SceneRunner` stage transitions & `JumpToNode` | `SceneQueue` state in `backlot-runtime` (`Vec<QueuedSceneEntry>` with per-entry `StagePlacementOverride`), clean inter-scene lease/wardrobe handoff without releasing cast ownership between queued items |
| **7. Live playback controls** | Mouse orbit + zoom (`Orbit` camera) and `F6` free camera (`RMB` hold + `WASD`), `Tab` back to menu. `N` next stage, `T` toggle auto/manual stage advance, `-`/`+` playback speed, manifest-driven climax/event trigger key, `H` hide HUD, `X` stop. | `LiveCameraMode::Orbit` & `FreeFly`, `JumpToNode`, time scaling, `abort_scene` | Compact playback HUD bar (`H` toggle), auto/manual stage-advance toggle (`T`), configurable key bindings exposed via `backlot-menu` settings |

---

## 3. Architectural Fit & Non-Negotiable Guardrails

1. **Strict crate-tier boundaries (`backlot-cli/tests/workspace_layers.rs`):**
   - **T0 (`backlot-menu`, `backlot-bridge`):** Pure state structs (`DirectorUiState`, `RoleColor`, `StagePlacementOverride`, `QueuedSceneEntry`, `PointCloudPreviewFrame`) and narrow `GameBridge` queries (cursor world raycast, screen projection, summon slot ops). Zero engine-specific model names or native hashes.
   - **T2 (`backlot-stage` vs `backlot-native` — sibling isolation preserved):**
     - `backlot-stage` owns headless `.bclip` -> retargeted world-space point-cloud sampling, cast/anchor compatibility filtering, and manifest tag indexing.
     - `backlot-native` owns DX12/Vulkan overlay rendering of points/arrows/rings/outlines, RAGE world raycasts, and RDR2-specific summon presets.
   - **T4 (`backlot-runtime`):** Orchestrates picking, queue playback, lease ownership, reversible wardrobe transactions, and single-player safety checks.
2. **Overlay guardrail (`AGENTS.md` §4.1):**
   - The 3D point-cloud preview, gizmo arrows/rings, overhead diamonds, and furniture outlines are strictly **transient UI overlays** active while the director menu is open. They never replace native G-buffer character rendering during live scene playback.
3. **Cast identity, consent & wardrobe safety (`day-one-cast-and-recovery.md`):**
   - World-clicked NPCs are bound by verified `(EntityHandle, actor_seed, model_hash, native_owner)`—never re-adopted by proximity if the handle is recycled before `Play`.
   - Adult-tagged scenes enforce the same explicit adult eligibility checks across single play, watch-only (`P`), and queued play.
   - The `Undress` toggles (`Women` / `Men`) must request explicit reversible wardrobe transactions (`ExactOuterwear` / `ExactOutfit`) and refuse/report cleanly when exact restore cannot be verified—never issuing irreversible clothing writes.
   - `Summon` actors remain strictly script-owned; any unconfirmed or tripped `SafetyGate` immediately blocks new spawns/placements and issues zero native calls.
4. **Script-fiber budget:**
   - Preview point-cloud evaluation and thumbnail generation run off the hot script fiber (or bounded to fixed scratch buffers with zero per-frame heap allocations on the fiber).

---

## 4. Technical Notes on the 3D Point-Cloud Preview

The live 3D point-cloud preview is the centerpiece that makes browsing, proportion checking, and furniture placement feel instant:

- **Input:** Hovered `SceneSpec` + its entry node `.bclip` (looped at ~15–30 Hz preview clock) + each picked cast member's live `SkeletonMetrics` (or canonical build preset if `All animations` is browsed without a full cast) + current `StagePlacementOverride`.
- **Sampling (headless in `backlot-stage`):**
  1. Compose each role at preview time `t` with the same clip processing playback uses (bone mask, pelvis scaling, T-pose arm retarget, shared-origin fit) and the offline pose stack (rest-relative pelvis, posture base pose, standing foot grounding) on the selected actor's `SkeletonMetrics`. Raw FK over clip samples is not enough: a canonical pelvis track is a displacement from rest height, so raw FK buries the figure to the hips. The preview does not run the Stage-2 contact solver, so a limb that solver moves (a hand carried to a mouth) shows its authored pose.
  2. Distribute a fixed budget of ~250–400 surface sample points per actor along canonical limb/torso/head capsules (stored in bone-local coordinates once at startup, transformed by the solved bone transforms into a preallocated scratch buffer).
  3. Tag each point with its role color (`pink`, `blue`, `amber`, etc.) and depth-fade alpha.
- **Rendering (`backlot-native` overlay):**
  - Draw via a lightweight instanced screen-space quad/point pass in `dx12_overlay` / `vulkan_overlay` (or coarse capsule wireframe fallback via `push_world_line_3d` in Phase B1) projected through the live camera matrix.
  - Because zero game peds or animations are streamed to preview a scene, hovering rapidly across 50+ scenes has zero streaming stutter and zero RAGE entity leaks.
- **Thumbnails:** The exact same sampler rendered from a fixed 3/4 orthographic angle at `t = 0.5 * duration` (cached to PNG/RGBA on pack load or offline via `backlot-cli`) produces consistent, role-colored scene list icons automatically for any community pack without requiring authors to hand-render preview art.

---

## 5. Phased Implementation Plan

### Phase A — Director Dock & Direct World Cast Picker
- Build the two-tab (`PARTNERS` / `SCENE`) translucent left dock, `Q`/`E` tab switch, bottom-left role-colored cast strip, and RMB-hold camera orbit/fly inside the menu.
- Add world-to-screen actor hit-testing, overhead role-colored diamond markers, hover card (`compatible scenes`, `distance`), `LMB`/`RMB` pick/unpick, and `P` watch-only toggle.
- Add manifest-driven tag filter chips (`Playable` / `All`, `Pack`, `Act`, `Position`) and search box.

### Phase B — Live 3D Point-Cloud Preview & Placement Gizmo
- Implement headless `.bclip` capsule point-cloud sampler in `backlot-stage` (retargeted to picked `SkeletonMetrics`) and overlay point/wireframe renderer in `backlot-native`.
- Add `G` cursor placement, a ground gizmo that turns with the scene (move disc, yaw ring with degree readout), and `R` reset.
- Generate cached role-colored 2D thumbnails for scene rows.

### Phase C — Furniture Affordance Highlighting & Scene Queue
- Render pink outlines for compatible `PerceivedAffordance` furniture and green snap-point handles on hover, snapping the 3D hologram onto the furniture and filtering the scene list (`Back to all scenes` to clear).
- Add `SceneQueue` (`+` append, drag-to-reorder, `x` remove, per-item placement ring edit, `Play` sequential execution with preserved cast leases, `Clear`).

### Phase D — Multi-Actor Summon Roster & Live Playback HUD
- Extend `TestActorPreset` / `test_actor` from single-slot to a bounded multi-slot script-owned summon pool with ground-click placement, mouse-wheel yaw, `DEL` / `Remove all`, and verified reversible `Undress` toggles.
- Add compact live playback HUD bar (`H` hide HUD, `N` next stage, `T` auto/manual advance, `-`/`+` speed, manifest-driven stage/event triggers, `F6` free cam, `Tab` menu, `X` stop) and keybinding configuration in `backlot-menu`.

---

## 6. Open Decisions for the Project Owner

1. **Hotkey layout:** Whether this Stage Director dock replaces or sits alongside existing `F4` Cast/Preview (`F8` dedicated director mode vs. evolving `F4` into the two-tab dock).
2. **Watch-only (`P`) eligibility:** Confirm whether watch-only scenes between two picked NPCs share the exact same adult consent/eligibility policy and reversible wardrobe requirements as player-participating scenes.
3. **Multi-slot summon cap:** Choose a safe upper bound on simultaneous script-owned summoned actors (e.g., `4` max) to keep pool pressure and cleanup deterministic across single-session play.
4. **Point-cloud vs. capsule-wireframe first pass:** Decide whether Phase B should ship immediately with existing `push_world_line_3d` capsule silhouettes or wait for a dedicated instanced point-sprite pass in `dx12_overlay` / `vulkan_overlay`.
