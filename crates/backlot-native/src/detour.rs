use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use iced_x86::{BlockEncoder, BlockEncoderOptions, Decoder, DecoderError, DecoderOptions, Instruction, InstructionBlock, OpKind};
use thiserror::Error;

/// Minimum byte length of an x86-64 absolute indirect jump `FF 25 00 00 00 00 <u64>`.
pub const X64_ABS_JMP_LEN: usize = 14;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DetourError {
    #[error("target code buffer too short (need at least {need} bytes, got {got})")]
    BufferTooShort { need: usize, got: usize },
    #[error("unsupported x64 opcode 0x{0:02x} at prologue offset {1}")]
    UnsupportedOpcode(u8, usize),
    #[error("RIP-relative relocation out of 32-bit range for instruction at offset {0}")]
    RelocationOutOfRange(usize),
    #[error("target already starts with an absolute-jump detour (FF 25 00 00 00 00)")]
    AlreadyDetoured,
    #[error(
        "target entry path ends after {0} bytes (jump or return), before the 14 a detour overwrites"
    )]
    PrologueEndsEarly(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedInsn {
    pub offset: usize,
    pub len: usize,
    pub rip_disp_offset: Option<usize>,
}

/// Decode x86-64 function prologue instructions with `iced-x86` until at least `min_bytes` are covered.
pub fn analyze_x64_prologue(code: &[u8], min_bytes: usize) -> Result<Vec<DecodedInsn>, DetourError> {
    if code.len() < min_bytes {
        return Err(DetourError::BufferTooShort {
            need: min_bytes,
            got: code.len(),
        });
    }
    let mut decoder = Decoder::with_ip(64, code, 0, DecoderOptions::NONE);
    let mut insns = Vec::new();
    let mut covered = 0usize;

    while covered < min_bytes {
        if !decoder.can_decode() {
            return Err(DetourError::BufferTooShort {
                need: min_bytes,
                got: code.len(),
            });
        }
        let insn = decoder.decode();
        if insn.is_invalid() || insn.len() == 0 {
            if decoder.last_error() == DecoderError::NoMoreBytes {
                return Err(DetourError::BufferTooShort {
                    need: min_bytes,
                    got: code.len(),
                });
            }
            let off = (insn.ip() as usize).min(code.len().saturating_sub(1));
            return Err(DetourError::UnsupportedOpcode(code[off], off));
        }

        let co = decoder.get_constant_offsets(&insn);
        let rip_disp_offset =
            if co.has_displacement() && insn.is_ip_rel_memory_operand() && co.displacement_size() == 4
            {
                Some(co.displacement_offset())
            } else if co.has_immediate()
                && matches!(
                    insn.op0_kind(),
                    OpKind::NearBranch32 | OpKind::NearBranch64
                )
                && co.immediate_size() == 4
            {
                Some(co.immediate_offset())
            } else {
                None
            };

        let len = insn.len();
        insns.push(DecodedInsn {
            offset: insn.ip() as usize,
            len,
            rip_disp_offset,
        });
        covered += len;
    }
    Ok(insns)
}

/// Self-contained x86-64 absolute detour + relocated trampoline blueprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetourPatch {
    pub target_addr: u64,
    pub hook_addr: u64,
    pub trampoline_addr: u64,
    pub stolen_len: usize,
    pub original_bytes: Vec<u8>,
    pub patch_bytes: Vec<u8>,
    pub trampoline_bytes: Vec<u8>,
}

/// How many times a guarded patch write stops the process, finds a thread in the way and
/// backs off before it gives up and reports [`PatchWriteError::ThreadsBusy`].
pub const PATCH_WRITE_MAX_ATTEMPTS: u32 = 8;

/// Why a guarded live-code patch write was refused. In every case no byte of the target was
/// changed.
#[derive(Debug, Clone, Copy, Error, PartialEq, Eq)]
pub enum PatchWriteError {
    #[error("patch address is not a valid code address or the patch is empty")]
    InvalidTarget,
    #[error("VirtualProtect could not make the target writable")]
    ProtectFailed,
    #[error("could not enumerate or open every thread of the process")]
    ThreadSnapshotFailed,
    #[error(
        "a thread was still executing inside the patched bytes (or could not be inspected) \
         after {attempts} attempts"
    )]
    ThreadsBusy { attempts: u32 },
    #[error("target was not writable once the other threads were suspended")]
    NotWritable,
}

/// What one successful guarded patch write had to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchWriteReport {
    /// Attempts used, counting the successful one (`1` when nothing was in the way).
    pub attempts: u32,
    /// Threads that were suspended while the bytes were written.
    pub threads_suspended: u32,
}

/// Result of one stop-the-world attempt inside [`retry_patch_attempts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchAttempt<T> {
    /// The write happened.
    Done(T),
    /// A thread was in the way; nothing was written and trying again may succeed.
    Busy,
    /// Nothing was written and trying again cannot help.
    Fatal(PatchWriteError),
}

/// `true` when a thread stopped at instruction pointer `ip` makes overwriting
/// `[patch_addr, patch_addr + patch_len)` unsafe.
///
/// A thread stopped exactly at `patch_addr` has not started the first instruction yet: after
/// the write it simply executes the new first instruction, which is a whole instruction in both
/// the original code and the detour jump. Any other address inside the range may be the middle
/// of the bytes about to change, so it blocks the write.
#[inline]
pub fn ip_blocks_patch(ip: u64, patch_addr: u64, patch_len: usize) -> bool {
    let offset = ip.wrapping_sub(patch_addr);
    offset != 0 && offset < patch_len as u64
}

/// Runs `attempt` until it reports [`PatchAttempt::Done`] or [`PatchAttempt::Fatal`], at most
/// `max_attempts` times, calling `backoff(n)` after the `n`-th busy attempt (1-based) when
/// another attempt will follow. Returns the value together with the number of attempts used.
pub fn retry_patch_attempts<T>(
    max_attempts: u32,
    mut attempt: impl FnMut() -> PatchAttempt<T>,
    mut backoff: impl FnMut(u32),
) -> Result<(T, u32), PatchWriteError> {
    let mut used = 0u32;
    while used < max_attempts {
        used += 1;
        match attempt() {
            PatchAttempt::Done(value) => return Ok((value, used)),
            PatchAttempt::Fatal(err) => return Err(err),
            PatchAttempt::Busy => {
                if used < max_attempts {
                    backoff(used);
                }
            }
        }
    }
    Err(PatchWriteError::ThreadsBusy { attempts: used })
}

/// Counts the calls currently executing inside a detour entry (or a family of entries that is
/// installed and removed together).
///
/// Uninstall restores the original bytes first and then waits on this counter before it tears
/// down state the entries use. The counter cannot see a thread that has already taken the
/// detour jump but has not reached [`InFlightCalls::enter`] yet, so nothing an entry needs in
/// order to reach the game's original function may depend on it: trampoline slots are never
/// cleared and live trampolines are never freed (see [`publish_trampoline`]).
#[derive(Debug, Default)]
pub struct InFlightCalls(AtomicU32);

impl InFlightCalls {
    pub const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    /// Marks the calling thread as inside the entry until the returned guard drops. Two atomic
    /// operations, no allocation.
    #[inline]
    pub fn enter(&self) -> InFlightGuard<'_> {
        self.0.fetch_add(1, Ordering::AcqRel);
        InFlightGuard(&self.0)
    }

    pub fn current(&self) -> u32 {
        self.0.load(Ordering::Acquire)
    }

    /// Waits until no call is in flight. Returns `false` if `timeout` passed first.
    pub fn wait_until_drained(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut spins = 0u32;
        while self.0.load(Ordering::Acquire) != 0 {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            if spins < 64 {
                core::hint::spin_loop();
                spins += 1;
            } else {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        true
    }
}

/// Leaves the entry counted by [`InFlightCalls::enter`] when dropped.
#[derive(Debug)]
pub struct InFlightGuard<'a>(&'a AtomicU32);

