use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Mutex,
    },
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
    #[serde(default)]
    pub blamed_source: Option<String>,
    #[serde(default)]
    pub stack_frames: Vec<String>,
}

pub const VEH_RING_CAPACITY: usize = 32;

struct VehSlot {
    tick: AtomicU64,
    event_code: AtomicU64,
    source_code: AtomicU64,
}

impl VehSlot {
    const fn new() -> Self {
        Self {
            tick: AtomicU64::new(0),
            event_code: AtomicU64::new(0),
            source_code: AtomicU64::new(0),
        }
    }
}

static VEH_SLOTS: [VehSlot; VEH_RING_CAPACITY] = [const { VehSlot::new() }; VEH_RING_CAPACITY];
static VEH_WRITE_IDX: AtomicUsize = AtomicUsize::new(0);

const fn encode_veh_event(event: &str) -> u64 {
    let b = event.as_bytes();
    if b.len() == 10 && b[0] == b't' && b[4] == b'_' {
        1 // "tick_start"
    } else if b.len() == 13 && b[0] == b'h' {
        2 // "hook_dispatch"
    } else if b.len() == 10 && b[0] == b's' {
        3 // "scene_tick"
    } else if b.len() == 18 {
        4 // "save_load_teardown"
    } else if b.len() == 12 && b[0] == b'p' {
        5 // "panic_caught"
    } else {
        0
    }
}

const fn decode_veh_event(code: u64) -> &'static str {
    match code {
        1 => "tick_start",
        2 => "hook_dispatch",
        3 => "scene_tick",
        4 => "save_load_teardown",
        5 => "panic_caught",
        _ => "unknown",
    }
}

const fn encode_veh_source(source: &str) -> u64 {
    let b = source.as_bytes();
    if b.len() == 11 && b[0] == b'b' && b[8] == b'a' {
        1 // "backlot-asi"
    } else if b.len() == 11 && b[0] == b'b' && b[8] == b's' {
        2 // "backlot-sdk"
    } else if b.len() == 13 && b[8] == b's' {
        3 // "backlot-stage"
    } else if b.len() == 12 && b[8] == b'c' {
        4 // "backlot-cast"
    } else if b.len() == 14 && b[8] == b'n' {
        5 // "backlot-native"
    } else {
        6 // "plugin"
    }
}

const fn decode_veh_source(code: u64) -> &'static str {
    match code {
        1 => "backlot-asi",
        2 => "backlot-sdk",
        3 => "backlot-stage",
        4 => "backlot-cast",
        5 => "backlot-native",
        6 => "plugin",
        _ => "unknown",
    }
}

/// Lock-free, zero-allocation breadcrumb recorder safe to call on every tick and from VEH.
pub fn record_veh_breadcrumb(tick: u64, event: &'static str, source: &'static str) {
    let idx = VEH_WRITE_IDX.fetch_add(1, Ordering::Relaxed) % VEH_RING_CAPACITY;
    let slot = &VEH_SLOTS[idx];
    slot.tick.store(tick, Ordering::Relaxed);
    slot.event_code.store(encode_veh_event(event), Ordering::Relaxed);
    slot.source_code
        .store(encode_veh_source(source), Ordering::Release);
}

/// Snapshot the lock-free VEH breadcrumb ring in chronological order.
pub fn snapshot_veh_breadcrumbs() -> Vec<CrashBreadcrumb> {
    let total = VEH_WRITE_IDX.load(Ordering::Acquire);
    let count = total.min(VEH_RING_CAPACITY);
    let start = total.saturating_sub(count);
    let mut out = Vec::with_capacity(count);
    for i in start..total {
        let slot = &VEH_SLOTS[i % VEH_RING_CAPACITY];
        let src = slot.source_code.load(Ordering::Acquire);
        let ev = slot.event_code.load(Ordering::Acquire);
        let tick = slot.tick.load(Ordering::Acquire);
        if ev != 0 || src != 0 {
            out.push(CrashBreadcrumb {
                tick,
                event: decode_veh_event(ev),
                source: decode_veh_source(src),
            });
        }
    }
    out
}

/// Attribute crash blame to the most likely plugin DLL frame or non-host breadcrumb source.
pub fn attribute_crash_blame(
    breadcrumbs: &[CrashBreadcrumb],
    stack_frames: &[String],
) -> Option<String> {
    for frame in stack_frames {
        let lower = frame.to_ascii_lowercase();
        if !lower.contains("ntdll.dll")
            && !lower.contains("kernel32.dll")
            && !lower.contains("kernelbase.dll")
            && !lower.contains("backlot")
            && !lower.is_empty()
        {
            return Some(frame.clone());
        }
    }
    for bc in breadcrumbs.iter().rev() {
        if bc.source != "backlot-asi" && bc.source != "unknown" {
            return Some(bc.source.to_string());
        }
    }
    breadcrumbs.last().map(|bc| bc.source.to_string())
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
    build_crash_report_with_frames(
        exception_code,
        exception_address,
        message,
        breadcrumbs,
        minidump_path,
        Vec::new(),
    )
}

