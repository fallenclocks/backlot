use std::collections::{BTreeMap, BTreeSet, VecDeque};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::{
    body_profile::{BodyProfileSpec, GarmentRefitParams},
    body_proxy::{is_valid_contact_part, CANONICAL_BODY_PROXY_PARTS},
    contact_driver::{ContactDriverChannel, VALID_CONTACT_DRIVER_INPUT_CHANNELS},
    manifest::{
        ContactAnchorKind, ContactRuleSpec, IkTargetKind, PackManifest, SocketKind, SocketSpec,
    },
};

/// Canonical built-in engine-agnostic semantic landmark IDs resolved automatically without
/// requiring a custom `[custom_landmarks.<name>]` entry in `body_profile.toml`.
pub const VALID_ANCHOR_LANDMARKS: &[&str] = &[
    "face.mouth_center",
    "face.nose_tip",
    "face.jaw_hinge",
    "pelvis.corridor_entry",
    "hand.prop_socket_r",
    "hand.prop_socket_l",
];

/// Structural validator for open `namespace.identifier` semantic landmarks (both built-in and
/// custom `body_profile.toml` `[custom_landmarks.<name>]` entries).
///
/// Enforces:
/// - length `3..=64` ASCII bytes,
/// - characters strictly ASCII alphanumeric (`a-z`, `A-Z`, `0-9`), `'_'`, or `'.'`,
/// - no whitespace, `".."`, `'/'`, or `'\\'`,
/// - at least two non-empty dot-separated segments (`namespace.identifier`).
pub fn is_valid_anchor_landmark(landmark: &str) -> bool {
    let bytes = landmark.as_bytes();
    if !(3..=64).contains(&bytes.len()) {
        return false;
    }
    if landmark.contains("..") || landmark.contains('/') || landmark.contains('\\') {
        return false;
    }
    if !bytes
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
    {
        return false;
    }
    let mut seg_count = 0usize;
    for seg in landmark.split('.') {
        if seg.is_empty() {
            return false;
        }
        seg_count += 1;
    }
    seg_count >= 2
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LintSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintIssue {
    pub code: &'static str,
    pub severity: LintSeverity,
    pub field: String,
    pub message: String,
    pub hint: Option<String>,
}

fn is_valid_pack_id(id: &str) -> bool {
    let parts: Vec<&str> = id.split('.').collect();
    if parts.len() < 2 {
        return false;
    }
    parts.iter().all(|p| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

fn lint_contact_rule(rule: &ContactRuleSpec, field_prefix: &str, issues: &mut Vec<LintIssue>) {
    if !is_valid_contact_part(&rule.part_a) {
        issues.push(LintIssue {
            code: "E0228",
            severity: LintSeverity::Error,
            field: format!("{field_prefix}.part_a"),
            message: format!("invalid contact rule part_a `{}`", rule.part_a),
            hint: Some(
                "Use a canonical body-proxy part (`pelvis`, `belly`, `chest`, `head`, `l_upper_arm`, `l_forearm`, `l_hand`, `r_upper_arm`, `r_forearm`, `r_hand`, `l_thigh`, `l_calf`, `l_foot`, `r_thigh`, `r_calf`, `r_foot`) or `*`."
                    .into(),
            ),
        });
    }
    if !is_valid_contact_part(&rule.part_b) {
        issues.push(LintIssue {
            code: "E0228",
            severity: LintSeverity::Error,
            field: format!("{field_prefix}.part_b"),
            message: format!("invalid contact rule part_b `{}`", rule.part_b),
            hint: Some(
                "Use a canonical body-proxy part (`pelvis`, `belly`, `chest`, `head`, `l_upper_arm`, `l_forearm`, `l_hand`, `r_upper_arm`, `r_forearm`, `r_hand`, `l_thigh`, `l_calf`, `l_foot`, `r_thigh`, `r_calf`, `r_foot`) or `*`."
                    .into(),
            ),
        });
    }
    if let Some(d) = rule.max_depth_mm {
        if !d.is_finite() || d < 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{field_prefix}.max_depth_mm"),
                message: format!("contact rule max_depth_mm {d} must be finite and >= 0"),
                hint: None,
            });
        }
    }
}

fn is_builtin_garment_socket(name: &str) -> bool {
    matches!(
        name,
        "garment:collar"
            | "garment:zipper"
            | "garment:waistband_front"
            | "garment:waistband_back"
            | "garment:hem"
    )
}

fn lint_bclip_path(bclip_path: &str, field: String, issues: &mut Vec<LintIssue>) {
    let has_drive = bclip_path.as_bytes().get(1) == Some(&b':');
    if bclip_path.trim().is_empty()
        || bclip_path.contains("..")
        || bclip_path.starts_with('/')
        || bclip_path.starts_with('\\')
        || has_drive
        || !bclip_path.ends_with(".bclip")
    {
        issues.push(LintIssue {
            code: "E0219",
            severity: LintSeverity::Error,
            field,
            message: format!(
                "invalid bclip_path `{bclip_path}`: must be a relative `.bclip` path without `..`"
            ),
            hint: Some("Use a pack-relative path such as `clips/entry_initiator.bclip`.".into()),
        });
    }
}

fn lint_bone_or_socket_ref(
    name: &str,
    manifest: &PackManifest,
    external_sockets: &BTreeSet<String>,
    field: &str,
    issues: &mut Vec<LintIssue>,
) {
    if name.contains(':') {
        if is_builtin_garment_socket(name) {
            return;
        }
        let local_bare = name
            .strip_prefix(&format!("{}:", manifest.pack.id))
            .unwrap_or(name);
        let in_body_profiles = manifest
            .body_profiles
            .iter()
            .any(|bp| bp.sockets.contains_key(name) || bp.sockets.contains_key(local_bare));
        if !manifest.sockets.contains_key(name)
            && !manifest.sockets.contains_key(local_bare)
            && !in_body_profiles
            && !external_sockets.contains(name)
        {
            issues.push(LintIssue {
                code: "E0229",
                severity: LintSeverity::Error,
                field: field.to_string(),
                message: format!("unknown namespaced socket reference `{name}`"),
                hint: Some(
                    "Declare `[sockets.<name>]` in this pack or a dependency pack.".into(),
                ),
            });
        }
    }
}

/// Lint a single pack manifest for structural, SemVer, graph, IK, and Blender invariants.
pub fn lint_manifest(manifest: &PackManifest) -> Vec<LintIssue> {
    lint_manifest_with_externals(
        manifest,
        &BTreeSet::new(),
        &BTreeSet::new(),
        &BTreeSet::new(),
    )
}

/// Discover socket names declared in a pack directory's optional sibling `body_profile.toml`
/// or `body_profiles/*.toml` files so `schema_version = 2` manifests can reference anatomy sockets
/// without duplicating them inside `manifest.toml`.
pub(crate) fn discover_pack_body_profile_sockets(pack_dir: &std::path::Path) -> BTreeSet<String> {
    let mut sockets = BTreeSet::new();
    let mut collect_from = |path: &std::path::Path| {
        if let Ok(bp) = crate::body_profile::load_body_profile_from_file(path) {
            for name in bp.sockets.keys() {
                sockets.insert(name.clone());
            }
        }
    };
    let root_bp = pack_dir.join("body_profile.toml");
    if root_bp.is_file() {
        collect_from(&root_bp);
    }
    let bp_dir = pack_dir.join("body_profiles");
    if bp_dir.is_dir() {
        if let Ok(rd) = std::fs::read_dir(&bp_dir) {
            let mut paths: Vec<std::path::PathBuf> = rd
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("toml"))
                .collect();
            paths.sort();
            for p in paths {
                collect_from(&p);
            }
        }
    }
    sockets
}

/// Lint `manifest` and additionally verify that every referenced `bclip_path` resolves to an
/// existing `.bclip` file inside `pack_dir` (honoring `assets.clips_dir`, defaulting to `"clips"`),
/// while also resolving socket names declared in sibling `body_profile.toml` / `body_profiles/*.toml`.
pub fn lint_manifest_in_dir(manifest: &PackManifest, pack_dir: &std::path::Path) -> Vec<LintIssue> {
    let bp_sockets = discover_pack_body_profile_sockets(pack_dir);
    let empty = BTreeSet::new();
    let mut issues = lint_manifest_with_externals(manifest, &empty, &empty, &bp_sockets);
    let clips_dir = manifest
        .assets
        .clips_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("clips");

    let mut check_exists = |bclip_path: &str, field: String| {
        let trimmed = bclip_path.trim();
        let has_drive = trimmed.as_bytes().get(1) == Some(&b':');
        if trimmed.is_empty()
            || trimmed.contains("..")
            || trimmed.starts_with('/')
            || trimmed.starts_with('\\')
            || has_drive
            || !trimmed.ends_with(".bclip")
        {
            return;
        }
        let direct = pack_dir.join(trimmed);
        let under_clips = pack_dir.join(clips_dir).join(trimmed);
        if !direct.is_file() && !under_clips.is_file() {
            issues.push(LintIssue {
                code: "E0219",
                severity: LintSeverity::Error,
                field,
                message: format!(
                    "bclip_path `{trimmed}` does not resolve to an existing file under `{}`",
                    pack_dir.display()
                ),
                hint: Some(format!(
                    "Ensure `{trimmed}` exists in the pack directory (or under `{clips_dir}/`)."
                )),
            });
        }
    };

    for (s_idx, scene) in manifest.scenes.iter().enumerate() {
        for (n_idx, node) in scene.nodes.iter().enumerate() {
            for (c_idx, clip) in node.clips.iter().enumerate() {
                if let Some(path) = clip.bclip_path.as_deref() {
                    check_exists(
                        path,
                        format!("scenes[{s_idx}].nodes[{n_idx}].clips[{c_idx}].bclip_path"),
                    );
                }
            }
        }
    }
    for (o_idx, ov) in manifest.overrides.iter().enumerate() {
        for (c_idx, clip) in ov.clip_replacements.iter().enumerate() {
            if let Some(path) = clip.bclip_path.as_deref() {
                check_exists(
                    path,
                    format!("overrides[{o_idx}].clip_replacements[{c_idx}].bclip_path"),
                );
            }
        }
    }
    for (l_idx, layer) in manifest.anim_layers.iter().enumerate() {
        if let Some(path) = layer.bclip_path.as_deref() {
            check_exists(path, format!("anim_layers[{l_idx}].bclip_path"));
        }
    }

    issues
}

/// Lint a pack manifest while also permitting `bone_masks` declared by already-loaded dependency packs.
pub fn lint_manifest_with_bone_masks(
    manifest: &PackManifest,
    external_masks: &BTreeSet<String>,
) -> Vec<LintIssue> {
    lint_manifest_with_externals(
        manifest,
        external_masks,
        &BTreeSet::new(),
        &BTreeSet::new(),
    )
}

