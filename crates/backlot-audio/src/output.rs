//! Live OS audio output abstraction (`AudioOutputSink`), Windows WASAPI shared-mode backend,
//! and headless [`NullAudioSink`] fallback.

use std::time::Duration;

use thiserror::Error;

/// Sample representation negotiated with the active audio output backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputSampleFormat {
    /// Interleaved 32-bit IEEE floating-point stereo samples (`[-1.0, 1.0]`).
    Float32,
    /// Interleaved 16-bit signed little-endian PCM stereo samples (`[-32768, 32767]`).
    Int16,
}

/// Active output backend classification reported by [`crate::AudioEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputBackendKind {
    /// Deterministic manual-step offline mixer (`render_offline_frames`).
    Offline,
    /// Live Windows WASAPI shared-mode audio endpoint.
    WasapiShared,
    /// Silent/virtual headless fallback sink (`NullAudioSink`).
    Null,
}

/// Negotiated stream format and buffer geometry for an [`AudioOutputSink`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioOutputConfig {
    pub sample_rate: u32,
    pub channels: u16,
    pub buffer_frames: u32,
    pub format: OutputSampleFormat,
}

/// Errors produced while opening or streaming audio into an [`AudioOutputSink`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AudioOutputError {
    #[error("no live audio output device available: {0}")]
    NoDevice(String),
    #[error("audio output device lost / invalidated (HRESULT 0x{hresult:08X})")]
    DeviceLost { hresult: u32 },
    #[error("audio output initialization failed: {0}")]
    InitFailed(String),
    #[error("audio output write failed: {0}")]
    WriteFailed(String),
}

/// Real-time stereo PCM output backend driven by the `"backlot-audio-mix"` thread.
pub trait AudioOutputSink: Send + std::fmt::Debug {
    /// Human-readable backend identifier (e.g. `"wasapi-shared"`, `"null"`).
    fn backend_name(&self) -> &'static str;

    /// Backend classification enum.
    fn backend_kind(&self) -> OutputBackendKind;

    /// Active negotiated stream parameters.
    fn config(&self) -> AudioOutputConfig;

    /// Returns `true` when streaming to a live OS hardware/software audio endpoint.
    fn is_live_device(&self) -> bool {
        self.backend_kind() == OutputBackendKind::WasapiShared
    }

    /// Wait up to `timeout_ms` for the next hardware render period (event-driven or paced).
    fn wait_for_period(&mut self, timeout_ms: u32);

    /// Query how many stereo frames can currently be written without overflowing or blocking.
    fn available_frames(&mut self) -> Result<usize, AudioOutputError>;

    /// Write interleaved stereo `f32` samples (`interleaved_stereo.len() >= 2 * frames`) to the sink.
    /// Returns the number of stereo frames actually accepted.
    fn write_stereo_f32(&mut self, interleaved_stereo: &[f32]) -> Result<usize, AudioOutputError>;
}

/// Convert a normalized `f32` sample (`[-1.0, 1.0]`) to signed 16-bit PCM safely (zero NaN/overflow).
#[inline]
pub fn f32_to_i16_sample(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    let clamped = sample.clamp(-1.0, 1.0);
    (clamped * 32767.0).round() as i16
}

/// Headless / non-Windows / audio-less VM fallback [`AudioOutputSink`].
///
/// Accepts stereo `f32` frames at a configurable ~10 ms cadence without touching OS audio APIs.
#[derive(Debug, Clone)]
pub struct NullAudioSink {
    config: AudioOutputConfig,
    period_frames: usize,
    paced: bool,
    total_frames_written: u64,
    last_peak_abs: f32,
}

impl NullAudioSink {
    /// Construct a paced ~10 ms [`NullAudioSink`] for headless live-mode fallback.
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.clamp(8_000, 192_000);
        let period_frames = ((sr as usize) / 100).max(64);
        let buffer_frames = (period_frames * 3) as u32;
        Self {
            config: AudioOutputConfig {
                sample_rate: sr,
                channels: 2,
                buffer_frames,
                format: OutputSampleFormat::Float32,
            },
            period_frames,
            paced: true,
            total_frames_written: 0,
            last_peak_abs: 0.0,
        }
    }

    /// Construct an unpaced [`NullAudioSink`] suitable for fast deterministic unit tests.
    pub fn new_unpaced(sample_rate: u32, period_frames: usize) -> Self {
        let sr = sample_rate.clamp(8_000, 192_000);
        let pf = period_frames.max(32);
        Self {
            config: AudioOutputConfig {
                sample_rate: sr,
                channels: 2,
                buffer_frames: (pf * 3) as u32,
                format: OutputSampleFormat::Float32,
            },
            period_frames: pf,
            paced: false,
            total_frames_written: 0,
            last_peak_abs: 0.0,
        }
    }

    pub fn total_frames_written(&self) -> u64 {
        self.total_frames_written
    }

    pub fn last_peak_abs(&self) -> f32 {
        self.last_peak_abs
    }
}

