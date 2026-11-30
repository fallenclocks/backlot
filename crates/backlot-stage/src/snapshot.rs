use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use backlot_bridge::{
    hash_canonical_str, joaat, AnimDictHash, GameplayTag, InternedId, SceneCommand,
};
use serde::{Deserialize, Serialize};

use crate::{
    contact_driver::ContactDriverSpec,
    garment::GarmentRegistry,
    manifest::{
        AnchorModelSpec, AnimLayerSpec, BoneMaskSpec, ContactProfileSpec, ContentRating,
        DistributionRuleSpec, PackManifest, PartialOverrideSpec, SceneSpec, SequenceSpec,
        SocketSpec,
    },
    spring_bones::SpringBoneSpec,
};

/// Filter criteria for enumerating loaded scenes by tags, role count, and anchor type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneCatalogQuery {
    pub required_tags: Vec<String>,
    pub excluded_tags: Vec<String>,
    pub min_roles: Option<usize>,
    pub max_roles: Option<usize>,
    pub anchor_type: Option<String>,
    #[serde(default)]
    pub content_rating: Option<ContentRating>,
    #[serde(default)]
    pub required_category: Option<String>,
}

/// Summary metadata for a loaded scene returned by [`ManifestSnapshot::query_scenes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneCatalogEntry {
    pub full_id: String,
    pub scene_hash: InternedId,
    pub pack_id: String,
    pub display_name: String,
    pub tags: Vec<String>,
    pub role_count: usize,
    pub allowed_anchors: Vec<String>,
    #[serde(default)]
    pub content_rating: ContentRating,
    #[serde(default)]
    pub categories: Vec<String>,
}

/// Immutable, `Arc`-shared generation of compiled scene definitions.
#[derive(Debug)]
pub struct ManifestSnapshot {
    pub generation: u64,
    /// Global scene hash (`<pack.id>:<scene.id>`) -> SceneSpec
    pub scenes: BTreeMap<InternedId, SceneSpec>,
    /// Global scene hash (`<pack.id>:<scene.id>`) -> owning `pack.id`
    pub scene_packs: BTreeMap<InternedId, String>,
    /// Global scene hash (`<pack.id>:<scene.id>`) -> canonical `"<pack.id>:<scene.id>"`
    pub scene_full_ids: BTreeMap<InternedId, String>,
    /// Global target scene hash (`<pack.id>:<scene.id>`) -> priority-sorted partial overrides.
    pub overrides: BTreeMap<InternedId, Vec<PartialOverrideSpec>>,
    /// Reusable bone masks aggregated from active packs.
    pub bone_masks: BTreeMap<String, BoneMaskSpec>,
    /// Reusable named mesh/bone sockets aggregated from active packs (later packs override bare or matching keys).
    pub sockets: BTreeMap<String, SocketSpec>,
    /// Reusable declarative contact profiles aggregated from active packs.
    pub contact_profiles: BTreeMap<String, ContactProfileSpec>,
    /// All unique animation dictionaries referenced by this generation.
    pub required_dicts: BTreeSet<AnimDictHash>,
    /// Declarative entity tagging rules (`(pack_id, rule)`).
    pub distributions: Vec<(String, DistributionRuleSpec)>,
    /// Priority-sorted conditional animation layers (`(pack_id, layer)`).
    pub anim_layers: Vec<(String, AnimLayerSpec)>,
    /// Declarative contact drivers aggregated in topological pack order (later packs override matching `id`).
    pub contact_drivers: Vec<ContactDriverSpec>,
    /// Secondary-motion spring bone channels aggregated in topological pack order (later packs override matching `id`).
    pub spring_bones: Vec<SpringBoneSpec>,
    /// Compiled semantic garment state transition registry aggregated in topological pack order.
    pub garments: GarmentRegistry,
    /// Compiled multi-step scene sequences (`<pack_id>:<seq_id>` and bare `<seq_id>` hashes).
    pub sequences: BTreeMap<InternedId, SequenceSpec>,
    /// Multi-slot furniture / prop anchor model definitions aggregated across packs.
    pub anchor_models: Vec<AnchorModelSpec>,
}

