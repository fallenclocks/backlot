//! In-game Stage Director runtime orchestration:
//! - Verified world-to-screen cast picking (`LMB` pick, `RMB` unpick/orbit)
//! - Role-colored overhead diamond markers & hover tooltip
//! - Zero-entity-churn 3D animated wireframe scene preview retargeted to picked `SkeletonMetrics`
//! - Manifest-driven scene filtering, sequential `SceneQueue` playback, and safe preset summoning
//!
//! All live capabilities remain `wired-but-unverified` until verified in a dated retail session.

use std::collections::BTreeMap;

use backlot_bridge::bones::{
    retarget_tpose_overrides_to_default_biped, solve_fk_world_bones, SKEL_HEAD, SKEL_L_CALF,
    SKEL_L_CLAVICLE, SKEL_L_FOOT, SKEL_L_FOREARM, SKEL_L_HAND, SKEL_L_THIGH, SKEL_L_UPPER_ARM,
    SKEL_NECK_1, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_CLAVICLE, SKEL_R_FOOT, SKEL_R_FOREARM,
    SKEL_R_HAND, SKEL_R_THIGH, SKEL_R_UPPER_ARM, SKEL_SPINE0, SKEL_SPINE1, SKEL_SPINE2,
    SKEL_SPINE3,
};
use backlot_bridge::bridge::{TestActorCommand, TestActorPreset, TestActorStatus};
use backlot_bridge::types::{
    ActorSnapshot, ActorStateFlags, EntityHandle, SkeletonMetrics, TransformPod,
};
use backlot_bridge::{hash_canonical_str, InternedId, SceneCommand, SceneInstanceId, TickId};
use backlot_menu::{
    DirectorActorIdentity, DirectorActorView, DirectorHitTarget, DirectorRect, DirectorRoleColor,
    DirectorSceneView, DirectorTab, PartnersSubTab, StageDirectorAction, StageDirectorLayout,
    STAGE_DIRECTOR_SUMMON_PRESETS,
};
use backlot_native::{
    project_world_to_screen, push_world_axes_3d, push_world_line_3d, unproject_screen_to_plane_z,
    CameraProjection, OverlayColor, OverlayDrawList,
};
use backlot_stage::manifest::{ContentRating, SceneSpec};
use backlot_stage::{
    preview_pair_separation_m, scale_pelvis_translation_for_metrics, BclipFlags,
    StagePlacementOverride,
};

use crate::{Capability, EmergencyReleaseMask, GameBridge, LeaseScope, RuntimeHost};

const DIRECTOR_LEASE_OWNER: &str = "backlot.sys.stage_director";
const MAX_NEARBY_ACTORS: usize = 32;
const MAX_NEARBY_RADIUS_M: f32 = 25.0;
const DOUBLE_CLICK_WINDOW_TICKS: u64 = 25;
/// Maximum vertical separation (m) allowed between paired actors on an open-ground scene
/// (guards against mounted horseback riders even if engine attachment flags lag).
const MAX_OPEN_GROUND_Z_DELTA_M: f32 = 0.85;
/// Maximum horizontal distance (m) from the player when placing/dragging the 3D scene preview.
const MAX_PREVIEW_PLACE_RADIUS_M: f32 = 12.0;
/// Yaw step (degrees) per wheel notch or `[` / `]` key press when rotating the 3D scene preview.
const PREVIEW_YAW_STEP_DEG: f32 = 15.0;

#[derive(Debug, Clone)]
struct DirectorActiveScene {
    instance_id: SceneInstanceId,
    leases: Vec<u64>,
    actors: Vec<EntityHandle>,
}

#[derive(Debug, Default)]
pub(crate) struct DirectorRuntimeState {
    active_scene: Option<DirectorActiveScene>,
    pending_summon_preset: Option<String>,
    summoned_handle: Option<EntityHandle>,
    last_scene_click: Option<(u64, TickId)>,
}

impl DirectorRuntimeState {
    pub(crate) fn has_active_scene(&self) -> bool {
        self.active_scene.is_some()
    }
}

fn identity_from_actor(a: &ActorSnapshot) -> DirectorActorIdentity {
    DirectorActorIdentity {
        handle_raw: a.handle.raw,
        handle_gen: a.handle.gen,
        actor_seed: a.actor_seed,
        archetype_hash: a.archetype_hash,
    }
}

fn role_overlay_color(slot: usize) -> OverlayColor {
    let c = DirectorRoleColor::for_slot(slot);
    OverlayColor::rgba(c.r, c.g, c.b, c.a)
}

fn actor_mounted_or_attached(a: &ActorSnapshot) -> bool {
    a.vehicle_handle.is_some()
        || a.flags.intersects(
            ActorStateFlags::IN_VEHICLE
                | ActorStateFlags::ATTACHED_TO_PROP
                | ActorStateFlags::USING_SCENARIO,
        )
}

fn actor_available_for_director(a: &ActorSnapshot) -> bool {
    let blocked = ActorStateFlags::DEAD
        | ActorStateFlags::DOWNED
        | ActorStateFlags::IN_COMBAT
        | ActorStateFlags::IN_VEHICLE
        | ActorStateFlags::RAGDOLL
        | ActorStateFlags::LETHAL_PENDING
        | ActorStateFlags::ATTACHED_TO_PROP
        | ActorStateFlags::USING_SCENARIO;
    a.handle.is_valid()
        && a.handle.gen != 0
        && a.health_norm.is_finite()
        && a.health_norm > 0.0
        && !a.flags.intersects(blocked)
        && a.vehicle_handle.is_none()
}

fn actor_adult_eligible(a: &ActorSnapshot) -> bool {
    actor_available_for_director(a)
        && a.actor_seed != 0
        && a.archetype_hash != 0
        && a.skeleton.pelvis_height_mm > 0
        && a.skeleton.arm_span_mm > 0
}

fn scene_duration_sec(spec: &SceneSpec) -> f32 {
    spec.nodes
        .iter()
        .find(|n| n.id == spec.entry_node)
        .or_else(|| spec.nodes.first())
        .map_or(3.0, |n| n.duration_sec.max(0.5))
}

fn required_role_count(spec: &SceneSpec) -> usize {
    let req = spec.roles.iter().filter(|r| r.required).count();
    if req == 0 {
        spec.roles.len().max(1)
    } else {
        req
    }
}

fn draw_diamond_2d(
    dl: &mut OverlayDrawList,
    cx: f32,
    cy: f32,
    radius: f32,
    thickness: f32,
    color: OverlayColor,
) {
    let top = (cx, cy - radius);
    let right = (cx + radius, cy);
    let bottom = (cx, cy + radius);
    let left = (cx - radius, cy);
    dl.push_line_2d(top.0, top.1, right.0, right.1, thickness, color);
    dl.push_line_2d(right.0, right.1, bottom.0, bottom.1, thickness, color);
    dl.push_line_2d(bottom.0, bottom.1, left.0, left.1, thickness, color);
    dl.push_line_2d(left.0, left.1, top.0, top.1, thickness, color);
    let pip = (radius * 0.35).max(2.0);
    dl.push_filled_rect(cx - pip * 0.5, cy - pip * 0.5, pip, pip, color);
}

