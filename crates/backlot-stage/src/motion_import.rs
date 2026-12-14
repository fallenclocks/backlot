//! Contact-aware motion importer (Epic #27 / Tier 3 Phase 1).
//!
//! Parses standard BVH and lightweight SMPL / video-pose JSON captures, converts basis and units to
//! Backlot's canonical `z_up_rh` meters (`rage9_biped_v1`), detects foot/hand contacts, eliminates
//! planted foot-skate via analytic 2-bone leg IK without stretching bone lengths, clamps joint
//! rotations to physiological ROM bounds, synthesizes a full-body `InteractionMeshSpec`, and exports
//! binary `.bclip` + `lint_manifest`-clean `manifest.toml` scaffolds.

use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{
    bone_id_to_name, bone_name_to_id,
    bones::{
        SKEL_HEAD, SKEL_L_CALF, SKEL_L_CLAVICLE, SKEL_L_FOOT, SKEL_L_FOREARM, SKEL_L_HAND,
        SKEL_L_THIGH, SKEL_L_UPPER_ARM, SKEL_NECK_1, SKEL_PELVIS, SKEL_ROOT, SKEL_R_CALF,
        SKEL_R_CLAVICLE, SKEL_R_FOOT, SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_THIGH,
        SKEL_R_UPPER_ARM, SKEL_SPINE0, SKEL_SPINE1, SKEL_SPINE2, SKEL_SPINE3,
    },
    hash_canonical_str,
};
use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    bclip::{Bclip, BclipError, BclipFlags, BclipHeader, BclipMarker, BclipMarkerKind, BclipTrack, MAX_BCLIP_FRAMES},
    interaction_mesh::{
        BoneLengthConstraint, InteractionEdge, InteractionMeshSpec, InteractionNode, TetVolumeCell,
    },
};

mod mapping;
pub use mapping::DuplicateDestination;

pub const MAX_MOTION_IMPORT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_MOTION_JOINTS: usize = 256;

