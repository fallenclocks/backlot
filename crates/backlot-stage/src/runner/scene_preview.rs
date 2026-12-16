//! Headless placement preview: where `SceneRunner` will stage a scene and how each role is posed
//! there, without taking a lease or emitting a command.
//!
//! A clip sample is not a pose. Before a layer reaches the bridge the runner filters it by bone
//! mask, scales the pelvis track to the actor and, for an imported shared-origin pair, fits and
//! localizes both pelvis tracks. The engine then reads a canonical pelvis translation as a
//! displacement from the rest height, composes it over the node's posture and grounds standing
//! feet. A preview that evaluates raw samples with open-loop FK skips every one of those steps,
//! so the helpers here run the same clip processing and hand the layers to the offline pose stack.

use std::sync::Arc;

use backlot_bridge::bones::{resolve_bone_id, SKEL_PELVIS, SKEL_R_HAND};
use backlot_bridge::{BonePoseOverride, EntityHandle, SkeletonMetrics, TransformPod};
use glam::{Quat, Vec3};

use super::{canonical_posture, PairReference, SceneRunner, StagePlacementOverride};
use crate::bclip::{
    filter_pose_overrides_by_mask, resolve_bone_mask, retarget_tpose_overrides_to_default_biped,
    scale_pelvis_translation_for_metrics, Bclip, BclipFlags, BclipLibrary,
};
use crate::manifest::{
    BoneMaskMode, ClipSpec, KeyframeKind, NodeSpec, PostureState, SceneSpec,
};
use crate::pose_eval::{
    evaluate_pose_layer_stack_into, evaluate_shared_origin_stack_into, FacialArbitrationState,
    PoseEvalScratch, PoseLayerStackInput, PoseOverrideLayer,
};
use crate::snapshot::ManifestSnapshot;

/// Whether `SceneRunner` applies a [`StagePlacementOverride`] to `spec`.
///
/// An imported shared-origin pair never does: it owns one checked approach segment and plays
/// anchored where the partner stands, so a placement tool must not offer to move it.
pub fn scene_honors_stage_placement(spec: &SceneSpec) -> bool {
    !spec.shared_origin()
}

/// Unit approach axis from the mover to the partner in the ground plane, falling back to the
/// mover's own `-Y` forward when both stand on the same spot (as `plan_pair_align` does).
fn approach_axis(init: TransformPod, targ: TransformPod) -> (f32, f32) {
    let dx = targ.position[0] - init.position[0];
    let dy = targ.position[1] - init.position[1];
    let dist = dx.hypot(dy);
    if dist.is_finite() && dist > 0.05 {
        return (dx / dist, dy / dist);
    }
    let fwd = init.rotation_quat() * Vec3::NEG_Y;
    let len = fwd.x.hypot(fwd.y);
    if len.is_finite() && len > 1e-4 {
        (fwd.x / len, fwd.y / len)
    } else {
        (0.0, -1.0)
    }
}

fn yaw_root(position: [f32; 3], yaw_rad: f32) -> TransformPod {
    TransformPod::from_glam(Vec3::from_array(position), Quat::from_rotation_z(yaw_rad).normalize())
}

/// Roots of an unplaced pair on open ground, in role order: the partner (`roles[1]`) stays where
/// it stands and the mover (`roles[0]`) closes to `sep_m` along the line between them, both turned
/// to face each other. Without `pair_align_facing` the runner leaves the partner's heading alone.
pub fn preview_unplaced_pair_roots(
    spec: &SceneSpec,
    init: TransformPod,
    targ: TransformPod,
    sep_m: f32,
) -> [TransformPod; 2] {
    let (ux, uy) = approach_axis(init, targ);
    // Canonical `-Y` forward heading: `R_z(yaw) * (0, -1, 0) = (sin(yaw), -cos(yaw), 0)`.
    let init_yaw = ux.atan2(-uy);
    let init_root = yaw_root(
        [
            targ.position[0] - ux * sep_m,
            targ.position[1] - uy * sep_m,
            init.position[2],
        ],
        init_yaw,
    );
    let targ_root = if spec.approach.pair_align_facing {
        yaw_root(targ.position, init_yaw + std::f32::consts::PI)
    } else {
        targ
    };
    [init_root, targ_root]
}

