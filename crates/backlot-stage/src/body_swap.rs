//! Shared-base-body NPC component-swap architecture for Tier 1 soft-tissue & corridor meshes.
//!
//! Instead of replacing an entire ped model (which destroys an NPC's head, hair, face features,
//! skin tone, body morphs, and voice), Backlot swaps only the exposed modular body component
//! slots (upper torso, lower body, etc.) to a shared base-body Tier 1 template matched via
//! [`AnatomyIdentityKey`] (`skeleton_sig_hashes` / `base_body_upper_hashes` /
//! `base_body_lower_hashes`).
//!
//! Unique non-modular story NPCs (or blacklisted model hashes) gracefully fall back to Tier 2
//! GPU skinning/deformation (`FallbackTier2GpuDeform { reason: UniqueStoryPedPreserved }`) so
//! bespoke story characters never lose their custom mesh. All swaps capture exact pre-scene
//! [`OriginalSlotSnapshot`]s for deterministic, guaranteed-reversible restoration on scene exit.

use std::collections::BTreeMap;

use backlot_bridge::{AnatomyIdentityKey, EntityHandle};
use serde::{Deserialize, Serialize};

use crate::{
    body_profile::BodyProfileSpec,
    garment::{GarmentSlot, GarmentState},
};

const fn default_true() -> bool {
    true
}

/// Semantic modular body component slot eligible for shared-base-body Tier 1 swapping.
///
/// Engine component indices are NEVER hardcoded here — each game profile / `body_profile.toml`
/// maps these engine-agnostic slots to concrete RAGE 8 (RDR2) or RAGE 9 (GTA VI) component IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodySwapSlot {
    UpperTorso,
    LowerBody,
    UnderTorso,
    UnderLower,
    FullBody,
    Hands,
    Feet,
}

impl BodySwapSlot {
    /// All canonical [`BodySwapSlot`] variants in deterministic order.
    pub const ALL: [Self; 7] = [
        Self::UpperTorso,
        Self::LowerBody,
        Self::UnderTorso,
        Self::UnderLower,
        Self::FullBody,
        Self::Hands,
        Self::Feet,
    ];

    /// Canonical snake_case identifier used in `body_profile.toml` and telemetry.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UpperTorso => "upper_torso",
            Self::LowerBody => "lower_body",
            Self::UnderTorso => "under_torso",
            Self::UnderLower => "under_lower",
            Self::FullBody => "full_body",
            Self::Hands => "hands",
            Self::Feet => "feet",
        }
    }

    /// Parse a canonical name or common alias into a [`BodySwapSlot`].
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "upper_torso" | "upper" | "torso" => Some(Self::UpperTorso),
            "lower_body" | "lower" | "legs" | "pelvis" => Some(Self::LowerBody),
            "under_torso" | "under_top" => Some(Self::UnderTorso),
            "under_lower" | "under_bottom" => Some(Self::UnderLower),
            "full_body" | "full" => Some(Self::FullBody),
            "hands" | "hand" => Some(Self::Hands),
            "feet" | "foot" => Some(Self::Feet),
            _ => None,
        }
    }

    /// Garment slots whose removal or displacement exposes this modular body slot.
    pub const fn garment_slots_exposing(self) -> &'static [GarmentSlot] {
        match self {
            Self::UpperTorso => &[
                GarmentSlot::Outerwear,
                GarmentSlot::Top,
                GarmentSlot::UnderTop,
            ],
            Self::UnderTorso => &[GarmentSlot::UnderTop, GarmentSlot::Top],
            Self::LowerBody => &[GarmentSlot::Bottom, GarmentSlot::UnderBottom],
            Self::UnderLower => &[GarmentSlot::UnderBottom, GarmentSlot::Bottom],
            Self::FullBody => &[
                GarmentSlot::Outerwear,
                GarmentSlot::Top,
                GarmentSlot::UnderTop,
                GarmentSlot::Bottom,
                GarmentSlot::UnderBottom,
            ],
            Self::Hands => &[GarmentSlot::Gloves],
            Self::Feet => &[GarmentSlot::Footwear],
        }
    }
}

/// Policy controlling when a [`BodySwapTemplateSpec`] activates component swaps for an actor.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum BodySwapTrigger {
    /// Swap all configured template slots as soon as the actor enters a scene.
    OnSceneEntry,
    /// Swap only slots whose covering garment layers have been displaced or removed (default).
    #[default]
    OnSlotExposed,
    /// Always apply configured template slots regardless of scene/garment exposure state.
    Always,
}

impl BodySwapTrigger {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OnSceneEntry => "on_scene_entry",
            Self::OnSlotExposed => "on_slot_exposed",
            Self::Always => "always",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "on_scene_entry" | "scene_entry" => Some(Self::OnSceneEntry),
            "on_slot_exposed" | "slot_exposed" => Some(Self::OnSlotExposed),
            "always" => Some(Self::Always),
            _ => None,
        }
    }
}

