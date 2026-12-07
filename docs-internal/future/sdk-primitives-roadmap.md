# Backlot SDK Primitives, Mod Archetype Coverage & Docs Strategy

> **Historical Design Blueprint (Stage 10C):** Archived under `docs-internal/future/`. For live SDK surface and current status, see `docs/src/content/docs/plugins/plugin-sdk-guide.mdx` and `docs/src/content/docs/contributing/roadmap.md`.

This document is the comprehensive blueprint for **every engine primitive, hook, authoring tool, and documentation surface** Backlot Core should expose so modders (and AI coding agents) can build virtually any single-player gameplay or animation mod cleanly—without touching raw RAGE memory or conflicting with other mods.

It accompanies Stage 10C in [`docs/src/content/docs/contributing/roadmap.md`](../../docs/src/content/docs/contributing/roadmap.md).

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

1. **Observe Native Pipelines First:** Where RAGE 9 already computes state—such as wearable/BOLO recognition (removing a described hat, glasses, or mask), player rested/tired/hungry/workout states, weapon aiming, reckless driving, witnessed crimes, shocking events, scenario occupancy, or relationship groups—`Rage9Bridge` reads Rockstar's native state into `WorldSnapshot` and forwards native events to plugins. No duplicate raycasts, no competing duplicate survival HUDs, and no fighting Rockstar's AI.
2. **Act Through Rockstar's Own Natives & Intercept Cleanly (`"pass_through"` vs. `"handled"`):** When a plugin removes a wearable (`set_wearable`), modifies a native condition stat (e.g., resting or eating at a modded venue), or hooks a shocking event, `Rage9Bridge` invokes RAGE 9's native setters so Rockstar's own police recognition, physique, and HUD stay 100% in sync. Plugins return `"pass_through"` by default so native GTA VI reactions run untouched, and only return `"handled"` when intentionally layering custom behavior.
3. **Extend Where RAGE 9 Stops:** For mechanics Rockstar does not natively model (custom ability systems, custom mod-specific meters, per-NPC condition tracking where Rockstar only tracks the player, custom factions, or `MockBridge` headless testing), Backlot's own `ActorSim`, `custom_meters`, `[[distributions]]`, `[[anim_layers]]`, shared state bags, and Lua/C-ABI hooks provide the full extension layer.

---

## 3. Mod Archetype Coverage Matrix

Before listing individual APIs, this matrix verifies that every major single-player mod archetype has a complete, end-to-end primitive stack in Backlot:

