//! In-game Stage Director runtime orchestration:
//! - Verified world-to-screen cast picking (`LMB` pick, `RMB` unpick/orbit)
//! - Role-colored overhead diamond markers & hover tooltip
//! - Zero-entity-churn 3D animated wireframe scene preview retargeted to picked `SkeletonMetrics`
//! - Manifest-driven scene filtering, sequential `SceneQueue` playback, and safe preset summoning
//!
//! All live capabilities remain `wired-but-unverified` until verified in a dated retail session.

use std::collections::BTreeMap;

use backlot_bridge::bones::{solve_fk_world_bones, BIPED_V1_PARENTS};
use backlot_bridge::bridge::{TestActorCommand, TestActorPreset, TestActorStatus};
use backlot_bridge::types::{
    ActorSnapshot, ActorStateFlags, EntityHandle, SkeletonMetrics, TransformPod,
};
use backlot_bridge::{hash_canonical_str, InternedId, SceneInstanceId, TickId};
use backlot_menu::{
    DirectorActorIdentity, DirectorActorView, DirectorHitTarget, DirectorRect, DirectorRoleColor,
    DirectorSceneView, DirectorTab, PartnersSubTab, StageDirectorAction, StageDirectorLayout,
    STAGE_DIRECTOR_SUMMON_PRESETS,
};
use backlot_native::{
    project_world_to_screen, push_world_line_3d, CameraProjection, OverlayColor, OverlayDrawList,
};
use backlot_stage::manifest::{ContentRating, SceneSpec};

use crate::{Capability, EmergencyReleaseMask, GameBridge, LeaseScope, RuntimeHost};

const DIRECTOR_LEASE_OWNER: &str = "backlot.sys.stage_director";
const MAX_NEARBY_ACTORS: usize = 32;
const MAX_NEARBY_RADIUS_M: f32 = 25.0;
const DOUBLE_CLICK_WINDOW_TICKS: u64 = 25;

