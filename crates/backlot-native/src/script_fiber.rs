//! Tier 0B live script-fiber hook & native interaction-prompt bridge.
//!
//! Architecture:
//! - Strictly game-agnostic core (`NativePromptBridgeState`, `NativePromptSpec`, `LiveScriptFiberHost`)
//!   that hooks a frequently invoked script-fiber native (e.g. `PLAYER_PED_ID`) via a ±1.5 GiB
//!   relocated x64 trampoline, guarantees original call execution first, prevents re-entrancy via
//!   an atomic guard, deduplicates to once-per-game-frame, and never blocks the game thread.
//! - Game-specific native prompt forwarding for the RDR2 (`rdr2_testbed`) validation profile is
//!   strictly isolated in [`Rdr2NativePromptAdapter`] so `backlot-stage`, `backlot-cast`,
//!   `backlot-sdk`, and `backlot-bridge` remain 100% GTA VI (`rage9`) portable.

use std::sync::{Arc, Mutex};

use crate::{LiveNativeInvoker, LiveWorldProbeSnapshot, ScrNativeCallContext, TrackedActorProbe};

/// Declarative prompt pushed from `UiRegistry` into the live script-fiber native prompt bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativePromptSpec {
    pub id_hash: u64,
    pub label: String,
    pub input_hint: String,
    pub priority: i32,
}

/// Game-agnostic command executed strictly on the host RAGE script fiber.
#[derive(Debug, Clone, PartialEq)]
pub enum NativeFiberCommand {
    ShowSubtitle {
        text: String,
        duration_ms: u32,
    },
    AdjustPlayerCash {
        delta_cents: i32,
    },
    AdjustWorldReputation {
        delta: i32,
    },
    SetActorFollow {
        actor: u32,
        target: u32,
        speed: f32,
        stop_dist_m: f32,
    },
    TaskGoToCoord {
        actor: u32,
        x: f32,
        y: f32,
        z: f32,
        speed: f32,
    },
    ClearActorTasks {
        actor: u32,
    },
    PlayNamedAnim {
        actor: u32,
        anim_dict: String,
        anim_clip: String,
        duration_ms: i32,
        flags: i32,
    },
    /// Apply a canonical Backlot garment slot state transition (`slot: 0..=10`, `state: 0..=3`).
    SetGarmentState {
        actor: u32,
        slot: u8,
        state: u8,
    },
    /// Align two actors at a shared origin and play paired animations (using an engine anim scene
    /// when optional `slot_a`/`slot_b` hints are supplied, or synchronized `TASK_PLAY_ANIM` with
    /// pairwise no-collision, root anchoring, and per-actor alignment offsets).
    PlayPairedAnim {
        actor_a: u32,
        actor_b: u32,
        anim_dict: String,
        clip_a: String,
        clip_b: String,
        playlist: Option<String>,
        slot_a: Option<String>,
        slot_b: Option<String>,
        offset_xyz: [f32; 3],
        heading_offset_deg: f32,
        disable_collision: bool,
    },
    /// Live-adjust alignment offsets `(offset_xyz, heading_offset_deg)` on the active paired clip.
    UpdatePairedNudge {
        offset_xyz: [f32; 3],
        heading_offset_deg: f32,
    },
    /// Mutually pacify two actors on the live script fiber (`clear_combat` stops active fighting).
    SetActorPacified {
        actor_a: u32,
        actor_b: u32,
        pacified: bool,
    },
    /// Restore an actor's default outfit preset.
    RestoreActorOutfit { actor: u32 },
}

/// Shared lock-light state between `LiveBootstrapSession` (20 Hz background thread) and the
/// hooked host RAGE script fiber (once per game frame, non-blocking `try_lock`).
#[derive(Debug, Default)]
pub struct NativePromptBridgeState {
    pub desired_prompts: Vec<NativePromptSpec>,
    pub prompts_revision: u64,
    pub pending_commands: Vec<NativeFiberCommand>,
    pub pending_triggered: Vec<(u64, u32)>,
    pub probe: LiveWorldProbeSnapshot,
    pub fiber_active_logged: bool,
}

impl NativePromptBridgeState {
    /// Replace `desired_prompts` only when the list actually changed (zero churn while idle).
    pub fn sync_prompts(&mut self, next: Vec<NativePromptSpec>) -> bool {
        if self.desired_prompts == next {
            return false;
        }
        self.desired_prompts = next;
        self.prompts_revision = self.prompts_revision.saturating_add(1);
        true
    }
}

/// Canonical RDR2 (RAGE 8 `rdr2_testbed`) native hashes verified against retail `RDR2.exe`.
/// Strictly isolated to the `rdr2_testbed` profile adapter.
pub mod rdr2_hashes {
    pub const PLAYER_ID: u64 = 0x217E_9DC4_8139_933D;
    pub const PLAYER_PED_ID: u64 = 0x0962_7588_9B8E_0EE0;
    pub const GET_PLAYER_INTERACTION_TARGET_ENTITY: u64 = 0x3EE1_F7A8_C32F_24E1;
    pub const GET_PLAYER_TARGET_ENTITY: u64 = 0xA681_7C11_0B83_0EAD;
    pub const GET_FRAME_COUNT: u64 = 0x77DF_A958_FCF1_00C1;
    pub const IS_ENTITY_A_PED: u64 = 0xCF81_7691_2DDA_4EA5;
    pub const GET_ENTITY_COORDS: u64 = 0xA86D_5F06_9399_F44D;
    pub const GET_ENTITY_MODEL: u64 = 0xDA76_A9F3_9210_D365;
    pub const GET_ENTITY_HEALTH: u64 = 0x8236_8787_EA73_C0F7;
    pub const GET_CLOCK_HOURS: u64 = 0xC82C_F208_C2B1_9199;
    pub const GET_CLOCK_MINUTES: u64 = 0x4E16_2231_B823_DBBF;
    pub const GET_CLOCK_SECONDS: u64 = 0xB610_1ABE_62B5_F080;
    pub const MONEY_GET_CASH_BALANCE: u64 = 0x0C02_DABF_A3B9_8176;
    pub const MONEY_INCREMENT_CASH_BALANCE: u64 = 0xBC34_22DC_9166_7621;
    pub const MONEY_DECREMENT_CASH_BALANCE: u64 = 0x466B_C876_9CF2_6A7A;
    pub const STAT_ID_GET_INT: u64 = 0x767F_BC2A_C802_EF3E;
    pub const STAT_ID_SET_INT: u64 = 0xA4DD_F5DF_95E6_5EEE;
    pub const STAT_ID_INCREMENT_INT: u64 = 0x6A01_84E9_04CD_F25E;
    pub const UI_FEED_POST_OBJECTIVE: u64 = 0xCEDB_F17E_FCC0_E4A4;
    pub const TASK_FOLLOW_TO_OFFSET_OF_ENTITY: u64 = 0x304A_E42E_357B_8C7E;
    pub const TASK_GO_TO_COORD_ANY_MEANS: u64 = 0x5BC4_48CB_78FA_3E88;
    pub const CLEAR_PED_TASKS: u64 = 0xE1EF_3C12_16AF_F2CD;
    pub const SET_BLOCKING_OF_NON_TEMPORARY_EVENTS: u64 = 0x9F8A_A94D_6D97_DBF4;
    pub const SET_PED_KEEP_TASK: u64 = 0x971D_3876_0FBC_02EF;
    pub const REQUEST_ANIM_DICT: u64 = 0xA862_A2AD_321F_94B4;
    pub const HAS_ANIM_DICT_LOADED: u64 = 0x27FF_6FE8_009B_40CA;
    pub const TASK_PLAY_ANIM: u64 = 0xEA47_FE37_1916_5B94;
    pub const VAR_STRING: u64 = 0xFA92_5AC0_0EB8_30B9;
    pub const GET_ENTITY_HEADING: u64 = 0xC230_DD95_6E2F_5507;
    pub const SET_ENTITY_COORDS_AND_HEADING: u64 = 0x203B_EFFD_BE12_E96A;
    pub const SET_ENTITY_NO_COLLISION_ENTITY: u64 = 0xA53E_D552_0C07_654A;
    pub const FREEZE_ENTITY_POSITION: u64 = 0x7D9E_FB7A_D6B1_9754;
    pub const CLEAR_PED_SECONDARY_TASK: u64 = 0x176C_E0A8_F20C_2C14;
    pub const PLAY_SOUND_FRONTEND: u64 = 0x67C5_40AA_08E4_A6F5;
    pub const REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY: u64 = 0xDF63_1E4B_CE1B_1FC4;
    pub const REMOVE_TAG_FROM_META_PED: u64 = 0xD710_A500_7C2A_C539;
    pub const UPDATE_PED_VARIATION: u64 = 0xCC8C_A3E8_8256_E58F;
    pub const EQUIP_META_PED_OUTFIT_PRESET: u64 = 0x77FF_8D35_EEC6_BBC4;
    pub const CREATE_ANIM_SCENE: u64 = 0x1FCA_98E3_3C14_37B3;
    pub const SET_ANIM_SCENE_ORIGIN: u64 = 0x0208_94BF_17A0_2EF2;
    pub const SET_ANIM_SCENE_ENTITY: u64 = 0x8B72_0AD4_51CA_2AB3;
    pub const LOAD_ANIM_SCENE: u64 = 0xAF06_8580_194D_9DC7;
    pub const IS_ANIM_SCENE_LOADED: u64 = 0x4771_22B8_D05E_7968;
    pub const START_ANIM_SCENE: u64 = 0xF4D9_4AF7_6176_8700;
    pub const DELETE_ANIM_SCENE: u64 = 0x84EE_DB2C_6E65_0000;
    pub const DOES_ENTITY_WITH_ID_EXIST_IN_ANIM_SCENE: u64 = 0x6F1F_0B17_1093_09DA;
    pub const DOES_ANIM_SCENE_PLAY_LIST_EXIST: u64 = 0xA901_6536_015D_E29D;
    pub const REQUEST_ANIM_SCENE_PLAY_LIST: u64 = 0xDF7B_5144_E25C_D3FE;
    pub const IS_ANIM_SCENE_PLAYBACK_LIST_PHASE_LOADED: u64 = 0x23E3_3CB9_F4A3_F547;
    pub const SET_ANIM_SCENE_PLAYBACK_LIST: u64 = 0xAB5E_7CAB_074D_6B84;

    /// JOAAT("ADD_REASON_DEFAULT") used by `_MONEY_INCREMENT_CASH_BALANCE`.
    pub const ADD_REASON_DEFAULT: u32 = backlot_bridge::joaat("ADD_REASON_DEFAULT");
    /// JOAAT("honor_current") Story Mode Honor stat base hash.
    pub const STAT_HONOR_CURRENT: u32 = backlot_bridge::joaat("honor_current");

    pub const UI_PROMPT_REGISTER_BEGIN: u64 = 0x04F9_7DE4_5A51_9419;
    pub const UI_PROMPT_REGISTER_END: u64 = 0xF7AA_2696_A22A_D8B9;
    pub const UI_PROMPT_SET_CONTROL_ACTION: u64 = 0xB535_2B74_94A0_8258;
    pub const UI_PROMPT_SET_TEXT: u64 = 0x5DD0_2A83_1842_0DD7;
    pub const UI_PROMPT_SET_GROUP: u64 = 0x2F11_D3A2_5416_9EA4;
    pub const UI_PROMPT_GET_GROUP_ID_FOR_TARGET_ENTITY: u64 = 0xB796_970B_D125_FCE8;
    pub const UI_PROMPT_SET_ENABLED: u64 = 0x8A0F_B4D0_3A63_0D21;
    pub const UI_PROMPT_SET_VISIBLE: u64 = 0x7121_5ACC_FDE0_75EE;
    pub const UI_PROMPT_SET_STANDARD_MODE: u64 = 0xCC66_5679_9977_741B;
    pub const UI_PROMPT_HAS_STANDARD_MODE_COMPLETED: u64 = 0xC92A_C953_F0A9_82AE;
    pub const UI_PROMPT_DELETE: u64 = 0x00ED_E88D_4D13_CF59;

    /// Non-clashing RDR2 focus-NPC control hashes (keeps native Greet [R] & Antagonize [F] intact).
    pub const CONTROL_SLOTS: [u32; 5] = [
        0x760A_9C6F, // INPUT_INTERACT_OPTION1 (G)
        0x8454_3902, // INPUT_INTERACT_OPTION2 (H)
        0xD51B_784F, // INPUT_CONTEXT_Y (E)
        0xF383_0D8E, // INPUT_OPEN_JOURNAL (J)
        0x4CC0_E2FE, // INPUT_OPEN_SATCHEL_MENU (B)
    ];

    /// Map a user-configured or plugin-suggested key hint (e.g. `"G"`, `"H"`, `"E"`, `"J"`, `"B"`,
    /// `"Q"`, `"C"`, `"V"`, `"X"`, `"L"`, `"N"`, `"T"`, `"Z"`) to its non-clashing RDR2 native
    /// control hash. Returns `None` for `"Auto"` or unrecognized hints so the adapter falls back
    /// cleanly to the next unused slot in [`CONTROL_SLOTS`].
    pub fn resolve_control_hash_for_hint(hint: &str) -> Option<u32> {
        match hint.trim().to_ascii_uppercase().as_str() {
            "G" => Some(0x760A_9C6F), // INPUT_INTERACT_OPTION1
            "H" => Some(0x8454_3902), // INPUT_INTERACT_OPTION2
            "E" => Some(0xD51B_784F), // INPUT_CONTEXT_Y
            "J" => Some(0xF383_0D8E), // INPUT_OPEN_JOURNAL
            "B" => Some(0x4CC0_E2FE), // INPUT_OPEN_SATCHEL_MENU
            "Q" => Some(0xDE79_4E3E), // INPUT_COVER
            "C" => Some(0x9959_A6F0), // INPUT_LOOK_BEHIND
            "V" => Some(0x7F8D_09B8), // INPUT_NEXT_CAMERA
            "X" => Some(0xD596_CFB0), // INPUT_GAME_MENU_EXTRA_OPTION
            "L" => Some(0x80F2_8E95), // INPUT_PLAYER_MENU
            "N" => Some(0x4BC9_DABB), // INPUT_PUSH_TO_TALK
            "T" => Some(0x9720_FCEE), // INPUT_MP_TEXT_CHAT_ALL
            "Z" => Some(0x5110_4035), // INPUT_FRONTEND_LT
            _ => None,
        }
    }

