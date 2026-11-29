use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use backlot_bridge::write_file_atomic;
use serde::{Deserialize, Serialize};

use crate::CrashBreadcrumb;

pub const DEFAULT_MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashReport {
    pub timestamp_unix_ms: u64,
    pub exception_code: u32,
    pub exception_address: u64,
    pub message: String,
    pub breadcrumbs_json: String,
    pub minidump_path: Option<String>,
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Atomically persist a structured crash report JSON into `logs_dir/crash_<ts>.json`.
pub fn write_crash_report_atomic(
    logs_dir: &Path,
    report: &CrashReport,
) -> io::Result<PathBuf> {
    fs::create_dir_all(logs_dir)?;
    let path = logs_dir.join(format!("crash_{}.json", report.timestamp_unix_ms));
    let json = serde_json::to_vec_pretty(report).map_err(io::Error::other)?;
    write_file_atomic(&path, &json)?;
    Ok(path)
}

/// Thread-safe rotating JSON-lines log sink writing to `<logs_dir>/backlot.log`.
#[derive(Debug)]
pub struct StructuredFileLogger {
    path: PathBuf,
    max_bytes: u64,
    lock: Mutex<()>,
}

#[derive(Serialize)]
struct LogLine<'a> {
    ts_ms: u64,
    level: &'a str,
    target: &'a str,
    msg: &'a str,
}