/// Lint a pack manifest while permitting `bone_masks`, `contact_profiles`, and `sockets` from dependency packs.
pub fn lint_manifest_with_externals(
    manifest: &PackManifest,
    external_masks: &BTreeSet<String>,
    external_contact_profiles: &BTreeSet<String>,
    external_sockets: &BTreeSet<String>,
) -> Vec<LintIssue> {
    let mut issues = Vec::new();

    if !is_valid_pack_id(&manifest.pack.id) {
        issues.push(LintIssue {
            code: "E0201",
            severity: LintSeverity::Error,
            field: "pack.id".into(),
            message: format!("invalid pack id `{}`", manifest.pack.id),
            hint: Some("Use dot-namespaced lowercase ASCII, e.g. `acme.grappling-core`.".into()),
        });
    }

    if Version::parse(&manifest.pack.version).is_err() {
        issues.push(LintIssue {
            code: "E0202",
            severity: LintSeverity::Error,
            field: "pack.version".into(),
            message: format!("invalid SemVer version `{}`", manifest.pack.version),
            hint: Some("Use strict SemVer 2.0.0 such as `1.0.0`.".into()),
        });
    }

    for (dep_id, req) in &manifest.dependencies {
        if VersionReq::parse(req).is_err() {
            issues.push(LintIssue {
                code: "E0202",
                severity: LintSeverity::Error,
                field: format!("dependencies.{dep_id}"),
                message: format!("invalid SemVer requirement `{req}`"),
                hint: Some("Use a valid SemVer range such as `^1.0.0` or `>=0.2.0`.".into()),
            });
        }
    }

    for (conf_id, req) in &manifest.conflicts {
        if VersionReq::parse(req).is_err() {
            issues.push(LintIssue {
                code: "E0202",
                severity: LintSeverity::Error,
                field: format!("conflicts.{conf_id}"),
                message: format!("invalid SemVer requirement `{req}`"),
                hint: Some("Use a valid SemVer range such as `>=0.1.0`.".into()),
            });
        }
    }

    if manifest.blender.coordinate_space != "z_up_rh" || manifest.blender.forward_axis != "-Y" {
        issues.push(LintIssue {
            code: "W0202",
            severity: LintSeverity::Warning,
            field: "blender".into(),
            message: format!(
                "non-standard Blender export convention ({} / forward {})",
                manifest.blender.coordinate_space, manifest.blender.forward_axis
            ),
            hint: Some("Recommended Blender convention is `z_up_rh` with `forward_axis = \"-Y\"`.".into()),
        });
    }

    for (c_idx, cat) in manifest.pack.categories.iter().enumerate() {
        if cat.trim().is_empty() {
            issues.push(LintIssue {
                code: "W0203",
                severity: LintSeverity::Warning,
                field: format!("pack.categories[{c_idx}]"),
                message: "pack category entry must not be empty or whitespace-only".into(),
                hint: Some("Use non-empty neutral category strings.".into()),
            });
        }
    }

    if manifest.scenes.is_empty()
        && manifest.overrides.is_empty()
        && manifest.distributions.is_empty()
        && manifest.anim_layers.is_empty()
        && manifest.sockets.is_empty()
        && manifest.contact_drivers.is_empty()
        && manifest.spring_bones.is_empty()
        && manifest.garment_states.is_empty()
        && manifest.body_profiles.is_empty()
        && manifest.anchor_models.is_empty()
        && manifest.vfs_mounts.is_empty()
        && manifest.meta_patches.is_empty()
        && manifest.mlo_carve_outs.is_empty()
        && manifest.world_swaps.is_empty()
        && manifest.pool_hints.is_empty()
        && manifest.audio_overrides.is_empty()
        && manifest.radio_stations.is_empty()
    {
        issues.push(LintIssue {
            code: "E0203",
            severity: LintSeverity::Error,
            field: "scenes".into(),
            message: "pack must define at least one scene, override, distribution, anim_layer, socket, contact_driver, spring_bone, garment_state, body_profile, anchor_model, VFS/world/pool, or audio/radio section".into(),
            hint: Some("Add at least one `[[scenes]]`, `[[overrides]]`, `[[distributions]]`, `[[anim_layers]]`, `[sockets.<name>]`, `[[contact_drivers]]`, `[[spring_bones]]`, `[garment_states.<name>]`, `[[body_profiles]]`, `[[anchor_models]]`, `[[vfs_mounts]]`, `[[meta_patches]]`, `[[mlo_carve_outs]]`, `[[world_swaps]]`, `[[pool_hints]]`, `[[audio_overrides]]`, or `[[radio_stations]]` entry.".into()),
        });
    }

    for mask_name in manifest.bone_masks.keys() {
        if external_masks.contains(mask_name) {
            issues.push(LintIssue {
                code: "W0206",
                severity: LintSeverity::Warning,
                field: format!("bone_masks.{mask_name}"),
                message: format!(
                    "bone_mask `{mask_name}` collides with an external bone mask from another pack"
                ),
                hint: Some(format!(
                    "Use `{}:{mask_name}` for unambiguous reference.",
                    manifest.pack.id
                )),
            });
        }
    }

    for (socket_name, socket) in &manifest.sockets {
        lint_socket_spec(socket_name, socket, "sockets", &mut issues);
    }

    for (profile_name, profile) in &manifest.contact_profiles {
        for (r_idx, rule) in profile.rules.iter().enumerate() {
            lint_contact_rule(
                rule,
                &format!("contact_profiles.{profile_name}.rules[{r_idx}]"),
                &mut issues,
            );
        }
    }

    let mut seen_scenes = BTreeSet::new();
    for (s_idx, scene) in manifest.scenes.iter().enumerate() {
        if !seen_scenes.insert(scene.id.as_str()) {
            issues.push(LintIssue {
                code: "E0210",
                severity: LintSeverity::Error,
                field: format!("scenes[{s_idx}].id"),
                message: format!("duplicate scene id `{}`", scene.id),
                hint: Some("Scene IDs must be unique within a pack.".into()),
            });
        }

        for (c_idx, cat) in scene.categories.iter().enumerate() {
            if cat.trim().is_empty() {
                issues.push(LintIssue {
                    code: "W0203",
                    severity: LintSeverity::Warning,
                    field: format!("scenes[{s_idx}].categories[{c_idx}]"),
                    message: "scene category entry must not be empty or whitespace-only".into(),
                    hint: Some("Use non-empty neutral category strings.".into()),
                });
            }
        }

        if !scene.approach.timeout_sec.is_finite() || scene.approach.timeout_sec <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("scenes[{s_idx}].approach.timeout_sec"),
                message: format!(
                    "approach.timeout_sec {} must be finite and > 0",
                    scene.approach.timeout_sec
                ),
                hint: None,
            });
        }
        if !scene.approach.max_slope_deg.is_finite()
            || !(0.0..=45.0).contains(&scene.approach.max_slope_deg)
        {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("scenes[{s_idx}].approach.max_slope_deg"),
                message: format!(
                    "approach.max_slope_deg {} out of [0, 45]",
                    scene.approach.max_slope_deg
                ),
                hint: None,
            });
        }
        if let Some(cap_r) = scene.approach.capture_radius_m {
            if !cap_r.is_finite() || !(0.25..=3.0).contains(&cap_r) {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].approach.capture_radius_m"),
                    message: format!("approach.capture_radius_m {cap_r} out of [0.25, 3.0]"),
                    hint: None,
                });
            }
        }
        if let Some(sep) = scene.approach.pair_separation_m {
            if !sep.is_finite() || !(0.15..=3.0).contains(&sep) {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].approach.pair_separation_m"),
                    message: format!("approach.pair_separation_m {sep} out of [0.15, 3.0]"),
                    hint: None,
                });
            }
        }
        if !scene.approach.clearance_radius_m.is_finite()
            || !(0.25..=3.0).contains(&scene.approach.clearance_radius_m)
        {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("scenes[{s_idx}].approach.clearance_radius_m"),
                message: format!(
                    "approach.clearance_radius_m {} out of [0.25, 3.0]",
                    scene.approach.clearance_radius_m
                ),
                hint: None,
            });
        }
        if let Some(warp_dur) = scene.approach.warp_duration_sec {
            if !warp_dur.is_finite() || !(0.0..=1.0).contains(&warp_dur) {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].approach.warp_duration_sec"),
                    message: format!("approach.warp_duration_sec {warp_dur} out of [0.0, 1.0]"),
                    hint: None,
                });
            }
        }

        let mut roles = BTreeSet::new();
        for (r_idx, role) in scene.roles.iter().enumerate() {
            if !roles.insert(role.slot.as_str()) {
                issues.push(LintIssue {
                    code: "E0210",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].roles[{r_idx}].slot"),
                    message: format!("duplicate role slot `{}`", role.slot),
                    hint: None,
                });
            }
            if !role.max_knee_flex_deg.is_finite()
                || !(0.0..=90.0).contains(&role.max_knee_flex_deg)
            {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].roles[{r_idx}].max_knee_flex_deg"),
                    message: format!("max_knee_flex_deg {} out of [0, 90]", role.max_knee_flex_deg),
                    hint: None,
                });
            }
            if !role.yield_weight.is_finite() || !(0.0..=1.0).contains(&role.yield_weight) {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].roles[{r_idx}].yield_weight"),
                    message: format!("yield_weight {} out of [0, 1]", role.yield_weight),
                    hint: None,
                });
            }
        }

        let mut node_ids = BTreeSet::new();
        let mut adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (n_idx, node) in scene.nodes.iter().enumerate() {
            if !node_ids.insert(node.id.as_str()) {
                issues.push(LintIssue {
                    code: "E0210",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].nodes[{n_idx}].id"),
                    message: format!("duplicate node id `{}`", node.id),
                    hint: None,
                });
            }
            if node.duration_sec <= 0.0 || !node.duration_sec.is_finite() {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].nodes[{n_idx}].duration_sec"),
                    message: "node duration_sec must be > 0".into(),
                    hint: None,
                });
            }
            if let Some(hl) = node.inertialize_half_life_sec {
                if !hl.is_finite() || hl < 0.0 {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!(
                            "scenes[{s_idx}].nodes[{n_idx}].inertialize_half_life_sec"
                        ),
                        message: format!(
                            "node inertialize_half_life_sec {hl} must be finite and >= 0"
                        ),
                        hint: None,
                    });
                }
            }

            for (e_role, &stiffness) in &node.euphoria_stiffness {
                if !roles.contains(e_role.as_str()) {
                    issues.push(LintIssue {
                        code: "E0205",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].euphoria_stiffness.{e_role}"),
                        message: format!("euphoria_stiffness references unknown role `{e_role}`"),
                        hint: Some("Declare the role under `[[scenes.roles]]`.".into()),
                    });
                }
                if !stiffness.is_finite() || !(0.0..=1.0).contains(&stiffness) {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].euphoria_stiffness.{e_role}"),
                        message: format!("euphoria_stiffness {stiffness} out of [0.0, 1.0]"),
                        hint: None,
                    });
                }
            }

            for (c_idx, clip) in node.clips.iter().enumerate() {
                if !roles.contains(clip.role.as_str()) {
                    issues.push(LintIssue {
                        code: "E0205",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].clips[{c_idx}].role"),
                        message: format!("clip references unknown role `{}`", clip.role),
                        hint: Some("Declare the role under `[[scenes.roles]]`.".into()),
                    });
                }
                let local_bare = clip
                    .bone_mask
                    .strip_prefix(&format!("{}:", manifest.pack.id))
                    .unwrap_or(&clip.bone_mask);
                if !manifest.bone_masks.contains_key(&clip.bone_mask)
                    && !manifest.bone_masks.contains_key(local_bare)
                    && !external_masks.contains(&clip.bone_mask)
                {
                    issues.push(LintIssue {
                        code: "E0206",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].clips[{c_idx}].bone_mask"),
                        message: format!("clip references unknown bone_mask `{}`", clip.bone_mask),
                        hint: Some("Define `[bone_masks.<name>]` in manifest.toml.".into()),
                    });
                }
                if !clip.rate.is_finite() || clip.rate <= 0.0 {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].clips[{c_idx}].rate"),
                        message: format!("clip rate {} must be finite and > 0", clip.rate),
                        hint: None,
                    });
                }
                if !clip.blend_in_sec.is_finite() || clip.blend_in_sec < 0.0 {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!(
                            "scenes[{s_idx}].nodes[{n_idx}].clips[{c_idx}].blend_in_sec"
                        ),
                        message: format!(
                            "clip blend_in_sec {} must be finite and >= 0",
                            clip.blend_in_sec
                        ),
                        hint: None,
                    });
                }
                if !clip.blend_out_sec.is_finite() || clip.blend_out_sec < 0.0 {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!(
                            "scenes[{s_idx}].nodes[{n_idx}].clips[{c_idx}].blend_out_sec"
                        ),
                        message: format!(
                            "clip blend_out_sec {} must be finite and >= 0",
                            clip.blend_out_sec
                        ),
                        hint: None,
                    });
                }
                if let Some(bclip_path) = &clip.bclip_path {
                    lint_bclip_path(
                        bclip_path,
                        format!("scenes[{s_idx}].nodes[{n_idx}].clips[{c_idx}].bclip_path"),
                        &mut issues,
                    );
                } else if clip.anim_dict.trim().is_empty() || clip.anim_clip.trim().is_empty() {
                    issues.push(LintIssue {
                        code: "E0219",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].clips[{c_idx}]"),
                        message: "clip must define either `bclip_path` or both non-empty `anim_dict` and `anim_clip`".into(),
                        hint: Some("Set `bclip_path = \"clips/...bclip\"` or provide `anim_dict` and `anim_clip`.".into()),
                    });
                }
            }

            if let Some(profile_name) = &node.contact_profile {
                let local_bare = profile_name
                    .strip_prefix(&format!("{}:", manifest.pack.id))
                    .unwrap_or(profile_name);
                if !manifest.contact_profiles.contains_key(profile_name)
                    && !manifest.contact_profiles.contains_key(local_bare)
                    && !external_contact_profiles.contains(profile_name)
                {
                    issues.push(LintIssue {
                        code: "E0228",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].contact_profile"),
                        message: format!("node references unknown contact_profile `{profile_name}`"),
                        hint: Some("Define `[contact_profiles.<name>]` in manifest.toml.".into()),
                    });
                }
            }

            for (r_idx, rule) in node.contact_rules.iter().enumerate() {
                lint_contact_rule(
                    rule,
                    &format!("scenes[{s_idx}].nodes[{n_idx}].contact_rules[{r_idx}]"),
                    &mut issues,
                );
            }

            for (role_key, rpost) in &node.postures {
                if !roles.contains(role_key.as_str()) {
                    issues.push(LintIssue {
                        code: "E0205",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].postures.{role_key}"),
                        message: format!(
                            "per-role posture references unknown role `{role_key}`"
                        ),
                        hint: Some("Match a `slot` declared in `[[scenes.roles]]`.".into()),
                    });
                }
                if !rpost.surface_offset_m.is_finite()
                    || rpost.surface_offset_m.abs() > 2.0
                {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!(
                            "scenes[{s_idx}].nodes[{n_idx}].postures.{role_key}.surface_offset_m"
                        ),
                        message: "role posture surface_offset_m must be finite and within [-2.0, 2.0] m"
                            .into(),
                        hint: None,
                    });
                }
                if let Some(yaw) = rpost.facing_override_deg {
                    if !yaw.is_finite() || yaw.abs() > 360.0 {
                        issues.push(LintIssue {
                            code: "E0209",
                            severity: LintSeverity::Error,
                            field: format!(
                                "scenes[{s_idx}].nodes[{n_idx}].postures.{role_key}.facing_override_deg"
                            ),
                            message: "role posture facing_override_deg must be finite and within [-360, 360] deg"
                                .into(),
                            hint: None,
                        });
                    }
                }
            }

            let all_anchors: Vec<(String, std::borrow::Cow<'_, crate::manifest::ContactAnchorSpec>)> =
                node.contact_anchor
                    .iter()
                    .map(|ca| {
                        (
                            format!("scenes[{s_idx}].nodes[{n_idx}].contact_anchor"),
                            std::borrow::Cow::Borrowed(ca),
                        )
                    })
                    .chain(node.contact_anchors.iter().enumerate().map(|(a_idx, ca)| {
                        (
                            format!("scenes[{s_idx}].nodes[{n_idx}].contact_anchors[{a_idx}]"),
                            std::borrow::Cow::Borrowed(ca),
                        )
                    }))
                    .chain(node.contacts.iter().enumerate().map(|(c_idx, sc)| {
                        (
                            format!("scenes[{s_idx}].nodes[{n_idx}].contacts[{c_idx}]"),
                            std::borrow::Cow::Owned(sc.to_contact_anchor()),
                        )
                    }))
                    .collect();

            for (ca_prefix, ca) in all_anchors {
                if !roles.contains(ca.source_role.as_str()) {
                    issues.push(LintIssue {
                        code: "E0205",
                        severity: LintSeverity::Error,
                        field: format!("{ca_prefix}.source_role"),
                        message: format!(
                            "contact_anchor references unknown source_role `{}`",
                            ca.source_role
                        ),
                        hint: None,
                    });
                }
                if !roles.contains(ca.target_role.as_str()) {
                    issues.push(LintIssue {
                        code: "E0205",
                        severity: LintSeverity::Error,
                        field: format!("{ca_prefix}.target_role"),
                        message: format!(
                            "contact_anchor references unknown target_role `{}`",
                            ca.target_role
                        ),
                        hint: None,
                    });
                }
                if !ca.offset_local.iter().all(|v| v.is_finite()) {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("{ca_prefix}.offset_local"),
                        message: "contact_anchor offset_local must contain only finite values"
                            .into(),
                        hint: None,
                    });
                }
                if matches!(
                    ca.kind,
                    ContactAnchorKind::BoneToBone | ContactAnchorKind::CorridorAlign
                ) {
                    let kind_label = match ca.kind {
                        ContactAnchorKind::CorridorAlign => "corridor_align",
                        _ => "bone_to_bone",
                    };
                    let src_bone = ca.source_bone.as_deref().unwrap_or("").trim();
                    if src_bone.is_empty() {
                        issues.push(LintIssue {
                            code: "E0229",
                            severity: LintSeverity::Error,
                            field: format!("{ca_prefix}.source_bone"),
                            message: format!(
                                "contact_anchor with kind=`{kind_label}` requires non-empty `source_bone`"
                            ),
                            hint: Some("Specify a bone name (e.g. `SKEL_Head`, `FACIAL_jaw`) or declared `[sockets.<name>]`.".into()),
                        });
                    } else {
                        lint_bone_or_socket_ref(
                            src_bone,
                            manifest,
                            external_sockets,
                            &format!("{ca_prefix}.source_bone"),
                            &mut issues,
                        );
                    }
                    let dst_bone = ca.target_bone.as_deref().unwrap_or("").trim();
                    let has_candidates = ca.kind == ContactAnchorKind::CorridorAlign
                        && !ca.candidate_target_bones.is_empty();
                    if dst_bone.is_empty() && !has_candidates {
                        issues.push(LintIssue {
                            code: "E0229",
                            severity: LintSeverity::Error,
                            field: format!("{ca_prefix}.target_bone"),
                            message: format!(
                                "contact_anchor with kind=`{kind_label}` requires non-empty `target_bone`"
                            ),
                            hint: Some("Specify a bone name (e.g. `SKEL_Pelvis`, `SKEL_L_Finger11`) or declared `[sockets.<name>]`.".into()),
                        });
                    } else if !dst_bone.is_empty() {
                        lint_bone_or_socket_ref(
                            dst_bone,
                            manifest,
                            external_sockets,
                            &format!("{ca_prefix}.target_bone"),
                            &mut issues,
                        );
                    }
                    for (c_idx, cand) in ca.candidate_target_bones.iter().enumerate() {
                        let c_trim = cand.trim();
                        if c_trim.is_empty() {
                            issues.push(LintIssue {
                                code: "E0229",
                                severity: LintSeverity::Error,
                                field: format!("{ca_prefix}.candidate_target_bones[{c_idx}]"),
                                message: "contact_anchor candidate_target_bones entry must not be empty".into(),
                                hint: None,
                            });
                        } else {
                            lint_bone_or_socket_ref(
                                c_trim,
                                manifest,
                                external_sockets,
                                &format!("{ca_prefix}.candidate_target_bones[{c_idx}]"),
                                &mut issues,
                            );
                        }
                    }
                }
                if let Some(max_cone) = ca.max_cone_deg {
                    if !max_cone.is_finite() || !(0.0..=180.0).contains(&max_cone) {
                        issues.push(LintIssue {
                            code: "E0209",
                            severity: LintSeverity::Error,
                            field: format!("{ca_prefix}.max_cone_deg"),
                            message: "contact_anchor max_cone_deg must be finite and within 0.0..=180.0".into(),
                            hint: None,
                        });
                    }
                }
                if let Some(min_d) = ca.min_depth_m {
                    if !min_d.is_finite() {
                        issues.push(LintIssue {
                            code: "E0209",
                            severity: LintSeverity::Error,
                            field: format!("{ca_prefix}.min_depth_m"),
                            message: "contact_anchor min_depth_m must be finite".into(),
                            hint: None,
                        });
                    }
                }
                if let Some(max_d) = ca.max_depth_m {
                    if !max_d.is_finite() {
                        issues.push(LintIssue {
                            code: "E0209",
                            severity: LintSeverity::Error,
                            field: format!("{ca_prefix}.max_depth_m"),
                            message: "contact_anchor max_depth_m must be finite".into(),
                            hint: None,
                        });
                    } else if let Some(min_d) = ca.min_depth_m {
                        if min_d.is_finite() && max_d < min_d {
                            issues.push(LintIssue {
                                code: "E0209",
                                severity: LintSeverity::Error,
                                field: format!("{ca_prefix}.max_depth_m"),
                                message: format!(
                                    "contact_anchor max_depth_m ({max_d}) must be >= min_depth_m ({min_d})"
                                ),
                                hint: None,
                            });
                        }
                    }
                }
            }

            for (p_idx, pin) in node.ik_pins.iter().enumerate() {
                if !roles.contains(pin.source_role.as_str()) {
                    issues.push(LintIssue {
                        code: "E0205",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].ik_pins[{p_idx}].source_role"),
                        message: format!("IK pin references unknown source_role `{}`", pin.source_role),
                        hint: None,
                    });
                }
                if !pin.offset_local.iter().all(|v| v.is_finite()) {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!(
                            "scenes[{s_idx}].nodes[{n_idx}].ik_pins[{p_idx}].offset_local"
                        ),
                        message: "IK pin offset_local must contain only finite values".into(),
                        hint: None,
                    });
                }
                if pin.target_kind == IkTargetKind::RoleBone {
                    match &pin.target_role {
                        Some(tr) if roles.contains(tr.as_str()) => {}
                        Some(tr) => issues.push(LintIssue {
                            code: "E0205",
                            severity: LintSeverity::Error,
                            field: format!("scenes[{s_idx}].nodes[{n_idx}].ik_pins[{p_idx}].target_role"),
                            message: format!("IK pin references unknown target_role `{tr}`"),
                            hint: None,
                        }),
                        None => issues.push(LintIssue {
                            code: "E0207",
                            severity: LintSeverity::Error,
                            field: format!("scenes[{s_idx}].nodes[{n_idx}].ik_pins[{p_idx}].target_role"),
                            message: "IK pin with target_kind=`role_bone` requires `target_role`".into(),
                            hint: None,
                        }),
                    }
                    let target_bone = pin.target_bone.as_deref().unwrap_or("").trim();
                    if target_bone.is_empty() {
                        issues.push(LintIssue {
                            code: "E0207",
                            severity: LintSeverity::Error,
                            field: format!("scenes[{s_idx}].nodes[{n_idx}].ik_pins[{p_idx}].target_bone"),
                            message: "IK pin with target_kind=`role_bone` requires `target_bone`".into(),
                            hint: None,
                        });
                    } else {
                        lint_bone_or_socket_ref(
                            target_bone,
                            manifest,
                            external_sockets,
                            &format!("scenes[{s_idx}].nodes[{n_idx}].ik_pins[{p_idx}].target_bone"),
                            &mut issues,
                        );
                    }
                }
                let mut prev_t = -1.0f32;
                for (k_idx, &[t, w]) in pin.weight_curve.iter().enumerate() {
                    if !t.is_finite()
                        || !w.is_finite()
                        || t < prev_t
                        || t < 0.0
                        || t > node.duration_sec
                        || !(0.0..=1.0).contains(&w)
                    {
                        issues.push(LintIssue {
                            code: "E0208",
                            severity: LintSeverity::Error,
                            field: format!("scenes[{s_idx}].nodes[{n_idx}].ik_pins[{p_idx}].weight_curve[{k_idx}]"),
                            message: format!("invalid IK weight_curve point [{t}, {w}] for duration {}", node.duration_sec),
                            hint: Some("Timestamps must be finite and monotonic within [0, duration_sec] and weights within [0, 1].".into()),
                        });
                    }
                    if t.is_finite() {
                        prev_t = t;
                    }
                }
            }

            for (e_idx, eff) in node.effectors.iter().enumerate() {
                if !roles.contains(eff.source_role.as_str()) {
                    issues.push(LintIssue {
                        code: "E0205",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].effectors[{e_idx}].source_role"),
                        message: format!(
                            "effector references unknown source_role `{}`",
                            eff.source_role
                        ),
                        hint: None,
                    });
                }
                let source_bone = eff.source_bone.trim();
                if source_bone.is_empty() {
                    issues.push(LintIssue {
                        code: "E0229",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].effectors[{e_idx}].source_bone"),
                        message: "effector `source_bone` must not be empty".into(),
                        hint: None,
                    });
                } else {
                    lint_bone_or_socket_ref(
                        source_bone,
                        manifest,
                        external_sockets,
                        &format!("scenes[{s_idx}].nodes[{n_idx}].effectors[{e_idx}].source_bone"),
                        &mut issues,
                    );
                }
                if !eff.offset_local.iter().all(|v| v.is_finite()) {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].effectors[{e_idx}].offset_local"),
                        message: "effector offset_local must contain only finite values".into(),
                        hint: None,
                    });
                }
                if !eff.rotation_deg.iter().all(|v| v.is_finite()) {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].effectors[{e_idx}].rotation_deg"),
                        message: "effector rotation_deg must contain only finite values".into(),
                        hint: None,
                    });
                }
                if eff.target_kind == IkTargetKind::RoleBone {
                    match &eff.target_role {
                        Some(tr) if roles.contains(tr.as_str()) => {}
                        Some(tr) => issues.push(LintIssue {
                            code: "E0205",
                            severity: LintSeverity::Error,
                            field: format!("scenes[{s_idx}].nodes[{n_idx}].effectors[{e_idx}].target_role"),
                            message: format!("effector references unknown target_role `{tr}`"),
                            hint: None,
                        }),
                        None => issues.push(LintIssue {
                            code: "E0207",
                            severity: LintSeverity::Error,
                            field: format!("scenes[{s_idx}].nodes[{n_idx}].effectors[{e_idx}].target_role"),
                            message: "effector with target_kind=`role_bone` requires `target_role`".into(),
                            hint: None,
                        }),
                    }
                    let target_bone = eff.target_bone.as_deref().unwrap_or("").trim();
                    if target_bone.is_empty() {
                        issues.push(LintIssue {
                            code: "E0207",
                            severity: LintSeverity::Error,
                            field: format!("scenes[{s_idx}].nodes[{n_idx}].effectors[{e_idx}].target_bone"),
                            message: "effector with target_kind=`role_bone` requires `target_bone`".into(),
                            hint: None,
                        });
                    } else {
                        lint_bone_or_socket_ref(
                            target_bone,
                            manifest,
                            external_sockets,
                            &format!("scenes[{s_idx}].nodes[{n_idx}].effectors[{e_idx}].target_bone"),
                            &mut issues,
                        );
                    }
                }
                for (curve_name, curve) in [
                    ("position_weight_curve", &eff.position_weight_curve),
                    ("orientation_weight_curve", &eff.orientation_weight_curve),
                ] {
                    let mut prev_t = -1.0f32;
                    for (k_idx, &[t, w]) in curve.iter().enumerate() {
                        if !t.is_finite()
                            || !w.is_finite()
                            || t < prev_t
                            || t < 0.0
                            || t > node.duration_sec
                            || !(0.0..=1.0).contains(&w)
                        {
                            issues.push(LintIssue {
                                code: "E0208",
                                severity: LintSeverity::Error,
                                field: format!(
                                    "scenes[{s_idx}].nodes[{n_idx}].effectors[{e_idx}].{curve_name}[{k_idx}]"
                                ),
                                message: format!(
                                    "invalid effector {curve_name} point [{t}, {w}] for duration {}",
                                    node.duration_sec
                                ),
                                hint: Some(
                                    "Timestamps must be finite and monotonic within [0, duration_sec] and weights within [0, 1]."
                                        .into(),
                                ),
                            });
                        }
                        if t.is_finite() {
                            prev_t = t;
                        }
                    }
                }
            }

            for (w_idx, win) in node.windows.iter().enumerate() {
                if !roles.contains(win.role.as_str()) {
                    issues.push(LintIssue {
                        code: "E0205",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].windows[{w_idx}].role"),
                        message: format!("window references unknown role `{}`", win.role),
                        hint: None,
                    });
                }
                if !win.start_sec.is_finite()
                    || !win.end_sec.is_finite()
                    || win.start_sec < 0.0
                    || win.start_sec >= win.end_sec
                    || win.end_sec > node.duration_sec
                {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].windows[{w_idx}]"),
                        message: format!(
                            "window [{}, {}] invalid for node duration {}",
                            win.start_sec, win.end_sec, node.duration_sec
                        ),
                        hint: None,
                    });
                }
            }

            for (k_idx, kf) in node.keyframes.iter().enumerate() {
                if !roles.contains(kf.role.as_str()) {
                    issues.push(LintIssue {
                        code: "E0205",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].keyframes[{k_idx}].role"),
                        message: format!("keyframe references unknown role `{}`", kf.role),
                        hint: None,
                    });
                }
                if !kf.time_sec.is_finite()
                    || kf.time_sec < 0.0
                    || (node.duration_sec.is_finite() && kf.time_sec > node.duration_sec)
                {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].keyframes[{k_idx}].time_sec"),
                        message: format!(
                            "keyframe time_sec {} invalid for node duration {}",
                            kf.time_sec, node.duration_sec
                        ),
                        hint: None,
                    });
                }
                if kf.kind == crate::manifest::KeyframeKind::PropAttach {
                    let is_detach = kf
                        .params
                        .get("detach")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let has_prop = kf
                        .params
                        .get("prop")
                        .and_then(|v| v.as_str())
                        .map(|s| !s.trim().is_empty())
                        .unwrap_or(false);
                    if !is_detach && !has_prop {
                        issues.push(LintIssue {
                            code: "E0219",
                            severity: LintSeverity::Error,
                            field: format!("scenes[{s_idx}].nodes[{n_idx}].keyframes[{k_idx}].params.prop"),
                            message: "prop_attach keyframe requires a non-empty `prop` string param when `detach` is not true".into(),
                            hint: Some("Set `params.prop = \"prop_cs_coffee_cup\"` or `params.detach = true`.".into()),
                        });
                    }
                }
                if kf.kind == crate::manifest::KeyframeKind::GarmentState
                    && (kf.garment_slot.is_none() || kf.garment_state.is_none())
                {
                    issues.push(LintIssue {
                        code: "E0219",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].keyframes[{k_idx}]"),
                        message: "garment_state keyframe requires both `garment_slot` and `garment_state`".into(),
                        hint: Some("Set `garment_slot = \"outerwear\"` and `garment_state = \"open\"`.".into()),
                    });
                }
            }
        }

        if !node_ids.contains(scene.entry_node.as_str()) {
            issues.push(LintIssue {
                code: "E0203",
                severity: LintSeverity::Error,
                field: format!("scenes[{s_idx}].entry_node"),
                message: format!("entry_node `{}` does not exist", scene.entry_node),
                hint: Some("Set `entry_node` to a valid node id in `[[scenes.nodes]]`.".into()),
            });
        }

        for (e_idx, edge) in scene.edges.iter().enumerate() {
            if !node_ids.contains(edge.from.as_str()) {
                issues.push(LintIssue {
                    code: "E0204",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].edges[{e_idx}].from"),
                    message: format!("edge `from` references unknown node `{}`", edge.from),
                    hint: None,
                });
            }
            if !node_ids.contains(edge.to.as_str()) {
                issues.push(LintIssue {
                    code: "E0204",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].edges[{e_idx}].to"),
                    message: format!("edge `to` references unknown node `{}`", edge.to),
                    hint: None,
                });
            }
            if !edge.crossfade_sec.is_finite() || edge.crossfade_sec < 0.0 {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].edges[{e_idx}].crossfade_sec"),
                    message: format!(
                        "edge crossfade_sec {} must be finite and >= 0",
                        edge.crossfade_sec
                    ),
                    hint: None,
                });
            }
            if let Some(hl) = edge.inertialize_half_life_sec {
                if !hl.is_finite() || hl < 0.0 {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!(
                            "scenes[{s_idx}].edges[{e_idx}].inertialize_half_life_sec"
                        ),
                        message: format!(
                            "edge inertialize_half_life_sec {hl} must be finite and >= 0"
                        ),
                        hint: None,
                    });
                }
            }
            for (c_idx, cond) in edge.conditions.iter().enumerate() {
                if !roles.contains(cond.role.as_str()) {
                    issues.push(LintIssue {
                        code: "E0205",
                        severity: LintSeverity::Error,
                        field: format!(
                            "scenes[{s_idx}].edges[{e_idx}].conditions[{c_idx}].role"
                        ),
                        message: format!("edge condition references unknown role `{}`", cond.role),
                        hint: None,
                    });
                }
                if let Some(partner) = cond.partner_role.as_deref() {
                    if !roles.contains(partner) {
                        issues.push(LintIssue {
                            code: "E0205",
                            severity: LintSeverity::Error,
                            field: format!(
                                "scenes[{s_idx}].edges[{e_idx}].conditions[{c_idx}].partner_role"
                            ),
                            message: format!(
                                "edge condition references unknown partner_role `{partner}`"
                            ),
                            hint: None,
                        });
                    }
                }
                if let Some(val) = cond.value {
                    if !val.is_finite() {
                        issues.push(LintIssue {
                            code: "E0209",
                            severity: LintSeverity::Error,
                            field: format!(
                                "scenes[{s_idx}].edges[{e_idx}].conditions[{c_idx}].value"
                            ),
                            message: "condition value must be finite".into(),
                            hint: None,
                        });
                    }
                }
            }
            if node_ids.contains(edge.from.as_str()) && node_ids.contains(edge.to.as_str()) {
                adj.entry(edge.from.as_str())
                    .or_default()
                    .push(edge.to.as_str());
            }
        }

        // BFS reachability check for orphaned graph nodes.
        if node_ids.contains(scene.entry_node.as_str()) {
            let mut visited = BTreeSet::new();
            let mut queue = VecDeque::new();
            visited.insert(scene.entry_node.as_str());
            queue.push_back(scene.entry_node.as_str());
            while let Some(curr) = queue.pop_front() {
                if let Some(nexts) = adj.get(curr) {
                    for &n in nexts {
                        if visited.insert(n) {
                            queue.push_back(n);
                        }
                    }
                }
            }
            for node in &scene.nodes {
                if !visited.contains(node.id.as_str()) {
                    issues.push(LintIssue {
                        code: "W0201",
                        severity: LintSeverity::Warning,
                        field: format!("scenes[{s_idx}].nodes.{}", node.id),
                        message: format!("node `{}` is unreachable from entry_node `{}`", node.id, scene.entry_node),
                        hint: Some("Connect it via `[[scenes.edges]]` or remove the unused node.".into()),
                    });
                }
            }
        }
    }

    let mut seen_overrides = BTreeSet::new();
    for (o_idx, ov) in manifest.overrides.iter().enumerate() {
        if !seen_overrides.insert(ov.id.as_str()) {
            issues.push(LintIssue {
                code: "E0215",
                severity: LintSeverity::Error,
                field: format!("overrides[{o_idx}].id"),
                message: format!("duplicate override id `{}`", ov.id),
                hint: Some("Override IDs must be unique within a pack.".into()),
            });
        }

        let valid_target_scene = ov
            .target_scene
            .split_once(':')
            .is_some_and(|(pack_id, scene_id)| is_valid_pack_id(pack_id) && !scene_id.is_empty());
        if !valid_target_scene {
            issues.push(LintIssue {
                code: "E0216",
                severity: LintSeverity::Error,
                field: format!("overrides[{o_idx}].target_scene"),
                message: format!("invalid override target_scene `{}`", ov.target_scene),
                hint: Some("Use `<pack.id>:<scene_id>` format, e.g. `acme.grappling-core:wall_pin`.".into()),
            });
        }

        if ov.target_node.trim().is_empty() {
            issues.push(LintIssue {
                code: "E0217",
                severity: LintSeverity::Error,
                field: format!("overrides[{o_idx}].target_node"),
                message: "override target_node must not be empty".into(),
                hint: Some("Specify the node ID to override.".into()),
            });
        }

        if ov.clip_replacements.is_empty()
            && ov.audio_cues.is_empty()
            && ov.facial_expression.is_none()
            && ov.camera_hint.is_none()
        {
            issues.push(LintIssue {
                code: "W0205",
                severity: LintSeverity::Warning,
                field: format!("overrides[{o_idx}]"),
                message: format!("override `{}` has an empty payload", ov.id),
                hint: Some("Add clip_replacements, audio_cues, facial_expression, or camera_hint.".into()),
            });
        }

        for (c_idx, cond) in ov.conditions.iter().enumerate() {
            if let Some(val) = cond.value {
                if !val.is_finite() {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("overrides[{o_idx}].conditions[{c_idx}].value"),
                        message: "override condition value must be finite".into(),
                        hint: None,
                    });
                }
            }
        }

        for (c_idx, clip) in ov.clip_replacements.iter().enumerate() {
            if let Some(bclip_path) = &clip.bclip_path {
                lint_bclip_path(
                    bclip_path,
                    format!("overrides[{o_idx}].clip_replacements[{c_idx}].bclip_path"),
                    &mut issues,
                );
            } else if clip.anim_dict.trim().is_empty() || clip.anim_clip.trim().is_empty() {
                issues.push(LintIssue {
                    code: "E0219",
                    severity: LintSeverity::Error,
                    field: format!("overrides[{o_idx}].clip_replacements[{c_idx}]"),
                    message: "override clip_replacement must define either `bclip_path` or both non-empty `anim_dict` and `anim_clip`".into(),
                    hint: Some("Set `bclip_path = \"clips/...bclip\"` or provide `anim_dict` and `anim_clip`.".into()),
                });
            }
            if clip.bone_mask.trim().is_empty() {
                issues.push(LintIssue {
                    code: "E0218",
                    severity: LintSeverity::Error,
                    field: format!("overrides[{o_idx}].clip_replacements[{c_idx}].bone_mask"),
                    message: "override clip_replacement bone_mask must not be empty".into(),
                    hint: None,
                });
            }
            if !clip.rate.is_finite() || clip.rate <= 0.0 {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("overrides[{o_idx}].clip_replacements[{c_idx}].rate"),
                    message: format!("override clip rate {} must be finite and > 0", clip.rate),
                    hint: None,
                });
            }
            if !clip.blend_in_sec.is_finite() || clip.blend_in_sec < 0.0 {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("overrides[{o_idx}].clip_replacements[{c_idx}].blend_in_sec"),
                    message: format!(
                        "override clip blend_in_sec {} must be finite and >= 0",
                        clip.blend_in_sec
                    ),
                    hint: None,
                });
            }
            if !clip.blend_out_sec.is_finite() || clip.blend_out_sec < 0.0 {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("overrides[{o_idx}].clip_replacements[{c_idx}].blend_out_sec"),
                    message: format!(
                        "override clip blend_out_sec {} must be finite and >= 0",
                        clip.blend_out_sec
                    ),
                    hint: None,
                });
            }
        }

        for (k_idx, kf) in ov.audio_cues.iter().enumerate() {
            if !kf.time_sec.is_finite() || kf.time_sec < 0.0 {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("overrides[{o_idx}].audio_cues[{k_idx}].time_sec"),
                    message: format!(
                        "override audio_cue time_sec {} must be finite and >= 0",
                        kf.time_sec
                    ),
                    hint: None,
                });
            }
        }
    }

    let mut seen_dists = BTreeSet::new();
    for (d_idx, dist) in manifest.distributions.iter().enumerate() {
        if !seen_dists.insert(dist.id.as_str()) {
            issues.push(LintIssue {
                code: "E0226",
                severity: LintSeverity::Error,
                field: format!("distributions[{d_idx}].id"),
                message: format!("duplicate distribution id `{}`", dist.id),
                hint: None,
            });
        }
        if !dist.chance.is_finite() || !(0.0..=1.0).contains(&dist.chance) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("distributions[{d_idx}].chance"),
                message: format!("distribution chance {} out of [0.0, 1.0]", dist.chance),
                hint: None,
            });
        }
        if dist.add_tags.is_empty() {
            issues.push(LintIssue {
                code: "E0226",
                severity: LintSeverity::Error,
                field: format!("distributions[{d_idx}].add_tags"),
                message: "distribution rule must specify at least one tag in `add_tags`".into(),
                hint: None,
            });
        }
        for flag in &dist.match_flags {
            let name = flag.trim().strip_prefix('!').unwrap_or(flag.trim());
            if crate::distribution::parse_actor_flag(name).is_none() {
                issues.push(LintIssue {
                    code: "E0226",
                    severity: LintSeverity::Error,
                    field: format!("distributions[{d_idx}].match_flags"),
                    message: format!("unknown actor flag `{flag}`"),
                    hint: None,
                });
            }
        }
        for w in &dist.match_wearables {
            let name = w.trim().strip_prefix('!').unwrap_or(w.trim());
            if backlot_bridge::WearableFlags::from_canonical_name(name).is_none() {
                issues.push(LintIssue {
                    code: "E0226",
                    severity: LintSeverity::Error,
                    field: format!("distributions[{d_idx}].match_wearables"),
                    message: format!("unknown wearable `{w}`"),
                    hint: None,
                });
            }
        }
    }

    let mut seen_layers = BTreeSet::new();
    for (l_idx, layer) in manifest.anim_layers.iter().enumerate() {
        if !seen_layers.insert(layer.id.as_str()) {
            issues.push(LintIssue {
                code: "E0227",
                severity: LintSeverity::Error,
                field: format!("anim_layers[{l_idx}].id"),
                message: format!("duplicate anim_layer id `{}`", layer.id),
                hint: None,
            });
        }
        let local_bare = layer
            .bone_mask
            .strip_prefix(&format!("{}:", manifest.pack.id))
            .unwrap_or(&layer.bone_mask);
        if !manifest.bone_masks.contains_key(&layer.bone_mask)
            && !manifest.bone_masks.contains_key(local_bare)
            && !external_masks.contains(&layer.bone_mask)
        {
            issues.push(LintIssue {
                code: "E0206",
                severity: LintSeverity::Error,
                field: format!("anim_layers[{l_idx}].bone_mask"),
                message: format!("anim_layer references unknown bone_mask `{}`", layer.bone_mask),
                hint: Some("Define `[bone_masks.<name>]` in manifest.toml.".into()),
            });
        }
        if let Some(bclip_path) = &layer.bclip_path {
            lint_bclip_path(
                bclip_path,
                format!("anim_layers[{l_idx}].bclip_path"),
                &mut issues,
            );
        } else if layer.anim_dict.trim().is_empty() || layer.anim_clip.trim().is_empty() {
            issues.push(LintIssue {
                code: "E0219",
                severity: LintSeverity::Error,
                field: format!("anim_layers[{l_idx}]"),
                message: "anim_layer must define either `bclip_path` or both non-empty `anim_dict` and `anim_clip`".into(),
                hint: None,
            });
        }
        if !layer.rate.is_finite() || layer.rate <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("anim_layers[{l_idx}].rate"),
                message: format!("anim_layer rate {} must be finite and > 0", layer.rate),
                hint: None,
            });
        }
        lint_layer_condition(&layer.condition, l_idx, 0, &mut issues);
    }

    lint_contact_drivers_and_spring_bones(manifest, external_sockets, &mut issues);
    lint_body_profiles_and_anchor_models(manifest, &mut issues);
    lint_vfs_and_world_sections(manifest, &mut issues);
    lint_audio_sections(manifest, &mut issues);
    issues.extend(lint_held_probe_hand_clearance(manifest));

    issues
}

