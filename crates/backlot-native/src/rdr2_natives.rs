//! Verified RDR2 (RAGE 8, build 1207–1491) 64-bit native hashes and RAGE JOAAT helpers.
//!
//! Every hash in this module was verified against `ScriptHookRDR2` SDK `natives.h` and is meant
//! strictly for single-player `rdr2_testbed` operation ahead of GTA VI PC launch.

use backlot_bridge::GarmentSlotId;

/// Compute case-folded lowercase RAGE Jenkins One-At-A-Time hash (`GAMEPLAY::GET_HASH_KEY`).
pub const fn joaat(s: &str) -> u32 {
    let bytes = s.as_bytes();
    let mut hash: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let mut b = bytes[i];
        if b >= b'A' && b <= b'Z' {
            b += 32;
        }
        hash = hash.wrapping_add(b as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
        i += 1;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash = hash.wrapping_add(hash << 15);
    hash
}

// --- PLAYER / PED / ENTITY ---
pub const CREATE_PED: u64 = 0xD49F_9B09_55C3_67DE;
pub const DELETE_PED: u64 = 0xCC0E_F140_F993_65C5;
pub const IS_PED_A_PLAYER: u64 = 0x1253_4C34_8C6C_B68B;
pub const EQUIP_META_PED_OUTFIT_PRESET: u64 = 0x77FF_8D35_EEC6_BBC4;
pub const PLAYER_PED_ID: u64 = 0x0962_7588_9B8E_0EE0;
pub const PLAYER_ID: u64 = 0x217E_9DC4_8139_933D;
pub const GET_PLAYER_INTERACTION_TARGET_ENTITY: u64 = 0x3EE1_F7A8_C32F_24E1;
pub const GET_PLAYER_TARGET_ENTITY: u64 = 0xA681_7C11_0B83_0EAD;
pub const IS_ENTITY_A_PED: u64 = 0xCF81_7691_2DDA_4EA5;
pub const IS_ENTITY_A_VEHICLE: u64 = 0xC3D9_6AF4_5FCC_EC4C;
pub const IS_ENTITY_AN_OBJECT: u64 = 0x0A27_A546_A375_FDEF;
pub const DOES_ENTITY_EXIST: u64 = 0xD42B_D6EB_2E0F_1677;
pub const GET_ENTITY_COORDS: u64 = 0xA86D_5F06_9399_F44D;
pub const GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS: u64 = 0x1899_F328_B0E1_2848;
pub const GET_ENTITY_ATTACHED_TO: u64 = 0x56D7_1388_8A56_6481;
pub const GET_ENTITY_HEIGHT_ABOVE_GROUND: u64 = 0x0D3B_5BAE_A08F_63E9;
pub const SET_ENTITY_COORDS_NO_OFFSET: u64 = 0x239A_3351_AC1D_A385;
pub const GET_ENTITY_HEADING: u64 = 0xC230_DD95_6E2F_5507;
pub const SET_ENTITY_HEADING: u64 = 0xCF2B_9C06_45C4_651B;
pub const GET_ENTITY_ROTATION: u64 = 0xE09C_AF86_C32C_B48F;
pub const SET_ENTITY_ROTATION: u64 = 0x9CC8_314D_FEDE_441E;
pub const GET_ENTITY_VELOCITY: u64 = 0x4805_D2B1_D8CF_94A9;
pub const GET_ENTITY_MODEL: u64 = 0xDA76_A9F3_9210_D365;
pub const GET_ENTITY_HEALTH: u64 = 0x8236_8787_EA73_C0F7;
pub const GET_ENTITY_MAX_HEALTH: u64 = 0x15D7_5760_6D17_0C3C;
pub const IS_ENTITY_DEAD: u64 = 0x7D5B_1F88_E750_4BBA;
pub const IS_ENTITY_ATTACHED: u64 = 0xEE6A_D63A_BF59_C0B7;
pub const IS_ENTITY_A_MISSION_ENTITY: u64 = 0x1381_90F6_4DB4_BBD1;
pub const SET_ENTITY_NO_COLLISION_ENTITY: u64 = 0xE037_BF06_8223_C38D;
pub const IS_PED_IN_COMBAT: u64 = 0x4859_F1FC_66A6_278E;
pub const IS_PED_RAGDOLL: u64 = 0x47E4_E977_581C_5B55;
pub const IS_PED_IN_ANY_VEHICLE: u64 = 0x997A_BD67_1D25_CA0B;
pub const IS_PED_USING_ANY_SCENARIO: u64 = 0x57AB_4A30_80F8_5143;
pub const GET_VEHICLE_PED_IS_IN: u64 = 0x9A91_12A0_FE9A_4713;
pub const SET_BLOCKING_OF_NON_TEMPORARY_EVENTS: u64 = 0x9F8A_A94D_6D97_DBF4;
pub const SET_PED_KEEP_TASK: u64 = 0x971D_3876_0FBC_02EF;
pub const CLEAR_PED_TASKS: u64 = 0xE1EF_3C12_16AF_F2CD;
pub const CLEAR_PED_TASKS_IMMEDIATELY: u64 = 0xAAA3_4F8A_7CB3_2098;
pub const CLEAR_PED_SECONDARY_TASK: u64 = 0x176C_ECF6_F920_D707;
pub const TASK_STAND_STILL: u64 = 0x919B_E13E_ED93_1959;
pub const TASK_WANDER_IN_AREA: u64 = 0xE054_346C_A3A0_F315;
pub const TASK_WANDER_STANDARD: u64 = 0xBB9C_E077_274F_6A1B;
pub const TASK_GO_TO_COORD_ANY_MEANS: u64 = 0x5BC4_48CB_78FA_3E88;
pub const TASK_GO_STRAIGHT_TO_COORD: u64 = 0xD76B_57B4_4F1E_6F8B;
pub const TASK_FOLLOW_NAV_MESH_TO_COORD: u64 = 0x15D3_A79D_4E44_B913;
pub const GET_SAFE_COORD_FOR_PED: u64 = 0xB61C_8E87_8A41_99CA;
pub const TASK_LOOK_AT_COORD: u64 = 0x6FA4_6612_594F_7973;
pub const SET_PED_CAN_LEG_IK: u64 = 0x7351_8ECE_2485_412B;
pub const SET_PED_CAN_HEAD_IK: u64 = 0xC11C_1809_2C55_30DC;
pub const SET_PED_CAN_TORSO_IK: u64 = 0xF2B7_106D_3794_7CE0;
pub const SET_PED_CAN_TORSO_REACT_IK: u64 = 0xF584_6EDB_26A9_8A24;
pub const SET_PED_CONFIG_FLAG: u64 = 0x1913_FE4C_BF41_C463;
pub const GET_PED_BONE_COORDS: u64 = 0x17C0_7FC6_40E8_6B4E;
pub const GET_PED_BONE_INDEX: u64 = 0x3F42_8D08_BE5A_AE31;
pub const GET_ENTITY_BONE_INDEX_BY_NAME: u64 = 0xBACA_8FE9_C76C_124E;

// --- ANIMATION ---
pub const REQUEST_ANIM_DICT: u64 = 0xA862_A2AD_321F_94B4;
pub const HAS_ANIM_DICT_LOADED: u64 = 0x27FF_6FE8_009B_40CA;
pub const REMOVE_ANIM_DICT: u64 = 0x4763_1450_53A3_3D46;
pub const DOES_ANIM_DICT_EXIST: u64 = 0x537F_44CB_0D7F_150D;
pub const TASK_PLAY_ANIM: u64 = 0xEA47_FE37_1916_5B94;
pub const TASK_PLAY_ANIM_ADVANCED: u64 = 0x83CD_B10E_A29B_370B;
pub const STOP_ANIM_TASK: u64 = 0x97FF_36A1_D40E_A00A;
pub const IS_ENTITY_PLAYING_ANIM: u64 = 0xDEE4_9D5C_A6C4_9148;

// --- CAMERA ---
pub const CREATE_CAM_WITH_PARAMS: u64 = 0x40C2_3491_CE83_708E;
pub const SET_CAM_COORD: u64 = 0xF9EE_7D41_9EE4_9DE6;
pub const SET_CAM_ROT: u64 = 0x63DF_A681_0AD7_8719;
pub const SET_CAM_FOV: u64 = 0x2766_6E59_88D9_D429;
pub const SET_CAM_ACTIVE: u64 = 0x8729_5BCA_6138_00C8;
pub const POINT_CAM_AT_COORD: u64 = 0x948B_3934_1C3A_40C2;
pub const RENDER_SCRIPT_CAMS: u64 = 0x3328_1167_E494_2E4F;
pub const DESTROY_CAM: u64 = 0x4E67_E0B6_D7FD_5145;
pub const DOES_CAM_EXIST: u64 = 0x153A_D457_764F_D704;
pub const GET_FINAL_RENDERED_CAM_COORD: u64 = 0x5352_E025_EC2B_416F;
pub const GET_FINAL_RENDERED_CAM_ROT: u64 = 0x6026_85BD_85DD_26CA;
pub const GET_FINAL_RENDERED_CAM_FOV: u64 = 0x04AF_7797_1E50_8F6A;
pub const GET_GAMEPLAY_CAM_COORD: u64 = 0x5953_2020_0B98_596E;
pub const GET_GAMEPLAY_CAM_ROT: u64 = 0x0252_D2B5_5829_57A6;
pub const GET_GAMEPLAY_CAM_FOV: u64 = 0xF6A9_6E5A_CEEC_6E50;

// --- CONTROLS ---
pub const DISABLE_ALL_CONTROL_ACTIONS: u64 = 0x5F4B_6931_816E_599B;
pub const DISABLE_CONTROL_ACTION: u64 = 0xFE99_B66D_079C_F6BC;
pub const GET_DISABLED_CONTROL_NORMAL: u64 = 0x11E6_5974_A982_637C;

/// RDR2 JOAAT control action hashes for camera look and movement axes.
pub const INPUT_LOOK_LR: u32 = 0xA987_235F;
pub const INPUT_LOOK_UD: u32 = 0xD204_7988;
pub const INPUT_MOVE_LR: u32 = 0x4D8F_B4C1;
pub const INPUT_MOVE_UD: u32 = 0xFDA8_3190;

// --- UI PROMPTS & STRINGS ---
pub const UI_PROMPT_REGISTER_BEGIN: u64 = 0x04F9_7DE4_5A51_9419;
pub const UI_PROMPT_SET_CONTROL_ACTION: u64 = 0xB535_2B74_94A0_8258;
pub const UI_PROMPT_SET_TEXT: u64 = 0x5DD0_2A83_1842_0DD7;
pub const UI_PROMPT_REGISTER_END: u64 = 0xF7AA_2696_A22A_D8B9;
pub const UI_PROMPT_DELETE: u64 = 0x00ED_E88D_4D13_CF59;
pub const UI_PROMPT_SET_VISIBLE: u64 = 0x7121_5ACC_FDE0_75EE;
pub const UI_PROMPT_SET_ENABLED: u64 = 0x8A0F_B4D0_3A63_0D21;
pub const UI_PROMPT_SET_STANDARD_MODE: u64 = 0xCC66_5679_9977_741B;
pub const UI_PROMPT_SET_HOLD_MODE: u64 = 0x9407_3D5C_A3F1_6B7B;
pub const UI_PROMPT_SET_GROUP: u64 = 0x2F11_D3A2_5416_9EA4;
pub const UI_PROMPT_GET_GROUP_ID_FOR_TARGET_ENTITY: u64 = 0xB796_970B_D125_FCE8;
pub const UI_PROMPT_HAS_STANDARD_MODE_COMPLETED: u64 = 0xC92A_C953_F0A9_82AE;
pub const UI_PROMPT_HAS_HOLD_MODE_COMPLETED: u64 = 0xE0F6_5F06_40EF_0617;
pub const VAR_STRING: u64 = 0xFA92_5AC0_0EB8_30B9;

// --- DATABINDING ---
pub const DATABINDING_ADD_DATA_CONTAINER: u64 = 0xEB4F_9A35_37EE_ABCD;
pub const DATABINDING_ADD_DATA_STRING: u64 = 0x617F_CA1C_5652_BBAD;
pub const DATABINDING_WRITE_DATA_STRING: u64 = 0xE1BD_342F_2872_AEE9;
pub const DATABINDING_ADD_DATA_BOOL: u64 = 0x58BA_A5F6_35DA_2FF4;
pub const DATABINDING_WRITE_DATA_BOOL: u64 = 0xAB88_8B4B_9104_6770;
pub const DATABINDING_ADD_DATA_INT: u64 = 0x307A_3247_C545_7BDE;
pub const DATABINDING_WRITE_DATA_INT: u64 = 0x335C_3F6B_3766_B8D9;
pub const DATABINDING_ADD_DATA_HASH: u64 = 0x8538_F120_5D60_ECA6;
pub const DATABINDING_ADD_UI_ITEM_LIST: u64 = 0xFE74_FA57_E0CE_6824;
pub const DATABINDING_INSERT_UI_ITEM_TO_LIST_FROM_CONTEXT_STRING_ALIAS: u64 = 0x5859_E970_794D_92F3;
pub const DATABINDING_REMOVE_DATA_ENTRY: u64 = 0x0AE9_938D_0541_F2DA;

// --- ECONOMY / WEAPON / VEHICLE / STREAMING / SHAPETEST / FRAME ---
pub const MONEY_DECREMENT_CASH_BALANCE: u64 = 0x466B_C876_9CF2_6A7A;
pub const MONEY_INCREMENT_CASH_BALANCE: u64 = 0xBC34_22DC_9166_7621;
pub const MONEY_GET_CASH_BALANCE: u64 = 0x0C02_DABF_A3B9_8176;
pub const GIVE_DELAYED_WEAPON_TO_PED: u64 = 0xB282_DC6E_BD80_3C75;
pub const REMOVE_ALL_PED_WEAPONS: u64 = 0xF25D_F915_FA38_C5F3;
pub const REQUEST_MODEL: u64 = 0xFA28_FE3A_6246_FC30;
pub const DOES_STREAMED_TXD_EXIST: u64 = 0xBA01_63B2_77C2_D2D0;
pub const HAS_STREAMED_TXD_LOADED: u64 = 0xBE72_591D_1509_FFE4;
pub const HAS_MODEL_LOADED: u64 = 0x1283_B8B8_9DD5_D1B6;
pub const IS_MODEL_VALID: u64 = 0x392C_8D8E_07B7_0EFC;
pub const SET_MODEL_AS_NO_LONGER_NEEDED: u64 = 0x4AD9_6EF9_28BD_4F9A;
pub const GET_MODEL_DIMENSIONS: u64 = 0xDCB8_DDD5_D054_A7E7;
pub const CREATE_OBJECT: u64 = 0x509D_5878_EB39_E842;
pub const ATTACH_ENTITY_TO_ENTITY: u64 = 0x6B9B_BD38_AB07_96DF;
pub const DETACH_ENTITY: u64 = 0x64CD_E9D6_BF8E_CAD3;
pub const SET_ENTITY_COLLISION: u64 = 0xF66F_8209_0945_3B8C;
pub const SET_ENTITY_AS_MISSION_ENTITY: u64 = 0xDC19_C288_082E_586E;
pub const REQUEST_NAMED_PTFX_ASSET: u64 = 0xF2B2_353B_BC0D_4E8F;
pub const HAS_NAMED_PTFX_ASSET_LOADED: u64 = 0x65BB_72F2_9138_F5D6;
pub const REMOVE_NAMED_PTFX_ASSET: u64 = 0xF208_6682_9E1C_81A2;
pub const CREATE_VEHICLE: u64 = 0xAF35_D0D2_5830_51B0;
pub const SET_VEHICLE_FIXED: u64 = 0x7981_1282_A9D1_AE56;
pub const SET_VEHICLE_ENGINE_ON: u64 = 0xB64C_FA14_CB9A_2E78;
pub const SET_PED_INTO_VEHICLE: u64 = 0xF75B_0D62_9E1C_063D;
pub const SET_ENTITY_HEALTH: u64 = 0xAC27_67ED_8BDF_AB15;
pub const SET_ENTITY_INVINCIBLE: u64 = 0xA5C3_8736_C426_FCB8;
pub const FREEZE_ENTITY_POSITION: u64 = 0x7D9E_FB7A_D6B1_9754;
pub const SET_ENTITY_VISIBLE: u64 = 0x1794_B4FC_C84D_812F;
pub const DELETE_ENTITY: u64 = 0x4CD3_8C78_BD19_A497;
pub const SET_PED_TO_RAGDOLL: u64 = 0xAE99_FB95_5581_844A;
pub const SET_ATTRIBUTE_CORE_VALUE: u64 = 0xC625_8F41_D866_76E0;
pub const SET_PLAYER_WANTED_LEVEL: u64 = 0x384D_4765_395E_006C;
pub const SET_TIME_SCALE: u64 = 0x9682_AF60_5085_4856;
pub const SET_WEATHER_TYPE: u64 = 0x5917_4F1A_FE09_5B5A;
pub const SET_CLOCK_TIME: u64 = 0x3A52_C59F_FB2D_EED8;
pub const ANIMPOSTFX_PLAY: u64 = 0x4102_732D_F6B4_005F;
pub const ANIMPOSTFX_STOP: u64 = 0xB4FD_7446_BAB2_F394;
/// RDR2 MISC, BOOL (float x, float y, float z, float* groundZ, Vector3* normal).
pub const GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD: u64 = 0x2A29_CA9A_6319_E6AB;
pub const START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE: u64 = 0x3779_06D8_A31E_5586;
pub const START_SHAPE_TEST_SWEPT_SPHERE: u64 = 0x2857_9D1B_8F8A_AC80;
pub const GET_SHAPE_TEST_RESULT: u64 = 0xEDE8_AC7C_5108_FB1D;
pub const GET_FRAME_TIME: u64 = 0x5E72_0229_14CE_3C38;
pub const GET_FRAME_COUNT: u64 = 0x77DF_A958_FCF1_00C1;
pub const SET_PED_RESET_FLAG: u64 = 0xC1E8_A365_BF3B_29F2;

// --- NEARBY / CLOSEST ENTITY DISCOVERY (DirectRage zero-ScriptHook enumeration) ---
pub const GET_PED_NEARBY_PEDS: u64 = 0x23F8_F5FC_7E8C_4A6B;
pub const GET_PED_NEARBY_VEHICLES: u64 = 0xCFF8_69CB_FA21_0D82;
pub const GET_CLOSEST_VEHICLE: u64 = 0x52F4_5D03_3645_181B;
pub const GET_CLOSEST_PED: u64 = 0xC33A_B876_A77F_8164;

// --- PED WARDROBE / META-PED COMPONENTS ---
pub const GET_META_PED_TYPE: u64 = 0xEC9A_1261_BF0C_E510;
pub const GET_SHOP_ITEM_NUM_WEARABLE_STATES: u64 = 0xFFCC_2DB2_D995_3401;
pub const GET_SHOP_ITEM_WEARABLE_STATE_BY_INDEX: u64 = 0x6243_635A_F2F1_B826;
/// Rendered MetaPed category, indexed like GET_META_PED_ASSET_GUID (ped, index, 0).
pub const GET_META_PED_COMPONENT_CATEGORY: u64 = 0x9B90_8423_04C9_38A7;
pub const GET_NUM_COMPONENTS_IN_PED: u64 = 0x9040_3E81_07B6_0E81;
pub const GET_SHOP_PED_COMPONENT_AT_INDEX: u64 = 0x77BA_3762_2E22_023B;
pub const GET_SHOP_PED_COMPONENT_CATEGORY: u64 = 0x5FF9_A878_C3D1_15B8;
pub const GET_META_PED_ASSET_TINT: u64 = 0xE799_8FEC_53A3_3BBE;
pub const GET_META_PED_ASSET_GUID: u64 = 0xA9C2_8516_A6DC_9D56;
pub const SET_META_PED_TAG: u64 = 0xBC6D_F00D_7A4A_6819;
pub const APPLY_SHOP_ITEM_TO_PED: u64 = 0xD3A7_B003_ED34_3FD9;
pub const REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY: u64 = 0xDF63_1E4B_CE1B_1FC4;
pub const UPDATE_SHOP_ITEM_WEARABLE_STATE: u64 = 0x66B9_57AA_C2EA_AEAB;
pub const EQUIP_META_PED_OUTFIT: u64 = 0x1902_C4CF_CC5B_E57C;
pub const REMOVE_TAG_FROM_META_PED: u64 = 0xD710_A500_7C2A_C539;
pub const UPDATE_PED_VARIATION: u64 = 0xCC8C_A3E8_8256_E58F;

// --- META-PED WARDROBE & EQUIPMENT CATEGORY HASHES (JOAAT) ---
pub const PED_CATEGORY_HEADS: u32 = joaat("heads");
pub const PED_CATEGORY_EYES: u32 = joaat("eyes");
pub const PED_CATEGORY_TEETH: u32 = joaat("teeth");
pub const PED_CATEGORY_HAIR: u32 = joaat("hair");
pub const PED_CATEGORY_BEARDS_COMPLETE: u32 = joaat("beards_complete");
pub const PED_CATEGORY_BODIES_UPPER: u32 = 0x0B39_66C9; // joaat("bodies_upper")
pub const PED_CATEGORY_BODIES_LOWER: u32 = 0x8236_87F5; // joaat("bodies_lower")
pub const PED_CATEGORY_SHIRTS_FULL: u32 = 0x2026_C46D; // joaat("shirts_full")
pub const PED_CATEGORY_PANTS: u32 = 0x1D4C_528A; // joaat("pants")
pub const PED_CATEGORY_SKIRTS: u32 = joaat("skirts");
pub const PED_CATEGORY_DRESSES: u32 = joaat("dresses");
pub const PED_CATEGORY_BOOTS: u32 = joaat("boots");
pub const PED_CATEGORY_BOOT_ACCESSORIES: u32 = joaat("boot_accessories");
pub const PED_CATEGORY_SPATS: u32 = joaat("spats");
pub const PED_CATEGORY_CHAPS: u32 = joaat("chaps");
pub const PED_CATEGORY_SPURS: u32 = joaat("spurs");
pub const PED_CATEGORY_SUSPENDERS: u32 = joaat("suspenders");
pub const PED_CATEGORY_VESTS: u32 = joaat("vests");
pub const PED_CATEGORY_APRONS: u32 = joaat("aprons");
pub const PED_CATEGORY_NECKWEAR: u32 = joaat("neckwear");
pub const PED_CATEGORY_NECKTIES: u32 = joaat("neckties");
pub const PED_CATEGORY_COATS: u32 = joaat("coats");
pub const PED_CATEGORY_COATS_CLOSED: u32 = joaat("coats_closed");
pub const PED_CATEGORY_PONCHOS: u32 = joaat("ponchos");
pub const PED_CATEGORY_CLOAKS: u32 = joaat("cloaks");
pub const PED_CATEGORY_ARMOR: u32 = joaat("armor");
pub const PED_CATEGORY_GLOVES: u32 = joaat("gloves");
pub const PED_CATEGORY_GAUNTLETS: u32 = joaat("gauntlets");
pub const PED_CATEGORY_BRACELETS: u32 = joaat("bracelets");
pub const PED_CATEGORY_RINGS_LH: u32 = joaat("rings_lh");
pub const PED_CATEGORY_RINGS_RH: u32 = joaat("rings_rh");
pub const PED_CATEGORY_BELTS: u32 = 0xA6D1_34C6;
pub const PED_CATEGORY_BELT_BUCKLES: u32 = 0xFAE9_107F;
pub const PED_CATEGORY_GUNBELTS: u32 = 0x9B2C_8B89;
pub const PED_CATEGORY_GUNBELT_ACCS: u32 = 0xF154_2D11;
pub const PED_CATEGORY_HOLSTERS_LEFT: u32 = 0xB6B6_122D;
pub const PED_CATEGORY_HOLSTERS_CROSSDRAW: u32 = joaat("holsters_crossdraw");
pub const PED_CATEGORY_LOADOUTS: u32 = joaat("loadouts");
pub const PED_CATEGORY_SATCHELS: u32 = 0x9450_4D26;
pub const PED_CATEGORY_BANDOLIERS: u32 = joaat("bandoliers");
pub const PED_CATEGORY_HATS: u32 = joaat("hats");
pub const PED_CATEGORY_EYEWEAR: u32 = joaat("eyewear");
pub const PED_CATEGORY_MASKS: u32 = joaat("masks");
pub const PED_CATEGORY_MASKS_LARGE: u32 = joaat("masks_large");
pub const PED_CATEGORY_BADGES: u32 = joaat("badges");
pub const PED_CATEGORY_ACCESSORIES: u32 = joaat("accessories");

/// Canonical inside-out RDR2 meta-ped wardrobe layer order (base skin/bodies first, then inner
/// garments, footwear, mid-layers, outer coats, gloves, belts/holsters/satchels, headwear last)
/// so restoring snapshotted components never inverts undershirt/vest/coat layering.
pub const RDR2_WARDROBE_LAYER_ORDER: &[u32] = &[
    PED_CATEGORY_HEADS,
    PED_CATEGORY_EYES,
    PED_CATEGORY_TEETH,
    PED_CATEGORY_BODIES_UPPER,
    PED_CATEGORY_BODIES_LOWER,
    PED_CATEGORY_HAIR,
    PED_CATEGORY_BEARDS_COMPLETE,
    PED_CATEGORY_SHIRTS_FULL,
    PED_CATEGORY_PANTS,
    PED_CATEGORY_SKIRTS,
    PED_CATEGORY_DRESSES,
    PED_CATEGORY_BOOTS,
    PED_CATEGORY_BOOT_ACCESSORIES,
    PED_CATEGORY_SPATS,
    PED_CATEGORY_CHAPS,
    PED_CATEGORY_SPURS,
    PED_CATEGORY_SUSPENDERS,
    PED_CATEGORY_VESTS,
    PED_CATEGORY_APRONS,
    PED_CATEGORY_NECKWEAR,
    PED_CATEGORY_NECKTIES,
    PED_CATEGORY_COATS,
    PED_CATEGORY_COATS_CLOSED,
    PED_CATEGORY_PONCHOS,
    PED_CATEGORY_CLOAKS,
    PED_CATEGORY_ARMOR,
    PED_CATEGORY_GLOVES,
    PED_CATEGORY_GAUNTLETS,
    PED_CATEGORY_BRACELETS,
    PED_CATEGORY_RINGS_LH,
    PED_CATEGORY_RINGS_RH,
    PED_CATEGORY_BELTS,
    PED_CATEGORY_BELT_BUCKLES,
    PED_CATEGORY_GUNBELTS,
    PED_CATEGORY_GUNBELT_ACCS,
    PED_CATEGORY_HOLSTERS_LEFT,
    PED_CATEGORY_HOLSTERS_CROSSDRAW,
    PED_CATEGORY_LOADOUTS,
    PED_CATEGORY_SATCHELS,
    PED_CATEGORY_BANDOLIERS,
    PED_CATEGORY_HATS,
    PED_CATEGORY_EYEWEAR,
    PED_CATEGORY_MASKS,
    PED_CATEGORY_MASKS_LARGE,
    PED_CATEGORY_BADGES,
    PED_CATEGORY_ACCESSORIES,
];

/// Return the canonical inside-out layer rank (`0..`) for an RDR2 wardrobe category hash.
/// Unknown categories sort after all known garments (`0x7FFF`) so they never precede base bodies.
pub fn rdr2_wardrobe_category_layer_order(category_hash: u32) -> u16 {
    RDR2_WARDROBE_LAYER_ORDER
        .iter()
        .position(|&h| h == category_hash)
        .map_or(0x7FFF, |idx| idx as u16)
}

/// RDR2 meta-ped categories a canonical [`GarmentSlotId`] stands for.
///
/// The slot numbering lives in `backlot-bridge`; this table only says which wardrobe categories
/// each slot owns here. An empty slice means RDR2 has no category for the slot in this table
/// (`UnderTop`, `UnderBottom`, `Accessory`): callers must report the action as unsupported and
/// issue no native, never fall back to another slot's categories.
///
/// Vests, neckwear, belts and satchels are deliberately not reachable through a slot. The stage
/// has no slot for them, and folding them into `Top` or `Accessory` would strip gear the author
/// did not name; address them with an explicit `RemoveCategory { category_hash }` instead.
pub const fn rdr2_garment_slot_categories(slot: GarmentSlotId) -> &'static [u32] {
    match slot {
        GarmentSlotId::Hat => &[PED_CATEGORY_HATS],
        GarmentSlotId::Eyewear => &[PED_CATEGORY_EYEWEAR],
        GarmentSlotId::Mask => &[PED_CATEGORY_MASKS, PED_CATEGORY_MASKS_LARGE],
        GarmentSlotId::Outerwear => &[
            PED_CATEGORY_COATS_CLOSED,
            PED_CATEGORY_COATS,
            PED_CATEGORY_PONCHOS,
            PED_CATEGORY_CLOAKS,
        ],
        GarmentSlotId::Top => &[PED_CATEGORY_SHIRTS_FULL, PED_CATEGORY_DRESSES],
        GarmentSlotId::Bottom => &[PED_CATEGORY_PANTS, PED_CATEGORY_SKIRTS, PED_CATEGORY_CHAPS],
        GarmentSlotId::Footwear => &[PED_CATEGORY_BOOTS, PED_CATEGORY_SPURS],
        GarmentSlotId::Gloves => &[PED_CATEGORY_GLOVES, PED_CATEGORY_GAUNTLETS],
        GarmentSlotId::UnderTop | GarmentSlotId::UnderBottom | GarmentSlotId::Accessory => &[],
    }
}

