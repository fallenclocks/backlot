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

/// Decode common x86-64 function prologue instructions until at least `min_bytes` are covered.
pub fn analyze_x64_prologue(code: &[u8], min_bytes: usize) -> Result<Vec<DecodedInsn>, DetourError> {
    let mut insns = Vec::new();
    let mut i = 0usize;
    while i < min_bytes {
        if i >= code.len() {
            return Err(DetourError::BufferTooShort {
                need: min_bytes,
                got: code.len(),
            });
        }
        let start = i;
        // Skip optional REX prefix (0x40..=0x4F)
        let has_rex = (0x40..=0x4F).contains(&code[i]);
        let rex = if has_rex {
            let r = code[i];
            i += 1;
            if i >= code.len() {
                return Err(DetourError::BufferTooShort {
                    need: i + 1,
                    got: code.len(),
                });
            }
            r
        } else {
            0
        };
        let op = code[i];
        let mut rip_disp_offset = None;
        let step_after_op = match op {
            // NOP / RET / INT3
            0x90 | 0xC3 | 0xCC => 1,
            // PUSH r64 / POP r64 (0x50..=0x5F)
            0x50..=0x5F => 1,
            // CALL rel32 / JMP rel32
            0xE8 | 0xE9 => {
                if i + 5 > code.len() {
                    return Err(DetourError::BufferTooShort {
                        need: i + 5,
                        got: code.len(),
                    });
                }
                rip_disp_offset = Some((i + 1) - start);
                5
            }
            // JMP rel8
            0xEB => {
                if i + 2 > code.len() {
                    return Err(DetourError::BufferTooShort {
                        need: i + 2,
                        got: code.len(),
                    });
                }
                2
            }
            // ADD/OR/ADC/SBB/AND/SUB/XOR/CMP r/m, imm8 (0x83 /reg ib)
            0x83 => {
                let (modrm_len, rip_off) = modrm_operand_len(code, i + 1, start)?;
                rip_disp_offset = rip_off;
                1 + modrm_len + 1
            }
            // ADD/SUB/CMP r/m, imm32 (0x81 /reg id)
            0x81 => {
                let (modrm_len, rip_off) = modrm_operand_len(code, i + 1, start)?;
                rip_disp_offset = rip_off;
                1 + modrm_len + 4
            }
            // MOV r/m, r | MOV r, r/m | LEA r, m | TEST r/m, r | CMP r/m, r | XOR r/m, r
            0x89 | 0x8B | 0x8D | 0x85 | 0x39 | 0x3B | 0x31 | 0x33 => {
                let (modrm_len, rip_off) = modrm_operand_len(code, i + 1, start)?;
                rip_disp_offset = rip_off;
                1 + modrm_len
            }
            // MOV r64, imm64 (REX.W + 0xB8..0xBF) or MOV r32, imm32
            0xB8..=0xBF => {
                let imm_len = if (rex & 0x08) != 0 { 8 } else { 4 };
                1 + imm_len
            }
            // Two-byte 0x0F ... (e.g. movzx, conditional jumps)
            0x0F => {
                if i + 2 > code.len() {
                    return Err(DetourError::BufferTooShort {
                        need: i + 2,
                        got: code.len(),
                    });
                }
                let op2 = code[i + 1];
                if (0x80..=0x8F).contains(&op2) {
                    rip_disp_offset = Some((i + 2) - start);
                    6
                } else {
                    return Err(DetourError::UnsupportedOpcode(op2, start));
                }
            }
            other => return Err(DetourError::UnsupportedOpcode(other, start)),
        };

        let end = i + step_after_op;
        if end > code.len() {
            return Err(DetourError::BufferTooShort {
                need: end,
                got: code.len(),
            });
        }
        insns.push(DecodedInsn {
            offset: start,
            len: end - start,
            rip_disp_offset,
        });
        i = end;
    }
    Ok(insns)
}