/// Engine-configured drawable/VFS target for swapping one modular [`BodySwapSlot`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodySwapSlotMapping {
    /// Game-profile-configured engine component/slot index (never hardcoded in stage logic).
    pub component_id: u32,
    /// Target drawable index providing the Tier 1 soft-tissue/corridor mesh for this slot.
    pub drawable_id: i32,
    /// Target texture variation index (defaults to `0`).
    #[serde(default)]
    pub texture_id: i32,
    /// Target palette index (defaults to `0`).
    #[serde(default)]
    pub palette_id: i32,
    /// Optional `backlot-vfs` virtual mount path streaming the Tier 1 drawable asset on demand.
    #[serde(default)]
    pub vfs_virtual_path: Option<String>,
    /// Re-apply the NPC's native skin tone / tint shader parameters onto the swapped component.
    #[serde(default = "default_true")]
    pub preserve_skin_tint: bool,
    /// RDR2 MetaPed drawable asset GUID/hash (`0` when unresolved or GTA VI component index used).
    #[serde(default)]
    pub metaped_drawable_hash: u32,
    /// RDR2 MetaPed albedo `grcTexture` hash (`0` to preserve ped's own skin albedo).
    #[serde(default)]
    pub metaped_albedo_hash: u32,
    /// RDR2 MetaPed normal map hash (`0` to inherit).
    #[serde(default)]
    pub metaped_normal_hash: u32,
    /// RDR2 MetaPed material/roughness map hash (`0` to inherit).
    #[serde(default)]
    pub metaped_material_hash: u32,
    /// RDR2 MetaPed color palette hash paired with tint0..2 (`0` to inherit).
    #[serde(default)]
    pub metaped_palette_hash: u32,
    /// Optional bare-body fallback MetaPed item hash paired with Stage 1 strip so removing trousers
    /// never exposes hollow culled hips/thighs (`0` if native mesh already complete).
    #[serde(default)]
    pub bare_body_fallback_hash: u32,
}

/// Explicit guarantees for which NPC identity traits MUST remain untouched during component swap.
///
/// Every flag defaults to `true` so shared-base-body swaps never erase an NPC's face, hair,
/// voice, morphs, skin tone, or unexposed garments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BodySwapPreservationPolicy {
    #[serde(default = "default_true")]
    pub preserve_head: bool,
    #[serde(default = "default_true")]
    pub preserve_hair: bool,
    #[serde(default = "default_true")]
    pub preserve_face_features: bool,
    #[serde(default = "default_true")]
    pub preserve_skin_tone: bool,
    #[serde(default = "default_true")]
    pub preserve_body_morphs: bool,
    #[serde(default = "default_true")]
    pub preserve_voice: bool,
    #[serde(default = "default_true")]
    pub preserve_unexposed_clothing: bool,
}

impl Default for BodySwapPreservationPolicy {
    fn default() -> Self {
        Self::all_preserved()
    }
}

impl BodySwapPreservationPolicy {
    /// Strict identity-preserving policy with every preservation guarantee enabled.
    pub const fn all_preserved() -> Self {
        Self {
            preserve_head: true,
            preserve_hair: true,
            preserve_face_features: true,
            preserve_skin_tone: true,
            preserve_body_morphs: true,
            preserve_voice: true,
            preserve_unexposed_clothing: true,
        }
    }

    /// Returns `true` when all core NPC identity traits (head, hair, face, skin, morphs, voice)
    /// are preserved.
    pub const fn preserves_core_identity(&self) -> bool {
        self.preserve_head
            && self.preserve_hair
            && self.preserve_face_features
            && self.preserve_skin_tone
            && self.preserve_body_morphs
            && self.preserve_voice
    }
}

/// Declarative `[body_swap]` specification inside `body_profile.toml` enabling one shared
/// Tier 1 modular base-body mesh pack to cover hundreds of modular NPCs via `[match]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BodySwapTemplateSpec {
    /// Stable identifier of this shared base-body swap template (e.g. `"backlot.female-base-t1"`).
    pub template_id: String,
    /// When component swaps activate (`OnSlotExposed` by default).
    #[serde(default)]
    pub trigger: BodySwapTrigger,
    /// Deterministic map from semantic [`BodySwapSlot`] to engine component/drawable target.
    #[serde(default)]
    pub slots: BTreeMap<BodySwapSlot, BodySwapSlotMapping>,
    /// NPC identity preservation guarantees (all `true` by default).
    #[serde(default)]
    pub preservation: BodySwapPreservationPolicy,
    /// When `false` (default), unique non-modular story NPCs keep their bespoke mesh and fall
    /// back cleanly to Tier 2 GPU deformation rather than swapping components.
    #[serde(default)]
    pub allow_unique_story_peds: bool,
    /// When `true` (default), unmatched actors fall back to Tier 2 GPU deformation cleanly.
    #[serde(default = "default_true")]
    pub tier2_fallback_on_unmatched: bool,
    /// Optional explicit blacklist of ped model hashes that must never receive component swaps.
    #[serde(default)]
    pub excluded_ped_model_hashes: Vec<u64>,
}

impl Default for BodySwapTemplateSpec {
    fn default() -> Self {
        Self {
            template_id: String::new(),
            trigger: BodySwapTrigger::OnSlotExposed,
            slots: BTreeMap::new(),
            preservation: BodySwapPreservationPolicy::default(),
            allow_unique_story_peds: false,
            tier2_fallback_on_unmatched: true,
            excluded_ped_model_hashes: Vec::new(),
        }
    }
}

impl BodySwapTemplateSpec {
    /// Returns `true` if `ped_model_hash` is explicitly blacklisted by this template.
    pub fn is_ped_excluded(&self, ped_model_hash: u64) -> bool {
        self.excluded_ped_model_hashes.contains(&ped_model_hash)
    }
}

/// Reason why Tier 1 component swap was skipped in favor of Tier 2 GPU deformation or native mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodySwapFallbackReason {
    /// No loaded `body_profile.toml` matched the actor's [`AnatomyIdentityKey`] with a valid
    /// `[body_swap]` template.
    NoMatchingTemplate,
    /// Actor is a unique non-modular story ped (or explicitly blacklisted) — preserve bespoke mesh
    /// and route soft-tissue/corridor contact through Tier 2 GPU deformation.
    UniqueStoryPedPreserved,
    /// Template trigger is `OnSlotExposed` and none of its configured body slots are exposed yet.
    NoExposedSlots,
    /// Actor's native skeleton/mesh already provides Tier 1 auxiliary soft-tissue/corridor bones.
    AlreadyNativeTier1Body,
}

