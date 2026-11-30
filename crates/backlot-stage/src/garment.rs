use std::collections::BTreeMap;

use backlot_bridge::{GameplayTagSet, SkeletonMetrics, WearableFlags};
use serde::{Deserialize, Serialize};

use crate::manifest::{SocketKind, SocketSpec};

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
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hat => "hat",
            Self::Eyewear => "eyewear",
            Self::Mask => "mask",
            Self::Outerwear => "outerwear",
            Self::Top => "top",
            Self::UnderTop => "under_top",
            Self::Bottom => "bottom",
            Self::UnderBottom => "under_bottom",
            Self::Footwear => "footwear",
            Self::Gloves => "gloves",
            Self::Accessory => "accessory",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "hat" => Some(Self::Hat),
            "eyewear" => Some(Self::Eyewear),
            "mask" => Some(Self::Mask),
            "outerwear" => Some(Self::Outerwear),
            "top" => Some(Self::Top),
            "under_top" => Some(Self::UnderTop),
            "bottom" => Some(Self::Bottom),
            "under_bottom" => Some(Self::UnderBottom),
            "footwear" => Some(Self::Footwear),
            "gloves" => Some(Self::Gloves),
            "accessory" => Some(Self::Accessory),
            _ => None,
        }
    }

    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Hat => 0,
            Self::Eyewear => 1,
            Self::Mask => 2,
            Self::Outerwear => 3,
            Self::Top => 4,
            Self::UnderTop => 5,
            Self::Bottom => 6,
            Self::UnderBottom => 7,
            Self::Footwear => 8,
            Self::Gloves => 9,
            Self::Accessory => 10,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Hat),
            1 => Some(Self::Eyewear),
            2 => Some(Self::Mask),
            3 => Some(Self::Outerwear),
            4 => Some(Self::Top),
            5 => Some(Self::UnderTop),
            6 => Some(Self::Bottom),
            7 => Some(Self::UnderBottom),
            8 => Some(Self::Footwear),
            9 => Some(Self::Gloves),
            10 => Some(Self::Accessory),
            _ => None,
        }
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

/// Drawable/texture target and physical thickness for a non-worn garment state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GarmentVariantSpec {
    pub drawable_id: i32,
    #[serde(default)]
    pub texture_id: i32,
    #[serde(default)]
    pub thickness_mm: f32,
    #[serde(default)]
    pub exposes_flags: Vec<String>,
}

/// Declarative rule mapping a worn garment drawable to its `open`, `displaced`, and `removed` variants,
/// plus optional strip policies (`always_remove`, `never_remove`, `strip_layer`).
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
    pub open: Option<GarmentVariantSpec>,
    #[serde(default)]
    pub displaced: Option<GarmentVariantSpec>,
    #[serde(default)]
    pub removed: Option<GarmentVariantSpec>,
    #[serde(default)]
    pub always_remove: bool,
    #[serde(default)]
    pub never_remove: bool,
    #[serde(default)]
    pub strip_layer: u8,
    /// Optional footwear heel height override (in millimeters) when `slot == Footwear` and worn.
    #[serde(default)]
    pub heel_offset_mm: Option<u16>,
}