impl Drop for InFlightGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Stores `trampoline` in a detour entry's trampoline slot and returns the previous value.
///
/// Slot rules, which together make it impossible for an entry to run with a zero slot:
/// 1. Publish before the jump is written into the target. An entry is only reachable through
///    that jump, so it always finds the trampoline.
/// 2. Never clear a slot whose jump has been live, and never free that trampoline. Uninstall
///    restores the target bytes and leaves the slot pointing at the (still valid) trampoline,
///    so a thread that took the jump just before the restore still reaches the original.
/// 3. If the jump could not be written, put the previous value back with
///    [`unpublish_trampoline`]; the entry never became reachable through this install.
#[inline]
pub fn publish_trampoline(slot: &AtomicUsize, trampoline: usize) -> usize {
    slot.swap(trampoline, Ordering::AcqRel)
}

/// Undoes [`publish_trampoline`] after the jump could not be written (rule 3). `previous` is
/// either `0` (the entry has never been reachable) or an older trampoline that is still valid.
#[inline]
pub fn unpublish_trampoline(slot: &AtomicUsize, previous: usize) {
    slot.store(previous, Ordering::Release);
}

/// Emit a 14-byte x64 absolute jump `FF 25 00 00 00 00 <addr_le64>`.
pub fn encode_abs_jmp(dest: u64) -> [u8; X64_ABS_JMP_LEN] {
    let mut out = [0u8; X64_ABS_JMP_LEN];
    out[0] = 0xFF;
    out[1] = 0x25;
    out[6..14].copy_from_slice(&dest.to_le_bytes());
    out
}

/// Build an x64 absolute-jump detour patch and `iced-x86` relocated trampoline (including short
/// branch widening, RIP-relative displacements, and AVX/LTCG prologues).
pub fn build_abs_jmp_detour(
    target_addr: u64,
    hook_addr: u64,
    code_at_target: &[u8],
    trampoline_addr: u64,
) -> Result<DetourPatch, DetourError> {
    // `FF 25 00 00 00 00 <addr>` is the jump this module writes (and a common form in other
    // hooking tools). Its eight address bytes are data, not instructions, and our own jump
    // would overwrite them, so the relocated copy would jump back into our hook forever. This
    // also stops a second detour being stacked on one of ours whose removal was refused.
    if code_at_target.len() >= 6 && code_at_target[..6] == [0xFF, 0x25, 0x00, 0x00, 0x00, 0x00] {
        return Err(DetourError::AlreadyDetoured);
    }
    let insns = analyze_x64_prologue(code_at_target, X64_ABS_JMP_LEN)?;
    let stolen_len = insns.iter().map(|d| d.len).sum::<usize>();
    let original_bytes = code_at_target[..stolen_len].to_vec();

    let mut patch_bytes = Vec::with_capacity(stolen_len);
    patch_bytes.extend_from_slice(&encode_abs_jmp(hook_addr));
    while patch_bytes.len() < stolen_len {
        patch_bytes.push(0x90); // NOP pad
    }

    let mut decoder = Decoder::with_ip(64, &original_bytes, target_addr, DecoderOptions::NONE);
    let mut decoded: Vec<Instruction> = Vec::with_capacity(insns.len());
    while decoder.can_decode() {
        let insn = decoder.decode();
        if insn.is_invalid() || insn.len() == 0 {
            let off = (insn.ip().saturating_sub(target_addr) as usize)
                .min(original_bytes.len().saturating_sub(1));
            return Err(DetourError::UnsupportedOpcode(original_bytes[off], off));
        }
        decoded.push(insn);
    }

    let block = InstructionBlock::new(&decoded, trampoline_addr);
    let encoded = BlockEncoder::encode(64, block, BlockEncoderOptions::NONE)
        .map_err(|_| DetourError::RelocationOutOfRange(0))?;
    let mut trampoline_bytes = encoded.code_buffer;
    trampoline_bytes.extend_from_slice(&encode_abs_jmp(target_addr.wrapping_add(stolen_len as u64)));

    Ok(DetourPatch {
        target_addr,
        hook_addr,
        trampoline_addr,
        stolen_len,
        original_bytes,
        patch_bytes,
        trampoline_bytes,
    })
}

/// Byte length of an x86-64 relative jump `E9 <rel32>`.
pub const X64_REL_JMP_LEN: usize = 5;

/// Where the relay stub sits inside the trampoline block of a chained detour
/// ([`build_chainable_detour`]). The first stub, at offset 0, is the "original" the hook calls.
pub const CHAIN_RELAY_OFFSET: usize = 16;

/// Absolute destination of a leading `E9 <rel32>` at `target_addr`, if the code starts with one.
pub fn leading_rel_jmp_target(target_addr: u64, code_at_target: &[u8]) -> Option<u64> {
    if code_at_target.len() < X64_REL_JMP_LEN || code_at_target[0] != 0xE9 {
        return None;
    }
    let rel = i32::from_le_bytes([
        code_at_target[1],
        code_at_target[2],
        code_at_target[3],
        code_at_target[4],
    ]);
    Some(
        target_addr
            .wrapping_add(X64_REL_JMP_LEN as u64)
            .wrapping_add(rel as i64 as u64),
    )
}

/// Offset just past the first instruction in `stolen` that ends the straight-line path (an
/// unconditional jump, a return or an interrupt) before the last stolen byte. Bytes after such
/// an instruction are not part of this function's entry path, so a patch must not cover them.
fn early_path_end(stolen: &[u8]) -> Option<usize> {
    use iced_x86::Mnemonic;
    let mut decoder = Decoder::with_ip(64, stolen, 0, DecoderOptions::NONE);
    while decoder.can_decode() {
        let insn = decoder.decode();
        if insn.is_invalid() || insn.len() == 0 {
            return None;
        }
        let end = insn.ip() as usize + insn.len();
        let ends_path = matches!(
            insn.mnemonic(),
            Mnemonic::Jmp
                | Mnemonic::Ret
                | Mnemonic::Retf
                | Mnemonic::Iret
                | Mnemonic::Iretd
                | Mnemonic::Iretq
                | Mnemonic::Int3
                | Mnemonic::Int
                | Mnemonic::Int1
                | Mnemonic::Ud2
        );
        if ends_path && end < stolen.len() {
            return Some(end);
        }
    }
    None
}