impl StructuredFileLogger {
    pub fn new(logs_dir: &Path, max_bytes: u64) -> io::Result<Self> {
        fs::create_dir_all(logs_dir)?;
        Ok(Self {
            path: logs_dir.join("backlot.log"),
            max_bytes: max_bytes.max(4096),
            lock: Mutex::new(()),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn log(&self, level: &str, target: &str, msg: &str) -> io::Result<()> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Ok(meta) = fs::metadata(&self.path) {
            if meta.len() >= self.max_bytes {
                let rotated = self.path.with_extension("log.1");
                let _ = fs::remove_file(&rotated);
                let _ = fs::rename(&self.path, &rotated);
            }
        }
        let line = serde_json::to_string(&LogLine {
            ts_ms: now_unix_ms(),
            level,
            target,
            msg,
        })
        .map_err(io::Error::other)?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        writeln!(f, "{line}")?;
        Ok(())
    }
}

/// Safely attempt to read `out.len()` bytes from `addr` without crashing on unmapped pages.
pub fn try_read_bytes(addr: usize, out: &mut [u8]) -> bool {
    if addr == 0 || out.is_empty() {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        win32::try_read_process_bytes(addr, out)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = out;
        false
    }
}

/// Safely attempt to read a `Copy` POD value from `addr`.
pub fn try_read_pod<T: Copy + Default>(addr: usize) -> Option<T> {
    if core::mem::size_of::<T>() == 0 || addr == 0 {
        return None;
    }
    #[cfg(target_os = "windows")]
    {
        win32::try_read_process_pod(addr)
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

pub fn build_crash_report(
    exception_code: u32,
    exception_address: u64,
    message: impl Into<String>,
    breadcrumbs: &[CrashBreadcrumb],
    minidump_path: Option<String>,
) -> CrashReport {
    CrashReport {
        timestamp_unix_ms: now_unix_ms(),
        exception_code,
        exception_address,
        message: message.into(),
        breadcrumbs_json: serde_json::to_string(breadcrumbs).unwrap_or_else(|_| "[]".into()),
        minidump_path,
    }
}

#[cfg(target_os = "windows")]
pub mod win32 {
    #![allow(unsafe_code)]

    use core::ffi::c_void;
    use std::{
        path::{Path, PathBuf},
        sync::{Mutex, OnceLock},
    };

    use super::{build_crash_report, now_unix_ms, write_crash_report_atomic};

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

    #[repr(C)]
    struct ExceptionRecord {
        exception_code: u32,
        exception_flags: u32,
        exception_record: *mut ExceptionRecord,
        exception_address: *mut c_void,
        number_parameters: u32,
        exception_information: [usize; 15],
    }

    #[repr(C)]
    struct ExceptionPointers {
        exception_record: *mut ExceptionRecord,
        context_record: *mut c_void,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentProcessId() -> u32;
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
        fn AddVectoredExceptionHandler(
            first: u32,
            handler: unsafe extern "system" fn(*mut ExceptionPointers) -> i32,
        ) -> *mut c_void;
        fn LoadLibraryA(lp_lib_file_name: *const u8) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *mut c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: *mut c_void,
        ) -> *mut c_void;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    const MEM_COMMIT: u32 = 0x1000;
    const PAGE_GUARD: u32 = 0x100;
    const PAGE_NOACCESS: u32 = 0x01;
    const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

    static VEH_LOGS_DIR: OnceLock<Mutex<PathBuf>> = OnceLock::new();
    static VEH_INSTALLED: OnceLock<bool> = OnceLock::new();

    pub fn try_read_process_bytes(addr: usize, out: &mut [u8]) -> bool {
        let mut mbi = MemoryBasicInformation::default();
        let queried = unsafe {
            VirtualQuery(
                addr as *const c_void,
                &mut mbi,
                core::mem::size_of::<MemoryBasicInformation>(),
            )
        };
        if queried == 0 || mbi.state != MEM_COMMIT || (mbi.protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0
        {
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

    pub fn try_read_process_pod<T: Copy>(addr: usize) -> Option<T> {
        let size = core::mem::size_of::<T>();
        if size == 0 || addr == 0 {
            return None;
        }
        let mut buf = vec![0u8; size];
        if !try_read_process_bytes(addr, &mut buf) {
            return None;
        }
        // SAFETY: `buf` has exact size of `T` and `read_unaligned` handles arbitrary alignment.
        Some(unsafe { core::ptr::read_unaligned(buf.as_ptr() as *const T) })
    }

    /// Install a process-wide Vectored Exception Handler that records crash reports & minidumps
    /// into `logs_dir`.
    pub fn install_veh_crash_handler(logs_dir: PathBuf) -> bool {
        let cell = VEH_LOGS_DIR.get_or_init(|| Mutex::new(logs_dir.clone()));
        if let Ok(mut g) = cell.lock() {
            *g = logs_dir;
        }
        *VEH_INSTALLED.get_or_init(|| {
            let h = unsafe { AddVectoredExceptionHandler(1, veh_handler) };
            !h.is_null()
        })
    }

    unsafe extern "system" fn veh_handler(info: *mut ExceptionPointers) -> i32 {
        if info.is_null() {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let rec = (*info).exception_record;
        if rec.is_null() {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let code = (*rec).exception_code;
        // Only capture fatal hardware/access exceptions (skip C++/CLR/debugger soft exceptions).
        if !matches!(
            code,
            0xC000_0005 | 0xC000_001D | 0xC000_0094 | 0xC000_00FD
        ) {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let addr = (*rec).exception_address as u64;
        if let Some(cell) = VEH_LOGS_DIR.get() {
            if let Ok(dir) = cell.lock() {
                let dmp_path = dir.join(format!("crash_{}.dmp", now_unix_ms()));
                let dmp_written = write_minidump_best_effort(&dmp_path, info);
                let report = build_crash_report(
                    code,
                    addr,
                    "fatal exception captured by Backlot VEH",
                    &[],
                    dmp_written.then(|| dmp_path.display().to_string()),
                );
                let _ = write_crash_report_atomic(&dir, &report);
            }
        }
        EXCEPTION_CONTINUE_SEARCH
    }

    unsafe fn write_minidump_best_effort(path: &Path, _info: *mut ExceptionPointers) -> bool {
        use std::os::windows::ffi::OsStrExt;
        let dbghelp = LoadLibraryA(b"dbghelp.dll\0".as_ptr());
        if dbghelp.is_null() {
            return false;
        }
        let proc = GetProcAddress(dbghelp, b"MiniDumpWriteDump\0".as_ptr());
        if proc.is_null() {
            return false;
        }
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(core::iter::once(0))
            .collect();
        let hfile = CreateFileW(
            wide.as_ptr(),
            0x4000_0000, // GENERIC_WRITE
            0,
            core::ptr::null_mut(),
            2, // CREATE_ALWAYS
            0x80,
            core::ptr::null_mut(),
        );
        if hfile.is_null() || hfile == (-1isize as *mut c_void) {
            return false;
        }
        type MiniDumpFn = unsafe extern "system" fn(
            *mut c_void,
            u32,
            *mut c_void,
            u32,
            *mut c_void,
            *mut c_void,
            *mut c_void,
        ) -> i32;
        let dump_fn: MiniDumpFn = core::mem::transmute(proc);
        let ok = dump_fn(
            GetCurrentProcess(),
            GetCurrentProcessId(),
            hfile,
            0, // MiniDumpNormal
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            core::ptr::null_mut(),
        );
        let _ = CloseHandle(hfile);
        ok != 0
    }
}
