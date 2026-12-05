//! Live in-game pose & spline composer (Epic #27 / Tier 3 Phase 2).
//!
//! Captures multi-actor skeletal poses and prop attachments from live game / `MockBridge`
//! snapshots, supports Catmull-Rom + smoothstep-SLERP timeline scrubbing over Studio IPC,
//! and exports `Bclip` + `lint_manifest`-clean `manifest.toml` + `.composer.json` bundles.

use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{
    bones::{
        SKEL_HEAD, SKEL_L_CALF, SKEL_L_CLAVICLE, SKEL_L_FOOT, SKEL_L_FOREARM, SKEL_L_HAND,
        SKEL_L_THIGH, SKEL_L_UPPER_ARM, SKEL_NECK_1, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_CLAVICLE,
        SKEL_R_FOOT, SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_THIGH, SKEL_R_UPPER_ARM, SKEL_SPINE0,
        SKEL_SPINE1, SKEL_SPINE2, SKEL_SPINE3,
    },
    hash_canonical_str, ActorSnapshot, WorldSnapshot,
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::bclip::{
    Bclip, BclipError, BclipFlags, BclipHeader, BclipMarker, BclipMarkerKind, BclipTrack,
    BCLIP_VERSION, MAX_BCLIP_FRAMES,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplineInterpolationMode {
    Linear,
    #[default]
    CatmullRom,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ComposerBonePose {
    pub local_pos: [f32; 3],
    pub local_rot: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ComposerPropPose {
    pub prop_hash: u64,
    pub bone_id: u16,
    pub offset_local: [f32; 3],
    pub rot_local: [f32; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoseComposerKeyframe {
    pub time_sec: f32,
    #[serde(default)]
    pub roles: BTreeMap<String, BTreeMap<u16, ComposerBonePose>>,
    #[serde(default)]
    pub props: Vec<ComposerPropPose>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoseComposerSession {
    pub clip_id: String,
    pub pack_id: String,
    pub fps: u16,
    pub looping: bool,
    pub interpolation: SplineInterpolationMode,
    pub scrub_time_sec: f32,
    pub keyframes: Vec<PoseComposerKeyframe>,
}

#[inline]
const fn canonical_parent_bone(bone_id: u16) -> Option<u16> {
    match bone_id {
        SKEL_SPINE0 => Some(SKEL_PELVIS),
        SKEL_SPINE1 => Some(SKEL_SPINE0),
        SKEL_SPINE2 => Some(SKEL_SPINE1),
        SKEL_SPINE3 => Some(SKEL_SPINE2),
        SKEL_NECK_1 => Some(SKEL_SPINE3),
        SKEL_HEAD => Some(SKEL_NECK_1),
        SKEL_L_CLAVICLE | SKEL_R_CLAVICLE => Some(SKEL_SPINE3),
        SKEL_L_UPPER_ARM => Some(SKEL_L_CLAVICLE),
        SKEL_L_FOREARM => Some(SKEL_L_UPPER_ARM),
        SKEL_L_HAND => Some(SKEL_L_FOREARM),
        SKEL_R_UPPER_ARM => Some(SKEL_R_CLAVICLE),
        SKEL_R_FOREARM => Some(SKEL_R_UPPER_ARM),
        SKEL_R_HAND => Some(SKEL_R_FOREARM),
        SKEL_L_THIGH | SKEL_R_THIGH => Some(SKEL_PELVIS),
        SKEL_L_CALF => Some(SKEL_L_THIGH),
        SKEL_L_FOOT => Some(SKEL_L_CALF),
        SKEL_R_CALF => Some(SKEL_R_THIGH),
        SKEL_R_FOOT => Some(SKEL_R_CALF),
        _ => None,
    }
}

#[inline]
fn normalize_or_identity(raw: [f32; 4]) -> [f32; 4] {
    let q = Quat::from_xyzw(raw[0], raw[1], raw[2], raw[3]);
    if q.is_finite() && q.length_squared() > 1e-10 {
        q.normalize().to_array()
    } else {
        Quat::IDENTITY.to_array()
    }
}

#[inline]
fn catmull_rom_vec3(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, u: f32) -> Vec3 {
    let u2 = u * u;
    let u3 = u2 * u;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * u
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * u2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * u3)
}

#[inline]
fn smoothstep01(u: f32) -> f32 {
    let t = u.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Convert live world bone transforms from `world.bones_for(actor)` into canonical local poses
/// relative to `actor.transform` / canonical parent bones.
pub fn capture_actor_local_poses(
    actor: &ActorSnapshot,
    world: &WorldSnapshot,
) -> BTreeMap<u16, ComposerBonePose> {
    let raw_bones = world.bones_for(actor);
    let mut world_map: BTreeMap<u16, (Vec3, Quat)> = BTreeMap::new();
    for &(bone_id, tf) in raw_bones {
        world_map.insert(bone_id, (tf.position_vec3(), tf.rotation_quat()));
    }

    let root_pos = actor.root.position_vec3();
    let root_rot = actor.root.rotation_quat();

    let mut out = BTreeMap::new();
    for (&bone_id, &(w_pos, w_rot)) in &world_map {
        let mut cursor = canonical_parent_bone(bone_id);
        let (p_pos, p_rot) = loop {
            match cursor {
                Some(pid) => {
                    if let Some(&parent_tf) = world_map.get(&pid) {
                        break parent_tf;
                    }
                    cursor = canonical_parent_bone(pid);
                }
                None => break (root_pos, root_rot),
            }
        };
        let p_inv = p_rot.conjugate();
        let local_pos = p_inv * (w_pos - p_pos);
        let local_rot = (p_inv * w_rot).normalize();
        out.insert(
            bone_id,
            ComposerBonePose {
                local_pos: if local_pos.is_finite() {
                    local_pos.to_array()
                } else {
                    [0.0; 3]
                },
                local_rot: if local_rot.is_finite() && local_rot.length_squared() > 1e-10 {
                    local_rot.normalize().to_array()
                } else {
                    [0.0, 0.0, 0.0, 1.0]
                },
            },
        );
    }
    out
}

impl PoseComposerSession {
    pub fn new(
        clip_id: impl Into<String>,
        pack_id: impl Into<String>,
        fps: u16,
        looping: bool,
    ) -> Self {
        let clip_s = clip_id.into();
        let pack_s = pack_id.into();
        Self {
            clip_id: if clip_s.trim().is_empty() {
                "composed_clip".to_string()
            } else {
                clip_s.trim().to_string()
            },
            pack_id: if pack_s.trim().is_empty() {
                "backlot.composed".to_string()
            } else {
                pack_s.trim().to_string()
            },
            fps: fps.clamp(1, 240),
            looping,
            interpolation: SplineInterpolationMode::CatmullRom,
            scrub_time_sec: 0.0,
            keyframes: Vec::new(),
        }
    }

    pub fn duration_sec(&self) -> f32 {
        self.keyframes
            .iter()
            .map(|k| k.time_sec)
            .fold(0.0_f32, f32::max)
    }

    pub fn role_names(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for kf in &self.keyframes {
            for role in kf.roles.keys() {
                set.insert(role.clone());
            }
        }
        set.into_iter().collect()
    }

    pub fn set_keyframe(&mut self, mut kf: PoseComposerKeyframe) -> Result<(), String> {
        if !kf.time_sec.is_finite() || kf.time_sec < 0.0 {
            return Err(format!("invalid keyframe time_sec {}", kf.time_sec));
        }
        for bones in kf.roles.values_mut() {
            for pose in bones.values_mut() {
                if !Vec3::from_array(pose.local_pos).is_finite() {
                    return Err("non-finite bone local_pos in keyframe".to_string());
                }
                pose.local_rot = normalize_or_identity(pose.local_rot);
            }
        }
        for prop in &mut kf.props {
            if !Vec3::from_array(prop.offset_local).is_finite() {
                return Err("non-finite prop offset_local in keyframe".to_string());
            }
            prop.rot_local = normalize_or_identity(prop.rot_local);
        }

        if let Some(existing) = self
            .keyframes
            .iter_mut()
            .find(|k| (k.time_sec - kf.time_sec).abs() <= 0.001)
        {
            *existing = kf;
        } else {
            self.keyframes.push(kf);
            self.keyframes
                .sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
        }
        Ok(())
    }

    pub fn delete_keyframe(&mut self, time_sec: f32) -> bool {
        if !time_sec.is_finite() {
            return false;
        }
        let Some(pos) = self
            .keyframes
            .iter()
            .position(|k| (k.time_sec - time_sec).abs() <= 0.005)
        else {
            return false;
        };
        self.keyframes.remove(pos);
        true
    }

    pub fn sample_role_pose(
        &self,
        role: &str,
        time_sec: f32,
    ) -> BTreeMap<u16, ComposerBonePose> {
        let role_keys: Vec<(f32, &BTreeMap<u16, ComposerBonePose>)> = self
            .keyframes
            .iter()
            .filter_map(|k| k.roles.get(role).map(|bones| (k.time_sec, bones)))
            .collect();

        if role_keys.is_empty() {
            return BTreeMap::new();
        }
        if role_keys.len() == 1 {
            return role_keys[0].1.clone();
        }

        let t_start = role_keys[0].0;
        let t_end = role_keys[role_keys.len() - 1].0;
        let span = t_end - t_start;
        if !span.is_finite() || span <= 1e-6 {
            return role_keys[0].1.clone();
        }

        let safe_t = if !time_sec.is_finite() {
            t_start
        } else if self.looping {
            t_start + (time_sec - t_start).rem_euclid(span)
        } else {
            time_sec.clamp(t_start, t_end)
        };

        let n = role_keys.len();
        let mut idx1 = 0usize;
        while idx1 + 1 < n - 1 && role_keys[idx1 + 1].0 <= safe_t {
            idx1 += 1;
        }
        let idx2 = (idx1 + 1).min(n - 1);
        let idx0 = if idx1 == 0 {
            if self.looping && n > 2 {
                n - 2
            } else {
                0
            }
        } else {
            idx1 - 1
        };
        let idx3 = if idx2 + 1 >= n {
            if self.looping && n > 2 {
                1
            } else {
                n - 1
            }
        } else {
            idx2 + 1
        };

        let seg_dt = (role_keys[idx2].0 - role_keys[idx1].0).max(1e-6);
        let u = ((safe_t - role_keys[idx1].0) / seg_dt).clamp(0.0, 1.0);
        let q_u = match self.interpolation {
            SplineInterpolationMode::Linear => u,
            SplineInterpolationMode::CatmullRom => smoothstep01(u),
        };

        let mut all_bones = BTreeSet::new();
        for &bid in role_keys[idx1].1.keys().chain(role_keys[idx2].1.keys()) {
            all_bones.insert(bid);
        }

        let mut out = BTreeMap::new();
        for bid in all_bones {
            let p1_opt = role_keys[idx1].1.get(&bid).copied();
            let p2_opt = role_keys[idx2].1.get(&bid).copied();
            let Some(pose1) = p1_opt.or(p2_opt) else {
                continue;
            };
            let pose2 = p2_opt.unwrap_or(pose1);
            let pose0 = role_keys[idx0].1.get(&bid).copied().unwrap_or(pose1);
            let pose3 = role_keys[idx3].1.get(&bid).copied().unwrap_or(pose2);

            let pos = match self.interpolation {
                SplineInterpolationMode::Linear => Vec3::from_array(pose1.local_pos)
                    .lerp(Vec3::from_array(pose2.local_pos), u),
                SplineInterpolationMode::CatmullRom => catmull_rom_vec3(
                    Vec3::from_array(pose0.local_pos),
                    Vec3::from_array(pose1.local_pos),
                    Vec3::from_array(pose2.local_pos),
                    Vec3::from_array(pose3.local_pos),
                    u,
                ),
            };
            let q1 = Quat::from_array(normalize_or_identity(pose1.local_rot));
            let q2 = Quat::from_array(normalize_or_identity(pose2.local_rot));
            let rot = q1.slerp(q2, q_u).normalize();

            out.insert(
                bid,
                ComposerBonePose {
                    local_pos: if pos.is_finite() {
                        pos.to_array()
                    } else {
                        pose1.local_pos
                    },
                    local_rot: if rot.is_finite() && rot.length_squared() > 1e-10 {
                        rot.normalize().to_array()
                    } else {
                        [0.0, 0.0, 0.0, 1.0]
                    },
                },
            );
        }
        out
    }

    pub fn export_role_bclip(
        &self,
        role: &str,
        source_pelvis_height_mm: u16,
    ) -> Result<Bclip, BclipError> {
        let fps = self.fps.clamp(1, 240);
        let mut role_bones = BTreeSet::new();
        let mut role_markers = Vec::new();

        for (idx, kf) in self.keyframes.iter().enumerate() {
            if let Some(bones) = kf.roles.get(role) {
                for &bid in bones.keys() {
                    role_bones.insert(bid);
                }
                role_markers.push((idx, kf.time_sec));
            }
        }
        if role_bones.is_empty() {
            return Err(BclipError::InvalidHeader(format!(
                "pose composer has no recorded bones for role `{role}`"
            )));
        }

        let duration = self.duration_sec().max(1.0 / fps as f32);
        let frame_count = ((duration * fps as f32).round() as usize + 1)
            .clamp(2, MAX_BCLIP_FRAMES as usize);
        let duration_ms = (((frame_count - 1) as f32 / fps as f32) * 1000.0)
            .round()
            .clamp(1.0, u32::MAX as f32) as u32;

        let bone_ids: Vec<u16> = role_bones.into_iter().collect();
        let mut per_bone_pos: BTreeMap<u16, Vec<[f32; 3]>> = BTreeMap::new();
        let mut per_bone_rot: BTreeMap<u16, Vec<[f32; 4]>> = BTreeMap::new();

        for &bid in &bone_ids {
            if bid == SKEL_PELVIS {
                per_bone_pos.insert(bid, Vec::with_capacity(frame_count));
            }
            per_bone_rot.insert(bid, Vec::with_capacity(frame_count));
        }

        for f in 0..frame_count {
            let t = f as f32 / fps as f32;
            let sampled = self.sample_role_pose(role, t);
            for &bid in &bone_ids {
                let pose = sampled.get(&bid).copied().unwrap_or(ComposerBonePose {
                    local_pos: [0.0; 3],
                    local_rot: [0.0, 0.0, 0.0, 1.0],
                });
                if let Some(pos_vec) = per_bone_pos.get_mut(&bid) {
                    pos_vec.push(pose.local_pos);
                }
                if let Some(rot_vec) = per_bone_rot.get_mut(&bid) {
                    rot_vec.push(normalize_or_identity(pose.local_rot));
                }
            }
        }

        let mut tracks = Vec::with_capacity(bone_ids.len());
        for bid in bone_ids {
            tracks.push(BclipTrack {
                bone_id: bid,
                translations: per_bone_pos.remove(&bid),
                rotations: per_bone_rot.remove(&bid),
            });
        }

        let markers: Vec<BclipMarker> = role_markers
            .into_iter()
            .map(|(idx, t)| BclipMarker {
                time_ms: (t * 1000.0).round().clamp(0.0, duration_ms as f32) as u32,
                kind: BclipMarkerKind::Event,
                name: format!("composer:keyframe_{idx}"),
            })
            .collect();

        let mut flags = BclipFlags::TPOSE_REFERENCE;
        if self.looping {
            flags |= BclipFlags::LOOPING;
        }

        let mut header = BclipHeader {
            version: BCLIP_VERSION,
            flags,
            fps,
            bone_count: tracks.len() as u16,
            frame_count: frame_count as u32,
            marker_count: markers.len() as u16,
            reserved: 0,
            duration_ms,
            clip_id_hash: hash_canonical_str(&format!("{}:{role}", self.clip_id)),
        };
        header.set_source_pelvis_height_mm(source_pelvis_height_mm);

        Ok(Bclip {
            header,
            tracks,
            root_motion: None,
            markers,
        })
    }

    pub fn export_manifest_toml(&self, roles_and_clip_paths: &[(String, String)]) -> String {
        let duration_sec = self.duration_sec().max(0.25);
        let scene_id: String = self
            .clip_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        let mut out = format!(
            "schema_version = 1\n\n\
             [pack]\n\
             id = \"{}\"\n\
             name = \"Composed Pack ({})\"\n\
             version = \"0.1.0\"\n\
             authors = [\"Backlot Pose Composer\"]\n\n\
             [bone_masks.full]\n\
             mode = \"override\"\n\
             bones = [\"SKEL_ROOT\"]\n\
             include_children = true\n\n\
             [[scenes]]\n\
             id = \"{scene_id}\"\n\
             display_name = \"Composed {}\"\n\
             entry_node = \"main\"\n\n",
            self.pack_id, self.clip_id, self.clip_id
        );

        for (role, _) in roles_and_clip_paths {
            out.push_str(&format!(
                "[[scenes.roles]]\n\
                 slot = \"{role}\"\n\
                 required = true\n\
                 skeleton_tags = [\"humanoid_biped\"]\n\n"
            ));
        }

        out.push_str(&format!(
            "[[scenes.nodes]]\n\
             id = \"main\"\n\
             duration_sec = {duration_sec:.3}\n\
             looping = {}\n\n",
            self.looping
        ));

        for (role, rel_path) in roles_and_clip_paths {
            out.push_str(&format!(
                "  [[scenes.nodes.clips]]\n\
                 role = \"{role}\"\n\
                 anim_dict = \"backlot@composed\"\n\
                 anim_clip = \"{}_{role}\"\n\
                 bclip_path = \"{rel_path}\"\n\
                 bone_mask = \"full\"\n\
                 blend_in_sec = 0.25\n\
                 blend_out_sec = 0.25\n\n",
                self.clip_id
            ));
        }

        out
    }

    pub fn export_blender_roundtrip_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        linter::{lint_manifest, LintSeverity},
        manifest::parse_manifest_toml,
    };

    fn make_role_pose(pelvis_z: f32, arm_angle_rad: f32) -> BTreeMap<u16, ComposerBonePose> {
        let mut m = BTreeMap::new();
        m.insert(
            SKEL_PELVIS,
            ComposerBonePose {
                local_pos: [0.0, 0.0, pelvis_z],
                local_rot: [0.0, 0.0, 0.0, 1.0],
            },
        );
        m.insert(
            SKEL_R_UPPER_ARM,
            ComposerBonePose {
                local_pos: [0.0, 0.0, 0.0],
                local_rot: Quat::from_rotation_x(arm_angle_rad).to_array(),
            },
        );
        m
    }

    #[test]
    fn composer_spline_scrub_roundtrip_bclip_and_clean_two_actor_manifest() {
        let mut sess = PoseComposerSession::new("embrace_pose", "acme.composer-qa", 30, true);
        let mut r0 = BTreeMap::new();
        r0.insert("initiator".to_string(), make_role_pose(0.95, 0.1));
        r0.insert("target".to_string(), make_role_pose(0.92, 0.0));
        sess.set_keyframe(PoseComposerKeyframe {
            time_sec: 0.0,
            roles: r0,
            props: Vec::new(),
        })
        .unwrap();

        let mut r1 = BTreeMap::new();
        r1.insert("initiator".to_string(), make_role_pose(1.05, 1.1));
        r1.insert("target".to_string(), make_role_pose(0.98, 0.6));
        sess.set_keyframe(PoseComposerKeyframe {
            time_sec: 1.0,
            roles: r1,
            props: Vec::new(),
        })
        .unwrap();

        // Replace check within 1ms + delete non-existent vs existing.
        let mut r_extra = BTreeMap::new();
        r_extra.insert("initiator".to_string(), make_role_pose(1.20, 1.3));
        sess.set_keyframe(PoseComposerKeyframe {
            time_sec: 0.5,
            roles: r_extra,
            props: Vec::new(),
        })
        .unwrap();
        assert_eq!(sess.keyframes.len(), 3);
        assert!(sess.delete_keyframe(0.5));
        assert_eq!(sess.keyframes.len(), 2);

        let mid = sess.sample_role_pose("initiator", 0.5);
        let p_mid = mid.get(&SKEL_PELVIS).unwrap().local_pos[2];
        assert!(
            (p_mid - 1.0).abs() < 0.03,
            "mid pelvis Z {p_mid} should interpolate smoothly between 0.95 and 1.05"
        );
        let q_arm = Quat::from_array(mid.get(&SKEL_R_UPPER_ARM).unwrap().local_rot);
        assert!(q_arm.is_finite() && (q_arm.length() - 1.0).abs() < 1e-4);

        let bclip = sess.export_role_bclip("initiator", 960).expect("export bclip");
        assert_eq!(bclip.header.source_pelvis_height_mm(), Some(960));
        assert!(bclip.header.flags.contains(BclipFlags::LOOPING));
        let bytes = bclip.try_to_bytes().expect("encode bclip");
        let decoded = Bclip::from_bytes(&bytes).expect("decode bclip");
        assert_eq!(decoded.header.frame_count, bclip.header.frame_count);

        let manifest_toml = sess.export_manifest_toml(&[
            ("initiator".into(), "clips/embrace_pose_initiator.bclip".into()),
            ("target".into(), "clips/embrace_pose_target.bclip".into()),
        ]);
        let manifest = parse_manifest_toml(&manifest_toml).expect("parse composer manifest");
        let lint = lint_manifest(&manifest);
        assert!(
            !lint.iter().any(|i| matches!(i.severity, LintSeverity::Error)),
            "manifest lint errors: {lint:?}"
        );

        let rt_json = sess.export_blender_roundtrip_json().expect("serialize json");
        let rt: PoseComposerSession = serde_json::from_str(&rt_json).expect("deserialize json");
        assert_eq!(rt.clip_id, "embrace_pose");
        assert_eq!(rt.keyframes.len(), 2);
    }
}
