use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use backlot_bridge::{hash_canonical_str, joaat, AnimDictHash, InternedId, SceneCommand};

use crate::manifest::{BoneMaskSpec, PackManifest, PartialOverrideSpec, SceneSpec};

/// Immutable, `Arc`-shared generation of compiled scene definitions.
#[derive(Debug)]
pub struct ManifestSnapshot {
    pub generation: u64,
    /// Global scene hash (`<pack.id>:<scene.id>`) -> SceneSpec
    pub scenes: BTreeMap<InternedId, SceneSpec>,
    /// Global target scene hash (`<pack.id>:<scene.id>`) -> priority-sorted partial overrides.
    pub overrides: BTreeMap<InternedId, Vec<PartialOverrideSpec>>,
    /// Reusable bone masks aggregated from active packs.
    pub bone_masks: BTreeMap<String, BoneMaskSpec>,
    /// All unique animation dictionaries referenced by this generation.
    pub required_dicts: BTreeSet<AnimDictHash>,
}

impl ManifestSnapshot {
    pub fn compile(generation: u64, packs: &[PackManifest]) -> Arc<Self> {
        let mut scenes = BTreeMap::new();
        let mut overrides: BTreeMap<InternedId, Vec<PartialOverrideSpec>> = BTreeMap::new();
        let mut bone_masks = BTreeMap::new();
        let mut required_dicts = BTreeSet::new();

        for pack in packs {
            for (mask_name, mask_spec) in &pack.bone_masks {
                bone_masks.insert(format!("{}:{mask_name}", pack.pack.id), mask_spec.clone());
                bone_masks.insert(mask_name.clone(), mask_spec.clone());
            }
            for scene in &pack.scenes {
                let full_id = format!("{}:{}", pack.pack.id, scene.id);
                let scene_hash = hash_canonical_str(&full_id);
                for node in &scene.nodes {
                    for clip in &node.clips {
                        // Store 32-bit RAGE JOAAT zero-extended into AnimDictHash (u64).
                        let dict_hash = joaat(&clip.anim_dict) as u64;
                        required_dicts.insert(dict_hash);
                    }
                }
                scenes.insert(scene_hash, scene.clone());
            }
            for ov in &pack.overrides {
                let scene_hash = hash_canonical_str(&ov.target_scene);
                for clip in &ov.clip_replacements {
                    let dict_hash = joaat(&clip.anim_dict) as u64;
                    required_dicts.insert(dict_hash);
                }
                overrides.entry(scene_hash).or_default().push(ov.clone());
            }
        }

        for list in overrides.values_mut() {
            list.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
        }

        Arc::new(Self {
            generation,
            scenes,
            overrides,
            bone_masks,
            required_dicts,
        })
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
}