| Mod Archetype | Already Built in Backlot | New Primitives Needed (Groups Below) |
| :--- | :--- | :--- |
| **Multi-Actor Choreographed & Social Encounters** | Multi-actor Blender `.bclip` + regional Two-Bone IK (`SkeletonMetrics` volumes, `[sockets]`, `bone_to_bone` anchors, `[contact_profiles]`), `WearableFlags`, `WitnessEvent` + `MASKED`, `GameClockTimer`, moving-vehicle anchors, `ConsequenceRegistry` + `OnPreDeath` handoffs | Live alignment nudges & playback-rate/role-swap control (**B/C**), `swap_variation` + snapshot/restore (**B**), choice/negotiation modals (**J**), player money (**I**), vehicle seat/door control (**I**), body decals/overlays (**B**), managed actor/prop spawning (**I**), pack-bundled spatial audio (**J**) |
| **Combat, Martial Arts, Grappling & Stealth** | `win:hit`/`win:parry`/`win:branch_input` action windows, `OnPreDeath`, `SetLethalInterception`, `SetBidirectionalPacify`, `SetEuphoriaStiffness`, `SetPairwiseNoCollision`, `allow_combat_or_downed` | `OnActorDamaged` / `OnMeleeImpact` hooks with modify/cancel (**F**), `OnTickSim` (shipped v0.7) + control suppression & aim ray (**F**), `apply_damage` / `heal` / `apply_impulse` / `trigger_ragdoll` (**F**), weapon & hostility/wanted APIs (**F**), LOS & stealth noise (**H**) |
| **Status Effects, Lifestyle Extensions & Medical** | `custom_meters` (with `decay_per_sec`, `min`, `max`), `status_tags` with expiry, `GameClockTimer`, `[[anim_layers]]` (limping/fatigued/shivering overlays) | Native RAGE 9 condition/lifestyle stat mirroring (rested/fatigue, hunger, fitness), composable named `stat_modifiers` (`move_speed`, `damage_taken`, `stamina_regen`, etc.) (**G**), screen post-FX, camera shake & screen fade (**G**), `advance_game_clock` + `OnTimeSkip` (**G**), body decals (**B**), weather/interior context (**H**) |
| **Abilities, Superpowers & Sci-Fi Systems** | `HotkeyRegistry`, `custom_meters` (energy/resource pools), `[[anim_layers]]`, `AttachProp`, `SetCinematicCamera` | PTFX particle VFX & point lights (**G**), `raycast` + sphere/cone AoE entity queries (**H**), `apply_impulse`, `teleport_entity`, `set_entity_gravity`, `set_entity_invincible`, composable `set_time_scale` (**F/G**), `OnTickSim` (shipped v0.7) + `get_aim_ray` + `suppress_control_action` (**F**), managed summoning (**I**) |
| **Companions, Factions, Quests & Economy** | 3-tier `ActorTier::Vip`, `WorldChronicle`, `RelationshipMemory`, `UiRegistry` prompts/radial/menus, `GTASIM1` cosave | `get/adjust_relationship` + `get/record_rumor` + faction/territory relations (**D**), lease-checked navigation/gaze/expressions/props (**E**), actor-bound cosave (**E**), task chains & panic/flee overrides (**K**), player money, blips/waypoints, choice modals, managed spawning & vehicle seats (**I/J**) |
| **Natural Ambient & AI-Driven NPC Interactions** | `OnL2Prompt`, `WitnessEvent`, `WorldChronicle`, `PersonalityTraits`, localhost Studio IPC, `localhost_ipc` capability | Native ambient speech lines & TTS voice + lip-sync playback (**K**), AI-NPC structured context/action localhost bridge (**K**), dynamic multi-option L2 street-interaction sets (**J**), autonomous NPC-to-NPC encounter triggers (**K**), native RAGE 9 shocking & threat event hooks (**K**) |
| **Arrests, Surrender & Restraint Interop** | `OnPreDeath`, `SetLethalInterception`, `SetBidirectionalPacify`, `ConsequenceRegistry`, `WearableFlags` | Standardized lease-scoped **Actor Agency/Restraint Flags** (`HANDS_BOUND`, `GAGGED`, `BLINDFOLDED`, `SURRENDERED`, `ESCORTED`, `IMMOBILIZED`) (**K**), vehicle seat/door control (**I**), door locking (**K**) |
| **Addon Ecosystems & Cross-Mod Interop** | `OnSceneStart`/`OnSceneEnd`, `OnCustomEvent`, `[[distributions]]`, `[[overrides]]`, `[sockets]` | Mid-scene hooks (`OnSceneNodeChanged`, `OnSceneKeyframe`, `OnSceneWindow`) (**L**), `[[anchor_models]]` furniture auto-mapping (**L**), entity shared state bags (**L**), save/load/pause lifecycle hooks (**L**), world-space HUD widgets / floating numbers (**J**), capability-gated `invoke_native` escape hatch (**L**) |

---

## 4. Complete Primitive Catalog