fn lint_socket_spec(
    socket_name: &str,
    socket: &SocketSpec,
    prefix: &str,
    issues: &mut Vec<LintIssue>,
) {
    if socket_name.trim().is_empty() {
        issues.push(LintIssue {
            code: "E0229",
            severity: LintSeverity::Error,
            field: prefix.into(),
            message: "socket name must not be empty".into(),
            hint: Some("Declare named sockets as `[sockets.<name>]`.".into()),
        });
    }
    if socket.parent_bone.trim().is_empty() {
        issues.push(LintIssue {
            code: "E0229",
            severity: LintSeverity::Error,
            field: format!("{prefix}.{socket_name}.parent_bone"),
            message: format!("socket `{socket_name}` requires a non-empty `parent_bone`"),
            hint: Some(
                "Set `parent_bone` to a skeleton bone name such as `SKEL_Head` or `SKEL_Pelvis`."
                    .into(),
            ),
        });
    }
    if !socket.offset_local.iter().all(|v| v.is_finite()) {
        issues.push(LintIssue {
            code: "E0209",
            severity: LintSeverity::Error,
            field: format!("{prefix}.{socket_name}.offset_local"),
            message: format!(
                "socket `{socket_name}` offset_local must contain only finite values"
            ),
            hint: None,
        });
    }
    if !socket.rotation_deg.iter().all(|v| v.is_finite()) {
        issues.push(LintIssue {
            code: "E0209",
            severity: LintSeverity::Error,
            field: format!("{prefix}.{socket_name}.rotation_deg"),
            message: format!(
                "socket `{socket_name}` rotation_deg must contain only finite values"
            ),
            hint: None,
        });
    }
    if let Some(part) = &socket.proxy_part {
        if !CANONICAL_BODY_PROXY_PARTS.contains(&part.as_str()) {
            issues.push(LintIssue {
                code: "E0229",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.proxy_part"),
                message: format!("socket `{socket_name}` has invalid proxy_part `{part}`"),
                hint: Some(
                    "Use a canonical body-proxy part (`pelvis`, `belly`, `chest`, `head`, `l_upper_arm`, `l_forearm`, `l_hand`, `r_upper_arm`, `r_forearm`, `r_hand`, `l_thigh`, `l_calf`, `l_foot`, `r_thigh`, `r_calf`, `r_foot`)."
                        .into(),
                ),
            });
        }
    }
    if let Some(entry_r) = socket.entry_radius_m {
        if !entry_r.is_finite() || entry_r <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.entry_radius_m"),
                message: format!("socket `{socket_name}` entry_radius_m must be finite and > 0"),
                hint: None,
            });
        }
    }
    if let Some(rx) = socket.entry_radius_x_m {
        if !rx.is_finite() || rx <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.entry_radius_x_m"),
                message: format!("socket `{socket_name}` entry_radius_x_m must be finite and > 0"),
                hint: None,
            });
        }
    }
    if let Some(rz) = socket.entry_radius_z_m {
        if !rz.is_finite() || rz <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.entry_radius_z_m"),
                message: format!("socket `{socket_name}` entry_radius_z_m must be finite and > 0"),
                hint: None,
            });
        }
    }
    if let Some(fd) = socket.funnel_depth_m {
        if !fd.is_finite() || fd < 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.funnel_depth_m"),
                message: format!("socket `{socket_name}` funnel_depth_m must be finite and >= 0"),
                hint: None,
            });
        }
    }
    if let Some(flare) = socket.funnel_flare_ratio {
        if !flare.is_finite() || flare < 1.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.funnel_flare_ratio"),
                message: format!(
                    "socket `{socket_name}` funnel_flare_ratio must be finite and >= 1.0"
                ),
                hint: None,
            });
        }
    }
    if let Some(n) = socket.keep_out_normal_local {
        let len_sq = n[0] * n[0] + n[1] * n[1] + n[2] * n[2];
        if !n.iter().all(|v| v.is_finite()) || !len_sq.is_finite() || len_sq <= 1e-8 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.keep_out_normal_local"),
                message: format!(
                    "socket `{socket_name}` keep_out_normal_local must be finite and non-zero"
                ),
                hint: None,
            });
        }
    }
    if let Some(clr) = socket.keep_out_clearance_m {
        if !clr.is_finite() || clr < 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.keep_out_clearance_m"),
                message: format!(
                    "socket `{socket_name}` keep_out_clearance_m must be finite and >= 0"
                ),
                hint: None,
            });
        }
    }
    if let Some(yt) = socket.entry_yield_threshold {
        if !yt.is_finite() || !(0.0..=1.0).contains(&yt) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.entry_yield_threshold"),
                message: format!(
                    "socket `{socket_name}` entry_yield_threshold must be finite and within 0.0..=1.0"
                ),
                hint: None,
            });
        }
    }
    if let Some(min_d) = socket.min_depth_m {
        if !min_d.is_finite() {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.min_depth_m"),
                message: format!("socket `{socket_name}` min_depth_m must be finite"),
                hint: None,
            });
        }
    }
    if let Some(max_d) = socket.max_depth_m {
        if !max_d.is_finite() {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.max_depth_m"),
                message: format!("socket `{socket_name}` max_depth_m must be finite"),
                hint: None,
            });
        } else if let Some(min_d) = socket.min_depth_m {
            if min_d.is_finite() && max_d < min_d {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("{prefix}.{socket_name}.max_depth_m"),
                    message: format!(
                        "socket `{socket_name}` max_depth_m ({max_d}) must be >= min_depth_m ({min_d})"
                    ),
                    hint: None,
                });
            }
        }
    }
    if let Some(bend) = socket.curve_bend_deg {
        if !bend.iter().all(|v| v.is_finite()) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.curve_bend_deg"),
                message: format!(
                    "socket `{socket_name}` curve_bend_deg must contain only finite values"
                ),
                hint: None,
            });
        }
    }
    if let Some(radii) = socket.patch_radii_m {
        if !radii.iter().all(|v| v.is_finite() && *v > 0.0) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.patch_radii_m"),
                message: format!(
                    "socket `{socket_name}` patch_radii_m must contain only finite values > 0"
                ),
                hint: None,
            });
        }
    }
    if let Some(comp) = socket.compliance {
        if !comp.is_finite() || !(0.0..=1.0).contains(&comp) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.compliance"),
                message: format!(
                    "socket `{socket_name}` compliance must be finite and within 0.0..=1.0"
                ),
                hint: None,
            });
        }
    }
    if let Some(squish) = socket.max_squish_mm {
        if !squish.is_finite() || squish < 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.max_squish_mm"),
                message: format!(
                    "socket `{socket_name}` max_squish_mm must be finite and >= 0.0"
                ),
                hint: None,
            });
        }
    }
    if let Some(max_bend) = socket.max_bend_per_joint_deg {
        if !max_bend.is_finite() || !(0.0..=90.0).contains(&max_bend) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.max_bend_per_joint_deg"),
                message: format!(
                    "socket `{socket_name}` max_bend_per_joint_deg must be finite and within 0.0..=90.0"
                ),
                hint: None,
            });
        }
    }
    if socket.kind == SocketKind::Chain && socket.chain_bones.is_empty() {
        issues.push(LintIssue {
            code: "E0229",
            severity: LintSeverity::Error,
            field: format!("{prefix}.{socket_name}.chain_bones"),
            message: format!(
                "socket `{socket_name}` with kind=`chain` requires non-empty `chain_bones`"
            ),
            hint: Some("List ordered bone names from base to tip in `chain_bones`.".into()),
        });
    }
    for (b_idx, bone) in socket.chain_bones.iter().enumerate() {
        if bone.trim().is_empty() {
            issues.push(LintIssue {
                code: "E0229",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.chain_bones[{b_idx}]"),
                message: format!("socket `{socket_name}` chain_bones[{b_idx}] must not be empty"),
                hint: None,
            });
        }
    }
    for (r_idx, &radius) in socket.segment_radii_m.iter().enumerate() {
        if !radius.is_finite() || radius <= 0.0 {
            issues.push(LintIssue {
                code: "E0229",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.segment_radii_m[{r_idx}]"),
                message: format!(
                    "socket `{socket_name}` segment_radii_m[{r_idx}] must be finite and > 0"
                ),
                hint: None,
            });
        }
    }
    if let Some(sdf_path) = &socket.sdf_path {
        if sdf_path.trim().is_empty()
            || sdf_path.contains("..")
            || sdf_path.starts_with('/')
            || sdf_path.starts_with('\\')
            || !sdf_path.ends_with(".bsdf")
        {
            issues.push(LintIssue {
                code: "E0219",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.sdf_path"),
                message: format!(
                    "invalid sdf_path `{sdf_path}`: must be a relative `.bsdf` path without `..`"
                ),
                hint: Some("Use a pack-relative path such as `sdfs/torso_patch.bsdf`.".into()),
            });
        }
    }
    for (w_idx, wp) in socket.depth_waypoints.iter().enumerate() {
        if let Some(bone) = &wp.bone {
            if bone.trim().is_empty() {
                issues.push(LintIssue {
                    code: "E0229",
                    severity: LintSeverity::Error,
                    field: format!("{prefix}.{socket_name}.depth_waypoints[{w_idx}].bone"),
                    message: "depth_waypoint `bone` must not be empty when specified".into(),
                    hint: None,
                });
            }
        }
        if !wp.offset_local.iter().all(|v| v.is_finite()) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.depth_waypoints[{w_idx}].offset_local"),
                message: "depth_waypoint `offset_local` must be finite".into(),
                hint: None,
            });
        }
        if !wp.depth_m.is_finite() || wp.depth_m < 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.depth_waypoints[{w_idx}].depth_m"),
                message: "depth_waypoint `depth_m` must be finite and >= 0".into(),
                hint: None,
            });
        }
        if let Some(t) = wp.tangent_local {
            if !t.iter().all(|v| v.is_finite()) {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("{prefix}.{socket_name}.depth_waypoints[{w_idx}].tangent_local"),
                    message: "depth_waypoint `tangent_local` must be finite".into(),
                    hint: None,
                });
            }
        }
        if let Some(cs) = wp.corner_smoothing {
            if !cs.is_finite() || !(0.0..=1.9).contains(&cs) {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!(
                        "{prefix}.{socket_name}.depth_waypoints[{w_idx}].corner_smoothing"
                    ),
                    message: "depth_waypoint `corner_smoothing` must be finite and within 0.0..=1.9"
                        .into(),
                    hint: None,
                });
            }
        }
    }
    if let Some(approach_deg) = socket.approach_angle_deg {
        if !approach_deg.is_finite() || !(0.0..=180.0).contains(&approach_deg) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.approach_angle_deg"),
                message: "socket `approach_angle_deg` must be finite and within 0.0..=180.0".into(),
                hint: None,
            });
        }
    }
    for (l_idx, &len_m) in socket.segment_lengths_m.iter().enumerate() {
        if !len_m.is_finite() || len_m <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.segment_lengths_m[{l_idx}]"),
                message: "socket `segment_lengths_m` entries must be finite and > 0.0".into(),
                hint: None,
            });
        }
    }
    if let Some(bend_range) = socket.bend_cone_range_deg {
        if !bend_range.is_finite() || !(0.0..=180.0).contains(&bend_range) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.bend_cone_range_deg"),
                message: "socket `bend_cone_range_deg` must be finite and within 0.0..=180.0"
                    .into(),
                hint: None,
            });
        }
    }
    if let Some(hold_deg) = socket.hold_aim_angle_deg {
        if !hold_deg.is_finite() || !(0.0..=180.0).contains(&hold_deg) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.hold_aim_angle_deg"),
                message: "socket `hold_aim_angle_deg` must be finite and within 0.0..=180.0".into(),
                hint: None,
            });
        }
    }
    if let Some(bio) = socket.biomechanics {
        for (knob, val) in [
            ("firmness", bio.firmness),
            ("friction", bio.friction),
            ("responsiveness", bio.responsiveness),
        ] {
            if !val.is_finite() || !(0.0..=1.0).contains(&val) {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("{prefix}.{socket_name}.biomechanics.{knob}"),
                    message: format!("socket biomechanics `{knob}` must be finite and within 0.0..=1.0"),
                    hint: None,
                });
            }
        }
    }
    if let Some(drag) = socket.stroke_drag {
        if !drag.is_finite() || !(0.0..=1.0).contains(&drag) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.stroke_drag"),
                message: "socket `stroke_drag` must be finite and within 0.0..=1.0".into(),
                hint: None,
            });
        }
    }
    if let Some(ft) = socket.stroke_follow_through {
        if !ft.is_finite() || !(0.0..=1.0).contains(&ft) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.stroke_follow_through"),
                message: "socket `stroke_follow_through` must be finite and within 0.0..=1.0".into(),
                hint: None,
            });
        }
    }
    if let Some(landmark) = &socket.anchor_landmark {
        if !is_valid_anchor_landmark(landmark) {
            issues.push(LintIssue {
                code: "E0229",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.anchor_landmark"),
                message: format!(
                    "socket `{socket_name}` has malformed anchor_landmark `{landmark}`"
                ),
                hint: Some(
                    "Use `namespace.identifier` format (ASCII alphanumeric, `_`, `.`; 3..=64 chars; no whitespace, `..`, `/`, or `\\`), e.g. `face.mouth_center` or a custom `body_profile.toml` landmark."
                        .into(),
                ),
            });
        }
    }
    if let Some(prop_model) = &socket.prop_model {
        if prop_model.trim().is_empty() {
            issues.push(LintIssue {
                code: "E0229",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.prop_model"),
                message: format!("socket `{socket_name}` prop_model must not be empty"),
                hint: None,
            });
        }
    }
    if let Some(frac) = socket.grip_station_fraction {
        if !frac.is_finite() || !(0.0..=1.0).contains(&frac) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.grip_station_fraction"),
                message: format!(
                    "socket `{socket_name}` grip_station_fraction must be finite and within 0.0..=1.0"
                ),
                hint: None,
            });
        }
    }
    if let Some(tip_s) = socket.tip_station_m {
        if !tip_s.is_finite() {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.tip_station_m"),
                message: format!("socket `{socket_name}` tip_station_m must be finite"),
                hint: None,
            });
        }
    }
    if let Some(dims) = socket.prop_dimensions_m {
        if !dims.iter().all(|v| v.is_finite() && *v > 0.0) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.prop_dimensions_m"),
                message: format!(
                    "socket `{socket_name}` prop_dimensions_m must contain only finite values > 0"
                ),
                hint: None,
            });
        }
    }
    if let Some(piv) = socket.prop_pivot_local_m {
        if !piv.iter().all(|v| v.is_finite()) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{socket_name}.prop_pivot_local_m"),
                message: format!(
                    "socket `{socket_name}` prop_pivot_local_m must contain only finite values"
                ),
                hint: None,
            });
        }
    }
}

