use std::collections::BTreeMap;

pub const MAX_NATIVE_ARGS: usize = 32;
pub const MAX_NATIVE_RESULTS: usize = 4;

/// ABI-compatible RAGE script native invocation context (`scrNativeCallContext`).
#[derive(Debug, Clone)]
#[repr(C)]
pub struct ScrNativeCallContext {
    pub return_value: *mut u64,
    pub arg_count: u32,
    pub _pad0: u32,
    pub args: *mut u64,
    pub data_count: u32,
    pub _pad1: u32,
    pub arg_storage: [u64; MAX_NATIVE_ARGS],
    pub result_storage: [u64; MAX_NATIVE_RESULTS],
}

impl Default for ScrNativeCallContext {
    fn default() -> Self {
        Self::new()
    }
}

impl ScrNativeCallContext {
    pub fn new() -> Self {
        Self {
            return_value: core::ptr::null_mut(),
            arg_count: 0,
            _pad0: 0,
            args: core::ptr::null_mut(),
            data_count: 0,
            _pad1: 0,
            arg_storage: [0; MAX_NATIVE_ARGS],
            result_storage: [0; MAX_NATIVE_RESULTS],
        }
    }

    pub fn reset(&mut self) {
        self.arg_count = 0;
        self.data_count = 0;
        self.arg_storage = [0; MAX_NATIVE_ARGS];
        self.result_storage = [0; MAX_NATIVE_RESULTS];
    }

    pub fn push_u64(&mut self, val: u64) -> bool {
        let idx = self.arg_count as usize;
        if idx >= MAX_NATIVE_ARGS {
            return false;
        }
        self.arg_storage[idx] = val;
        self.arg_count += 1;
        true
    }

    pub fn push_i32(&mut self, val: i32) -> bool {
        self.push_u64(val as i64 as u64)
    }

    pub fn push_f32(&mut self, val: f32) -> bool {
        self.push_u64(val.to_bits() as u64)
    }

    pub fn push_bool(&mut self, val: bool) -> bool {
        self.push_u64(u64::from(val))
    }

    pub fn push_vec3(&mut self, v: [f32; 3]) -> bool {
        self.push_f32(v[0]) && self.push_f32(v[1]) && self.push_f32(v[2])
    }

    pub fn arg_u64(&self, idx: usize) -> Option<u64> {
        (idx < self.arg_count as usize).then_some(self.arg_storage[idx])
    }

    pub fn arg_f32(&self, idx: usize) -> Option<f32> {
        self.arg_u64(idx).map(|raw| f32::from_bits(raw as u32))
    }

    pub fn set_result_u64(&mut self, val: u64) {
        self.result_storage[0] = val;
    }

    pub fn set_result_bool(&mut self, val: bool) {
        self.result_storage[0] = u64::from(val);
    }

    pub fn set_result_f32(&mut self, val: f32) {
        self.result_storage[0] = val.to_bits() as u64;
    }

    pub fn result_u64(&self) -> u64 {
        self.result_storage[0]
    }

    pub fn result_i32(&self) -> i32 {
        self.result_storage[0] as i32
    }

    pub fn result_bool(&self) -> bool {
        self.result_storage[0] != 0
    }

    pub fn result_f32(&self) -> f32 {
        f32::from_bits(self.result_storage[0] as u32)
    }
}

pub type SafeNativeHandler = fn(&mut ScrNativeCallContext);

/// Hash-indexed native handler table for Day-1 native table discovery and offline mock testing.
#[derive(Default)]
pub struct NativeHandlerTable {
    handlers: BTreeMap<u64, SafeNativeHandler>,
}

impl std::fmt::Debug for NativeHandlerTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeHandlerTable")
            .field("count", &self.handlers.len())
            .finish()
    }
}

impl NativeHandlerTable {
    pub fn register(&mut self, hash: u64, handler: SafeNativeHandler) {
        self.handlers.insert(hash, handler);
    }

    pub fn contains(&self, hash: u64) -> bool {
        self.handlers.contains_key(&hash)
    }

    pub fn len(&self) -> usize {
        self.handlers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }

    pub fn invoke(&self, hash: u64, ctx: &mut ScrNativeCallContext) -> bool {
        let Some(handler) = self.handlers.get(&hash) else {
            return false;
        };
        handler(ctx);
        true
    }

    pub fn resolve_canonical(
        &self,
        crossmap: &backlot_scan::NativeCrossmap,
        canonical_hash: u64,
    ) -> Option<SafeNativeHandler> {
        let current = crossmap.translate(canonical_hash)?;
        self.handlers.get(&current).copied()
    }

    pub fn invoke_canonical(
        &self,
        crossmap: &backlot_scan::NativeCrossmap,
        canonical_hash: u64,
        ctx: &mut ScrNativeCallContext,
    ) -> bool {
        let Some(handler) = self.resolve_canonical(crossmap, canonical_hash) else {
            return false;
        };
        handler(ctx);
        true
    }
}