    /// Unbound controls used when a prompt names its own keyboard key.
    /// They keep the prompt registered without taking a G/H/E/J/B slot.
    pub const UNBOUND_CONTEXT: u32 = 0xB73B_CA77; // INPUT_CONTEXT
    pub const UNBOUND_CONTEXT_SECONDARY: u32 = 0xF19B_E385; // INPUT_CONTEXT_SECONDARY

    pub const REQUIRED_NATIVES: &[u64] = &[
        PLAYER_ID,
        PLAYER_PED_ID,
        GET_PLAYER_INTERACTION_TARGET_ENTITY,
        GET_FRAME_COUNT,
        IS_ENTITY_A_PED,
        VAR_STRING,
        UI_PROMPT_REGISTER_BEGIN,
        UI_PROMPT_REGISTER_END,
        UI_PROMPT_SET_CONTROL_ACTION,
        UI_PROMPT_SET_TEXT,
        UI_PROMPT_SET_GROUP,
        UI_PROMPT_GET_GROUP_ID_FOR_TARGET_ENTITY,
        UI_PROMPT_SET_ENABLED,
        UI_PROMPT_SET_VISIBLE,
        UI_PROMPT_SET_STANDARD_MODE,
        UI_PROMPT_HAS_STANDARD_MODE_COMPLETED,
        UI_PROMPT_DELETE,
    ];
}

#[derive(Debug)]
struct ActiveNativePrompt {
    prompt_id_hash: u64,
    native_handle: i32,
    /// Windows virtual key polled directly when `input_hint` names `<` or `>`.
    direct_vk: Option<i32>,
    vk_was_down: bool,
    /// Null-terminated label kept alive for the lifetime of the native prompt.
    _label_cstr: Vec<u8>,
}

/// `<` / `,` is the comma key (Shift types `<`). `>` / `.` is the period key.
fn direct_key_vk(hint: &str) -> Option<i32> {
    match hint.trim() {
        "<" | "," => Some(0xBC), // VK_OEM_COMMA
        ">" | "." => Some(0xBE), // VK_OEM_PERIOD
        _ => None,
    }
}

/// Sentinel prompt ID hash used by automatic `More...` focus-prompt pagination.
pub const MORE_PROMPTS_SENTINEL_HASH: u64 = 0x424C_4D4F_5245_0001;
/// Maximum simultaneous mod rows shown alongside native Greet + Antagonize (~5 total rows).
pub const MAX_VISIBLE_MOD_PROMPTS: usize = 3;

/// Compute the visible prompt slice for `page` given `all_prompts` and `max_visible_slots` (`>= 2`).
/// When `all_prompts.len() <= max_visible_slots`, returns all prompts directly with no `More...` row.
/// Otherwise returns `(max_visible_slots - 1)` prompts for `page` plus a synthetic `More... (p/N)` row.
pub fn paginate_prompts(
    all_prompts: &[NativePromptSpec],
    page: usize,
    max_visible_slots: usize,
) -> (Vec<NativePromptSpec>, usize) {
    let cap = max_visible_slots.max(2);
    if all_prompts.len() <= cap {
        return (all_prompts.to_vec(), 1);
    }
    let per_page = cap - 1;
    let total_pages = all_prompts.len().div_ceil(per_page);
    let safe_page = page % total_pages;
    let start = safe_page * per_page;
    let end = (start + per_page).min(all_prompts.len());
    let mut out = all_prompts[start..end].to_vec();
    out.push(NativePromptSpec {
        id_hash: MORE_PROMPTS_SENTINEL_HASH,
        label: format!("More... ({}/{})", safe_page + 1, total_pages),
        input_hint: String::new(),
        priority: i32::MIN,
    });
    (out, total_pages)
}

fn control_hash_for(hint: &str, used_controls: &[u32]) -> Option<u32> {
    match hint.trim() {
        "<" | "," | ">" | "." => {
            // Prefer a visible bound control slot so RDR2's Scaleform box never hides the row,
            // while direct VK polling (`direct_vk`) still listens to `<` / `>`.
            rdr2_hashes::CONTROL_SLOTS
                .iter()
                .copied()
                .find(|h| !used_controls.contains(h))
                .or_else(|| {
                    Some(if matches!(hint.trim(), "<" | ",") {
                        rdr2_hashes::UNBOUND_CONTEXT
                    } else {
                        rdr2_hashes::UNBOUND_CONTEXT_SECONDARY
                    })
                })
        }
        other => {
            if let Some(preferred) = rdr2_hashes::resolve_control_hash_for_hint(other) {
                if !used_controls.contains(&preferred) {
                    return Some(preferred);
                }
            }
            rdr2_hashes::CONTROL_SLOTS
                .iter()
                .copied()
                .find(|h| !used_controls.contains(h))
        }
    }
}

#[allow(unsafe_code)]
fn vk_is_down(vk: i32) -> bool {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn GetAsyncKeyState(vkey: i32) -> i16;
        }
        let state = unsafe { GetAsyncKeyState(vk) };
        (state as u16 & 0x8000) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = vk;
        false
    }
}

#[derive(Debug)]
struct PendingAnimRequest {
    actor: u32,
    dict_cstr: Vec<u8>,
    clip_cstr: Vec<u8>,
    duration_ms: i32,
    flags: i32,
    frames_remaining: u32,
}

#[derive(Debug)]
struct PendingPairedAnim {
    actor_a: u32,
    actor_b: u32,
    dict_cstr: Vec<u8>,
    playlist_cstr: Option<Vec<u8>>,
    slot_a: Option<String>,
    slot_b: Option<String>,
    clip_a: String,
    clip_b: String,
    offset_xyz: [f32; 3],
    heading_offset_deg: f32,
    disable_collision: bool,
    scene: i32,
    bound: bool,
    frames_remaining: u32,
}

#[derive(Debug, Clone, Copy)]
struct ActivePairedFallback {
    actor_a: u32,
    actor_b: u32,
    origin_xyz: [f32; 3],
    base_heading_deg: f32,
    offset_xyz: [f32; 3],
    heading_offset_deg: f32,
    collision_disabled: bool,
}

#[derive(Debug)]
struct LiveAnimScene {
    actor_a: u32,
    actor_b: u32,
    scene: i32,
}

/// Maps canonical Backlot `GarmentSlot` (`0..=10`) to RDR2 ped component category hashes.
/// Strictly isolated to the `rdr2_testbed` adapter.
fn rdr2_categories_for_garment_slot(slot: u8) -> &'static [u32] {
    match slot {
        0 => &[0x9925_C067],                                                 // hat
        1 => &[0x05E4_7CA6],                                                 // eyewear
        2 => &[0x7505_EF42],                                                 // mask
        3 => &[0xE06D_30CE, 0x0662_AC34, 0x3C1A_74CD, 0xAF14_310B, 0x485E_E834], // outerwear (coats/cloaks/ponchos/vests)
        4 => &[0x2026_C46D, 0xA292_6F9B, 0x5FC2_9285, 0x7A96_FACA],          // top (shirts/dresses/neckwear)
        5 => &[0x2026_C46D],                                                 // under_top
        6 => &[0x1D4C_528A, 0xA0E3_AB7F, 0xA292_6F9B, 0x3107_499B, 0x76F0_E272], // bottom (pants/skirts/dresses/chaps/aprons)
        7 => &[0x1D4C_528A, 0xA0E3_AB7F],                                    // under_bottom
        8 => &[0x777E_C6EF, 0x514A_DCEA],                                    // footwear (boots/spats)
        9 => &[0xEABE_0032],                                                 // gloves
        10 => &[0x9B2C_8B89, 0xA6D1_34C6, 0x877A_2CF7, 0x9450_4D26],         // accessory (gunbelts/belts/suspenders/satchels)
        _ => &[],
    }
}

/// Isolated `rdr2_testbed` native bottom-right NPC focus-prompt & world-bridge adapter running
/// strictly on the RDR2 script fiber.
#[derive(Debug, Default)]
pub struct Rdr2NativePromptAdapter {
    last_frame: i32,
    active_target_entity: i32,
    active_group_id: i32,
    applied_revision: u64,
    trigger_cooldown_frames: u32,
    slow_poll_counter: u32,
    cached_time_of_day_sec: u32,
    cached_cash_cents: i64,
    cached_reputation: i32,
    active_prompts: Vec<ActiveNativePrompt>,
    prompt_page: usize,
    prompt_total_pages: usize,
    pending_anims: Vec<PendingAnimRequest>,
    pending_scenes: Vec<PendingPairedAnim>,
    live_scenes: Vec<LiveAnimScene>,
    active_paired: Option<ActivePairedFallback>,
    /// Actors whose garments were modified via `SetGarmentState`, preventing accidental preset-0 resets.
    stripped_actors: std::collections::BTreeMap<u32, Vec<u8>>,
    /// Active NPCs currently tasked via `SetActorFollow`/`TaskGoToCoord`/`PlayNamedAnim`
    /// so `host.query_actor(actor)` remains live even after the player stops focusing them.
    tracked_actors: Vec<u32>,
    /// Keep the most recent subtitle C-string alive until replaced.
    last_subtitle_cstr: Vec<u8>,
}

/// Compute `actor_b`'s world `(coords, heading_deg)` from `actor_a`'s `(origin, heading_deg)`
/// and local offsets `(offset_xyz: [right_m, forward_m, up_m], heading_offset_deg)`.
pub fn compute_paired_actor_b_pose(
    origin_xyz: [f32; 3],
    base_heading_deg: f32,
    offset_xyz: [f32; 3],
    heading_offset_deg: f32,
) -> ([f32; 3], f32) {
    let rad = base_heading_deg.to_radians();
    // In RAGE world space, heading 0 faces +Y (`forward = (-sin(h), cos(h))`, `right = (cos(h), sin(h))`).
    let sin_h = rad.sin();
    let cos_h = rad.cos();
    let ox = if offset_xyz[0].is_finite() { offset_xyz[0] } else { 0.0 };
    let oy = if offset_xyz[1].is_finite() { offset_xyz[1] } else { 0.0 };
    let oz = if offset_xyz[2].is_finite() { offset_xyz[2] } else { 0.0 };
    let wx = origin_xyz[0] + ox * cos_h - oy * sin_h;
    let wy = origin_xyz[1] + ox * sin_h + oy * cos_h;
    let wz = origin_xyz[2] + oz;
    let dh = if heading_offset_deg.is_finite() {
        heading_offset_deg
    } else {
        0.0
    };
    let h = (base_heading_deg + dh).rem_euclid(360.0);
    ([wx, wy, wz], h)
}

const LITERAL_STRING_CSTR: &[u8] = b"LITERAL_STRING\0";

fn cstring_bytes(text: &str) -> Option<Vec<u8>> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.retain(|&b| b != 0);
    if bytes.is_empty() {
        return None;
    }
    bytes.push(0);
    Some(bytes)
}

impl Rdr2NativePromptAdapter {
    pub fn new() -> Self {
        Self {
            last_frame: -1,
            ..Self::default()
        }
    }

    pub fn active_prompt_count(&self) -> usize {
        self.active_prompts.len()
    }

