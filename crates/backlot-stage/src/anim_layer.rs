use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{
    hash_canonical_str, joaat, ActorSnapshot, ActorStateFlags, EntityHandle, InternedId,
    SceneCommand, WearableFlags, WorldSnapshot,
};

use crate::{
    bclip::{
        compute_clip_blend_weight, filter_pose_overrides_by_mask, resolve_bone_mask, BclipFlags,
        BclipLibrary,
    },
    distribution::{evaluate_actor_distributions, parse_actor_flag, EffectiveEntityTags},
    manifest::{AnimLayerSlot, AnimLayerSpec, BoneMaskMode, LayerConditionNode},
    runner::SceneRunner,
    snapshot::ManifestSnapshot,
    ActorContextView, CoreMeter,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionTraceNode {
    pub op: String,
    pub detail: String,
    pub passed: bool,
    pub children: Vec<ConditionTraceNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerCandidateTrace {
    pub pack_id: String,
    pub layer_id: String,
    pub slot: AnimLayerSlot,
    pub priority: u8,
    pub matched: bool,
    pub selected: bool,
    pub condition_trace: ConditionTraceNode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorLayerEvalTrace {
    pub actor: EntityHandle,
    pub yielded_to_scene: bool,
    pub active_layers: BTreeMap<AnimLayerSlot, (String, String)>,
    pub candidates: Vec<LayerCandidateTrace>,
}

#[derive(Debug, Clone)]
struct ActiveLayerState {
    pack_id: String,
    layer_id: String,
    bone_mask_hash: InternedId,
    blend_out_sec: f32,
    elapsed_sec: f32,
    bclip_hash: Option<InternedId>,
    has_native_clip: bool,
}

/// Evaluates OAR-style `[[anim_layers]]` every tick for actors not currently inside a `SceneRunner`
/// scene, producing a live `ActorLayerEvalTrace` for diagnostics ("why didn't my animation play?").
#[derive(Debug, Default)]
pub struct ConditionalLayerRunner {
    active: BTreeMap<(EntityHandle, AnimLayerSlot), ActiveLayerState>,
    traces: BTreeMap<EntityHandle, ActorLayerEvalTrace>,
    effective_tags: BTreeMap<EntityHandle, EffectiveEntityTags>,
}

impl ConditionalLayerRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_layer_count(&self) -> usize {
        self.active.len()
    }

    pub fn trace_for_actor(&self, actor: EntityHandle) -> Option<&ActorLayerEvalTrace> {
        self.traces.get(&actor)
    }

    pub fn tags_for_actor(&self, actor: EntityHandle) -> Option<&EffectiveEntityTags> {
        self.effective_tags.get(&actor)
    }

    pub fn tick(
        &mut self,
        world: &WorldSnapshot,
        snapshot: &ManifestSnapshot,
        ctx: &dyn ActorContextView,
        runner: &SceneRunner,
        clips: Option<&BclipLibrary>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let empty = BTreeSet::new();
        self.tick_with_exclusions(world, snapshot, ctx, runner, &empty, clips, out_cmds);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tick_with_exclusions(
        &mut self,
        world: &WorldSnapshot,
        snapshot: &ManifestSnapshot,
        ctx: &dyn ActorContextView,
        runner: &SceneRunner,
        excluded_actors: &BTreeSet<EntityHandle>,
        clips: Option<&BclipLibrary>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let present_actors: BTreeSet<EntityHandle> =
            world.actors.iter().map(|a| a.handle).collect();

        // Tear down layers for despawned actors.
        let stale_keys: Vec<(EntityHandle, AnimLayerSlot)> = self
            .active
            .keys()
            .filter(|(a, _)| !present_actors.contains(a))
            .copied()
            .collect();
        for key in stale_keys {
            if let Some(old) = self.active.remove(&key) {
                emit_teardown(key.0, &old, out_cmds);
            }
            self.traces.remove(&key.0);
            self.effective_tags.remove(&key.0);
        }

        let dt = if world.delta_sec.is_finite() && world.delta_sec > 0.0 {
            world.delta_sec
        } else {
            0.0
        };

        for actor in &world.actors {
            let eff_tags = evaluate_actor_distributions(snapshot, world, actor);
            let in_scene =
                runner.is_actor_in_scene(actor.handle) || excluded_actors.contains(&actor.handle);
            let dead = actor.flags.contains(ActorStateFlags::DEAD);

            if in_scene || dead {
                let drop_keys: Vec<(EntityHandle, AnimLayerSlot)> = self
                    .active
                    .keys()
                    .filter(|(a, _)| *a == actor.handle)
                    .copied()
                    .collect();
                for key in drop_keys {
                    if let Some(old) = self.active.remove(&key) {
                        emit_teardown(actor.handle, &old, out_cmds);
                    }
                }
                self.effective_tags.insert(actor.handle, eff_tags);
                self.traces.insert(
                    actor.handle,
                    ActorLayerEvalTrace {
                        actor: actor.handle,
                        yielded_to_scene: in_scene,
                        active_layers: BTreeMap::new(),
                        candidates: Vec::new(),
                    },
                );
                continue;
            }

            let mut selected_by_slot: BTreeMap<AnimLayerSlot, (&str, &AnimLayerSpec)> =
                BTreeMap::new();
            let mut candidates = Vec::with_capacity(snapshot.anim_layers.len());

            for (pack_id, layer) in &snapshot.anim_layers {
                let cond_trace =
                    eval_condition_node(&layer.condition, world, actor, &eff_tags, ctx);
                let matched = cond_trace.passed;
                let mut selected = false;
                if matched && !selected_by_slot.contains_key(&layer.slot) {
                    selected_by_slot.insert(layer.slot, (pack_id.as_str(), layer));
                    selected = true;
                }
                candidates.push(LayerCandidateTrace {
                    pack_id: pack_id.clone(),
                    layer_id: layer.id.clone(),
                    slot: layer.slot,
                    priority: layer.priority,
                    matched,
                    selected,
                    condition_trace: cond_trace,
                });
            }

            // Tear down slots that are no longer active or switched to a different rule.
            let actor_slots: Vec<(EntityHandle, AnimLayerSlot)> = self
                .active
                .keys()
                .filter(|(a, _)| *a == actor.handle)
                .copied()
                .collect();
            for key in actor_slots {
                let keep_same = selected_by_slot.get(&key.1).is_some_and(|(pid, spec)| {
                    self.active
                        .get(&key)
                        .is_some_and(|st| st.pack_id == *pid && st.layer_id == spec.id)
                });
                if !keep_same {
                    if let Some(old) = self.active.remove(&key) {
                        emit_teardown(actor.handle, &old, out_cmds);
                    }
                }
            }

            let mut active_summary = BTreeMap::new();
            for (slot, (pack_id, spec)) in selected_by_slot {
                active_summary.insert(slot, (pack_id.to_string(), spec.id.clone()));
                let key = (actor.handle, slot);
                let bone_mask_hash = hash_canonical_str(&spec.bone_mask);
                let additive = snapshot
                    .bone_masks
                    .get(&spec.bone_mask)
                    .is_some_and(|m| m.mode == BoneMaskMode::Additive);

                let is_new = !self.active.contains_key(&key);
                if is_new {
                    let has_native_clip =
                        !spec.anim_dict.is_empty() && !spec.anim_clip.is_empty();
                    if has_native_clip {
                        out_cmds.push(SceneCommand::PlayLayeredClip {
                            actor: actor.handle,
                            dict: joaat(&spec.anim_dict) as u64,
                            clip: joaat(&spec.anim_clip) as u64,
                            bone_mask: bone_mask_hash,
                            blend_in_sec: spec.blend_in_sec,
                            blend_out_sec: spec.blend_out_sec,
                            rate: spec.rate,
                            phase: 0.0,
                            additive,
                            locomotion_exit_hint: [0.0, 0.0, 0.0],
                        });
                    }
                    let bclip_hash = spec.bclip_path.as_deref().map(|bp| {
                        if spec.anim_clip.is_empty() {
                            hash_canonical_str(bp)
                        } else {
                            joaat(&spec.anim_clip) as u64
                        }
                    });
                    self.active.insert(
                        key,
                        ActiveLayerState {
                            pack_id: pack_id.to_string(),
                            layer_id: spec.id.clone(),
                            bone_mask_hash,
                            blend_out_sec: spec.blend_out_sec,
                            elapsed_sec: dt * spec.rate,
                            bclip_hash,
                            has_native_clip,
                        },
                    );
                } else if let Some(st) = self.active.get_mut(&key) {
                    st.elapsed_sec += dt * spec.rate;
                }

                if let (Some(clip_lib), Some(bclip_path)) = (clips, spec.bclip_path.as_deref()) {
                    if let Some(bclip) = clip_lib.get_for_pack(Some(pack_id), bclip_path) {
                        let elapsed = self.active.get(&key).map_or(0.0, |st| st.elapsed_sec);
                        let sampled = bclip.sample(elapsed);
                        let mask_spec = resolve_bone_mask(snapshot, Some(pack_id), &spec.bone_mask);
                        let filtered_overrides =
                            filter_pose_overrides_by_mask(sampled.bone_poses, mask_spec);
                        let looping = bclip.header.flags.contains(BclipFlags::LOOPING);
                        let clip_dur = if bclip.header.duration_ms > 0 {
                            Some(bclip.header.duration_ms as f32 / 1000.0)
                        } else if bclip.header.frame_count > 1 {
                            let f = bclip.header.frame_count as f32;
                            let span = if looping { f } else { f - 1.0 };
                            Some(span / bclip.header.fps.max(1) as f32)
                        } else {
                            None
                        };
                        let weight = compute_clip_blend_weight(
                            elapsed,
                            elapsed,
                            clip_dur,
                            spec.blend_in_sec,
                            spec.blend_out_sec,
                            looping,
                        );
                        let clip_hash = self
                            .active
                            .get(&key)
                            .and_then(|st| st.bclip_hash)
                            .unwrap_or_else(|| hash_canonical_str(bclip_path));
                        out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                            actor: actor.handle,
                            clip_hash,
                            bone_mask: bone_mask_hash,
                            additive: additive || bclip.header.flags.contains(BclipFlags::ADDITIVE),
                            weight,
                            overrides: filtered_overrides,
                        });
                    }
                }
            }

            self.effective_tags.insert(actor.handle, eff_tags);
            self.traces.insert(
                actor.handle,
                ActorLayerEvalTrace {
                    actor: actor.handle,
                    yielded_to_scene: false,
                    active_layers: active_summary,
                    candidates,
                },
            );
        }
    }
}

fn emit_teardown(actor: EntityHandle, old: &ActiveLayerState, out_cmds: &mut Vec<SceneCommand>) {
    if old.has_native_clip {
        out_cmds.push(SceneCommand::StopLayeredClip {
            actor,
            bone_mask: old.bone_mask_hash,
            blend_out_sec: old.blend_out_sec,
        });
    }
    if let Some(clip_hash) = old.bclip_hash {
        out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
            actor,
            clip_hash,
            bone_mask: old.bone_mask_hash,
            additive: false,
            weight: 0.0,
            overrides: Vec::new(),
        });
    }
}