fn lint_refit_params(
    params: &GarmentRefitParams,
    field_prefix: &str,
    issues: &mut Vec<LintIssue>,
) {
    for (name, val) in [
        ("radial_scale", params.radial_scale),
        ("anterior_scale", params.anterior_scale),
        ("posterior_scale", params.posterior_scale),
        ("width_scale", params.width_scale),
        ("spring_damping_mult", params.spring_damping_mult),
    ] {
        if !val.is_finite() || val <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{field_prefix}.{name}"),
                message: format!("garment_refit `{name}` must be finite and > 0"),
                hint: None,
            });
        }
    }
    if !params.spring_amplitude_scale.is_finite() || params.spring_amplitude_scale < 0.0 {
        issues.push(LintIssue {
            code: "E0209",
            severity: LintSeverity::Error,
            field: format!("{field_prefix}.spring_amplitude_scale"),
            message: "garment_refit `spring_amplitude_scale` must be finite and >= 0".into(),
            hint: None,
        });
    }
}

fn lint_body_profiles_and_anchor_models(manifest: &PackManifest, issues: &mut Vec<LintIssue>) {
    let mut seen_profiles = BTreeSet::new();
    for (p_idx, profile) in manifest.body_profiles.iter().enumerate() {
        let bp: &BodyProfileSpec = profile;
        if bp.body.id.trim().is_empty() {
            issues.push(LintIssue {
                code: "E0201",
                severity: LintSeverity::Error,
                field: format!("body_profiles[{p_idx}].body.id"),
                message: "body_profile `body.id` must not be empty".into(),
                hint: None,
            });
        } else if !seen_profiles.insert(bp.body.id.as_str()) {
            issues.push(LintIssue {
                code: "E0210",
                severity: LintSeverity::Error,
                field: format!("body_profiles[{p_idx}].body.id"),
                message: format!("duplicate body_profile id `{}`", bp.body.id),
                hint: None,
            });
        }
        if Version::parse(&bp.body.version).is_err() {
            issues.push(LintIssue {
                code: "E0202",
                severity: LintSeverity::Error,
                field: format!("body_profiles[{p_idx}].body.version"),
                message: format!("invalid body_profile SemVer version `{}`", bp.body.version),
                hint: Some("Use strict SemVer 2.0.0 such as `1.0.0`.".into()),
            });
        }
        if !bp.weight_morph.skinny.all_finite()
            || !bp.weight_morph.heavy.all_finite()
            || !bp.weight_morph.muscular.all_finite()
            || !bp.weight_morph.muscular_factor.is_finite()
            || !(0.0..=1.0).contains(&bp.weight_morph.muscular_factor)
        {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("body_profiles[{p_idx}].weight_morph"),
                message: "body_profile weight_morph deltas must be finite and muscular_factor in 0.0..=1.0".into(),
                hint: None,
            });
        }
        for (mode_name, opt) in [
            ("natural", &bp.garment_refit.natural),
            ("compressed", &bp.garment_refit.compressed),
            ("squished", &bp.garment_refit.squished),
            ("rigid_armor", &bp.garment_refit.rigid_armor),
        ] {
            if let Some(params) = opt {
                lint_refit_params(
                    params,
                    &format!("body_profiles[{p_idx}].garment_refit.{mode_name}"),
                    issues,
                );
            }
        }
        for (sdf_key, sdf_path) in &bp.sdf_overrides {
            if sdf_path.trim().is_empty()
                || sdf_path.contains("..")
                || sdf_path.starts_with('/')
                || sdf_path.starts_with('\\')
                || !sdf_path.ends_with(".bsdf")
            {
                issues.push(LintIssue {
                    code: "E0219",
                    severity: LintSeverity::Error,
                    field: format!("body_profiles[{p_idx}].sdf_overrides.{sdf_key}"),
                    message: format!(
                        "invalid sdf_override path `{sdf_path}`: must be a relative `.bsdf` path without `..`"
                    ),
                    hint: None,
                });
            }
        }
        let sock_prefix = format!("body_profiles[{p_idx}].sockets");
        for (sname, sock) in &bp.sockets {
            lint_socket_spec(sname, sock, &sock_prefix, issues);
        }
        for (lm_name, lm) in &bp.custom_landmarks {
            if !is_valid_anchor_landmark(lm_name) {
                issues.push(LintIssue {
                    code: "E0229",
                    severity: LintSeverity::Error,
                    field: format!("body_profiles[{p_idx}].custom_landmarks.{lm_name}"),
                    message: format!("invalid custom landmark identifier `{lm_name}`"),
                    hint: Some(
                        "Use `namespace.identifier` format (ASCII alphanumeric, `_`, `.`; 3..=64 chars; no whitespace, `..`, `/`, or `\\`)."
                            .into(),
                    ),
                });
            }
            if lm.parent_bone.trim().is_empty() {
                issues.push(LintIssue {
                    code: "E0229",
                    severity: LintSeverity::Error,
                    field: format!("body_profiles[{p_idx}].custom_landmarks.{lm_name}.parent_bone"),
                    message: format!(
                        "custom landmark `{lm_name}` requires a non-empty `parent_bone`"
                    ),
                    hint: None,
                });
            }
            if !lm.offset_local_m.iter().all(|v| v.is_finite())
                || !lm.forward_local.iter().all(|v| v.is_finite())
                || !lm.up_local.iter().all(|v| v.is_finite())
            {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("body_profiles[{p_idx}].custom_landmarks.{lm_name}"),
                    message: format!(
                        "custom landmark `{lm_name}` vectors (`offset_local_m`, `forward_local`, `up_local`) must be finite"
                    ),
                    hint: None,
                });
            }
            if let Some(radii) = lm.default_opening_radii_m {
                if !radii.iter().all(|v| v.is_finite() && *v > 0.0) {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!(
                            "body_profiles[{p_idx}].custom_landmarks.{lm_name}.default_opening_radii_m"
                        ),
                        message: format!(
                            "custom landmark `{lm_name}` default_opening_radii_m must be finite and > 0"
                        ),
                        hint: None,
                    });
                }
            }
        }
        for (st_name, st) in &bp.soft_tissue_profiles {
            if let Some(radii) = st.entry_radii_m {
                if !radii.iter().all(|v| v.is_finite() && *v > 0.0) {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!(
                            "body_profiles[{p_idx}].soft_tissue_profiles.{st_name}.entry_radii_m"
                        ),
                        message: format!(
                            "soft_tissue_profile `{st_name}` entry_radii_m must be finite and > 0"
                        ),
                        hint: None,
                    });
                }
            }
            if !st.yield_threshold.is_finite()
                || !(0.0..=1.0).contains(&st.yield_threshold)
                || !st.compliance.is_finite()
                || !(0.0..=1.0).contains(&st.compliance)
                || !st.viscoelastic_creep_sec.is_finite()
                || st.viscoelastic_creep_sec < 0.0
                || !st.viscoelastic_rebound_sec.is_finite()
                || st.viscoelastic_rebound_sec < 0.0
                || !st.tier2_bulge_gain.is_finite()
                || st.tier2_bulge_gain < 0.0
            {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("body_profiles[{p_idx}].soft_tissue_profiles.{st_name}"),
                    message: format!(
                        "soft_tissue_profile `{st_name}` viscoelastic/compliance parameters out of valid range"
                    ),
                    hint: None,
                });
            }
            for (c_idx, cl) in st.clusters.iter().enumerate() {
                if cl.role_token.trim().is_empty() {
                    issues.push(LintIssue {
                        code: "E0229",
                        severity: LintSeverity::Error,
                        field: format!(
                            "body_profiles[{p_idx}].soft_tissue_profiles.{st_name}.clusters[{c_idx}].role_token"
                        ),
                        message: "soft_tissue cluster `role_token` must not be empty".into(),
                        hint: None,
                    });
                }
                if !cl.axis_local.iter().all(|v| v.is_finite())
                    || !cl.rotation_axis_local.iter().all(|v| v.is_finite())
                    || !cl.max_displacement_m.is_finite()
                    || cl.max_displacement_m < 0.0
                    || !cl.max_rotation_deg.is_finite()
                    || cl.max_rotation_deg < 0.0
                    || !cl.gain.is_finite()
                    || !cl.phase_delay_sec.is_finite()
                    || cl.phase_delay_sec < 0.0
                {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!(
                            "body_profiles[{p_idx}].soft_tissue_profiles.{st_name}.clusters[{c_idx}]"
                        ),
                        message: "soft_tissue cluster numeric fields must be finite and non-negative"
                            .into(),
                        hint: None,
                    });
                }
            }
        }
    }

    for (a_idx, entry) in manifest.anchor_models.iter().enumerate() {
        if entry.model_hash == 0 && entry.model_name.as_deref().is_none_or(|s| s.trim().is_empty())
        {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("anchor_models[{a_idx}]"),
                message: "anchor_model entry requires non-zero `model_hash` or non-empty `model_name`"
                    .into(),
                hint: None,
            });
        }
        if !entry.local_offset.iter().all(|v| v.is_finite())
            || !entry.local_yaw_deg.is_finite()
            || !entry.surface_height_m.is_finite()
        {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("anchor_models[{a_idx}]"),
                message: "anchor_model `local_offset`, `local_yaw_deg`, and `surface_height_m` must be finite".into(),
                hint: None,
            });
        }
        if !entry.span_m.is_finite() || entry.span_m < 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("anchor_models[{a_idx}].span_m"),
                message: "anchor_model `span_m` must be finite and >= 0".into(),
                hint: None,
            });
        }
    }
}