fn modrm_operand_len(
    code: &[u8],
    modrm_idx: usize,
    insn_start: usize,
) -> Result<(usize, Option<usize>), DetourError> {
    if modrm_idx >= code.len() {
        return Err(DetourError::BufferTooShort {
            need: modrm_idx + 1,
            got: code.len(),
        });
    }
    let modrm = code[modrm_idx];
    let md = (modrm >> 6) & 0x03;
    let rm = modrm & 0x07;
    if md == 3 {
        return Ok((1, None));
    }
    let has_sib = rm == 4;
    let sib_len = usize::from(has_sib);
    if md == 0 && rm == 5 {
        // [RIP + disp32]
        return Ok((1 + 4, Some((modrm_idx + 1) - insn_start)));
    }
    let disp_len = match md {
        0 => {
            if has_sib {
                let sib_idx = modrm_idx + 1;
                if sib_idx >= code.len() {
                    return Err(DetourError::BufferTooShort {
                        need: sib_idx + 1,
                        got: code.len(),
                    });
                }
                if (code[sib_idx] & 0x07) == 5 {
                    4
                } else {
                    0
                }
            } else {
                0
            }
        }
        1 => 1,
        2 => 4,
        _ => 0,
    };
    Ok((1 + sib_len + disp_len, None))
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

/// Build an x64 absolute-jump detour patch and relocated trampoline (with RIP-relative `disp32` fixup).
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

    let mut trampoline_bytes = original_bytes.clone();
    for insn in &insns {
        if let Some(disp_rel) = insn.rip_disp_offset {
            let disp_pos = insn.offset + disp_rel;
            let orig_disp = i32::from_le_bytes([
                trampoline_bytes[disp_pos],
                trampoline_bytes[disp_pos + 1],
                trampoline_bytes[disp_pos + 2],
                trampoline_bytes[disp_pos + 3],
            ]);
            let orig_next_rip = target_addr.wrapping_add((insn.offset + insn.len) as u64);
            let abs_target = orig_next_rip.wrapping_add_signed(orig_disp as i64);
            let new_next_rip = trampoline_addr.wrapping_add((insn.offset + insn.len) as u64);
            let delta = (abs_target as i128) - (new_next_rip as i128);
            let new_disp = i32::try_from(delta)
                .map_err(|_| DetourError::RelocationOutOfRange(insn.offset))?;
            trampoline_bytes[disp_pos..disp_pos + 4].copy_from_slice(&new_disp.to_le_bytes());
        }
    }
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

#[cfg(target_os = "windows")]
pub mod win32 {
    #![allow(unsafe_code)]

    use core::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct MemoryBasicInformation {
        base_address: *mut c_void,
        allocation_base: *mut c_void,
        allocation_protect: u32,
        partition_id: u16,
        _pad: u16,
        region_size: usize,
        state: u32,
        protect: u32,
        type_: u32,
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
        fn VirtualFree(lp_address: *mut c_void, dw_size: usize, dw_free_type: u32) -> i32;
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
    const MEM_RELEASE: u32 = 0x8000;
    const MEM_FREE: u32 = 0x10000;
    const PAGE_EXECUTE_READWRITE: u32 = 0x40;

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

    /// Allocate an executable trampoline page within ±1.5 GiB of `target_addr` so relocated
    /// RIP-relative instructions (`CALL rel32`, `LEA`, `MOV`) stay in signed 32-bit range.
    ///
    /// # Safety
    /// Caller owns the returned executable page for the lifetime of the hook.
    pub unsafe fn alloc_trampoline_near(target_addr: u64, size: usize) -> *mut u8 {
        let alloc_size = size.max(64);
        let step: u64 = 0x1_0000; // 64 KiB Windows allocation granularity
        let max_dist: u64 = 0x6000_0000; // 1.5 GiB (safely inside ±2 GiB rel32 range)
        let aligned_base = target_addr & !(step - 1);

        for offset in (step..max_dist).step_by(step as usize) {
            for candidate in [
                aligned_base.wrapping_add(offset),
                aligned_base.saturating_sub(offset),
            ] {
                if candidate < 0x1000_0000 {
                    continue;
                }
                let mut mbi = MemoryBasicInformation::default();
                if VirtualQuery(
                    candidate as *const c_void,
                    &mut mbi,
                    core::mem::size_of::<MemoryBasicInformation>(),
                ) == 0
                {
                    continue;
                }
                if mbi.state == MEM_FREE && mbi.region_size >= alloc_size {
                    let p = VirtualAlloc(
                        candidate as *mut c_void,
                        alloc_size,
                        MEM_COMMIT | MEM_RESERVE,
                        PAGE_EXECUTE_READWRITE,
                    );
                    if !p.is_null() {
                        return p as *mut u8;
                    }
                }
            }
        }
        alloc_trampoline_page(alloc_size)
    }

    /// Release a trampoline page allocated via [`alloc_trampoline_page`] or [`alloc_trampoline_near`].
    ///
    /// # Safety
    /// `ptr` must have been allocated by `VirtualAlloc` and must no longer be executing.
    pub unsafe fn free_trampoline_page(ptr: *mut u8) {
        if !ptr.is_null() {
            let _ = VirtualFree(ptr as *mut c_void, 0, MEM_RELEASE);
        }
    }

    /// Write `bytes` to `addr` with `PAGE_EXECUTE_READWRITE` and flush the instruction cache.
    ///
    /// # Safety
    /// `addr` must point to valid writable/executable code of at least `bytes.len()` bytes.
    pub unsafe fn write_code_patch(addr: u64, bytes: &[u8]) -> bool {
        if addr == 0 || bytes.is_empty() {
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
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
        let mut unused = 0u32;
        let _ = VirtualProtect(addr as *mut c_void, bytes.len(), old_prot, &mut unused);
        let _ = FlushInstructionCache(GetCurrentProcess(), addr as *const c_void, bytes.len());
        true
    }
}
