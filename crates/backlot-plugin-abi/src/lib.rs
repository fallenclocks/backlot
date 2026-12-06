//! Stable C-ABI contract for Backlot native plugins (ABI v0.11).
//!
//! This crate intentionally has zero external dependencies and contains no `unsafe`
//! implementation blocks—it defines only `#[repr(C)]` descriptors, fixed-width
//! status/hook discriminants, opaque handle helpers, and the versioned [`HostApiVTable`].

use std::ffi::c_void;

pub const ABI_MAJOR: u16 = 0;
pub const ABI_MINOR: u16 = 11;

const FNV1A_OFFSET_BASIS_64: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME_64: u64 = 0x0000_0100_0000_01b3;

/// Compute a deterministic 64-bit FNV-1a hash for canonical Backlot identifiers.
pub const fn hash_canonical_str(s: &str) -> u64 {
    let bytes = s.as_bytes();
    let mut h: u64 = FNV1A_OFFSET_BASIS_64;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(FNV1A_PRIME_64);
        i += 1;
    }
    h
}

/// Fixed-width FFI status codes (never bare C enums).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SdkStatus {
    Ok = 0,
    InvalidHandle = 1,
    BufferTooSmall = 2,
    AbiMismatch = 3,
    ReentrancyDenied = 4,
    BudgetExceeded = 5,
    InternalError = 6,
    NotFound = 7,
    Busy = 8,
    /// The live backend cannot do what was asked right now, so nothing was queued (v0.11).
    /// A plugin built before v0.11 sees an unknown non-zero status, which is already a
    /// failure to it.
    Unsupported = 9,
}

impl SdkStatus {
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Ok),
            1 => Some(Self::InvalidHandle),
            2 => Some(Self::BufferTooSmall),
            3 => Some(Self::AbiMismatch),
            4 => Some(Self::ReentrancyDenied),
            5 => Some(Self::BudgetExceeded),
            6 => Some(Self::InternalError),
            7 => Some(Self::NotFound),
            8 => Some(Self::Busy),
            9 => Some(Self::Unsupported),
            _ => None,
        }
    }
}

/// Live backend capability ids for [`HostApiVTable::query_capability`] (v0.11).
///
/// Ids are stable: a new capability takes a new id and an existing one is never renumbered.
/// The names in [`CAPABILITY_TABLE`] are what Lua `host.supports(name)` takes.
///
/// The host can issue game natives at all (attached, single-player confirmed).
pub const CAPABILITY_GAME_COMMANDS: u32 = 1;
/// Bone pose writes reach the game: `.bclip` playback, IK pins, 6-DoF effectors.
pub const CAPABILITY_SKELETON_POSE: u32 = 2;
/// Clothing categories can be removed, re-stated or swapped.
pub const CAPABILITY_GARMENT_CATEGORY: u32 = 3;
/// A bare garment slot state (`set_garment_state`) changes the game.
pub const CAPABILITY_GARMENT_STATE: u32 = 4;
/// A bound custom-body mesh can be drawn.
pub const CAPABILITY_CUSTOM_BODY_DRAW: u32 = 5;
/// World ray and sweep probes answer.
pub const CAPABILITY_WORLD_PROBE: u32 = 6;
/// Native game prompts can be registered.
pub const CAPABILITY_NATIVE_PROMPT: u32 = 7;

/// Every capability id with its stable snake_case name, in id order.
pub const CAPABILITY_TABLE: [(u32, &str); 7] = [
    (CAPABILITY_GAME_COMMANDS, "game_commands"),
    (CAPABILITY_SKELETON_POSE, "skeleton_pose"),
    (CAPABILITY_GARMENT_CATEGORY, "garment_category"),
    (CAPABILITY_GARMENT_STATE, "garment_state"),
    (CAPABILITY_CUSTOM_BODY_DRAW, "custom_body_draw"),
    (CAPABILITY_WORLD_PROBE, "world_probe"),
    (CAPABILITY_NATIVE_PROMPT, "native_prompt"),
];

/// Priority hook chain propagation result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum HookResult {
    /// Continue invoking lower-priority plugins (default for additive UI/menus).
    PassThrough = 0,
    /// Stop propagation to lower-priority plugins (e.g., melee input override).
    Handled = 1,
}

impl HookResult {
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::PassThrough),
            1 => Some(Self::Handled),
            _ => None,
        }
    }
}

/// Mutable hook verdict returned by pre-resolution event interception hooks (ABI v0.9+).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum HookVerdict {
    Allow = 0,
    Modify = 1,
    Cancel = 2,
}

impl HookVerdict {
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Allow),
            1 => Some(Self::Modify),
            2 => Some(Self::Cancel),
            _ => None,
        }
    }
}