/// Summary metadata returned by [`GarmentRegistry::get_garment_info`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GarmentInfo {
    pub slot: GarmentSlot,
    pub state: GarmentState,
    pub drawable_id: i32,
    pub thickness_mm: f32,
    pub always_remove: bool,
    pub never_remove: bool,
    pub strip_layer: u8,
    pub has_open_variant: bool,
    pub has_displaced_variant: bool,
    pub has_removed_variant: bool,
}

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
        match target_state {
            GarmentState::Worn => None,
            GarmentState::Open => rule.open.as_ref(),
            GarmentState::Displaced => rule.displaced.as_ref(),
            GarmentState::Removed => rule.removed.as_ref(),
        }
    }

    /// Compute effective footwear heel height in millimeters for `actor`'s footwear state:
    /// returns `0` when `Footwear` is `Removed`, or the matching rule's `heel_offset_mm` when `Worn`,
    /// falling back to `base_heel_mm`.
    pub fn effective_heel_offset_mm(
        &self,
        model_hash: Option<u64>,
        footwear_drawable_id: i32,
        footwear_state: GarmentState,
        base_heel_mm: u16,
    ) -> u16 {
        if footwear_state == GarmentState::Removed {
            return 0;
        }
        if let Some(rule) = self.get_rule(model_hash, GarmentSlot::Footwear, footwear_drawable_id) {
            if let Some(h) = rule.heel_offset_mm {
                return backlot_bridge::quantize_mm_5(h);
            }
        }
        base_heel_mm
    }

    /// Return rich garment metadata & strip policy (`always_remove` / `never_remove` / `strip_layer`)
    /// for a given slot and current state.
    pub fn get_garment_info(
        &self,
        model_hash: Option<u64>,
        slot: GarmentSlot,
        worn_drawable_id: i32,
        current_state: GarmentState,
    ) -> GarmentInfo {
        if let Some(rule) = self.get_rule(model_hash, slot, worn_drawable_id) {
            let active_var = match current_state {
                GarmentState::Worn => None,
                GarmentState::Open => rule.open.as_ref(),
                GarmentState::Displaced => rule.displaced.as_ref(),
                GarmentState::Removed => rule.removed.as_ref(),
            };
            GarmentInfo {
                slot,
                state: current_state,
                drawable_id: active_var.map_or(rule.worn_drawable_id, |v| v.drawable_id),
                thickness_mm: active_var.map_or(rule.worn_thickness_mm, |v| v.thickness_mm),
                always_remove: rule.always_remove,
                never_remove: rule.never_remove,
                strip_layer: rule.strip_layer,
                has_open_variant: rule.open.is_some(),
                has_displaced_variant: rule.displaced.is_some(),
                has_removed_variant: rule.removed.is_some(),
            }
        } else {
            GarmentInfo {
                slot,
                state: current_state,
                drawable_id: worn_drawable_id,
                thickness_mm: 0.0,
                always_remove: false,
                never_remove: false,
                strip_layer: 0,
                has_open_variant: false,
                has_displaced_variant: false,
                has_removed_variant: false,
            }
        }
    }

    /// Sum active garment thickness in millimeters for a canonical body-proxy part.
    pub fn active_thickness_mm_for_part(
        states: &BTreeMap<GarmentSlot, (GarmentState, f32)>,
        body_part: &str,
    ) -> f32 {
        let slots: &[GarmentSlot] = match body_part {
            "chest" | "belly" | "l_upper_arm" | "r_upper_arm" | "l_forearm" | "r_forearm" => {
                &[GarmentSlot::Outerwear, GarmentSlot::Top, GarmentSlot::UnderTop]
            }
            "pelvis" | "l_thigh" | "r_thigh" | "l_calf" | "r_calf" => {
                &[GarmentSlot::Bottom, GarmentSlot::UnderBottom]
            }
            "l_foot" | "r_foot" => &[GarmentSlot::Footwear],
            "l_hand" | "r_hand" => &[GarmentSlot::Gloves],
            "head" => &[GarmentSlot::Hat, GarmentSlot::Eyewear, GarmentSlot::Mask],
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

    /// Single-truth projection: derive full [`WearableFlags`] from an actor's current
    /// `GarmentSlot -> GarmentState` map (preserving non-slot flags like `BAG`/`UNIFORM`
    /// from `base_flags`).
    pub fn derive_wearable_flags(
        states: &BTreeMap<GarmentSlot, GarmentState>,
        base_flags: WearableFlags,
    ) -> WearableFlags {
        let mut flags = base_flags & (WearableFlags::BAG | WearableFlags::UNIFORM);
        let state_of = |slot: GarmentSlot| states.get(&slot).copied().unwrap_or(GarmentState::Worn);

        if state_of(GarmentSlot::Hat) != GarmentState::Removed {
            flags |= WearableFlags::HAT;
        }
        if state_of(GarmentSlot::Eyewear) != GarmentState::Removed {
            flags |= WearableFlags::GLASSES;
        }
        if state_of(GarmentSlot::Mask) != GarmentState::Removed {
            flags |= WearableFlags::MASK;
        }
        if matches!(
            state_of(GarmentSlot::Outerwear),
            GarmentState::Worn | GarmentState::Open
        ) {
            flags |= WearableFlags::JACKET;
        }
        if state_of(GarmentSlot::Gloves) != GarmentState::Removed {
            flags |= WearableFlags::GLOVES;
        }
        if matches!(
            state_of(GarmentSlot::Top),
            GarmentState::Displaced | GarmentState::Removed
        ) && matches!(
            state_of(GarmentSlot::UnderTop),
            GarmentState::Displaced | GarmentState::Removed
        ) {
            flags |= WearableFlags::EXPOSED_TORSO;
        }
        if matches!(
            state_of(GarmentSlot::Bottom),
            GarmentState::Displaced | GarmentState::Removed
        ) && matches!(
            state_of(GarmentSlot::UnderBottom),
            GarmentState::Displaced | GarmentState::Removed
        ) {
            flags |= WearableFlags::EXPOSED_LOWER;
        }
        flags
    }

    /// Single-truth projection: compute fine-grained exposed dotted `BodyZone.*` tags
    /// from an actor's active garment states.
    pub fn derive_exposed_body_zones(
        states: &BTreeMap<GarmentSlot, GarmentState>,
    ) -> GameplayTagSet {
        let mut zones = GameplayTagSet::new();
        let state_of = |slot: GarmentSlot| states.get(&slot).copied().unwrap_or(GarmentState::Worn);
        let is_open_or_gone = |s: GarmentState| matches!(s, GarmentState::Displaced | GarmentState::Removed);

        if state_of(GarmentSlot::Mask) == GarmentState::Removed {
            zones.insert("BodyZone.Head.Face", None);
        }
        if state_of(GarmentSlot::Hat) == GarmentState::Removed {
            zones.insert("BodyZone.Head.Scalp", None);
        }

        let outer_open = state_of(GarmentSlot::Outerwear) != GarmentState::Worn;
        let top_open = is_open_or_gone(state_of(GarmentSlot::Top));
        let under_top_open = is_open_or_gone(state_of(GarmentSlot::UnderTop));

        if outer_open && top_open && under_top_open {
            zones.insert("BodyZone.Torso.Chest", None);
        }
        if outer_open && top_open {
            zones.insert("BodyZone.Torso.Belly", None);
        }
        if state_of(GarmentSlot::Outerwear) == GarmentState::Removed
            && state_of(GarmentSlot::Top) == GarmentState::Removed
        {
            zones.insert("BodyZone.Torso.Back", None);
        }

        let bottom_open = is_open_or_gone(state_of(GarmentSlot::Bottom));
        let under_bottom_open = is_open_or_gone(state_of(GarmentSlot::UnderBottom));
        if bottom_open && under_bottom_open {
            zones.insert("BodyZone.Lower.Pelvis", None);
        }
        if bottom_open {
            zones.insert("BodyZone.Legs.Thighs", None);
        }
        if state_of(GarmentSlot::Bottom) == GarmentState::Removed {
            zones.insert("BodyZone.Legs.Calves", None);
        }
        if state_of(GarmentSlot::Gloves) == GarmentState::Removed {
            zones.insert("BodyZone.Arms.Hands", None);
        }
        if state_of(GarmentSlot::Footwear) == GarmentState::Removed {
            zones.insert("BodyZone.Legs.Feet", None);
        }
        zones
    }

    /// Check whether a dotted `BodyZone.*` tag (or prefix like `"BodyZone.Torso"`) is exposed.
    pub fn is_body_zone_exposed(
        states: &BTreeMap<GarmentSlot, GarmentState>,
        zone_tag: &str,
    ) -> bool {
        Self::derive_exposed_body_zones(states).has_prefix(zone_tag)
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
        rotation_deg: [0.0, 0.0, 0.0],
        proxy_part: Some(proxy_part.to_string()),
        kind: SocketKind::Point,
        entry_radius_m: None,
        min_depth_m: None,
        max_depth_m: None,
        curve_bend_deg: None,
        waypoints_local: Vec::new(),
        chain_bones: Vec::new(),
        segment_radii_m: Vec::new(),
        max_bend_per_joint_deg: None,
        patch_radii_m: None,
        compliance: None,
        max_squish_mm: None,
        sdf_path: None,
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
            open: Some(GarmentVariantSpec {
                drawable_id: 13,
                texture_id: 0,
                thickness_mm: 10.0,
                exposes_flags: vec![],
            }),
            displaced: None,
            removed: None,
            always_remove: false,
            never_remove: false,
            strip_layer: 0,
            heel_offset_mm: None,
        });
        reg.insert(GarmentRuleSpec {
            model_hash: Some(0xDEAD_BEEF),
            slot: GarmentSlot::Outerwear,
            worn_drawable_id: 12,
            worn_thickness_mm: 18.0,
            open: Some(GarmentVariantSpec {
                drawable_id: 23,
                texture_id: 1,
                thickness_mm: 12.0,
                exposes_flags: vec!["exposed_torso".into()],
            }),
            displaced: None,
            removed: None,
            always_remove: false,
            never_remove: false,
            strip_layer: 0,
            heel_offset_mm: None,
        });

        let exact = reg
            .lookup(Some(0xDEAD_BEEF), GarmentSlot::Outerwear, 12, GarmentState::Open)
            .expect("exact match");
        assert_eq!(exact.drawable_id, 23);

        let fallback = reg
            .lookup(Some(0x1234), GarmentSlot::Outerwear, 12, GarmentState::Open)
            .expect("wildcard fallback");
        assert_eq!(fallback.drawable_id, 13);

        assert!(reg
            .lookup(Some(0xDEAD_BEEF), GarmentSlot::Outerwear, 12, GarmentState::Worn)
            .is_none());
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