fn lint_audio_sections(manifest: &PackManifest, issues: &mut Vec<LintIssue>) {
    for (idx, ov) in manifest.audio_overrides.iter().enumerate() {
        if ov.id.trim().is_empty()
            || ov.target_sound_name.trim().is_empty()
            || ov.replacement_paths.is_empty()
        {
            issues.push(LintIssue {
                code: "E0232",
                severity: LintSeverity::Error,
                field: format!("audio_overrides[{idx}]"),
                message: "audio_overrides entry requires non-empty `id`, `target_sound_name`, and `replacement_paths`".into(),
                hint: None,
            });
        }
        if !ov.chance.is_finite() || !(0.0..=1.0).contains(&ov.chance) {
            issues.push(LintIssue {
                code: "E0232",
                severity: LintSeverity::Error,
                field: format!("audio_overrides[{idx}].chance"),
                message: "audio_overrides `chance` must be finite and in `0.0..=1.0`".into(),
                hint: None,
            });
        }
        if !ov.volume_scale.is_finite() || ov.volume_scale <= 0.0 || !ov.pitch_scale.is_finite() || ov.pitch_scale <= 0.0 {
            issues.push(LintIssue {
                code: "E0232",
                severity: LintSeverity::Error,
                field: format!("audio_overrides[{idx}].volume_scale"),
                message: "audio_overrides `volume_scale` and `pitch_scale` must be finite and > 0".into(),
                hint: None,
            });
        }
        for (p_idx, rp) in ov.replacement_paths.iter().enumerate() {
            if let Err(err) = backlot_vfs::validate_relative_source_path(rp) {
                issues.push(LintIssue {
                    code: "E0232",
                    severity: LintSeverity::Error,
                    field: format!("audio_overrides[{idx}].replacement_paths[{p_idx}]"),
                    message: format!("invalid audio replacement path `{rp}`: {err}"),
                    hint: Some("Use a pack-relative path (e.g. `audio/pistol.wav`) without `..` or drive letters.".into()),
                });
            }
        }
    }

    for (idx, st) in manifest.radio_stations.iter().enumerate() {
        if st.id.trim().is_empty() || st.display_name.trim().is_empty() || st.tracks.is_empty() {
            issues.push(LintIssue {
                code: "E0232",
                severity: LintSeverity::Error,
                field: format!("radio_stations[{idx}]"),
                message: "radio_stations entry requires non-empty `id`, `display_name`, and `tracks`".into(),
                hint: None,
            });
        }
        for (t_idx, tr) in st.tracks.iter().enumerate() {
            if tr.id.trim().is_empty() || !tr.duration_sec.is_finite() || tr.duration_sec < 0.0 {
                issues.push(LintIssue {
                    code: "E0232",
                    severity: LintSeverity::Error,
                    field: format!("radio_stations[{idx}].tracks[{t_idx}]"),
                    message: "radio track requires non-empty `id` and finite non-negative `duration_sec`".into(),
                    hint: None,
                });
            }
            if let Err(err) = backlot_vfs::validate_relative_source_path(&tr.source_path) {
                issues.push(LintIssue {
                    code: "E0232",
                    severity: LintSeverity::Error,
                    field: format!("radio_stations[{idx}].tracks[{t_idx}].source_path"),
                    message: format!("invalid radio track source_path `{}`: {err}", tr.source_path),
                    hint: Some("Use a pack-relative path (e.g. `audio/track1.ogg`) without `..` or drive letters.".into()),
                });
            }
        }
    }
}

