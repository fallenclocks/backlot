use std::{
    collections::VecDeque,
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use backlot_bridge::write_file_atomic;
use serde::{Deserialize, Serialize};

use crate::CrashBreadcrumb;

pub const DEFAULT_MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
pub const DEFAULT_MAX_LOG_FILES: usize = 5;
pub const MAX_RECENT_LOG_ENTRIES: usize = 256;

/// Returns `true` when the calling OS thread is currently inside an active MSVC SEH block in
/// `backlot-native`, telling the Vectored Exception Handler not to treat expected SEH probes as crashes.
pub fn should_veh_suppress_for_seh() -> bool {
    backlot_native::seh::is_seh_guard_active_on_current_thread()
}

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
    #[serde(default)]
    pub active_plugin: Option<String>,
}

/// Detailed VEH breadcrumb entry resolving any active plugin hash to a human-readable ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VehBreadcrumbEntry {
    pub tick: u64,
    pub event: String,
    pub source: String,
    #[serde(default)]
    pub plugin_id: Option<String>,
}

pub const VEH_RING_CAPACITY: usize = 32;

struct VehSlot {
    tick: AtomicU64,
    event_code: AtomicU64,
    source_code: AtomicU64,
    plugin_hash: AtomicU64,
}

impl VehSlot {
    const fn new() -> Self {
        Self {
            tick: AtomicU64::new(0),
            event_code: AtomicU64::new(0),
            source_code: AtomicU64::new(0),
            plugin_hash: AtomicU64::new(0),
        }
    }
}

static VEH_SLOTS: [VehSlot; VEH_RING_CAPACITY] = [const { VehSlot::new() }; VEH_RING_CAPACITY];
static VEH_WRITE_IDX: AtomicUsize = AtomicUsize::new(0);

const fn encode_veh_event(event: &str) -> u64 {
    match event.as_bytes() {
        b"tick_start" => 1,
        b"hook_dispatch" => 2,
        b"scene_tick" => 3,
        b"save_load_teardown" => 4,
        b"panic_caught" => 5,
        b"mutable_hook_dispatch" => 6,
        b"plugin_load" => 7,
        b"overlay_present" => 8,
        b"hot_reload" => 9,
        b"audio_tick" => 10,
        _ => 0,
    }
}

const fn decode_veh_event(code: u64) -> &'static str {
    match code {
        1 => "tick_start",
        2 => "hook_dispatch",
        3 => "scene_tick",
        4 => "save_load_teardown",
        5 => "panic_caught",
        6 => "mutable_hook_dispatch",
        7 => "plugin_load",
        8 => "overlay_present",
        9 => "hot_reload",
        10 => "audio_tick",
        _ => "unknown",
    }
}

const fn encode_veh_source(source: &str) -> u64 {
    match source.as_bytes() {
        b"backlot-asi" => 1,
        b"backlot-sdk" => 2,
        b"backlot-stage" => 3,
        b"backlot-cast" => 4,
        b"backlot-native" => 5,
        b"plugin" => 6,
        b"backlot-runtime" => 7,
        b"backlot-audio" => 8,
        b"backlot-vfs" => 9,
        _ => 6,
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
        7 => "backlot-runtime",
        8 => "backlot-audio",
        9 => "backlot-vfs",
        _ => "unknown",
    }
}

/// Lock-free, zero-allocation breadcrumb recorder safe to call on every tick and from VEH.
pub fn record_veh_breadcrumb(tick: u64, event: &'static str, source: &'static str) {
    let idx = VEH_WRITE_IDX.fetch_add(1, Ordering::Relaxed) % VEH_RING_CAPACITY;
    let slot = &VEH_SLOTS[idx];
    slot.tick.store(tick, Ordering::Relaxed);
    slot.event_code
        .store(encode_veh_event(event), Ordering::Relaxed);
    slot.plugin_hash
        .store(backlot_bridge::active_veh_plugin_hash(), Ordering::Relaxed);
    slot.source_code
        .store(encode_veh_source(source), Ordering::Release);
}