/// Hook event kind discriminants across C-ABI v0.1–v0.9.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum HookKind {
    OnSceneStart = 0,
    OnSceneEnd = 1,
    OnInputOverride = 2,
    OnTick1Hz = 3,
    OnL2Prompt = 4,
    OnPromptSelected = 5,
    OnRadialSelected = 6,
    OnMenuAction = 7,
    OnCustomEvent = 8,
    OnWitnessAlert = 9,
    OnPreDeath = 10,
    OnConsequenceResolve = 11,
    OnHandoff = 12,
    OnGameTimer = 13,
    OnHotkey = 14,
    /// Fixed-timestep gameplay simulation tick (default 20 Hz, configurable 10–30 Hz).
    /// `HookEvent::param_hash` carries quantized elapsed microseconds (`pack_delta_us`).
    OnTickSim = 15,
    /// Per-frame main-thread tick (60+ Hz; always available to native plugins, capability-gated for Lua).
    /// `HookEvent::param_hash` carries quantized frame delta microseconds (`pack_delta_us`).
    OnFrame = 16,
    /// Fired when an actor's garment slot transitions state (v0.8+).
    OnGarmentStateChanged = 17,
    /// Fired when a far-actor approach/rendezvous fails or times out (v0.8+).
    OnApproachFailed = 18,
    /// Fired when an actor enters the damage pipeline (mutable verdict, v0.9+).
    OnActorDamaged = 19,
    /// Fired on melee contact impact (mutable verdict, v0.9+).
    OnMeleeImpact = 20,
    /// Fired when an actor fires a weapon (mutable verdict, v0.9+).
    OnWeaponFired = 21,
    /// Fired when a tracked entity/actor enters the world snapshot (v0.9+).
    OnEntityCreated = 22,
    /// Fired when a tracked entity/actor leaves the world snapshot (v0.9+).
    OnEntityRemoved = 23,
    /// Fired when an ambient/shocking/AI event enters the interception pipeline (mutable verdict, v0.9+).
    OnShockingEvent = 24,
    /// Fired when an actor experiences a physical bump or impact telemetry event (v0.10+).
    OnPhysicalImpact = 25,
    /// Extensible world/witness/law/atmosphere event seam for custom NPC reaction packs (v0.10+).
    OnWorldEvent = 26,
}

impl HookKind {
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::OnSceneStart),
            1 => Some(Self::OnSceneEnd),
            2 => Some(Self::OnInputOverride),
            3 => Some(Self::OnTick1Hz),
            4 => Some(Self::OnL2Prompt),
            5 => Some(Self::OnPromptSelected),
            6 => Some(Self::OnRadialSelected),
            7 => Some(Self::OnMenuAction),
            8 => Some(Self::OnCustomEvent),
            9 => Some(Self::OnWitnessAlert),
            10 => Some(Self::OnPreDeath),
            11 => Some(Self::OnConsequenceResolve),
            12 => Some(Self::OnHandoff),
            13 => Some(Self::OnGameTimer),
            14 => Some(Self::OnHotkey),
            15 => Some(Self::OnTickSim),
            16 => Some(Self::OnFrame),
            17 => Some(Self::OnGarmentStateChanged),
            18 => Some(Self::OnApproachFailed),
            19 => Some(Self::OnActorDamaged),
            20 => Some(Self::OnMeleeImpact),
            21 => Some(Self::OnWeaponFired),
            22 => Some(Self::OnEntityCreated),
            23 => Some(Self::OnEntityRemoved),
            24 => Some(Self::OnShockingEvent),
            25 => Some(Self::OnPhysicalImpact),
            26 => Some(Self::OnWorldEvent),
            _ => None,
        }
    }
}

/// Two-way ABI negotiation descriptor returned by `plugin_query_info()`.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct PluginInfo {
    pub abi_major: u16,
    pub abi_minor: u16,
    pub struct_size: u32,
    pub plugin_id_hash: u64,
    pub name_utf8: *const u8,
    pub name_len: usize,
}

/// Minimum valid `PluginInfo::struct_size` for ABI v0.1+.
/// Minor versions within the same major version may only append trailing fields, so
/// older v0.1 plugins remain forward-compatible as long as they provide at least the
/// v0.1 prefix size.
pub const MIN_PLUGIN_INFO_SIZE_V0_1: usize = std::mem::size_of::<PluginInfo>();

/// Event payload passed read-only to plugin hooks.
/// Uses 64-bit generational opaque handles rather than raw pointers and a raw `u32`
/// discriminant (`HookKind`) so foreign C/C++ callers cannot construct invalid Rust enums.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct HookEvent {
    pub kind: u32,
    pub _pad: u32,
    pub tick: u64,
    pub scene_handle: u64,
    pub actor_handle: u64,
    pub param_hash: u64,
}

