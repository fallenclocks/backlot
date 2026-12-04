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

    /// Write `bytes` to `addr` with `PAGE_EXECUTE_READWRITE` and flush the instruction cache.
    ///
    /// # Safety
    /// `addr` must point to valid writable/executable code of at least `bytes.len()` bytes.
    pub unsafe fn write_code_patch(addr: u64, bytes: &[u8]) -> bool {
        if addr < 0x10000 || bytes.is_empty() {
            return false;
        }
        let mut old_prot = 0u32;
        if VirtualProtect(
            addr as *mut c_void,
            bytes.len(),
            PAGE_EXECUTE_READWRITE,
            &mut old_prot,
        ) == 0
        {
            return false;
        }
        let src_ptr = bytes.as_ptr();
        let len = bytes.len();
        let copy_ok = crate::seh::try_seh(|| unsafe {
            core::ptr::copy_nonoverlapping(src_ptr, addr as *mut u8, len);
        })
        .is_ok();
        let mut unused = 0u32;
        let _ = VirtualProtect(addr as *mut c_void, len, old_prot, &mut unused);
        if copy_ok {
            let _ = FlushInstructionCache(GetCurrentProcess(), addr as *const c_void, len);
        }
        copy_ok
    }
}
