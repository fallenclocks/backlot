use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{
    bones::SKEL_R_HAND, hash_canonical_str, joaat, resolve_bone_id, ActorStateFlags, AnimClipHash,
    AnimDictHash, EntityHandle, InternedId, SceneCommand, SceneInstanceId, TransformPod,
    WorldSnapshot,
};
use glam::{Quat, Vec3};

use crate::{
    bclip::{BclipFlags, BclipLibrary, BclipMarker, BclipMarkerKind, RootMotionSample},
    runner::SceneRunner,
    snapshot::AnimStreamLedger,
};

pub const DIRECT_CLIP_DEFAULT_MASK: &str = "__backlot_direct_clip";

/// Recorded `.bclip` timeline marker fired when playback crosses `marker.time_ms`.
#[derive(Debug, Clone, PartialEq)]
pub struct FiredBclipMarker {
    pub actor: EntityHandle,
    pub kind: BclipMarkerKind,
    pub name: String,
    pub time_sec: f32,
}

/// Detect `.bclip` markers crossed between `prev_time_sec` and `curr_time_sec` (handling loop
/// wrap-around cleanly), record them in `fired_out`, and emit corresponding [`SceneCommand`]s.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fire_crossed_bclip_markers(
    actor: EntityHandle,
    scene_id: SceneInstanceId,
    actor_pos: [f32; 3],
    markers: &[BclipMarker],
    prev_time_sec: Option<f32>,
    curr_time_sec: f32,
    looping: bool,
    mut attached_props: Option<&mut Vec<(EntityHandle, InternedId)>>,
    fired_out: &mut Vec<FiredBclipMarker>,
    out_cmds: &mut Vec<SceneCommand>,
) {
    if markers.is_empty() || !curr_time_sec.is_finite() {
        return;
    }
    for marker in markers {
        let m_sec = marker.time_ms as f32 / 1000.0;
        let crossed = match prev_time_sec {
            None => m_sec <= curr_time_sec + 1e-5,
            Some(prev) if !prev.is_finite() => m_sec <= curr_time_sec + 1e-5,
            Some(prev) if looping && curr_time_sec + 1e-5 < prev => {
                m_sec > prev + 1e-6 || m_sec <= curr_time_sec + 1e-5
            }
            Some(prev) => m_sec > prev + 1e-6 && m_sec <= curr_time_sec + 1e-5,
        };
        if !crossed {
            continue;
        }
        fired_out.push(FiredBclipMarker {
            actor,
            kind: marker.kind,
            name: marker.name.clone(),
            time_sec: m_sec,
        });
        match marker.kind {
            BclipMarkerKind::AudioCue => {
                if !marker.name.is_empty() {
                    out_cmds.push(SceneCommand::TriggerAudioCue {
                        actor,
                        cue: hash_canonical_str(&marker.name),
                        volume: 1.0,
                    });
                }
            }
            BclipMarkerKind::PropAttach => {
                let raw = marker.name.trim();
                if let Some(detach_name) = raw.strip_prefix("detach:") {
                    let prop_hash = hash_canonical_str(detach_name.trim());
                    if let Some(props) = attached_props.as_deref_mut() {
                        props.retain(|&(a, p)| !(a == actor && p == prop_hash));
                    }
                    out_cmds.push(SceneCommand::DetachProp {
                        actor,
                        scene: scene_id,
                        prop_model_hash: prop_hash,
                    });
                } else if !raw.is_empty() {
                    let (prop_name, bone_id) = match raw.split_once('@') {
                        Some((p, b)) if !b.trim().is_empty() => (p.trim(), resolve_bone_id(b.trim())),
                        _ => (raw, SKEL_R_HAND),
                    };
                    let prop_hash = hash_canonical_str(prop_name);
                    if let Some(props) = attached_props.as_deref_mut() {
                        if !props.contains(&(actor, prop_hash)) {
                            props.push((actor, prop_hash));
                        }
                    }
                    out_cmds.push(SceneCommand::AttachProp {
                        actor,
                        scene: scene_id,
                        prop_model_hash: prop_hash,
                        bone_id,
                        offset_local: [0.0; 3],
                        rotation_local_euler_deg: [0.0; 3],
                    });
                }
            }
            BclipMarkerKind::Event | BclipMarkerKind::Hit | BclipMarkerKind::Parry => {
                let safe_pos = if actor_pos.iter().all(|v| v.is_finite()) {
                    actor_pos
                } else {
                    [0.0; 3]
                };
                out_cmds.push(SceneCommand::InjectGameEvent {
                    event_hash: joaat(&marker.name),
                    source_actor: Some(actor),
                    target_actor: None,
                    world_pos: safe_pos,
                    radius_m: if matches!(marker.kind, BclipMarkerKind::Hit | BclipMarkerKind::Parry)
                    {
                        2.0
                    } else {
                        1.5
                    },
                });
            }
        }
    }
}