#[derive(Debug, Error)]
pub enum MotionImportError {
    #[error("motion capture payload size {len} bytes exceeds maximum {max} bytes")]
    Oversized { len: usize, max: usize },
    #[error("invalid motion capture format: {0}")]
    InvalidFormat(String),
    #[error("motion capture contains zero frames or joints")]
    EmptyMotion,
    #[error("frame count {count} exceeds maximum {max}")]
    TooManyFrames { count: usize, max: u32 },
    #[error("joint count {count} exceeds maximum {max}")]
    TooManyJoints { count: usize, max: usize },
    #[error("no source joints mapped onto canonical `rage9_biped_v1` skeleton")]
    NoMappedBones,
    #[error("bclip encoding error: {0}")]
    Bclip(#[from] BclipError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SourceUpAxis {
    #[default]
    YUpRh,
    ZUpRh,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MotionImportOptions {
    pub clip_id: String,
    pub up_axis: SourceUpAxis,
    pub scale_override: Option<f32>,
    pub target_fps: Option<u16>,
    pub looping: bool,
    pub eliminate_foot_skate: bool,
    pub enforce_rom_limits: bool,
    pub foot_contact_height_m: f32,
    pub foot_contact_speed_mps: f32,
    pub hand_contact_speed_mps: f32,
    pub hand_proximity_m: f32,
    /// Exact source joint name to canonical destination. Overrides name inference.
    #[serde(default)]
    pub joint_map: BTreeMap<String, String>,
    /// Each ordered chain must be present, unambiguous and connected by ancestry.
    #[serde(default)]
    pub required_chains: Vec<Vec<String>>,
}

impl Default for MotionImportOptions {
    fn default() -> Self {
        Self {
            clip_id: "imported_clip".to_string(),
            up_axis: SourceUpAxis::YUpRh,
            scale_override: None,
            target_fps: None,
            looping: false,
            eliminate_foot_skate: true,
            enforce_rom_limits: true,
            foot_contact_height_m: 0.065,
            foot_contact_speed_mps: 0.18,
            hand_contact_speed_mps: 0.15,
            hand_proximity_m: 0.18,
            joint_map: BTreeMap::new(),
            required_chains: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BvhChannel {
    Xposition,
    Yposition,
    Zposition,
    Xrotation,
    Yrotation,
    Zrotation,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedJoint {
    pub name: String,
    pub parent: Option<usize>,
    pub offset: Vec3,
    pub channels: Vec<BvhChannel>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParsedJointSample {
    pub local_pos: Option<Vec3>,
    pub local_rot: Quat,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedMotion {
    pub fps: f32,
    pub up_axis_hint: Option<SourceUpAxis>,
    pub joints: Vec<ParsedJoint>,
    pub frames: Vec<Vec<ParsedJointSample>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContactInterval {
    pub bone_id: u16,
    pub label: String,
    pub start_frame: usize,
    pub end_frame: usize,
    pub anchor_world: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MotionImportReport {
    pub clip_id: String,
    pub fps: u16,
    pub frame_count: u32,
    pub scale_used: f32,
    pub source_pelvis_height_mm: u16,
    pub mapped_bones: Vec<u16>,
    pub unmapped_joints: Vec<String>,
    #[serde(default)]
    pub unmapped_animated_joints: Vec<String>,
    #[serde(default)]
    pub duplicate_destinations: Vec<DuplicateDestination>,
    pub contact_intervals: Vec<ContactInterval>,
    pub pre_skate_max_mm: f32,
    pub post_skate_max_mm: f32,
    pub rom_clamps_applied: usize,
    pub interaction_mesh_nodes: usize,
    pub interaction_mesh_bones: usize,
    pub interaction_mesh_edges: usize,
    pub interaction_mesh_tets: usize,
}

#[derive(Debug, Clone)]
pub struct MotionImportResult {
    pub bclip: Bclip,
    pub interaction_mesh: InteractionMeshSpec,
    pub report: MotionImportReport,
}

/// Tokenize BVH ASCII text cleanly (treating `{` and `}` as isolated tokens even if attached).
fn tokenize_bvh(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for raw_line in input.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut cur = String::new();
        for ch in line.chars() {
            if ch == '{' || ch == '}' {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
                tokens.push(ch.to_string());
            } else if ch.is_whitespace() {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            } else {
                cur.push(ch);
            }
        }
        if !cur.is_empty() {
            tokens.push(cur);
        }
    }
    tokens
}

fn parse_finite_f32(tok: &str, ctx: &str) -> Result<f32, MotionImportError> {
    let v: f32 = tok
        .parse()
        .map_err(|_| MotionImportError::InvalidFormat(format!("invalid float '{tok}' for {ctx}")))?;
    if !v.is_finite() {
        return Err(MotionImportError::InvalidFormat(format!(
            "non-finite float '{tok}' for {ctx}"
        )));
    }
    Ok(v)
}

/// Parse a standard ASCII `.bvh` motion capture file into intermediate joints and per-frame samples.
pub fn parse_bvh_str(input: &str) -> Result<ParsedMotion, MotionImportError> {
    if input.len() > MAX_MOTION_IMPORT_BYTES {
        return Err(MotionImportError::Oversized {
            len: input.len(),
            max: MAX_MOTION_IMPORT_BYTES,
        });
    }

    let tokens = tokenize_bvh(input);
    if tokens.is_empty() {
        return Err(MotionImportError::EmptyMotion);
    }

    let mut idx = 0usize;
    let expect = |tokens: &[String], idx: &mut usize, expected: &str| -> Result<(), MotionImportError> {
        let tok = tokens
            .get(*idx)
            .ok_or_else(|| MotionImportError::InvalidFormat(format!("unexpected EOF expecting {expected}")))?;
        if tok.eq_ignore_ascii_case(expected) {
            *idx += 1;
            Ok(())
        } else {
            Err(MotionImportError::InvalidFormat(format!(
                "expected '{expected}', found '{tok}'"
            )))
        }
    };

    expect(&tokens, &mut idx, "HIERARCHY")?;

    let mut joints: Vec<ParsedJoint> = Vec::new();
    let mut stack: Vec<Option<usize>> = Vec::new(); // None indicates End Site scope

    while idx < tokens.len() {
        let kw = tokens[idx].as_str();
        if kw.eq_ignore_ascii_case("MOTION") {
            idx += 1;
            break;
        }
        if kw.eq_ignore_ascii_case("ROOT") || kw.eq_ignore_ascii_case("JOINT") {
            idx += 1;
            let name = tokens
                .get(idx)
                .ok_or_else(|| MotionImportError::InvalidFormat("missing joint name".to_string()))?
                .clone();
            idx += 1;
            expect(&tokens, &mut idx, "{")?;
            if joints.len() >= MAX_MOTION_JOINTS {
                return Err(MotionImportError::TooManyJoints {
                    count: joints.len() + 1,
                    max: MAX_MOTION_JOINTS,
                });
            }
            let parent = stack.iter().rev().flatten().copied().next();
            let joint_idx = joints.len();
            joints.push(ParsedJoint {
                name,
                parent,
                offset: Vec3::ZERO,
                channels: Vec::new(),
            });
            stack.push(Some(joint_idx));
        } else if kw.eq_ignore_ascii_case("End") {
            idx += 1;
            expect(&tokens, &mut idx, "Site")?;
            expect(&tokens, &mut idx, "{")?;
            stack.push(None);
        } else if kw == "}" {
            idx += 1;
            if stack.pop().is_none() {
                return Err(MotionImportError::InvalidFormat("unmatched '}' in HIERARCHY".to_string()));
            }
        } else if kw.eq_ignore_ascii_case("OFFSET") {
            idx += 1;
            if idx + 3 > tokens.len() {
                return Err(MotionImportError::InvalidFormat("truncated OFFSET".to_string()));
            }
            let ox = parse_finite_f32(&tokens[idx], "OFFSET x")?;
            let oy = parse_finite_f32(&tokens[idx + 1], "OFFSET y")?;
            let oz = parse_finite_f32(&tokens[idx + 2], "OFFSET z")?;
            idx += 3;
            if let Some(Some(j_idx)) = stack.last().copied() {
                joints[j_idx].offset = Vec3::new(ox, oy, oz);
            }
        } else if kw.eq_ignore_ascii_case("CHANNELS") {
            idx += 1;
            let count_tok = tokens
                .get(idx)
                .ok_or_else(|| MotionImportError::InvalidFormat("missing CHANNELS count".to_string()))?;
            let ch_count: usize = count_tok.parse().map_err(|_| {
                MotionImportError::InvalidFormat(format!("invalid CHANNELS count '{count_tok}'"))
            })?;
            idx += 1;
            let Some(Some(j_idx)) = stack.last().copied() else {
                return Err(MotionImportError::InvalidFormat(
                    "CHANNELS specified outside ROOT/JOINT".to_string(),
                ));
            };
            if idx + ch_count > tokens.len() {
                return Err(MotionImportError::InvalidFormat("truncated CHANNELS list".to_string()));
            }
            for _ in 0..ch_count {
                let c = match tokens[idx].to_ascii_lowercase().as_str() {
                    "xposition" => BvhChannel::Xposition,
                    "yposition" => BvhChannel::Yposition,
                    "zposition" => BvhChannel::Zposition,
                    "xrotation" => BvhChannel::Xrotation,
                    "yrotation" => BvhChannel::Yrotation,
                    "zrotation" => BvhChannel::Zrotation,
                    other => {
                        return Err(MotionImportError::InvalidFormat(format!(
                            "unsupported BVH channel '{other}'"
                        )));
                    }
                };
                joints[j_idx].channels.push(c);
                idx += 1;
            }
        } else {
            return Err(MotionImportError::InvalidFormat(format!(
                "unexpected BVH token '{kw}' before MOTION"
            )));
        }
    }

    if joints.is_empty() {
        return Err(MotionImportError::EmptyMotion);
    }

    // Parse MOTION section (`Frames:` and `Frame Time:`).
    expect(&tokens, &mut idx, "Frames:")?;
    let frames_tok = tokens
        .get(idx)
        .ok_or_else(|| MotionImportError::InvalidFormat("missing frame count".to_string()))?;
    let frame_count: usize = frames_tok
        .parse()
        .map_err(|_| MotionImportError::InvalidFormat(format!("invalid Frames '{frames_tok}'")))?;
    idx += 1;
    if frame_count == 0 {
        return Err(MotionImportError::EmptyMotion);
    }
    if frame_count > MAX_BCLIP_FRAMES as usize {
        return Err(MotionImportError::TooManyFrames {
            count: frame_count,
            max: MAX_BCLIP_FRAMES,
        });
    }

    expect(&tokens, &mut idx, "Frame")?;
    expect(&tokens, &mut idx, "Time:")?;
    let ft_tok = tokens
        .get(idx)
        .ok_or_else(|| MotionImportError::InvalidFormat("missing Frame Time".to_string()))?;
    let frame_time = parse_finite_f32(ft_tok, "Frame Time")?;
    idx += 1;
    let fps = if frame_time > 1e-5 {
        (1.0 / frame_time).clamp(1.0, 240.0)
    } else {
        30.0
    };

    let channels_per_frame: usize = joints.iter().map(|j| j.channels.len()).sum();
    if channels_per_frame == 0 {
        return Err(MotionImportError::InvalidFormat(
            "BVH skeleton declares 0 channels".to_string(),
        ));
    }

    let mut frames = Vec::with_capacity(frame_count);
    for f in 0..frame_count {
        if idx + channels_per_frame > tokens.len() {
            return Err(MotionImportError::InvalidFormat(format!(
                "truncated BVH motion data at frame {f}"
            )));
        }
        let mut frame_samples = Vec::with_capacity(joints.len());
        for j in &joints {
            let mut pos_xyz = [0.0_f32; 3];
            let mut has_pos = false;
            let mut rot = Quat::IDENTITY;
            for &ch in &j.channels {
                let val = parse_finite_f32(&tokens[idx], "BVH motion value")?;
                idx += 1;
                match ch {
                    BvhChannel::Xposition => {
                        pos_xyz[0] = val;
                        has_pos = true;
                    }
                    BvhChannel::Yposition => {
                        pos_xyz[1] = val;
                        has_pos = true;
                    }
                    BvhChannel::Zposition => {
                        pos_xyz[2] = val;
                        has_pos = true;
                    }
                    BvhChannel::Xrotation => {
                        rot = (rot * Quat::from_rotation_x(val.to_radians())).normalize();
                    }
                    BvhChannel::Yrotation => {
                        rot = (rot * Quat::from_rotation_y(val.to_radians())).normalize();
                    }
                    BvhChannel::Zrotation => {
                        rot = (rot * Quat::from_rotation_z(val.to_radians())).normalize();
                    }
                }
            }
            frame_samples.push(ParsedJointSample {
                local_pos: has_pos.then_some(Vec3::from_array(pos_xyz)),
                local_rot: rot,
            });
        }
        frames.push(frame_samples);
    }

    Ok(ParsedMotion {
        fps,
        up_axis_hint: None,
        joints,
        frames,
    })
}

#[derive(Debug, Deserialize)]
struct PoseJsonJoint {
    name: String,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    offset: [f32; 3],
}

#[derive(Debug, Deserialize)]
struct PoseJsonFrame {
    #[serde(default)]
    root_pos: Option<[f32; 3]>,
    #[serde(default)]
    rotations: BTreeMap<String, [f32; 4]>,
    #[serde(default)]
    axis_angle: BTreeMap<String, [f32; 3]>,
}

#[derive(Debug, Deserialize)]
struct PoseJsonDocument {
    #[serde(default = "default_json_fps")]
    fps: f32,
    #[serde(default)]
    up_axis: Option<String>,
    joints: Vec<PoseJsonJoint>,
    frames: Vec<PoseJsonFrame>,
}

fn default_json_fps() -> f32 {
    30.0
}

fn axis_angle_to_quat(aa: [f32; 3]) -> Result<Quat, MotionImportError> {
    let v = Vec3::from_array(aa);
    if !v.is_finite() {
        return Err(MotionImportError::InvalidFormat(
            "non-finite axis_angle value".to_string(),
        ));
    }
    let angle = v.length();
    if angle <= 1e-7 {
        Ok(Quat::IDENTITY)
    } else {
        Ok(Quat::from_axis_angle(v / angle, angle).normalize())
    }
}

/// Parse a lightweight SMPL / video-pose JSON sequence into intermediate joints and per-frame samples.
pub fn parse_pose_json_str(input: &str) -> Result<ParsedMotion, MotionImportError> {
    if input.len() > MAX_MOTION_IMPORT_BYTES {
        return Err(MotionImportError::Oversized {
            len: input.len(),
            max: MAX_MOTION_IMPORT_BYTES,
        });
    }
    let doc: PoseJsonDocument = serde_json::from_str(input)
        .map_err(|e| MotionImportError::InvalidFormat(format!("invalid pose JSON: {e}")))?;

    if doc.joints.is_empty() || doc.frames.is_empty() {
        return Err(MotionImportError::EmptyMotion);
    }
    if doc.joints.len() > MAX_MOTION_JOINTS {
        return Err(MotionImportError::TooManyJoints {
            count: doc.joints.len(),
            max: MAX_MOTION_JOINTS,
        });
    }
    if doc.frames.len() > MAX_BCLIP_FRAMES as usize {
        return Err(MotionImportError::TooManyFrames {
            count: doc.frames.len(),
            max: MAX_BCLIP_FRAMES,
        });
    }

    let up_axis_hint = match doc.up_axis.as_deref().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("y") | Some("y_up") | Some("yup") => Some(SourceUpAxis::YUpRh),
        Some("z") | Some("z_up") | Some("zup") => Some(SourceUpAxis::ZUpRh),
        Some(other) => {
            return Err(MotionImportError::InvalidFormat(format!(
                "unsupported JSON up_axis '{other}' (expected 'y' or 'z')"
            )));
        }
        None => None,
    };

    let mut name_to_idx: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, j) in doc.joints.iter().enumerate() {
        name_to_idx.insert(j.name.clone(), idx);
    }

    let mut joints = Vec::with_capacity(doc.joints.len());
    for (idx, j) in doc.joints.iter().enumerate() {
        let offset = Vec3::from_array(j.offset);
        if !offset.is_finite() {
            return Err(MotionImportError::InvalidFormat(format!(
                "non-finite offset on joint '{}'",
                j.name
            )));
        }
        let parent = if let Some(p_name) = &j.parent {
            let p_idx = *name_to_idx.get(p_name).ok_or_else(|| {
                MotionImportError::InvalidFormat(format!(
                    "joint '{}' references unknown parent '{p_name}'",
                    j.name
                ))
            })?;
            if p_idx >= idx {
                return Err(MotionImportError::InvalidFormat(format!(
                    "joint '{}' parent '{p_name}' must appear earlier in joints array",
                    j.name
                )));
            }
            Some(p_idx)
        } else {
            None
        };
        joints.push(ParsedJoint {
            name: j.name.clone(),
            parent,
            offset,
            channels: Vec::new(),
        });
    }

    let mut frames = Vec::with_capacity(doc.frames.len());
    for frame in &doc.frames {
        let root_pos = match frame.root_pos {
            Some(p) => {
                let v = Vec3::from_array(p);
                if !v.is_finite() {
                    return Err(MotionImportError::InvalidFormat(
                        "non-finite root_pos in pose JSON".to_string(),
                    ));
                }
                Some(v)
            }
            None => None,
        };
        let mut samples = Vec::with_capacity(joints.len());
        for (j_idx, j) in joints.iter().enumerate() {
            let local_rot = if let Some(&raw_q) = frame.rotations.get(&j.name) {
                let q = Quat::from_xyzw(raw_q[0], raw_q[1], raw_q[2], raw_q[3]);
                if !q.is_finite() {
                    return Err(MotionImportError::InvalidFormat(format!(
                        "non-finite quaternion for joint '{}'",
                        j.name
                    )));
                }
                if q.length_squared() > 1e-10 {
                    q.normalize()
                } else {
                    Quat::IDENTITY
                }
            } else if let Some(&aa) = frame.axis_angle.get(&j.name) {
                axis_angle_to_quat(aa)?
            } else {
                Quat::IDENTITY
            };
            samples.push(ParsedJointSample {
                local_pos: if j_idx == 0 { root_pos } else { None },
                local_rot,
            });
        }
        frames.push(samples);
    }

    let fps = if doc.fps.is_finite() && doc.fps > 1e-3 {
        doc.fps.clamp(1.0, 240.0)
    } else {
        30.0
    };

    Ok(ParsedMotion {
        fps,
        up_axis_hint,
        joints,
        frames,
    })
}

/// Normalize a source joint name and map Mixamo, CMU BVH, SMPL-24, Rigify, or `SKEL_*`
/// skeletons onto Backlot's canonical `rage9_biped_v1` bone IDs.
pub fn map_source_joint_to_canonical(name: &str) -> Option<u16> {
    let trimmed = name.trim();
    if let Some(exact) = bone_name_to_id(trimmed) {
        return Some(exact);
    }

    // Strip common rig prefixes (repeatedly in case of nested namespace + prefix).
    let mut s = trimmed;
    let prefixes = [
        "mixamorig:",
        "mixamorig1:",
        "mixamorig2:",
        "Bip01_",
        "Bip01 ",
        "Bip001_",
        "Bip001 ",
        "ValveBiped.",
        "ValveBiped_",
        "def-",
        "DEF-",
        "ORG-",
        "MCH-",
        "J_Bip_C_",
        "J_Bip_L_",
        "J_Bip_R_",
    ];
    loop {
        let mut changed = false;
        for p in prefixes {
            if let Some(rest) = s.strip_prefix(p) {
                s = rest;
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    // Check dot/slash/colon namespace again (e.g. `armature:Hips`).
    if let Some((_, rhs)) = s.rsplit_once(':') {
        s = rhs;
    }

    // Detect `J_Bip_L_` / `J_Bip_R_` side marker from original trimmed name if stripped.
    let orig_lower = trimmed.to_ascii_lowercase();
    let norm: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();

    if let Some(id) = map_normalized_name(&norm, &orig_lower) {
        return Some(id);
    }
    None
}

fn infer_side(norm: &str, orig_lower: &str) -> Option<bool> {
    // Returns Some(true) for left, Some(false) for right.
    if orig_lower.contains("_l_")
        || orig_lower.starts_with("j_bip_l_")
        || norm.starts_with("left")
        || norm.starts_with("l_")
        || norm.ends_with(".l")
        || (norm.len() > 2 && norm.starts_with('l') && matches!(&norm[1..], "thigh" | "calf" | "foot" | "upperarm" | "forearm" | "hand" | "clavicle" | "shoulder" | "elbow" | "wrist" | "hip" | "knee" | "ankle" | "uppleg" | "upleg" | "leg" | "arm" | "clav"))
        || norm.ends_with("left")
        || norm.ends_with("l") && matches!(&norm[..norm.len() - 1], "thigh" | "shin" | "calf" | "foot" | "upperarm" | "forearm" | "hand" | "shoulder" | "clavicle" | "hip" | "knee" | "ankle" | "wrist" | "elbow")
    {
        return Some(true);
    }
    if orig_lower.contains("_r_")
        || orig_lower.starts_with("j_bip_r_")
        || norm.starts_with("right")
        || norm.starts_with("r_")
        || norm.ends_with(".r")
        || (norm.len() > 2 && norm.starts_with('r') && matches!(&norm[1..], "thigh" | "calf" | "foot" | "upperarm" | "forearm" | "hand" | "clavicle" | "shoulder" | "elbow" | "wrist" | "hip" | "knee" | "ankle" | "uppleg" | "upleg" | "leg" | "arm" | "clav"))
        || norm.ends_with("right")
        || norm.ends_with("r") && matches!(&norm[..norm.len() - 1], "thigh" | "shin" | "calf" | "foot" | "upperarm" | "forearm" | "hand" | "shoulder" | "clavicle" | "hip" | "knee" | "ankle" | "wrist" | "elbow")
    {
        return Some(false);
    }
    None
}

fn map_normalized_name(norm: &str, orig_lower: &str) -> Option<u16> {
    match norm {
        "root" | "skelroot" | "reference" | "armature" => return Some(SKEL_ROOT),
        "pelvis" | "hips" | "hip" | "skelpelvis" | "cog" => return Some(SKEL_PELVIS),
        "spine" | "spine0" | "skelspine0" | "abdomen" | "waist" => return Some(SKEL_SPINE0),
        "spine1" | "skelspine1" | "lowerback" | "chestlower" => return Some(SKEL_SPINE1),
        "spine2" | "skelspine2" | "chest" | "torso" => return Some(SKEL_SPINE2),
        "spine3" | "skelspine3" | "upperchest" | "chestupper" => return Some(SKEL_SPINE3),
        "neck" | "neck1" | "skelneck1" => return Some(SKEL_NECK_1),
        "head" | "skelhead" => return Some(SKEL_HEAD),
        _ => {}
    }

    // Strip side tokens to classify limb segment uniformly.
    let is_left = infer_side(norm, orig_lower)?;
    let strip_side = norm
        .trim_start_matches("left")
        .trim_start_matches("right")
        .trim_end_matches("left")
        .trim_end_matches("right");
    let core = if strip_side == norm {
        if norm.starts_with('l') || norm.starts_with('r') {
            &norm[1..]
        } else if norm.ends_with('l') || norm.ends_with('r') {
            &norm[..norm.len() - 1]
        } else {
            norm
        }
    } else {
        strip_side
    };

    match (core, is_left) {
        ("clavicle" | "collar" | "clav" | "shoulderinner" | "skelclavicle" | "skelclav", true) => {
            Some(SKEL_L_CLAVICLE)
        }
        ("clavicle" | "collar" | "clav" | "shoulderinner" | "skelclavicle" | "skelclav", false) => {
            Some(SKEL_R_CLAVICLE)
        }
        ("shoulder" | "upperarm" | "arm" | "uparm" | "armupper" | "skelupperarm", true) => {
            Some(SKEL_L_UPPER_ARM)
        }
        ("shoulder" | "upperarm" | "arm" | "uparm" | "armupper" | "skelupperarm", false) => {
            Some(SKEL_R_UPPER_ARM)
        }
        ("forearm" | "elbow" | "lowerarm" | "armlower" | "skelforearm", true) => {
            Some(SKEL_L_FOREARM)
        }
        ("forearm" | "elbow" | "lowerarm" | "armlower" | "skelforearm", false) => {
            Some(SKEL_R_FOREARM)
        }
        ("hand" | "wrist" | "skelhand", true) => Some(SKEL_L_HAND),
        ("hand" | "wrist" | "skelhand", false) => Some(SKEL_R_HAND),
        ("hip" | "thigh" | "upleg" | "uppleg" | "thighupper" | "skelthigh", true) => {
            Some(SKEL_L_THIGH)
        }
        ("hip" | "thigh" | "upleg" | "uppleg" | "thighupper" | "skelthigh", false) => {
            Some(SKEL_R_THIGH)
        }
        ("knee" | "calf" | "leg" | "shin" | "lowerleg" | "skelcalf", true) => Some(SKEL_L_CALF),
        ("knee" | "calf" | "leg" | "shin" | "lowerleg" | "skelcalf", false) => Some(SKEL_R_CALF),
        ("foot" | "ankle" | "skelfoot", true) => Some(SKEL_L_FOOT),
        ("foot" | "ankle" | "skelfoot", false) => Some(SKEL_R_FOOT),
        _ => None,
    }
}

#[inline]
fn basis_transform(up_axis: SourceUpAxis) -> (Mat3, Quat) {
    match up_axis {
        SourceUpAxis::YUpRh => {
            // Right-handed +90 deg X rotation mapping (x, y, z)_YUp -> (x, -z, y)_ZUp (det = +1).
            let q = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
            (Mat3::from_quat(q), q)
        }
        SourceUpAxis::ZUpRh => (Mat3::IDENTITY, Quat::IDENTITY),
    }
}

#[derive(Debug, Clone)]
struct WorldFkFrame {
    pos: Vec<Vec3>,
    rot: Vec<Quat>,
}

fn compute_fk_frame(
    joints: &[ParsedJoint],
    sample: &[ParsedJointSample],
    root_pos_override_only: bool,
) -> WorldFkFrame {
    let n = joints.len();
    let mut pos = vec![Vec3::ZERO; n];
    let mut rot = vec![Quat::IDENTITY; n];

    for i in 0..n {
        let j = &joints[i];
        let s = &sample[i];
        let local_t = if root_pos_override_only && j.parent.is_some() {
            j.offset
        } else {
            s.local_pos.unwrap_or(j.offset)
        };
        if let Some(p) = j.parent {
            pos[i] = pos[p] + rot[p] * local_t;
            rot[i] = (rot[p] * s.local_rot).normalize();
        } else {
            pos[i] = local_t;
            rot[i] = s.local_rot.normalize();
        }
    }

    WorldFkFrame { pos, rot }
}

fn detect_auto_scale(
    joints: &[ParsedJoint],
    first_frame: &[ParsedJointSample],
    canonical_map: &[Option<u16>],
    rot_m: Mat3,
    rot_q: Quat,
) -> f32 {
    let mut scaled_joints = joints.to_vec();
    let mut scaled_sample = first_frame.to_vec();
    for (j, s) in scaled_joints.iter_mut().zip(scaled_sample.iter_mut()) {
        j.offset = rot_m * j.offset;
        s.local_pos = s.local_pos.map(|p| rot_m * p);
        s.local_rot = (rot_q * s.local_rot * rot_q.conjugate()).normalize();
    }
    let fk = compute_fk_frame(&scaled_joints, &scaled_sample, false);

    let pelvis_z = canonical_map
        .iter()
        .position(|&c| c == Some(SKEL_PELVIS))
        .map(|i| fk.pos[i].z);
    let foot_z = canonical_map
        .iter()
        .enumerate()
        .filter_map(|(i, c)| matches!(c, Some(SKEL_L_FOOT | SKEL_R_FOOT)).then_some(fk.pos[i].z))
        .fold(f32::INFINITY, f32::min);

    let span = if let (Some(pz), true) = (pelvis_z, foot_z.is_finite()) {
        (pz - foot_z).abs()
    } else {
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        for &p in &fk.pos {
            min_z = min_z.min(p.z);
            max_z = max_z.max(p.z);
        }
        (max_z - min_z).abs()
    };

    if span > 250.0 {
        0.001 // millimeters -> meters
    } else if span > 2.5 {
        0.01 // centimeters -> meters
    } else {
        1.0 // already meters
    }
}

/// Resample parsed frames to `target_fps` via shortest-arc slerp and linear translation blend.
fn resample_frames(
    frames: &[Vec<ParsedJointSample>],
    src_fps: f32,
    target_fps: u16,
) -> Vec<Vec<ParsedJointSample>> {
    if frames.len() <= 1 || (src_fps - target_fps as f32).abs() < 0.5 {
        return frames.to_vec();
    }
    let duration_sec = (frames.len() - 1) as f32 / src_fps;
    let new_count = ((duration_sec * target_fps as f32).round() as usize + 1)
        .clamp(1, MAX_BCLIP_FRAMES as usize);
    let joints_len = frames[0].len();
    let mut out = Vec::with_capacity(new_count);

    for nf in 0..new_count {
        let t_norm = if new_count == 1 {
            0.0
        } else {
            (nf as f32 / (new_count - 1) as f32) * (frames.len() - 1) as f32
        };
        let f0 = (t_norm.floor() as usize).min(frames.len() - 1);
        let f1 = (f0 + 1).min(frames.len() - 1);
        let alpha = t_norm - f0 as f32;

        let mut row = Vec::with_capacity(joints_len);
        for j in 0..joints_len {
            let a = frames[f0][j];
            let b = frames[f1][j];
            let local_pos = match (a.local_pos, b.local_pos) {
                (Some(pa), Some(pb)) => Some(pa.lerp(pb, alpha)),
                (Some(pa), None) => Some(pa),
                (None, Some(pb)) => Some(pb),
                (None, None) => None,
            };
            let local_rot = a.local_rot.slerp(b.local_rot, alpha).normalize();
            row.push(ParsedJointSample {
                local_pos,
                local_rot,
            });
        }
        out.push(row);
    }
    out
}

fn find_contiguous_runs(flags: &[bool], min_len: usize) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut start: Option<usize> = None;
    for (i, &on) in flags.iter().enumerate() {
        if on {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take() {
            if i - s >= min_len {
                runs.push((s, i - 1));
            }
        }
    }
    if let Some(s) = start {
        if flags.len() - s >= min_len {
            runs.push((s, flags.len() - 1));
        }
    }
    runs
}

#[inline]
fn smoothstep01(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Analytic 2-bone leg IK in world space matching desired `ankle_target` while keeping upper/lower
/// limb bone lengths fixed and preserving the knee pole plane.
fn solve_two_bone_leg_local_rotations(
    hip_world: Vec3,
    knee_world: Vec3,
    ankle_world: Vec3,
    ankle_target: Vec3,
    parent_rot_hip: Quat,
    old_rot_hip: Quat,
    old_rot_knee: Quat,
) -> Option<(Quat, Quat)> {
    let u0 = knee_world - hip_world;
    let v0 = ankle_world - knee_world;
    let l1 = u0.length();
    let l2 = v0.length();
    if l1 <= 1e-4 || l2 <= 1e-4 {
        return None;
    }

    let to_target = ankle_target - hip_world;
    let dist_raw = to_target.length();
    if dist_raw <= 1e-5 {
        return None;
    }
    let dir_target = to_target / dist_raw;
    let min_reach = (l1 - l2).abs() + 1e-4;
    let max_reach = (l1 + l2) - 1e-4;
    if max_reach <= min_reach {
        return None;
    }
    let d = dist_raw.clamp(min_reach, max_reach);

    // Law of cosines for hip interior angle.
    let cos_hip = ((l1 * l1 + d * d - l2 * l2) / (2.0 * l1 * d)).clamp(-1.0, 1.0);
    let sin_hip = (1.0 - cos_hip * cos_hip).max(0.0).sqrt();

    // Derive knee bend normal orthogonal to `dir_target` using current knee offset.
    let cur_span = ankle_world - hip_world;
    let cur_pole = knee_world - (hip_world + cur_span * 0.5);
    let mut perp = cur_pole - dir_target * cur_pole.dot(dir_target);
    if perp.length_squared() <= 1e-8 {
        // Fallback anterior knee bend (-Y forward in z_up_rh).
        let fwd = Vec3::new(0.0, -1.0, 0.0);
        perp = fwd - dir_target * fwd.dot(dir_target);
        if perp.length_squared() <= 1e-8 {
            perp = Vec3::X;
        }
    }
    let pole_dir = perp.normalize();

    let desired_knee = hip_world + (dir_target * cos_hip + pole_dir * sin_hip) * l1;
    let desired_ankle = hip_world + dir_target * d;
    let u1 = (desired_knee - hip_world).normalize();
    let v1 = (desired_ankle - desired_knee).normalize();

    let q_hip_delta = Quat::from_rotation_arc(u0.normalize(), u1);
    let new_world_hip = (q_hip_delta * old_rot_hip).normalize();
    let v0_after_hip = (q_hip_delta * v0).normalize();
    let q_knee_delta = Quat::from_rotation_arc(v0_after_hip, v1);
    let new_world_knee = (q_knee_delta * (q_hip_delta * old_rot_knee)).normalize();

    let new_local_hip = (parent_rot_hip.conjugate() * new_world_hip).normalize();
    let new_local_knee = (new_world_hip.conjugate() * new_world_knee).normalize();
    Some((new_local_hip, new_local_knee))
}

fn rom_limit_deg(canonical_bone_id: u16) -> Option<f32> {
    match canonical_bone_id {
        SKEL_SPINE0 | SKEL_SPINE1 | SKEL_SPINE2 | SKEL_SPINE3 => Some(45.0),
        SKEL_NECK_1 | SKEL_HEAD => Some(75.0),
        SKEL_L_CLAVICLE | SKEL_R_CLAVICLE => Some(40.0),
        SKEL_L_UPPER_ARM | SKEL_R_UPPER_ARM => Some(165.0),
        SKEL_L_FOREARM | SKEL_R_FOREARM => Some(155.0),
        SKEL_L_HAND | SKEL_R_HAND => Some(95.0),
        SKEL_L_THIGH | SKEL_R_THIGH => Some(135.0),
        SKEL_L_CALF | SKEL_R_CALF => Some(150.0),
        SKEL_L_FOOT | SKEL_R_FOOT => Some(85.0),
        _ => None,
    }
}

fn clamp_rotation_angle_deg(q: Quat, max_deg: f32) -> (Quat, bool) {
    let mut u = if q.is_finite() && q.length_squared() > 1e-10 {
        q.normalize()
    } else {
        return (Quat::IDENTITY, true);
    };
    if u.w < 0.0 {
        u = -u;
    }
    let (axis, angle) = u.to_axis_angle();
    let max_rad = max_deg.to_radians();
    if angle > max_rad + 1e-4 && axis.is_finite() {
        (Quat::from_axis_angle(axis, max_rad).normalize(), true)
    } else {
        (u, false)
    }
}

fn find_joint_for_bone(canonical_map: &[Option<u16>], bone_id: u16) -> Option<usize> {
    canonical_map.iter().position(|&c| c == Some(bone_id))
}

fn measure_foot_skate_max_mm(
    fk_frames: &[WorldFkFrame],
    canonical_map: &[Option<u16>],
    intervals: &[ContactInterval],
) -> f32 {
    let mut max_mm = 0.0_f32;
    for iv in intervals {
        if iv.bone_id != SKEL_L_FOOT && iv.bone_id != SKEL_R_FOOT {
            continue;
        }
        let Some(j_idx) = find_joint_for_bone(canonical_map, iv.bone_id) else {
            continue;
        };
        let anchor = Vec3::from_array(iv.anchor_world);
        for f in iv.start_frame..=iv.end_frame {
            if let Some(frame) = fk_frames.get(f) {
                let p = frame.pos[j_idx];
                let xy_drift = Vec3::new(p.x - anchor.x, p.y - anchor.y, 0.0).length();
                max_mm = max_mm.max(xy_drift * 1000.0);
            }
        }
    }
    max_mm
}

fn build_interaction_mesh_from_frame(
    joints: &[ParsedJoint],
    canonical_map: &[Option<u16>],
    fk: &WorldFkFrame,
    pinned_bones: &BTreeSet<u16>,
) -> InteractionMeshSpec {
    // Map each unique canonical bone -> dense node index inside InteractionMeshSpec.
    let mut bone_to_node: BTreeMap<u16, usize> = BTreeMap::new();
    let mut joint_for_node: Vec<usize> = Vec::new();
    let mut nodes: Vec<InteractionNode> = Vec::new();

    for (j_idx, cid_opt) in canonical_map.iter().enumerate() {
        let Some(cid) = *cid_opt else {
            continue;
        };
        if bone_to_node.contains_key(&cid) {
            continue;
        }
        let pos = fk.pos[j_idx];
        let inv_mass = if pinned_bones.contains(&cid) { 0.0 } else { 1.0 };
        let node_idx = nodes.len();
        nodes.push(InteractionNode {
            id: cid,
            rest_pos: pos,
            target_pos: pos,
            inv_mass,
            limb_radius_m: match cid {
                SKEL_PELVIS | SKEL_SPINE2 => 0.12,
                SKEL_L_FOOT | SKEL_R_FOOT | SKEL_L_HAND | SKEL_R_HAND => 0.045,
                _ => 0.06,
            },
        });
        bone_to_node.insert(cid, node_idx);
        joint_for_node.push(j_idx);
    }

    let mut bones: Vec<BoneLengthConstraint> = Vec::new();
    for (&cid, &node_idx) in &bone_to_node {
        let j_idx = joint_for_node[node_idx];
        let mut cursor = joints[j_idx].parent;
        while let Some(p_idx) = cursor {
            if let Some(p_cid) = canonical_map[p_idx] {
                if p_cid != cid {
                    if let Some(&p_node) = bone_to_node.get(&p_cid) {
                        let rest_len_m = nodes[node_idx].rest_pos.distance(nodes[p_node].rest_pos);
                        if rest_len_m > 1e-4 {
                            bones.push(BoneLengthConstraint {
                                a: p_node,
                                b: node_idx,
                                rest_len_m,
                            });
                        }
                    }
                    break;
                }
            }
            cursor = joints[p_idx].parent;
        }
    }

    let relational_pairs: &[(u16, u16, f32)] = &[
        (SKEL_L_HAND, SKEL_R_HAND, 0.7),
        (SKEL_L_HAND, SKEL_PELVIS, 0.6),
        (SKEL_R_HAND, SKEL_PELVIS, 0.6),
        (SKEL_L_HAND, SKEL_HEAD, 0.55),
        (SKEL_R_HAND, SKEL_HEAD, 0.55),
        (SKEL_L_FOOT, SKEL_R_FOOT, 0.8),
        (SKEL_L_FOOT, SKEL_PELVIS, 0.65),
        (SKEL_R_FOOT, SKEL_PELVIS, 0.65),
        (SKEL_HEAD, SKEL_PELVIS, 0.75),
    ];
    let mut edges = Vec::new();
    for &(a_id, b_id, w) in relational_pairs {
        if let (Some(&na), Some(&nb)) = (bone_to_node.get(&a_id), bone_to_node.get(&b_id)) {
            edges.push(InteractionEdge {
                a: na,
                b: nb,
                rest_delta: nodes[nb].rest_pos - nodes[na].rest_pos,
                weight: w,
                preserve_direction: true,
            });
        }
    }

    let rest_positions: Vec<Vec3> = nodes.iter().map(|n| n.rest_pos).collect();
    let tet_tuples: &[[u16; 4]] = &[
        [SKEL_PELVIS, SKEL_SPINE3, SKEL_L_HAND, SKEL_R_HAND],
        [SKEL_PELVIS, SKEL_SPINE2, SKEL_L_HAND, SKEL_R_HAND],
        [SKEL_PELVIS, SKEL_HEAD, SKEL_L_HAND, SKEL_R_HAND],
        [SKEL_PELVIS, SKEL_SPINE3, SKEL_L_FOOT, SKEL_R_FOOT],
        [SKEL_PELVIS, SKEL_SPINE2, SKEL_L_FOOT, SKEL_R_FOOT],
        [SKEL_SPINE2, SKEL_HEAD, SKEL_L_UPPER_ARM, SKEL_R_UPPER_ARM],
        [SKEL_SPINE2, SKEL_HEAD, SKEL_L_CALF, SKEL_R_CALF],
        [SKEL_PELVIS, SKEL_L_THIGH, SKEL_L_CALF, SKEL_L_HAND],
        [SKEL_PELVIS, SKEL_R_THIGH, SKEL_R_CALF, SKEL_R_HAND],
    ];
    let mut tets = Vec::new();
    for tup in tet_tuples {
        if let (Some(&i0), Some(&i1), Some(&i2), Some(&i3)) = (
            bone_to_node.get(&tup[0]),
            bone_to_node.get(&tup[1]),
            bone_to_node.get(&tup[2]),
            bone_to_node.get(&tup[3]),
        ) {
            if let Some(cell) = TetVolumeCell::from_rest_positions([i0, i1, i2, i3], &rest_positions, 0.15) {
                tets.push(cell);
            }
        }
    }

    InteractionMeshSpec {
        nodes,
        bones,
        edges,
        tets,
        obstacles: Vec::new(),
    }
}

/// Convert a parsed motion capture onto `rage9_biped_v1`, eliminate foot skate, clamp ROM,
/// synthesize an Interaction-Mesh graph, and pack into a binary-ready `Bclip`.
pub fn import_motion_to_bclip(
    parsed: &ParsedMotion,
    opts: &MotionImportOptions,
) -> Result<MotionImportResult, MotionImportError> {
    if parsed.joints.is_empty() || parsed.frames.is_empty() {
        return Err(MotionImportError::EmptyMotion);
    }

    let mapping::Mapping {
        canonical_map,
        primary_joint_by_bone,
        unmapped_joints,
        unmapped_animated_joints,
        duplicate_destinations,
    } = mapping::resolve(parsed, opts)?;
    if primary_joint_by_bone.is_empty() {
        return Err(MotionImportError::NoMappedBones);
    }

    let up_axis = parsed.up_axis_hint.unwrap_or(opts.up_axis);
    let (rot_m, rot_q) = basis_transform(up_axis);

    let scale_used = match opts.scale_override {
        Some(s) if s.is_finite() && s > 0.0 => s,
        Some(other) => {
            return Err(MotionImportError::InvalidFormat(format!(
                "invalid positive scale_override {other}"
            )));
        }
        None => detect_auto_scale(&parsed.joints, &parsed.frames[0], &canonical_map, rot_m, rot_q),
    };

    let target_fps = opts
        .target_fps
        .unwrap_or_else(|| parsed.fps.round().clamp(1.0, 240.0) as u16)
        .clamp(1, 240);

    // Transform skeleton offsets & resampled frames into canonical z_up_rh meters.
    let resampled = resample_frames(&parsed.frames, parsed.fps, target_fps);
    let mut joints = parsed.joints.clone();
    for j in &mut joints {
        j.offset = (rot_m * j.offset) * scale_used;
    }

    let mut frames: Vec<Vec<ParsedJointSample>> = Vec::with_capacity(resampled.len());
    let mut rom_clamps_applied = 0usize;
    for row in resampled {
        let mut new_row = Vec::with_capacity(row.len());
        for (j_idx, sample) in row.into_iter().enumerate() {
            let local_pos = sample.local_pos.map(|p| (rot_m * p) * scale_used);
            let mut local_rot = (rot_q * sample.local_rot * rot_q.conjugate()).normalize();
            if opts.enforce_rom_limits {
                if let Some(cid) = canonical_map[j_idx] {
                    if let Some(limit_deg) = rom_limit_deg(cid) {
                        let (clamped, changed) = clamp_rotation_angle_deg(local_rot, limit_deg);
                        local_rot = clamped;
                        if changed {
                            rom_clamps_applied += 1;
                        }
                    }
                }
            }
            new_row.push(ParsedJointSample {
                local_pos,
                local_rot,
            });
        }
        frames.push(new_row);
    }

    let mut fk_frames: Vec<WorldFkFrame> = frames
        .iter()
        .map(|row| compute_fk_frame(&joints, row, false))
        .collect();

    // Estimate floor Z from the 5th-percentile lowest foot sample.
    let l_foot_idx = find_joint_for_bone(&canonical_map, SKEL_L_FOOT);
    let r_foot_idx = find_joint_for_bone(&canonical_map, SKEL_R_FOOT);
    let mut foot_zs: Vec<f32> = Vec::new();
    for fk in &fk_frames {
        if let Some(li) = l_foot_idx {
            foot_zs.push(fk.pos[li].z);
        }
        if let Some(ri) = r_foot_idx {
            foot_zs.push(fk.pos[ri].z);
        }
    }
    foot_zs.sort_by(|a, b| a.total_cmp(b));
    let ground_z = if foot_zs.is_empty() {
        0.0
    } else {
        foot_zs[foot_zs.len() / 20]
    };

    let min_contact_frames = if frames.len() < 4 { 1 } else { 2 };
    let dt = 1.0 / target_fps as f32;
    let mut contact_intervals: Vec<ContactInterval> = Vec::new();

    for (foot_bone, j_opt, label) in [
        (SKEL_L_FOOT, l_foot_idx, "contact:foot_l_plant"),
        (SKEL_R_FOOT, r_foot_idx, "contact:foot_r_plant"),
    ] {
        let Some(j_idx) = j_opt else {
            continue;
        };
        let mut active = vec![false; fk_frames.len()];
        for f in 0..fk_frames.len() {
            let p = fk_frames[f].pos[j_idx];
            let near_floor = p.z <= ground_z + opts.foot_contact_height_m;
            let horiz_speed = if f > 0 {
                let prev = fk_frames[f - 1].pos[j_idx];
                Vec3::new(p.x - prev.x, p.y - prev.y, 0.0).length() / dt
            } else if fk_frames.len() > 1 {
                let next = fk_frames[1].pos[j_idx];
                Vec3::new(next.x - p.x, next.y - p.y, 0.0).length() / dt
            } else {
                0.0
            };
            active[f] = near_floor && horiz_speed <= opts.foot_contact_speed_mps;
        }
        for (start_frame, end_frame) in find_contiguous_runs(&active, min_contact_frames) {
            let count = (end_frame - start_frame + 1) as f32;
            let sum_xy = (start_frame..=end_frame).fold(Vec3::ZERO, |acc, f| {
                let p = fk_frames[f].pos[j_idx];
                acc + Vec3::new(p.x, p.y, 0.0)
            });
            let mean_xy = sum_xy / count;
            contact_intervals.push(ContactInterval {
                bone_id: foot_bone,
                label: label.to_string(),
                start_frame,
                end_frame,
                anchor_world: [mean_xy.x, mean_xy.y, ground_z],
            });
        }
    }

    // Hand proximity / low-speed contact detection.
    let l_hand_idx = find_joint_for_bone(&canonical_map, SKEL_L_HAND);
    let r_hand_idx = find_joint_for_bone(&canonical_map, SKEL_R_HAND);
    for (hand_bone, j_opt, label) in [
        (SKEL_L_HAND, l_hand_idx, "contact:hand_l"),
        (SKEL_R_HAND, r_hand_idx, "contact:hand_r"),
    ] {
        let Some(j_idx) = j_opt else {
            continue;
        };
        let parent_idx = joints[j_idx].parent;
        let mut active = vec![false; fk_frames.len()];
        for f in 0..fk_frames.len() {
            let p = fk_frames[f].pos[j_idx];
            let speed = if f > 0 {
                p.distance(fk_frames[f - 1].pos[j_idx]) / dt
            } else {
                0.0
            };
            let min_other_dist = canonical_map
                .iter()
                .enumerate()
                .filter_map(|(oi, cid_opt)| {
                    if oi == j_idx || Some(oi) == parent_idx {
                        return None;
                    }
                    matches!(
                        cid_opt,
                        Some(
                            SKEL_PELVIS
                                | SKEL_SPINE0
                                | SKEL_SPINE1
                                | SKEL_SPINE2
                                | SKEL_SPINE3
                                | SKEL_HEAD
                                | SKEL_L_HAND
                                | SKEL_R_HAND
                        )
                    )
                    .then(|| p.distance(fk_frames[f].pos[oi]))
                })
                .fold(f32::INFINITY, f32::min);
            active[f] = speed <= opts.hand_contact_speed_mps && min_other_dist <= opts.hand_proximity_m;
        }
        for (start_frame, end_frame) in find_contiguous_runs(&active, min_contact_frames) {
            let mid = (start_frame + end_frame) / 2;
            contact_intervals.push(ContactInterval {
                bone_id: hand_bone,
                label: label.to_string(),
                start_frame,
                end_frame,
                anchor_world: fk_frames[mid].pos[j_idx].to_array(),
            });
        }
    }

    let pre_skate_max_mm = measure_foot_skate_max_mm(&fk_frames, &canonical_map, &contact_intervals);

    // Eliminate foot-skate using analytic 2-bone leg IK per planted interval.
    if opts.eliminate_foot_skate {
        for (foot_bone, thigh_bone, calf_bone) in [
            (SKEL_L_FOOT, SKEL_L_THIGH, SKEL_L_CALF),
            (SKEL_R_FOOT, SKEL_R_THIGH, SKEL_R_CALF),
        ] {
            let (Some(hip_i), Some(knee_i), Some(ankle_i)) = (
                find_joint_for_bone(&canonical_map, thigh_bone),
                find_joint_for_bone(&canonical_map, calf_bone),
                find_joint_for_bone(&canonical_map, foot_bone),
            ) else {
                continue;
            };
            let Some(hip_parent_i) = joints[hip_i].parent else {
                continue;
            };
            let root_or_pelvis_i = find_joint_for_bone(&canonical_map, SKEL_PELVIS).unwrap_or(0);

            for iv in contact_intervals.iter().filter(|c| c.bone_id == foot_bone) {
                let anchor = Vec3::from_array(iv.anchor_world);
                let len = iv.end_frame - iv.start_frame + 1;
                for f in iv.start_frame..=iv.end_frame {
                    let edge_dist = (f - iv.start_frame).min(iv.end_frame - f);
                    let alpha = if len >= 6 && edge_dist < 2 {
                        smoothstep01((edge_dist + 1) as f32 / 2.0)
                    } else {
                        1.0
                    };
                    let fk = &fk_frames[f];
                    let target = fk.pos[ankle_i].lerp(anchor, alpha);

                    // Pull root/pelvis horizontally only if ankle target exceeds max limb reach.
                    let l1 = fk.pos[knee_i].distance(fk.pos[hip_i]);
                    let l2 = fk.pos[ankle_i].distance(fk.pos[knee_i]);
                    let max_reach = (l1 + l2 - 0.002).max(0.01);
                    let cur_dist = fk.pos[hip_i].distance(target);
                    if cur_dist > max_reach {
                        let shift = (target - fk.pos[hip_i]).normalize() * (cur_dist - max_reach);
                        if let Some(p) = frames[f][root_or_pelvis_i].local_pos.as_mut() {
                            let parent_rot = joints[root_or_pelvis_i]
                                .parent
                                .map(|pi| fk.rot[pi])
                                .unwrap_or(Quat::IDENTITY);
                            *p += parent_rot.conjugate() * shift;
                        }
                        fk_frames[f] = compute_fk_frame(&joints, &frames[f], false);
                    }

                    let fk_cur = &fk_frames[f];
                    if let Some((new_hip_local, new_knee_local)) = solve_two_bone_leg_local_rotations(
                        fk_cur.pos[hip_i],
                        fk_cur.pos[knee_i],
                        fk_cur.pos[ankle_i],
                        target,
                        fk_cur.rot[hip_parent_i],
                        fk_cur.rot[hip_i],
                        fk_cur.rot[knee_i],
                    ) {
                        frames[f][hip_i].local_rot = new_hip_local;
                        frames[f][knee_i].local_rot = new_knee_local;
                        fk_frames[f] = compute_fk_frame(&joints, &frames[f], false);
                    }
                }
            }
        }
    }

    let post_skate_max_mm = measure_foot_skate_max_mm(&fk_frames, &canonical_map, &contact_intervals);

    // Synthesize Interaction-Mesh on middle frame.
    let mid_frame_idx = fk_frames.len() / 2;
    let mut pinned_bones: BTreeSet<u16> = contact_intervals
        .iter()
        .filter(|iv| iv.start_frame <= mid_frame_idx && mid_frame_idx <= iv.end_frame)
        .map(|iv| iv.bone_id)
        .collect();
    if pinned_bones.is_empty() {
        for iv in &contact_intervals {
            pinned_bones.insert(iv.bone_id);
        }
    }
    let interaction_mesh =
        build_interaction_mesh_from_frame(&joints, &canonical_map, &fk_frames[mid_frame_idx], &pinned_bones);

    // Pack Bclip tracks sorted by bone_id.
    let rest_pelvis_z = primary_joint_by_bone
        .get(&SKEL_PELVIS)
        .map(|&pi| ((fk_frames[0].pos[pi].z - ground_z) * 1000.0).round())
        .unwrap_or(950.0);
    let source_pelvis_height_mm = rest_pelvis_z.clamp(300.0, 2000.0) as u16;

    let mut tracks: Vec<BclipTrack> = Vec::with_capacity(primary_joint_by_bone.len());
    let mut mapped_bones: Vec<u16> = Vec::with_capacity(primary_joint_by_bone.len());
    for (&bone_id, &j_idx) in &primary_joint_by_bone {
        mapped_bones.push(bone_id);
        let translations = if bone_id == SKEL_PELVIS {
            Some(
                frames
                    .iter()
                    .map(|row| row[j_idx].local_pos.unwrap_or(joints[j_idx].offset).to_array())
                    .collect(),
            )
        } else {
            None
        };
        let rotations = Some(
            frames
                .iter()
                .map(|row| row[j_idx].local_rot.normalize().to_array())
                .collect(),
        );
        tracks.push(BclipTrack {
            bone_id,
            translations,
            rotations,
        });
    }

    let frame_count = frames.len() as u32;
    let duration_ms = (((frames.len().saturating_sub(1)) as f32 / target_fps as f32) * 1000.0)
        .round()
        .clamp(1.0, u32::MAX as f32) as u32;

    let mut markers: Vec<BclipMarker> = Vec::new();
    for iv in &contact_intervals {
        let time_ms = (((iv.start_frame as f32) / target_fps as f32) * 1000.0)
            .round()
            .clamp(0.0, duration_ms as f32) as u32;
        markers.push(BclipMarker {
            time_ms,
            kind: BclipMarkerKind::Event,
            name: iv.label.clone(),
        });
    }
    markers.sort_by_key(|m| m.time_ms);

    let mut flags = BclipFlags::TPOSE_REFERENCE;
    if opts.looping {
        flags |= BclipFlags::LOOPING;
    }

    let mut header = BclipHeader {
        version: crate::bclip::BCLIP_VERSION,
        flags,
        fps: target_fps,
        bone_count: tracks.len() as u16,
        frame_count,
        marker_count: markers.len() as u16,
        reserved: 0,
        duration_ms,
        clip_id_hash: hash_canonical_str(&opts.clip_id),
    };
    header.set_source_pelvis_height_mm(source_pelvis_height_mm);

    let bclip = Bclip {
        header,
        tracks,
        root_motion: None,
        markers,
    };

    let report = MotionImportReport {
        clip_id: opts.clip_id.clone(),
        fps: target_fps,
        frame_count,
        scale_used,
        source_pelvis_height_mm,
        mapped_bones,
        unmapped_joints,
        unmapped_animated_joints,
        duplicate_destinations,
        contact_intervals,
        pre_skate_max_mm,
        post_skate_max_mm,
        rom_clamps_applied,
        interaction_mesh_nodes: interaction_mesh.nodes.len(),
        interaction_mesh_bones: interaction_mesh.bones.len(),
        interaction_mesh_edges: interaction_mesh.edges.len(),
        interaction_mesh_tets: interaction_mesh.tets.len(),
    };

    Ok(MotionImportResult {
        bclip,
        interaction_mesh,
        report,
    })
}

/// Generate a `lint_manifest`-clean `manifest.toml` referencing the imported `.bclip`.
pub fn render_imported_manifest_toml(
    pack_id: &str,
    scene_id: &str,
    clip_rel_path: &str,
    report: &MotionImportReport,
) -> String {
    let duration_sec = ((report.frame_count.saturating_sub(1) as f32) / report.fps.max(1) as f32)
        .max(0.25);
    let clip_name = report.clip_id.as_str();
    let mut contacts_comment = String::new();
    for iv in &report.contact_intervals {
        let bone = bone_id_to_name(iv.bone_id).unwrap_or("bone");
        contacts_comment.push_str(&format!(
            "# contact: {} ({}) frames {}..={} anchor={:?}\n",
            iv.label, bone, iv.start_frame, iv.end_frame, iv.anchor_world
        ));
    }
    format!(
        "schema_version = 1\n\n\
         [pack]\n\
         id = \"{pack_id}\"\n\
         name = \"Imported Motion Pack ({clip_name})\"\n\
         version = \"0.1.0\"\n\
         authors = [\"backlot-cli import-motion\"]\n\n\
         [bone_masks.full]\n\
         mode = \"override\"\n\
         bones = [\"SKEL_ROOT\"]\n\
         include_children = true\n\n\
         {contacts_comment}\
         [[scenes]]\n\
         id = \"{scene_id}\"\n\
         display_name = \"Imported {clip_name}\"\n\
         entry_node = \"main\"\n\n\
         [[scenes.roles]]\n\
         slot = \"actor\"\n\
         required = true\n\
         skeleton_tags = [\"humanoid_biped\"]\n\n\
         [[scenes.nodes]]\n\
         id = \"main\"\n\
         duration_sec = {duration_sec:.3}\n\
         looping = true\n\n\
           [[scenes.nodes.clips]]\n\
           role = \"actor\"\n\
           anim_dict = \"backlot@imported\"\n\
           anim_clip = \"{clip_name}\"\n\
           bclip_path = \"{clip_rel_path}\"\n\
           bone_mask = \"full\"\n\
           blend_in_sec = 0.25\n\
           blend_out_sec = 0.25\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linter::lint_manifest;
    use crate::manifest::parse_manifest_toml;

    /// Build a Mixamo/CMU-style Y-up BVH with sliding left foot during planted stance frames.
    fn sample_sliding_bvh() -> String {
        let mut s = String::from(
            "HIERARCHY\n\
             ROOT Hips\n\
             {\n\
               OFFSET 0.0 95.0 0.0\n\
               CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation\n\
               JOINT Spine\n\
               {\n\
                 OFFSET 0.0 12.0 0.0\n\
                 CHANNELS 3 Zrotation Xrotation Yrotation\n\
                 JOINT Chest\n\
                 {\n\
                   OFFSET 0.0 18.0 0.0\n\
                   CHANNELS 3 Zrotation Xrotation Yrotation\n\
                   JOINT Neck\n\
                   {\n\
                     OFFSET 0.0 14.0 0.0\n\
                     CHANNELS 3 Zrotation Xrotation Yrotation\n\
                     JOINT Head\n\
                     {\n\
                       OFFSET 0.0 10.0 0.0\n\
                       CHANNELS 3 Zrotation Xrotation Yrotation\n\
                       End Site { OFFSET 0.0 16.0 0.0 }\n\
                     }\n\
                   }\n\
                   JOINT mixamorig:LeftArm\n\
                   {\n\
                     OFFSET 16.0 10.0 0.0\n\
                     CHANNELS 3 Zrotation Xrotation Yrotation\n\
                     JOINT mixamorig:LeftForeArm\n\
                     {\n\
                       OFFSET 26.0 0.0 6.0\n\
                       CHANNELS 3 Zrotation Xrotation Yrotation\n\
                       JOINT mixamorig:LeftHand\n\
                       {\n\
                         OFFSET 24.0 0.0 14.0\n\
                         CHANNELS 3 Zrotation Xrotation Yrotation\n\
                       }\n\
                     }\n\
                   }\n\
                   JOINT mixamorig:RightArm\n\
                   {\n\
                     OFFSET -16.0 10.0 0.0\n\
                     CHANNELS 3 Zrotation Xrotation Yrotation\n\
                     JOINT mixamorig:RightForeArm\n\
                     {\n\
                       OFFSET -26.0 0.0 6.0\n\
                       CHANNELS 3 Zrotation Xrotation Yrotation\n\
                       JOINT mixamorig:RightHand\n\
                       {\n\
                         OFFSET -24.0 0.0 14.0\n\
                         CHANNELS 3 Zrotation Xrotation Yrotation\n\
                       }\n\
                     }\n\
                   }\n\
                 }\n\
               }\n\
               JOINT LeftUpLeg\n\
               {\n\
                 OFFSET 10.0 -5.0 0.0\n\
                 CHANNELS 3 Zrotation Xrotation Yrotation\n\
                 JOINT LeftLeg\n\
                 {\n\
                   OFFSET 0.0 -45.0 0.0\n\
                   CHANNELS 3 Zrotation Xrotation Yrotation\n\
                   JOINT LeftFoot\n\
                   {\n\
                     OFFSET 0.0 -45.0 0.0\n\
                     CHANNELS 3 Zrotation Xrotation Yrotation\n\
                   }\n\
                 }\n\
               }\n\
               JOINT RightUpLeg\n\
               {\n\
                 OFFSET -10.0 -5.0 0.0\n\
                 CHANNELS 3 Zrotation Xrotation Yrotation\n\
                 JOINT RightLeg\n\
                 {\n\
                   OFFSET 0.0 -45.0 0.0\n\
                   CHANNELS 3 Zrotation Xrotation Yrotation\n\
                   JOINT RightFoot\n\
                   {\n\
                     OFFSET 0.0 -45.0 0.0\n\
                     CHANNELS 3 Zrotation Xrotation Yrotation\n\
                   }\n\
                 }\n\
               }\n\
             }\n\
             MOTION\n\
             Frames: 8\n\
             Frame Time: 0.0333333\n",
        );

        // Hips + 15 rotational joints = 6 + 15*3 = 51 channels.
        // Slight pelvis lateral drift (0.25 cm per frame -> ~1.75 cm total) while feet rest at floor.
        for f in 0..8 {
            let hx = (f as f32) * 0.25;
            // Bend LeftLeg slightly (20 deg knee bend) and RightLeg slightly so 2-bone IK isn't singular.
            // Joint order: Hips(6), Spine, Chest, Neck, Head, LArm, LForeArm, LHand, RArm, RForeArm, RHand,
            //              LUpLeg, LLeg, LFoot, RUpLeg, RLeg, RFoot
            let row = format!(
                "{hx:.3} 90.0 0.0 0 0 0 \
                 0 0 0  0 0 0  0 0 0  0 0 0 \
                 0 0 0  0 0 0  0 0 0 \
                 0 0 0  0 0 0  0 0 0 \
                 0 15 0  0 -30 0  0 15 0 \
                 0 15 0  0 -30 0  0 15 0\n"
            );
            s.push_str(&row);
        }
        s
    }

    #[test]
    fn bvh_maps_joints_eliminates_foot_skate_and_synthesizes_interaction_mesh() {
        assert_eq!(map_source_joint_to_canonical("Hips"), Some(SKEL_PELVIS));
        assert_eq!(map_source_joint_to_canonical("mixamorig:LeftHand"), Some(SKEL_L_HAND));
        assert_eq!(map_source_joint_to_canonical("left_ankle"), Some(SKEL_L_FOOT));
        assert_eq!(map_source_joint_to_canonical("Bip01_R_Forearm"), Some(SKEL_R_FOREARM));

        let parsed = parse_bvh_str(&sample_sliding_bvh()).expect("parse bvh");
        assert_eq!(parsed.joints.len(), 17);
        assert_eq!(parsed.frames.len(), 8);

        let res = import_motion_to_bclip(
            &parsed,
            &MotionImportOptions {
                clip_id: "bvh_walk_skate_fix".to_string(),
                ..Default::default()
            },
        )
        .expect("import bvh");

        assert!(
            (res.report.scale_used - 0.01).abs() < 1e-5,
            "cm BVH should auto-scale to 0.01"
        );
        assert!(res.report.mapped_bones.contains(&SKEL_PELVIS));
        assert!(res.report.mapped_bones.contains(&SKEL_L_FOOT));
        assert!(res.report.mapped_bones.contains(&SKEL_R_HAND));
        assert!(
            !res.report.contact_intervals.is_empty(),
            "expected planted foot contact intervals"
        );
        assert!(
            res.report.pre_skate_max_mm > 5.0 && res.report.post_skate_max_mm < 5.0,
            "expected skate reduction: pre={}mm post={}mm",
            res.report.pre_skate_max_mm,
            res.report.post_skate_max_mm
        );
        assert!(res.report.post_skate_max_mm < res.report.pre_skate_max_mm);
        assert!(res.report.interaction_mesh_nodes >= 12);
        assert!(res.report.interaction_mesh_bones >= 10);
        assert!(res.report.interaction_mesh_edges >= 6);
        assert!(res.report.interaction_mesh_tets >= 2);

        let bytes = res.bclip.try_to_bytes().expect("encode bclip");
        let decoded = Bclip::from_bytes(&bytes).expect("decode bclip");
        assert_eq!(decoded.header.frame_count, 8);
        assert!(decoded.header.flags.contains(BclipFlags::TPOSE_REFERENCE));
        assert!(!decoded.markers.is_empty());
    }

    #[test]
    fn rom_clamping_enforces_physiological_bounds_and_json_roundtrips() {
        let mut parsed = parse_bvh_str(&sample_sliding_bvh()).expect("parse bvh");
        // Inject a 175-deg hyper-rotation into Spine (ROM limit = 45 deg).
        parsed.frames[0][1].local_rot = Quat::from_rotation_x(175.0_f32.to_radians());

        let res = import_motion_to_bclip(&parsed, &MotionImportOptions::default()).expect("import");
        assert!(res.report.rom_clamps_applied >= 1);
        let spine_track = res
            .bclip
            .tracks
            .iter()
            .find(|t| t.bone_id == SKEL_SPINE0)
            .expect("spine track");
        let q = Quat::from_array(spine_track.rotations.as_ref().unwrap()[0]).normalize();
        let (_, angle) = q.to_axis_angle();
        assert!(
            angle <= 45.2_f32.to_radians(),
            "clamped spine angle deg = {}",
            angle.to_degrees()
        );

        let smpl_json = r#"{
            "fps": 30.0,
            "up_axis": "y",
            "joints": [
                { "name": "pelvis", "parent": null, "offset": [0.0, 0.95, 0.0] },
                { "name": "spine2", "parent": "pelvis", "offset": [0.0, 0.25, 0.0] },
                { "name": "head", "parent": "spine2", "offset": [0.0, 0.30, 0.0] },
                { "name": "left_shoulder", "parent": "spine2", "offset": [0.18, 0.15, 0.0] },
                { "name": "left_wrist", "parent": "left_shoulder", "offset": [0.40, 0.0, 0.0] },
                { "name": "right_shoulder", "parent": "spine2", "offset": [-0.18, 0.15, 0.0] },
                { "name": "right_wrist", "parent": "right_shoulder", "offset": [-0.40, 0.0, 0.0] },
                { "name": "left_hip", "parent": "pelvis", "offset": [0.1, -0.05, 0.0] },
                { "name": "left_knee", "parent": "left_hip", "offset": [0.0, -0.45, 0.0] },
                { "name": "left_ankle", "parent": "left_knee", "offset": [0.0, -0.45, 0.0] },
                { "name": "right_hip", "parent": "pelvis", "offset": [-0.1, -0.05, 0.0] },
                { "name": "right_knee", "parent": "right_hip", "offset": [0.0, -0.45, 0.0] },
                { "name": "right_ankle", "parent": "right_knee", "offset": [0.0, -0.45, 0.0] }
            ],
            "frames": [
                { "root_pos": [0.0, 0.95, 0.0], "axis_angle": { "spine2": [0.1, 0.0, 0.0] } },
                { "root_pos": [0.0, 0.95, 0.0], "axis_angle": { "spine2": [0.15, 0.0, 0.0] } },
                { "root_pos": [0.0, 0.95, 0.0], "axis_angle": { "spine2": [0.2, 0.0, 0.0] } },
                { "root_pos": [0.0, 0.95, 0.0], "axis_angle": { "spine2": [0.2, 0.0, 0.0] } }
            ]
        }"#;
        let parsed_json = parse_pose_json_str(smpl_json).expect("parse pose json");
        let json_res = import_motion_to_bclip(
            &parsed_json,
            &MotionImportOptions {
                clip_id: "smpl_demo".to_string(),
                ..Default::default()
            },
        )
        .expect("import pose json");
        let manifest_toml = render_imported_manifest_toml(
            "backlot.imported.demo",
            "smpl_scene",
            "clips/smpl_demo.bclip",
            &json_res.report,
        );
        let manifest = parse_manifest_toml(&manifest_toml).expect("parse scaffolded manifest");
        let lint = lint_manifest(&manifest);
        let has_err = lint
            .iter()
            .any(|issue| matches!(issue.severity, crate::linter::LintSeverity::Error));
        assert!(
            !has_err,
            "rendered manifest must pass lint_manifest with 0 errors: {lint:?}"
        );
    }
}
