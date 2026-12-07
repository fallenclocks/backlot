use std::collections::BTreeMap;

use backlot_bridge::{GarmentActionKind, GarmentSlotId, SkeletonMetrics, WearableFlags};
use serde::{Deserialize, Serialize};

use crate::{
    body_profile::GarmentRefitMode,
    manifest::{SocketKind, SocketSpec},
};

/// Semantic clothing/wearable slot on a humanoid actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GarmentSlot {
    Hat,
    Eyewear,
    Mask,
    Outerwear,
    Top,
    UnderTop,
    Bottom,
    UnderBottom,
    Footwear,
    Gloves,
    Accessory,
}

impl GarmentSlot {
    /// The bridge-level slot this stage slot stands for. Its numeric id and name are defined
    /// once, in [`GarmentSlotId`]; everything below derives from it.
    pub const fn canonical(self) -> GarmentSlotId {
        match self {
            Self::Hat => GarmentSlotId::Hat,
            Self::Eyewear => GarmentSlotId::Eyewear,
            Self::Mask => GarmentSlotId::Mask,
            Self::Outerwear => GarmentSlotId::Outerwear,
            Self::Top => GarmentSlotId::Top,
            Self::UnderTop => GarmentSlotId::UnderTop,
            Self::Bottom => GarmentSlotId::Bottom,
            Self::UnderBottom => GarmentSlotId::UnderBottom,
            Self::Footwear => GarmentSlotId::Footwear,
            Self::Gloves => GarmentSlotId::Gloves,
            Self::Accessory => GarmentSlotId::Accessory,
        }
    }

    pub const fn from_canonical(id: GarmentSlotId) -> Self {
        match id {
            GarmentSlotId::Hat => Self::Hat,
            GarmentSlotId::Eyewear => Self::Eyewear,
            GarmentSlotId::Mask => Self::Mask,
            GarmentSlotId::Outerwear => Self::Outerwear,
            GarmentSlotId::Top => Self::Top,
            GarmentSlotId::UnderTop => Self::UnderTop,
            GarmentSlotId::Bottom => Self::Bottom,
            GarmentSlotId::UnderBottom => Self::UnderBottom,
            GarmentSlotId::Footwear => Self::Footwear,
            GarmentSlotId::Gloves => Self::Gloves,
            GarmentSlotId::Accessory => Self::Accessory,
        }
    }

    pub const fn as_str(self) -> &'static str {
        self.canonical().as_str()
    }

    pub fn from_name(name: &str) -> Option<Self> {
        GarmentSlotId::from_name(name).map(Self::from_canonical)
    }

    pub const fn as_u8(self) -> u8 {
        self.canonical().as_u8()
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match GarmentSlotId::from_u8(v) {
            Some(id) => Some(Self::from_canonical(id)),
            None => None,
        }
    }
}

impl From<GarmentSlot> for GarmentSlotId {
    fn from(slot: GarmentSlot) -> Self {
        slot.canonical()
    }
}

impl From<GarmentSlotId> for GarmentSlot {
    fn from(id: GarmentSlotId) -> Self {
        Self::from_canonical(id)
    }
}

/// Semantic state of an equipped garment slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GarmentState {
    Worn,
    Open,
    Displaced,
    Removed,
}

impl GarmentState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Worn => "worn",
            Self::Open => "open",
            Self::Displaced => "displaced",
            Self::Removed => "removed",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "worn" => Some(Self::Worn),
            "open" => Some(Self::Open),
            "displaced" => Some(Self::Displaced),
            "removed" => Some(Self::Removed),
            _ => None,
        }
    }

    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Worn => 0,
            Self::Open => 1,
            Self::Displaced => 2,
            Self::Removed => 3,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Worn),
            1 => Some(Self::Open),
            2 => Some(Self::Displaced),
            3 => Some(Self::Removed),
            _ => None,
        }
    }
}

/// Drawable/texture target, engine-agnostic action, refit mode, and physical thickness for a non-worn garment state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GarmentVariantSpec {
    #[serde(default)]
    pub drawable_id: i32,
    #[serde(default)]
    pub texture_id: i32,
    #[serde(default)]
    pub thickness_mm: f32,
    #[serde(default)]
    pub exposes_flags: Vec<String>,
    #[serde(default)]
    pub action: Option<GarmentActionKind>,
    #[serde(default)]
    pub refit_mode: Option<GarmentRefitMode>,
}

