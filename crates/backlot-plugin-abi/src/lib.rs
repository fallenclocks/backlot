//! Stable C-ABI contract for Backlot native plugins (ABI v0.9).
//!
//! This crate intentionally has zero external dependencies and contains no `unsafe`
//! implementation blocks—it defines only `#[repr(C)]` descriptors, fixed-width
//! status/hook discriminants, opaque handle helpers, versioned interface structs,
//! and the versioned [`HostApiVTable`].

use std::ffi::c_void;

pub const ABI_MAJOR: u16 = 0;
pub const ABI_MINOR: u16 = 9;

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
            _ => None,
        }
    }
}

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

/// Hook event kind discriminants across C-ABI v0.1–v0.8.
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
    /// Fired when a unified `StateBag` key changes (v0.9+).
    OnStateChanged = 19,
    /// Fired when the player or tracked actor enters a new dotted `Region.*` (v0.9+).
    OnRegionChanged = 20,
    /// Fired when the in-game clock jumps forward (sleep, wait, or `advance_game_clock`) (v0.9+).
    OnTimeSkip = 21,
    /// Fired when a registered developer console command is invoked (v0.9+).
    OnConsoleCommand = 22,
    /// Bounded interception before a scene starts; returning `Handled` vetoes start (v0.9+).
    OnScenePreparing = 23,
    /// Bounded interception before transitioning into a scene node; returning `Handled` vetoes transition (v0.9+).
    OnSceneNodeEntering = 24,
    /// Fired when an actor's outfit hash changes (v0.9+).
    OnOutfitChanged = 25,
    /// Fired when an actor equips or unequips a tracked item/wearable (v0.9+).
    OnItemEquipped = 26,
    /// Safe first-tick observer fired when a new entity enters the active snapshot (v0.9+).
    OnEntityStreamedIn = 27,
    /// Fired when an actor enters or exits combat (`IN_COMBAT` edge) (v0.9+).
    OnCombatStateChanged = 28,
    /// Fired when an actor draws or holsters a weapon (`WEAPON_DRAWN` edge) (v0.9+).
    OnActorWeaponChanged = 29,
    /// Fired when an actor transitions from falling to grounded (`FALLING` falling edge) (v0.9+).
    OnFallLanded = 30,
    /// Fired when an actor enters or exits ragdoll (`RAGDOLL` edge) (v0.9+).
    OnRagdollChanged = 31,
    /// Fired immediately before the mod menu opens so plugins can refresh dynamic items (v0.9+).
    OnMenuOpen = 32,
    /// Fired when a cancellable `show_choice_modal` resolves or cancels (v0.9+).
    OnChoiceResolved = 33,
    /// Fired when a non-blocking `start_qte` succeeds, fails, or cancels (v0.9+).
    OnQteFinished = 34,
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
            19 => Some(Self::OnStateChanged),
            20 => Some(Self::OnRegionChanged),
            21 => Some(Self::OnTimeSkip),
            22 => Some(Self::OnConsoleCommand),
            23 => Some(Self::OnScenePreparing),
            24 => Some(Self::OnSceneNodeEntering),
            25 => Some(Self::OnOutfitChanged),
            26 => Some(Self::OnItemEquipped),
            27 => Some(Self::OnEntityStreamedIn),
            28 => Some(Self::OnCombatStateChanged),
            29 => Some(Self::OnActorWeaponChanged),
            30 => Some(Self::OnFallLanded),
            31 => Some(Self::OnRagdollChanged),
            32 => Some(Self::OnMenuOpen),
            33 => Some(Self::OnChoiceResolved),
            34 => Some(Self::OnQteFinished),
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

/// Versioned corridor contact telemetry descriptor (C-ABI v0.9+).
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct ContactTelemetryV1 {
    pub struct_size: u32,
    pub entry_contact: u32,
    pub depth_m: f32,
    pub normalized_depth: f32,
    pub radial_offset_x: f32,
    pub radial_offset_z: f32,
    pub radial_strain: f32,
    pub axial_velocity_mps: f32,
}

/// Extensible read-only payload view for structured hook events (C-ABI v0.9+).
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct HookPayloadView {
    pub struct_size: u32,
    pub kind: u32,
    pub topic_hash: u64,
    pub payload_utf8: *const u8,
    pub payload_len: usize,
    pub extra_u64: u64,
    pub extra_f32: f32,
    pub _pad: u32,
}

/// Canonical domain interface hashes for `HostApiVTable::query_interface` (C-ABI v0.9+).
pub const IFACE_STATE_BAG_V1: u64 = hash_canonical_str("backlot.iface.state_bag");
pub const IFACE_CHANNEL_ARBITER_V1: u64 = hash_canonical_str("backlot.iface.channel_arbiter");
pub const IFACE_TAG_TRIE_V1: u64 = hash_canonical_str("backlot.iface.tag_trie");
pub const IFACE_PHYSICS_V1: u64 = hash_canonical_str("backlot.iface.physics");
pub const IFACE_DEBUG_DRAW_V1: u64 = hash_canonical_str("backlot.iface.debug_draw");

/// Versioned `StateBag` interface returned via `query_interface(IFACE_STATE_BAG_V1, 1, ...)`.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct StateBagApiV1 {
    pub struct_size: u32,
    pub version: u32,
    pub get_str: unsafe extern "C" fn(
        ctx: *mut c_void,
        target_kind: u8,
        target_id: u64,
        key_utf8: *const u8,
        key_len: usize,
        out_buf: *mut u8,
        out_cap: usize,
        out_written: *mut usize,
    ) -> u32,
    pub set_str: unsafe extern "C" fn(
        ctx: *mut c_void,
        target_kind: u8,
        target_id: u64,
        key_utf8: *const u8,
        key_len: usize,
        val_utf8: *const u8,
        val_len: usize,
        flags: u32,
        ttl_sec: f32,
    ) -> u32,
}