/// Equipment categories driven by pre-pose `crExpressions` that float when post-pose `.bclip`
/// overrides run without pre-expression injection. Temporarily hidden during `.bclip` playback
/// and losslessly restored from the ped's live component snapshot on stop.
pub const PED_EXPRESSION_GEAR_CATEGORIES: &[u32] = &[
    PED_CATEGORY_SATCHELS,
    PED_CATEGORY_GUNBELTS,
    PED_CATEGORY_HOLSTERS_LEFT,
    PED_CATEGORY_BELTS,
    PED_CATEGORY_GUNBELT_ACCS,
    PED_CATEGORY_BELT_BUCKLES,
];

// --- ONLINE SESSION GATE (fail-closed if any returns non-zero) ---
pub const NETWORK_IS_SESSION_STARTED: u64 = 0x9DE6_24D2_FC4B_603F;
pub const NETWORK_IS_IN_SESSION: u64 = 0xCA97_2461_03B6_3917;
pub const NETWORK_IS_GAME_IN_PROGRESS: u64 = 0x10FA_B354_28CC_C9D7;

/// Complete list of Phase 1 verified RDR2 native hashes paired with canonical symbol names.
pub const RDR2_PHASE1_NATIVE_CATALOG: &[(u64, &str)] = &[
    (CREATE_PED, "CREATE_PED"),
    (DELETE_PED, "DELETE_PED"),
    (IS_PED_A_PLAYER, "IS_PED_A_PLAYER"),
    (EQUIP_META_PED_OUTFIT_PRESET, "EQUIP_META_PED_OUTFIT_PRESET"),
    (PLAYER_PED_ID, "PLAYER_PED_ID"),
    (PLAYER_ID, "PLAYER_ID"),
    (GET_PLAYER_INTERACTION_TARGET_ENTITY, "GET_PLAYER_INTERACTION_TARGET_ENTITY"),
    (GET_PLAYER_TARGET_ENTITY, "GET_PLAYER_TARGET_ENTITY"),
    (IS_ENTITY_A_PED, "IS_ENTITY_A_PED"),
    (IS_ENTITY_A_VEHICLE, "IS_ENTITY_A_VEHICLE"),
    (IS_ENTITY_AN_OBJECT, "IS_ENTITY_AN_OBJECT"),
    (DOES_ENTITY_EXIST, "DOES_ENTITY_EXIST"),
    (GET_ENTITY_COORDS, "GET_ENTITY_COORDS"),
    (GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS, "GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS"),
    (GET_ENTITY_ATTACHED_TO, "GET_ENTITY_ATTACHED_TO"),
    (GET_ENTITY_HEIGHT_ABOVE_GROUND, "GET_ENTITY_HEIGHT_ABOVE_GROUND"),
    (SET_ENTITY_COORDS_NO_OFFSET, "SET_ENTITY_COORDS_NO_OFFSET"),
    (GET_ENTITY_HEADING, "GET_ENTITY_HEADING"),
    (SET_ENTITY_HEADING, "SET_ENTITY_HEADING"),
    (GET_ENTITY_ROTATION, "GET_ENTITY_ROTATION"),
    (SET_ENTITY_ROTATION, "SET_ENTITY_ROTATION"),
    (GET_ENTITY_VELOCITY, "GET_ENTITY_VELOCITY"),
    (GET_ENTITY_MODEL, "GET_ENTITY_MODEL"),
    (GET_ENTITY_HEALTH, "GET_ENTITY_HEALTH"),
    (GET_ENTITY_MAX_HEALTH, "GET_ENTITY_MAX_HEALTH"),
    (IS_ENTITY_DEAD, "IS_ENTITY_DEAD"),
    (IS_ENTITY_ATTACHED, "IS_ENTITY_ATTACHED"),
    (IS_ENTITY_A_MISSION_ENTITY, "IS_ENTITY_A_MISSION_ENTITY"),
    (SET_ENTITY_NO_COLLISION_ENTITY, "SET_ENTITY_NO_COLLISION_ENTITY"),
    (IS_PED_IN_COMBAT, "IS_PED_IN_COMBAT"),
    (IS_PED_RAGDOLL, "IS_PED_RAGDOLL"),
    (IS_PED_IN_ANY_VEHICLE, "IS_PED_IN_ANY_VEHICLE"),
    (IS_PED_USING_ANY_SCENARIO, "IS_PED_USING_ANY_SCENARIO"),
    (GET_VEHICLE_PED_IS_IN, "GET_VEHICLE_PED_IS_IN"),
    (SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, "SET_BLOCKING_OF_NON_TEMPORARY_EVENTS"),
    (SET_PED_KEEP_TASK, "SET_PED_KEEP_TASK"),
    (CLEAR_PED_TASKS, "CLEAR_PED_TASKS"),
    (CLEAR_PED_TASKS_IMMEDIATELY, "CLEAR_PED_TASKS_IMMEDIATELY"),
    (CLEAR_PED_SECONDARY_TASK, "CLEAR_PED_SECONDARY_TASK"),
    (TASK_STAND_STILL, "TASK_STAND_STILL"),
    (TASK_WANDER_IN_AREA, "TASK_WANDER_IN_AREA"),
    (TASK_WANDER_STANDARD, "TASK_WANDER_STANDARD"),
    (TASK_GO_TO_COORD_ANY_MEANS, "TASK_GO_TO_COORD_ANY_MEANS"),
    (TASK_GO_STRAIGHT_TO_COORD, "TASK_GO_STRAIGHT_TO_COORD"),
    (TASK_FOLLOW_NAV_MESH_TO_COORD, "TASK_FOLLOW_NAV_MESH_TO_COORD"),
    (GET_SAFE_COORD_FOR_PED, "GET_SAFE_COORD_FOR_PED"),
    (TASK_LOOK_AT_COORD, "TASK_LOOK_AT_COORD"),
    (SET_PED_CAN_LEG_IK, "SET_PED_CAN_LEG_IK"),
    (SET_PED_CAN_HEAD_IK, "SET_PED_CAN_HEAD_IK"),
    (SET_PED_CAN_TORSO_IK, "SET_PED_CAN_TORSO_IK"),
    (SET_PED_CAN_TORSO_REACT_IK, "SET_PED_CAN_TORSO_REACT_IK"),
    (SET_PED_CONFIG_FLAG, "SET_PED_CONFIG_FLAG"),
    (GET_PED_BONE_COORDS, "GET_PED_BONE_COORDS"),
    (GET_PED_BONE_INDEX, "GET_PED_BONE_INDEX"),
    (GET_ENTITY_BONE_INDEX_BY_NAME, "GET_ENTITY_BONE_INDEX_BY_NAME"),
    (REQUEST_ANIM_DICT, "REQUEST_ANIM_DICT"),
    (HAS_ANIM_DICT_LOADED, "HAS_ANIM_DICT_LOADED"),
    (REMOVE_ANIM_DICT, "REMOVE_ANIM_DICT"),
    (DOES_ANIM_DICT_EXIST, "DOES_ANIM_DICT_EXIST"),
    (TASK_PLAY_ANIM, "TASK_PLAY_ANIM"),
    (TASK_PLAY_ANIM_ADVANCED, "TASK_PLAY_ANIM_ADVANCED"),
    (STOP_ANIM_TASK, "STOP_ANIM_TASK"),
    (IS_ENTITY_PLAYING_ANIM, "IS_ENTITY_PLAYING_ANIM"),
    (CREATE_CAM_WITH_PARAMS, "CREATE_CAM_WITH_PARAMS"),
    (SET_CAM_COORD, "SET_CAM_COORD"),
    (SET_CAM_ROT, "SET_CAM_ROT"),
    (SET_CAM_FOV, "SET_CAM_FOV"),
    (SET_CAM_ACTIVE, "SET_CAM_ACTIVE"),
    (POINT_CAM_AT_COORD, "POINT_CAM_AT_COORD"),
    (RENDER_SCRIPT_CAMS, "RENDER_SCRIPT_CAMS"),
    (DESTROY_CAM, "DESTROY_CAM"),
    (DOES_CAM_EXIST, "DOES_CAM_EXIST"),
    (GET_FINAL_RENDERED_CAM_COORD, "GET_FINAL_RENDERED_CAM_COORD"),
    (GET_FINAL_RENDERED_CAM_ROT, "GET_FINAL_RENDERED_CAM_ROT"),
    (GET_FINAL_RENDERED_CAM_FOV, "GET_FINAL_RENDERED_CAM_FOV"),
    (GET_GAMEPLAY_CAM_COORD, "GET_GAMEPLAY_CAM_COORD"),
    (GET_GAMEPLAY_CAM_ROT, "GET_GAMEPLAY_CAM_ROT"),
    (GET_GAMEPLAY_CAM_FOV, "GET_GAMEPLAY_CAM_FOV"),
    (DISABLE_ALL_CONTROL_ACTIONS, "DISABLE_ALL_CONTROL_ACTIONS"),
    (DISABLE_CONTROL_ACTION, "DISABLE_CONTROL_ACTION"),
    (GET_DISABLED_CONTROL_NORMAL, "GET_DISABLED_CONTROL_NORMAL"),
    (UI_PROMPT_REGISTER_BEGIN, "UI_PROMPT_REGISTER_BEGIN"),
    (UI_PROMPT_SET_CONTROL_ACTION, "UI_PROMPT_SET_CONTROL_ACTION"),
    (UI_PROMPT_SET_TEXT, "UI_PROMPT_SET_TEXT"),
    (UI_PROMPT_REGISTER_END, "UI_PROMPT_REGISTER_END"),
    (UI_PROMPT_DELETE, "UI_PROMPT_DELETE"),
    (UI_PROMPT_SET_VISIBLE, "UI_PROMPT_SET_VISIBLE"),
    (UI_PROMPT_SET_ENABLED, "UI_PROMPT_SET_ENABLED"),
    (UI_PROMPT_SET_STANDARD_MODE, "UI_PROMPT_SET_STANDARD_MODE"),
    (UI_PROMPT_SET_HOLD_MODE, "UI_PROMPT_SET_HOLD_MODE"),
    (UI_PROMPT_SET_GROUP, "UI_PROMPT_SET_GROUP"),
    (
        UI_PROMPT_GET_GROUP_ID_FOR_TARGET_ENTITY,
        "UI_PROMPT_GET_GROUP_ID_FOR_TARGET_ENTITY",
    ),
    (
        UI_PROMPT_HAS_STANDARD_MODE_COMPLETED,
        "UI_PROMPT_HAS_STANDARD_MODE_COMPLETED",
    ),
    (
        UI_PROMPT_HAS_HOLD_MODE_COMPLETED,
        "UI_PROMPT_HAS_HOLD_MODE_COMPLETED",
    ),
    (VAR_STRING, "VAR_STRING"),
    (DATABINDING_ADD_DATA_CONTAINER, "DATABINDING_ADD_DATA_CONTAINER"),
    (DATABINDING_ADD_DATA_STRING, "DATABINDING_ADD_DATA_STRING"),
    (DATABINDING_WRITE_DATA_STRING, "DATABINDING_WRITE_DATA_STRING"),
    (DATABINDING_ADD_DATA_BOOL, "DATABINDING_ADD_DATA_BOOL"),
    (DATABINDING_WRITE_DATA_BOOL, "DATABINDING_WRITE_DATA_BOOL"),
    (DATABINDING_ADD_DATA_INT, "DATABINDING_ADD_DATA_INT"),
    (DATABINDING_WRITE_DATA_INT, "DATABINDING_WRITE_DATA_INT"),
    (DATABINDING_ADD_DATA_HASH, "DATABINDING_ADD_DATA_HASH"),
    (DATABINDING_ADD_UI_ITEM_LIST, "DATABINDING_ADD_UI_ITEM_LIST"),
    (
        DATABINDING_INSERT_UI_ITEM_TO_LIST_FROM_CONTEXT_STRING_ALIAS,
        "DATABINDING_INSERT_UI_ITEM_TO_LIST_FROM_CONTEXT_STRING_ALIAS",
    ),
    (DATABINDING_REMOVE_DATA_ENTRY, "DATABINDING_REMOVE_DATA_ENTRY"),
    (MONEY_DECREMENT_CASH_BALANCE, "MONEY_DECREMENT_CASH_BALANCE"),
    (MONEY_INCREMENT_CASH_BALANCE, "MONEY_INCREMENT_CASH_BALANCE"),
    (MONEY_GET_CASH_BALANCE, "MONEY_GET_CASH_BALANCE"),
    (GIVE_DELAYED_WEAPON_TO_PED, "GIVE_DELAYED_WEAPON_TO_PED"),
    (REMOVE_ALL_PED_WEAPONS, "REMOVE_ALL_PED_WEAPONS"),
    (REQUEST_MODEL, "REQUEST_MODEL"),
    (DOES_STREAMED_TXD_EXIST, "DOES_STREAMED_TXD_EXIST"),
    (HAS_STREAMED_TXD_LOADED, "HAS_STREAMED_TXD_LOADED"),
    (HAS_MODEL_LOADED, "HAS_MODEL_LOADED"),
    (IS_MODEL_VALID, "IS_MODEL_VALID"),
    (SET_MODEL_AS_NO_LONGER_NEEDED, "SET_MODEL_AS_NO_LONGER_NEEDED"),
    (GET_MODEL_DIMENSIONS, "GET_MODEL_DIMENSIONS"),
    (CREATE_OBJECT, "CREATE_OBJECT"),
    (ATTACH_ENTITY_TO_ENTITY, "ATTACH_ENTITY_TO_ENTITY"),
    (DETACH_ENTITY, "DETACH_ENTITY"),
    (SET_ENTITY_COLLISION, "SET_ENTITY_COLLISION"),
    (SET_ENTITY_AS_MISSION_ENTITY, "SET_ENTITY_AS_MISSION_ENTITY"),
    (REQUEST_NAMED_PTFX_ASSET, "REQUEST_NAMED_PTFX_ASSET"),
    (HAS_NAMED_PTFX_ASSET_LOADED, "HAS_NAMED_PTFX_ASSET_LOADED"),
    (REMOVE_NAMED_PTFX_ASSET, "REMOVE_NAMED_PTFX_ASSET"),
    (CREATE_VEHICLE, "CREATE_VEHICLE"),
    (SET_VEHICLE_FIXED, "SET_VEHICLE_FIXED"),
    (SET_VEHICLE_ENGINE_ON, "SET_VEHICLE_ENGINE_ON"),
    (SET_PED_INTO_VEHICLE, "SET_PED_INTO_VEHICLE"),
    (SET_ENTITY_HEALTH, "SET_ENTITY_HEALTH"),
    (SET_ENTITY_INVINCIBLE, "SET_ENTITY_INVINCIBLE"),
    (FREEZE_ENTITY_POSITION, "FREEZE_ENTITY_POSITION"),
    (SET_ENTITY_VISIBLE, "SET_ENTITY_VISIBLE"),
    (DELETE_ENTITY, "DELETE_ENTITY"),
    (SET_PED_TO_RAGDOLL, "SET_PED_TO_RAGDOLL"),
    (SET_ATTRIBUTE_CORE_VALUE, "SET_ATTRIBUTE_CORE_VALUE"),
    (SET_PLAYER_WANTED_LEVEL, "SET_PLAYER_WANTED_LEVEL"),
    (SET_TIME_SCALE, "SET_TIME_SCALE"),
    (SET_WEATHER_TYPE, "SET_WEATHER_TYPE"),
    (SET_CLOCK_TIME, "SET_CLOCK_TIME"),
    (ANIMPOSTFX_PLAY, "ANIMPOSTFX_PLAY"),
    (ANIMPOSTFX_STOP, "ANIMPOSTFX_STOP"),
    (
        GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD,
        "GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD",
    ),
    (
        START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE,
        "START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE",
    ),
    (START_SHAPE_TEST_SWEPT_SPHERE, "START_SHAPE_TEST_SWEPT_SPHERE"),
    (GET_SHAPE_TEST_RESULT, "GET_SHAPE_TEST_RESULT"),
    (GET_FRAME_TIME, "GET_FRAME_TIME"),
    (GET_FRAME_COUNT, "GET_FRAME_COUNT"),
    (SET_PED_RESET_FLAG, "SET_PED_RESET_FLAG"),
    (GET_PED_NEARBY_PEDS, "GET_PED_NEARBY_PEDS"),
    (GET_PED_NEARBY_VEHICLES, "GET_PED_NEARBY_VEHICLES"),
    (GET_CLOSEST_VEHICLE, "GET_CLOSEST_VEHICLE"),
    (GET_CLOSEST_PED, "GET_CLOSEST_PED"),
    (GET_META_PED_TYPE, "GET_META_PED_TYPE"),
    (GET_SHOP_ITEM_NUM_WEARABLE_STATES, "GET_SHOP_ITEM_NUM_WEARABLE_STATES"),
    (GET_SHOP_ITEM_WEARABLE_STATE_BY_INDEX, "GET_SHOP_ITEM_WEARABLE_STATE_BY_INDEX"),
    (GET_META_PED_COMPONENT_CATEGORY, "GET_META_PED_COMPONENT_CATEGORY"),
    (GET_NUM_COMPONENTS_IN_PED, "GET_NUM_COMPONENTS_IN_PED"),
    (
        GET_SHOP_PED_COMPONENT_AT_INDEX,
        "GET_SHOP_PED_COMPONENT_AT_INDEX",
    ),
    (
        GET_SHOP_PED_COMPONENT_CATEGORY,
        "GET_SHOP_PED_COMPONENT_CATEGORY",
    ),
    (GET_META_PED_ASSET_TINT, "GET_META_PED_ASSET_TINT"),
    (GET_META_PED_ASSET_GUID, "GET_META_PED_ASSET_GUID"),
    (SET_META_PED_TAG, "SET_META_PED_TAG"),
    (APPLY_SHOP_ITEM_TO_PED, "APPLY_SHOP_ITEM_TO_PED"),
    (
        REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
        "REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY",
    ),
    (
        UPDATE_SHOP_ITEM_WEARABLE_STATE,
        "UPDATE_SHOP_ITEM_WEARABLE_STATE",
    ),
    (EQUIP_META_PED_OUTFIT, "EQUIP_META_PED_OUTFIT"),
    (REMOVE_TAG_FROM_META_PED, "REMOVE_TAG_FROM_META_PED"),
    (UPDATE_PED_VARIATION, "UPDATE_PED_VARIATION"),
    (NETWORK_IS_SESSION_STARTED, "NETWORK_IS_SESSION_STARTED"),
    (NETWORK_IS_IN_SESSION, "NETWORK_IS_IN_SESSION"),
    (NETWORK_IS_GAME_IN_PROGRESS, "NETWORK_IS_GAME_IN_PROGRESS"),
];

