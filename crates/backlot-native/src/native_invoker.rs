use core::ffi::c_char;
use core::marker::PhantomData;
use std::collections::BTreeMap;

pub const MAX_NATIVE_ARGS: usize = 32;
pub const MAX_NATIVE_RESULTS: usize = 4;
pub const DEFAULT_STRING_ARENA_CHUNK_BYTES: usize = 16 * 1024;

/// RAGE script-VM aligned 3D vector (`sizeof == 24`, 8-byte slots).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[repr(C, align(8))]
pub struct ScrVector3 {
    pub x: f32,
    pub _p0: u32,
    pub y: f32,
    pub _p1: u32,
    pub z: f32,
    pub _p2: u32,
}

const _: () = assert!(core::mem::size_of::<ScrVector3>() == 24);

impl ScrVector3 {
    pub const fn from_array(v: [f32; 3]) -> Self {
        Self {
            x: v[0],
            _p0: 0,
            y: v[1],
            _p1: 0,
            z: v[2],
            _p2: 0,
        }
    }

    pub const fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
}

/// Zero-sized `!Send + !Sync` capability token proving execution is currently on the host
/// game's RAGE script fiber for the active frame.
#[derive(Debug)]
pub struct ScriptFiberToken<'a>(PhantomData<(*mut (), &'a ())>);

impl<'a> ScriptFiberToken<'a> {
    #[allow(dead_code)]
    pub(crate) fn mint() -> Self {
        Self(PhantomData)
    }

    /// Construct a fiber token inside a verified native script-fiber callback boundary.
    pub fn new_for_verified_fiber() -> Self {
        Self(PhantomData)
    }
}

/// Non-moving chunked arena for null-terminated UTF-8 strings passed into RAGE natives.
/// Previously returned pointers remain valid across additional pushes until `reset()` is called.
#[derive(Debug)]
pub struct NativeStringArena {
    chunks: Vec<Box<[u8]>>,
    chunk_idx: usize,
    offset: usize,
    chunk_size: usize,
}

impl Default for NativeStringArena {
    fn default() -> Self {
        Self::new(DEFAULT_STRING_ARENA_CHUNK_BYTES)
    }
}

impl NativeStringArena {
    pub fn new(chunk_size: usize) -> Self {
        let cap = chunk_size.max(256);
        Self {
            chunks: vec![vec![0u8; cap].into_boxed_slice()],
            chunk_idx: 0,
            offset: 0,
            chunk_size: cap,
        }
    }

    /// Copy `s` as a null-terminated UTF-8 string into the arena (stripping any interior NULs).
    /// The returned pointer stays valid until [`Self::reset`] or dropping the arena.
    pub fn push_cstr(&mut self, s: &str) -> *const c_char {
        let non_nul_len = s.bytes().filter(|&b| b != 0).count();
        let needed = non_nul_len + 1;

        if self.offset + needed > self.chunks[self.chunk_idx].len() {
            let mut found = None;
            for (idx, chunk) in self.chunks.iter().enumerate().skip(self.chunk_idx + 1) {
                if chunk.len() >= needed {
                    found = Some(idx);
                    break;
                }
            }
            if let Some(idx) = found {
                self.chunk_idx = idx;
                self.offset = 0;
            } else {
                let cap = self.chunk_size.max(needed);
                self.chunks.push(vec![0u8; cap].into_boxed_slice());
                self.chunk_idx = self.chunks.len() - 1;
                self.offset = 0;
            }
        }

        let start = self.offset;
        let dst = &mut self.chunks[self.chunk_idx][start..start + needed];
        let mut w = 0usize;
        for b in s.bytes() {
            if b != 0 {
                dst[w] = b;
                w += 1;
            }
        }
        dst[w] = 0;
        self.offset += needed;
        dst.as_ptr().cast::<c_char>()
    }

    pub fn reset(&mut self) {
        self.chunk_idx = 0;
        self.offset = 0;
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }
}

/// ABI-compatible RAGE script native invocation context (`rage::scrNativeCallContext`).
#[derive(Debug, Clone)]
#[repr(C, align(16))]
pub struct ScrNativeCallContext {
    pub return_value: *mut u64,
    pub arg_count: u32,
    pub _pad0: u32,
    pub args: *mut u64,
    pub data_count: u32,
    pub _pad1: u32,
    pub orig_vectors: [*mut ScrVector3; MAX_NATIVE_RESULTS],
    pub copy_vectors: [[f32; 4]; MAX_NATIVE_RESULTS],
    pub arg_storage: [u64; MAX_NATIVE_ARGS],
    pub result_storage: [u64; MAX_NATIVE_RESULTS],
}

