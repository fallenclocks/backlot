//! Strict sub-skeleton-gated anatomical facial bone classification (`@role:face.*`).
//!
//! Eliminates Epic #17 trap bones across RDR2 (`RAGE 8`), GTA V (`RAGE 7`), GTA VI (`RAGE 9`),
//! and custom rigs by enforcing two invariants:
//! 1. **Mandatory Facial Sub-Skeleton Gate:** On multi-sub-skeleton rigs (`sub_skeleton_attachments.len() > 1`),
//!    only bones inside a head-attached sub-skeleton (`sub_i > 0`) are eligible, excluding all
//!    `sub0` body/coat helper traps (`FACIAL_C_Chin` idx 754, `FACIAL_L_Jaw` idx 359,
//!    `FACIAL_R_CheekLowerSkin` idx 472). On single-hierarchy rigs, only strict descendants of
//!    `SKEL_Head` are eligible.
//! 2. **Hard Trap Token Exclusion:** Any bone whose uppercase name contains `"EYE"`, `"BROW"`,
//!    `"LID"`, `"LASH"`, `"PUPIL"`, `"CORNEA"`, `"ORBIT"`, or `"SKIN"` is unconditionally
//!    excluded from lip, cheek, jaw, masseter, tongue, and nose roles.

use std::collections::BTreeMap;

/// Uppercase substrings that unconditionally disqualify a bone from anatomical facial roles
/// (eye/brow/eyelid/skin helper traps such as `FACIAL_L_CheekEyeOuterSkin`,
/// `FACIAL_C_LipUpperSkin`, `FACIAL_R_CheekLowerSkin`).
pub const FACIAL_EXCLUDED_TOKENS: &[&str] = &[
    "EYE", "BROW", "LID", "LASH", "PUPIL", "CORNEA", "ORBIT", "SKIN",
];

/// Canonical anatomical `@role:face.*` tokens exposed by the strict facial mapper.
pub const ALL_FACIAL_SEMANTIC_ROLES: &[&str] = &[
    "@role:face.jaw",
    "@role:face.lip_upper",
    "@role:face.lip_upper_l",
    "@role:face.lip_upper_r",
    "@role:face.lip_lower",
    "@role:face.lip_lower_l",
    "@role:face.lip_lower_r",
    "@role:face.lip_corner_l",
    "@role:face.lip_corner_r",
    "@role:face.cheek_l",
    "@role:face.cheek_r",
    "@role:face.cheek_lower_l",
    "@role:face.cheek_lower_r",
    "@role:face.cheek_inner_l",
    "@role:face.cheek_inner_r",
    "@role:face.cheek_outer_l",
    "@role:face.cheek_outer_r",
    "@role:face.masseter_l",
    "@role:face.masseter_r",
    "@role:face.tongue",
    "@role:face.tongue_2",
    "@role:face.tongue_3",
    "@role:face.tongue_4",
    "@role:face.nose_tip",
];

/// Returns `true` if `candidate` is a strict descendant of `ancestor` in `composite_parents`.
fn is_strict_descendant(candidate: usize, ancestor: usize, composite_parents: &[i16]) -> bool {
    if candidate == ancestor || candidate >= composite_parents.len() {
        return false;
    }
    let mut cur = candidate;
    for _ in 0..composite_parents.len() {
        let parent = composite_parents[cur];
        if parent < 0 {
            return false;
        }
        let p_idx = parent as usize;
        if p_idx == ancestor {
            return true;
        }
        if p_idx >= composite_parents.len() || p_idx == cur {
            return false;
        }
        cur = p_idx;
    }
    false
}