Proposed Lua `host.*` APIs (with matching C-ABI v0.7+ vtable / hook equivalents for native C++17, Rust, and C# plugins).

### Group A: Entity Lifecycle, Identity & Visibility

| Primitive | Signature (Lua / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Entity Created / Removed Hooks** | `on_entity_created(ev)`, `on_entity_removed(ev)` | `backlot-bridge`, `backlot-native`, `backlot-sdk`, `backlot-asi` | Fires when a ped, vehicle, or prop enters/leaves the pool (pre-visibility on RAGE 9). Zero-pop-in spawn initialization and clean teardown. |
| **Pre-Override Base Signature** | `ActorProfile.base_signature: Option<ActorSignature>` | `backlot-cast` | Preserves Rockstar's original archetype/skeleton/outfit signature before mod overrides so VIP/Promoted NPCs reliably re-match on stream-in. |
| **Visibility & LOD Ring Queries** | `host.is_entity_on_screen(handle) -> bool`, `host.get_lod_ring(handle) -> "active" \| "near_ambient" \| "far_ambient" \| nil` | `backlot-bridge`, `backlot-cast`, `backlot-sdk` | Gate discrete appearance swaps to off-screen frames and pre-warm assets in `far_ambient` (> 50m). |

---

### Group B: Appearance, Wearables, Decals & Skeleton Metrics

| Primitive | Signature (Lua) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Variation Swap** | `host.swap_variation(actor, slot, drawable, texture)` | `backlot-sdk`, `backlot-asi` | Exposes existing `SceneCommand::SwapVariation` for disguises, uniforms, and outfit presets outside full scenes. |
| **Appearance Snapshot / Restore** | `host.snapshot_appearance(actor, tag_str)`, `host.restore_appearance(actor, tag_str)` | `backlot-bridge`, `backlot-sdk`, `backlot-asi` | Plugin-scoped appearance snapshots so temporary disguises or scene outfit swaps always restore cleanly on abort or save/load. |
| **Read Skeleton Metrics** | `host.get_skeleton_metrics(actor) -> { pelvis_height_mm, shoulder_height_mm, arm_span_mm, chest_depth_mm, belly_depth_mm, pelvis_depth_mm, hip_width_mm, arm_radius_mm, thigh_radius_mm, hash, ... }` | `backlot-sdk`, `backlot-asi` | Exposes the regional body measurements already computed in `SkeletonMetrics` for height/build-aware interactions, framing, and prop placement. |
| **Body Decals & Overlays** | `host.apply_actor_decal(actor, decal_tag, bone_id_opt?, intensity?)`, `host.clear_actor_decals(actor, decal_tag_opt?)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Sweat, blood, bruises, mud, burns, or custom overlays for combat, medical, workout, and realism mods. |
| **Appearance Lease Scope** | `LeaseScope::Appearance` in `host.acquire_lease(...)` | `backlot-stage`, `backlot-sdk` | Prevents disguise mods, scene packs, and companion mods from fighting over the same NPC's clothing/wearables. |

---

### Group C: Live Scene Inspection, Tempo, Role Swap & Alignment Nudges

| Primitive | Signature (Lua) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Active Scene Inspection** | `host.get_active_scene(actor_or_scene_handle) -> { scene_handle, scene_id, node_id, elapsed_sec, intensity, playback_rate, roles, anchor_id } \| nil` | `backlot-stage`, `backlot-sdk` | Lets UI, rhythm, stamina, social, and combat plugins inspect live scene state without duplicating tracking logic. |
| **Live Alignment Nudges** | `host.nudge_actor_alignment(scene, role, dx, dy, dz, dyaw_rad)`, `host.reset_actor_alignment(scene, role)` | `backlot-stage`, `backlot-sdk` | Exposes existing `AlignmentNudgeStore` so players/plugins can micro-adjust actor alignment live (and persist per-skeleton-pair nudges). |
| **Playback Rate & Role Swap** | `host.set_scene_playback_rate(scene, rate)`, `host.swap_scene_roles(scene, role_a, role_b)` | `backlot-stage`, `backlot-sdk` | Smooth speed control (including syncing to `WorldSnapshot.beat_bpm`) and instant role swaps without restarting scenes. |

---

### Group D: Social Memory & World Chronicle

| Primitive | Signature (Lua) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Pairwise Relationships** | `host.get_relationship(a, b) -> { familiarity, trust, grudge } \| nil`, `host.adjust_relationship(a, b, { familiarity?, trust?, grudge? })` | `backlot-cast`, `backlot-sdk`, `backlot-asi` | Exposes existing `RelationshipMemory` for romance, faction standing, rivalries, bribes, and companion loyalty. |
| **District Rumors** | `host.get_district_rumors(region_str) -> [ { tag, subject_seed, intensity, timestamp }, ... ]`, `host.record_rumor(region_str, tag_str, subject_opt?, intensity_opt?)` | `backlot-cast`, `backlot-sdk`, `backlot-asi` | Exposes existing `WorldChronicle` for street reputation, gossip, bounty heat, and venue-wide reactions. |
| **Factions & Territory Relations** | `host.get_actor_faction(actor) -> string`, `host.set_faction_relation(faction_a, faction_b, level)`, `host.get_territory_faction(region_str) -> string \| nil` | `backlot-cast`, `backlot-bridge`, `backlot-sdk` | Gang territories, bouncers, police/security alliances, and crew loyalty (`companion \| respect \| neutral \| dislike \| hate`) bridging RAGE 9 relationship groups. |

---

### Group E: Lease-Checked Micro-Directing, Camera & Actor-Bound Cosave

| Primitive | Signature (Lua) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Navigation & Gaze** | `host.navigate_actor_to(actor, x, y, z, heading?, stop_radius?, speed?)`, `host.cancel_navigation(actor)`, `host.set_gaze(actor, x, y, z, weight)` | `backlot-sdk`, `backlot-asi` | Exposes existing `NavigateToAnchor` / `SetGazeTarget` under `Locomotion` / `GazeAndSpeech` leases for followers, bodyguards, waiters, and guards. |
| **Facial Expressions & Props** | `host.set_facial_expression(actor, expr_str, weight)`, `host.attach_prop(actor, prop_hash, bone_id, offset?, rot?)`, `host.detach_prop(actor, prop_hash)` | `backlot-sdk`, `backlot-asi` | Exposes existing `SetFacialExpression` / `AttachProp` / `DetachProp` with automatic cleanup on lease expiry or unload. |
| **Cinematic Camera + Lease** | `host.set_cinematic_camera(preset, focus, offset, fov?, blend_sec?, collision?)`, `host.clear_cinematic_camera(blend_out_sec?)` + `LeaseScope::Camera` | `backlot-stage`, `backlot-sdk`, `backlot-asi` | Conflict-free camera ownership for dialogue, photo-mode, finishers, and custom scenes. |
| **Actor-Bound Cosave** | `host.get_actor_data(actor, key) -> string \| nil`, `host.set_actor_data(actor, key, value_or_nil)` | `backlot-cast`, `backlot-sdk`, `backlot-asi` | Stores plugin-namespaced data directly on `ActorProfile`—auto-follows 3-tier VIP/LRU eviction and `base_signature` re-matching. |

---

### Group F: Combat, Damage, Physics Impulses, Weapons & Responsive Input

| Primitive | Signature (Lua / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Damage & Impact Hooks** | `on_actor_damaged(ev)` *(attacker, victim, weapon_hash, damage, bone_id; can scale or cancel)*, `on_melee_impact(ev)` | `backlot-bridge`, `backlot-native`, `backlot-sdk`, `backlot-asi` | Essential for armor, poise, magic wards/shields, martial-arts counters, non-lethal takedowns, and injury/bleeding triggers. |
| **Budgeted Simulation & Frame Ticks** *(Implemented, C-ABI v0.7)* | `on_tick_sim(ev)` *(20 Hz fixed-step, configurable 10–30 Hz, 10k Lua instr cap)*, `on_frame(ev)` *(60+ Hz; native always allowed, opt-in `capabilities = ["on_frame"]` & 3k instr cap for Lua)* | `backlot-plugin-abi`, `backlot-sdk`, `backlot-asi` | Bridges the gap between 1 Hz ambient sim and responsive combat parries, spell charging, telekinesis holding, dodge rolls, and smooth camera/reticle updates with zero-cost idle skipping and hot-path `HookQueryState` refresh. |
| **Input & Aiming Primitives** | `host.is_input_pressed(action_str) -> bool`, `host.suppress_control_action(action_str, duration_sec)`, `host.get_aim_ray() -> { origin, dir, hit_pos, hit_entity }` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Lets magic/martial-arts mods aim abilities, detect hold-to-charge combos, and suppress vanilla attack/fire inputs while active. |
| **Health, Armor, Stamina & Damage** | `host.apply_damage(target, attacker_opt?, amount, damage_type?, bone_id_opt?)`, `host.heal_actor(actor, amount)`, `host.set_actor_armor(actor, norm)`, `host.set_actor_stamina(actor, norm)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Direct combat, healing magic, poison/bleed DoTs, and survival restoration. |
| **Physics Impulses & Ragdoll** | `host.apply_impulse(entity, vx, vy, vz, bone_id_opt?, ragdoll_ms?)`, `host.trigger_ragdoll(actor, duration_ms, stiffness?)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Powers martial-arts knockback, takedowns, shockwaves, force-push, and telekinesis (works on actors, vehicles, and props). |
| **Direct Touch, Momentum Transfer & XPBD Tethers** *(Implemented — Epic #26, C-ABI v0.10)* | `host.direct_touch_grab(...)`, `host.direct_touch_release(...)`, `host.direct_touch_impulse(...)`, `host.upsert_tether({...})`, `host.remove_tether(scene, id)` *(+ matching C-ABI v0.10 `direct_touch_*` / `*_xpbd_tether` & `backlot-cli live direct-touch` / `tether`)* | `backlot-stage`, `backlot-plugin-abi`, `backlot-sdk`, `backlot-runtime`, `backlot-cli` | Physics-coupled limb/prop grabbing via admittance ODE, opposing-actor collision momentum propagation with Euphoria handoff, and XPBD distance tethers. |
| **Weapons, Hostility & Wanted** | `host.get_equipped_weapon(actor)`, `host.give_weapon(actor, weapon_hash, ammo)`, `host.disarm_actor(actor)`, `host.set_actor_hostile(a, b, hostile)`, `host.set_wanted_level(level)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Disarming finishers, bounty/faction aggro, stealth/witness escalation, and bribe-to-clear-wanted mechanics. |

---

### Group G: Status Effects, Composable Stat Modifiers, VFX, Time-Scale & Screen FX

| Primitive | Signature (Lua / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Composable Stat Modifiers** | `host.set_stat_modifier(actor, key, stat, op, value, ttl_sec?)`, `host.clear_stat_modifier(actor, key)` | `backlot-cast`, `backlot-bridge`, `backlot-sdk` | Keyed, stackable modifiers (`move_speed_mult`, `melee_damage_mult`, `damage_taken_mult`, `stamina_regen_mult`, `accuracy_mult`, `ragdoll_resistance`, `noise_mult`) so multiple status/magic/survival mods compose cleanly without overwriting each other. |
| **Particle VFX & Point Lights** | `host.spawn_vfx(asset, fx_name, pos_or_entity, bone_id_opt?, scale?, duration_sec?) -> vfx_id`, `host.stop_vfx(vfx_id)`, `host.spawn_point_light(pos_or_entity, r, g, b, range_m, intensity, duration_sec)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Native RAGE PTFX + dynamic lighting for spells, elemental weapons, fire/smoke/sparks, sci-fi shields, and impact bursts. |
| **Teleport, Gravity & Invincibility** | `host.teleport_entity(entity, x, y, z, heading_opt?)`, `host.set_entity_gravity(entity, key, scale, ttl_sec?)`, `host.set_entity_invincible(entity, key, enabled, ttl_sec?)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Key-scoped levitation, blink/dash, fast-travel warps, and temporary magic/cinematic shields (auto-released on unload). |
| **Composable Time Dilation** | `host.set_time_scale(key, scale, duration_sec?)`, `host.clear_time_scale(key)` | `backlot-bridge`, `backlot-sdk`, `backlot-asi` | Safe bullet-time, parry slow-mo, and ability-wheel slow-mo (host resolves active keys via min/priority and guarantees reset to `1.0`). |
| **Screen FX, Shake & Fade** | `host.set_screen_fx(key, preset, intensity, ttl_sec?)`, `host.trigger_camera_shake(preset, amplitude, duration_sec)`, `host.fade_screen(to_black, duration_sec)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Intoxication blur, poison/bleed vignette, magic aura tint, heavy-hit shake, and sleep/fast-travel fadeouts. |
| **Game Clock Advance & Time-Skip Hook** | `host.advance_game_clock(delta_game_sec)`, `on_time_skip(ev)` | `backlot-cast`, `backlot-bridge`, `backlot-sdk` | Sleep, jail sentences, and waiting mechanics that fire `GameClockTimer`s and let survival/needs/long-term mods update cleanly. |

---

### Group H: Spatial, Raycast, LOS & Environment Queries

| Primitive | Signature (Lua) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **World Raycast & LOS** | `host.raycast(origin, dir, max_dist_m, mask?) -> { hit, pos, normal, entity }`, `host.has_line_of_sight(a, b) -> bool` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Spell/projectile targeting, teleport validation, stealth detection, witness privacy checks, and off-screen appearance swaps. |
| **Area-of-Effect Queries** | `host.find_entities_in_sphere(x, y, z, radius_m, filter?)`, `host.find_entities_in_cone(origin, dir, length_m, half_angle_deg, filter?)` | `backlot-bridge`, `backlot-sdk` | AoE spells, shockwaves, shout/push cones, and multi-target combat/social checks across actors, vehicles, and props. |
| **Environment & World Context** | `host.get_region_at(x, y, z) -> string`, `host.get_interior_id(actor) -> integer`, `host.get_weather() -> string`, `host.get_music_beat() -> { bpm, phase }` | `backlot-bridge`, `backlot-sdk` | District-aware behavior, indoors vs. outdoors (privacy/shelter), rain/storm reactions, and exposing existing `WorldSnapshot.beat_bpm`/`beat_phase`. |
| **Dynamic Anchor Search** | `host.find_nearby_anchors(x, y, z, radius_m, tag_opt?) -> [ { id, tag, pos, heading, parent_entity, reserved }, ... ]` | `backlot-bridge`, `backlot-sdk` | Discover nearby benches, beds, bar stools, walls, or vehicle anchors dynamically without hardcoded coordinates. |

---

### Group I: Economy, Managed Spawning, Vehicles & Map Blips

| Primitive | Signature (Lua) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Player Money** | `host.get_player_money() -> integer`, `host.adjust_player_money(delta, reason_tag?) -> bool` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Services, shops, bribes, bounties, mercenary hiring, and robbery/gambling mods. |
| **Managed Entity Spawning** | `host.spawn_actor(archetype_hash, x, y, z, heading, opts?) -> handle`, `host.spawn_prop(model_hash, x, y, z, rot, opts?) -> handle`, `host.despawn_entity(handle)` | `backlot-bridge`, `backlot-native`, `backlot-sdk`, `backlot-asi` | Plugin-owned NPCs, furniture/props, barriers, and summoned entities with per-plugin caps and automatic cleanup on plugin unload/abort. |
| **Vehicle Control** | `host.enter_vehicle(actor, vehicle, seat_idx)`, `host.exit_vehicle(actor)`, `host.set_vehicle_locked(vehicle, locked)`, `host.set_vehicle_engine(vehicle, running)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Car scenes, companion boarding, taxi/chauffeur mods, and vehicle rescues/captures. |
| **Map Blips & Waypoints** | `host.create_blip(id, pos_or_entity, icon, color, label)`, `host.remove_blip(id)`, `host.get_waypoint() -> { active, x, y, z }` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Quest markers, companion tracking, pickup/drop-off points, and fast-travel destinations. |

---

### Group J: Streaming Pre-Warm, Audio & Interactive UI

| Primitive | Signature (Lua / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Anim Dict & Model Pre-Warm** | `host.request_anim_dict(dict)`, `host.is_anim_dict_loaded(dict) -> bool`, `host.release_anim_dict(dict)` *(plus `request_model` / `is_model_loaded` / `release_model`)* | `backlot-bridge`, `backlot-sdk`, `backlot-asi` | Per-plugin refcounted async streaming pre-warm so scenes, spawned actors, and abilities never T-pose or hitch. |
| **Audio Cues & Pack Audio** | `host.play_audio_cue(actor_or_pos, cue_str, volume?)` *(native)* + optional `host.play_pack_audio(actor_or_pos, rel_ogg_wav_path, volume?, pitch?)` *(spatial 3D via `BacklotAudio` or core audio mixer)* | `backlot-sdk`, `backlot-asi` *(or `BacklotAudio`)* | Native speech/foley cues plus Day-1 custom `.ogg`/`.wav` spatial sound playback (voice lines, combat impacts, ability SFX, ambient audio) without RAGE `.awc` bank compilers. |
| **Toasts, Subtitles & Choice Modals** | `host.show_toast(title, body, duration?)`, `host.show_subtitle(text, duration?)`, `host.show_choice_modal(id, title, body, options)` + `on_choice_selected(ev)` | `backlot-menu`, `backlot-sdk`, `backlot-asi` | Quick feedback banners, ambient dialogue subtitles, and multi-option negotiation/dialogue/ability menus (paired with Stage 10C `ask_text`). |
| **Dynamic L2 Street-Interaction Sets** | `host.set_actor_interaction_options(actor, options_tbl)` *(contextual multi-option L2 focus prompts)* | `backlot-menu`, `backlot-sdk`, `backlot-asi` | Contextual L2 focus actions (*Chat*, *Greet*, *Bribe*, *Intimidate*, *Hire*, *Recruit*) dynamically filtered by relationship, faction, tags, and agency state. |
| **World-Space HUD Widgets & Floating Text** | `host.set_world_widget(id, pos_or_actor, { label?, bar_norm?, color?, icon? })`, `host.clear_world_widget(id)`, `host.spawn_floating_text(pos, text, color, duration_sec)` | `backlot-menu`, `backlot-sdk`, `backlot-asi` | Overhead NPC health/stamina/suspicion/reputation bars, target reticles, and floating damage/status numbers. |

---

### Group K: Natural NPC Interactions, Speech/AI-NPC Bridge, Restraints & Interior Privacy

| Primitive | Signature (Lua / Manifest / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Native Ambient Speech & Voice Lip-Sync** | `host.play_ambient_speech(actor, speech_name, voice_opt?, param?)`, `host.speak_line(actor, audio_path_or_cue, subtitle_opt?, lip_sync_opt?)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Lets offline dialogue mods stitch native RAGE street speech banks and lets AI-NPC / quest mods play `.wav`/`.ogg` voice lines with synced mouth/jaw facial animation. |
| **AI-NPC Localhost Context Bridge** | Capability-gated `localhost_ipc` JSON-RPC / WebSocket feed exposing nearby NPC profiles, relationships, rumors, wearables, venue & recent events + accepting dialogue/expression/gesture/navigation actions | `backlot-asi`, `backlot-sdk` | Turns Backlot into a clean host for local LLM/TTS/STT companion apps without each mod writing its own C++ DLL hook. |
| **Autonomous NPC-to-NPC Encounters** | `[scenes.trigger] mode = "npc_autonomous"` *(LOD-ring budgeted)* + `host.queue_actor_sequence(actor, steps_tbl, on_done_id?)` | `backlot-stage`, `backlot-cast`, `backlot-sdk` | Lets NPCs naturally initiate conversations, arguments, social interactions, muggings, or private scenes *with each other*—and chain multi-step ambient routines cleanly. |
| **Native RAGE 9 Shocking & Threat Event Bridge** | `on_shocking_event(ev)` + typed helpers (`on_player_aimed_at_actor`, `on_weapon_drawn_near`, `on_reckless_driving_near`, `on_crime_observed`) | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Hooks RAGE 9's native `CEvent` / `CShockingEventsManager` perception pipeline directly (zero duplicate polling). Return `"pass_through"` to keep Rockstar's native GTA VI reaction, or `"handled"` to override/layer custom surrender, phone-filming, de-escalation, or witness behavior. |
| **Standardized Actor Agency / Restraint Flags** | `host.set_actor_agency_flags(actor, key, flags, ttl_sec?)`, `host.get_actor_agency_flags(actor)` (`HANDS_BOUND`, `GAGGED`, `BLINDFOLDED`, `SURRENDERED`, `ESCORTED`, `IMMOBILIZED`) | `backlot-cast`, `backlot-bridge`, `backlot-sdk` | Shared interop contract for arrests, hostages, robbery surrenders, medical transport, and custom restraint mods so dialogue, combat, and witness mods automatically respect actor state. |
| **Keyed AI Reaction Overrides** | `host.set_actor_ai_flags(actor, key, { ignore_flee?, ignore_combat?, block_chatter?, keep_task? }, ttl_sec?)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Stops scripted companions or scene participants from panicking/fleeing due to distant gunshots, while cleanly reverting on key release. |
| **Doors & Interior Privacy Control** | `host.set_door_locked(door_hash, locked)`, `host.set_interior_light(interior_id, room_hash, enabled, intensity?)` | `backlot-bridge`, `backlot-native`, `backlot-sdk` | Lock motel/apartment doors for private scenes or stealth heists, and toggle room lighting for clubs/safehouses. |

---

### Group L: Mid-Scene Addon Hooks, Furniture Mapping, Shared State Bags & Escape Hatch

| Primitive | Signature (Lua / Manifest / Hook) | Crate(s) | Purpose & Use Cases |
| :--- | :--- | :--- | :--- |
| **Mid-Scene Progression Hooks** | `on_scene_node_changed(ev)`, `on_scene_keyframe(ev)`, `on_scene_window(ev)` | `backlot-stage`, `backlot-sdk`, `backlot-asi` | Lets addon plugins react to mid-scene stage transitions, Blender custom timeline markers (`kf:custom_event:...`), and `hit`/`parry`/`branch_input` windows. |
| **Save / Load / Pause Lifecycle Hooks** | `on_save_game(ev)`, `on_load_game(ev)`, `on_game_paused(ev)`, `on_game_resumed(ev)` | `backlot-sdk`, `backlot-asi` | Lets plugins flush/re-hydrate transient state across save slots and cleanly pause timers/audio/overlays during the pause menu. |
| **Declarative Furniture-to-Anchor Mapping** | `[[anchor_models]]` in `manifest.toml` (`model_hash` / `model_name`, `kind`, `local_offset`, `local_yaw_deg`, `surface_height_m`, `span_m`, `tags`) | `backlot-stage`, `backlot-bridge` | Automatically turns every matching bed, couch, barstool, desk, or bench in Leonida into a discoverable scene/sitting anchor without hardcoded world coordinates. |
| **Entity Shared State Bags** | `host.set_shared_state(entity, ns_key, val)`, `host.get_shared_state(entity, ns_key)`, `on_shared_state_changed(ev)` | `backlot-cast`, `backlot-sdk`, `backlot-asi` | Decoupled cross-mod interop (e.g., a medical mod sets `medical:bleeding = 0.7`, and unrelated NPC-reaction, audio, or clothing mods observe it cleanly). |
| **Capability-Gated Raw Native Escape Hatch** | `host.invoke_native(canonical_hash, ...)` *(requires `capabilities = ["raw_natives"]` in `plugin.toml` + user opt-in)* | `backlot-native`, `backlot-sdk` | Eliminates the "hardcoded framework ceiling" for power users via `NativeCrossmap`, while keeping default Lua plugins 100% sandboxed and safe. |

---

## 5. Modder Ergonomics: Optimizing for the 90% Path (Lua + Blender)

Most GTA modders fall into two primary creative workflows, with native C++/Rust/C# serving as the high-performance escape hatch:

### 1. Animators & Scene Creators (Blender + `manifest.toml` — Zero Code Required)
* **Visual 1-Click Blender Add-on Panel *(Shipped in `72b4f68d`)***: `tools/blender/backlot_export.py` ships the 3-box N-Panel (`Setup Actor Role`, `Add Contact Pin`, `Mark Node`, `Add Action Window`, `Add Event Keyframe`, `Export & Lint Pack`, `Preview in Backlot Studio`, `Import Studio Nudges`) plus `anchor:` markers.
* **3D Live Studio & Body-Size Audit CLI *(Shipped in `72b4f68d`)***: `backlot-cli studio` (100% offline 3D viewport, translucent body volumes, Stress Matrix tab, clickable Scene State Graph, persistent/live nudges) and `backlot-cli audit` (5-build 7/25-pair 3D FK/IK + 16-volume proxy sweeper + 4-panel SVG contact sheets).
* **Next:** Ship a bundled one-click starter `.blend` rig file (`rage9_biped_v1` + pre-wired `IKPIN_*` empties + build preview presets).

### 2. Gameplay & System Modders (Lua 5.4 + Declarative TOML — Zero Compiler Required)
* **Full Feature Parity in Lua 5.4:** Every gameplay archetype in Section 3 (living-world social encounters, combat, status/lifestyle extensions, abilities, companions, quests) should be 100% buildable with `plugin.lua` + `plugin.toml` + `menu.toml` + `manifest.toml`.
* **First-Class LuaLS Type Stubs *(Shipped — [`types/backlot.lua`](https://github.com/fallenclocks/backlot/blob/main/types/backlot.lua))***: `---@meta` annotations covering all 46 `host.*` functions, 17 hooks, and return tables for instant VS Code, Cursor, Neovim, and AI-agent accuracy.
* **Ergonomic Lua Helper Layer (`backlot.*`):** Provide a tiny pure-Lua helper library layered over flat `host.*` primitives for common patterns (`backlot.every`, `backlot.status_effect`, `backlot.cooldown`, `backlot.dialogue`).
* **Fast Iteration Loop:** Hot-reload for both `/packs` and `/plugins` + Stage 10C in-game developer console (`help`, `mods`, `profile`, `emit`, `reload`).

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

### 3. Native & Engine Modders (C++17 / Rust)
* Maintain strict C-ABI backward compatibility (`plugin_sdk.h`, `backlot_sdk.hpp`, `backlot-plugin-abi`), expose `OnFrame` for native-speed physics/rendering, and keep `AddressLib` + `NativeCrossmap` available for optional modules (`backlot-vfs`, `backlot-audio`, and combat/visual extensions in `docs/ARCHITECTURE.md`).

---

## 6. Dual Human + AI Agent Documentation Architecture

A large share of mods will be authored collaboratively with AI coding agents (Claude, Gemini, Cursor, Codex), while human creators browse web docs and cookbooks. **Human docs and AI docs must be generated from one single source of truth so they never drift.**

### Single Source of Truth Pipeline
Define every `host.*` function, `HookKind`, `LeaseScope`, `StatModifier`, and `manifest.toml` block in one canonical machine-readable API catalog (e.g., `schemas/sdk_api.json`, verified in CI against `crates/backlot-sdk`). A CLI generator (`backlot-cli export-docs`) produces all four outputs automatically:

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

To stay incremental and 100% verifiable against `MockBridge` before GTA VI PC ships:

1. **Phase 1 — Zero-Bridge-Change Exposure (Fastest Win):**
   * Expose existing `backlot-cast`, `backlot-stage`, and `SceneCommand` capabilities: `swap_variation`, `snapshot/restore_appearance`, `get_skeleton_metrics`, `get_active_scene`, `nudge_actor_alignment`, `set_scene_playback_rate`, `swap_scene_roles`, `get/adjust_relationship`, `get/record_rumor`, `get_lod_ring`, `get_music_beat`, `navigate_actor_to`, `set_gaze`, `set_facial_expression`, `attach/detach_prop`, `play_audio_cue`, `set/clear_cinematic_camera`, and `request/is_loaded/release_anim_dict`.
2. **Phase 2 — Cast, Lease, Stat-Modifier & UI Extensions + Docs Pipeline:**
   * Add `ActorProfile.base_signature`, `get/set_actor_data`, `LeaseScope::{Appearance, Camera, Locomotion}`, composable `stat_modifiers`, `advance_game_clock` + `OnTimeSkip`, `show_toast` / `show_subtitle` / `show_choice_modal`, plus the single-source-of-truth docs pipeline (`schemas/sdk_api.json` -> `types/backlot.lua`, `docs/api-reference.md`, `docs/llms-full.txt`) and Genre Cookbooks.
3. **Phase 3 — Combat, Magic, Spawning & Spatial Bridge Additions:**
   * Add `OnEntityCreated` / `OnEntityRemoved`, `OnActorDamaged` / `OnMeleeImpact`, budgeted `OnTickSim`, input/aim/control-suppression APIs, health/damage/impulse/ragdoll/weapon/hostility APIs, PTFX VFX & point lights, teleport/gravity/invincibility/time-scale, screen FX & camera shake, raycast/LOS/AoE/environment/anchor queries, player money, managed actor/prop spawning, vehicle seat/door control, blips/waypoints, and body decals—all backed by deterministic `MockBridge` tests and wired to RAGE 9 natives in Stage 11.