/// Build a detour for a function that other software may already have hooked (a system DLL
/// entry such as `IDXGISwapChain::Present`, which overlays patch too).
///
/// An earlier hook usually replaced the first instructions with `E9 <rel32>` and keeps a
/// trampoline that returns to `target + K`, where `K >= 5` is known only to that hook. Writing
/// the 14-byte absolute jump of [`build_abs_jmp_detour`] over such an entry overwrites
/// `target + K`, and the earlier hook's trampoline then lands in the middle of our jump.
///
/// So when the target starts with `E9 <rel32>`, only those five bytes are replaced:
/// - the patch is `E9 <rel32>` to a relay stub at `trampoline_addr + CHAIN_RELAY_OFFSET`, which
///   jumps to `hook_addr`;
/// - the stub at `trampoline_addr` jumps to the earlier jump's destination, so calling
///   [`DetourPatch::trampoline_addr`] as "the original" runs the earlier hook, which reaches the
///   real function through its own trampoline;
/// - `stolen_len` is 5 and no byte after the earlier jump is touched.
///
/// `trampoline_addr` must then be within `rel32` range of the target
/// ([`DetourError::RelocationOutOfRange`] otherwise).
///
/// A target that does not start with `E9` gets the ordinary inline detour, refused with
/// [`DetourError::PrologueEndsEarly`] when its first 14 bytes contain a jump or return that
/// ends the entry path early (some other hook form, or a function shorter than the patch).
pub fn build_chainable_detour(
    target_addr: u64,
    hook_addr: u64,
    code_at_target: &[u8],
    trampoline_addr: u64,
) -> Result<DetourPatch, DetourError> {
    let Some(previous_dest) = leading_rel_jmp_target(target_addr, code_at_target) else {
        let patch = build_abs_jmp_detour(target_addr, hook_addr, code_at_target, trampoline_addr)?;
        if let Some(end) = early_path_end(&patch.original_bytes) {
            return Err(DetourError::PrologueEndsEarly(end));
        }
        return Ok(patch);
    };

    let relay_addr = trampoline_addr.wrapping_add(CHAIN_RELAY_OFFSET as u64);
    let rel = relay_addr.wrapping_sub(target_addr.wrapping_add(X64_REL_JMP_LEN as u64)) as i64;
    let Ok(rel32) = i32::try_from(rel) else {
        return Err(DetourError::RelocationOutOfRange(0));
    };

    let mut patch_bytes = Vec::with_capacity(X64_REL_JMP_LEN);
    patch_bytes.push(0xE9);
    patch_bytes.extend_from_slice(&rel32.to_le_bytes());

    let mut trampoline_bytes = Vec::with_capacity(CHAIN_RELAY_OFFSET + X64_ABS_JMP_LEN);
    trampoline_bytes.extend_from_slice(&encode_abs_jmp(previous_dest));
    trampoline_bytes.resize(CHAIN_RELAY_OFFSET, 0xCC);
    trampoline_bytes.extend_from_slice(&encode_abs_jmp(hook_addr));

    Ok(DetourPatch {
        target_addr,
        hook_addr,
        trampoline_addr,
        stolen_len: X64_REL_JMP_LEN,
        original_bytes: code_at_target[..X64_REL_JMP_LEN].to_vec(),
        patch_bytes,
        trampoline_bytes,
    })
}

/// Decoded x86-64 instruction summary for offline PE analysis (RDR2 / GTA VI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisasmLine {
    pub rva: u64,
    pub len: usize,
    pub text: String,
    pub call_target: Option<u64>,
    pub is_ret: bool,
}

fn format_operand(insn: &Instruction, op: u32) -> String {
    match insn.op_kind(op) {
        OpKind::Register => format!("{:?}", insn.op_register(op)).to_ascii_lowercase(),
        OpKind::NearBranch16 | OpKind::NearBranch32 | OpKind::NearBranch64 => {
            format!("0x{:x}", insn.near_branch_target())
        }
        OpKind::Immediate8 => format!("0x{:x}", insn.immediate8()),
        OpKind::Immediate8_2nd => format!("0x{:x}", insn.immediate8_2nd()),
        OpKind::Immediate16 => format!("0x{:x}", insn.immediate16()),
        OpKind::Immediate32 => format!("0x{:x}", insn.immediate32()),
        OpKind::Immediate64 => format!("0x{:x}", insn.immediate64()),
        OpKind::Immediate8to16 => format!("0x{:x}", insn.immediate8to16() as u16),
        OpKind::Immediate8to32 => format!("0x{:x}", insn.immediate8to32() as u32),
        OpKind::Immediate8to64 => format!("0x{:x}", insn.immediate8to64() as u64),
        OpKind::Immediate32to64 => format!("0x{:x}", insn.immediate32to64() as u64),
        OpKind::Memory => {
            if insn.is_ip_rel_memory_operand() {
                return format!("[rip->0x{:x}]", insn.ip_rel_memory_address());
            }
            let base = insn.memory_base();
            let index = insn.memory_index();
            let scale = insn.memory_index_scale();
            let disp = insn.memory_displacement64() as i64;
            let mut parts = Vec::new();
            if base != iced_x86::Register::None {
                parts.push(format!("{base:?}").to_ascii_lowercase());
            }
            if index != iced_x86::Register::None {
                let idx_s = format!("{index:?}").to_ascii_lowercase();
                if scale > 1 {
                    parts.push(format!("{idx_s}*{scale}"));
                } else {
                    parts.push(idx_s);
                }
            }
            let mut body = parts.join("+");
            if disp != 0 || body.is_empty() {
                if disp < 0 && !body.is_empty() {
                    body.push_str(&format!("-0x{:x}", disp.unsigned_abs()));
                } else {
                    if !body.is_empty() {
                        body.push('+');
                    }
                    body.push_str(&format!("0x{:x}", disp as u64));
                }
            }
            format!("[{body}]")
        }
        other => format!("{other:?}"),
    }
}

/// Disassemble up to `max_insns` x86-64 instructions starting at `start_rva`.
pub fn disassemble_x64_slice(code: &[u8], start_rva: u64, max_insns: usize) -> Vec<DisasmLine> {
    let mut decoder = Decoder::with_ip(64, code, start_rva, DecoderOptions::NONE);
    let mut out = Vec::with_capacity(max_insns.min(256));
    while decoder.can_decode() && out.len() < max_insns {
        let insn = decoder.decode();
        if insn.is_invalid() || insn.len() == 0 {
            break;
        }
        let mnem = format!("{:?}", insn.mnemonic()).to_ascii_lowercase();
        let mut ops = Vec::with_capacity(insn.op_count() as usize);
        for op in 0..insn.op_count() {
            ops.push(format_operand(&insn, op));
        }
        let text = if ops.is_empty() {
            mnem
        } else {
            format!("{mnem} {}", ops.join(", "))
        };
        let call_target = if matches!(
            insn.mnemonic(),
            iced_x86::Mnemonic::Call | iced_x86::Mnemonic::Jmp
        ) && matches!(
            insn.op0_kind(),
            OpKind::NearBranch16 | OpKind::NearBranch32 | OpKind::NearBranch64
        ) {
            Some(insn.near_branch_target())
        } else {
            None
        };
        let is_ret = matches!(insn.mnemonic(), iced_x86::Mnemonic::Ret);
        out.push(DisasmLine {
            rva: insn.ip(),
            len: insn.len(),
            text,
            call_target,
            is_ret,
        });
    }
    out
}

#[cfg(target_os = "windows")]
pub mod win32 {
    #![allow(unsafe_code)]

    use core::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MemoryBasicInformation {
        base_address: *mut c_void,
        allocation_base: *mut c_void,
        allocation_protect: u32,
        partition_id: u16,
        _pad0: u16,
        region_size: usize,
        state: u32,
        protect: u32,
        mem_type: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn VirtualQuery(
            lp_address: *const c_void,
            lp_buffer: *mut MemoryBasicInformation,
            dw_length: usize,
        ) -> usize;
        fn VirtualAlloc(
            lp_address: *mut c_void,
            dw_size: usize,
            fl_allocation_type: u32,
            fl_protect: u32,
        ) -> *mut c_void;
        fn VirtualProtect(
            lp_address: *mut c_void,
            dw_size: usize,
            fl_new_protect: u32,
            lpfl_old_protect: *mut u32,
        ) -> i32;
        fn FlushInstructionCache(
            h_process: *mut c_void,
            lp_base_address: *const c_void,
            dw_size: usize,
        ) -> i32;
    }

    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_FREE: u32 = 0x10000;
    const PAGE_READWRITE: u32 = 0x04;
    const PAGE_EXECUTE_READ: u32 = 0x20;
    const PAGE_EXECUTE_READWRITE: u32 = 0x40;
    const MAX_REL32_SPAN: u64 = 0x7000_0000;