impl HookEvent {
    pub const fn new(
        kind: HookKind,
        tick: u64,
        scene_handle: u64,
        actor_handle: u64,
        param_hash: u64,
    ) -> Self {
        Self {
            kind: kind as u32,
            _pad: 0,
            tick,
            scene_handle,
            actor_handle,
            param_hash,
        }
    }

    pub const fn hook_kind(&self) -> Option<HookKind> {
        HookKind::from_u32(self.kind)
    }

    /// Decode `param_hash` as elapsed seconds for periodic tick hooks
    /// (`OnTick1Hz`, `OnTickSim`, `OnFrame`), where `param_hash` carries quantized microseconds.
    pub fn delta_sec(&self) -> f32 {
        unpack_delta_sec(self.param_hash)
    }

    /// Decode `param_hash` as elapsed milliseconds for periodic tick hooks.
    pub fn delta_ms(&self) -> f32 {
        (self.param_hash as f64 * 1e-3) as f32
    }
}

/// Native plugin hook callback signature (ABI v0.3+).
pub type NativeHookFn = unsafe extern "C" fn(user_ctx: *mut c_void, event: *const HookEvent) -> u32;

/// Mutable event payload passed to pre-resolution event interception hooks (ABI v0.9+).
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct MutableHookEvent {
    pub struct_size: u32,
    pub kind: u32,
    pub tick: u64,
    pub event_type_hash: u32,
    pub flags: u32,
    pub source_actor: u64,
    pub target_actor: u64,
    pub world_pos: [f32; 3],
    pub radius_m: f32,
    pub payload_u64: u64,
    pub amount: f32,
    pub _pad: u32,
}

impl MutableHookEvent {
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        kind: HookKind,
        tick: u64,
        event_type_hash: u32,
        flags: u32,
        source_actor: u64,
        target_actor: u64,
        world_pos: [f32; 3],
        radius_m: f32,
        payload_u64: u64,
        amount: f32,
    ) -> Self {
        Self {
            struct_size: std::mem::size_of::<Self>() as u32,
            kind: kind as u32,
            tick,
            event_type_hash,
            flags,
            source_actor,
            target_actor,
            world_pos,
            radius_m,
            payload_u64,
            amount,
            _pad: 0,
        }
    }

    pub const fn hook_kind(&self) -> Option<HookKind> {
        HookKind::from_u32(self.kind)
    }
}

/// Native plugin mutable hook callback signature (ABI v0.9+).
pub type NativeMutableHookFn =
    unsafe extern "C" fn(user_ctx: *mut c_void, event: *mut MutableHookEvent) -> u32;

/// Native plugin synchronous RPC export callback signature (ABI v0.9+).
pub type NativeRpcFn = unsafe extern "C" fn(
    user_ctx: *mut c_void,
    req_utf8: *const u8,
    req_len: usize,
    out_buf: *mut u8,
    out_cap: usize,
    out_written: *mut usize,
) -> u32;

pub const PLAY_CLIP_FLAG_LOOP_SET: u32 = 1 << 0;
pub const PLAY_CLIP_FLAG_LOOP_VAL: u32 = 1 << 1;
pub const PLAY_CLIP_FLAG_ADDITIVE_SET: u32 = 1 << 2;
pub const PLAY_CLIP_FLAG_ADDITIVE_VAL: u32 = 1 << 3;

/// Direct clip playback request descriptor passed across C-ABI v0.9+.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct PlayClipDesc {
    pub struct_size: u32,
    pub flags: u32,
    pub actor_handle: u64,
    pub clip_ref_utf8: *const u8,
    pub clip_ref_len: usize,
    pub bone_mask_hash: u64,
    pub rate: f32,
    pub blend_in_sec: f32,
    pub blend_out_sec: f32,
    pub duration_sec: f32,
}

pub const XPBD_TETHER_FLAG_UNILATERAL_SLACK: u32 = 1 << 0;
pub const XPBD_TETHER_FLAG_HAS_ROPE_SLOT: u32 = 1 << 1;

/// Direct Touch continuous admittance grab descriptor passed across C-ABI v0.10+.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct DirectTouchGrabDesc {
    pub struct_size: u32,
    pub _pad0: u32,
    pub scene_handle: u64,
    pub actor_handle: u64,
    pub bone_name_utf8: *const u8,
    pub bone_name_len: usize,
    pub target_world: [f32; 3],
    pub stiffness_scale: f32,
}