    /// Delete every active native RDR2 prompt handle cleanly.
    pub fn clear_all_prompts(&mut self, invoker: &mut LiveNativeInvoker) {
        for p in self.active_prompts.drain(..) {
            if p.native_handle != 0 {
                let mut ctx = ScrNativeCallContext::new();
                ctx.push_i32(p.native_handle);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::UI_PROMPT_DELETE, &mut ctx);
            }
        }
        self.active_target_entity = 0;
        self.active_group_id = 0;
    }

    /// Execute one deduplicated per-frame tick strictly on the active RDR2 script fiber.
    pub fn tick_on_fiber(
        &mut self,
        invoker: &mut LiveNativeInvoker,
        shared: &Arc<Mutex<NativePromptBridgeState>>,
        player_ped_handle: u32,
    ) {
        // Deduplicate to strictly once per game frame.
        let mut frame_ctx = ScrNativeCallContext::new();
        if invoker.invoke_on_fiber(rdr2_hashes::GET_FRAME_COUNT, &mut frame_ctx) {
            let frame = frame_ctx.result_i32();
            if frame == self.last_frame {
                return;
            }
            self.last_frame = frame;
        }

        if self.trigger_cooldown_frames > 0 {
            self.trigger_cooldown_frames -= 1;
        }

        // Query PLAYER_ID() -> currently focused interaction/target NPC entity.
        let mut pid_ctx = ScrNativeCallContext::new();
        if !invoker.invoke_on_fiber(rdr2_hashes::PLAYER_ID, &mut pid_ctx) {
            return;
        }
        let player_id = pid_ctx.result_i32();

        let target_entity = self.query_focused_ped(invoker, player_id, player_ped_handle as i32);

        // Query live player & focused-NPC coords, model hash, and health.
        let (player_coords, player_model, player_health) =
            self.query_entity_basics(invoker, player_ped_handle as i32);
        let (focused_coords, focused_model, focused_health) = if target_entity > 0 {
            self.query_entity_basics(invoker, target_entity)
        } else {
            ([0.0; 3], 0, 1.0)
        };

        // Advance any queued anim-dict streaming requests waiting for HAS_ANIM_DICT_LOADED.
        self.step_pending_anims(invoker);
        self.step_pending_scenes(invoker);

        // Non-blocking try_lock: never stall RDR2's script fiber.
        let Ok(mut state) = shared.try_lock() else {
            return;
        };

        // Drain & execute queued native commands (subtitles, cash, Honor, follow, anims).
        let pending_cmds = std::mem::take(&mut state.pending_commands);
        let mut refresh_stats_now = self.slow_poll_counter == 0;
        for cmd in pending_cmds {
            if matches!(
                cmd,
                NativeFiberCommand::AdjustPlayerCash { .. }
                    | NativeFiberCommand::AdjustWorldReputation { .. }
            ) {
                refresh_stats_now = true;
            }
            self.execute_command_on_fiber(invoker, cmd, player_ped_handle);
        }

        // Poll tracked active actors (e.g. followers) so Lua can query distance/health after lock-off.
        state.probe.tracked_actors.clear();
        let mut keep_idx = 0usize;
        while keep_idx < self.tracked_actors.len() {
            let ent = self.tracked_actors[keep_idx];
            if ent == 0 || ent == player_ped_handle {
                self.tracked_actors.swap_remove(keep_idx);
                continue;
            }
            if ent as i32 == target_entity {
                keep_idx += 1;
                continue;
            }
            let (coords, model, health_norm) = self.query_entity_basics(invoker, ent as i32);
            if model == 0 && coords == [0.0; 3] {
                self.tracked_actors.swap_remove(keep_idx);
                continue;
            }
            state.probe.tracked_actors.push(TrackedActorProbe {
                handle: ent,
                model_hash: model,
                health_norm,
                coords,
            });
            keep_idx += 1;
        }

        // Poll time-of-day, cash balance, and Story Honor at ~4 Hz (or immediately after mutations).
        if refresh_stats_now {
            self.refresh_slow_world_stats(invoker);
        }
        self.slow_poll_counter = (self.slow_poll_counter + 1) % 15;

        state.probe.player_ped_handle = player_ped_handle;
        state.probe.player_model_hash = player_model;
        state.probe.player_health_norm = player_health;
        state.probe.player_coords = player_coords;
        state.probe.focused_entity_handle = target_entity.max(0) as u32;
        state.probe.focused_model_hash = focused_model;
        state.probe.focused_health_norm = focused_health;
        state.probe.focused_coords = focused_coords;
        state.probe.time_of_day_sec = self.cached_time_of_day_sec;
        state.probe.player_cash_cents = self.cached_cash_cents;
        state.probe.world_reputation = self.cached_reputation;
        state.probe.invoked_ticks = state.probe.invoked_ticks.saturating_add(1);

        if target_entity <= 0 {
            if !self.active_prompts.is_empty() {
                self.clear_all_prompts(invoker);
            }
            state.probe.active_native_prompts = 0;
            return;
        }

        // Retrieve the target NPC's native interaction lock-on prompt group.
        let mut grp_ctx = ScrNativeCallContext::new();
        grp_ctx.push_i32(target_entity);
        let group_id = if invoker.invoke_on_fiber(
            rdr2_hashes::UI_PROMPT_GET_GROUP_ID_FOR_TARGET_ENTITY,
            &mut grp_ctx,
        ) {
            grp_ctx.result_i32()
        } else {
            0
        };

        if group_id == 0 {
            if !self.active_prompts.is_empty() {
                self.clear_all_prompts(invoker);
            }
            state.probe.active_native_prompts = 0;
            return;
        }

        // Rebuild native prompts when focused NPC, group, or Backlot prompt registry changed.
        if target_entity != self.active_target_entity
            || group_id != self.active_group_id
            || state.prompts_revision != self.applied_revision
        {
            if target_entity != self.active_target_entity
                || state.prompts_revision != self.applied_revision
            {
                self.prompt_page = 0;
            }
            self.applied_revision = state.prompts_revision;
            self.rebuild_visible_prompts(invoker, &state.desired_prompts, target_entity, group_id);
        }

        // Poll each active native prompt for completion (player pressed the bottom-right key).
        if self.trigger_cooldown_frames == 0 {
            let mut turn_page = false;
            for p in &mut self.active_prompts {
                let mut fired = false;
                if let Some(vk) = p.direct_vk {
                    let down = vk_is_down(vk);
                    fired = down && !p.vk_was_down;
                    p.vk_was_down = down;
                }
                if !fired {
                    let mut chk_ctx = ScrNativeCallContext::new();
                    chk_ctx.push_i32(p.native_handle);
                    chk_ctx.push_i32(0);
                    fired = invoker.invoke_on_fiber(
                        rdr2_hashes::UI_PROMPT_HAS_STANDARD_MODE_COMPLETED,
                        &mut chk_ctx,
                    ) && chk_ctx.result_bool();
                }
                if fired {
                    if p.prompt_id_hash == MORE_PROMPTS_SENTINEL_HASH {
                        turn_page = true;
                    } else {
                        state
                            .pending_triggered
                            .push((p.prompt_id_hash, target_entity as u32));
                    }
                    self.trigger_cooldown_frames = 15;
                    break;
                }
            }
            if turn_page {
                let total = self.prompt_total_pages.max(1);
                self.prompt_page = (self.prompt_page + 1) % total;
                self.rebuild_visible_prompts(
                    invoker,
                    &state.desired_prompts,
                    target_entity,
                    group_id,
                );
            }
        }

        state.probe.active_native_prompts = self.active_prompts.len();
    }

    fn rebuild_visible_prompts(
        &mut self,
        invoker: &mut LiveNativeInvoker,
        desired: &[NativePromptSpec],
        target_entity: i32,
        group_id: i32,
    ) {
        self.clear_all_prompts(invoker);
        self.active_target_entity = target_entity;
        self.active_group_id = group_id;
        let (page_specs, total_pages) =
            paginate_prompts(desired, self.prompt_page, MAX_VISIBLE_MOD_PROMPTS);
        self.prompt_total_pages = total_pages;

        let mut used_controls: Vec<u32> = Vec::with_capacity(MAX_VISIBLE_MOD_PROMPTS);
        for spec in &page_specs {
            let Some(control_hash) = control_hash_for(&spec.input_hint, &used_controls) else {
                continue;
            };
            used_controls.push(control_hash);
            if let Some(created) =
                self.register_single_prompt(invoker, spec, group_id, control_hash)
            {
                self.active_prompts.push(created);
            }
        }
    }

    fn query_focused_ped(
        &self,
        invoker: &mut LiveNativeInvoker,
        player_id: i32,
        player_ped: i32,
    ) -> i32 {
        let mut ent: i32 = 0;
        let mut ctx = ScrNativeCallContext::new();
        ctx.push_i32(player_id);
        ctx.push_u64((&mut ent as *mut i32) as usize as u64);
        ctx.push_bool(true);
        ctx.push_bool(true);
        let mut found = invoker.invoke_on_fiber(
            rdr2_hashes::GET_PLAYER_INTERACTION_TARGET_ENTITY,
            &mut ctx,
        ) && ctx.result_bool()
            && ent > 0;

        if !found {
            ent = 0;
            let mut ctx2 = ScrNativeCallContext::new();
            ctx2.push_i32(player_id);
            ctx2.push_u64((&mut ent as *mut i32) as usize as u64);
            found = invoker.invoke_on_fiber(rdr2_hashes::GET_PLAYER_TARGET_ENTITY, &mut ctx2)
                && ctx2.result_bool()
                && ent > 0;
        }

        if !found || ent == player_ped {
            return 0;
        }

        let mut ped_ctx = ScrNativeCallContext::new();
        ped_ctx.push_i32(ent);
        if invoker.invoke_on_fiber(rdr2_hashes::IS_ENTITY_A_PED, &mut ped_ctx)
            && ped_ctx.result_bool()
        {
            ent
        } else {
            0
        }
    }

    fn register_single_prompt(
        &self,
        invoker: &mut LiveNativeInvoker,
        spec: &NativePromptSpec,
        group_id: i32,
        control_hash: u32,
    ) -> Option<ActiveNativePrompt> {
        let mut begin_ctx = ScrNativeCallContext::new();
        if !invoker.invoke_on_fiber(rdr2_hashes::UI_PROMPT_REGISTER_BEGIN, &mut begin_ctx) {
            return None;
        }
        let handle = begin_ctx.result_i32();
        if handle == 0 {
            return None;
        }

        let direct_vk = direct_key_vk(&spec.input_hint);
        let mut ctrl_ctx = ScrNativeCallContext::new();
        ctrl_ctx.push_i32(handle);
        ctrl_ctx.push_u64(u64::from(control_hash));
        let _ = invoker.invoke_on_fiber(rdr2_hashes::UI_PROMPT_SET_CONTROL_ACTION, &mut ctrl_ctx);

        let mut label_cstr = if direct_vk.is_some() && !spec.label.contains('[') {
            format!("{} [{}]", spec.label, spec.input_hint.trim()).into_bytes()
        } else {
            spec.label.as_bytes().to_vec()
        };
        label_cstr.retain(|&b| b != 0);
        if label_cstr.is_empty() {
            label_cstr.extend_from_slice(b"Interact");
        }
        label_cstr.push(0);

        let mut var_ctx = ScrNativeCallContext::new();
        var_ctx.push_i32(10);
        var_ctx.push_u64(LITERAL_STRING_CSTR.as_ptr() as usize as u64);
        var_ctx.push_u64(label_cstr.as_ptr() as usize as u64);
        if invoker.invoke_on_fiber(rdr2_hashes::VAR_STRING, &mut var_ctx) {
            let var_str_ptr = var_ctx.result_u64();
            if var_str_ptr != 0 {
                let mut txt_ctx = ScrNativeCallContext::new();
                txt_ctx.push_i32(handle);
                txt_ctx.push_u64(var_str_ptr);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::UI_PROMPT_SET_TEXT, &mut txt_ctx);
            }
        }

        let mut mode_ctx = ScrNativeCallContext::new();
        mode_ctx.push_i32(handle);
        mode_ctx.push_bool(true);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::UI_PROMPT_SET_STANDARD_MODE, &mut mode_ctx);

        let mut grp_ctx = ScrNativeCallContext::new();
        grp_ctx.push_i32(handle);
        grp_ctx.push_i32(group_id);
        grp_ctx.push_i32(0);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::UI_PROMPT_SET_GROUP, &mut grp_ctx);

        let mut end_ctx = ScrNativeCallContext::new();
        end_ctx.push_i32(handle);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::UI_PROMPT_REGISTER_END, &mut end_ctx);

        let mut en_ctx = ScrNativeCallContext::new();
        en_ctx.push_i32(handle);
        en_ctx.push_bool(true);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::UI_PROMPT_SET_ENABLED, &mut en_ctx);

        let mut vis_ctx = ScrNativeCallContext::new();
        vis_ctx.push_i32(handle);
        vis_ctx.push_bool(true);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::UI_PROMPT_SET_VISIBLE, &mut vis_ctx);

        Some(ActiveNativePrompt {
            prompt_id_hash: spec.id_hash,
            native_handle: handle,
            direct_vk,
            vk_was_down: direct_vk.is_some_and(vk_is_down),
            _label_cstr: label_cstr,
        })
    }

    fn query_entity_basics(&self, invoker: &mut LiveNativeInvoker, ent: i32) -> ([f32; 3], u32, f32) {
        if ent <= 0 {
            return ([0.0; 3], 0, 1.0);
        }
        let mut coords_ctx = ScrNativeCallContext::new();
        coords_ctx.push_i32(ent);
        coords_ctx.push_bool(true);
        coords_ctx.push_bool(false);
        let coords = if invoker.invoke_on_fiber(rdr2_hashes::GET_ENTITY_COORDS, &mut coords_ctx) {
            coords_ctx.result_vec3()
        } else {
            [0.0; 3]
        };

        let mut model_ctx = ScrNativeCallContext::new();
        model_ctx.push_i32(ent);
        let model = if invoker.invoke_on_fiber(rdr2_hashes::GET_ENTITY_MODEL, &mut model_ctx) {
            model_ctx.result_u64() as u32
        } else {
            0
        };

        let mut hp_ctx = ScrNativeCallContext::new();
        hp_ctx.push_i32(ent);
        let hp_norm = if invoker.invoke_on_fiber(rdr2_hashes::GET_ENTITY_HEALTH, &mut hp_ctx) {
            let hp = hp_ctx.result_i32().max(0) as f32;
            (hp / 200.0).clamp(0.0, 1.0)
        } else {
            1.0
        };

        (coords, model, hp_norm)
    }

    fn refresh_slow_world_stats(&mut self, invoker: &mut LiveNativeInvoker) {
        let mut h_ctx = ScrNativeCallContext::new();
        let mut m_ctx = ScrNativeCallContext::new();
        let mut s_ctx = ScrNativeCallContext::new();
        if invoker.invoke_on_fiber(rdr2_hashes::GET_CLOCK_HOURS, &mut h_ctx)
            && invoker.invoke_on_fiber(rdr2_hashes::GET_CLOCK_MINUTES, &mut m_ctx)
            && invoker.invoke_on_fiber(rdr2_hashes::GET_CLOCK_SECONDS, &mut s_ctx)
        {
            let h = h_ctx.result_i32().clamp(0, 23) as u32;
            let m = m_ctx.result_i32().clamp(0, 59) as u32;
            let s = s_ctx.result_i32().clamp(0, 59) as u32;
            self.cached_time_of_day_sec = h * 3600 + m * 60 + s;
        }

        let mut cash_ctx = ScrNativeCallContext::new();
        if invoker.invoke_on_fiber(rdr2_hashes::MONEY_GET_CASH_BALANCE, &mut cash_ctx) {
            self.cached_cash_cents = i64::from(cash_ctx.result_i32());
        }

        let mut stat_id: [u64; 2] = [u64::from(rdr2_hashes::STAT_HONOR_CURRENT), 0];
        let mut cur_honor: i32 = 0;
        let mut rep_ctx = ScrNativeCallContext::new();
        rep_ctx.push_u64(stat_id.as_mut_ptr() as usize as u64);
        rep_ctx.push_u64((&mut cur_honor as *mut i32) as usize as u64);
        if invoker.invoke_on_fiber(rdr2_hashes::STAT_ID_GET_INT, &mut rep_ctx)
            && rep_ctx.result_bool()
        {
            self.cached_reputation = cur_honor;
        }
    }

    fn track_actor(&mut self, actor: u32, player_ped_handle: u32) {
        if actor == 0 || actor == player_ped_handle || self.tracked_actors.contains(&actor) {
            return;
        }
        if self.tracked_actors.len() >= 16 {
            self.tracked_actors.remove(0);
        }
        self.tracked_actors.push(actor);
    }

    fn execute_command_on_fiber(
        &mut self,
        invoker: &mut LiveNativeInvoker,
        cmd: NativeFiberCommand,
        player_ped_handle: u32,
    ) {
        match cmd {
            NativeFiberCommand::ShowSubtitle { text, duration_ms } => {
                let mut cstr = text.into_bytes();
                cstr.retain(|&b| b != 0);
                if cstr.is_empty() {
                    return;
                }
                cstr.push(0);
                self.last_subtitle_cstr = cstr;

                let mut var_ctx = ScrNativeCallContext::new();
                var_ctx.push_i32(10);
                var_ctx.push_u64(LITERAL_STRING_CSTR.as_ptr() as usize as u64);
                var_ctx.push_u64(self.last_subtitle_cstr.as_ptr() as usize as u64);
                if invoker.invoke_on_fiber(rdr2_hashes::VAR_STRING, &mut var_ctx) {
                    let var_str_ptr = var_ctx.result_u64();
                    if var_str_ptr != 0 {
                        let mut s1: [u64; 4] = [u64::from(duration_ms), 0, 0, 0];
                        let mut s2: [u64; 4] = [0, var_str_ptr, 0, 0];
                        let mut feed_ctx = ScrNativeCallContext::new();
                        feed_ctx.push_u64(s1.as_mut_ptr() as usize as u64);
                        feed_ctx.push_u64(s2.as_mut_ptr() as usize as u64);
                        feed_ctx.push_bool(true);
                        let _ = invoker
                            .invoke_on_fiber(rdr2_hashes::UI_FEED_POST_OBJECTIVE, &mut feed_ctx);
                    }
                }
            }
            NativeFiberCommand::AdjustPlayerCash { delta_cents } => {
                if delta_cents > 0 {
                    let mut ctx = ScrNativeCallContext::new();
                    ctx.push_i32(delta_cents);
                    ctx.push_u64(u64::from(rdr2_hashes::ADD_REASON_DEFAULT));
                    let _ = invoker
                        .invoke_on_fiber(rdr2_hashes::MONEY_INCREMENT_CASH_BALANCE, &mut ctx);
                } else if delta_cents < 0 {
                    let mut ctx = ScrNativeCallContext::new();
                    ctx.push_i32(delta_cents.saturating_neg());
                    let _ = invoker
                        .invoke_on_fiber(rdr2_hashes::MONEY_DECREMENT_CASH_BALANCE, &mut ctx);
                }
            }
            NativeFiberCommand::AdjustWorldReputation { delta } => {
                let mut stat_id: [u64; 2] = [u64::from(rdr2_hashes::STAT_HONOR_CURRENT), 0];
                let mut inc_ctx = ScrNativeCallContext::new();
                inc_ctx.push_u64(stat_id.as_mut_ptr() as usize as u64);
                inc_ctx.push_i32(delta);
                let mut updated = false;
                if invoker.invoke_on_fiber(rdr2_hashes::STAT_ID_INCREMENT_INT, &mut inc_ctx) {
                    let mut cur_honor: i32 = self.cached_reputation.saturating_add(delta).clamp(-320, 320);
                    let mut get_ctx = ScrNativeCallContext::new();
                    get_ctx.push_u64(stat_id.as_mut_ptr() as usize as u64);
                    get_ctx.push_u64((&mut cur_honor as *mut i32) as usize as u64);
                    let _ = invoker.invoke_on_fiber(rdr2_hashes::STAT_ID_GET_INT, &mut get_ctx);
                    self.cached_reputation = cur_honor;
                    updated = true;
                } else {
                    let mut cur_honor: i32 = self.cached_reputation;
                    let mut get_ctx = ScrNativeCallContext::new();
                    get_ctx.push_u64(stat_id.as_mut_ptr() as usize as u64);
                    get_ctx.push_u64((&mut cur_honor as *mut i32) as usize as u64);
                    let _ = invoker.invoke_on_fiber(rdr2_hashes::STAT_ID_GET_INT, &mut get_ctx);

                    let next_honor = cur_honor.saturating_add(delta).clamp(-320, 320);
                    let mut set_ctx = ScrNativeCallContext::new();
                    set_ctx.push_u64(stat_id.as_mut_ptr() as usize as u64);
                    set_ctx.push_i32(next_honor);
                    set_ctx.push_bool(true);
                    if invoker.invoke_on_fiber(rdr2_hashes::STAT_ID_SET_INT, &mut set_ctx) {
                        self.cached_reputation = next_honor;
                        updated = true;
                    }
                }
                if updated && delta != 0 {
                    // Fail-safe audio feedback chime so Honor changes are perceivable in-game.
                    let sound_name = if delta > 0 {
                        c"Honor_Up"
                    } else {
                        c"Honor_Down"
                    };
                    let sound_set = c"HUD_HONOR_SOUNDS";
                    let mut sfx_ctx = ScrNativeCallContext::new();
                    sfx_ctx.push_u64(sound_name.as_ptr() as usize as u64);
                    sfx_ctx.push_u64(sound_set.as_ptr() as usize as u64);
                    sfx_ctx.push_bool(true);
                    sfx_ctx.push_i32(0);
                    let _ = invoker.invoke_on_fiber(rdr2_hashes::PLAY_SOUND_FRONTEND, &mut sfx_ctx);
                }
            }
            NativeFiberCommand::SetActorFollow {
                actor,
                target,
                speed,
                stop_dist_m,
            } => {
                self.track_actor(actor, player_ped_handle);
                // Block ambient scenario reactions and clear current idle scenario so the NPC
                // actually breaks out of camp/street AI and follows the target.
                let mut blk_ctx = ScrNativeCallContext::new();
                blk_ctx.push_i32(actor as i32);
                blk_ctx.push_bool(true);
                let _ = invoker.invoke_on_fiber(
                    rdr2_hashes::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
                    &mut blk_ctx,
                );

                let mut clr_ctx = ScrNativeCallContext::new();
                clr_ctx.push_i32(actor as i32);
                clr_ctx.push_bool(true);
                clr_ctx.push_bool(true);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::CLEAR_PED_TASKS, &mut clr_ctx);

                let mut ctx = ScrNativeCallContext::new();
                ctx.push_i32(actor as i32);
                ctx.push_i32(target as i32);
                ctx.push_f32(0.0);
                ctx.push_f32(-stop_dist_m);
                ctx.push_f32(0.0);
                ctx.push_f32(speed);
                ctx.push_i32(-1);
                ctx.push_f32(stop_dist_m);
                ctx.push_bool(true);
                ctx.push_bool(false);
                ctx.push_bool(false);
                ctx.push_bool(false);
                ctx.push_bool(false);
                ctx.push_bool(false);
                let _ = invoker
                    .invoke_on_fiber(rdr2_hashes::TASK_FOLLOW_TO_OFFSET_OF_ENTITY, &mut ctx);

                let mut keep_ctx = ScrNativeCallContext::new();
                keep_ctx.push_i32(actor as i32);
                keep_ctx.push_bool(true);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::SET_PED_KEEP_TASK, &mut keep_ctx);
            }
            NativeFiberCommand::TaskGoToCoord {
                actor,
                x,
                y,
                z,
                speed,
            } => {
                self.track_actor(actor, player_ped_handle);
                let mut blk_ctx = ScrNativeCallContext::new();
                blk_ctx.push_i32(actor as i32);
                blk_ctx.push_bool(true);
                let _ = invoker.invoke_on_fiber(
                    rdr2_hashes::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
                    &mut blk_ctx,
                );

                let mut clr_ctx = ScrNativeCallContext::new();
                clr_ctx.push_i32(actor as i32);
                clr_ctx.push_bool(true);
                clr_ctx.push_bool(true);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::CLEAR_PED_TASKS, &mut clr_ctx);

                let mut ctx = ScrNativeCallContext::new();
                ctx.push_i32(actor as i32);
                ctx.push_f32(x);
                ctx.push_f32(y);
                ctx.push_f32(z);
                ctx.push_f32(speed);
                ctx.push_i32(0);
                ctx.push_bool(false);
                ctx.push_i32(786_603);
                ctx.push_f32(0.0);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::TASK_GO_TO_COORD_ANY_MEANS, &mut ctx);

                let mut keep_ctx = ScrNativeCallContext::new();
                keep_ctx.push_i32(actor as i32);
                keep_ctx.push_bool(true);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::SET_PED_KEEP_TASK, &mut keep_ctx);
            }
            NativeFiberCommand::ClearActorTasks { actor } => {
                self.tracked_actors.retain(|&a| a != actor);
                // Always unfreeze the actor and release any active paired fallback collision lock.
                self.set_entity_frozen(invoker, actor, false);
                if let Some(paired) = self.active_paired {
                    if paired.actor_a == actor || paired.actor_b == actor {
                        self.set_entity_frozen(invoker, paired.actor_a, false);
                        self.set_entity_frozen(invoker, paired.actor_b, false);
                        if paired.collision_disabled {
                            self.set_pair_collision(invoker, paired.actor_a, paired.actor_b, true);
                        }
                        self.active_paired = None;
                    }
                }

                let mut keep_ctx = ScrNativeCallContext::new();
                keep_ctx.push_i32(actor as i32);
                keep_ctx.push_bool(false);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::SET_PED_KEEP_TASK, &mut keep_ctx);

                let mut blk_ctx = ScrNativeCallContext::new();
                blk_ctx.push_i32(actor as i32);
                blk_ctx.push_bool(false);
                let _ = invoker.invoke_on_fiber(
                    rdr2_hashes::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
                    &mut blk_ctx,
                );

                let mut ctx = ScrNativeCallContext::new();
                ctx.push_i32(actor as i32);
                ctx.push_bool(true);
                ctx.push_bool(true);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::CLEAR_PED_TASKS, &mut ctx);
                self.release_scenes_for(invoker, actor);
            }
            NativeFiberCommand::PlayNamedAnim {
                actor,
                anim_dict,
                anim_clip,
                duration_ms,
                flags,
            } => {
                self.track_actor(actor, player_ped_handle);
                let mut dict_cstr = anim_dict.into_bytes();
                dict_cstr.retain(|&b| b != 0);
                let mut clip_cstr = anim_clip.into_bytes();
                clip_cstr.retain(|&b| b != 0);
                if dict_cstr.is_empty() || clip_cstr.is_empty() {
                    return;
                }
                dict_cstr.push(0);
                clip_cstr.push(0);

                let mut req_ctx = ScrNativeCallContext::new();
                req_ctx.push_u64(dict_cstr.as_ptr() as usize as u64);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::REQUEST_ANIM_DICT, &mut req_ctx);

                if self.pending_anims.len() >= 16 {
                    self.pending_anims.remove(0);
                }
                self.pending_anims.push(PendingAnimRequest {
                    actor,
                    dict_cstr,
                    clip_cstr,
                    duration_ms,
                    flags,
                    frames_remaining: 120,
                });
            }
            NativeFiberCommand::SetGarmentState { actor, slot, state } => {
                self.track_actor(actor, player_ped_handle);
                self.apply_garment_state(invoker, actor, slot, state);
            }
            NativeFiberCommand::PlayPairedAnim {
                actor_a,
                actor_b,
                anim_dict,
                clip_a,
                clip_b,
                playlist,
                slot_a,
                slot_b,
                offset_xyz,
                heading_offset_deg,
                disable_collision,
            } => {
                self.track_actor(actor_a, player_ped_handle);
                self.track_actor(actor_b, player_ped_handle);
                let Some(dict_cstr) = cstring_bytes(&anim_dict) else {
                    return;
                };
                let playlist_cstr = playlist.as_deref().and_then(cstring_bytes);
                if self.pending_scenes.len() >= 4 {
                    self.pending_scenes.remove(0);
                }
                self.pending_scenes.push(PendingPairedAnim {
                    actor_a,
                    actor_b,
                    dict_cstr,
                    playlist_cstr,
                    slot_a,
                    slot_b,
                    clip_a,
                    clip_b,
                    offset_xyz,
                    heading_offset_deg,
                    disable_collision,
                    scene: 0,
                    bound: false,
                    frames_remaining: 180,
                });
            }
            NativeFiberCommand::UpdatePairedNudge {
                offset_xyz,
                heading_offset_deg,
            } => {
                if let Some(mut paired) = self.active_paired {
                    paired.offset_xyz = offset_xyz;
                    paired.heading_offset_deg = heading_offset_deg;
                    let (b_coords, b_heading) = compute_paired_actor_b_pose(
                        paired.origin_xyz,
                        paired.base_heading_deg,
                        paired.offset_xyz,
                        paired.heading_offset_deg,
                    );
                    let mut place = ScrNativeCallContext::new();
                    place.push_i32(paired.actor_b as i32);
                    place.push_f32(b_coords[0]);
                    place.push_f32(b_coords[1]);
                    place.push_f32(b_coords[2]);
                    place.push_f32(b_heading);
                    place.push_bool(false);
                    place.push_bool(false);
                    place.push_bool(false);
                    let _ = invoker
                        .invoke_on_fiber(rdr2_hashes::SET_ENTITY_COORDS_AND_HEADING, &mut place);
                    self.active_paired = Some(paired);
                }
            }
            NativeFiberCommand::SetActorPacified {
                actor_a,
                actor_b,
                pacified,
            } => {
                for actor in [actor_a, actor_b] {
                    if actor == 0 || actor == player_ped_handle {
                        continue;
                    }
                    self.track_actor(actor, player_ped_handle);
                    let mut blk_ctx = ScrNativeCallContext::new();
                    blk_ctx.push_i32(actor as i32);
                    blk_ctx.push_bool(pacified);
                    let _ = invoker.invoke_on_fiber(
                        rdr2_hashes::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
                        &mut blk_ctx,
                    );
                    if pacified {
                        let mut clr_ctx = ScrNativeCallContext::new();
                        clr_ctx.push_i32(actor as i32);
                        clr_ctx.push_bool(true);
                        clr_ctx.push_bool(true);
                        let _ =
                            invoker.invoke_on_fiber(rdr2_hashes::CLEAR_PED_TASKS, &mut clr_ctx);
                    }
                }
            }
            NativeFiberCommand::RestoreActorOutfit { actor } => {
                self.restore_outfit(invoker, actor);
            }
        }
    }

    fn step_pending_anims(&mut self, invoker: &mut LiveNativeInvoker) {
        if self.pending_anims.is_empty() {
            return;
        }
        let mut i = 0usize;
        while i < self.pending_anims.len() {
            let mut loaded_ctx = ScrNativeCallContext::new();
            loaded_ctx.push_u64(self.pending_anims[i].dict_cstr.as_ptr() as usize as u64);
            let is_loaded = invoker
                .invoke_on_fiber(rdr2_hashes::HAS_ANIM_DICT_LOADED, &mut loaded_ctx)
                && loaded_ctx.result_bool();
            if is_loaded {
                let req = self.pending_anims.remove(i);
                let mut play_ctx = ScrNativeCallContext::new();
                play_ctx.push_i32(req.actor as i32);
                play_ctx.push_u64(req.dict_cstr.as_ptr() as usize as u64);
                play_ctx.push_u64(req.clip_cstr.as_ptr() as usize as u64);
                play_ctx.push_f32(4.0);
                play_ctx.push_f32(-4.0);
                play_ctx.push_i32(req.duration_ms);
                play_ctx.push_i32(req.flags);
                play_ctx.push_f32(0.0);
                play_ctx.push_bool(false);
                play_ctx.push_bool(false);
                play_ctx.push_bool(false);
                play_ctx.push_u64(c"".as_ptr() as usize as u64);
                play_ctx.push_bool(false);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::TASK_PLAY_ANIM, &mut play_ctx);
            } else {
                self.pending_anims[i].frames_remaining =
                    self.pending_anims[i].frames_remaining.saturating_sub(1);
                if self.pending_anims[i].frames_remaining == 0 {
                    self.pending_anims.remove(i);
                } else {
                    i += 1;
                }
            }
        }
    }

    fn set_entity_frozen(&self, invoker: &mut LiveNativeInvoker, actor: u32, frozen: bool) {
        if actor == 0 {
            return;
        }
        let mut ctx = ScrNativeCallContext::new();
        ctx.push_i32(actor as i32);
        ctx.push_bool(frozen);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::FREEZE_ENTITY_POSITION, &mut ctx);
    }

    fn set_pair_collision(
        &self,
        invoker: &mut LiveNativeInvoker,
        actor_a: u32,
        actor_b: u32,
        collide: bool,
    ) {
        if actor_a == 0 || actor_b == 0 || actor_a == actor_b {
            return;
        }
        // `SET_ENTITY_NO_COLLISION_ENTITY(ent1, ent2, thisFrameOnly=false)` disables collision.
        // Passing `true` for the third parameter releases persistent no-collision on next tick.
        for (a, b) in [(actor_a, actor_b), (actor_b, actor_a)] {
            let mut ctx = ScrNativeCallContext::new();
            ctx.push_i32(a as i32);
            ctx.push_i32(b as i32);
            ctx.push_bool(collide);
            let _ = invoker.invoke_on_fiber(rdr2_hashes::SET_ENTITY_NO_COLLISION_ENTITY, &mut ctx);
        }
    }

    fn apply_garment_state(
        &mut self,
        invoker: &mut LiveNativeInvoker,
        actor: u32,
        slot: u8,
        state: u8,
    ) {
        if actor == 0 {
            return;
        }
        // State 3 ("removed") strips the RDR2 component categories mapped to this canonical slot.
        // State 1/2 ("open"/"displaced") on outerwear (slot 3) strips coats/vests so the layer
        // beneath is visible. State 0 ("worn") can be restored in full via `host.restore_outfit`.
        let should_strip = state == 3 || ((state == 1 || state == 2) && slot == 3);
        if !should_strip {
            return;
        }
        let categories = rdr2_categories_for_garment_slot(slot);
        if categories.is_empty() {
            return;
        }
        for &category in categories {
            let mut shop = ScrNativeCallContext::new();
            shop.push_i32(actor as i32);
            shop.push_u64(u64::from(category));
            shop.push_i32(0);
            shop.push_bool(false);
            let _ = invoker.invoke_on_fiber(
                rdr2_hashes::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
                &mut shop,
            );

            let mut tag = ScrNativeCallContext::new();
            tag.push_i32(actor as i32);
            tag.push_u64(u64::from(category));
            tag.push_i32(0);
            let _ = invoker.invoke_on_fiber(rdr2_hashes::REMOVE_TAG_FROM_META_PED, &mut tag);
        }
        let slots = self.stripped_actors.entry(actor).or_default();
        if !slots.contains(&slot) {
            slots.push(slot);
        }
        self.update_ped_variation(invoker, actor);
    }

    fn restore_outfit(&mut self, invoker: &mut LiveNativeInvoker, actor: u32) {
        if actor == 0 {
            return;
        }
        // Only reset peds whose garments Backlot actually modified, avoiding resetting untouched
        // custom-dressed NPCs to outfit preset 0.
        if self.stripped_actors.remove(&actor).is_none() {
            return;
        }
        let mut ctx = ScrNativeCallContext::new();
        ctx.push_i32(actor as i32);
        ctx.push_i32(0);
        ctx.push_bool(false);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::EQUIP_META_PED_OUTFIT_PRESET, &mut ctx);
        self.update_ped_variation(invoker, actor);
    }

    fn update_ped_variation(&mut self, invoker: &mut LiveNativeInvoker, actor: u32) {
        let mut ctx = ScrNativeCallContext::new();
        ctx.push_i32(actor as i32);
        ctx.push_bool(false);
        ctx.push_bool(true);
        ctx.push_bool(true);
        ctx.push_bool(true);
        ctx.push_bool(false);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::UPDATE_PED_VARIATION, &mut ctx);
    }

    fn release_scenes_for(&mut self, invoker: &mut LiveNativeInvoker, actor: u32) {
        let mut doomed = Vec::new();
        self.pending_scenes.retain(|scene| {
            if scene.actor_a == actor || scene.actor_b == actor {
                if scene.scene != 0 {
                    doomed.push(scene.scene);
                }
                false
            } else {
                true
            }
        });
        self.live_scenes.retain(|scene| {
            if scene.actor_a == actor || scene.actor_b == actor {
                doomed.push(scene.scene);
                false
            } else {
                true
            }
        });
        for scene in doomed {
            self.delete_scene(invoker, scene);
        }
    }

    fn step_pending_scenes(&mut self, invoker: &mut LiveNativeInvoker) {
        if self.pending_scenes.is_empty() {
            return;
        }
        let mut i = 0usize;
        while i < self.pending_scenes.len() {
            if self.pending_scenes[i].scene == 0 {
                if !self.begin_paired_scene(invoker, i) {
                    self.fallback_paired_clips(invoker, i);
                    self.pending_scenes.remove(i);
                    continue;
                }
                i += 1;
                continue;
            }

            let scene = self.pending_scenes[i].scene;
            let mut loaded = ScrNativeCallContext::new();
            loaded.push_i32(scene);
            loaded.push_bool(true);
            loaded.push_bool(false);
            let is_loaded = invoker
                .invoke_on_fiber(rdr2_hashes::IS_ANIM_SCENE_LOADED, &mut loaded)
                && loaded.result_bool();
            if !is_loaded {
                self.pending_scenes[i].frames_remaining =
                    self.pending_scenes[i].frames_remaining.saturating_sub(1);
                if self.pending_scenes[i].frames_remaining == 0 {
                    self.delete_scene(invoker, scene);
                    self.fallback_paired_clips(invoker, i);
                    self.pending_scenes.remove(i);
                } else {
                    i += 1;
                }
                continue;
            }

            if !self.pending_scenes[i].bound {
                if !self.bind_paired_entities(invoker, i) {
                    self.delete_scene(invoker, scene);
                    self.fallback_paired_clips(invoker, i);
                    self.pending_scenes.remove(i);
                    continue;
                }
                self.pending_scenes[i].bound = true;
            }

            let Some(playlist_ptr) = self.pending_scenes[i]
                .playlist_cstr
                .as_ref()
                .map(|b| b.as_ptr() as usize as u64)
            else {
                let mut start = ScrNativeCallContext::new();
                start.push_i32(scene);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::START_ANIM_SCENE, &mut start);
                let finished = self.pending_scenes.remove(i);
                self.live_scenes.push(LiveAnimScene {
                    actor_a: finished.actor_a,
                    actor_b: finished.actor_b,
                    scene: finished.scene,
                });
                continue;
            };
            let mut phase = ScrNativeCallContext::new();
            phase.push_i32(scene);
            phase.push_u64(playlist_ptr);
            let phase_ready = invoker.invoke_on_fiber(
                rdr2_hashes::IS_ANIM_SCENE_PLAYBACK_LIST_PHASE_LOADED,
                &mut phase,
            ) && phase.result_bool();
            if phase_ready {
                let mut set_list = ScrNativeCallContext::new();
                set_list.push_i32(scene);
                set_list.push_u64(playlist_ptr);
                let _ = invoker
                    .invoke_on_fiber(rdr2_hashes::SET_ANIM_SCENE_PLAYBACK_LIST, &mut set_list);
                let mut start = ScrNativeCallContext::new();
                start.push_i32(scene);
                let _ = invoker.invoke_on_fiber(rdr2_hashes::START_ANIM_SCENE, &mut start);
                let finished = self.pending_scenes.remove(i);
                self.live_scenes.push(LiveAnimScene {
                    actor_a: finished.actor_a,
                    actor_b: finished.actor_b,
                    scene: finished.scene,
                });
            } else {
                self.pending_scenes[i].frames_remaining =
                    self.pending_scenes[i].frames_remaining.saturating_sub(1);
                if self.pending_scenes[i].frames_remaining == 0 {
                    self.delete_scene(invoker, scene);
                    self.fallback_paired_clips(invoker, i);
                    self.pending_scenes.remove(i);
                } else {
                    i += 1;
                }
            }
        }
    }

    fn begin_paired_scene(&mut self, invoker: &mut LiveNativeInvoker, index: usize) -> bool {
        let dict_ptr = self.pending_scenes[index].dict_cstr.as_ptr() as usize as u64;
        let mut req_dict = ScrNativeCallContext::new();
        req_dict.push_u64(dict_ptr);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::REQUEST_ANIM_DICT, &mut req_dict);

        // Only use RDR2's ANIMSCENE pipeline when caller supplied explicit actor slot hints;
        // otherwise go straight to synchronized paired clip playback.
        if self.pending_scenes[index].slot_a.is_none()
            || self.pending_scenes[index].slot_b.is_none()
        {
            return false;
        }
        let list_ptr = self.pending_scenes[index]
            .playlist_cstr
            .as_ref()
            .map(|b| b.as_ptr() as usize as u64)
            .unwrap_or(0);

        let mut create = ScrNativeCallContext::new();
        create.push_u64(dict_ptr);
        create.push_i32(0);
        create.push_u64(list_ptr);
        create.push_bool(false);
        create.push_bool(true);
        if !invoker.invoke_on_fiber(rdr2_hashes::CREATE_ANIM_SCENE, &mut create) {
            return false;
        }
        let scene = create.result_i32();
        if scene == 0 {
            return false;
        }
        self.pending_scenes[index].scene = scene;

        let actor_a = self.pending_scenes[index].actor_a as i32;
        let (coords, _, _) = self.query_entity_basics(invoker, actor_a);
        let mut heading_ctx = ScrNativeCallContext::new();
        heading_ctx.push_i32(actor_a);
        let heading = if invoker.invoke_on_fiber(rdr2_hashes::GET_ENTITY_HEADING, &mut heading_ctx)
        {
            heading_ctx.result_f32()
        } else {
            0.0
        };
        let mut origin = ScrNativeCallContext::new();
        origin.push_i32(scene);
        origin.push_f32(coords[0]);
        origin.push_f32(coords[1]);
        origin.push_f32(coords[2]);
        origin.push_f32(0.0);
        origin.push_f32(0.0);
        origin.push_f32(heading);
        origin.push_i32(2);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::SET_ANIM_SCENE_ORIGIN, &mut origin);

        let mut load = ScrNativeCallContext::new();
        load.push_i32(scene);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::LOAD_ANIM_SCENE, &mut load);
        true
    }

    fn bind_paired_entities(&mut self, invoker: &mut LiveNativeInvoker, index: usize) -> bool {
        let scene = self.pending_scenes[index].scene;
        let actor_a = self.pending_scenes[index].actor_a;
        let actor_b = self.pending_scenes[index].actor_b;
        let (Some(slot_a), Some(slot_b)) = (
            self.pending_scenes[index]
                .slot_a
                .as_deref()
                .and_then(cstring_bytes),
            self.pending_scenes[index]
                .slot_b
                .as_deref()
                .and_then(cstring_bytes),
        ) else {
            return false;
        };

        if !self.anim_entity_exists(invoker, scene, &slot_a)
            || !self.anim_entity_exists(invoker, scene, &slot_b)
        {
            return false;
        }
        if let Some(preferred_list) = self.pending_scenes[index].playlist_cstr.clone() {
            if let Some(list) = self.choose_playlist(invoker, scene, &preferred_list) {
                self.pending_scenes[index].playlist_cstr = Some(list);
            }
        }
        self.bind_anim_entity(invoker, scene, &slot_a, actor_a);
        self.bind_anim_entity(invoker, scene, &slot_b, actor_b);
        if let Some(list) = self.pending_scenes[index].playlist_cstr.as_ref() {
            let mut request = ScrNativeCallContext::new();
            request.push_i32(scene);
            request.push_u64(list.as_ptr() as usize as u64);
            let _ = invoker.invoke_on_fiber(rdr2_hashes::REQUEST_ANIM_SCENE_PLAY_LIST, &mut request);
        }
        true
    }

    fn choose_playlist(
        &self,
        invoker: &mut LiveNativeInvoker,
        scene: i32,
        preferred: &[u8],
    ) -> Option<Vec<u8>> {
        if self.playlist_exists(invoker, scene, preferred) {
            return Some(preferred.to_vec());
        }
        for name in ["loop", "Loop", "base", "pl_loop", "idle", "action"] {
            let bytes = cstring_bytes(name)?;
            if self.playlist_exists(invoker, scene, &bytes) {
                return Some(bytes);
            }
        }
        None
    }

    fn playlist_exists(&self, invoker: &mut LiveNativeInvoker, scene: i32, name: &[u8]) -> bool {
        let mut ctx = ScrNativeCallContext::new();
        ctx.push_i32(scene);
        ctx.push_u64(name.as_ptr() as usize as u64);
        invoker.invoke_on_fiber(rdr2_hashes::DOES_ANIM_SCENE_PLAY_LIST_EXIST, &mut ctx)
            && ctx.result_bool()
    }

    fn anim_entity_exists(&self, invoker: &mut LiveNativeInvoker, scene: i32, name: &[u8]) -> bool {
        let mut ctx = ScrNativeCallContext::new();
        ctx.push_i32(scene);
        ctx.push_u64(name.as_ptr() as usize as u64);
        invoker.invoke_on_fiber(rdr2_hashes::DOES_ENTITY_WITH_ID_EXIST_IN_ANIM_SCENE, &mut ctx)
            && ctx.result_bool()
    }

    fn bind_anim_entity(
        &self,
        invoker: &mut LiveNativeInvoker,
        scene: i32,
        name: &[u8],
        actor: u32,
    ) {
        let mut ctx = ScrNativeCallContext::new();
        ctx.push_i32(scene);
        ctx.push_u64(name.as_ptr() as usize as u64);
        ctx.push_i32(actor as i32);
        ctx.push_i32(0);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::SET_ANIM_SCENE_ENTITY, &mut ctx);
    }

    fn delete_scene(&self, invoker: &mut LiveNativeInvoker, scene: i32) {
        if scene == 0 {
            return;
        }
        let mut ctx = ScrNativeCallContext::new();
        ctx.push_i32(scene);
        let _ = invoker.invoke_on_fiber(rdr2_hashes::DELETE_ANIM_SCENE, &mut ctx);
    }

    fn fallback_paired_clips(&mut self, invoker: &mut LiveNativeInvoker, index: usize) {
        let actor_a = self.pending_scenes[index].actor_a;
        let actor_b = self.pending_scenes[index].actor_b;
        let dict = self.pending_scenes[index].dict_cstr.clone();
        let clip_a = cstring_bytes(&self.pending_scenes[index].clip_a);
        let clip_b = cstring_bytes(&self.pending_scenes[index].clip_b);
        let offset_xyz = self.pending_scenes[index].offset_xyz;
        let heading_offset_deg = self.pending_scenes[index].heading_offset_deg;
        let disable_collision = self.pending_scenes[index].disable_collision;

        let (coords, _, _) = self.query_entity_basics(invoker, actor_a as i32);
        let mut heading_ctx = ScrNativeCallContext::new();
        heading_ctx.push_i32(actor_a as i32);
        let heading = if invoker.invoke_on_fiber(rdr2_hashes::GET_ENTITY_HEADING, &mut heading_ctx)
        {
            heading_ctx.result_f32()
        } else {
            0.0
        };

        // Prevent RAGE's physics capsules from shoving overlapping actors apart and lock out
        // ambient scenario drift while paired clips play.
        if disable_collision {
            self.set_pair_collision(invoker, actor_a, actor_b, false);
        }
        for actor in [actor_a, actor_b] {
            let mut blk = ScrNativeCallContext::new();
            blk.push_i32(actor as i32);
            blk.push_bool(true);
            let _ = invoker
                .invoke_on_fiber(rdr2_hashes::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &mut blk);

            let mut clr = ScrNativeCallContext::new();
            clr.push_i32(actor as i32);
            clr.push_bool(true);
            clr.push_bool(true);
            let _ = invoker.invoke_on_fiber(rdr2_hashes::CLEAR_PED_TASKS, &mut clr);

            self.set_entity_frozen(invoker, actor, true);
        }

        let (b_coords, b_heading) =
            compute_paired_actor_b_pose(coords, heading, offset_xyz, heading_offset_deg);
        for (actor, pos, hdg) in [(actor_a, coords, heading), (actor_b, b_coords, b_heading)] {
            let mut place = ScrNativeCallContext::new();
            place.push_i32(actor as i32);
            place.push_f32(pos[0]);
            place.push_f32(pos[1]);
            place.push_f32(pos[2]);
            place.push_f32(hdg);
            place.push_bool(false);
            place.push_bool(false);
            place.push_bool(false);
            let _ =
                invoker.invoke_on_fiber(rdr2_hashes::SET_ENTITY_COORDS_AND_HEADING, &mut place);
        }

        self.active_paired = Some(ActivePairedFallback {
            actor_a,
            actor_b,
            origin_xyz: coords,
            base_heading_deg: heading,
            offset_xyz,
            heading_offset_deg,
            collision_disabled: disable_collision,
        });

        if let Some(clip) = clip_a {
            self.queue_named_anim(actor_a, dict.clone(), clip);
        }
        if let Some(clip) = clip_b {
            self.queue_named_anim(actor_b, dict, clip);
        }
    }

    fn queue_named_anim(&mut self, actor: u32, dict_cstr: Vec<u8>, clip_cstr: Vec<u8>) {
        if self.pending_anims.len() >= 16 {
            self.pending_anims.remove(0);
        }
        self.pending_anims.push(PendingAnimRequest {
            actor,
            dict_cstr,
            clip_cstr,
            duration_ms: -1,
            flags: 1,
            frames_remaining: 120,
        });
    }
}