    /// Allocate writable memory within `±1.75 GiB` of `target_addr` so relocated RIP-relative
    /// instructions stay in `rel32` range. Call [`finalize_trampoline_rx`] after writing bytes.
    ///
    /// # Safety
    /// Caller owns the returned allocation for the lifetime of the hook.
    pub unsafe fn alloc_trampoline_near(target_addr: u64, size: usize) -> *mut u8 {
        let req_size = size.max(64);
        let min_addr = target_addr.saturating_sub(MAX_REL32_SPAN).max(0x10000);
        let max_addr = target_addr.saturating_add(MAX_REL32_SPAN);
        let mut cursor = min_addr;
        let mut mbi = core::mem::zeroed::<MemoryBasicInformation>();

        while cursor < max_addr {
            let queried = VirtualQuery(
                cursor as *const c_void,
                &mut mbi,
                core::mem::size_of::<MemoryBasicInformation>(),
            );
            if queried == 0 || mbi.region_size == 0 {
                break;
            }
            let region_base = mbi.base_address as u64;
            let aligned_base = (region_base.max(min_addr).saturating_add(0xFFFF)) & !0xFFFFu64;
            let region_end = region_base.saturating_add(mbi.region_size as u64);
            if mbi.state == MEM_FREE
                && aligned_base < region_end
                && region_end - aligned_base >= req_size as u64
            {
                let ptr = VirtualAlloc(
                    aligned_base as *mut c_void,
                    req_size,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                ) as *mut u8;
                if !ptr.is_null() {
                    return ptr;
                }
            }
            let next = region_base.saturating_add(mbi.region_size as u64);
            if next <= cursor {
                break;
            }
            cursor = next;
        }

        VirtualAlloc(
            core::ptr::null_mut(),
            req_size,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        ) as *mut u8
    }

    /// Transition a trampoline page from `PAGE_READWRITE` to `PAGE_EXECUTE_READ` (W^X) and flush I-cache.
    ///
    /// # Safety
    /// `ptr` must point to a valid committed allocation of at least `size` bytes.
    pub unsafe fn finalize_trampoline_rx(ptr: *mut u8, size: usize) -> bool {
        if ptr.is_null() || size == 0 {
            return false;
        }
        let mut old_prot = 0u32;
        if VirtualProtect(
            ptr as *mut c_void,
            size,
            PAGE_EXECUTE_READ,
            &mut old_prot,
        ) == 0
        {
            return false;
        }
        let _ = FlushInstructionCache(GetCurrentProcess(), ptr as *const c_void, size);
        true
    }

    /// Allocate executable memory for a detour trampoline.
    ///
    /// # Safety
    /// Caller owns the returned executable page for the lifetime of the hook.
    pub unsafe fn alloc_trampoline_page(size: usize) -> *mut u8 {
        VirtualAlloc(
            core::ptr::null_mut(),
            size.max(64),
            MEM_COMMIT | MEM_RESERVE,
            PAGE_EXECUTE_READWRITE,
        ) as *mut u8
    }

