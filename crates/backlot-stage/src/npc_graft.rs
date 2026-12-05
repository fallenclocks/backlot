//! Dynamic nearby NPC surface & anatomy inspection, skin-matched modular `.ydd` grafting,
//! and GTA VI (RAGE 9) zero-graft native binding mode (`VS3 #21`).
//!
//! Strictly adheres to Guardrail #4 of VS3:
//! - Body vertex geometry (`bodies_lower` / `bodies_upper`, NEVER loose `lowr` trousers) is
//!   captured on CPU staging at `fiDevice` / `RSC7` stream-in with `crExpressions` fat/muscle
//!   morphs applied, avoiding VRAM `DEFAULT` readback stalls.
//! - Skin shading binds the ped's own `grcTexture` SRVs, MetaPed `palette_hash` and `tint0..2`,
//!   and wetness cbuffer directly onto attached modular `.ydd` grafts rather than lossy CPU
//!   albedo sampling.
//! - When a ped's native drawable already carries modeled anatomy (GTA VI RAGE 9 native bodies),
//!   [`plan_npc_modular_graft`] returns [`ModularGraftDecision::ZeroGraftNativeBind`] cleanly.

use backlot_bridge::EntityHandle;
use serde::{Deserialize, Serialize};

/// Canonical reference pelvis half-width (meters) for proportional graft scaling (`~160 mm`).
pub const REFERENCE_PELVIS_HALF_WIDTH_M: f32 = 0.160;
/// Minimum vertex threshold inside perineal corridor boxes to classify a ped as natively modeled.
pub const NATIVE_MODELED_CORRIDOR_MIN_VERTICES: u32 = 12;

/// Native RAGE shader/MetaPed skin binding passed directly to a modular `.ydd` graft without CPU
/// VRAM texture readback (`grcTexture` SRV + `GET_META_PED_ASSET_TINT` palette & tints).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PedNativeSkinShaderBinding {
    pub palette_hash: u32,
    pub tint0: u8,
    pub tint1: u8,
    pub tint2: u8,
    pub albedo_tex_hash: u32,
    pub normal_tex_hash: u32,
    pub material_tex_hash: u32,
    pub wetness_norm: f32,
}

impl Default for PedNativeSkinShaderBinding {
    fn default() -> Self {
        Self {
            palette_hash: 0,
            tint0: 0,
            tint1: 0,
            tint2: 0,
            albedo_tex_hash: 0,
            normal_tex_hash: 0,
            material_tex_hash: 0,
            wetness_norm: 0.0,
        }
    }
}

/// CPU-staged body mesh vertices captured at `fiDevice` / `RSC7` stream-in in `SKEL_Pelvis`-local
/// `z_up_rh` coordinates (`-Y` forward, `+Z` up, `+X` left, meters), plus optional `sub1` facial
/// mouth landmarks in `SKEL_Head`-local coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StagedBodyMeshSample {
    /// Bare `bodies_lower` / `bodies_upper` vertices in `SKEL_Pelvis`-local space (with morphs applied).
    pub pelvis_local_vertices: Vec<[f32; 3]>,
    /// Upper-lip / mouth facial bone landmarks from live `crSkeleton` `sub1` in `SKEL_Head`-local space.
    pub sub1_mouth_landmarks_head_local: Vec<[f32; 3]>,
    /// Number of native interior/orifice vertices already present in the ped's own `.ydd` drawable.
    pub native_corridor_vertex_count: u32,
    /// Actor stature scale relative to `1.75 m` canonical rig (`1.0` nominal).
    pub skeleton_height_scale: f32,
}

impl Default for StagedBodyMeshSample {
    fn default() -> Self {
        Self {
            pelvis_local_vertices: Vec::new(),
            sub1_mouth_landmarks_head_local: Vec::new(),
            native_corridor_vertex_count: 0,
            skeleton_height_scale: 1.0,
        }
    }
}

