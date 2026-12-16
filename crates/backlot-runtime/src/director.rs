//! In-game Stage Director runtime orchestration:
//! - Verified world-to-screen cast picking (`LMB` pick, `RMB` unpick/orbit)
//! - Role-colored overhead diamond markers & hover tooltip
//! - Zero-entity-churn 3D animated scene preview, posed by the offline pose stack for each picked
//!   actor's `SkeletonMetrics` and drawn where `SceneRunner` will stage the scene
//! - Ground placement gizmo (move inside the ring, turn by the ring) with a probed ground height
//! - Manifest-driven scene filtering, sequential `SceneQueue` playback, and safe preset summoning
//!
//! All live capabilities remain `wired-but-unverified` until verified in a dated retail session.

use std::collections::BTreeMap;

use backlot_bridge::bones::{
    SKEL_HEAD, SKEL_L_CALF, SKEL_L_CLAVICLE, SKEL_L_FOOT, SKEL_L_FOREARM, SKEL_L_HAND,
    SKEL_L_THIGH, SKEL_L_UPPER_ARM, SKEL_NECK_1, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_CLAVICLE,
    SKEL_R_FOOT, SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_THIGH, SKEL_R_UPPER_ARM, SKEL_SPINE0,
    SKEL_SPINE1, SKEL_SPINE2, SKEL_SPINE3,
};
use backlot_bridge::bridge::{TestActorCommand, TestActorPreset, TestActorStatus};
use backlot_bridge::types::{
    ActorSnapshot, ActorStateFlags, EntityHandle, SkeletonMetrics, TransformPod, WorldProbeMask,
    WorldProbeRequest,
};
use backlot_bridge::{hash_canonical_str, InternedId, SceneCommand, SceneInstanceId, TickId};
use backlot_menu::{
    DirectorActorIdentity, DirectorActorView, DirectorHitTarget, DirectorRect, DirectorRoleColor,
    DirectorSceneView, DirectorTab, PartnersSubTab, PreviewGizmoHandle, StageDirectorAction,
    StageDirectorLayout, STAGE_DIRECTOR_SUMMON_PRESETS,
};
use backlot_native::{
    project_world_to_screen, push_world_line_3d, unproject_screen_to_plane_z, CameraProjection,
    OverlayColor, OverlayDrawList,
};
use backlot_stage::manifest::{ContentRating, SceneSpec};
use backlot_stage::{
    preview_pair_separation_m, preview_placed_pair_roots, preview_unplaced_pair_roots,
    scene_honors_stage_placement, PreviewRole, ScenePreview, SharedOriginPreview,
    StagePlacementOverride,
};

use crate::{Capability, EmergencyReleaseMask, GameBridge, LeaseScope, RuntimeHost};

const DIRECTOR_LEASE_OWNER: &str = "backlot.sys.stage_director";
const MAX_NEARBY_ACTORS: usize = 32;
const MAX_NEARBY_RADIUS_M: f32 = 25.0;
/// Two clicks on the same scene row within this many seconds of sim time start it. Sim time, not
/// ticks: a tick count is a third of the window at 30 FPS and twice it at 120 FPS.
const DOUBLE_CLICK_WINDOW_SEC: f64 = 0.40;
/// Maximum vertical separation (m) allowed between paired actors on an open-ground scene
/// (guards against mounted horseback riders even if engine attachment flags lag).
const MAX_OPEN_GROUND_Z_DELTA_M: f32 = 0.85;
/// Maximum horizontal distance (m) from the player when placing/dragging the 3D scene preview.
const MAX_PREVIEW_PLACE_RADIUS_M: f32 = 12.0;
/// Yaw step (degrees) per wheel notch or `[` / `]` key press when rotating the 3D scene preview.
const PREVIEW_YAW_STEP_DEG: f32 = 15.0;
/// Distance ahead of the player (m) of a browse preview when no camera spot is available.
const BROWSE_PREVIEW_AHEAD_M: f32 = 2.2;
/// A placed anchor's ground height is probed this far above and below its current height (m).
const PLACEMENT_PROBE_UP_M: f32 = 1.2;
const PLACEMENT_PROBE_DOWN_M: f32 = 2.5;
/// Probe again only once the placed anchor has moved this far (m): one ray per moved tick at
/// most, and none while the preview rests.
const PLACEMENT_REPROBE_M: f32 = 0.02;
/// Screen-space grab tolerance (px at 1080p) around the gizmo's yaw ring.
const GIZMO_RING_GRAB_PX: f32 = 10.0;
/// Shown when a move or turn is tried on a scene the runner never relocates.
const LOCKED_PLACEMENT_BANNER: &str = "Imported pair plays where your partner stands";
/// Cursor travel (px at 1080p) before a grab on an unplaced scene counts as a drag.
const GIZMO_DRAG_START_PX: f32 = 4.0;
/// Floor (px) for the ring's grab tolerance when a low camera flattens the ring.
const GIZMO_RING_MIN_GRAB_PX: f32 = 3.0;
const GIZMO_RING_SEGMENTS: usize = 32;

#[derive(Debug, Clone)]
struct DirectorActiveScene {
    instance_id: SceneInstanceId,
    leases: Vec<u64>,
    actors: Vec<EntityHandle>,
}

/// An LMB drag in progress on the placement gizmo.
#[derive(Debug, Clone, Copy)]
struct GizmoDrag {
    /// Cursor position at grab time. An unplaced scene is only pinned once the cursor leaves
    /// [`GIZMO_DRAG_START_PX`] around it, so a plain click on the gizmo never places anything.
    grab_px: [f32; 2],
    /// Center and yaw (radians) the scene was shown at when grabbed.
    shown_center: [f32; 3],
    shown_yaw_rad: f32,
    kind: GizmoDragKind,
}

#[derive(Debug, Clone, Copy)]
enum GizmoDragKind {
    /// Center minus the cursor's ground point at grab time, so the scene does not jump to it.
    Move { grab_offset: [f32; 2] },
    /// Shown yaw minus the cursor's bearing from the center at grab time.
    Rotate { yaw_minus_cursor_rad: f32 },
}

/// What the previewed position means for the scene about to play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewPlacement {
    /// The cast is incomplete: a floating look at the scene, nothing plays here.
    Browse,
    /// Not placed: where `SceneRunner` stages the scene by itself.
    Predicted,
    /// Placed by the user and handed to the runner as a `StagePlacementOverride`.
    Placed,
    /// The scene ignores placement (an imported pair plays where the partner stands).
    Locked,
}

/// Where the previewed scene is drawn, shared by the hologram, the gizmo and its hit test.
#[derive(Debug, Clone)]
struct DirectorPreviewLayout {
    scene_hash: InternedId,
    placement: PreviewPlacement,
    /// Gizmo center on the ground.
    center: [f32; 3],
    /// Initiator facing (`z_up_rh`, `-Y` forward).
    yaw_rad: f32,
    ring_radius_m: f32,
    /// Roots and bodies in role order.
    roles: Vec<PreviewRole>,
}

#[derive(Debug, Default)]
pub(crate) struct DirectorRuntimeState {
    active_scene: Option<DirectorActiveScene>,
    pending_summon_preset: Option<String>,
    summoned_handle: Option<EntityHandle>,
    /// Scene row last clicked and the sim time of that click (seconds).
    last_scene_click: Option<(u64, f64)>,
    gizmo_drag: Option<GizmoDrag>,
    /// Ground XY under which the placed anchor's height was last probed.
    probed_anchor_xy: Option<[f32; 2]>,
    /// Prepared takes of the previewed imported pair, refreshed once per tick.
    shared_preview: Option<(InternedId, SharedOriginPreview)>,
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

/// Short reason an actor cannot be cast, most specific first; empty when nothing blocks it.
fn actor_block_hint(a: &ActorSnapshot, in_scene: bool, leased: bool) -> &'static str {
    let f = a.flags;
    if f.contains(ActorStateFlags::DEAD) || !(a.health_norm.is_finite() && a.health_norm > 0.0) {
        "DEAD"
    } else if f.contains(ActorStateFlags::DOWNED) {
        "DOWNED"
    } else if f.contains(ActorStateFlags::RAGDOLL) {
        "RAGDOLL"
    } else if f.contains(ActorStateFlags::IN_COMBAT) {
        "COMBAT"
    } else if f.contains(ActorStateFlags::IN_VEHICLE) || a.vehicle_handle.is_some() {
        "MOUNTED"
    } else if f.contains(ActorStateFlags::USING_SCENARIO) {
        "BUSY"
    } else if f.contains(ActorStateFlags::ATTACHED_TO_PROP) {
        "ATTACHED"
    } else if f.contains(ActorStateFlags::LETHAL_PENDING) {
        "HURT"
    } else if in_scene {
        "IN SCENE"
    } else if leased {
        "IN USE"
    } else if !actor_available_for_director(a) {
        "UNAVAILABLE"
    } else {
        ""
    }
}

/// Heading (`z_up_rh`, `-Y` forward) of a root rotation projected onto the ground.
fn root_yaw_rad(rotation: [f32; 4]) -> f32 {
    let fwd = quat_rotate(rotation, [0.0, -1.0, 0.0]);
    if fwd[0].hypot(fwd[1]) > 1e-4 {
        fwd[0].atan2(-fwd[1])
    } else {
        0.0
    }
}

