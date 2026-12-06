//! Round trip of a wardrobe slot from the stage to the RDR2 backend.
//!
//! `backlot-stage` decides which slot a garment transition targets and sends its numeric id in
//! `SceneCommand::ApplyGarmentAction::slot_id`; `backlot-native` turns that id into meta-ped
//! categories. The two crates may not depend on each other, so this is the one place both ends
//! can be checked against each other. It drives the real `Win32Rage9Ops` with recording native
//! handlers and asserts, per stage slot, exactly which categories the backend touches.
//!
//! This proves the wiring only. Whether RDR2 itself reacts to these natives as intended has not
//! been verified in the running game.

// The recording handlers are `unsafe extern "C"` native stubs, as in backlot-native's own tests.
#![allow(unsafe_code)]

use std::sync::Mutex;

use backlot_bridge::{EntityHandle, GarmentActionKind, GarmentSlotId};
use backlot_native::{
    rdr2_natives::{self, RDR2_WARDROBE_LAYER_ORDER},
    LiveNativeHandlerTable, Rage9NativeOps, ScrNativeCallContext, Win32Rage9Ops,
};
use backlot_stage::{GarmentSlot, GarmentState};

static CALLS: Mutex<Vec<(u64, [u64; 2])>> = Mutex::new(Vec::new());

/// The mock ped wears one component in every known wardrobe category, so a slot that reached
/// past its own categories would show up as an extra touched component.
const COMPONENT_BASE: u32 = 0x5000_0000;

fn component_for_category_index(idx: usize) -> u32 {
    COMPONENT_BASE + idx as u32
}

fn category_of_component(component: u32) -> u32 {
    RDR2_WARDROBE_LAYER_ORDER
        .get(component.wrapping_sub(COMPONENT_BASE) as usize)
        .copied()
        .unwrap_or(0)
}

unsafe extern "C" fn mock_num_components(ctx: *mut ScrNativeCallContext) {
    let c = &mut *ctx;
    c.set_result_u64(RDR2_WARDROBE_LAYER_ORDER.len() as u64);
}

unsafe extern "C" fn mock_component_at_index(ctx: *mut ScrNativeCallContext) {
    let c = &mut *ctx;
    let idx = c.arg_u64(1).unwrap_or(0) as usize;
    c.set_result_u64(u64::from(component_for_category_index(idx)));
}

unsafe extern "C" fn mock_component_category(ctx: *mut ScrNativeCallContext) {
    let c = &mut *ctx;
    let component = c.arg_u64(0).unwrap_or(0) as u32;
    c.set_result_u64(u64::from(category_of_component(component)));
}

fn record(hash: u64, ctx: &ScrNativeCallContext) {
    CALLS.lock().unwrap().push((
        hash,
        [ctx.arg_u64(1).unwrap_or(0), ctx.arg_u64(2).unwrap_or(0)],
    ));
}

unsafe extern "C" fn mock_remove_category(ctx: *mut ScrNativeCallContext) {
    record(rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY, &*ctx);
}

unsafe extern "C" fn mock_wearable_state(ctx: *mut ScrNativeCallContext) {
    record(rdr2_natives::UPDATE_SHOP_ITEM_WEARABLE_STATE, &*ctx);
}

unsafe extern "C" fn mock_update_variation(ctx: *mut ScrNativeCallContext) {
    record(rdr2_natives::UPDATE_PED_VARIATION, &*ctx);
}

/// What each stage slot is meant to reach, written out independently of the backend table.
fn intended_categories(slot: GarmentSlot) -> &'static [u32] {
    use rdr2_natives as n;
    match slot {
        GarmentSlot::Hat => &[n::PED_CATEGORY_HATS],
        GarmentSlot::Eyewear => &[n::PED_CATEGORY_EYEWEAR],
        GarmentSlot::Mask => &[n::PED_CATEGORY_MASKS, n::PED_CATEGORY_MASKS_LARGE],
        GarmentSlot::Outerwear => &[
            n::PED_CATEGORY_COATS_CLOSED,
            n::PED_CATEGORY_COATS,
            n::PED_CATEGORY_PONCHOS,
            n::PED_CATEGORY_CLOAKS,
        ],
        GarmentSlot::Top => &[n::PED_CATEGORY_SHIRTS_FULL, n::PED_CATEGORY_DRESSES],
        GarmentSlot::Bottom => &[
            n::PED_CATEGORY_PANTS,
            n::PED_CATEGORY_SKIRTS,
            n::PED_CATEGORY_CHAPS,
        ],
        GarmentSlot::Footwear => &[n::PED_CATEGORY_BOOTS, n::PED_CATEGORY_SPURS],
        GarmentSlot::Gloves => &[n::PED_CATEGORY_GLOVES, n::PED_CATEGORY_GAUNTLETS],
        // RDR2 has no category for these in the backend table: nothing may be touched.
        GarmentSlot::UnderTop | GarmentSlot::UnderBottom | GarmentSlot::Accessory => &[],
    }
}

const ALL_STAGE_SLOTS: [GarmentSlot; 11] = [
    GarmentSlot::Hat,
    GarmentSlot::Eyewear,
    GarmentSlot::Mask,
    GarmentSlot::Outerwear,
    GarmentSlot::Top,
    GarmentSlot::UnderTop,
    GarmentSlot::Bottom,
    GarmentSlot::UnderBottom,
    GarmentSlot::Footwear,
    GarmentSlot::Gloves,
    GarmentSlot::Accessory,
];

fn sorted(mut v: Vec<u32>) -> Vec<u32> {
    v.sort_unstable();
    v
}

fn take_calls() -> Vec<(u64, [u64; 2])> {
    std::mem::take(&mut *CALLS.lock().unwrap())
}