impl ManifestSnapshot {
    pub fn compile(generation: u64, packs: &[PackManifest]) -> Arc<Self> {
        let mut scenes = BTreeMap::new();
        let mut scene_packs = BTreeMap::new();
        let mut scene_full_ids = BTreeMap::new();
        let mut overrides: BTreeMap<InternedId, Vec<PartialOverrideSpec>> = BTreeMap::new();
        let mut bone_masks = BTreeMap::new();
        let mut sockets = BTreeMap::new();
        let mut contact_profiles = BTreeMap::new();
        let mut required_dicts = BTreeSet::new();
        let mut distributions = Vec::new();
        let mut anim_layers = Vec::new();
        let mut contact_drivers: Vec<ContactDriverSpec> = Vec::new();
        let mut spring_bones: Vec<SpringBoneSpec> = Vec::new();
        let mut garments = GarmentRegistry::new();
        let mut sequences: BTreeMap<InternedId, SequenceSpec> = BTreeMap::new();
        let mut anchor_models: Vec<AnchorModelSpec> = Vec::new();
        let mut pending_reverse_edges = Vec::new();
        let mut pending_patches = Vec::new();

        for pack in packs {
            for (mask_name, mask_spec) in &pack.bone_masks {
                bone_masks.insert(format!("{}:{mask_name}", pack.pack.id), mask_spec.clone());
                bone_masks.insert(mask_name.clone(), mask_spec.clone());
            }
            for (socket_name, socket_spec) in &pack.sockets {
                if !socket_name.contains(':') {
                    sockets.insert(
                        format!("{}:{socket_name}", pack.pack.id),
                        socket_spec.clone(),
                    );
                }
                sockets.insert(socket_name.clone(), socket_spec.clone());
            }
            for (profile_name, profile_spec) in &pack.contact_profiles {
                contact_profiles.insert(
                    format!("{}:{profile_name}", pack.pack.id),
                    profile_spec.clone(),
                );
                contact_profiles.insert(profile_name.clone(), profile_spec.clone());
            }
            for scene in &pack.scenes {
                let full_id = format!("{}:{}", pack.pack.id, scene.id);
                let scene_hash = hash_canonical_str(&full_id);
                for node in &scene.nodes {
                    for clip in &node.clips {
                        // `.bclip`-only clips do not require RAGE anim_dict pre-streaming.
                        if clip.bclip_path.is_none() && !clip.anim_dict.is_empty() {
                            // Store 32-bit RAGE JOAAT zero-extended into AnimDictHash (u64).
                            let dict_hash = joaat(&clip.anim_dict) as u64;
                            required_dicts.insert(dict_hash);
                        }
                    }
                }
                scene_packs.insert(scene_hash, pack.pack.id.clone());
                scene_full_ids.insert(scene_hash, full_id);
                scenes.insert(scene_hash, scene.clone());
            }
            for ov in &pack.overrides {
                let scene_hash = hash_canonical_str(&ov.target_scene);
                for clip in &ov.clip_replacements {
                    if clip.bclip_path.is_none() && !clip.anim_dict.is_empty() {
                        let dict_hash = joaat(&clip.anim_dict) as u64;
                        required_dicts.insert(dict_hash);
                    }
                }
                overrides.entry(scene_hash).or_default().push(ov.clone());
            }
            for dist in &pack.distributions {
                distributions.push((pack.pack.id.clone(), dist.clone()));
            }
            for layer in &pack.anim_layers {
                if layer.bclip_path.is_none() && !layer.anim_dict.is_empty() {
                    let dict_hash = joaat(&layer.anim_dict) as u64;
                    required_dicts.insert(dict_hash);
                }
                anim_layers.push((pack.pack.id.clone(), layer.clone()));
            }
            for driver in &pack.contact_drivers {
                if let Some(pos) = contact_drivers.iter().position(|d| d.id == driver.id) {
                    contact_drivers[pos] = driver.clone();
                } else {
                    contact_drivers.push(driver.clone());
                }
            }
            for spring in &pack.spring_bones {
                if let Some(pos) = spring_bones.iter().position(|s| s.id == spring.id) {
                    spring_bones[pos] = spring.clone();
                } else {
                    spring_bones.push(spring.clone());
                }
            }
            for rule in pack.garment_states.values() {
                garments.insert(rule.clone());
            }
            for seq in &pack.sequences {
                let full_key = format!("{}:{}", pack.pack.id, seq.id);
                sequences.insert(hash_canonical_str(&full_key), seq.clone());
                sequences.insert(hash_canonical_str(&seq.id), seq.clone());
            }
            for model in &pack.anchor_models {
                if let Some(pos) = anchor_models.iter().position(|m| m.id == model.id) {
                    anchor_models[pos] = model.clone();
                } else {
                    anchor_models.push(model.clone());
                }
            }
            for scene in &pack.scenes {
                for edge in &scene.edges {
                    if let Some(ref origin) = edge.origin {
                        pending_reverse_edges.push((origin.clone(), edge.clone()));
                    }
                }
            }
            for patch in &pack.patches {
                pending_patches.push(patch.clone());
            }
        }

        // Apply cross-pack reverse-edge injections (`edge.origin = Some("<pack>:<scene>")`).
        for (origin, mut edge) in pending_reverse_edges {
            let target_hash = hash_canonical_str(&origin);
            if let Some(target_scene) = scenes.get_mut(&target_hash) {
                edge.origin = None;
                target_scene.edges.push(edge);
            }
        }

        // Apply generic non-destructive `[[patches]]` in topological pack order.
        for patch in pending_patches {
            let target_hash = hash_canonical_str(&patch.target_scene);
            let Some(scene) = scenes.get_mut(&target_hash) else {
                continue;
            };
            if let Some(ref node_id) = patch.target_node {
                if let Some(node) = scene.nodes.iter_mut().find(|n| n.id == *node_id) {
                    for t in &patch.add_tags {
                        if !node.tags.contains(t) {
                            node.tags.push(t.clone());
                        }
                    }
                    node.tags.retain(|t| !patch.remove_tags.contains(t));
                    for (k, v) in patch.add_actions {
                        node.actions.insert(k, v);
                    }
                }
            } else {
                for t in &patch.add_tags {
                    if !scene.tags.contains(t) {
                        scene.tags.push(t.clone());
                    }
                }
                scene.tags.retain(|t| !patch.remove_tags.contains(t));
            }
            for edge in patch.add_edges {
                scene.edges.push(edge);
            }
        }

        for list in overrides.values_mut() {
            list.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
        }
        anim_layers.sort_by(|a, b| {
            b.1.priority
                .cmp(&a.1.priority)
                .then_with(|| a.0.cmp(&b.0))
                .then_with(|| a.1.id.cmp(&b.1.id))
        });

        Arc::new(Self {
            generation,
            scenes,
            scene_packs,
            scene_full_ids,
            overrides,
            bone_masks,
            sockets,
            contact_profiles,
            required_dicts,
            distributions,
            anim_layers,
            contact_drivers,
            spring_bones,
            garments,
            sequences,
            anchor_models,
        })
    }