impl AudioOutputSink for NullAudioSink {
    fn backend_name(&self) -> &'static str {
        "null"
    }

    fn backend_kind(&self) -> OutputBackendKind {
        OutputBackendKind::Null
    }

    fn config(&self) -> AudioOutputConfig {
        self.config
    }

    fn wait_for_period(&mut self, timeout_ms: u32) {
        if self.paced {
            let sleep_ms = u64::from(timeout_ms.clamp(1, 10));
            std::thread::sleep(Duration::from_millis(sleep_ms));
        } else {
            std::thread::yield_now();
        }
    }

    fn available_frames(&mut self) -> Result<usize, AudioOutputError> {
        Ok(self.period_frames)
    }

    fn write_stereo_f32(&mut self, interleaved_stereo: &[f32]) -> Result<usize, AudioOutputError> {
        let frames = interleaved_stereo.len() / 2;
        let mut peak = 0.0f32;
        for &s in &interleaved_stereo[..frames * 2] {
            if s.is_finite() {
                peak = peak.max(s.abs());
            }
        }
        self.total_frames_written = self.total_frames_written.saturating_add(frames as u64);
        self.last_peak_abs = peak;
        Ok(frames)
    }
}

/// Open a live Windows WASAPI shared-mode output sink when available, gracefully falling back to
/// [`NullAudioSink`] on headless CI runners, audio-less VMs, or non-Windows platforms.
pub fn open_live_or_null_sink(preferred_sample_rate: u32) -> Box<dyn AudioOutputSink> {
    #[cfg(target_os = "windows")]
    {
        match WasapiOutputSink::open(preferred_sample_rate) {
            Ok(sink) => Box::new(sink),
            Err(_) => Box::new(NullAudioSink::new(preferred_sample_rate)),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        Box::new(NullAudioSink::new(preferred_sample_rate))
    }
}

#[cfg(target_os = "windows")]
pub use wasapi::WasapiOutputSink;

#[cfg(target_os = "windows")]
mod wasapi {
    #![allow(unsafe_code)]

    use std::{
        ffi::c_void,
        ptr::{self, NonNull},
        thread::ThreadId,
        time::Duration,
    };

    use super::{
        f32_to_i16_sample, AudioOutputConfig, AudioOutputError, AudioOutputSink,
        OutputBackendKind, OutputSampleFormat,
    };

    type Hresult = i32;
    type Handle = *mut c_void;

    const S_OK: Hresult = 0;
    const S_FALSE: Hresult = 1;
    const RPC_E_CHANGED_MODE: Hresult = 0x8001_0106u32 as i32;
    const E_NOTFOUND: Hresult = 0x8007_0490u32 as i32;

    const AUDCLNT_E_DEVICE_INVALIDATED: Hresult = 0x8889_0004u32 as i32;
    const AUDCLNT_E_ENDPOINT_CREATE_FAILED: Hresult = 0x8889_000Fu32 as i32;
    const AUDCLNT_E_SERVICE_NOT_RUNNING: Hresult = 0x8889_0010u32 as i32;
    const AUDCLNT_E_RESOURCES_INVALIDATED: Hresult = 0x8889_0026u32 as i32;

    const COINIT_MULTITHREADED: u32 = 0x0;
    const CLSCTX_ALL: u32 = 0x17;
    const E_RENDER: u32 = 0;
    const E_CONSOLE: u32 = 0;
    const AUDCLNT_SHAREMODE_SHARED: u32 = 0;

    const AUDCLNT_STREAMFLAGS_EVENTCALLBACK: u32 = 0x0004_0000;
    const AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY: u32 = 0x0800_0000;
    const AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM: u32 = 0x8000_0000;

    const WAVE_FORMAT_PCM: u16 = 0x0001;
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
    const SPEAKER_STEREO_MASK: u32 = 0x3; // SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT

    /// 30 ms shared-mode buffer (in 100-nanosecond `REFERENCE_TIME` units) giving ~3x headroom
    /// over a 10 ms period while staying low-latency.
    const SHARED_BUFFER_DURATION_HNS: i64 = 300_000;

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xBCDE_0395,
        data2: 0xE52F,
        data3: 0x467C,
        data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
    };

    const IID_IMM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xA956_64D2,
        data2: 0x9614,
        data3: 0x4F35,
        data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
    };

    const IID_I_AUDIO_CLIENT: Guid = Guid {
        data1: 0x1CB9_AD4C,
        data2: 0xDBFA,
        data3: 0x4C32,
        data4: [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2],
    };

    const IID_I_AUDIO_RENDER_CLIENT: Guid = Guid {
        data1: 0xF294_ACFC,
        data2: 0x3146,
        data3: 0x4483,
        data4: [0xA7, 0xBF, 0xAD, 0xDC, 0xA7, 0xC2, 0x60, 0xE2],
    };

    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: Guid = Guid {
        data1: 0x0000_0003,
        data2: 0x0000,
        data3: 0x0010,
        data4: [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
    };

    #[repr(C, packed(1))]
    #[derive(Clone, Copy)]
    struct WaveFormatEx {
        w_format_tag: u16,
        n_channels: u16,
        n_samples_per_sec: u32,
        n_avg_bytes_per_sec: u32,
        n_block_align: u16,
        w_bits_per_sample: u16,
        cb_size: u16,
    }

    #[repr(C, packed(1))]
    #[derive(Clone, Copy)]
    struct WaveFormatExtensible {
        format: WaveFormatEx,
        w_valid_bits_per_sample: u16,
        dw_channel_mask: u32,
        sub_format: Guid,
    }

    const _: () = assert!(core::mem::size_of::<WaveFormatEx>() == 18);
    const _: () = assert!(core::mem::size_of::<WaveFormatExtensible>() == 40);

    #[repr(C)]
    struct IMMDeviceEnumerator {
        vtbl: *const IMMDeviceEnumeratorVtbl,
    }

    #[repr(C)]
    struct IMMDeviceEnumeratorVtbl {
        query_interface: unsafe extern "system" fn(
            *mut IMMDeviceEnumerator,
            *const Guid,
            *mut *mut c_void,
        ) -> Hresult,
        add_ref: unsafe extern "system" fn(*mut IMMDeviceEnumerator) -> u32,
        release: unsafe extern "system" fn(*mut IMMDeviceEnumerator) -> u32,
        enum_audio_endpoints: unsafe extern "system" fn(
            *mut IMMDeviceEnumerator,
            u32,
            u32,
            *mut *mut c_void,
        ) -> Hresult,
        get_default_audio_endpoint: unsafe extern "system" fn(
            *mut IMMDeviceEnumerator,
            u32,
            u32,
            *mut *mut IMMDevice,
        ) -> Hresult,
    }

    #[repr(C)]
    struct IMMDevice {
        vtbl: *const IMMDeviceVtbl,
    }

    #[repr(C)]
    struct IMMDeviceVtbl {
        query_interface:
            unsafe extern "system" fn(*mut IMMDevice, *const Guid, *mut *mut c_void) -> Hresult,
        add_ref: unsafe extern "system" fn(*mut IMMDevice) -> u32,
        release: unsafe extern "system" fn(*mut IMMDevice) -> u32,
        activate: unsafe extern "system" fn(
            *mut IMMDevice,
            *const Guid,
            u32,
            *mut c_void,
            *mut *mut c_void,
        ) -> Hresult,
    }

    #[repr(C)]
    struct IAudioClient {
        vtbl: *const IAudioClientVtbl,
    }

    #[repr(C)]
    struct IAudioClientVtbl {
        query_interface:
            unsafe extern "system" fn(*mut IAudioClient, *const Guid, *mut *mut c_void) -> Hresult,
        add_ref: unsafe extern "system" fn(*mut IAudioClient) -> u32,
        release: unsafe extern "system" fn(*mut IAudioClient) -> u32,
        initialize: unsafe extern "system" fn(
            *mut IAudioClient,
            u32,
            u32,
            i64,
            i64,
            *const WaveFormatEx,
            *const Guid,
        ) -> Hresult,
        get_buffer_size: unsafe extern "system" fn(*mut IAudioClient, *mut u32) -> Hresult,
        get_stream_latency: unsafe extern "system" fn(*mut IAudioClient, *mut i64) -> Hresult,
        get_current_padding: unsafe extern "system" fn(*mut IAudioClient, *mut u32) -> Hresult,
        is_format_supported: unsafe extern "system" fn(
            *mut IAudioClient,
            u32,
            *const WaveFormatEx,
            *mut *mut WaveFormatEx,
        ) -> Hresult,
        get_mix_format:
            unsafe extern "system" fn(*mut IAudioClient, *mut *mut WaveFormatEx) -> Hresult,
        get_device_period:
            unsafe extern "system" fn(*mut IAudioClient, *mut i64, *mut i64) -> Hresult,
        start: unsafe extern "system" fn(*mut IAudioClient) -> Hresult,
        stop: unsafe extern "system" fn(*mut IAudioClient) -> Hresult,
        reset: unsafe extern "system" fn(*mut IAudioClient) -> Hresult,
        set_event_handle: unsafe extern "system" fn(*mut IAudioClient, Handle) -> Hresult,
        get_service:
            unsafe extern "system" fn(*mut IAudioClient, *const Guid, *mut *mut c_void) -> Hresult,
    }

    #[repr(C)]
    struct IAudioRenderClient {
        vtbl: *const IAudioRenderClientVtbl,
    }

    #[repr(C)]
    struct IAudioRenderClientVtbl {
        query_interface: unsafe extern "system" fn(
            *mut IAudioRenderClient,
            *const Guid,
            *mut *mut c_void,
        ) -> Hresult,
        add_ref: unsafe extern "system" fn(*mut IAudioRenderClient) -> u32,
        release: unsafe extern "system" fn(*mut IAudioRenderClient) -> u32,
        get_buffer:
            unsafe extern "system" fn(*mut IAudioRenderClient, u32, *mut *mut u8) -> Hresult,
        release_buffer: unsafe extern "system" fn(*mut IAudioRenderClient, u32, u32) -> Hresult,
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> Hresult;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> Hresult;
        fn CoTaskMemFree(pv: *mut c_void);
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateEventW(
            lp_event_attributes: *mut c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> Handle;
        fn WaitForSingleObject(h_handle: Handle, dw_milliseconds: u32) -> u32;
        fn CloseHandle(h_object: Handle) -> i32;
    }

    #[inline]
    fn hr_succeeded(hr: Hresult) -> bool {
        hr >= 0
    }

    #[inline]
    fn is_device_lost_hr(hr: Hresult) -> bool {
        matches!(
            hr,
            AUDCLNT_E_DEVICE_INVALIDATED
                | AUDCLNT_E_SERVICE_NOT_RUNNING
                | AUDCLNT_E_RESOURCES_INVALIDATED
                | AUDCLNT_E_ENDPOINT_CREATE_FAILED
        )
    }

    fn make_float32_stereo_format(sample_rate: u32) -> WaveFormatExtensible {
        let channels: u16 = 2;
        let bits_per_sample: u16 = 32;
        let block_align: u16 = channels * (bits_per_sample / 8);
        WaveFormatExtensible {
            format: WaveFormatEx {
                w_format_tag: WAVE_FORMAT_EXTENSIBLE,
                n_channels: channels,
                n_samples_per_sec: sample_rate,
                n_avg_bytes_per_sec: sample_rate.saturating_mul(u32::from(block_align)),
                n_block_align: block_align,
                w_bits_per_sample: bits_per_sample,
                cb_size: 22,
            },
            w_valid_bits_per_sample: 32,
            dw_channel_mask: SPEAKER_STEREO_MASK,
            sub_format: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        }
    }

    fn make_int16_stereo_format(sample_rate: u32) -> WaveFormatEx {
        let channels: u16 = 2;
        let bits_per_sample: u16 = 16;
        let block_align: u16 = channels * (bits_per_sample / 8);
        WaveFormatEx {
            w_format_tag: WAVE_FORMAT_PCM,
            n_channels: channels,
            n_samples_per_sec: sample_rate,
            n_avg_bytes_per_sec: sample_rate.saturating_mul(u32::from(block_align)),
            n_block_align: block_align,
            w_bits_per_sample: bits_per_sample,
            cb_size: 0,
        }
    }

    /// RAII guard for COM initialization during construction; disarmed once transferred into
    /// [`WasapiOutputSink`].
    struct ComInitGuard {
        should_uninit: bool,
    }

    impl ComInitGuard {
        fn new() -> Result<Self, AudioOutputError> {
            let hr = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_MULTITHREADED) };
            if hr == S_OK || hr == S_FALSE {
                Ok(Self {
                    should_uninit: true,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                Ok(Self {
                    should_uninit: false,
                })
            } else {
                Err(AudioOutputError::InitFailed(format!(
                    "CoInitializeEx failed (0x{:08X})",
                    hr as u32
                )))
            }
        }

        fn disarm(mut self) -> bool {
            let owned = self.should_uninit;
            self.should_uninit = false;
            owned
        }
    }

    impl Drop for ComInitGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    /// Lightweight zero-C-dependency Windows WASAPI shared-mode audio output sink.
    pub struct WasapiOutputSink {
        enumerator: NonNull<IMMDeviceEnumerator>,
        device: NonNull<IMMDevice>,
        audio_client: NonNull<IAudioClient>,
        render_client: NonNull<IAudioRenderClient>,
        event_handle: Option<NonNull<c_void>>,
        config: AudioOutputConfig,
        co_init_owned: bool,
        owner_thread: ThreadId,
        started: bool,
    }

    // SAFETY: WASAPI COM interfaces initialized in MTA (`COINIT_MULTITHREADED`) can be accessed
    // across MTA threads; `WasapiOutputSink` is owned exclusively by a single thread at a time
    // and only calls `CoUninitialize` when dropped on its originating thread.
    unsafe impl Send for WasapiOutputSink {}

    impl std::fmt::Debug for WasapiOutputSink {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("WasapiOutputSink")
                .field("config", &self.config)
                .field("event_driven", &self.event_handle.is_some())
                .field("started", &self.started)
                .finish()
        }
    }

    impl WasapiOutputSink {
        /// Open the default Windows playback device in WASAPI shared mode with automatic
        /// Float32 -> Int16 format negotiation and event-driven (or timer fallback) pacing.
        pub fn open(preferred_sample_rate: u32) -> Result<Self, AudioOutputError> {
            let com_guard = ComInitGuard::new()?;
            let mut enum_raw: *mut c_void = ptr::null_mut();
            let hr = unsafe {
                CoCreateInstance(
                    &CLSID_MM_DEVICE_ENUMERATOR,
                    ptr::null_mut(),
                    CLSCTX_ALL,
                    &IID_IMM_DEVICE_ENUMERATOR,
                    &mut enum_raw,
                )
            };
            if !hr_succeeded(hr) || enum_raw.is_null() {
                return Err(AudioOutputError::InitFailed(format!(
                    "CoCreateInstance(MMDeviceEnumerator) failed (0x{:08X})",
                    hr as u32
                )));
            }
            let enumerator = unsafe { NonNull::new_unchecked(enum_raw.cast::<IMMDeviceEnumerator>()) };

            let mut dev_raw: *mut IMMDevice = ptr::null_mut();
            let hr = unsafe {
                ((*enumerator.as_ptr()).vtbl.as_ref().unwrap().get_default_audio_endpoint)(
                    enumerator.as_ptr(),
                    E_RENDER,
                    E_CONSOLE,
                    &mut dev_raw,
                )
            };
            if !hr_succeeded(hr) || dev_raw.is_null() {
                unsafe {
                    ((*enumerator.as_ptr()).vtbl.as_ref().unwrap().release)(enumerator.as_ptr());
                }
                if hr == E_NOTFOUND || is_device_lost_hr(hr) {
                    return Err(AudioOutputError::NoDevice(format!(
                        "default render endpoint unavailable (0x{:08X})",
                        hr as u32
                    )));
                }
                return Err(AudioOutputError::InitFailed(format!(
                    "GetDefaultAudioEndpoint failed (0x{:08X})",
                    hr as u32
                )));
            }
            let device = unsafe { NonNull::new_unchecked(dev_raw) };

            let activate_client = |dev: NonNull<IMMDevice>| -> Result<NonNull<IAudioClient>, AudioOutputError> {
                let mut client_raw: *mut c_void = ptr::null_mut();
                let hr = unsafe {
                    ((*dev.as_ptr()).vtbl.as_ref().unwrap().activate)(
                        dev.as_ptr(),
                        &IID_I_AUDIO_CLIENT,
                        CLSCTX_ALL,
                        ptr::null_mut(),
                        &mut client_raw,
                    )
                };
                if !hr_succeeded(hr) || client_raw.is_null() {
                    if is_device_lost_hr(hr) || hr == E_NOTFOUND {
                        return Err(AudioOutputError::NoDevice(format!(
                            "IMMDevice::Activate(IAudioClient) failed (0x{:08X})",
                            hr as u32
                        )));
                    }
                    return Err(AudioOutputError::InitFailed(format!(
                        "IMMDevice::Activate(IAudioClient) failed (0x{:08X})",
                        hr as u32
                    )));
                }
                Ok(unsafe { NonNull::new_unchecked(client_raw.cast::<IAudioClient>()) })
            };

            let initial_client = match activate_client(device) {
                Ok(c) => c,
                Err(err) => {
                    unsafe {
                        ((*device.as_ptr()).vtbl.as_ref().unwrap().release)(device.as_ptr());
                        ((*enumerator.as_ptr()).vtbl.as_ref().unwrap().release)(
                            enumerator.as_ptr(),
                        );
                    }
                    return Err(err);
                }
            };

            // Query device native mix format to choose a clean sample rate.
            let mut mix_fmt_ptr: *mut WaveFormatEx = ptr::null_mut();
            let device_rate = {
                let hr = unsafe {
                    ((*initial_client.as_ptr()).vtbl.as_ref().unwrap().get_mix_format)(
                        initial_client.as_ptr(),
                        &mut mix_fmt_ptr,
                    )
                };
                let rate = if hr_succeeded(hr) && !mix_fmt_ptr.is_null() {
                    let sr = unsafe { ptr::read_unaligned(ptr::addr_of!((*mix_fmt_ptr).n_samples_per_sec)) };
                    unsafe { CoTaskMemFree(mix_fmt_ptr.cast()) };
                    sr
                } else {
                    0
                };
                if (8_000..=192_000).contains(&rate) {
                    rate
                } else {
                    preferred_sample_rate.clamp(8_000, 192_000)
                }
            };
            let target_rate = if (8_000..=192_000).contains(&preferred_sample_rate) {
                preferred_sample_rate
            } else {
                device_rate
            };

            // Try Float32 (event-driven -> polled) then Int16 (event-driven -> polled).
            let attempts: [(OutputSampleFormat, u32, u32, bool); 5] = [
                (
                    OutputSampleFormat::Float32,
                    target_rate,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    true,
                ),
                (
                    OutputSampleFormat::Float32,
                    device_rate,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    true,
                ),
                (
                    OutputSampleFormat::Int16,
                    target_rate,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    true,
                ),
                (
                    OutputSampleFormat::Float32,
                    device_rate,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    false,
                ),
                (
                    OutputSampleFormat::Int16,
                    device_rate,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    false,
                ),
            ];

            let mut negotiated: Option<(
                NonNull<IAudioClient>,
                OutputSampleFormat,
                u32,
                bool,
            )> = None;
            let mut reusable_client = Some(initial_client);
            let mut last_hr: Hresult = 0;

            for (fmt_kind, sr, flags, wants_event) in attempts {
                let client = match reusable_client.take() {
                    Some(c) => c,
                    None => match activate_client(device) {
                        Ok(c) => c,
                        Err(err) => {
                            unsafe {
                                ((*device.as_ptr()).vtbl.as_ref().unwrap().release)(
                                    device.as_ptr(),
                                );
                                ((*enumerator.as_ptr()).vtbl.as_ref().unwrap().release)(
                                    enumerator.as_ptr(),
                                );
                            }
                            return Err(err);
                        }
                    },
                };

                let hr = match fmt_kind {
                    OutputSampleFormat::Float32 => {
                        let wf = make_float32_stereo_format(sr);
                        unsafe {
                            ((*client.as_ptr()).vtbl.as_ref().unwrap().initialize)(
                                client.as_ptr(),
                                AUDCLNT_SHAREMODE_SHARED,
                                flags,
                                SHARED_BUFFER_DURATION_HNS,
                                0,
                                ptr::addr_of!(wf.format),
                                ptr::null(),
                            )
                        }
                    }
                    OutputSampleFormat::Int16 => {
                        let wf = make_int16_stereo_format(sr);
                        unsafe {
                            ((*client.as_ptr()).vtbl.as_ref().unwrap().initialize)(
                                client.as_ptr(),
                                AUDCLNT_SHAREMODE_SHARED,
                                flags,
                                SHARED_BUFFER_DURATION_HNS,
                                0,
                                ptr::addr_of!(wf),
                                ptr::null(),
                            )
                        }
                    }
                };
                last_hr = hr;
                if hr_succeeded(hr) {
                    negotiated = Some((client, fmt_kind, sr, wants_event));
                    break;
                }
                unsafe {
                    ((*client.as_ptr()).vtbl.as_ref().unwrap().release)(client.as_ptr());
                }
            }

            let Some((audio_client, negotiated_format, negotiated_rate, wants_event)) = negotiated
            else {
                unsafe {
                    ((*device.as_ptr()).vtbl.as_ref().unwrap().release)(device.as_ptr());
                    ((*enumerator.as_ptr()).vtbl.as_ref().unwrap().release)(enumerator.as_ptr());
                }
                return Err(AudioOutputError::InitFailed(format!(
                    "IAudioClient::Initialize failed for all Float32/Int16 formats (last HRESULT 0x{:08X})",
                    last_hr as u32
                )));
            };

            let event_handle = if wants_event {
                let h = unsafe { CreateEventW(ptr::null_mut(), 0, 0, ptr::null()) };
                let Some(nn) = NonNull::new(h) else {
                    unsafe {
                        ((*audio_client.as_ptr()).vtbl.as_ref().unwrap().release)(
                            audio_client.as_ptr(),
                        );
                        ((*device.as_ptr()).vtbl.as_ref().unwrap().release)(device.as_ptr());
                        ((*enumerator.as_ptr()).vtbl.as_ref().unwrap().release)(
                            enumerator.as_ptr(),
                        );
                    }
                    return Err(AudioOutputError::InitFailed(
                        "CreateEventW returned null".into(),
                    ));
                };
                let hr = unsafe {
                    ((*audio_client.as_ptr()).vtbl.as_ref().unwrap().set_event_handle)(
                        audio_client.as_ptr(),
                        nn.as_ptr(),
                    )
                };
                if !hr_succeeded(hr) {
                    unsafe {
                        CloseHandle(nn.as_ptr());
                        ((*audio_client.as_ptr()).vtbl.as_ref().unwrap().release)(
                            audio_client.as_ptr(),
                        );
                        ((*device.as_ptr()).vtbl.as_ref().unwrap().release)(device.as_ptr());
                        ((*enumerator.as_ptr()).vtbl.as_ref().unwrap().release)(
                            enumerator.as_ptr(),
                        );
                    }
                    return Err(AudioOutputError::InitFailed(format!(
                        "IAudioClient::SetEventHandle failed (0x{:08X})",
                        hr as u32
                    )));
                }
                Some(nn)
            } else {
                None
            };

            let mut buffer_frames: u32 = 0;
            let hr = unsafe {
                ((*audio_client.as_ptr()).vtbl.as_ref().unwrap().get_buffer_size)(
                    audio_client.as_ptr(),
                    &mut buffer_frames,
                )
            };
            if !hr_succeeded(hr) || buffer_frames == 0 {
                if let Some(ev) = event_handle {
                    unsafe { CloseHandle(ev.as_ptr()) };
                }
                unsafe {
                    ((*audio_client.as_ptr()).vtbl.as_ref().unwrap().release)(
                        audio_client.as_ptr(),
                    );
                    ((*device.as_ptr()).vtbl.as_ref().unwrap().release)(device.as_ptr());
                    ((*enumerator.as_ptr()).vtbl.as_ref().unwrap().release)(enumerator.as_ptr());
                }
                return Err(AudioOutputError::InitFailed(format!(
                    "IAudioClient::GetBufferSize failed (0x{:08X})",
                    hr as u32
                )));
            }

            let mut render_raw: *mut c_void = ptr::null_mut();
            let hr = unsafe {
                ((*audio_client.as_ptr()).vtbl.as_ref().unwrap().get_service)(
                    audio_client.as_ptr(),
                    &IID_I_AUDIO_RENDER_CLIENT,
                    &mut render_raw,
                )
            };
            if !hr_succeeded(hr) || render_raw.is_null() {
                if let Some(ev) = event_handle {
                    unsafe { CloseHandle(ev.as_ptr()) };
                }
                unsafe {
                    ((*audio_client.as_ptr()).vtbl.as_ref().unwrap().release)(
                        audio_client.as_ptr(),
                    );
                    ((*device.as_ptr()).vtbl.as_ref().unwrap().release)(device.as_ptr());
                    ((*enumerator.as_ptr()).vtbl.as_ref().unwrap().release)(enumerator.as_ptr());
                }
                return Err(AudioOutputError::InitFailed(format!(
                    "IAudioClient::GetService(IAudioRenderClient) failed (0x{:08X})",
                    hr as u32
                )));
            }
            let render_client =
                unsafe { NonNull::new_unchecked(render_raw.cast::<IAudioRenderClient>()) };

            let mut sink = Self {
                enumerator,
                device,
                audio_client,
                render_client,
                event_handle,
                config: AudioOutputConfig {
                    sample_rate: negotiated_rate,
                    channels: 2,
                    buffer_frames,
                    format: negotiated_format,
                },
                co_init_owned: com_guard.disarm(),
                owner_thread: std::thread::current().id(),
                started: false,
            };

            // Prime the endpoint buffer with silence before Start() per WASAPI best practices.
            let mut prime_ptr: *mut u8 = ptr::null_mut();
            let prime_frames = (buffer_frames / 3).max(1);
            let hr = unsafe {
                ((*sink.render_client.as_ptr()).vtbl.as_ref().unwrap().get_buffer)(
                    sink.render_client.as_ptr(),
                    prime_frames,
                    &mut prime_ptr,
                )
            };
            if hr_succeeded(hr) && !prime_ptr.is_null() {
                let bytes_per_frame = match sink.config.format {
                    OutputSampleFormat::Float32 => 8usize,
                    OutputSampleFormat::Int16 => 4usize,
                };
                unsafe {
                    ptr::write_bytes(prime_ptr, 0, (prime_frames as usize) * bytes_per_frame);
                    ((*sink.render_client.as_ptr()).vtbl.as_ref().unwrap().release_buffer)(
                        sink.render_client.as_ptr(),
                        prime_frames,
                        0,
                    );
                }
            }

            let hr = unsafe {
                ((*sink.audio_client.as_ptr()).vtbl.as_ref().unwrap().start)(
                    sink.audio_client.as_ptr(),
                )
            };
            if !hr_succeeded(hr) {
                if is_device_lost_hr(hr) {
                    return Err(AudioOutputError::DeviceLost { hresult: hr as u32 });
                }
                return Err(AudioOutputError::InitFailed(format!(
                    "IAudioClient::Start failed (0x{:08X})",
                    hr as u32
                )));
            }
            sink.started = true;
            Ok(sink)
        }
    }

    impl AudioOutputSink for WasapiOutputSink {
        fn backend_name(&self) -> &'static str {
            "wasapi-shared"
        }

        fn backend_kind(&self) -> OutputBackendKind {
            OutputBackendKind::WasapiShared
        }

        fn config(&self) -> AudioOutputConfig {
            self.config
        }

        fn wait_for_period(&mut self, timeout_ms: u32) {
            if let Some(ev) = self.event_handle {
                let _ = unsafe { WaitForSingleObject(ev.as_ptr(), timeout_ms.max(1)) };
            } else {
                std::thread::sleep(Duration::from_millis(u64::from(timeout_ms.clamp(1, 10))));
            }
        }

        fn available_frames(&mut self) -> Result<usize, AudioOutputError> {
            let mut padding: u32 = 0;
            let hr = unsafe {
                ((*self.audio_client.as_ptr())
                    .vtbl
                    .as_ref()
                    .unwrap()
                    .get_current_padding)(self.audio_client.as_ptr(), &mut padding)
            };
            if !hr_succeeded(hr) {
                if is_device_lost_hr(hr) {
                    return Err(AudioOutputError::DeviceLost { hresult: hr as u32 });
                }
                return Err(AudioOutputError::WriteFailed(format!(
                    "IAudioClient::GetCurrentPadding failed (0x{:08X})",
                    hr as u32
                )));
            }
            Ok(self.config.buffer_frames.saturating_sub(padding) as usize)
        }

        fn write_stereo_f32(
            &mut self,
            interleaved_stereo: &[f32],
        ) -> Result<usize, AudioOutputError> {
            let requested = interleaved_stereo.len() / 2;
            if requested == 0 {
                return Ok(0);
            }
            let avail = self.available_frames()?;
            let to_write = requested.min(avail);
            if to_write == 0 {
                return Ok(0);
            }

            let mut data_ptr: *mut u8 = ptr::null_mut();
            let hr = unsafe {
                ((*self.render_client.as_ptr())
                    .vtbl
                    .as_ref()
                    .unwrap()
                    .get_buffer)(
                    self.render_client.as_ptr(),
                    to_write as u32,
                    &mut data_ptr,
                )
            };
            if !hr_succeeded(hr) || data_ptr.is_null() {
                if is_device_lost_hr(hr) {
                    return Err(AudioOutputError::DeviceLost { hresult: hr as u32 });
                }
                return Err(AudioOutputError::WriteFailed(format!(
                    "IAudioRenderClient::GetBuffer failed (0x{:08X})",
                    hr as u32
                )));
            }

            let sample_count = to_write * 2;
            match self.config.format {
                OutputSampleFormat::Float32 => {
                    let dst = data_ptr.cast::<f32>();
                    for (i, &s) in interleaved_stereo[..sample_count].iter().enumerate() {
                        let clean = if s.is_finite() {
                            s.clamp(-1.0, 1.0)
                        } else {
                            0.0
                        };
                        unsafe { ptr::write_unaligned(dst.add(i), clean) };
                    }
                }
                OutputSampleFormat::Int16 => {
                    let dst = data_ptr.cast::<i16>();
                    for (i, &s) in interleaved_stereo[..sample_count].iter().enumerate() {
                        unsafe { ptr::write_unaligned(dst.add(i), f32_to_i16_sample(s)) };
                    }
                }
            }

            let hr = unsafe {
                ((*self.render_client.as_ptr())
                    .vtbl
                    .as_ref()
                    .unwrap()
                    .release_buffer)(self.render_client.as_ptr(), to_write as u32, 0)
            };
            if !hr_succeeded(hr) {
                if is_device_lost_hr(hr) {
                    return Err(AudioOutputError::DeviceLost { hresult: hr as u32 });
                }
                return Err(AudioOutputError::WriteFailed(format!(
                    "IAudioRenderClient::ReleaseBuffer failed (0x{:08X})",
                    hr as u32
                )));
            }
            Ok(to_write)
        }
    }

    impl Drop for WasapiOutputSink {
        fn drop(&mut self) {
            unsafe {
                if self.started {
                    let _ = ((*self.audio_client.as_ptr()).vtbl.as_ref().unwrap().stop)(
                        self.audio_client.as_ptr(),
                    );
                }
                let _ = ((*self.render_client.as_ptr()).vtbl.as_ref().unwrap().release)(
                    self.render_client.as_ptr(),
                );
                let _ = ((*self.audio_client.as_ptr()).vtbl.as_ref().unwrap().release)(
                    self.audio_client.as_ptr(),
                );
                let _ = ((*self.device.as_ptr()).vtbl.as_ref().unwrap().release)(
                    self.device.as_ptr(),
                );
                let _ = ((*self.enumerator.as_ptr()).vtbl.as_ref().unwrap().release)(
                    self.enumerator.as_ptr(),
                );
                if let Some(ev) = self.event_handle.take() {
                    let _ = CloseHandle(ev.as_ptr());
                }
                if self.co_init_owned && std::thread::current().id() == self.owner_thread {
                    CoUninitialize();
                }
            }
        }
    }
}