/// Roots of an explicitly placed pair, in role order: both actors stand symmetric about
/// `place.center` along `place.yaw_rad`, the mover facing along it and the partner facing back.
pub fn preview_placed_pair_roots(place: StagePlacementOverride, sep_m: f32) -> [TransformPod; 2] {
    let fwd = Quat::from_rotation_z(place.yaw_rad) * Vec3::NEG_Y;
    let half = 0.5 * sep_m;
    [
        yaw_root(
            [
                place.center[0] - fwd.x * half,
                place.center[1] - fwd.y * half,
                place.center[2],
            ],
            place.yaw_rad,
        ),
        yaw_root(
            [
                place.center[0] + fwd.x * half,
                place.center[1] + fwd.y * half,
                place.center[2],
            ],
            place.yaw_rad + std::f32::consts::PI,
        ),
    ]
}

/// Rotate an imported pair's authored pelvis baseline onto the approach axis `(ux, uy)`, anchored
/// at the partner: returns the mover's destination and both headings.
pub(super) fn shared_origin_layout(
    references: [PairReference; 2],
    axis: (f32, f32),
    targ_pos: Vec3,
) -> (Vec3, Quat, Quat) {
    let [a, b] = references;
    let baseline = b.xy - a.xy;
    let common = Quat::from_rotation_z(axis.1.atan2(axis.0) - baseline.y.atan2(baseline.x));
    (
        targ_pos - common * baseline,
        (common * a.heading).normalize(),
        (common * b.heading).normalize(),
    )
}

/// Both pinned takes and pelvis references of an imported shared-origin pair, in role order.
#[derive(Debug, Clone)]
pub struct SharedOriginPreview {
    references: [PairReference; 2],
    clips: [Arc<Bclip>; 2],
}

impl SharedOriginPreview {
    /// `None` when `spec` is not a shared-origin scene or the runner would reject its clips.
    pub fn prepare(lib: &BclipLibrary, pack_id: &str, spec: &SceneSpec) -> Option<Self> {
        if !spec.shared_origin() {
            return None;
        }
        let node = entry_node(spec)?;
        let pair = PairReference::pair(lib, pack_id, spec, node)?;
        // `SharedPair::clips` follows node clip order; references already follow role order.
        let [(_, first), (_, second)] = pair.clips;
        let clips = if node.clips.first()?.role == spec.roles.first()?.slot {
            [first, second]
        } else {
            [second, first]
        };
        Some(Self {
            references: pair.references,
            clips,
        })
    }

    /// Authored distance between both pelvis references.
    pub fn separation_m(&self) -> f32 {
        self.references[0].xy.distance(self.references[1].xy)
    }

    /// Roots in role order for a pair that starts from where both actors stand now: the partner
    /// keeps its position and the mover is placed on the authored baseline, as the runner does.
    pub fn roots_at_partner(&self, init: TransformPod, targ: TransformPod) -> [TransformPod; 2] {
        let targ_pos = targ.position_vec3();
        let (init_dest, init_rot, targ_rot) =
            shared_origin_layout(self.references, approach_axis(init, targ), targ_pos);
        [
            TransformPod::from_glam(init_dest, init_rot),
            TransformPod::from_glam(targ_pos, targ_rot),
        ]
    }

    /// Roots in role order centered on `center` along `yaw_rad`, for browsing without a live cast.
    pub fn roots_centered(&self, center: [f32; 3], yaw_rad: f32) -> [TransformPod; 2] {
        let fwd = Quat::from_rotation_z(yaw_rad) * Vec3::NEG_Y;
        let half = 0.5 * self.separation_m();
        let targ_pos = Vec3::new(center[0] + fwd.x * half, center[1] + fwd.y * half, center[2]);
        let (init_dest, init_rot, targ_rot) =
            shared_origin_layout(self.references, (fwd.x, fwd.y), targ_pos);
        [
            TransformPod::from_glam(init_dest, init_rot),
            TransformPod::from_glam(targ_pos, targ_rot),
        ]
    }