#[derive(Debug, Clone)]
struct DirectorActiveScene {
    instance_id: SceneInstanceId,
    leases: Vec<u64>,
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

fn actor_available_for_director(a: &ActorSnapshot) -> bool {
    let blocked = ActorStateFlags::DEAD
        | ActorStateFlags::DOWNED
        | ActorStateFlags::IN_VEHICLE
        | ActorStateFlags::RAGDOLL
        | ActorStateFlags::LETHAL_PENDING;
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

    /// Reconcile active director scenes, advance sequential queues, poll pending summons,
    /// refresh UI catalog views when open, and execute queued Stage Director actions.
    pub(crate) fn sync_stage_director(&mut self, tick: TickId, delta_sec: f32) {
        // 1. Reconcile active director-started scene & auto-advance queue on natural completion.
        if let Some(active) = self.director_state.active_scene.clone() {
            if self.runner.active_scene(active.instance_id).is_none() {
                for lease_id in active.leases {
                    self.leases.release(lease_id, &mut self.pending_init_cmds);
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
            if spec.content_rating == ContentRating::Mature && !actor_adult_eligible(&actor) {
                let msg = "Adult scene refused: participant eligibility unverified".to_string();
                self.ui_ctrl.director.status_banner = msg.clone();
                self.push_toast_warning("Stage Director", msg.clone());
                return Err(msg);
            }
            if !actor_available_for_director(&actor) {
                let msg = format!("Actor #{} is unavailable", actor.handle.raw);
                self.ui_ctrl.director.status_banner = msg.clone();
                return Err(msg);
            }
            bound_actors.push(actor);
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
                self.director_state.active_scene = Some(DirectorActiveScene {
                    instance_id,
                    leases,
                });
                let msg = format!("Playing '{}'", spec.display_name);
                self.ui_ctrl.director.status_banner = msg.clone();
                self.push_toast_info("Stage Director", msg);
                Ok(instance_id)
            }
            None => {
                for held in leases {
                    self.leases.release(held, &mut self.pending_init_cmds);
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
            self.ui_ctrl.director.status_banner = "Scene stopped".into();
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
        let px = ptr.x as f32;
        let py = ptr.y as f32;
        let lay = StageDirectorLayout::compute(vw, vh, self.ui_ctrl.director.queue.len());
        let list_len = self.ui_ctrl.director.active_list_len();
        let queue_len = self.ui_ctrl.director.queue.len();
        let over_ui = lay.contains_point(px, py, queue_len > 0);

        match ptr.kind {
            backlot_native::OverlayPointerKind::Move => {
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
                // World click outside dock: pick hovered 3D actor directly.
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
                } else if self.is_live_camera_unlocked() {
                    self.push_live_camera_wheel_delta(i32::from(ptr.wheel_delta));
                }
                true
            }
            backlot_native::OverlayPointerKind::LeftUp => true,
        }
    }

    /// Handle a keyboard press while Stage Director is visible. Returns `true` if consumed.
    pub(crate) fn handle_director_key(
        &mut self,
        mapped_vk: u32,
        is_fresh_press: bool,
        vw: u32,
        vh: u32,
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
            "Enter / Double-click: Play | +: Queue | X: Stop".into()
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

    /// Render a lightweight, zero-entity-churn 3D animated role-colored wireframe skeleton preview
    /// of the hovered/selected scene in front of the player, retargeted to the picked cast's real
    /// `SkeletonMetrics`.
    fn draw_director_scene_preview_3d(&self, dl: &mut OverlayDrawList, proj: &CameraProjection) {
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

        let player = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == self.main_snapshot.player_handle);
        let (base_pos, base_yaw) = match player {
            Some(p) => {
                let pos = p.root.position;
                let [qx, qy, qz, qw] = p.root.rotation;
                // Forward -Y rotated by player root quaternion in z_up_rh.
                let fx = -2.0 * (qx * qy - qw * qz);
                let fy = -(1.0 - 2.0 * (qx * qx + qz * qz));
                let len = fx.hypot(fy);
                let (dx, dy) = if len > 0.01 {
                    (fx / len, fy / len)
                } else {
                    (0.0, 1.0)
                };
                let yaw = (-dx).atan2(dy);
                ([pos[0] + dx * 2.2, pos[1] + dy * 2.2, pos[2]], yaw)
            }
            None => ([0.0, 2.2, 0.0], 0.0),
        };

        let cast = self.ui_ctrl.director.effective_cast();
        let role_count = spec.roles.len().clamp(1, 4);
        let sep = spec.approach.pair_separation_m.unwrap_or(0.85).clamp(0.45, 1.8);
        let preview_t = self.ui_ctrl.director.preview_time_sec;
        let (base_sin, base_cos) = base_yaw.sin_cos();

        for (role_idx, role_spec) in spec.roles.iter().enumerate().take(role_count) {
            let skel = cast
                .get(role_idx)
                .and_then(|id| {
                    self.main_snapshot
                        .actors
                        .iter()
                        .find(|a| identity_from_actor(a) == *id)
                })
                .map_or_else(SkeletonMetrics::preset_average, |a| a.skeleton);

            // Position each role facing its partner around the preview anchor.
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
                base_pos[0] - offset_along * base_sin,
                base_pos[1] + offset_along * base_cos,
                base_pos[2],
            ];
            let (half_s, half_c) = (role_yaw * 0.5).sin_cos();
            let root_tf = TransformPod {
                position: role_pos,
                rotation: [0.0, 0.0, half_s, half_c],
            };

            // Sample matching entry-node clip if available in bclip_library.
            let clip_spec = node.clips.iter().find(|c| c.role == role_spec.slot);
            let overrides = clip_spec
                .and_then(|c| {
                    self.bclip_library
                        .get_for_pack(Some(&scene_view.pack_id), &c.anim_clip)
                        .or_else(|| self.bclip_library.resolve(&c.anim_clip).map(|(_, clip)| clip))
                })
                .map(|clip| clip.sample_with_looping(preview_t, true).bone_poses)
                .unwrap_or_default();

            let bones = solve_fk_world_bones(root_tf, skel, &overrides);
            let color = role_overlay_color(role_idx);
            for (bone_id, parent_opt) in BIPED_V1_PARENTS {
                let Some(parent_id) = parent_opt else {
                    continue;
                };
                let Some((_, child_tf)) = bones.iter().find(|(id, _)| *id == bone_id) else {
                    continue;
                };
                let Some((_, parent_tf)) = bones.iter().find(|(id, _)| *id == parent_id) else {
                    continue;
                };
                let _ = push_world_line_3d(dl, proj, parent_tf.position, child_tf.position, 2.0, color);
            }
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
        assert!(host.handle_director_key(0x0D, true, 1920, 1080));
        assert_eq!(host.ui_ctrl.director.picked_partners.len(), 1);
        assert_eq!(host.ui_ctrl.director.picked_partners[0].handle_raw, npc.raw);

        // Switch to SCENE tab via 'E' (0x45).
        assert!(host.handle_director_key(0x45, true, 1920, 1080));
        assert_eq!(host.ui_ctrl.director.tab, DirectorTab::Scene);
        assert!(host.guarded_tick(3));

        // 3D wireframe hologram preview renders in role colors with zero active scenes or leases.
        let dl = host.build_overlay_draw_list(3, Some(&cam), 1920, 1080);
        let pink = role_overlay_color(0);
        let blue = role_overlay_color(1);
        let pink_lines = dl
            .commands
            .iter()
            .filter(|cmd| matches!(cmd, OverlayCommand::Line2D { color, .. } if *color == pink))
            .count();
        let blue_lines = dl
            .commands
            .iter()
            .filter(|cmd| matches!(cmd, OverlayCommand::Line2D { color, .. } if *color == blue))
            .count();
        assert!(pink_lines >= 15, "expected role 0 skeleton preview lines, got {pink_lines}");
        assert!(blue_lines >= 15, "expected role 1 skeleton preview lines, got {blue_lines}");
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
        assert!(host.handle_director_key(0x58, true, 1920, 1080));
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
}