/// Returns `true` if `bone_index` belongs to the head-attached facial sub-skeleton.
///
/// - For multi-sub-skeleton rigs (`sub_skeleton_attachments.len() > 1`), returns `true` **ONLY**
///   for bones in a sub-skeleton (`sub_i > 0`) whose `attach_bone` is `SKEL_Head`, a descendant
///   of `SKEL_Head`, or a direct non-root ancestor of `SKEL_Head` via `composite_parents`.
///   All `sub0` bones (`sub_i == 0`) return `false`, eliminating `sub0` body/coat traps.
/// - For single-hierarchy rigs (`sub_skeleton_attachments.len() <= 1`), returns `true` only when
///   `head_bone_idx` is a strict ancestor of `bone_index` in `composite_parents`.
pub fn is_bone_in_facial_subskel(
    bone_index: usize,
    sub_skeleton_attachments: &[(u32, u16, u16)],
    composite_parents: &[i16],
    head_bone_idx: Option<usize>,
) -> bool {
    let Some(head_idx) = head_bone_idx else {
        return false;
    };
    if bone_index >= composite_parents.len() || head_idx >= composite_parents.len() {
        return false;
    }
    if bone_index == head_idx {
        return false;
    }

    if sub_skeleton_attachments.len() > 1 {
        let mut base = 0usize;
        for &(sub_i, sub_count, attach_bone) in sub_skeleton_attachments {
            let count = sub_count as usize;
            if bone_index >= base && bone_index < base.saturating_add(count) {
                if sub_i == 0 {
                    return false;
                }
                let attach_idx = attach_bone as usize;
                if attach_idx >= composite_parents.len() {
                    return false;
                }
                if attach_idx == head_idx
                    || is_strict_descendant(attach_idx, head_idx, composite_parents)
                {
                    return true;
                }
                // Allow a sub-skeleton attached to an ancestor of `SKEL_Head` (e.g., `SKEL_Neck_1`)
                // as long as the attachment bone is not a detached root (`parent < 0`) and is
                // either `SKEL_Head`'s direct parent or `bone_index` itself descends from `SKEL_Head`.
                let head_parent = composite_parents[head_idx];
                if head_parent >= 0
                    && head_parent as usize == attach_idx
                    && composite_parents[attach_idx] >= 0
                {
                    return true;
                }
                return is_strict_descendant(bone_index, head_idx, composite_parents);
            }
            base = base.saturating_add(count);
        }
        false
    } else {
        is_strict_descendant(bone_index, head_idx, composite_parents)
    }
}

/// Returns `true` if `upper` contains any hard-excluded eye/brow/lid/skin trap token.
#[inline]
pub fn has_excluded_facial_token(upper: &str) -> bool {
    FACIAL_EXCLUDED_TOKENS
        .iter()
        .any(|tok| upper.contains(tok))
}

/// Strictly classify a facial rig bone name (`FACIAL_*`, `FB_*`, or `FACE_*`) into its primary
/// canonical `@role:face.*` semantic role token and specificity priority (`higher wins`).
///
/// Returns `None` immediately when `!in_facial_subskel` or when the bone name contains any
/// excluded trap token (`EYE`, `BROW`, `LID`, `LASH`, `PUPIL`, `CORNEA`, `ORBIT`, `SKIN`).
pub fn classify_facial_semantic_role_strict(
    bone_name: &str,
    in_facial_subskel: bool,
) -> Option<(&'static str, u8)> {
    classify_facial_semantic_roles_strict(bone_name, in_facial_subskel)
        .into_iter()
        .next()
}