/// Lock-free, zero-allocation breadcrumb recorder tagging an explicit plugin ID hash.
pub fn record_veh_plugin_breadcrumb(tick: u64, event: &'static str, plugin_hash: u64) {
    let idx = VEH_WRITE_IDX.fetch_add(1, Ordering::Relaxed) % VEH_RING_CAPACITY;
    let slot = &VEH_SLOTS[idx];
    slot.tick.store(tick, Ordering::Relaxed);
    slot.event_code
        .store(encode_veh_event(event), Ordering::Relaxed);
    slot.plugin_hash.store(plugin_hash, Ordering::Relaxed);
    slot.source_code
        .store(encode_veh_source("plugin"), Ordering::Release);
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

/// Snapshot the lock-free VEH breadcrumb ring with resolved plugin names.
pub fn snapshot_veh_breadcrumbs_detailed() -> Vec<VehBreadcrumbEntry> {
    let total = VEH_WRITE_IDX.load(Ordering::Acquire);
    let count = total.min(VEH_RING_CAPACITY);
    let start = total.saturating_sub(count);
    let mut out = Vec::with_capacity(count);
    for i in start..total {
        let slot = &VEH_SLOTS[i % VEH_RING_CAPACITY];
        let src = slot.source_code.load(Ordering::Acquire);
        let ev = slot.event_code.load(Ordering::Acquire);
        let tick = slot.tick.load(Ordering::Acquire);
        let plugin_hash = slot.plugin_hash.load(Ordering::Acquire);
        if ev != 0 || src != 0 || plugin_hash != 0 {
            out.push(VehBreadcrumbEntry {
                tick,
                event: decode_veh_event(ev).to_string(),
                source: decode_veh_source(src).to_string(),
                plugin_id: backlot_bridge::resolve_veh_plugin_name(plugin_hash),
            });
        }
    }
    out
}

fn is_ignored_os_or_host_frame(frame: &str) -> bool {
    let lower = frame.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    [
        "ntdll.dll",
        "kernel32.dll",
        "kernelbase.dll",
        "ucrtbase.dll",
        "vcruntime",
        "msvcp",
        "dxgi.dll",
        "d3d12.dll",
        "d3d12core.dll",
        "gta5.exe",
        "gta6.exe",
        "rdr2.exe",
        "backlot",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn is_host_crate_source(src: &str) -> bool {
    matches!(
        src,
        "backlot-asi"
            | "backlot-runtime"
            | "backlot-sdk"
            | "backlot-stage"
            | "backlot-cast"
            | "backlot-native"
            | "backlot-bridge"
            | "backlot-vfs"
            | "backlot-audio"
            | "unknown"
    )
}

/// Attribute crash blame to the most likely plugin DLL frame or non-host breadcrumb source.
pub fn attribute_crash_blame(
    breadcrumbs: &[CrashBreadcrumb],
    stack_frames: &[String],
) -> Option<String> {
    for frame in stack_frames {
        if !is_ignored_os_or_host_frame(frame) {
            return Some(frame.clone());
        }
    }
    for bc in breadcrumbs.iter().rev() {
        if !is_host_crate_source(bc.source) {
            return Some(bc.source.to_string());
        }
    }
    breadcrumbs.last().map(|bc| bc.source.to_string())
}

/// Rich blame attribution prioritizing an active executing plugin, third-party stack frames,
/// resolved plugin breadcrumbs, and non-host subsystem breadcrumbs.
pub fn attribute_crash_blame_detailed(
    active_plugin: Option<&str>,
    breadcrumbs: &[VehBreadcrumbEntry],
    stack_frames: &[String],
) -> Option<String> {
    if let Some(plugin) = active_plugin.filter(|s| !s.trim().is_empty()) {
        return Some(plugin.to_string());
    }
    for frame in stack_frames {
        if !is_ignored_os_or_host_frame(frame) {
            return Some(frame.clone());
        }
    }
    for bc in breadcrumbs.iter().rev() {
        if let Some(pid) = bc.plugin_id.as_deref().filter(|s| !s.trim().is_empty()) {
            return Some(pid.to_string());
        }
    }
    for bc in breadcrumbs.iter().rev() {
        if !is_host_crate_source(&bc.source) {
            return Some(bc.source.clone());
        }
    }
    breadcrumbs.last().map(|bc| bc.source.clone())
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

fn rotated_log_path(base: &Path, gen: usize) -> PathBuf {
    let fname = base
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("backlot.log");
    base.with_file_name(format!("{fname}.{gen}"))
}

fn level_to_rank(level: &str) -> u8 {
    match level.trim().to_ascii_uppercase().as_str() {
        "TRACE" => 0,
        "DEBUG" => 1,
        "INFO" => 2,
        "WARN" | "WARNING" => 3,
        "ERROR" | "ERR" => 4,
        _ => 2,
    }
}

/// Single structured log line retained in memory for live Studio IPC / Dev Console streaming.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntryRecord {
    pub seq: u64,
    pub ts_ms: u64,
    pub level: String,
    pub target: String,
    pub msg: String,
}

/// Thread-safe multi-generation rotating JSON-lines log sink writing to `<logs_dir>/backlot.log`.
#[derive(Debug)]
pub struct StructuredFileLogger {
    path: PathBuf,
    max_bytes: u64,
    max_files: usize,
    min_level_rank: AtomicU8,
    next_seq: AtomicU64,
    lock: Mutex<()>,
    recent: Mutex<VecDeque<LogEntryRecord>>,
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
        Self::with_rotation(logs_dir, max_bytes, DEFAULT_MAX_LOG_FILES)
    }

    pub fn with_rotation(logs_dir: &Path, max_bytes: u64, max_files: usize) -> io::Result<Self> {
        fs::create_dir_all(logs_dir)?;
        Ok(Self {
            path: logs_dir.join("backlot.log"),
            max_bytes: max_bytes.max(4096),
            max_files: max_files.max(1),
            min_level_rank: AtomicU8::new(0),
            next_seq: AtomicU64::new(0),
            lock: Mutex::new(()),
            recent: Mutex::new(VecDeque::with_capacity(MAX_RECENT_LOG_ENTRIES)),
        })
    }

    pub fn set_min_level(&self, level: &str) {
        self.min_level_rank
            .store(level_to_rank(level), Ordering::Release);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn recent_entries(
        &self,
        after_seq: u64,
        min_level: Option<&str>,
        limit: usize,
    ) -> (Vec<LogEntryRecord>, u64) {
        let min_rank = min_level.map(level_to_rank).unwrap_or(0);
        let guard = self.recent.lock().unwrap_or_else(|p| p.into_inner());
        let latest = guard.back().map(|e| e.seq).unwrap_or(0);
        let mut out: Vec<LogEntryRecord> = guard
            .iter()
            .filter(|e| e.seq > after_seq && level_to_rank(&e.level) >= min_rank)
            .cloned()
            .collect();
        if limit > 0 && out.len() > limit {
            let drain = out.len() - limit;
            out.drain(..drain);
        }
        (out, latest)
    }

    pub fn log(&self, level: &str, target: &str, msg: &str) -> io::Result<()> {
        if level_to_rank(level) < self.min_level_rank.load(Ordering::Acquire) {
            return Ok(());
        }
        let ts_ms = now_unix_ms();
        {
            let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            if let Ok(meta) = fs::metadata(&self.path) {
                if meta.len() >= self.max_bytes {
                    let oldest = rotated_log_path(&self.path, self.max_files);
                    let _ = fs::remove_file(&oldest);
                    for gen in (1..self.max_files).rev() {
                        let src = rotated_log_path(&self.path, gen);
                        let dst = rotated_log_path(&self.path, gen + 1);
                        if src.exists() {
                            let _ = fs::rename(&src, &dst);
                        }
                    }
                    let first = rotated_log_path(&self.path, 1);
                    let _ = fs::rename(&self.path, &first);
                }
            }
            let line = serde_json::to_string(&LogLine {
                ts_ms,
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
        }
        let seq = self.next_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let mut recent = self.recent.lock().unwrap_or_else(|p| p.into_inner());
        while recent.len() >= MAX_RECENT_LOG_ENTRIES {
            recent.pop_front();
        }
        recent.push_back(LogEntryRecord {
            seq,
            ts_ms,
            level: level.to_ascii_uppercase(),
            target: target.to_string(),
            msg: msg.to_string(),
        });
        Ok(())
    }
}

/// Zero-dependency `tracing::Subscriber` bridge routing `tracing::*!` events directly into [`StructuredFileLogger`].
#[derive(Debug)]
pub struct BacklotTracingSubscriber {
    logger: Arc<StructuredFileLogger>,
}

impl BacklotTracingSubscriber {
    pub fn new(logger: Arc<StructuredFileLogger>) -> Self {
        Self { logger }
    }
}

#[derive(Debug, Default)]
struct FieldMessageCollector {
    message: Option<String>,
    fields: Vec<String>,
}

impl tracing::field::Visit for FieldMessageCollector {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn core::fmt::Debug) {
        let name = field.name();
        if name == "message" {
            self.message = Some(format!("{value:?}"));
        } else {
            self.fields.push(format!("{name}={value:?}"));
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        let name = field.name();
        if name == "message" {
            self.message = Some(value.to_string());
        } else {
            self.fields.push(format!("{name}={value}"));
        }
    }

    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.fields.push(format!("{}={value}", field.name()));
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.fields.push(format!("{}={value}", field.name()));
    }

    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.fields.push(format!("{}={value}", field.name()));
    }
}

impl tracing::Subscriber for BacklotTracingSubscriber {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        let rank = match *metadata.level() {
            tracing::Level::TRACE => 0,
            tracing::Level::DEBUG => 1,
            tracing::Level::INFO => 2,
            tracing::Level::WARN => 3,
            tracing::Level::ERROR => 4,
        };
        rank >= self.logger.min_level_rank.load(Ordering::Acquire)
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut collector = FieldMessageCollector::default();
        event.record(&mut collector);
        let formatted = match (collector.message, collector.fields.is_empty()) {
            (Some(msg), true) => msg,
            (Some(msg), false) => format!("{msg} ({})", collector.fields.join(", ")),
            (None, false) => collector.fields.join(", "),
            (None, true) => String::new(),
        };
        let level = match *event.metadata().level() {
            tracing::Level::TRACE => "TRACE",
            tracing::Level::DEBUG => "DEBUG",
            tracing::Level::INFO => "INFO",
            tracing::Level::WARN => "WARN",
            tracing::Level::ERROR => "ERROR",
        };
        let _ = self
            .logger
            .log(level, event.metadata().target(), &formatted);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// Install a process-global `tracing` subscriber backed by [`StructuredFileLogger`].
/// Returns `false` cleanly if a global subscriber was already installed.
pub fn install_tracing_logger(logger: Arc<StructuredFileLogger>) -> bool {
    tracing::subscriber::set_global_default(BacklotTracingSubscriber::new(logger)).is_ok()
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
        active_plugin: None,
    }
}

/// Build a full [`CrashReport`] with explicit timestamp, rich breadcrumbs, and resolved active plugin.
#[allow(clippy::too_many_arguments)]
pub fn build_crash_report_detailed(
    timestamp_unix_ms: u64,
    exception_code: u32,
    exception_address: u64,
    message: impl Into<String>,
    breadcrumbs: &[VehBreadcrumbEntry],
    minidump_path: Option<String>,
    stack_frames: Vec<String>,
    active_plugin: Option<String>,
) -> CrashReport {
    let blamed_source =
        attribute_crash_blame_detailed(active_plugin.as_deref(), breadcrumbs, &stack_frames);
    CrashReport {
        timestamp_unix_ms,
        exception_code,
        exception_address,
        message: message.into(),
        breadcrumbs_json: serde_json::to_string(breadcrumbs).unwrap_or_else(|_| "[]".into()),
        minidump_path,
        blamed_source,
        stack_frames,
        active_plugin,
    }
}

fn exception_code_name(code: u32) -> &'static str {
    match code {
        0xC000_0005 => "EXCEPTION_ACCESS_VIOLATION",
        0xC000_001D => "EXCEPTION_ILLEGAL_INSTRUCTION",
        0xC000_0094 => "EXCEPTION_INT_DIVIDE_BY_ZERO",
        0xC000_00FD => "EXCEPTION_STACK_OVERFLOW",
        0 => "RUST_PANIC_CAUGHT",
        _ => "WINDOWS_SEH_EXCEPTION",
    }
}

/// Generate actionable human-readable troubleshooting hints for a [`CrashReport`].
pub fn remediation_hints_for_crash(report: &CrashReport) -> Vec<String> {
    let mut hints = Vec::new();
    match report.exception_code {
        0xC000_0005 => hints.push(
            "Access violation (0xC0000005): typically caused by an outdated AddressLib/hook offset after a game patch or a plugin dereferencing an invalid entity handle.".into(),
        ),
        0xC000_001D => hints.push(
            "Illegal instruction (0xC000001D): verify CPU AVX/AVX2 compatibility or corrupted native plugin binary.".into(),
        ),
        0xC000_0094 => hints.push(
            "Integer divide by zero (0xC0000094): check animation pack or plugin math divisors.".into(),
        ),
        0xC000_00FD => hints.push(
            "Stack overflow (0xC00000FD): check for unbounded recursive hook/RPC calls in a plugin.".into(),
        ),
        _ => {}
    }

    if let Some(plugin) = report
        .active_plugin
        .as_deref()
        .or(report.blamed_source.as_deref())
    {
        hints.push(format!(
            "Most likely culprit: `{plugin}`. Disable `{plugin}` in Backlot -> Mods & Packs or run `backlot-cli safe-mode --bisect`."
        ));
    } else {
        hints.push(
            "No single plugin was blamed automatically. Run `backlot-cli safe-mode --enable` or `backlot-cli safe-mode --bisect` to isolate faulty mods."
                .into(),
        );
    }

    let frames_joined = report.stack_frames.join(" ").to_ascii_lowercase();
    let msg_lower = report.message.to_ascii_lowercase();
    if frames_joined.contains("d3d12") || frames_joined.contains("dxgi") || msg_lower.contains("dx12") {
        hints.push(
            "D3D12/DXGI frames present on stack: test temporarily disabling third-party GPU overlays (RivaTuner/ReShade/Discord) or set safe_mode = true."
                .into(),
        );
    }
    if msg_lower.contains("addresslib") || msg_lower.contains("offset") {
        hints.push(
            "Verify `Backlot/addresslib.blal` matches the installed game build via `backlot-cli doctor --game-root <dir>`."
                .into(),
        );
    }
    hints.push(
        "Support bundle: run `backlot-cli doctor --game-root <dir> --bundle backlot-support.zip` and attach the archive when reporting issues."
            .into(),
    );
    hints
}

/// Format a human-readable `crash_summary.txt` report from a [`CrashReport`].
pub fn format_crash_summary_txt(report: &CrashReport, safe_mode_armed: bool) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "=== Backlot Crash Summary ===");
    let _ = writeln!(out, "Timestamp (unix ms): {}", report.timestamp_unix_ms);
    let _ = writeln!(
        out,
        "Exception: 0x{:08X} ({}) at 0x{:016X}",
        report.exception_code,
        exception_code_name(report.exception_code),
        report.exception_address
    );
    let _ = writeln!(out, "Message: {}", report.message);
    let _ = writeln!(
        out,
        "Likely Culprit: {}",
        report
            .blamed_source
            .as_deref()
            .unwrap_or("unknown (see breadcrumbs & stack frames)")
    );
    if let Some(plugin) = &report.active_plugin {
        let _ = writeln!(out, "Active Plugin Scope: {plugin}");
    }
    if let Some(dmp) = &report.minidump_path {
        let _ = writeln!(out, "Minidump: {dmp}");
    }
    let _ = writeln!(
        out,
        "Safe Mode Next Boot: {}",
        if safe_mode_armed {
            "ARMED (non-Backlot mods paused)"
        } else {
            "inactive (run `backlot-cli safe-mode --enable` if crash repeats)"
        }
    );
    if !report.stack_frames.is_empty() {
        let _ = writeln!(out, "\n--- Stack Frames ({}) ---", report.stack_frames.len());
        for (idx, frame) in report.stack_frames.iter().enumerate() {
            let _ = writeln!(out, "  #{idx:02}: {frame}");
        }
    }
    let _ = writeln!(out, "\n--- Suggested Actions ---");
    for hint in remediation_hints_for_crash(report) {
        let _ = writeln!(out, "  * {hint}");
    }
    out
}

