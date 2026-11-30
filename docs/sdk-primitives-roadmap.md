# Backlot SDK Primitives, Mod Archetype Coverage & Docs Strategy

This document is the comprehensive blueprint for **every engine primitive, hook, authoring tool, and documentation surface** Backlot Core should expose so modders (and AI coding agents) can build virtually any single-player gameplay or animation mod cleanly—without touching raw RAGE memory or conflicting with other mods.

It accompanies Stage 10C in [`ROADMAP.md`](ROADMAP.md).

---

## 1. Scope Boundary: What Belongs in Backlot Core

Backlot Core (`Backlot.asi`) stays lean by providing **thin, composable, conflict-safe primitives** inside its lane (**scenes, IK, living-world NPCs, combat/status/ability hooks, and safe plugin plumbing**), while keeping heavy archive/asset-replacement pipelines out of the core.

| Belongs in **Backlot Core** | Belongs in **Plugins / Optional Modules (`BacklotVisuals`, etc.)** |
| :--- | :--- |
| Pre-render entity lifecycle hooks (`OnEntityCreated` / `OnEntityRemoved`) | Weapon skins, car liveries, `.rpf` texture/model replacement |
| Natural NPC interaction, multi-actor scene/IK, alignment nudge, variation, navigation, gaze, speech/lip-sync & prop primitives | Full body-morph / height-slider / persistent wardrobe suites |
| Damage/combat hooks, contextual threat/crime events, agency/restraint flags, composable stat modifiers & time-scale arbitration | Standalone photo-mode / free-cam / machinima studios (rely on GTA's native photo mode or an optional module) |
| Social memory (`RelationshipMemory`, `WorldChronicle`, factions), economy hooks, actor-bound cosave & AI-NPC localhost bridge | Content-specific combat overhauls, ability schools, LLM backends, or genre-specific behavior packs |
| Spatial/raycast/LOS queries, managed entity spawning, blips, L2 interaction sets, modals & streaming pre-warm | Custom rendering pipelines or third-party archive loaders |

---

## 2. RAGE Asset Streaming, Persistence & Zero-Pop-In Architecture

Because RAGE streams world sectors asynchronously and recycles pooled entities (`CPedPool`, `CVehiclePool`, `CObjectPool`), plugins applying persistent overrides to NPCs, vehicles, or props must avoid visibly "switching" an entity while it is close in the player's view:

1. **In-Memory Sidecar Metadata + RAGE Async Asset Streaming:**
   * Lightweight save metadata (`ActorProfile`, actor-bound cosave, `plugin_data`) loads once into RAM from the slot's checksummed `GTASIM1` sidecar (`crates/backlot-cast/src/persistence.rs`) for O(1)/O(log N) lookups.
   * Heavy assets referenced by overrides (anim dicts, props, clothing drawables, VFX) stream asynchronously through RAGE's streaming pools—Backlot never loads multi-megabyte meshes/textures into its own save files or heap.
2. **Intercept Before First Render (Zero Pop-In):**
   * `OnEntityCreated` fires after RAGE allocates an entity and populates Rockstar's defaults, **before its first visible frame** (inside RAGE's spawn/fade-in window), letting plugins apply sparse deltas before the player ever sees the vanilla state.
3. **Sparse Deltas & Deterministic Conflict Arbitration:**
   * Plugins override only the exact fields/channels they own.
   * Mission/cutscene entities can yield conflicting visual/AI channels; mod-vs-mod conflicts are resolved deterministically via **`EntityLeaseRegistry` scopes**, **composable stat modifiers**, and **priority-arbitrated global states** (camera, time-scale, screen FX).
4. **Outer-Ring Pre-Warming & Off-Screen Gating:**
   * Plugins pre-request assets when a saved VIP enters `LodRing::FarAmbient` (> 50m).
   * For late updates on already-spawned entities, `is_entity_on_screen(actor)` and `has_line_of_sight(player, actor)` let plugins defer discrete swaps until the entity is off-screen or occluded.
5. **Pre-Override Base Identity (`base_signature`):**
   * `ActorProfile` stores Rockstar's **pre-override** `base_signature` separately from live appearance, so modifying an NPC's outfit or wearables never breaks Backlot's own re-identification when the NPC streams back in.

### RAGE 9 Native Partner Principle ("Observe → Intercept → Extend")

GTA VI (RAGE 9) already invests heavily in native sensory perception, shocking events (`CEventShocking*`, `CEventGunAimedAt`, `CEventCrimeWitnessed`), witness/BOLO disguise tracking, player condition/lifestyle stats (rested/fatigue, hunger, fitness/workout), scenario points, relationship groups, and ambient speech. Backlot should **partner with RAGE 9 rather than re-simulating it**:

1. **Observe Native Pipelines First:** Where RAGE 9 already computes state—such as wearable/BOLO recognition (removing a described hat, glasses, or mask), player rested/tired/hungry/workout states, actor posture/swimming/crouching/weapon-drawn/heading states, dynamic rain/swim wetness & sweat, vanilla cloth/hair/Euphoria physics, weapon aiming, reckless driving, witnessed crimes, shocking events, scenario occupancy, or relationship groups—`Rage9Bridge` reads Rockstar's native state into `WorldSnapshot` and forwards native events to plugins. No duplicate raycasts, no competing duplicate survival HUDs, and no fighting Rockstar's AI.
2. **Act Through Rockstar's Own Natives & Intercept Cleanly (`"pass_through"` vs. `"handled"`):** When a plugin removes a wearable (`set_wearable`), modifies a native condition stat (e.g., resting or eating at a modded venue), applies wetness/decals, assigns follow/escort tasks, or hooks a shocking event, `Rage9Bridge` invokes RAGE 9's native setters so Rockstar's own police recognition, physique, and HUD stay 100% in sync. Where raw RAGE natives would conflict across multiple mods (`DISABLE_CONTROL_ACTION`, HUD hiding, time scale, component swaps, facial lip-sync), Backlot adds a **thin keyed refcounted arbitration wrapper** that auto-releases cleanly on crash, abort, or unload. Plugins return `"pass_through"` by default so native GTA VI reactions run untouched, and only return `"handled"` when intentionally layering custom behavior.
3. **Extend Where RAGE 9 Stops:** For mechanics Rockstar does not natively model (cross-pack directed scene graphs with reverse-edge injection, regional IK & multi-waypoint corridors, custom-bone secondary spring physics, multi-slot furniture anchors, cross-mod arc suspension & consequence resolution, custom ability systems, custom mod-specific meters, hierarchical region chronicles, or `MockBridge` headless testing), Backlot's own `backlot-stage`, `backlot-cast`, `backlot-sdk`, and optional heavy modules (`BacklotAudio`, post-launch DX12 `BacklotVisuals`) provide the full extension layer.

| Responsibility Layer | Examples | Ownership |
| :--- | :--- | :--- |
| **Layer 1: Thin RAGE 9 Read/Setter Bridge** *(Zero Re-Simulation)* | Swimming/crouching/sprinting/falling/ragdoll/weapon-drawn/heading/sex/police flags, live `crSkeleton` heel height, native rain/swim wetness/sweat/dirt & damage decals, vanilla cloth/hair/Euphoria preservation, follow/escort/gaze/ambient speech queues, zones/interiors/clock | `Rage9Bridge` (`MockBridge` in headless CI) |
| **Layer 2: Thin Backlot Conflict Arbitration** | **Unified Keyed Channel Arbiter** (`acquire_channel` / extended `EntityLeaseRegistry` covering controls, HUD, fast-travel, time-scale, combat-ignore, ambient-suspend, AI/agency flags, transform pinning), **Single Clothing Source of Truth** (`[garment_states]` deriving `WearableFlags`/BOLO/zone exposure + gear transfer), decal query/TTL metadata, 4-layer facial/mouth arbitration, hierarchical `Region.*` chronicles persisting across pool recycling | Backlot Core (`backlot-stage`, `backlot-cast`, `backlot-sdk`) |
| **Layer 3: Backlot-Owned Modern Primitives & Optional Modules** | **Unified `StateBag`** (`world\|plugin\|actor\|vehicle\|scene`), **Dotted GameplayTag Trie** (`Anchor.*`, `Event.*`, `Region.*`, `Status.*`, `BodyZone.*`), cross-pack scene graph (`origin` reverse edges, shortest-path `navigate_to_node`, 3-role actions, multi-slot `[[anchor_models]]`, generic `[[patches]]`), Corridor v2 + `[[contact_drivers]]` + opt-in `AmbientSpringRunner`, controller-first `backlot-menu` + QTE/tactical HUD, C-ABI `v0.9` `query_interface` live bone/debug-draw; plus optional post-launch `BacklotAudio`, `BacklotCombat` (Tier-2 detours), and `BacklotVisuals` (DX12 custom fluid shaders) | Backlot Core + Optional Modules |

