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

/// Event payload passed read-only to plugin hooks.
/// Uses 64-bit generational opaque handles rather than raw pointers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct HookEvent {
    pub kind: HookKind,
    pub _pad: u32,
    pub tick: u64,
    pub scene_handle: u64,
    pub actor_handle: u64,
    pub param_hash: u64,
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
    pub intern_str: extern "C" fn(ctx: *mut c_void, ptr: *const u8, len: usize) -> u64,
    pub get_core_meter: extern "C" fn(
        ctx: *mut c_void,
        actor_handle: u64,
        meter_id: u32,
        out_val: *mut f32,
    ) -> u32,
    pub queue_abort_scene: extern "C" fn(ctx: *mut c_void, scene_handle: u64) -> u32,
    pub free_bytes: extern "C" fn(ctx: *mut c_void, ptr: *mut u8, len: usize, align: usize),
    pub register_prompt: extern "C" fn(ctx: *mut c_void, desc: *const PromptDesc) -> u32,
    pub register_radial_entry: extern "C" fn(ctx: *mut c_void, desc: *const RadialEntryDesc) -> u32,
    pub set_hud_meter: extern "C" fn(ctx: *mut c_void, desc: *const HudMeterDesc) -> u32,
}

/// Validate a plugin's reported ABI version and struct size before initializing it.
pub fn validate_plugin_abi(info: &PluginInfo) -> Result<(), SdkStatus> {
    if info.abi_major != ABI_MAJOR || info.abi_minor > ABI_MINOR {
        return Err(SdkStatus::AbiMismatch);
    }
    if (info.struct_size as usize) < std::mem::size_of::<PluginInfo>() {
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