/// Strictly classify a facial rig bone into all matching `@role:face.*` semantic role tokens
/// (primary role first, followed by any anatomical cluster alias such as `@role:face.cheek_lower_l`
/// alongside `@role:face.cheek_l`).
///
/// Returns an empty `Vec` when `!in_facial_subskel` or when the bone name is excluded.
pub fn classify_facial_semantic_roles_strict(
    bone_name: &str,
    in_facial_subskel: bool,
) -> Vec<(&'static str, u8)> {
    if !in_facial_subskel {
        return Vec::new();
    }
    let trimmed = bone_name.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let upper = trimmed.to_ascii_uppercase();
    if !(upper.starts_with("FB_") || upper.starts_with("FACIAL_") || upper.starts_with("FACE_")) {
        return Vec::new();
    }
    if has_excluded_facial_token(&upper) {
        return Vec::new();
    }

    let is_left = upper.contains("_L_")
        || upper.starts_with("L_")
        || upper.ends_with("_L")
        || upper.contains("LEFT");
    let is_right = upper.contains("_R_")
        || upper.starts_with("R_")
        || upper.ends_with("_R")
        || upper.contains("RIGHT");
    let is_center = !is_left && !is_right;

    // 1. Nose tip (`FACIAL_C_NoseTip`, `FB_NoseTip_000`, `FACIAL_noseTip`)
    if upper.contains("NOSE") && upper.contains("TIP") {
        let prio = if is_center { 10 } else { 6 };
        return vec![("@role:face.nose_tip", prio)];
    }

    // 2. Jaw (`FACIAL_C_Jaw`, `FB_Jaw_000`, `FACIAL_jaw`, `FB_Jaw`, `FACE_Jaw`)
    if upper.contains("JAW") && !upper.contains("CHIN") {
        let prio = if matches!(
            upper.as_str(),
            "FACIAL_C_JAW" | "FB_JAW_000" | "FB_JAW" | "FACIAL_JAW" | "FACE_JAW"
        ) {
            10
        } else if is_center
            && !upper.contains("UNDER")
            && !upper.contains("SUB")
            && !upper.contains("SIDE")
        {
            8
        } else {
            4
        };
        return vec![("@role:face.jaw", prio)];
    }

    // 3. Masseter (`FACIAL_L_Masseter`, `FACIAL_R_Masseter`, `FB_L_Masseter_000`, etc.)
    if upper.contains("MASSETER") {
        if is_left && !is_right {
            return vec![("@role:face.masseter_l", 10)];
        }
        if is_right && !is_left {
            return vec![("@role:face.masseter_r", 10)];
        }
        return Vec::new();
    }

    // 4. Tongue chain (`FACIAL_C_Tongue1..4`, `FB_Tongue_000..003`, `FACIAL_tongueA..D`)
    if upper.contains("TONGUE") {
        if upper.ends_with('4')
            || upper.ends_with("_003")
            || upper.ends_with("TONGUED")
            || upper.ends_with("_D")
        {
            return vec![("@role:face.tongue_4", 10)];
        }
        if upper.ends_with('3')
            || upper.ends_with("_002")
            || upper.ends_with("TONGUEC")
            || upper.ends_with("_C")
        {
            return vec![("@role:face.tongue_3", 10)];
        }
        if upper.ends_with('2')
            || upper.ends_with("_001")
            || upper.ends_with("TONGUEB")
            || upper.ends_with("_B")
        {
            return vec![("@role:face.tongue_2", 10)];
        }
        let prio = if matches!(
            upper.as_str(),
            "FACIAL_C_TONGUE1"
                | "FACIAL_C_TONGUE"
                | "FB_TONGUE_000"
                | "FB_TONGUE"
                | "FACIAL_TONGUEA"
                | "FACIAL_TONGUE"
                | "FACE_TONGUE"
        ) {
            10
        } else {
            6
        };
        return vec![("@role:face.tongue", prio)];
    }

    // 5. Cheeks (`CheekLower` prio 10 > `CheekInner` 8 > `CheekOuter` 7 > generic 6 > `CheekBone` 4)
    // Emits BOTH the canonical `@role:face.cheek_{l,r}` (with priority ordering) AND the
    // anatomical sub-cluster role (`cheek_lower_{l,r}`, `cheek_inner_{l,r}`, `cheek_outer_{l,r}`).
    if upper.contains("CHEEK") {
        if !(is_left ^ is_right) {
            return Vec::new();
        }
        let (base_role, lower_role, inner_role, outer_role) = if is_left {
            (
                "@role:face.cheek_l",
                "@role:face.cheek_lower_l",
                "@role:face.cheek_inner_l",
                "@role:face.cheek_outer_l",
            )
        } else {
            (
                "@role:face.cheek_r",
                "@role:face.cheek_lower_r",
                "@role:face.cheek_inner_r",
                "@role:face.cheek_outer_r",
            )
        };

        if upper.contains("LOWER") {
            return vec![(base_role, 10), (lower_role, 10)];
        }
        if upper.contains("INNER") {
            return vec![(base_role, 8), (inner_role, 10)];
        }
        if upper.contains("OUTER") {
            return vec![(base_role, 7), (outer_role, 10)];
        }
        if upper.contains("PUFF") {
            return vec![(base_role, 9), (lower_role, 8)];
        }
        if !upper.contains("BONE") && !upper.contains("HIGH") {
            return vec![(base_role, 6)];
        }
        return vec![(base_role, 4)];
    }

    // 6. Lip corners (`FACIAL_L_LipCorner`, `FB_L_Lip_Corner_000`, etc.)
    if upper.contains("LIP") && (upper.contains("CORNER") || upper.contains("CRNR")) {
        let prio = if !upper.contains("SUB") && !upper.contains("IN") {
            10
        } else {
            6
        };
        if is_left && !is_right {
            return vec![("@role:face.lip_corner_l", prio)];
        }
        if is_right && !is_left {
            return vec![("@role:face.lip_corner_r", prio)];
        }
        return Vec::new();
    }

    // 7. Upper lip (`FACIAL_C_LipUpper`, `FB_UpperLip_000`, `FACIAL_L/R_LipUpper*`)
    if upper.contains("LIP") && (upper.contains("UPPER") || upper.contains("TOP")) {
        if is_center {
            let prio = if matches!(
                upper.as_str(),
                "FACIAL_C_LIPUPPER"
                    | "FACIAL_C_UPPERLIP"
                    | "FB_UPPERLIP_000"
                    | "FACIAL_LIPUPPER"
            ) {
                10
            } else if upper.contains("ROOT") {
                9
            } else {
                8
            };
            return vec![("@role:face.lip_upper", prio)];
        }
        let prio = if upper.contains("OUTER") {
            8
        } else if upper.contains("INNER") {
            9
        } else {
            10
        };
        if is_left && !is_right {
            return vec![("@role:face.lip_upper_l", prio)];
        }
        if is_right && !is_left {
            return vec![("@role:face.lip_upper_r", prio)];
        }
        return Vec::new();
    }

    // 8. Lower lip (`FACIAL_C_LipLower`, `FB_LowerLip_000`, `FACIAL_L/R_LipLower*`)
    if upper.contains("LIP")
        && (upper.contains("LOWER") || upper.contains("BOT") || upper.contains("BOTTOM"))
    {
        if is_center {
            let prio = if matches!(
                upper.as_str(),
                "FACIAL_C_LIPLOWER"
                    | "FACIAL_C_LOWERLIP"
                    | "FB_LOWERLIP_000"
                    | "FACIAL_LIPLOWER"
            ) {
                10
            } else if upper.contains("ROOT") {
                9
            } else {
                8
            };
            return vec![("@role:face.lip_lower", prio)];
        }
        let prio = if upper.contains("OUTER") {
            8
        } else if upper.contains("INNER") {
            9
        } else {
            10
        };
        if is_left && !is_right {
            return vec![("@role:face.lip_lower_l", prio)];
        }
        if is_right && !is_left {
            return vec![("@role:face.lip_lower_r", prio)];
        }
        return Vec::new();
    }

    Vec::new()
}