fn yaw_root(position: [f32; 3], yaw_rad: f32) -> TransformPod {
    let (half_s, half_c) = (yaw_rad * 0.5).sin_cos();
    TransformPod {
        position,
        rotation: [0.0, 0.0, half_s, half_c],
    }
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
        self.director_state.gizmo_drag = None;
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
        self.director_state.gizmo_drag = None;
        self.ui_ctrl.director.close();
    }

    /// Drop a gizmo drag whose mouse-up will never arrive (focus loss).
    pub(crate) fn release_director_gizmo_drag(&mut self) {
        self.director_state.gizmo_drag = None;
        self.ui_ctrl.director.end_preview_drag();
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
        self.refresh_director_shared_preview();
        self.probe_director_placement_ground();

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
            let status_hint = self.director_actor_block_hint(a);
            let available = status_hint.is_empty();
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
                status_hint: status_hint.into(),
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

    /// Why `a` cannot join a director scene right now (`""` when it can).
    fn director_actor_block_hint(&self, a: &ActorSnapshot) -> &'static str {
        actor_block_hint(
            a,
            self.runner.is_actor_in_scene(a.handle),
            self.leases
                .leases_for(a.handle)
                .iter()
                .any(|l| l.scope.conflicts_with(LeaseScope::FullBodyScene)),
        )
    }

    /// Pin both takes of the previewed scene when it is an imported shared-origin pair, so the
    /// hologram, the gizmo and pointer hit tests read one consistent pair for the whole tick.
    fn refresh_director_shared_preview(&mut self) {
        let target = self
            .ui_ctrl
            .director
            .preview_target_scene()
            .map(|s| (s.scene_hash, s.pack_id.clone()));
        self.director_state.shared_preview = target.and_then(|(hash, pack_id)| {
            let snap = self.manifests.current();
            let spec = snap.scenes.get(&hash)?;
            SharedOriginPreview::prepare(&self.bclip_library, &pack_id, spec).map(|p| (hash, p))
        });
    }

    fn director_shared_preview(&self, scene_hash: InternedId) -> Option<&SharedOriginPreview> {
        self.director_state
            .shared_preview
            .as_ref()
            .filter(|(hash, _)| *hash == scene_hash)
            .map(|(_, pair)| pair)
    }

    /// Follow the terrain under a placed scene. The cursor is unprojected onto a flat plane, so
    /// on a slope, a step or a porch the anchor would keep the height it was dragged from and the
    /// runner would be handed a center above or below the ground. One world ray straight down
    /// corrects it, and only on a tick where the anchor actually moved.
    fn probe_director_placement_ground(&mut self) {
        let Some(anchor) = self.ui_ctrl.director.preview_anchor else {
            self.director_state.probed_anchor_xy = None;
            return;
        };
        if self.safe_mode_active {
            return;
        }
        if self.director_state.probed_anchor_xy.is_some_and(|xy| {
            (xy[0] - anchor[0]).hypot(xy[1] - anchor[1]) < PLACEMENT_REPROBE_M
        }) {
            return;
        }
        let request = WorldProbeRequest {
            start: [anchor[0], anchor[1], anchor[2] + PLACEMENT_PROBE_UP_M],
            end: [anchor[0], anchor[1], anchor[2] - PLACEMENT_PROBE_DOWN_M],
            shape: Default::default(),
            // Static world only: a crate, a wagon or a bystander is not ground to stand on.
            mask: WorldProbeMask::WORLD,
            ignore: Vec::new(),
        };
        let hit = self
            .bridge
            .probe_world_batch(std::slice::from_ref(&request))
            .into_iter()
            .next()
            .flatten();
        if let Some(z) = hit.map(|h| h.position[2]).filter(|z| z.is_finite()) {
            self.ui_ctrl.director.preview_anchor = Some([anchor[0], anchor[1], z]);
        }
        self.director_state.probed_anchor_xy = Some([anchor[0], anchor[1]]);
    }

    /// The placement handed to `SceneRunner` for the next scene, once the user has set one.
    pub(crate) fn director_stage_placement(&self) -> Option<StagePlacementOverride> {
        let dir = &self.ui_ctrl.director;
        Some(StagePlacementOverride {
            center: dir.preview_anchor?,
            yaw_rad: dir.preview_yaw_deg?.to_radians(),
        })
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
                let msg = format!(
                    "Actor #{} is unavailable ({})",
                    actor.handle.raw,
                    actor_block_hint(&actor, false, false).to_ascii_lowercase()
                );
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
                self.director_state.gizmo_drag = None;
                self.ui_ctrl.director.end_preview_drag();
                // An imported pair plays where the partner stands whatever was placed; the
                // preview shows it there, so nothing is handed over that the runner would drop.
                if let Some(placement) = self
                    .director_stage_placement()
                    .filter(|_| scene_honors_stage_placement(&spec))
                {
                    let _ = self.runner.set_stage_placement(instance_id, placement);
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
            self.ui_ctrl.director.status_banner = if self.ui_ctrl.director.has_preview_placement() {
                "Scene stopped (placement kept, R resets)".into()
            } else {
                "Scene stopped".into()
            };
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

    /// Clamp a ground point to within [`MAX_PREVIEW_PLACE_RADIUS_M`] of the player so a ray
    /// toward the horizon never flings the preview away.
    fn director_clamp_to_player_radius(&self, pt: [f32; 3]) -> Option<[f32; 3]> {
        let player_pos = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == self.main_snapshot.player_handle)
            .map_or([0.0f32; 3], |p| p.root.position);
        let dx = pt[0] - player_pos[0];
        let dy = pt[1] - player_pos[1];
        let dist = dx.hypot(dy);
        if !dist.is_finite() {
            return None;
        }
        if dist > MAX_PREVIEW_PLACE_RADIUS_M {
            let scale = MAX_PREVIEW_PLACE_RADIUS_M / dist;
            Some([player_pos[0] + dx * scale, player_pos[1] + dy * scale, pt[2]])
        } else {
            Some(pt)
        }
    }

    /// Unproject screen coordinates `(px, py)` onto the horizontal plane at `plane_z` (the ground
    /// height the preview currently rests on), clamped around the player.
    pub(crate) fn director_unproject_preview_ground(
        &self,
        camera: &CameraProjection,
        px: f32,
        py: f32,
        plane_z: f32,
    ) -> Option<[f32; 3]> {
        let hit = unproject_screen_to_plane_z(camera, px, py, plane_z)?;
        self.director_clamp_to_player_radius(hit)
    }

    /// Which part of the placement gizmo the cursor is over, with the layout it was tested
    /// against. The ring wins over the disc inside it so turning stays reachable up close.
    fn director_gizmo_hit(
        &self,
        camera: Option<&CameraProjection>,
        px: f32,
        py: f32,
    ) -> (PreviewGizmoHandle, Option<DirectorPreviewLayout>) {
        let Some(layout) = self.director_preview_layout(camera) else {
            return (PreviewGizmoHandle::None, None);
        };
        let Some(cam) = camera.filter(|_| layout.placement != PreviewPlacement::Locked) else {
            return (PreviewGizmoHandle::None, Some(layout));
        };
        let ui_scale = (cam.viewport_h / 1080.0).clamp(0.85, 2.0);
        let ring_z = layout.center[2] + 0.02;
        let ring_point = |i: usize| {
            let angle = (i as f32 / GIZMO_RING_SEGMENTS as f32) * std::f32::consts::TAU;
            let (s, c) = angle.sin_cos();
            project_world_to_screen(
                cam,
                [
                    layout.center[0] + layout.ring_radius_m * c,
                    layout.center[1] + layout.ring_radius_m * s,
                    ring_z,
                ],
            )
        };
        let mut ring_dist = f32::INFINITY;
        let (mut top, mut bottom) = (f32::INFINITY, f32::NEG_INFINITY);
        let mut prev = ring_point(0);
        for i in 1..=GIZMO_RING_SEGMENTS {
            let next = ring_point(i % GIZMO_RING_SEGMENTS);
            if let (Some(a), Some(b)) = (prev, next) {
                ring_dist = ring_dist.min(point_segment_distance([px, py], a, b));
                top = top.min(a[1]).min(b[1]);
                bottom = bottom.max(a[1]).max(b[1]);
            }
            prev = next;
        }
        // Seen from a low camera the ring is a thin ellipse. Narrow the grab band with it so
        // the band never swallows the move disc inside.
        let grab_px = (GIZMO_RING_GRAB_PX * ui_scale)
            .min(0.35 * 0.5 * (bottom - top))
            .max(GIZMO_RING_MIN_GRAB_PX);
        if ring_dist <= grab_px {
            return (PreviewGizmoHandle::Rotate, Some(layout));
        }
        let inside = unproject_screen_to_plane_z(cam, px, py, layout.center[2]).is_some_and(|pt| {
            (pt[0] - layout.center[0]).hypot(pt[1] - layout.center[1]) < layout.ring_radius_m
        });
        if inside {
            (PreviewGizmoHandle::Move, Some(layout))
        } else {
            (PreviewGizmoHandle::None, Some(layout))
        }
    }

    /// Pin the scene where the preview currently shows it, so moving or turning it starts from
    /// what is on screen. Returns `false` (with a banner) for a scene that ignores placement.
    fn director_pin_preview(&mut self, layout: &DirectorPreviewLayout) -> bool {
        if layout.placement == PreviewPlacement::Locked {
            self.ui_ctrl.director.status_banner = LOCKED_PLACEMENT_BANNER.into();
            return false;
        }
        if self.director_stage_placement().is_none() {
            self.ui_ctrl
                .director
                .place_preview(layout.center, layout.yaw_rad.to_degrees());
        }
        true
    }

    /// Turn the previewed scene by `step_deg` (wheel notch or `[` / `]`).
    fn director_turn_preview(&mut self, camera: Option<&CameraProjection>, step_deg: f32) {
        let Some(layout) = self.director_preview_layout(camera) else {
            return;
        };
        if !self.director_pin_preview(&layout) {
            return;
        }
        self.ui_ctrl.director.rotate_preview_yaw(step_deg);
        self.ui_ctrl.director.status_banner = format!(
            "Scene yaw {:.0} deg (drag ring to turn, R resets)",
            self.ui_ctrl.director.preview_yaw_deg.unwrap_or(0.0)
        );
    }

    /// What a world click at `(px, py)` on the `SCENE` tab would act on: a gizmo handle (with
    /// the layout it was tested against) or the actor under the cursor. The gizmo takes the
    /// click first, except that an actor who is not in the cast yet stays pickable through the
    /// move disc, which often has the partner standing in it.
    fn director_world_target(
        &self,
        camera: Option<&CameraProjection>,
        px: f32,
        py: f32,
    ) -> (PreviewGizmoHandle, Option<DirectorPreviewLayout>, Option<DirectorActorIdentity>) {
        let actor = camera.and_then(|cam| self.director_hit_test_world_actor(cam, px, py));
        if self.ui_ctrl.director.tab != DirectorTab::Scene {
            return (PreviewGizmoHandle::None, None, actor);
        }
        let (handle, layout) = self.director_gizmo_hit(camera, px, py);
        let unpicked =
            actor.is_some_and(|id| !self.ui_ctrl.director.effective_cast().contains(&id));
        match handle {
            PreviewGizmoHandle::Move if unpicked => (PreviewGizmoHandle::None, layout, actor),
            PreviewGizmoHandle::None => (handle, layout, actor),
            _ => (handle, layout, None),
        }
    }

    /// Continue an LMB drag on the gizmo with the cursor at `(px, py)`.
    fn director_drag_gizmo(&mut self, drag: GizmoDrag, camera: Option<&CameraProjection>, px: f32, py: f32) {
        let Some(cam) = camera else {
            return;
        };
        if self.director_stage_placement().is_none() {
            let start_px = GIZMO_DRAG_START_PX * (cam.viewport_h / 1080.0).clamp(0.85, 2.0);
            if (px - drag.grab_px[0]).hypot(py - drag.grab_px[1]) < start_px {
                return;
            }
            // The drag starts from what is on screen.
            self.ui_ctrl
                .director
                .place_preview(drag.shown_center, drag.shown_yaw_rad.to_degrees());
        }
        let Some(anchor) = self.ui_ctrl.director.preview_anchor else {
            return;
        };
        let Some(pt) = unproject_screen_to_plane_z(cam, px, py, anchor[2]) else {
            return;
        };
        match drag.kind {
            GizmoDragKind::Move { grab_offset } => {
                let moved = [pt[0] + grab_offset[0], pt[1] + grab_offset[1], anchor[2]];
                if let Some(clamped) = self.director_clamp_to_player_radius(moved) {
                    self.ui_ctrl.director.preview_anchor = Some(clamped);
                }
            }
            GizmoDragKind::Rotate { yaw_minus_cursor_rad } => {
                let (vx, vy) = (pt[0] - anchor[0], pt[1] - anchor[1]);
                // Too close to the center the bearing is noise; hold the yaw until it reads.
                if vx.hypot(vy) > 0.10 {
                    let yaw = vx.atan2(-vy) + yaw_minus_cursor_rad;
                    self.ui_ctrl.director.place_preview(anchor, yaw.to_degrees());
                }
            }
        }
    }

    /// Handle a pointer event while Stage Director is visible. Returns `true` if consumed.
    pub(crate) fn handle_director_pointer(
        &mut self,
        ptr: backlot_native::OverlayPointerEvent,
        vw: u32,
        vh: u32,
        camera: Option<&CameraProjection>,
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
        let on_scene_tab = self.ui_ctrl.director.tab == DirectorTab::Scene;

        match ptr.kind {
            backlot_native::OverlayPointerKind::Move => {
                if let Some(drag) = self.director_state.gizmo_drag {
                    if on_scene_tab {
                        self.director_drag_gizmo(drag, camera, px, py);
                        self.ui_ctrl.director.hovered_list_row = None;
                        self.ui_ctrl.director.hovered_world_actor = None;
                        return true;
                    }
                    self.director_state.gizmo_drag = None;
                    self.ui_ctrl.director.end_preview_drag();
                }
                if over_ui {
                    self.ui_ctrl.director.hovered_world_actor = None;
                    self.ui_ctrl.director.preview_gizmo_hover = PreviewGizmoHandle::None;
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
                    // Whatever a click would act on also takes the hover.
                    let (handle, _, actor) = self.director_world_target(camera, px, py);
                    self.ui_ctrl.director.preview_gizmo_hover = handle;
                    self.ui_ctrl.director.hovered_world_actor = actor;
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
                            if on_scene_tab {
                                let abs_idx = self.ui_ctrl.director.scroll_offset + vis_row;
                                if let Some(scene) = self.ui_ctrl.director.filtered_scenes().get(abs_idx) {
                                    let hash = scene.scene_hash;
                                    let now = self.main_snapshot.sim_time_sec;
                                    let is_double = self
                                        .director_state
                                        .last_scene_click
                                        .is_some_and(|(h, t)| {
                                            h == hash && (0.0..=DOUBLE_CLICK_WINDOW_SEC).contains(&(now - t))
                                        });
                                    self.ui_ctrl.director.selected_index = abs_idx;
                                    // A started scene consumes the pair: a third click selects again.
                                    self.director_state.last_scene_click =
                                        (!is_double).then_some((hash, now));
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
                // On the SCENE tab the world click belongs to the gizmo first: inside the ring
                // slides the scene, on the ring turns it. A click anywhere else never moves a
                // placed scene (`G` does that on purpose).
                let (handle, layout, actor) = self.director_world_target(camera, px, py);
                if let (Some(layout), Some(cam)) = (layout.as_ref(), camera) {
                    let grab = unproject_screen_to_plane_z(cam, px, py, layout.center[2]);
                    let (c, yaw) = (layout.center, layout.yaw_rad);
                    let kind = match (handle, grab) {
                        (PreviewGizmoHandle::Move, Some(pt)) => Some(GizmoDragKind::Move {
                            grab_offset: [c[0] - pt[0], c[1] - pt[1]],
                        }),
                        (PreviewGizmoHandle::Rotate, Some(pt)) => Some(GizmoDragKind::Rotate {
                            yaw_minus_cursor_rad: yaw - (pt[0] - c[0]).atan2(-(pt[1] - c[1])),
                        }),
                        _ => None,
                    };
                    if let Some(kind) = kind {
                        self.director_state.gizmo_drag = Some(GizmoDrag {
                            grab_px: [px, py],
                            shown_center: c,
                            shown_yaw_rad: yaw,
                            kind,
                        });
                        let turning = matches!(kind, GizmoDragKind::Rotate { .. });
                        self.ui_ctrl.director.preview_rotating = turning;
                        self.ui_ctrl.director.preview_dragging = !turning;
                        self.ui_ctrl.director.status_banner = if turning {
                            "Turning scene (release to set, R resets)".into()
                        } else {
                            "Moving scene (release to drop, R resets)".into()
                        };
                        return true;
                    }
                }
                // Anywhere else in the world: pick the hovered 3D actor directly.
                if let Some(actor_id) = actor {
                    if self.ui_ctrl.director.pick_partner(actor_id) {
                        self.ui_ctrl.director.status_banner =
                            format!("Picked actor #{}", actor_id.handle_raw);
                    }
                } else if let Some(layout) = layout {
                    self.ui_ctrl.director.status_banner =
                        if layout.placement == PreviewPlacement::Locked {
                            LOCKED_PLACEMENT_BANNER.into()
                        } else {
                            "Press G to move the scene here, or drag its ring".into()
                        };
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
                } else if on_scene_tab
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
                        self.director_turn_preview(camera, step);
                    }
                } else if self.is_live_camera_unlocked() {
                    self.push_live_camera_wheel_delta(i32::from(ptr.wheel_delta));
                }
                true
            }
            backlot_native::OverlayPointerKind::LeftUp => {
                let was_dragging = self.director_state.gizmo_drag.take().is_some();
                self.ui_ctrl.director.preview_dragging = false;
                self.ui_ctrl.director.preview_rotating = false;
                if was_dragging {
                    // A grab that never moved placed nothing.
                    self.ui_ctrl.director.status_banner =
                        match self.ui_ctrl.director.preview_yaw_deg {
                            Some(yaw) => format!("Scene placed (yaw {yaw:.0} deg, R resets)"),
                            None => String::new(),
                        };
                }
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
                // G: move the scene to the ground under the cursor, keeping its facing.
                let cursor = self
                    .ui_ctrl
                    .director
                    .pointer_pos
                    .unwrap_or([(vw.max(1) as f32) * 0.5, (vh.max(1) as f32) * 0.5]);
                if let Some(layout) = self.director_preview_layout(camera) {
                    let target = camera.and_then(|cam| {
                        self.director_unproject_preview_ground(
                            cam,
                            cursor[0],
                            cursor[1],
                            layout.center[2],
                        )
                    });
                    match target {
                        Some(pt) if self.director_pin_preview(&layout) => {
                            let yaw_deg = self
                                .ui_ctrl
                                .director
                                .preview_yaw_deg
                                .unwrap_or_else(|| layout.yaw_rad.to_degrees());
                            self.ui_ctrl.director.place_preview(pt, yaw_deg);
                            self.ui_ctrl.director.status_banner =
                                "Scene placed (drag to move, ring/wheel to turn, R resets)".into();
                        }
                        Some(_) => {}
                        None => {
                            self.ui_ctrl.director.status_banner =
                                "Aim at ground to place the scene".into();
                        }
                    }
                }
                true
            }
            0x52 if is_fresh_press && self.ui_ctrl.director.tab == DirectorTab::Scene => {
                // R: hand the scene back to where it stages by itself.
                self.director_state.gizmo_drag = None;
                self.ui_ctrl.director.reset_preview_placement();
                self.ui_ctrl.director.status_banner = "Placement reset".into();
                true
            }
            0xDB if is_fresh_press && self.ui_ctrl.director.tab == DirectorTab::Scene => {
                // '[': turn the scene counter-clockwise
                self.director_turn_preview(camera, -PREVIEW_YAW_STEP_DEG);
                true
            }
            0xDD if is_fresh_press && self.ui_ctrl.director.tab == DirectorTab::Scene => {
                // ']': turn the scene clockwise
                self.director_turn_preview(camera, PREVIEW_YAW_STEP_DEG);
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
                            // An unavailable actor shows why instead of a scene count it cannot use.
                            let line = if actor.status_hint.is_empty() {
                                format!(
                                    "{}  {:.1}m  {}cm  ({} scenes)",
                                    actor.label,
                                    actor.distance_m,
                                    actor.height_cm,
                                    actor.compatible_scene_count
                                )
                            } else {
                                format!(
                                    "{}  {:.1}m  {}cm  [{}]",
                                    actor.label, actor.distance_m, actor.height_cm, actor.status_hint
                                )
                            };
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
            "Enter: Play | G/Drag: Move | Ring/Wheel: Turn | R: Reset".into()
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
        let cursor_mode = if dir.preview_rotating {
            DirectorCursorMode::Rotate
        } else if dir.preview_dragging {
            DirectorCursorMode::Move
        } else {
            match dir.preview_gizmo_hover {
                PreviewGizmoHandle::Rotate => DirectorCursorMode::Rotate,
                PreviewGizmoHandle::Move => DirectorCursorMode::Move,
                PreviewGizmoHandle::None if dir.hovered_world_actor.is_some() => {
                    DirectorCursorMode::Pick
                }
                PreviewGizmoHandle::None => DirectorCursorMode::Arrow,
            }
        };
        draw_director_cursor(dl, cursor_pos[0], cursor_pos[1], lay.ui_scale, cursor_mode);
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
                    |v| {
                        if v.status_hint.is_empty() {
                            format!("{}cm | {} scenes", v.height_cm, v.compatible_scene_count)
                        } else {
                            format!("{}cm | [{}]", v.height_cm, v.status_hint)
                        }
                    },
                );
                dl.push_text(cx + 6.0, cy + 6.0, 0.85 * ui_scale, OverlayColor::WHITE, line1);
                dl.push_text(cx + 6.0, cy + 22.0, 0.80 * ui_scale, OverlayColor::CYAN, line2);
            }
        }
    }

    /// Center and yaw of a browse preview (cast incomplete, nothing will play there). With a
    /// camera it rests on the ground right of screen center, clear of the left dock, turned
    /// side-on so both figures read; without one it falls back to a spot ahead of the player.
    fn director_browse_pose(&self, camera: Option<&CameraProjection>) -> ([f32; 3], f32) {
        let player = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == self.main_snapshot.player_handle);
        let (pos, yaw) = player.map_or(([0.0f32; 3], 0.0), |p| {
            (p.root.position, root_yaw_rad(p.root.rotation))
        });
        if let Some(cam) = camera {
            let sx = cam.viewport_w * 0.64;
            let ground = |sy: f32| unproject_screen_to_plane_z(cam, sx, cam.viewport_h * sy, pos[2]);
            if let (Some(spot), Some(near), Some(far)) = (ground(0.66), ground(0.92), ground(0.60)) {
                let (vx, vy) = (far[0] - near[0], far[1] - near[1]);
                let view_len = vx.hypot(vy);
                let (dx, dy) = (spot[0] - pos[0], spot[1] - pos[1]);
                let dist = dx.hypot(dy);
                if view_len.is_finite() && view_len > 0.05 && dist.is_finite() && dist > 1e-3 {
                    // Never on top of the player, never out toward the horizon.
                    let kept = dist.clamp(1.5, 6.0) / dist;
                    let center = [pos[0] + dx * kept, pos[1] + dy * kept, pos[2]];
                    // Screen-right on the ground is the view direction turned clockwise.
                    return (center, (vy / view_len).atan2(vx / view_len));
                }
            }
        }
        let (s, c) = yaw.sin_cos();
        (
            [
                pos[0] + s * BROWSE_PREVIEW_AHEAD_M,
                pos[1] - c * BROWSE_PREVIEW_AHEAD_M,
                pos[2],
            ],
            yaw,
        )
    }

    /// Where the previewed scene is drawn and what that position means. `None` while a scene is
    /// playing or no scene is hovered/selected on the `SCENE` tab.
    ///
    /// An unplaced scene with a live cast is shown where `SceneRunner` will stage it: the partner
    /// stays put and the initiator walks over. Drawing it ahead of the player instead (as the
    /// first version did) previews a spot the scene never plays at unless it is placed there.
    fn director_preview_layout(
        &self,
        camera: Option<&CameraProjection>,
    ) -> Option<DirectorPreviewLayout> {
        if self.director_state.has_active_scene() || self.runner.active_count() > 0 {
            return None;
        }
        let dir = &self.ui_ctrl.director;
        let scene_view = dir.preview_target_scene()?;
        let snap = self.manifests.current();
        let spec = snap.scenes.get(&scene_view.scene_hash)?;
        let role_count = spec.roles.len().clamp(1, 4);
        let cast = dir.effective_cast();
        let live = |idx: usize| {
            cast.get(idx).and_then(|id| {
                self.main_snapshot
                    .actors
                    .iter()
                    .find(|a| identity_from_actor(a) == *id)
            })
        };
        let skel = |idx: usize| live(idx).map_or_else(SkeletonMetrics::preset_average, |a| a.skeleton);
        let shared = self.director_shared_preview(scene_view.scene_hash);
        let locked = !scene_honors_stage_placement(spec);
        let sep = shared.map_or_else(
            || preview_pair_separation_m(spec, &snap, &scene_view.pack_id, skel(0), skel(1)),
            SharedOriginPreview::separation_m,
        );
        let centered = |center: [f32; 3], yaw_rad: f32| match shared {
            Some(pair) if role_count >= 2 => pair.roots_centered(center, yaw_rad),
            _ if role_count >= 2 => {
                preview_placed_pair_roots(StagePlacementOverride { center, yaw_rad }, sep)
            }
            _ => [yaw_root(center, yaw_rad); 2],
        };

        // Where the scene stages by itself.
        let (mut roots, mut placement) = match (live(0), live(1)) {
            (Some(a), Some(b)) if role_count >= 2 => (
                match shared {
                    Some(pair) => pair.roots_at_partner(a.root, b.root),
                    None => preview_unplaced_pair_roots(spec, a.root, b.root, sep),
                },
                PreviewPlacement::Predicted,
            ),
            (Some(a), _) if role_count == 1 => ([a.root; 2], PreviewPlacement::Predicted),
            _ => {
                let (center, yaw_rad) = self.director_browse_pose(camera);
                (centered(center, yaw_rad), PreviewPlacement::Browse)
            }
        };
        let (mut center, mut yaw_rad) = if role_count >= 2 {
            let (a, b) = (roots[0].position, roots[1].position);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            (
                [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2])],
                if dx.hypot(dy) > 1e-3 {
                    dx.atan2(-dy)
                } else {
                    root_yaw_rad(roots[0].rotation)
                },
            )
        } else {
            (roots[0].position, root_yaw_rad(roots[0].rotation))
        };

        if locked {
            placement = PreviewPlacement::Locked;
        } else if dir.has_preview_placement() {
            center = dir.preview_anchor.unwrap_or(center);
            yaw_rad = dir.preview_yaw_deg.map_or(yaw_rad, f32::to_radians);
            roots = centered(center, yaw_rad);
            placement = PreviewPlacement::Placed;
        }

        let (fwd_x, fwd_y) = (yaw_rad.sin(), -yaw_rad.cos());
        let roles = (0..role_count)
            .map(|idx| PreviewRole {
                root: if idx < 2 {
                    roots[idx]
                } else {
                    // Extra roles line up beyond the partner, alternating facing.
                    let along = 0.5 * sep + (idx as f32 - 1.0) * 0.65;
                    yaw_root(
                        [center[0] + along * fwd_x, center[1] + along * fwd_y, center[2]],
                        yaw_rad + if idx % 2 == 0 { 0.0 } else { std::f32::consts::PI },
                    )
                },
                skel: skel(idx),
            })
            .collect();
        Some(DirectorPreviewLayout {
            scene_hash: scene_view.scene_hash,
            placement,
            center,
            yaw_rad,
            ring_radius_m: (sep * 0.5 + 0.45).clamp(0.75, 1.4),
            roles,
        })
    }

    /// Ground gizmo under the previewed scene: a yaw ring with a knob where the initiator faces,
    /// an arrow along that facing, and a move handle at the center. It turns with the scene, so
    /// the facing reads without comparing against world axes.
    fn draw_director_placement_gizmo(
        &self,
        dl: &mut OverlayDrawList,
        proj: &CameraProjection,
        layout: &DirectorPreviewLayout,
        ui_scale: f32,
    ) {
        let dir = &self.ui_ctrl.director;
        let locked = layout.placement == PreviewPlacement::Locked;
        let rotate_hot = !locked
            && (dir.preview_rotating || dir.preview_gizmo_hover == PreviewGizmoHandle::Rotate);
        let move_hot =
            !locked && (dir.preview_dragging || dir.preview_gizmo_hover == PreviewGizmoHandle::Move);
        let idle = match layout.placement {
            PreviewPlacement::Placed => OverlayColor::CYAN,
            PreviewPlacement::Predicted => OverlayColor::GREEN,
            PreviewPlacement::Browse => OverlayColor::rgba(210, 225, 240, 190),
            PreviewPlacement::Locked => OverlayColor::rgba(150, 152, 168, 180),
        };
        let ring_col = if rotate_hot { OverlayColor::AMBER } else { idle };
        let center = layout.center;
        let ground = [center[0], center[1], center[2] + 0.03];
        let (fwd_x, fwd_y) = (layout.yaw_rad.sin(), -layout.yaw_rad.cos());
        let (right_x, right_y) = (-fwd_y, fwd_x);
        let r = layout.ring_radius_m;
        let at = |along: f32, across: f32| {
            [
                ground[0] + fwd_x * along + right_x * across,
                ground[1] + fwd_y * along + right_y * across,
                ground[2],
            ]
        };

        emit_ground_halo(dl, proj, center, r, ring_col, GIZMO_RING_SEGMENTS);
        // Facing arrow from the center out to the ring.
        let tip = at(r - 0.06, 0.0);
        let _ = push_world_line_3d(dl, proj, at(0.16, 0.0), tip, 2.2, ring_col);
        let _ = push_world_line_3d(dl, proj, tip, at(r - 0.24, 0.10), 2.2, ring_col);
        let _ = push_world_line_3d(dl, proj, tip, at(r - 0.24, -0.10), 2.2, ring_col);
        if !locked {
            // Turn knob on the ring where the initiator faces.
            if let Some([kx, ky]) = project_world_to_screen(proj, at(r, 0.0)) {
                draw_diamond_2d(dl, kx, ky, (5.5 * ui_scale).round(), 2.0, ring_col);
            }
            // Move handle: a ground cross at the center.
            let move_col = if move_hot { OverlayColor::AMBER } else { idle };
            let _ = push_world_line_3d(dl, proj, at(-0.12, 0.0), at(0.12, 0.0), 2.0, move_col);
            let _ = push_world_line_3d(dl, proj, at(0.0, -0.12), at(0.0, 0.12), 2.0, move_col);
        }

        if let Some([gx, gy]) = project_world_to_screen(proj, ground) {
            let hint = match layout.placement {
                PreviewPlacement::Placed => format!(
                    "PLACED (yaw {:.0} deg) | Drag: Move | Ring/Wheel: Turn | R: Reset",
                    dir.preview_yaw_deg
                        .unwrap_or_else(|| layout.yaw_rad.to_degrees())
                ),
                PreviewPlacement::Predicted => {
                    "PLAYS HERE | G or Drag: place elsewhere | Ring/Wheel: Turn".into()
                }
                PreviewPlacement::Browse => "PREVIEW | pick a partner to stage it".to_string(),
                PreviewPlacement::Locked => {
                    "IMPORTED PAIR | plays where your partner stands".to_string()
                }
            };
            dl.push_text(
                gx - 90.0 * ui_scale,
                gy + 12.0 * ui_scale,
                0.80 * ui_scale,
                ring_col,
                hint,
            );
        }
    }

    /// Render a zero-entity-churn 3D animated volumetric point-cloud hologram preview of the
    /// hovered/selected scene, posed by the offline pose stack for each picked actor's real
    /// `SkeletonMetrics`. Hidden automatically while any scene is actively playing.
    fn draw_director_scene_preview_3d(&self, dl: &mut OverlayDrawList, proj: &CameraProjection) {
        let Some(layout) = self.director_preview_layout(Some(proj)) else {
            return;
        };
        let ui_scale = (proj.viewport_h / 1080.0).clamp(0.85, 2.0);
        let dot_size = (2.8 * ui_scale).clamp(2.2, 4.6);
        let preview_t = self.ui_ctrl.director.preview_time_sec;
        self.with_director_scene_preview(&layout, |preview| {
            self.draw_director_placement_gizmo(dl, proj, &layout, ui_scale);
            for (role_idx, role) in layout.roles.iter().enumerate() {
                let bones = preview.role_bones(&layout.roles, role_idx, preview_t);
                let rc = DirectorRoleColor::for_slot(role_idx);
                let bright = OverlayColor::rgba(rc.r, rc.g, rc.b, 235);
                let soft = OverlayColor::rgba(
                    ((u16::from(rc.r) * 3) / 4) as u8,
                    ((u16::from(rc.g) * 3) / 4) as u8,
                    ((u16::from(rc.b) * 3) / 4) as u8,
                    165,
                );
                let halo = OverlayColor::rgba(rc.r, rc.g, rc.b, 145);

                // Subtle ground halo beneath each hologram's root.
                emit_ground_halo(dl, proj, role.root.position, 0.36, halo, 16);
                emit_volumetric_hologram_actor(dl, proj, &bones, role.skel, dot_size, bright, soft);
                if let Some((bone_id, offset)) = preview.held_prop(role_idx, preview_t) {
                    if let Some((_, tf)) = bones.iter().find(|(id, _)| *id == bone_id) {
                        emit_held_prop_marker(dl, proj, *tf, offset);
                    }
                }
            }
        });
    }

    /// Run `f` with the headless sampler for the scene `layout` previews. `None` when the scene
    /// left the manifest snapshot since the layout was built.
    fn with_director_scene_preview<R>(
        &self,
        layout: &DirectorPreviewLayout,
        f: impl FnOnce(&ScenePreview<'_>) -> R,
    ) -> Option<R> {
        let snap = self.manifests.current();
        let spec = snap.scenes.get(&layout.scene_hash)?;
        let pack_id = snap
            .scene_packs
            .get(&layout.scene_hash)
            .map_or("pack", String::as_str);
        Some(f(&ScenePreview {
            snapshot: &snap,
            pack_id,
            lib: &self.bclip_library,
            spec,
            shared: self.director_shared_preview(layout.scene_hash),
        }))
    }
}

