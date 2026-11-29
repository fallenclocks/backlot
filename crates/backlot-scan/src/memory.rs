use crate::{pe::PeImageView, ScanError};

/// Virtual memory region descriptor returned by `MemoryReader::query_regions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryRegion {
    pub base: u64,
    pub size: usize,
    pub readable: bool,
    pub writable: bool,
    pub executable: bool,
}

/// Cross-platform memory reader abstraction for live PE dumping and offline testing.
pub trait MemoryReader {
    fn read_bytes(&self, addr: u64, out: &mut [u8]) -> bool;
    fn query_regions(&self) -> Vec<MemoryRegion>;
}

/// Offline slice-backed `MemoryReader` mapped at `base_addr`.
#[derive(Debug, Clone)]
pub struct SliceMemoryReader<'a> {
    pub base_addr: u64,
    pub bytes: &'a [u8],
}

impl<'a> MemoryReader for SliceMemoryReader<'a> {
    fn read_bytes(&self, addr: u64, out: &mut [u8]) -> bool {
        if addr < self.base_addr {
            return false;
        }
        let rel = (addr - self.base_addr) as usize;
        let Some(end) = rel.checked_add(out.len()) else {
            return false;
        };
        if end > self.bytes.len() {
            return false;
        }
        out.copy_from_slice(&self.bytes[rel..end]);
        true
    }

    fn query_regions(&self) -> Vec<MemoryRegion> {
        vec![MemoryRegion {
            base: self.base_addr,
            size: self.bytes.len(),
            readable: true,
            writable: false,
            executable: true,
        }]
    }
}

/// Maximum single-module PE dump size (256 MiB).
pub const MAX_PE_DUMP_BYTES: usize = 256 * 1024 * 1024;

/// Dump a mapped PE32+ module from `reader` starting at `base_addr`, reading page-by-page
/// so unreadable guard pages do not abort the dump.
pub fn dump_pe_module(reader: &dyn MemoryReader, base_addr: u64) -> Result<Vec<u8>, ScanError> {
    let mut hdr = vec![0u8; 0x1000];
    if !reader.read_bytes(base_addr, &mut hdr) {
        return Err(ScanError::InvalidPe("failed to read mapped PE headers"));
    }
    let view = PeImageView::parse(&hdr, true)?;
    let total = (view.size_of_image as usize).min(MAX_PE_DUMP_BYTES);
    if total < 0x1000 {
        return Err(ScanError::InvalidPe("SizeOfImage smaller than 4 KiB"));
    }

    let mut out = vec![0u8; total];
    let mut offset = 0usize;
    while offset < total {
        let big_chunk = (total - offset).min(0x10000);
        if reader.read_bytes(
            base_addr.wrapping_add(offset as u64),
            &mut out[offset..offset + big_chunk],
        ) {
            offset += big_chunk;
            continue;
        }
        // Fallback to 4 KiB page-by-page reads when a guard/unmapped page sits inside the 64 KiB span.
        let span_end = offset + big_chunk;
        while offset < span_end {
            let chunk = (span_end - offset).min(0x1000);
            let _ = reader.read_bytes(
                base_addr.wrapping_add(offset as u64),
                &mut out[offset..offset + chunk],
            );
            offset += chunk;
        }
    }
    Ok(out)
}

#[cfg(target_os = "windows")]
pub mod win32 {
    #![allow(unsafe_code)]

    use core::ffi::c_void;

    use super::{MemoryReader, MemoryRegion};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MemoryBasicInformation {
        base_address: *mut c_void,
        allocation_base: *mut c_void,
        allocation_protect: u32,
        partition_id: u16,
        _pad: u16,
        region_size: usize,
        state: u32,
        protect: u32,
        ty: u32,
    }

    impl Default for MemoryBasicInformation {
        fn default() -> Self {
            Self {
                base_address: core::ptr::null_mut(),
                allocation_base: core::ptr::null_mut(),
                allocation_protect: 0,
                partition_id: 0,
                _pad: 0,
                region_size: 0,
                state: 0,
                protect: 0,
                ty: 0,
            }
        }
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
        fn VirtualQuery(
            lp_address: *const c_void,
            lp_buffer: *mut MemoryBasicInformation,
            dw_length: usize,
        ) -> usize;
        fn ReadProcessMemory(
            h_process: *mut c_void,
            lp_base_address: *const c_void,
            lp_buffer: *mut c_void,
            n_size: usize,
            lp_number_of_bytes_read: *mut usize,
        ) -> i32;
    }

    const MEM_COMMIT: u32 = 0x1000;
    const PAGE_GUARD: u32 = 0x100;
    const PAGE_NOACCESS: u32 = 0x01;
    const PAGE_EXECUTE_READ: u32 = 0x20;
    const PAGE_EXECUTE_READWRITE: u32 = 0x40;
    const PAGE_EXECUTE_WRITECOPY: u32 = 0x80;
    const PAGE_READONLY: u32 = 0x02;
    const PAGE_READWRITE: u32 = 0x04;
    const PAGE_WRITECOPY: u32 = 0x08;

    #[derive(Debug, Default, Clone, Copy)]
    pub struct Win32ProcessMemoryReader;

    /// Return the live ASLR-relocated base address of the current host executable (`GetModuleHandleW(NULL)`).
    pub fn current_exe_image_base() -> Option<u64> {
        let handle = unsafe { GetModuleHandleW(core::ptr::null()) };
        if handle.is_null() {
            None
        } else {
            Some(handle as usize as u64)
        }
    }

    impl MemoryReader for Win32ProcessMemoryReader {
        fn read_bytes(&self, addr: u64, out: &mut [u8]) -> bool {
            if addr == 0 || out.is_empty() {
                return false;
            }
            let mut read = 0usize;
            let ok = unsafe {
                ReadProcessMemory(
                    GetCurrentProcess(),
                    addr as *const c_void,
                    out.as_mut_ptr() as *mut c_void,
                    out.len(),
                    &mut read,
                )
            };
            ok != 0 && read == out.len()
        }

        fn query_regions(&self) -> Vec<MemoryRegion> {
            let mut regions = Vec::new();
            let mut addr: usize = 0;
            loop {
                let mut mbi = MemoryBasicInformation::default();
                let res = unsafe {
                    VirtualQuery(
                        addr as *const c_void,
                        &mut mbi,
                        core::mem::size_of::<MemoryBasicInformation>(),
                    )
                };
                if res == 0 || mbi.region_size == 0 {
                    break;
                }
                if mbi.state == MEM_COMMIT && (mbi.protect & (PAGE_GUARD | PAGE_NOACCESS)) == 0 {
                    let prot = mbi.protect & 0xFF;
                    let readable = matches!(
                        prot,
                        PAGE_READONLY
                            | PAGE_READWRITE
                            | PAGE_WRITECOPY
                            | PAGE_EXECUTE_READ
                            | PAGE_EXECUTE_READWRITE
                            | PAGE_EXECUTE_WRITECOPY
                    );
                    let writable = matches!(
                        prot,
                        PAGE_READWRITE
                            | PAGE_WRITECOPY
                            | PAGE_EXECUTE_READWRITE
                            | PAGE_EXECUTE_WRITECOPY
                    );
                    let executable = matches!(
                        prot,
                        PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY
                    );
                    regions.push(MemoryRegion {
                        base: mbi.base_address as u64,
                        size: mbi.region_size,
                        readable,
                        writable,
                        executable,
                    });
                }
                let Some(next) = (mbi.base_address as usize).checked_add(mbi.region_size) else {
                    break;
                };
                if next <= addr {
                    break;
                }
                addr = next;
            }
            regions
        }
    }
}