/// Active live script-fiber hook handle (installs on Windows, no-op on non-Windows dev hosts).
#[derive(Debug)]
pub struct LiveScriptFiberHost {
    shared: Arc<Mutex<NativePromptBridgeState>>,
    #[cfg(target_os = "windows")]
    installed: Option<win32::InstalledFiberDetour>,
}

impl LiveScriptFiberHost {
    /// Install a live script-fiber detour on `hook_native_hash` (e.g., `PLAYER_PED_ID`) using
    /// handler VAs resolved in `invoker`. Fails closed if the target native or required natives
    /// are unavailable or if the prologue cannot be relocated cleanly.
    pub fn install(
        invoker: LiveNativeInvoker,
        hook_native_hash: u64,
        game_id: &str,
        shared: Arc<Mutex<NativePromptBridgeState>>,
    ) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        {
            let installed =
                win32::InstalledFiberDetour::install(invoker, hook_native_hash, game_id, Arc::clone(&shared))?;
            Ok(Self {
                shared,
                installed: Some(installed),
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (invoker, hook_native_hash, game_id);
            Ok(Self { shared })
        }
    }

    pub fn shared(&self) -> &Arc<Mutex<NativePromptBridgeState>> {
        &self.shared
    }

    pub fn uninstall(&mut self) {
        #[cfg(target_os = "windows")]
        if let Some(mut det) = self.installed.take() {
            det.uninstall();
        }
    }
}

impl Drop for LiveScriptFiberHost {
    fn drop(&mut self) {
        self.uninstall();
    }
}

#[cfg(target_os = "windows")]
mod win32 {
    #![allow(unsafe_code)]