impl GarmentVariantSpec {
    /// Resolve the concrete [`GarmentActionKind`] for this variant, falling back to a
    /// backward-compatible `ComponentSwap` derived from `(drawable_id, texture_id)`.
    pub fn effective_action(&self, target_state: GarmentState) -> GarmentActionKind {
        self.action.unwrap_or(GarmentActionKind::ComponentSwap {
            item_hash: 0,
            drawable_id: self.drawable_id,
            texture_id: self.texture_id,
            drop_as_prop: target_state == GarmentState::Removed,
        })
    }
}

/// Declarative rule mapping a worn garment drawable to its `open`, `displaced`, and `removed` variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GarmentRuleSpec {
    #[serde(default)]
    pub model_hash: Option<u64>,
    pub slot: GarmentSlot,
    pub worn_drawable_id: i32,
    #[serde(default)]
    pub worn_thickness_mm: f32,
    #[serde(default)]
    pub worn_action: Option<GarmentActionKind>,
    #[serde(default)]
    pub worn_refit_mode: Option<GarmentRefitMode>,
    #[serde(default)]
    pub open: Option<GarmentVariantSpec>,
    #[serde(default)]
    pub displaced: Option<GarmentVariantSpec>,
    #[serde(default)]
    pub removed: Option<GarmentVariantSpec>,
}

impl GarmentRuleSpec {
    /// Resolve the concrete [`GarmentActionKind`] when transitioning to `Worn`.
    pub fn effective_worn_action(&self, texture_id: i32) -> GarmentActionKind {
        self.worn_action
            .unwrap_or(GarmentActionKind::ComponentSwap {
                item_hash: 0,
                drawable_id: self.worn_drawable_id,
                texture_id,
                drop_as_prop: false,
            })
    }
}

/// Canonical `WearableFlags` managed by composite garment evaluation.
pub const MANAGED_GARMENT_WEARABLE_FLAGS: [WearableFlags; 8] = [
    WearableFlags::HAT,
    WearableFlags::GLASSES,
    WearableFlags::MASK,
    WearableFlags::JACKET,
    WearableFlags::GLOVES,
    WearableFlags::EXPOSED_TORSO,
    WearableFlags::EXPOSED_LOWER,
    WearableFlags::UNIFORM,
];

/// Compiled deterministic registry of garment state transition rules.
#[derive(Debug, Clone, Default)]
pub struct GarmentRegistry {
    rules: BTreeMap<(Option<u64>, GarmentSlot, i32), GarmentRuleSpec>,
}

impl GarmentRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, rule: GarmentRuleSpec) {
        self.rules
            .insert((rule.model_hash, rule.slot, rule.worn_drawable_id), rule);
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Look up the rule matching `(model_hash, slot, worn_drawable_id)`, checking an exact
    /// `model_hash` first and falling back to a `None` wildcard rule.
    pub fn get_rule(
        &self,
        model_hash: Option<u64>,
        slot: GarmentSlot,
        worn_drawable_id: i32,
    ) -> Option<&GarmentRuleSpec> {
        if let Some(hash) = model_hash {
            if let Some(rule) = self.rules.get(&(Some(hash), slot, worn_drawable_id)) {
                return Some(rule);
            }
        }
        self.rules.get(&(None, slot, worn_drawable_id))
    }

    /// Look up the target [`GarmentVariantSpec`] for a given `target_state`.
    /// Checks exact `model_hash` first, falling back to `None` wildcard.
    pub fn lookup(
        &self,
        model_hash: Option<u64>,
        slot: GarmentSlot,
        worn_drawable_id: i32,
        target_state: GarmentState,
    ) -> Option<&GarmentVariantSpec> {
        let rule = self.get_rule(model_hash, slot, worn_drawable_id)?;
        Self::variant_for_rule(rule, target_state)
    }

