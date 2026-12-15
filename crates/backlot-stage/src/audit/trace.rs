use super::*;
use crate::contact_diagnostics::{
    Channel, ContactRow, Goal, Observation, Source, SupportRow, Trace,
};
use backlot_bridge::{limb_chain_bone_ids, SceneInstanceId};

impl Trace {
    pub(super) fn record_entry(
        &mut self,
        tick: TickId,
        stage: &str,
        a: &ActorBodyVolume,
        b: &ActorBodyVolume,
    ) {
        for (own, partner) in [(a, b), (b, a)] {
            let arms = [own.l_forearm, own.l_hand, own.r_forearm, own.r_hand];
            let torso = partner.ellipsoids();
            self.entry_stages.push(crate::contact_diagnostics::EntryStage {
                tick,
                stage: stage.into(),
                role: own.role.clone(),
                radii_mm: arms.map(|c| c.radius * 1000.0),
                torso_radii_mm: torso.map(|(_, e)| e.radii.map(|r| r * 1000.0)),
                gaps_mm: arms.map(|c| torso.map(|(_, e)| {
                    crate::body_proxy::capsule_vs_ellipsoid(&c, e).signed_distance_m * 1000.0
                })),
            });
        }
    }

    /// Capture against the final FK result, including additive corrections.
    /// The mock pre-command skeleton is kept separate from the reconstructed feet.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record(
        &mut self,
        scene_id: SceneInstanceId,
        node: &str,
        tick: TickId,
        runner: &SceneRunner,
        pose: &ActorRigPose,
        input: &PoseLayerStackInput<'_>,
        world: &WorldSnapshot,
        stage1: bool,
    ) {
        let actor = pose.actor;
        let frame = |bone| pose.bones.iter().find(|(b, _)| *b == bone).map(|(_, f)| *f);
        let feet = [SKEL_L_FOOT, SKEL_R_FOOT];
        self.supports.push(SupportRow {
            tick,
            node: node.into(),
            role: pose.role.clone(),
            pelvis_offset_m: pose.pelvis_offset_m,
            base_weights: input.base_layers.iter().map(|l| l.weight).collect(),
            underlay_feet_m: feet.map(|b| {
                world
                    .actors
                    .iter()
                    .find(|a| a.handle == actor)
                    .and_then(|a| world.pre_ik_bones_for(a).iter().find(|(id, _)| *id == b))
                    .map(|(_, tf)| tf.position)
            }),
            leg_weights: feet.map(|b| {
                input.pre_expr_ik_layer.and_then(|l| {
                    l.overrides
                        .iter()
                        .find(|o| o.bone_id == b)
                        .map(|o| o.weight * l.weight)
                })
            }),
            composed_feet_m: feet.map(|b| frame(b).map(|f| f.position)),
        });
        let mut add = |channel: Channel,
                       bone: u16,
                       target_m: [f32; 3],
                       offset_m: [f32; 3],
                       weight: f32,
                       unreachable: bool| {
            let mut g = Goal {
                actor,
                tick,
                target_m,
                offset_m,
                weight,
                requested_gap_mm: 0.,
                unreachable,
            };
            let solver = if stage1 && matches!(bone, SKEL_L_HAND | SKEL_R_HAND) {
                runner
                    .arm_diagnostic(scene_id, actor, tick, bone == SKEL_L_HAND)
                    .filter(|arm| {
                        arm.target_world_m == target_m && arm.source_offset_local_m == offset_m
                    })
            } else {
                None
            };
            g.unreachable |= solver.is_some_and(|a| a.reach_excess_mm > 0.0);
            let measurement = g.measure(
                Source::OfflineFk,
                frame(bone).map(|frame| Observation { actor, tick, frame }),
            );
            self.contacts.push(ContactRow {
                tick,
                node: node.into(),
                role: pose.role.clone(),
                actor,
                channel,
                bone,
                weight,
                target_world_m: target_m,
                source_offset_local_m: offset_m,
                measurement,
                solver,
            });
        };
        for &(limb, target, _, weight) in input.ik_pins {
            let bone = limb_chain_bone_ids(limb).2;
            // An active effector takes priority over a pin on the same chain.
            if input.effectors.iter().any(|e| e.source_bone_id == bone) {
                continue;
            }
            let unreachable = pose
                .ik_pins_applied
                .iter()
                .any(|p| p.limb == limb && p.hyperextension_clamped);
            add(Channel::Pin, bone, target, [0.; 3], weight, unreachable);
        }
        for e in input.effectors {
            add(
                Channel::Effector,
                e.source_bone_id,
                e.target_world.to_array(),
                e.source_offset_local.to_array(),
                e.position_weight,
                false,
            );
        }
    }
}