/// Direct Touch one-shot impulse injection descriptor passed across C-ABI v0.10+.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct DirectTouchImpulseDesc {
    pub struct_size: u32,
    pub _pad0: u32,
    pub scene_handle: u64,
    pub actor_handle: u64,
    pub bone_name_utf8: *const u8,
    pub bone_name_len: usize,
    pub impulse_ns: [f32; 3],
    pub _pad1: u32,
}

/// XPBD tether upsert descriptor passed across C-ABI v0.10+.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct XpbdTetherDesc {
    pub struct_size: u32,
    pub flags: u32,
    pub scene_handle: u64,
    pub tether_id: u64,
    pub actor_handle: u64,
    pub bone_name_utf8: *const u8,
    pub bone_name_len: usize,
    pub anchor_world: [f32; 3],
    pub max_length_m: f32,
    pub compliance: f32,
    pub visual_rope_slot: u32,
}

/// Declarative interaction prompt descriptor passed across C-ABI v0.2+.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct PromptDesc {
    pub id_hash: u64,
    pub scene_hash: u64,
    pub label_utf8: *const u8,
    pub label_len: usize,
    pub input_hint_utf8: *const u8,
    pub input_hint_len: usize,
    pub priority: i32,
    pub _pad: i32,
}

/// Declarative radial menu entry descriptor passed across C-ABI v0.2+.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct RadialEntryDesc {
    pub id_hash: u64,
    pub category_hash: u64,
    pub action_hash: u64,
    pub label_utf8: *const u8,
    pub label_len: usize,
    pub priority: i32,
    pub _pad: i32,
}

/// Declarative HUD meter descriptor passed across C-ABI v0.2+.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct HudMeterDesc {
    pub id_hash: u64,
    pub meter_key_hash: u64,
    pub label_utf8: *const u8,
    pub label_len: usize,
    pub value_norm: f32,
    pub visible: u32,
}

/// Scene trigger request descriptor passed across C-ABI v0.3+.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct TriggerSceneDesc {
    pub scene_hash: u64,
    pub actor_handles: *const u64,
    pub actor_count: usize,
    pub anchor_hash: u64,
}

/// Read-only actor snapshot returned by `HostApiVTable::query_actor` (ABI v0.3+).
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct ActorQuerySnapshot {
    pub actor_handle: u64,
    pub health_norm: f32,
    pub stamina_norm: f32,
    pub in_scene: u32,
    pub flags: u32,
    pub region_hash: u64,
    pub pos_xyz: [f32; 3],
    pub _pad: u32,
}

/// Declarative menu tab descriptor passed across C-ABI v0.3+.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct MenuTabDesc {
    pub tab_id_hash: u64,
    pub title_utf8: *const u8,
    pub title_len: usize,
    pub priority: i32,
    pub _pad: i32,
}

/// Declarative menu item descriptor passed across C-ABI v0.3+.
///
/// `kind` values: `0` = Action, `1` = Toggle, `2` = Slider.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct MenuItemDesc {
    pub item_id_hash: u64,
    pub tab_id_hash: u64,
    pub label_utf8: *const u8,
    pub label_len: usize,
    pub kind: u32,
    pub default_bool: u32,
    pub default_f32: f32,
    pub min_f32: f32,
    pub max_f32: f32,
    pub step_f32: f32,
    pub priority: i32,
    pub _pad: i32,
}

/// Declarative hotkey descriptor passed across C-ABI v0.6+.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct HotkeyDesc {
    pub action_id_hash: u64,
    pub default_vk: u32,
    pub modifiers: u32,
    pub label_utf8: *const u8,
    pub label_len: usize,
    pub allow_conflict: u32,
    pub _pad: u32,
}

