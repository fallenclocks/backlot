use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{
    hash_canonical_str, joaat, ActorStateFlags, AnimClipHash, AnimDictHash, EntityHandle,
    InternedId, SceneCommand, WorldSnapshot,
};

use crate::{
    bclip::{BclipFlags, BclipLibrary},
    runner::SceneRunner,
    snapshot::AnimStreamLedger,
};

pub const DIRECT_CLIP_DEFAULT_MASK: &str = "__backlot_direct_clip";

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
    owner_id: u64,
    clip_ref: String,
    source: DirectClipSource,
    options: DirectClipOptions,
    elapsed_sec: f32,
    stopping: bool,
    stop_elapsed_sec: f32,
}

/// Standalone 1-line clip player supporting both `.bclip` files and native `dict:clip`
/// layers outside full N-actor scene graphs, coordinating with `SceneRunner`,
/// `ConditionalLayerRunner`, and `AnimStreamLedger`.
#[derive(Debug, Default)]
pub struct DirectClipPlayer {
    active: BTreeMap<EntityHandle, ActiveDirectClip>,
}

impl DirectClipPlayer {
    pub fn new() -> Self {
        Self::default()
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
                    owner_id,
                    clip_ref: trimmed.to_string(),
                    source: DirectClipSource::Bclip {
                        resolved_key,
                        clip_hash,
                    },
                    options: clean_opts,
                    elapsed_sec: 0.0,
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
                    owner_id,
                    clip_ref: trimmed.to_string(),
                    source: DirectClipSource::NativeLayered {
                        dict_hash,
                        clip_hash,
                        started: false,
                    },
                    options: clean_opts,
                    elapsed_sec: 0.0,
                    stopping: false,
                    stop_elapsed_sec: 0.0,
                },
            );
            return Ok(clip_hash);
        }

        Err(format!("unknown bclip or native dict:clip `{trimmed}`"))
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
            }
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
}