/// Resolve a canonical RDR2 native symbol (case-insensitive) or hex hash (`0x...`) into `(hash, name)`.
pub fn resolve_native_name_or_hash(input: &str) -> Option<(u64, String)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        let clean: String = hex.chars().filter(|&c| c != '_').collect();
        let hash = u64::from_str_radix(&clean, 16).ok()?;
        let label = RDR2_PHASE1_NATIVE_CATALOG
            .iter()
            .find(|(h, _)| *h == hash)
            .map(|(_, name)| (*name).to_string())
            .unwrap_or_else(|| format!("0x{hash:016X}"));
        return Some((hash, label));
    }
    RDR2_PHASE1_NATIVE_CATALOG
        .iter()
        .find(|(_, name)| name.eq_ignore_ascii_case(trimmed))
        .map(|(h, name)| (*h, (*name).to_string()))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn garment_slot_categories_follow_the_canonical_slot_not_a_private_numbering() {
        let expected: [(GarmentSlotId, &[u32]); 11] = [
            (GarmentSlotId::Hat, &[PED_CATEGORY_HATS]),
            (GarmentSlotId::Eyewear, &[PED_CATEGORY_EYEWEAR]),
            (GarmentSlotId::Mask, &[PED_CATEGORY_MASKS, PED_CATEGORY_MASKS_LARGE]),
            (
                GarmentSlotId::Outerwear,
                &[
                    PED_CATEGORY_COATS_CLOSED,
                    PED_CATEGORY_COATS,
                    PED_CATEGORY_PONCHOS,
                    PED_CATEGORY_CLOAKS,
                ],
            ),
            (GarmentSlotId::Top, &[PED_CATEGORY_SHIRTS_FULL, PED_CATEGORY_DRESSES]),
            (GarmentSlotId::UnderTop, &[]),
            (
                GarmentSlotId::Bottom,
                &[PED_CATEGORY_PANTS, PED_CATEGORY_SKIRTS, PED_CATEGORY_CHAPS],
            ),
            (GarmentSlotId::UnderBottom, &[]),
            (GarmentSlotId::Footwear, &[PED_CATEGORY_BOOTS, PED_CATEGORY_SPURS]),
            (GarmentSlotId::Gloves, &[PED_CATEGORY_GLOVES, PED_CATEGORY_GAUNTLETS]),
            (GarmentSlotId::Accessory, &[]),
        ];
        let mut owner = std::collections::BTreeMap::new();
        for (slot, (expected_slot, cats)) in GarmentSlotId::ALL.into_iter().zip(expected) {
            assert_eq!(slot, expected_slot);
            assert_eq!(rdr2_garment_slot_categories(slot), cats, "{slot:?}");
            for &cat in cats {
                assert_ne!(cat, 0);
                assert!(
                    RDR2_WARDROBE_LAYER_ORDER.contains(&cat),
                    "{slot:?} names a category outside the known wardrobe layers"
                );
                // No category may belong to two slots: removing one garment must never
                // strip another slot's.
                assert_eq!(owner.insert(cat, slot), None, "category {cat:#010X} is shared");
            }
        }
        // The body itself is never a garment.
        for body in [PED_CATEGORY_BODIES_UPPER, PED_CATEGORY_BODIES_LOWER, PED_CATEGORY_HEADS] {
            assert!(!owner.contains_key(&body));
        }
    }

    #[test]
    fn phase1_rdr2_native_catalog_has_no_duplicate_hashes_or_names() {
        let mut hashes = BTreeSet::new();
        let mut names = BTreeSet::new();
        for &(hash, name) in RDR2_PHASE1_NATIVE_CATALOG {
            assert_ne!(hash, 0, "native `{name}` must not have zero hash");
            assert!(
                hashes.insert(hash),
                "duplicate RDR2 native hash 0x{hash:016X} for `{name}`"
            );
            assert!(names.insert(name), "duplicate RDR2 native name `{name}`");
        }
        assert!(hashes.len() >= 60);
    }

    #[test]
    fn joaat_is_case_insensitive() {
        assert_eq!(joaat("WEAPON_REVOLVER_CATTLEMAN"), joaat("weapon_revolver_cattleman"));
        assert_eq!(joaat(""), 0);
        assert_ne!(joaat("A_C_Horse_Morgan_Bay"), joaat("stagecoach01x"));
        assert_eq!(joaat("p_bottlemedicine01x"), 0x8D9A_D9F0);
    }

    #[test]
    fn get_model_dimensions_is_registered_in_catalog() {
        assert_eq!(GET_MODEL_DIMENSIONS, 0xDCB8_DDD5_D054_A7E7);
        assert_eq!(
            resolve_native_name_or_hash("GET_MODEL_DIMENSIONS"),
            Some((GET_MODEL_DIMENSIONS, "GET_MODEL_DIMENSIONS".to_string()))
        );
        assert_eq!(
            resolve_native_name_or_hash("0xDCB8DDD5D054A7E7"),
            Some((GET_MODEL_DIMENSIONS, "GET_MODEL_DIMENSIONS".to_string()))
        );
    }
}
