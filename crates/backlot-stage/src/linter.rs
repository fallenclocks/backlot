use std::collections::{BTreeMap, BTreeSet, VecDeque};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::manifest::{IkTargetKind, PackManifest};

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

/// Lint a single pack manifest for structural, SemVer, graph, IK, and Blender invariants.
pub fn lint_manifest(manifest: &PackManifest) -> Vec<LintIssue> {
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

    if manifest.scenes.is_empty() && manifest.overrides.is_empty() {
        issues.push(LintIssue {
            code: "E0203",
            severity: LintSeverity::Error,
            field: "scenes".into(),
            message: "pack must define at least one scene or override".into(),
            hint: Some("Add at least one `[[scenes]]` or `[[overrides]]` entry.".into()),
        });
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
            if !(0.0..=90.0).contains(&role.max_knee_flex_deg) {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("scenes[{s_idx}].roles[{r_idx}].max_knee_flex_deg"),
                    message: format!("max_knee_flex_deg {} out of [0, 90]", role.max_knee_flex_deg),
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
                if !manifest.bone_masks.contains_key(&clip.bone_mask) {
                    issues.push(LintIssue {
                        code: "E0206",
                        severity: LintSeverity::Error,
                        field: format!("scenes[{s_idx}].nodes[{n_idx}].clips[{c_idx}].bone_mask"),
                        message: format!("clip references unknown bone_mask `{}`", clip.bone_mask),
                        hint: Some("Define `[bone_masks.<name>]` in manifest.toml.".into()),
                    });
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
                    if pin.target_bone.as_deref().unwrap_or("").is_empty() {
                        issues.push(LintIssue {
                            code: "E0207",
                            severity: LintSeverity::Error,
                            field: format!("scenes[{s_idx}].nodes[{n_idx}].ik_pins[{p_idx}].target_bone"),
                            message: "IK pin with target_kind=`role_bone` requires `target_bone`".into(),
                            hint: None,
                        });
                    }
                }
                let mut prev_t = -1.0f32;
                for (k_idx, &[t, w]) in pin.weight_curve.iter().enumerate() {
                    if t < prev_t || t < 0.0 || t > node.duration_sec || !(0.0..=1.0).contains(&w) {
                        issues.push(LintIssue {
                            code: "E0208",
                            severity: LintSeverity::Error,
                            field: format!("scenes[{s_idx}].nodes[{n_idx}].ik_pins[{p_idx}].weight_curve[{k_idx}]"),
                            message: format!("invalid IK weight_curve point [{t}, {w}] for duration {}", node.duration_sec),
                            hint: Some("Timestamps must be monotonic within [0, duration_sec] and weights within [0, 1].".into()),
                        });
                    }
                    prev_t = t;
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
                if win.start_sec >= win.end_sec || win.end_sec > node.duration_sec {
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

        for (c_idx, clip) in ov.clip_replacements.iter().enumerate() {
            if clip.anim_dict.trim().is_empty() {
                issues.push(LintIssue {
                    code: "E0218",
                    severity: LintSeverity::Error,
                    field: format!("overrides[{o_idx}].clip_replacements[{c_idx}].anim_dict"),
                    message: "override clip_replacement anim_dict must not be empty".into(),
                    hint: None,
                });
            }
            if clip.anim_clip.trim().is_empty() {
                issues.push(LintIssue {
                    code: "E0218",
                    severity: LintSeverity::Error,
                    field: format!("overrides[{o_idx}].clip_replacements[{c_idx}].anim_clip"),
                    message: "override clip_replacement anim_clip must not be empty".into(),
                    hint: None,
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
        }
    }

    issues
}

/// Cross-pack SemVer dependency and conflict validator.
pub fn lint_pack_set(packs: &[PackManifest]) -> Vec<LintIssue> {
    let mut issues = Vec::new();
    let mut versions: BTreeMap<&str, Version> = BTreeMap::new();

    for p in packs {
        issues.extend(lint_manifest(p));
        if let Ok(v) = Version::parse(&p.pack.version) {
            versions.insert(p.pack.id.as_str(), v);
        }
    }

    for p in packs {
        for (dep_id, req_str) in &p.dependencies {
            if let Ok(req) = VersionReq::parse(req_str) {
                match versions.get(dep_id.as_str()) {
                    Some(v) if req.matches(v) => {}
                    Some(v) => issues.push(LintIssue {
                        code: "E0211",
                        severity: LintSeverity::Error,
                        field: format!("{}.dependencies.{dep_id}", p.pack.id),
                        message: format!("pack `{}` requires `{dep_id}` {req_str}, found {v}", p.pack.id),
                        hint: Some("Update the dependency pack to a compatible SemVer version.".into()),
                    }),
                    None => issues.push(LintIssue {
                        code: "E0211",
                        severity: LintSeverity::Error,
                        field: format!("{}.dependencies.{dep_id}", p.pack.id),
                        message: format!("pack `{}` requires missing pack `{dep_id}` ({req_str})", p.pack.id),
                        hint: Some("Install the missing dependency pack in `/packs`.".into()),
                    }),
                }
            }
        }
        for (conf_id, req_str) in &p.conflicts {
            if let Ok(req) = VersionReq::parse(req_str) {
                if let Some(v) = versions.get(conf_id.as_str()) {
                    if req.matches(v) {
                        issues.push(LintIssue {
                            code: "E0211",
                            severity: LintSeverity::Error,
                            field: format!("{}.conflicts.{conf_id}", p.pack.id),
                            message: format!("pack `{}` conflicts with installed `{conf_id}` {v}", p.pack.id),
                            hint: Some("Disable or remove one of the conflicting packs.".into()),
                        });
                    }
                }
            }
        }
    }

    issues
}