/// What a click would do where the software cursor points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirectorCursorMode {
    Arrow,
    /// Over a pickable actor in the world.
    Pick,
    /// Inside the placement ring: drag slides the scene.
    Move,
    /// On the placement ring: drag turns the scene.
    Rotate,
}

fn draw_director_cursor(
    dl: &mut OverlayDrawList,
    x: f32,
    y: f32,
    ui_scale: f32,
    mode: DirectorCursorMode,
) {
    let s = ui_scale.clamp(0.85, 2.0);
    let outline = OverlayColor::rgba(10, 12, 18, 245);
    let fill = match mode {
        DirectorCursorMode::Arrow => OverlayColor::WHITE,
        DirectorCursorMode::Pick => OverlayColor::CYAN,
        DirectorCursorMode::Move | DirectorCursorMode::Rotate => OverlayColor::AMBER,
    };

    // Mode badge beside the arrow: pick diamond, four-way move cross, or turn arc.
    let (bx, by) = (x + 22.0 * s, y + 24.0 * s);
    match mode {
        DirectorCursorMode::Arrow => {}
        DirectorCursorMode::Pick => {
            draw_diamond_2d(dl, x, y, (10.0 * s).round(), 1.6, OverlayColor::CYAN);
        }
        DirectorCursorMode::Move => {
            let arm = 8.0 * s;
            let head = 3.0 * s;
            for (dx, dy) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                let (tx, ty) = (bx + dx * arm, by + dy * arm);
                for (th, col) in [(3.2 * s, outline), (1.5 * s, fill)] {
                    dl.push_line_2d(bx, by, tx, ty, th, col);
                    dl.push_line_2d(tx, ty, tx - dx * head + dy * head, ty - dy * head + dx * head, th, col);
                    dl.push_line_2d(tx, ty, tx - dx * head - dy * head, ty - dy * head - dx * head, th, col);
                }
            }
        }
        DirectorCursorMode::Rotate => {
            const STEPS: usize = 8;
            let radius = 8.0 * s;
            let point = |i: usize| {
                // Three quarters of a circle, opening toward the lower left.
                let angle = -0.25 * std::f32::consts::PI
                    + (i as f32 / STEPS as f32) * 1.5 * std::f32::consts::PI;
                (bx + radius * angle.cos(), by - radius * angle.sin())
            };
            for (th, col) in [(3.2 * s, outline), (1.5 * s, fill)] {
                for i in 0..STEPS {
                    let (ax, ay) = point(i);
                    let (cx, cy) = point(i + 1);
                    dl.push_line_2d(ax, ay, cx, cy, th, col);
                }
                let (ex, ey) = point(STEPS);
                dl.push_line_2d(ex, ey, ex + 4.0 * s, ey - 1.0 * s, th, col);
                dl.push_line_2d(ex, ey, ex - 1.0 * s, ey - 4.5 * s, th, col);
            }
        }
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

/// Distance from screen point `p` to the segment `a..b`.
fn point_segment_distance(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
    let len_sq = abx * abx + aby * aby;
    let t = if len_sq > 1e-6 {
        (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - (a[0] + abx * t)).hypot(p[1] - (a[1] + aby * t))
}

/// Stand-in for a prop a role holds: a small amber wire prism at the attach bone, since a
/// preview streams no model and so knows neither its mesh nor its true size.
fn emit_held_prop_marker(
    dl: &mut OverlayDrawList,
    proj: &CameraProjection,
    bone: TransformPod,
    offset: [f32; 3],
) {
    const HALF: [f32; 3] = [0.03, 0.03, 0.08];
    let center = add3(bone.position, quat_rotate(bone.rotation, offset));
    let corner = |sx: f32, sy: f32, sz: f32| {
        add3(
            center,
            quat_rotate(bone.rotation, [HALF[0] * sx, HALF[1] * sy, HALF[2] * sz]),
        )
    };
    let signs = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    for (i, &(sx, sy)) in signs.iter().enumerate() {
        let (nx, ny) = signs[(i + 1) % 4];
        for sz in [-1.0, 1.0] {
            let _ = push_world_line_3d(dl, proj, corner(sx, sy, sz), corner(nx, ny, sz), 1.6, OverlayColor::AMBER);
        }
        let _ = push_world_line_3d(dl, proj, corner(sx, sy, -1.0), corner(sx, sy, 1.0), 1.6, OverlayColor::AMBER);
    }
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
    segments: usize,
) {
    let segments = segments.max(3);
    let z = origin[2] + 0.02;
    let mut prev: Option<[f32; 3]> = None;
    let mut first: Option<[f32; 3]> = None;
    for i in 0..segments {
        let angle = (i as f32 / segments as f32) * std::f32::consts::TAU;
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
            Some(&cam)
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
            Some(&cam)
        ));
        assert!(host.ui_ctrl.director.picked_partners.is_empty());
        assert!(!host.ui_ctrl.director.rmb_camera_held);

        // RMB-hold on open background enables camera orbit without closing the dock.
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::RightDown, 1600, 500, 0),
            1920,
            1080,
            Some(&cam)
        ));
        assert!(host.ui_ctrl.director.rmb_camera_held);
        assert!(host.ui_ctrl.director.visible);
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::RightUp, 1600, 500, 0),
            1920,
            1080,
            Some(&cam)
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
            Some(&cam)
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

    fn pointer(host: &mut RuntimeHost<MockBridge>, cam: &CameraProjection, kind: OverlayPointerKind, world: [f32; 3]) {
        let p = project_world_to_screen(cam, world).expect("world point visible");
        assert!(p[0] > 700.0, "test point must project right of the dock, got {p:?}");
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(kind, p[0] as i16, p[1] as i16, 0),
            1920,
            1080,
            Some(cam)
        ));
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
        let unplaced = host.director_preview_layout(Some(&cam)).expect("preview layout");
        assert_eq!(unplaced.placement, PreviewPlacement::Predicted);

        // A plain click on the gizmo of an unplaced scene places nothing: the scene keeps
        // following the partner until it is actually dragged.
        let inside = [unplaced.center[0] - 0.2, unplaced.center[1] - 0.3, 0.0];
        pointer(&mut host, &cam, OverlayPointerKind::Move, inside);
        assert_eq!(host.ui_ctrl.director.preview_gizmo_hover, PreviewGizmoHandle::Move);
        pointer(&mut host, &cam, OverlayPointerKind::LeftDown, inside);
        assert!(host.ui_ctrl.director.preview_dragging);
        pointer(&mut host, &cam, OverlayPointerKind::LeftUp, inside);
        assert!(!host.ui_ctrl.director.preview_dragging);
        assert!(!host.ui_ctrl.director.has_preview_placement());

        // Dragging it slides it from where it was shown, by the cursor's ground delta.
        pointer(&mut host, &cam, OverlayPointerKind::LeftDown, inside);
        pointer(&mut host, &cam, OverlayPointerKind::Move, [inside[0] + 0.6, inside[1] + 0.4, 0.0]);
        pointer(&mut host, &cam, OverlayPointerKind::LeftUp, [inside[0] + 0.6, inside[1] + 0.4, 0.0]);
        let slid = host.ui_ctrl.director.preview_anchor.expect("drag pinned the scene");
        assert!(
            (slid[0] - unplaced.center[0] - 0.6).abs() < 0.06
                && (slid[1] - unplaced.center[1] - 0.4).abs() < 0.06,
            "expected the shown center {:?} moved by (0.6, 0.4), got {slid:?}",
            unplaced.center
        );
        assert!(
            (host.ui_ctrl.director.preview_yaw_deg.unwrap() - unplaced.yaw_rad.to_degrees()).abs() < 1e-3
        );
        assert!(host.handle_director_key(0x52, true, 1920, 1080, Some(&cam)));

        // Move pointer over ground target (2.0, 4.5, 0.0) and press 'G' (0x47): the scene moves
        // there and keeps the facing it was previewed with.
        pointer(&mut host, &cam, OverlayPointerKind::Move, [2.0, 4.5, 0.0]);
        assert!(host.handle_director_key(0x47, true, 1920, 1080, Some(&cam)));
        let placed = host.ui_ctrl.director.preview_anchor.expect("preview placed");
        assert!(
            (placed[0] - 2.0).abs() < 0.05 && (placed[1] - 4.5).abs() < 0.05,
            "expected near (2.0, 4.5), got {placed:?}"
        );
        let yaw0 = host.ui_ctrl.director.preview_yaw_deg.expect("yaw pinned with the anchor");
        assert!((yaw0 - unplaced.yaw_rad.to_degrees()).abs() < 1e-3);
        assert_eq!(
            host.director_preview_layout(Some(&cam)).unwrap().placement,
            PreviewPlacement::Placed
        );

        // A stray click on open ground outside the ring never moves a placed scene.
        pointer(&mut host, &cam, OverlayPointerKind::LeftDown, [4.6, 7.4, 0.0]);
        assert!(!host.ui_ctrl.director.preview_dragging && !host.ui_ctrl.director.preview_rotating);
        pointer(&mut host, &cam, OverlayPointerKind::Move, [5.0, 8.0, 0.0]);
        pointer(&mut host, &cam, OverlayPointerKind::LeftUp, [5.0, 8.0, 0.0]);
        assert_eq!(host.ui_ctrl.director.preview_anchor, Some(placed));

        // Dragging from inside the ring slides the scene by the cursor's ground delta: grabbed
        // 0.36 m off center, it does not jump to the cursor.
        pointer(&mut host, &cam, OverlayPointerKind::Move, [2.3, 4.7, 0.0]);
        assert_eq!(host.ui_ctrl.director.preview_gizmo_hover, PreviewGizmoHandle::Move);
        pointer(&mut host, &cam, OverlayPointerKind::LeftDown, [2.3, 4.7, 0.0]);
        assert!(host.ui_ctrl.director.preview_dragging);
        pointer(&mut host, &cam, OverlayPointerKind::Move, [3.1, 5.4, 0.0]);
        pointer(&mut host, &cam, OverlayPointerKind::LeftUp, [3.1, 5.4, 0.0]);
        assert!(!host.ui_ctrl.director.preview_dragging);
        let dragged = host.ui_ctrl.director.preview_anchor.expect("preview dragged");
        assert!(
            (dragged[0] - 2.8).abs() < 0.06 && (dragged[1] - 5.2).abs() < 0.06,
            "expected near (2.8, 5.2), got {dragged:?}"
        );
        assert!((host.ui_ctrl.director.preview_yaw_deg.unwrap() - yaw0).abs() < 1e-3);

        // Turn via mouse wheel (+15 deg) and ']' (+15 deg -> +30 deg total).
        assert!(host.handle_director_pointer(
            OverlayPointerEvent::new(OverlayPointerKind::Wheel, 1500, 300, 120),
            1920,
            1080,
            Some(&cam)
        ));
        assert!(host.handle_director_key(0xDD, true, 1920, 1080, Some(&cam)));
        let turned = host.ui_ctrl.director.preview_yaw_deg.unwrap();
        let wrapped = |d: f32| (d + 180.0).rem_euclid(360.0) - 180.0;
        assert!(wrapped(turned - yaw0 - 30.0).abs() < 1e-3, "yaw0={yaw0}, turned={turned}");

        // Grab the knob on the ring (where the initiator faces) and drag it a quarter turn
        // around the center: the scene turns with it and stays where it is.
        let layout = host.director_preview_layout(Some(&cam)).unwrap();
        let (c, r, yaw) = (layout.center, layout.ring_radius_m, layout.yaw_rad);
        let knob = [c[0] + r * yaw.sin(), c[1] - r * yaw.cos(), c[2]];
        let quarter = [c[0] + r * yaw.cos(), c[1] + r * yaw.sin(), c[2]];
        pointer(&mut host, &cam, OverlayPointerKind::Move, knob);
        assert_eq!(host.ui_ctrl.director.preview_gizmo_hover, PreviewGizmoHandle::Rotate);
        pointer(&mut host, &cam, OverlayPointerKind::LeftDown, knob);
        assert!(host.ui_ctrl.director.preview_rotating);
        pointer(&mut host, &cam, OverlayPointerKind::Move, quarter);
        pointer(&mut host, &cam, OverlayPointerKind::LeftUp, quarter);
        assert!(!host.ui_ctrl.director.preview_rotating);
        let ring_turned = host.ui_ctrl.director.preview_yaw_deg.unwrap();
        assert!(
            wrapped(ring_turned - turned - 90.0).abs() < 3.0,
            "expected a quarter turn from {turned}, got {ring_turned}"
        );
        assert_eq!(host.ui_ctrl.director.preview_anchor, Some(dragged));

        // Draw list includes the placed gizmo label.
        let dl = host.build_overlay_draw_list(7, Some(&cam), 1920, 1080);
        assert!(
            dl.commands.iter().any(|cmd| matches!(
                cmd,
                OverlayCommand::Text { text, .. } if text.contains("PLACED (yaw")
            )),
            "expected placed preview gizmo label in overlay draw list"
        );

        // Press 'R' (0x52) to hand the scene back to where it stages by itself.
        assert!(host.handle_director_key(0x52, true, 1920, 1080, Some(&cam)));
        assert!(!host.ui_ctrl.director.has_preview_placement());
        assert_eq!(
            host.director_preview_layout(Some(&cam)).unwrap().placement,
            PreviewPlacement::Predicted
        );
    }

    #[test]
    fn director_actor_inside_the_move_disc_is_still_pickable() {
        let (mut host, _player, npc, _) = setup_host_with_actors();
        // Looking down at the pair from behind the player, as a raised third-person camera does.
        let cam = CameraProjection::from_pose(
            [1.2, -0.5, 3.2],
            [0.05, 0.80, -0.60],
            [0.0, 0.0, 1.0],
            60.0,
            1920,
            1080,
        );
        // A bystander standing right where the pair will be staged.
        let bystander = host.bridge.spawn_actor(
            300,
            TransformPod { position: [1.0, 3.9, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] },
            SkeletonMetrics::preset_average(),
            false,
        );
        assert!(host.toggle_stage_director());
        assert!(host.guarded_tick(2));
        let id_of = |host: &RuntimeHost<MockBridge>, handle: EntityHandle| {
            identity_from_actor(host.main_snapshot.actors.iter().find(|a| a.handle == handle).unwrap())
        };
        let (npc_id, bystander_id) = (id_of(&host, npc), id_of(&host, bystander));
        assert!(host.ui_ctrl.director.pick_partner(npc_id));
        assert!(host.handle_director_key(0x45, true, 1920, 1080, Some(&cam)));
        assert!(host.guarded_tick(3));
        let layout = host.director_preview_layout(Some(&cam)).expect("preview layout");
        assert_eq!(layout.placement, PreviewPlacement::Predicted);

        // The picked partner stands in the disc: at their feet the click belongs to the gizmo.
        pointer(&mut host, &cam, OverlayPointerKind::Move, [1.5, 4.0, 0.05]);
        assert_eq!(host.ui_ctrl.director.preview_gizmo_hover, PreviewGizmoHandle::Move);
        assert_eq!(host.ui_ctrl.director.hovered_world_actor, None);

        // The bystander is not in the cast yet, so the click picks them instead.
        pointer(&mut host, &cam, OverlayPointerKind::Move, [1.0, 3.9, 0.05]);
        assert_eq!(host.ui_ctrl.director.preview_gizmo_hover, PreviewGizmoHandle::None);
        assert_eq!(host.ui_ctrl.director.hovered_world_actor, Some(bystander_id));
        pointer(&mut host, &cam, OverlayPointerKind::LeftDown, [1.0, 3.9, 0.05]);
        assert!(!host.ui_ctrl.director.preview_dragging);
        assert!(host.ui_ctrl.director.picked_partners.contains(&bystander_id));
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

        // Verify canonical z_up_rh facing: yaw 0 faces -Y.
        // With the scene placed at (4.0, 6.0, 0.0) and yaw +90 deg (+PI/2 -> facing +X),
        // Role 0 stands at center - 0.5*sep * (+X) facing +X, and Role 1 at center + 0.5*sep * (+X) facing -X.
        host.ui_ctrl.director.place_preview([4.0, 6.0, 0.0], 90.0);
        let placement = host.director_stage_placement().expect("placement set");
        let (base_pos, base_yaw) = (placement.center, placement.yaw_rad);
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

        let previewed = host.director_preview_layout(Some(&cam)).expect("placed layout");
        assert_eq!(previewed.placement, PreviewPlacement::Placed);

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
        // Each actor stands on the root its hologram was drawn at.
        for (role, snap) in [(0, p_snap), (1, n_snap)] {
            let want = previewed.roles[role].root.position;
            let gap = (snap.root.position[0] - want[0]).hypot(snap.root.position[1] - want[1]);
            assert!(gap < 0.02, "role {role} staged {gap} m off its previewed root {want:?}");
        }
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
    /// Showcase tonic pack loaded through the production pack path: real clips, real posture
    /// keys, and its T-pose clips registered on the bridge exactly as a pack reload does.
    /// `shared` turns it into an imported shared-origin pair the way the body tests do.
    fn setup_host_with_showcase_pack(
        shared: bool,
    ) -> (RuntimeHost<MockBridge>, EntityHandle, EntityHandle, CameraProjection) {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care");
        let mut pack = backlot_stage::parse_manifest_toml(
            &std::fs::read_to_string(base.join("manifest.toml")).unwrap(),
        )
        .unwrap();
        if shared {
            let mask = pack.bone_masks.remove("full_body_locomotion").unwrap();
            pack.bone_masks.insert("shared_origin_full_body".into(), mask);
            let scene = &mut pack.scenes[0];
            scene.nodes[0].looping = false;
            scene.tags.push("shared_origin".into());
            scene.approach.pair_align_facing = false;
            for clip in &mut scene.nodes[0].clips {
                clip.anim_dict.clear();
                clip.anim_clip.clear();
                clip.bone_mask = "shared_origin_full_body".into();
            }
            pack.validate().unwrap();
        }
        let (mut host, player, npc, cam) = {
            let mut bridge = MockBridge::default();
            let mut spawn = |seed, position, is_player| {
                bridge.spawn_actor(
                    seed,
                    TransformPod { position, rotation: [0.0, 0.0, 0.0, 1.0] },
                    SkeletonMetrics::preset_average(),
                    is_player,
                )
            };
            let player = spawn(100, [0.0, 0.0, 0.0], true);
            let npc = spawn(200, [1.5, 4.0, 0.0], false);
            let cam = CameraProjection::from_pose(
                [0.0, -3.5, 1.6],
                [0.0, 1.0, -0.05],
                [0.0, 0.0, 1.0],
                60.0,
                1920,
                1080,
            );
            (RuntimeHost::new(bridge, std::slice::from_ref(&pack)), player, npc, cam)
        };
        let dirs: BTreeMap<String, std::path::PathBuf> =
            [(pack.pack.id.clone(), base)].into_iter().collect();
        host.apply_loaded_packs_with_dirs(std::slice::from_ref(&pack), &dirs, 0).unwrap();
        if shared {
            // One take instead of a loop, and a distinct origin for the target, so the two
            // tracks form a valid shared take.
            use backlot_stage::BclipFlags;
            let lib = host.bclip_library_mut();
            for binding in &pack.scenes[0].nodes[0].clips {
                let path = binding.bclip_path.as_deref().unwrap();
                let mut clip = (**lib.get(&format!("{}:{path}", pack.pack.id)).unwrap()).clone();
                clip.header.flags =
                    BclipFlags::from_bits_raw(clip.header.flags.bits() & !BclipFlags::LOOPING.bits());
                if binding.role == "target" {
                    let pelvis = clip.tracks.iter_mut().find(|t| t.bone_id == SKEL_PELVIS).unwrap();
                    for t in pelvis.translations.as_mut().unwrap() {
                        t[1] += 0.3;
                    }
                }
                lib.insert_for_pack(&pack.pack.id, path, std::sync::Arc::new(clip));
            }
        }
        assert!(host.guarded_tick(1));
        // Open the dock, pick the NPC, and show the SCENE tab so the preview is live.
        assert!(host.toggle_stage_director());
        assert!(host.guarded_tick(2));
        assert!(host.handle_director_key(0x0D, true, 1920, 1080, Some(&cam)));
        assert!(host.handle_director_key(0x45, true, 1920, 1080, Some(&cam)));
        assert!(host.guarded_tick(3));
        (host, player, npc, cam)
    }

    fn bone_pos(bones: &[(u16, TransformPod)], id: u16) -> [f32; 3] {
        bones.iter().find(|(b, _)| *b == id).expect("bone present").1.position
    }

    fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
        (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
    }

    fn live_actor(host: &RuntimeHost<MockBridge>, handle: EntityHandle) -> (TransformPod, Vec<(u16, TransformPod)>) {
        let actor = host.main_snapshot.actors.iter().find(|a| a.handle == handle).expect("actor live");
        (actor.root, host.main_snapshot.bones_for(actor).to_vec())
    }

    /// Tick a director-started scene until its node has run for `after_sec`, then return the
    /// node clock the live pose was sampled at.
    fn tick_until_playing(
        host: &mut RuntimeHost<MockBridge>,
        id: SceneInstanceId,
        after_sec: f32,
    ) -> f32 {
        for t in 4..=600 {
            assert!(host.guarded_tick(t));
            let active = host.runner.active_scene(id).expect("scene still playing");
            if active.node_total_elapsed_sec >= after_sec {
                return active.node_elapsed_sec;
            }
        }
        panic!("scene never reached {after_sec} s of playback");
    }

    /// Largest distance between the previewed and the live bone over `ids`.
    fn worst_bone_gap(preview: &[(u16, TransformPod)], live: &[(u16, TransformPod)], ids: &[u16]) -> f32 {
        ids.iter()
            .map(|&id| dist(bone_pos(preview, id), bone_pos(live, id)))
            .fold(0.0, f32::max)
    }

    const BODY: [u16; 5] = [SKEL_PELVIS, SKEL_SPINE3, SKEL_HEAD, SKEL_L_HAND, SKEL_R_HAND];
    const FEET: [u16; 2] = [SKEL_L_FOOT, SKEL_R_FOOT];

    #[test]
    fn director_preview_stands_and_poses_where_the_scene_really_plays() {
        let (mut host, player, npc, cam) = setup_host_with_showcase_pack(false);
        let layout = host.director_preview_layout(Some(&cam)).expect("preview layout");
        assert_eq!(layout.placement, PreviewPlacement::Predicted);

        // The clip's pelvis track is a displacement from rest, so the hologram stands on the
        // ground. Read as an absolute height it would be buried to the hips.
        for role in 0..2 {
            let bones = host
                .with_director_scene_preview(&layout, |p| p.role_bones(&layout.roles, role, 0.0))
                .unwrap();
            let ground = layout.roles[role].root.position[2];
            assert!(bone_pos(&bones, SKEL_PELVIS)[2] - ground > 0.5, "role {role} pelvis is buried");
            for foot in FEET {
                let z = bone_pos(&bones, foot)[2] - ground;
                assert!((-0.02..0.15).contains(&z), "role {role} foot {z} m off the ground");
            }
        }
        // The bottle shows in the hand that holds it, and only there.
        let props = host
            .with_director_scene_preview(&layout, |p| [p.held_prop(0, 1.0), p.held_prop(1, 1.0)])
            .unwrap();
        assert_eq!(props[0].map(|(bone, _)| bone), Some(SKEL_R_HAND));
        assert_eq!(props[1], None);

        let id = host.director_start_scene(layout.scene_hash).expect("scene starts");
        let clock = tick_until_playing(&mut host, id, 1.5);
        for (role, handle) in [(0, player), (1, npc)] {
            // Where: the pair ends up on the previewed roots, facing the previewed way.
            let (root, live) = live_actor(&host, handle);
            let want = layout.roles[role].root;
            assert!(dist(root.position, want.position) < 0.01, "role {role} staged off its preview");
            let yaw_gap = (root_yaw_rad(root.rotation) - root_yaw_rad(want.rotation)).to_degrees();
            let yaw_gap = (yaw_gap + 180.0).rem_euclid(360.0) - 180.0;
            assert!(yaw_gap.abs() < 1.0, "role {role} faces {yaw_gap} deg off its preview");

            // How: same clip time, same pose. The initiator's right hand is the one limb the
            // contact solver moves after the clip (it carries the bottle to the mouth), which
            // the preview does not run, so it is only held to a loose bound.
            let bones = host
                .with_director_scene_preview(&layout, |p| p.role_bones(&layout.roles, role, clock))
                .unwrap();
            let body = if role == 0 { &BODY[..4] } else { &BODY[..] };
            assert!(worst_bone_gap(&bones, &live, body) < 0.015, "role {role} body pose drifted");
            assert!(worst_bone_gap(&bones, &live, &FEET) < 0.03, "role {role} feet drifted");
            assert!(worst_bone_gap(&bones, &live, &[SKEL_R_HAND]) < 0.25);
        }
    }

    #[test]
    fn director_imported_pair_preview_is_locked_to_where_it_plays() {
        let (mut host, player, npc, cam) = setup_host_with_showcase_pack(true);
        let layout = host.director_preview_layout(Some(&cam)).expect("preview layout");
        assert_eq!(layout.placement, PreviewPlacement::Locked);

        // The runner never moves an imported pair, so the director does not offer to: G, a drag
        // from inside the ring and the turn keys all leave it alone and say why.
        pointer(&mut host, &cam, OverlayPointerKind::Move, [2.6, 5.0, 0.0]);
        assert!(host.handle_director_key(0x47, true, 1920, 1080, Some(&cam)));
        assert!(!host.ui_ctrl.director.has_preview_placement());
        assert!(host.ui_ctrl.director.status_banner.contains("Imported pair"));
        pointer(&mut host, &cam, OverlayPointerKind::LeftDown, layout.center);
        assert!(!host.ui_ctrl.director.preview_dragging);
        pointer(&mut host, &cam, OverlayPointerKind::LeftUp, layout.center);
        assert!(host.handle_director_key(0xDD, true, 1920, 1080, Some(&cam)));
        assert!(!host.ui_ctrl.director.has_preview_placement());
        let dl = host.build_overlay_draw_list(3, Some(&cam), 1920, 1080);
        assert!(dl.commands.iter().any(|cmd| matches!(
            cmd,
            OverlayCommand::Text { text, .. } if text.contains("IMPORTED PAIR")
        )));

        // A placement left over from another scene is not handed to the runner either.
        host.ui_ctrl.director.place_preview([4.0, 6.0, 0.0], 90.0);
        assert_eq!(
            host.director_preview_layout(Some(&cam)).unwrap().roles[1].root,
            layout.roles[1].root
        );
        let id = host.director_start_scene(layout.scene_hash).expect("scene starts");
        let clock = tick_until_playing(&mut host, id, 1.5);
        for (role, handle) in [(0, player), (1, npc)] {
            let (root, live) = live_actor(&host, handle);
            let want = layout.roles[role].root;
            assert!(dist(root.position, want.position) < 0.01, "role {role} staged off its preview");
            let bones = host
                .with_director_scene_preview(&layout, |p| p.role_bones(&layout.roles, role, clock))
                .unwrap();
            assert!(worst_bone_gap(&bones, &live, &BODY) < 0.015, "role {role} body pose drifted");
            assert!(worst_bone_gap(&bones, &live, &FEET) < 0.03, "role {role} feet drifted");
        }
    }

    #[test]
    fn director_placed_scene_follows_the_ground_under_it() {
        let (mut host, _player, _npc, cam) = setup_host_with_actors();
        assert!(host.toggle_stage_director());
        assert!(host.guarded_tick(2));
        assert!(host.handle_director_key(0x0D, true, 1920, 1080, Some(&cam)));
        assert!(host.handle_director_key(0x45, true, 1920, 1080, Some(&cam)));
        assert!(host.guarded_tick(3));

        // Ground rising 10 deg toward +X: 2 m out it is 0.35 m above where the player stands.
        host.bridge.set_terrain_slope_deg(10.0);
        pointer(&mut host, &cam, OverlayPointerKind::Move, [2.0, 4.5, 0.0]);
        assert!(host.handle_director_key(0x47, true, 1920, 1080, Some(&cam)));
        let flat = host.ui_ctrl.director.preview_anchor.expect("placed");
        assert!(flat[2].abs() < 1e-3, "the cursor plane is flat until the ground is probed");
        assert!(host.guarded_tick(4));
        let on_slope = host.ui_ctrl.director.preview_anchor.expect("placed");
        let expected = host.bridge.terrain_height_at(on_slope[0], on_slope[1]);
        assert!(expected > 0.3);
        assert!((on_slope[2] - expected).abs() < 0.01, "anchor z {} vs ground {expected}", on_slope[2]);
        assert_eq!(host.director_stage_placement().unwrap().center, on_slope);

        // A scene that did not move is not probed again; one that did is.
        host.bridge.set_terrain_slope_deg(0.0);
        assert!(host.guarded_tick(5));
        assert_eq!(host.ui_ctrl.director.preview_anchor, Some(on_slope));
        host.ui_ctrl.director.preview_anchor = Some([on_slope[0] + 0.5, on_slope[1], on_slope[2]]);
        assert!(host.guarded_tick(6));
        assert!(host.ui_ctrl.director.preview_anchor.unwrap()[2].abs() < 0.01);

        // Safe mode makes no bridge calls at all.
        host.safe_mode_active = true;
        host.bridge.set_terrain_slope_deg(10.0);
        host.ui_ctrl.director.preview_anchor = Some([1.0, 3.0, 0.0]);
        host.probe_director_placement_ground();
        assert_eq!(host.ui_ctrl.director.preview_anchor, Some([1.0, 3.0, 0.0]));
    }

    #[test]
    fn director_scene_row_double_click_is_timed_in_seconds_and_nearby_rows_say_why() {
        let (mut host, _player, npc, cam) = setup_host_with_actors();
        assert!(host.toggle_stage_director());
        assert!(host.guarded_tick(2));

        // A partner who cannot be staged says why on its row instead of a scene count.
        let busy = ActorStateFlags::IN_COMBAT;
        let flags = host.main_snapshot.actors.iter().find(|a| a.handle == npc).unwrap().flags;
        assert!(host.bridge.set_actor_flags(npc, flags | busy));
        assert!(host.guarded_tick(3));
        let hint = |host: &RuntimeHost<MockBridge>| {
            let views = &host.ui_ctrl.director.nearby_actors;
            let view = views.iter().find(|v| v.identity.handle_raw == npc.raw).expect("npc listed");
            view.status_hint.clone()
        };
        assert_eq!(hint(&host), "COMBAT");
        let dl = host.build_overlay_draw_list(3, Some(&cam), 1920, 1080);
        assert!(dl.commands.iter().any(|cmd| matches!(
            cmd,
            OverlayCommand::Text { text, .. } if text.contains("[COMBAT]")
        )));
        assert!(host.bridge.set_actor_flags(npc, flags));
        assert!(host.guarded_tick(4));
        assert_eq!(hint(&host), "");

        // Pick the NPC and open the SCENE tab.
        assert!(host.handle_director_key(0x0D, true, 1920, 1080, Some(&cam)));
        assert!(host.handle_director_key(0x45, true, 1920, 1080, Some(&cam)));
        assert!(host.guarded_tick(5));
        let lay = StageDirectorLayout::compute(1920, 1080, 0);
        let (x, y) = (lay.list_area.x + 24.0, lay.list_area.y + lay.row_h * 0.5);
        let click = |host: &mut RuntimeHost<MockBridge>| {
            assert!(host.handle_director_pointer(
                OverlayPointerEvent::new(OverlayPointerKind::LeftDown, x as i16, y as i16, 0),
                1920,
                1080,
                Some(&cam)
            ));
        };

        // Two clicks 0.5 s apart are two selections, however many ticks that was.
        click(&mut host);
        for t in 6..36 {
            assert!(host.guarded_tick(t));
        }
        click(&mut host);
        assert!(host.guarded_tick(36));
        assert_eq!(host.runner.active_count(), 0);

        // The second of those and a third 0.1 s later are a double click: the scene starts.
        for t in 37..42 {
            assert!(host.guarded_tick(t));
        }
        click(&mut host);
        assert!(host.guarded_tick(42));
        assert_eq!(host.runner.active_count(), 1);
    }
}