### Architectural Guardrails (Avoiding API Sprawl & Title-Update Fragility)

1. **Four Orthogonal Core Abstractions Instead of One-Off APIs:**
   * **Unified `StateBag` (FiveM/RedM pattern):** `host.state_get(target, key)` / `host.state_set(target, key, val, { persist?, shared?, ttl_sec? })` + prefix-filtered `on_state_changed` covers plugin cosave, actor-bound cosave, cross-mod entity KV, scene-instance context, and keyed OR-flags with one `GTASIM1` serialization path and one TTL reaper.
   * **Unified Keyed Channel Arbiter:** `host.acquire_channel(target_or_world, channel, key, mask_or_val, opts?)` / `release_channel` (integrated with `EntityLeaseRegistry`) owns all composable locks (`control_lock`, `hud_hidden`, `fast_travel`, `time_scale`, `combat_ignored`, `ambient_suspend`, `ai_flags`, `agency_flags`, `forbid_scene`, `transform_pin`) with guaranteed crash/unload/TTL cleanup and zero split-brain lock conflicts.
   * **Single Dotted GameplayTag Trie (Unreal GAS pattern):** `Status.*`, `Anchor.*`, `Event.*`, `Region.*`, and `BodyZone.*` share one prefix-matching tag engine (`has_tag("Anchor.Seat")` matches `Anchor.Seat.Barstool`).
   * **Single Clothing Source of Truth:** `[garment_states.*]` + `GarmentSlot` is the single write path; `WearableFlags`, `PoliceBoloSnapshot`, and `is_body_zone_exposed` derive automatically from it.
2. **Observer vs. Interception Hook Split & Pull Queries:**
   * Keep `HookQueryState` strictly for hot per-frame scalars (`tick`, `delta_sec`, `player_handle`, `lock_on_target`, actor summaries); route cold queries (`get_relationship`, `state_get`, `get_garment_info`, `get_active_contacts`, `raycast`) through synchronous read views instead of eager cloning.
   * Strictly separate deferred **Observer Hooks** (`HookDispatchContext`) from bounded mutable **Interception Hooks** (`DecisionPayload` with deterministic conflict resolution—used for `on_scene_preparing` / `on_scene_node_entering`, with no arbitrary UI/scene staging allowed inside physics/combat paths).
3. **Keep TU-Fragile Tier-2 RAGE 9 C++ Detours Out of Core Sprint B:**
   * Constructor-level `OnEntityCreated` is replaced in Core by safe first-tick/alpha-0 pool polling (`on_entity_streamed_in`).
   * Inlined/LTCG-volatile RAGE 9 C++ detours (`on_actor_damaged` combat calculator veto/scale, `on_melee_impact`, `on_item_consumed` veto, `CEvent*` `on_shocking_event` vtables, and GPU MLO `set_interior_light`) stay behind **Tier-2 `GameBridge` capability flags / post-launch `BacklotCombat`** (with Tier-0 script-native queries providing safe defaults on Day 1).
   * All RAGE 9 native calls execute inside a hosted/borrowed `scrThread` context (`run_as`) so script-owned allocations (props, cameras, PTFX) are never swept by Rockstar's cleanup pass.
4. **C-ABI `v0.9` Modular Interfaces & Controller-First Input:**
   * Fix `v0.8` ABI inconsistencies (`unsafe extern "C" fn(...) -> u32` `SdkStatus`, `struct_size`-versioned structs instead of raw `float* out_6_floats`), introduce **`query_interface(iface_id, min_ver, out_ptr)`** domain tables (`GtaStageApiV1`, `GtaCastApiV1`, `GtaPhysicsApiV1`, `GtaDebugDrawApiV1`) plus `HookPayloadView`, and generate ABI structs, C/C++/C# headers, Lua stubs, and docs from one canonical `schemas/sdk_api.json`.
   * Make `HotkeyRegistry`, `menu.toml`, `DrawerMenuBackend`, `show_choice_modal`, and `start_qte` **controller-first** (human key names `"F4"`, gamepad chords `"LB+DPadDown"`, D-pad/face-button navigation, and RAGE prompt glyphs).

---

## 3. Mod Archetype Coverage Matrix

Before listing individual APIs, this matrix verifies that every major single-player mod archetype has a complete, end-to-end primitive stack in Backlot:

| Mod Archetype | Already Built in Backlot | New Primitives Needed (Groups Below) |
| :--- | :--- | :--- |
| **Multi-Actor Choreographed & Social Encounters** | Multi-actor Blender `.bclip` + regional Two-Bone IK (`SkeletonMetrics` volumes, `[sockets]`, `bone_to_bone` anchors, `[contact_profiles]`), `WearableFlags`, `WitnessEvent` + `MASKED`, `GameClockTimer`, moving-vehicle anchors, `ConsequenceRegistry` + `OnPreDeath` handoffs | Cross-pack `origin` reverse edges + `[[patches]]` + `navigate_to_node`, 3-role semantic actions, Interception hooks (`on_scene_preparing`/`on_scene_node_entering`), live actor/scene mutation & alignment nudges (**C/L**), multi-slot dotted-tag `[[anchor_models]]` (**L**), single-truth garment info/strip policies (**B**), 4-layer facial mixer + varianted attachments (**E**), controller-first choice modals & player money (**I/J**), optional post-launch `BacklotAudio` (**J**) |
| **Real-Time Contact Physics, Secondary Motion & Tactical Struggles** | `CorridorAlign`, `[[contact_drivers]]`, `[[spring_bones]]`, `.bsdf` local SDFs, `get_contact_telemetry`, `set_scene_phase_warp`, `OnFrame` / `OnTickSim` | Scale-safe `BonePoseOverride.local_scale` + `heel_offset_mm`, multi-waypoint Corridor v2 + `get_active_contacts`, role-scoped drivers & spring impact impulses, opt-in LOD-gated `AmbientSpringRunner`, C-ABI `v0.9` `query_interface` live bone read/write + 3D debug draw (**M**), `start_qte` + non-blocking tactical HUD + Unified Channel Arbiter `control_lock` (**F/J**), optional post-launch `BacklotVisuals` for DX12 UV fluids |
| **Combat, Martial Arts, Grappling & Stealth** | `win:hit`/`win:parry`/`win:branch_input` action windows, `OnPreDeath`, `SetLethalInterception`, `SetBidirectionalPacify`, `SetEuphoriaStiffness`, `SetPairwiseNoCollision`, `allow_combat_or_downed` | Tier-2 `OnActorDamaged` (with hit-context flags) / `OnMeleeImpact` (`BacklotCombat`, **F**), posture/holster/combat-state hooks (**A/F**), `apply_damage` / `heal` / `apply_impulse` / `trigger_ragdoll` / `kill_actor` (**F**), Channel Arbiter `control_lock` & aim ray (**F**), weapons/hostility/wanted (**F**), LOS & `emit_sound_stimulus` (**H**) |
| **Status Effects, Lifestyle Extensions & Medical** | `custom_meters` (with `decay_per_sec`, `min`, `max`), `status_tags` with expiry, `GameClockTimer`, `[[anim_layers]]` (limping/fatigued/shivering overlays) | Native RAGE 9 condition/lifestyle stat mirroring, composable `stat_modifiers` & unified `[effects.*]` bundles (**G**), screen post-FX/shake/fade & Channel Arbiter `fast_travel` (**F/G**), `advance_game_clock` + `OnTimeSkip` (**G**), decals (read/stack/TTL/swim-clean) + ped wetness/sweat/dirt scalars (**B**), weather/interior/time-of-day context (**H**) |
| **Abilities, Superpowers & Sci-Fi Systems** | `HotkeyRegistry`, `custom_meters` (energy/resource pools), `[[anim_layers]]`, `AttachProp`, `SetCinematicCamera` | PTFX particle VFX & point lights (**G**), `raycast` + sphere/cone AoE entity queries (**H**), `apply_impulse`, `teleport_entity`, Channel Arbiter `gravity_scale`/`invincible`/`time_scale`/`control_lock` (**F/G**), `OnTickSim` + `get_aim_ray` (**F**), managed summoning (**I**) |
| **Companions, Factions, Quests, Reputation & Economy** | 3-tier `ActorTier::Vip`, `WorldChronicle`, `RelationshipMemory`, `UiRegistry` prompts/radial/menus, `GTASIM1` cosave | `get_actor_identity` + `get_player_companions` + `list_tracked_actors` (**A**), `get/adjust_relationship` + hierarchical `Region.*` `on_region_changed`/neighbors/rumors + factions (**D/H**), follow/escort/gaze/expressions/props (**E**), unified `StateBag` (**L**), gear/cash transfer + stash containers, blips/waypoints & choice modals (**I/J**) |
| **Natural Ambient & AI-Driven NPC Interactions** | `OnL2Prompt`, `WitnessEvent`, `WorldChronicle`, `PersonalityTraits`, localhost Studio IPC, `localhost_ipc` capability | Native ambient speech + speech-queue queries & TTS lip-sync (**K**), AI-NPC & haptics `localhost_ipc` telemetry bridge (**K/L**), dynamic multi-option L2 street-interaction sets (**J**), autonomous NPC-to-NPC encounters + spectator takeover (**C/K**), Tier-0 crime/perception + Tier-2 `on_shocking_event` (**K**) |
| **Arrests, Surrender, Defeat & Restraint Interop** | `OnPreDeath`, `SetLethalInterception`, `SetBidirectionalPacify`, `ConsequenceRegistry`, `WearableFlags` | Unified Channel Arbiter (`agency_flags` incl. `UNCONSCIOUS`, `control_lock`, `ambient_suspend`, `combat_ignored`, `ai_flags`, `transform_pin`) (**F**), manual `resolve_consequences` (**L**), `report_crime`/`trigger_arrest` (**K**), `set_actor_follow` escort (**E**), vehicle seat/door control & door locking (**I/K**) |
| **Addon Ecosystems & Cross-Mod Interop** | `OnSceneStart`/`OnSceneEnd`, `OnCustomEvent`, `[[distributions]]`, `[[overrides]]`, `[sockets]` | Observer vs. Interception hooks + filtered subscriptions (**L**), unified `StateBag` + dotted GameplayTag trie (**L**), structured `emit_event` + sync `export`/`call_export` + `is_plugin_loaded` (**L**), controller-first dynamic `backlot-menu` + presets/i18n/logging (**J/L**), post-launch build-locked `invoke_native` (**L**) |

