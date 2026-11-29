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

    pub fn result_vec3(&self) -> [f32; 3] {
        [
            f32::from_bits(self.result_storage[0] as u32),
            f32::from_bits(self.result_storage[1] as u32),
            f32::from_bits(self.result_storage[2] as u32),
        ]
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

/// RAGE 8/9 `scrNativeRegistrationNode` bucket count (`256` hash buckets).
pub const RAGE_NATIVE_BUCKET_COUNT: usize = 256;
/// Maximum handlers stored inline per `scrNativeRegistrationNode`.
pub const RAGE_NATIVE_NODE_CAPACITY: usize = 7;

/// Layout variant describing how `scrNativeRegistrationNode` stores its `next`, `num_entries`,
/// and `hashes` fields across RAGE builds (plain vs obfuscated pointers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeNodeEncoding {
    /// Unobfuscated layout:
    /// `[0x00] next: u64`, `[0x08..0x40] handlers: [u64; 7]`, `[0x40] num_entries: u32`,
    /// `[0x48..0x80] hashes: [u64; 7]`.
    Plain,
    /// RAGE 8/9 self-address XOR layout where `next`, `num_entries`, and `hashes` are XORed with
    /// their own virtual addresses.
    XorSelfAddress,
    /// RAGE 8/9 split-32 obfuscated layout (`scrNativeRegistrationNode` with 16-byte obfuscated
    /// `next` at `+0x00`, `handlers[7]` at `+0x10`, obfuscated `num_entries` at `+0x48`, and
    /// 16-byte obfuscated `hashes[7]` at `+0x58`).
    SplitXor32,
}

/// Read-only structural candidate discovered in `.data` by [`probe_native_registration_table_candidates`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeTableCandidate {
    pub data_rva: u32,
    pub table_va: u64,
    pub indirect_pointer: bool,
    pub non_null_buckets: usize,
    pub verified_buckets: usize,
    pub detected_encoding: Option<NativeNodeEncoding>,
    pub sample_native_count: usize,
}

fn read_u64_mem(reader: &dyn backlot_scan::MemoryReader, addr: u64) -> Option<u64> {
    let mut buf = [0u8; 8];
    reader.read_bytes(addr, &mut buf).then(|| u64::from_le_bytes(buf))
}

fn read_u32_mem(reader: &dyn backlot_scan::MemoryReader, addr: u64) -> Option<u32> {
    let mut buf = [0u8; 4];
    reader.read_bytes(addr, &mut buf).then(|| u32::from_le_bytes(buf))
}

fn decode_split_xor_u64(reader: &dyn backlot_scan::MemoryReader, addr: u64) -> Option<u64> {
    let a = read_u32_mem(reader, addr)?;
    let b = read_u32_mem(reader, addr.wrapping_add(4))?;
    let c = read_u32_mem(reader, addr.wrapping_add(8))?;
    let key = c ^ (addr as u32);
    let lo = a ^ key;
    let hi = b ^ key;
    Some((u64::from(hi) << 32) | u64::from(lo))
}

fn decode_split_xor_u32(reader: &dyn backlot_scan::MemoryReader, addr: u64) -> Option<u32> {
    let a = read_u32_mem(reader, addr)?;
    let b = read_u32_mem(reader, addr.wrapping_add(4))?;
    Some(a ^ b ^ (addr as u32))
}

fn is_plausible_usermode_ptr(va: u64) -> bool {
    (0x0001_0000..0x0000_7FFF_FFFF_0000).contains(&va) && (va & 0x7) == 0
}