    /// One role's layer at clip time `time_sec`, fitted against the partner and localized to the
    /// actor root exactly as `emit_node_bclip_overrides` does before the layer leaves the runner.
    fn sample(
        &self,
        role_index: usize,
        metrics: [SkeletonMetrics; 2],
        standing: bool,
        time_sec: f32,
    ) -> Vec<BonePoseOverride> {
        let other = 1 - role_index;
        let clip = self.clips[role_index].as_ref();
        let actor = |index: usize| crate::shared_fit::Actor {
            clip: self.clips[index].as_ref(),
            metrics: metrics[index],
            origin: self.references[index].xy,
        };
        let mut poses = clip.sample_with_looping(time_sec, false).bone_poses;
        let _ = crate::shared_fit::fit(&mut poses, actor(role_index), actor(other), time_sec, false);
        self.references[role_index].localize(&mut poses);
        if standing {
            crate::shared_fit::clear_floor(&mut poses, metrics[role_index]);
        }
        poses
    }
}

fn entry_node(spec: &SceneSpec) -> Option<&NodeSpec> {
    spec.nodes
        .iter()
        .find(|n| n.id == spec.entry_node)
        .or_else(|| spec.nodes.first())
}

/// Resolve a node clip binding the way the runner does (`bclip_path`, pack-scoped first), then
/// fall back to a loose clip keyed by its animation name so community packs still preview.
fn resolve_clip<'a>(lib: &'a BclipLibrary, pack_id: &str, clip: &ClipSpec) -> Option<&'a Bclip> {
    let scoped = |key: &str| {
        lib.get_for_pack(Some(pack_id), key)
            .or_else(|| lib.resolve(key).map(|(_, clip)| clip))
    };
    clip.bclip_path
        .as_deref()
        .and_then(scoped)
        .or_else(|| (!clip.anim_clip.is_empty()).then(|| scoped(&clip.anim_clip)).flatten())
        .map(Arc::as_ref)
}

/// One role of a previewed scene: where its root stands and which body it is retargeted to.
#[derive(Debug, Clone, Copy)]
pub struct PreviewRole {
    pub root: TransformPod,
    pub skel: SkeletonMetrics,
}

/// Everything a preview needs to pose the roles of one scene.
#[derive(Debug, Clone, Copy)]
pub struct ScenePreview<'a> {
    pub snapshot: &'a ManifestSnapshot,
    pub pack_id: &'a str,
    pub lib: &'a BclipLibrary,
    pub spec: &'a SceneSpec,
    /// The prepared takes of an imported pair; `None` evaluates the role's clips as plain layers.
    pub shared: Option<&'a SharedOriginPreview>,
}