---

## 4. Complete Primitive Catalog

Proposed Lua `host.*` APIs (with matching C-ABI `v0.9` `query_interface` domain tables & hook equivalents for native C++17, Rust, and C# plugins generated from `schemas/sdk_api.json`).

### Group A: Entity Lifecycle, Identity, Demographics & Posture

| Primitive | Signature (Lua / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Entity Streamed-In / Removed Hooks** | `on_entity_streamed_in(ev)` *(safe first-tick / alpha-0 pool detection; Tier-2 pre-render optional)*, `on_entity_removed(ev)` | `backlot-bridge`, `backlot-native`, `backlot-sdk`, `backlot-asi` | Fires when a ped, vehicle, or prop enters/leaves the pool without fragile C++ constructor detours. Zero-pop-in spawn initialization and clean teardown. |
| **Pre-Override Base Signature** | `ActorProfile.base_signature: Option<ActorSignature>` | `backlot-cast` | Preserves Rockstar's original archetype/skeleton/outfit signature before mod overrides so VIP/Promoted NPCs reliably re-match on stream-in. |
| **Visibility & LOD Ring Queries** | `host.is_entity_on_screen(handle) -> bool`, `host.get_lod_ring(handle) -> "active" \| "near_ambient" \| "far_ambient" \| nil` | `backlot-bridge`, `backlot-cast`, `backlot-sdk` | Gate discrete appearance swaps to off-screen frames and pre-warm assets in `far_ambient` (> 50m). |
| **Actor Identity, Companions & Posture** *(RAGE 9 Thin Read)* | `host.get_actor_identity(actor) -> { display_name, body_type, species, rig_profile, is_law_enforcement, is_companion, heading_yaw_rad, personality }`, `host.get_actor_posture(actor)`, `host.get_player_companions()`, `host.list_tracked_actors()` | `backlot-bridge`, `backlot-cast`, `backlot-sdk` | Exposes native RAGE 9 demographics, FOV heading, law-enforcement/companion status, and extended posture/activity flags (`SWIMMING`, `CROUCHING`, `SPRINTING`, `FALLING`, `WEAPON_DRAWN`, `SEATED`, `TRESPASSING`, `ARRESTED`). |
| **Combat, Weapon & Fall Lifecycle Hooks** *(RAGE 9 Thin Bridge)* | `on_combat_state_changed(ev)`, `on_actor_weapon_changed(ev)`, `on_fall_landed(ev)`, `on_ragdoll_changed(ev)`, `host.force_exit_ragdoll(actor)` | `backlot-bridge`, `backlot-native`, `backlot-sdk`, `backlot-asi` | Event-driven reaction to combat entry/exit, weapon draw/holster, fall height/damage, and clean ragdoll recovery without polling. |

---

### Group B: Appearance, Wearables, Decals, Surface State & Skeleton Metrics

| Primitive | Signature (Lua / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Single-Truth Garment & Variation System** | `host.set_garment_state(actor, slot, state)` *(derives `WearableFlags`, BOLO confidence, and `is_body_zone_exposed`)*, `host.swap_variation(actor, slot, drawable, texture)`, `on_outfit_changed(ev)`, `on_item_equipped(ev)` *(Tier-2 `on_item_consumed` veto optional)* | `backlot-stage`, `backlot-bridge`, `backlot-sdk`, `backlot-asi` | Unified write path over ped drawables so wardrobe, disguise, and scene packs never desync from `WearableFlags`/BOLO. |
| **Garment Info, Strip Policy & Zone Occlusion** | `host.get_garment_info(actor, slot) -> { state, occupied, display_name, drawable_id, coverage_flags, armor_class }`, `host.is_body_zone_exposed(actor, zone_tag)` *(dotted `BodyZone.*`)*, per-item `always_remove` / `never_remove` overrides, per-node garment deltas | `backlot-stage`, `backlot-bridge`, `backlot-sdk` | Query worn item coverage/names, enforce user keep/strip exceptions, progressive multi-stage undressing, and fine-grained visibility (`BodyZone.Torso.Chest`, `BodyZone.Head.Face`, etc.). |
| **Appearance Snapshot / Restore** | `host.snapshot_appearance(actor, tag_str)`, `host.restore_appearance(actor, tag_str, opts?)` | `backlot-bridge`, `backlot-sdk`, `backlot-asi` | Plugin-scoped appearance snapshots with optional selective/deferred restore or animated redress on scene exit. |
| **Read Skeleton Metrics & Heel Offset** | `host.get_skeleton_metrics(actor) -> { pelvis_height_mm, shoulder_height_mm, ..., heel_offset_mm, hash }` | `backlot-stage`, `backlot-sdk`, `backlot-asi` | Exposes regional body measurements computed from live `crSkeleton` (including footwear `heel_offset_mm` wired into scene/socket ground alignment). |
| **Body Decals & Native Surface Scalars** | `host.apply_actor_decal(actor, decal_tag, bone_id_opt?, intensity?, ttl_sec?)`, `host.get_actor_decals(actor)`, `host.clear_actor_decals(actor, decal_tag_opt?)`, `on_actor_decal_changed(ev)`, `host.set_actor_surface_state(actor, { wetness?, sweat?, dirt? })` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Wraps RAGE 9 native wetness/sweat/dirt scalars and damage decals with tagged query metadata, multi-layer stacking, `ttl_sec` decay, and swim/rain auto-wash. |
| **Appearance Lease Scope** *(Implemented)* | `LeaseScope::Appearance` in `host.acquire_lease(...)` | `backlot-stage`, `backlot-sdk` | Prevents disguise mods, scene packs, and companion mods from fighting over the same NPC's clothing/wearables. |

---

### Group C: Live Scene Director, Cross-Pack Graph, Actions & Alignment

| Primitive | Signature (Lua / Manifest) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Active Scene & Branch Inspection** | `host.get_active_scene(actor_or_scene_handle) -> { scene_handle, scene_id, node_id, elapsed_sec, intensity, playback_rate, roles, role_tags, anchor_id } \| nil`, `host.get_node_branches(scene)`, `host.get_node_history(scene)`, `host.pause_node_timer(scene, paused)`, `host.set_auto_advance(scene, enabled)` | `backlot-stage`, `backlot-sdk` | Lets UI, rhythm, stamina, social, and combat plugins inspect live scene state, participant semantics, and node timers cleanly (with scene-instance context stored via unified `StateBag`). |
| **Cross-Pack Reverse Edges, Patching & Shortest-Path Navigation** | `manifest.toml` reverse edges (`origin = "pack.a:node_x"`, `soft = true`, priority tiers), generic `[[patches]]` (`target = "pack:kind:id"`, `merge\|replace`), `host.navigate_to_node(scene, target_node, max_hops?, fade_on_warp?)` | `backlot-stage`, `backlot-sdk` | Third-party packs inject transitions or patch upstream metadata without editing upstream files; host BFS plays intermediate transition nodes automatically. |
| **Semantic 3-Role Actions & Declarative Sequences** | `[[scenes.nodes.actions]]` (`[actions.<id>]` with `actor`, `target`, `performer`, `aliases`, `tags`, `meter_rate`, `meter_ceiling`, open `meta`), `[[sequences]]`, `auto_transitions` + `host.stall_scene_transition(scene, role_opt?, key)` | `backlot-stage`, `backlot-sdk` | Eliminates flat-tag ambiguity (who is active vs. receiving vs. expending stamina) and gives addons clean transition holds & multi-scene sequences. |
| **Live Scene Mutation, Trigger Opts & Role Sorting** | `host.queue_trigger_scene(id, actors, opts?)` (`anchor`, `approach_mode`, `skip_auto_redress`, `preserve_posture_on_end`, `mute_actors`, `allow_dead`, `suppress_camera`, `sequence`, `initial_state`), `host.replace_scene_actor(scene, role, new_actor, opts?)`, `host.transition_to_scene(scene, target_scene_id, target_node_id?, opts?)`, `host.relocate_scene(scene, anchor_or_pos)`, `host.spectator_takeover(scene, enabled)`, `host.assign_scene_roles(scene_id, actors)`, `host.set_scene_enabled(scene_id, enabled)` *(scene opt-out & transform pin live in Unified Channel Arbiter)* | `backlot-stage`, `backlot-sdk` | Atomic mid-scene actor handoffs and cross-pack jumps without lease drops, boolean `OR` + node metadata in `query_scenes`, pre-start readiness gates + post-start placement re-assertion + post-scene actor de-overlap. |
| **Live Alignment Nudges, Rate & Role Swap** | `host.nudge_actor_alignment(scene, role, dx, dy, dz, dyaw_rad)`, `host.reset_actor_alignment(scene, role)`, `host.set_scene_playback_rate(scene, rate)`, `host.swap_scene_roles(scene, role_a, role_b)` | `backlot-stage`, `backlot-sdk` | Exposes `AlignmentNudgeStore` persistence (plus `dx`/`dyaw` in `CreatorOverlayState`), smooth speed/beat control, and instant role permutation without restarting scenes. |

---

### Group D: Social Memory & World Chronicle

| Primitive | Signature (Lua) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Pairwise Relationships** | `host.get_relationship(a, b) -> { familiarity, trust, grudge } \| nil`, `host.adjust_relationship(a, b, { familiarity?, trust?, grudge? })` | `backlot-cast`, `backlot-sdk`, `backlot-asi` | Exposes existing `RelationshipMemory` for romance, faction standing, rivalries, bribes, and companion loyalty. |
| **District Rumors** | `host.get_district_rumors(region_tag) -> [ { tag, subject_seed, intensity, timestamp }, ... ]`, `host.record_rumor(region_tag, tag_str, subject_opt?, intensity_opt?)` | `backlot-cast`, `backlot-sdk`, `backlot-asi` | Exposes existing `WorldChronicle` keyed by dotted `Region.*` tags for street reputation, gossip, bounty heat, and venue-wide reactions. |
| **Factions & Territory Relations** | `host.get_actor_faction(actor) -> string`, `host.set_faction_relation(faction_a, faction_b, level)`, `host.get_territory_faction(region_tag) -> string \| nil` | `backlot-cast`, `backlot-bridge`, `backlot-sdk` | Gang territories, bouncers, police/security alliances, and crew loyalty (`companion \| respect \| neutral \| dislike \| hate`) bridging RAGE 9 relationship groups. |

---

### Group E: Lease-Checked Micro-Directing, 4-Layer Facial Mixer & Camera

| Primitive | Signature (Lua) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Navigation, Persistent Follow/Escort & Gaze** | `host.navigate_actor_to(actor, x, y, z, heading?, stop_radius?, speed?)`, `host.cancel_navigation(actor)`, `host.set_actor_follow(actor, target, dist?, speed?, board_vehicles?)`, `host.dismiss_actor(actor)`, `host.set_gaze(actor, x, y, z, weight)` | `backlot-bridge`, `backlot-sdk`, `backlot-asi` | Exposes RAGE 9 native navigation/follow/gaze tasks under `Locomotion` / `GazeAndSpeech` leases for followers, escorts, captives, and guards. |
| **4-Layer Channel-Masked Facial Mixer & Varianted Attachments** | `host.set_facial_expression(actor, expr_str, weight, opts?)` *(layers: `base\|gaze\|event\|override`, channel masks, staggered `delay`/`delay_variance`, mouth aperture & `GAGGED`/contact arbitration)*, `host.attach_prop(actor, prop_hash, bone_id, opts?)` *(named `slot`, `variant`, `ttl_sec`, `attach_prop_if`)*, `host.detach_prop(actor, slot_or_hash)` | `backlot-stage`, `backlot-sdk`, `backlot-asi` | Eliminates robotic facial snaps, prevents lip-sync from fighting mouth-open/gags, and gives scene/role accessories timed variant swaps with guaranteed teardown. |
| **Cinematic Camera + Lease & Camera State** | `host.set_cinematic_camera(preset, focus, offset, fov?, blend_sec?, collision?)`, `host.clear_cinematic_camera(blend_out_sec?)`, `host.get_camera_state() -> { mode, pos, dir, fov }` + `LeaseScope::Camera` | `backlot-stage`, `backlot-sdk`, `backlot-asi` | Conflict-free camera ownership and mode inspection (`first_person \| third_person \| cinematic \| free_cam`). |

---

### Group F: Combat, Damage, Unified Channel Arbiter & Weapons

| Primitive | Signature (Lua / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Unified Keyed Channel Arbiter** | `host.acquire_channel(target_or_world, channel, key, mask_or_val, opts?)`, `host.release_channel(target_or_world, channel, key)`, `host.query_channel(target_or_world, channel)` *(channels: `control_lock`, `hud_hidden`, `fast_travel`, `time_scale`, `combat_ignored`, `ambient_suspend`, `ai_flags`, `agency_flags` [`HANDS_BOUND\|GAGGED\|BLINDFOLDED\|SURRENDERED\|ESCORTED\|IMMOBILIZED\|UNCONSCIOUS`], `forbid_scene`, `transform_pin`, `gravity_scale`, `invincible`)* | `backlot-stage`, `backlot-bridge`, `backlot-sdk` | Single owner/TTL/auto-release arbitration layer integrated with `EntityLeaseRegistry`—eliminates split-brain locks and guarantees clean recovery on crash, abort, or unload. |
| **Damage & Impact Hooks *(Tier-2 Capability-Gated / `BacklotCombat`)*** | `on_actor_damaged(ev)` *(bounded Interception Hook with hit context: `was_blocked`, `was_parried`, `was_heavy_attack`, `was_stealth_attack`, `is_unarmed_brawl`, `is_environmental_or_trap`, `weapon_class`; scale/cancel via `DecisionPayload`)*, `on_melee_impact(ev)` | `backlot-bridge`, `backlot-native`, `backlot-sdk`, `BacklotCombat` | Gated behind Tier-2 capability flags so retail LTCG combat detours never block Core stability across GTA VI Title Updates. |
| **Budgeted Simulation & Frame Ticks** *(Implemented, C-ABI v0.7)* | `on_tick_sim(ev)` *(20 Hz fixed-step, 10k Lua instr cap)*, `on_frame(ev)` *(60+ Hz; native always allowed, opt-in `capabilities = ["on_frame"]` & 3k instr cap for Lua)* | `backlot-plugin-abi`, `backlot-sdk`, `backlot-asi` | Responsive combat parries, spell charging, QTE/struggle loops, and native-speed physics plugins with zero-cost idle skipping. |
| **Input & Aiming Primitives** | `host.is_input_pressed(action_str) -> bool`, `host.get_aim_ray() -> { origin, dir, hit_pos, hit_entity }` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Lets abilities and combat mods aim and detect hold-to-charge combos (with control suppression routed through `acquire_channel(..., "control_lock", ...)`). |
| **Health, Armor, Stamina, Impulses & Execution** | `host.apply_damage(target, attacker_opt?, amount, damage_type?, bone_id_opt?)`, `host.heal_actor(actor, amount)`, `host.set_actor_armor(actor, norm)`, `host.set_actor_stamina(actor, norm)`, `host.kill_actor(actor, bypass_lethal_interception?)`, `host.apply_impulse(entity, vx, vy, vz, bone_id_opt?, ragdoll_ms?)`, `host.trigger_ragdoll(actor, duration_ms, stiffness?)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Direct combat, healing, DoTs, knockback, shockwaves, takedowns, and explicit execution/fallback kills when lethal interception is active. |
| **Weapons, Holster, Hostility & Wanted** | `host.get_equipped_weapon(actor)`, `host.holster_weapon(actor)`, `host.draw_weapon(actor)`, `host.give_weapon(actor, weapon_hash, ammo)`, `host.disarm_actor(actor)`, `host.set_actor_hostile(a, b, hostile)`, `host.set_wanted_level(level)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Contextual holstered/drawn hotkey actions, disarming finishers, faction aggro, and bounty/wanted mechanics. |

---

### Group G: Status Effects, Unified Effect Bundles, Stat Modifiers, VFX & Screen FX

| Primitive | Signature (Lua / Manifest / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Composable Stat Modifiers & Unified `[effects.<id>]` Bundles** | `host.set_stat_modifier(actor, key, stat, op, value, ttl_sec?)`, `host.clear_stat_modifier(actor, key)`, declarative `[effects.<id>]` + `host.apply_effect(actor, effect_id, opts?)` *(bundles `Status.*` tags, meter deltas, stat modifiers, and screen FX under one TTL/stack policy)* | `backlot-cast`, `backlot-bridge`, `backlot-sdk` | Keyed, stackable modifiers (`move_speed_mult`, `attack_speed_mult`, `damage_dealt_mult`, `melee_damage_mult`, `damage_taken_mult`, `stamina_regen_mult`, `accuracy_mult`, `ragdoll_resistance`, `noise_mult`) plus leak-proof GAS-style status bundles. |
| **Particle VFX, Surface Shaders, Teleport & Point Lights** | `host.spawn_vfx(asset, fx_name, pos_or_entity, bone_id_opt?, scale?, duration_sec?) -> vfx_id`, `host.stop_vfx(vfx_id)`, `host.spawn_point_light(pos_or_entity, r, g, b, range_m, intensity, duration_sec)`, `host.teleport_entity(entity, x, y, z, heading_opt?)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Native RAGE PTFX, actor-bound surface/status VFX, dynamic lighting, and safe teleports (gravity/invincibility/time-scale/fast-travel routed through Unified Channel Arbiter). |
| **Screen FX, Shake & Fade** | `host.set_screen_fx(key, preset, intensity, ttl_sec?)`, `host.trigger_camera_shake(preset, amplitude, duration_sec)`, `host.fade_screen(to_black, duration_sec)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Intoxication blur, poison/bleed vignette, magic aura tint, heavy-hit shake, and sleep/transition fadeouts. |
| **Game Clock Advance & Time-Skip Hook** | `host.advance_game_clock(delta_game_sec)`, `on_time_skip(ev)` | `backlot-cast`, `backlot-bridge`, `backlot-sdk` | Sleep, jail sentences, and waiting mechanics that fire `GameClockTimer`s and let survival/needs/long-term mods update cleanly. |

---

### Group H: Spatial, Hierarchical Regions (`Region.*`), Time-of-Day & Sound Stimuli

| Primitive | Signature (Lua / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **World Raycast & LOS** | `host.raycast(origin, dir, max_dist_m, mask?) -> { hit, pos, normal, entity }`, `host.has_line_of_sight(a, b) -> bool` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Spell/projectile targeting, teleport validation, stealth detection, witness privacy checks, and off-screen appearance swaps. |
| **Area-of-Effect Queries & Sound Stimuli** | `host.find_entities_in_sphere(x, y, z, radius_m, filter?)`, `host.find_entities_in_cone(origin, dir, length_m, half_angle_deg, filter?)`, `host.emit_sound_stimulus(pos_or_actor, radius_m, stimulus_tag, source_actor?)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | AoE spells, shout/push cones, ally help calls, and bridging RAGE 9's native AI hearing/alert pipeline for loud vs. quiet actions. |
| **Hierarchical Geography (`Region.*`), Time-of-Day & Restricted Zones** | `on_region_changed(ev)`, `host.get_region_at(x, y, z) -> "Region.County.District.Venue"`, `host.get_region_neighbors(region_tag)`, `host.register_custom_location(region_tag, bounds_or_interior)`, `host.get_interior_id(actor)`, `host.is_in_restricted_area(actor)`, `host.get_time_of_day() -> { hour, minute, sec_of_day, day }`, `host.get_weather()`, `host.get_music_beat()` | `backlot-bridge`, `backlot-cast`, `backlot-sdk` | Topology-restricted rumor spread over dotted `Region.*` tags, arrival timers, private vs. public interiors, night-time visibility modifiers (exposing existing `WorldSnapshot.time_of_day_sec`), and beat sync. |
| **Dynamic Anchor Search** | `host.find_nearby_anchors(x, y, z, radius_m, anchor_tag_prefix?) -> [ { id, tag, pos, heading, parent_entity, reserved }, ... ]` | `backlot-bridge`, `backlot-sdk` | Discover nearby `Anchor.Seat.*` / `Anchor.Bed.*` / vehicle anchors dynamically via dotted prefix matching. |

---

### Group I: Economy, Gear Transfer, Stashes, Managed Spawning, Vehicles & Blips

| Primitive | Signature (Lua / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Player Money & Actor Gear/Cash Transfer** | `host.get_player_money() -> integer`, `host.adjust_player_money(delta, reason_tag?) -> bool`, `host.get_actor_weapons(actor)`, `host.transfer_actor_weapon(from, to, weapon_hash)`, `host.take_actor_cash(from, to, amount)`, `host.drop_actor_weapon(actor, weapon_hash)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Services, shops, bribes, bounties, and robbery/confiscation loops where robbed gear/cash is physically recoverable from the robber or a stash. |
| **Managed Spawning & Lockable Stash Containers** | `host.spawn_actor(archetype_hash, x, y, z, heading, opts?) -> handle`, `host.spawn_prop(model_hash, x, y, z, rot, opts?) -> handle`, `host.despawn_entity(handle)`, managed stash container + `on_container_opened(ev)` / `on_lock_attempt_failed(ev)` | `backlot-bridge`, `backlot-native`, `backlot-sdk`, `backlot-asi` | Plugin-owned NPCs, furniture/props, gear-recovery chests, and summoned entities with per-plugin caps and automatic cleanup on unload. |
| **Vehicle Control** | `host.enter_vehicle(actor, vehicle, seat_idx)`, `host.exit_vehicle(actor)`, `host.set_vehicle_locked(vehicle, locked)`, `host.set_vehicle_engine(vehicle, running)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Car scenes, companion boarding, taxi/chauffeur mods, and vehicle rescues/captures. |
| **Map Blips, Waypoints & Active Objective** | `host.create_blip(id, pos_or_entity, icon, color, label)`, `host.remove_blip(id)`, `host.get_waypoint() -> { active, x, y, z }`, `host.get_active_objective_pos()` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Quest markers, companion tracking, pickup/drop-off points, and immersive/voiced navigation trackers. |

---

### Group J: Streaming Pre-Warm, Controller-First Menus/QTEs & Spatial Audio (`BacklotAudio`)

| Primitive | Signature (Lua / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Anim Dict & Model Pre-Warm** | `host.request_anim_dict(dict)`, `host.is_anim_dict_loaded(dict) -> bool`, `host.release_anim_dict(dict)` *(plus `request_model` / `is_model_loaded` / `release_model`)* | `backlot-bridge`, `backlot-sdk`, `backlot-asi` | Per-plugin refcounted async streaming pre-warm so scenes, spawned actors, and abilities never T-pose or hitch. |
| **Native Audio Cues + Post-Launch `BacklotAudio` Module** | `host.play_audio_cue(actor_or_pos, cue_str, volume?)` *(Core native)*; optional post-launch `BacklotAudio`: `play_pack_audio(actor_or_pos, rel_ogg_wav_path, opts?) -> handle`, `set_audio_volume/pitch`, `stop_audio`, looping, Voice/SFX buses, scene footstep muting, and declarative Voice Profile packs *(pitch/archetype match, intensity buckets, `muffled` track, `same_voice_cross_talk` guard)* | `backlot-sdk`, `BacklotAudio` *(optional post-launch module)* | Keeps Core lean pre-launch while specifying the exact Day-1 `.ogg`/`.wav` spatial audio & Voice Pack contract. |
| **Controller-First Hotkeys, Modals, QTEs & Tactical HUD** | Human key names (`"F4"`, `"Shift+K"`) + **gamepad chords** (`"LB+DPadDown"`) in `HotkeyRegistry` & `menu.toml`; `host.show_toast`, `host.show_subtitle`, `host.show_choice_modal(..., opts?)` *(cancellable, D-pad/face-button nav)*, `host.start_qte(id, { sequence, timeout_sec, prompt_text?, cancel_on_wrong? })` + `on_qte_result(ev)` *(RAGE glyphs for KB+M & gamepad)*, `host.set_hud_panel(id, lines, pos?)`, `host.is_ui_busy()` | `backlot-menu`, `backlot-sdk`, `backlot-asi` | Full gamepad + KB/M parity for GTA VI PC players, grapple/escape QTEs, pinned combat/status logs, and menu-open hotkey gating. |
| **Dynamic High-Density Menu Lifecycle (`backlot-menu`)** | Raise `MAX_MENU_ITEMS` (`256 -> 4096`), Lua `choice` dropdowns, `read_only` dynamic rows, tooltips/disabled state, pagination/subpages, `repeat = "role"` templates, `on_menu_open(ev)` + `host.update_menu_item(...)` | `backlot-menu`, `backlot-sdk`, `backlot-asi` | Powers large configuration/fame/in-scene director menus cleanly without hitting item caps. |
| **Dynamic L2 Street-Interaction Sets & World Widgets** | `host.set_actor_interaction_options(actor, options_tbl)`, `host.set_world_widget(id, pos_or_actor, { label?, bar_norm?, color?, icon? })`, `host.clear_world_widget(id)`, `host.spawn_floating_text(pos, text, color, duration_sec)` | `backlot-menu`, `backlot-sdk`, `backlot-asi` | Contextual L2 focus actions (*Chat*, *Bribe*, *Intimidate*, *Recruit*), overhead NPC status bars, and floating numbers. |

---

### Group K: Natural NPC Interactions, Speech Queue, Crime & Privacy

| Primitive | Signature (Lua / Manifest / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Native Ambient Speech, Queue & Voice Lip-Sync** | `host.play_ambient_speech(actor, speech_name, voice_opt?, param?)`, `host.speak_line(actor, audio_path_or_cue, subtitle_opt?, lip_sync_opt?)`, `host.is_actor_speaking(actor) -> bool`, `on_speech_ended(ev)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Native RAGE street speech + `.wav`/`.ogg` TTS/voice lines with lip-sync and clean serialization so multi-NPC banter never overlaps. |
| **AI-NPC Localhost Context Bridge** | Capability-gated `localhost_ipc` JSON-RPC / WebSocket feed exposing nearby NPC profiles, relationships, rumors, wearables, venue & recent events + accepting dialogue/expression/gesture/navigation actions | `backlot-asi`, `backlot-sdk` | Turns Backlot into a clean host for local LLM/TTS/STT companion apps without each mod writing its own C++ DLL hook. |
| **Autonomous NPC-to-NPC Encounters** | `[scenes.trigger] mode = "npc_autonomous"` *(LOD-ring budgeted)* + `host.queue_actor_sequence(actor, steps_tbl, on_done_id?)` | `backlot-stage`, `backlot-cast`, `backlot-sdk` | Lets NPCs naturally initiate conversations, arguments, social interactions, muggings, or private scenes *with each other*—and chain multi-step ambient routines cleanly. |
| **Crime, Arrest & Native Perception Bridge** | Tier-0 script queries + `host.report_crime(suspect, crime_kind, witness_opt?)`, `host.trigger_arrest(actor, opts?)`; **Tier-2 optional** `on_shocking_event(ev)` (`CEventShocking*` / `on_player_aimed_at_actor` / `on_crime_observed`) | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Safe Day-1 crime/arrest triggers with optional Tier-2 native `CEvent` interception once retail vtables are verified. |
| **Door Locking** | `host.set_door_locked(door_hash, locked)` *(MLO `set_interior_light` deferred out of Core)* | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Lock motel/apartment doors for private scenes or stealth heists cleanly via RAGE door natives. |

---

### Group L: Unified `StateBag`, Dotted GameplayTags, Multi-Slot Furniture & Cross-Mod Bus

| Primitive | Signature (Lua / Manifest / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Unified `StateBag` API (FiveM/RedM Model)** | `host.state_get(target, key)`, `host.state_set(target, key, val, { persist?, shared?, ttl_sec? })`, `on_state_changed(ev)` *(prefix-filtered; `target` = `world\|plugin\|actor\|vehicle\|scene`)* | `backlot-cast`, `backlot-stage`, `backlot-sdk`, `backlot-asi` | Replaces separate `save_data`, `actor_data`, `shared_state`, `scene_context`, and keyed OR-flags with one orthogonal KV/cosave/TTL engine. |
| **Dotted Hierarchical GameplayTag Trie** | `host.has_tag(target, "Prefix.Sub")`, `host.add_tag(target, tag, ttl_sec?)`, `host.remove_tag(target, tag)` *(unifies `Status.*`, `Anchor.*`, `Event.*`, `Region.*`, `BodyZone.*`)* | `backlot-bridge`, `backlot-stage`, `backlot-cast`, `backlot-sdk` | One prefix-matching tag engine across `[[anim_layers]]`, `[[overrides]]`, `[[distributions]]`, anchors, events, and regions. |
| **Observer vs. Interception Scene Hooks & Filtered Subscriptions** | Interception: `on_scene_preparing(ev)` / `on_scene_node_entering(ev)` *(bounded `DecisionPayload`)*; Observer: `on_scene_node_changed(ev)`, `on_scene_keyframe(ev)`, `on_scene_window(ev)`, `on_save_game`/`on_load_game`/`on_game_paused`/`on_game_resumed`; registration filters (`{ topic?, scene_hash?, actor? }`) | `backlot-stage`, `backlot-sdk`, `backlot-asi` | Lets addons veto/adjust before commit, skip firing Lua on unrelated ambient scenes, and cleanly handle save/load/pause. |
| **Multi-Slot `[[anchor_models]]`** | `[[anchor_models]]` (`model_hashes`, multiple `slots = [{ tag = "Anchor.Bed.Double", offset_local, yaw_deg }]`, tilt/clearance validation, occupancy + interaction blocking) | `backlot-stage`, `backlot-bridge`, `backlot-sdk` | One bed/couch/table model exposes multiple typed dotted-tag slots and prevents NPCs from hijacking occupied furniture mid-scene. |
| **Structured Events, Sync RPC, Presence & Manual Consequence Dispatch** | Structured table/string/number payloads on `host.emit_event` / `on_custom_event`, synchronous `export`/`call_export`, `host.is_plugin_loaded(id)` / `host.is_pack_loaded(id)`, `host.resolve_consequences(actor, category)` *(non-lethal dispatch)* | `backlot-stage`, `backlot-sdk`, `backlot-asi` | Multi-field pub/sub without `u64`-hash side-channels, soft-dependency branching, and non-lethal defeat/surrender consequence dispatch. |
| **Presets, i18n, Structured Logging & Haptics IPC** | `host.export_preset(name, data)` / `host.import_preset(name)` *(sandboxed to `%LOCALAPPDATA%\Backlot\user\presets\<plugin_id>\`)*, `host.get_locale()` + `locales/<lang>.toml`, `host.log(level, category, msg)`, sanitized scene/contact telemetry on `localhost_ipc` | `backlot-sdk`, `backlot-asi` | Cross-save user profile sharing, multi-language plugins, structured debug logs, and external peripheral/haptic integration (Buttplug.io / Lovense). |
| **Build-Locked Raw Native Escape Hatch *(Post-Launch Stage 11)*** | `host.invoke_native(canonical_hash, arg_sig, ...)` *(requires `capabilities = ["raw_natives"]` + explicit arg-type signature + `NativeCrossmap` PE build-stamp match, fail-closed `AbiMismatch`)* | `backlot-native`, `backlot-sdk` | Safe power-user escape hatch executing inside hosted `scrThread` (`run_as`) without silent CTDs after Title Updates. |

---

### Group M: Physics, Corridor v2, Ambient Springs & C-ABI `v0.9` Modular Interfaces

| Primitive | Signature (Manifest / Lua / C-ABI `v0.9`) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Scale-Safe `BonePoseOverride.local_scale`** | Optional `local_scale: Option<[f32; 3]>` on `BonePoseOverride` + `ScaleX/Y/Z` channels in `ContactDriverChannel` *(restricted to leaf/deform bones or scale-stripped child matrix propagation)* | `backlot-bridge`, `backlot-stage`, `backlot-native` | Supports soft-tissue squash/bulge without warping child limbs or attached props. |
| **Corridor v2 & Aggregated Contact Queries** | Multi-waypoint bone-anchored spline paths (`[[sockets.waypoints]]` with corner smoothing), optional multi-pair proximity/cone auto-binding, `host.get_active_contacts(scene, actor_a, actor_b?)` | `backlot-stage`, `backlot-sdk` | Accurate curved-path chain conformance across torso/neck bends and semantic pairwise contact queries driving audio, expressions, and gameplay meters. |
| **Role-Scoped Drivers, Spring Impulses & Opt-In `AmbientSpringRunner`** | Role-scoped `[[contact_drivers]]` (plus velocity-hysteresis / noise inputs), peak-impact impulse injection into `ActorSpringBoneRuntime::step` (with coupled/staggered channels), `SpringBoneSpec` extensions (`scope = "in_scene_only" \| "always_on" \| "out_of_scene_only"`, `condition: LayerConditionNode`, `linear_gain` / `rot_gain`, `collider_radius_m` + `collide_with`), LOD-gated `AmbientSpringRunner` (`LodRing::Active`, player-prioritized cap, custom/non-RAGE bones by default, auto-skips `DEAD`/`RAGDOLL`/`CUTSCENE`) | `backlot-stage`, `backlot-sdk`, `backlot-asi` | Enables PPA-class impact physics and opt-in CBPC-class custom holster/accessory/body spring physics without fighting RAGE 9 Euphoria or vanilla cloth. |
| **C-ABI `v0.9` `query_interface`, Live Bone Read/Write & 3D Debug Draw** | Fix `v0.8` ABI signatures (`unsafe extern "C" fn(...) -> u32` + versioned `GtaContactTelemetryV1`), add `query_interface(iface_id, min_ver, out_ptr)` domain tables (`GtaStageApiV1`, `GtaCastApiV1`, `GtaPhysicsApiV1`, `GtaDebugDrawApiV1`) + `HookPayloadView`, read-only live world bone transforms (`get_actor_bone_world`), lease-gated `apply_bone_pose_overrides`, and lightweight 3D wireframe/sphere/line debug draw | `backlot-plugin-abi`, `backlot-sdk`, `backlot-asi` | Scales cleanly without bloating a monolithic vtable and lets native C++/Rust physics plugins run custom `OnFrame` solvers without raw skeleton memory hacks. *(Full 2K UV normal-mapped DX12 fluid/drip rendering remains in an optional post-launch `BacklotVisuals` plugin.)* |

---

## 5. Modder Ergonomics: Optimizing for the 90% Path (Lua + Blender)

Most GTA modders fall into two primary creative workflows, with native C++/Rust/C# serving as the high-performance escape hatch:

### 1. Animators & Scene Creators (Blender + `manifest.toml` — Zero Code Required)
* **Visual 1-Click Blender Add-on Panel *(Shipped in `72b4f68d`)***: `tools/blender/backlot_export.py` ships the 3-box N-Panel (`Setup Actor Role`, `Add Contact Pin`, `Mark Node`, `Add Action Window`, `Add Event Keyframe`, `Export & Lint Pack`, `Preview in Backlot Studio`, `Import Studio Nudges`) plus `anchor:` markers.
* **3D Live Studio & Body-Size Audit CLI *(Shipped in `72b4f68d`)***: `backlot-cli studio` (100% offline 3D viewport, translucent body volumes, Stress Matrix tab, clickable Scene State Graph, persistent/live nudges) and `backlot-cli audit` (5-build 7/25-pair 3D FK/IK + 16-volume proxy sweeper + 4-panel SVG contact sheets).
* **Next (Sprint A/B):** Split-manifest / `include = [...]` so Blender re-export writes `generated.scenes.toml` without clobbering hand-edited triggers, edges, garments, or drivers in `manifest.toml`; live inline Blender validation badges; `backlot-cli new <pack|plugin>` scaffolding; `dx`/`dyaw` sliders in `CreatorOverlayState`; and a bundled one-click starter `.blend` rig file.

### 2. Gameplay & System Modders (Lua 5.4 + Declarative TOML — Zero Compiler Required)
* **Full Feature Parity in Lua 5.4:** Every gameplay archetype in Section 3 (living-world social encounters, combat, status/lifestyle extensions, abilities, companions, quests) should be 100% buildable with `plugin.lua` + `plugin.toml` + `menu.toml` + `manifest.toml`.
* **First-Class LuaLS Type Stubs *(Shipped — [`types/backlot.lua`](../types/backlot.lua))***: `---@meta` annotations covering all `host.*` functions, hooks, and return tables for instant VS Code, Cursor, Neovim, and AI-agent accuracy.
* **Ergonomic Lua Runtime & Helpers (Sprint A):** Budget-enforced cooperative coroutine task helper (`backlot.spawn(function(ctx) ctx:wait_sec(...); ctx:wait_event(...) end)` with `LUA_MASKCOUNT` attached to child threads), non-ReDoS O(N) string helpers (`string.split`/`trim`/`replace`/`starts_with`), `host.try_call(fn)` (catches Lua/RPC errors while propagating `BudgetExceeded`), filtered hook subscriptions (`{ topic?, scene_hash?, actor? }`), surface toasts when the circuit breaker trips, and dropping redundant `host.verify_view_epoch(ev.tick)` template boilerplate.
* **Fast Iteration & TDD Loop:** Live hot-reload for **both** `/packs` and Lua `/plugins` (`on_reload_save`/`on_reload_restore`), **`backlot-cli test <plugin_dir>`** (`MockWorld` Lua unit/scenario test runner), and Stage 10C in-game developer console + Lua REPL (`help`, `mods`, `profile`, `emit`, `reload`, `lua <expr>`).

---

## 6B. Auto-Boot Startup Self-Test & On-Demand In-Game Diagnostic Suite

To ensure every exposed Rust, Lua, and C-ABI primitive actually works in real game builds (and after every Rockstar patch) while giving mod authors instant load-order diagnostics:

1. **Fast Automatic Boot Self-Test (runs automatically on Backlot initialization, < 5 ms):**
   * Runs non-intrusively during `Backlot.asi` boot (configurable via `user/overrides.toml`, enabled by default).
   * Verifies: single-player / anti-cheat gate state, active `GameBridge` capability tier (`Tier 0 / 1 / 2`), `AddressLib` (`BLAL`) & `NativeCrossmap` (`BLCM`) checksum/build match, `GTASIM1` sidecar directory read/write health, Lua 5.4 sandbox budget/rollback sanity, and loaded pack/plugin quarantine summary.
   * Writes a structured JSON report to `%LOCALAPPDATA%\Backlot\logs\boot_selftest.json` (readable by `backlot-cli doctor` and Studio IPC) and only surfaces an in-game warning toast if a check fails or degrades.
2. **Detailed On-Demand Modder Self-Test Suite (`backlot_selftest.lua` + `selftest.dll`):**
   * Triggerable from the Pause Menu diagnostics tab, developer console (`selftest`), or Studio IPC (`127.0.0.1:7878`).
   * Exercises every exposed Lua & C-ABI primitive end-to-end (actor/vehicle/clock/delta queries, custom meters, status tags, wearables & BOLO, entity leases & preemption, consequence proposals, persistent game timers, tiered `on_tick_1hz`/`on_tick_sim`/`on_frame` cadences, scene trigger + clean teardown, and transactional error rollback).
   * Outputs a per-primitive pass/fail/latency JSON report so both Backlot maintainers (after GTA VI Title Updates) and mod authors (debugging pack/plugin conflicts) can verify the entire stack in seconds.

### 3. Native & Engine Modders (C++17 / Rust / C#)
* Maintain strict C-ABI backward compatibility (`plugin_sdk.h`, `backlot_sdk.hpp`, `backlot-plugin-abi`, `BacklotSdk.cs`), expose `OnFrame` for native-speed physics/rendering, and keep `AddressLib` + `NativeCrossmap` available for optional heavy modules (`BacklotVisuals`, `BacklotAudio`, `BacklotCombat`).

---

## 6. Dual Human + AI Agent Documentation Architecture

A large share of mods will be authored collaboratively with AI coding agents (Claude, Gemini, Cursor, Codex), while human creators browse web docs and cookbooks. **Human docs and AI docs must be generated from one single source of truth so they never drift.**

### Single Source of Truth Pipeline (ABI + Wrappers + Docs)
Define every `host.*` function, `HookKind`, `LeaseScope`, `Channel`, `StatModifier`, and `manifest.toml` block in one canonical machine-readable API catalog (`schemas/sdk_api.json`, verified in CI against `crates/backlot-sdk`). A CLI generator (`backlot-cli export-docs` / `export-abi`) produces **both** the ABI/language bindings (`backlot-plugin-abi`, `include/plugin_sdk.h`, `include/backlot_sdk.hpp`, `include/BacklotSdk.cs`) **and** all four doc outputs automatically so zero version drift occurs:

1. **`types/backlot.lua` (`---@meta` LuaLS stubs)** — Instant IDE autocomplete for humans and zero-hallucination signatures for AI agents.
2. **`docs/api-reference.md` (Human mdBook Reference)** — Searchable per-function reference grouped by domain with parameter types, return table schemas, lease requirements, and edge cases.
3. **`docs/llms.txt` (Compact AI Index, < 4 KB)** — Fast entry-point map linking schemas, CLI verification commands (`--format json`), and hook/API summaries.
4. **`docs/llms-full.txt` (Self-Contained AI Context Bundle)** — Single concatenated file containing the full Lua & C-ABI reference, JSON schemas, lint error codes, and canonical examples so an AI agent can ingest the entire SDK in one read.
5. **Distributable Agent Skill (`.agents/skills/gta-scene-modding/` & Cursor/Claude rules in `Backlot-Creator-SDK`)** — Packaged inside the Creator SDK zip so modders can drop it into their editor and immediately generate valid, lint-clean packs and Lua plugins verified by `backlot-cli lint`, `sim`, and `conformance`.

### Human Docs Site Layout (Task-First, Not Crate-First)
Organize the public docs site (`mdBook`) by **what the creator is trying to build**, not by Rust crate internals:
* **5-Minute Quickstarts:** First Blender animation pack · First Lua plugin · First `menu.toml` + hotkey.
* **Genre Cookbooks (Tested Vertical Slices):**
  1. *Combat & Martial Arts* (parry window + `on_actor_damaged` + `apply_impulse` + camera shake + slow-mo)
  2. *Living-World Social & Multi-Actor Encounters* (`show_choice_modal` + money + `snapshot/restore_appearance` + alignment nudge + privacy/witness check + `GameClockTimer`)
  3. *Status Effects & Lifestyle Extensions* (native condition mirroring + `custom_meter` decay + `stat_modifier` + `[[anim_layers]]` + screen FX + `on_time_skip`)
  4. *Abilities & Superpowers* (`on_tick_sim` + `get_aim_ray` + `spawn_vfx` + `find_entities_in_sphere` + `apply_impulse` + `set_time_scale`)
  5. *Zero-Pop-In Persistent NPCs* (`on_entity_created` + `base_signature` + `set_actor_data` + `is_entity_on_screen` deferral)
* **Complete Reference:** Auto-generated Lua `host.*` & C-ABI v0.7 tables, `manifest.toml` / `plugin.toml` / `menu.toml` schemas, and lint/audit codes (`E0200`–`E0229`, `E1001`–`E1007`).
* **Verification Loop:** Every tutorial ends with the exact `backlot-cli lint`, `sim`, `conformance`, and Live Studio commands to prove the mod works headless before launching the game.

---

## 7. Recommended Rollout Order

To stay lean, RAGE-native-friendly, and 100% verifiable against `MockBridge` before GTA VI PC ships:

1. **Sprint A — Orthogonal Core Foundations, Lua Ergonomics & Single-Source ABI/Docs Codegen:**
   * **Four orthogonal foundations:** Unified **`StateBag`** (`state_get`/`state_set`/`on_state_changed`), Unified **Keyed Channel Arbiter** (`acquire_channel`/`release_channel` integrated with `EntityLeaseRegistry`), **Dotted GameplayTag Trie** (`Status.*`, `Anchor.*`, `Event.*`, `Region.*`, `BodyZone.*`), and **Single-Truth `GarmentState`** (deriving `WearableFlags`/BOLO/zone exposure).
   * **RAGE 9 thin read/cast exposure + pull queries:** Move cold datasets out of `HookQueryState` into read views; expose `get_actor_identity`, extended posture/activity flags, `get_time_of_day`, `get_skeleton_metrics`, `get_active_scene`, `get/adjust_relationship`, `get/record_rumor`, `get_lod_ring`, `get_music_beat`, `get_player_companions`, `list_tracked_actors`, `ActorProfile.base_signature`, `on_region_changed` + hierarchical `Region.*`, composable `stat_modifiers` & `[effects.*]`, `advance_game_clock` + `on_time_skip`, structured `emit_event` + sync `export`/`call_export`, `is_plugin_loaded`/`is_pack_loaded`, manual `resolve_consequences`, presets/i18n/logging.
   * **DX & ABI hygiene:** Fix `v0.8` ABI signatures, adopt `v0.9` `query_interface` + `HookPayloadView` + single-source `schemas/sdk_api.json` codegen (ABI + headers + docs); add Lua cooperative task helper (`backlot.spawn`), O(N) string helpers, `host.try_call`, filtered hooks, live Lua plugin hot-reload, circuit-breaker toasts, split-manifest `include = [...]` for Blender safety, `backlot-cli new`, `backlot-cli test <plugin_dir>` (`MockWorld` TDD runner), and in-game console + Lua REPL.
2. **Sprint B — Modern Scene Director, Multi-Slot Furniture, Wardrobe & Controller-First UI:**
   * Cross-pack reverse-edge graph injection (`origin` + `soft = true`), generic `[[patches]]`, shortest-path `navigate_to_node`, 3-role semantic `[actions.*]`, `[[sequences]]`, `auto_transitions` + `stall_scene_transition`, Observer vs. bounded Interception hook split (`on_scene_preparing`/`on_scene_node_entering`), `replace_scene_actor`, `transition_to_scene`, `relocate_scene`, `spectator_takeover`, `queue_trigger_scene(..., opts)`, role auto-sorting, and multi-slot dotted-tag `[[anchor_models]]`.
   * Wardrobe, economy & safe Tier-0/1 world hooks: `get_garment_info`, per-item `always_remove`/`never_remove`, `is_body_zone_exposed`, `on_outfit_changed`/`on_item_equipped`, decals (read/stack/TTL/swim-clean) + native RAGE wetness/sweat/dirt scalars, actor weapon/cash transfer & stash containers, 4-layer channel-masked facial mixer + mouth arbitration, `set_actor_follow`, safe first-tick `on_entity_streamed_in`, `on_combat_state_changed`/`on_actor_weapon_changed`/`on_fall_landed`/`on_ragdoll_changed`, `emit_sound_stimulus`, `report_crime`/`trigger_arrest`.
   * **Controller-first UI:** Human key names + gamepad chords (`"LB+DPadDown"`) in `HotkeyRegistry`/`menu.toml`, D-pad/face-button navigation + RAGE glyphs for `DrawerMenuBackend`, cancellable `show_choice_modal`, `start_qte` + non-blocking tactical HUD, `MAX_MENU_ITEMS` (`256 -> 4096`) + dynamic `on_menu_open`/`update_menu_item`/`repeat = "role"`, and `dx`/`dyaw` sliders in `CreatorOverlayState`.
3. **Sprint C — Physics / Corridor v2, Ambient Springs & C-ABI `v0.9` Native Pose/Debug:**
   * Scale-safe `BonePoseOverride.local_scale` (leaf/deform bones or scale-stripped child propagation) + `heel_offset_mm` alignment, Corridor v2 multi-waypoint splines + auto-binding + `get_active_contacts`, role-scoped `[[contact_drivers]]` + spring-bone impact impulses, CBPC-style `SpringBoneSpec` extensions (`scope`, `condition`, `linear_gain`/`rot_gain`, colliders) + opt-in LOD-gated `AmbientSpringRunner` (custom/non-RAGE bones by default, auto-skips `DEAD`/`RAGDOLL`/`CUTSCENE`).
   * C-ABI `v0.9` `GtaPhysicsApiV1` (read-only live world bone transforms + lease-gated `apply_bone_pose_overrides`), `GtaDebugDrawApiV1` (3D wireframe/sphere/line gizmos), and `localhost_ipc` scene/contact telemetry (AI-NPCs & external haptics).
4. **Post-Launch (Stage 11 & Optional Modules):**
   * **Optional Modules:** `BacklotAudio` (handle-based spatial `.wav`/`.ogg` + Voice Packs), `BacklotCombat` (Tier-2 capability-gated `on_actor_damaged`/`on_melee_impact`/`on_item_consumed`/`CEvent*` `on_shocking_event` detours), `BacklotVisuals` (DX12 2K UV normal-mapped fluid/drip shaders), and build-locked `host.invoke_native` (`scrThread` `run_as`).
   * **Player Safety & Modpack Suite:** In-game **Backlot Manager** tab (quarantined packs, hotkey conflicts, `ContentRating` SFW/Mature filter, `override_priority_deltas` UI), raising `MAX_PLUGIN_COSAVE_PLUGINS` (> 64) + orphan cosave/world cleanup on mod uninstall, layered `modpack_overrides.toml` < `user/overrides.toml`, `backlot-cli doctor --bundle`, and signed `store/mods.toml` CLI installer.