fn draw_button(
    dl: &mut OverlayDrawList,
    rect: DirectorRect,
    label: &str,
    active: bool,
    scale: f32,
    border: OverlayColor,
) {
    let bg = if active {
        OverlayColor::HEADER_BG
    } else {
        OverlayColor::rgba(18, 22, 30, 210)
    };
    dl.push_filled_rect(rect.x, rect.y, rect.w, rect.h, bg);
    dl.push_rect_outline(rect.x, rect.y, rect.w, rect.h, 1.0, border);
    let ty = rect.y + ((rect.h - 8.0 * scale) * 0.5).max(2.0);
    dl.push_text(
        rect.x + 6.0,
        ty,
        scale,
        if active { OverlayColor::CYAN } else { OverlayColor::WHITE },
        label,
    );
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else if max_chars <= 2 {
        text.chars().take(max_chars).collect()
    } else {
        let mut s: String = text.chars().take(max_chars - 2).collect();
        s.push_str("..");
        s
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    /// Toggle the Stage Director overlay (`F8` / `F3`), ensuring it never overlaps F4 or F9 awkwardly.
    pub fn toggle_stage_director(&mut self) -> bool {
        let now_open = self.ui_ctrl.director.toggle();
        if now_open {
            if self.menu_host.is_open() {
                self.menu_host.set_open(false);
            }
            self.push_toast_info(
                "Stage Director",
                "Stage Director ON — Q/E Tabs | LMB Pick | RMB Unpick/Orbit | F8/Esc Close",
            );
            self.refresh_stage_director_views();
        }
        now_open
    }

    pub fn close_stage_director(&mut self) {
        self.ui_ctrl.director.close();
    }

    pub fn stage_director_toggle_vk(&self) -> u32 {
        self.ui_ctrl.director.toggle_vk
    }

    pub(crate) fn has_active_director_scene(&self) -> bool {
        self.director_state.has_active_scene()
    }

    /// Reconcile active director scenes, advance sequential queues, poll pending summons,
    /// refresh UI catalog views when open, and execute queued Stage Director actions.
    pub(crate) fn sync_stage_director(&mut self, tick: TickId, delta_sec: f32) {
        // 1. Reconcile active director-started scene & auto-advance queue on natural completion.
        if let Some(active) = self.director_state.active_scene.clone() {
            let participant_emergency = active.actors.iter().any(|&h| {
                self.main_snapshot
                    .actors
                    .iter()
                    .find(|a| a.handle == h)
                    .is_none_or(|a| {
                        a.flags.intersects(
                            ActorStateFlags::DEAD
                                | ActorStateFlags::DOWNED
                                | ActorStateFlags::RAGDOLL
                                | ActorStateFlags::IN_VEHICLE
                                | ActorStateFlags::ATTACHED_TO_PROP,
                        ) || a.vehicle_handle.is_some()
                    })
            });
            if participant_emergency {
                self.ui_ctrl.director.queue_running = false;
                self.director_stop_scene();
            } else if self.runner.active_scene(active.instance_id).is_none() {
                for lease_id in active.leases {
                    self.leases.release(lease_id, &mut self.pending_init_cmds);
                }
                for actor in active.actors {
                    self.pending_init_cmds.push(SceneCommand::SetKinematicSceneShell {
                        actor,
                        enabled: false,
                        disable_native_ik: false,
                    });
                    self.pending_init_cmds.push(SceneCommand::SetAmbientAiLock {
                        actor,
                        locked: false,
                    });
                }
                self.director_state.active_scene = None;
                if self.ui_ctrl.director.queue_running {
                    self.advance_director_queue();
                }
            }
        }

        // 2. Poll any pending preset summon initiated from Stage Director.
        if self.director_state.pending_summon_preset.is_some() {
            self.poll_director_summon();
        }

        // 3. Hot-path early out when the overlay is closed (zero per-tick UI work).
        if !self.ui_ctrl.director.visible {
            return;
        }

        self.ui_ctrl.director.preview_time_sec =
            (self.ui_ctrl.director.preview_time_sec + delta_sec.clamp(0.0, 0.1)) % 3600.0;

        // Refresh live nearby actors & scene compatibility views.
        self.refresh_stage_director_views();

        // Drain and execute user actions emitted by mouse/keyboard interaction.
        let actions = self.ui_ctrl.director.drain_actions();
        for action in actions {
            match action {
                StageDirectorAction::PlayScene { scene_hash } => {
                    self.ui_ctrl.director.queue_running = false;
                    let _ = self.director_start_scene(scene_hash);
                }
                StageDirectorAction::StopActiveScene => {
                    self.ui_ctrl.director.queue_running = false;
                    self.director_stop_scene();
                }
                StageDirectorAction::PlayQueue => {
                    self.ui_ctrl.director.queue_running = true;
                    self.advance_director_queue();
                }
                StageDirectorAction::SummonPreset { preset_id } => {
                    self.director_summon_preset(&preset_id);
                }
                StageDirectorAction::RemoveSummoned => {
                    self.director_remove_summoned();
                }
                StageDirectorAction::SwapCastRoles => {
                    self.ui_ctrl.director.status_banner = "Swapped cast order".into();
                }
            }
        }
        let _ = tick;
    }

    fn refresh_stage_director_views(&mut self) {
        let player_handle = self.main_snapshot.player_handle;
        let player_actor = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == player_handle);
        self.ui_ctrl.director.player_identity = player_actor.map(identity_from_actor);
        let player_pos = player_actor.map_or([0.0f32; 3], |p| p.root.position);

        // Retain only partners whose verified (handle, seed, model) is still present.
        let live_identities: Vec<DirectorActorIdentity> = self
            .main_snapshot
            .actors
            .iter()
            .map(identity_from_actor)
            .collect();
        self.ui_ctrl.director.retain_live_partners(&live_identities);

        let effective_cast = self.ui_ctrl.director.effective_cast();
        let cast_actors: Vec<&ActorSnapshot> = effective_cast
            .iter()
            .filter_map(|id| {
                self.main_snapshot
                    .actors
                    .iter()
                    .find(|a| identity_from_actor(a) == *id)
            })
            .collect();

        // Build scene catalog snapshot.
        let snap = self.manifests.current();
        let mut scene_views: Vec<DirectorSceneView> = Vec::with_capacity(snap.scenes.len());
        for (&hash, spec) in &snap.scenes {
            let req_roles = required_role_count(spec);
            let playable = self.is_scene_playable_with_cast(spec, &cast_actors);
            let pack_id = snap
                .scene_packs
                .get(&hash)
                .cloned()
                .unwrap_or_else(|| "pack".into());
            let mut tags = spec.tags.clone();
            for cat in &spec.categories {
                if !tags.contains(cat) {
                    tags.push(cat.clone());
                }
            }
            scene_views.push(DirectorSceneView {
                scene_hash: hash,
                scene_id: spec.id.clone(),
                display_name: if spec.display_name.is_empty() {
                    spec.id.clone()
                } else {
                    spec.display_name.clone()
                },
                pack_id,
                tags,
                anchors: spec.allowed_anchors.clone(),
                role_count: req_roles.min(u8::MAX as usize) as u8,
                playable,
                is_mature: spec.content_rating == ContentRating::Mature,
                duration_sec: scene_duration_sec(spec),
            });
        }
        scene_views.sort_by(|a, b| {
            a.display_name
                .to_ascii_lowercase()
                .cmp(&b.display_name.to_ascii_lowercase())
                .then_with(|| a.scene_hash.cmp(&b.scene_hash))
        });

        // Compute compatible scene count for pairing each nearby actor with the current cast.
        let mut nearby: Vec<DirectorActorView> = Vec::new();
        for a in &self.main_snapshot.actors {
            let is_player = a.handle == player_handle;
            if is_player && !self.ui_ctrl.director.watch_only {
                continue;
            }
            let ap = a.root.position;
            let dist = ((player_pos[0] - ap[0]).powi(2)
                + (player_pos[1] - ap[1]).powi(2)
                + (player_pos[2] - ap[2]).powi(2))
            .sqrt();
            if !dist.is_finite() || dist > MAX_NEARBY_RADIUS_M {
                continue;
            }
            let is_summoned = self.director_state.summoned_handle == Some(a.handle);
            let available = actor_available_for_director(a)
                && !self.runner.is_actor_in_scene(a.handle)
                && !self
                    .leases
                    .leases_for(a.handle)
                    .iter()
                    .any(|l| l.scope.conflicts_with(LeaseScope::FullBodyScene));
            let height_cm = if a.skeleton.pelvis_height_mm > 0 {
                ((f32::from(a.skeleton.pelvis_height_mm) * 1.92) / 10.0).round() as u16
            } else {
                175
            };
            let label = if is_player {
                "Player".into()
            } else if is_summoned {
                format!("Summoned #{}", a.handle.raw)
            } else {
                format!("NPC #{}", a.handle.raw)
            };
            // Count how many scenes become playable if this actor participates.
            let mut hypothetical_cast = cast_actors.clone();
            if !hypothetical_cast.iter().any(|c| c.handle == a.handle) {
                hypothetical_cast.push(a);
            }
            let compatible_scene_count = snap
                .scenes
                .values()
                .filter(|s| self.is_scene_playable_with_cast(s, &hypothetical_cast))
                .count()
                .min(u16::MAX as usize) as u16;

            nearby.push(DirectorActorView {
                identity: identity_from_actor(a),
                label,
                distance_m: dist,
                height_cm,
                is_player,
                is_summoned,
                available,
                compatible_scene_count,
            });
        }
        nearby.sort_by(|a, b| {
            a.distance_m
                .total_cmp(&b.distance_m)
                .then_with(|| a.identity.handle_raw.cmp(&b.identity.handle_raw))
        });
        nearby.truncate(MAX_NEARBY_ACTORS);

        self.ui_ctrl.director.nearby_actors = nearby;
        self.ui_ctrl.director.scenes = scene_views;
    }

    fn is_scene_playable_with_cast(&self, spec: &SceneSpec, cast: &[&ActorSnapshot]) -> bool {
        let req = required_role_count(spec);
        if cast.len() < req {
            return false;
        }
        let participants = &cast[..req];
        if spec.content_rating == ContentRating::Mature {
            if !participants.iter().all(|a| actor_adult_eligible(a)) {
                return false;
            }
        } else if !participants.iter().all(|a| actor_available_for_director(a)) {
            return false;
        }
        true
    }

    fn director_start_scene(&mut self, scene_hash: InternedId) -> Result<SceneInstanceId, String> {
        if self.safe_mode_active {
            let msg = "Exit safe mode before starting scenes".to_string();
            self.ui_ctrl.director.status_banner = msg.clone();
            return Err(msg);
        }
        if !self.live_capabilities().contains(Capability::GameCommands) {
            let msg = "Story Mode commands unavailable".to_string();
            self.ui_ctrl.director.status_banner = msg.clone();
            return Err(msg);
        }

        // Stop any existing director-owned scene cleanly first.
        self.director_stop_scene();

        let snap = self.manifests.current();
        let Some(spec) = snap.scenes.get(&scene_hash).cloned() else {
            let msg = "Scene not found in loaded packs".to_string();
            self.ui_ctrl.director.status_banner = msg.clone();
            return Err(msg);
        };

        let effective = self.ui_ctrl.director.effective_cast();
        let req_roles = required_role_count(&spec);
        if effective.len() < req_roles {
            let msg = format!(
                "Need {} cast members for '{}' (have {})",
                req_roles,
                spec.display_name,
                effective.len()
            );
            self.ui_ctrl.director.status_banner = msg.clone();
            self.push_toast_warning("Stage Director", msg.clone());
            return Err(msg);
        }

        // Verify exact live identities (never re-adopt by proximity).
        let mut bound_actors: Vec<ActorSnapshot> = Vec::with_capacity(req_roles);
        for &id in effective.iter().take(req_roles) {
            let Some(actor) = self
                .main_snapshot
                .actors
                .iter()
                .find(|a| identity_from_actor(a) == id)
                .cloned()
            else {
                let msg = "Selected actor is no longer present".to_string();
                self.ui_ctrl.director.status_banner = msg.clone();
                self.push_toast_warning("Stage Director", msg.clone());
                return Err(msg);
            };
            if actor_mounted_or_attached(&actor) {
                let msg = "Dismount horse or exit vehicle/scenario before starting a ground scene"
                    .to_string();
                self.ui_ctrl.director.status_banner = msg.clone();
                self.push_toast_warning("Stage Director", msg.clone());
                return Err(msg);
            }
            if spec.content_rating == ContentRating::Mature && !actor_adult_eligible(&actor) {
                let msg = "Adult scene refused: participant eligibility unverified".to_string();
                self.ui_ctrl.director.status_banner = msg.clone();
                self.push_toast_warning("Stage Director", msg.clone());
                return Err(msg);
            }
            if !actor_available_for_director(&actor) {
                let msg = format!("Actor #{} is unavailable", actor.handle.raw);
                self.ui_ctrl.director.status_banner = msg.clone();
                self.push_toast_warning("Stage Director", msg.clone());
                return Err(msg);
            }
            bound_actors.push(actor);
        }

        // Guard against starting open-ground scenes while one actor is elevated (e.g. seated on
        // horseback) relative to their partner, even if native attachment flags lag.
        if bound_actors.len() >= 2
            && spec.allowed_anchors.iter().any(|a| a == "open_ground")
        {
            let z0 = bound_actors[0].root.position[2];
            if bound_actors[1..]
                .iter()
                .any(|other| (other.root.position[2] - z0).abs() > MAX_OPEN_GROUND_Z_DELTA_M)
            {
                let msg = "Stand on level ground with partner (dismount first)".to_string();
                self.ui_ctrl.director.status_banner = msg.clone();
                self.push_toast_warning("Stage Director", msg.clone());
                return Err(msg);
            }
        }

        // Acquire leases atomically (roll back on any conflict).
        let owner_hash = hash_canonical_str(DIRECTOR_LEASE_OWNER);
        let mut leases = Vec::with_capacity(bound_actors.len());
        for actor in &bound_actors {
            let Some(lease_id) = self.leases.acquire(
                actor.handle,
                owner_hash,
                LeaseScope::FullBodyScene,
                0,
                None,
                EmergencyReleaseMask::default(),
                &mut self.pending_init_cmds,
            ) else {
                for held in leases {
                    self.leases.release(held, &mut self.pending_init_cmds);
                }
                let msg = format!("Actor #{} is busy in another scene", actor.handle.raw);
                self.ui_ctrl.director.status_banner = msg.clone();
                return Err(msg);
            };
            leases.push(lease_id);
        }

        let mut role_bindings = BTreeMap::new();
        let bound_handles: Vec<EntityHandle> = bound_actors.iter().map(|a| a.handle).collect();
        for (idx, actor) in bound_actors.iter().enumerate() {
            let slot_name = spec
                .roles
                .get(idx)
                .map(|r| r.slot.clone())
                .unwrap_or_else(|| format!("role_{idx}"));
            role_bindings.insert(slot_name, actor.handle);
        }

        match self.start_scene(scene_hash, role_bindings, None) {
            Some(instance_id) => {
                self.ui_ctrl.director.preview_dragging = false;
                let has_custom_placement = self.ui_ctrl.director.preview_anchor.is_some()
                    || self.ui_ctrl.director.preview_yaw_offset_deg.abs() > 0.1;
                if has_custom_placement {
                    let (center, yaw_rad) = self.director_preview_base_pose();
                    let _ = self
                        .runner
                        .set_stage_placement(instance_id, StagePlacementOverride { center, yaw_rad });
                }
                self.director_state.active_scene = Some(DirectorActiveScene {
                    instance_id,
                    leases,
                    actors: bound_handles,
                });
                let msg = format!("Playing '{}' (press X to stop)", spec.display_name);
                self.ui_ctrl.director.status_banner = msg.clone();
                self.push_toast_info("Stage Director", msg);
                Ok(instance_id)
            }
            None => {
                for held in leases {
                    self.leases.release(held, &mut self.pending_init_cmds);
                }
                for actor in bound_handles {
                    self.pending_init_cmds.push(SceneCommand::SetAmbientAiLock {
                        actor,
                        locked: false,
                    });
                }
                let msg = format!("Failed to start '{}'", spec.display_name);
                self.ui_ctrl.director.status_banner = msg.clone();
                self.push_toast_warning("Stage Director", msg.clone());
                Err(msg)
            }
        }
    }

    pub(crate) fn director_stop_scene(&mut self) {
        if let Some(active) = self.director_state.active_scene.take() {
            let _ = self.abort_scene(active.instance_id);
            for lease_id in active.leases {
                self.leases.release(lease_id, &mut self.pending_init_cmds);
            }
            // Guarantee every bound actor is released from kinematic shells and ambient AI locks
            // even if aborted during Stage-1 approach so ambient NPCs never remain stuck standing.
            for actor in active.actors {
                self.pending_init_cmds.push(SceneCommand::SetKinematicSceneShell {
                    actor,
                    enabled: false,
                    disable_native_ik: false,
                });
                self.pending_init_cmds.push(SceneCommand::SetAmbientAiLock {
                    actor,
                    locked: false,
                });
            }
            self.ui_ctrl.director.status_banner = "Scene stopped".into();
            self.push_toast_info("Stage Director", "Scene stopped");
        }
    }

    fn advance_director_queue(&mut self) {
        if self.ui_ctrl.director.queue.is_empty() {
            self.ui_ctrl.director.queue_running = false;
            self.ui_ctrl.director.status_banner = "Queue finished".into();
            return;
        }
        let next = self.ui_ctrl.director.queue.remove(0);
        if self.director_start_scene(next.scene_hash).is_err() {
            self.ui_ctrl.director.queue_running = false;
        }
    }

    fn director_summon_preset(&mut self, preset_id: &str) {
        if self.safe_mode_active || !self.live_capabilities().contains(Capability::GameCommands) {
            self.ui_ctrl.director.status_banner = "Story Mode commands unavailable".into();
            return;
        }
        if self.director_state.pending_summon_preset.is_some() {
            self.ui_ctrl.director.status_banner = "Summon already loading".into();
            return;
        }
        let spec = TestActorPreset::new(preset_id);
        match self.bridge.test_actor(TestActorCommand::SpawnPreset(spec)) {
            Ok(TestActorStatus::Loading) => {
                self.director_state.pending_summon_preset = Some(preset_id.to_string());
                self.ui_ctrl.director.status_banner = format!("Summoning {preset_id}...");
            }
            Ok(TestActorStatus::Ready(handle)) => {
                self.director_state.summoned_handle = Some(handle);
                self.adopt_summoned_handle_if_live(handle);
                self.ui_ctrl.director.status_banner = format!("Summoned {preset_id} #{}", handle.raw);
            }
            Ok(TestActorStatus::Empty) => {
                self.ui_ctrl.director.status_banner = "Summon returned empty".into();
            }
            Err(err) => {
                self.ui_ctrl.director.status_banner = err.to_string();
                self.push_toast_warning("Stage Director", err);
            }
        }
    }

    fn poll_director_summon(&mut self) {
        let Some(preset_id) = self.director_state.pending_summon_preset.clone() else {
            return;
        };
        match self.bridge.test_actor(TestActorCommand::Poll) {
            Ok(TestActorStatus::Loading) => {}
            Ok(TestActorStatus::Ready(handle)) => {
                self.director_state.pending_summon_preset = None;
                self.director_state.summoned_handle = Some(handle);
                self.adopt_summoned_handle_if_live(handle);
                let msg = format!("Summoned {preset_id} #{}", handle.raw);
                self.ui_ctrl.director.status_banner = msg.clone();
                self.push_toast_info("Stage Director", msg);
            }
            Ok(TestActorStatus::Empty) => {
                self.director_state.pending_summon_preset = None;
                self.ui_ctrl.director.status_banner = "Summon canceled".into();
            }
            Err(err) => {
                self.director_state.pending_summon_preset = None;
                self.ui_ctrl.director.status_banner = err.to_string();
                self.push_toast_warning("Stage Director", err);
            }
        }
    }

    fn adopt_summoned_handle_if_live(&mut self, handle: EntityHandle) {
        if let Some(actor) = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == handle)
        {
            let id = identity_from_actor(actor);
            let _ = self.ui_ctrl.director.pick_partner(id);
        }
    }

    fn director_remove_summoned(&mut self) {
        if self.director_state.has_active_scene() {
            self.director_stop_scene();
        }
        self.director_state.pending_summon_preset = None;
        let removed_handle = self.director_state.summoned_handle.take();
        if let Some(h) = removed_handle {
            self.ui_ctrl
                .director
                .picked_partners
                .retain(|id| id.handle_raw != h.raw);
        }
        match self.bridge.test_actor(TestActorCommand::Remove) {
            Ok(_) => {
                self.ui_ctrl.director.status_banner = "Summoned actor removed".into();
            }
            Err(err) => {
                self.ui_ctrl.director.status_banner = err.to_string();
            }
        }
    }

    /// Hit-test a screen point `(px, py)` against nearby actors projected through `camera`.
    pub(crate) fn director_hit_test_world_actor(
        &self,
        camera: &CameraProjection,
        px: f32,
        py: f32,
    ) -> Option<DirectorActorIdentity> {
        let player_handle = self.main_snapshot.player_handle;
        let mut best: Option<(f32, DirectorActorIdentity)> = None;
        for a in &self.main_snapshot.actors {
            if a.handle == player_handle && !self.ui_ctrl.director.watch_only {
                continue;
            }
            let base = a.root.position;
            let Some(p_mid) = project_world_to_screen(camera, [base[0], base[1], base[2] + 0.95])
            else {
                continue;
            };
            let p_head =
                project_world_to_screen(camera, [base[0], base[1], base[2] + 1.80]).unwrap_or(p_mid);
            let p_feet =
                project_world_to_screen(camera, [base[0], base[1], base[2]]).unwrap_or(p_mid);
            let top_y = p_head[1].min(p_mid[1]).min(p_feet[1]) - 18.0;
            let bot_y = p_head[1].max(p_mid[1]).max(p_feet[1]) + 10.0;
            let half_w = ((bot_y - top_y) * 0.28).clamp(22.0, 72.0);
            let cx = p_mid[0];
            if px >= cx - half_w && px <= cx + half_w && py >= top_y && py <= bot_y {
                let dist_sq = (px - cx).powi(2) + (py - p_mid[1]).powi(2);
                if best.is_none_or(|(d, _)| dist_sq < d) {
                    best = Some((dist_sq, identity_from_actor(a)));
                }
            }
        }
        best.map(|(_, id)| id)
    }

    /// Unproject screen coordinates `(px, py)` onto the player's ground plane, clamped to
    /// [`MAX_PREVIEW_PLACE_RADIUS_M`] horizontally so horizon rays never fling the preview away.
    pub(crate) fn director_unproject_preview_ground(
        &self,
        camera: &CameraProjection,
        px: f32,
        py: f32,
    ) -> Option<[f32; 3]> {
        let player_pos = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == self.main_snapshot.player_handle)
            .map_or([0.0f32; 3], |p| p.root.position);
        let hit = unproject_screen_to_plane_z(camera, px, py, player_pos[2])?;
        let dx = hit[0] - player_pos[0];
        let dy = hit[1] - player_pos[1];
        let dist = dx.hypot(dy);
        if !dist.is_finite() {
            return None;
        }
        if dist > MAX_PREVIEW_PLACE_RADIUS_M {
            let scale = MAX_PREVIEW_PLACE_RADIUS_M / dist;
            Some([
                player_pos[0] + dx * scale,
                player_pos[1] + dy * scale,
                player_pos[2],
            ])
        } else {
            Some(hit)
        }
    }

    /// Handle a pointer event while Stage Director is visible. Returns `true` if consumed.
    pub(crate) fn handle_director_pointer(
        &mut self,
        ptr: backlot_native::OverlayPointerEvent,
        vw: u32,
        vh: u32,
        camera: Option<&CameraProjection>,
        tick: TickId,
    ) -> bool {
        if !self.ui_ctrl.director.visible {
            return false;
        }
        let px = (ptr.x as f32).clamp(0.0, vw.max(1) as f32);
        let py = (ptr.y as f32).clamp(0.0, vh.max(1) as f32);
        self.ui_ctrl.director.pointer_pos = Some([px, py]);
        let lay = StageDirectorLayout::compute(vw, vh, self.ui_ctrl.director.queue.len());
        let list_len = self.ui_ctrl.director.active_list_len();
        let queue_len = self.ui_ctrl.director.queue.len();
        let over_ui = lay.contains_point(px, py, queue_len > 0);

        match ptr.kind {
            backlot_native::OverlayPointerKind::Move => {
                if self.ui_ctrl.director.preview_dragging {
                    if self.ui_ctrl.director.tab == DirectorTab::Scene {
                        if let Some(pt) =
                            camera.and_then(|cam| self.director_unproject_preview_ground(cam, px, py))
                        {
                            self.ui_ctrl.director.preview_anchor = Some(pt);
                        }
                        self.ui_ctrl.director.hovered_list_row = None;
                        self.ui_ctrl.director.hovered_world_actor = None;
                        return true;
                    }
                    self.ui_ctrl.director.preview_dragging = false;
                }
                if over_ui {
                    self.ui_ctrl.director.hovered_world_actor = None;
                    if let Some(DirectorHitTarget::ListRow(r) | DirectorHitTarget::ListRowQueueAdd(r)) =
                        lay.hit_test(
                            px,
                            py,
                            self.ui_ctrl.director.tab,
                            self.ui_ctrl.director.partners_subtab,
                            list_len,
                            queue_len,
                        )
                    {
                        self.ui_ctrl.director.hovered_list_row = Some(r);
                    } else {
                        self.ui_ctrl.director.hovered_list_row = None;
                    }
                } else {
                    self.ui_ctrl.director.hovered_list_row = None;
                    self.ui_ctrl.director.hovered_world_actor =
                        camera.and_then(|cam| self.director_hit_test_world_actor(cam, px, py));
                }
                true
            }
            backlot_native::OverlayPointerKind::LeftDown => {
                if over_ui {
                    if let Some(target) = lay.hit_test(
                        px,
                        py,
                        self.ui_ctrl.director.tab,
                        self.ui_ctrl.director.partners_subtab,
                        list_len,
                        queue_len,
                    ) {
                        // On the SCENE tab, first click selects & previews; second click plays immediately.
                        if let DirectorHitTarget::ListRow(vis_row) = target {
                            if self.ui_ctrl.director.tab == DirectorTab::Scene {
                                let abs_idx = self.ui_ctrl.director.scroll_offset + vis_row;
                                if let Some(scene) = self.ui_ctrl.director.filtered_scenes().get(abs_idx) {
                                    let hash = scene.scene_hash;
                                    let is_double = self
                                        .director_state
                                        .last_scene_click
                                        .is_some_and(|(h, t)| {
                                            h == hash && tick.saturating_sub(t) <= DOUBLE_CLICK_WINDOW_TICKS
                                        });
                                    self.ui_ctrl.director.selected_index = abs_idx;
                                    self.director_state.last_scene_click = Some((hash, tick));
                                    if is_double {
                                        self.ui_ctrl
                                            .director
                                            .push_action(StageDirectorAction::PlayScene { scene_hash: hash });
                                    }
                                    return true;
                                }
                            }
                        }
                        self.ui_ctrl.director.handle_hit(target, lay.visible_rows);
                    }
                    return true;
                }
                // On SCENE tab, LMB in open 3D world places & drags the preview hologram across the ground.
                if self.ui_ctrl.director.tab == DirectorTab::Scene
                    && self.ui_ctrl.director.preview_target_scene().is_some()
                {
                    if let Some(pt) =
                        camera.and_then(|cam| self.director_unproject_preview_ground(cam, px, py))
                    {
                        self.ui_ctrl.director.preview_anchor = Some(pt);
                        self.ui_ctrl.director.preview_dragging = true;
                        self.ui_ctrl.director.status_banner =
                            "Preview placed (drag LMB, Wheel/[/] turn, R reset)".into();
                    } else {
                        self.ui_ctrl.director.status_banner =
                            "Aim at ground to place preview".into();
                    }
                    return true;
                }
                // On PARTNERS tab (world click outside dock): pick hovered 3D actor directly.
                if let Some(actor_id) =
                    camera.and_then(|cam| self.director_hit_test_world_actor(cam, px, py))
                {
                    if self.ui_ctrl.director.pick_partner(actor_id) {
                        self.ui_ctrl.director.status_banner =
                            format!("Picked actor #{}", actor_id.handle_raw);
                    }
                }
                true
            }
            backlot_native::OverlayPointerKind::RightDown => {
                if !over_ui {
                    if let Some(actor_id) =
                        camera.and_then(|cam| self.director_hit_test_world_actor(cam, px, py))
                    {
                        if self.ui_ctrl.director.unpick_partner(actor_id) {
                            self.ui_ctrl.director.status_banner =
                                format!("Unpicked actor #{}", actor_id.handle_raw);
                            return true;
                        }
                    }
                    // Hold RMB in open viewport to look/orbit camera without closing the dock.
                    self.ui_ctrl.director.rmb_camera_held = true;
                }
                true
            }
            backlot_native::OverlayPointerKind::RightUp => {
                self.ui_ctrl.director.rmb_camera_held = false;
                true
            }
            backlot_native::OverlayPointerKind::Wheel => {
                if over_ui {
                    let delta = if ptr.wheel_delta > 0 {
                        -1
                    } else if ptr.wheel_delta < 0 {
                        1
                    } else {
                        0
                    };
                    if delta != 0 {
                        self.ui_ctrl.director.scroll_by(delta, lay.visible_rows);
                    }
                } else if self.ui_ctrl.director.tab == DirectorTab::Scene
                    && self.ui_ctrl.director.preview_target_scene().is_some()
                    && !self.ui_ctrl.director.rmb_camera_held
                {
                    let step = if ptr.wheel_delta > 0 {
                        PREVIEW_YAW_STEP_DEG
                    } else if ptr.wheel_delta < 0 {
                        -PREVIEW_YAW_STEP_DEG
                    } else {
                        0.0
                    };
                    if step != 0.0 {
                        self.ui_ctrl.director.rotate_preview_yaw(step);
                        self.ui_ctrl.director.status_banner = format!(
                            "Preview yaw {:+.0} deg (G/Drag place, R reset)",
                            self.ui_ctrl.director.preview_yaw_offset_deg
                        );
                    }
                } else if self.is_live_camera_unlocked() {
                    self.push_live_camera_wheel_delta(i32::from(ptr.wheel_delta));
                }
                true
            }
            backlot_native::OverlayPointerKind::LeftUp => {
                self.ui_ctrl.director.preview_dragging = false;
                true
            }
        }
    }

    /// Handle a keyboard press while Stage Director is visible. Returns `true` if consumed.
    pub(crate) fn handle_director_key(
        &mut self,
        mapped_vk: u32,
        is_fresh_press: bool,
        vw: u32,
        vh: u32,
        camera: Option<&CameraProjection>,
    ) -> bool {
        if !self.ui_ctrl.director.visible {
            return false;
        }
        // Allow WASD camera flight while holding RMB in the live world.
        if self.ui_ctrl.director.rmb_camera_held
            && matches!(mapped_vk, 0x57 | 0x41 | 0x53 | 0x44)
        {
            return false;
        }

        let lay = StageDirectorLayout::compute(vw, vh, self.ui_ctrl.director.queue.len());

        // Search input capture when SearchBox is focused on SCENE tab.
        if self.ui_ctrl.director.search_active && self.ui_ctrl.director.tab == DirectorTab::Scene {
            if is_fresh_press && mapped_vk == 0x1B {
                self.ui_ctrl.director.clear_search();
                return true;
            }
            if is_fresh_press && mapped_vk == 0x0D {
                self.ui_ctrl.director.search_active = false;
                return true;
            }
            if mapped_vk == 0x08 {
                self.ui_ctrl.director.pop_search_char();
                return true;
            }
            if is_fresh_press {
                if let Some(ch) = vk_to_search_char(mapped_vk) {
                    self.ui_ctrl.director.push_search_char(ch);
                    return true;
                }
            }
        }

        match mapped_vk {
            0x1B if is_fresh_press => {
                self.close_stage_director();
                true
            }
            0x51 if is_fresh_press => {
                // Q: switch to PARTNERS
                self.ui_ctrl.director.switch_tab(DirectorTab::Partners);
                true
            }
            0x45 if is_fresh_press => {
                // E: switch to SCENE
                self.ui_ctrl.director.switch_tab(DirectorTab::Scene);
                true
            }
            0x50 if is_fresh_press => {
                // P: toggle Watch Only
                self.ui_ctrl.director.toggle_watch_only();
                true
            }
            0x2E if is_fresh_press => {
                // DEL: remove summoned actor
                self.ui_ctrl
                    .director
                    .push_action(StageDirectorAction::RemoveSummoned);
                true
            }
            0x58 if is_fresh_press => {
                // X: stop active scene
                self.ui_ctrl
                    .director
                    .push_action(StageDirectorAction::StopActiveScene);
                true
            }
            0x47 if is_fresh_press && self.ui_ctrl.director.tab == DirectorTab::Scene => {
                // G: place 3D scene preview at cursor on ground plane
                let cursor = self
                    .ui_ctrl
                    .director
                    .pointer_pos
                    .unwrap_or([(vw.max(1) as f32) * 0.5, (vh.max(1) as f32) * 0.5]);
                if let Some(pt) = camera.and_then(|cam| {
                    self.director_unproject_preview_ground(cam, cursor[0], cursor[1])
                }) {
                    self.ui_ctrl.director.preview_anchor = Some(pt);
                    self.ui_ctrl.director.status_banner =
                        "Preview placed (drag LMB, Wheel/[/] turn, R reset)".into();
                } else {
                    self.ui_ctrl.director.status_banner =
                        "Aim at ground to place preview".into();
                }
                true
            }
            0x52 if is_fresh_press && self.ui_ctrl.director.tab == DirectorTab::Scene => {
                // R: reset 3D scene preview position & yaw back to default
                self.ui_ctrl.director.reset_preview_placement();
                self.ui_ctrl.director.status_banner = "Preview reset to default".into();
                true
            }
            0xDB if is_fresh_press && self.ui_ctrl.director.tab == DirectorTab::Scene => {
                // '[': rotate 3D scene preview counter-clockwise
                self.ui_ctrl
                    .director
                    .rotate_preview_yaw(-PREVIEW_YAW_STEP_DEG);
                self.ui_ctrl.director.status_banner = format!(
                    "Preview yaw {:+.0} deg (G/Drag place, R reset)",
                    self.ui_ctrl.director.preview_yaw_offset_deg
                );
                true
            }
            0xDD if is_fresh_press && self.ui_ctrl.director.tab == DirectorTab::Scene => {
                // ']': rotate 3D scene preview clockwise
                self.ui_ctrl
                    .director
                    .rotate_preview_yaw(PREVIEW_YAW_STEP_DEG);
                self.ui_ctrl.director.status_banner = format!(
                    "Preview yaw {:+.0} deg (G/Drag place, R reset)",
                    self.ui_ctrl.director.preview_yaw_offset_deg
                );
                true
            }
            0xBF if is_fresh_press && self.ui_ctrl.director.tab == DirectorTab::Scene => {
                // '/': focus search box
                self.ui_ctrl.director.search_active = !self.ui_ctrl.director.search_active;
                true
            }
            0x26 => {
                self.ui_ctrl.director.move_selection(-1, lay.visible_rows);
                true
            }
            0x28 => {
                self.ui_ctrl.director.move_selection(1, lay.visible_rows);
                true
            }
            0x0D if is_fresh_press => {
                self.ui_ctrl.director.activate_selected();
                true
            }
            _ => false,
        }
    }

    /// Draw Stage Director 3D world markers, 3D scene hologram preview, left dock, cast strip, and queue.
    pub(crate) fn draw_stage_director(
        &self,
        dl: &mut OverlayDrawList,
        camera: Option<&CameraProjection>,
        viewport_w: u32,
        viewport_h: u32,
    ) {
        let dir = &self.ui_ctrl.director;
        if !dir.visible {
            return;
        }
        let lay = StageDirectorLayout::compute(viewport_w, viewport_h, dir.queue.len());

        // 1. 3D world transient overlays (overhead role diamonds + hover card + 3D scene preview).
        if let Some(proj) = camera {
            self.draw_director_world_markers(dl, proj, lay.ui_scale);
            self.draw_director_scene_preview_3d(dl, proj);
        }

        // 2. Main translucent left dock
        let dock_bg = OverlayColor::rgba(14, 16, 24, 214);
        dl.push_filled_rect(lay.dock.x, lay.dock.y, lay.dock.w, lay.dock.h, dock_bg);
        dl.push_filled_rect(
            lay.header.x,
            lay.header.y,
            lay.header.w,
            lay.header.h,
            OverlayColor::HEADER_BG,
        );
        dl.push_rect_outline(
            lay.dock.x,
            lay.dock.y,
            lay.dock.w,
            lay.dock.h,
            1.5,
            OverlayColor::CYAN,
        );
        dl.push_text(
            lay.header.x + 10.0,
            lay.header.y + ((lay.header.h - 8.0 * lay.text_scale) * 0.5).max(2.0),
            lay.text_scale,
            OverlayColor::WHITE,
            "STAGE DIRECTOR  [F8/Esc]  [Q/E] Tabs",
        );

        // Top tabs: PARTNERS | SCENE
        draw_button(
            dl,
            lay.tab_partners,
            "Q  PARTNERS",
            dir.tab == DirectorTab::Partners,
            lay.text_scale,
            if dir.tab == DirectorTab::Partners {
                OverlayColor::CYAN
            } else {
                OverlayColor::ACCENT
            },
        );
        draw_button(
            dl,
            lay.tab_scene,
            "E  SCENE",
            dir.tab == DirectorTab::Scene,
            lay.text_scale,
            if dir.tab == DirectorTab::Scene {
                OverlayColor::CYAN
            } else {
                OverlayColor::ACCENT
            },
        );

        match dir.tab {
            DirectorTab::Partners => {
                draw_button(
                    dl,
                    lay.subtab_nearby,
                    "Nearby",
                    dir.partners_subtab == PartnersSubTab::Nearby,
                    lay.small_text_scale,
                    OverlayColor::ACCENT,
                );
                draw_button(
                    dl,
                    lay.subtab_summon,
                    "Summon",
                    dir.partners_subtab == PartnersSubTab::Summon,
                    lay.small_text_scale,
                    OverlayColor::ACCENT,
                );
                draw_button(
                    dl,
                    lay.watch_toggle,
                    if dir.watch_only {
                        "[P] Watch: ON"
                    } else {
                        "[P] Watch: OFF"
                    },
                    dir.watch_only,
                    lay.small_text_scale,
                    if dir.watch_only {
                        OverlayColor::AMBER
                    } else {
                        OverlayColor::ACCENT
                    },
                );

                match dir.partners_subtab {
                    PartnersSubTab::Nearby => {
                        draw_button(
                            dl,
                            lay.nearby_filter_btn,
                            &format!("Filter: {}", dir.nearby_filter.label()),
                            false,
                            lay.small_text_scale,
                            OverlayColor::ACCENT,
                        );
                        let nearby = dir.filtered_nearby();
                        let start = dir.scroll_offset.min(nearby.len());
                        for (vis_idx, actor) in nearby
                            .iter()
                            .skip(start)
                            .take(lay.visible_rows)
                            .enumerate()
                        {
                            let abs_idx = start + vis_idx;
                            let ry = lay.list_area.y + (vis_idx as f32) * lay.row_h;
                            let is_sel = abs_idx == dir.selected_index
                                || dir.hovered_list_row == Some(vis_idx);
                            if is_sel {
                                dl.push_filled_rect(
                                    lay.list_area.x,
                                    ry,
                                    lay.list_area.w,
                                    lay.row_h - 2.0,
                                    OverlayColor::rgba(36, 48, 68, 220),
                                );
                            }
                            let role_slot = dir.role_slot_of(actor.identity);
                            if let Some(slot) = role_slot {
                                let rc = role_overlay_color(slot);
                                dl.push_filled_rect(
                                    lay.list_area.x + 4.0,
                                    ry + (lay.row_h - 10.0) * 0.5,
                                    10.0,
                                    10.0,
                                    rc,
                                );
                            }
                            let text_x = lay.list_area.x + 20.0;
                            let text_y = ry + ((lay.row_h - 8.0 * lay.small_text_scale) * 0.5).max(2.0);
                            let line = format!(
                                "{}  {:.1}m  {}cm  ({} scenes){}",
                                actor.label,
                                actor.distance_m,
                                actor.height_cm,
                                actor.compatible_scene_count,
                                if actor.available { "" } else { " [BUSY]" }
                            );
                            let col = if let Some(slot) = role_slot {
                                role_overlay_color(slot)
                            } else if !actor.available {
                                OverlayColor::rgba(160, 160, 175, 220)
                            } else {
                                OverlayColor::WHITE
                            };
                            dl.push_text(text_x, text_y, lay.small_text_scale, col, truncate_chars(&line, 44));
                        }
                        if nearby.is_empty() {
                            dl.push_text(
                                lay.list_area.x + 8.0,
                                lay.list_area.y + 8.0,
                                lay.small_text_scale,
                                OverlayColor::AMBER,
                                "No nearby actors within 25 m (use Summon tab)",
                            );
                        }
                    }
                    PartnersSubTab::Summon => {
                        draw_button(
                            dl,
                            lay.remove_summon_btn,
                            "[DEL] Remove",
                            self.director_state.summoned_handle.is_some(),
                            lay.small_text_scale,
                            OverlayColor::AMBER,
                        );
                        let start = dir.scroll_offset.min(STAGE_DIRECTOR_SUMMON_PRESETS.len());
                        for (vis_idx, &(preset_id, display)) in STAGE_DIRECTOR_SUMMON_PRESETS
                            .iter()
                            .skip(start)
                            .take(lay.visible_rows)
                            .enumerate()
                        {
                            let abs_idx = start + vis_idx;
                            let ry = lay.list_area.y + (vis_idx as f32) * lay.row_h;
                            let is_sel = abs_idx == dir.selected_index
                                || dir.hovered_list_row == Some(vis_idx);
                            if is_sel {
                                dl.push_filled_rect(
                                    lay.list_area.x,
                                    ry,
                                    lay.list_area.w,
                                    lay.row_h - 2.0,
                                    OverlayColor::rgba(36, 48, 68, 220),
                                );
                            }
                            let text_y = ry + ((lay.row_h - 8.0 * lay.small_text_scale) * 0.5).max(2.0);
                            dl.push_text(
                                lay.list_area.x + 8.0,
                                text_y,
                                lay.small_text_scale,
                                if is_sel { OverlayColor::CYAN } else { OverlayColor::WHITE },
                                format!("+ Summon {display}  [{preset_id}]"),
                            );
                        }
                    }
                }
            }
            DirectorTab::Scene => {
                draw_button(
                    dl,
                    lay.scene_scope_btn,
                    dir.scene_scope.label(),
                    dir.scene_scope == backlot_menu::SceneScopeFilter::Playable,
                    lay.small_text_scale,
                    OverlayColor::ACCENT,
                );
                let pack_lbl = dir
                    .pack_filter
                    .as_deref()
                    .map(|p| format!("P:{}", truncate_chars(p, 8)))
                    .unwrap_or_else(|| "Pack:All".into());
                draw_button(
                    dl,
                    lay.pack_filter_btn,
                    &pack_lbl,
                    dir.pack_filter.is_some(),
                    lay.small_text_scale,
                    OverlayColor::ACCENT,
                );
                let tag_lbl = dir
                    .tag_filter
                    .as_deref()
                    .map(|t| format!("T:{}", truncate_chars(t, 8)))
                    .unwrap_or_else(|| "Tag:All".into());
                draw_button(
                    dl,
                    lay.tag_filter_btn,
                    &tag_lbl,
                    dir.tag_filter.is_some(),
                    lay.small_text_scale,
                    OverlayColor::ACCENT,
                );
                let anc_lbl = dir
                    .anchor_filter
                    .as_deref()
                    .map(|a| format!("A:{}", truncate_chars(a, 8)))
                    .unwrap_or_else(|| "Anc:All".into());
                draw_button(
                    dl,
                    lay.anchor_filter_btn,
                    &anc_lbl,
                    dir.anchor_filter.is_some(),
                    lay.small_text_scale,
                    OverlayColor::ACCENT,
                );

                // Search bar
                let search_lbl = if dir.search_query.is_empty() {
                    if dir.search_active {
                        "Search: _ (type, Esc clears)".into()
                    } else {
                        "[/] Search scenes...".into()
                    }
                } else if dir.search_active {
                    format!("Search: {}_", dir.search_query)
                } else {
                    format!("Search: {}", dir.search_query)
                };
                draw_button(
                    dl,
                    lay.search_box,
                    &search_lbl,
                    dir.search_active,
                    lay.small_text_scale,
                    if dir.search_active {
                        OverlayColor::CYAN
                    } else {
                        OverlayColor::ACCENT
                    },
                );

                let scenes = dir.filtered_scenes();
                let start = dir.scroll_offset.min(scenes.len());
                for (vis_idx, scene) in scenes
                    .iter()
                    .skip(start)
                    .take(lay.visible_rows)
                    .enumerate()
                {
                    let abs_idx = start + vis_idx;
                    let ry = lay.list_area.y + (vis_idx as f32) * lay.row_h;
                    let is_sel =
                        abs_idx == dir.selected_index || dir.hovered_list_row == Some(vis_idx);
                    if is_sel {
                        dl.push_filled_rect(
                            lay.list_area.x,
                            ry,
                            lay.list_area.w,
                            lay.row_h - 2.0,
                            OverlayColor::rgba(36, 48, 68, 225),
                        );
                    }
                    // Role-color mini pips indicating role count
                    for r in 0..usize::from(scene.role_count).min(4) {
                        dl.push_filled_rect(
                            lay.list_area.x + 4.0 + (r as f32) * 7.0,
                            ry + (lay.row_h - 8.0) * 0.5,
                            5.0,
                            8.0,
                            role_overlay_color(r),
                        );
                    }
                    let text_x = lay.list_area.x + 36.0;
                    let text_y = ry + ((lay.row_h - 8.0 * lay.small_text_scale) * 0.5).max(2.0);
                    let row_lbl = format!(
                        "{} ({}P)",
                        truncate_chars(&scene.display_name, 26),
                        scene.role_count
                    );
                    let col = if !scene.playable {
                        OverlayColor::rgba(165, 165, 180, 210)
                    } else if is_sel {
                        OverlayColor::CYAN
                    } else {
                        OverlayColor::WHITE
                    };
                    dl.push_text(text_x, text_y, lay.small_text_scale, col, row_lbl);

                    // '+' enqueue button on right edge
                    let plus_rect = DirectorRect::new(
                        lay.list_area.x + lay.list_area.w - lay.queue_add_btn_w,
                        ry + 1.0,
                        lay.queue_add_btn_w - 2.0,
                        lay.row_h - 4.0,
                    );
                    draw_button(dl, plus_rect, "+", false, lay.small_text_scale, OverlayColor::GREEN);
                }
                if scenes.is_empty() {
                    dl.push_text(
                        lay.list_area.x + 8.0,
                        lay.list_area.y + 8.0,
                        lay.small_text_scale,
                        OverlayColor::AMBER,
                        "No scenes match filters (pick a partner or switch to All)",
                    );
                }
            }
        }

        // Status banner footer inside dock
        let footer_y = lay.dock.y + lay.dock.h - (20.0 * lay.ui_scale).round();
        let footer_text = if !dir.status_banner.is_empty() {
            truncate_chars(&dir.status_banner, 48)
        } else if dir.tab == DirectorTab::Scene {
            "Enter: Play | G/Drag: Move | Wheel/[/]: Turn | R: Reset".into()
        } else {
            "LMB World: Pick | RMB World: Unpick / Hold Orbit".into()
        };
        dl.push_text(
            lay.dock.x + 10.0,
            footer_y,
            lay.small_text_scale,
            OverlayColor::GREEN,
            footer_text,
        );

        // 3. Bottom-left role-colored cast strip
        dl.push_filled_rect(
            lay.cast_strip.x,
            lay.cast_strip.y,
            lay.cast_strip.w,
            lay.cast_strip.h,
            dock_bg,
        );
        dl.push_rect_outline(
            lay.cast_strip.x,
            lay.cast_strip.y,
            lay.cast_strip.w,
            lay.cast_strip.h,
            1.25,
            OverlayColor::ACCENT,
        );
        dl.push_text(
            lay.cast_strip.x + 10.0,
            lay.cast_strip.y + 8.0,
            lay.small_text_scale,
            OverlayColor::CYAN,
            if dir.watch_only {
                "CAST (Watch Only)"
            } else {
                "CAST"
            },
        );
        draw_button(dl, lay.cast_swap_btn, "Swap", false, lay.small_text_scale, OverlayColor::ACCENT);
        draw_button(dl, lay.cast_clear_btn, "Clear", false, lay.small_text_scale, OverlayColor::AMBER);

        let cast = dir.effective_cast();
        for (slot, id) in cast.iter().enumerate() {
            let cy = lay.cast_strip.y + (32.0 * lay.ui_scale).round() + (slot as f32) * (19.0 * lay.ui_scale).round();
            let rc = role_overlay_color(slot);
            dl.push_filled_rect(lay.cast_strip.x + 10.0, cy + 2.0, 10.0, 10.0, rc);
            let name = if dir.player_identity == Some(*id) {
                "Player".to_string()
            } else if let Some(v) = dir.nearby_actors.iter().find(|a| a.identity == *id) {
                format!("{} ({}cm)", v.label, v.height_cm)
            } else {
                format!("Actor #{}", id.handle_raw)
            };
            dl.push_text(
                lay.cast_strip.x + 26.0,
                cy,
                lay.small_text_scale,
                rc,
                format!("Role {slot}: {name}"),
            );
        }
        if cast.is_empty() {
            dl.push_text(
                lay.cast_strip.x + 10.0,
                lay.cast_strip.y + (36.0 * lay.ui_scale).round(),
                lay.small_text_scale,
                OverlayColor::AMBER,
                "Pick partners in Nearby, Summon, or click in 3D world",
            );
        }

        // 4. Optional Queue panel (shown whenever queue has entries)
        if !dir.queue.is_empty() && lay.queue_panel.h > 0.0 {
            dl.push_filled_rect(
                lay.queue_panel.x,
                lay.queue_panel.y,
                lay.queue_panel.w,
                lay.queue_panel.h,
                dock_bg,
            );
            dl.push_rect_outline(
                lay.queue_panel.x,
                lay.queue_panel.y,
                lay.queue_panel.w,
                lay.queue_panel.h,
                1.25,
                OverlayColor::AMBER,
            );
            dl.push_text(
                lay.queue_panel.x + 10.0,
                lay.queue_panel.y + 8.0,
                lay.small_text_scale,
                OverlayColor::AMBER,
                format!(
                    "QUEUE ({}){}",
                    dir.queue.len(),
                    if dir.queue_running { " [RUNNING]" } else { "" }
                ),
            );
            draw_button(
                dl,
                lay.queue_play_btn,
                "Play",
                dir.queue_running,
                lay.small_text_scale,
                OverlayColor::GREEN,
            );
            draw_button(
                dl,
                lay.queue_stop_btn,
                "Stop",
                false,
                lay.small_text_scale,
                OverlayColor::RED,
            );
            draw_button(
                dl,
                lay.queue_clear_btn,
                "Clear",
                false,
                lay.small_text_scale,
                OverlayColor::AMBER,
            );
            let right = lay.queue_panel.x + lay.queue_panel.w - (10.0 * lay.ui_scale).round();
            let icon_w = (20.0 * lay.ui_scale).round();
            for (idx, item) in dir.queue.iter().take(lay.queue_visible_rows).enumerate() {
                let ry = lay.queue_list_y0 + (idx as f32) * lay.queue_row_h;
                dl.push_text(
                    lay.queue_panel.x + 10.0,
                    ry + 4.0,
                    lay.small_text_scale,
                    OverlayColor::WHITE,
                    format!("{}. {}", idx + 1, truncate_chars(&item.display_name, 16)),
                );
                dl.push_text(right - 3.0 * icon_w + 4.0, ry + 4.0, lay.small_text_scale, OverlayColor::CYAN, "^");
                dl.push_text(right - 2.0 * icon_w + 4.0, ry + 4.0, lay.small_text_scale, OverlayColor::CYAN, "v");
                dl.push_text(right - icon_w + 4.0, ry + 4.0, lay.small_text_scale, OverlayColor::RED, "x");
            }
        }

        // 5. High-contrast software mouse cursor rendered on top (RDR2 hides the OS cursor in-game).
        let cursor_pos = dir
            .pointer_pos
            .unwrap_or([(viewport_w as f32) * 0.5, (viewport_h as f32) * 0.5]);
        draw_director_cursor(
            dl,
            cursor_pos[0],
            cursor_pos[1],
            lay.ui_scale,
            dir.hovered_world_actor.is_some(),
        );
    }

    fn draw_director_world_markers(
        &self,
        dl: &mut OverlayDrawList,
        proj: &CameraProjection,
        ui_scale: f32,
    ) {
        let dir = &self.ui_ctrl.director;
        let radius = (11.0 * ui_scale).round();
        for a in &self.main_snapshot.actors {
            let id = identity_from_actor(a);
            let role_slot = dir.role_slot_of(id);
            let is_hovered = dir.hovered_world_actor == Some(id);
            if role_slot.is_none() && !is_hovered {
                continue;
            }
            let head_world = [a.root.position[0], a.root.position[1], a.root.position[2] + 1.98];
            let Some([sx, sy]) = project_world_to_screen(proj, head_world) else {
                continue;
            };
            if let Some(slot) = role_slot {
                let col = role_overlay_color(slot);
                draw_diamond_2d(dl, sx, sy, radius, 2.2, col);
                dl.push_text(
                    sx + radius + 4.0,
                    sy - 5.0,
                    0.9 * ui_scale,
                    col,
                    format!("R{slot}"),
                );
            } else if is_hovered {
                draw_diamond_2d(dl, sx, sy, radius * 0.9, 1.8, OverlayColor::CYAN);
            }
            if is_hovered {
                let card_w = (190.0 * ui_scale).round();
                let card_h = (42.0 * ui_scale).round();
                let cx = sx + radius + 6.0;
                let cy = sy - card_h - 6.0;
                dl.push_filled_rect(cx, cy, card_w, card_h, OverlayColor::PANEL_BG);
                dl.push_rect_outline(cx, cy, card_w, card_h, 1.0, OverlayColor::CYAN);
                let info = dir.nearby_actors.iter().find(|v| v.identity == id);
                let line1 = info.map_or_else(
                    || format!("Actor #{}", id.handle_raw),
                    |v| format!("{} ({:.1}m)", v.label, v.distance_m),
                );
                let line2 = info.map_or_else(
                    || "LMB Pick | RMB Unpick".into(),
                    |v| format!("{}cm | {} scenes", v.height_cm, v.compatible_scene_count),
                );
                dl.push_text(cx + 6.0, cy + 6.0, 0.85 * ui_scale, OverlayColor::WHITE, line1);
                dl.push_text(cx + 6.0, cy + 22.0, 0.80 * ui_scale, OverlayColor::CYAN, line2);
            }
        }
    }

    /// Resolve the Stage Director preview center & initiator yaw (`z_up_rh`, `-Y` forward).
    /// Shared by both the 3D hologram preview and `director_start_scene` so placed scenes play
    /// at the exact position and facing shown in the preview.
    pub(crate) fn director_preview_base_pose(&self) -> ([f32; 3], f32) {
        let player = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == self.main_snapshot.player_handle);
        let (default_pos, default_yaw) = match player {
            Some(p) => {
                let pos = p.root.position;
                let [qx, qy, qz, qw] = p.root.rotation;
                // Forward -Y rotated by player root quaternion in z_up_rh:
                // Quat::from_rotation_z(yaw) * (0, -1, 0) = (+sin(yaw), -cos(yaw), 0).
                let fx = -2.0 * (qx * qy - qw * qz);
                let fy = -(1.0 - 2.0 * (qx * qx + qz * qz));
                let len = fx.hypot(fy);
                let (dx, dy) = if len > 0.01 {
                    (fx / len, fy / len)
                } else {
                    (0.0, -1.0)
                };
                let yaw = dx.atan2(-dy);
                ([pos[0] + dx * 2.2, pos[1] + dy * 2.2, pos[2]], yaw)
            }
            None => ([0.0, -2.2, 0.0], 0.0),
        };
        let base_pos = self.ui_ctrl.director.preview_anchor.unwrap_or(default_pos);
        let base_yaw = default_yaw + self.ui_ctrl.director.preview_yaw_offset_deg.to_radians();
        (base_pos, base_yaw)
    }

    /// Render a zero-entity-churn 3D animated volumetric point-cloud hologram preview of the
    /// hovered/selected scene, retargeted to each picked actor's real `SkeletonMetrics`.
    /// Hidden automatically while any scene is actively playing.
    fn draw_director_scene_preview_3d(&self, dl: &mut OverlayDrawList, proj: &CameraProjection) {
        if self.director_state.has_active_scene() || self.runner.active_count() > 0 {
            return;
        }
        let Some(scene_view) = self.ui_ctrl.director.preview_target_scene() else {
            return;
        };
        let snap = self.manifests.current();
        let Some(spec) = snap.scenes.get(&scene_view.scene_hash) else {
            return;
        };
        let Some(node) = spec
            .nodes
            .iter()
            .find(|n| n.id == spec.entry_node)
            .or_else(|| spec.nodes.first())
        else {
            return;
        };

        let (base_pos, base_yaw) = self.director_preview_base_pose();
        let cast = self.ui_ctrl.director.effective_cast();
        let role_count = spec.roles.len().clamp(1, 4);
        let resolve_role_skel = |idx: usize| -> SkeletonMetrics {
            cast.get(idx)
                .and_then(|id| {
                    self.main_snapshot
                        .actors
                        .iter()
                        .find(|a| identity_from_actor(a) == *id)
                })
                .map_or_else(SkeletonMetrics::preset_average, |a| a.skeleton)
        };
        let init_skel = resolve_role_skel(0);
        let targ_skel = resolve_role_skel(1);
        let sep = preview_pair_separation_m(spec, &snap, &scene_view.pack_id, init_skel, targ_skel);
        let preview_t = self.ui_ctrl.director.preview_time_sec;
        // Canonical `-Y` forward direction in `z_up_rh`: `R_z(yaw) * (0, -1, 0) = (+sin, -cos, 0)`.
        let (base_sin, base_cos) = base_yaw.sin_cos();
        let fwd_x = base_sin;
        let fwd_y = -base_cos;
        let ui_scale = (proj.viewport_h / 1080.0).clamp(0.85, 2.0);
        let dot_size = (2.8 * ui_scale).clamp(2.2, 4.6);

        // Draw ground placement gizmo (3D RGB axes + outer cyan placement ring when custom-placed).
        let is_custom_placed = self.ui_ctrl.director.preview_anchor.is_some()
            || self.ui_ctrl.director.preview_yaw_offset_deg.abs() > 0.1;
        let _ = push_world_axes_3d(dl, proj, [base_pos[0], base_pos[1], base_pos[2] + 0.03], 0.38, 2.0);
        if is_custom_placed {
            let ring_col = if self.ui_ctrl.director.preview_dragging {
                OverlayColor::AMBER
            } else {
                OverlayColor::CYAN
            };
            emit_ground_halo(dl, proj, base_pos, (sep * 0.5 + 0.45).clamp(0.75, 1.4), ring_col);
        }
        if let Some([gx, gy]) = project_world_to_screen(proj, [base_pos[0], base_pos[1], base_pos[2] + 0.05]) {
            let hint = if is_custom_placed {
                format!(
                    "PLACED ({:+.0} deg) | Drag/G Move | Wheel/[/] Turn | R Reset",
                    self.ui_ctrl.director.preview_yaw_offset_deg
                )
            } else {
                "PREVIEW | G or LMB Drag: Move | Wheel/[/]: Turn | R: Reset".into()
            };
            dl.push_text(
                gx - 90.0 * ui_scale,
                gy + 12.0 * ui_scale,
                0.80 * ui_scale,
                if is_custom_placed { OverlayColor::CYAN } else { OverlayColor::rgba(210, 225, 240, 200) },
                hint,
            );
        }

        for (role_idx, role_spec) in spec.roles.iter().enumerate().take(role_count) {
            let skel = resolve_role_skel(role_idx);

            // Place Role 0 at `center - 0.5*sep * fwd` facing `+fwd` and Role 1 at
            // `center + 0.5*sep * fwd` facing `-fwd`, matching `SceneRunner::plan_pair_align`.
            let offset_along = if role_count == 1 {
                0.0
            } else if role_idx == 0 {
                -sep * 0.5
            } else if role_idx == 1 {
                sep * 0.5
            } else {
                (role_idx as f32 - 1.0) * 0.65
            };
            let role_yaw = if role_idx % 2 == 0 {
                base_yaw
            } else {
                base_yaw + std::f32::consts::PI
            };
            let role_pos = [
                base_pos[0] + offset_along * fwd_x,
                base_pos[1] + offset_along * fwd_y,
                base_pos[2],
            ];
            let (half_s, half_c) = (role_yaw * 0.5).sin_cos();
            let root_tf = TransformPod {
                position: role_pos,
                rotation: [0.0, 0.0, half_s, half_c],
            };

            // Resolve matching entry-node `.bclip` via `bclip_path` first (same as SceneRunner),
            // falling back to `anim_clip`, then scale pelvis height and retarget T-pose arms.
            let clip_spec = node.clips.iter().find(|c| c.role == role_spec.slot);
            let clip_rate = clip_spec.map_or(1.0, |c| {
                if c.rate.is_finite() && c.rate > 0.05 {
                    c.rate
                } else {
                    1.0
                }
            });
            let bclip = clip_spec.and_then(|c| {
                c.bclip_path
                    .as_deref()
                    .and_then(|path| {
                        self.bclip_library
                            .get_for_pack(Some(&scene_view.pack_id), path)
                            .or_else(|| self.bclip_library.resolve(path).map(|(_, clip)| clip))
                    })
                    .or_else(|| {
                        self.bclip_library
                            .get_for_pack(Some(&scene_view.pack_id), &c.anim_clip)
                    })
                    .or_else(|| {
                        self.bclip_library
                            .resolve(&c.anim_clip)
                            .map(|(_, clip)| clip)
                    })
            });
            let overrides = if let Some(clip) = bclip {
                let mut poses = clip
                    .sample_with_looping(preview_t * clip_rate, true)
                    .bone_poses;
                if let Some(src_mm) = clip.header.source_pelvis_height_mm() {
                    for ov in &mut poses {
                        if ov.bone_id == SKEL_PELVIS {
                            if let Some(t) = ov.local_translation.as_mut() {
                                *t = scale_pelvis_translation_for_metrics(
                                    *t,
                                    Some(src_mm),
                                    skel.pelvis_height_mm,
                                );
                            }
                        }
                    }
                }
                if clip.header.flags.contains(BclipFlags::TPOSE_REFERENCE) {
                    retarget_tpose_overrides_to_default_biped(skel, &mut poses);
                }
                poses
            } else {
                Vec::new()
            };

            let bones = solve_fk_world_bones(root_tf, skel, &overrides);
            let rc = DirectorRoleColor::for_slot(role_idx);
            let bright = OverlayColor::rgba(rc.r, rc.g, rc.b, 235);
            let soft = OverlayColor::rgba(
                ((u16::from(rc.r) * 3) / 4) as u8,
                ((u16::from(rc.g) * 3) / 4) as u8,
                ((u16::from(rc.b) * 3) / 4) as u8,
                165,
            );
            let halo = OverlayColor::rgba(rc.r, rc.g, rc.b, 145);

            // Subtle ground halo beneath each hologram's placement origin.
            emit_ground_halo(dl, proj, role_pos, 0.36, halo);
            emit_volumetric_hologram_actor(dl, proj, &bones, skel, dot_size, bright, soft);
        }
    }
}