/// Measured surface geometry & anatomical landmarks extracted from [`StagedBodyMeshSample`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NpcSurfaceAnatomyProfile {
    /// Anterior `-Y` surface reach in `SKEL_Pelvis`-local space (`-min_y`, positive meters).
    pub pelvis_anterior_m: f32,
    /// Posterior `+Y` gluteal surface reach in `SKEL_Pelvis`-local space (`max_y`, positive meters).
    pub pelvis_posterior_m: f32,
    /// Lateral `|X|` pelvis half-width in meters.
    pub pelvis_half_width_m: f32,
    /// Measured lowest perineal Z offset relative to `SKEL_Pelvis` origin (`meters`).
    pub perineal_z_offset_m: f32,
    /// Uniform scale factor combining staged pelvis width & stature (`clamped [0.75, 1.35]`).
    pub proportion_scale: f32,
    /// Refined mouth center localized from `crSkeleton` `sub1` facial bones in `SKEL_Head` local space.
    pub oral_mouth_center_head_local: Option<[f32; 3]>,
    /// `true` when the ped's native drawable already carries modeled interior anatomy (GTA VI).
    pub has_native_modeled_anatomy: bool,
}

/// Inspect staged `bodies_lower`/`bodies_upper` vertices + `sub1` facial bones automatically to
/// extract pelvis thickness, perineal origin, proportion scale, mouth localization, and native
/// modeled-anatomy detection.
pub fn inspect_npc_surface_from_staged_mesh(
    sample: &StagedBodyMeshSample,
) -> NpcSurfaceAnatomyProfile {
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut max_abs_x = 0.0f32;
    let mut perineal_min_z = f32::INFINITY;
    let mut valid_count = 0usize;

    for v in &sample.pelvis_local_vertices {
        if !v[0].is_finite() || !v[1].is_finite() || !v[2].is_finite() {
            continue;
        }
        valid_count += 1;
        min_y = min_y.min(v[1]);
        max_y = max_y.max(v[1]);
        max_abs_x = max_abs_x.max(v[0].abs());
        if v[0].abs() <= 0.055 && v[1].abs() <= 0.075 {
            perineal_min_z = perineal_min_z.min(v[2]);
        }
    }

    let (pelvis_anterior_m, pelvis_posterior_m, pelvis_half_width_m, perineal_z_offset_m) =
        if valid_count > 0 {
            (
                (-min_y).clamp(0.05, 0.28),
                max_y.clamp(0.05, 0.30),
                max_abs_x.clamp(0.09, 0.32),
                if perineal_min_z.is_finite() {
                    perineal_min_z.clamp(-0.22, 0.05)
                } else {
                    -0.08
                },
            )
        } else {
            (0.095, 0.115, REFERENCE_PELVIS_HALF_WIDTH_M, -0.08)
        };

    let height_scale = if sample.skeleton_height_scale.is_finite() && sample.skeleton_height_scale > 0.1 {
        sample.skeleton_height_scale
    } else {
        1.0
    };
    let width_ratio = pelvis_half_width_m / REFERENCE_PELVIS_HALF_WIDTH_M;
    let proportion_scale = (0.55 * width_ratio + 0.45 * height_scale).clamp(0.75, 1.35);

    let mut mouth_sum = [0.0f32; 3];
    let mut mouth_n = 0usize;
    for lm in &sample.sub1_mouth_landmarks_head_local {
        if lm[0].is_finite() && lm[1].is_finite() && lm[2].is_finite() {
            mouth_sum[0] += lm[0];
            mouth_sum[1] += lm[1];
            mouth_sum[2] += lm[2];
            mouth_n += 1;
        }
    }
    let oral_mouth_center_head_local = if mouth_n > 0 {
        let inv = 1.0 / (mouth_n as f32);
        Some([mouth_sum[0] * inv, mouth_sum[1] * inv, mouth_sum[2] * inv])
    } else {
        None
    };

    NpcSurfaceAnatomyProfile {
        pelvis_anterior_m,
        pelvis_posterior_m,
        pelvis_half_width_m,
        perineal_z_offset_m,
        proportion_scale,
        oral_mouth_center_head_local,
        has_native_modeled_anatomy: sample.native_corridor_vertex_count
            >= NATIVE_MODELED_CORRIDOR_MIN_VERTICES,
    }
}