    use std::sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    };

    use super::{rdr2_hashes, NativePromptBridgeState, Rdr2NativePromptAdapter};
    use crate::{build_abs_jmp_detour, detour, LiveNativeInvoker, ScrNativeCallContext};

    struct FiberRuntime {
        invoker: LiveNativeInvoker,
        shared: Arc<Mutex<NativePromptBridgeState>>,
        rdr2_prompts: Option<Rdr2NativePromptAdapter>,
        fiber_bound: bool,
    }

    static ORIG_TRAMPOLINE_VA: AtomicU64 = AtomicU64::new(0);
    static IN_FIBER_HOOK: AtomicBool = AtomicBool::new(false);
    static FIBER_ACTIVE: AtomicBool = AtomicBool::new(false);
    static FIBER_RUNTIME: OnceLock<Mutex<Option<FiberRuntime>>> = OnceLock::new();

    unsafe extern "C" fn script_fiber_detour_entry(ctx: *mut ScrNativeCallContext) {
        let orig_va = ORIG_TRAMPOLINE_VA.load(Ordering::Acquire);
        if orig_va != 0 {
            let orig: extern "C" fn(*mut ScrNativeCallContext) =
                core::mem::transmute::<usize, extern "C" fn(*mut ScrNativeCallContext)>(
                    orig_va as usize,
                );
            orig(ctx);
        }

        if !FIBER_ACTIVE.load(Ordering::Acquire) {
            return;
        }
        if IN_FIBER_HOOK
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let player_ped = if !ctx.is_null() && !(*ctx).return_value.is_null() {
                (*(*ctx).return_value) as u32
            } else {
                0
            };
            if player_ped == 0 {
                return;
            }
            if let Some(cell) = FIBER_RUNTIME.get() {
                if let Ok(mut guard) = cell.try_lock() {
                    if let Some(rt) = guard.as_mut() {
                        if !rt.fiber_bound {
                            rt.invoker.bind_current_thread_as_fiber();
                            rt.fiber_bound = true;
                        }
                        if let Some(adapter) = rt.rdr2_prompts.as_mut() {
                            adapter.tick_on_fiber(&mut rt.invoker, &rt.shared, player_ped);
                        }
                    }
                }
            }
        }));

        IN_FIBER_HOOK.store(false, Ordering::Release);
    }

    #[derive(Debug)]
    pub struct InstalledFiberDetour {
        target_va: u64,
        original_bytes: Vec<u8>,
        trampoline_ptr: *mut u8,
    }

    // SAFETY: `trampoline_ptr` is owned exclusively by `InstalledFiberDetour` and freed only after
    // `target_va` is restored and `FIBER_ACTIVE` is cleared.
    unsafe impl Send for InstalledFiberDetour {}
    unsafe impl Sync for InstalledFiberDetour {}

    impl InstalledFiberDetour {
        pub fn install(
            invoker: LiveNativeInvoker,
            hook_native_hash: u64,
            game_id: &str,
            shared: Arc<Mutex<NativePromptBridgeState>>,
        ) -> Result<Self, String> {
            let target_va = invoker
                .resolve_handler_va(hook_native_hash)
                .ok_or_else(|| format!("target hook native 0x{hook_native_hash:016x} not found"))?;

            if game_id == "rdr2_testbed" {
                for &req in rdr2_hashes::REQUIRED_NATIVES {
                    if invoker.resolve_handler_va(req).is_none() {
                        return Err(format!(
                            "missing required rdr2_testbed native 0x{req:016x}; failing closed"
                        ));
                    }
                }
            }

            let mut prologue = [0u8; 32];
            unsafe {
                core::ptr::copy_nonoverlapping(target_va as *const u8, prologue.as_mut_ptr(), 32);
            }

            let trampoline_ptr = unsafe { detour::win32::alloc_trampoline_near(target_va, 64) };
            if trampoline_ptr.is_null() {
                return Err("VirtualAlloc failed for script-fiber trampoline".into());
            }
            let trampoline_va = trampoline_ptr as usize as u64;

            let patch = match build_abs_jmp_detour(
                target_va,
                script_fiber_detour_entry as *const () as usize as u64,
                &prologue,
                trampoline_va,
            ) {
                Ok(p) => p,
                Err(err) => {
                    unsafe { detour::win32::free_trampoline_page(trampoline_ptr) };
                    return Err(format!("detour prologue relocation failed: {err}"));
                }
            };

            unsafe {
                core::ptr::copy_nonoverlapping(
                    patch.trampoline_bytes.as_ptr(),
                    trampoline_ptr,
                    patch.trampoline_bytes.len(),
                );
            }
            ORIG_TRAMPOLINE_VA.store(trampoline_va, Ordering::Release);

            let cell = FIBER_RUNTIME.get_or_init(|| Mutex::new(None));
            if let Ok(mut guard) = cell.lock() {
                *guard = Some(FiberRuntime {
                    invoker,
                    shared,
                    rdr2_prompts: (game_id == "rdr2_testbed")
                        .then(Rdr2NativePromptAdapter::new),
                    fiber_bound: false,
                });
            }
            FIBER_ACTIVE.store(true, Ordering::Release);

            let patched = unsafe { detour::win32::write_code_patch(target_va, &patch.patch_bytes) };
            if !patched {
                FIBER_ACTIVE.store(false, Ordering::Release);
                ORIG_TRAMPOLINE_VA.store(0, Ordering::Release);
                if let Ok(mut guard) = cell.lock() {
                    *guard = None;
                }
                unsafe { detour::win32::free_trampoline_page(trampoline_ptr) };
                return Err(format!(
                    "VirtualProtect/write_code_patch failed at 0x{target_va:x}"
                ));
            }

            Ok(Self {
                target_va,
                original_bytes: patch.original_bytes,
                trampoline_ptr,
            })
        }

        pub fn uninstall(&mut self) {
            FIBER_ACTIVE.store(false, Ordering::Release);
            if self.target_va != 0 && !self.original_bytes.is_empty() {
                let _ = unsafe { detour::win32::write_code_patch(self.target_va, &self.original_bytes) };
                self.target_va = 0;
            }
            if let Some(cell) = FIBER_RUNTIME.get() {
                if let Ok(mut guard) = cell.lock() {
                    *guard = None;
                }
            }
            ORIG_TRAMPOLINE_VA.store(0, Ordering::Release);
            if !self.trampoline_ptr.is_null() {
                // Intentionally keep the 64-byte trampoline page mapped during process exit to
                // avoid racing any thread mid-return from the original prologue.
                self.trampoline_ptr = core::ptr::null_mut();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};

    use super::*;

    #[test]
    fn angle_bracket_hints_use_direct_keys_and_prefer_visible_control_slots() {
        assert_eq!(direct_key_vk("<"), Some(0xBC));
        assert_eq!(direct_key_vk(">"), Some(0xBE));
        assert_eq!(direct_key_vk("E"), None);
        // Prefer a visible bound control slot so RDR2's Scaleform box renders the row.
        assert_eq!(
            control_hash_for("<", &[]),
            Some(rdr2_hashes::CONTROL_SLOTS[0])
        );
        // When all visible slots are used, fall back to UNBOUND_CONTEXT* cleanly.
        assert_eq!(
            control_hash_for("<", &rdr2_hashes::CONTROL_SLOTS),
            Some(rdr2_hashes::UNBOUND_CONTEXT)
        );
        assert_eq!(
            control_hash_for(">", &rdr2_hashes::CONTROL_SLOTS),
            Some(rdr2_hashes::UNBOUND_CONTEXT_SECONDARY)
        );
        assert_eq!(
            control_hash_for("E", &[]),
            rdr2_hashes::resolve_control_hash_for_hint("E")
        );
        assert_eq!(
            control_hash_for("Auto", &[]),
            Some(rdr2_hashes::CONTROL_SLOTS[0])
        );
        assert_eq!(control_hash_for("R", &rdr2_hashes::CONTROL_SLOTS), None);
    }

    #[test]
    fn paginate_prompts_splits_more_than_three_rows_and_wraps_pages() {
        let make = |n: usize| -> Vec<NativePromptSpec> {
            (0..n)
                .map(|i| NativePromptSpec {
                    id_hash: (i + 1) as u64,
                    label: format!("Action {}", i + 1),
                    input_hint: String::new(),
                    priority: 50 - i as i32,
                })
                .collect()
        };

        // <= 3 prompts: no More... row needed.
        let (vis3, pages3) = paginate_prompts(&make(3), 0, MAX_VISIBLE_MOD_PROMPTS);
        assert_eq!(pages3, 1);
        assert_eq!(vis3.len(), 3);
        assert!(vis3.iter().all(|p| p.id_hash != MORE_PROMPTS_SENTINEL_HASH));

        // 5 prompts with 3 visible slots -> 2 per page + More... => 3 pages.
        let five = make(5);
        let (p0, total) = paginate_prompts(&five, 0, MAX_VISIBLE_MOD_PROMPTS);
        assert_eq!(total, 3);
        assert_eq!(p0.len(), 3);
        assert_eq!(p0[0].id_hash, 1);
        assert_eq!(p0[1].id_hash, 2);
        assert_eq!(p0[2].id_hash, MORE_PROMPTS_SENTINEL_HASH);
        assert_eq!(p0[2].label, "More... (1/3)");

        let (p1, _) = paginate_prompts(&five, 1, MAX_VISIBLE_MOD_PROMPTS);
        assert_eq!(p1[0].id_hash, 3);
        assert_eq!(p1[1].id_hash, 4);
        assert_eq!(p1[2].label, "More... (2/3)");

        let (p2, _) = paginate_prompts(&five, 2, MAX_VISIBLE_MOD_PROMPTS);
        assert_eq!(p2.len(), 2);
        assert_eq!(p2[0].id_hash, 5);
        assert_eq!(p2[1].label, "More... (3/3)");

        // Page 3 wraps back to page 0.
        let (p_wrap, _) = paginate_prompts(&five, 3, MAX_VISIBLE_MOD_PROMPTS);
        assert_eq!(p_wrap[0].id_hash, 1);
    }

    #[test]
    fn compute_paired_actor_b_pose_applies_local_offsets_and_heading_rotation() {
        // Heading 0° faces +Y, right is +X.
        let (pos, hdg) = compute_paired_actor_b_pose([10.0, 20.0, 30.0], 0.0, [0.5, 1.0, 0.2], 180.0);
        assert!((pos[0] - 10.5).abs() < 1e-4);
        assert!((pos[1] - 21.0).abs() < 1e-4);
        assert!((pos[2] - 30.2).abs() < 1e-4);
        assert!((hdg - 180.0).abs() < 1e-4);

        // Heading 90° faces -X, right is +Y.
        let (pos90, hdg90) =
            compute_paired_actor_b_pose([10.0, 20.0, 30.0], 90.0, [0.0, 1.0, 0.0], -100.0);
        assert!((pos90[0] - 9.0).abs() < 1e-4);
        assert!((pos90[1] - 20.0).abs() < 1e-4);
        assert!((hdg90 - 350.0).abs() < 1e-4);
    }

    static MOCK_FRAME: AtomicI32 = AtomicI32::new(1);
    static MOCK_TARGET_ENT: AtomicI32 = AtomicI32::new(777);
    static MOCK_NEXT_PROMPT: AtomicI32 = AtomicI32::new(100);
    static MOCK_COMPLETE_PROMPT: AtomicBool = AtomicBool::new(false);
    static MOCK_DELETED_COUNT: AtomicU32 = AtomicU32::new(0);
    static MOCK_GROUP_ATTACHED: AtomicI32 = AtomicI32::new(0);

    #[allow(unsafe_code)]
    extern "C" fn mock_frame_count(ctx: *mut ScrNativeCallContext) {
        unsafe { *(*ctx).return_value = MOCK_FRAME.load(Ordering::SeqCst) as i64 as u64 };
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_player_id(ctx: *mut ScrNativeCallContext) {
        unsafe { *(*ctx).return_value = 0 };
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_interact_target(ctx: *mut ScrNativeCallContext) {
        let tgt = MOCK_TARGET_ENT.load(Ordering::SeqCst);
        unsafe {
            let out_ptr = (*(*ctx).args.add(1)) as usize as *mut i32;
            if !out_ptr.is_null() {
                *out_ptr = tgt;
            }
            *(*ctx).return_value = u64::from(tgt > 0);
        }
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_is_ped(ctx: *mut ScrNativeCallContext) {
        let ent = unsafe { *(*ctx).args } as i32;
        unsafe { *(*ctx).return_value = u64::from(ent > 0) };
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_var_string(ctx: *mut ScrNativeCallContext) {
        let txt_ptr = unsafe { *(*ctx).args.add(2) };
        unsafe { *(*ctx).return_value = txt_ptr };
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_prompt_begin(ctx: *mut ScrNativeCallContext) {
        let id = MOCK_NEXT_PROMPT.fetch_add(1, Ordering::SeqCst);
        unsafe { *(*ctx).return_value = id as i64 as u64 };
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_prompt_get_group(ctx: *mut ScrNativeCallContext) {
        let ent = unsafe { *(*ctx).args } as i32;
        unsafe { *(*ctx).return_value = (ent * 10) as i64 as u64 };
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_prompt_set_group(ctx: *mut ScrNativeCallContext) {
        let grp = unsafe { *(*ctx).args.add(1) } as i32;
        MOCK_GROUP_ATTACHED.store(grp, Ordering::SeqCst);
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_prompt_has_completed(ctx: *mut ScrNativeCallContext) {
        let done = MOCK_COMPLETE_PROMPT.swap(false, Ordering::SeqCst);
        unsafe { *(*ctx).return_value = u64::from(done) };
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_prompt_delete(_ctx: *mut ScrNativeCallContext) {
        MOCK_DELETED_COUNT.fetch_add(1, Ordering::SeqCst);
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_noop(_ctx: *mut ScrNativeCallContext) {}

    #[test]
    fn rdr2_prompt_adapter_registers_triggers_and_cleans_up_on_focus_change() {
        MOCK_FRAME.store(1, Ordering::SeqCst);
        MOCK_TARGET_ENT.store(777, Ordering::SeqCst);
        MOCK_NEXT_PROMPT.store(100, Ordering::SeqCst);
        MOCK_COMPLETE_PROMPT.store(false, Ordering::SeqCst);
        MOCK_DELETED_COUNT.store(0, Ordering::SeqCst);
        MOCK_GROUP_ATTACHED.store(0, Ordering::SeqCst);

        let mut inv = LiveNativeInvoker::new();
        inv.register_handler_va(rdr2_hashes::GET_FRAME_COUNT, mock_frame_count as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::PLAYER_ID, mock_player_id as *const () as usize as u64);
        inv.register_handler_va(
            rdr2_hashes::GET_PLAYER_INTERACTION_TARGET_ENTITY,
            mock_interact_target as *const () as usize as u64,
        );
        inv.register_handler_va(rdr2_hashes::IS_ENTITY_A_PED, mock_is_ped as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::VAR_STRING, mock_var_string as *const () as usize as u64);
        inv.register_handler_va(
            rdr2_hashes::UI_PROMPT_REGISTER_BEGIN,
            mock_prompt_begin as *const () as usize as u64,
        );
        inv.register_handler_va(
            rdr2_hashes::UI_PROMPT_GET_GROUP_ID_FOR_TARGET_ENTITY,
            mock_prompt_get_group as *const () as usize as u64,
        );
        inv.register_handler_va(
            rdr2_hashes::UI_PROMPT_SET_GROUP,
            mock_prompt_set_group as *const () as usize as u64,
        );
        inv.register_handler_va(
            rdr2_hashes::UI_PROMPT_HAS_STANDARD_MODE_COMPLETED,
            mock_prompt_has_completed as *const () as usize as u64,
        );
        inv.register_handler_va(
            rdr2_hashes::UI_PROMPT_DELETE,
            mock_prompt_delete as *const () as usize as u64,
        );
        for h in [
            rdr2_hashes::UI_PROMPT_REGISTER_END,
            rdr2_hashes::UI_PROMPT_SET_CONTROL_ACTION,
            rdr2_hashes::UI_PROMPT_SET_TEXT,
            rdr2_hashes::UI_PROMPT_SET_ENABLED,
            rdr2_hashes::UI_PROMPT_SET_VISIBLE,
            rdr2_hashes::UI_PROMPT_SET_STANDARD_MODE,
        ] {
            inv.register_handler_va(h, mock_noop as *const () as usize as u64);
        }
        inv.bind_current_thread_as_fiber();

        let shared = Arc::new(Mutex::new(NativePromptBridgeState::default()));
        shared.lock().unwrap().sync_prompts(vec![
            NativePromptSpec {
                id_hash: 11,
                label: "Offer Aid".into(),
                input_hint: "E".into(),
                priority: 50,
            },
            NativePromptSpec {
                id_hash: 22,
                label: "Intimidate".into(),
                input_hint: "R".into(),
                priority: 45,
            },
        ]);

        let mut adapter = Rdr2NativePromptAdapter::new();

        // Frame 1: focusing NPC 777 attaches both native prompts to group 7770.
        adapter.tick_on_fiber(&mut inv, &shared, 42);
        assert_eq!(adapter.active_prompt_count(), 2);
        assert_eq!(MOCK_GROUP_ATTACHED.load(Ordering::SeqCst), 7770);
        assert_eq!(shared.lock().unwrap().probe.focused_entity_handle, 777);

        // Frame 2: player completes the first prompt -> enqueues (11, 777).
        MOCK_FRAME.store(2, Ordering::SeqCst);
        MOCK_COMPLETE_PROMPT.store(true, Ordering::SeqCst);
        adapter.tick_on_fiber(&mut inv, &shared, 42);
        assert_eq!(shared.lock().unwrap().pending_triggered, vec![(11, 777)]);

        // Frame 3: player looks away -> both native prompts are deleted cleanly.
        MOCK_FRAME.store(3, Ordering::SeqCst);
        MOCK_TARGET_ENT.store(0, Ordering::SeqCst);
        adapter.tick_on_fiber(&mut inv, &shared, 42);
        assert_eq!(adapter.active_prompt_count(), 0);
        assert_eq!(MOCK_DELETED_COUNT.load(Ordering::SeqCst), 2);
    }

    static CMD_FRAME: AtomicI32 = AtomicI32::new(10);
    static CMD_CASH_CENTS: AtomicI32 = AtomicI32::new(5000);
    static CMD_HONOR: AtomicI32 = AtomicI32::new(20);
    static CMD_SUBTITLE_CALLS: AtomicU32 = AtomicU32::new(0);
    static CMD_FOLLOW_CALLS: AtomicU32 = AtomicU32::new(0);
    static CMD_GOTO_CALLS: AtomicU32 = AtomicU32::new(0);
    static CMD_CLEAR_CALLS: AtomicU32 = AtomicU32::new(0);
    static CMD_ANIM_PLAY_CALLS: AtomicU32 = AtomicU32::new(0);
    static CMD_ANIM_DICT_READY: AtomicBool = AtomicBool::new(false);

    #[allow(unsafe_code)]
    extern "C" fn cmd_frame_count(ctx: *mut ScrNativeCallContext) {
        unsafe { *(*ctx).return_value = CMD_FRAME.load(Ordering::SeqCst) as i64 as u64 };
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_entity_coords(ctx: *mut ScrNativeCallContext) {
        let ent = unsafe { *(*ctx).args } as i32;
        let (x, y, z): (f32, f32, f32) = if ent == 42 {
            (10.0, 20.0, 30.0)
        } else {
            (12.5, 21.0, 30.0)
        };
        unsafe {
            *(*ctx).return_value = u64::from(x.to_bits());
            *(*ctx).return_value.add(1) = u64::from(y.to_bits());
            *(*ctx).return_value.add(2) = u64::from(z.to_bits());
        }
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_entity_model(ctx: *mut ScrNativeCallContext) {
        let ent = unsafe { *(*ctx).args } as i32;
        let model = if ent == 42 { 0x1111_2222u32 } else { 0xCAFE_BABEu32 };
        unsafe { *(*ctx).return_value = u64::from(model) };
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_entity_health(ctx: *mut ScrNativeCallContext) {
        unsafe { *(*ctx).return_value = 150u64 };
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_clock_hour(ctx: *mut ScrNativeCallContext) {
        unsafe { *(*ctx).return_value = 23 };
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_clock_min(ctx: *mut ScrNativeCallContext) {
        unsafe { *(*ctx).return_value = 30 };
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_clock_sec(ctx: *mut ScrNativeCallContext) {
        unsafe { *(*ctx).return_value = 15 };
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_money_get(ctx: *mut ScrNativeCallContext) {
        unsafe { *(*ctx).return_value = CMD_CASH_CENTS.load(Ordering::SeqCst) as i64 as u64 };
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_money_inc(ctx: *mut ScrNativeCallContext) {
        let amt = unsafe { *(*ctx).args } as i32;
        CMD_CASH_CENTS.fetch_add(amt, Ordering::SeqCst);
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_money_dec(ctx: *mut ScrNativeCallContext) {
        let amt = unsafe { *(*ctx).args } as i32;
        CMD_CASH_CENTS.fetch_sub(amt, Ordering::SeqCst);
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_stat_get(ctx: *mut ScrNativeCallContext) {
        unsafe {
            let out_ptr = (*(*ctx).args.add(1)) as usize as *mut i32;
            if !out_ptr.is_null() {
                *out_ptr = CMD_HONOR.load(Ordering::SeqCst);
            }
            *(*ctx).return_value = 1;
        }
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_stat_set(ctx: *mut ScrNativeCallContext) {
        let val = unsafe { *(*ctx).args.add(1) } as i32;
        CMD_HONOR.store(val, Ordering::SeqCst);
        unsafe { *(*ctx).return_value = 1 };
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_subtitle(ctx: *mut ScrNativeCallContext) {
        CMD_SUBTITLE_CALLS.fetch_add(1, Ordering::SeqCst);
        unsafe { *(*ctx).return_value = 1 };
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_follow(_ctx: *mut ScrNativeCallContext) {
        CMD_FOLLOW_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_goto(_ctx: *mut ScrNativeCallContext) {
        CMD_GOTO_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_clear(_ctx: *mut ScrNativeCallContext) {
        CMD_CLEAR_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_has_anim_dict(ctx: *mut ScrNativeCallContext) {
        unsafe { *(*ctx).return_value = u64::from(CMD_ANIM_DICT_READY.load(Ordering::SeqCst)) };
    }

    #[allow(unsafe_code)]
    extern "C" fn cmd_play_anim(_ctx: *mut ScrNativeCallContext) {
        CMD_ANIM_PLAY_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn rdr2_adapter_executes_world_stats_and_fiber_commands() {
        CMD_FRAME.store(10, Ordering::SeqCst);
        CMD_CASH_CENTS.store(5000, Ordering::SeqCst);
        CMD_HONOR.store(20, Ordering::SeqCst);
        CMD_SUBTITLE_CALLS.store(0, Ordering::SeqCst);
        CMD_FOLLOW_CALLS.store(0, Ordering::SeqCst);
        CMD_GOTO_CALLS.store(0, Ordering::SeqCst);
        CMD_CLEAR_CALLS.store(0, Ordering::SeqCst);
        CMD_ANIM_PLAY_CALLS.store(0, Ordering::SeqCst);
        CMD_ANIM_DICT_READY.store(false, Ordering::SeqCst);

        let mut inv = LiveNativeInvoker::new();
        inv.register_handler_va(rdr2_hashes::GET_FRAME_COUNT, cmd_frame_count as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::PLAYER_ID, mock_player_id as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::GET_ENTITY_COORDS, cmd_entity_coords as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::GET_ENTITY_MODEL, cmd_entity_model as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::GET_ENTITY_HEALTH, cmd_entity_health as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::GET_CLOCK_HOURS, cmd_clock_hour as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::GET_CLOCK_MINUTES, cmd_clock_min as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::GET_CLOCK_SECONDS, cmd_clock_sec as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::MONEY_GET_CASH_BALANCE, cmd_money_get as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::MONEY_INCREMENT_CASH_BALANCE, cmd_money_inc as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::MONEY_DECREMENT_CASH_BALANCE, cmd_money_dec as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::STAT_ID_GET_INT, cmd_stat_get as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::STAT_ID_SET_INT, cmd_stat_set as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::VAR_STRING, mock_var_string as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::UI_FEED_POST_OBJECTIVE, cmd_subtitle as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::TASK_FOLLOW_TO_OFFSET_OF_ENTITY, cmd_follow as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::TASK_GO_TO_COORD_ANY_MEANS, cmd_goto as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::CLEAR_PED_TASKS, cmd_clear as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::REQUEST_ANIM_DICT, mock_noop as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::HAS_ANIM_DICT_LOADED, cmd_has_anim_dict as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::TASK_PLAY_ANIM, cmd_play_anim as *const () as usize as u64);
        inv.bind_current_thread_as_fiber();

        let shared = Arc::new(Mutex::new(NativePromptBridgeState::default()));
        {
            let mut st = shared.lock().unwrap();
            st.pending_commands.push(NativeFiberCommand::AdjustPlayerCash { delta_cents: -2600 });
            st.pending_commands.push(NativeFiberCommand::AdjustPlayerCash { delta_cents: 500 });
            st.pending_commands.push(NativeFiberCommand::AdjustWorldReputation { delta: -15 });
            st.pending_commands.push(NativeFiberCommand::ShowSubtitle {
                text: "You offered aid.".into(),
                duration_ms: 4000,
            });
            st.pending_commands.push(NativeFiberCommand::SetActorFollow {
                actor: 99,
                target: 42,
                speed: 1.5,
                stop_dist_m: 1.8,
            });
            st.pending_commands.push(NativeFiberCommand::TaskGoToCoord {
                actor: 99,
                x: 1.0,
                y: 2.0,
                z: 3.0,
                speed: 1.2,
            });
            st.pending_commands.push(NativeFiberCommand::ClearActorTasks { actor: 99 });
            st.pending_commands.push(NativeFiberCommand::PlayNamedAnim {
                actor: 99,
                anim_dict: "amb_misc@world_human_wave@male_a@idle_a".into(),
                anim_clip: "idle_a".into(),
                duration_ms: 2500,
                flags: 1,
            });
        }

        let mut adapter = Rdr2NativePromptAdapter::new();
        adapter.tick_on_fiber(&mut inv, &shared, 42);

        {
            let st = shared.lock().unwrap();
            assert_eq!(st.probe.player_coords, [10.0, 20.0, 30.0]);
            assert_eq!(st.probe.player_model_hash, 0x1111_2222);
            assert_eq!(st.probe.time_of_day_sec, 23 * 3600 + 30 * 60 + 15);
            assert_eq!(st.probe.player_cash_cents, 2900);
            assert_eq!(st.probe.world_reputation, 5);
        }
        assert_eq!(CMD_SUBTITLE_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(CMD_FOLLOW_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(CMD_GOTO_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(CMD_CLEAR_CALLS.load(Ordering::SeqCst), 3);
        assert_eq!(CMD_ANIM_PLAY_CALLS.load(Ordering::SeqCst), 0, "anim dict not loaded yet");

        // Next frame: dict finishes loading -> TASK_PLAY_ANIM fires.
        CMD_ANIM_DICT_READY.store(true, Ordering::SeqCst);
        CMD_FRAME.store(11, Ordering::SeqCst);
        adapter.tick_on_fiber(&mut inv, &shared, 42);
        assert_eq!(CMD_ANIM_PLAY_CALLS.load(Ordering::SeqCst), 1);
    }

    static PAIRED_NO_COLL_CALLS: AtomicU32 = AtomicU32::new(0);
    static PAIRED_FREEZE_TRUE: AtomicU32 = AtomicU32::new(0);
    static PAIRED_FREEZE_FALSE: AtomicU32 = AtomicU32::new(0);
    static PAIRED_SET_COORDS: AtomicU32 = AtomicU32::new(0);
    static PAIRED_OUTFIT_RESET: AtomicU32 = AtomicU32::new(0);
    static PAIRED_BLK_EVENTS: AtomicU32 = AtomicU32::new(0);

    #[allow(unsafe_code)]
    extern "C" fn mock_no_collision(_ctx: *mut ScrNativeCallContext) {
        PAIRED_NO_COLL_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_freeze_entity(ctx: *mut ScrNativeCallContext) {
        let frozen = unsafe { *(*ctx).args.add(1) } != 0;
        if frozen {
            PAIRED_FREEZE_TRUE.fetch_add(1, Ordering::SeqCst);
        } else {
            PAIRED_FREEZE_FALSE.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_set_coords(_ctx: *mut ScrNativeCallContext) {
        PAIRED_SET_COORDS.fetch_add(1, Ordering::SeqCst);
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_outfit_reset(_ctx: *mut ScrNativeCallContext) {
        PAIRED_OUTFIT_RESET.fetch_add(1, Ordering::SeqCst);
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_block_events(_ctx: *mut ScrNativeCallContext) {
        PAIRED_BLK_EVENTS.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn sprint_d_paired_alignment_nudge_pacify_and_guarded_outfit_restore() {
        CMD_FRAME.store(50, Ordering::SeqCst);
        PAIRED_NO_COLL_CALLS.store(0, Ordering::SeqCst);
        PAIRED_FREEZE_TRUE.store(0, Ordering::SeqCst);
        PAIRED_FREEZE_FALSE.store(0, Ordering::SeqCst);
        PAIRED_SET_COORDS.store(0, Ordering::SeqCst);
        PAIRED_OUTFIT_RESET.store(0, Ordering::SeqCst);
        PAIRED_BLK_EVENTS.store(0, Ordering::SeqCst);

        let mut inv = LiveNativeInvoker::new();
        inv.register_handler_va(rdr2_hashes::GET_FRAME_COUNT, cmd_frame_count as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::PLAYER_ID, mock_player_id as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::GET_ENTITY_COORDS, cmd_entity_coords as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::GET_ENTITY_MODEL, cmd_entity_model as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::GET_ENTITY_HEALTH, cmd_entity_health as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::SET_ENTITY_NO_COLLISION_ENTITY, mock_no_collision as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::FREEZE_ENTITY_POSITION, mock_freeze_entity as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::SET_ENTITY_COORDS_AND_HEADING, mock_set_coords as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, mock_block_events as *const () as usize as u64);
        inv.register_handler_va(rdr2_hashes::EQUIP_META_PED_OUTFIT_PRESET, mock_outfit_reset as *const () as usize as u64);
        for h in [
            rdr2_hashes::REQUEST_ANIM_DICT,
            rdr2_hashes::CLEAR_PED_TASKS,
            rdr2_hashes::REMOVE_SHOP_ITEM_FROM_PED_BY_CATEGORY,
            rdr2_hashes::REMOVE_TAG_FROM_META_PED,
            rdr2_hashes::UPDATE_PED_VARIATION,
            rdr2_hashes::SET_PED_KEEP_TASK,
        ] {
            inv.register_handler_va(h, mock_noop as *const () as usize as u64);
        }
        inv.bind_current_thread_as_fiber();

        let shared = Arc::new(Mutex::new(NativePromptBridgeState::default()));
        {
            let mut st = shared.lock().unwrap();
            // Restoring an unmodified ped must NOT invoke EQUIP_META_PED_OUTFIT_PRESET(0).
            st.pending_commands.push(NativeFiberCommand::RestoreActorOutfit { actor: 99 });
            // Displacing outerwear (slot 3, state 2) tracks actor 99 so subsequent restore works.
            st.pending_commands.push(NativeFiberCommand::SetGarmentState {
                actor: 99,
                slot: 3,
                state: 2,
            });
            st.pending_commands.push(NativeFiberCommand::RestoreActorOutfit { actor: 99 });
            // Bidirectional pacify on actor 99 (and player 42 skipped).
            st.pending_commands.push(NativeFiberCommand::SetActorPacified {
                actor_a: 42,
                actor_b: 99,
                pacified: true,
            });
            // Paired anim without animscene slots -> fallback disables collision + freezes + aligns.
            st.pending_commands.push(NativeFiberCommand::PlayPairedAnim {
                actor_a: 42,
                actor_b: 99,
                anim_dict: "amb_misc@test".into(),
                clip_a: "a".into(),
                clip_b: "b".into(),
                playlist: None,
                slot_a: None,
                slot_b: None,
                offset_xyz: [0.0, 0.75, 0.0],
                heading_offset_deg: 180.0,
                disable_collision: true,
            });
        }

        let mut adapter = Rdr2NativePromptAdapter::new();
        // Frame 50 executes commands (queues pending_scene).
        adapter.tick_on_fiber(&mut inv, &shared, 42);
        // Frame 51 steps pending_scenes -> runs fallback_paired_clips.
        CMD_FRAME.store(51, Ordering::SeqCst);
        adapter.tick_on_fiber(&mut inv, &shared, 42);

        assert_eq!(PAIRED_OUTFIT_RESET.load(Ordering::SeqCst), 1, "only stripped ped restored");
        assert_eq!(PAIRED_NO_COLL_CALLS.load(Ordering::SeqCst), 2, "a->b and b->a no-collision");
        assert_eq!(PAIRED_FREEZE_TRUE.load(Ordering::SeqCst), 2, "both actors frozen");
        assert_eq!(PAIRED_SET_COORDS.load(Ordering::SeqCst), 2, "both actors positioned");
        assert!(PAIRED_BLK_EVENTS.load(Ordering::SeqCst) >= 3);

        // Live alignment nudge repositions actor_b without restarting the scene.
        shared.lock().unwrap().pending_commands.push(NativeFiberCommand::UpdatePairedNudge {
            offset_xyz: [0.1, 0.6, 0.05],
            heading_offset_deg: 175.0,
        });
        CMD_FRAME.store(52, Ordering::SeqCst);
        adapter.tick_on_fiber(&mut inv, &shared, 42);
        assert_eq!(PAIRED_SET_COORDS.load(Ordering::SeqCst), 3, "nudge moved actor_b");

        // ClearActorTasks unfreezes both actors and restores pair collision.
        shared.lock().unwrap().pending_commands.push(NativeFiberCommand::ClearActorTasks { actor: 99 });
        CMD_FRAME.store(53, Ordering::SeqCst);
        adapter.tick_on_fiber(&mut inv, &shared, 42);
        assert!(PAIRED_FREEZE_FALSE.load(Ordering::SeqCst) >= 2);
        assert_eq!(PAIRED_NO_COLL_CALLS.load(Ordering::SeqCst), 4, "collision restored");
    }
}