    /// Look up the first matching [`GarmentVariantSpec`] for `(model_hash, slot, target_state)`
    /// across all worn drawable rules when the caller does not know the actor's active drawable ID.
    /// Checks exact `model_hash` rules first, then `None` wildcard rules.
    pub fn lookup_any_for_slot(
        &self,
        model_hash: Option<u64>,
        slot: GarmentSlot,
        target_state: GarmentState,
    ) -> Option<&GarmentVariantSpec> {
        if target_state == GarmentState::Worn {
            return None;
        }
        if let Some(hash) = model_hash {
            if let Some(found) = self
                .rules
                .iter()
                .filter(|((mh, s, _), _)| *mh == Some(hash) && *s == slot)
                .find_map(|(_, rule)| Self::variant_for_rule(rule, target_state))
            {
                return Some(found);
            }
        }
        self.rules
            .iter()
            .filter(|((mh, s, _), _)| mh.is_none() && *s == slot)
            .find_map(|(_, rule)| Self::variant_for_rule(rule, target_state))
    }

    /// Look up the first rule matching `(model_hash, slot)` when the actor's active drawable ID
    /// is unknown. Checks exact `model_hash` first, falling back to `None` wildcard.
    pub fn get_any_rule_for_slot(
        &self,
        model_hash: Option<u64>,
        slot: GarmentSlot,
    ) -> Option<&GarmentRuleSpec> {
        if let Some(hash) = model_hash {
            if let Some(found) = self
                .rules
                .iter()
                .find_map(|((mh, s, _), rule)| (*mh == Some(hash) && *s == slot).then_some(rule))
            {
                return Some(found);
            }
        }
        self.rules
            .iter()
            .find_map(|((mh, s, _), rule)| (mh.is_none() && *s == slot).then_some(rule))
    }

    fn variant_for_rule(
        rule: &GarmentRuleSpec,
        target_state: GarmentState,
    ) -> Option<&GarmentVariantSpec> {
        match target_state {
            GarmentState::Worn => None,
            GarmentState::Open => rule.open.as_ref(),
            GarmentState::Displaced => rule.displaced.as_ref(),
            GarmentState::Removed => rule.removed.as_ref(),
        }
    }

    /// Evaluate composite multi-slot [`WearableFlags`] across all currently tracked garment slots.
    ///
    /// Multi-slot coverage invariants:
    /// - `EXPOSED_TORSO` is set ONLY when at least one torso slot (`Outerwear`, `Top`, `UnderTop`)
    ///   is tracked AND every tracked torso slot currently exposes the torso (e.g. `Outerwear`
    ///   opened/removed while `Top` is still `Worn` keeps `EXPOSED_TORSO` clear!).
    /// - `EXPOSED_LOWER` is set ONLY when at least one lower slot (`Bottom`, `UnderBottom`)
    ///   is tracked AND every tracked lower slot exposes the lower body.
    /// - Variant `exposes_flags` are only applied when the slot's current state is NOT `Worn`,
    ///   so returning a slot to `Worn` cleanly clears any previously set `exposes_flags`.
    pub fn compute_composite_wearable_flags(
        states: &BTreeMap<GarmentSlot, (GarmentState, f32)>,
        variants: &BTreeMap<GarmentSlot, &GarmentVariantSpec>,
    ) -> WearableFlags {
        let mut flags = WearableFlags::empty();

        if let Some(&(st, _)) = states.get(&GarmentSlot::Hat) {
            if st != GarmentState::Removed {
                flags |= WearableFlags::HAT;
            }
        }
        if let Some(&(st, _)) = states.get(&GarmentSlot::Eyewear) {
            if st != GarmentState::Removed {
                flags |= WearableFlags::GLASSES;
            }
        }
        if let Some(&(st, _)) = states.get(&GarmentSlot::Mask) {
            if st != GarmentState::Removed {
                flags |= WearableFlags::MASK;
            }
        }
        if let Some(&(st, _)) = states.get(&GarmentSlot::Outerwear) {
            if matches!(st, GarmentState::Worn | GarmentState::Open) {
                flags |= WearableFlags::JACKET;
            }
        }
        if let Some(&(st, _)) = states.get(&GarmentSlot::Gloves) {
            if st != GarmentState::Removed {
                flags |= WearableFlags::GLOVES;
            }
        }

        let variant_exposes = |slot: GarmentSlot, state: GarmentState, target: WearableFlags| -> bool {
            if state == GarmentState::Worn {
                return false;
            }
            variants.get(&slot).is_some_and(|var| {
                var.exposes_flags
                    .iter()
                    .any(|f| WearableFlags::from_canonical_name(f) == Some(target))
            })
        };

        // Multi-slot torso coverage across Outerwear + Top + UnderTop.
        let mut any_torso_tracked = false;
        let mut any_torso_covering = false;
        for slot in [GarmentSlot::Outerwear, GarmentSlot::Top, GarmentSlot::UnderTop] {
            if let Some(&(st, _)) = states.get(&slot) {
                any_torso_tracked = true;
                let explicitly_exposed = variant_exposes(slot, st, WearableFlags::EXPOSED_TORSO);
                let covers = match slot {
                    // Outerwear covers the torso when Worn (Open jacket exposes underlying layers).
                    GarmentSlot::Outerwear => st == GarmentState::Worn && !explicitly_exposed,
                    GarmentSlot::Top | GarmentSlot::UnderTop => {
                        matches!(st, GarmentState::Worn | GarmentState::Open) && !explicitly_exposed
                    }
                    _ => false,
                };
                if covers {
                    any_torso_covering = true;
                }
            }
        }
        if any_torso_tracked && !any_torso_covering {
            flags |= WearableFlags::EXPOSED_TORSO;
        }

        // Multi-slot lower coverage across Bottom + UnderBottom.
        let mut any_lower_tracked = false;
        let mut any_lower_covering = false;
        for slot in [GarmentSlot::Bottom, GarmentSlot::UnderBottom] {
            if let Some(&(st, _)) = states.get(&slot) {
                any_lower_tracked = true;
                let explicitly_exposed = variant_exposes(slot, st, WearableFlags::EXPOSED_LOWER);
                let covers =
                    matches!(st, GarmentState::Worn | GarmentState::Open) && !explicitly_exposed;
                if covers {
                    any_lower_covering = true;
                }
            }
        }
        if any_lower_tracked && !any_lower_covering {
            flags |= WearableFlags::EXPOSED_LOWER;
        }

        // Apply non-coverage explicit `exposes_flags` from active non-Worn variants only.
        for (&slot, &(st, _)) in states {
            if st == GarmentState::Worn {
                continue;
            }
            if let Some(var) = variants.get(&slot) {
                for flag_name in &var.exposes_flags {
                    if let Some(flag) = WearableFlags::from_canonical_name(flag_name) {
                        if flag != WearableFlags::EXPOSED_TORSO
                            && flag != WearableFlags::EXPOSED_LOWER
                        {
                            flags |= flag;
                        }
                    }
                }
            }
        }

        flags
    }