/// Anatomical region targeted by a modular `.ydd` graft component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModularGraftAttachTarget {
    PelvisLower,
    OralInterior,
}

/// Catalog entry describing an available skin-matched modular `.ydd` graft drawable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModularGraftComponentSpec {
    pub target: ModularGraftAttachTarget,
    pub vfs_virtual_path: String,
    pub attach_bone_name: String,
    pub metaped_drawable_hash: u32,
    pub perimeter_snap_radius_m: f32,
}

/// Reason a ped bypasses mesh grafting in favor of direct native corridor + VS2 GPU binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZeroGraftReason {
    /// GTA VI (RAGE 9) or modded ped already provides native modeled anatomical vertices.
    NativeModeledAnatomyDetected,
    /// Ped already swapped/bound to a full Tier 1 `.bmesh` / `.ydd` body profile.
    AlreadyTier1CustomBody,
    /// No modular `.ydd` graft components were supplied in the active catalog.
    NoGraftCatalogProvided,
}

/// Resolved single modular graft attachment bound to a ped bone and native skin shader.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttachedModularGraft {
    pub target: ModularGraftAttachTarget,
    pub vfs_virtual_path: String,
    pub attach_bone_name: String,
    pub metaped_drawable_hash: u32,
    pub local_offset_m: [f32; 3],
    pub uniform_scale: f32,
    pub perimeter_snap_radius_m: f32,
}

/// Complete native-preserving modular graft plan leaving vanilla head, hair, face, and outer
/// clothing untouched while attaching missing interior/pelvic modules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModularGraftPlan {
    pub actor: EntityHandle,
    pub profile: NpcSurfaceAnatomyProfile,
    pub skin_binding: PedNativeSkinShaderBinding,
    pub attachments: Vec<AttachedModularGraft>,
    pub preserve_vanilla_head_hair_clothes: bool,
}

/// Deterministic decision selecting either GTA VI zero-graft native binding or skin-matched modular grafting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ModularGraftDecision {
    ZeroGraftNativeBind {
        reason: ZeroGraftReason,
        profile: NpcSurfaceAnatomyProfile,
    },
    AttachSkinMatchedGraft(ModularGraftPlan),
}