impl ScenePreview<'_> {
    /// Time within the entry node for a preview clock that loops over it.
    fn node_elapsed(node: &NodeSpec, time_sec: f32) -> f32 {
        if node.duration_sec.is_finite() && node.duration_sec > 0.05 && time_sec.is_finite() {
            time_sec.rem_euclid(node.duration_sec)
        } else {
            0.0
        }
    }

    /// Bone and bone-local offset of the prop role `role_index` holds at `time_sec`, from the
    /// entry node's `prop_attach` keyframes (the latest one at or before that time decides).
    pub fn held_prop(&self, role_index: usize, time_sec: f32) -> Option<(u16, [f32; 3])> {
        let slot = self.spec.roles.get(role_index)?.slot.as_str();
        let node = entry_node(self.spec)?;
        let elapsed = Self::node_elapsed(node, time_sec);
        let latest = node
            .keyframes
            .iter()
            .filter(|kf| {
                kf.kind == KeyframeKind::PropAttach
                    && kf.role == slot
                    && kf.time_sec.is_finite()
                    && kf.time_sec <= elapsed + 1e-3
            })
            .max_by(|a, b| a.time_sec.total_cmp(&b.time_sec))?;
        let detach = latest.params.get("detach").and_then(|v| v.as_bool()).unwrap_or(false);
        let named = latest.params.get("prop").and_then(|v| v.as_str()).is_some_and(|p| !p.is_empty());
        if detach || !named {
            return None;
        }
        let bone_id = latest
            .params
            .get("bone")
            .and_then(|v| v.as_str())
            .filter(|b| !b.trim().is_empty())
            .map_or(SKEL_R_HAND, resolve_bone_id);
        let offset = SceneRunner::param_vec3(&latest.params, "offset").unwrap_or([
            SceneRunner::param_f32(&latest.params, "offset_x", 0.0),
            SceneRunner::param_f32(&latest.params, "offset_y", 0.0),
            SceneRunner::param_f32(&latest.params, "offset_z", 0.0),
        ]);
        Some((bone_id, if offset.iter().all(|v| v.is_finite()) { offset } else { [0.0; 3] }))
    }

    /// World-space bones of role `role_index` of the entry node at `time_sec` (looped over the
    /// node), as the offline pose stack composes them. `roles` lists every previewed role in
    /// role order.
    pub fn role_bones(
        &self,
        roles: &[PreviewRole],
        role_index: usize,
        time_sec: f32,
    ) -> Vec<(u16, TransformPod)> {
        let Self {
            snapshot,
            pack_id,
            lib,
            spec,
            shared,
        } = *self;
        let Some(own) = roles.get(role_index).copied() else {
            return Vec::new();
        };
        let slot = spec.roles.get(role_index).map_or("", |r| r.slot.as_str());
        let node = entry_node(spec);
        let elapsed = node.map_or(0.0, |n| Self::node_elapsed(n, time_sec));
        let posture = node.map_or(PostureState::Standing, |n| canonical_posture(n, slot, elapsed));

        let mut base_layers: Vec<PoseOverrideLayer> = Vec::new();
        let mut additive_layers: Vec<PoseOverrideLayer> = Vec::new();
        let shared_pair = shared.filter(|_| role_index < 2 && roles.len() >= 2);
        if let (Some(pair), Some(node)) = (shared_pair, node) {
            let rate = node.clips.first().map_or(1.0, |c| c.rate);
            let standing = node.posture_for_role(slot) == Some(PostureState::Standing);
            base_layers.push(PoseOverrideLayer {
                additive: false,
                weight: 1.0,
                overrides: pair.sample(
                    role_index,
                    [roles[0].skel, roles[1].skel],
                    standing,
                    elapsed * rate,
                ),
            });
        } else if let Some(node) = node {
            for clip in node.clips.iter().filter(|c| c.role == slot) {
                let Some(bclip) = resolve_clip(lib, pack_id, clip) else {
                    continue;
                };
                let rate = if clip.rate.is_finite() && clip.rate > 0.0 { clip.rate } else { 1.0 };
                let looping = node.looping && bclip.header.flags.contains(BclipFlags::LOOPING);
                let mut poses = bclip.sample_with_looping(elapsed * rate, looping).bone_poses;
                if let Some(src_mm) = bclip.header.source_pelvis_height_mm() {
                    for ov in poses.iter_mut().filter(|ov| ov.bone_id == SKEL_PELVIS) {
                        if let Some(t) = ov.local_translation.as_mut() {
                            *t = scale_pelvis_translation_for_metrics(
                                *t,
                                Some(src_mm),
                                own.skel.pelvis_height_mm,
                            );
                        }
                    }
                }
                let mask = resolve_bone_mask(snapshot, Some(pack_id), &clip.bone_mask);
                let mut overrides = filter_pose_overrides_by_mask(poses, mask);
                let additive = bclip.header.flags.contains(BclipFlags::ADDITIVE)
                    || mask.is_some_and(|m| m.mode == BoneMaskMode::Additive);
                if !additive && bclip.header.flags.contains(BclipFlags::TPOSE_REFERENCE) {
                    retarget_tpose_overrides_to_default_biped(own.skel, &mut overrides);
                }
                if overrides.is_empty() {
                    continue;
                }
                let layer = PoseOverrideLayer {
                    additive,
                    weight: 1.0,
                    overrides,
                };
                if additive {
                    additive_layers.push(layer);
                } else {
                    base_layers.push(layer);
                }
            }
        }

        let input = PoseLayerStackInput {
            role: slot,
            actor: EntityHandle::INVALID,
            root: own.root,
            skel: own.skel,
            posture,
            base_layers: &base_layers,
            pre_expr_ik_layer: None,
            additive_layers: &additive_layers,
            pelvis_offset_m: [0.0; 3],
            ik_pins: &[],
            effectors: &[],
            reactive_layers: &[],
            facial_state: FacialArbitrationState::default(),
            facial_layers: &[],
        };
        let mut scratch = PoseEvalScratch::default();
        let pose = if shared_pair.is_some() {
            evaluate_shared_origin_stack_into(&mut scratch, &input)
        } else {
            evaluate_pose_layer_stack_into(&mut scratch, &input)
        };
        pose.bones
    }
}