/// Resolve all `@role:face.*` semantic roles for a skeleton given its bone names,
/// composite parent array, sub-skeleton attachments, and `SKEL_Head` composite index.
///
/// Returns a deterministic map of `@role:face.*` -> winning composite bone index.
pub fn resolve_facial_role_indices(
    bone_names: &[&str],
    sub_skeleton_attachments: &[(u32, u16, u16)],
    composite_parents: &[i16],
    head_bone_idx: Option<usize>,
) -> BTreeMap<&'static str, usize> {
    let mut best: BTreeMap<&'static str, (u8, usize)> = BTreeMap::new();
    for (idx, &name) in bone_names.iter().enumerate() {
        let in_sub = is_bone_in_facial_subskel(
            idx,
            sub_skeleton_attachments,
            composite_parents,
            head_bone_idx,
        );
        if !in_sub {
            continue;
        }
        for (role, prio) in classify_facial_semantic_roles_strict(name, true) {
            let replace = match best.get(role) {
                Some(&(prev_prio, _)) => prio > prev_prio,
                None => true,
            };
            if replace {
                best.insert(role, (prio, idx));
            }
        }
    }
    best.into_iter().map(|(k, (_, idx))| (k, idx)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_classifier_rejects_when_not_in_facial_subskel() {
        assert_eq!(classify_facial_semantic_role_strict("FACIAL_C_Jaw", false), None);
        assert_eq!(classify_facial_semantic_role_strict("FACIAL_C_LipUpper", false), None);
        assert_eq!(classify_facial_semantic_role_strict("FACIAL_L_CheekLower", false), None);
        assert_eq!(classify_facial_semantic_role_strict("FB_Jaw_000", false), None);
        assert!(classify_facial_semantic_roles_strict("FACIAL_C_Jaw", false).is_empty());
    }

    #[test]
    fn strict_classifier_excludes_all_epic17_eye_brow_lid_and_skin_traps() {
        let traps = [
            "FACIAL_L_CheekEyeOuterSkin",
            "FACIAL_R_CheekEyeOuterSkin",
            "FACIAL_C_LipUpperSkin",
            "FACIAL_C_LipLowerSkin",
            "FACIAL_R_CheekLowerSkin",
            "FACIAL_L_CheekLowerSkin",
            "FACIAL_L_Eye",
            "FACIAL_R_EyeLidUpper",
            "FACIAL_L_BrowInner",
            "FACIAL_R_EyelashUpper",
            "FACIAL_L_Pupil",
            "FACIAL_R_Cornea",
            "FACIAL_L_OrbitLower",
            "FB_L_Eye_000",
            "FB_R_Lid_Upper_000",
            "FB_L_Brow_Out_000",
            "SKEL_Head",
            "AUX_L_Chest",
        ];
        for bone in traps {
            assert_eq!(
                classify_facial_semantic_role_strict(bone, true),
                None,
                "trap bone `{bone}` must be strictly excluded"
            );
            assert!(
                classify_facial_semantic_roles_strict(bone, true).is_empty(),
                "trap bone `{bone}` must produce no cluster roles"
            );
        }
    }

    #[test]
    fn strict_classifier_maps_full_anatomical_clusters_and_cheek_priorities() {
        // Jaw
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_C_Jaw", true),
            Some(("@role:face.jaw", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FB_Jaw_000", true),
            Some(("@role:face.jaw", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_jaw", true),
            Some(("@role:face.jaw", 10))
        );

        // Lips (center, lateral, corners)
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_C_LipUpper", true),
            Some(("@role:face.lip_upper", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FB_UpperLip_000", true),
            Some(("@role:face.lip_upper", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_L_LipUpper", true),
            Some(("@role:face.lip_upper_l", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_R_LipUpper", true),
            Some(("@role:face.lip_upper_r", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_C_LipLower", true),
            Some(("@role:face.lip_lower", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FB_LowerLip_000", true),
            Some(("@role:face.lip_lower", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_L_LipLower", true),
            Some(("@role:face.lip_lower_l", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_R_LipLower", true),
            Some(("@role:face.lip_lower_r", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_L_LipCorner", true),
            Some(("@role:face.lip_corner_l", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_R_LipCorner", true),
            Some(("@role:face.lip_corner_r", 10))
        );

        // Cheeks: CheekLower (10) > CheekInner (8) > CheekOuter (7), plus sub-cluster roles
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_L_CheekLower", true),
            Some(("@role:face.cheek_l", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_L_CheekInner", true),
            Some(("@role:face.cheek_l", 8))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_L_CheekOuter", true),
            Some(("@role:face.cheek_l", 7))
        );
        assert_eq!(
            classify_facial_semantic_roles_strict("FACIAL_L_CheekLower", true),
            vec![("@role:face.cheek_l", 10), ("@role:face.cheek_lower_l", 10)]
        );
        assert_eq!(
            classify_facial_semantic_roles_strict("FACIAL_R_CheekInner", true),
            vec![("@role:face.cheek_r", 8), ("@role:face.cheek_inner_r", 10)]
        );
        assert_eq!(
            classify_facial_semantic_roles_strict("FACIAL_R_CheekOuter", true),
            vec![("@role:face.cheek_r", 7), ("@role:face.cheek_outer_r", 10)]
        );

        // Masseters
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_L_Masseter", true),
            Some(("@role:face.masseter_l", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_R_Masseter", true),
            Some(("@role:face.masseter_r", 10))
        );

        // Tongue chain 1..4
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_C_Tongue1", true),
            Some(("@role:face.tongue", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FB_Tongue_000", true),
            Some(("@role:face.tongue", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_tongueA", true),
            Some(("@role:face.tongue", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_C_Tongue2", true),
            Some(("@role:face.tongue_2", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_C_Tongue3", true),
            Some(("@role:face.tongue_3", 10))
        );
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_C_Tongue4", true),
            Some(("@role:face.tongue_4", 10))
        );

        // Nose tip
        assert_eq!(
            classify_facial_semantic_role_strict("FACIAL_C_NoseTip", true),
            Some(("@role:face.nose_tip", 10))
        );
    }

    #[test]
    fn multi_subskel_gate_blocks_sub0_traps_and_accepts_sub1_head_bones() {
        // Simulate an RDR2-like composite rig:
        // - sub0: 800 bones (indices 0..800), with SKEL_ROOT=0, SKEL_Pelvis=1, SKEL_Neck=2, SKEL_Head=3,
        //   and Epic #17 sub0 traps at 359 (FACIAL_L_Jaw), 472 (FACIAL_R_CheekLowerSkin), 754 (FACIAL_C_Chin).
        // - sub1: 24 facial bones (indices 800..824) attached to SKEL_Head (3).
        // - sub2: 10 coat/prop bones (indices 824..834) attached to SKEL_Pelvis (1).
        let total = 834usize;
        let mut parents = vec![0i16; total];
        parents[0] = -1; // SKEL_ROOT
        parents[1] = 0;  // SKEL_Pelvis
        parents[2] = 1;  // SKEL_Neck_1
        parents[3] = 2;  // SKEL_Head
        // Even if sub0 traps are parented under SKEL_Head in sub0, sub0 MUST be rejected!
        parents[359] = 3;
        parents[472] = 3;
        parents[754] = 3;
        parents[800] = 3;
        parents[801..824].fill(800);
        parents[824] = 1;
        parents[825..834].fill(824);

        let sub_attachments = vec![(0u32, 800u16, 0u16), (1u32, 24u16, 3u16), (2u32, 10u16, 1u16)];
        let head_idx = Some(3usize);

        // Epic #17 sub0 traps are all rejected
        assert!(!is_bone_in_facial_subskel(359, &sub_attachments, &parents, head_idx));
        assert!(!is_bone_in_facial_subskel(472, &sub_attachments, &parents, head_idx));
        assert!(!is_bone_in_facial_subskel(754, &sub_attachments, &parents, head_idx));
        // SKEL_Head itself is not a facial bone
        assert!(!is_bone_in_facial_subskel(3, &sub_attachments, &parents, head_idx));
        // sub2 (attached to pelvis) is rejected
        assert!(!is_bone_in_facial_subskel(824, &sub_attachments, &parents, head_idx));
        assert!(!is_bone_in_facial_subskel(830, &sub_attachments, &parents, head_idx));
        // All real sub1 bones (attached to SKEL_Head) are accepted
        for i in 800..824 {
            assert!(
                is_bone_in_facial_subskel(i, &sub_attachments, &parents, head_idx),
                "sub1 bone index {i} must be in facial sub-skeleton"
            );
        }

        // End-to-end resolution test with realistic sub0 traps + real sub1 facial bones
        let mut names = vec!["SKEL_Dummy"; total];
        names[0] = "SKEL_ROOT";
        names[1] = "SKEL_Pelvis";
        names[2] = "SKEL_Neck_1";
        names[3] = "SKEL_Head";
        names[359] = "FACIAL_L_Jaw";
        names[472] = "FACIAL_R_CheekLowerSkin";
        names[754] = "FACIAL_C_Chin";

        let real_sub1: &[&str] = &[
            "FACIAL_C_Jaw",
            "FACIAL_C_LipUpper",
            "FACIAL_L_LipUpper",
            "FACIAL_R_LipUpper",
            "FACIAL_C_LipLower",
            "FACIAL_L_LipLower",
            "FACIAL_R_LipLower",
            "FACIAL_L_LipCorner",
            "FACIAL_R_LipCorner",
            "FACIAL_L_CheekLower",
            "FACIAL_R_CheekLower",
            "FACIAL_L_CheekInner",
            "FACIAL_R_CheekInner",
            "FACIAL_L_CheekOuter",
            "FACIAL_R_CheekOuter",
            "FACIAL_L_Masseter",
            "FACIAL_R_Masseter",
            "FACIAL_C_Tongue1",
            "FACIAL_C_Tongue2",
            "FACIAL_C_Tongue3",
            "FACIAL_C_Tongue4",
            "FACIAL_C_NoseTip",
            "FACIAL_L_CheekEyeOuterSkin", // sub1 trap -> must be excluded!
            "FACIAL_C_LipUpperSkin",      // sub1 trap -> must be excluded!
        ];
        for (offset, &name) in real_sub1.iter().enumerate() {
            names[800 + offset] = name;
        }

        let resolved = resolve_facial_role_indices(&names, &sub_attachments, &parents, head_idx);
        assert_eq!(resolved.get("@role:face.jaw"), Some(&800));
        assert_eq!(resolved.get("@role:face.lip_upper"), Some(&801));
        assert_eq!(resolved.get("@role:face.lip_upper_l"), Some(&802));
        assert_eq!(resolved.get("@role:face.lip_upper_r"), Some(&803));
        assert_eq!(resolved.get("@role:face.lip_lower"), Some(&804));
        assert_eq!(resolved.get("@role:face.lip_lower_l"), Some(&805));
        assert_eq!(resolved.get("@role:face.lip_lower_r"), Some(&806));
        assert_eq!(resolved.get("@role:face.lip_corner_l"), Some(&807));
        assert_eq!(resolved.get("@role:face.lip_corner_r"), Some(&808));
        // CheekLower (10) beats CheekInner (8) and CheekOuter (7) for @role:face.cheek_{l,r}
        assert_eq!(resolved.get("@role:face.cheek_l"), Some(&809));
        assert_eq!(resolved.get("@role:face.cheek_r"), Some(&810));
        assert_eq!(resolved.get("@role:face.cheek_lower_l"), Some(&809));
        assert_eq!(resolved.get("@role:face.cheek_lower_r"), Some(&810));
        assert_eq!(resolved.get("@role:face.cheek_inner_l"), Some(&811));
        assert_eq!(resolved.get("@role:face.cheek_inner_r"), Some(&812));
        assert_eq!(resolved.get("@role:face.cheek_outer_l"), Some(&813));
        assert_eq!(resolved.get("@role:face.cheek_outer_r"), Some(&814));
        assert_eq!(resolved.get("@role:face.masseter_l"), Some(&815));
        assert_eq!(resolved.get("@role:face.masseter_r"), Some(&816));
        assert_eq!(resolved.get("@role:face.tongue"), Some(&817));
        assert_eq!(resolved.get("@role:face.tongue_2"), Some(&818));
        assert_eq!(resolved.get("@role:face.tongue_3"), Some(&819));
        assert_eq!(resolved.get("@role:face.tongue_4"), Some(&820));
        assert_eq!(resolved.get("@role:face.nose_tip"), Some(&821));
        assert_eq!(resolved.len(), ALL_FACIAL_SEMANTIC_ROLES.len());
    }

    #[test]
    fn single_hierarchy_rig_accepts_only_strict_head_descendants() {
        // Single hierarchy: 0=Root, 1=Pelvis, 2=Head, 3=FACIAL_C_Jaw (child of 2),
        // 4=FACIAL_C_Tongue1 (child of 3), 5=FACIAL_L_Jaw (body trap child of 1).
        let parents = vec![-1i16, 0, 1, 2, 3, 1];
        let single_sub = vec![(0u32, 6u16, 0u16)];
        let head_idx = Some(2usize);

        assert!(!is_bone_in_facial_subskel(0, &single_sub, &parents, head_idx));
        assert!(!is_bone_in_facial_subskel(1, &single_sub, &parents, head_idx));
        assert!(!is_bone_in_facial_subskel(2, &single_sub, &parents, head_idx));
        assert!(is_bone_in_facial_subskel(3, &single_sub, &parents, head_idx));
        assert!(is_bone_in_facial_subskel(4, &single_sub, &parents, head_idx));
        assert!(!is_bone_in_facial_subskel(5, &single_sub, &parents, head_idx));
        // Empty sub_skeleton_attachments behaves identically as single-hierarchy.
        assert!(is_bone_in_facial_subskel(3, &[], &parents, head_idx));
        assert!(!is_bone_in_facial_subskel(5, &[], &parents, head_idx));
    }
}