const _: () = assert!(core::mem::offset_of!(ScrNativeCallContext, orig_vectors) == 0x20);
const _: () = assert!(core::mem::offset_of!(ScrNativeCallContext, copy_vectors) == 0x40);
const _: () = assert!(core::mem::offset_of!(ScrNativeCallContext, arg_storage) == 0x80);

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
            orig_vectors: [core::ptr::null_mut(); MAX_NATIVE_RESULTS],
            copy_vectors: [[0.0; 4]; MAX_NATIVE_RESULTS],
            arg_storage: [0; MAX_NATIVE_ARGS],
            result_storage: [0; MAX_NATIVE_RESULTS],
        }
    }

    pub fn reset(&mut self) {
        self.arg_count = 0;
        self.data_count = 0;
        self.orig_vectors = [core::ptr::null_mut(); MAX_NATIVE_RESULTS];
        self.copy_vectors = [[0.0; 4]; MAX_NATIVE_RESULTS];
        self.arg_storage = [0; MAX_NATIVE_ARGS];
        self.result_storage = [0; MAX_NATIVE_RESULTS];
    }

    /// Bind `return_value` and `args` self-pointers to internal storage before a live RAGE call.
    pub fn bind_storage_ptrs(&mut self) {
        self.return_value = self.result_storage.as_mut_ptr();
        self.args = self.arg_storage.as_mut_ptr();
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

    /// Zero-extend 32-bit signed integers into 64-bit native slots (matching `nativeCaller.h`).
    pub fn push_i32(&mut self, val: i32) -> bool {
        self.push_u64(val as u32 as u64)
    }

    pub fn push_f32(&mut self, val: f32) -> bool {
        self.push_u64(val.to_bits() as u64)
    }

    pub fn push_bool(&mut self, val: bool) -> bool {
        self.push_u64(u64::from(val))
    }

    pub fn push_ptr<T>(&mut self, ptr: *mut T) -> bool {
        self.push_u64(ptr as usize as u64)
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

    pub fn set_result_vec3(&mut self, v: [f32; 3]) {
        self.result_storage[0] = v[0].to_bits() as u64;
        self.result_storage[1] = v[1].to_bits() as u64;
        self.result_storage[2] = v[2].to_bits() as u64;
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

    pub fn result_vec3(&self) -> [f32; 3] {
        [
            f32::from_bits(self.result_storage[0] as u32),
            f32::from_bits(self.result_storage[1] as u32),
            f32::from_bits(self.result_storage[2] as u32),
        ]
    }

    /// Flush buffered vector results back into `orig_vectors` (`rage::scrNativeCallContext::SetVectorResults`).
    ///
    /// # Safety
    /// Every non-null pointer in `orig_vectors[0..data_count]` must point to valid writable [`ScrVector3`].
    #[allow(unsafe_code)]
    pub unsafe fn copy_referenced_vectors_out(&mut self) {
        let count = (self.data_count as usize).min(MAX_NATIVE_RESULTS);
        for i in 0..count {
            let dst = self.orig_vectors[i];
            if !dst.is_null() {
                // SAFETY: Caller guarantees non-null `orig_vectors[i]` is valid writable `ScrVector3`.
                unsafe {
                    (*dst).x = self.copy_vectors[i][0];
                    (*dst).y = self.copy_vectors[i][1];
                    (*dst).z = self.copy_vectors[i][2];
                }
                self.orig_vectors[i] = core::ptr::null_mut();
            }
        }
        self.data_count = 0;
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

/// RAGE 8/9 x64 native handler ABI function pointer (`rage::scrNativeHandler`).
pub type NativeHandlerFn = unsafe extern "C" fn(*mut ScrNativeCallContext);

impl ScrNativeCallContext {
    /// Intern `s` into `arena` as a NUL-terminated UTF-8 string and push its pointer argument.
    pub fn push_cstr(&mut self, arena: &mut NativeStringArena, s: &str) -> bool {
        let ptr = arena.push_cstr(s);
        self.push_ptr(ptr.cast_mut())
    }
}

/// Direct-RAGE live native handler table backed by raw `NativeHandlerFn` pointers resolved from
/// the game's native registration table (`scrNativeRegistrationTable`).
#[derive(Default, Clone)]
pub struct LiveNativeHandlerTable {
    handlers: BTreeMap<u64, NativeHandlerFn>,
}

impl std::fmt::Debug for LiveNativeHandlerTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveNativeHandlerTable")
            .field("count", &self.handlers.len())
            .finish()
    }
}

impl LiveNativeHandlerTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, hash: u64, handler: NativeHandlerFn) {
        self.handlers.insert(hash, handler);
    }

    /// Register a handler resolved dynamically from a live RAGE registration table RVA/VA.
    ///
    /// # Safety
    /// `addr` must point to a valid x64 `rage::scrNativeHandler` matching `NativeHandlerFn`.
    #[allow(unsafe_code)]
    pub unsafe fn register_raw_addr(&mut self, hash: u64, addr: usize) -> bool {
        if addr == 0 {
            return false;
        }
        // SAFETY: Caller guarantees `addr` is a valid non-null RAGE native handler function pointer.
        let handler = unsafe {
            core::mem::transmute::<*const core::ffi::c_void, NativeHandlerFn>(
                addr as *const core::ffi::c_void,
            )
        };
        self.handlers.insert(hash, handler);
        true
    }

    pub fn len(&self) -> usize {
        self.handlers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }

    pub fn resolve(
        &self,
        crossmap: Option<&backlot_scan::NativeCrossmap>,
        canonical_hash: u64,
    ) -> Option<NativeHandlerFn> {
        let translated = match crossmap {
            Some(map) => map.translate(canonical_hash)?,
            None => canonical_hash,
        };
        self.handlers.get(&translated).copied()
    }

    /// Invoke the resolved native handler inside MSVC SEH + `copy_referenced_vectors_out`.
    ///
    /// Returns `Ok(true)` if invoked cleanly, `Ok(false)` if missing from the table/crossmap,
    /// or `Err(SehFault)` if the underlying RAGE native handler raised a hardware exception.
    ///
    /// # Safety
    /// Caller must run strictly on the active RAGE script fiber with valid native arguments pushed
    /// onto `ctx`.
    #[allow(unsafe_code)]
    pub unsafe fn invoke_live_seh(
        &self,
        crossmap: Option<&backlot_scan::NativeCrossmap>,
        canonical_hash: u64,
        ctx: &mut ScrNativeCallContext,
    ) -> Result<bool, crate::seh::SehFault> {
        let Some(handler) = self.resolve(crossmap, canonical_hash) else {
            return Ok(false);
        };
        ctx.bind_storage_ptrs();
        let ctx_ptr = ctx as *mut ScrNativeCallContext;
        crate::seh::try_seh(|| unsafe {
            handler(ctx_ptr);
        })?;
        unsafe {
            ctx.copy_referenced_vectors_out();
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(unsafe_code)]
    unsafe extern "C" fn mock_add_handler(ctx: *mut ScrNativeCallContext) {
        let ctx = unsafe { &mut *ctx };
        let a = ctx.arg_u64(0).unwrap_or(0);
        let b = ctx.arg_u64(1).unwrap_or(0);
        ctx.set_result_u64(a + b);
    }

    #[test]
    #[allow(unsafe_code)]
    fn live_native_handler_table_invokes_via_crossmap_and_push_cstr() {
        let mut table = LiveNativeHandlerTable::new();
        table.register(0xDEAD_BEEF, mock_add_handler);

        let mut crossmap = backlot_scan::NativeCrossmap::new("rdr2_testbed", "1491");
        crossmap.insert(0xCAFE_BABE, 0xDEAD_BEEF);
        let mut ctx = ScrNativeCallContext::new();
        let mut arena = NativeStringArena::new(256);
        assert!(ctx.push_u64(19));
        assert!(ctx.push_u64(23));
        assert!(ctx.push_cstr(&mut arena, "amb_rest"));

        // SAFETY: `mock_add_handler` operates strictly on `ctx`.
        let invoked = unsafe { table.invoke_live_seh(Some(&crossmap), 0xCAFE_BABE, &mut ctx) }
            .expect("mock SEH call succeeds");
        assert!(invoked);
        assert_eq!(ctx.result_u64(), 42);
    }
}