fn draw_director_cursor(
    dl: &mut OverlayDrawList,
    x: f32,
    y: f32,
    ui_scale: f32,
    hovering_world_actor: bool,
) {
    let s = ui_scale.clamp(0.85, 2.0);
    let outline = OverlayColor::rgba(10, 12, 18, 245);
    let fill = if hovering_world_actor {
        OverlayColor::CYAN
    } else {
        OverlayColor::WHITE
    };

    // Optional target reticle ring when pointing at a pickable 3D actor.
    if hovering_world_actor {
        draw_diamond_2d(dl, x, y, (10.0 * s).round(), 1.6, OverlayColor::CYAN);
    }

    // Crisp classic pointer arrow built from lines + tip pip so it stays razor sharp at any HiDPI.
    let tip = (x, y);
    let left_wing = (x, y + 17.0 * s);
    let notch = (x + 5.0 * s, y + 13.0 * s);
    let right_wing = (x + 12.0 * s, y + 12.0 * s);
    let tail_end = (x + 8.5 * s, y + 20.5 * s);

    // Dark shadow outline pass
    let o_th = (3.4 * s).max(2.5);
    dl.push_line_2d(tip.0, tip.1, left_wing.0, left_wing.1, o_th, outline);
    dl.push_line_2d(tip.0, tip.1, right_wing.0, right_wing.1, o_th, outline);
    dl.push_line_2d(left_wing.0, left_wing.1, notch.0, notch.1, o_th, outline);
    dl.push_line_2d(notch.0, notch.1, right_wing.0, right_wing.1, o_th, outline);
    dl.push_line_2d(notch.0, notch.1, tail_end.0, tail_end.1, o_th, outline);

    // Bright interior pass
    let f_th = (1.8 * s).max(1.4);
    dl.push_line_2d(tip.0, tip.1, left_wing.0, left_wing.1, f_th, fill);
    dl.push_line_2d(tip.0, tip.1, right_wing.0, right_wing.1, f_th, fill);
    dl.push_line_2d(left_wing.0, left_wing.1, notch.0, notch.1, f_th, fill);
    dl.push_line_2d(notch.0, notch.1, right_wing.0, right_wing.1, f_th, fill);
    dl.push_line_2d(notch.0, notch.1, tail_end.0, tail_end.1, f_th, fill);
    dl.push_line_2d(tip.0 + 1.5 * s, tip.1 + 3.0 * s, notch.0, notch.1, f_th * 1.4, fill);
    dl.push_filled_rect(x - 1.5, y - 1.5, 3.0, 3.0, fill);
}