fn lint_vfs_and_world_sections(manifest: &PackManifest, issues: &mut Vec<LintIssue>) {
    for (idx, m) in manifest.vfs_mounts.iter().enumerate() {
        if let Err(err) = backlot_vfs::normalize_virtual_path(&m.virtual_path) {
            issues.push(LintIssue {
                code: "E0230",
                severity: LintSeverity::Error,
                field: format!("vfs_mounts[{idx}].virtual_path"),
                message: format!("invalid virtual_path `{}`: {err}", m.virtual_path),
                hint: Some("Use a safe RAGE virtual path like `common:/data/...` without `..` traversal.".into()),
            });
        }
        if let Err(err) = backlot_vfs::validate_relative_source_path(&m.source_path) {
            issues.push(LintIssue {
                code: "E0230",
                severity: LintSeverity::Error,
                field: format!("vfs_mounts[{idx}].source_path"),
                message: format!("invalid source_path `{}`: {err}", m.source_path),
                hint: Some("Use a pack-relative path (e.g. `vfs/file.meta`) without `..` or drive letters.".into()),
            });
        }
    }

    for (idx, p) in manifest.meta_patches.iter().enumerate() {
        if p.id.trim().is_empty() || p.record_key.trim().is_empty() || p.ops.is_empty() {
            issues.push(LintIssue {
                code: "E0231",
                severity: LintSeverity::Error,
                field: format!("meta_patches[{idx}]"),
                message: "meta_patches entry must have non-empty `id`, `record_key`, and at least one `ops` entry".into(),
                hint: None,
            });
        }
        if let Some(vp) = &p.target_virtual_path {
            if let Err(err) = backlot_vfs::normalize_virtual_path(vp) {
                issues.push(LintIssue {
                    code: "E0230",
                    severity: LintSeverity::Error,
                    field: format!("meta_patches[{idx}].target_virtual_path"),
                    message: format!("invalid target_virtual_path `{vp}`: {err}"),
                    hint: None,
                });
            }
        }
    }

    for (idx, mlo) in manifest.mlo_carve_outs.iter().enumerate() {
        let valid_bounds = (0..3).all(|axis| {
            mlo.bounds_min[axis].is_finite()
                && mlo.bounds_max[axis].is_finite()
                && mlo.bounds_min[axis] <= mlo.bounds_max[axis]
        });
        if mlo.id.trim().is_empty() || !valid_bounds {
            issues.push(LintIssue {
                code: "E0230",
                severity: LintSeverity::Error,
                field: format!("mlo_carve_outs[{idx}]"),
                message: format!(
                    "mlo_carve_out `{}` requires non-empty `id` and finite `bounds_min <= bounds_max`",
                    mlo.id
                ),
                hint: None,
            });
        }
        for (p_idx, p) in mlo
            .ymap_paths
            .iter()
            .chain(&mlo.ytyp_paths)
            .chain(&mlo.ybn_paths)
            .enumerate()
        {
            if let Err(err) = backlot_vfs::normalize_virtual_path(p) {
                issues.push(LintIssue {
                    code: "E0230",
                    severity: LintSeverity::Error,
                    field: format!("mlo_carve_outs[{idx}].paths[{p_idx}]"),
                    message: format!("invalid MLO virtual asset path `{p}`: {err}"),
                    hint: None,
                });
            }
        }
    }

    for (idx, ws) in manifest.world_swaps.iter().enumerate() {
        if ws.id.trim().is_empty()
            || ws.source_model.trim().is_empty()
            || ws.target_models.is_empty()
            || !ws.chance.is_finite()
            || !(0.0..=1.0).contains(&ws.chance)
        {
            issues.push(LintIssue {
                code: "E0231",
                severity: LintSeverity::Error,
                field: format!("world_swaps[{idx}]"),
                message: format!(
                    "world_swap `{}` requires non-empty `id`/`source_model`/`target_models` and `chance` in 0.0..=1.0",
                    ws.id
                ),
                hint: None,
            });
        }
        if let (Some(lo), Some(hi)) = (ws.bounds_min, ws.bounds_max) {
            if (0..3).any(|a| !lo[a].is_finite() || !hi[a].is_finite() || lo[a] > hi[a]) {
                issues.push(LintIssue {
                    code: "E0231",
                    severity: LintSeverity::Error,
                    field: format!("world_swaps[{idx}].bounds_min"),
                    message: "world_swap bounds_min must be <= bounds_max and finite".into(),
                    hint: None,
                });
            }
        }
    }
}

fn lint_contact_drivers_and_spring_bones(
    manifest: &PackManifest,
    external_sockets: &BTreeSet<String>,
    issues: &mut Vec<LintIssue>,
) {
    for (d_idx, driver) in manifest.contact_drivers.iter().enumerate() {
        if driver.id.trim().is_empty() {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("contact_drivers[{d_idx}].id"),
                message: "contact_driver id must not be empty".into(),
                hint: None,
            });
        }
        if let Some(role) = &driver.target_role {
            if role.trim().is_empty() {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("contact_drivers[{d_idx}].target_role"),
                    message: "contact_driver `target_role` must not be empty when specified".into(),
                    hint: None,
                });
            }
        }
        if let Some(sock) = &driver.source_socket {
            let trimmed = sock.trim();
            let local_bare = trimmed
                .strip_prefix(&format!("{}:", manifest.pack.id))
                .unwrap_or(trimmed);
            let in_body_profiles = manifest.body_profiles.iter().any(|bp| {
                bp.sockets.contains_key(trimmed) || bp.sockets.contains_key(local_bare)
            });
            let valid = !trimmed.is_empty()
                && (is_builtin_garment_socket(trimmed)
                    || manifest.sockets.contains_key(trimmed)
                    || manifest.sockets.contains_key(local_bare)
                    || in_body_profiles
                    || external_sockets.contains(trimmed));
            if !valid {
                issues.push(LintIssue {
                    code: "E0229",
                    severity: LintSeverity::Error,
                    field: format!("contact_drivers[{d_idx}].source_socket"),
                    message: format!("unknown source_socket reference `{sock}`"),
                    hint: Some(
                        "Declare `[sockets.<name>]` in this pack or a dependency pack.".into(),
                    ),
                });
            }
        }
        for (i_idx, ch) in driver.inputs.iter().enumerate() {
            if !VALID_CONTACT_DRIVER_INPUT_CHANNELS.contains(&ch.as_str()) {
                issues.push(LintIssue {
                    code: "W0207",
                    severity: LintSeverity::Warning,
                    field: format!("contact_drivers[{d_idx}].inputs[{i_idx}]"),
                    message: format!("unknown contact_driver input channel `{ch}`"),
                    hint: Some(format!(
                        "Valid channels: {}.",
                        VALID_CONTACT_DRIVER_INPUT_CHANNELS.join(", ")
                    )),
                });
            }
        }
        if driver.targets.is_empty() {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("contact_drivers[{d_idx}].targets"),
                message: format!("contact_driver `{}` must define at least one target", driver.id),
                hint: None,
            });
        }
        for (t_idx, target) in driver.targets.iter().enumerate() {
            let target_bone = target.bone.trim();
            if target_bone.is_empty() {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("contact_drivers[{d_idx}].targets[{t_idx}].bone"),
                    message: "contact_driver target bone must not be empty".into(),
                    hint: None,
                });
            }
            if target_bone.starts_with("@role:face.")
                && matches!(
                    target.channel,
                    ContactDriverChannel::ScaleUniform
                        | ContactDriverChannel::ScaleX
                        | ContactDriverChannel::ScaleY
                        | ContactDriverChannel::ScaleZ
                )
            {
                issues.push(LintIssue {
                    code: "W0231",
                    severity: LintSeverity::Warning,
                    field: format!("contact_drivers[{d_idx}].targets[{t_idx}].channel"),
                    message: format!(
                        "contact_driver target `{target_bone}` drives scale channel `{:?}` on a facial role bone; facial bones must preserve unity scale",
                        target.channel
                    ),
                    hint: Some(
                        "Use `pos_*_mm` / `rot_*_deg` facial bone channels or Tier 2 deform fields instead of scaling `@role:face.*` bones."
                            .into(),
                    ),
                });
            }
            if let Some(src_ch) = target.source.as_deref() {
                if !VALID_CONTACT_DRIVER_INPUT_CHANNELS.contains(&src_ch) {
                    issues.push(LintIssue {
                        code: "W0207",
                        severity: LintSeverity::Warning,
                        field: format!("contact_drivers[{d_idx}].targets[{t_idx}].source"),
                        message: format!("unknown contact_driver source channel `{src_ch}`"),
                        hint: Some(format!(
                            "Valid channels: {}.",
                            VALID_CONTACT_DRIVER_INPUT_CHANNELS.join(", ")
                        )),
                    });
                }
            }
            if let Some(scale_ch) = target.scale_by.as_deref() {
                if !VALID_CONTACT_DRIVER_INPUT_CHANNELS.contains(&scale_ch) {
                    issues.push(LintIssue {
                        code: "W0207",
                        severity: LintSeverity::Warning,
                        field: format!("contact_drivers[{d_idx}].targets[{t_idx}].scale_by"),
                        message: format!("unknown contact_driver scale_by channel `{scale_ch}`"),
                        hint: Some(format!(
                            "Valid channels: {}.",
                            VALID_CONTACT_DRIVER_INPUT_CHANNELS.join(", ")
                        )),
                    });
                }
            }
            for (p_idx, &[x, y]) in target.curve.iter().enumerate() {
                if !x.is_finite() || !y.is_finite() {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("contact_drivers[{d_idx}].targets[{t_idx}].curve[{p_idx}]"),
                        message: "contact_driver curve points must be finite".into(),
                        hint: None,
                    });
                }
            }
            if !target.gain.is_finite() {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("contact_drivers[{d_idx}].targets[{t_idx}].gain"),
                    message: "contact_driver gain must be finite".into(),
                    hint: None,
                });
            }
            if let Some([c0, c1]) = target.clamp {
                if !c0.is_finite() || !c1.is_finite() {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("contact_drivers[{d_idx}].targets[{t_idx}].clamp"),
                        message: "contact_driver clamp bounds must be finite".into(),
                        hint: None,
                    });
                }
            }
            if let Some(freq) = target.spring_freq_hz {
                if !freq.is_finite() || freq <= 0.0 {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("contact_drivers[{d_idx}].targets[{t_idx}].spring_freq_hz"),
                        message: "contact_driver spring_freq_hz must be finite and > 0".into(),
                        hint: None,
                    });
                }
            }
            if let Some(damping) = target.damping {
                if !damping.is_finite() || damping < 0.0 {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("contact_drivers[{d_idx}].targets[{t_idx}].damping"),
                        message: "contact_driver damping must be finite and >= 0".into(),
                        hint: None,
                    });
                }
            }
        }
    }

    for (s_idx, spring) in manifest.spring_bones.iter().enumerate() {
        if spring.id.trim().is_empty() {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].id"),
                message: "spring_bone id must not be empty".into(),
                hint: None,
            });
        }
        if spring.bone.trim().is_empty() {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].bone"),
                message: "spring_bone bone must not be empty".into(),
                hint: None,
            });
        }
        if !spring.freq_hz.is_finite() || spring.freq_hz <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].freq_hz"),
                message: "spring_bone freq_hz must be finite and > 0".into(),
                hint: None,
            });
        }
        if !spring.damping.is_finite() || spring.damping <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].damping"),
                message: "spring_bone damping must be finite and > 0".into(),
                hint: None,
            });
        }
        if !spring.response.is_finite() {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].response"),
                message: "spring_bone response must be finite".into(),
                hint: None,
            });
        }
        if !spring.max_offset_mm.is_finite() || spring.max_offset_mm < 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].max_offset_mm"),
                message: "spring_bone max_offset_mm must be finite and >= 0".into(),
                hint: None,
            });
        }
        if !spring.max_rot_deg.is_finite() || spring.max_rot_deg < 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].max_rot_deg"),
                message: "spring_bone max_rot_deg must be finite and >= 0".into(),
                hint: None,
            });
        }
        if spring.gravity_bias.iter().any(|v| !v.is_finite()) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].gravity_bias"),
                message: "spring_bone gravity_bias components must be finite".into(),
                hint: None,
            });
        }
        if !spring.squash_strength.is_finite() || !(0.0..=0.6).contains(&spring.squash_strength) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].squash_strength"),
                message: "spring_bone squash_strength must be finite and within 0.0..=0.6".into(),
                hint: None,
            });
        }
        if !spring.squash_freq_hz.is_finite() || spring.squash_freq_hz <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].squash_freq_hz"),
                message: "spring_bone squash_freq_hz must be finite and > 0".into(),
                hint: None,
            });
        }
        if !spring.squash_damping.is_finite() || spring.squash_damping <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].squash_damping"),
                message: "spring_bone squash_damping must be finite and > 0".into(),
                hint: None,
            });
        }
        if !spring.coupling_strength.is_finite()
            || !(0.0..=1.0).contains(&spring.coupling_strength)
        {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{s_idx}].coupling_strength"),
                message: "spring_bone coupling_strength must be finite and within 0.0..=1.0".into(),
                hint: None,
            });
        }
        if let Some(ref partner) = spring.coupled_with {
            if partner.trim().is_empty() {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("spring_bones[{s_idx}].coupled_with"),
                    message: "spring_bone coupled_with must not be empty when specified".into(),
                    hint: None,
                });
            }
        }
    }

    for (rule_name, rule) in &manifest.garment_states {
        if !rule.worn_thickness_mm.is_finite() || rule.worn_thickness_mm < 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("garment_states.{rule_name}.worn_thickness_mm"),
                message: format!(
                    "garment_states.{rule_name}.worn_thickness_mm must be finite and >= 0 (got {})",
                    rule.worn_thickness_mm
                ),
                hint: None,
            });
        }
        for (variant_name, variant_opt) in [
            ("open", &rule.open),
            ("displaced", &rule.displaced),
            ("removed", &rule.removed),
        ] {
            if let Some(variant) = variant_opt {
                if !variant.thickness_mm.is_finite() || variant.thickness_mm < 0.0 {
                    issues.push(LintIssue {
                        code: "E0209",
                        severity: LintSeverity::Error,
                        field: format!("garment_states.{rule_name}.{variant_name}.thickness_mm"),
                        message: format!(
                            "garment_states.{rule_name}.{variant_name}.thickness_mm must be finite and >= 0 (got {})",
                            variant.thickness_mm
                        ),
                        hint: None,
                    });
                }
                for (f_idx, flag) in variant.exposes_flags.iter().enumerate() {
                    if backlot_bridge::WearableFlags::from_canonical_name(flag).is_none() {
                        issues.push(LintIssue {
                            code: "E0226",
                            severity: LintSeverity::Error,
                            field: format!(
                                "garment_states.{rule_name}.{variant_name}.exposes_flags[{f_idx}]"
                            ),
                            message: format!("unknown wearable flag `{flag}`"),
                            hint: Some(
                                "Valid wearable flags: hat, glasses, mask, jacket, gloves, bag, exposed_torso, exposed_lower, uniform."
                                    .into(),
                            ),
                        });
                    }
                }
            }
        }
    }
}

