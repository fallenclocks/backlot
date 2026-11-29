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

/// RAGE 8/9 `scrNativeRegistrationNode` bucket count (`256` hash buckets).
pub const RAGE_NATIVE_BUCKET_COUNT: usize = 256;
/// Maximum handlers stored inline per `scrNativeRegistrationNode`.
pub const RAGE_NATIVE_NODE_CAPACITY: usize = 7;

/// Layout variant describing how `scrNativeRegistrationNode` stores its `next`, `num_entries`,
/// and `hashes` fields across RAGE builds (plain vs XOR-obfuscated pointers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeNodeEncoding {
    /// Unobfuscated layout:
    /// `[0x00] next: u64`, `[0x08..0x40] handlers: [u64; 7]`, `[0x40] num_entries: u32`,
    /// `[0x48..0x80] hashes: [u64; 7]`.
    Plain,
    /// RAGE 8/9 obfuscated node layout where `next` and `num_entries` are XOR-encoded with their
    /// own virtual addresses (`raw_next ^ node_va`, `raw_count ^ (node_va + count_off)`).
    XorSelfAddress,
}

fn read_u64_mem(reader: &dyn backlot_scan::MemoryReader, addr: u64) -> Option<u64> {
    let mut buf = [0u8; 8];
    reader.read_bytes(addr, &mut buf).then(|| u64::from_le_bytes(buf))
}

fn read_u32_mem(reader: &dyn backlot_scan::MemoryReader, addr: u64) -> Option<u32> {
    let mut buf = [0u8; 4];
    reader.read_bytes(addr, &mut buf).then(|| u32::from_le_bytes(buf))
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
            if !visited_nodes.insert(node_va) {
                break;
            }
            hops += 1;

            let Some(raw_next) = read_u64_mem(reader, node_va) else {
                break;
            };
            let next_va = match encoding {
                NativeNodeEncoding::Plain => raw_next,
                NativeNodeEncoding::XorSelfAddress => raw_next ^ node_va,
            };

            let count_addr = node_va.wrapping_add(0x40);
            let Some(raw_count) = read_u32_mem(reader, count_addr) else {
                break;
            };
            let count = match encoding {
                NativeNodeEncoding::Plain => raw_count as usize,
                NativeNodeEncoding::XorSelfAddress => (raw_count ^ (count_addr as u32)) as usize,
            };
            if count > RAGE_NATIVE_NODE_CAPACITY {
                break;
            }

            for slot in 0..count {
                if entries.len() >= max_entries {
                    break;
                }
                let handler_addr = node_va.wrapping_add(0x08 + (slot as u64) * 8);
                let hash_addr = node_va.wrapping_add(0x48 + (slot as u64) * 8);
                let (Some(handler_va), Some(raw_hash)) =
                    (read_u64_mem(reader, handler_addr), read_u64_mem(reader, hash_addr))
                else {
                    break;
                };
                let hash = match encoding {
                    NativeNodeEncoding::Plain => raw_hash,
                    NativeNodeEncoding::XorSelfAddress => raw_hash ^ hash_addr,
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
    }
}