/// Host-provided versioned vtable passed to `plugin_init(const HostApiVTable*)`.
/// Trailing function pointers may be appended in future minor ABI versions while
/// keeping `struct_size` backward-compatible.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct HostApiVTable {
    // v0.1 prefix
    pub abi_major: u16,
    pub abi_minor: u16,
    pub struct_size: u32,
    pub host_ctx: *mut c_void,
    pub intern_str: unsafe extern "C" fn(ctx: *mut c_void, ptr: *const u8, len: usize) -> u64,
    pub get_core_meter: unsafe extern "C" fn(
        ctx: *mut c_void,
        actor_handle: u64,
        meter_id: u32,
        out_val: *mut f32,
    ) -> u32,
    pub queue_abort_scene: unsafe extern "C" fn(ctx: *mut c_void, scene_handle: u64) -> u32,
    pub free_bytes: unsafe extern "C" fn(ctx: *mut c_void, ptr: *mut u8, len: usize, align: usize),
    // v0.2 additions
    pub register_prompt: unsafe extern "C" fn(ctx: *mut c_void, desc: *const PromptDesc) -> u32,
    pub register_radial_entry:
        unsafe extern "C" fn(ctx: *mut c_void, desc: *const RadialEntryDesc) -> u32,
    pub set_hud_meter: unsafe extern "C" fn(ctx: *mut c_void, desc: *const HudMeterDesc) -> u32,
    // v0.3 additions
    pub register_hook: unsafe extern "C" fn(
        ctx: *mut c_void,
        kind: u32,
        priority: i32,
        callback: NativeHookFn,
        user_ctx: *mut c_void,
    ) -> u32,
    pub queue_trigger_scene:
        unsafe extern "C" fn(ctx: *mut c_void, desc: *const TriggerSceneDesc) -> u32,
    pub query_actor: unsafe extern "C" fn(
        ctx: *mut c_void,
        actor_handle: u64,
        out_actor: *mut ActorQuerySnapshot,
    ) -> u32,
    pub get_custom_meter: unsafe extern "C" fn(
        ctx: *mut c_void,
        actor_handle: u64,
        meter_key_hash: u64,
        out_val: *mut f32,
    ) -> u32,
    pub get_world_tick: unsafe extern "C" fn(ctx: *mut c_void) -> u64,
    pub register_menu_tab: unsafe extern "C" fn(ctx: *mut c_void, desc: *const MenuTabDesc) -> u32,
    pub register_menu_item:
        unsafe extern "C" fn(ctx: *mut c_void, desc: *const MenuItemDesc) -> u32,
    pub get_config_str: unsafe extern "C" fn(
        ctx: *mut c_void,
        key_utf8: *const u8,
        key_len: usize,
        out_buf: *mut u8,
        out_cap: usize,
        out_written: *mut usize,
    ) -> u32,
    // v0.6 additions
    pub resolve_address_id:
        unsafe extern "C" fn(ctx: *mut c_void, address_id: u64, out_va: *mut u64) -> u32,
    pub resolve_native_hash: unsafe extern "C" fn(
        ctx: *mut c_void,
        canonical_hash: u64,
        out_current_hash: *mut u64,
    ) -> u32,
    pub register_hotkey:
        unsafe extern "C" fn(ctx: *mut c_void, desc: *const HotkeyDesc) -> u32,
    // v0.8 additions
    pub set_scene_phase_warp: Option<extern "C" fn(*mut c_void, u64, u8) -> i32>,
    pub set_spring_bone_scale: Option<extern "C" fn(*mut c_void, u64, f32) -> i32>,
    pub set_garment_state: Option<extern "C" fn(*mut c_void, u64, u8, u8) -> i32>,
    pub get_contact_telemetry: Option<extern "C" fn(*mut c_void, u64, u64, *mut f32) -> i32>,
    // v0.9 additions
    pub register_mutable_hook: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            kind: u32,
            priority: i32,
            callback: NativeMutableHookFn,
            user_ctx: *mut c_void,
        ) -> u32,
    >,
    pub export_rpc: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            fn_hash: u64,
            callback: NativeRpcFn,
            user_ctx: *mut c_void,
        ) -> u32,
    >,
    pub call_export: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            plugin_hash: u64,
            fn_hash: u64,
            req_utf8: *const u8,
            req_len: usize,
            out_buf: *mut u8,
            out_cap: usize,
            out_written: *mut usize,
        ) -> u32,
    >,
    pub has_export:
        Option<unsafe extern "C" fn(ctx: *mut c_void, plugin_hash: u64, fn_hash: u64) -> u32>,
    pub play_clip: Option<unsafe extern "C" fn(ctx: *mut c_void, desc: *const PlayClipDesc) -> u32>,
    pub stop_clip:
        Option<unsafe extern "C" fn(ctx: *mut c_void, actor_handle: u64, blend_out_sec: f32) -> u32>,
    pub is_playing_clip: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            actor_handle: u64,
            clip_filter_utf8: *const u8,
            clip_filter_len: usize,
        ) -> u32,
    >,
    pub get_event_payload_hash: Option<unsafe extern "C" fn(ctx: *mut c_void) -> u64>,
    // v0.10 additions
    pub direct_touch_grab:
        Option<unsafe extern "C" fn(ctx: *mut c_void, desc: *const DirectTouchGrabDesc) -> u32>,
    pub direct_touch_release: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            scene_handle: u64,
            actor_handle: u64,
            bone_name_utf8: *const u8,
            bone_name_len: usize,
        ) -> u32,
    >,
    pub direct_touch_impulse:
        Option<unsafe extern "C" fn(ctx: *mut c_void, desc: *const DirectTouchImpulseDesc) -> u32>,
    pub upsert_xpbd_tether:
        Option<unsafe extern "C" fn(ctx: *mut c_void, desc: *const XpbdTetherDesc) -> u32>,
    pub remove_xpbd_tether:
        Option<unsafe extern "C" fn(ctx: *mut c_void, scene_handle: u64, tether_id: u64) -> u32>,
    // v0.11 addition
    /// Returns [`SdkStatus::Ok`] if the live backend supports `capability_id` (a
    /// `CAPABILITY_*` id) right now, and [`SdkStatus::Unsupported`] if it does not or the id
    /// is unknown. The answer follows the game's state and can change between hooks: ask
    /// from a hook. Outside a hook (in `plugin_init`) nothing is supported yet.
    pub query_capability:
        Option<unsafe extern "C" fn(ctx: *mut c_void, capability_id: u32) -> u32>,
}