fn lint_layer_condition(
    node: &crate::manifest::LayerConditionNode,
    layer_idx: usize,
    depth: usize,
    issues: &mut Vec<LintIssue>,
) {
    use crate::manifest::LayerConditionNode;
    if depth > 16 {
        issues.push(LintIssue {
            code: "E0227",
            severity: LintSeverity::Error,
            field: format!("anim_layers[{layer_idx}].condition"),
            message: "condition tree exceeds maximum depth of 16".into(),
            hint: None,
        });
        return;
    }
    match node {
        LayerConditionNode::And { children } | LayerConditionNode::Or { children } => {
            for c in children {
                lint_layer_condition(c, layer_idx, depth + 1, issues);
            }
        }
        LayerConditionNode::Not { child } => {
            lint_layer_condition(child, layer_idx, depth + 1, issues);
        }
        LayerConditionNode::WearablePresent { wearable } => {
            if backlot_bridge::WearableFlags::from_canonical_name(wearable).is_none() {
                issues.push(LintIssue {
                    code: "E0227",
                    severity: LintSeverity::Error,
                    field: format!("anim_layers[{layer_idx}].condition"),
                    message: format!("unknown wearable `{wearable}`"),
                    hint: None,
                });
            }
        }
        LayerConditionNode::FlagSet { flag } | LayerConditionNode::FlagClear { flag } => {
            if crate::distribution::parse_actor_flag(flag).is_none() {
                issues.push(LintIssue {
                    code: "E0227",
                    severity: LintSeverity::Error,
                    field: format!("anim_layers[{layer_idx}].condition"),
                    message: format!("unknown actor flag `{flag}`"),
                    hint: None,
                });
            }
        }
        LayerConditionNode::MeterGte { value, .. }
        | LayerConditionNode::MeterLte { value, .. }
        | LayerConditionNode::BoloMatchGte { value }
        | LayerConditionNode::BoloMatchLte { value }
            if !value.is_finite() =>
        {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("anim_layers[{layer_idx}].condition"),
                message: "condition threshold value must be finite".into(),
                hint: None,
            });
        }
        _ => {}
    }
}

/// Cross-pack SemVer dependency, conflict, duplicate-ID, cycle, and shared bone-mask/contact-profile/socket validator.
pub fn lint_pack_set(packs: &[PackManifest]) -> Vec<LintIssue> {
    let mut issues = Vec::new();
    match crate::pack_loader::resolve_pack_load_order(packs.to_vec()) {
        Ok(ordered) => {
            let mut accumulated_masks: BTreeSet<String> = BTreeSet::new();
            let mut accumulated_profiles: BTreeSet<String> = BTreeSet::new();
            let mut accumulated_sockets: BTreeSet<String> = BTreeSet::new();
            for pack in &ordered {
                issues.extend(lint_manifest_with_externals(
                    pack,
                    &accumulated_masks,
                    &accumulated_profiles,
                    &accumulated_sockets,
                ));
                for mask_name in pack.bone_masks.keys() {
                    accumulated_masks.insert(format!("{}:{mask_name}", pack.pack.id));
                    accumulated_masks.insert(mask_name.clone());
                }
                for profile_name in pack.contact_profiles.keys() {
                    accumulated_profiles.insert(format!("{}:{profile_name}", pack.pack.id));
                    accumulated_profiles.insert(profile_name.clone());
                }
                for socket_name in pack.sockets.keys() {
                    if !socket_name.contains(':') {
                        accumulated_sockets.insert(format!("{}:{socket_name}", pack.pack.id));
                    }
                    accumulated_sockets.insert(socket_name.clone());
                }
            }
        }
        Err(load_issues) => {
            for p in packs {
                let other_masks: BTreeSet<String> = packs
                    .iter()
                    .filter(|other| other.pack.id != p.pack.id)
                    .flat_map(|other| {
                        other.bone_masks.keys().flat_map(|mask_name| {
                            [
                                format!("{}:{mask_name}", other.pack.id),
                                mask_name.clone(),
                            ]
                        })
                    })
                    .collect();
                let other_profiles: BTreeSet<String> = packs
                    .iter()
                    .filter(|other| other.pack.id != p.pack.id)
                    .flat_map(|other| {
                        other.contact_profiles.keys().flat_map(|profile_name| {
                            [
                                format!("{}:{profile_name}", other.pack.id),
                                profile_name.clone(),
                            ]
                        })
                    })
                    .collect();
                let other_sockets: BTreeSet<String> = packs
                    .iter()
                    .filter(|other| other.pack.id != p.pack.id)
                    .flat_map(|other| {
                        other.sockets.keys().flat_map(|socket_name| {
                            if socket_name.contains(':') {
                                vec![socket_name.clone()]
                            } else {
                                vec![
                                    format!("{}:{socket_name}", other.pack.id),
                                    socket_name.clone(),
                                ]
                            }
                        })
                    })
                    .collect();
                issues.extend(lint_manifest_with_externals(
                    p,
                    &other_masks,
                    &other_profiles,
                    &other_sockets,
                ));
            }
            for li in load_issues {
                issues.push(LintIssue {
                    code: li.code,
                    severity: LintSeverity::Error,
                    field: li.pack_id.or(li.path).unwrap_or_else(|| "pack_set".into()),
                    message: li.message,
                    hint: li.hint,
                });
            }
        }
    }

    issues
}

/// `W0208`: a held probe (a `grasp_archetype` socket whose tip the grasp solver derives from
/// `prop_dimensions_m`) feeding a corridor contact is too short for the contact's depth range:
/// with the grip slid as far base-ward as the prop allows, the holding hand would reach the
/// opening before the authored max depth, so the engine caps the depth at
/// `free tip length - standoff`. Evaluated on an average-size target with the default hand and
/// [`crate::grip_clearance::ENTRY_SURFACE_RELIEF_M`] standoff; openings declared only in a body
/// profile are skipped (their geometry is not in the manifest).
pub fn lint_held_probe_hand_clearance(manifest: &PackManifest) -> Vec<LintIssue> {
    use crate::{
        grasp::{build_prop_geometry_for_socket, plan_grasp_for_tangent, GraspRequest},
        grip_clearance::{insertion_demand_for_contact, CorridorDepthContext},
        subtle_contact::HandSide,
    };

    let mut issues = Vec::new();
    for (s_idx, scene) in manifest.scenes.iter().enumerate() {
        for (n_idx, node) in scene.nodes.iter().enumerate() {
            for anchor in node.all_contact_anchors() {
                if anchor.kind != ContactAnchorKind::CorridorAlign {
                    continue;
                }
                let Some(probe_name) = anchor.source_bone.as_deref().map(str::trim) else {
                    continue;
                };
                let Some(probe) = manifest.sockets.get(probe_name) else {
                    continue;
                };
                let Some(dims) = probe.prop_dimensions_m else {
                    continue;
                };
                let Some(archetype) = probe.grasp_archetype else {
                    continue;
                };
                let offset_sq: f32 = probe.offset_local.iter().map(|v| v * v).sum();
                if offset_sq >= 1e-8 {
                    continue;
                }
                let Some(target_name) = anchor.resolved_target_candidates().first().copied()
                else {
                    continue;
                };
                let Some(opening) = manifest.sockets.get(target_name) else {
                    continue;
                };
                let parent = probe.parent_bone.as_str();
                let side = if parent.contains("_L_") || parent.ends_with("_L") {
                    HandSide::Left
                } else {
                    HandSide::Right
                };
                let req = GraspRequest {
                    side,
                    archetype,
                    prop: build_prop_geometry_for_socket(
                        Some(probe),
                        None,
                        probe.prop_model.as_deref().unwrap_or(""),
                    ),
                    hand_scale: 1.0,
                    grip_pressure: 0.78,
                    has_four_phalanx_fingers: false,
                };
                let ctx = CorridorDepthContext {
                    anchor: &anchor,
                    corridor_socket: Some(opening),
                    runtime_opening_radius_m: None,
                    parent_scale: 1.0,
                    probe_radii_base_to_tip_m: &probe.segment_radii_m,
                    probe_length_m: dims[2].max(dims[1]).clamp(0.05, 0.60),
                };
                let (demand, _) = insertion_demand_for_contact(&ctx, None);
                let cosine = crate::runner::grip_tangent_cos(Some(probe), Some(opening), target_name);
                let plan = plan_grasp_for_tangent(
                    &req,
                    None,
                    &probe.segment_radii_m,
                    None,
                    probe.grip_station_fraction,
                    probe.tip_station_m,
                    demand,
                    cosine,
                );
                if plan.depth_clamped {
                    issues.push(LintIssue {
                        code: "W0208",
                        severity: LintSeverity::Warning,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].contact_anchor"),
                        message: format!(
                            "held prop `{probe_name}` leaves {:.0} mm in front of the hand; contact depth capped from {:.0} mm to {:.0} mm to keep the hand {:.0} mm clear of `{target_name}`",
                            crate::grasp::projected_free_tip_m(&plan.grasp, cosine) * 1000.0,
                            plan.requested_max_depth_m * 1000.0,
                            plan.effective_max_depth_m * 1000.0,
                            plan.standoff_m * 1000.0,
                        ),
                        hint: Some(
                            "Use a longer prop, lower the contact's max_depth_m, or accept the shallower insertion."
                                .into(),
                        ),
                    });
                }
            }
        }
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::parse_manifest_toml;

    #[test]
    fn linter_warns_w0206_on_bone_mask_collision_and_accepts_namespaced_refs() {
        let base = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.base"
name = "Base"
version = "1.0.0"
[bone_masks.upper]
mode = "override"
bones = ["SKEL_Spine1"]
[[scenes]]
id = "s1"
display_name = "S1"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c1"
  bone_mask = "acme.base:upper"
"#,
        )
        .unwrap();

        let addon = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.addon"
name = "Addon"
version = "1.0.0"
[dependencies]
"acme.base" = "^1.0.0"
[bone_masks.upper]
mode = "additive"
bones = ["SKEL_Spine3"]
[[scenes]]
id = "s2"
display_name = "S2"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c2"
  bone_mask = "acme.base:upper"
"#,
        )
        .unwrap();

        let issues = lint_pack_set(&[base, addon]);
        assert!(
            issues.iter().all(|i| i.severity != LintSeverity::Error),
            "unexpected lint errors: {issues:?}"
        );
        let w0206 = issues.iter().find(|i| i.code == "W0206").expect("expected W0206 collision warning");
        assert_eq!(w0206.severity, LintSeverity::Warning);
        assert!(
            w0206.hint.as_deref().unwrap_or("").contains("acme.addon:upper"),
            "expected namespaced hint, got {:?}",
            w0206.hint
        );
    }

    #[test]
    fn linter_validates_contact_profiles_and_node_contact_rules() {
        let base = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.base"
name = "Base"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[contact_profiles.intimate_hug]
rules = [
  { part_a = "pelvis", part_b = "pelvis", mode = "allow_overlap" },
  { part_a = "r_hand", part_b = "*", mode = "surface_contact", max_depth_mm = 18.0 },
]
[[scenes]]
id = "s1"
display_name = "S1"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
contact_profile = "intimate_hug"
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c1"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let addon = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.addon"
name = "Addon"
version = "1.0.0"
[dependencies]
"acme.base" = "^1.0.0"
[bone_masks.full_addon]
mode = "additive"
bones = ["SKEL_Spine3"]
[[scenes]]
id = "s2"
display_name = "S2"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
contact_profile = "acme.base:intimate_hug"
contact_rules = [{ part_a = "r_forearm", part_b = "belly", mode = "forbid" }]
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c2"
  bone_mask = "full_addon"
"#,
        )
        .unwrap();

        let issues = lint_pack_set(&[base, addon]);
        assert!(
            issues.is_empty(),
            "valid namespaced contact_profile and node contact_rules should lint cleanly: {issues:?}"
        );

        let bad_part = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.badpart"
name = "Bad Part"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[contact_profiles.bad_prof]
rules = [{ part_a = "bogus_part", part_b = "chest", mode = "forbid" }]
[[scenes]]
id = "s1"
display_name = "S1"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
contact_profile = "missing_prof"
contact_rules = [{ part_a = "r_hand", part_b = "unknown_part", mode = "surface_contact", max_depth_mm = -5.0 }]
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c1"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let bad_issues = lint_manifest(&bad_part);
        assert!(
            bad_issues
                .iter()
                .any(|i| i.severity == LintSeverity::Error && i.field.contains("contact_profiles.bad_prof")),
            "expected error on invalid profile part name: {bad_issues:?}"
        );
        assert!(
            bad_issues
                .iter()
                .any(|i| i.severity == LintSeverity::Error && i.field.ends_with(".contact_profile")),
            "expected error on missing contact_profile: {bad_issues:?}"
        );
        assert!(
            bad_issues
                .iter()
                .any(|i| i.severity == LintSeverity::Error && i.field.ends_with(".part_b")),
            "expected error on invalid node contact_rule part_b: {bad_issues:?}"
        );
        assert!(
            bad_issues
                .iter()
                .any(|i| i.severity == LintSeverity::Error && i.field.ends_with(".max_depth_mm")),
            "expected error on negative max_depth_mm: {bad_issues:?}"
        );
    }

    #[test]
    fn linter_validates_sockets_bone_to_bone_and_accepts_custom_extra_bones() {
        let base = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "my.framework"
name = "Framework"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT", "FACIAL_jaw", "SKEL_L_Finger11"]

[sockets.mouth_center]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.09, -0.04]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "head"

[sockets.jaw_tip]
parent_bone = "FACIAL_jaw"
offset_local = [0.0, -0.02, 0.0]

[[scenes]]
id = "custom_bones_and_sockets"
display_name = "Custom Bones And Sockets"
entry_node = "hold"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 0.8
contact_anchor = { source_role = "initiator", target_role = "target", kind = "bone_to_bone", source_bone = "mouth_center", target_bone = "SKEL_L_Finger11" }
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c1"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "FACIAL_jaw"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "left_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "my.framework:mouth_center"
"#,
        )
        .unwrap();

        let bodymod_socket_only = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.bodymod"
name = "Body Mod"
version = "1.0.0"
[dependencies]
"my.framework" = "^1.0.0"
[sockets.mouth_center]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.11, -0.03]
proxy_part = "head"
"#,
        )
        .unwrap();

        let addon_using_cross_pack_socket = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.addon"
