use std::ffi::c_void;

pub const ABI_MAJOR: u16 = 0;
pub const ABI_MINOR: u16 = 2;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum HookKind {
    OnSceneStart = 0,
    OnSceneEnd = 1,
    OnInputOverride = 2,
    OnTick1Hz = 3,
    OnL2Prompt = 4,
}

impl HookKind {
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::OnSceneStart),
            1 => Some(Self::OnSceneEnd),
            2 => Some(Self::OnInputOverride),
            3 => Some(Self::OnTick1Hz),
            4 => Some(Self::OnL2Prompt),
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

/// Host-provided versioned vtable passed to `plugin_init(const HostApiVTable*)`.
/// Trailing function pointers may be appended in future minor ABI versions while
/// keeping `struct_size` backward-compatible.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct HostApiVTable {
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
    pub register_prompt: unsafe extern "C" fn(ctx: *mut c_void, desc: *const PromptDesc) -> u32,
    pub register_radial_entry:
        unsafe extern "C" fn(ctx: *mut c_void, desc: *const RadialEntryDesc) -> u32,
    pub set_hud_meter: unsafe extern "C" fn(ctx: *mut c_void, desc: *const HudMeterDesc) -> u32,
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

/// Encode a generational `EntityHandle` into a single 64-bit opaque FFI handle.
pub const fn pack_opaque_handle(raw: u32, gen: u32) -> u64 {
    ((gen as u64) << 32) | (raw as u64)
}

/// Decode a 64-bit opaque FFI handle back into `(raw, gen)`.
pub const fn unpack_opaque_handle(handle: u64) -> (u32, u32) {
    ((handle & 0xFFFF_FFFF) as u32, (handle >> 32) as u32)
}