/// Read-only, cycle-guarded walker over a RAGE `scrNativeRegistrationTable` (256 buckets).
///
/// Validates that every discovered handler falls inside `[image_base, image_base + image_size)`
/// and converts it to an RVA for [`crate::NativeDumpEntry`]. Never writes memory or invokes
/// game code.
pub fn walk_rage_native_registration_table(
    reader: &dyn backlot_scan::MemoryReader,
    table_va: u64,
    image_base: u64,
    image_size: u64,
    encoding: NativeNodeEncoding,
    max_entries: usize,
) -> Vec<crate::NativeDumpEntry> {
    use std::collections::BTreeSet;

    if table_va == 0 || image_base == 0 || image_size == 0 || max_entries == 0 {
        return Vec::new();
    }
    let image_end = image_base.saturating_add(image_size);
    let mut visited_nodes = BTreeSet::new();
    let mut seen_hashes = BTreeSet::new();
    let mut entries = Vec::new();

    for bucket in 0..RAGE_NATIVE_BUCKET_COUNT {
        if entries.len() >= max_entries {
            break;
        }
        let Some(mut node_va) = read_u64_mem(reader, table_va.wrapping_add((bucket as u64) * 8))
        else {
            continue;
        };

        let mut hops = 0usize;
        while node_va != 0 && hops < 4096 && entries.len() < max_entries {
            if !is_plausible_usermode_ptr(node_va) || !visited_nodes.insert(node_va) {
                break;
            }
            hops += 1;

            let (next_va, handlers_off, count, hashes_off, hash_stride) = match encoding {
                NativeNodeEncoding::Plain => {
                    let Some(next) = read_u64_mem(reader, node_va) else {
                        break;
                    };
                    let Some(cnt) = read_u32_mem(reader, node_va.wrapping_add(0x40)) else {
                        break;
                    };
                    (next, 0x08u64, cnt as usize, 0x48u64, 8u64)
                }
                NativeNodeEncoding::XorSelfAddress => {
                    let Some(raw_next) = read_u64_mem(reader, node_va) else {
                        break;
                    };
                    let count_addr = node_va.wrapping_add(0x40);
                    let Some(raw_cnt) = read_u32_mem(reader, count_addr) else {
                        break;
                    };
                    (
                        raw_next ^ node_va,
                        0x08u64,
                        (raw_cnt ^ (count_addr as u32)) as usize,
                        0x48u64,
                        8u64,
                    )
                }
                NativeNodeEncoding::SplitXor32 => {
                    let Some(next) = decode_split_xor_u64(reader, node_va) else {
                        break;
                    };
                    let Some(cnt) = decode_split_xor_u32(reader, node_va.wrapping_add(0x48)) else {
                        break;
                    };
                    (next, 0x10u64, cnt as usize, 0x58u64, 16u64)
                }
            };

            if count > RAGE_NATIVE_NODE_CAPACITY {
                break;
            }

            for slot in 0..count {
                if entries.len() >= max_entries {
                    break;
                }
                let handler_addr = node_va.wrapping_add(handlers_off + (slot as u64) * 8);
                let hash_addr = node_va.wrapping_add(hashes_off + (slot as u64) * hash_stride);
                let Some(handler_va) = read_u64_mem(reader, handler_addr) else {
                    break;
                };
                let Some(hash) = (match encoding {
                    NativeNodeEncoding::Plain => read_u64_mem(reader, hash_addr),
                    NativeNodeEncoding::XorSelfAddress => {
                        read_u64_mem(reader, hash_addr).map(|h| h ^ hash_addr)
                    }
                    NativeNodeEncoding::SplitXor32 => decode_split_xor_u64(reader, hash_addr),
                }) else {
                    break;
                };
                if handler_va >= image_base
                    && handler_va < image_end
                    && hash != 0
                    && seen_hashes.insert(hash)
                {
                    entries.push(crate::NativeDumpEntry {
                        hash,
                        handler_rva: handler_va - image_base,
                        name: None,
                    });
                }
            }

            node_va = next_va;
        }
    }

    entries
}