/// Integrate a sampled `.bclip` [`RootMotionSample`] onto `current_root`, returning `Some(next_root)`
/// only when displacement or yaw delta is non-zero and finite.
pub(crate) fn integrate_root_motion_delta(
    current_root: TransformPod,
    rm: RootMotionSample,
) -> Option<TransformPod> {
    let delta_local = Vec3::from_array(rm.delta_m);
    if !delta_local.is_finite() || !rm.delta_yaw_deg.is_finite() {
        return None;
    }
    if delta_local.length_squared() <= 1e-10 && rm.delta_yaw_deg.abs() <= 1e-5 {
        return None;
    }
    let cur_pos = current_root.position_vec3();
    let safe_pos = if cur_pos.is_finite() {
        cur_pos
    } else {
        Vec3::ZERO
    };
    let cur_rot = current_root.rotation_quat();
    let world_delta = cur_rot * delta_local;
    let next_pos = safe_pos + world_delta;
    let next_rot = (Quat::from_rotation_z(rm.delta_yaw_deg.to_radians()) * cur_rot).normalize();
    if !next_pos.is_finite() || !next_rot.is_finite() {
        return None;
    }
    Some(TransformPod::from_glam(next_pos, next_rot))
}

/// Playback tuning options for standalone [`DirectClipPlayer::play_clip`] calls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectClipOptions {
    pub looping: Option<bool>,
    pub rate: f32,
    pub blend_in_sec: f32,
    pub blend_out_sec: f32,
    pub bone_mask: InternedId,
    pub additive: Option<bool>,
    pub duration_sec: Option<f32>,
}

impl Default for DirectClipOptions {
    fn default() -> Self {
        Self {
            looping: None,
            rate: 1.0,
            blend_in_sec: 0.25,
            blend_out_sec: 0.25,
            bone_mask: hash_canonical_str(DIRECT_CLIP_DEFAULT_MASK),
            additive: None,
            duration_sec: None,
        }
    }
}

#[derive(Debug, Clone)]
enum DirectClipSource {
    Bclip {
        resolved_key: String,
        clip_hash: AnimClipHash,
    },
    NativeLayered {
        dict_hash: AnimDictHash,
        clip_hash: AnimClipHash,
        started: bool,
    },
}

#[derive(Debug, Clone)]
struct ActiveDirectClip {
    participant: Option<crate::admission::Identity>,
    owner_id: u64,
    clip_ref: String,
    source: DirectClipSource,
    options: DirectClipOptions,
    elapsed_sec: f32,
    prev_sample_time_sec: Option<f32>,
    stopping: bool,
    stop_elapsed_sec: f32,
}

/// Standalone 1-line clip player supporting both `.bclip` files and native `dict:clip`
/// layers outside full N-actor scene graphs, coordinating with `SceneRunner`,
/// `ConditionalLayerRunner`, and `AnimStreamLedger`.
#[derive(Debug, Default)]
pub struct DirectClipPlayer {
    active: BTreeMap<EntityHandle, ActiveDirectClip>,
    fired_markers: Vec<FiredBclipMarker>,
    last_root_motion: BTreeMap<EntityHandle, RootMotionSample>,
    attached_props: Vec<(EntityHandle, InternedId)>,
}