name = "Addon"
version = "1.0.0"
[dependencies]
"my.framework" = "^1.0.0"
[bone_masks.addon_full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "addon_s"
display_name = "Addon"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
contact_anchor = { source_role = "initiator", target_role = "target", kind = "bone_to_bone", source_bone = "my.framework:mouth_center", target_bone = "SKEL_Pelvis" }
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c2"
  bone_mask = "addon_full"
"#,
        )
        .unwrap();

        let issues = lint_pack_set(&[base, bodymod_socket_only, addon_using_cross_pack_socket]);
        assert!(
            issues.is_empty(),
            "valid sockets, socket-only bodymod override, cross-pack socket refs, and custom extra bones must lint cleanly: {issues:?}"
        );

        let invalid = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.badsockets"
name = "Bad Sockets"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[sockets.bad_sock]
parent_bone = ""
proxy_part = "not_a_proxy_part"
[[scenes]]
id = "s1"
display_name = "S1"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
contact_anchor = { source_role = "initiator", target_role = "target", kind = "bone_to_bone", source_bone = "missing.pack:nope" }
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c1"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = ""
"#,
        )
        .unwrap();

        let bad = lint_manifest(&invalid);
        assert!(
            bad.iter().any(|i| i.code == "E0229" && i.field == "sockets.bad_sock.parent_bone"),
            "expected E0229 for empty parent_bone: {bad:?}"
        );
        assert!(
            bad.iter().any(|i| i.code == "E0229" && i.field == "sockets.bad_sock.proxy_part"),
            "expected E0229 for invalid proxy_part: {bad:?}"
        );
        assert!(
            bad.iter().any(|i| i.code == "E0229" && i.field.ends_with("contact_anchor.source_bone")),
            "expected E0229 for unresolved namespaced socket on source_bone: {bad:?}"
        );
        assert!(
            bad.iter().any(|i| i.code == "E0229" && i.field.ends_with("contact_anchor.target_bone")),
            "expected E0229 for missing target_bone on bone_to_bone: {bad:?}"
        );
        assert!(
            bad.iter().any(|i| i.code == "E0207" && i.field.ends_with(".target_bone")),
            "expected E0207 for empty RoleBone ik_pin target_bone: {bad:?}"
        );
    }

    #[test]
    fn builtin_garment_sockets_lint_clean_while_unknown_garment_socket_fails() {
        let valid_garment = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.garment-lint"
name = "Garment Lint"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "s1"
display_name = "S1"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "n1"
duration_sec = 1.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c1"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "left_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "garment:collar"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "garment:zipper"
  [[scenes.nodes.effectors]]
  source_role = "initiator"
  source_bone = "SKEL_L_Hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "garment:waistband_front"
  [[scenes.nodes.effectors]]
  source_role = "initiator"
  source_bone = "SKEL_R_Hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "garment:waistband_back"
  [[scenes.nodes.effectors]]
  source_role = "initiator"
  source_bone = "SKEL_Head"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "garment:hem"
"#,
        )
        .unwrap();
        let issues = lint_manifest(&valid_garment);
        assert!(
            !issues.iter().any(|i| i.severity == LintSeverity::Error),
            "all 5 standard garment:* sockets must lint clean, got: {issues:?}"
        );

        let bad_garment = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.garment-bad"
name = "Garment Bad"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "s1"
display_name = "S1"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "n1"
duration_sec = 1.0
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c1"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "left_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "garment:nonexistent"
"#,
        )
        .unwrap();
        let bad_issues = lint_manifest(&bad_garment);
        assert!(
            bad_issues.iter().any(|i| i.code == "E0229"),
            "unknown garment:* socket must still emit E0229: {bad_issues:?}"
        );
    }

    #[test]
    fn overrides_and_anim_layers_validate_bclip_path_traversal_and_extension() {
        let bad = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.path-sec"
name = "Path Security"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[overrides]]
id = "ov_traversal"
target_scene = "acme.base:scene1"
target_node = "n1"
  [[overrides.clip_replacements]]
  role = "initiator"
  bone_mask = "full"
  bclip_path = "../escape.bclip"
[[overrides]]
id = "ov_bad_ext"
target_scene = "acme.base:scene1"
target_node = "n2"
  [[overrides.clip_replacements]]
  role = "initiator"
  bone_mask = "full"
  bclip_path = "clips/not_a_clip.txt"
[[anim_layers]]
id = "layer_traversal"
bone_mask = "full"
bclip_path = "../../secret.bclip"
condition = { op = "weather_in", values = ["rain"] }
[[anim_layers]]
id = "layer_abs"
bone_mask = "full"
bclip_path = "/abs/path.bclip"
condition = { op = "weather_in", values = ["rain"] }
"#,
        )
        .unwrap();
        let issues = lint_manifest(&bad);
        assert!(
            issues.iter().any(|i| i.code == "E0219" && i.field == "overrides[0].clip_replacements[0].bclip_path"),
            "expected E0219 for override traversal: {issues:?}"
        );
        assert!(
            issues.iter().any(|i| i.code == "E0219" && i.field == "overrides[1].clip_replacements[0].bclip_path"),
            "expected E0219 for override non-.bclip extension: {issues:?}"
        );
        assert!(
            issues.iter().any(|i| i.code == "E0219" && i.field == "anim_layers[0].bclip_path"),
            "expected E0219 for anim_layer traversal: {issues:?}"
        );
        assert!(
            issues.iter().any(|i| i.code == "E0219" && i.field == "anim_layers[1].bclip_path"),
            "expected E0219 for anim_layer absolute path: {issues:?}"
        );
    }

    #[test]
    fn contact_driver_accepts_anticipated_radial_strain_and_probe_radius_channels() {
        let valid = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.corridor-channels"
name = "Corridor Channels"
version = "1.0.0"

[sockets.bottle_tip]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, -0.10, -0.12]
rotation_deg = [0.0, 90.0, 0.0]
kind = "point"
segment_radii_m = [0.036, 0.022, 0.014]
compliance = 0.0

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
kind = "corridor"
entry_radius_m = 0.036
min_depth_m = 0.0
max_depth_m = 0.09
compliance = 0.0

[[contact_drivers]]
id = "oral_size_adaptive"
target_role = "target"
source_socket = "mouth_entry"
inputs = ["anticipated_radial_strain", "effective_probe_radius_m", "effective_probe_radius_mm"]
  [[contact_drivers.targets]]
  bone = "@role:face.jaw"
  channel = "rot_x_deg"
  source = "anticipated_radial_strain"
  curve = [[0.0, 0.0], [1.0, 30.0]]
  [[contact_drivers.targets]]
  bone = "@role:face.lip_lower"
  channel = "pos_z_mm"
  source = "effective_probe_radius_mm"
  scale_by = "anticipated_radial_strain"
  curve = [[0.0, 0.0], [40.0, -10.0]]
  [[contact_drivers.targets]]
  bone = "@role:face.lip_upper"
  channel = "pos_z_mm"
  source = "effective_probe_radius_m"
  curve = [[0.0, 0.0], [0.04, 6.0]]
"#,
        )
        .unwrap();
        let issues = lint_manifest(&valid);
        assert!(
            issues.is_empty(),
            "new corridor channels & rigid prop segment_radii_m must lint cleanly: {issues:?}"
        );

        let typo = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.corridor-typo"
name = "Corridor Typo"
version = "1.0.0"
[sockets.mouth_entry]
parent_bone = "SKEL_Head"
kind = "corridor"
[[contact_drivers]]
id = "bad_ch"
source_socket = "mouth_entry"
inputs = ["not_a_real_channel"]
  [[contact_drivers.targets]]
  bone = "@role:face.jaw"
  channel = "rot_x_deg"
  source = "also_typo"
  scale_by = "scale_typo"
"#,
        )
        .unwrap();
        let typo_issues = lint_manifest(&typo);
        assert!(typo_issues.iter().any(|i| i.code == "W0207" && i.field.contains("inputs[0]")));
        assert!(typo_issues.iter().any(|i| i.code == "W0207" && i.field.contains(".source")));
        assert!(typo_issues.iter().any(|i| i.code == "W0207" && i.field.contains(".scale_by")));
    }

    #[test]
    fn linter_warns_w0208_when_a_held_probe_is_too_short_to_keep_the_hand_clear() {
        let manifest_for = |length_m: f32| {
            crate::manifest::parse_manifest_toml(&format!(
                r#"
schema_version = 1
[pack]
id = "acme.held-probe"
name = "Held Probe"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[sockets.bottle_tip]
parent_bone = "SKEL_L_Hand"
grasp_archetype = "cylinder_wrap"
prop_dimensions_m = [0.068, 0.066, {length_m}]
segment_radii_m = [0.034, 0.034, 0.034, 0.034, 0.034, 0.034, 0.012, 0.012]
kind = "point"
[sockets.mouth_entry]
parent_bone = "SKEL_Head"
kind = "corridor"
entry_radius_m = 0.024
max_stretch_ratio = 1.15
min_depth_m = 0.0
max_depth_m = 0.065
[[scenes]]
id = "feed"
display_name = "Feed"
entry_node = "engage"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "engage"
duration_sec = 2.0
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "bottle_tip"
  target_bone = "mouth_entry"
  max_depth_m = 0.065
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
"#
            ))
            .expect("parse held-probe manifest")
        };
        // The 218 mm medicine bottle reaches the taper shoulder stop (~53 mm) with the hand clear.
        let long = lint_manifest(&manifest_for(0.218));
        assert!(!long.iter().any(|i| i.code == "W0208"), "{long:?}");
        // A 140 mm bottle is mostly covered by the fist: the depth must be capped.
        let short = lint_manifest(&manifest_for(0.140));
        let w = short
            .iter()
            .find(|i| i.code == "W0208")
            .expect("W0208 for a 140 mm held probe");
        assert_eq!(w.severity, LintSeverity::Warning);
        assert_eq!(w.field, "scenes[0].nodes[0].contact_anchor");
    }

    #[test]
    fn linter_validates_socket_anchor_landmarks_and_warns_w0231_on_facial_scale_channels() {
        let valid = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.landmarks-ok"
name = "Landmarks OK"
version = "1.0.0"

[sockets.s1]
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
kind = "corridor"

[sockets.s2]
parent_bone = "SKEL_Head"
anchor_landmark = "face.nose_tip"

[sockets.s3]
parent_bone = "SKEL_Head"
anchor_landmark = "face.jaw_hinge"

[sockets.s4]
parent_bone = "SKEL_Pelvis"
anchor_landmark = "pelvis.corridor_entry"
kind = "corridor"

[sockets.s5]
parent_bone = "SKEL_R_Hand"
anchor_landmark = "hand.prop_socket_r"
grasp_archetype = "cylinder_wrap"

[sockets.s6]
parent_bone = "SKEL_L_Hand"
anchor_landmark = "hand.prop_socket_l"
grasp_archetype = "palm_cup"

[[contact_drivers]]
id = "non_face_scale_allowed"
source_socket = "s4"
inputs = ["radial_strain"]
  [[contact_drivers.targets]]
  bone = "SKEL_Pelvis"
  channel = "scale_uniform"
  curve = [[0.0, 0.0], [1.0, 0.1]]
"#,
        )
        .unwrap();
        let ok_issues = lint_manifest(&valid);
        assert!(
            ok_issues.is_empty(),
            "all 6 canonical anchor_landmarks and non-facial scale channels must lint cleanly: {ok_issues:?}"
        );

        let flagged = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.landmarks-bad"
name = "Landmarks Bad"
version = "1.0.0"

[sockets.custom_ok]
parent_bone = "SKEL_Pelvis"
anchor_landmark = "custom_body.pelvic_orifice_01"

[sockets.bad_lm]
parent_bone = "SKEL_Head"
anchor_landmark = "../face/bad spot"

[sockets.no_dot_lm]
parent_bone = "SKEL_Head"
anchor_landmark = "single_segment"

[[contact_drivers]]
id = "bad_face_scales"
source_socket = "bad_lm"
inputs = ["radial_strain"]
  [[contact_drivers.targets]]
  bone = "@role:face.cheek_l"
  channel = "scale_uniform"
  curve = [[0.0, 0.0], [1.0, 0.2]]
  [[contact_drivers.targets]]
  bone = "@role:face.cheek_r"
  channel = "scale_x"
  curve = [[0.0, 0.0], [1.0, 0.2]]
  [[contact_drivers.targets]]
  bone = "@role:face.lip_upper"
  channel = "scale_y"
  curve = [[0.0, 0.0], [1.0, 0.2]]
  [[contact_drivers.targets]]
  bone = "@role:face.lip_lower"
  channel = "scale_z"
  curve = [[0.0, 0.0], [1.0, 0.2]]
"#,
        )
        .unwrap();
        let issues = lint_manifest(&flagged);
        assert!(
            !issues.iter().any(|i| i.field == "sockets.custom_ok.anchor_landmark"),
            "valid custom namespace.identifier anchor_landmark must lint cleanly: {issues:?}"
        );
        assert!(
            issues.iter().any(|i| {
                i.code == "E0229"
                    && i.severity == LintSeverity::Error
                    && i.field == "sockets.bad_lm.anchor_landmark"
            }),
            "expected E0229 for malformed anchor_landmark with traversal/slash/space: {issues:?}"
        );
        assert!(
            issues.iter().any(|i| {
                i.code == "E0229"
                    && i.severity == LintSeverity::Error
                    && i.field == "sockets.no_dot_lm.anchor_landmark"
            }),
            "expected E0229 for anchor_landmark without namespace dot: {issues:?}"
        );
        let w0231_count = issues
            .iter()
            .filter(|i| i.code == "W0231" && i.severity == LintSeverity::Warning)
            .count();
        assert_eq!(
            w0231_count, 4,
            "expected 4 W0231 warnings for scale channels on @role:face.* bones: {issues:?}"
        );
    }

    #[test]
    fn is_valid_anchor_landmark_enforces_open_namespace_identifier_rules() {
        for ok in [
            "face.mouth_center",
            "pelvis.corridor_entry",
            "a.b",
            "body_mod.pelvis_entry_01",
            "ns.sub_ns.landmark_9",
            &format!("ns.{}", "a".repeat(61)), // exact 64 chars
        ] {
            assert!(is_valid_anchor_landmark(ok), "expected valid landmark `{ok}`");
        }
        for bad in [
            "",
            "ab",
            "a.",
            ".b",
            "no_namespace_dot",
            "face..mouth",
            "face/mouth",
            "face\\mouth",
            "face.mouth center",
            " face.mouth",
            "face.mouth ",
            "face.mouth-dash",
            "face.mouth@1",
            &format!("ns.{}", "a".repeat(62)), // 65 chars > 64
        ] {
            assert!(!is_valid_anchor_landmark(bad), "expected invalid landmark `{bad}`");
        }
    }

    #[test]
    fn lint_manifest_in_dir_flags_missing_bclip_file_and_passes_when_present() {
        let manifest = crate::manifest::parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.d4-lint"
name = "D4 Lint"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
[[scenes]]
id = "s1"
display_name = "S1"
entry_node = "n1"
allowed_anchors = ["open_ground"]
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 1.0
looping = false
posture_in = "standing"
posture_out = "standing"
[[scenes.nodes.clips]]
role = "initiator"
bclip_path = "clips/missing.bclip"
bone_mask = "full"
"#,
        )
        .expect("valid manifest");

        let dir = std::env::temp_dir().join(format!(
            "backlot_d4_lint_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("clips")).unwrap();

        let missing_issues = lint_manifest_in_dir(&manifest, &dir);
        assert!(
            missing_issues
                .iter()
                .any(|i| i.code == "E0219" && i.severity == LintSeverity::Error),
            "expected E0219 for missing bclip file, got: {missing_issues:?}"
        );

        std::fs::write(dir.join("clips/missing.bclip"), b"stub").unwrap();
        let ok_issues = lint_manifest_in_dir(&manifest, &dir);
        assert!(
            ok_issues.iter().all(|i| i.severity != LintSeverity::Error),
            "expected clean lint once bclip exists, got: {ok_issues:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