    /// Query multi-slot furniture / prop anchor models matching an optional dotted `GameplayTag` prefix.
    pub fn query_anchor_models(&self, tag_prefix: Option<&str>) -> Vec<&AnchorModelSpec> {
        let parsed_prefix = tag_prefix.and_then(GameplayTag::parse);
        self.anchor_models
            .iter()
            .filter(|m| match &parsed_prefix {
                None => true,
                Some(needle) => m.tags.iter().any(|t| {
                    GameplayTag::parse(t).is_some_and(|parsed| parsed.matches_prefix(needle))
                }),
            })
            .collect()
    }

    /// Enumerate loaded scenes matching `query` filters in deterministic `full_id` order.
    pub fn query_scenes(&self, query: &SceneCatalogQuery) -> Vec<SceneCatalogEntry> {
        let mut results = Vec::new();
        for (&scene_hash, spec) in &self.scenes {
            let role_count = spec.roles.len();
            if let Some(min_r) = query.min_roles {
                if role_count < min_r {
                    continue;
                }
            }
            if let Some(max_r) = query.max_roles {
                if role_count > max_r {
                    continue;
                }
            }
            if let Some(anchor) = &query.anchor_type {
                if !spec.allowed_anchors.iter().any(|a| a == anchor) {
                    continue;
                }
            }
            let has_tag = |needle: &str| {
                spec.tags.iter().any(|t| t == needle)
                    || spec.visibility_tags.iter().any(|t| t == needle)
            };
            if !query.required_tags.iter().all(|t| has_tag(t)) {
                continue;
            }
            if query.excluded_tags.iter().any(|t| has_tag(t)) {
                continue;
            }
            if let Some(rating) = query.content_rating {
                if spec.content_rating != rating {
                    continue;
                }
            }
            if let Some(cat) = &query.required_category {
                if !spec.categories.iter().any(|c| c == cat) {
                    continue;
                }
            }

            let mut combined_tags = spec.tags.clone();
            for vt in &spec.visibility_tags {
                if !combined_tags.contains(vt) {
                    combined_tags.push(vt.clone());
                }
            }
            let pack_id = self.scene_packs.get(&scene_hash).cloned().unwrap_or_default();
            let full_id = self
                .scene_full_ids
                .get(&scene_hash)
                .cloned()
                .unwrap_or_else(|| spec.id.clone());
            results.push(SceneCatalogEntry {
                full_id,
                scene_hash,
                pack_id,
                display_name: spec.display_name.clone(),
                tags: combined_tags,
                role_count,
                allowed_anchors: spec.allowed_anchors.clone(),
                content_rating: spec.content_rating,
                categories: spec.categories.clone(),
            });
        }
        results.sort_by(|a, b| a.full_id.cmp(&b.full_id));
        results
    }

