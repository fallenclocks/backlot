use serde::{Deserialize, Serialize};

use crate::types::SkeletonMetrics;

/// Version of the `rig_calibration.json` contract emitted by live engines and consumed by Blender.
pub const RIG_CALIBRATION_SCHEMA_VERSION: u32 = 1;

/// High-level procedural grasp archetype used by `backlot-stage::grasp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraspArchetype {
    #[default]
    CylinderWrap,
    PinchNeck,
    HandleGrip,
    PalmCup,
}

impl GraspArchetype {
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cylinder_wrap" | "cylinder" | "wrap" => Some(Self::CylinderWrap),
            "pinch_neck" | "pinch" | "neck" => Some(Self::PinchNeck),
            "handle_grip" | "handle" | "grip" => Some(Self::HandleGrip),
            "palm_cup" | "cup" | "palm" => Some(Self::PalmCup),
            _ => None,
        }
    }
}

/// Engine-agnostic prop bounding geometry derived from live `GET_MODEL_DIMENSIONS` (or equivalent).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropGeometry {
    pub model_name: String,
    pub model_hash: u32,
    pub min_local: [f32; 3],
    pub max_local: [f32; 3],
    pub half_extents: [f32; 3],
    pub pivot_offset_local: [f32; 3],
    pub principal_axis_local: [f32; 3],
    pub radius_m: f32,
    pub length_m: f32,
    #[serde(default)]
    pub default_grasp: GraspArchetype,
}

impl PropGeometry {
    /// Construct a [`PropGeometry`] purely from measured local AABB `(min_local, max_local)` bounds.
    pub fn from_min_max(
        model_name: impl Into<String>,
        model_hash: u32,
        min_local: [f32; 3],
        max_local: [f32; 3],
    ) -> Self {
        let mut min_clean = [0.0f32; 3];
        let mut max_clean = [0.0f32; 3];
        for i in 0..3 {
            let a = if min_local[i].is_finite() { min_local[i] } else { 0.0 };
            let b = if max_local[i].is_finite() { max_local[i] } else { 0.0 };
            min_clean[i] = a.min(b);
            max_clean[i] = a.max(b);
        }
        let half_extents = [
            0.5 * (max_clean[0] - min_clean[0]),
            0.5 * (max_clean[1] - min_clean[1]),
            0.5 * (max_clean[2] - min_clean[2]),
        ];
        let pivot_offset_local = [
            0.5 * (min_clean[0] + max_clean[0]),
            0.5 * (min_clean[1] + max_clean[1]),
            0.5 * (min_clean[2] + max_clean[2]),
        ];

        let mut axes = [
            (half_extents[0], [1.0f32, 0.0, 0.0]),
            (half_extents[1], [0.0f32, 1.0, 0.0]),
            (half_extents[2], [0.0f32, 0.0, 1.0]),
        ];
        axes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let radius_m = 0.5 * (axes[0].0 + axes[1].0);
        let length_m = 2.0 * axes[2].0;
        let principal_axis_local = axes[2].1;

        let default_grasp = if length_m > 0.01 && radius_m > 0.0 {
            let aspect = length_m / radius_m.max(1e-4);
            if aspect >= 2.2 {
                GraspArchetype::CylinderWrap
            } else if radius_m <= 0.025 && length_m <= 0.08 {
                GraspArchetype::PinchNeck
            } else {
                GraspArchetype::PalmCup
            }
        } else {
            GraspArchetype::CylinderWrap
        };

        Self {
            model_name: model_name.into(),
            model_hash,
            min_local: min_clean,
            max_local: max_clean,
            half_extents,
            pivot_offset_local,
            principal_axis_local,
            radius_m,
            length_m,
            default_grasp,
        }
    }
}

/// Composite sub-skeleton metadata inside a live engine skeleton (`sub0` = body, `sub1` = facial, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalibratedSubSkeleton {
    pub sub_index: u32,
    pub bone_offset: u16,
    pub bone_count: u16,
    pub attach_bone_index: u16,
    pub is_facial: bool,
}