    /// Compute `(WearableFlags, equipped)` transitions between `prev` and `next` composite masks
    /// across all managed garment wearable bits (cleanly clearing flags returning to `false`).
    pub fn diff_composite_wearable_flags(
        prev: WearableFlags,
        next: WearableFlags,
    ) -> Vec<(WearableFlags, bool)> {
        let mut out = Vec::new();
        for flag in MANAGED_GARMENT_WEARABLE_FLAGS {
            let was = prev.contains(flag);
            let now = next.contains(flag);
            if was != now {
                out.push((flag, now));
            }
        }
        out
    }

    /// Combine active per-slot [`GarmentRefitMode`]s with precedence
    /// `RigidArmor > Compressed > Squished > Natural`.
    pub fn effective_refit_mode(
        modes: &BTreeMap<GarmentSlot, GarmentRefitMode>,
    ) -> GarmentRefitMode {
        let mut best = GarmentRefitMode::Natural;
        let rank = |m: GarmentRefitMode| -> u8 {
            match m {
                GarmentRefitMode::Natural => 0,
                GarmentRefitMode::Squished => 1,
                GarmentRefitMode::Compressed => 2,
                GarmentRefitMode::RigidArmor => 3,
            }
        };
        for &m in modes.values() {
            if rank(m) > rank(best) {
                best = m;
            }
        }
        best
    }