    /// Resolve a `ContactProfileSpec` by bare name (preferring `<pack_id>:<name>`) or explicit `<pack_id>:<name>`.
    pub fn resolve_contact_profile(&self, pack_id: &str, name: &str) -> Option<&ContactProfileSpec> {
        if !name.contains(':') && !pack_id.is_empty() {
            let scoped = format!("{pack_id}:{name}");
            if let Some(spec) = self.contact_profiles.get(&scoped) {
                return Some(spec);
            }
        }
        self.contact_profiles.get(name)
    }

    /// Resolve a `SocketSpec` checking exact `name` first (so later body-mod packs overriding bare
    /// `<name>` or `<pack_id>:<name>` win), then falling back to `<pack_id>:<name>`.
    pub fn resolve_socket(&self, pack_id: &str, name: &str) -> Option<&SocketSpec> {
        if let Some(spec) = self.sockets.get(name) {
            return Some(spec);
        }
        if !name.contains(':') && !pack_id.is_empty() {
            let scoped = format!("{pack_id}:{name}");
            return self.sockets.get(&scoped);
        }
        None
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DictRefCount {
    pub manifest_refs: u32,
    pub active_scene_refs: u32,
}

impl DictRefCount {
    pub const fn total(self) -> u32 {
        self.manifest_refs + self.active_scene_refs
    }
}

/// Central host-side streaming reference ledger ensuring zero RAGE streaming-budget leaks
/// across rapid multi-generation hot-reloads (`Gen N` -> `N+1` -> `N+2`).
#[derive(Debug, Default)]
pub struct AnimStreamLedger {
    entries: BTreeMap<AnimDictHash, DictRefCount>,
}

impl AnimStreamLedger {
    pub fn retain_manifest_dict(&mut self, dict: AnimDictHash, out_cmds: &mut Vec<SceneCommand>) {
        let entry = self.entries.entry(dict).or_default();
        let was_zero = entry.total() == 0;
        entry.manifest_refs += 1;
        if was_zero {
            out_cmds.push(SceneCommand::RequestAnimDict { dict });
        }
    }

    pub fn release_manifest_dict(&mut self, dict: AnimDictHash, out_cmds: &mut Vec<SceneCommand>) {
        if let Some(entry) = self.entries.get_mut(&dict) {
            entry.manifest_refs = entry.manifest_refs.saturating_sub(1);
            if entry.total() == 0 {
                self.entries.remove(&dict);
                out_cmds.push(SceneCommand::ReleaseAnimDict { dict });
            }
        }
    }

    pub fn retain_scene_dict(&mut self, dict: AnimDictHash, out_cmds: &mut Vec<SceneCommand>) {
        let entry = self.entries.entry(dict).or_default();
        let was_zero = entry.total() == 0;
        entry.active_scene_refs += 1;
        if was_zero {
            out_cmds.push(SceneCommand::RequestAnimDict { dict });
        }
    }

    pub fn release_scene_dict(&mut self, dict: AnimDictHash, out_cmds: &mut Vec<SceneCommand>) {
        if let Some(entry) = self.entries.get_mut(&dict) {
            entry.active_scene_refs = entry.active_scene_refs.saturating_sub(1);
            if entry.total() == 0 {
                self.entries.remove(&dict);
                out_cmds.push(SceneCommand::ReleaseAnimDict { dict });
            }
        }
    }

    pub fn active_dict_count(&self) -> usize {
        self.entries.len()
    }

    pub fn refcount(&self, dict: AnimDictHash) -> DictRefCount {
        self.entries.get(&dict).copied().unwrap_or_default()
    }
}

/// Maximum number of retired manifest generations retained before older generations are considered expired.
pub const MAX_RETIRED_GENERATIONS: usize = 8;

/// Manages generational hot-reload swaps and refcount diffing against `AnimStreamLedger`.
#[derive(Debug)]
pub struct ManifestManager {
    current: Arc<ManifestSnapshot>,
    retired: Vec<(Arc<ManifestSnapshot>, u64)>,
    pub ledger: AnimStreamLedger,
}

impl ManifestManager {
    pub fn new(initial_packs: &[PackManifest], out_cmds: &mut Vec<SceneCommand>) -> Self {
        let snap = ManifestSnapshot::compile(1, initial_packs);
        let mut ledger = AnimStreamLedger::default();
        for &dict in &snap.required_dicts {
            ledger.retain_manifest_dict(dict, out_cmds);
        }
        Self {
            current: snap,
            retired: Vec::new(),
            ledger,
        }
    }

    pub fn current(&self) -> Arc<ManifestSnapshot> {
        Arc::clone(&self.current)
    }

    pub fn retired_generation_count(&self) -> usize {
        self.retired.len()
    }

    /// Returns `true` if `generation` is older than the allowed retired-generation window.
    pub fn is_generation_expired(&self, generation: u64) -> bool {
        generation
            < self
                .current
                .generation
                .saturating_sub(MAX_RETIRED_GENERATIONS as u64)
    }

    /// Returns retired generations currently still tracked that exceed `MAX_RETIRED_GENERATIONS`.
    pub fn retired_over_limit_generations(&self) -> Vec<u64> {
        self.retired
            .iter()
            .map(|(snap, _)| snap.generation)
            .filter(|&gen| self.is_generation_expired(gen))
            .collect()
    }

    /// Atomically swap to a newly linted generation and diff streaming dict refcounts.
    pub fn swap_packs(&mut self, next_packs: &[PackManifest], out_cmds: &mut Vec<SceneCommand>) -> u64 {
        let next_gen = self.current.generation + 1;
        let next_snap = ManifestSnapshot::compile(next_gen, next_packs);

        // Retain newly added dicts first, then release removed dicts so shared dicts never drop to 0.
        for &dict in next_snap.required_dicts.difference(&self.current.required_dicts) {
            self.ledger.retain_manifest_dict(dict, out_cmds);
        }
        for &dict in self.current.required_dicts.difference(&next_snap.required_dicts) {
            self.ledger.release_manifest_dict(dict, out_cmds);
        }

        let prev = std::mem::replace(&mut self.current, next_snap);
        if Arc::strong_count(&prev) > 1 {
            self.retired.push((prev, next_gen));
        }
        self.gc_retired();
        if self.retired.len() > MAX_RETIRED_GENERATIONS {
            let excess = self.retired.len() - MAX_RETIRED_GENERATIONS;
            self.retired.drain(0..excess);
        }
        next_gen
    }

    /// Drop retired generations once no active scenes pin them (`Arc::strong_count == 1`).
    pub fn gc_retired(&mut self) {
        self.retired.retain(|(snap, _)| Arc::strong_count(snap) > 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::parse_manifest_toml;

    #[test]
    fn snapshot_indexes_namespaced_and_bare_bone_masks_with_later_precedence() {
        let p1 = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.first"
name = "First"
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
  anim_clip = "c"
  bone_mask = "upper"
"#,
        )
        .unwrap();

        let p2 = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.second"
name = "Second"
version = "1.0.0"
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
  bone_mask = "acme.first:upper"
"#,
        )
        .unwrap();

        let snap = ManifestSnapshot::compile(1, &[p1, p2]);
        assert_eq!(snap.bone_masks["acme.first:upper"].bones, vec!["SKEL_Spine1"]);
        assert_eq!(snap.bone_masks["acme.second:upper"].bones, vec!["SKEL_Spine3"]);
        assert_eq!(snap.bone_masks["upper"].bones, vec!["SKEL_Spine3"]);
    }

    #[test]
    fn snapshot_indexes_and_resolves_namespaced_and_bare_contact_profiles() {
        let p1 = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.first"
name = "First"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[contact_profiles.close]
rules = [{ part_a = "pelvis", part_b = "pelvis", mode = "allow_overlap" }]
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
  bone_mask = "full"
"#,
        )
        .unwrap();

        let p2 = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.second"
name = "Second"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[contact_profiles.close]
rules = [{ part_a = "chest", part_b = "chest", mode = "surface_contact", max_depth_mm = 15.0 }]
[[scenes]]
id = "s2"
display_name = "S2"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
contact_profile = "acme.first:close"
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c2"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let snap = ManifestSnapshot::compile(1, &[p1, p2]);
        let r_first = snap.resolve_contact_profile("acme.first", "close").unwrap();
        assert_eq!(r_first.rules[0].part_a, "pelvis");
        let r_second = snap.resolve_contact_profile("acme.second", "close").unwrap();
        assert_eq!(r_second.rules[0].part_a, "chest");
        let r_cross = snap
            .resolve_contact_profile("acme.second", "acme.first:close")
            .unwrap();
        assert_eq!(r_cross.rules[0].part_a, "pelvis");
        assert!(snap.resolve_contact_profile("acme.first", "missing").is_none());
    }

    #[test]
    fn snapshot_indexes_sockets_and_allows_body_mod_override_precedence() {
        let framework = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "my.framework"
name = "Framework"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[sockets.mouth_center]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.09, -0.04]
proxy_part = "head"
[sockets.pelvis_target]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.11, 0.0]
proxy_part = "pelvis"
[[scenes]]
id = "base_scene"
display_name = "Base"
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
  bone_mask = "full"
"#,
        )
        .unwrap();

        let bodymod = parse_manifest_toml(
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
offset_local = [0.0, -0.12, -0.05]
rotation_deg = [5.0, 0.0, 0.0]
proxy_part = "head"
[sockets."my.framework:pelvis_target"]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.16, 0.02]
proxy_part = "pelvis"
"#,
        )
        .unwrap();

        let snap = ManifestSnapshot::compile(1, &[framework, bodymod]);

        // Bare socket overridden by later body-mod pack even when queried from base framework pack_id!
        let mouth_from_fw = snap.resolve_socket("my.framework", "mouth_center").unwrap();
        assert!((mouth_from_fw.offset_local[1] - (-0.12)).abs() < 1e-6);
        assert_eq!(mouth_from_fw.rotation_deg, [5.0, 0.0, 0.0]);

        // Explicitly namespaced socket preserved unless body-mod explicitly overrides `<pack.id>:<name>`.
        let mouth_ns_fw = snap
            .resolve_socket("acme.bodymod", "my.framework:mouth_center")
            .unwrap();
        assert!((mouth_ns_fw.offset_local[1] - (-0.09)).abs() < 1e-6);

        let pelvis_ns_override = snap
            .resolve_socket("acme.bodymod", "my.framework:pelvis_target")
            .unwrap();
        assert!((pelvis_ns_override.offset_local[1] - (-0.16)).abs() < 1e-6);
        assert!(snap.resolve_socket("my.framework", "nonexistent").is_none());
    }
}