/// Versioned `ChannelArbiter` interface returned via `query_interface(IFACE_CHANNEL_ARBITER_V1, 1, ...)`.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct ChannelArbiterApiV1 {
    pub struct_size: u32,
    pub version: u32,
    pub acquire_mask: unsafe extern "C" fn(
        ctx: *mut c_void,
        actor_handle: u64,
        channel: u8,
        key_utf8: *const u8,
        key_len: usize,
        mask: u64,
        ttl_sec: f32,
    ) -> u32,
    pub release: unsafe extern "C" fn(
        ctx: *mut c_void,
        actor_handle: u64,
        channel: u8,
        key_utf8: *const u8,
        key_len: usize,
    ) -> u32,
    pub query_mask: unsafe extern "C" fn(
        ctx: *mut c_void,
        actor_handle: u64,
        channel: u8,
        out_mask: *mut u64,
    ) -> u32,
}

/// Versioned `GameplayTag` interface returned via `query_interface(IFACE_TAG_TRIE_V1, 1, ...)`.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct TagTrieApiV1 {
    pub struct_size: u32,
    pub version: u32,
    pub has_tag_prefix: unsafe extern "C" fn(
        ctx: *mut c_void,
        actor_handle: u64,
        prefix_utf8: *const u8,
        prefix_len: usize,
        out_matched: *mut u32,
    ) -> u32,
}

/// World-space bone transform returned by [`PhysicsApiV1::get_world_bone_transform`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct BoneTransformV1 {
    pub pos_xyz: [f32; 3],
    pub rot_xyzw: [f32; 4],
    pub scale_xyz: [f32; 3],
}

/// C-ABI per-bone pose override submitted via [`PhysicsApiV1::apply_bone_pose_overrides`].
/// `flags`: bit `0` = has `local_translation`, bit `1` = has `local_rotation`, bit `2` = has `local_scale`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct BonePoseOverrideV1 {
    pub bone_id: u16,
    pub flags: u16,
    pub weight: f32,
    pub local_translation: [f32; 3],
    pub local_rotation: [f32; 4],
    pub local_scale: [f32; 3],
}

/// Versioned native physics/pose interface returned via `query_interface(IFACE_PHYSICS_V1, 1, ...)`.
/// Reads live world bone transforms and stages lease-gated bone pose overrides.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct PhysicsApiV1 {
    pub struct_size: u32,
    pub version: u32,
    pub get_world_bone_transform: unsafe extern "C" fn(
        ctx: *mut c_void,
        actor_handle: u64,
        bone_id: u16,
        out_transform: *mut BoneTransformV1,
    ) -> u32,
    pub apply_bone_pose_overrides: unsafe extern "C" fn(
        ctx: *mut c_void,
        actor_handle: u64,
        additive: u32,
        weight: f32,
        overrides: *const BonePoseOverrideV1,
        override_count: usize,
    ) -> u32,
}

/// Versioned 3D wireframe/gizmo debug-draw interface returned via `query_interface(IFACE_DEBUG_DRAW_V1, 1, ...)`.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct DebugDrawApiV1 {
    pub struct_size: u32,
    pub version: u32,
    pub draw_line: unsafe extern "C" fn(
        ctx: *mut c_void,
        start_xyz: *const f32,
        end_xyz: *const f32,
        rgba: u32,
        ttl_sec: f32,
    ) -> u32,
    pub draw_sphere: unsafe extern "C" fn(
        ctx: *mut c_void,
        center_xyz: *const f32,
        radius_m: f32,
        rgba: u32,
        ttl_sec: f32,
    ) -> u32,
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
    // v0.8 additions (layout preserved for v0.8 plugins)
    pub set_scene_phase_warp: Option<unsafe extern "C" fn(*mut c_void, u64, u8) -> i32>,
    pub set_spring_bone_scale: Option<unsafe extern "C" fn(*mut c_void, u64, f32) -> i32>,
    pub set_garment_state: Option<unsafe extern "C" fn(*mut c_void, u64, u8, u8) -> i32>,
    pub get_contact_telemetry: Option<unsafe extern "C" fn(*mut c_void, u64, u64, *mut f32) -> i32>,
    // v0.9 additions (modular domain interfaces + versioned structs)
    pub query_interface: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            iface_id: u64,
            min_ver: u32,
            out_iface: *mut *const c_void,
        ) -> u32,
    >,
    pub get_contact_telemetry_v1: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            scene_handle: u64,
            corridor_hash: u64,
            out_telemetry: *mut ContactTelemetryV1,
        ) -> u32,
    >,
    pub get_hook_payload: Option<
        unsafe extern "C" fn(ctx: *mut c_void, out_payload: *mut HookPayloadView) -> u32,
    >,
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
        for raw in 0..=7 {
            let status = SdkStatus::from_u32(raw).expect("valid SdkStatus");
            assert_eq!(status as u32, raw);
        }
        assert_eq!(SdkStatus::from_u32(8), None);

        assert_eq!(HookResult::from_u32(0), Some(HookResult::PassThrough));
        assert_eq!(HookResult::from_u32(1), Some(HookResult::Handled));
        assert_eq!(HookResult::from_u32(2), None);

        for raw in 0..=34 {
            let kind = HookKind::from_u32(raw).expect("valid HookKind");
            assert_eq!(kind as u32, raw);
        }
        assert_eq!(HookKind::from_u32(35), None);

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
}