/// Try all supported RAGE `scrNativeRegistrationNode` encodings and return the encoding yielding
/// the richest valid set of in-image native handlers.
pub fn walk_rage_native_registration_table_auto(
    reader: &dyn backlot_scan::MemoryReader,
    table_va: u64,
    image_base: u64,
    image_size: u64,
    max_entries: usize,
) -> (Option<NativeNodeEncoding>, Vec<crate::NativeDumpEntry>) {
    let mut best_enc = None;
    let mut best_entries = Vec::new();
    for enc in [
        NativeNodeEncoding::SplitXor32,
        NativeNodeEncoding::XorSelfAddress,
        NativeNodeEncoding::Plain,
    ] {
        let entries = walk_rage_native_registration_table(
            reader,
            table_va,
            image_base,
            image_size,
            enc,
            max_entries,
        );
        if entries.len() > best_entries.len() {
            best_enc = Some(enc);
            best_entries = entries;
        }
    }
    (best_enc, best_entries)
}

fn is_va_in_exec_sections(pe: &backlot_scan::PeImageView<'_>, live_base: u64, va: u64) -> bool {
    if va < live_base {
        return false;
    }
    let Some(rva) = u32::try_from(va - live_base).ok() else {
        return false;
    };
    pe.sections.iter().any(|s| {
        s.is_executable()
            && rva >= s.virtual_address
            && rva < s.virtual_address.saturating_add(s.mapped_len())
    })
}

fn verify_bucket_table(
    pe: &backlot_scan::PeImageView<'_>,
    reader: &dyn backlot_scan::MemoryReader,
    live_base: u64,
    table_va: u64,
) -> Option<(usize, usize, Option<NativeNodeEncoding>, usize)> {
    let mut buf = [0u8; RAGE_NATIVE_BUCKET_COUNT * 8];
    if !reader.read_bytes(table_va, &mut buf) {
        return None;
    }
    let mut non_null = 0usize;
    let mut unique_ptrs = std::collections::BTreeSet::new();
    let mut sample_nodes = Vec::with_capacity(12);
    for b in 0..RAGE_NATIVE_BUCKET_COUNT {
        let off = b * 8;
        let ptr = u64::from_le_bytes([
            buf[off],
            buf[off + 1],
            buf[off + 2],
            buf[off + 3],
            buf[off + 4],
            buf[off + 5],
            buf[off + 6],
            buf[off + 7],
        ]);
        if ptr == 0 {
            continue;
        }
        if !is_plausible_usermode_ptr(ptr) {
            return None;
        }
        non_null += 1;
        unique_ptrs.insert(ptr);
        if sample_nodes.len() < 12 {
            sample_nodes.push(ptr);
        }
    }
    // A populated 256-bucket RAGE native table has many distinct non-null bucket heads.
    if non_null < 64 || unique_ptrs.len() < 64 {
        return None;
    }

    let mut verified_buckets = 0usize;
    for node_va in &sample_nodes {
        // Check handler[0] at +0x08 (Plain/XorSelfAddress) or +0x10 (SplitXor32).
        let h0_plain = read_u64_mem(reader, node_va.wrapping_add(0x08)).unwrap_or(0);
        let h0_split = read_u64_mem(reader, node_va.wrapping_add(0x10)).unwrap_or(0);
        if is_va_in_exec_sections(pe, live_base, h0_plain)
            || is_va_in_exec_sections(pe, live_base, h0_split)
        {
            verified_buckets += 1;
        }
    }
    if verified_buckets < 4 {
        return None;
    }

    let (enc, sample) = walk_rage_native_registration_table_auto(
        reader,
        table_va,
        live_base,
        pe.size_of_image as u64,
        256,
    );
    Some((non_null, verified_buckets, enc, sample.len()))
}