/// Validate a plugin's reported ABI version and struct size before initializing it.
///
/// Accepts any `abi_minor <= ABI_MINOR` within `ABI_MAJOR` as long as `struct_size`
/// covers at least [`MIN_PLUGIN_INFO_SIZE_V0_1`], preserving minor-version forward
/// compatibility if future minor versions append trailing fields to [`PluginInfo`].
pub fn validate_plugin_abi(info: &PluginInfo) -> Result<(), SdkStatus> {
    if info.abi_major != ABI_MAJOR || info.abi_minor > ABI_MINOR {
        return Err(SdkStatus::AbiMismatch);
    }
    if (info.struct_size as usize) < MIN_PLUGIN_INFO_SIZE_V0_1 {
        return Err(SdkStatus::AbiMismatch);
    }
    if info.plugin_id_hash == 0 {
        return Err(SdkStatus::InvalidHandle);
    }
    Ok(())
}

/// Encode a generational entity handle into a single 64-bit opaque FFI handle.
pub const fn pack_opaque_handle(raw: u32, gen: u32) -> u64 {
    ((gen as u64) << 32) | (raw as u64)
}

/// Decode a 64-bit opaque FFI handle back into `(raw, gen)`.
pub const fn unpack_opaque_handle(handle: u64) -> (u32, u32) {
    ((handle & 0xFFFF_FFFF) as u32, (handle >> 32) as u32)
}

/// Quantize a positive frame/sim delta in seconds into integer microseconds for
/// `HookEvent::param_hash` on `OnTick1Hz`, `OnTickSim`, and `OnFrame` events.
pub fn pack_delta_us(delta_sec: f32) -> u64 {
    if !delta_sec.is_finite() || delta_sec <= 0.0 {
        return 0;
    }
    let us = (delta_sec as f64) * 1_000_000.0;
    us.round().clamp(0.0, u32::MAX as f64) as u64
}