/// Plan modular `.ydd` grafting (or zero-graft native binding on GTA VI) for any unmodified NPC
/// using its CPU-staged body vertices, `sub1` facial bones, and live MetaPed skin binding.
pub fn plan_npc_modular_graft(
    actor: EntityHandle,
    sample: &StagedBodyMeshSample,
    skin_binding: PedNativeSkinShaderBinding,
    is_already_tier1_body: bool,
    catalog: &[ModularGraftComponentSpec],
) -> ModularGraftDecision {
    let profile = inspect_npc_surface_from_staged_mesh(sample);
    if profile.has_native_modeled_anatomy {
        return ModularGraftDecision::ZeroGraftNativeBind {
            reason: ZeroGraftReason::NativeModeledAnatomyDetected,
            profile,
        };
    }
    if is_already_tier1_body {
        return ModularGraftDecision::ZeroGraftNativeBind {
            reason: ZeroGraftReason::AlreadyTier1CustomBody,
            profile,
        };
    }
    if catalog.is_empty() {
        return ModularGraftDecision::ZeroGraftNativeBind {
            reason: ZeroGraftReason::NoGraftCatalogProvided,
            profile,
        };
    }

    let mut attachments = Vec::with_capacity(catalog.len());
    for item in catalog {
        let local_offset_m = match item.target {
            ModularGraftAttachTarget::PelvisLower => [0.0, 0.0, profile.perineal_z_offset_m],
            ModularGraftAttachTarget::OralInterior => profile
                .oral_mouth_center_head_local
                .unwrap_or([0.0, -0.075, -0.032]),
        };
        attachments.push(AttachedModularGraft {
            target: item.target,
            vfs_virtual_path: item.vfs_virtual_path.clone(),
            attach_bone_name: item.attach_bone_name.clone(),
            metaped_drawable_hash: item.metaped_drawable_hash,
            local_offset_m,
            uniform_scale: profile.proportion_scale,
            perimeter_snap_radius_m: item.perimeter_snap_radius_m.clamp(0.005, 0.12),
        });
    }

    ModularGraftDecision::AttachSkinMatchedGraft(ModularGraftPlan {
        actor,
        profile,
        skin_binding,
        attachments,
        preserve_vanilla_head_hair_clothes: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vs3_npc_surface_inspector_skin_matched_graft_and_rage9_zero_graft_mode() {
        let sample = StagedBodyMeshSample {
            pelvis_local_vertices: vec![
                [-0.176, -0.095, -0.04],
                [0.176, 0.125, -0.04],
                [0.01, -0.02, -0.092],
            ],
            sub1_mouth_landmarks_head_local: vec![
                [-0.015, -0.082, -0.035],
                [0.015, -0.082, -0.035],
                [0.0, -0.080, -0.043],
            ],
            native_corridor_vertex_count: 0,
            skeleton_height_scale: 1.04,
        };
        let skin = PedNativeSkinShaderBinding {
            palette_hash: 0xAABB_CCDD,
            tint0: 4,
            tint1: 12,
            tint2: 19,
            albedo_tex_hash: 0x1111_2222,
            normal_tex_hash: 0x3333_4444,
            material_tex_hash: 0x5555_6666,
            wetness_norm: 0.35,
        };
        let catalog = vec![
            ModularGraftComponentSpec {
                target: ModularGraftAttachTarget::PelvisLower,
                vfs_virtual_path: "platform:/models/cdimages/graft_pelvis.ydd".into(),
                attach_bone_name: "SKEL_Pelvis".into(),
                metaped_drawable_hash: 0xDEAD_0001,
                perimeter_snap_radius_m: 0.045,
            },
            ModularGraftComponentSpec {
                target: ModularGraftAttachTarget::OralInterior,
                vfs_virtual_path: "platform:/models/cdimages/graft_oral.ydd".into(),
                attach_bone_name: "SKEL_Head".into(),
                metaped_drawable_hash: 0xDEAD_0002,
                perimeter_snap_radius_m: 0.022,
            },
        ];

        // Vanilla RDR2 ped without native corridor vertices -> attach skin-matched modular grafts.
        let decision =
            plan_npc_modular_graft(EntityHandle::new(77, 1), &sample, skin, false, &catalog);
        match decision {
            ModularGraftDecision::AttachSkinMatchedGraft(plan) => {
                assert!(plan.preserve_vanilla_head_hair_clothes);
                assert_eq!(plan.skin_binding.palette_hash, 0xAABB_CCDD);
                assert!((plan.profile.perineal_z_offset_m - (-0.092)).abs() < 1e-4);
                let mc = plan.profile.oral_mouth_center_head_local.unwrap();
                assert!((mc[0]).abs() < 1e-4);
                assert!((mc[1] - (-0.081333)).abs() < 1e-3);
                assert_eq!(plan.attachments.len(), 2);
                assert_eq!(plan.attachments[0].attach_bone_name, "SKEL_Pelvis");
                assert_eq!(plan.attachments[1].local_offset_m, mc);
            }
            other => panic!("expected AttachSkinMatchedGraft, got {other:?}"),
        }

        // GTA VI RAGE 9 ped carrying >= 12 native corridor vertices -> ZeroGraftNativeBind.
        let mut rage9_sample = sample;
        rage9_sample.native_corridor_vertex_count = 48;
        let zero_decision = plan_npc_modular_graft(
            EntityHandle::new(88, 1),
            &rage9_sample,
            skin,
            false,
            &catalog,
        );
        assert!(matches!(
            zero_decision,
            ModularGraftDecision::ZeroGraftNativeBind {
                reason: ZeroGraftReason::NativeModeledAnatomyDetected,
                ..
            }
        ));
    }
}