    /// Safely read `32` prologue bytes at `addr` under MSVC SEH protection (zero `Drop` guards
    /// inside `try_seh`).
    ///
    /// # Safety
    /// Caller must supply an address believed to point to executable code; unmapped or non-readable
    /// pages fail cleanly with `Err(SehFault)`.
    pub unsafe fn read_code_prologue_32(addr: u64) -> Result<[u8; 32], crate::seh::SehFault> {
        if addr < 0x10000 {
            return Err(crate::seh::SehFault {
                exception_code: 0xC000_0005,
                exception_address: addr as usize,
            });
        }
        crate::seh::try_seh(|| unsafe {
            let mut buf = [0u8; 32];
            core::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), 32);
            buf
        })
    }

    /// Write `bytes` over live code at `addr` and flush the instruction cache. Returns `false`
    /// without changing the target when the write could not be made safely; see
    /// [`write_code_patch_guarded`] for the rules and the reason.
    ///
    /// # Safety
    /// `addr` must point to valid code of at least `bytes.len()` bytes.
    pub unsafe fn write_code_patch(addr: u64, bytes: &[u8]) -> bool {
        write_code_patch_guarded(addr, bytes).is_ok()
    }

    /// Serialises guarded patch writes. Two threads that each suspend "every other thread" at
    /// the same moment would suspend each other and never resume. Taken before the first
    /// `SuspendThread`, never inside the suspended window.
    static PATCH_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Overwrite `bytes.len()` bytes of live code at `addr` while every other thread of the
    /// process is suspended, and only if none of them is executing inside those bytes.
    ///
    /// Other game threads may be running the target function while it is patched. Writing a
    /// 14-byte jump is not atomic, so a thread that is part-way through the old instructions
    /// (or that reads a half-written jump) would execute garbage. The write therefore runs as:
    ///
    /// 1. Make the target writable (`VirtualProtect`), outside the suspended window.
    /// 2. Enumerate the process's other threads with Toolhelp32 and open them. Everything that
    ///    allocates happens here.
    /// 3. Suspend each thread and read its instruction pointer with `GetThreadContext` (which
    ///    also waits until the suspension has really taken effect).
    /// 4. If any instruction pointer is inside the range ([`super::ip_blocks_patch`]), or a
    ///    thread could not be suspended or inspected: resume everything, back off and try again,
    ///    at most [`super::PATCH_WRITE_MAX_ATTEMPTS`] times. Then fail without writing.
    /// 5. Otherwise confirm the range is writable (`VirtualQuery`), copy the bytes, flush the
    ///    instruction cache, and resume every thread.
    ///
    /// Between the first `SuspendThread` and the last `ResumeThread` this function only makes
    /// direct system calls and touches memory it prepared beforehand: it does not allocate,
    /// take a lock, log, or enter an SEH frame, because a suspended thread may own the heap
    /// lock or any other lock. That is also why the copy is not SEH-guarded: with every other
    /// thread stopped the protection checked by `VirtualQuery` cannot change underneath it.
    ///
    /// Known limits: a thread created after the Toolhelp32 snapshot is not suspended, and a
    /// thread that is inside a function *called from* the stolen bytes is not detected (its
    /// instruction pointer is elsewhere; only its return address is in the range).
    ///
    /// The same call restores original bytes on uninstall.
    ///
    /// # Safety
    /// `addr` must point to valid code of at least `bytes.len()` bytes.
    pub unsafe fn write_code_patch_guarded(
        addr: u64,
        bytes: &[u8],
    ) -> Result<super::PatchWriteReport, super::PatchWriteError> {
        use super::{PatchAttempt, PatchWriteError};

        if addr < 0x10000 || bytes.is_empty() {
            return Err(PatchWriteError::InvalidTarget);
        }
        let len = bytes.len();
        let _serial = PATCH_WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut old_prot = 0u32;
        if VirtualProtect(addr as *mut c_void, len, PAGE_EXECUTE_READWRITE, &mut old_prot) == 0 {
            return Err(PatchWriteError::ProtectFailed);
        }

        let outcome = super::retry_patch_attempts(
            super::PATCH_WRITE_MAX_ATTEMPTS,
            || unsafe {
                match OtherThreads::open() {
                    Some(mut threads) => threads.suspend_and_write(addr, bytes),
                    None => PatchAttempt::Fatal(PatchWriteError::ThreadSnapshotFailed),
                }
            },
            |busy_attempts| {
                // The thread in the way only needs to run a few more instructions.
                if busy_attempts <= 2 {
                    std::thread::yield_now();
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            },
        );

        let mut unused = 0u32;
        let _ = VirtualProtect(addr as *mut c_void, len, old_prot, &mut unused);
        let _ = FlushInstructionCache(GetCurrentProcess(), addr as *const c_void, len);

        outcome.map(|(threads_suspended, attempts)| super::PatchWriteReport {
            attempts,
            threads_suspended,
        })
    }

    #[repr(C)]
    struct ThreadEntry32 {
        size: u32,
        usage: u32,
        thread_id: u32,
        owner_process_id: u32,
        base_priority: i32,
        delta_priority: i32,
        flags: u32,
    }

    /// Win64 `CONTEXT` (1232 bytes, 16-byte aligned). Only `ContextFlags` and `Rip` are used.
    #[cfg(target_arch = "x86_64")]
    #[repr(C, align(16))]
    struct ThreadContext {
        raw: [u8; 1232],
    }

    #[cfg(target_arch = "x86_64")]
    const CONTEXT_FLAGS_OFFSET: usize = 0x30;
    #[cfg(target_arch = "x86_64")]
    const CONTEXT_RIP_OFFSET: usize = 0xF8;
    /// `CONTEXT_AMD64 | CONTEXT_CONTROL`.
    #[cfg(target_arch = "x86_64")]
    const CONTEXT_CONTROL: u32 = 0x0010_0001;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcessId() -> u32;
        fn GetCurrentThreadId() -> u32;
        fn GetLastError() -> u32;
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> *mut c_void;
        fn Thread32First(h_snapshot: *mut c_void, lpte: *mut ThreadEntry32) -> i32;
        fn Thread32Next(h_snapshot: *mut c_void, lpte: *mut ThreadEntry32) -> i32;
        fn OpenThread(dw_desired_access: u32, b_inherit_handle: i32, dw_thread_id: u32) -> *mut c_void;
        fn SuspendThread(h_thread: *mut c_void) -> u32;
        fn ResumeThread(h_thread: *mut c_void) -> u32;
        #[cfg(target_arch = "x86_64")]
        fn GetThreadContext(h_thread: *mut c_void, lp_context: *mut ThreadContext) -> i32;
        fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    const TH32CS_SNAPTHREAD: u32 = 0x0000_0004;
    const INVALID_HANDLE_VALUE: *mut c_void = usize::MAX as *mut c_void;
    const THREAD_SUSPEND_RESUME: u32 = 0x0002;
    const THREAD_GET_CONTEXT: u32 = 0x0008;
    const THREAD_QUERY_INFORMATION: u32 = 0x0040;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const SUSPEND_FAILED: u32 = u32::MAX;
    const WAIT_OBJECT_0: u32 = 0;
    const PAGE_WRITECOPY: u32 = 0x08;
    const PAGE_EXECUTE_WRITECOPY: u32 = 0x80;
    const PAGE_GUARD: u32 = 0x100;

    struct OtherThread {
        handle: *mut c_void,
        suspended: bool,
    }

    /// Open handles to every thread of this process except the caller.
    struct OtherThreads {
        threads: Vec<OtherThread>,
    }

    impl OtherThreads {
        /// Enumerates and opens the other threads. Runs before anything is suspended, so it may
        /// allocate. Returns `None` when the snapshot fails or a live thread cannot be opened:
        /// a thread that cannot be suspended makes the write unsafe.
        unsafe fn open() -> Option<Self> {
            let pid = GetCurrentProcessId();
            let self_tid = GetCurrentThreadId();
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut all = Self {
                threads: Vec::with_capacity(128),
            };
            let mut every_thread_opened = true;
            let mut entry = core::mem::zeroed::<ThreadEntry32>();
            entry.size = core::mem::size_of::<ThreadEntry32>() as u32;
            let mut more = Thread32First(snapshot, &mut entry);
            while more != 0 {
                if entry.owner_process_id == pid && entry.thread_id != self_tid {
                    let handle = OpenThread(
                        THREAD_SUSPEND_RESUME
                            | THREAD_GET_CONTEXT
                            | THREAD_QUERY_INFORMATION
                            | SYNCHRONIZE,
                        0,
                        entry.thread_id,
                    );
                    if !handle.is_null() {
                        all.threads.push(OtherThread {
                            handle,
                            suspended: false,
                        });
                    } else if GetLastError() != ERROR_INVALID_PARAMETER {
                        // `ERROR_INVALID_PARAMETER` means the thread exited after the snapshot.
                        // Anything else is a live thread we cannot stop.
                        every_thread_opened = false;
                    }
                }
                entry.size = core::mem::size_of::<ThreadEntry32>() as u32;
                more = Thread32Next(snapshot, &mut entry);
            }
            let _ = CloseHandle(snapshot);
            every_thread_opened.then_some(all)
        }

        /// One stop-the-world attempt: suspend, inspect, write if safe, resume.
        ///
        /// NO allocation, lock, log, panic or SEH frame between the first `SuspendThread` and
        /// the last `ResumeThread` below.
        unsafe fn suspend_and_write(&mut self, addr: u64, bytes: &[u8]) -> super::PatchAttempt<u32> {
            use super::{PatchAttempt, PatchWriteError};

            let len = bytes.len();
            let mut all_clear = true;
            let mut suspended = 0u32;

            // ---- suspended window begins ----
            for thread in &mut self.threads {
                if SuspendThread(thread.handle) == SUSPEND_FAILED {
                    // A thread that has exited cannot be suspended and cannot run code. One
                    // that is still alive but refuses to stop makes the write unsafe.
                    if WaitForSingleObject(thread.handle, 0) != WAIT_OBJECT_0 {
                        all_clear = false;
                        break;
                    }
                    continue;
                }
                thread.suspended = true;
                suspended = suspended.wrapping_add(1);
                match suspended_thread_ip(thread.handle) {
                    Some(ip) if !super::ip_blocks_patch(ip, addr, len) => {}
                    _ => {
                        all_clear = false;
                        break;
                    }
                }
            }

            let mut wrote = false;
            if all_clear && range_is_writable(addr, len) {
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, len);
                let _ = FlushInstructionCache(GetCurrentProcess(), addr as *const c_void, len);
                wrote = true;
            }

            for thread in self.threads.iter_mut().rev() {
                if thread.suspended {
                    let _ = ResumeThread(thread.handle);
                    thread.suspended = false;
                }
            }
            // ---- suspended window ends ----

            if wrote {
                PatchAttempt::Done(suspended)
            } else if all_clear {
                PatchAttempt::Fatal(PatchWriteError::NotWritable)
            } else {
                PatchAttempt::Busy
            }
        }
    }

    impl Drop for OtherThreads {
        fn drop(&mut self) {
            for thread in &self.threads {
                unsafe {
                    // Never leave a thread suspended, whatever path led here.
                    if thread.suspended {
                        let _ = ResumeThread(thread.handle);
                    }
                    let _ = CloseHandle(thread.handle);
                }
            }
        }
    }

    /// Instruction pointer of a thread that `SuspendThread` was just called on. `None` when
    /// the context cannot be read, which callers treat as "in the way".
    #[cfg(target_arch = "x86_64")]
    unsafe fn suspended_thread_ip(handle: *mut c_void) -> Option<u64> {
        let mut ctx = ThreadContext { raw: [0u8; 1232] };
        let base = ctx.raw.as_mut_ptr();
        base.add(CONTEXT_FLAGS_OFFSET)
            .cast::<u32>()
            .write_unaligned(CONTEXT_CONTROL);
        if GetThreadContext(handle, &mut ctx) == 0 {
            return None;
        }
        Some(
            ctx.raw
                .as_ptr()
                .add(CONTEXT_RIP_OFFSET)
                .cast::<u64>()
                .read_unaligned(),
        )
    }

    /// Detours are x86-64 only; on any other architecture every guarded write is refused.
    #[cfg(not(target_arch = "x86_64"))]
    unsafe fn suspended_thread_ip(_handle: *mut c_void) -> Option<u64> {
        None
    }

    /// `true` when every page of `[addr, addr + len)` is committed and writable right now.
    unsafe fn range_is_writable(addr: u64, len: usize) -> bool {
        let end = addr.saturating_add(len as u64);
        let mut cursor = addr;
        while cursor < end {
            let mut mbi = core::mem::zeroed::<MemoryBasicInformation>();
            if VirtualQuery(
                cursor as *const c_void,
                &mut mbi,
                core::mem::size_of::<MemoryBasicInformation>(),
            ) == 0
            {
                return false;
            }
            let access = mbi.protect & 0xFF;
            let writable = matches!(
                access,
                PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY
            );
            if mbi.state != MEM_COMMIT || !writable || (mbi.protect & PAGE_GUARD) != 0 {
                return false;
            }
            let next = (mbi.base_address as u64).saturating_add(mbi.region_size as u64);
            if next <= cursor {
                return false;
            }
            cursor = next;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ip_at_patch_start_or_outside_the_range_does_not_block() {
        let addr = 0x7FF6_0000_1000u64;
        assert!(!ip_blocks_patch(addr, addr, 14), "not yet inside the first instruction");
        assert!(!ip_blocks_patch(addr - 1, addr, 14));
        assert!(!ip_blocks_patch(addr + 14, addr, 14), "first byte after the patch");
        assert!(!ip_blocks_patch(addr + 0x1000, addr, 14));
        assert!(!ip_blocks_patch(0, addr, 14));
        assert!(!ip_blocks_patch(u64::MAX, addr, 14));
        assert!(!ip_blocks_patch(addr, addr, 0), "empty patch blocks nothing");
        assert!(!ip_blocks_patch(addr + 1, addr, 0));
    }

    #[test]
    fn ip_strictly_inside_the_range_blocks() {
        let addr = 0x7FF6_0000_1000u64;
        for offset in 1..14u64 {
            assert!(ip_blocks_patch(addr + offset, addr, 14), "offset {offset}");
        }
        // A patch that ends at the top of the address space must not wrap.
        let top = u64::MAX - 13;
        assert!(ip_blocks_patch(u64::MAX, top, 14));
        assert!(!ip_blocks_patch(0, top, 14));
    }

    #[test]
    fn retry_returns_the_first_done_with_its_attempt_number() {
        let mut calls = 0u32;
        let mut backoffs = Vec::new();
        let result = retry_patch_attempts(
            8,
            || {
                calls += 1;
                if calls < 3 {
                    PatchAttempt::Busy
                } else {
                    PatchAttempt::Done("written")
                }
            },
            |n| backoffs.push(n),
        );
        assert_eq!(result, Ok(("written", 3)));
        assert_eq!(backoffs, vec![1, 2]);
    }

    #[test]
    fn retry_gives_up_after_the_bound_without_a_trailing_backoff() {
        let mut calls = 0u32;
        let mut backoffs = 0u32;
        let result: Result<((), u32), _> = retry_patch_attempts(
            PATCH_WRITE_MAX_ATTEMPTS,
            || {
                calls += 1;
                PatchAttempt::Busy
            },
            |_| backoffs += 1,
        );
        assert_eq!(
            result,
            Err(PatchWriteError::ThreadsBusy {
                attempts: PATCH_WRITE_MAX_ATTEMPTS
            })
        );
        assert_eq!(calls, PATCH_WRITE_MAX_ATTEMPTS);
        assert_eq!(backoffs, PATCH_WRITE_MAX_ATTEMPTS - 1);
    }

    #[test]
    fn retry_stops_at_once_on_a_fatal_attempt_and_never_runs_with_zero_attempts() {
        let mut calls = 0u32;
        let result: Result<((), u32), _> = retry_patch_attempts(
            8,
            || {
                calls += 1;
                PatchAttempt::Fatal(PatchWriteError::NotWritable)
            },
            |_| panic!("no backoff after a fatal attempt"),
        );
        assert_eq!(result, Err(PatchWriteError::NotWritable));
        assert_eq!(calls, 1);

        let none: Result<((), u32), _> =
            retry_patch_attempts(0, || panic!("must not run"), |_| panic!("must not run"));
        assert_eq!(none, Err(PatchWriteError::ThreadsBusy { attempts: 0 }));
    }

    #[test]
    fn refuses_to_detour_a_target_that_already_starts_with_an_absolute_jump() {
        let target = 0x7FF6_0000_1000u64;
        let mut code = [0x90u8; 32];
        code[..X64_ABS_JMP_LEN].copy_from_slice(&encode_abs_jmp(0x7FF6_1234_5678));
        assert_eq!(
            build_abs_jmp_detour(target, 0x7FF6_0000_9000, &code, 0x7FF6_0001_0000),
            Err(DetourError::AlreadyDetoured)
        );
        // The same prologue with our own detour removed is accepted again.
        let plain = [0x90u8; 32];
        assert!(build_abs_jmp_detour(target, 0x7FF6_0000_9000, &plain, 0x7FF6_0001_0000).is_ok());
    }

    /// `IDXGISwapChain::Present` as an overlay leaves it: `E9 <rel32>` over the first
    /// instructions, the rest of the prologue behind it. Only the five jump bytes may change.
    #[test]
    fn chains_over_an_earlier_rel32_hook_by_replacing_only_its_five_bytes() {
        let target = 0x7FFC_23F1_84C0u64;
        let earlier_hook = 0x7FFC_1F5E_0000u64;
        let hook = 0x7FFB_2AE6_9FF0u64;
        let trampoline = 0x7FFC_23F0_0000u64;

        let mut code = [0x90u8; 32];
        code[0] = 0xE9;
        let rel = (earlier_hook as i64 - (target as i64 + 5)) as i32;
        code[1..5].copy_from_slice(&rel.to_le_bytes());
        // Leftovers of the instructions the earlier hook stole, then the untouched prologue.
        code[5..8].copy_from_slice(&[0x55, 0x56, 0x57]);
        assert_eq!(leading_rel_jmp_target(target, &code), Some(earlier_hook));

        let patch = build_chainable_detour(target, hook, &code, trampoline).unwrap();
        assert_eq!(patch.stolen_len, X64_REL_JMP_LEN);
        assert_eq!(patch.patch_bytes.len(), X64_REL_JMP_LEN);
        assert_eq!(patch.original_bytes, code[..5].to_vec());
        assert_eq!(patch.trampoline_addr, trampoline);

        // The patch jumps to the relay stub, the relay jumps to our hook.
        assert_eq!(
            leading_rel_jmp_target(target, &patch.patch_bytes),
            Some(trampoline + CHAIN_RELAY_OFFSET as u64)
        );
        assert_eq!(
            &patch.trampoline_bytes[CHAIN_RELAY_OFFSET..],
            &encode_abs_jmp(hook)[..]
        );
        // "The original" is the earlier hook, entered at its own start.
        assert_eq!(
            &patch.trampoline_bytes[..X64_ABS_JMP_LEN],
            &encode_abs_jmp(earlier_hook)[..]
        );
    }

    #[test]
    fn chained_detour_needs_the_relay_within_rel32_range() {
        let target = 0x7FFC_23F1_84C0u64;
        let mut code = [0x90u8; 32];
        code[..5].copy_from_slice(&[0xE9, 0x10, 0x00, 0x00, 0x00]);
        assert_eq!(
            build_chainable_detour(target, 0x1000, &code, 0x0000_0200_0000_0000),
            Err(DetourError::RelocationOutOfRange(0))
        );
    }

    #[test]
    fn chainable_detour_is_the_plain_inline_detour_on_an_unhooked_prologue() {
        let target = 0x7FF6_0000_1000u64;
        let hook = 0x7FF6_0000_9000u64;
        let trampoline = 0x7FF6_0001_0000u64;
        #[rustfmt::skip]
        let code: [u8; 20] = [
            0x48, 0xC7, 0xC0, 0x01, 0x00, 0x00, 0x00, // mov rax, 1
            0x48, 0x83, 0xC0, 0x01,                   // add rax, 1
            0x48, 0x83, 0xC0, 0x01,                   // add rax, 1
            0x48, 0x83, 0xC0, 0x01,                   // add rax, 1
            0xC3,                                     // ret
        ];
        assert_eq!(
            build_chainable_detour(target, hook, &code, trampoline),
            build_abs_jmp_detour(target, hook, &code, trampoline)
        );
    }

    #[test]
    fn chainable_detour_refuses_an_entry_path_shorter_than_the_patch() {
        let target = 0x7FF6_0000_1000u64;
        // mov eax, 1; ret; then padding that belongs to nobody.
        let mut short_fn = [0x90u8; 32];
        short_fn[..6].copy_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);
        assert_eq!(
            build_chainable_detour(target, 0x7FF6_0000_9000, &short_fn, 0x7FF6_0001_0000),
            Err(DetourError::PrologueEndsEarly(6))
        );
        // Another hook form (mov rax, imm64; jmp rax) is 12 bytes: also shorter than the patch.
        let mut mov_jmp = [0x90u8; 32];
        mov_jmp[..2].copy_from_slice(&[0x48, 0xB8]);
        mov_jmp[10..12].copy_from_slice(&[0xFF, 0xE0]);
        assert_eq!(
            build_chainable_detour(target, 0x7FF6_0000_9000, &mov_jmp, 0x7FF6_0001_0000),
            Err(DetourError::PrologueEndsEarly(12))
        );
    }

    #[test]
    fn in_flight_calls_count_nested_entries_and_report_drain() {
        let calls = InFlightCalls::new();
        assert_eq!(calls.current(), 0);
        assert!(calls.wait_until_drained(std::time::Duration::ZERO));
        {
            let _outer = calls.enter();
            let _inner = calls.enter();
            assert_eq!(calls.current(), 2);
            assert!(!calls.wait_until_drained(std::time::Duration::from_millis(5)));
        }
        assert_eq!(calls.current(), 0);
        assert!(calls.wait_until_drained(std::time::Duration::from_millis(5)));
    }

    #[test]
    fn in_flight_drain_waits_for_a_call_on_another_thread() {
        static CALLS: InFlightCalls = InFlightCalls::new();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            let _in_flight = CALLS.enter();
            entered_tx.send(()).unwrap();
            let _ = release_rx.recv();
        });
        entered_rx.recv().unwrap();
        assert!(!CALLS.wait_until_drained(std::time::Duration::from_millis(5)));
        release_tx.send(()).unwrap();
        assert!(CALLS.wait_until_drained(std::time::Duration::from_secs(30)));
        worker.join().unwrap();
    }

    #[test]
    fn trampoline_slot_is_published_before_use_and_restored_on_failure() {
        let slot = AtomicUsize::new(0);
        // First install fails to write its jump: the entry was never reachable, back to zero.
        assert_eq!(publish_trampoline(&slot, 0x1000), 0);
        assert_eq!(slot.load(Ordering::Acquire), 0x1000);
        unpublish_trampoline(&slot, 0);
        assert_eq!(slot.load(Ordering::Acquire), 0);
        // A later install succeeds; uninstall leaves the slot alone. A second install that fails
        // must put the older, still valid trampoline back rather than zero.
        assert_eq!(publish_trampoline(&slot, 0x2000), 0);
        let previous = publish_trampoline(&slot, 0x3000);
        assert_eq!(previous, 0x2000);
        unpublish_trampoline(&slot, previous);
        assert_eq!(slot.load(Ordering::Acquire), 0x2000);
    }
}