pub fn build_crash_report_with_frames(
    exception_code: u32,
    exception_address: u64,
    message: impl Into<String>,
    breadcrumbs: &[CrashBreadcrumb],
    minidump_path: Option<String>,
    stack_frames: Vec<String>,
) -> CrashReport {
    let blamed_source = attribute_crash_blame(breadcrumbs, &stack_frames);
    CrashReport {
        timestamp_unix_ms: now_unix_ms(),
        exception_code,
        exception_address,
        message: message.into(),
        breadcrumbs_json: serde_json::to_string(breadcrumbs).unwrap_or_else(|_| "[]".into()),
        minidump_path,
        blamed_source,
        stack_frames,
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

    use super::{
        build_crash_report_with_frames, now_unix_ms, snapshot_veh_breadcrumbs,
        write_crash_report_atomic,
    };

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
        fn GetCurrentThreadId() -> u32;
        fn RtlCaptureStackBackTrace(
            frames_to_skip: u32,
            frames_to_capture: u32,
            back_trace: *mut *mut c_void,
            back_trace_hash: *mut u32,
        ) -> u16;
        fn GetModuleHandleExW(
            dw_flags: u32,
            lp_module_name: *const c_void,
            ph_module: *mut *mut c_void,
        ) -> i32;
        fn GetModuleFileNameW(
            h_module: *mut c_void,
            lp_filename: *mut u16,
            n_size: u32,
        ) -> u32;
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
        let breadcrumbs = snapshot_veh_breadcrumbs();
        let stack_frames = capture_stack_frames();
        if let Some(cell) = VEH_LOGS_DIR.get() {
            if let Ok(dir) = cell.lock() {
                let dmp_path = dir.join(format!("crash_{}.dmp", now_unix_ms()));
                let dmp_written = write_minidump_best_effort(&dmp_path, info);
                let report = build_crash_report_with_frames(
                    code,
                    addr,
                    "fatal exception captured by Backlot VEH",
                    &breadcrumbs,
                    dmp_written.then(|| dmp_path.display().to_string()),
                    stack_frames,
                );
                let _ = write_crash_report_atomic(&dir, &report);
            }
        }
        EXCEPTION_CONTINUE_SEARCH
    }

    unsafe fn capture_stack_frames() -> Vec<String> {
        let mut addrs: [*mut c_void; 16] = [core::ptr::null_mut(); 16];
        let count = RtlCaptureStackBackTrace(2, 16, addrs.as_mut_ptr(), core::ptr::null_mut());
        let mut frames = Vec::with_capacity(count as usize);
        for &ptr in addrs.iter().take(count as usize) {
            if ptr.is_null() {
                continue;
            }
            let mut hmod: *mut c_void = core::ptr::null_mut();
            let ok = GetModuleHandleExW(0x0000_0006, ptr, &mut hmod);
            if ok != 0 && !hmod.is_null() {
                let mut name_buf = [0u16; 260];
                let len = GetModuleFileNameW(hmod, name_buf.as_mut_ptr(), 260) as usize;
                let path = String::from_utf16_lossy(&name_buf[..len.min(260)]);
                let fname = path.rsplit(['\\', '/']).next().unwrap_or("unknown");
                let rva = (ptr as usize).saturating_sub(hmod as usize);
                frames.push(format!("{fname}+0x{rva:x}"));
            } else {
                frames.push(format!("0x{:x}", ptr as usize));
            }
        }
        frames
    }

    #[repr(C, packed(4))]
    struct MinidumpExceptionInformation {
        thread_id: u32,
        exception_pointers: *mut ExceptionPointers,
        client_pointers: i32,
    }

    unsafe fn write_minidump_best_effort(path: &Path, info: *mut ExceptionPointers) -> bool {
        use std::os::windows::ffi::OsStrExt;
        let dbghelp = LoadLibraryA(c"dbghelp.dll".as_ptr().cast::<u8>());
        if dbghelp.is_null() {
            return false;
        }
        let proc = GetProcAddress(dbghelp, c"MiniDumpWriteDump".as_ptr().cast::<u8>());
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
            *mut MinidumpExceptionInformation,
            *mut c_void,
            *mut c_void,
        ) -> i32;
        let mut exc_info = MinidumpExceptionInformation {
            thread_id: GetCurrentThreadId(),
            exception_pointers: info,
            client_pointers: 0,
        };
        let dump_fn: MiniDumpFn = core::mem::transmute(proc);
        let ok = dump_fn(
            GetCurrentProcess(),
            GetCurrentProcessId(),
            hfile,
            0, // MiniDumpNormal
            &mut exc_info,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
        );
        let _ = CloseHandle(hfile);
        ok != 0
    }
}