fn resolve_actor_meter(
    actor: &ActorSnapshot,
    meter: &str,
    ctx: &dyn ActorContextView,
) -> Option<f32> {
    match meter {
        "health" | "health_norm" => Some(actor.health_norm),
        "stamina" => ctx
            .core_meter(actor.handle, CoreMeter::Stamina)
            .or(Some(actor.stamina_norm)),
        "comfort" => ctx.core_meter(actor.handle, CoreMeter::Comfort),
        "stress" => ctx.core_meter(actor.handle, CoreMeter::Stress),
        "engagement" => ctx.core_meter(actor.handle, CoreMeter::Engagement),
        other => ctx.custom_meter(actor.handle, hash_canonical_str(other)),
    }
}

fn eval_condition_node(
    node: &LayerConditionNode,
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
    eff_tags: &EffectiveEntityTags,
    ctx: &dyn ActorContextView,
) -> ConditionTraceNode {
    match node {
        LayerConditionNode::And { children } => {
            let evaluated: Vec<ConditionTraceNode> = children
                .iter()
                .map(|c| eval_condition_node(c, world, actor, eff_tags, ctx))
                .collect();
            let passed = evaluated.iter().all(|c| c.passed);
            ConditionTraceNode {
                op: "and".into(),
                detail: format!("all {} children", evaluated.len()),
                passed,
                children: evaluated,
            }
        }
        LayerConditionNode::Or { children } => {
            let evaluated: Vec<ConditionTraceNode> = children
                .iter()
                .map(|c| eval_condition_node(c, world, actor, eff_tags, ctx))
                .collect();
            let passed = evaluated.iter().any(|c| c.passed);
            ConditionTraceNode {
                op: "or".into(),
                detail: format!("any {} children", evaluated.len()),
                passed,
                children: evaluated,
            }
        }
        LayerConditionNode::Not { child } => {
            let inner = eval_condition_node(child, world, actor, eff_tags, ctx);
            let passed = !inner.passed;
            ConditionTraceNode {
                op: "not".into(),
                detail: "negate".into(),
                passed,
                children: vec![inner],
            }
        }
        LayerConditionNode::HasTag { tag } => {
            let passed =
                eff_tags.has_tag(tag) || ctx.has_status_tag(actor.handle, hash_canonical_str(tag));
            ConditionTraceNode {
                op: "has_tag".into(),
                detail: format!("tag={tag}"),
                passed,
                children: Vec::new(),
            }
        }
        LayerConditionNode::WearablePresent { wearable } => {
            let passed = WearableFlags::from_canonical_name(wearable)
                .is_some_and(|w| actor.wearables.contains(w));
            ConditionTraceNode {
                op: "wearable_present".into(),
                detail: format!("wearable={wearable}"),
                passed,
                children: Vec::new(),
            }
        }
        LayerConditionNode::FlagSet { flag } => {
            let passed = parse_actor_flag(flag).is_some_and(|f| actor.flags.contains(f));
            ConditionTraceNode {
                op: "flag_set".into(),
                detail: format!("flag={flag}"),
                passed,
                children: Vec::new(),
            }
        }
        LayerConditionNode::FlagClear { flag } => {
            let passed = parse_actor_flag(flag).is_some_and(|f| !actor.flags.contains(f));
            ConditionTraceNode {
                op: "flag_clear".into(),
                detail: format!("flag={flag}"),
                passed,
                children: Vec::new(),
            }
        }
        LayerConditionNode::MeterGte { meter, value } => {
            let cur = resolve_actor_meter(actor, meter, ctx);
            let passed = cur.is_some_and(|v| v >= *value);
            ConditionTraceNode {
                op: "meter_gte".into(),
                detail: format!("{meter}={cur:?} >= {value}"),
                passed,
                children: Vec::new(),
            }
        }
        LayerConditionNode::MeterLte { meter, value } => {
            let cur = resolve_actor_meter(actor, meter, ctx);
            let passed = cur.is_some_and(|v| v <= *value);
            ConditionTraceNode {
                op: "meter_lte".into(),
                detail: format!("{meter}={cur:?} <= {value}"),
                passed,
                children: Vec::new(),
            }
        }
        LayerConditionNode::WeatherIn { values } => {
            let passed = world.weather_hash != 0
                && values
                    .iter()
                    .any(|w| hash_canonical_str(w) == world.weather_hash || (joaat(w) as u64) == world.weather_hash);
            ConditionTraceNode {
                op: "weather_in".into(),
                detail: format!("weather=0x{:x} in {:?}", world.weather_hash, values),
                passed,
                children: Vec::new(),
            }
        }
        LayerConditionNode::WantedGte { level } => {
            let passed = world.wanted_level >= *level;
            ConditionTraceNode {
                op: "wanted_gte".into(),
                detail: format!("wanted={} >= {level}", world.wanted_level),
                passed,
                children: Vec::new(),
            }
        }
        LayerConditionNode::WantedLte { level } => {
            let passed = world.wanted_level <= *level;
            ConditionTraceNode {
                op: "wanted_lte".into(),
                detail: format!("wanted={} <= {level}", world.wanted_level),
                passed,
                children: Vec::new(),
            }
        }
        LayerConditionNode::BoloMatchGte { value } => {
            let score = if world.police_bolo.active {
                world
                    .police_bolo
                    .compute_recognition_match(actor.wearables, actor.outfit_hash)
            } else {
                0.0
            };
            let passed = world.police_bolo.active && score >= *value;
            ConditionTraceNode {
                op: "bolo_match_gte".into(),
                detail: format!("bolo={score:.2} >= {value:.2}"),
                passed,
                children: Vec::new(),
            }
        }
        LayerConditionNode::BoloMatchLte { value } => {
            let score = if world.police_bolo.active {
                world
                    .police_bolo
                    .compute_recognition_match(actor.wearables, actor.outfit_hash)
            } else {
                0.0
            };
            let passed = score <= *value;
            ConditionTraceNode {
                op: "bolo_match_lte".into(),
                detail: format!("bolo={score:.2} <= {value:.2}"),
                passed,
                children: Vec::new(),
            }
        }
        LayerConditionNode::TimeRange { start_sec, end_sec } => {
            let t = world.time_of_day_sec;
            let passed = if start_sec <= end_sec {
                t >= *start_sec && t <= *end_sec
            } else {
                t >= *start_sec || t <= *end_sec
            };
            ConditionTraceNode {
                op: "time_range".into(),
                detail: format!("time={t} in [{start_sec}, {end_sec}]"),
                passed,
                children: Vec::new(),
            }
        }
    }
}