/// Deterministic decision returned by [`BodySwapPlanner::plan_for_actor`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodySwapDecision {
    /// Apply reversible modular component swaps to upgrade the actor to Tier 1 soft-tissue bones.
    ApplyTier1ComponentSwap {
        template_id: String,
        profile_id: String,
        swaps: Vec<(BodySwapSlot, BodySwapSlotMapping)>,
        preservation: BodySwapPreservationPolicy,
    },
    /// Actor already natively carries Tier 1 auxiliary bones — no component swap required.
    AlreadyTier1Native { profile_id: String },
    /// Keep original mesh untouched and drive soft-tissue/corridor response via Tier 2 GPU deform.
    FallbackTier2GpuDeform { reason: BodySwapFallbackReason },
}

/// Exact pre-scene engine component state captured before a swap so restoration is guaranteed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OriginalSlotSnapshot {
    pub component_id: u32,
    pub drawable_id: i32,
    pub texture_id: i32,
    pub palette_id: i32,
}

/// Active per-actor reversible component-swap ledger managed by [`BodySwapPlanner`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActorBodySwapRecord {
    pub actor: EntityHandle,
    pub template_id: String,
    pub profile_id: String,
    pub preservation: BodySwapPreservationPolicy,
    /// Pre-scene original drawable state per swapped slot (captured once, never overwritten).
    pub original_slots: BTreeMap<BodySwapSlot, OriginalSlotSnapshot>,
    /// Currently active Tier 1 swap mappings per slot.
    pub active_swaps: BTreeMap<BodySwapSlot, BodySwapSlotMapping>,
}

/// Returns `true` when a tracked garment layer still covers the underlying body region.
fn garment_layer_covers(slot: GarmentSlot, state: GarmentState) -> bool {
    match slot {
        GarmentSlot::Outerwear => state == GarmentState::Worn,
        GarmentSlot::Top
        | GarmentSlot::UnderTop
        | GarmentSlot::Bottom
        | GarmentSlot::UnderBottom => matches!(state, GarmentState::Worn | GarmentState::Open),
        GarmentSlot::Gloves
        | GarmentSlot::Footwear
        | GarmentSlot::Hat
        | GarmentSlot::Eyewear
        | GarmentSlot::Mask
        | GarmentSlot::Accessory => state != GarmentState::Removed,
    }
}

/// Determine which [`BodySwapSlot`]s are exposed by an actor's current multi-layer garment states.
///
/// Mirrors Backlot's composite garment coverage invariants:
/// - Removing `Outerwear` while `Top` or `UnderTop` is still `Worn` keeps `UpperTorso` covered.
/// - Removing `Top` while `UnderTop` is still `Worn` keeps `UpperTorso` covered.
/// - Removing `Bottom` while `UnderBottom` is still `Worn` keeps `LowerBody` covered.
/// - `FullBody` is emitted only when BOTH torso (`UpperTorso`) AND lower (`LowerBody`) are exposed.
pub fn exposed_body_slots_from_garments(
    states: &BTreeMap<GarmentSlot, GarmentState>,
) -> Vec<BodySwapSlot> {
    let group_exposed = |group: &[GarmentSlot]| -> bool {
        let mut any_actively_exposed = false;
        let mut any_covering = false;
        for &slot in group {
            if let Some(&st) = states.get(&slot) {
                if matches!(st, GarmentState::Displaced | GarmentState::Removed) {
                    any_actively_exposed = true;
                }
                if garment_layer_covers(slot, st) {
                    any_covering = true;
                }
            }
        }
        any_actively_exposed && !any_covering
    };

    let upper_exposed = group_exposed(&[
        GarmentSlot::Outerwear,
        GarmentSlot::Top,
        GarmentSlot::UnderTop,
    ]);
    let lower_exposed = group_exposed(&[GarmentSlot::Bottom, GarmentSlot::UnderBottom]);

    let under_torso_exposed = upper_exposed
        || (states
            .get(&GarmentSlot::UnderTop)
            .is_some_and(|&st| matches!(st, GarmentState::Displaced | GarmentState::Removed))
            && !states
                .get(&GarmentSlot::Top)
                .is_some_and(|&st| garment_layer_covers(GarmentSlot::Top, st))
            && !states
                .get(&GarmentSlot::Outerwear)
                .is_some_and(|&st| garment_layer_covers(GarmentSlot::Outerwear, st)));

    let under_lower_exposed = lower_exposed
        || (states
            .get(&GarmentSlot::UnderBottom)
            .is_some_and(|&st| matches!(st, GarmentState::Displaced | GarmentState::Removed))
            && !states
                .get(&GarmentSlot::Bottom)
                .is_some_and(|&st| garment_layer_covers(GarmentSlot::Bottom, st)));

    let hands_exposed = states
        .get(&GarmentSlot::Gloves)
        .is_some_and(|&st| matches!(st, GarmentState::Displaced | GarmentState::Removed));
    let feet_exposed = states
        .get(&GarmentSlot::Footwear)
        .is_some_and(|&st| matches!(st, GarmentState::Displaced | GarmentState::Removed));

    let mut out = Vec::new();
    if upper_exposed {
        out.push(BodySwapSlot::UpperTorso);
    }
    if lower_exposed {
        out.push(BodySwapSlot::LowerBody);
    }
    if under_torso_exposed {
        out.push(BodySwapSlot::UnderTorso);
    }
    if under_lower_exposed {
        out.push(BodySwapSlot::UnderLower);
    }
    if upper_exposed && lower_exposed {
        out.push(BodySwapSlot::FullBody);
    }
    if hands_exposed {
        out.push(BodySwapSlot::Hands);
    }
    if feet_exposed {
        out.push(BodySwapSlot::Feet);
    }
    out
}