/// Sends `action` for `slot` the way the stage does: `slot_id` is the stage slot's numeric id,
/// exactly as `SceneCommand::ApplyGarmentAction` carries it to the backend.
fn apply_as_stage_command(
    ops: &mut Win32Rage9Ops,
    actor: EntityHandle,
    slot: GarmentSlot,
    state: GarmentState,
    action: GarmentActionKind,
) {
    ops.apply_garment_action(actor, slot.as_u8(), state.as_u8(), action, 0.0);
}

#[test]
fn every_stage_garment_slot_reaches_only_its_intended_rdr2_categories() {
    let mut table = LiveNativeHandlerTable::new();
    table.register(rdr2_natives::GET_NUM_COMPONENTS_IN_PED, mock_num_components);
    table.register(
        rdr2_natives::GET_SHOP_PED_COMPONENT_AT_INDEX,
        mock_component_at_index,
    );
    table.register(
        rdr2_natives::GET_SHOP_PED_COMPONENT_CATEGORY,
        mock_component_category,
    );
    table.register(
        rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
        mock_remove_category,
    );
    table.register(
        rdr2_natives::UPDATE_SHOP_ITEM_WEARABLE_STATE,
        mock_wearable_state,
    );
    table.register(rdr2_natives::UPDATE_PED_VARIATION, mock_update_variation);

    let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
    let actor = EntityHandle::new(42, 1);
    take_calls();

    assert_eq!(ALL_STAGE_SLOTS.len(), GarmentSlotId::ALL.len());

    for slot in ALL_STAGE_SLOTS {
        // The stage's id is the canonical id, and it survives the trip through the command.
        assert_eq!(GarmentSlotId::from_u8(slot.as_u8()), Some(slot.canonical()));
        assert_eq!(GarmentSlot::from_u8(slot.as_u8()), Some(slot));

        let intended = intended_categories(slot);
        assert_eq!(
            rdr2_natives::rdr2_garment_slot_categories(slot.canonical()),
            intended,
            "{slot:?}"
        );

        // --- Removal with no explicit category: what the stage emits when a slot has no rule.
        apply_as_stage_command(
            &mut ops,
            actor,
            slot,
            GarmentState::Removed,
            GarmentActionKind::RemoveCategory {
                category_hash: 0,
                drop_as_prop: false,
            },
        );
        let calls = take_calls();
        let removed: Vec<u32> = calls
            .iter()
            .filter(|(h, _)| *h == rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY)
            .map(|(_, a)| a[0] as u32)
            .collect();
        assert_eq!(
            sorted(removed),
            sorted(intended.to_vec()),
            "{slot:?} removal touched the wrong categories"
        );
        let trace = ops.recent_native_traces(1);
        let last = trace.last().expect("garment action is traced");
        assert_eq!(last.op, "APPLY_GARMENT_ACTION");
        if intended.is_empty() {
            assert!(
                calls.is_empty(),
                "{slot:?} has no RDR2 category and must issue no native at all: {calls:?}"
            );
            assert!(!last.ok, "{slot:?} must be reported as failed");
            assert!(last.detail.contains("unsupported_slot"), "{}", last.detail);
        } else {
            assert!(last.ok, "{slot:?}: {}", last.detail);
            assert_eq!(
                calls
                    .iter()
                    .filter(|(h, _)| *h == rdr2_natives::UPDATE_PED_VARIATION)
                    .count(),
                1,
                "{slot:?} removal flushes the ped variation once"
            );
        }

        // --- Wearable state: only components in the slot's categories may change state.
        apply_as_stage_command(
            &mut ops,
            actor,
            slot,
            GarmentState::Open,
            GarmentActionKind::WearableState {
                state_hash: 0xDEAD_BEEF,
            },
        );
        let calls = take_calls();
        let touched: Vec<u32> = calls
            .iter()
            .filter(|(h, _)| *h == rdr2_natives::UPDATE_SHOP_ITEM_WEARABLE_STATE)
            .map(|(_, a)| category_of_component(a[0] as u32))
            .collect();
        assert_eq!(
            sorted(touched),
            sorted(intended.to_vec()),
            "{slot:?} wearable state touched the wrong components"
        );
        let trace = ops.recent_native_traces(1);
        let last = trace.last().expect("garment action is traced");
        if intended.is_empty() {
            assert!(
                calls.is_empty(),
                "{slot:?} has no RDR2 category and must issue no native at all: {calls:?}"
            );
            assert!(!last.ok, "{slot:?} must be reported as failed");
        } else {
            assert!(last.ok, "{slot:?}: {}", last.detail);
        }
    }

    // An id outside the canonical range is unsupported too, never "every component".
    ops.apply_garment_action(
        actor,
        GarmentSlotId::MAX_ID + 1,
        GarmentState::Open.as_u8(),
        GarmentActionKind::WearableState {
            state_hash: 0xDEAD_BEEF,
        },
        0.0,
    );
    assert!(take_calls().is_empty());
    assert!(!ops.recent_native_traces(1).last().expect("traced").ok);

    // An explicit category hash is still honoured as given, whatever the slot.
    ops.apply_garment_action(
        actor,
        GarmentSlot::Accessory.as_u8(),
        GarmentState::Removed.as_u8(),
        GarmentActionKind::RemoveCategory {
            category_hash: rdr2_natives::PED_CATEGORY_VESTS,
            drop_as_prop: false,
        },
        0.0,
    );
    let removed: Vec<u32> = take_calls()
        .iter()
        .filter(|(h, _)| *h == rdr2_natives::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY)
        .map(|(_, a)| a[0] as u32)
        .collect();
    assert_eq!(removed, vec![rdr2_natives::PED_CATEGORY_VESTS]);
}
