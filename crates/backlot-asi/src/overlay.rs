//! Universal in-game Backlot overlay (HUD meters + interactive F9 settings & creator drawer).
//!
//! Architecture:
//! - Pure cross-platform [`OverlaySnapshot`] and [`OverlayController`] state/navigation model
//!   (fully unit-testable offline on macOS/Linux/Windows).
//! - On Windows (`#[cfg(target_os = "windows")]`), renders via a click-through, non-activating
//!   per-pixel-alpha layered overlay window (`UpdateLayeredWindow`) anchored to the foreground
//!   game window. Works identically over **Vulkan and DirectX 12** on AMD/NVIDIA/Intel GPUs
//!   with zero graphics-API hooking and zero game-specific offsets (100% GTA VI Day-1 portable).

use std::sync::{Arc, Mutex};

/// Interactive command queued by the overlay UI thread and drained by `LiveBootstrapSession`.
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayCommand {
    ActivateMenuItem { item_id_hash: u64, label: String },
    AdjustSlider { item_id_hash: u64, label: String, new_value: f32 },
    SelectChoice { item_id_hash: u64, label: String, selected: usize },
    HotReloadPacks,
    TriggerNativeDump,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OverlayItemKind {
    Toggle(bool),
    Slider { value: f32, min: f32, max: f32, step: f32 },
    Choice { selected: usize, options: Vec<String> },
    Action,
    ReadOnly(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct OverlayItemView {
    pub id_hash: u64,
    pub label: String,
    pub kind: OverlayItemKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OverlayTabView {
    pub id_hash: u64,
    pub title: String,
    pub items: Vec<OverlayItemView>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OverlayHudMeterView {
    pub label: String,
    pub value_norm: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OverlayProfilerView {
    pub plugin_id: String,
    pub call_count: u64,
    pub avg_us: f64,
    pub error_count: u64,
}

/// Read-only snapshot published from `LiveBootstrapSession` for the overlay thread to draw.
#[derive(Debug, Clone, Default)]
pub struct OverlaySnapshot {
    pub game_build: String,
    pub tick: u64,
    pub loaded_packs: usize,
    pub loaded_plugins: usize,
    pub quarantined_packs: usize,
    pub selftest_passed: bool,
    pub selftest_checks: usize,
    pub ipc_port: Option<u16>,
    pub tabs: Vec<OverlayTabView>,
    pub hud_meters: Vec<OverlayHudMeterView>,
    pub prompts: Vec<(String, String)>,
    pub profiler: Vec<OverlayProfilerView>,
}

/// Shared synchronization state between the runtime tick loop and the overlay UI thread.
#[derive(Debug, Default)]
pub struct OverlaySharedState {
    pub snapshot: OverlaySnapshot,
    pub pending_commands: Vec<OverlayCommand>,
    pub toast_message: Option<String>,
    pub toast_expires_tick: u64,
}

impl OverlaySharedState {
    pub fn set_toast(&mut self, msg: impl Into<String>, current_tick: u64) {
        self.toast_message = Some(msg.into());
        // ~3.5 seconds at 20 Hz tick cadence.
        self.toast_expires_tick = current_tick.saturating_add(70);
    }

    pub fn active_toast(&self) -> Option<&str> {
        let msg = self.toast_message.as_deref()?;
        if self.snapshot.tick <= self.toast_expires_tick {
            Some(msg)
        } else {
            None
        }
    }
}

/// Navigation action fed into [`OverlayController::handle_input`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayInput {
    ToggleDrawer,
    ToggleHud,
    CloseDrawer,
    NextTab,
    PrevTab,
    Up,
    Down,
    Left,
    Right,
    Activate,
    HotReload,
}

/// Deterministic, headless-testable state machine controlling drawer/HUD visibility and cursor nav.
#[derive(Debug, Clone)]
pub struct OverlayController {
    pub hud_visible: bool,
    pub drawer_open: bool,
    pub selected_tab: usize,
    pub selected_item: usize,
    pub hovered_item: Option<usize>,
    pub dragging_slider_item: Option<usize>,
}

impl Default for OverlayController {
    fn default() -> Self {
        Self {
            hud_visible: true,
            drawer_open: false,
            selected_tab: 0,
            selected_item: 0,
            hovered_item: None,
            dragging_slider_item: None,
        }
    }
}

/// Shared layout geometry constants so hit-testing and rendering stay 100% in sync.
pub const DRAWER_X: usize = 24;
pub const DRAWER_Y: usize = 24;
pub const DRAWER_MAX_W: usize = 430;
pub const DRAWER_MAX_H: usize = 450;
pub const DRAWER_TAB_Y_REL: usize = 40;
pub const DRAWER_TAB_H: usize = 28;
pub const DRAWER_LIST_Y_REL: usize = 78;
pub const DRAWER_PLUGIN_ROW_H: usize = 38;
pub const DRAWER_RUNTIME_ROW_H: usize = 34;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawerHit {
    Outside,
    CloseButton,
    Tab(usize),
    Item(usize),
    SliderTrack { idx: usize, norm_pct_x100: u32 },
    Inside,
}

impl OverlayController {
    /// Deterministic hit-test of client coordinates `(mx, my)` against the open drawer layout.
    pub fn hit_test_drawer(
        &self,
        snap: &OverlaySnapshot,
        canvas_w: usize,
        canvas_h: usize,
        mx: i32,
        my: i32,
    ) -> DrawerHit {
        if !self.drawer_open || mx < 0 || my < 0 {
            return DrawerHit::Outside;
        }
        let mx = mx as usize;
        let my = my as usize;
        let w = DRAWER_MAX_W.min(canvas_w.saturating_sub(40));
        let h = DRAWER_MAX_H.min(canvas_h.saturating_sub(40));
        let x = DRAWER_X;
        let y = DRAWER_Y;
        if mx < x || mx >= x + w || my < y || my >= y + h {
            return DrawerHit::Outside;
        }

        // Top-right [X] close button in header
        let close_x = x + w.saturating_sub(34);
        if mx >= close_x && mx < x + w.saturating_sub(6) && my >= y + 6 && my < y + 34 {
            return DrawerHit::CloseButton;
        }

        // Tab strip
        let tab_y = y + DRAWER_TAB_Y_REL;
        if my >= tab_y && my < tab_y + DRAWER_TAB_H {
            let total_tabs = Self::total_tabs(snap).max(1);
            let tab_w = (w.saturating_sub(16)) / total_tabs;
            if mx >= x + 8 && tab_w > 0 {
                let idx = (mx - (x + 8)) / tab_w;
                if idx < total_tabs {
                    return DrawerHit::Tab(idx);
                }
            }
            return DrawerHit::Inside;
        }

        // Item list rows
        let list_y = y + DRAWER_LIST_Y_REL;
        if my >= list_y && my < y + h.saturating_sub(32) && mx >= x + 10 && mx < x + w - 10 {
            let row_h = if self.is_runtime_tab(snap) {
                DRAWER_RUNTIME_ROW_H
            } else {
                DRAWER_PLUGIN_ROW_H
            };
            let idx = (my - list_y) / row_h;
            let count = self.current_item_count(snap);
            if idx < count {
                if !self.is_runtime_tab(snap) {
                    if let Some(item) = snap
                        .tabs
                        .get(self.selected_tab)
                        .and_then(|t| t.items.get(idx))
                    {
                        if matches!(item.kind, OverlayItemKind::Slider { .. }) {
                            let bar_x = x + w.saturating_sub(176);
                            let bar_w = 108usize;
                            if mx >= bar_x && mx <= bar_x + bar_w {
                                let rel = mx.saturating_sub(bar_x).min(bar_w);
                                let norm = ((rel as f32 / bar_w as f32) * 10_000.0).round() as u32;
                                return DrawerHit::SliderTrack {
                                    idx,
                                    norm_pct_x100: norm.min(10_000),
                                };
                            }
                        }
                    }
                }
                return DrawerHit::Item(idx);
            }
        }

        DrawerHit::Inside
    }

    /// Handle a mouse click at `(mx, my)` on the overlay window.
    pub fn handle_mouse_down(
        &mut self,
        snap: &OverlaySnapshot,
        canvas_w: usize,
        canvas_h: usize,
        mx: i32,
        my: i32,
    ) -> Option<OverlayCommand> {
        self.clamp_selection(snap);
        match self.hit_test_drawer(snap, canvas_w, canvas_h, mx, my) {
            DrawerHit::Outside | DrawerHit::CloseButton => {
                self.drawer_open = false;
                self.dragging_slider_item = None;
                None
            }
            DrawerHit::Tab(idx) => {
                self.selected_tab = idx;
                self.selected_item = 0;
                self.dragging_slider_item = None;
                None
            }
            DrawerHit::SliderTrack { idx, norm_pct_x100 } => {
                self.selected_item = idx;
                self.dragging_slider_item = Some(idx);
                self.slider_command_from_norm(snap, idx, norm_pct_x100 as f32 / 10_000.0)
            }
            DrawerHit::Item(idx) => {
                self.selected_item = idx;
                self.dragging_slider_item = None;
                self.handle_input(OverlayInput::Activate, snap)
            }
            DrawerHit::Inside => {
                self.dragging_slider_item = None;
                None
            }
        }
    }

    /// Handle mouse hover / active slider dragging at `(mx, my)`.
    pub fn handle_mouse_move(
        &mut self,
        snap: &OverlaySnapshot,
        canvas_w: usize,
        canvas_h: usize,
        mx: i32,
        my: i32,
        left_down: bool,
    ) -> Option<OverlayCommand> {
        if !self.drawer_open {
            self.hovered_item = None;
            self.dragging_slider_item = None;
            return None;
        }
        if left_down {
            if let Some(idx) = self.dragging_slider_item {
                let w = DRAWER_MAX_W.min(canvas_w.saturating_sub(40));
                let bar_x = (DRAWER_X + w.saturating_sub(176)) as i32;
                let bar_w = 108i32;
                let norm = ((mx - bar_x) as f32 / bar_w as f32).clamp(0.0, 1.0);
                return self.slider_command_from_norm(snap, idx, norm);
            }
        } else {
            self.dragging_slider_item = None;
        }
        self.hovered_item = match self.hit_test_drawer(snap, canvas_w, canvas_h, mx, my) {
            DrawerHit::Item(idx) | DrawerHit::SliderTrack { idx, .. } => Some(idx),
            _ => None,
        };
        None
    }

    fn slider_command_from_norm(
        &self,
        snap: &OverlaySnapshot,
        idx: usize,
        norm: f32,
    ) -> Option<OverlayCommand> {
        let item = snap
            .tabs
            .get(self.selected_tab)
            .and_then(|t| t.items.get(idx))?;
        match &item.kind {
            OverlayItemKind::Slider { min, max, step, .. } => {
                let raw = min + norm.clamp(0.0, 1.0) * (max - min);
                let snapped = if *step > 0.0 {
                    (((raw - min) / step).round() * step + min).clamp(*min, *max)
                } else {
                    raw.clamp(*min, *max)
                };
                Some(OverlayCommand::AdjustSlider {
                    item_id_hash: item.id_hash,
                    label: item.label.clone(),
                    new_value: snapped,
                })
            }
            _ => None,
        }
    }

    /// Total tabs including the built-in trailing `Runtime` diagnostics tab.
    pub fn total_tabs(snap: &OverlaySnapshot) -> usize {
        snap.tabs.len() + 1
    }

    pub fn is_runtime_tab(&self, snap: &OverlaySnapshot) -> bool {
        self.selected_tab >= snap.tabs.len()
    }

    pub fn current_item_count(&self, snap: &OverlaySnapshot) -> usize {
        if self.is_runtime_tab(snap) {
            2 // 0: Hot-Reload Packs, 1: Dump Live Natives
        } else {
            snap.tabs
                .get(self.selected_tab)
                .map(|t| t.items.len())
                .unwrap_or(0)
        }
    }

    pub fn clamp_selection(&mut self, snap: &OverlaySnapshot) {
        let tabs = Self::total_tabs(snap).max(1);
        if self.selected_tab >= tabs {
            self.selected_tab = tabs - 1;
        }
        let items = self.current_item_count(snap);
        if items == 0 {
            self.selected_item = 0;
        } else if self.selected_item >= items {
            self.selected_item = items - 1;
        }
    }

    /// Apply a user navigation input and optionally emit an [`OverlayCommand`] for the runtime.
    pub fn handle_input(
        &mut self,
        input: OverlayInput,
        snap: &OverlaySnapshot,
    ) -> Option<OverlayCommand> {
        self.clamp_selection(snap);
        match input {
            OverlayInput::ToggleDrawer => {
                self.drawer_open = !self.drawer_open;
                None
            }
            OverlayInput::ToggleHud => {
                self.hud_visible = !self.hud_visible;
                None
            }
            OverlayInput::CloseDrawer => {
                self.drawer_open = false;
                None
            }
            OverlayInput::HotReload => Some(OverlayCommand::HotReloadPacks),
            OverlayInput::NextTab if self.drawer_open => {
                let total = Self::total_tabs(snap).max(1);
                self.selected_tab = (self.selected_tab + 1) % total;
                self.selected_item = 0;
                None
            }
            OverlayInput::PrevTab if self.drawer_open => {
                let total = Self::total_tabs(snap).max(1);
                self.selected_tab = if self.selected_tab == 0 {
                    total - 1
                } else {
                    self.selected_tab - 1
                };
                self.selected_item = 0;
                None
            }
            OverlayInput::Up if self.drawer_open => {
                let count = self.current_item_count(snap);
                if count > 0 {
                    self.selected_item = if self.selected_item == 0 {
                        count - 1
                    } else {
                        self.selected_item - 1
                    };
                }
                None
            }
            OverlayInput::Down if self.drawer_open => {
                let count = self.current_item_count(snap);
                if count > 0 {
                    self.selected_item = (self.selected_item + 1) % count;
                }
                None
            }
            OverlayInput::Left | OverlayInput::Right if self.drawer_open => {
                let delta: f32 = if input == OverlayInput::Right { 1.0 } else { -1.0 };
                if self.is_runtime_tab(snap) {
                    return None;
                }
                let item = snap
                    .tabs
                    .get(self.selected_tab)
                    .and_then(|t| t.items.get(self.selected_item))?;
                match &item.kind {
                    OverlayItemKind::Toggle(_) => Some(OverlayCommand::ActivateMenuItem {
                        item_id_hash: item.id_hash,
                        label: item.label.clone(),
                    }),
                    OverlayItemKind::Slider {
                        value,
                        min,
                        max,
                        step,
                    } => {
                        let st = if *step > 0.0 { *step } else { (*max - *min) / 20.0 };
                        let next = (value + delta * st).clamp(*min, *max);
                        Some(OverlayCommand::AdjustSlider {
                            item_id_hash: item.id_hash,
                            label: item.label.clone(),
                            new_value: next,
                        })
                    }
                    OverlayItemKind::Choice { selected, options } if !options.is_empty() => {
                        let next = if delta > 0.0 {
                            (*selected + 1) % options.len()
                        } else if *selected == 0 {
                            options.len() - 1
                        } else {
                            *selected - 1
                        };
                        Some(OverlayCommand::SelectChoice {
                            item_id_hash: item.id_hash,
                            label: item.label.clone(),
                            selected: next,
                        })
                    }
                    _ => None,
                }
            }
            OverlayInput::Activate if self.drawer_open => {
                if self.is_runtime_tab(snap) {
                    return match self.selected_item {
                        0 => Some(OverlayCommand::HotReloadPacks),
                        1 => Some(OverlayCommand::TriggerNativeDump),
                        _ => None,
                    };
                }
                let item = snap
                    .tabs
                    .get(self.selected_tab)
                    .and_then(|t| t.items.get(self.selected_item))?;
                match &item.kind {
                    OverlayItemKind::Toggle(_) | OverlayItemKind::Action => {
                        Some(OverlayCommand::ActivateMenuItem {
                            item_id_hash: item.id_hash,
                            label: item.label.clone(),
                        })
                    }
                    OverlayItemKind::Choice { selected, options } if !options.is_empty() => {
                        Some(OverlayCommand::SelectChoice {
                            item_id_hash: item.id_hash,
                            label: item.label.clone(),
                            selected: (*selected + 1) % options.len(),
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// Handle to the running overlay host (active on Windows, no-op on non-Windows dev hosts).
#[derive(Debug)]
pub struct OverlayHost {
    shared: Arc<Mutex<OverlaySharedState>>,
    #[cfg(target_os = "windows")]
    inner: Option<win32::Win32OverlayThread>,
}

impl OverlayHost {
    pub fn start(shared: Arc<Mutex<OverlaySharedState>>) -> Self {
        #[cfg(target_os = "windows")]
        {
            let inner = Some(win32::Win32OverlayThread::spawn(Arc::clone(&shared)));
            Self { shared, inner }
        }
        #[cfg(not(target_os = "windows"))]
        {
            Self { shared }
        }
    }

    pub fn shared(&self) -> &Arc<Mutex<OverlaySharedState>> {
        &self.shared
    }

    pub fn stop(&mut self) {
        #[cfg(target_os = "windows")]
        if let Some(mut inner) = self.inner.take() {
            inner.stop();
        }
    }
}

impl Drop for OverlayHost {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(target_os = "windows")]
mod win32 {
    #![allow(unsafe_code)]

    use core::ffi::c_void;
    use std::{
        ffi::OsStr,
        os::windows::ffi::OsStrExt,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Mutex,
        },
        thread::{self, JoinHandle},
        time::Duration,
    };

    use super::{
        OverlayController, OverlayInput, OverlayItemKind, OverlaySharedState, OverlaySnapshot,
    };

    type Hwnd = *mut c_void;
    type Hdc = *mut c_void;
    type Hbitmap = *mut c_void;
    type Hfont = *mut c_void;
    type Hgdiobj = *mut c_void;
    type Hinstance = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Size {
        cx: i32,
        cy: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct BlendFunction {
        blend_op: u8,
        blend_flags: u8,
        source_constant_alpha: u8,
        alpha_format: u8,
    }

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: Hinstance,
        h_icon: *mut c_void,
        h_cursor: *mut c_void,
        hbr_background: *mut c_void,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: *mut c_void,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Msg {
        hwnd: Hwnd,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt: Point,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 1],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> Hinstance;
        fn GetCurrentProcessId() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(lpwcx: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: Hwnd,
            h_menu: *mut c_void,
            h_instance: Hinstance,
            lp_param: *mut c_void,
        ) -> Hwnd;
        fn DestroyWindow(hwnd: Hwnd) -> i32;
        fn DefWindowProcW(hwnd: Hwnd, msg: u32, w_param: usize, l_param: isize) -> isize;
        fn PeekMessageW(
            lp_msg: *mut Msg,
            hwnd: Hwnd,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        fn TranslateMessage(lp_msg: *const Msg) -> i32;
        fn DispatchMessageW(lp_msg: *const Msg) -> isize;
        fn ShowWindow(hwnd: Hwnd, n_cmd_show: i32) -> i32;
        fn SetWindowPos(
            hwnd: Hwnd,
            hwnd_insert_after: Hwnd,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> i32;
        fn SetWindowLongPtrW(hwnd: Hwnd, n_index: i32, dw_new_long: isize) -> isize;
        fn SetForegroundWindow(hwnd: Hwnd) -> i32;
        fn ClipCursor(lp_rect: *const Rect) -> i32;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
        fn ScreenToClient(hwnd: Hwnd, lp_point: *mut Point) -> i32;
        fn LoadCursorW(h_instance: Hinstance, lp_cursor_name: *const u16) -> *mut c_void;
        fn SetCursor(h_cursor: *mut c_void) -> *mut c_void;
        fn UpdateLayeredWindow(
            hwnd: Hwnd,
            hdc_dst: Hdc,
            ppt_dst: *const Point,
            psize: *const Size,
            hdc_src: Hdc,
            ppt_src: *const Point,
            cr_key: u32,
            pblend: *const BlendFunction,
            dw_flags: u32,
        ) -> i32;
        fn GetForegroundWindow() -> Hwnd;
        fn GetWindowThreadProcessId(hwnd: Hwnd, lpdw_process_id: *mut u32) -> u32;
        fn GetWindowRect(hwnd: Hwnd, lp_rect: *mut Rect) -> i32;
        fn GetAsyncKeyState(v_key: i32) -> i16;
        fn DrawTextW(
            hdc: Hdc,
            lpch_text: *const u16,
            cch_text: i32,
            lprc: *mut Rect,
            format: u32,
        ) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
        fn DeleteDC(hdc: Hdc) -> i32;
        fn CreateDIBSection(
            hdc: Hdc,
            pbmi: *const BitmapInfo,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> Hbitmap;
        fn SelectObject(hdc: Hdc, h: Hgdiobj) -> Hgdiobj;
        fn DeleteObject(ho: Hgdiobj) -> i32;
        fn CreateFontW(
            c_height: i32,
            c_width: i32,
            c_escapement: i32,
            c_orientation: i32,
            c_weight: i32,
            b_italic: u32,
            b_underline: u32,
            b_strike_out: u32,
            i_char_set: u32,
            i_out_precision: u32,
            i_clip_precision: u32,
            i_quality: u32,
            i_pitch_and_family: u32,
            psz_face_name: *const u16,
        ) -> Hfont;
        fn SetTextColor(hdc: Hdc, color: u32) -> u32;
        fn SetBkMode(hdc: Hdc, mode: i32) -> i32;
    }

    const WS_POPUP: u32 = 0x8000_0000;
    const WS_EX_TOPMOST: u32 = 0x0000_0008;
    const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
    const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
    const WS_EX_LAYERED: u32 = 0x0008_0000;
    const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
    const GWL_EXSTYLE: i32 = -20;
    const WM_SETCURSOR: u32 = 0x0020;
    const IDC_ARROW: *const u16 = 32512usize as *const u16;
    const VK_LBUTTON: i32 = 0x01;
    const SWP_FRAMECHANGED: u32 = 0x0020;
    const PM_REMOVE: u32 = 0x0001;
    const SW_HIDE: i32 = 0;
    const SW_SHOWNOACTIVATE: i32 = 4;
    const HWND_TOPMOST: Hwnd = (-1isize) as Hwnd;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const ULW_ALPHA: u32 = 0x0000_0002;
    const AC_SRC_OVER: u8 = 0x00;
    const AC_SRC_ALPHA: u8 = 0x01;
    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;
    const TRANSPARENT_BK: i32 = 1;
    const ANTIALIASED_QUALITY: u32 = 4;
    const DT_LEFT: u32 = 0x0000;
    const DT_RIGHT: u32 = 0x0002;
    const DT_SINGLELINE: u32 = 0x0020;
    const DT_VCENTER: u32 = 0x0004;
    const DT_NOPREFIX: u32 = 0x0800;
    const DT_END_ELLIPSIS: u32 = 0x8000;

    // Virtual key codes
    const VK_TAB: i32 = 0x09;
    const VK_RETURN: i32 = 0x0D;
    const VK_ESCAPE: i32 = 0x1B;
    const VK_LEFT: i32 = 0x25;
    const VK_UP: i32 = 0x26;
    const VK_RIGHT: i32 = 0x27;
    const VK_DOWN: i32 = 0x28;
    const VK_F5: i32 = 0x74;
    const VK_F9: i32 = 0x78;
    const VK_F10: i32 = 0x79;

    fn wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(core::iter::once(0)).collect()
    }

    unsafe extern "system" fn overlay_wnd_proc(
        hwnd: Hwnd,
        msg: u32,
        w_param: usize,
        l_param: isize,
    ) -> isize {
        if msg == WM_SETCURSOR {
            let arrow = LoadCursorW(core::ptr::null_mut(), IDC_ARROW);
            if !arrow.is_null() {
                let _ = SetCursor(arrow);
                return 1;
            }
        }
        DefWindowProcW(hwnd, msg, w_param, l_param)
    }

    #[derive(Debug)]
    pub struct Win32OverlayThread {
        shutdown: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl Win32OverlayThread {
        pub fn spawn(shared: Arc<Mutex<OverlaySharedState>>) -> Self {
            let shutdown = Arc::new(AtomicBool::new(false));
            let sh = Arc::clone(&shutdown);
            let handle = thread::Builder::new()
                .name("backlot-overlay".into())
                .spawn(move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        run_overlay_loop(shared, sh);
                    }));
                })
                .ok();
            Self { shutdown, handle }
        }

        pub fn stop(&mut self) {
            self.shutdown.store(true, Ordering::Release);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    struct DibSurface {
        dc: Hdc,
        bmp: Hbitmap,
        old_obj: Hgdiobj,
        bits: *mut u32,
        width: usize,
        height: usize,
    }

    impl DibSurface {
        unsafe fn new(width: usize, height: usize) -> Option<Self> {
            let dc = CreateCompatibleDC(core::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let bmi = BitmapInfo {
                bmi_header: BitmapInfoHeader {
                    bi_size: core::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: width as i32,
                    bi_height: -(height as i32), // top-down DIB
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    ..BitmapInfoHeader::default()
                },
                bmi_colors: [0],
            };
            let mut bits: *mut c_void = core::ptr::null_mut();
            let bmp = CreateDIBSection(
                dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                core::ptr::null_mut(),
                0,
            );
            if bmp.is_null() || bits.is_null() {
                let _ = DeleteDC(dc);
                return None;
            }
            let old_obj = SelectObject(dc, bmp);
            Some(Self {
                dc,
                bmp,
                old_obj,
                bits: bits.cast::<u32>(),
                width,
                height,
            })
        }

        fn pixels_mut(&mut self) -> &mut [u32] {
            unsafe { core::slice::from_raw_parts_mut(self.bits, self.width * self.height) }
        }

        fn pixels(&self) -> &[u32] {
            unsafe { core::slice::from_raw_parts(self.bits, self.width * self.height) }
        }

        fn clear(&mut self) {
            self.pixels_mut().fill(0);
        }

        #[allow(clippy::too_many_arguments)]
        fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, r: u8, g: u8, b: u8, a: u8) {
            let x_end = (x + w).min(self.width);
            let y_end = (y + h).min(self.height);
            let a_u = u32::from(a);
            let inv_a = 255 - a_u;
            let pr = (u32::from(r) * a_u + 127) / 255;
            let pg = (u32::from(g) * a_u + 127) / 255;
            let pb = (u32::from(b) * a_u + 127) / 255;
            let stride = self.width;
            let px = self.pixels_mut();
            for row in y..y_end {
                let base = row * stride;
                for col in x..x_end {
                    let dst = px[base + col];
                    let da = (dst >> 24) & 0xFF;
                    let dr = (dst >> 16) & 0xFF;
                    let dg = (dst >> 8) & 0xFF;
                    let db = dst & 0xFF;
                    let out_a = (a_u + (da * inv_a + 127) / 255).min(255);
                    let out_r = (pr + (dr * inv_a + 127) / 255).min(255);
                    let out_g = (pg + (dg * inv_a + 127) / 255).min(255);
                    let out_b = (pb + (db * inv_a + 127) / 255).min(255);
                    px[base + col] = (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b;
                }
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn stroke_rect(
            &mut self,
            x: usize,
            y: usize,
            w: usize,
            h: usize,
            r: u8,
            g: u8,
            b: u8,
            a: u8,
        ) {
            if w < 2 || h < 2 {
                return;
            }
            self.fill_rect(x, y, w, 1, r, g, b, a);
            self.fill_rect(x, y + h - 1, w, 1, r, g, b, a);
            self.fill_rect(x, y + 1, 1, h - 2, r, g, b, a);
            self.fill_rect(x + w - 1, y + 1, 1, h - 2, r, g, b, a);
        }

        #[allow(clippy::too_many_arguments)]
        unsafe fn draw_text(
            &mut self,
            scratch: &mut DibSurface,
            font: Hfont,
            text: &str,
            x: usize,
            y: usize,
            w: usize,
            h: usize,
            r: u8,
            g: u8,
            b: u8,
            right_align: bool,
        ) {
            let sw = w.min(scratch.width);
            let sh = h.min(scratch.height);
            if sw == 0 || sh == 0 || x >= self.width || y >= self.height {
                return;
            }
            // Clear only the scratch region we need.
            let s_stride = scratch.width;
            let s_px = scratch.pixels_mut();
            for row in 0..sh {
                let row_start = row * s_stride;
                s_px[row_start..row_start + sw].fill(0);
            }

            let prev_font = SelectObject(scratch.dc, font);
            let _ = SetBkMode(scratch.dc, TRANSPARENT_BK);
            let _ = SetTextColor(scratch.dc, 0x00FF_FFFF); // pure white coverage mask
            let wide = wide_null(text);
            let mut rc = Rect {
                left: 0,
                top: 0,
                right: sw as i32,
                bottom: sh as i32,
            };
            let align = if right_align { DT_RIGHT } else { DT_LEFT };
            let _ = DrawTextW(
                scratch.dc,
                wide.as_ptr(),
                (wide.len().saturating_sub(1)) as i32,
                &mut rc,
                align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            let _ = SelectObject(scratch.dc, prev_font);

            let dst_w = sw.min(self.width - x);
            let dst_h = sh.min(self.height - y);
            let d_stride = self.width;
            let src = scratch.pixels();
            let dst = self.pixels_mut();
            for row in 0..dst_h {
                let s_row = row * s_stride;
                let d_row = (y + row) * d_stride + x;
                for col in 0..dst_w {
                    let cov = src[s_row + col] & 0xFF;
                    if cov == 0 {
                        continue;
                    }
                    let inv = 255 - cov;
                    let pr = (u32::from(r) * cov + 127) / 255;
                    let pg = (u32::from(g) * cov + 127) / 255;
                    let pb = (u32::from(b) * cov + 127) / 255;
                    let dp = dst[d_row + col];
                    let da = (dp >> 24) & 0xFF;
                    let dr = (dp >> 16) & 0xFF;
                    let dg = (dp >> 8) & 0xFF;
                    let db = dp & 0xFF;
                    let out_a = (cov + (da * inv + 127) / 255).min(255);
                    let out_r = (pr + (dr * inv + 127) / 255).min(255);
                    let out_g = (pg + (dg * inv + 127) / 255).min(255);
                    let out_b = (pb + (db * inv + 127) / 255).min(255);
                    dst[d_row + col] = (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b;
                }
            }
        }
    }

    impl Drop for DibSurface {
        fn drop(&mut self) {
            unsafe {
                let _ = SelectObject(self.dc, self.old_obj);
                let _ = DeleteObject(self.bmp);
                let _ = DeleteDC(self.dc);
            }
        }
    }

    struct KeyEdgeState {
        prev: [bool; 11],
    }

    impl KeyEdgeState {
        const KEYS: [(i32, OverlayInput); 11] = [
            (VK_F9, OverlayInput::ToggleDrawer),
            (VK_F10, OverlayInput::ToggleHud),
            (VK_ESCAPE, OverlayInput::CloseDrawer),
            (VK_TAB, OverlayInput::NextTab),
            (VK_UP, OverlayInput::Up),
            (VK_DOWN, OverlayInput::Down),
            (VK_LEFT, OverlayInput::Left),
            (VK_RIGHT, OverlayInput::Right),
            (VK_RETURN, OverlayInput::Activate),
            (VK_F5, OverlayInput::HotReload),
            (0x08, OverlayInput::CloseDrawer), // VK_BACK
        ];

        fn new() -> Self {
            Self { prev: [false; 11] }
        }

        fn poll(&mut self) -> Vec<OverlayInput> {
            let mut out = Vec::new();
            for (i, &(vk, inp)) in Self::KEYS.iter().enumerate() {
                let down = (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0;
                if down && !self.prev[i] {
                    out.push(inp);
                }
                self.prev[i] = down;
            }
            out
        }
    }

    unsafe fn create_font(height: i32, weight: i32) -> Hfont {
        let face = wide_null("Segoe UI");
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            0,
            0,
            0,
            ANTIALIASED_QUALITY,
            0,
            face.as_ptr(),
        )
    }

    fn run_overlay_loop(shared: Arc<Mutex<OverlaySharedState>>, shutdown: Arc<AtomicBool>) {
        unsafe {
            let hinst = GetModuleHandleW(core::ptr::null());
            let class_name = wide_null("BacklotOverlayClass_v1");
            let wc = WndClassExW {
                cb_size: core::mem::size_of::<WndClassExW>() as u32,
                style: 0,
                lpfn_wnd_proc: overlay_wnd_proc,
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: hinst,
                h_icon: core::ptr::null_mut(),
                h_cursor: core::ptr::null_mut(),
                hbr_background: core::ptr::null_mut(),
                lpsz_menu_name: core::ptr::null(),
                lpsz_class_name: class_name.as_ptr(),
                h_icon_sm: core::ptr::null_mut(),
            };
            let _ = RegisterClassExW(&wc);

            let title = wide_null("Backlot Overlay");
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                800,
                600,
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                hinst,
                core::ptr::null_mut(),
            );
            if hwnd.is_null() {
                return;
            }

            let font_title = create_font(16, 700);
            let font_body = create_font(14, 500);
            let font_small = create_font(12, 400);
            let Some(mut scratch) = DibSurface::new(512, 48) else {
                let _ = DestroyWindow(hwnd);
                return;
            };

            let mut canvas: Option<DibSurface> = None;
            let mut ctrl = OverlayController::default();
            let mut keys = KeyEdgeState::new();
            let mut is_shown = false;
            let mut interactive_mode = false;
            let mut prev_lbtn = false;
            let mut last_game_hwnd: Hwnd = core::ptr::null_mut();
            let self_pid = GetCurrentProcessId();

            let ex_passthrough = (WS_EX_TOPMOST
                | WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE) as isize;
            let ex_interactive = (WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW) as isize;

            while !shutdown.load(Ordering::Acquire) {
                let mut msg = Msg::default();
                while PeekMessageW(&mut msg, core::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                }

                let fg = GetForegroundWindow();
                let mut fg_pid = 0u32;
                if !fg.is_null() {
                    let _ = GetWindowThreadProcessId(fg, &mut fg_pid);
                }
                if fg_pid == self_pid && fg != hwnd {
                    last_game_hwnd = fg;
                }
                let game_active = fg_pid == self_pid;

                if !game_active {
                    if interactive_mode {
                        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_passthrough);
                        let _ = SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED,
                        );
                        interactive_mode = false;
                        ctrl.drawer_open = false;
                        ctrl.dragging_slider_item = None;
                    }
                    if is_shown {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        is_shown = false;
                    }
                    prev_lbtn = false;
                    thread::sleep(Duration::from_millis(80));
                    continue;
                }

                let target_win = if !last_game_hwnd.is_null() {
                    last_game_hwnd
                } else {
                    fg
                };
                let mut game_rect = Rect::default();
                if GetWindowRect(target_win, &mut game_rect) == 0 {
                    thread::sleep(Duration::from_millis(80));
                    continue;
                }
                let w = (game_rect.right - game_rect.left).clamp(320, 3840) as usize;
                let h = (game_rect.bottom - game_rect.top).clamp(240, 2160) as usize;

                // Snapshot runtime state and process edge-triggered hotkeys + mouse events.
                let (snap, toast) = {
                    let guard = shared.lock().unwrap_or_else(|p| p.into_inner());
                    (
                        guard.snapshot.clone(),
                        guard.active_toast().map(str::to_string),
                    )
                };
                let mut cmds = Vec::new();
                for ev in keys.poll() {
                    if let Some(cmd) = ctrl.handle_input(ev, &snap) {
                        cmds.push(cmd);
                    }
                }

                // Switch overlay between click-through HUD and mouse-interactive F9 drawer mode.
                if ctrl.drawer_open && !interactive_mode {
                    let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_interactive);
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        game_rect.left,
                        game_rect.top,
                        w as i32,
                        h as i32,
                        SWP_FRAMECHANGED,
                    );
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    let _ = ClipCursor(core::ptr::null());
                    let _ = SetForegroundWindow(hwnd);
                    is_shown = true;
                    interactive_mode = true;
                    prev_lbtn = (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) != 0;
                } else if !ctrl.drawer_open && interactive_mode {
                    let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_passthrough);
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED,
                    );
                    interactive_mode = false;
                    ctrl.hovered_item = None;
                    ctrl.dragging_slider_item = None;
                    if !last_game_hwnd.is_null() {
                        let _ = SetForegroundWindow(last_game_hwnd);
                    }
                }

                if interactive_mode {
                    let _ = ClipCursor(core::ptr::null());
                    let mut pt = Point::default();
                    if GetCursorPos(&mut pt) != 0 && ScreenToClient(hwnd, &mut pt) != 0 {
                        let lbtn = (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) != 0;
                        if lbtn && !prev_lbtn {
                            if let Some(cmd) = ctrl.handle_mouse_down(&snap, w, h, pt.x, pt.y) {
                                cmds.push(cmd);
                            }
                        } else if let Some(cmd) =
                            ctrl.handle_mouse_move(&snap, w, h, pt.x, pt.y, lbtn)
                        {
                            cmds.push(cmd);
                        }
                        prev_lbtn = lbtn;

                        // If clicking [X] or outside closed the drawer, return focus immediately.
                        if !ctrl.drawer_open {
                            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_passthrough);
                            let _ = SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                0,
                                0,
                                0,
                                0,
                                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED,
                            );
                            interactive_mode = false;
                            if !last_game_hwnd.is_null() {
                                let _ = SetForegroundWindow(last_game_hwnd);
                            }
                        }
                    }
                }

                if !cmds.is_empty() {
                    let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
                    guard.pending_commands.extend(cmds);
                }

                if !ctrl.hud_visible && !ctrl.drawer_open {
                    if is_shown {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        is_shown = false;
                    }
                    thread::sleep(Duration::from_millis(33));
                    continue;
                }

                let need_realloc = canvas
                    .as_ref()
                    .is_none_or(|c| c.width != w || c.height != h);
                if need_realloc {
                    canvas = DibSurface::new(w, h);
                }
                let Some(surf) = canvas.as_mut() else {
                    thread::sleep(Duration::from_millis(50));
                    continue;
                };

                surf.clear();
                if ctrl.drawer_open {
                    // Subtle dark scrim (alpha=24) so the whole window receives mouse cursor/clicks
                    // and visually separates the interactive F9 drawer from the game scene.
                    surf.fill_rect(0, 0, w, h, 8, 10, 15, 28);
                }
                if ctrl.hud_visible {
                    render_hud_pill(
                        surf,
                        &mut scratch,
                        font_title,
                        font_body,
                        font_small,
                        &snap,
                        toast.as_deref(),
                    );
                }
                if ctrl.drawer_open {
                    render_drawer(
                        surf,
                        &mut scratch,
                        font_title,
                        font_body,
                        font_small,
                        &snap,
                        &ctrl,
                    );
                }

                let dst_pt = Point {
                    x: game_rect.left,
                    y: game_rect.top,
                };
                let src_pt = Point { x: 0, y: 0 };
                let size = Size {
                    cx: w as i32,
                    cy: h as i32,
                };
                let blend = BlendFunction {
                    blend_op: AC_SRC_OVER,
                    blend_flags: 0,
                    source_constant_alpha: 255,
                    alpha_format: AC_SRC_ALPHA,
                };

                if !is_shown {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    is_shown = true;
                }
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
                let _ = UpdateLayeredWindow(
                    hwnd,
                    core::ptr::null_mut(),
                    &dst_pt,
                    &size,
                    surf.dc,
                    &src_pt,
                    0,
                    &blend,
                    ULW_ALPHA,
                );

                thread::sleep(Duration::from_millis(33));
            }

            drop(canvas);
            drop(scratch);
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_body);
            let _ = DeleteObject(font_small);
            let _ = DestroyWindow(hwnd);
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn render_hud_pill(
        surf: &mut DibSurface,
        scratch: &mut DibSurface,
        font_title: Hfont,
        font_body: Hfont,
        font_small: Hfont,
        snap: &OverlaySnapshot,
        toast: Option<&str>,
    ) {
        let card_w = 300usize.min(surf.width.saturating_sub(32));
        let meter_count = snap.hud_meters.len().min(4);
        let toast_h = if toast.is_some() { 26 } else { 0 };
        let card_h = 58 + meter_count * 32 + toast_h;
        let x = surf.width.saturating_sub(card_w + 20);
        let y = 20usize;

        // Translucent dark charcoal glass card + amber accent strip
        surf.fill_rect(x, y, card_w, card_h, 13, 17, 24, 214);
        surf.stroke_rect(x, y, card_w, card_h, 55, 65, 81, 220);
        surf.fill_rect(x, y, 3, card_h, 229, 169, 60, 255);

        surf.draw_text(
            scratch,
            font_title,
            "BACKLOT",
            x + 12,
            y + 6,
            110,
            22,
            229,
            169,
            60,
            false,
        );
        surf.draw_text(
            scratch,
            font_small,
            "[F9] Menu  [F10] HUD",
            x + 120,
            y + 7,
            card_w.saturating_sub(132),
            20,
            156,
            163,
            175,
            true,
        );

        let status = format!(
            "{}  •  {} pack(s)  •  {} plugin(s)  •  t={}",
            if snap.selftest_passed { "OK" } else { "WARN" },
            snap.loaded_packs,
            snap.loaded_plugins,
            snap.tick
        );
        let (sr, sg, sb) = if snap.selftest_passed {
            (52, 211, 153)
        } else {
            (248, 113, 113)
        };
        surf.draw_text(
            scratch,
            font_small,
            &status,
            x + 12,
            y + 29,
            card_w.saturating_sub(24),
            18,
            sr,
            sg,
            sb,
            false,
        );

        let mut cy = y + 54;
        for meter in snap.hud_meters.iter().take(4) {
            let pct = (meter.value_norm.clamp(0.0, 1.0) * 100.0).round() as u32;
            surf.draw_text(
                scratch,
                font_small,
                &meter.label,
                x + 12,
                cy,
                card_w.saturating_sub(74),
                16,
                229,
                231,
                235,
                false,
            );
            surf.draw_text(
                scratch,
                font_small,
                &format!("{pct}%"),
                x + card_w.saturating_sub(56),
                cy,
                44,
                16,
                229,
                169,
                60,
                true,
            );
            let bar_w = card_w.saturating_sub(24);
            let fill_w = ((bar_w as f32) * meter.value_norm.clamp(0.0, 1.0)) as usize;
            surf.fill_rect(x + 12, cy + 18, bar_w, 6, 31, 41, 55, 235);
            if fill_w > 0 {
                surf.fill_rect(x + 12, cy + 18, fill_w, 6, 229, 169, 60, 255);
            }
            cy += 32;
        }

        if let Some(msg) = toast {
            surf.fill_rect(x + 10, cy + 2, card_w.saturating_sub(20), 20, 30, 58, 138, 220);
            surf.draw_text(
                scratch,
                font_body,
                msg,
                x + 16,
                cy + 2,
                card_w.saturating_sub(32),
                20,
                243,
                244,
                246,
                false,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn render_drawer(
        surf: &mut DibSurface,
        scratch: &mut DibSurface,
        font_title: Hfont,
        font_body: Hfont,
        font_small: Hfont,
        snap: &OverlaySnapshot,
        ctrl: &OverlayController,
    ) {
        let w = super::DRAWER_MAX_W.min(surf.width.saturating_sub(40));
        let h = super::DRAWER_MAX_H.min(surf.height.saturating_sub(40));
        let x = super::DRAWER_X;
        let y = super::DRAWER_Y;

        surf.fill_rect(x, y, w, h, 11, 15, 22, 236);
        surf.stroke_rect(x, y, w, h, 75, 85, 99, 240);
        surf.fill_rect(x, y, w, 3, 229, 169, 60, 255);

        // Header + clickable [X] close button
        surf.draw_text(
            scratch,
            font_title,
            "BACKLOT",
            x + 14,
            y + 10,
            120,
            24,
            249,
            250,
            251,
            false,
        );
        surf.draw_text(
            scratch,
            font_small,
            &snap.game_build,
            x + 130,
            y + 12,
            w.saturating_sub(176),
            20,
            229,
            169,
            60,
            true,
        );
        let close_x = x + w.saturating_sub(34);
        surf.fill_rect(close_x, y + 8, 24, 22, 45, 55, 72, 230);
        surf.draw_text(
            scratch,
            font_body,
            "X",
            close_x + 7,
            y + 9,
            16,
            20,
            243,
            244,
            246,
            false,
        );

        // Tab bar
        let tab_y = y + super::DRAWER_TAB_Y_REL;
        surf.fill_rect(x + 1, tab_y, w - 2, super::DRAWER_TAB_H, 19, 25, 36, 240);
        let total_tabs = OverlayController::total_tabs(snap);
        let tab_w = (w - 16) / total_tabs.max(1);
        for idx in 0..total_tabs {
            let tx = x + 8 + idx * tab_w;
            let title = if idx < snap.tabs.len() {
                snap.tabs[idx].title.as_str()
            } else {
                "Runtime"
            };
            let active = idx == ctrl.selected_tab;
            if active {
                surf.fill_rect(tx, tab_y + 2, tab_w.saturating_sub(4), 24, 38, 49, 68, 255);
                surf.fill_rect(tx, tab_y + 24, tab_w.saturating_sub(4), 2, 229, 169, 60, 255);
            }
            let (tr, tg, tb) = if active { (255, 255, 255) } else { (156, 163, 175) };
            surf.draw_text(
                scratch,
                font_body,
                title,
                tx + 8,
                tab_y + 3,
                tab_w.saturating_sub(16),
                22,
                tr,
                tg,
                tb,
                false,
            );
        }

        let mut cy = y + super::DRAWER_LIST_Y_REL;
        if ctrl.is_runtime_tab(snap) {
            let actions = [
                ("Hot-Reload Packs & Plugins", "[Click / F5]"),
                ("Dump Live Native Table (RAGE)", "[Click]"),
            ];
            for (i, (label, hint)) in actions.iter().enumerate() {
                let selected = i == ctrl.selected_item;
                let hovered = ctrl.hovered_item == Some(i);
                if selected {
                    surf.fill_rect(x + 10, cy, w - 20, 30, 38, 52, 74, 245);
                    surf.fill_rect(x + 10, cy, 3, 30, 229, 169, 60, 255);
                } else if hovered {
                    surf.fill_rect(x + 10, cy, w - 20, 30, 28, 38, 54, 220);
                }
                surf.draw_text(
                    scratch,
                    font_body,
                    label,
                    x + 20,
                    cy + 4,
                    w - 140,
                    22,
                    243,
                    244,
                    246,
                    false,
                );
                surf.draw_text(
                    scratch,
                    font_small,
                    hint,
                    x + w - 120,
                    cy + 5,
                    104,
                    20,
                    229,
                    169,
                    60,
                    true,
                );
                cy += 34;
            }

            cy += 8;
            let ipc_label = snap
                .ipc_port
                .map(|p| format!("127.0.0.1:{p}"))
                .unwrap_or_else(|| "offline".into());
            let info_lines = [
                format!(
                    "Boot Self-Test: {} ({} checks)",
                    if snap.selftest_passed { "PASS" } else { "FAIL" },
                    snap.selftest_checks
                ),
                format!(
                    "Loaded: {} pack(s), {} plugin(s), {} quarantined",
                    snap.loaded_packs, snap.loaded_plugins, snap.quarantined_packs
                ),
                format!("Studio IPC: {ipc_label}   •   Tick: {}", snap.tick),
            ];
            for line in &info_lines {
                surf.draw_text(
                    scratch,
                    font_small,
                    line,
                    x + 16,
                    cy,
                    w - 32,
                    18,
                    180,
                    190,
                    204,
                    false,
                );
                cy += 20;
            }

            if !snap.profiler.is_empty() {
                cy += 8;
                surf.draw_text(
                    scratch,
                    font_small,
                    "PLUGIN PROFILER",
                    x + 16,
                    cy,
                    w - 32,
                    18,
                    229,
                    169,
                    60,
                    false,
                );
                cy += 20;
                for p in snap.profiler.iter().take(4) {
                    let row = format!(
                        "{} — {} calls, {:.0} us avg, {} errs",
                        p.plugin_id, p.call_count, p.avg_us, p.error_count
                    );
                    surf.draw_text(
                        scratch,
                        font_small,
                        &row,
                        x + 16,
                        cy,
                        w - 32,
                        18,
                        209,
                        213,
                        219,
                        false,
                    );
                    cy += 19;
                }
            }

            if !snap.prompts.is_empty() && cy + 40 < y + h - 32 {
                cy += 6;
                surf.draw_text(
                    scratch,
                    font_small,
                    "REGISTERED PROMPTS",
                    x + 16,
                    cy,
                    w - 32,
                    18,
                    229,
                    169,
                    60,
                    false,
                );
                cy += 20;
                for (hint, label) in snap.prompts.iter().take(3) {
                    surf.draw_text(
                        scratch,
                        font_small,
                        &format!("[{hint}] {label}"),
                        x + 16,
                        cy,
                        w - 32,
                        18,
                        209,
                        213,
                        219,
                        false,
                    );
                    cy += 18;
                }
            }
        } else if let Some(tab) = snap.tabs.get(ctrl.selected_tab) {
            if tab.items.is_empty() {
                surf.draw_text(
                    scratch,
                    font_body,
                    "No settings registered in this tab.",
                    x + 18,
                    cy + 8,
                    w - 36,
                    22,
                    156,
                    163,
                    175,
                    false,
                );
            }
            for (idx, item) in tab.items.iter().enumerate() {
                if cy + 36 > y + h - 34 {
                    break;
                }
                let selected = idx == ctrl.selected_item;
                let hovered = ctrl.hovered_item == Some(idx);
                if selected {
                    surf.fill_rect(x + 10, cy, w - 20, 34, 38, 52, 74, 245);
                    surf.fill_rect(x + 10, cy, 3, 34, 229, 169, 60, 255);
                } else if hovered {
                    surf.fill_rect(x + 10, cy, w - 20, 34, 28, 38, 54, 220);
                }
                surf.draw_text(
                    scratch,
                    font_body,
                    &item.label,
                    x + 20,
                    cy + 6,
                    w.saturating_sub(200),
                    22,
                    243,
                    244,
                    246,
                    false,
                );

                let (val_str, vr, vg, vb) = match &item.kind {
                    OverlayItemKind::Toggle(true) => ("ON".to_string(), 52, 211, 153),
                    OverlayItemKind::Toggle(false) => ("OFF".to_string(), 156, 163, 175),
                    OverlayItemKind::Slider {
                        value, min, max, ..
                    } => {
                        let norm = if (*max - *min).abs() > 1e-6 {
                            ((value - min) / (max - min)).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let bar_x = x + w.saturating_sub(176);
                        let bar_w = 108usize;
                        let fill_w = ((bar_w as f32) * norm) as usize;
                        surf.fill_rect(bar_x, cy + 14, bar_w, 6, 31, 41, 55, 245);
                        if fill_w > 0 {
                            surf.fill_rect(bar_x, cy + 14, fill_w, 6, 229, 169, 60, 255);
                        }
                        let thumb_x = bar_x + fill_w.min(bar_w.saturating_sub(4));
                        surf.fill_rect(thumb_x, cy + 11, 4, 12, 249, 250, 251, 255);
                        (format!("{value:.2}"), 229, 169, 60)
                    }
                    OverlayItemKind::Choice { selected, options } => {
                        let txt = options
                            .get(*selected)
                            .map(|s| format!("< {s} >"))
                            .unwrap_or_else(|| "< - >".into());
                        (txt, 229, 169, 60)
                    }
                    OverlayItemKind::Action => ("[ Run ]".to_string(), 96, 165, 250),
                    OverlayItemKind::ReadOnly(s) => (s.clone(), 156, 163, 175),
                };
                surf.draw_text(
                    scratch,
                    font_body,
                    &val_str,
                    x + w.saturating_sub(68),
                    cy + 6,
                    54,
                    22,
                    vr,
                    vg,
                    vb,
                    true,
                );
                cy += super::DRAWER_PLUGIN_ROW_H;
            }
        }

        // Footer keybind bar
        let foot_y = y + h - 28;
        surf.fill_rect(x + 1, foot_y, w - 2, 27, 19, 25, 36, 240);
        surf.draw_text(
            scratch,
            font_small,
            "Mouse Click / Drag  •  Arrows + Enter  •  F5 Reload  •  F9 / Esc Close",
            x + 12,
            foot_y + 4,
            w - 24,
            19,
            156,
            163,
            175,
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot() -> OverlaySnapshot {
        OverlaySnapshot {
            game_build: "rdr2_testbed:rage8".into(),
            tick: 42,
            loaded_packs: 1,
            loaded_plugins: 1,
            quarantined_packs: 0,
            selftest_passed: true,
            selftest_checks: 6,
            ipc_port: Some(7879),
            tabs: vec![OverlayTabView {
                id_hash: 100,
                title: "Living World".into(),
                items: vec![
                    OverlayItemView {
                        id_hash: 1,
                        label: "District Rumors".into(),
                        kind: OverlayItemKind::Toggle(true),
                    },
                    OverlayItemView {
                        id_hash: 2,
                        label: "Heat Decay".into(),
                        kind: OverlayItemKind::Slider {
                            value: 0.02,
                            min: 0.0,
                            max: 0.25,
                            step: 0.01,
                        },
                    },
                    OverlayItemView {
                        id_hash: 3,
                        label: "Open Guide".into(),
                        kind: OverlayItemKind::Action,
                    },
                ],
            }],
            hud_meters: vec![OverlayHudMeterView {
                label: "District Standing".into(),
                value_norm: 0.72,
            }],
            prompts: vec![("E".into(), "Greet & Check In".into())],
            profiler: Vec::new(),
        }
    }

    #[test]
    fn overlay_controller_navigates_tabs_toggles_sliders_and_runtime_actions() {
        let snap = sample_snapshot();
        let mut ctrl = OverlayController::default();
        assert!(ctrl.hud_visible);
        assert!(!ctrl.drawer_open);

        ctrl.handle_input(OverlayInput::ToggleDrawer, &snap);
        assert!(ctrl.drawer_open);

        // Activate toggle item 0
        let cmd = ctrl.handle_input(OverlayInput::Activate, &snap);
        assert_eq!(
            cmd,
            Some(OverlayCommand::ActivateMenuItem {
                item_id_hash: 1,
                label: "District Rumors".into(),
            })
        );

        // Move down to slider item 1 and nudge right
        ctrl.handle_input(OverlayInput::Down, &snap);
        let cmd = ctrl.handle_input(OverlayInput::Right, &snap);
        match cmd {
            Some(OverlayCommand::AdjustSlider {
                item_id_hash: 2,
                new_value,
                ..
            }) => assert!((new_value - 0.03).abs() < 1e-5),
            other => panic!("expected AdjustSlider, got {other:?}"),
        }

        // Switch to built-in Runtime tab and trigger native dump (item 1)
        ctrl.handle_input(OverlayInput::NextTab, &snap);
        assert!(ctrl.is_runtime_tab(&snap));
        ctrl.handle_input(OverlayInput::Down, &snap);
        assert_eq!(
            ctrl.handle_input(OverlayInput::Activate, &snap),
            Some(OverlayCommand::TriggerNativeDump)
        );
    }

    #[test]
    fn overlay_mouse_clicks_tabs_toggles_drags_sliders_and_closes() {
        let snap = sample_snapshot();
        let mut ctrl = OverlayController {
            drawer_open: true,
            ..OverlayController::default()
        };
        let (cw, ch) = (1920, 1080);

        // Click row 0 (District Rumors toggle)
        let row0_y = (DRAWER_Y + DRAWER_LIST_Y_REL + 10) as i32;
        let cmd = ctrl.handle_mouse_down(&snap, cw, ch, (DRAWER_X + 40) as i32, row0_y);
        assert!(matches!(
            cmd,
            Some(OverlayCommand::ActivateMenuItem { item_id_hash: 1, .. })
        ));

        // Click midpoint of slider track on row 1 (Heat Decay, 0.0..0.25 step 0.01)
        let row1_y = (DRAWER_Y + DRAWER_LIST_Y_REL + DRAWER_PLUGIN_ROW_H + 16) as i32;
        let slider_mid_x = (DRAWER_X + DRAWER_MAX_W - 176 + 54) as i32;
        let cmd = ctrl.handle_mouse_down(&snap, cw, ch, slider_mid_x, row1_y);
        match cmd {
            Some(OverlayCommand::AdjustSlider {
                item_id_hash: 2,
                new_value,
                ..
            }) => assert!((new_value - 0.13).abs() <= 0.015, "got {new_value}"),
            other => panic!("expected AdjustSlider from click, got {other:?}"),
        }

        // Drag slider to right edge -> max (0.25)
        let drag_cmd = ctrl.handle_mouse_move(
            &snap,
            cw,
            ch,
            (DRAWER_X + DRAWER_MAX_W - 176 + 108) as i32,
            row1_y,
            true,
        );
        match drag_cmd {
            Some(OverlayCommand::AdjustSlider { new_value, .. }) => {
                assert!((new_value - 0.25).abs() < 1e-4);
            }
            other => panic!("expected AdjustSlider from drag, got {other:?}"),
        }

        // Click tab 1 ("Runtime")
        let tab_y = (DRAWER_Y + DRAWER_TAB_Y_REL + 12) as i32;
        let tab1_x = (DRAWER_X + 8 + (DRAWER_MAX_W - 16) / 2 + 20) as i32;
        assert!(ctrl.handle_mouse_down(&snap, cw, ch, tab1_x, tab_y).is_none());
        assert!(ctrl.is_runtime_tab(&snap));

        // Click [X] close button
        let close_x = (DRAWER_X + DRAWER_MAX_W - 20) as i32;
        let close_y = (DRAWER_Y + 16) as i32;
        assert!(ctrl.handle_mouse_down(&snap, cw, ch, close_x, close_y).is_none());
        assert!(!ctrl.drawer_open);
    }
}