/// Exercises the real suspend / inspect / write path inside the test process. The code under
/// patch lives in pages these tests allocate, so nothing else in the process executes it.
#[cfg(all(test, target_os = "windows", target_arch = "x86_64"))]
mod live_patch_tests {
    #![allow(unsafe_code)]

    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use super::win32::{
        alloc_trampoline_near, alloc_trampoline_page, finalize_trampoline_rx,
        write_code_patch_guarded,
    };
    use super::{
        build_abs_jmp_detour, build_chainable_detour, encode_abs_jmp, PatchWriteError,
        PATCH_WRITE_MAX_ATTEMPTS,
    };

    fn exec_page_with(code: &[u8]) -> *mut u8 {
        let page = unsafe { alloc_trampoline_page(4096) };
        assert!(!page.is_null(), "VirtualAlloc failed");
        unsafe { core::ptr::copy_nonoverlapping(code.as_ptr(), page, code.len()) };
        page
    }

    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::yield_now();
        }
    }

    /// A thread parked in a loop that lies wholly inside the range must make the write fail
    /// after the bounded retries, leave every byte alone, and stop blocking once it has left.
    #[test]
    fn guarded_write_is_refused_while_a_thread_executes_inside_the_range() {
        const ENTERED_FLAG: usize = 0x80;
        const LEAVE_FLAG: usize = 0x81;
        #[rustfmt::skip]
        let spinner: [u8; 19] = [
            0xC6, 0x05, 0x79, 0x00, 0x00, 0x00, 0x01, //  0: mov byte ptr [rip+0x79], 1 -> page+0x80
            0xF3, 0x90,                               //  7: pause
            0x80, 0x3D, 0x71, 0x00, 0x00, 0x00, 0x00, //  9: cmp byte ptr [rip+0x71], 0 -> page+0x81
            0x74, 0xF5,                               // 16: je 7
            0xC3,                                     // 18: ret
        ];
        let page = exec_page_with(&spinner);
        let page_addr = page as usize;

        let runner = std::thread::spawn(move || {
            let spin: unsafe extern "C" fn() = unsafe { core::mem::transmute(page_addr) };
            unsafe { spin() };
        });
        // Once the flag is set the thread's instruction pointer is 7, 9 or 16 until released:
        // always strictly inside the 18 bytes below.
        wait_until("the spinner to enter its loop", || unsafe {
            page.add(ENTERED_FLAG).read_volatile() == 1
        });

        let nops = [0x90u8; 18];
        let refused = unsafe { write_code_patch_guarded(page as u64, &nops) };
        assert_eq!(
            refused,
            Err(PatchWriteError::ThreadsBusy {
                attempts: PATCH_WRITE_MAX_ATTEMPTS
            })
        );
        let after_refusal = unsafe { core::slice::from_raw_parts(page, spinner.len()) };
        assert_eq!(after_refusal, &spinner[..], "a refused write must not touch the target");

        unsafe { page.add(LEAVE_FLAG).write_volatile(1) };
        runner.join().expect("spinner thread");

        let report = unsafe { write_code_patch_guarded(page as u64, &nops) }
            .expect("nothing executes the range any more");
        assert!(report.attempts >= 1);
        let after_write = unsafe { core::slice::from_raw_parts(page, 19) };
        assert_eq!(&after_write[..18], &nops[..]);
        assert_eq!(after_write[18], 0xC3, "bytes after the patch are untouched");
    }

    static FOREIGN_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
    static CHAINED_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    /// Stands in for another overlay's hook: runs the real function through its own trampoline.
    unsafe extern "C" fn foreign_hook() -> u64 {
        let orig: unsafe extern "C" fn() -> u64 =
            core::mem::transmute(FOREIGN_TRAMPOLINE.load(Ordering::Acquire));
        orig() + 10
    }

    unsafe extern "C" fn chained_hook() -> u64 {
        let orig: unsafe extern "C" fn() -> u64 =
            core::mem::transmute(CHAINED_ORIGINAL.load(Ordering::Acquire));
        orig() + 1000
    }

    /// The in-game crash this guards against: another overlay had hooked the function with a
    /// 5-byte jump and a trampoline returning to `target + 7`. A 14-byte jump written over that
    /// entry puts address bytes at `target + 7`, and the first call through both hooks executes
    /// them. The chained detour changes five bytes only, so both hooks and the function run.
    #[test]
    fn detour_chains_onto_a_function_another_hook_already_patched() {
        const FOREIGN_RELAY: usize = 0x100;
        const FOREIGN_TRAMP: usize = 0x200;
        #[rustfmt::skip]
        let target_code: [u8; 20] = [
            0x48, 0xC7, 0xC0, 0x01, 0x00, 0x00, 0x00, //  0: mov rax, 1
            0x48, 0x83, 0xC0, 0x01,                   //  7: add rax, 1
            0x48, 0x83, 0xC0, 0x01,                   // 11: add rax, 1
            0x48, 0x83, 0xC0, 0x01,                   // 15: add rax, 1
            0xC3,                                     // 19: ret
        ];
        let page = exec_page_with(&target_code);
        let target_addr = page as usize;
        let call_target = move || -> u64 {
            let f: unsafe extern "C" fn() -> u64 = unsafe { core::mem::transmute(target_addr) };
            unsafe { f() }
        };
        assert_eq!(call_target(), 4);

        // The other overlay's hook: its trampoline holds the first instruction (7 bytes) and
        // returns to target + 7; the entry becomes `E9` to a relay that reaches its hook.
        unsafe {
            let tramp = page.add(FOREIGN_TRAMP);
            core::ptr::copy_nonoverlapping(target_code.as_ptr(), tramp, 7);
            let back = encode_abs_jmp(target_addr as u64 + 7);
            core::ptr::copy_nonoverlapping(back.as_ptr(), tramp.add(7), back.len());
            FOREIGN_TRAMPOLINE.store(tramp as usize, Ordering::Release);

            let relay = encode_abs_jmp(foreign_hook as *const () as usize as u64);
            core::ptr::copy_nonoverlapping(relay.as_ptr(), page.add(FOREIGN_RELAY), relay.len());
            let mut entry = [0xE9u8, 0, 0, 0, 0];
            entry[1..].copy_from_slice(&((FOREIGN_RELAY as i32) - 5).to_le_bytes());
            write_code_patch_guarded(target_addr as u64, &entry).expect("foreign hook install");
        }
        assert_eq!(call_target(), 14, "the other overlay's hook is live");

        let mut entry_now = [0u8; 32];
        unsafe { core::ptr::copy_nonoverlapping(page, entry_now.as_mut_ptr(), 32) };
        let trampoline = unsafe { alloc_trampoline_near(target_addr as u64, 128) };
        assert!(!trampoline.is_null());
        let patch = build_chainable_detour(
            target_addr as u64,
            chained_hook as *const () as usize as u64,
            &entry_now,
            trampoline as u64,
        )
        .expect("chain over the earlier jump");
        assert_eq!(patch.patch_bytes.len(), 5, "only the earlier jump is replaced");
        unsafe {
            core::ptr::copy_nonoverlapping(
                patch.trampoline_bytes.as_ptr(),
                trampoline,
                patch.trampoline_bytes.len(),
            );
            assert!(finalize_trampoline_rx(trampoline, 128));
        }
        CHAINED_ORIGINAL.store(patch.trampoline_addr as usize, Ordering::Release);
        unsafe { write_code_patch_guarded(patch.target_addr, &patch.patch_bytes) }
            .expect("chained install");

        // Our hook, then the other overlay's hook, then the function itself.
        assert_eq!(call_target(), 1014);
        let after = unsafe { core::slice::from_raw_parts(page, target_code.len()) };
        assert_eq!(&after[5..], &entry_now[5..target_code.len()], "bytes past the jump are untouched");

        // Removing ours hands the entry back to the other overlay unchanged.
        unsafe { write_code_patch_guarded(patch.target_addr, &patch.original_bytes) }
            .expect("chained uninstall");
        assert_eq!(call_target(), 14);
    }

    static CALLER_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
    static CALLER_HOOK_HITS: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" fn counting_hook() -> u64 {
        CALLER_HOOK_HITS.fetch_add(1, Ordering::Relaxed);
        let orig: unsafe extern "C" fn() -> u64 =
            core::mem::transmute(CALLER_TRAMPOLINE.load(Ordering::Acquire));
        orig() + 1000
    }

    /// Installs and removes a full detour (published trampoline, jump, restore) many times
    /// while other threads call the target in a loop. Every call must return either the
    /// original result or the hooked result; a torn patch would crash or return garbage.
    #[test]
    fn detour_is_patched_and_restored_while_threads_keep_calling_the_target() {
        #[rustfmt::skip]
        let target_code: [u8; 20] = [
            0x48, 0xC7, 0xC0, 0x01, 0x00, 0x00, 0x00, //  0: mov rax, 1
            0x48, 0x83, 0xC0, 0x01,                   //  7: add rax, 1
            0x48, 0x83, 0xC0, 0x01,                   // 11: add rax, 1
            0x48, 0x83, 0xC0, 0x01,                   // 15: add rax, 1
            0xC3,                                     // 19: ret
        ];
        const ORIGINAL: u64 = 4;
        const HOOKED: u64 = 1004;

        let page = exec_page_with(&target_code);
        let target_addr = page as usize;
        let call_target = move || -> u64 {
            let f: unsafe extern "C" fn() -> u64 = unsafe { core::mem::transmute(target_addr) };
            unsafe { f() }
        };
        assert_eq!(call_target(), ORIGINAL);

        let mut prologue = [0u8; 32];
        prologue[..target_code.len()].copy_from_slice(&target_code);
        let trampoline = unsafe { alloc_trampoline_near(target_addr as u64, 128) };
        assert!(!trampoline.is_null());
        let patch = build_abs_jmp_detour(
            target_addr as u64,
            counting_hook as *const () as usize as u64,
            &prologue,
            trampoline as u64,
        )
        .expect("relocatable prologue");
        assert_eq!(patch.stolen_len, 15);
        unsafe {
            core::ptr::copy_nonoverlapping(
                patch.trampoline_bytes.as_ptr(),
                trampoline,
                patch.trampoline_bytes.len(),
            );
            assert!(finalize_trampoline_rx(trampoline, 128));
        }
        // The hook reads this slot, so it is filled before the jump is written.
        CALLER_TRAMPOLINE.store(trampoline as usize, Ordering::Release);

        static STOP: AtomicBool = AtomicBool::new(false);
        static BAD_RESULT: AtomicU64 = AtomicU64::new(0);
        static CALLS: AtomicU64 = AtomicU64::new(0);
        let callers: Vec<_> = (0..3)
            .map(|_| {
                std::thread::spawn(move || {
                    while !STOP.load(Ordering::Relaxed) {
                        let got = call_target();
                        if got != ORIGINAL && got != HOOKED {
                            BAD_RESULT.store(got, Ordering::Relaxed);
                        }
                        CALLS.fetch_add(1, Ordering::Relaxed);
                        for _ in 0..64 {
                            core::hint::spin_loop();
                        }
                    }
                })
            })
            .collect();
        wait_until("the callers to start", || CALLS.load(Ordering::Relaxed) > 100);

        // A caller may legitimately be inside the range at every attempt of one write; that is
        // a refusal, not a failure, and the write is simply asked for again.
        let write = |bytes: &[u8]| {
            for _ in 0..200 {
                match unsafe { write_code_patch_guarded(target_addr as u64, bytes) } {
                    Ok(report) => return report,
                    Err(PatchWriteError::ThreadsBusy { .. }) => continue,
                    Err(other) => panic!("guarded write failed: {other}"),
                }
            }
            panic!("guarded write stayed busy for 200 rounds");
        };

        let mut most_threads_suspended = 0u32;
        for _ in 0..12 {
            let hits_before = CALLER_HOOK_HITS.load(Ordering::Relaxed);
            let installed = write(&patch.patch_bytes);
            most_threads_suspended = most_threads_suspended.max(installed.threads_suspended);
            assert_eq!(call_target(), HOOKED);
            wait_until("a caller thread to go through the hook", || {
                CALLER_HOOK_HITS.load(Ordering::Relaxed) > hits_before + 1
            });

            write(&patch.original_bytes);
            assert_eq!(call_target(), ORIGINAL);
        }

        STOP.store(true, Ordering::Relaxed);
        for caller in callers {
            caller.join().expect("caller thread");
        }
        assert_eq!(BAD_RESULT.load(Ordering::Relaxed), 0, "a call saw a torn patch");
        assert!(
            most_threads_suspended >= 3,
            "the three caller threads must have been suspended (saw {most_threads_suspended})"
        );
        let restored = unsafe { core::slice::from_raw_parts(page, target_code.len()) };
        assert_eq!(restored, &target_code[..]);
    }
}