/// Game-agnostic, read-only structural scanner locating live 256-bucket RAGE
/// `scrNativeRegistrationTable` candidates inside writable `.data` sections (both inline tables
/// and single pointers to heap-allocated bucket tables).
pub fn probe_native_registration_table_candidates(
    pe: &backlot_scan::PeImageView<'_>,
    reader: &dyn backlot_scan::MemoryReader,
    live_base: u64,
    max_candidates: usize,
) -> Vec<NativeTableCandidate> {
    if live_base == 0 || max_candidates == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen_tables = std::collections::BTreeSet::new();

    for sec in &pe.sections {
        if !sec.is_readable() || !sec.is_writable() || sec.is_executable() {
            continue;
        }
        let Some((base_rva, slice)) = pe.section_slice(sec) else {
            continue;
        };
        if slice.len() < 2048 {
            continue;
        }

        // Fast linear pass over `.data`: detect runs of plausible user-mode pointers (inline
        // 256-bucket table) without issuing MemoryReader syscalls on non-matching bytes.
        let mut run_len = 0usize;
        let mut off = 0usize;
        while off + 8 <= slice.len() && out.len() < max_candidates {
            let val = u64::from_le_bytes([
                slice[off],
                slice[off + 1],
                slice[off + 2],
                slice[off + 3],
                slice[off + 4],
                slice[off + 5],
                slice[off + 6],
                slice[off + 7],
            ]);
            if is_plausible_usermode_ptr(val) {
                run_len += 1;
                if run_len == 64 {
                    let cand_start = off.saturating_sub(63 * 8);
                    let data_rva = base_rva.wrapping_add(cand_start as u32);
                    let table_va = live_base.wrapping_add(data_rva as u64);
                    if seen_tables.insert(table_va) {
                        if let Some((non_null, verified, enc, count)) =
                            verify_bucket_table(pe, reader, live_base, table_va)
                        {
                            out.push(NativeTableCandidate {
                                data_rva,
                                table_va,
                                indirect_pointer: false,
                                non_null_buckets: non_null,
                                verified_buckets: verified,
                                detected_encoding: enc,
                                sample_native_count: count,
                            });
                            off = cand_start + RAGE_NATIVE_BUCKET_COUNT * 8;
                            run_len = 0;
                            continue;
                        }
                    }
                }
            } else {
                run_len = 0;
            }
            off += 8;
        }
    }

    out
}