    /// Sum active garment thickness in millimeters for a canonical body-proxy part.
    pub fn active_thickness_mm_for_part(
        states: &BTreeMap<GarmentSlot, (GarmentState, f32)>,
        body_part: &str,
    ) -> f32 {
        let slots: &[GarmentSlot] = match body_part {
            "chest" | "l_breast" | "r_breast" | "belly" | "l_upper_arm" | "r_upper_arm"
            | "l_forearm" | "r_forearm" => {
                &[GarmentSlot::Outerwear, GarmentSlot::Top, GarmentSlot::UnderTop]
            }
            "pelvis" | "l_glute" | "r_glute" | "l_thigh" | "r_thigh" | "l_calf" | "r_calf" => {
                &[GarmentSlot::Bottom, GarmentSlot::UnderBottom]
            }
            "l_foot" | "r_foot" => &[GarmentSlot::Footwear],
            "l_hand" | "r_hand" => &[GarmentSlot::Gloves],
            "head" | "neck" => &[GarmentSlot::Hat, GarmentSlot::Eyewear, GarmentSlot::Mask],
            _ => &[],
        };

        let mut total = 0.0f32;
        for slot in slots {
            if let Some((state, thickness_mm)) = states.get(slot) {
                if *state != GarmentState::Removed && thickness_mm.is_finite() && *thickness_mm > 0.0
                {
                    total += *thickness_mm;
                }
            }
        }
        total
    }

    /// Compute [`WearableFlags`] changes (`(flag, enabled)`) for a slot transitioning to `state`.
    /// Combines sensible slot defaults with any explicit `exposes_flags` on `variant`.
    pub fn compute_wearable_flags_delta(
        slot: GarmentSlot,
        state: GarmentState,
        variant: Option<&GarmentVariantSpec>,
    ) -> Vec<(WearableFlags, bool)> {
        let mut deltas: BTreeMap<u32, bool> = BTreeMap::new();
        let active = state != GarmentState::Removed;

        match slot {
            GarmentSlot::Hat => {
                deltas.insert(WearableFlags::HAT.bits(), active);
            }
            GarmentSlot::Eyewear => {
                deltas.insert(WearableFlags::GLASSES.bits(), active);
            }
            GarmentSlot::Mask => {
                deltas.insert(WearableFlags::MASK.bits(), active);
            }
            GarmentSlot::Outerwear => {
                let jacket_on = matches!(state, GarmentState::Worn | GarmentState::Open);
                deltas.insert(WearableFlags::JACKET.bits(), jacket_on);
            }
            GarmentSlot::Gloves => {
                deltas.insert(WearableFlags::GLOVES.bits(), active);
            }
            GarmentSlot::Top => {
                let exposed = matches!(state, GarmentState::Displaced | GarmentState::Removed);
                deltas.insert(WearableFlags::EXPOSED_TORSO.bits(), exposed);
            }
            GarmentSlot::Bottom => {
                let exposed = matches!(state, GarmentState::Displaced | GarmentState::Removed);
                deltas.insert(WearableFlags::EXPOSED_LOWER.bits(), exposed);
            }
            GarmentSlot::UnderTop
            | GarmentSlot::UnderBottom
            | GarmentSlot::Footwear
            | GarmentSlot::Accessory => {}
        }

        if let Some(var) = variant {
            for flag_name in &var.exposes_flags {
                if let Some(flag) = WearableFlags::from_canonical_name(flag_name) {
                    deltas.insert(flag.bits(), true);
                }
            }
        }

        deltas
            .into_iter()
            .map(|(bits, enabled)| (WearableFlags::from_bits_retain(bits), enabled))
            .collect()
    }
}