fn quat_rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let [qx, qy, qz, qw] = q;
    let tx = 2.0 * (qy * v[2] - qz * v[1]);
    let ty = 2.0 * (qz * v[0] - qx * v[2]);
    let tz = 2.0 * (qx * v[1] - qy * v[0]);
    [
        v[0] + qw * tx + (qy * tz - qz * ty),
        v[1] + qw * ty + (qz * tx - qx * tz),
        v[2] + qw * tz + (qx * ty - qy * tx),
    ]
}

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn emit_hologram_dot(
    dl: &mut OverlayDrawList,
    proj: &CameraProjection,
    world_pt: [f32; 3],
    size: f32,
    color: OverlayColor,
) {
    if let Some([sx, sy]) = project_world_to_screen(proj, world_pt) {
        let half = size * 0.5;
        dl.push_filled_rect(sx - half, sy - half, size, size, color);
    }
}

fn emit_ground_halo(
    dl: &mut OverlayDrawList,
    proj: &CameraProjection,
    origin: [f32; 3],
    radius: f32,
    color: OverlayColor,
) {
    const SEGMENTS: usize = 16;
    let z = origin[2] + 0.02;
    let mut prev: Option<[f32; 3]> = None;
    let mut first: Option<[f32; 3]> = None;
    for i in 0..SEGMENTS {
        let angle = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let (s, c) = angle.sin_cos();
        let pt = [origin[0] + radius * c, origin[1] + radius * s, z];
        if let Some(p) = prev {
            let _ = push_world_line_3d(dl, proj, p, pt, 1.4, color);
        } else {
            first = Some(pt);
        }
        prev = Some(pt);
    }
    if let (Some(p), Some(f)) = (prev, first) {
        let _ = push_world_line_3d(dl, proj, p, f, 1.4, color);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_asymmetric_ring(
    dl: &mut OverlayDrawList,
    proj: &CameraProjection,
    center: [f32; 3],
    rot: [f32; 4],
    rx: f32,
    ry_front: f32,
    ry_back: f32,
    pts: usize,
    dot_size: f32,
    bright: OverlayColor,
    soft: OverlayColor,
) {
    for i in 0..pts {
        let theta = (i as f32 / pts as f32) * std::f32::consts::TAU;
        let (sin_t, cos_t) = theta.sin_cos();
        // Local -Y is anterior (front), +Y is posterior (back), +X is left.
        let ly = if sin_t < 0.0 {
            ry_front * sin_t
        } else {
            ry_back * sin_t
        };
        let local = [rx * cos_t, ly, 0.0];
        let world = add3(center, quat_rotate(rot, local));
        let col = if sin_t <= 0.0 { bright } else { soft };
        emit_hologram_dot(dl, proj, world, dot_size, col);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_tapered_limb_dots(
    dl: &mut OverlayDrawList,
    proj: &CameraProjection,
    a: [f32; 3],
    b: [f32; 3],
    r0: f32,
    r1: f32,
    rings: usize,
    pts_per_ring: usize,
    dot_size: f32,
    bright: OverlayColor,
    soft: OverlayColor,
) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    let len = (dx * dx + dy * dy + dz * dz).sqrt();
    if len < 1e-3 {
        return;
    }
    let ax = [dx / len, dy / len, dz / len];
    // Orthonormal basis (u, v) perpendicular to limb axis.
    let ref_v = if ax[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let ux = ax[1] * ref_v[2] - ax[2] * ref_v[1];
    let uy = ax[2] * ref_v[0] - ax[0] * ref_v[2];
    let uz = ax[0] * ref_v[1] - ax[1] * ref_v[0];
    let u_len = (ux * ux + uy * uy + uz * uz).sqrt().max(1e-5);
    let u = [ux / u_len, uy / u_len, uz / u_len];
    let v = [
        ax[1] * u[2] - ax[2] * u[1],
        ax[2] * u[0] - ax[0] * u[2],
        ax[0] * u[1] - ax[1] * u[0],
    ];

    for ri in 0..rings {
        let t = (ri as f32 + 0.5) / (rings as f32);
        let c = lerp3(a, b, t);
        let r = r0 + (r1 - r0) * t;
        for pi in 0..pts_per_ring {
            let theta = (pi as f32 / pts_per_ring as f32) * std::f32::consts::TAU;
            let (s, co) = theta.sin_cos();
            let pt = [
                c[0] + r * (u[0] * co + v[0] * s),
                c[1] + r * (u[1] * co + v[1] * s),
                c[2] + r * (u[2] * co + v[2] * s),
            ];
            let col = if pi % 2 == 0 { bright } else { soft };
            emit_hologram_dot(dl, proj, pt, dot_size, col);
        }
    }
}

fn emit_volumetric_hologram_actor(
    dl: &mut OverlayDrawList,
    proj: &CameraProjection,
    bones: &[(u16, TransformPod)],
    skel: SkeletonMetrics,
    dot_size: f32,
    bright: OverlayColor,
    soft: OverlayColor,
) {
    let bone_tf = |id: u16| -> Option<TransformPod> {
        bones.iter().find(|(b, _)| *b == id).map(|(_, tf)| *tf)
    };

    // Derive anatomical radii in meters from real SkeletonMetrics (with sane fallbacks).
    let mm_or = |v: u16, fallback: f32| -> f32 {
        if v > 0 {
            f32::from(v) / 1000.0
        } else {
            fallback
        }
    };
    let hip_rx = (mm_or(skel.hip_width_mm, 0.34) * 0.52).clamp(0.11, 0.28);
    let waist_rx = (mm_or(skel.waist_width_mm, 0.28) * 0.50).clamp(0.10, 0.26);
    let chest_rx = (mm_or(skel.chest_width_mm, 0.36) * 0.52).clamp(0.12, 0.28);
    let shoulder_rx = (mm_or(skel.shoulder_width_mm, 0.40) * 0.50).clamp(0.14, 0.30);

    let pelvis_ant = mm_or(skel.pelvis_anterior_mm, 0.11).clamp(0.07, 0.22);
    let pelvis_post = mm_or(skel.pelvis_posterior_mm, 0.13).clamp(0.08, 0.24);
    let belly_ant = mm_or(skel.belly_anterior_mm, 0.11).clamp(0.07, 0.24);
    let belly_post = mm_or(skel.belly_posterior_mm, 0.11).clamp(0.07, 0.22);
    let chest_ant = mm_or(skel.chest_anterior_mm, 0.13).clamp(0.08, 0.24);
    let chest_post = mm_or(skel.chest_posterior_mm, 0.12).clamp(0.08, 0.22);

    let arm_r = mm_or(skel.arm_radius_mm, 0.052).clamp(0.032, 0.095);
    let thigh_r = mm_or(skel.thigh_radius_mm, 0.088).clamp(0.055, 0.145);

    // 1. Torso & pelvis asymmetric contour rings along the spine chain.
    let spine_specs: [(u16, f32, f32, f32, usize); 6] = [
        (SKEL_PELVIS, hip_rx, pelvis_ant, pelvis_post, 14),
        (SKEL_SPINE0, (hip_rx + waist_rx) * 0.5, (pelvis_ant + belly_ant) * 0.5, (pelvis_post + belly_post) * 0.5, 14),
        (SKEL_SPINE1, waist_rx, belly_ant, belly_post, 14),
        (SKEL_SPINE2, chest_rx, chest_ant, chest_post, 16),
        (SKEL_SPINE3, shoulder_rx, chest_ant * 0.92, chest_post * 0.92, 16),
        (SKEL_NECK_1, 0.058, 0.058, 0.062, 8),
    ];
    let mut prev_ring: Option<(TransformPod, f32, f32, f32)> = None;
    for (bone_id, rx, ry_f, ry_b, pts) in spine_specs {
        if let Some(tf) = bone_tf(bone_id) {
            // Mid-segment interpolated ring for smooth continuous volumetric body silhouette.
            if let Some((ptf, prx, prf, prb)) = prev_ring {
                let mid = lerp3(ptf.position, tf.position, 0.5);
                emit_asymmetric_ring(
                    dl,
                    proj,
                    mid,
                    tf.rotation,
                    (prx + rx) * 0.5,
                    (prf + ry_f) * 0.5,
                    (prb + ry_b) * 0.5,
                    pts.saturating_sub(2).max(8),
                    dot_size,
                    bright,
                    soft,
                );
            }
            emit_asymmetric_ring(dl, proj, tf.position, tf.rotation, rx, ry_f, ry_b, pts, dot_size, bright, soft);
            prev_ring = Some((tf, rx, ry_f, ry_b));
        }
    }

    // 2. Sculpted 3D head ellipsoid rings.
    if let Some(head) = bone_tf(SKEL_HEAD) {
        let head_center = add3(head.position, quat_rotate(head.rotation, [0.0, -0.01, 0.085]));
        let latitudes: [(f32, usize); 5] = [
            (-0.95, 6),
            (-0.45, 10),
            (0.0, 12),
            (0.50, 10),
            (1.00, 6),
        ];
        for (phi, pts) in latitudes {
            let (s_phi, c_phi) = phi.sin_cos();
            let ring_center = add3(
                head_center,
                quat_rotate(head.rotation, [0.0, 0.0, 0.112 * s_phi]),
            );
            emit_asymmetric_ring(
                dl,
                proj,
                ring_center,
                head.rotation,
                0.082 * c_phi,
                0.102 * c_phi,
                0.098 * c_phi,
                pts,
                dot_size,
                bright,
                soft,
            );
        }
        // Crown dot
        let crown = add3(head_center, quat_rotate(head.rotation, [0.0, 0.0, 0.115]));
        emit_hologram_dot(dl, proj, crown, dot_size, bright);
    }

    // 3. Tapered volumetric limb rings (clavicles, arms, hands, thighs, calves, feet).
    let limb_segments: [(u16, u16, f32, f32, usize, usize); 10] = [
        (SKEL_L_CLAVICLE, SKEL_L_UPPER_ARM, arm_r * 1.15, arm_r * 1.10, 2, 6),
        (SKEL_L_UPPER_ARM, SKEL_L_FOREARM, arm_r * 1.08, arm_r * 0.85, 4, 7),
        (SKEL_L_FOREARM, SKEL_L_HAND, arm_r * 0.82, arm_r * 0.56, 4, 6),
        (SKEL_R_CLAVICLE, SKEL_R_UPPER_ARM, arm_r * 1.15, arm_r * 1.10, 2, 6),
        (SKEL_R_UPPER_ARM, SKEL_R_FOREARM, arm_r * 1.08, arm_r * 0.85, 4, 7),
        (SKEL_R_FOREARM, SKEL_R_HAND, arm_r * 0.82, arm_r * 0.56, 4, 6),
        (SKEL_L_THIGH, SKEL_L_CALF, thigh_r * 1.05, thigh_r * 0.74, 5, 8),
        (SKEL_L_CALF, SKEL_L_FOOT, thigh_r * 0.72, thigh_r * 0.44, 5, 7),
        (SKEL_R_THIGH, SKEL_R_CALF, thigh_r * 1.05, thigh_r * 0.74, 5, 8),
        (SKEL_R_CALF, SKEL_R_FOOT, thigh_r * 0.72, thigh_r * 0.44, 5, 7),
    ];
    for (a_id, b_id, r0, r1, rings, pts) in limb_segments {
        if let (Some(a), Some(b)) = (bone_tf(a_id), bone_tf(b_id)) {
            emit_tapered_limb_dots(
                dl,
                proj,
                a.position,
                b.position,
                r0,
                r1,
                rings,
                pts,
                dot_size,
                bright,
                soft,
            );
        }
    }

    // 4. Hand & foot caps so extremities read clearly in silhouette.
    for hand_id in [SKEL_L_HAND, SKEL_R_HAND] {
        if let Some(h) = bone_tf(hand_id) {
            emit_asymmetric_ring(dl, proj, h.position, h.rotation, 0.036, 0.048, 0.024, 6, dot_size, bright, soft);
        }
    }
    for foot_id in [SKEL_L_FOOT, SKEL_R_FOOT] {
        if let Some(f) = bone_tf(foot_id) {
            let toe = add3(f.position, quat_rotate(f.rotation, [0.0, -0.14, -0.02]));
            emit_tapered_limb_dots(dl, proj, f.position, toe, 0.046, 0.034, 2, 6, dot_size, bright, soft);
        }
    }
}

fn vk_to_search_char(vk: u32) -> Option<char> {
    match vk {
        0x30..=0x39 => Some(char::from(vk as u8)),
        0x41..=0x5A => Some(char::from((vk as u8).to_ascii_lowercase())),
        0x20 => Some(' '),
        0xBD => Some('_'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::mock::MockBridge;
    use backlot_native::{OverlayCommand, OverlayPointerEvent, OverlayPointerKind};
    fn make_test_pack(id: &str, scene_id: &str, display_name: &str, rating: &str) -> backlot_stage::PackManifest {
        let toml = format!(
            r#"
schema_version = 1

[pack]
id = "{id}"
name = "{id}"
version = "1.0.0"
tags = ["social"]
content_rating = "{rating}"
categories = ["duo"]

[bone_masks.full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "{scene_id}"
display_name = "{display_name}"
entry_node = "main"
tags = ["social"]
content_rating = "{rating}"
categories = ["duo"]
allowed_anchors = ["open_ground"]

[[scenes.roles]]
slot = "initiator"
required = true
skeleton_tags = ["humanoid_biped"]
archetype_tags = ["any"]

[[scenes.roles]]
slot = "target"
required = true
skeleton_tags = ["humanoid_biped"]
archetype_tags = ["any"]

[[scenes.nodes]]
id = "main"
duration_sec = 1.5
looping = false

[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "test@social"
anim_clip = "clip_a"
bone_mask = "full_body"

[[scenes.nodes.clips]]
role = "target"
anim_dict = "test@social"
anim_clip = "clip_b"
bone_mask = "full_body"
"#
        );
        backlot_stage::parse_manifest_toml(&toml).expect("valid test manifest toml")
    }

    fn setup_host_with_actors() -> (RuntimeHost<MockBridge>, EntityHandle, EntityHandle, CameraProjection) {
        let mut bridge = MockBridge::default();
        let player = bridge.spawn_actor(
            100,
            TransformPod {
                position: [0.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            true,
        );
        let npc = bridge.spawn_actor(
            200,
            TransformPod {
                position: [1.5, 4.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            SkeletonMetrics::preset_average(),
            false,
        );
        let packs = vec![
            make_test_pack("pack.a", "scene_one", "Camp Handshake", "sfw"),
            make_test_pack("pack.b", "scene_two", "Saloon Toast", "sfw"),
            make_test_pack("pack.m", "scene_mature", "Private Embrace", "mature"),
        ];
        let mut host = RuntimeHost::new(bridge, &packs);
        assert!(host.guarded_tick(1));
        let cam = CameraProjection::from_pose(
            [0.0, -3.5, 1.6],
            [0.0, 1.0, -0.05],
            [0.0, 0.0, 1.0],
            60.0,
            1920,
            1080,
        );
        (host, player, npc, cam)
    }

    #[test]
    fn director_world_picking_overhead_diamonds_and_rmb_unpick_orbit() {
        let (mut host, _player, npc, cam) = setup_host_with_actors();
        assert!(host.toggle_stage_director());
        assert!(host.guarded_tick(2));

        // Project the NPC's torso to screen space and LMB-click directly in the 3D world.
        let screen = project_world_to_screen(&cam, [1.5, 4.0, 0.95]).expect("npc visible");
        assert!(screen[0] > 700.0, "npc must project outside left dock");
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::LeftDown, screen[0] as i16, screen[1] as i16, 0),
            1920,
            1080,
            Some(&cam),
            2
        ));
        assert_eq!(host.ui_ctrl.director.picked_partners.len(), 1);
        assert_eq!(host.ui_ctrl.director.picked_partners[0].handle_raw, npc.raw);

        // Build overlay draw list -> must contain pink & blue role-colored diamond markers.
        let dl = host.build_overlay_draw_list(2, Some(&cam), 1920, 1080);
        let blue = role_overlay_color(1);
        assert!(
            dl.commands.iter().any(|cmd| matches!(
                cmd,
                OverlayCommand::Line2D { color, .. } if *color == blue
            )),
            "expected role-1 blue overhead diamond lines for picked NPC"
        );

        // RMB-click on the picked NPC in the 3D world unpicks them.
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::RightDown, screen[0] as i16, screen[1] as i16, 0),
            1920,
            1080,
            Some(&cam),
            3
        ));
        assert!(host.ui_ctrl.director.picked_partners.is_empty());
        assert!(!host.ui_ctrl.director.rmb_camera_held);

        // RMB-hold on open background enables camera orbit without closing the dock.
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::RightDown, 1600, 500, 0),
            1920,
            1080,
            Some(&cam),
            4
        ));
        assert!(host.ui_ctrl.director.rmb_camera_held);
        assert!(host.ui_ctrl.director.visible);
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::RightUp, 1600, 500, 0),
            1920,
            1080,
            Some(&cam),
            5
        ));
        assert!(!host.ui_ctrl.director.rmb_camera_held);
    }

    #[test]
    fn director_scene_tab_renders_zero_churn_3d_preview_and_runs_queue_with_clean_leases() {
        let (mut host, _player, npc, cam) = setup_host_with_actors();
        assert!(host.toggle_stage_director());
        assert!(host.guarded_tick(2));

        // Pick NPC from Nearby list via Enter key.
        assert!(host.handle_director_key(0x0D, true, 1920, 1080, Some(&cam)));
        assert_eq!(host.ui_ctrl.director.picked_partners.len(), 1);
        assert_eq!(host.ui_ctrl.director.picked_partners[0].handle_raw, npc.raw);

        // Switch to SCENE tab via 'E' (0x45).
        assert!(host.handle_director_key(0x45, true, 1920, 1080, Some(&cam)));
        assert_eq!(host.ui_ctrl.director.tab, DirectorTab::Scene);
        assert!(host.guarded_tick(3));

        // Volumetric point-cloud hologram renders dense role-colored dots with zero active scenes.
        let dl = host.build_overlay_draw_list(3, Some(&cam), 1920, 1080);
        let r0 = DirectorRoleColor::for_slot(0);
        let r1 = DirectorRoleColor::for_slot(1);
        let pink_bright = OverlayColor::rgba(r0.r, r0.g, r0.b, 235);
        let blue_bright = OverlayColor::rgba(r1.r, r1.g, r1.b, 235);
        let pink_dots = dl
            .commands
            .iter()
            .filter(|cmd| matches!(cmd, OverlayCommand::FilledRect { color, .. } if *color == pink_bright))
            .count();
        let blue_dots = dl
            .commands
            .iter()
            .filter(|cmd| matches!(cmd, OverlayCommand::FilledRect { color, .. } if *color == blue_bright))
            .count();
        assert!(pink_dots >= 150, "expected dense volumetric role 0 hologram dots, got {pink_dots}");
        assert!(blue_dots >= 150, "expected dense volumetric role 1 hologram dots, got {blue_dots}");
        assert_eq!(host.runner.active_count(), 0);

        // Enqueue both SFW scenes and start the queue.
        let sfw_scenes: Vec<DirectorSceneView> = host
            .ui_ctrl
            .director
            .filtered_scenes()
            .into_iter()
            .filter(|s| !s.is_mature)
            .cloned()
            .collect();
        assert_eq!(sfw_scenes.len(), 2);
        assert!(host.ui_ctrl.director.enqueue_scene(&sfw_scenes[0]));
        assert!(host.ui_ctrl.director.enqueue_scene(&sfw_scenes[1]));
        host.ui_ctrl.director.push_action(StageDirectorAction::PlayQueue);
        assert!(host.guarded_tick(4));
        assert_eq!(host.runner.active_count(), 1);
        assert_eq!(host.ui_ctrl.director.queue.len(), 1);

        // Abort the running scene instance directly to simulate natural completion -> queue advances!
        let first_id = host.director_state.active_scene.as_ref().unwrap().instance_id;
        assert!(host.abort_scene(first_id));
        assert!(host.guarded_tick(5));
        assert_eq!(host.runner.active_count(), 1, "queue should advance to second scene");
        assert!(host.ui_ctrl.director.queue.is_empty());

        // Stop via 'X' key -> scene stops and leases are completely released.
        assert!(host.handle_director_key(0x58, true, 1920, 1080, Some(&cam)));
        assert!(host.guarded_tick(6));
        assert_eq!(host.runner.active_count(), 0);
        assert_eq!(host.leases.active_count(), 0);
    }

    #[test]
    fn director_summon_preset_and_fail_closed_mature_eligibility() {
        let (mut host, _player, _npc, _cam) = setup_host_with_actors();
        assert!(host.toggle_stage_director());
        assert!(host.guarded_tick(2));

        // Summon male_heavy preset via Stage Director Summon action -> auto-picked into cast.
        host.ui_ctrl.director.push_action(StageDirectorAction::SummonPreset {
            preset_id: "male_heavy".into(),
        });
        assert!(host.guarded_tick(3));
        assert!(host.guarded_tick(4));
        assert!(host.director_state.summoned_handle.is_some());

        // Remove summoned actor cleanly via DEL action.
        host.ui_ctrl.director.push_action(StageDirectorAction::RemoveSummoned);
        assert!(host.guarded_tick(5));
        assert!(host.director_state.summoned_handle.is_none());

        // Corrupt an actor's identity seed to 0 (unverified) -> mature scene must refuse fail-closed.
        let mature_hash = host
            .ui_ctrl
            .director
            .scenes
            .iter()
            .find(|s| s.is_mature)
            .expect("mature test scene")
            .scene_hash;
        let unverified = host.main_snapshot.actors[1].clone();
        host.main_snapshot.actors[1].actor_seed = 0;
        let unverified_id = identity_from_actor(&host.main_snapshot.actors[1]);
        host.ui_ctrl.director.picked_partners = vec![unverified_id];
        assert!(host.director_start_scene(mature_hash).is_err());
        assert_eq!(host.runner.active_count(), 0);
        assert_eq!(host.leases.active_count(), 0);
        let _ = unverified;
    }

    #[test]
    fn director_refuses_mounted_or_elevated_player_without_locking_npc_and_renders_cursor() {
        let (mut host, _player, npc, cam) = setup_host_with_actors();
        assert!(host.toggle_stage_director());
        assert!(host.guarded_tick(2));

        // Move pointer to (900, 420) and confirm software cursor renders at that coordinate.
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::Move, 900, 420, 0),
            1920,
            1080,
            Some(&cam),
            2
        ));
        assert_eq!(host.ui_ctrl.director.pointer_pos, Some([900.0, 420.0]));
        let dl = host.build_overlay_draw_list(2, Some(&cam), 1920, 1080);
        assert!(
            dl.commands.iter().any(|cmd| matches!(
                cmd,
                OverlayCommand::Line2D { x0, y0, .. }
                    if (*x0 - 900.0).abs() < 1.0 && (*y0 - 420.0).abs() < 1.0
            )),
            "expected software cursor lines anchored at pointer_pos"
        );

        // Pick NPC, then mark player as mounted (ATTACHED_TO_PROP) -> must refuse before locking NPC.
        let npc_id = identity_from_actor(&host.main_snapshot.actors[1]);
        assert!(host.ui_ctrl.director.pick_partner(npc_id));
        let sfw_hash = host
            .ui_ctrl
            .director
            .scenes
            .iter()
            .find(|s| !s.is_mature)
            .unwrap()
            .scene_hash;
        host.main_snapshot.actors[0]
            .flags
            .insert(ActorStateFlags::ATTACHED_TO_PROP);
        let err = host.director_start_scene(sfw_hash).unwrap_err();
        assert!(err.contains("Dismount"), "expected clear dismount message, got: {err}");
        assert_eq!(host.runner.active_count(), 0);
        assert_eq!(host.leases.active_count(), 0);

        // Even if attachment flag is cleared, horseback elevation (> 0.85 m above NPC) is refused.
        host.main_snapshot.actors[0]
            .flags
            .remove(ActorStateFlags::ATTACHED_TO_PROP);
        host.main_snapshot.actors[0].root.position[2] = 1.15;
        let err2 = host.director_start_scene(sfw_hash).unwrap_err();
        assert!(err2.contains("dismount"), "expected elevation dismount message, got: {err2}");
        assert_eq!(host.leases.active_count(), 0);

        // Standing on level ground starts cleanly; stopping explicitly unlocks ambient AI on NPC.
        host.main_snapshot.actors[0].root.position[2] = 0.0;
        assert!(host.director_start_scene(sfw_hash).is_ok());
        host.pending_init_cmds.clear();
        host.director_stop_scene();
        assert_eq!(host.runner.active_count(), 0);
        assert_eq!(host.leases.active_count(), 0);
        assert!(
            host.pending_init_cmds.iter().any(|cmd| matches!(
                cmd,
                SceneCommand::SetAmbientAiLock { actor, locked: false } if *actor == npc
            )),
            "director_stop_scene must explicitly unlock ambient AI on target NPC"
        );
    }

    #[test]
    fn director_scene_preview_can_be_placed_dragged_rotated_and_reset() {
        let (mut host, _player, _npc, cam) = setup_host_with_actors();
        assert!(host.toggle_stage_director());
        assert!(host.guarded_tick(2));

        // Pick NPC and switch to SCENE tab so preview is active.
        assert!(host.handle_director_key(0x0D, true, 1920, 1080, Some(&cam)));
        assert!(host.handle_director_key(0x45, true, 1920, 1080, Some(&cam)));
        assert!(host.guarded_tick(3));

        // Move pointer over ground target (2.0, 4.5, 0.0) and press 'G' (0x47) to place preview.
        let p1 = project_world_to_screen(&cam, [2.0, 4.5, 0.0]).expect("target 1 visible");
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::Move, p1[0] as i16, p1[1] as i16, 0),
            1920,
            1080,
            Some(&cam),
            3
        ));
        assert!(host.handle_director_key(0x47, true, 1920, 1080, Some(&cam)));
        let placed = host.ui_ctrl.director.preview_anchor.expect("preview placed");
        assert!(
            (placed[0] - 2.0).abs() < 0.05 && (placed[1] - 4.5).abs() < 0.05,
            "expected near (2.0, 4.5), got {placed:?}"
        );

        // Drag preview via LMB down -> move -> up to (-0.5, 5.0, 0.0).
        let p2 = project_world_to_screen(&cam, [1.5, 4.0, 0.0]).expect("drag start visible");
        let p3 = project_world_to_screen(&cam, [2.8, 5.2, 0.0]).expect("drag end visible");
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::LeftDown, p2[0] as i16, p2[1] as i16, 0),
            1920,
            1080,
            Some(&cam),
            4
        ));
        assert!(host.ui_ctrl.director.preview_dragging);
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::Move, p3[0] as i16, p3[1] as i16, 0),
            1920,
            1080,
            Some(&cam),
            5
        ));
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::LeftUp, p3[0] as i16, p3[1] as i16, 0),
            1920,
            1080,
            Some(&cam),
            6
        ));
        assert!(!host.ui_ctrl.director.preview_dragging);
        let dragged = host.ui_ctrl.director.preview_anchor.expect("preview dragged");
        assert!(
            (dragged[0] - 2.8).abs() < 0.05 && (dragged[1] - 5.2).abs() < 0.05,
            "expected near (2.8, 5.2), got {dragged:?}"
        );

        // Rotate via mouse wheel (+15 deg) and ']' (+15 deg -> +30 deg total).
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::Wheel, p3[0] as i16, p3[1] as i16, 120),
            1920,
            1080,
            Some(&cam),
            7
        ));
        assert!(host.handle_director_key(0xDD, true, 1920, 1080, Some(&cam)));
        assert!((host.ui_ctrl.director.preview_yaw_offset_deg - 30.0).abs() < 1e-4);

        // Draw list includes cyan placement ring/label when custom placed.
        let dl = host.build_overlay_draw_list(7, Some(&cam), 1920, 1080);
        assert!(
            dl.commands.iter().any(|cmd| matches!(
                cmd,
                OverlayCommand::Text { text, .. } if text.contains("PLACED (+30 deg)")
            )),
            "expected placed preview gizmo label in overlay draw list"
        );

        // Press 'R' (0x52) to reset position & yaw back to default.
        assert!(host.handle_director_key(0x52, true, 1920, 1080, Some(&cam)));
        assert_eq!(host.ui_ctrl.director.preview_anchor, None);
        assert!((host.ui_ctrl.director.preview_yaw_offset_deg).abs() < 1e-6);
    }

    #[test]
    fn director_preview_hides_on_play_and_start_scene_honors_placed_anchor_and_facing() {
        let (mut host, player, npc, cam) = setup_host_with_actors();
        assert!(host.toggle_stage_director());
        assert!(host.guarded_tick(2));

        // Pick NPC and switch to SCENE tab.
        assert!(host.handle_director_key(0x0D, true, 1920, 1080, Some(&cam)));
        assert!(host.handle_director_key(0x45, true, 1920, 1080, Some(&cam)));
        assert!(host.guarded_tick(3));

        // Verify canonical z_up_rh facing: player has identity rotation (facing -Y -> yaw = 0).
        // With preview placed at (4.0, 6.0, 0.0) and yaw offset +90 deg (+PI/2 -> facing +X),
        // Role 0 stands at center - 0.5*sep * (+X) facing +X, and Role 1 at center + 0.5*sep * (+X) facing -X.
        host.ui_ctrl.director.preview_anchor = Some([4.0, 6.0, 0.0]);
        host.ui_ctrl.director.preview_yaw_offset_deg = 90.0;
        let (base_pos, base_yaw) = host.director_preview_base_pose();
        assert!((base_pos[0] - 4.0).abs() < 1e-4 && (base_pos[1] - 6.0).abs() < 1e-4);
        assert!((base_yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        let fwd = [base_yaw.sin(), -base_yaw.cos()];
        let r0_pos = [base_pos[0] - 0.4 * fwd[0], base_pos[1] - 0.4 * fwd[1]];
        let r1_pos = [base_pos[0] + 0.4 * fwd[0], base_pos[1] + 0.4 * fwd[1]];
        let to_r1 = [r1_pos[0] - r0_pos[0], r1_pos[1] - r0_pos[1]];
        assert!(
            fwd[0] * to_r1[0] + fwd[1] * to_r1[1] > 0.79,
            "Role 0 must face toward Role 1, not away"
        );

        // Before starting, preview renders volumetric hologram dots.
        let r0 = DirectorRoleColor::for_slot(0);
        let pink_bright = OverlayColor::rgba(r0.r, r0.g, r0.b, 235);
        let dl_before = host.build_overlay_draw_list(3, Some(&cam), 1920, 1080);
        let dots_before = dl_before
            .commands
            .iter()
            .filter(|cmd| matches!(cmd, OverlayCommand::FilledRect { color, .. } if *color == pink_bright))
            .count();
        assert!(dots_before >= 150, "expected preview hologram before play, got {dots_before}");

        // Start the scene -> preview must immediately hide AND SceneRunner must navigate both
        // actors toward the placed (4.0, 6.0, 0.0) center with the placed +90 deg yaw.
        let sfw_hash = host
            .ui_ctrl
            .director
            .filtered_scenes()
            .first()
            .expect("playable scene")
            .scene_hash;
        assert!(host.director_start_scene(sfw_hash).is_ok());
        assert!(host.guarded_tick(4));

        // Preview hologram must disappear while the scene is playing.
        let dl_playing = host.build_overlay_draw_list(4, Some(&cam), 1920, 1080);
        let dots_playing = dl_playing
            .commands
            .iter()
            .filter(|cmd| matches!(cmd, OverlayCommand::FilledRect { color, .. } if *color == pink_bright))
            .count();
        assert_eq!(dots_playing, 0, "preview hologram must hide while scene is active");

        // Tick through Stage-1 walk + Stage-2 PairAlignBlend and verify both actors actually
        // arrived at the placed (4.0, 6.0) center facing each other along +X / -X!
        for t in 5..=320 {
            assert!(host.guarded_tick(t));
            if host.runner.active_count() == 0 {
                break;
            }
        }
        let p_snap = host
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == player)
            .expect("player snapshot");
        let n_snap = host
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == npc)
            .expect("npc snapshot");
        let mid_x = 0.5 * (p_snap.root.position[0] + n_snap.root.position[0]);
        let mid_y = 0.5 * (p_snap.root.position[1] + n_snap.root.position[1]);
        assert!(
            (mid_x - 4.0).abs() < 0.15 && (mid_y - 6.0).abs() < 0.15,
            "expected actors staged near placed (4.0, 6.0), got midpoint ({mid_x}, {mid_y}), init={:?}, targ={:?}",
            p_snap.root.position,
            n_snap.root.position
        );
        assert!(
            p_snap.root.position[0] < n_snap.root.position[0],
            "initiator facing +X must stand on -X side of target: init={:?}, targ={:?}",
            p_snap.root.position,
            n_snap.root.position
        );
        // Verify canonical -Y forward vector rotated by player's root quaternion points along +X.
        let p_fwd = quat_rotate(p_snap.root.rotation, [0.0, -1.0, 0.0]);
        let n_fwd = quat_rotate(n_snap.root.rotation, [0.0, -1.0, 0.0]);
        assert!(
            p_fwd[0] > 0.90 && n_fwd[0] < -0.90,
            "expected player facing +X and target facing -X, got p_fwd={p_fwd:?}, n_fwd={n_fwd:?}"
        );

        // Stop scene -> preview hologram returns cleanly.
        host.director_stop_scene();
        assert!(host.guarded_tick(321));
        let dl_after = host.build_overlay_draw_list(321, Some(&cam), 1920, 1080);
        let dots_after = dl_after
            .commands
            .iter()
            .filter(|cmd| matches!(cmd, OverlayCommand::FilledRect { color, .. } if *color == pink_bright))
            .count();
        assert!(dots_after >= 150, "preview hologram should reappear after stop");
    }
}