/// Read-only live world telemetry snapshot populated on the host RAGE script fiber via
/// [`LiveNativeInvoker`] (game-agnostic across RAGE 8 & RAGE 9).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrackedActorProbe {
    pub handle: u32,
    pub model_hash: u32,
    pub health_norm: f32,
    pub coords: [f32; 3],
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LiveWorldProbeSnapshot {
    pub is_pause_menu_active: bool,
    pub player_ped_handle: u32,
    pub player_model_hash: u32,
    pub player_health_norm: f32,
    pub player_coords: [f32; 3],
    pub focused_entity_handle: u32,
    pub focused_model_hash: u32,
    pub focused_health_norm: f32,
    pub focused_coords: [f32; 3],
    #[serde(default)]
    pub tracked_actors: Vec<TrackedActorProbe>,
    pub time_of_day_sec: u32,
    pub player_cash_cents: i64,
    pub world_reputation: i32,
    pub game_timer_ms: u32,
    pub invoked_ticks: u64,
    pub active_native_prompts: usize,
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

/// Game-agnostic Tier 0B script-fiber native invoker.
///
/// Consumes handler RVAs discovered by [`walk_rage_native_registration_table_auto`] together with
/// an optional external [`backlot_scan::NativeCrossmap`] (`crossmap.blcm`), and strictly refuses
/// any native call attempted off the bound host script-fiber thread.
#[derive(Debug, Default)]
pub struct LiveNativeInvoker {
    handlers: BTreeMap<u64, u64>,
    crossmap: Option<backlot_scan::NativeCrossmap>,
    fiber_thread: Option<std::thread::ThreadId>,
    fiber_violations: u64,
    invoke_count: u64,
}

impl LiveNativeInvoker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Populate handler VAs from live [`crate::NativeDumpEntry`] records relative to `image_base`.
    pub fn load_from_dump_entries(
        &mut self,
        image_base: u64,
        entries: &[crate::NativeDumpEntry],
    ) -> usize {
        if image_base == 0 {
            return 0;
        }
        let mut loaded = 0usize;
        for entry in entries {
            if entry.hash != 0 && entry.handler_rva != 0 {
                self.handlers
                    .insert(entry.hash, image_base.wrapping_add(entry.handler_rva));
                loaded += 1;
            }
        }
        loaded
    }

    /// Register a single resolved native handler VA (primarily for targeted tests/overrides).
    pub fn register_handler_va(&mut self, hash: u64, handler_va: u64) {
        if hash != 0 && handler_va != 0 {
            self.handlers.insert(hash, handler_va);
        }
    }

    /// Attach an external canonical-to-current-build [`backlot_scan::NativeCrossmap`].
    pub fn set_crossmap(&mut self, crossmap: backlot_scan::NativeCrossmap) {
        self.crossmap = Some(crossmap);
    }

    pub fn handler_count(&self) -> usize {
        self.handlers.len()
    }

    pub fn fiber_violations(&self) -> u64 {
        self.fiber_violations
    }

    pub fn invoke_count(&self) -> u64 {
        self.invoke_count
    }

    /// Pin this invoker to the calling thread (must be called on the hooked RAGE script fiber).
    pub fn bind_current_thread_as_fiber(&mut self) {
        self.fiber_thread = Some(std::thread::current().id());
    }

    /// Returns `true` iff this invoker has been bound and is currently executing on that fiber.
    pub fn is_on_fiber(&self) -> bool {
        self.fiber_thread == Some(std::thread::current().id())
    }

    /// Resolve a canonical (via crossmap) or direct current-build native hash to its handler VA.
    pub fn resolve_handler_va(&self, hash: u64) -> Option<u64> {
        if let Some(cm) = &self.crossmap {
            if let Some(current) = cm.translate(hash) {
                if let Some(&va) = self.handlers.get(&current) {
                    return Some(va);
                }
            }
        }
        self.handlers.get(&hash).copied()
    }

    /// Invoke a resolved RAGE script native strictly on the bound script fiber.
    ///
    /// Fails closed (increments `fiber_violations` and returns `false` without jumping) if called
    /// before [`Self::bind_current_thread_as_fiber`] or from any other OS thread.
    #[allow(unsafe_code)]
    pub fn invoke_on_fiber(&mut self, hash: u64, ctx: &mut ScrNativeCallContext) -> bool {
        if !self.is_on_fiber() {
            self.fiber_violations = self.fiber_violations.saturating_add(1);
            return false;
        }
        let Some(va) = self.resolve_handler_va(hash) else {
            return false;
        };
        ctx.return_value = ctx.result_storage.as_mut_ptr();
        ctx.args = ctx.arg_storage.as_mut_ptr();
        // SAFETY: Caller has bound the active RAGE script fiber thread and `va` was validated as
        // an in-image `scrNativeHandler` (`extern "C" fn(*mut ScrNativeCallContext)`).
        unsafe {
            let handler: extern "C" fn(*mut ScrNativeCallContext) =
                core::mem::transmute::<usize, extern "C" fn(*mut ScrNativeCallContext)>(va as usize);
            handler(ctx as *mut ScrNativeCallContext);
        }
        self.invoke_count = self.invoke_count.saturating_add(1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_scan::SliceMemoryReader;

    #[test]
    fn native_registration_walker_reads_plain_and_xor_nodes_and_guards_cycles() {
        let base = 0x1000_0000u64;
        let mut mem = vec![0u8; 0x2000];
        let table_off = 0x0100usize;
        let node1_off = 0x1000usize;
        let node2_off = 0x1100usize;
        let node1_va = base + node1_off as u64;
        let node2_va = base + node2_off as u64;

        // Bucket 5 -> node1 -> node2 -> node1 (cycle!)
        mem[table_off + 5 * 8..table_off + 6 * 8].copy_from_slice(&node1_va.to_le_bytes());

        // Populate XOR-encoded node1 with 2 entries
        let next1_enc = node2_va ^ node1_va;
        mem[node1_off..node1_off + 8].copy_from_slice(&next1_enc.to_le_bytes());
        let h1 = base + 0x1234;
        let h2 = base + 0x5678;
        mem[node1_off + 0x08..node1_off + 0x10].copy_from_slice(&h1.to_le_bytes());
        mem[node1_off + 0x10..node1_off + 0x18].copy_from_slice(&h2.to_le_bytes());
        let count1_enc = 2u32 ^ ((node1_va + 0x40) as u32);
        mem[node1_off + 0x40..node1_off + 0x44].copy_from_slice(&count1_enc.to_le_bytes());
        let hash1_enc = 0xDEAD_BEEF_0000_0001u64 ^ (node1_va + 0x48);
        let hash2_enc = 0xDEAD_BEEF_0000_0002u64 ^ (node1_va + 0x50);
        mem[node1_off + 0x48..node1_off + 0x50].copy_from_slice(&hash1_enc.to_le_bytes());
        mem[node1_off + 0x50..node1_off + 0x58].copy_from_slice(&hash2_enc.to_le_bytes());

        // node2 cycles back to node1 and has 1 entry
        let next2_enc = node1_va ^ node2_va;
        mem[node2_off..node2_off + 8].copy_from_slice(&next2_enc.to_le_bytes());
        let h3 = base + 0x9ABC;
        mem[node2_off + 0x08..node2_off + 0x10].copy_from_slice(&h3.to_le_bytes());
        let count2_enc = 1u32 ^ ((node2_va + 0x40) as u32);
        mem[node2_off + 0x40..node2_off + 0x44].copy_from_slice(&count2_enc.to_le_bytes());
        let hash3_enc = 0xDEAD_BEEF_0000_0003u64 ^ (node2_va + 0x48);
        mem[node2_off + 0x48..node2_off + 0x50].copy_from_slice(&hash3_enc.to_le_bytes());

        let reader = SliceMemoryReader {
            base_addr: base,
            bytes: &mem,
        };
        let found = walk_rage_native_registration_table(
            &reader,
            base + table_off as u64,
            base,
            0x20000,
            NativeNodeEncoding::XorSelfAddress,
            100,
        );
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].hash, 0xDEAD_BEEF_0000_0001);
        assert_eq!(found[0].handler_rva, 0x1234);
        assert_eq!(found[2].hash, 0xDEAD_BEEF_0000_0003);
        assert_eq!(found[2].handler_rva, 0x9ABC);

        // Auto-detect encoding without specifying XorSelfAddress explicitly.
        let (enc, auto_found) = walk_rage_native_registration_table_auto(
            &reader,
            base + table_off as u64,
            base,
            0x20000,
            100,
        );
        assert_eq!(enc, Some(NativeNodeEncoding::XorSelfAddress));
        assert_eq!(auto_found.len(), 3);
    }

    #[test]
    fn structural_probe_discovers_inline_native_registration_table_in_data() {
        use backlot_scan::{
            PeImageView, IMAGE_SCN_CNT_CODE, IMAGE_SCN_MEM_EXECUTE, IMAGE_SCN_MEM_READ,
            IMAGE_SCN_MEM_WRITE,
        };

        let base = 0x7FF6_1000_0000u64;
        let mut img = vec![0u8; 0x10000];
        // Minimal mapped PE32+ with .text (0x1000..0x2000) and .data (0x2000..0x10000)
        img[0..2].copy_from_slice(b"MZ");
        img[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        img[0x80..0x84].copy_from_slice(b"PE\0\0");
        let coff = 0x84;
        img[coff + 2..coff + 4].copy_from_slice(&2u16.to_le_bytes());
        img[coff + 16..coff + 18].copy_from_slice(&0xF0u16.to_le_bytes());
        let opt = coff + 20;
        img[opt..opt + 2].copy_from_slice(&0x020bu16.to_le_bytes());
        img[opt + 24..opt + 32].copy_from_slice(&base.to_le_bytes());
        img[opt + 0x38..opt + 0x3c].copy_from_slice(&0x10000u32.to_le_bytes());
        img[opt + 0x3c..opt + 0x40].copy_from_slice(&0x400u32.to_le_bytes());

        let sec0 = opt + 0xF0;
        img[sec0..sec0 + 5].copy_from_slice(b".text");
        img[sec0 + 8..sec0 + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 12..sec0 + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 36..sec0 + 40].copy_from_slice(
            &(IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_READ).to_le_bytes(),
        );

        let sec1 = sec0 + 40;
        img[sec1..sec1 + 5].copy_from_slice(b".data");
        img[sec1 + 8..sec1 + 12].copy_from_slice(&0xE000u32.to_le_bytes());
        img[sec1 + 12..sec1 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec1 + 36..sec1 + 40]
            .copy_from_slice(&(IMAGE_SCN_MEM_READ | IMAGE_SCN_MEM_WRITE).to_le_bytes());

        // Place 256-bucket table at RVA 0x2100 and 80 plain nodes starting at RVA 0x4000.
        let table_rva = 0x2100usize;
        for b in 0..80usize {
            let node_rva = 0x4000 + b * 0x80;
            let node_va = base + node_rva as u64;
            img[table_rva + b * 8..table_rva + (b + 1) * 8].copy_from_slice(&node_va.to_le_bytes());
            let handler_va = base + 0x1020 + (b as u64) * 4;
            img[node_rva + 0x08..node_rva + 0x10].copy_from_slice(&handler_va.to_le_bytes());
            img[node_rva + 0x40..node_rva + 0x44].copy_from_slice(&1u32.to_le_bytes());
            let hash = 0x1111_2222_0000_0001u64 + b as u64;
            img[node_rva + 0x48..node_rva + 0x50].copy_from_slice(&hash.to_le_bytes());
        }

        let pe = PeImageView::parse(&img, true).unwrap();
        let reader = SliceMemoryReader {
            base_addr: base,
            bytes: &img,
        };
        let cands = probe_native_registration_table_candidates(&pe, &reader, base, 4);
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].data_rva, 0x2100);
        assert_eq!(cands[0].detected_encoding, Some(NativeNodeEncoding::Plain));
        assert_eq!(cands[0].sample_native_count, 80);
    }

    #[allow(unsafe_code)]
    extern "C" fn mock_rage_add_and_vec3_handler(ctx_ptr: *mut ScrNativeCallContext) {
        let ctx = unsafe { &mut *ctx_ptr };
        let a = unsafe { *ctx.args } as i32;
        let b = unsafe { *ctx.args.add(1) } as i32;
        unsafe {
            *ctx.return_value = (a + b) as i64 as u64;
        }
    }

    #[test]
    fn live_native_invoker_enforces_fiber_and_translates_crossmap() {
        let mut invoker = LiveNativeInvoker::new();
        let canonical_hash = 0x1111_2222_3333_4444u64;
        let current_hash = 0x9999_AAAA_BBBB_CCCCu64;

        let handler_va = mock_rage_add_and_vec3_handler as *const () as usize as u64;
        invoker.register_handler_va(current_hash, handler_va);

        let cm = backlot_scan::NativeCrossmap::from_text(
            "test_game",
            "1.0",
            "0x1111222233334444 0x9999AAAABBBBCCCC\n",
        )
        .unwrap();
        invoker.set_crossmap(cm);

        // Before fiber binding, invocation must fail closed and record a violation.
        let mut ctx = ScrNativeCallContext::new();
        ctx.push_i32(17);
        ctx.push_i32(25);
        assert!(!invoker.invoke_on_fiber(canonical_hash, &mut ctx));
        assert_eq!(invoker.fiber_violations(), 1);
        assert_eq!(invoker.invoke_count(), 0);

        // Bind current thread as the script fiber and invoke via canonical hash.
        invoker.bind_current_thread_as_fiber();
        assert!(invoker.is_on_fiber());
        assert!(invoker.invoke_on_fiber(canonical_hash, &mut ctx));
        assert_eq!(ctx.result_i32(), 42);
        assert_eq!(invoker.invoke_count(), 1);
        assert_eq!(invoker.fiber_violations(), 1);

        // Invoking from a different OS thread must fail closed and increment fiber_violations.
        let handle = std::thread::spawn(move || {
            let mut off_ctx = ScrNativeCallContext::new();
            off_ctx.push_i32(1);
            off_ctx.push_i32(2);
            let ok = invoker.invoke_on_fiber(canonical_hash, &mut off_ctx);
            (ok, invoker.fiber_violations(), invoker.invoke_count())
        });
        let (ok, violations, invokes) = handle.join().unwrap();
        assert!(!ok);
        assert_eq!(violations, 2);
        assert_eq!(invokes, 1);
    }

    #[test]
    fn pe_canonical_native_extractor_discovers_register_native_call_sites() {
        use backlot_scan::{
            PeImageView, IMAGE_SCN_CNT_CODE, IMAGE_SCN_MEM_EXECUTE, IMAGE_SCN_MEM_READ,
        };

        let base = 0x7FF6_1000_0000u64;
        let mut img = vec![0u8; 0x8000];
        img[0..2].copy_from_slice(b"MZ");
        img[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        img[0x80..0x84].copy_from_slice(b"PE\0\0");
        let coff = 0x84;
        img[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
        img[coff + 16..coff + 18].copy_from_slice(&0xF0u16.to_le_bytes());
        let opt = coff + 20;
        img[opt..opt + 2].copy_from_slice(&0x020bu16.to_le_bytes());
        img[opt + 24..opt + 32].copy_from_slice(&base.to_le_bytes());
        img[opt + 0x38..opt + 0x3c].copy_from_slice(&0x8000u32.to_le_bytes());
        img[opt + 0x3c..opt + 0x40].copy_from_slice(&0x400u32.to_le_bytes());

        let sec0 = opt + 0xF0;
        img[sec0..sec0 + 5].copy_from_slice(b".text");
        img[sec0 + 8..sec0 + 12].copy_from_slice(&0x7000u32.to_le_bytes());
        img[sec0 + 12..sec0 + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 36..sec0 + 40].copy_from_slice(
            &(IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_READ).to_le_bytes(),
        );

        let register_native_rva = 0x6000i64;
        for idx in 0..120usize {
            let site_rva = 0x1200 + idx * 24;
            let handler_rva = 0x4000i64 + (idx as i64) * 16;
            let hash = 0x0962_7588_9B8E_0000u64 + idx as u64;
            let disp = (handler_rva - (site_rva as i64 + 7)) as i32;
            let rel = (register_native_rva - (site_rva as i64 + 22)) as i32;
            img[site_rva..site_rva + 3].copy_from_slice(&[0x48, 0x8D, 0x15]);
            img[site_rva + 3..site_rva + 7].copy_from_slice(&disp.to_le_bytes());
            img[site_rva + 7..site_rva + 9].copy_from_slice(&[0x48, 0xB9]);
            img[site_rva + 9..site_rva + 17].copy_from_slice(&hash.to_le_bytes());
            img[site_rva + 17] = 0xE8;
            img[site_rva + 18..site_rva + 22].copy_from_slice(&rel.to_le_bytes());
        }

        let pe = PeImageView::parse(&img, true).unwrap();
        let found = extract_canonical_native_handlers_from_pe(&pe);
        assert_eq!(found.len(), 120);
        assert_eq!(found[0].hash, 0x0962_7588_9B8E_0000);
        assert_eq!(found[0].handler_rva, 0x4000);
        assert_eq!(found[119].hash, 0x0962_7588_9B8E_0000 + 119);
        assert_eq!(found[119].handler_rva, 0x4000 + 119 * 16);
    }
}