/// Single calibrated bone entry exported from a live skeleton for Blender & cross-engine parity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibratedBone {
    pub index: u16,
    pub parent_index: i16,
    pub composite_parent_index: i16,
    pub sub_skeleton: u32,
    pub name: String,
    pub engine_bone_id: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_bone_id: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_role: Option<String>,
    pub default_pos: [f32; 3],
    pub default_rot: [f32; 4],
    pub rest_obj_pos: [f32; 3],
    pub rest_obj_rot: [f32; 4],
    pub retarget_rest_local_rot: [f32; 4],
    pub retarget_obj_rot: [f32; 4],
}

/// Calibrated prop attachment socket (`PH_R_Hand`, `PH_L_Hand`, etc.) in live skeleton object space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibratedPropSocket {
    pub name: String,
    pub bone_name: String,
    pub bone_index: u16,
    pub parent_bone_name: String,
    pub offset_from_parent_m: [f32; 3],
    pub rest_obj_rot: [f32; 4],
    pub retarget_obj_rot: [f32; 4],
}

/// Engine-agnostic anatomical landmark anchored to a skeleton bone (e.g. `face.mouth_center`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SemanticLandmark {
    pub id: String,
    pub anchor_bone: String,
    #[serde(default)]
    pub source_bones: Vec<String>,
    pub local_from_anchor_m: [f32; 3],
    pub outward_normal_local: [f32; 3],
    pub inward_axis_local: [f32; 3],
}

/// Versioned live rig calibration payload (`rig_calibration.json`) exported by any RAGE/engine
/// backend and consumed directly by Blender tooling and cross-engine retargeting tests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RigCalibration {
    pub schema_version: u32,
    pub engine_profile: String,
    pub game_build: String,
    pub actor_handle: u32,
    pub ped_model_hash: u64,
    pub total_bones: u32,
    pub skel_scale: f32,
    pub canon_to_rest_obj_rot: [f32; 4],
    pub skeleton_metrics: SkeletonMetrics,
    #[serde(default)]
    pub sub_skeletons: Vec<CalibratedSubSkeleton>,
    #[serde(default)]
    pub bones: Vec<CalibratedBone>,
    #[serde(default)]
    pub prop_sockets: Vec<CalibratedPropSocket>,
    #[serde(default)]
    pub landmarks: Vec<SemanticLandmark>,
    #[serde(default)]
    pub prop_geometries: Vec<PropGeometry>,
}

impl Default for RigCalibration {
    fn default() -> Self {
        Self {
            schema_version: RIG_CALIBRATION_SCHEMA_VERSION,
            engine_profile: "unknown".into(),
            game_build: "headless".into(),
            actor_handle: 0,
            ped_model_hash: 0,
            total_bones: 0,
            skel_scale: 1.0,
            canon_to_rest_obj_rot: [0.0, 0.0, 1.0, 0.0],
            skeleton_metrics: SkeletonMetrics::preset_average(),
            sub_skeletons: Vec::new(),
            bones: Vec::new(),
            prop_sockets: Vec::new(),
            landmarks: Vec::new(),
            prop_geometries: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prop_geometry_from_min_max_computes_pivot_radius_and_length() {
        let g = PropGeometry::from_min_max(
            "bottle_test",
            0x1234_5678,
            [-0.022, -0.022, -0.095],
            [0.022, 0.022, 0.123],
        );
        assert!((g.length_m - 0.218).abs() < 1e-5);
        assert!((g.radius_m - 0.022).abs() < 1e-5);
        assert!((g.pivot_offset_local[2] - 0.014).abs() < 1e-5);
        assert_eq!(g.principal_axis_local, [0.0, 0.0, 1.0]);
        assert_eq!(g.default_grasp, GraspArchetype::CylinderWrap);
    }
}