/// Construct a standard garment-interaction [`SocketSpec`] scaled to `skel` and `garment_thickness_mm`.
pub fn standard_garment_socket(
    name: &str,
    skel: SkeletonMetrics,
    garment_thickness_mm: f32,
) -> Option<SocketSpec> {
    let t_m = if garment_thickness_mm.is_finite() {
        garment_thickness_mm.max(0.0) / 1000.0
    } else {
        0.0
    };
    let chest_half_m = (skel.chest_depth_mm as f32 / 2000.0).max(0.06);
    let belly_half_m = (skel.belly_depth_mm as f32 / 2000.0).max(0.06);
    let pelvis_half_m = (skel.pelvis_depth_mm as f32 / 2000.0).max(0.06);

    let make_point = |parent_bone: &str, offset_local: [f32; 3], proxy_part: &str| SocketSpec {
        parent_bone: parent_bone.to_string(),
        offset_local,
        proxy_part: Some(proxy_part.to_string()),
        kind: SocketKind::Point,
        ..SocketSpec::default()
    };

    match name {
        "garment:collar" => Some(make_point(
            "SKEL_Neck_1",
            [0.0, -(chest_half_m * 0.75 + t_m), 0.0],
            "chest",
        )),
        "garment:zipper" => Some(make_point(
            "SKEL_Spine2",
            [0.0, -(chest_half_m + t_m), 0.0],
            "chest",
        )),
        "garment:waistband_front" => Some(make_point(
            "SKEL_Pelvis",
            [0.0, -(pelvis_half_m + t_m), 0.04],
            "pelvis",
        )),
        "garment:waistband_back" => Some(make_point(
            "SKEL_Pelvis",
            [0.0, pelvis_half_m + t_m, 0.04],
            "pelvis",
        )),
        "garment:hem" => Some(make_point(
            "SKEL_Spine0",
            [0.0, -(belly_half_m + t_m), -0.04],
            "belly",
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_and_state_roundtrip() {
        for v in 0..=10 {
            let slot = GarmentSlot::from_u8(v).expect("valid slot");
            assert_eq!(slot.as_u8(), v);
            assert_eq!(GarmentSlot::from_name(slot.as_str()), Some(slot));
        }
        assert_eq!(GarmentSlot::from_u8(11), None);

        // The stage enum and the bridge's canonical slot agree on every id, name and variant.
        for id in GarmentSlotId::ALL {
            let slot = GarmentSlot::from(id);
            assert_eq!(GarmentSlotId::from(slot), id);
            assert_eq!(slot.as_u8(), id.as_u8());
            assert_eq!(slot.as_str(), id.as_str());
            assert_eq!(
                serde_json::to_string(&slot).unwrap(),
                serde_json::to_string(&id).unwrap()
            );
        }

        for v in 0..=3 {
            let state = GarmentState::from_u8(v).expect("valid state");
            assert_eq!(state.as_u8(), v);
            assert_eq!(GarmentState::from_name(state.as_str()), Some(state));
        }
        assert_eq!(GarmentState::from_u8(4), None);
    }

    #[test]
    fn registry_lookup_prefers_exact_model_hash_then_wildcard() {
        let mut reg = GarmentRegistry::new();
        reg.insert(GarmentRuleSpec {
            model_hash: None,
            slot: GarmentSlot::Outerwear,
            worn_drawable_id: 12,
            worn_thickness_mm: 15.0,
            worn_action: None,
            worn_refit_mode: Some(GarmentRefitMode::Compressed),
            open: Some(GarmentVariantSpec {
                drawable_id: 13,
                texture_id: 0,
                thickness_mm: 10.0,
                exposes_flags: vec![],
                action: None,
                refit_mode: Some(GarmentRefitMode::Natural),
            }),
            displaced: None,
            removed: None,
        });
        reg.insert(GarmentRuleSpec {
            model_hash: Some(0xDEAD_BEEF),
            slot: GarmentSlot::Outerwear,
            worn_drawable_id: 12,
            worn_thickness_mm: 18.0,
            worn_action: None,
            worn_refit_mode: None,
            open: Some(GarmentVariantSpec {
                drawable_id: 23,
                texture_id: 1,
                thickness_mm: 12.0,
                exposes_flags: vec!["exposed_torso".into()],
                action: Some(GarmentActionKind::WearableState {
                    state_hash: 0x1234_5678,
                }),
                refit_mode: Some(GarmentRefitMode::Squished),
            }),
            displaced: None,
            removed: None,
        });

        let exact = reg
            .lookup(Some(0xDEAD_BEEF), GarmentSlot::Outerwear, 12, GarmentState::Open)
            .expect("exact match");
        assert_eq!(exact.drawable_id, 23);
        assert_eq!(
            exact.effective_action(GarmentState::Open),
            GarmentActionKind::WearableState {
                state_hash: 0x1234_5678
            }
        );

        let fallback = reg
            .lookup(Some(0x1234), GarmentSlot::Outerwear, 12, GarmentState::Open)
            .expect("wildcard fallback");
        assert_eq!(fallback.drawable_id, 13);
        assert!(matches!(
            fallback.effective_action(GarmentState::Open),
            GarmentActionKind::ComponentSwap { drawable_id: 13, .. }
        ));

        assert!(reg
            .lookup(Some(0xDEAD_BEEF), GarmentSlot::Outerwear, 12, GarmentState::Worn)
            .is_none());
    }

    #[test]
    fn composite_wearable_flags_requires_all_torso_slots_exposed_and_clears_on_worn() {
        let open_var = GarmentVariantSpec {
            drawable_id: 13,
            texture_id: 0,
            thickness_mm: 4.0,
            exposes_flags: vec!["exposed_torso".into(), "uniform".into()],
            action: None,
            refit_mode: None,
        };

        // 1. Outerwear removed, Top still Worn -> EXPOSED_TORSO must remain CLEAR!
        let mut states = BTreeMap::new();
        states.insert(GarmentSlot::Outerwear, (GarmentState::Removed, 0.0));
        states.insert(GarmentSlot::Top, (GarmentState::Worn, 4.0));
        states.insert(GarmentSlot::UnderTop, (GarmentState::Worn, 2.0));
        let mut variants: BTreeMap<GarmentSlot, &GarmentVariantSpec> = BTreeMap::new();
        variants.insert(GarmentSlot::Outerwear, &open_var);

        let f1 = GarmentRegistry::compute_composite_wearable_flags(&states, &variants);
        assert!(!f1.contains(WearableFlags::EXPOSED_TORSO));
        assert!(!f1.contains(WearableFlags::JACKET));

        // 2. Top removed, UnderTop still Worn -> EXPOSED_TORSO still CLEAR!
        states.insert(GarmentSlot::Top, (GarmentState::Removed, 0.0));
        let f2 = GarmentRegistry::compute_composite_wearable_flags(&states, &variants);
        assert!(!f2.contains(WearableFlags::EXPOSED_TORSO));

        // 3. UnderTop also Displaced -> now Outerwear + Top + UnderTop all expose -> EXPOSED_TORSO SET!
        states.insert(GarmentSlot::UnderTop, (GarmentState::Displaced, 1.0));
        let f3 = GarmentRegistry::compute_composite_wearable_flags(&states, &variants);
        assert!(f3.contains(WearableFlags::EXPOSED_TORSO));
        assert!(f3.contains(WearableFlags::UNIFORM));

        // 4. Returning Outerwear & Top to Worn clears EXPOSED_TORSO and variant exposes_flags cleanly!
        states.insert(GarmentSlot::Outerwear, (GarmentState::Worn, 14.0));
        states.insert(GarmentSlot::Top, (GarmentState::Worn, 4.0));
        let f4 = GarmentRegistry::compute_composite_wearable_flags(&states, &variants);
        assert!(!f4.contains(WearableFlags::EXPOSED_TORSO));
        assert!(!f4.contains(WearableFlags::UNIFORM));
        assert!(f4.contains(WearableFlags::JACKET));

        let diff = GarmentRegistry::diff_composite_wearable_flags(f3, f4);
        assert!(diff.contains(&(WearableFlags::EXPOSED_TORSO, false)));
        assert!(diff.contains(&(WearableFlags::UNIFORM, false)));
        assert!(diff.contains(&(WearableFlags::JACKET, true)));
    }

    #[test]
    fn active_thickness_and_wearable_delta_and_sockets() {
        let mut states = BTreeMap::new();
        states.insert(GarmentSlot::Outerwear, (GarmentState::Worn, 14.0));
        states.insert(GarmentSlot::Top, (GarmentState::Worn, 4.0));
        states.insert(GarmentSlot::Bottom, (GarmentState::Removed, 8.0));

        assert_eq!(
            GarmentRegistry::active_thickness_mm_for_part(&states, "chest"),
            18.0
        );
        assert_eq!(
            GarmentRegistry::active_thickness_mm_for_part(&states, "pelvis"),
            0.0
        );

        let delta = GarmentRegistry::compute_wearable_flags_delta(
            GarmentSlot::Top,
            GarmentState::Removed,
            None,
        );
        assert_eq!(delta, vec![(WearableFlags::EXPOSED_TORSO, true)]);

        let skel = SkeletonMetrics::preset_average();
        let sock = standard_garment_socket("garment:waistband_front", skel, 10.0)
            .expect("known garment socket");
        assert_eq!(sock.parent_bone, "SKEL_Pelvis");
        assert_eq!(sock.proxy_part.as_deref(), Some("pelvis"));
        assert!(sock.offset_local[1] < -0.06);
        assert!(standard_garment_socket("garment:unknown", skel, 0.0).is_none());
    }
}