/// Deterministic planner & reversible state tracker for shared-base-body Tier 1 NPC swaps.
#[derive(Debug, Clone, Default)]
pub struct BodySwapPlanner {
    active_records: BTreeMap<EntityHandle, ActorBodySwapRecord>,
}

impl BodySwapPlanner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_count(&self) -> usize {
        self.active_records.len()
    }

    pub fn is_swapped(&self, actor: EntityHandle) -> bool {
        self.active_records.contains_key(&actor)
    }

    pub fn record_for(&self, actor: EntityHandle) -> Option<&ActorBodySwapRecord> {
        self.active_records.get(&actor)
    }

    /// Evaluate whether `actor` should receive a shared-base-body Tier 1 component swap,
    /// remain on its native Tier 1 body, or fall back gracefully to Tier 2 GPU deformation.
    ///
    /// Matching uses the same deterministic specificity scoring as [`crate::body_profile::BodyProfileMatch`]
    /// (`ped_model_hashes` = +8, `base_body_upper_hashes` = +4, `base_body_lower_hashes` = +4,
    /// `skeleton_sig_hashes` = +2; later entries break ties), so a single shared male/female
    /// `body_profile.toml` matches hundreds of modular NPCs via `skeleton_sig_hashes` or
    /// `base_body_*_hashes` without per-ped boilerplate.
    pub fn plan_for_actor(
        &self,
        actor: EntityHandle,
        anatomy_key: AnatomyIdentityKey,
        is_unique_non_modular: bool,
        exposed_garments: &BTreeMap<GarmentSlot, GarmentState>,
        has_native_aux_bones: bool,
        profiles: &[BodyProfileSpec],
    ) -> BodySwapDecision {
        // Find highest-specificity matching profile overall (for profile_id attribution when native).
        let best_any_profile = Self::find_best_matching_profile(anatomy_key, profiles, false);

        // If the actor's base mesh already natively carries Tier 1 auxiliary bones (and isn't
        // merely carrying bones from an active Backlot swap), no component swap is needed.
        if has_native_aux_bones && !self.is_swapped(actor) {
            let profile_id = best_any_profile
                .map(|p| p.body.id.clone())
                .unwrap_or_else(|| "native_tier1".to_string());
            return BodySwapDecision::AlreadyTier1Native { profile_id };
        }

        // Find highest-specificity matching profile that declares a usable `[body_swap]` template.
        let Some(profile) = Self::find_best_matching_profile(anatomy_key, profiles, true) else {
            return BodySwapDecision::FallbackTier2GpuDeform {
                reason: BodySwapFallbackReason::NoMatchingTemplate,
            };
        };
        let Some(template) = profile.body_swap.as_ref() else {
            return BodySwapDecision::FallbackTier2GpuDeform {
                reason: BodySwapFallbackReason::NoMatchingTemplate,
            };
        };

        if template.slots.is_empty() {
            return BodySwapDecision::FallbackTier2GpuDeform {
                reason: BodySwapFallbackReason::NoMatchingTemplate,
            };
        }

        // Preserve bespoke non-modular story peds and explicitly blacklisted ped hashes.
        if (is_unique_non_modular && !template.allow_unique_story_peds)
            || template.is_ped_excluded(anatomy_key.ped_model_hash)
        {
            return BodySwapDecision::FallbackTier2GpuDeform {
                reason: BodySwapFallbackReason::UniqueStoryPedPreserved,
            };
        }

        let swaps: Vec<(BodySwapSlot, BodySwapSlotMapping)> = match template.trigger {
            BodySwapTrigger::OnSceneEntry | BodySwapTrigger::Always => template
                .slots
                .iter()
                .map(|(&slot, mapping)| (slot, mapping.clone()))
                .collect(),
            BodySwapTrigger::OnSlotExposed => {
                let exposed_slots = exposed_body_slots_from_garments(exposed_garments);
                if exposed_slots.is_empty() {
                    Vec::new()
                } else if template.preservation.preserve_unexposed_clothing {
                    template
                        .slots
                        .iter()
                        .filter(|(slot, _)| exposed_slots.contains(slot))
                        .map(|(&slot, mapping)| (slot, mapping.clone()))
                        .collect()
                } else {
                    template
                        .slots
                        .iter()
                        .map(|(&slot, mapping)| (slot, mapping.clone()))
                        .collect()
                }
            }
        };

        if swaps.is_empty() {
            return BodySwapDecision::FallbackTier2GpuDeform {
                reason: BodySwapFallbackReason::NoExposedSlots,
            };
        }

        BodySwapDecision::ApplyTier1ComponentSwap {
            template_id: template.template_id.clone(),
            profile_id: profile.body.id.clone(),
            swaps,
            preservation: template.preservation,
        }
    }

    /// Filter a [`BodySwapDecision`] to only the `(slot, mapping)` pairs not already active on
    /// `actor`, avoiding redundant native component swap calls on steady-state ticks.
    pub fn pending_swaps(
        &self,
        actor: EntityHandle,
        decision: &BodySwapDecision,
    ) -> Vec<(BodySwapSlot, BodySwapSlotMapping)> {
        let BodySwapDecision::ApplyTier1ComponentSwap { swaps, .. } = decision else {
            return Vec::new();
        };
        let Some(existing) = self.active_records.get(&actor) else {
            return swaps.clone();
        };
        swaps
            .iter()
            .filter(|(slot, mapping)| existing.active_swaps.get(slot) != Some(mapping))
            .cloned()
            .collect()
    }

    /// Record an applied [`BodySwapDecision::ApplyTier1ComponentSwap`] and its pre-scene
    /// `originals` for `actor`.
    ///
    /// Incremental swaps during the same scene (e.g. `UpperTorso` swapped first, then `LowerBody`
    /// swapped later when pants are removed) merge cleanly while NEVER overwriting an already
    /// captured pre-scene [`OriginalSlotSnapshot`].
    pub fn apply_swap_record(
        &mut self,
        actor: EntityHandle,
        decision: &BodySwapDecision,
        originals: BTreeMap<BodySwapSlot, OriginalSlotSnapshot>,
    ) -> Option<&ActorBodySwapRecord> {
        if !actor.is_valid() {
            return None;
        }
        let BodySwapDecision::ApplyTier1ComponentSwap {
            template_id,
            profile_id,
            swaps,
            preservation,
        } = decision
        else {
            return None;
        };
        if swaps.is_empty() {
            return None;
        }

        let record = self
            .active_records
            .entry(actor)
            .or_insert_with(|| ActorBodySwapRecord {
                actor,
                template_id: template_id.clone(),
                profile_id: profile_id.clone(),
                preservation: *preservation,
                original_slots: BTreeMap::new(),
                active_swaps: BTreeMap::new(),
            });

        record.template_id.clone_from(template_id);
        record.profile_id.clone_from(profile_id);
        record.preservation = *preservation;

        for (slot, orig) in originals {
            record.original_slots.entry(slot).or_insert(orig);
        }
        for (slot, mapping) in swaps {
            record.active_swaps.insert(*slot, mapping.clone());
        }

        self.active_records.get(&actor)
    }

    /// Remove `actor`'s active swap record and return the exact ordered pre-scene
    /// `(BodySwapSlot, OriginalSlotSnapshot)` entries to revert cleanly on scene exit.
    pub fn restore_actor(
        &mut self,
        actor: EntityHandle,
    ) -> Option<Vec<(BodySwapSlot, OriginalSlotSnapshot)>> {
        let record = self.active_records.remove(&actor)?;
        Some(record.original_slots.into_iter().collect())
    }

    /// Drain all active swap records in deterministic handle order for full scene teardown.
    pub fn restore_all(&mut self) -> Vec<(EntityHandle, Vec<(BodySwapSlot, OriginalSlotSnapshot)>)> {
        let records = std::mem::take(&mut self.active_records);
        records
            .into_iter()
            .map(|(actor, rec)| (actor, rec.original_slots.into_iter().collect()))
            .collect()
    }

    fn find_best_matching_profile<'a>(
        key: AnatomyIdentityKey,
        profiles: &'a [BodyProfileSpec],
        require_body_swap: bool,
    ) -> Option<&'a BodyProfileSpec> {
        let mut best: Option<(u32, &'a BodyProfileSpec)> = None;
        for spec in profiles {
            if require_body_swap && spec.body_swap.is_none() {
                continue;
            }
            if let Some(score) = spec.matcher.match_specificity(key) {
                if best.is_none_or(|(best_score, _)| score >= best_score) {
                    best = Some((score, spec));
                }
            }
        }
        best.map(|(_, spec)| spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body_profile::{parse_body_profile_toml, BodyProfileMatch, BodyProfileMeta};

    const FEMALE_SKELETON_SIG: u64 = 0xF3A1_0001;
    const MALE_SKELETON_SIG: u64 = 0xB41E_0002;
    const SHARED_FEMALE_UPPER_HASH: u64 = 0xAA01_1001;
    const SHARED_MALE_UPPER_HASH: u64 = 0xBB02_2002;
    const STORY_HERO_HASH: u64 = 0x5708_9999;

    fn sample_shared_profile(
        id: &str,
        template_id: &str,
        skeleton_sig: u64,
        upper_hash: u64,
        trigger: BodySwapTrigger,
        excluded: Vec<u64>,
    ) -> BodyProfileSpec {
        let mut slots = BTreeMap::new();
        slots.insert(
            BodySwapSlot::UpperTorso,
            BodySwapSlotMapping {
                component_id: 3,
                drawable_id: 15,
                texture_id: 0,
                palette_id: 0,
                vfs_virtual_path: Some(format!("backlot/bodies/{template_id}/upper_torso.ydd")),
                preserve_skin_tint: true,
                ..Default::default()
            },
        );
        slots.insert(
            BodySwapSlot::LowerBody,
            BodySwapSlotMapping {
                component_id: 4,
                drawable_id: 15,
                texture_id: 0,
                palette_id: 0,
                vfs_virtual_path: Some(format!("backlot/bodies/{template_id}/lower_body.ydd")),
                preserve_skin_tint: true,
                ..Default::default()
            },
        );

        BodyProfileSpec {
            schema_version: 1,
            body: BodyProfileMeta {
                id: id.to_string(),
                name: format!("Shared Tier 1 ({id})"),
                version: "1.0.0".to_string(),
                description: Some("Shared modular base-body Tier 1 profile".to_string()),
            },
            matcher: BodyProfileMatch {
                ped_model_hashes: Vec::new(),
                base_body_upper_hashes: vec![upper_hash],
                base_body_lower_hashes: Vec::new(),
                skeleton_sig_hashes: vec![skeleton_sig],
            },
            metrics_mm: Default::default(),
            weight_morph: Default::default(),
            aux_bones: BTreeMap::new(),
            sockets: BTreeMap::new(),
            custom_landmarks: BTreeMap::new(),
            soft_tissue_profiles: BTreeMap::new(),
            spring_bones: Vec::new(),
            sdf_overrides: BTreeMap::new(),
            garment_refit: Default::default(),
            material_feedback: None,
            body_swap: Some(BodySwapTemplateSpec {
                template_id: template_id.to_string(),
                trigger,
                slots,
                preservation: BodySwapPreservationPolicy::all_preserved(),
                allow_unique_story_peds: false,
                tier2_fallback_on_unmatched: true,
                excluded_ped_model_hashes: excluded,
            }),
        }
    }

    #[test]
    fn slot_and_trigger_roundtrip_and_garment_mapping() {
        for slot in BodySwapSlot::ALL {
            assert_eq!(BodySwapSlot::from_name(slot.as_str()), Some(slot));
            assert!(!slot.garment_slots_exposing().is_empty());
        }
        assert_eq!(BodySwapSlot::from_name("torso"), Some(BodySwapSlot::UpperTorso));
        assert_eq!(BodySwapSlot::from_name("unknown_slot"), None);

        for trig in [
            BodySwapTrigger::OnSceneEntry,
            BodySwapTrigger::OnSlotExposed,
            BodySwapTrigger::Always,
        ] {
            assert_eq!(BodySwapTrigger::from_name(trig.as_str()), Some(trig));
        }
        assert_eq!(BodySwapTrigger::from_name("invalid"), None);
    }

    #[test]
    fn shared_male_and_female_templates_match_hundreds_of_modular_npcs_preserving_identity() {
        let profiles = vec![
            sample_shared_profile(
                "backlot.shared-female",
                "t1_female_base",
                FEMALE_SKELETON_SIG,
                SHARED_FEMALE_UPPER_HASH,
                BodySwapTrigger::OnSlotExposed,
                vec![STORY_HERO_HASH],
            ),
            sample_shared_profile(
                "backlot.shared-male",
                "t1_male_base",
                MALE_SKELETON_SIG,
                SHARED_MALE_UPPER_HASH,
                BodySwapTrigger::OnSlotExposed,
                vec![],
            ),
        ];

        let planner = BodySwapPlanner::new();
        let mut exposed = BTreeMap::new();
        exposed.insert(GarmentSlot::Top, GarmentState::Removed);

        // Simulate 200 distinct modular NPC ped hashes sharing the female/male base body.
        for idx in 1u32..=200 {
            let is_female = idx % 2 == 0;
            let key = AnatomyIdentityKey {
                ped_model_hash: 0x1000_0000 + u64::from(idx),
                base_body_upper_hash: if is_female {
                    SHARED_FEMALE_UPPER_HASH
                } else {
                    SHARED_MALE_UPPER_HASH
                },
                base_body_lower_hash: 0x9999,
                skeleton_sig_hash: if is_female {
                    FEMALE_SKELETON_SIG
                } else {
                    MALE_SKELETON_SIG
                },
                weight_bucket_q: ((idx % 21) as i8) - 10,
            };
            let decision = planner.plan_for_actor(
                EntityHandle::new(idx, 1),
                key,
                false,
                &exposed,
                false,
                &profiles,
            );
            match decision {
                BodySwapDecision::ApplyTier1ComponentSwap {
                    template_id,
                    swaps,
                    preservation,
                    ..
                } => {
                    assert_eq!(
                        template_id,
                        if is_female {
                            "t1_female_base"
                        } else {
                            "t1_male_base"
                        }
                    );
                    // Only UpperTorso is exposed; LowerBody clothing remains untouched.
                    assert_eq!(swaps.len(), 1);
                    assert_eq!(swaps[0].0, BodySwapSlot::UpperTorso);
                    assert!(swaps[0].1.preserve_skin_tint);
                    assert!(preservation.preserves_core_identity());
                    assert!(preservation.preserve_head);
                    assert!(preservation.preserve_hair);
                    assert!(preservation.preserve_face_features);
                    assert!(preservation.preserve_skin_tone);
                    assert!(preservation.preserve_body_morphs);
                    assert!(preservation.preserve_voice);
                    assert!(preservation.preserve_unexposed_clothing);
                }
                other => panic!("expected ApplyTier1ComponentSwap for modular NPC {idx}, got {other:?}"),
            }
        }
    }

    #[test]
    fn unique_story_ped_and_blacklisted_ped_fall_back_to_tier2_gpu_deform() {
        let profiles = vec![sample_shared_profile(
            "backlot.shared-female",
            "t1_female_base",
            FEMALE_SKELETON_SIG,
            SHARED_FEMALE_UPPER_HASH,
            BodySwapTrigger::OnSceneEntry,
            vec![STORY_HERO_HASH],
        )];
        let planner = BodySwapPlanner::new();
        let empty_garments = BTreeMap::new();

        // 1. Unique non-modular story ped flagged via `is_unique_non_modular = true`.
        let story_key = AnatomyIdentityKey {
            ped_model_hash: 0x7777_0001,
            base_body_upper_hash: SHARED_FEMALE_UPPER_HASH,
            base_body_lower_hash: 0,
            skeleton_sig_hash: FEMALE_SKELETON_SIG,
            weight_bucket_q: 0,
        };
        let decision_unique = planner.plan_for_actor(
            EntityHandle::new(10, 1),
            story_key,
            true,
            &empty_garments,
            false,
            &profiles,
        );
        assert_eq!(
            decision_unique,
            BodySwapDecision::FallbackTier2GpuDeform {
                reason: BodySwapFallbackReason::UniqueStoryPedPreserved
            }
        );

        // 2. Explicitly blacklisted ped model hash even if `is_unique_non_modular = false`.
        let blacklisted_key = AnatomyIdentityKey {
            ped_model_hash: STORY_HERO_HASH,
            ..story_key
        };
        let decision_blacklisted = planner.plan_for_actor(
            EntityHandle::new(11, 1),
            blacklisted_key,
            false,
            &empty_garments,
            false,
            &profiles,
        );
        assert_eq!(
            decision_blacklisted,
            BodySwapDecision::FallbackTier2GpuDeform {
                reason: BodySwapFallbackReason::UniqueStoryPedPreserved
            }
        );

        // 3. Actor with native Tier 1 aux bones needs no swap.
        let decision_native = planner.plan_for_actor(
            EntityHandle::new(12, 1),
            story_key,
            false,
            &empty_garments,
            true,
            &profiles,
        );
        assert_eq!(
            decision_native,
            BodySwapDecision::AlreadyTier1Native {
                profile_id: "backlot.shared-female".to_string()
            }
        );

        // 4. Unmatched skeleton falls back cleanly to Tier 2 GPU deform.
        let unmatched_key = AnatomyIdentityKey {
            ped_model_hash: 0xDEAD_BEEF,
            base_body_upper_hash: 0x1,
            base_body_lower_hash: 0x2,
            skeleton_sig_hash: 0x3,
            weight_bucket_q: 0,
        };
        let decision_unmatched = planner.plan_for_actor(
            EntityHandle::new(13, 1),
            unmatched_key,
            false,
            &empty_garments,
            false,
            &profiles,
        );
        assert_eq!(
            decision_unmatched,
            BodySwapDecision::FallbackTier2GpuDeform {
                reason: BodySwapFallbackReason::NoMatchingTemplate
            }
        );
    }

    #[test]
    fn garment_exposure_triggers_incremental_swaps_and_deterministic_scene_exit_restore() {
        let profiles = vec![sample_shared_profile(
            "backlot.shared-female",
            "t1_female_base",
            FEMALE_SKELETON_SIG,
            SHARED_FEMALE_UPPER_HASH,
            BodySwapTrigger::OnSlotExposed,
            vec![],
        )];
        let actor = EntityHandle::new(42, 3);
        let key = AnatomyIdentityKey {
            ped_model_hash: 0x5555,
            base_body_upper_hash: SHARED_FEMALE_UPPER_HASH,
            base_body_lower_hash: 0x1111,
            skeleton_sig_hash: FEMALE_SKELETON_SIG,
            weight_bucket_q: 0,
        };
        let mut planner = BodySwapPlanner::new();

        // Step 1: Outerwear removed, Top still worn -> torso still covered -> NoExposedSlots.
        let mut garments = BTreeMap::new();
        garments.insert(GarmentSlot::Outerwear, GarmentState::Removed);
        garments.insert(GarmentSlot::Top, GarmentState::Worn);
        garments.insert(GarmentSlot::Bottom, GarmentState::Worn);
        assert_eq!(
            planner.plan_for_actor(actor, key, false, &garments, false, &profiles),
            BodySwapDecision::FallbackTier2GpuDeform {
                reason: BodySwapFallbackReason::NoExposedSlots
            }
        );

        // Step 2: Top removed -> UpperTorso exposed -> swap UpperTorso only.
        garments.insert(GarmentSlot::Top, GarmentState::Removed);
        let d_top = planner.plan_for_actor(actor, key, false, &garments, false, &profiles);
        let mut orig_top = BTreeMap::new();
        orig_top.insert(
            BodySwapSlot::UpperTorso,
            OriginalSlotSnapshot {
                component_id: 3,
                drawable_id: 7,
                texture_id: 2,
                palette_id: 1,
            },
        );
        assert_eq!(planner.pending_swaps(actor, &d_top).len(), 1);
        planner
            .apply_swap_record(actor, &d_top, orig_top)
            .expect("record upper torso swap");
        assert!(planner.is_swapped(actor));
        // Steady-state tick yields zero redundant swaps.
        assert!(planner.pending_swaps(actor, &d_top).is_empty());

        // Step 3: Bottom displaced later in the same scene -> LowerBody also swaps, while
        // original UpperTorso snapshot is strictly preserved even if re-passed with swapped IDs.
        garments.insert(GarmentSlot::Bottom, GarmentState::Displaced);
        let d_both = planner.plan_for_actor(actor, key, false, &garments, false, &profiles);
        let pending = planner.pending_swaps(actor, &d_both);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0, BodySwapSlot::LowerBody);

        let mut orig_step3 = BTreeMap::new();
        // Attempt to overwrite UpperTorso with already-swapped drawable 15 -> must be ignored!
        orig_step3.insert(
            BodySwapSlot::UpperTorso,
            OriginalSlotSnapshot {
                component_id: 3,
                drawable_id: 15,
                texture_id: 0,
                palette_id: 0,
            },
        );
        orig_step3.insert(
            BodySwapSlot::LowerBody,
            OriginalSlotSnapshot {
                component_id: 4,
                drawable_id: 21,
                texture_id: 4,
                palette_id: 0,
            },
        );
        planner
            .apply_swap_record(actor, &d_both, orig_step3)
            .expect("merge lower body swap");

        // Step 4: Scene exit restores BOTH original slots deterministically & clears ledger.
        let restored = planner.restore_actor(actor).expect("restore active actor");
        assert!(!planner.is_swapped(actor));
        assert_eq!(planner.active_count(), 0);
        assert_eq!(
            restored,
            vec![
                (
                    BodySwapSlot::UpperTorso,
                    OriginalSlotSnapshot {
                        component_id: 3,
                        drawable_id: 7,
                        texture_id: 2,
                        palette_id: 1,
                    }
                ),
                (
                    BodySwapSlot::LowerBody,
                    OriginalSlotSnapshot {
                        component_id: 4,
                        drawable_id: 21,
                        texture_id: 4,
                        palette_id: 0,
                    }
                ),
            ]
        );
        assert!(planner.restore_actor(actor).is_none());
    }

    #[test]
    fn toml_parses_body_swap_section_inside_body_profile() {
        let toml_src = r#"
schema_version = 1

[body]
id = "backlot.shared-female-t1"
name = "Shared Female Tier 1"
version = "1.0.0"

[match]
skeleton_sig_hashes = [12345]
base_body_upper_hashes = [54321]

[body_swap]
template_id = "backlot.female-t1-template"
trigger = "on_slot_exposed"
allow_unique_story_peds = false
tier2_fallback_on_unmatched = true
excluded_ped_model_hashes = [99999]

[body_swap.preservation]
preserve_head = true
preserve_hair = true
preserve_face_features = true
preserve_skin_tone = true
preserve_body_morphs = true
preserve_voice = true
preserve_unexposed_clothing = true

[body_swap.slots.upper_torso]
component_id = 3
drawable_id = 15
texture_id = 0
palette_id = 0
vfs_virtual_path = "backlot/bodies/female_t1/uppr_015.ydd"
preserve_skin_tint = true

[body_swap.slots.lower_body]
component_id = 4
drawable_id = 15
texture_id = 0
palette_id = 0
preserve_skin_tint = true
"#;

        let spec = parse_body_profile_toml(toml_src).expect("parse profile with body_swap");
        let swap = spec.body_swap.expect("body_swap present");
        assert_eq!(swap.template_id, "backlot.female-t1-template");
        assert_eq!(swap.trigger, BodySwapTrigger::OnSlotExposed);
        assert!(!swap.allow_unique_story_peds);
        assert!(swap.tier2_fallback_on_unmatched);
        assert_eq!(swap.excluded_ped_model_hashes, vec![99999]);
        assert!(swap.preservation.preserves_core_identity());
        assert_eq!(swap.slots.len(), 2);
        assert_eq!(swap.slots[&BodySwapSlot::UpperTorso].component_id, 3);
        assert_eq!(swap.slots[&BodySwapSlot::LowerBody].drawable_id, 15);
    }

    #[test]
    fn exposed_slots_respect_multi_layer_coverage_and_restore_all_drains_deterministically() {
        // UnderTop Worn keeps UpperTorso & UnderTorso covered even when Top is Removed.
        let mut states = BTreeMap::new();
        states.insert(GarmentSlot::Top, GarmentState::Removed);
        states.insert(GarmentSlot::UnderTop, GarmentState::Worn);
        states.insert(GarmentSlot::Bottom, GarmentState::Removed);
        states.insert(GarmentSlot::UnderBottom, GarmentState::Worn);
        assert!(exposed_body_slots_from_garments(&states).is_empty());

        // Removing both UnderTop & UnderBottom exposes UpperTorso, LowerBody, UnderTorso,
        // UnderLower, and FullBody. Adding Gloves + Footwear removed also exposes Hands & Feet.
        states.insert(GarmentSlot::UnderTop, GarmentState::Removed);
        states.insert(GarmentSlot::UnderBottom, GarmentState::Displaced);
        states.insert(GarmentSlot::Gloves, GarmentState::Removed);
        states.insert(GarmentSlot::Footwear, GarmentState::Removed);
        let exposed = exposed_body_slots_from_garments(&states);
        assert!(exposed.contains(&BodySwapSlot::UpperTorso));
        assert!(exposed.contains(&BodySwapSlot::LowerBody));
        assert!(exposed.contains(&BodySwapSlot::UnderTorso));
        assert!(exposed.contains(&BodySwapSlot::UnderLower));
        assert!(exposed.contains(&BodySwapSlot::FullBody));
        assert!(exposed.contains(&BodySwapSlot::Hands));
        assert!(exposed.contains(&BodySwapSlot::Feet));

        // Verify restore_all drains multiple actors cleanly in handle order.
        let profiles = vec![sample_shared_profile(
            "backlot.shared-male",
            "t1_male_base",
            MALE_SKELETON_SIG,
            SHARED_MALE_UPPER_HASH,
            BodySwapTrigger::Always,
            vec![],
        )];
        let key = AnatomyIdentityKey {
            ped_model_hash: 0x3333,
            base_body_upper_hash: SHARED_MALE_UPPER_HASH,
            base_body_lower_hash: 0,
            skeleton_sig_hash: MALE_SKELETON_SIG,
            weight_bucket_q: 0,
        };
        let mut planner = BodySwapPlanner::new();
        let a1 = EntityHandle::new(100, 1);
        let a2 = EntityHandle::new(200, 1);
        let empty = BTreeMap::new();
        let d1 = planner.plan_for_actor(a1, key, false, &empty, false, &profiles);
        let d2 = planner.plan_for_actor(a2, key, false, &empty, false, &profiles);
        let mut o1 = BTreeMap::new();
        o1.insert(
            BodySwapSlot::UpperTorso,
            OriginalSlotSnapshot {
                component_id: 3,
                drawable_id: 1,
                texture_id: 0,
                palette_id: 0,
            },
        );
        let mut o2 = BTreeMap::new();
        o2.insert(
            BodySwapSlot::LowerBody,
            OriginalSlotSnapshot {
                component_id: 4,
                drawable_id: 2,
                texture_id: 1,
                palette_id: 0,
            },
        );
        planner.apply_swap_record(a1, &d1, o1);
        planner.apply_swap_record(a2, &d2, o2);
        assert_eq!(planner.active_count(), 2);

        let drained = planner.restore_all();
        assert_eq!(planner.active_count(), 0);
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].0, a1);
        assert_eq!(drained[1].0, a2);
    }
}
