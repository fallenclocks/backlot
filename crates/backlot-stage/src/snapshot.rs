use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use backlot_bridge::{hash_canonical_str, joaat, AnimDictHash, InternedId, SceneCommand};
use serde::{Deserialize, Serialize};

use crate::{
    affordance::AnchorModelCatalog,
    body_profile::{BodyProfileRegistry, BodyProfileSpec, ResolvedBodyProfile},
    contact_driver::ContactDriverSpec,
    garment::GarmentRegistry,
    manifest::{
        AnimLayerSpec, BoneMaskSpec, ContactProfileSpec, ContentRating, DistributionRuleSpec,
        PackManifest, PartialOverrideSpec, SceneSpec, SocketSpec,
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
    pub(crate) provenance: crate::admission::Provenance,
    pub generation: u64,
    /// Global scene hash (`<pack.id>:<scene.id>`) -> SceneSpec
    pub scenes: BTreeMap<InternedId, SceneSpec>,
    /// Global scene hash (`<pack.id>:<scene.id>`) -> owning `pack.id`
    pub scene_packs: BTreeMap<InternedId, String>,
    /// Pack rating pinned with the winning scene, including across reloads.
    pub scene_pack_ratings: BTreeMap<InternedId, crate::manifest::ContentRating>,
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
    /// Actor-scoped anatomical body profiles aggregated in topological pack order (later packs override `body.id`).
    pub body_profiles: Vec<BodyProfileSpec>,
    /// Semantic prop/furniture anchor model catalog aggregated in topological pack order.
    pub anchor_models: AnchorModelCatalog,
    /// `dependency_pack_id -> name ->` bare socket redeclared by a later pack that depends on
    /// `dependency_pack_id` (body-mod override of a framework socket). Consulted by
    /// [`Self::resolve_socket`] ahead of the scene pack's own socket.
    socket_dependent_overrides: BTreeMap<String, BTreeMap<String, SocketSpec>>,
    /// `pack_id -> name -> spec` view of every `<pack_id>:<name>` key in [`Self::sockets`], so
    /// [`Self::resolve_socket`] (called many times per tick) looks up by `&str` without building
    /// a scoped key string.
    sockets_by_pack: BTreeMap<String, BTreeMap<String, SocketSpec>>,
}

impl ManifestSnapshot {
    pub fn compile(generation: u64, packs: &[PackManifest]) -> Arc<Self> {
        let mut scenes = BTreeMap::new();
        let mut scene_pack_ratings = BTreeMap::new();
        let mut scene_packs = BTreeMap::new();
        let mut scene_full_ids = BTreeMap::new();
        let mut overrides: BTreeMap<InternedId, Vec<PartialOverrideSpec>> = BTreeMap::new();
        let mut bone_masks = BTreeMap::new();
        let mut sockets = BTreeMap::new();
        let mut socket_dependent_overrides: BTreeMap<String, BTreeMap<String, SocketSpec>> =
            BTreeMap::new();
        let mut contact_profiles = BTreeMap::new();
        let mut required_dicts = BTreeSet::new();
        let mut distributions = Vec::new();
        let mut anim_layers = Vec::new();
        let mut contact_drivers: Vec<ContactDriverSpec> = Vec::new();
        let mut spring_bones: Vec<SpringBoneSpec> = Vec::new();
        let mut garments = GarmentRegistry::new();
        let mut body_profiles: Vec<BodyProfileSpec> = Vec::new();
        let mut anchor_models = AnchorModelCatalog::new();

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
                // A body-mod pack that depends on pack `P` and redeclares the bare name overrides
                // it for `P`'s own scenes. Unrelated packs never do.
                if !socket_name.contains(':') {
                    for dep_id in pack.dependencies.keys() {
                        socket_dependent_overrides
                            .entry(dep_id.clone())
                            .or_default()
                            .insert(socket_name.clone(), socket_spec.clone());
                    }
                }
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
                scene_pack_ratings.insert(scene_hash, pack.pack.content_rating);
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
            for bp in &pack.body_profiles {
                if let Some(pos) = body_profiles.iter().position(|p| p.body.id == bp.body.id) {
                    body_profiles[pos] = bp.clone();
                } else {
                    body_profiles.push(bp.clone());
                }
            }
            for am in &pack.anchor_models {
                anchor_models.insert(am.clone());
            }
        }

        // Mirror every scoped `<pack_id>:<name>` key (a pack's own sockets and explicitly
        // qualified overrides alike, last writer already resolved by `sockets`) into the
        // two-level table used by the allocation-free lookup.
        let mut sockets_by_pack: BTreeMap<String, BTreeMap<String, SocketSpec>> = BTreeMap::new();
        for (key, spec) in &sockets {
            if let Some((scope, bare)) = key.split_once(':') {
                sockets_by_pack
                    .entry(scope.to_owned())
                    .or_default()
                    .insert(bare.to_owned(), spec.clone());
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
            provenance: crate::admission::Provenance::compile(packs),
            scenes,
            scene_pack_ratings,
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
            body_profiles,
            anchor_models,
            socket_dependent_overrides,
            sockets_by_pack,
        })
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
            let Some(content_rating) = self.effective_rating(scene_hash) else { continue };
            if let Some(rating) = query.content_rating {
                if content_rating != rating {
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
                content_rating,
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

    /// Resolve a `SocketSpec` for a scene of `pack_id`.
    ///
    /// A name containing `:` resolves exactly as written. A bare `name` resolves, in order, to
    /// a socket redeclared by a pack that depends on `pack_id` (body-mod override), then
    /// `<pack_id>:<name>` (the scene's own pack), and only then to the bare table (last loaded
    /// pack wins) when `pack_id` does not define it. Two unrelated packs declaring the same bare
    /// name therefore never clobber each other's scenes.
    pub fn resolve_socket(&self, pack_id: &str, name: &str) -> Option<&SocketSpec> {
        if !name.contains(':') && !pack_id.is_empty() {
            if let Some(spec) = self
                .socket_dependent_overrides
                .get(pack_id)
                .and_then(|by_name| by_name.get(name))
            {
                return Some(spec);
            }
            if let Some(spec) = self
                .sockets_by_pack
                .get(pack_id)
                .and_then(|by_name| by_name.get(name))
            {
                return Some(spec);
            }
        }
        self.sockets.get(name)
    }

    /// Resolve a `SocketSpec` scoped to a specific actor's [`ResolvedBodyProfile`] first,
    /// falling back to the global pack-level socket table [`Self::resolve_socket`].
    ///
    /// Guarantees two actors with different `body_profile.toml` profiles in the same paired scene
    /// resolve independent socket transforms with zero global clobbering.
    pub fn resolve_socket_for_actor<'a>(
        &'a self,
        pack_id: &str,
        name: &str,
        actor_profile: Option<&'a ResolvedBodyProfile>,
    ) -> Option<&'a SocketSpec> {
        if let Some(profile) = actor_profile {
            if let Some(spec) = profile.resolve_socket(name) {
                return Some(spec);
            }
            if !name.contains(':') && !pack_id.is_empty() {
                let scoped = format!("{pack_id}:{name}");
                if let Some(spec) = profile.resolve_socket(&scoped) {
                    return Some(spec);
                }
            }
        }
        self.resolve_socket(pack_id, name)
    }

    /// Build a [`BodyProfileRegistry`] pre-populated with every author profile compiled in this snapshot.
    pub fn build_body_profile_registry(&self) -> BodyProfileRegistry {
        let mut reg = BodyProfileRegistry::default();
        for bp in &self.body_profiles {
            reg.register_author_profile(bp.clone());
        }
        reg
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DictRefCount {
    pub manifest_refs: u32,
    pub active_scene_refs: u32,
    pub direct_clip_refs: u32,
}

impl DictRefCount {
    pub const fn total(self) -> u32 {
        self.manifest_refs + self.active_scene_refs + self.direct_clip_refs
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

    pub fn retain_direct_clip_dict(
        &mut self,
        dict: AnimDictHash,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let entry = self.entries.entry(dict).or_default();
        let was_zero = entry.total() == 0;
        entry.direct_clip_refs += 1;
        if was_zero {
            out_cmds.push(SceneCommand::RequestAnimDict { dict });
        }
    }

    pub fn release_direct_clip_dict(
        &mut self,
        dict: AnimDictHash,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        if let Some(entry) = self.entries.get_mut(&dict) {
            entry.direct_clip_refs = entry.direct_clip_refs.saturating_sub(1);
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

    /// Snapshot all tracked `(dict_hash, total_refcount, pinned_by_scene_or_direct)` entries.
    pub fn entries_snapshot(&self) -> Vec<(AnimDictHash, u32, bool)> {
        self.entries
            .iter()
            .map(|(&dict, rc)| (dict, rc.total(), rc.active_scene_refs > 0 || rc.direct_clip_refs > 0))
            .collect()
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

    fn pack_with_mouth_entry(id: &str, offset_y: f32, with_socket: bool) -> PackManifest {
        let socket = if with_socket {
            format!(
                "[sockets.mouth_entry]\nparent_bone = \"SKEL_Head\"\noffset_local = [0.0, {offset_y}, -0.04]\nproxy_part = \"head\"\n"
            )
        } else {
            String::new()
        };
        parse_manifest_toml(&format!(
            "schema_version = 1\n[pack]\nid = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\n{socket}"
        ))
        .unwrap()
    }

    #[test]
    fn unrelated_packs_declaring_the_same_socket_each_resolve_their_own() {
        let snap = ManifestSnapshot::compile(
            1,
            &[
                pack_with_mouth_entry("acme.first", -0.09, true),
                pack_with_mouth_entry("acme.second", -0.15, true),
                pack_with_mouth_entry("acme.third", 0.0, false),
            ],
        );
        let y = |pack: &str, name: &str| snap.resolve_socket(pack, name).map(|s| s.offset_local[1]);
        // Each pack's scene sees its own socket even though `acme.second` loaded last.
        assert!((y("acme.first", "mouth_entry").unwrap() - (-0.09)).abs() < 1e-6);
        assert!((y("acme.second", "mouth_entry").unwrap() - (-0.15)).abs() < 1e-6);
        // Qualified names resolve exactly as written, regardless of the asking pack.
        assert!((y("acme.second", "acme.first:mouth_entry").unwrap() - (-0.09)).abs() < 1e-6);
        assert!((y("acme.first", "acme.second:mouth_entry").unwrap() - (-0.15)).abs() < 1e-6);
        assert!(y("acme.first", "acme.third:mouth_entry").is_none());
        // A pack without the socket falls back to the bare table (last loaded pack).
        assert!((y("acme.third", "mouth_entry").unwrap() - (-0.15)).abs() < 1e-6);
        assert!((y("", "mouth_entry").unwrap() - (-0.15)).abs() < 1e-6);
        assert!(y("acme.third", "nonexistent").is_none());
    }
}
