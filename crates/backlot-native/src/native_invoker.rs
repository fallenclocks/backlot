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
    /// Seed the low BOOL word so even a 32-bit store of zero is distinguishable
    /// from an untouched return slot. Only 0 and 1 are valid probe answers.
    pub(crate) fn mark_bool_unwritten(&mut self) {
        self.result_storage[0] = 2;
    }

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

    /// Bulk-register handlers extracted from a PE dump (`(canonical_hash, handler_rva)`).
    ///
    /// # Safety
    /// Every `image_base + entry.handler_rva` must point to a valid x64 `rage::scrNativeHandler`.
    #[allow(unsafe_code)]
    pub unsafe fn load_from_dump_entries(
        &mut self,
        image_base: u64,
        entries: &[crate::NativeDumpEntry],
    ) -> usize {
        if image_base == 0 {
            return 0;
        }
        let mut count = 0usize;
        for e in entries {
            if e.hash == 0 || e.handler_rva == 0 {
                continue;
            }
            let va = image_base.wrapping_add(e.handler_rva);
            if unsafe { self.register_raw_addr(e.hash, va as usize) } {
                count += 1;
            }
        }
        count
    }

    pub fn resolve_handler_va(
        &self,
        crossmap: Option<&backlot_scan::NativeCrossmap>,
        canonical_hash: u64,
    ) -> Option<u64> {
        self.resolve(crossmap, canonical_hash)
            .map(|f| f as *const () as usize as u64)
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

/// Game-agnostic `.text` extractor for RAGE canonical native registration call-sites.
///
/// Scans executable PE sections for the MSVC/RAGE registration idiom
/// (`lea rdx, [rip + disp32]`, `mov rcx, <u64 canonical_hash>`, `call <RegisterNative>` in either
/// `lea; mov` or `mov; lea` order), identifies the dominant `RegisterNative` helper called
/// `>= 100` times, and returns every validated `(canonical_hash, handler_rva)` pair whose handler
/// falls in an executable section.
pub fn extract_canonical_native_handlers_from_pe(
    pe: &backlot_scan::PeImageView<'_>,
) -> Vec<crate::NativeDumpEntry> {
    let mut by_callee: BTreeMap<u32, Vec<(u64, u32)>> = BTreeMap::new();

    for sec in &pe.sections {
        if !sec.is_executable() {
            continue;
        }
        let Some((base_rva, slice)) = pe.section_slice(sec) else {
            continue;
        };
        if slice.len() < 22 {
            continue;
        }
        let mut i = 0usize;
        let end = slice.len() - 22;
        while i <= end {
            // Pattern A: 48 8D 15 <disp32> (7B) | 48 B9 <u64 hash> (10B) | E8 <rel32> (5B)
            let matched = if slice[i] == 0x48
                && slice[i + 1] == 0x8D
                && slice[i + 2] == 0x15
                && slice[i + 7] == 0x48
                && slice[i + 8] == 0xB9
                && slice[i + 17] == 0xE8
            {
                let disp = i32::from_le_bytes([
                    slice[i + 3],
                    slice[i + 4],
                    slice[i + 5],
                    slice[i + 6],
                ]);
                let hash = u64::from_le_bytes([
                    slice[i + 9],
                    slice[i + 10],
                    slice[i + 11],
                    slice[i + 12],
                    slice[i + 13],
                    slice[i + 14],
                    slice[i + 15],
                    slice[i + 16],
                ]);
                let rel = i32::from_le_bytes([
                    slice[i + 18],
                    slice[i + 19],
                    slice[i + 20],
                    slice[i + 21],
                ]);
                let handler_rva = (base_rva as i64 + (i + 7) as i64 + disp as i64) as u32;
                let callee_rva = (base_rva as i64 + (i + 22) as i64 + rel as i64) as u32;
                Some((callee_rva, hash, handler_rva))
            // Pattern B: 48 B9 <u64 hash> (10B) | 48 8D 15 <disp32> (7B) | E8 <rel32> (5B)
            } else if slice[i] == 0x48
                && slice[i + 1] == 0xB9
                && slice[i + 10] == 0x48
                && slice[i + 11] == 0x8D
                && slice[i + 12] == 0x15
                && slice[i + 17] == 0xE8
            {
                let hash = u64::from_le_bytes([
                    slice[i + 2],
                    slice[i + 3],
                    slice[i + 4],
                    slice[i + 5],
                    slice[i + 6],
                    slice[i + 7],
                    slice[i + 8],
                    slice[i + 9],
                ]);
                let disp = i32::from_le_bytes([
                    slice[i + 13],
                    slice[i + 14],
                    slice[i + 15],
                    slice[i + 16],
                ]);
                let rel = i32::from_le_bytes([
                    slice[i + 18],
                    slice[i + 19],
                    slice[i + 20],
                    slice[i + 21],
                ]);
                let handler_rva = (base_rva as i64 + (i + 17) as i64 + disp as i64) as u32;
                let callee_rva = (base_rva as i64 + (i + 22) as i64 + rel as i64) as u32;
                Some((callee_rva, hash, handler_rva))
            } else {
                None
            };

            if let Some((callee_rva, hash, handler_rva)) = matched {
                let handler_in_exec = pe.sections.iter().any(|s| {
                    s.is_executable()
                        && handler_rva >= s.virtual_address
                        && handler_rva < s.virtual_address.saturating_add(s.mapped_len())
                });
                let callee_in_exec = pe.sections.iter().any(|s| {
                    s.is_executable()
                        && callee_rva >= s.virtual_address
                        && callee_rva < s.virtual_address.saturating_add(s.mapped_len())
                });
                if hash != 0 && handler_in_exec && callee_in_exec {
                    by_callee
                        .entry(callee_rva)
                        .or_default()
                        .push((hash, handler_rva));
                    i += 22;
                    continue;
                }
            }
            i += 1;
        }
    }

    let Some((_, best)) = by_callee
        .into_iter()
        .filter(|(_, v)| v.len() >= 100)
        .max_by_key(|(_, v)| v.len())
    else {
        return Vec::new();
    };

    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::with_capacity(best.len());
    for (hash, handler_rva) in best {
        if seen.insert(hash) {
            out.push(crate::NativeDumpEntry {
                hash,
                handler_rva: u64::from(handler_rva),
                name: None,
            });
        }
    }
    out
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

    #[test]
    fn extract_canonical_native_handlers_finds_both_msvc_patterns() {
        // Build a synthetic PE with a .text section containing 105 native registration calls
        // (mixed Pattern A: lea; mov; call and Pattern B: mov; lea; call) targeting a common helper.
        let mut pe_bytes = vec![0u8; 0x4000];
        pe_bytes[0..2].copy_from_slice(b"MZ");
        pe_bytes[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        let pe_off = 0x80usize;
        pe_bytes[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
        pe_bytes[pe_off + 4..pe_off + 6].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
        pe_bytes[pe_off + 6..pe_off + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 section
        pe_bytes[pe_off + 20..pe_off + 22].copy_from_slice(&0xF0u16.to_le_bytes()); // opt hdr size
        let opt = pe_off + 24;
        pe_bytes[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes()); // PE32+
        pe_bytes[opt + 24..opt + 32].copy_from_slice(&0x1_4000_0000u64.to_le_bytes()); // ImageBase
        pe_bytes[opt + 56..opt + 60].copy_from_slice(&0x4000u32.to_le_bytes()); // SizeOfImage

        let sec = opt + 0xF0;
        pe_bytes[sec..sec + 8].copy_from_slice(b".text\0\0\0");
        pe_bytes[sec + 8..sec + 12].copy_from_slice(&0x3000u32.to_le_bytes()); // VirtualSize
        pe_bytes[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // VirtualAddress
        pe_bytes[sec + 16..sec + 20].copy_from_slice(&0x3000u32.to_le_bytes()); // SizeOfRawData
        pe_bytes[sec + 20..sec + 24].copy_from_slice(&0x1000u32.to_le_bytes()); // PointerToRawData
        pe_bytes[sec + 36..sec + 40].copy_from_slice(&0x6000_0020u32.to_le_bytes()); // RX code

        let text_rva = 0x1000i64;
        let register_fn_rva = 0x3F00i64;
        let handler_base_rva = 0x3800i64;
        for idx in 0..105usize {
            let off = 0x1000 + idx * 22;
            let site_rva = text_rva + (idx * 22) as i64;
            let hash = 0x1000_0000_0000_0001u64 + idx as u64;
            let handler_rva = handler_base_rva + (idx as i64) * 4;
            let rel_call = (register_fn_rva - (site_rva + 22)) as i32;
            if idx % 2 == 0 {
                // Pattern A: 48 8D 15 <disp32> | 48 B9 <hash> | E8 <rel32>
                let disp = (handler_rva - (site_rva + 7)) as i32;
                pe_bytes[off..off + 3].copy_from_slice(&[0x48, 0x8D, 0x15]);
                pe_bytes[off + 3..off + 7].copy_from_slice(&disp.to_le_bytes());
                pe_bytes[off + 7..off + 9].copy_from_slice(&[0x48, 0xB9]);
                pe_bytes[off + 9..off + 17].copy_from_slice(&hash.to_le_bytes());
                pe_bytes[off + 17] = 0xE8;
                pe_bytes[off + 18..off + 22].copy_from_slice(&rel_call.to_le_bytes());
            } else {
                // Pattern B: 48 B9 <hash> | 48 8D 15 <disp32> | E8 <rel32>
                let disp = (handler_rva - (site_rva + 17)) as i32;
                pe_bytes[off..off + 2].copy_from_slice(&[0x48, 0xB9]);
                pe_bytes[off + 2..off + 10].copy_from_slice(&hash.to_le_bytes());
                pe_bytes[off + 10..off + 13].copy_from_slice(&[0x48, 0x8D, 0x15]);
                pe_bytes[off + 13..off + 17].copy_from_slice(&disp.to_le_bytes());
                pe_bytes[off + 17] = 0xE8;
                pe_bytes[off + 18..off + 22].copy_from_slice(&rel_call.to_le_bytes());
            }
        }

        let pe = backlot_scan::PeImageView::parse(&pe_bytes, true).expect("parse synthetic PE");
        let extracted = extract_canonical_native_handlers_from_pe(&pe);
        assert_eq!(extracted.len(), 105);
        assert_eq!(extracted[0].hash, 0x1000_0000_0000_0001);
        assert_eq!(extracted[0].handler_rva, handler_base_rva as u64);
    }
}