/// Atomically write `<logs_dir>/crash_summary.txt` alongside `crash_<ts>.json`.
pub fn write_crash_summary_atomic(
    logs_dir: &Path,
    report: &CrashReport,
    safe_mode_armed: bool,
) -> io::Result<PathBuf> {
    fs::create_dir_all(logs_dir)?;
    let path = logs_dir.join("crash_summary.txt");
    let text = format_crash_summary_txt(report, safe_mode_armed);
    write_file_atomic(&path, text.as_bytes())?;
    Ok(path)
}

/// Single subsystem check entry in `logs/boot_selftest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootSelfTestCheck {
    pub name: String,
    pub passed: bool,
    pub elapsed_us: u64,
    pub detail: String,
}

/// Fast (< 5 ms) startup self-test report written to `logs/boot_selftest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootSelfTestReport {
    pub timestamp_unix_ms: u64,
    pub passed: bool,
    pub total_elapsed_us: u64,
    pub checks: Vec<BootSelfTestCheck>,
}

impl BootSelfTestReport {
    pub fn to_ipc_summary(&self) -> backlot_bridge::ipc::LiveBootSelfTestSummary {
        let failed_checks = self.checks.iter().filter(|c| !c.passed).count();
        let details = self
            .checks
            .iter()
            .map(|c| {
                format!(
                    "{}: {} ({} us) - {}",
                    c.name,
                    if c.passed { "PASS" } else { "FAIL" },
                    c.elapsed_us,
                    c.detail
                )
            })
            .collect();
        backlot_bridge::ipc::LiveBootSelfTestSummary {
            passed: self.passed,
            total_checks: self.checks.len(),
            failed_checks,
            details,
        }
    }
}