impl DirectClipPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drain all `.bclip` timeline markers (`AudioCue`, `PropAttach`, `Event`, `Hit`, `Parry`)
    /// fired during previous [`Self::tick`] calls.
    pub fn drain_fired_markers(&mut self) -> Vec<FiredBclipMarker> {
        std::mem::take(&mut self.fired_markers)
    }

    /// Return the most recent non-zero `.bclip` [`RootMotionSample`] applied to `actor`, if any.
    pub fn last_root_motion_delta(&self, actor: EntityHandle) -> Option<RootMotionSample> {
        self.last_root_motion.get(&actor).copied()
    }

    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    pub fn active_actors(&self) -> BTreeSet<EntityHandle> {
        self.active.keys().copied().collect()
    }

    pub fn active_clip_refs(&self) -> Vec<(EntityHandle, String)> {
        self.active
            .iter()
            .filter(|(_, e)| !e.stopping)
            .map(|(&actor, e)| {
                let clip_key = match &e.source {
                    DirectClipSource::Bclip { resolved_key, .. } => resolved_key.clone(),
                    DirectClipSource::NativeLayered { .. } => e.clip_ref.clone(),
                };
                (actor, clip_key)
            })
            .collect()
    }

    pub fn is_playing_clip(&self, actor: EntityHandle, clip_filter: Option<&str>) -> bool {
        let Some(entry) = self.active.get(&actor) else {
            return false;
        };
        if entry.stopping {
            return false;
        }
        match clip_filter {
            None | Some("") => true,
            Some(filter) => {
                let target = filter.trim();
                entry.clip_ref == target
                    || match &entry.source {
                        DirectClipSource::Bclip { resolved_key, .. } => {
                            resolved_key == target
                                || resolved_key.ends_with(&format!("/{target}"))
                                || resolved_key.ends_with(&format!("/{target}.bclip"))
                        }
                        DirectClipSource::NativeLayered { clip_hash, .. } => {
                            u64::from(joaat(target)) == *clip_hash
                        }
                    }
            }
        }
    }

    /// Start playing `clip_ref` on `actor`.
    ///
    /// Resolution order:
    /// 1. Loaded `.bclip` in `clips` (exact key, `clips/<key>`, `<key>.bclip`, or stem).
    /// 2. Native RAGE `dict:clip` (or `dict|clip`) hashed via JOAAT (`u64`).
    #[allow(clippy::too_many_arguments)]
    pub fn play_clip(
        &mut self,
        actor: EntityHandle,
        owner_id: u64,
        clip_ref: &str,
        opts: DirectClipOptions,
        clips: Option<&BclipLibrary>,
        mut ledger: Option<&mut AnimStreamLedger>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Result<u64, String> {
        let trimmed = clip_ref.trim();
        if !actor.is_valid() || trimmed.is_empty() {
            return Err("invalid actor handle or empty clip reference".into());
        }

        // Tear down any previous direct clip on this actor cleanly first.
        if let Some(prev) = self.active.remove(&actor) {
            Self::emit_teardown(actor, &prev, ledger.as_deref_mut(), out_cmds);
            self.detach_actor_props(actor, out_cmds);
            self.last_root_motion.remove(&actor);
        }

        let clean_rate = if opts.rate.is_finite() && opts.rate > 0.0 {
            opts.rate
        } else {
            1.0
        };
        let bone_mask = if opts.bone_mask == 0 {
            hash_canonical_str(DIRECT_CLIP_DEFAULT_MASK)
        } else {
            opts.bone_mask
        };
        let mut clean_opts = opts;
        clean_opts.rate = clean_rate;
        clean_opts.bone_mask = bone_mask;
        clean_opts.blend_in_sec = opts.blend_in_sec.max(0.0);
        clean_opts.blend_out_sec = opts.blend_out_sec.max(0.0);

        if let Some((resolved_key, _bclip)) = clips.and_then(|lib| lib.resolve(trimmed)) {
            let clip_hash = hash_canonical_str(&resolved_key);
            self.active.insert(
                actor,
                ActiveDirectClip {
                    participant: None,
                    owner_id,
                    clip_ref: trimmed.to_string(),
                    source: DirectClipSource::Bclip {
                        resolved_key,
                        clip_hash,
                    },
                    options: clean_opts,
                    elapsed_sec: 0.0,
                    prev_sample_time_sec: None,
                    stopping: false,
                    stop_elapsed_sec: 0.0,
                },
            );
            return Ok(clip_hash);
        }

        if let Some((dict_s, clip_s)) = trimmed
            .split_once('|')
            .or_else(|| trimmed.split_once(':'))
        {
            let dict_t = dict_s.trim();
            let clip_t = clip_s.trim();
            if dict_t.is_empty() || clip_t.is_empty() {
                return Err(format!("malformed native clip reference `{trimmed}`"));
            }
            let dict_hash = u64::from(joaat(dict_t));
            let clip_hash = u64::from(joaat(clip_t));
            if let Some(l) = ledger {
                l.retain_direct_clip_dict(dict_hash, out_cmds);
            } else {
                out_cmds.push(SceneCommand::RequestAnimDict { dict: dict_hash });
            }
            self.active.insert(
                actor,
                ActiveDirectClip {
                    participant: None,
                    owner_id,
                    clip_ref: trimmed.to_string(),
                    source: DirectClipSource::NativeLayered {
                        dict_hash,
                        clip_hash,
                        started: false,
                    },
                    options: clean_opts,
                    elapsed_sec: 0.0,
                    prev_sample_time_sec: None,
                    stopping: false,
                    stop_elapsed_sec: 0.0,
                },
            );
            return Ok(clip_hash);
        }

        Err(format!("unknown bclip or native dict:clip `{trimmed}`"))
    }

    /// Called after successful host admission, before the first playback tick.
    pub fn pin_participant(
        &mut self,
        actor: EntityHandle,
        admission: &crate::admission::Admission,
        snapshot: &crate::snapshot::ManifestSnapshot,
        library: &BclipLibrary,
    ) {
        if let Some(entry) = self.active.get_mut(&actor) {
            if snapshot.provenance.clip_rating(library, &entry.clip_ref) == Ok(crate::ContentRating::Mature) {
                entry.participant = admission.identity(actor);
            }
        }
    }

    /// Re-evaluate before emitting motion. A reload cannot silently upgrade an unrestricted start.
    pub fn revoke_ineligible(
        &mut self,
        admission: &crate::admission::Admission,
        snapshot: &crate::snapshot::ManifestSnapshot,
        library: &BclipLibrary,
        ledger: &mut AnimStreamLedger,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        while let Some(actor) = self.active.iter().find_map(|(&actor, entry)| {
            // The active source stays pinned even if the original alias now resolves differently.
            let pinned_restricted = match &entry.source {
                DirectClipSource::Bclip { resolved_key, .. } => snapshot.provenance.restricted_key(resolved_key),
                DirectClipSource::NativeLayered { dict_hash, clip_hash, .. } => {
                    snapshot.provenance.restricted_native(*dict_hash, *clip_hash)
                }
            };
            let current = snapshot.provenance.clip_rating(library, &entry.clip_ref);
            let valid = match (entry.participant, current) {
                (_, Err(_)) => false,
                (Some(pin), _) => admission.identity(actor) == Some(pin),
                (None, Ok(rating)) => !pinned_restricted && rating == crate::ContentRating::Sfw,
            };
            (!valid).then_some(actor)
        }) {
            self.stop_clip(actor, Some(0.0), Some(ledger), out_cmds);
        }
    }

    pub fn stop_clip(
        &mut self,
        actor: EntityHandle,
        blend_out_sec: Option<f32>,
        ledger: Option<&mut AnimStreamLedger>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        let immediate = blend_out_sec.is_some_and(|b| b <= 1e-4);
        if immediate {
            if let Some(prev) = self.active.remove(&actor) {
                Self::emit_teardown(actor, &prev, ledger, out_cmds);
                self.detach_actor_props(actor, out_cmds);
                self.last_root_motion.remove(&actor);
                return true;
            }
            return false;
        }
        let Some(entry) = self.active.get_mut(&actor) else {
            return false;
        };
        if let Some(b) = blend_out_sec {
            entry.options.blend_out_sec = b.max(0.0);
        }
        if entry.options.blend_out_sec <= 1e-4
            || matches!(entry.source, DirectClipSource::NativeLayered { .. })
        {
            if let Some(prev) = self.active.remove(&actor) {
                Self::emit_teardown(actor, &prev, ledger, out_cmds);
                self.detach_actor_props(actor, out_cmds);
                self.last_root_motion.remove(&actor);
            }
        } else {
            entry.stopping = true;
            entry.stop_elapsed_sec = 0.0;
        }
        true
    }

    pub fn stop_all_for_owner(
        &mut self,
        owner_id: u64,
        mut ledger: Option<&mut AnimStreamLedger>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> usize {
        let matching: Vec<EntityHandle> = self
            .active
            .iter()
            .filter_map(|(&actor, e)| (e.owner_id == owner_id).then_some(actor))
            .collect();
        let count = matching.len();
        for actor in matching {
            if let Some(prev) = self.active.remove(&actor) {
                Self::emit_teardown(actor, &prev, ledger.as_deref_mut(), out_cmds);
                self.detach_actor_props(actor, out_cmds);
                self.last_root_motion.remove(&actor);
            }
        }
        count
    }

    pub fn stop_all(
        &mut self,
        mut ledger: Option<&mut AnimStreamLedger>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> usize {
        let keys: Vec<EntityHandle> = self.active.keys().copied().collect();
        let count = keys.len();
        for actor in keys {
            if let Some(prev) = self.active.remove(&actor) {
                Self::emit_teardown(actor, &prev, ledger.as_deref_mut(), out_cmds);
                self.detach_actor_props(actor, out_cmds);
                self.last_root_motion.remove(&actor);
            }
        }
        count
    }

    pub fn tick(
        &mut self,
        world: &WorldSnapshot,
        runner: &SceneRunner,
        clips: Option<&BclipLibrary>,
        mut ledger: Option<&mut AnimStreamLedger>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let present: BTreeMap<EntityHandle, bool> = world
            .actors
            .iter()
            .map(|a| (a.handle, a.flags.contains(ActorStateFlags::DEAD)))
            .collect();
        let dt = if world.delta_sec.is_finite() && world.delta_sec > 0.0 {
            world.delta_sec
        } else {
            0.0
        };

        let mut remove_list = Vec::new();
        for (&actor, entry) in &mut self.active {
            let dead_or_missing = !matches!(present.get(&actor), Some(false));
            if dead_or_missing || runner.is_actor_in_scene(actor) {
                remove_list.push(actor);
                continue;
            }

            if entry.stopping {
                entry.stop_elapsed_sec += dt;
            } else {
                entry.elapsed_sec += dt * entry.options.rate;
            }

            match &mut entry.source {
                DirectClipSource::Bclip {
                    resolved_key,
                    clip_hash,
                } => {
                    let Some(bclip) = clips.and_then(|lib| lib.get(resolved_key)) else {
                        remove_list.push(actor);
                        continue;
                    };
                    let looping = entry
                        .options
                        .looping
                        .unwrap_or_else(|| bclip.header.flags.contains(BclipFlags::LOOPING));
                    let clip_dur = entry.options.duration_sec.unwrap_or_else(|| bclip.duration_sec());

                    if !looping && !entry.stopping && clip_dur > 0.0 && entry.elapsed_sec >= clip_dur {
                        let actor_snap = world.actors.iter().find(|a| a.handle == actor);
                        let actor_root = actor_snap.map_or(TransformPod::IDENTITY, |a| a.root);
                        let prev_t = entry.prev_sample_time_sec;
                        fire_crossed_bclip_markers(
                            actor,
                            0,
                            actor_root.position,
                            &bclip.markers,
                            prev_t,
                            clip_dur,
                            false,
                            Some(&mut self.attached_props),
                            &mut self.fired_markers,
                            out_cmds,
                        );
                        entry.prev_sample_time_sec = Some(clip_dur);
                        if let Some(rm) =
                            bclip.integrate_root_motion_interval(prev_t, clip_dur, false)
                        {
                            if let Some(next_root) = integrate_root_motion_delta(actor_root, rm) {
                                self.last_root_motion.insert(actor, rm);
                                out_cmds.push(SceneCommand::SetActorRootTransform {
                                    actor,
                                    position: next_root.position,
                                    rotation: next_root.rotation,
                                    no_offset: true,
                                });
                            }
                        }
                        remove_list.push(actor);
                        continue;
                    }
                    if entry.stopping && entry.stop_elapsed_sec >= entry.options.blend_out_sec {
                        remove_list.push(actor);
                        continue;
                    }

                    let blend_in_w = if entry.options.blend_in_sec > 1e-4 {
                        (entry.elapsed_sec / entry.options.blend_in_sec).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let blend_out_w = if entry.stopping {
                        (1.0 - entry.stop_elapsed_sec / entry.options.blend_out_sec.max(1e-4))
                            .clamp(0.0, 1.0)
                    } else if !looping && entry.options.blend_out_sec > 1e-4 && clip_dur > 0.0 {
                        let rem = (clip_dur - entry.elapsed_sec).max(0.0);
                        (rem / entry.options.blend_out_sec).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let weight = blend_in_w.min(blend_out_w);
                    let sampled = bclip.sample_with_looping(entry.elapsed_sec, looping);
                    let actor_snap = world.actors.iter().find(|a| a.handle == actor);
                    let actor_root = actor_snap.map_or(TransformPod::IDENTITY, |a| a.root);
                    if !entry.stopping {
                        let prev_t = entry.prev_sample_time_sec;
                        fire_crossed_bclip_markers(
                            actor,
                            0,
                            actor_root.position,
                            &bclip.markers,
                            prev_t,
                            sampled.time_sec,
                            looping,
                            Some(&mut self.attached_props),
                            &mut self.fired_markers,
                            out_cmds,
                        );
                        entry.prev_sample_time_sec = Some(sampled.time_sec);
                        if let Some(rm) =
                            bclip.integrate_root_motion_interval(prev_t, sampled.time_sec, looping)
                        {
                            if let Some(next_root) = integrate_root_motion_delta(actor_root, rm) {
                                self.last_root_motion.insert(actor, rm);
                                out_cmds.push(SceneCommand::SetActorRootTransform {
                                    actor,
                                    position: next_root.position,
                                    rotation: next_root.rotation,
                                    no_offset: true,
                                });
                            }
                        }
                    }
                    let additive = entry
                        .options
                        .additive
                        .unwrap_or_else(|| bclip.header.flags.contains(BclipFlags::ADDITIVE));
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor,
                        clip_hash: *clip_hash,
                        bone_mask: entry.options.bone_mask,
                        additive,
                        weight,
                        overrides: sampled.bone_poses,
                    });
                }
                DirectClipSource::NativeLayered {
                    dict_hash,
                    clip_hash,
                    started,
                } => {
                    if let Some(dur) = entry.options.duration_sec {
                        if entry.elapsed_sec >= dur {
                            remove_list.push(actor);
                            continue;
                        }
                    }
                    if !*started && world.loaded_anim_dicts.contains(dict_hash) {
                        *started = true;
                        let bone_mask = if entry.options.bone_mask
                            == hash_canonical_str(DIRECT_CLIP_DEFAULT_MASK)
                        {
                            0
                        } else {
                            entry.options.bone_mask
                        };
                        out_cmds.push(SceneCommand::PlayLayeredClip {
                            actor,
                            dict: *dict_hash,
                            clip: *clip_hash,
                            bone_mask,
                            blend_in_sec: entry.options.blend_in_sec,
                            blend_out_sec: entry.options.blend_out_sec,
                            rate: entry.options.rate,
                            phase: 0.0,
                            additive: entry.options.additive.unwrap_or(false),
                            locomotion_exit_hint: [0.0, 0.0, 0.0],
                        });
                    }
                }
            }
        }

        for actor in remove_list {
            if let Some(prev) = self.active.remove(&actor) {
                Self::emit_teardown(actor, &prev, ledger.as_deref_mut(), out_cmds);
                self.detach_actor_props(actor, out_cmds);
                self.last_root_motion.remove(&actor);
            }
        }
    }

    fn detach_actor_props(&mut self, actor: EntityHandle, out_cmds: &mut Vec<SceneCommand>) {
        let mut to_detach = Vec::new();
        self.attached_props.retain(|&(a, prop)| {
            if a == actor {
                to_detach.push(prop);
                false
            } else {
                true
            }
        });
        for prop_model_hash in to_detach {
            out_cmds.push(SceneCommand::DetachProp {
                actor,
                scene: 0,
                prop_model_hash,
            });
        }
    }

    fn emit_teardown(
        actor: EntityHandle,
        entry: &ActiveDirectClip,
        ledger: Option<&mut AnimStreamLedger>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        match &entry.source {
            DirectClipSource::Bclip { clip_hash, .. } => {
                out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash: *clip_hash,
                    bone_mask: entry.options.bone_mask,
                    additive: false,
                    weight: 0.0,
                    overrides: Vec::new(),
                });
            }
            DirectClipSource::NativeLayered { dict_hash, started, .. } => {
                if *started {
                    let bone_mask = if entry.options.bone_mask
                        == hash_canonical_str(DIRECT_CLIP_DEFAULT_MASK)
                    {
                        0
                    } else {
                        entry.options.bone_mask
                    };
                    out_cmds.push(SceneCommand::StopLayeredClip {
                        actor,
                        bone_mask,
                        blend_out_sec: entry.options.blend_out_sec,
                    });
                }
                if let Some(l) = ledger {
                    l.release_direct_clip_dict(*dict_hash, out_cmds);
                } else {
                    out_cmds.push(SceneCommand::ReleaseAnimDict { dict: *dict_hash });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use backlot_bridge::{SkeletonMetrics, TransformPod};

    use super::*;
    use crate::bclip::{Bclip, BclipHeader, BclipTrack, BCLIP_VERSION};

    #[test]
    fn direct_clip_player_plays_samples_loops_and_clears_cleanly() {
        let mut lib = BclipLibrary::new();
        let clip = Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 3,
                marker_count: 0,
                reserved: 0,
                duration_ms: 100,
                clip_id_hash: hash_canonical_str("clips/floss.bclip"),
            },
            tracks: vec![BclipTrack {
                bone_id: 24818,
                translations: Some(vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.2], [0.0, 0.0, 0.4]]),
                rotations: None,
            }],
            root_motion: None,
            markers: Vec::new(),
        };
        lib.insert("clips/floss.bclip", std::sync::Arc::new(clip));

        let actor = EntityHandle::new(7, 1);
        let runner = SceneRunner::default();
        let mut player = DirectClipPlayer::new();
        let mut cmds = Vec::new();

        let _h = player
            .play_clip(
                actor,
                42,
                "floss",
                DirectClipOptions {
                    looping: Some(true),
                    blend_in_sec: 0.0,
                    ..DirectClipOptions::default()
                },
                Some(&lib),
                None,
                &mut cmds,
            )
            .unwrap();
        assert!(player.is_playing_clip(actor, Some("floss")));

        let world = WorldSnapshot {
            tick: 1,
            delta_sec: 0.02,
            actors: vec![backlot_bridge::ActorSnapshot {
                handle: actor,
                actor_seed: 1,
                archetype_hash: 1,
                root: TransformPod::IDENTITY,
                velocity: [0.0; 3],
                ground_normal: [0.0, 0.0, 1.0],
                skeleton: SkeletonMetrics::preset_average(),
                bone_slice: (0, 0),
                pre_ik_bone_slice: (0, 0),
                calibrated_hands: [None, None],
                flags: ActorStateFlags::empty(),
                wearables: Default::default(),
                outfit_hash: 0,
                health_norm: 1.0,
                stamina_norm: 1.0,
                active_anchor_id: None,
                vehicle_handle: None,
                vehicle_seat: None,
                interior_id: 0,
                active_weapon_hash: 0,
                anatomy_key: Default::default(),
            }],
            ..WorldSnapshot::default()
        };

        cmds.clear();
        player.tick(&world, &runner, Some(&lib), None, &mut cmds);
        assert!(matches!(
            cmds.first(),
            Some(SceneCommand::ApplyBonePoseOverrides { weight, overrides, .. })
                if (*weight - 1.0).abs() < 1e-5 && !overrides.is_empty()
        ));

        cmds.clear();
        assert!(player.stop_clip(actor, Some(0.0), None, &mut cmds));
        assert!(!player.is_playing_clip(actor, None));
        assert!(matches!(
            cmds.first(),
            Some(SceneCommand::ApplyBonePoseOverrides { weight, bone_mask, overrides, .. })
                if *weight == 0.0 && *bone_mask == hash_canonical_str(DIRECT_CLIP_DEFAULT_MASK) && overrides.is_empty()
        ));
    }

    #[test]
    fn direct_clip_native_dict_refcounts_through_anim_stream_ledger() {
        let mut ledger = AnimStreamLedger::default();
        let mut player = DirectClipPlayer::new();
        let runner = SceneRunner::default();
        let actor = EntityHandle::new(8, 1);
        let mut cmds = Vec::new();

        let _ = player
            .play_clip(
                actor,
                99,
                "amb@world_human_smoking:base",
                DirectClipOptions::default(),
                None,
                Some(&mut ledger),
                &mut cmds,
            )
            .unwrap();
        let dict_hash = u64::from(joaat("amb@world_human_smoking"));
        assert_eq!(ledger.refcount(dict_hash).direct_clip_refs, 1);

        let world = WorldSnapshot {
            tick: 1,
            delta_sec: 1.0 / 60.0,
            loaded_anim_dicts: vec![dict_hash],
            actors: vec![backlot_bridge::ActorSnapshot {
                handle: actor,
                actor_seed: 2,
                archetype_hash: 1,
                root: TransformPod::IDENTITY,
                velocity: [0.0; 3],
                ground_normal: [0.0, 0.0, 1.0],
                skeleton: SkeletonMetrics::preset_average(),
                bone_slice: (0, 0),
                pre_ik_bone_slice: (0, 0),
                calibrated_hands: [None, None],
                flags: ActorStateFlags::empty(),
                wearables: Default::default(),
                outfit_hash: 0,
                health_norm: 1.0,
                stamina_norm: 1.0,
                active_anchor_id: None,
                vehicle_handle: None,
                vehicle_seat: None,
                interior_id: 0,
                active_weapon_hash: 0,
                anatomy_key: Default::default(),
            }],
            ..WorldSnapshot::default()
        };
        cmds.clear();
        player.tick(&world, &runner, None, Some(&mut ledger), &mut cmds);
        assert!(cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::PlayLayeredClip { actor: a, .. } if *a == actor)));

        cmds.clear();
        assert_eq!(player.stop_all_for_owner(99, Some(&mut ledger), &mut cmds), 1);
        assert_eq!(ledger.refcount(dict_hash).total(), 0);
        assert!(cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::StopLayeredClip { actor: a, .. } if *a == actor)));
        assert!(cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::ReleaseAnimDict { dict } if *dict == dict_hash)));
    }

    #[test]
    fn direct_clip_fires_bclip_markers_and_applies_root_motion_delta() {
        let mut lib = BclipLibrary::new();
        let clip = Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::HAS_ROOT_MOTION,
                fps: 30,
                bone_count: 1,
                frame_count: 4,
                marker_count: 5,
                reserved: 0,
                duration_ms: 150,
                clip_id_hash: hash_canonical_str("clips/strike_step.bclip"),
            },
            tracks: vec![BclipTrack {
                bone_id: 24818,
                translations: Some(vec![
                    [0.0, 0.0, 0.0],
                    [0.0, -0.05, 0.0],
                    [0.0, -0.10, 0.0],
                    [0.0, -0.12, 0.0],
                ]),
                rotations: None,
            }],
            root_motion: Some(vec![
                RootMotionSample { delta_m: [0.0, 0.0, 0.0], delta_yaw_deg: 0.0 },
                RootMotionSample { delta_m: [0.0, -0.10, 0.0], delta_yaw_deg: 5.0 },
                RootMotionSample { delta_m: [0.0, -0.10, 0.0], delta_yaw_deg: 5.0 },
                RootMotionSample { delta_m: [0.0, -0.05, 0.0], delta_yaw_deg: 0.0 },
            ]),
            markers: vec![
                BclipMarker {
                    time_ms: 20,
                    kind: BclipMarkerKind::AudioCue,
                    name: "sfx_whoosh".into(),
                },
                BclipMarker {
                    time_ms: 40,
                    kind: BclipMarkerKind::PropAttach,
                    name: "prop_baton@SKEL_R_Hand".into(),
                },
                BclipMarker {
                    time_ms: 60,
                    kind: BclipMarkerKind::Hit,
                    name: "strike_hit".into(),
                },
                BclipMarker {
                    time_ms: 80,
                    kind: BclipMarkerKind::Parry,
                    name: "parry_window".into(),
                },
                BclipMarker {
                    time_ms: 100,
                    kind: BclipMarkerKind::Event,
                    name: "combo_end".into(),
                },
            ],
        };
        lib.insert("clips/strike_step.bclip", std::sync::Arc::new(clip));

        let actor = EntityHandle::new(11, 1);
        let runner = SceneRunner::default();
        let mut player = DirectClipPlayer::new();
        let mut cmds = Vec::new();
        player
            .play_clip(
                actor,
                7,
                "strike_step",
                DirectClipOptions {
                    blend_in_sec: 0.0,
                    ..DirectClipOptions::default()
                },
                Some(&lib),
                None,
                &mut cmds,
            )
            .unwrap();

        let world = WorldSnapshot {
            tick: 1,
            delta_sec: 0.04,
            actors: vec![backlot_bridge::ActorSnapshot {
                handle: actor,
                actor_seed: 1,
                archetype_hash: 1,
                root: TransformPod::IDENTITY,
                velocity: [0.0; 3],
                ground_normal: [0.0, 0.0, 1.0],
                skeleton: SkeletonMetrics::preset_average(),
                bone_slice: (0, 0),
                pre_ik_bone_slice: (0, 0),
                calibrated_hands: [None, None],
                flags: ActorStateFlags::empty(),
                wearables: Default::default(),
                outfit_hash: 0,
                health_norm: 1.0,
                stamina_norm: 1.0,
                active_anchor_id: None,
                vehicle_handle: None,
                vehicle_seat: None,
                interior_id: 0,
                active_weapon_hash: 0,
                anatomy_key: Default::default(),
            }],
            ..WorldSnapshot::default()
        };

        let mut all_cmds = Vec::new();
        for _ in 0..3 {
            cmds.clear();
            player.tick(&world, &runner, Some(&lib), None, &mut cmds);
            all_cmds.append(&mut cmds);
        }

        let fired = player.drain_fired_markers();
        assert_eq!(fired.len(), 5, "all 5 bclip markers should fire exactly once: {fired:?}");
        assert!(all_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::TriggerAudioCue { cue, .. } if *cue == hash_canonical_str("sfx_whoosh")
        )));
        assert!(all_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::AttachProp { prop_model_hash, .. } if *prop_model_hash == hash_canonical_str("prop_baton")
        )));
        assert!(all_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::InjectGameEvent { event_hash, .. } if *event_hash == joaat("strike_hit")
        )));
        assert!(all_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::InjectGameEvent { event_hash, .. } if *event_hash == joaat("parry_window")
        )));
        assert!(all_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::InjectGameEvent { event_hash, .. } if *event_hash == joaat("combo_end")
        )));
        assert!(all_cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetActorRootTransform { actor: a, position, no_offset: true, .. }
                if *a == actor && position[1] < -0.02
        )));
        assert!(player.last_root_motion_delta(actor).is_some());

        // Stopping clip detaches marker-attached prop cleanly.
        cmds.clear();
        player.stop_clip(actor, Some(0.0), None, &mut cmds);
        assert!(cmds.iter().any(|c| matches!(
            c,
            SceneCommand::DetachProp { prop_model_hash, .. } if *prop_model_hash == hash_canonical_str("prop_baton")
        )));
    }

    #[test]
    fn direct_clip_root_motion_covers_same_distance_at_30hz_and_60hz() {
        let mut lib = BclipLibrary::new();
        let clip = Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::HAS_ROOT_MOTION,
                fps: 30,
                bone_count: 1,
                frame_count: 16,
                marker_count: 0,
                reserved: 0,
                duration_ms: 500,
                clip_id_hash: hash_canonical_str("clips/step_forward.bclip"),
            },
            tracks: vec![BclipTrack {
                bone_id: 0,
                translations: Some(vec![[0.0, 0.0, 0.0]; 16]),
                rotations: None,
            }],
            root_motion: Some(vec![
                RootMotionSample {
                    delta_m: [0.0, -0.10, 0.0],
                    delta_yaw_deg: 0.0,
                };
                16
            ]),
            markers: Vec::new(),
        };
        lib.insert("clips/step_forward.bclip", std::sync::Arc::new(clip));

        let run_at = |ticks: usize| -> f32 {
            let dt = 0.5 / (ticks as f32);
            let actor = EntityHandle::new(42, 1);
            let runner = SceneRunner::default();
            let mut player = DirectClipPlayer::new();
            let mut cmds = Vec::new();
            player
                .play_clip(
                    actor,
                    1,
                    "clips/step_forward.bclip",
                    DirectClipOptions {
                        blend_in_sec: 0.0,
                        blend_out_sec: 0.0,
                        ..DirectClipOptions::default()
                    },
                    Some(&lib),
                    None,
                    &mut cmds,
                )
                .unwrap();
            let mut root = TransformPod::IDENTITY;
            for tick in 1..=ticks {
                cmds.clear();
                let world = WorldSnapshot {
                    tick: tick as u64,
                    delta_sec: dt,
                    actors: vec![backlot_bridge::ActorSnapshot {
                        handle: actor,
                        actor_seed: 1,
                        archetype_hash: 1,
                        root,
                        velocity: [0.0; 3],
                        ground_normal: [0.0, 0.0, 1.0],
                        skeleton: SkeletonMetrics::preset_average(),
                        bone_slice: (0, 0),
                        pre_ik_bone_slice: (0, 0),
                        calibrated_hands: [None, None],
                        flags: ActorStateFlags::empty(),
                        wearables: Default::default(),
                        outfit_hash: 0,
                        health_norm: 1.0,
                        stamina_norm: 1.0,
                        active_anchor_id: None,
                        vehicle_handle: None,
                        vehicle_seat: None,
                        interior_id: 0,
                        active_weapon_hash: 0,
                        anatomy_key: Default::default(),
                    }],
                    ..WorldSnapshot::default()
                };
                player.tick(&world, &runner, Some(&lib), None, &mut cmds);
                for c in &cmds {
                    if let SceneCommand::SetActorRootTransform {
                        actor: a,
                        position,
                        rotation,
                        ..
                    } = c
                    {
                        if *a == actor {
                            root = TransformPod {
                                position: *position,
                                rotation: *rotation,
                            };
                        }
                    }
                }
            }
            root.position[1]
        };

        let y30 = run_at(15);
        let y60 = run_at(30);
        assert!(y30 < -1.0, "expected meaningful forward motion, got {y30}");
        assert!(
            (y30 - y60).abs() < 0.01,
            "root motion must not depend on tick rate: 30Hz={y30} vs 60Hz={y60}"
        );
    }
}