/// Decode quantized microseconds from `HookEvent::param_hash` back to seconds.
pub fn unpack_delta_sec(delta_us: u64) -> f32 {
    (delta_us as f64 * 1e-6) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_hash_is_deterministic_and_non_empty() {
        let a = hash_canonical_str("backlot.scene.coffee_chat");
        let b = hash_canonical_str("backlot.scene.coffee_chat");
        let c = hash_canonical_str("backlot.scene.other");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(hash_canonical_str(""), FNV1A_OFFSET_BASIS_64);
    }

    #[test]
    fn status_and_hook_round_trips() {
        for raw in 0..=9 {
            let status = SdkStatus::from_u32(raw).expect("valid SdkStatus");
            assert_eq!(status as u32, raw);
        }
        assert_eq!(SdkStatus::from_u32(10), None);
        // v0.11 appended a status; the nine before it keep their numbers.
        assert_eq!(SdkStatus::Busy as u32, 8);
        assert_eq!(SdkStatus::Unsupported as u32, 9);

        assert_eq!(HookResult::from_u32(0), Some(HookResult::PassThrough));
        assert_eq!(HookResult::from_u32(1), Some(HookResult::Handled));
        assert_eq!(HookResult::from_u32(2), None);

        assert_eq!(HookVerdict::from_u32(0), Some(HookVerdict::Allow));
        assert_eq!(HookVerdict::from_u32(1), Some(HookVerdict::Modify));
        assert_eq!(HookVerdict::from_u32(2), Some(HookVerdict::Cancel));
        assert_eq!(HookVerdict::from_u32(3), None);

        for raw in 0..=26 {
            let kind = HookKind::from_u32(raw).expect("valid HookKind");
            assert_eq!(kind as u32, raw);
        }
        assert_eq!(HookKind::from_u32(27), None);

        let mev = MutableHookEvent::new(
            HookKind::OnActorDamaged,
            77,
            0xABCD,
            1,
            10,
            20,
            [1.0, 2.0, 3.0],
            0.5,
            99,
            12.5,
        );
        assert_eq!(mev.struct_size as usize, std::mem::size_of::<MutableHookEvent>());
        assert_eq!(mev.hook_kind(), Some(HookKind::OnActorDamaged));
        assert_eq!(std::mem::size_of::<MutableHookEvent>(), 72);
        assert_eq!(std::mem::size_of::<PlayClipDesc>(), 56);
        assert_eq!(std::mem::size_of::<DirectTouchGrabDesc>(), 56);
        assert_eq!(std::mem::size_of::<DirectTouchImpulseDesc>(), 56);
        assert_eq!(std::mem::size_of::<XpbdTetherDesc>(), 72);

        let dt_us = pack_delta_us(0.05);
        assert_eq!(dt_us, 50_000);
        assert!((unpack_delta_sec(dt_us) - 0.05).abs() < 1e-6);
        assert_eq!(pack_delta_us(-1.0), 0);
        assert_eq!(pack_delta_us(f32::NAN), 0);
        let sim_ev = HookEvent::new(HookKind::OnTickSim, 10, 0, 0, dt_us);
        assert!((sim_ev.delta_sec() - 0.05).abs() < 1e-6);
        assert!((sim_ev.delta_ms() - 50.0).abs() < 1e-4);
    }

    #[test]
    fn hook_event_preserves_discriminant_and_handles() {
        let h = pack_opaque_handle(42, 7);
        assert_eq!(unpack_opaque_handle(h), (42, 7));

        let ev = HookEvent::new(HookKind::OnMenuAction, 123, h, 99, 0xDEAD_BEEF);
        assert_eq!(ev.hook_kind(), Some(HookKind::OnMenuAction));
        assert_eq!(ev.tick, 123);
        assert_eq!(ev.scene_handle, h);

        let invalid = HookEvent {
            kind: 999,
            ..ev
        };
        assert_eq!(invalid.hook_kind(), None);
    }

    #[test]
    fn validate_plugin_abi_checks_versions_and_size() {
        let valid = PluginInfo {
            abi_major: ABI_MAJOR,
            abi_minor: ABI_MINOR,
            struct_size: std::mem::size_of::<PluginInfo>() as u32,
            plugin_id_hash: hash_canonical_str("test.plugin"),
            name_utf8: std::ptr::null(),
            name_len: 0,
        };
        assert_eq!(validate_plugin_abi(&valid), Ok(()));
        assert_eq!(
            validate_plugin_abi(&PluginInfo { abi_minor: 1, ..valid }),
            Ok(())
        );
        assert_eq!(
            validate_plugin_abi(&PluginInfo {
                abi_minor: ABI_MINOR + 1,
                ..valid
            }),
            Err(SdkStatus::AbiMismatch)
        );
        assert_eq!(
            validate_plugin_abi(&PluginInfo {
                abi_major: ABI_MAJOR + 1,
                ..valid
            }),
            Err(SdkStatus::AbiMismatch)
        );
        assert_eq!(
            validate_plugin_abi(&PluginInfo {
                struct_size: 4,
                ..valid
            }),
            Err(SdkStatus::AbiMismatch)
        );
        assert_eq!(
            validate_plugin_abi(&PluginInfo {
                plugin_id_hash: 0,
                ..valid
            }),
            Err(SdkStatus::InvalidHandle)
        );
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn host_vtable_keeps_the_v0_10_layout_and_appends_v0_11_at_the_end() {
        use std::mem::{offset_of, size_of};

        const HEADER: usize = 16;
        const PTR: usize = 8;
        assert_eq!(offset_of!(HostApiVTable, abi_major), 0);
        assert_eq!(offset_of!(HostApiVTable, abi_minor), 2);
        assert_eq!(offset_of!(HostApiVTable, struct_size), 4);
        assert_eq!(offset_of!(HostApiVTable, host_ctx), 8);

        // The 35 functions of the v0.10 vtable, in the order a v0.10 plugin compiled them.
        // A plugin built then reads each one at exactly this offset.
        let v0_10 = [
            ("intern_str", offset_of!(HostApiVTable, intern_str)),
            ("get_core_meter", offset_of!(HostApiVTable, get_core_meter)),
            ("queue_abort_scene", offset_of!(HostApiVTable, queue_abort_scene)),
            ("free_bytes", offset_of!(HostApiVTable, free_bytes)),
            ("register_prompt", offset_of!(HostApiVTable, register_prompt)),
            ("register_radial_entry", offset_of!(HostApiVTable, register_radial_entry)),
            ("set_hud_meter", offset_of!(HostApiVTable, set_hud_meter)),
            ("register_hook", offset_of!(HostApiVTable, register_hook)),
            ("queue_trigger_scene", offset_of!(HostApiVTable, queue_trigger_scene)),
            ("query_actor", offset_of!(HostApiVTable, query_actor)),
            ("get_custom_meter", offset_of!(HostApiVTable, get_custom_meter)),
            ("get_world_tick", offset_of!(HostApiVTable, get_world_tick)),
            ("register_menu_tab", offset_of!(HostApiVTable, register_menu_tab)),
            ("register_menu_item", offset_of!(HostApiVTable, register_menu_item)),
            ("get_config_str", offset_of!(HostApiVTable, get_config_str)),
            ("resolve_address_id", offset_of!(HostApiVTable, resolve_address_id)),
            ("resolve_native_hash", offset_of!(HostApiVTable, resolve_native_hash)),
            ("register_hotkey", offset_of!(HostApiVTable, register_hotkey)),
            ("set_scene_phase_warp", offset_of!(HostApiVTable, set_scene_phase_warp)),
            ("set_spring_bone_scale", offset_of!(HostApiVTable, set_spring_bone_scale)),
            ("set_garment_state", offset_of!(HostApiVTable, set_garment_state)),
            ("get_contact_telemetry", offset_of!(HostApiVTable, get_contact_telemetry)),
            ("register_mutable_hook", offset_of!(HostApiVTable, register_mutable_hook)),
            ("export_rpc", offset_of!(HostApiVTable, export_rpc)),
            ("call_export", offset_of!(HostApiVTable, call_export)),
            ("has_export", offset_of!(HostApiVTable, has_export)),
            ("play_clip", offset_of!(HostApiVTable, play_clip)),
            ("stop_clip", offset_of!(HostApiVTable, stop_clip)),
            ("is_playing_clip", offset_of!(HostApiVTable, is_playing_clip)),
            ("get_event_payload_hash", offset_of!(HostApiVTable, get_event_payload_hash)),
            ("direct_touch_grab", offset_of!(HostApiVTable, direct_touch_grab)),
            ("direct_touch_release", offset_of!(HostApiVTable, direct_touch_release)),
            ("direct_touch_impulse", offset_of!(HostApiVTable, direct_touch_impulse)),
            ("upsert_xpbd_tether", offset_of!(HostApiVTable, upsert_xpbd_tether)),
            ("remove_xpbd_tether", offset_of!(HostApiVTable, remove_xpbd_tether)),
        ];
        assert_eq!(v0_10.len(), 35);
        for (index, (name, offset)) in v0_10.iter().enumerate() {
            assert_eq!(*offset, HEADER + index * PTR, "{name} moved");
        }

        // v0.11 appended exactly one function, after everything a v0.10 plugin can see.
        let v0_10_size = HEADER + 35 * PTR;
        assert_eq!(offset_of!(HostApiVTable, query_capability), v0_10_size);
        assert_eq!(size_of::<HostApiVTable>(), v0_10_size + PTR);
        assert_eq!((size_of::<HostApiVTable>() - HEADER) / PTR, 36);

        // `PluginInfo` did not change, and a v0.10 plugin's version still validates.
        assert_eq!(size_of::<PluginInfo>(), 32);
        let v0_10_plugin = PluginInfo {
            abi_major: 0,
            abi_minor: 10,
            struct_size: 32,
            plugin_id_hash: hash_canonical_str("acme.built-against-v0.10"),
            name_utf8: std::ptr::null(),
            name_len: 0,
        };
        assert_eq!(validate_plugin_abi(&v0_10_plugin), Ok(()));
        assert_eq!(ABI_MAJOR, 0);
        assert_eq!(ABI_MINOR, 11);
    }

    #[test]
    fn capability_ids_are_stable_and_named() {
        let expected = [
            (1, "game_commands"),
            (2, "skeleton_pose"),
            (3, "garment_category"),
            (4, "garment_state"),
            (5, "custom_body_draw"),
            (6, "world_probe"),
            (7, "native_prompt"),
        ];
        assert_eq!(CAPABILITY_TABLE, expected);
        assert_eq!(CAPABILITY_GAME_COMMANDS, 1);
        assert_eq!(CAPABILITY_SKELETON_POSE, 2);
        assert_eq!(CAPABILITY_GARMENT_CATEGORY, 3);
        assert_eq!(CAPABILITY_GARMENT_STATE, 4);
        assert_eq!(CAPABILITY_CUSTOM_BODY_DRAW, 5);
        assert_eq!(CAPABILITY_WORLD_PROBE, 6);
        assert_eq!(CAPABILITY_NATIVE_PROMPT, 7);
    }
}