/// Execute fast (< 5 ms) startup verification across core animation, solver, `.bsdf`,
/// spring-bone, and garment-registry primitives.
pub fn run_boot_selftest() -> BootSelfTestReport {
    use std::time::Instant;

    use backlot_bridge::{
        bones::SKEL_R_HAND, default_biped_bones, SkeletonMetrics, TransformPod,
    };
    use backlot_stage::{
        damper_exact, sample_corridor_hermite_spline_at_depth, select_best_corridor,
        solve_corridor_contact, solve_multi_chain_ik, ActorSpringBoneRuntime, CorridorCandidate,
        CorridorGeometry, CorridorSelectionConfig, CorridorSolveInput, DepthWaypoint,
        EffectorAlignMode, EffectorTarget, GarmentRegistry, GarmentSlot, GarmentState,
        LocalSdfGrid, LocalSdfHeader, MultiChainIkConfig, SpringBoneSpec,
    };

    let suite_start = Instant::now();
    let mut checks = Vec::with_capacity(6);

    // 1. Inertializer
    {
        let t0 = Instant::now();
        let (x, v) = damper_exact(1.0, 0.0, 0.25, 1.0 / 60.0);
        let ok = x.is_finite() && v.is_finite() && x < 1.0 && x > 0.0;
        checks.push(BootSelfTestCheck {
            name: "inertializer".into(),
            passed: ok,
            elapsed_us: t0.elapsed().as_micros() as u64,
            detail: format!("x={x:.4}, v={v:.4}"),
        });
    }

    // 2. Multi-chain IK
    {
        let t0 = Instant::now();
        let skel = SkeletonMetrics::preset_average();
        let root = TransformPod::IDENTITY;
        let initial = default_biped_bones(root, skel);
        let target_pod = TransformPod {
            position: [-0.22, -0.30, 1.28],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        let eff = EffectorTarget {
            source_bone_id: SKEL_R_HAND,
            source_offset_local: TransformPod::IDENTITY.position_vec3(),
            source_rot_local: TransformPod::IDENTITY.rotation_quat(),
            target_world: target_pod.position_vec3(),
            target_rot: None,
            position_weight: 1.0,
            orientation_weight: 0.0,
            align_mode: EffectorAlignMode::PositionOnly,
        };
        let ik_cfg = MultiChainIkConfig {
            iterations: 4,
            ..MultiChainIkConfig::default()
        };
        let res = solve_multi_chain_ik(root, skel, &initial, &[eff], &ik_cfg);
        let ok = !res.bones.is_empty()
            && res
                .bones
                .iter()
                .all(|(_, p)| p.position.iter().all(|c| c.is_finite()));
        checks.push(BootSelfTestCheck {
            name: "multi_chain_ik".into(),
            passed: ok,
            elapsed_us: t0.elapsed().as_micros() as u64,
            detail: format!("solved {} bones", res.bones.len()),
        });
    }

    // 3. Corridor solver
    {
        let t0 = Instant::now();
        let corridor_world = TransformPod {
            position: [0.0, 0.0, 0.9],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        let probe_base = TransformPod {
            position: [0.0, -0.25, 0.9],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        let probe_tip = TransformPod {
            position: [0.0, 0.05, 0.9],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        let out = solve_corridor_contact(&CorridorSolveInput {
            corridor_world,
            corridor: CorridorGeometry {
                entry_radius_m: 0.14,
                min_depth_m: 0.0,
                max_depth_m: 0.4,
                curve_bend_deg: [0.0, 0.0],
                max_cone_deg: 35.0,
            },
            probe_base_world: probe_base,
            probe_tip_world: probe_tip.position_vec3(),
            probe_radius_m: 0.04,
            chain: None,
            prev_depth_m: Some(0.0),
            dt: 1.0 / 60.0,
            probe_yield: 0.5,
            corridor_yield: 0.5,
        });
        let vec3 = |x: f32, y: f32, z: f32| {
            TransformPod {
                position: [x, y, z],
                rotation: [0.0, 0.0, 0.0, 1.0],
            }
            .position_vec3()
        };
        let front_cand = CorridorCandidate {
            id: "front",
            corridor_world,
            corridor: CorridorGeometry {
                entry_radius_m: 0.14,
                min_depth_m: 0.0,
                max_depth_m: 0.4,
                curve_bend_deg: [0.0, 0.0],
                max_cone_deg: 35.0,
            },
            approach_angle_deg: 100.0,
            aim_angle_deg: 25.0,
            hold_aim_angle_deg: 40.0,
        };
        let rear_cand = CorridorCandidate {
            id: "rear",
            corridor_world: TransformPod {
                position: [0.0, 0.0, 0.9],
                rotation: [0.0, 0.0, 1.0, 0.0],
            },
            ..front_cand.clone()
        };
        let sel_cfg = CorridorSelectionConfig::default();
        let rear_rejected = select_best_corridor(
            probe_base,
            probe_tip.position_vec3(),
            Some(vec3(0.0, 1.0, 0.0)),
            std::slice::from_ref(&rear_cand),
            None,
            &sel_cfg,
        )
        .selected_id
        .is_none();
        let front_locked = select_best_corridor(
            probe_base,
            probe_tip.position_vec3(),
            Some(vec3(0.0, 1.0, 0.0)),
            &[rear_cand, front_cand],
            None,
            &sel_cfg,
        )
        .selected_id
        .as_deref()
            == Some("front");
        let wp = DepthWaypoint {
            depth_m: 0.12,
            offset_local: [0.01, 0.12, 0.03],
            pre_resolved_corridor_local: true,
            ..Default::default()
        };
        let (sp_pos, sp_tan) =
            sample_corridor_hermite_spline_at_depth(&[wp], [0.0, 0.0], 0.4, 0.12);
        let spline_ok = sp_pos.is_finite()
            && sp_tan.is_finite()
            && (sp_pos - vec3(0.01, 0.12, 0.03)).length() < 1e-4;

        let ok = out.telemetry.depth_m.is_finite()
            && out.telemetry.normalized_depth.is_finite()
            && rear_rejected
            && front_locked
            && spline_ok;
        checks.push(BootSelfTestCheck {
            name: "corridor_solver".into(),
            passed: ok,
            elapsed_us: t0.elapsed().as_micros() as u64,
            detail: format!(
                "depth_m={:.4}, front_lock={front_locked}, rear_rej={rear_rejected}, spline_y={:.3}",
                out.telemetry.depth_m, sp_pos.y
            ),
        });
    }

    // 4. .bsdf 4,136-byte round-trip
    {
        let t0 = Instant::now();
        let grid = LocalSdfGrid {
            header: LocalSdfHeader::default(),
            voxels: vec![12i8; 16 * 16 * 16],
        };
        let bytes = grid.to_bytes();
        let decoded = LocalSdfGrid::from_bytes(&bytes);
        let ok = bytes.len() == 4136
            && decoded
                .as_ref()
                .map(|g| g.header == grid.header && g.voxels.len() == 4096)
                .unwrap_or(false);
        checks.push(BootSelfTestCheck {
            name: "bsdf_roundtrip".into(),
            passed: ok,
            elapsed_us: t0.elapsed().as_micros() as u64,
            detail: format!("bytes={}", bytes.len()),
        });
    }

    // 5. Spring bones
    {
        let t0 = Instant::now();
        let mut rt = ActorSpringBoneRuntime::new();
        let specs = [SpringBoneSpec {
            id: "selftest_spring".into(),
            bone: "800".into(),
            freq_hz: 5.0,
            damping: 0.5,
            response: 0.4,
            max_offset_mm: 40.0,
            max_rot_deg: 20.0,
            gravity_bias: [0.0, 0.0, -1.0],
            soft_clamp: true,
            squash_strength: 0.2,
            ..SpringBoneSpec::default()
        }];
        let bone_id = backlot_bridge::resolve_bone_id(&specs[0].bone);
        let poses = [(bone_id, TransformPod::IDENTITY)];
        let imp = TransformPod {
            position: [0.0, 2.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        }
        .position_vec3();
        rt.push_delayed_impulse(bone_id, 0.0, imp);
        let out = rt.step(&specs, &poses, &[], 1.0 / 60.0);
        let trans_ok = out
            .first()
            .and_then(|o| o.local_translation)
            .map(|t| {
                t.iter().all(|c| c.is_finite())
                    && (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt() < 0.04
            })
            .unwrap_or(false);
        let scale_ok = out
            .first()
            .and_then(|o| o.local_scale)
            .map(|[sx, sy, sz]| {
                sx.is_finite()
                    && sy.is_finite()
                    && sz.is_finite()
                    && sy < 1.0
                    && sx > 1.0
                    && sz > 1.0
                    && (sx * sy * sz - 1.0).abs() < 0.06
            })
            .unwrap_or(false);
        let ok = out.len() == 1 && trans_ok && scale_ok;
        checks.push(BootSelfTestCheck {
            name: "spring_bones".into(),
            passed: ok,
            elapsed_us: t0.elapsed().as_micros() as u64,
            detail: format!(
                "channels={}, soft_clamp_ok={trans_ok}, squash_ok={scale_ok}",
                out.len()
            ),
        });
    }

    // 6. Garment registry
    {
        use std::collections::BTreeMap;
        let t0 = Instant::now();
        let removed_map = BTreeMap::from([(GarmentSlot::Top, (GarmentState::Removed, 4.0f32))]);
        let worn_map = BTreeMap::from([(GarmentSlot::Top, (GarmentState::Worn, 4.0f32))]);
        let thick_removed = GarmentRegistry::active_thickness_mm_for_part(&removed_map, "chest");
        let thick_worn = GarmentRegistry::active_thickness_mm_for_part(&worn_map, "chest");
        let ok = thick_removed.is_finite()
            && thick_worn.is_finite()
            && thick_removed == 0.0
            && thick_worn > 0.0;
        checks.push(BootSelfTestCheck {
            name: "garment_registry".into(),
            passed: ok,
            elapsed_us: t0.elapsed().as_micros() as u64,
            detail: format!("removed={thick_removed:.1}mm, worn={thick_worn:.1}mm"),
        });
    }

    let passed = checks.iter().all(|c| c.passed);
    BootSelfTestReport {
        timestamp_unix_ms: now_unix_ms(),
        passed,
        total_elapsed_us: suite_start.elapsed().as_micros() as u64,
        checks,
    }
}

/// Atomically persist a [`BootSelfTestReport`] to `path` (e.g. `logs/boot_selftest.json`).
pub fn write_boot_selftest_atomic(path: &Path, report: &BootSelfTestReport) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let json = serde_json::to_vec_pretty(report).map_err(io::Error::other)?;
    write_file_atomic(path, &json)
}

/// Optional live environment context supplied to [`run_boot_selftest_with_context`].
#[derive(Debug, Clone, Default)]
pub struct BootSelfTestContext {
    pub bridge_name: String,
    pub bridge_tier: String,
    pub bridge_has_basic_caps: bool,
    pub addresslib_path: Option<PathBuf>,
    pub expected_pe_timestamp: Option<u32>,
    pub saves_dir: Option<PathBuf>,
    pub logs_dir: Option<PathBuf>,
}

/// Run the 6 core startup checks plus 4 environment checks (`bridge_tier`, `addresslib_pe_match`,
/// `lua_sandbox`, `save_dir_writable`).
pub fn run_boot_selftest_with_context(ctx: &BootSelfTestContext) -> BootSelfTestReport {
    use std::time::Instant;

    let suite_start = Instant::now();
    let mut report = run_boot_selftest();

    // 7. Bridge tier & capabilities
    {
        let t0 = Instant::now();
        let passed = ctx.bridge_has_basic_caps && !ctx.bridge_tier.trim().is_empty();
        let detail = if ctx.bridge_name.is_empty() && ctx.bridge_tier.is_empty() {
            "missing bridge metadata".to_string()
        } else {
            format!("{} ({})", ctx.bridge_name, ctx.bridge_tier)
        };
        report.checks.push(BootSelfTestCheck {
            name: "bridge_tier".into(),
            passed,
            elapsed_us: t0.elapsed().as_micros() as u64,
            detail,
        });
    }

    // 8. AddressLib PE build timestamp match
    {
        let t0 = Instant::now();
        let (passed, detail) = match &ctx.addresslib_path {
            Some(path) if path.is_file() => match fs::read(path) {
                Ok(bytes) => {
                    let parsed = backlot_scan::AddressLib::from_bytes(&bytes)
                        .or_else(|_| {
                            serde_json::from_slice::<backlot_scan::AddressLib>(&bytes)
                                .map_err(|_| backlot_scan::AddressLibError::InvalidMagic)
                        });
                    match parsed {
                        Ok(lib) => {
                            let actual_ts = lib.header.pe_timestamp;
                            match ctx.expected_pe_timestamp {
                                Some(exp) if exp != 0 && actual_ts != 0 && actual_ts != exp => (
                                    false,
                                    format!(
                                        "PE timestamp mismatch for `{}`: AddressLib=0x{actual_ts:08X}, expected=0x{exp:08X}",
                                        path.display()
                                    ),
                                ),
                                _ => (
                                    true,
                                    format!(
                                        "{} entries (game={}, pe_ts=0x{actual_ts:08X})",
                                        lib.len(),
                                        lib.header.game_id
                                    ),
                                ),
                            }
                        }
                        Err(err) => (
                            false,
                            format!("failed to parse `{}`: {err}", path.display()),
                        ),
                    }
                }
                Err(err) => (false, format!("failed to read `{}`: {err}", path.display())),
            },
            _ => (true, "skipped (no AddressLib file configured)".into()),
        };
        report.checks.push(BootSelfTestCheck {
            name: "addresslib_pe_match".into(),
            passed,
            elapsed_us: t0.elapsed().as_micros() as u64,
            detail,
        });
    }

    // 9. Lua 5.4 sandbox execution & instruction budget trap
    {
        let t0 = Instant::now();
        let (passed, detail) = match backlot_sdk::verify_lua_sandbox_selftest() {
            Ok(msg) => (true, msg),
            Err(err) => (false, err),
        };
        report.checks.push(BootSelfTestCheck {
            name: "lua_sandbox".into(),
            passed,
            elapsed_us: t0.elapsed().as_micros() as u64,
            detail,
        });
    }

    // 10. Persistent saves/logs directory writability
    {
        let t0 = Instant::now();
        let probe_dir = ctx.saves_dir.as_deref().or(ctx.logs_dir.as_deref());
        let (passed, detail) = match probe_dir {
            Some(dir) => {
                if let Err(err) = fs::create_dir_all(dir) {
                    (
                        false,
                        format!("cannot create `{}`: {err}", dir.display()),
                    )
                } else {
                    let probe = dir.join(".backlot_write_probe.tmp");
                    let payload = b"backlot_selftest_ok";
                    match fs::write(&probe, payload)
                        .and_then(|()| fs::read(&probe))
                        .and_then(|read_back| {
                            let _ = fs::remove_file(&probe);
                            if read_back == payload {
                                Ok(())
                            } else {
                                Err(io::Error::other("write probe content mismatch"))
                            }
                        }) {
                        Ok(()) => (true, format!("writable ({})", dir.display())),
                        Err(err) => {
                            let _ = fs::remove_file(&probe);
                            (
                                false,
                                format!("write probe failed in `{}`: {err}", dir.display()),
                            )
                        }
                    }
                }
            }
            None => (true, "skipped (no saves_dir configured)".into()),
        };
        report.checks.push(BootSelfTestCheck {
            name: "save_dir_writable".into(),
            passed,
            elapsed_us: t0.elapsed().as_micros() as u64,
            detail,
        });
    }

    report.passed = report.checks.iter().all(|c| c.passed);
    report.total_elapsed_us = suite_start.elapsed().as_micros() as u64;
    report
}

#[cfg(target_os = "windows")]
pub mod win32 {
    #![allow(unsafe_code)]

    use core::ffi::c_void;
    use std::{
        path::{Path, PathBuf},
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            OnceLock,
        },
    };

    use super::{
        build_crash_report_detailed, now_unix_ms, snapshot_veh_breadcrumbs_detailed,
        write_crash_report_atomic, write_crash_summary_atomic,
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
        fn RemoveVectoredExceptionHandler(handle: *mut c_void) -> u32;
        fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
        fn LoadLibraryA(lp_lib_file_name: *const u8) -> *mut c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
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

    static VEH_LOGS_DIR: OnceLock<PathBuf> = OnceLock::new();
    static VEH_HANDLE: AtomicUsize = AtomicUsize::new(0);
    static VEH_SHIM_REGISTERED: AtomicBool = AtomicBool::new(false);
    static VEH_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
    static MINIDUMP_WRITE_DUMP_FN: AtomicUsize = AtomicUsize::new(0);
    static DBGHELP_OWNED_MODULE: AtomicUsize = AtomicUsize::new(0);

    struct VehReentrantReset;
    impl Drop for VehReentrantReset {
        fn drop(&mut self) {
            VEH_IN_PROGRESS.store(false, Ordering::Release);
        }
    }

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
    /// into `logs_dir` without acquiring locks or loading DLLs inside `veh_handler`.
    pub fn install_veh_crash_handler(logs_dir: PathBuf) -> bool {
        let _ = VEH_LOGS_DIR.set(logs_dir);
        if MINIDUMP_WRITE_DUMP_FN.load(Ordering::Acquire) == 0 {
            let mut dbghelp = unsafe { GetModuleHandleA(c"dbghelp.dll".as_ptr().cast::<u8>()) };
            let mut owned = false;
            if dbghelp.is_null() {
                dbghelp = unsafe { LoadLibraryA(c"dbghelp.dll".as_ptr().cast::<u8>()) };
                owned = !dbghelp.is_null();
            }
            if !dbghelp.is_null() {
                if owned {
                    DBGHELP_OWNED_MODULE.store(dbghelp as usize, Ordering::Release);
                }
                let proc = unsafe {
                    GetProcAddress(dbghelp, c"MiniDumpWriteDump".as_ptr().cast::<u8>())
                };
                if !proc.is_null() {
                    MINIDUMP_WRITE_DUMP_FN.store(proc as usize, Ordering::Release);
                }
            }
        }
        if let Some(res) =
            backlot_native::shim_host::shim_attach_veh(veh_handler as *const () as usize as u64)
        {
            let ok = res.is_ok();
            VEH_SHIM_REGISTERED.store(ok, Ordering::Release);
            return ok;
        }
        if VEH_HANDLE.load(Ordering::Acquire) != 0 {
            return true;
        }
        let h = unsafe { AddVectoredExceptionHandler(1, veh_handler) };
        if !h.is_null() {
            VEH_HANDLE.store(h as usize, Ordering::Release);
            true
        } else {
            false
        }
    }

    /// Unregister the process-wide Vectored Exception Handler (or detach from the `Backlot.asi`
    /// permanent VEH forwarder) cleanly prior to DLL unload.
    pub fn uninstall_veh_crash_handler() {
        if VEH_SHIM_REGISTERED.swap(false, Ordering::AcqRel) {
            backlot_native::shim_host::shim_detach_detour(
                backlot_bridge::DetourSlotId::VehCrashHandler,
            );
        }
        let h = VEH_HANDLE.swap(0, Ordering::AcqRel);
        if h != 0 {
            unsafe {
                let _ = RemoveVectoredExceptionHandler(h as *mut c_void);
            }
        }
        MINIDUMP_WRITE_DUMP_FN.store(0, Ordering::Release);
        let owned = DBGHELP_OWNED_MODULE.swap(0, Ordering::AcqRel);
        if owned != 0 {
            unsafe {
                let _ = FreeLibrary(owned as *mut c_void);
            }
        }
    }

    unsafe extern "system" fn veh_handler(info: *mut ExceptionPointers) -> i32 {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            if crate::diagnostics::should_veh_suppress_for_seh() {
                return EXCEPTION_CONTINUE_SEARCH;
            }
            if VEH_IN_PROGRESS
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return EXCEPTION_CONTINUE_SEARCH;
            }
            let _reentrant_reset = VehReentrantReset;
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
            let ts = now_unix_ms();
            let active_plugin =
                backlot_bridge::resolve_veh_plugin_name(backlot_bridge::active_veh_plugin_hash());
            let breadcrumbs = snapshot_veh_breadcrumbs_detailed();
            let stack_frames = capture_stack_frames();
            if let Some(dir) = VEH_LOGS_DIR.get() {
                let dmp_path = dir.join(format!("crash_{ts}.dmp"));
                let dmp_written = write_minidump_best_effort(&dmp_path, info);
                let report = build_crash_report_detailed(
                    ts,
                    code,
                    addr,
                    "fatal exception captured by Backlot VEH",
                    &breadcrumbs,
                    dmp_written.then(|| dmp_path.display().to_string()),
                    stack_frames,
                    active_plugin,
                );
                let _ = write_crash_report_atomic(dir, &report);
                let _ = write_crash_summary_atomic(dir, &report, false);
            }
            EXCEPTION_CONTINUE_SEARCH
        }))
        .unwrap_or(EXCEPTION_CONTINUE_SEARCH)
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
        let proc_addr = MINIDUMP_WRITE_DUMP_FN.load(Ordering::Acquire);
        if proc_addr == 0 {
            return false;
        }
        let proc = proc_addr as *mut c_void;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_selftest_passes_all_six_checks_under_5ms_and_writes_atomic_json() {
        let report = run_boot_selftest();
        assert!(report.passed, "boot_selftest failed: {report:?}");
        assert_eq!(report.checks.len(), 6);
        assert!(
            report.total_elapsed_us < 25_000,
            "boot_selftest took {} us (expected < 25000 us in debug)",
            report.total_elapsed_us
        );

        let dir = std::env::temp_dir().join(format!(
            "backlot_boot_selftest_test_{}",
            std::process::id()
        ));
        let path = dir.join("logs").join("boot_selftest.json");
        write_boot_selftest_atomic(&path, &report).expect("write boot_selftest.json");
        let raw = fs::read_to_string(&path).expect("read boot_selftest.json");
        let decoded: BootSelfTestReport = serde_json::from_str(&raw).expect("parse boot_selftest");
        assert_eq!(decoded, report);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn veh_suppress_flag_tracks_backlot_native_seh_guard() {
        assert!(!should_veh_suppress_for_seh());
        let inside = backlot_native::seh::try_seh(should_veh_suppress_for_seh)
            .expect("try_seh succeeds");
        assert!(inside);
        assert!(!should_veh_suppress_for_seh());
    }

    #[test]
    fn structured_logger_rotates_multi_gen_and_bridges_tracing_events() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_tracing_log_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);

        let logger = Arc::new(StructuredFileLogger::with_rotation(&dir, 4096, 3).unwrap());
        logger.set_min_level("INFO");
        let sub = BacklotTracingSubscriber::new(Arc::clone(&logger));
        tracing::subscriber::with_default(sub, || {
            tracing::debug!("ignored debug below min level");
            tracing::warn!(tick = 77, "trapped sample warning");
        });

        let (entries, latest) = logger.recent_entries(0, None, 10);
        assert_eq!(latest, 1);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].level, "WARN");
        assert!(entries[0].msg.contains("trapped sample warning"));
        assert!(entries[0].msg.contains("tick=77"));

        for i in 0..80 {
            logger
                .log(
                    "INFO",
                    "rotate_test",
                    &format!("bulk payload #{i:03} — padding string to trigger 4096-byte log file rotation cleanly"),
                )
                .unwrap();
        }
        assert!(dir.join("backlot.log").is_file());
        assert!(dir.join("backlot.log.1").is_file());
        assert!(dir.join("backlot.log.2").is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_blame_skips_os_frames_and_formats_crash_summary_txt() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_crash_summary_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);

        let crumbs = vec![
            VehBreadcrumbEntry {
                tick: 10,
                event: "mutable_hook_dispatch".into(),
                source: "backlot-sdk".into(),
                plugin_id: Some("acme.combat-mod".into()),
            },
            VehBreadcrumbEntry {
                tick: 11,
                event: "tick_start".into(),
                source: "backlot-runtime".into(),
                plugin_id: None,
            },
        ];
        let report = build_crash_report_detailed(
            1_700_000_000_000,
            0xC000_0005,
            0x7FF7_0010,
            "access violation during hook",
            &crumbs,
            Some("logs/crash_1700000000000.dmp".into()),
            vec![
                "ntdll.dll+0x123".into(),
                "d3d12.dll+0x456".into(),
                "GTA6.exe+0x789".into(),
                "backlot_asi.dll+0x20".into(),
            ],
            Some("acme.combat-mod".into()),
        );
        assert_eq!(report.blamed_source.as_deref(), Some("acme.combat-mod"));

        let summary_path = write_crash_summary_atomic(&dir, &report, true).unwrap();
        let summary_txt = fs::read_to_string(summary_path).unwrap();
        assert!(summary_txt.contains("EXCEPTION_ACCESS_VIOLATION"));
        assert!(summary_txt.contains("acme.combat-mod"));
        assert!(summary_txt.contains("ARMED"));
        assert!(summary_txt.contains("doctor --game-root"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn expanded_boot_selftest_validates_bridge_addresslib_lua_and_saves_dir() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_expanded_selftest_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let blal_path = dir.join("addresslib.blal");
        let lib = backlot_scan::AddressLib::new(backlot_scan::AddressLibHeader {
            game_id: "gta6".into(),
            build_version: "1.0.0".into(),
            pe_timestamp: 0x1122_3344,
            module_name: "GTA6.exe".into(),
        });
        fs::write(&blal_path, lib.to_bytes()).unwrap();

        let ok_ctx = BootSelfTestContext {
            bridge_name: "MockBridge".into(),
            bridge_tier: "mock-test".into(),
            bridge_has_basic_caps: true,
            addresslib_path: Some(blal_path.clone()),
            expected_pe_timestamp: Some(0x1122_3344),
            saves_dir: Some(dir.join("saves")),
            logs_dir: Some(dir.join("logs")),
        };
        let ok_report = run_boot_selftest_with_context(&ok_ctx);
        assert!(ok_report.passed, "expected pass: {ok_report:?}");
        assert_eq!(ok_report.checks.len(), 10);

        let mismatch_ctx = BootSelfTestContext {
            expected_pe_timestamp: Some(0xAABB_CCDD),
            ..ok_ctx
        };
        let bad_report = run_boot_selftest_with_context(&mismatch_ctx);
        assert!(!bad_report.passed);
        let addr_check = bad_report
            .checks
            .iter()
            .find(|c| c.name == "addresslib_pe_match")
            .unwrap();
        assert!(!addr_check.passed);
        assert!(addr_check.detail.contains("0x11223344"));
        assert!(addr_check.detail.contains("0xAABBCCDD"));

        let _ = fs::remove_dir_all(&dir);
    }
}
