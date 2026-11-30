//! Universal in-game Backlot Mod Manager & HUD overlay (MCM / SLSF-style 2-column UI).
//!
//! Architecture:
//! - Pure cross-platform [`OverlaySnapshot`] and [`OverlayController`] state/navigation/hit-test
//!   model (fully unit-testable offline on macOS/Linux/Windows).
//! - On Windows (`#[cfg(target_os = "windows")]`), renders via a compact, dirty-driven
//!   per-pixel-alpha Win32 layered window (`UpdateLayeredWindow`) sized strictly to the active
//!   panel (`780x520` centered Mod Manager when open, or `300xN` HUD card when `F10` is enabled)
//!   so rendering takes `< 1 ms` even in debug builds and slider dragging runs at ~120 Hz with
//!   zero lag. Works identically over **Vulkan and DirectX 12** with zero graphics-API hooking
//!   and zero game offsets (100% GTA VI Day-1 portable).

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};

pub const DEFAULT_VK_DRAWER: u16 = 0x78; // F9
pub const DEFAULT_VK_HUD: u16 = 0x79; // F10
pub const DEFAULT_VK_RELOAD: u16 = 0x74; // F5

/// Non-clashing RDR2/universal NPC focus prompt key choices (plus `"Auto"`).
pub const PROMPT_KEY_CHOICES: &[&str] = &[
    "Auto", "G", "H", "E", "J", "B", "Q", "C", "V", "X", "L", "N", "T", "Z", "<", ">",
];

/// Human-readable short key label for a Windows Virtual-Key code.
pub fn vk_display_name(vk: u16) -> String {
    match vk {
        0 => "Unbound".into(),
        0x08 => "Backspace".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x1B => "Esc".into(),
        0x20 => "Space".into(),
        0x21 => "PgUp".into(),
        0x22 => "PgDn".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x30..=0x39 => format!("{}", (vk as u8) as char),
        0x41..=0x5A => format!("{}", (vk as u8) as char),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x6A => "Num*".into(),
        0x6B => "Num+".into(),
        0x6D => "Num-".into(),
        0x6E => "Num.".into(),
        0x6F => "Num/".into(),
        0x70..=0x7B => format!("F{}", vk - 0x6F),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => "<".into(),
        0xBD => "-".into(),
        0xBE => ">".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        other => format!("0x{other:02X}"),
    }
}

/// Map a captured Windows Virtual-Key code to a supported non-clashing NPC focus prompt key hint.
pub fn vk_to_prompt_hint(vk: u16) -> Option<&'static str> {
    match vk {
        0x47 => Some("G"),
        0x48 => Some("H"),
        0x45 => Some("E"),
        0x4A => Some("J"),
        0x42 => Some("B"),
        0x51 => Some("Q"),
        0x43 => Some("C"),
        0x56 => Some("V"),
        0x58 => Some("X"),
        0x4C => Some("L"),
        0x4E => Some("N"),
        0x54 => Some("T"),
        0x5A => Some("Z"),
        0xBC => Some("<"),
        0xBE => Some(">"),
        _ => None,
    }
}

/// Cycle a prompt key hint forward (`delta > 0`) or backward (`delta < 0`) through [`PROMPT_KEY_CHOICES`].
pub fn cycle_prompt_key_hint(current: &str, delta: i32) -> &'static str {
    let norm = current.trim();
    let idx = PROMPT_KEY_CHOICES
        .iter()
        .position(|c| c.eq_ignore_ascii_case(norm))
        .unwrap_or(0);
    let len = PROMPT_KEY_CHOICES.len() as i32;
    let next = (idx as i32 + delta).rem_euclid(len) as usize;
    PROMPT_KEY_CHOICES[next]
}

/// Persistent user keybind overrides stored in `%LOCALAPPDATA%\Backlot\user\keybinds.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserKeybinds {
    #[serde(default = "default_vk_drawer")]
    pub drawer_vk: u16,
    #[serde(default = "default_vk_hud")]
    pub hud_vk: u16,
    #[serde(default = "default_vk_reload")]
    pub reload_vk: u16,
    /// Map from hex prompt `id_hash` (`"0x..."`) to user key hint (`"G"`, `"J"`, `"<"`, etc.).
    #[serde(default)]
    pub prompt_keys: BTreeMap<String, String>,
    /// Map from hex plugin hotkey `action_id_hash` (`"0x..."`) to overridden Windows VK code.
    #[serde(default)]
    pub hotkey_vks: BTreeMap<String, u16>,
}

fn default_vk_drawer() -> u16 {
    DEFAULT_VK_DRAWER
}
fn default_vk_hud() -> u16 {
    DEFAULT_VK_HUD
}
fn default_vk_reload() -> u16 {
    DEFAULT_VK_RELOAD
}

impl Default for UserKeybinds {
    fn default() -> Self {
        Self {
            drawer_vk: DEFAULT_VK_DRAWER,
            hud_vk: DEFAULT_VK_HUD,
            reload_vk: DEFAULT_VK_RELOAD,
            prompt_keys: BTreeMap::new(),
            hotkey_vks: BTreeMap::new(),
        }
    }
}

impl UserKeybinds {
    pub fn prompt_key_for(&self, id_hash: u64) -> Option<&str> {
        let k = format!("0x{id_hash:016x}");
        self.prompt_keys.get(&k).map(String::as_str)
    }

    pub fn set_prompt_key(&mut self, id_hash: u64, key_hint: &str) {
        let k = format!("0x{id_hash:016x}");
        let trimmed = key_hint.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
            self.prompt_keys.remove(&k);
        } else {
            self.prompt_keys.insert(k, trimmed.to_string());
        }
    }

    pub fn set_hotkey_vk(&mut self, action_id_hash: u64, vk: u16) {
        let k = format!("0x{action_id_hash:016x}");
        self.hotkey_vks.insert(k, vk);
    }

    pub fn hotkey_vk_for(&self, action_id_hash: u64) -> Option<u16> {
        let k = format!("0x{action_id_hash:016x}");
        self.hotkey_vks.get(&k).copied()
    }

    pub fn overlay_keys(&self) -> [u16; 3] {
        [self.drawer_vk, self.hud_vk, self.reload_vk]
    }

    pub fn load_from_file(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize keybinds failed: {e}"))?;
        backlot_bridge::write_file_atomic(path, json.as_bytes())
            .map_err(|e| format!("write keybinds failed: {e}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayHotkeySlot {
    Drawer,
    Hud,
    Reload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeybindTarget {
    Overlay(OverlayHotkeySlot),
    Prompt { prompt_id_hash: u64, label: String },
    PluginHotkey { action_id_hash: u64, label: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayKeybindView {
    pub target: KeybindTarget,
    pub label: String,
    pub category: String,
    pub key_label: String,
}

/// Interactive command queued by the overlay UI thread and drained by `LiveBootstrapSession`.
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayCommand {
    ActivateMenuItem { item_id_hash: u64, label: String },
    AdjustSlider { item_id_hash: u64, label: String, new_value: f32 },
    SelectChoice { item_id_hash: u64, label: String, selected: usize },
    TriggerPrompt { prompt_id_hash: u64, label: String },
    RebindOverlayKey { slot: OverlayHotkeySlot, vk: u16 },
    RebindPromptKey { prompt_id_hash: u64, label: String, key_hint: String },
    RebindPluginHotkey { action_id_hash: u64, label: String, vk: u16 },
    SetPluginEnabled { plugin_id: String, title: String, enabled: bool },
    /// Live paired-animation alignment nudge from the F9 Inspector tab:
    /// `axis`: `0=X`, `1=Y`, `2=Z`, `3=Yaw (deg)`, `4=Reset all to zero`.
    AdjustPairedNudge { axis: u8, new_value: f32 },
    ResetKeybinds,
    HotReloadPacks,
    TriggerNativeDump,
    SaveSettings,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OverlayItemKind {
    Toggle(bool),
    PluginToggle { plugin_id: String, enabled: bool },
    Slider { value: f32, min: f32, max: f32, step: f32 },
    Choice { selected: usize, options: Vec<String> },
    Action,
    /// Action button that also displays a live readout value next to the `[Run]` button.
    ActionValue(String),
    ReadOnly(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct OverlayItemView {
    pub id_hash: u64,
    pub label: String,
    pub kind: OverlayItemKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OverlayPromptView {
    pub id_hash: u64,
    pub input_hint: String,
    pub label: String,
}

/// One mod entry displayed in the left sidebar of the 2-column Mod Manager.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayModEntry {
    pub id_hash: u64,
    pub title: String,
    pub subtitle: String,
    pub kind_badge: String,
    pub healthy: bool,
    pub detail_lines: Vec<String>,
    pub items: Vec<OverlayItemView>,
    pub meters: Vec<OverlayHudMeterView>,
    pub prompts: Vec<OverlayPromptView>,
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

/// Live world / NPC / alignment / log telemetry displayed in the F9 `Inspector & Logs` tab.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverlayInspectorView {
    pub focused_handle: u32,
    pub focused_model_hash: u32,
    pub focused_coords: [f32; 3],
    pub focused_distance_m: f32,
    pub player_cash_cents: i64,
    pub world_reputation: i32,
    pub time_of_day_sec: u32,
    pub active_native_prompts: usize,
    pub pending_fiber_commands: usize,
    pub paired_offset_xyz: [f32; 3],
    pub paired_yaw_deg: f32,
    /// Recent plugin logs / Lua errors as `(severity, message)` where `0=info, 1=warn, 2=error`.
    pub recent_logs: Vec<(u8, String)>,
}

/// Returns true if two or more active keybinds share the same non-empty, non-Auto key label.
pub fn keybind_has_conflict(snap: &OverlaySnapshot, key_label: &str) -> bool {
    let norm = key_label.trim();
    if norm.is_empty()
        || norm.eq_ignore_ascii_case("auto")
        || norm.eq_ignore_ascii_case("unbound")
    {
        return false;
    }
    snap.keybinds
        .iter()
        .filter(|kb| kb.key_label.trim().eq_ignore_ascii_case(norm))
        .count()
        > 1
}

/// Read-only snapshot published from `LiveBootstrapSession` for the overlay thread to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlaySnapshot {
    pub game_build: String,
    pub tick: u64,
    pub loaded_packs: usize,
    pub loaded_plugins: usize,
    pub quarantined_packs: usize,
    pub failed_plugins: usize,
    pub selftest_passed: bool,
    pub selftest_checks: usize,
    pub ipc_port: Option<u16>,
    pub mods: Vec<OverlayModEntry>,
    pub hud_meters: Vec<OverlayHudMeterView>,
    pub prompts: Vec<OverlayPromptView>,
    pub profiler: Vec<OverlayProfilerView>,
    pub keybinds: Vec<OverlayKeybindView>,
    pub overlay_keys: [u16; 3],
    pub inspector: OverlayInspectorView,
}

impl Default for OverlaySnapshot {
    fn default() -> Self {
        Self {
            game_build: String::new(),
            tick: 0,
            loaded_packs: 0,
            loaded_plugins: 0,
            quarantined_packs: 0,
            failed_plugins: 0,
            selftest_passed: false,
            selftest_checks: 0,
            ipc_port: None,
            mods: Vec::new(),
            hud_meters: Vec::new(),
            prompts: Vec::new(),
            profiler: Vec::new(),
            keybinds: Vec::new(),
            overlay_keys: [DEFAULT_VK_DRAWER, DEFAULT_VK_HUD, DEFAULT_VK_RELOAD],
            inspector: OverlayInspectorView::default(),
        }
    }
}

/// Shared synchronization state between the runtime tick loop and the overlay UI thread.
#[derive(Debug, Default)]
pub struct OverlaySharedState {
    pub snapshot: OverlaySnapshot,
    pub pending_commands: Vec<OverlayCommand>,
    pub toast_message: Option<String>,
    pub toast_expires_tick: u64,
    /// True while either the `F9` Mod Manager or `F10` gameplay HUD is visible.
    /// Allows `LiveBootstrapSession::sync_overlay` to skip snapshot allocations completely while idle.
    pub overlay_visible: bool,
    /// Set by the overlay thread on open/toggle so the next tick immediately publishes a fresh snapshot.
    pub force_snapshot_refresh: bool,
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

    /// Queue a command while coalescing repeated slider drags for the same `item_id_hash` or nudge axis.
    pub fn push_command_coalesced(&mut self, cmd: OverlayCommand) {
        if let OverlayCommand::AdjustSlider { item_id_hash, .. } = &cmd {
            if let Some(existing) = self.pending_commands.iter_mut().rev().find(|c| {
                matches!(
                    c,
                    OverlayCommand::AdjustSlider {
                        item_id_hash: id, ..
                    } if id == item_id_hash
                )
            }) {
                *existing = cmd;
                return;
            }
        }
        if let OverlayCommand::AdjustPairedNudge { axis, .. } = &cmd {
            if let Some(existing) = self.pending_commands.iter_mut().rev().find(|c| {
                matches!(
                    c,
                    OverlayCommand::AdjustPairedNudge { axis: a, .. } if a == axis
                )
            }) {
                *existing = cmd;
                return;
            }
        }
        self.pending_commands.push(cmd);
    }
}

/// Navigation action fed into [`OverlayController::handle_input`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayInput {
    ToggleDrawer,
    ToggleHud,
    CloseDrawer,
    NextMod,
    PrevMod,
    Up,
    Down,
    Left,
    Right,
    Activate,
    HotReload,
}

/// Shared 2-column MCM Mod Manager geometry (panel-local coordinates, 780 x 520).
pub const MANAGER_W: usize = 780;
pub const MANAGER_H: usize = 520;
pub const HEADER_H: usize = 46;
pub const FOOTER_H: usize = 30;
pub const SIDEBAR_W: usize = 228;
pub const SIDEBAR_LIST_Y: usize = HEADER_H + 34;
pub const SIDEBAR_ROW_H: usize = 44;
pub const RIGHT_X: usize = SIDEBAR_W + 16;
pub const RIGHT_W: usize = MANAGER_W - SIDEBAR_W - 32;
pub const MOD_SETTINGS_Y: usize = HEADER_H + 146;
pub const MOD_VISIBLE_ROWS: usize = 7;
pub const KEYBINDS_LIST_Y: usize = HEADER_H + 106;
pub const KEYBINDS_VISIBLE_ROWS: usize = 8;
pub const INSPECTOR_NUDGE_Y: usize = HEADER_H + 128;
pub const INSPECTOR_ROW_H: usize = 30;
pub const INSPECTOR_LOG_ROWS: usize = 7;
pub const RUNTIME_ACTIONS_Y: usize = HEADER_H + 126;
pub const SETTING_ROW_H: usize = 40;
pub const SLIDER_TRACK_W: usize = 160;
pub const SLIDER_TRACK_X_FROM_RIGHT: usize = 228; // bar + 54px value readout + 14px margin
pub const PROMPT_KEY_PILL_RIGHT_START: usize = 140;
pub const PROMPT_KEY_PILL_W: usize = 58;

/// Synthetic slider ID base for optimistic 120 Hz dragging of the 4 Inspector alignment sliders.
pub const INSPECTOR_SLIDER_ID_BASE: u64 = 0xFFFF_494E_5350_0000;
/// `(label, min, max, step)` for Inspector alignment axes `0=X, 1=Y, 2=Z, 3=Yaw`.
pub const INSPECTOR_NUDGE_SPECS: [(&str, f32, f32, f32); 4] = [
    ("Paired Offset X (Right m)", -1.5, 1.5, 0.02),
    ("Paired Offset Y (Forward m)", -1.5, 1.5, 0.02),
    ("Paired Offset Z (Height m)", -1.0, 1.0, 0.02),
    ("Paired Heading Yaw (deg)", -180.0, 180.0, 5.0),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagerHit {
    Outside,
    CloseButton,
    HeaderDrag,
    SidebarEntry(usize),
    SettingItem(usize),
    PromptKeyPill(usize),
    SliderTrack { idx: usize, norm_bp: u32 },
    Inside,
}

/// Deterministic, headless-testable state machine controlling the 2-column Mod Manager & HUD.
#[derive(Debug, Clone, Default)]
pub struct OverlayController {
    /// Gameplay corner HUD pill — hidden by default so native game HUD stays 100% clean.
    pub hud_visible: bool,
    pub drawer_open: bool,
    pub selected_mod: usize,
    pub selected_item: usize,
    pub hovered_sidebar: Option<usize>,
    pub hovered_item: Option<usize>,
    pub dragging_slider_item: Option<usize>,
    /// True while dragging the F9 window header bar to reposition the panel.
    pub dragging_header: bool,
    /// User-dragged window offset `(dx, dy)` relative to the centered game-window position.
    pub window_offset: (i32, i32),
    /// Optimistic local slider value overrides `(item_id_hash, value)` for zero-lag 120 Hz dragging.
    pub optimistic_slider: Option<(u64, f32)>,
    /// When `Some`, the next keyboard press is captured and bound to this target (Esc cancels).
    pub capturing_keybind: Option<KeybindTarget>,
    /// First visible row index when scrolling the active Mod Settings pane.
    pub mod_scroll: usize,
    /// First visible row index when scrolling the `Keybinds` pane.
    pub keybind_scroll: usize,
    /// First visible log line when scrolling the `Inspector & Logs` feed.
    pub inspector_log_scroll: usize,
}

impl OverlayController {
    /// Total left-sidebar entries including built-in `Keybinds`, `Inspector & Logs`, and `Backlot Runtime`.
    pub fn total_sidebar_entries(snap: &OverlaySnapshot) -> usize {
        snap.mods.len() + 3
    }

    pub fn is_keybinds_selected(&self, snap: &OverlaySnapshot) -> bool {
        self.selected_mod == snap.mods.len()
    }

    pub fn is_inspector_selected(&self, snap: &OverlaySnapshot) -> bool {
        self.selected_mod == snap.mods.len() + 1
    }

    pub fn is_runtime_selected(&self, snap: &OverlaySnapshot) -> bool {
        self.selected_mod >= snap.mods.len() + 2
    }

    pub fn current_item_count(&self, snap: &OverlaySnapshot) -> usize {
        if self.is_keybinds_selected(snap) {
            snap.keybinds.len() + 1 // +1 trailing "Reset All Keybinds to Defaults" row
        } else if self.is_inspector_selected(snap) {
            5 // 0..=3: X/Y/Z/Yaw paired alignment nudge sliders, 4: Reset offsets
        } else if self.is_runtime_selected(snap) {
            4 // 0: Toggle Gameplay HUD, 1: Hot-Reload Mods, 2: Dump Live Natives, 3: Save Settings
        } else {
            snap.mods
                .get(self.selected_mod)
                .map(|m| m.items.len() + m.prompts.len())
                .unwrap_or(0)
        }
    }

    pub fn clamp_selection(&mut self, snap: &OverlaySnapshot) {
        let total = Self::total_sidebar_entries(snap).max(1);
        if self.selected_mod >= total {
            self.selected_mod = total - 1;
        }
        let items = self.current_item_count(snap);
        if items == 0 {
            self.selected_item = 0;
            self.keybind_scroll = 0;
            self.mod_scroll = 0;
        } else {
            if self.selected_item >= items {
                self.selected_item = items - 1;
            }
            if self.is_keybinds_selected(snap) {
                let max_scroll = items.saturating_sub(KEYBINDS_VISIBLE_ROWS);
                if self.keybind_scroll > max_scroll {
                    self.keybind_scroll = max_scroll;
                }
                self.mod_scroll = 0;
            } else if !self.is_inspector_selected(snap) && !self.is_runtime_selected(snap) {
                let max_scroll = items.saturating_sub(MOD_VISIBLE_ROWS);
                if self.mod_scroll > max_scroll {
                    self.mod_scroll = max_scroll;
                }
                self.keybind_scroll = 0;
            } else {
                self.keybind_scroll = 0;
                self.mod_scroll = 0;
            }
        }
        let max_log_scroll = snap
            .inspector
            .recent_logs
            .len()
            .saturating_sub(INSPECTOR_LOG_ROWS);
        if self.inspector_log_scroll > max_log_scroll {
            self.inspector_log_scroll = max_log_scroll;
        }
    }

    fn ensure_selected_visible(&mut self, snap: &OverlaySnapshot) {
        if self.is_keybinds_selected(snap) {
            if self.selected_item < self.keybind_scroll {
                self.keybind_scroll = self.selected_item;
            } else if self.selected_item >= self.keybind_scroll + KEYBINDS_VISIBLE_ROWS {
                self.keybind_scroll = self.selected_item + 1 - KEYBINDS_VISIBLE_ROWS;
            }
        } else if !self.is_inspector_selected(snap) && !self.is_runtime_selected(snap) {
            if self.selected_item < self.mod_scroll {
                self.mod_scroll = self.selected_item;
            } else if self.selected_item >= self.mod_scroll + MOD_VISIBLE_ROWS {
                self.mod_scroll = self.selected_item + 1 - MOD_VISIBLE_ROWS;
            }
        }
    }

    /// Scroll the active scrollable list (Mod Settings, Keybinds, or Inspector Logs) by `delta_rows`
    /// (`> 0` scrolls down, `< 0` scrolls up). Returns `true` if the scroll offset changed.
    pub fn handle_scroll(&mut self, snap: &OverlaySnapshot, delta_rows: i32) -> bool {
        if !self.drawer_open || delta_rows == 0 {
            return false;
        }
        if self.is_keybinds_selected(snap) {
            let max_s = self
                .current_item_count(snap)
                .saturating_sub(KEYBINDS_VISIBLE_ROWS);
            let next = (self.keybind_scroll as i32 + delta_rows).clamp(0, max_s as i32) as usize;
            let changed = next != self.keybind_scroll;
            self.keybind_scroll = next;
            changed
        } else if self.is_inspector_selected(snap) {
            let max_s = snap
                .inspector
                .recent_logs
                .len()
                .saturating_sub(INSPECTOR_LOG_ROWS);
            let next =
                (self.inspector_log_scroll as i32 + delta_rows).clamp(0, max_s as i32) as usize;
            let changed = next != self.inspector_log_scroll;
            self.inspector_log_scroll = next;
            changed
        } else if !self.is_runtime_selected(snap) {
            let max_s = self
                .current_item_count(snap)
                .saturating_sub(MOD_VISIBLE_ROWS);
            let next = (self.mod_scroll as i32 + delta_rows).clamp(0, max_s as i32) as usize;
            let changed = next != self.mod_scroll;
            self.mod_scroll = next;
            changed
        } else {
            false
        }
    }

    /// Apply a screen-space mouse drag delta `(dx, dy)` to the window position offset.
    pub fn apply_window_drag(&mut self, dx: i32, dy: i32) -> bool {
        if dx == 0 && dy == 0 {
            return false;
        }
        self.window_offset.0 = self.window_offset.0.saturating_add(dx).clamp(-1600, 1600);
        self.window_offset.1 = self.window_offset.1.saturating_add(dy).clamp(-900, 900);
        true
    }

    /// Handle a raw Windows Virtual-Key press while [`Self::capturing_keybind`] is active.
    pub fn handle_captured_vk(&mut self, vk: u16) -> Option<OverlayCommand> {
        let target = self.capturing_keybind.as_ref()?.clone();
        if vk == 0x1B {
            // Escape cancels capture cleanly without closing the Mod Manager.
            self.capturing_keybind = None;
            return None;
        }
        match target {
            KeybindTarget::Overlay(slot) => {
                self.capturing_keybind = None;
                Some(OverlayCommand::RebindOverlayKey { slot, vk })
            }
            KeybindTarget::PluginHotkey {
                action_id_hash,
                label,
            } => {
                self.capturing_keybind = None;
                Some(OverlayCommand::RebindPluginHotkey {
                    action_id_hash,
                    label,
                    vk,
                })
            }
            KeybindTarget::Prompt {
                prompt_id_hash,
                label,
            } => {
                if vk == 0x08 || vk == 0x2E {
                    // Backspace / Delete resets prompt key to Auto.
                    self.capturing_keybind = None;
                    return Some(OverlayCommand::RebindPromptKey {
                        prompt_id_hash,
                        label,
                        key_hint: "Auto".into(),
                    });
                }
                let hint = vk_to_prompt_hint(vk)?;
                self.capturing_keybind = None;
                Some(OverlayCommand::RebindPromptKey {
                    prompt_id_hash,
                    label,
                    key_hint: hint.into(),
                })
            }
        }
    }

    /// Return the effective slider value (optimistic value while dragging, else authoritative).
    pub fn effective_slider_value(&self, item_id_hash: u64, authoritative: f32) -> f32 {
        match self.optimistic_slider {
            Some((id, val)) if id == item_id_hash => val,
            _ => authoritative,
        }
    }

    /// Return the current Inspector alignment axis value (`0=X, 1=Y, 2=Z, 3=Yaw`).
    pub fn inspector_axis_value(&self, snap: &OverlaySnapshot, axis: usize) -> f32 {
        let auth = match axis {
            0 => snap.inspector.paired_offset_xyz[0],
            1 => snap.inspector.paired_offset_xyz[1],
            2 => snap.inspector.paired_offset_xyz[2],
            3 => snap.inspector.paired_yaw_deg,
            _ => 0.0,
        };
        self.effective_slider_value(INSPECTOR_SLIDER_ID_BASE + axis as u64, auth)
    }

    /// Deterministic hit-test in panel-local coordinates `(mx, my)` within `0..MANAGER_W x 0..MANAGER_H`.
    pub fn hit_test(&self, snap: &OverlaySnapshot, mx: i32, my: i32) -> ManagerHit {
        if !self.drawer_open || mx < 0 || my < 0 {
            return ManagerHit::Outside;
        }
        let mx = mx as usize;
        let my = my as usize;
        if mx >= MANAGER_W || my >= MANAGER_H {
            return ManagerHit::Outside;
        }

        // Top-right [X] close button
        if (MANAGER_W - 40..MANAGER_W - 8).contains(&mx) && (10..36).contains(&my) {
            return ManagerHit::CloseButton;
        }

        // Draggable header bar (excluding the [X] close button)
        if my < HEADER_H {
            return ManagerHit::HeaderDrag;
        }

        // Left sidebar mod entries
        if (8..SIDEBAR_W - 8).contains(&mx)
            && (SIDEBAR_LIST_Y..MANAGER_H - FOOTER_H - 6).contains(&my)
        {
            let idx = (my - SIDEBAR_LIST_Y) / SIDEBAR_ROW_H;
            if idx < Self::total_sidebar_entries(snap) {
                return ManagerHit::SidebarEntry(idx);
            }
            return ManagerHit::Inside;
        }

        // Inspector & Logs tab: 4 paired alignment nudge sliders + 1 Reset row
        if self.is_inspector_selected(snap) {
            let list_end = INSPECTOR_NUDGE_Y + 5 * INSPECTOR_ROW_H;
            if (RIGHT_X..RIGHT_X + RIGHT_W).contains(&mx)
                && (INSPECTOR_NUDGE_Y..list_end).contains(&my)
            {
                let idx = (my - INSPECTOR_NUDGE_Y) / INSPECTOR_ROW_H;
                if idx < 4 {
                    let bar_x = RIGHT_X + RIGHT_W - SLIDER_TRACK_X_FROM_RIGHT;
                    if mx + 8 >= bar_x && mx <= bar_x + SLIDER_TRACK_W + 8 {
                        let clamped = mx.saturating_sub(bar_x).min(SLIDER_TRACK_W);
                        let bp =
                            ((clamped as f32 / SLIDER_TRACK_W as f32) * 10_000.0).round() as u32;
                        return ManagerHit::SliderTrack {
                            idx,
                            norm_bp: bp.min(10_000),
                        };
                    }
                }
                if idx < 5 {
                    return ManagerHit::SettingItem(idx);
                }
            }
            return ManagerHit::Inside;
        }

        // Right pane interactive settings / keybinds / actions
        let list_y = if self.is_keybinds_selected(snap) {
            KEYBINDS_LIST_Y
        } else if self.is_runtime_selected(snap) {
            RUNTIME_ACTIONS_Y
        } else {
            MOD_SETTINGS_Y
        };
        let max_vis = if self.is_keybinds_selected(snap) {
            KEYBINDS_VISIBLE_ROWS
        } else if self.is_runtime_selected(snap) {
            4
        } else {
            MOD_VISIBLE_ROWS
        };
        if (RIGHT_X..RIGHT_X + RIGHT_W).contains(&mx)
            && (list_y..MANAGER_H - FOOTER_H - 8).contains(&my)
        {
            let rel_idx = (my - list_y) / SETTING_ROW_H;
            if rel_idx >= max_vis {
                return ManagerHit::Inside;
            }
            let idx = if self.is_keybinds_selected(snap) {
                self.keybind_scroll + rel_idx
            } else if !self.is_runtime_selected(snap) {
                self.mod_scroll + rel_idx
            } else {
                rel_idx
            };
            if idx < self.current_item_count(snap) {
                if !self.is_runtime_selected(snap) && !self.is_keybinds_selected(snap) {
                    if let Some(m) = snap.mods.get(self.selected_mod) {
                        if let Some(item) = m.items.get(idx) {
                            if matches!(item.kind, OverlayItemKind::Slider { .. }) {
                                let bar_x = RIGHT_X + RIGHT_W - SLIDER_TRACK_X_FROM_RIGHT;
                                // Generous +/- 8px horizontal grab zone on both ends of the track
                                if mx + 8 >= bar_x && mx <= bar_x + SLIDER_TRACK_W + 8 {
                                    let clamped = mx.saturating_sub(bar_x).min(SLIDER_TRACK_W);
                                    let bp = ((clamped as f32 / SLIDER_TRACK_W as f32) * 10_000.0)
                                        .round() as u32;
                                    return ManagerHit::SliderTrack {
                                        idx,
                                        norm_bp: bp.min(10_000),
                                    };
                                }
                            }
                        } else {
                            // Prompt row: clicking its [Key] pill starts live keybind capture
                            // directly without triggering the prompt.
                            let pill_x = RIGHT_X + RIGHT_W - PROMPT_KEY_PILL_RIGHT_START;
                            if (pill_x..pill_x + PROMPT_KEY_PILL_W).contains(&mx) {
                                return ManagerHit::PromptKeyPill(idx);
                            }
                        }
                    }
                }
                return ManagerHit::SettingItem(idx);
            }
        }

        ManagerHit::Inside
    }

    pub fn handle_mouse_down(
        &mut self,
        snap: &OverlaySnapshot,
        mx: i32,
        my: i32,
    ) -> Option<OverlayCommand> {
        self.clamp_selection(snap);
        match self.hit_test(snap, mx, my) {
            ManagerHit::Outside | ManagerHit::CloseButton => {
                self.drawer_open = false;
                self.dragging_slider_item = None;
                self.dragging_header = false;
                self.optimistic_slider = None;
                self.capturing_keybind = None;
                None
            }
            ManagerHit::HeaderDrag => {
                self.dragging_header = true;
                self.dragging_slider_item = None;
                self.capturing_keybind = None;
                None
            }
            ManagerHit::SidebarEntry(idx) => {
                self.selected_mod = idx;
                self.selected_item = 0;
                self.mod_scroll = 0;
                self.keybind_scroll = 0;
                self.dragging_slider_item = None;
                self.dragging_header = false;
                self.optimistic_slider = None;
                self.capturing_keybind = None;
                None
            }
            ManagerHit::PromptKeyPill(idx) => {
                self.selected_item = idx;
                self.dragging_slider_item = None;
                self.dragging_header = false;
                if let Some(m) = snap.mods.get(self.selected_mod) {
                    let prompt_idx = idx.saturating_sub(m.items.len());
                    if let Some(p) = m.prompts.get(prompt_idx) {
                        self.capturing_keybind = Some(KeybindTarget::Prompt {
                            prompt_id_hash: p.id_hash,
                            label: p.label.clone(),
                        });
                    }
                }
                None
            }
            ManagerHit::SliderTrack { idx, norm_bp } => {
                self.selected_item = idx;
                self.dragging_slider_item = Some(idx);
                self.dragging_header = false;
                self.capturing_keybind = None;
                self.slider_command_from_norm(snap, idx, norm_bp as f32 / 10_000.0)
            }
            ManagerHit::SettingItem(idx) => {
                self.selected_item = idx;
                self.dragging_slider_item = None;
                self.dragging_header = false;
                self.handle_input(OverlayInput::Activate, snap)
            }
            ManagerHit::Inside => {
                self.dragging_slider_item = None;
                self.dragging_header = false;
                self.capturing_keybind = None;
                None
            }
        }
    }

    /// Returns `(visual_changed, optional_command)` so the render loop stays idle when nothing moved.
    pub fn handle_mouse_move(
        &mut self,
        snap: &OverlaySnapshot,
        mx: i32,
        my: i32,
        left_down: bool,
    ) -> (bool, Option<OverlayCommand>) {
        if !self.drawer_open {
            self.hovered_sidebar = None;
            self.hovered_item = None;
            self.dragging_slider_item = None;
            self.dragging_header = false;
            return (false, None);
        }
        if left_down {
            if let Some(idx) = self.dragging_slider_item {
                let bar_x = (RIGHT_X + RIGHT_W - SLIDER_TRACK_X_FROM_RIGHT) as i32;
                let norm = ((mx - bar_x) as f32 / SLIDER_TRACK_W as f32).clamp(0.0, 1.0);
                let prev = self.optimistic_slider;
                let cmd = self.slider_command_from_norm(snap, idx, norm);
                let changed = prev != self.optimistic_slider;
                return (changed, if changed { cmd } else { None });
            }
        } else {
            self.dragging_slider_item = None;
            self.dragging_header = false;
        }

        let prev_side = self.hovered_sidebar;
        let prev_item = self.hovered_item;
        match self.hit_test(snap, mx, my) {
            ManagerHit::SidebarEntry(idx) => {
                self.hovered_sidebar = Some(idx);
                self.hovered_item = None;
            }
            ManagerHit::SettingItem(idx)
            | ManagerHit::PromptKeyPill(idx)
            | ManagerHit::SliderTrack { idx, .. } => {
                self.hovered_sidebar = None;
                self.hovered_item = Some(idx);
            }
            _ => {
                self.hovered_sidebar = None;
                self.hovered_item = None;
            }
        }
        (
            prev_side != self.hovered_sidebar || prev_item != self.hovered_item,
            None,
        )
    }

    fn slider_command_from_norm(
        &mut self,
        snap: &OverlaySnapshot,
        idx: usize,
        norm: f32,
    ) -> Option<OverlayCommand> {
        if self.is_inspector_selected(snap) {
            let (_, min, max, step) = *INSPECTOR_NUDGE_SPECS.get(idx)?;
            let raw = min + norm.clamp(0.0, 1.0) * (max - min);
            let snapped = (((raw - min) / step).round() * step + min).clamp(min, max);
            self.optimistic_slider = Some((INSPECTOR_SLIDER_ID_BASE + idx as u64, snapped));
            return Some(OverlayCommand::AdjustPairedNudge {
                axis: idx as u8,
                new_value: snapped,
            });
        }
        let item = snap
            .mods
            .get(self.selected_mod)
            .and_then(|m| m.items.get(idx))?;
        match &item.kind {
            OverlayItemKind::Slider { min, max, step, .. } => {
                let raw = min + norm.clamp(0.0, 1.0) * (max - min);
                let snapped = if *step > 0.0 {
                    (((raw - min) / step).round() * step + min).clamp(*min, *max)
                } else {
                    raw.clamp(*min, *max)
                };
                self.optimistic_slider = Some((item.id_hash, snapped));
                Some(OverlayCommand::AdjustSlider {
                    item_id_hash: item.id_hash,
                    label: item.label.clone(),
                    new_value: snapped,
                })
            }
            _ => None,
        }
    }

    pub fn handle_input(
        &mut self,
        input: OverlayInput,
        snap: &OverlaySnapshot,
    ) -> Option<OverlayCommand> {
        self.clamp_selection(snap);
        match input {
            OverlayInput::ToggleDrawer => {
                self.drawer_open = !self.drawer_open;
                if !self.drawer_open {
                    self.dragging_slider_item = None;
                    self.dragging_header = false;
                    self.optimistic_slider = None;
                    self.capturing_keybind = None;
                }
                None
            }
            OverlayInput::ToggleHud => {
                self.hud_visible = !self.hud_visible;
                None
            }
            OverlayInput::CloseDrawer => {
                if self.capturing_keybind.is_some() {
                    self.capturing_keybind = None;
                    return None;
                }
                self.drawer_open = false;
                self.dragging_slider_item = None;
                self.dragging_header = false;
                self.optimistic_slider = None;
                None
            }
            OverlayInput::HotReload => Some(OverlayCommand::HotReloadPacks),
            OverlayInput::NextMod if self.drawer_open => {
                let total = Self::total_sidebar_entries(snap).max(1);
                self.selected_mod = (self.selected_mod + 1) % total;
                self.selected_item = 0;
                self.mod_scroll = 0;
                self.keybind_scroll = 0;
                self.optimistic_slider = None;
                self.capturing_keybind = None;
                None
            }
            OverlayInput::PrevMod if self.drawer_open => {
                let total = Self::total_sidebar_entries(snap).max(1);
                self.selected_mod = if self.selected_mod == 0 {
                    total - 1
                } else {
                    self.selected_mod - 1
                };
                self.selected_item = 0;
                self.mod_scroll = 0;
                self.keybind_scroll = 0;
                self.optimistic_slider = None;
                self.capturing_keybind = None;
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
                    self.ensure_selected_visible(snap);
                    self.clamp_selection(snap);
                }
                None
            }
            OverlayInput::Down if self.drawer_open => {
                let count = self.current_item_count(snap);
                if count > 0 {
                    self.selected_item = (self.selected_item + 1) % count;
                    self.ensure_selected_visible(snap);
                    self.clamp_selection(snap);
                }
                None
            }
            OverlayInput::Left | OverlayInput::Right if self.drawer_open => {
                let delta_i = if input == OverlayInput::Right { 1 } else { -1 };
                let delta: f32 = delta_i as f32;
                if self.is_keybinds_selected(snap) {
                    if let Some(kb) = snap.keybinds.get(self.selected_item) {
                        if let KeybindTarget::Prompt {
                            prompt_id_hash,
                            label,
                        } = &kb.target
                        {
                            let next = cycle_prompt_key_hint(&kb.key_label, delta_i);
                            return Some(OverlayCommand::RebindPromptKey {
                                prompt_id_hash: *prompt_id_hash,
                                label: label.clone(),
                                key_hint: next.into(),
                            });
                        }
                    }
                    return None;
                }
                if self.is_inspector_selected(snap) {
                    if let Some((_, min, max, step)) = INSPECTOR_NUDGE_SPECS.get(self.selected_item)
                    {
                        let cur = self.inspector_axis_value(snap, self.selected_item);
                        let next = (cur + delta * *step).clamp(*min, *max);
                        self.optimistic_slider =
                            Some((INSPECTOR_SLIDER_ID_BASE + self.selected_item as u64, next));
                        return Some(OverlayCommand::AdjustPairedNudge {
                            axis: self.selected_item as u8,
                            new_value: next,
                        });
                    }
                    return None;
                }
                if self.is_runtime_selected(snap) {
                    if self.selected_item == 0 {
                        self.hud_visible = !self.hud_visible;
                    }
                    return None;
                }
                let m = snap.mods.get(self.selected_mod)?;
                if let Some(item) = m.items.get(self.selected_item) {
                    return match &item.kind {
                        OverlayItemKind::Toggle(_) => Some(OverlayCommand::ActivateMenuItem {
                            item_id_hash: item.id_hash,
                            label: item.label.clone(),
                        }),
                        OverlayItemKind::PluginToggle { plugin_id, enabled } => {
                            Some(OverlayCommand::SetPluginEnabled {
                                plugin_id: plugin_id.clone(),
                                title: m.title.clone(),
                                enabled: !*enabled,
                            })
                        }
                        OverlayItemKind::Slider {
                            value,
                            min,
                            max,
                            step,
                        } => {
                            let cur = self.effective_slider_value(item.id_hash, *value);
                            let st = if *step > 0.0 {
                                *step
                            } else {
                                (*max - *min) / 20.0
                            };
                            let next = (cur + delta * st).clamp(*min, *max);
                            self.optimistic_slider = Some((item.id_hash, next));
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
                    };
                }
                let prompt_idx = self.selected_item.saturating_sub(m.items.len());
                m.prompts.get(prompt_idx).map(|p| {
                    let next = cycle_prompt_key_hint(&p.input_hint, delta_i);
                    OverlayCommand::RebindPromptKey {
                        prompt_id_hash: p.id_hash,
                        label: p.label.clone(),
                        key_hint: next.into(),
                    }
                })
            }
            OverlayInput::Activate if self.drawer_open => {
                if self.is_keybinds_selected(snap) {
                    if let Some(kb) = snap.keybinds.get(self.selected_item) {
                        self.capturing_keybind = Some(kb.target.clone());
                        return None;
                    }
                    if self.selected_item == snap.keybinds.len() {
                        self.capturing_keybind = None;
                        return Some(OverlayCommand::ResetKeybinds);
                    }
                    return None;
                }
                if self.is_inspector_selected(snap) {
                    if self.selected_item == 4 {
                        self.optimistic_slider = None;
                        return Some(OverlayCommand::AdjustPairedNudge {
                            axis: 4,
                            new_value: 0.0,
                        });
                    }
                    return None;
                }
                if self.is_runtime_selected(snap) {
                    return match self.selected_item {
                        0 => {
                            self.hud_visible = !self.hud_visible;
                            None
                        }
                        1 => Some(OverlayCommand::HotReloadPacks),
                        2 => Some(OverlayCommand::TriggerNativeDump),
                        3 => Some(OverlayCommand::SaveSettings),
                        _ => None,
                    };
                }
                let m = snap.mods.get(self.selected_mod)?;
                if let Some(item) = m.items.get(self.selected_item) {
                    return match &item.kind {
                        OverlayItemKind::Toggle(_)
                        | OverlayItemKind::Action
                        | OverlayItemKind::ActionValue(_) => {
                            Some(OverlayCommand::ActivateMenuItem {
                                item_id_hash: item.id_hash,
                                label: item.label.clone(),
                            })
                        }
                        OverlayItemKind::PluginToggle { plugin_id, enabled } => {
                            Some(OverlayCommand::SetPluginEnabled {
                                plugin_id: plugin_id.clone(),
                                title: m.title.clone(),
                                enabled: !*enabled,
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
                    };
                }
                let prompt_idx = self.selected_item.saturating_sub(m.items.len());
                m.prompts.get(prompt_idx).map(|p| OverlayCommand::TriggerPrompt {
                    prompt_id_hash: p.id_hash,
                    label: p.label.clone(),
                })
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
            atomic::{AtomicBool, AtomicI32, Ordering},
            Arc, Mutex,
        },
        thread::{self, JoinHandle},
        time::Duration,
    };

    use super::{
        keybind_has_conflict, KeybindTarget, OverlayController, OverlayInput, OverlayItemKind,
        OverlaySharedState, OverlaySnapshot, FOOTER_H, HEADER_H, INSPECTOR_LOG_ROWS,
        INSPECTOR_NUDGE_SPECS, INSPECTOR_NUDGE_Y, INSPECTOR_ROW_H, MANAGER_H, MANAGER_W,
        MOD_SETTINGS_Y, MOD_VISIBLE_ROWS, PROMPT_KEY_PILL_RIGHT_START, PROMPT_KEY_PILL_W,
        RIGHT_W, RIGHT_X, RUNTIME_ACTIONS_Y, SETTING_ROW_H, SIDEBAR_LIST_Y, SIDEBAR_ROW_H,
        SIDEBAR_W, SLIDER_TRACK_W, SLIDER_TRACK_X_FROM_RIGHT,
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
    const WM_MOUSEWHEEL: u32 = 0x020A;
    const IDC_ARROW: *const u16 = 32512usize as *const u16;
    const VK_LBUTTON: i32 = 0x01;
    const SWP_FRAMECHANGED: u32 = 0x0020;
    const PM_REMOVE: u32 = 0x0001;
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

    static PENDING_WHEEL_DELTA: AtomicI32 = AtomicI32::new(0);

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
        if msg == WM_MOUSEWHEEL {
            let delta = ((w_param >> 16) as u16) as i16 as i32;
            PENDING_WHEEL_DELTA.fetch_add(delta, Ordering::AcqRel);
            return 0;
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
                    bi_height: -(height as i32),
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

        /// Fast solid premultiplied BGRA fill (zero blending overhead for base backgrounds).
        fn fill_solid(&mut self, r: u8, g: u8, b: u8, a: u8) {
            let a_u = u32::from(a);
            let pr = (u32::from(r) * a_u + 127) / 255;
            let pg = (u32::from(g) * a_u + 127) / 255;
            let pb = (u32::from(b) * a_u + 127) / 255;
            let val = (a_u << 24) | (pr << 16) | (pg << 8) | pb;
            self.pixels_mut().fill(val);
        }

        #[allow(clippy::too_many_arguments)]
        fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, r: u8, g: u8, b: u8, a: u8) {
            let x_end = (x + w).min(self.width);
            let y_end = (y + h).min(self.height);
            if x >= x_end || y >= y_end {
                return;
            }
            let a_u = u32::from(a);
            let pr = (u32::from(r) * a_u + 127) / 255;
            let pg = (u32::from(g) * a_u + 127) / 255;
            let pb = (u32::from(b) * a_u + 127) / 255;
            let stride = self.width;
            let px = self.pixels_mut();
            if a == 255 {
                let solid = (255u32 << 24) | (pr << 16) | (pg << 8) | pb;
                for row in y..y_end {
                    let base = row * stride;
                    px[base + x..base + x_end].fill(solid);
                }
                return;
            }
            let inv_a = 255 - a_u;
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
            let s_stride = scratch.width;
            let s_px = scratch.pixels_mut();
            for row in 0..sh {
                let row_start = row * s_stride;
                s_px[row_start..row_start + sw].fill(0);
            }

            let prev_font = SelectObject(scratch.dc, font);
            let _ = SetBkMode(scratch.dc, TRANSPARENT_BK);
            let _ = SetTextColor(scratch.dc, 0x00FF_FFFF);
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
        capture_prev: [bool; 256],
    }

    /// Candidate Windows Virtual-Keys accepted during live "Press any key..." capture.
    const CAPTURE_VKS: &[u16] = &[
        0x1B, // Esc (cancel)
        0x08, // Backspace (reset prompt -> Auto)
        0x2E, // Delete (reset prompt -> Auto)
        0x2D, 0x24, 0x23, 0x21, 0x22, // Insert, Home, End, PgUp, PgDn
        // F1..F12
        0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x7B,
        // 0..9
        0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39,
        // A..Z
        0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x4B, 0x4C, 0x4D,
        0x4E, 0x4F, 0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A,
        // Numpad 0..9
        0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
        // Punctuation / OEM (<, >, `, -, =, [, ], \, ;, ', /)
        0xBC, 0xBE, 0xC0, 0xBD, 0xBB, 0xDB, 0xDD, 0xDC, 0xBA, 0xDE, 0xBF,
    ];

    impl KeyEdgeState {
        fn new() -> Self {
            Self {
                prev: [false; 11],
                capture_prev: [false; 256],
            }
        }

        fn key_table(overlay_keys: [u16; 3]) -> [(i32, OverlayInput); 11] {
            let drawer = if overlay_keys[0] != 0 {
                i32::from(overlay_keys[0])
            } else {
                VK_F9
            };
            let hud = if overlay_keys[1] != 0 {
                i32::from(overlay_keys[1])
            } else {
                VK_F10
            };
            let reload = if overlay_keys[2] != 0 {
                i32::from(overlay_keys[2])
            } else {
                VK_F5
            };
            [
                (drawer, OverlayInput::ToggleDrawer),
                (hud, OverlayInput::ToggleHud),
                (VK_ESCAPE, OverlayInput::CloseDrawer),
                (VK_TAB, OverlayInput::NextMod),
                (VK_UP, OverlayInput::Up),
                (VK_DOWN, OverlayInput::Down),
                (VK_LEFT, OverlayInput::Left),
                (VK_RIGHT, OverlayInput::Right),
                (VK_RETURN, OverlayInput::Activate),
                (reload, OverlayInput::HotReload),
                (0x08, OverlayInput::CloseDrawer),
            ]
        }

        fn poll(&mut self, overlay_keys: [u16; 3]) -> Vec<OverlayInput> {
            let table = Self::key_table(overlay_keys);
            let mut out = Vec::new();
            for (i, &(vk, inp)) in table.iter().enumerate() {
                let down = (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0;
                if down && !self.prev[i] {
                    out.push(inp);
                }
                self.prev[i] = down;
            }
            out
        }

        /// Snapshot currently held capture keys so Enter/Click doesn't immediately re-trigger.
        fn prime_capture(&mut self) {
            for &vk in CAPTURE_VKS {
                let down = (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000) != 0;
                self.capture_prev[vk as usize] = down;
            }
        }

        /// Poll rising edge of any candidate key while in live keybind capture mode.
        fn poll_capture_vk(&mut self) -> Option<u16> {
            let mut captured = None;
            for &vk in CAPTURE_VKS {
                let down = (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000) != 0;
                if down && !self.capture_prev[vk as usize] && captured.is_none() {
                    captured = Some(vk);
                }
                self.capture_prev[vk as usize] = down;
            }
            captured
        }

        /// Lightweight idle poll: only checks bound Drawer, HUD, and Hot-Reload keys when closed.
        fn poll_idle_hotkeys(&mut self, overlay_keys: [u16; 3]) -> Vec<OverlayInput> {
            let table = Self::key_table(overlay_keys);
            let mut out = Vec::new();
            for &i in &[0usize, 1, 9] {
                let (vk, inp) = table[i];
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

    unsafe fn set_window_mode(
        hwnd: Hwnd,
        ex_style: isize,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        activate: bool,
    ) {
        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style);
        let flags = if activate {
            SWP_FRAMECHANGED
        } else {
            SWP_NOACTIVATE | SWP_FRAMECHANGED
        };
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, flags);
    }

    fn run_overlay_loop(shared: Arc<Mutex<OverlaySharedState>>, shutdown: Arc<AtomicBool>) {
        unsafe {
            let hinst = GetModuleHandleW(core::ptr::null());
            let class_name = wide_null("BacklotOverlayClass_v2");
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

            let ex_passthrough = (WS_EX_TOPMOST
                | WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE) as isize;
            let ex_interactive = (WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW) as isize;

            let title = wide_null("Backlot Mod Manager");
            // On-demand HWND: keep `hwnd` completely null during gameplay so Windows DWM never
            // drops Vulkan/DX12 Independent Flip (DirectFlip/MPO) due to a layered popup window.
            let mut hwnd: Hwnd = core::ptr::null_mut();

            let font_title = create_font(17, 700);
            let font_section = create_font(12, 700);
            let font_body = create_font(14, 500);
            let font_small = create_font(12, 400);
            let Some(mut scratch) = DibSurface::new(600, 48) else {
                return;
            };

            let mut canvas: Option<DibSurface> = None;
            let mut ctrl = OverlayController::default();
            let mut keys = KeyEdgeState::new();
            let mut is_shown = false;
            let mut interactive_mode = false;
            let mut prev_lbtn = false;
            let mut last_drag_screen_pt: Option<(i32, i32)> = None;
            let mut last_game_hwnd: Hwnd = core::ptr::null_mut();
            let mut last_render_tick_bucket: u64 = u64::MAX;
            let mut last_rendered_toast: Option<String> = None;
            let mut last_rendered_mods_sig: usize = 0;
            let mut dirty = true;
            let self_pid = GetCurrentProcessId();

            let destroy_hwnd = |hwnd: &mut Hwnd,
                                canvas: &mut Option<DibSurface>,
                                is_shown: &mut bool,
                                interactive_mode: &mut bool,
                                restore_fg: Hwnd| {
                let was_interactive = *interactive_mode;
                if !hwnd.is_null() {
                    let _ = DestroyWindow(*hwnd);
                    *hwnd = core::ptr::null_mut();
                }
                *canvas = None;
                *is_shown = false;
                *interactive_mode = false;
                if was_interactive && !restore_fg.is_null() {
                    let _ = SetForegroundWindow(restore_fg);
                }
            };

            while !shutdown.load(Ordering::Acquire) {
                if !hwnd.is_null() {
                    let mut msg = Msg::default();
                    while PeekMessageW(&mut msg, core::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        let _ = TranslateMessage(&msg);
                        let _ = DispatchMessageW(&msg);
                    }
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
                    ctrl.drawer_open = false;
                    ctrl.dragging_slider_item = None;
                    ctrl.optimistic_slider = None;
                    destroy_hwnd(
                        &mut hwnd,
                        &mut canvas,
                        &mut is_shown,
                        &mut interactive_mode,
                        core::ptr::null_mut(),
                    );
                    {
                        let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
                        guard.overlay_visible = false;
                    }
                    prev_lbtn = false;
                    dirty = true;
                    thread::sleep(Duration::from_millis(80));
                    continue;
                }

                // If the user clicked directly onto the game outside our compact 780x520 panel,
                // close the drawer gracefully and destroy the layered window immediately.
                if interactive_mode && fg != hwnd {
                    ctrl.drawer_open = false;
                }

                // Fast zero-window, zero-allocation idle path when both Mod Manager and HUD are closed.
                if !ctrl.drawer_open && !ctrl.hud_visible {
                    if !hwnd.is_null() {
                        ctrl.hovered_sidebar = None;
                        ctrl.hovered_item = None;
                        ctrl.dragging_slider_item = None;
                        destroy_hwnd(
                            &mut hwnd,
                            &mut canvas,
                            &mut is_shown,
                            &mut interactive_mode,
                            last_game_hwnd,
                        );
                    }
                    let idle_keys = shared
                        .try_lock()
                        .map(|g| g.snapshot.overlay_keys)
                        .unwrap_or([
                            super::DEFAULT_VK_DRAWER,
                            super::DEFAULT_VK_HUD,
                            super::DEFAULT_VK_RELOAD,
                        ]);
                    let idle_events = keys.poll_idle_hotkeys(idle_keys);
                    let mut triggered_cmd = None;
                    for ev in idle_events {
                        match ev {
                            OverlayInput::ToggleDrawer => {
                                ctrl.drawer_open = true;
                                dirty = true;
                            }
                            OverlayInput::ToggleHud => {
                                ctrl.hud_visible = true;
                                dirty = true;
                            }
                            OverlayInput::HotReload => {
                                triggered_cmd = Some(super::OverlayCommand::HotReloadPacks);
                            }
                            _ => {}
                        }
                    }
                    if triggered_cmd.is_some() || ctrl.drawer_open || ctrl.hud_visible {
                        let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
                        if let Some(cmd) = triggered_cmd {
                            guard.push_command_coalesced(cmd);
                        }
                        if ctrl.drawer_open || ctrl.hud_visible {
                            guard.overlay_visible = true;
                            guard.force_snapshot_refresh = true;
                        }
                    }
                    if !ctrl.drawer_open && !ctrl.hud_visible {
                        thread::sleep(Duration::from_millis(50));
                        continue;
                    }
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
                let gw = (game_rect.right - game_rect.left).max(400);
                let gh = (game_rect.bottom - game_rect.top).max(300);

                let (snap, toast) = {
                    let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
                    guard.overlay_visible = ctrl.drawer_open || ctrl.hud_visible;
                    (
                        guard.snapshot.clone(),
                        guard.active_toast().map(str::to_string),
                    )
                };

                // Clear optimistic override once runtime catches up (and not actively dragging).
                if ctrl.dragging_slider_item.is_none() {
                    if let Some((oid, oval)) = ctrl.optimistic_slider {
                        let synced = snap.mods.iter().any(|m| {
                            m.items.iter().any(|it| {
                                it.id_hash == oid
                                    && matches!(
                                        it.kind,
                                        OverlayItemKind::Slider { value, .. }
                                            if (value - oval).abs() < 1e-4
                                    )
                            })
                        });
                        if synced {
                            ctrl.optimistic_slider = None;
                        }
                    }
                }

                let mut cmds = Vec::new();
                let was_capturing = ctrl.capturing_keybind.is_some();
                if was_capturing {
                    if let Some(vk) = keys.poll_capture_vk() {
                        dirty = true;
                        if let Some(cmd) = ctrl.handle_captured_vk(vk) {
                            cmds.push(cmd);
                        }
                        // Resync normal navigation key edge state after leaving capture mode.
                        let _ = keys.poll(snap.overlay_keys);
                    }
                } else {
                    let key_events = if ctrl.drawer_open {
                        keys.poll(snap.overlay_keys)
                    } else {
                        keys.poll_idle_hotkeys(snap.overlay_keys)
                    };
                    for ev in key_events {
                        dirty = true;
                        if let Some(cmd) = ctrl.handle_input(ev, &snap) {
                            cmds.push(cmd);
                        }
                    }
                    if ctrl.capturing_keybind.is_some() {
                        keys.prime_capture();
                    }
                }

                // Compute exact compact panel rect (only as large as the visible panel!).
                let (mut win_x, mut win_y, win_w, win_h) = if ctrl.drawer_open {
                    let pw = (MANAGER_W as i32).min(gw - 24);
                    let ph = (MANAGER_H as i32).min(gh - 24);
                    let base_x = game_rect.left + (gw - pw) / 2;
                    let base_y = game_rect.top + (gh - ph) / 2;
                    let min_x = game_rect.left + 8;
                    let max_x = (game_rect.right - pw - 8).max(min_x);
                    let min_y = game_rect.top + 8;
                    let max_y = (game_rect.bottom - ph - 8).max(min_y);
                    let px = (base_x + ctrl.window_offset.0).clamp(min_x, max_x);
                    let py = (base_y + ctrl.window_offset.1).clamp(min_y, max_y);
                    (px, py, pw as usize, ph as usize)
                } else if ctrl.hud_visible {
                    // Compact Rockstar-native bottom-right prompt + meter HUD bar
                    let pw = 360usize;
                    let meter_count = snap.hud_meters.len().min(3);
                    let toast_h = if toast.is_some() { 26 } else { 0 };
                    let ph = 38 + meter_count * 28 + toast_h;
                    let px = game_rect.right - (pw as i32) - 28;
                    let py = game_rect.bottom - (ph as i32) - 52;
                    (px, py, pw, ph)
                } else {
                    (0, 0, 0, 0)
                };

                if win_w == 0 || win_h == 0 {
                    if !cmds.is_empty() {
                        let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
                        for c in cmds {
                            guard.push_command_coalesced(c);
                        }
                        guard.overlay_visible = false;
                    }
                    ctrl.hovered_sidebar = None;
                    ctrl.hovered_item = None;
                    ctrl.dragging_slider_item = None;
                    destroy_hwnd(
                        &mut hwnd,
                        &mut canvas,
                        &mut is_shown,
                        &mut interactive_mode,
                        last_game_hwnd,
                    );
                    thread::sleep(Duration::from_millis(50));
                    continue;
                }

                // Lazily create the Win32 layered window only while F9 or F10 is open.
                if hwnd.is_null() {
                    let initial_ex = if ctrl.drawer_open {
                        ex_interactive
                    } else {
                        ex_passthrough
                    };
                    hwnd = CreateWindowExW(
                        initial_ex as u32,
                        class_name.as_ptr(),
                        title.as_ptr(),
                        WS_POPUP,
                        win_x,
                        win_y,
                        win_w as i32,
                        win_h as i32,
                        core::ptr::null_mut(),
                        core::ptr::null_mut(),
                        hinst,
                        core::ptr::null_mut(),
                    );
                    if hwnd.is_null() {
                        thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    is_shown = false;
                    interactive_mode = false;
                    dirty = true;
                }

                // Handle transitions between interactive F9 Mod Manager and click-through HUD.
                if ctrl.drawer_open && !interactive_mode {
                    set_window_mode(
                        hwnd,
                        ex_interactive,
                        win_x,
                        win_y,
                        win_w as i32,
                        win_h as i32,
                        true,
                    );
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    let _ = ClipCursor(core::ptr::null());
                    let _ = SetForegroundWindow(hwnd);
                    is_shown = true;
                    interactive_mode = true;
                    dirty = true;
                    prev_lbtn = (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) != 0;
                } else if !ctrl.drawer_open && interactive_mode {
                    set_window_mode(hwnd, ex_passthrough, win_x, win_y, win_w as i32, win_h as i32, false);
                    interactive_mode = false;
                    ctrl.hovered_sidebar = None;
                    ctrl.hovered_item = None;
                    ctrl.dragging_slider_item = None;
                    dirty = true;
                    if !last_game_hwnd.is_null() {
                        let _ = SetForegroundWindow(last_game_hwnd);
                    }
                }

                if interactive_mode {
                    let _ = ClipCursor(core::ptr::null());
                    // Drain any accumulated mouse-wheel notches captured by overlay_wnd_proc.
                    let wheel = PENDING_WHEEL_DELTA.swap(0, Ordering::AcqRel);
                    if wheel != 0 {
                        let notches = -(wheel / 120);
                        let rows = if notches == 0 {
                            if wheel > 0 { -1 } else { 1 }
                        } else {
                            notches
                        };
                        if ctrl.handle_scroll(&snap, rows) {
                            dirty = true;
                        }
                    }

                    let mut screen_pt = Point::default();
                    if GetCursorPos(&mut screen_pt) != 0 {
                        let mut pt = screen_pt;
                        if ScreenToClient(hwnd, &mut pt) != 0 {
                            let lbtn = (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) != 0;
                            if lbtn && !prev_lbtn {
                                dirty = true;
                                let prev_cap = ctrl.capturing_keybind.is_some();
                                if let Some(cmd) = ctrl.handle_mouse_down(&snap, pt.x, pt.y) {
                                    cmds.push(cmd);
                                }
                                if ctrl.dragging_header {
                                    last_drag_screen_pt = Some((screen_pt.x, screen_pt.y));
                                } else {
                                    last_drag_screen_pt = None;
                                }
                                if !prev_cap && ctrl.capturing_keybind.is_some() {
                                    keys.prime_capture();
                                }
                            } else if lbtn && ctrl.dragging_header {
                                if let Some((lx, ly)) = last_drag_screen_pt {
                                    let dx = screen_pt.x - lx;
                                    let dy = screen_pt.y - ly;
                                    if ctrl.apply_window_drag(dx, dy) {
                                        let pw = win_w as i32;
                                        let ph = win_h as i32;
                                        let base_x = game_rect.left + (gw - pw) / 2;
                                        let base_y = game_rect.top + (gh - ph) / 2;
                                        let min_x = game_rect.left + 8;
                                        let max_x = (game_rect.right - pw - 8).max(min_x);
                                        let min_y = game_rect.top + 8;
                                        let max_y = (game_rect.bottom - ph - 8).max(min_y);
                                        win_x = (base_x + ctrl.window_offset.0).clamp(min_x, max_x);
                                        win_y = (base_y + ctrl.window_offset.1).clamp(min_y, max_y);
                                        dirty = true;
                                    }
                                }
                                last_drag_screen_pt = Some((screen_pt.x, screen_pt.y));
                            } else {
                                if !lbtn {
                                    ctrl.dragging_header = false;
                                    last_drag_screen_pt = None;
                                }
                                let (vis_changed, cmd) =
                                    ctrl.handle_mouse_move(&snap, pt.x, pt.y, lbtn);
                                if vis_changed {
                                    dirty = true;
                                }
                                if let Some(c) = cmd {
                                    cmds.push(c);
                                }
                            }
                            prev_lbtn = lbtn;

                            if !ctrl.drawer_open {
                                last_drag_screen_pt = None;
                                if !ctrl.hud_visible {
                                    destroy_hwnd(
                                        &mut hwnd,
                                        &mut canvas,
                                        &mut is_shown,
                                        &mut interactive_mode,
                                        last_game_hwnd,
                                    );
                                } else {
                                    set_window_mode(
                                        hwnd,
                                        ex_passthrough,
                                        win_x,
                                        win_y,
                                        win_w as i32,
                                        win_h as i32,
                                        false,
                                    );
                                    interactive_mode = false;
                                    dirty = true;
                                    if !last_game_hwnd.is_null() {
                                        let _ = SetForegroundWindow(last_game_hwnd);
                                    }
                                }
                            }
                        }
                    }
                } else {
                    PENDING_WHEEL_DELTA.store(0, Ordering::Release);
                    last_drag_screen_pt = None;
                }

                if !cmds.is_empty() {
                    let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
                    for c in cmds {
                        guard.push_command_coalesced(c);
                    }
                }

                if hwnd.is_null() {
                    thread::sleep(Duration::from_millis(50));
                    continue;
                }

                // Refresh at 2 Hz while the Inspector or Backlot Runtime pane is open.
                // When showing the gameplay F10 HUD, redraw strictly on actual HUD meter/prompt/toast changes
                // so Windows DWM / Vulkan DirectFlip is never poked unnecessarily.
                let tick_bucket = if ctrl.drawer_open
                    && (ctrl.is_runtime_selected(&snap) || ctrl.is_inspector_selected(&snap))
                {
                    snap.tick / 10
                } else {
                    last_render_tick_bucket
                };
                let meters_sig = snap
                    .hud_meters
                    .iter()
                    .map(|m| (m.value_norm.clamp(0.0, 1.0) * 100.0).round() as usize)
                    .fold(snap.hud_meters.len(), |acc, v| acc.wrapping_mul(131).wrapping_add(v));
                let kb_sig = snap
                    .keybinds
                    .iter()
                    .fold(snap.keybinds.len(), |acc, k| {
                        let kh = k
                            .key_label
                            .bytes()
                            .fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
                        acc.wrapping_mul(131).wrapping_add(kh)
                    })
                    .wrapping_add(
                        usize::from(snap.overlay_keys[0])
                            .wrapping_mul(17)
                            .wrapping_add(usize::from(snap.overlay_keys[1]).wrapping_mul(29))
                            .wrapping_add(usize::from(snap.overlay_keys[2]).wrapping_mul(43)),
                    );
                let mods_sig = snap
                    .mods
                    .iter()
                    .map(|m| m.items.len() + m.prompts.len() * 7 + usize::from(m.healthy) * 19)
                    .sum::<usize>()
                    .wrapping_mul(31)
                    .wrapping_add(meters_sig)
                    .wrapping_add(snap.prompts.len().wrapping_mul(17))
                    .wrapping_add(kb_sig)
                    .wrapping_add(
                        (snap.inspector.focused_handle as usize)
                            .wrapping_mul(23)
                            .wrapping_add(snap.inspector.recent_logs.len().wrapping_mul(41)),
                    );
                if tick_bucket != last_render_tick_bucket
                    || toast != last_rendered_toast
                    || mods_sig != last_rendered_mods_sig
                {
                    dirty = true;
                    last_render_tick_bucket = tick_bucket;
                    last_rendered_toast = toast.clone();
                    last_rendered_mods_sig = mods_sig;
                }

                let need_realloc = canvas
                    .as_ref()
                    .is_none_or(|c| c.width != win_w || c.height != win_h);
                if need_realloc {
                    canvas = DibSurface::new(win_w, win_h);
                    dirty = true;
                }

                if dirty {
                    if let Some(surf) = canvas.as_mut() {
                        if ctrl.drawer_open {
                            render_mod_manager(
                                surf,
                                &mut scratch,
                                font_title,
                                font_section,
                                font_body,
                                font_small,
                                &snap,
                                &ctrl,
                                toast.as_deref(),
                            );
                        } else if ctrl.hud_visible {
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

                        let dst_pt = Point { x: win_x, y: win_y };
                        let src_pt = Point { x: 0, y: 0 };
                        let size = Size {
                            cx: win_w as i32,
                            cy: win_h as i32,
                        };
                        let blend = BlendFunction {
                            blend_op: AC_SRC_OVER,
                            blend_flags: 0,
                            source_constant_alpha: 255,
                            alpha_format: AC_SRC_ALPHA,
                        };

                        if !is_shown {
                            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                            let _ = SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                0,
                                0,
                                0,
                                0,
                                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                            );
                            is_shown = true;
                        }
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
                    }
                    dirty = false;
                }

                // 120 Hz while dragging a slider, 60 Hz while drawer is open, 20 Hz when HUD-only.
                let sleep_ms = if ctrl.dragging_slider_item.is_some() {
                    8
                } else if ctrl.drawer_open {
                    16
                } else {
                    50
                };
                thread::sleep(Duration::from_millis(sleep_ms));
            }

            drop(canvas);
            drop(scratch);
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_section);
            let _ = DeleteObject(font_body);
            let _ = DeleteObject(font_small);
            if !hwnd.is_null() {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_keycap_hint(
        surf: &mut DibSurface,
        scratch: &mut DibSurface,
        font_small: Hfont,
        right_edge_x: usize,
        y: usize,
        label: &str,
        key: &str,
    ) -> usize {
        let key_w = (key.len() * 8 + 10).max(20);
        let label_w = (label.len() * 7 + 8).min(150);
        let key_x = right_edge_x.saturating_sub(key_w);
        let label_x = key_x.saturating_sub(label_w + 4);
        // White keycap badge with dark black key letter (Rockstar native prompt style)
        surf.fill_rect(key_x, y + 2, key_w, 17, 240, 236, 228, 255);
        surf.draw_text(
            scratch,
            font_small,
            key,
            key_x + 4,
            y + 1,
            key_w.saturating_sub(8),
            19,
            14,
            14,
            14,
            false,
        );
        surf.draw_text(
            scratch,
            font_small,
            label,
            label_x,
            y + 1,
            label_w,
            19,
            238,
            234,
            226,
            true,
        );
        label_x.saturating_sub(14)
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn render_hud_pill(
        surf: &mut DibSurface,
        scratch: &mut DibSurface,
        _font_title: Hfont,
        font_body: Hfont,
        font_small: Hfont,
        snap: &OverlaySnapshot,
        toast: Option<&str>,
    ) {
        let w = surf.width;
        let h = surf.height;
        // Subtle matte scrim so white text & keycaps stay crisp over bright sky/snow
        surf.fill_solid(10, 10, 12, 172);
        surf.fill_rect(0, 0, w, 1, 90, 82, 76, 180);
        surf.fill_rect(0, h.saturating_sub(1), w, 1, 90, 82, 76, 180);

        let mut cy = 6usize;
        for meter in snap.hud_meters.iter().take(3) {
            let pct = (meter.value_norm.clamp(0.0, 1.0) * 100.0).round() as u32;
            surf.draw_text(
                scratch,
                font_small,
                &meter.label,
                10,
                cy,
                w.saturating_sub(70),
                15,
                232,
                228,
                220,
                false,
            );
            surf.draw_text(
                scratch,
                font_small,
                &format!("{pct}%"),
                w.saturating_sub(54),
                cy,
                44,
                15,
                224,
                184,
                112,
                true,
            );
            let bar_w = w.saturating_sub(20);
            let fill_w = ((bar_w as f32) * meter.value_norm.clamp(0.0, 1.0)) as usize;
            surf.fill_rect(10, cy + 17, bar_w, 4, 48, 44, 42, 220);
            if fill_w > 0 {
                surf.fill_rect(10, cy + 17, fill_w, 4, 196, 36, 36, 255);
            }
            cy += 28;
        }

        if let Some(msg) = toast {
            surf.draw_text(
                scratch,
                font_body,
                msg,
                10,
                cy,
                w.saturating_sub(20),
                20,
                242,
                236,
                226,
                true,
            );
            cy += 24;
        }

        // Bottom-right Rockstar-style keycap prompt strip
        let mut rx = w.saturating_sub(10);
        rx = draw_keycap_hint(surf, scratch, font_small, rx, cy + 2, "Mods", "F9");
        if let Some(p) = snap.prompts.first() {
            let _ = draw_keycap_hint(
                surf,
                scratch,
                font_small,
                rx,
                cy + 2,
                &p.label,
                &p.input_hint,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn render_mod_manager(
        surf: &mut DibSurface,
        scratch: &mut DibSurface,
        font_title: Hfont,
        font_section: Hfont,
        font_body: Hfont,
        font_small: Hfont,
        snap: &OverlaySnapshot,
        ctrl: &OverlayController,
        toast: Option<&str>,
    ) {
        let w = surf.width;
        let h = surf.height;

        // Warm dark editorial charcoal background (harmonizes with RDR2 pause screen & GTA VI)
        surf.fill_solid(15, 14, 14, 242);
        surf.stroke_rect(0, 0, w, h, 88, 78, 70, 245);
        // Crimson top accent bar
        surf.fill_rect(0, 0, w, 3, 196, 36, 36, 255);

        // Header bar
        surf.fill_rect(1, 3, w - 2, HEADER_H - 3, 21, 19, 19, 255);
        surf.fill_rect(1, HEADER_H - 1, w - 2, 1, 64, 58, 54, 255);
        surf.draw_text(
            scratch,
            font_title,
            "BACKLOT MOD MANAGER",
            16,
            11,
            240,
            24,
            244,
            238,
            228,
            false,
        );
        let right_hdr = toast.unwrap_or(&snap.game_build);
        let (hr, hg, hb) = if toast.is_some() {
            (110, 215, 155)
        } else {
            (176, 168, 158)
        };
        surf.draw_text(
            scratch,
            font_small,
            right_hdr,
            260,
            13,
            w.saturating_sub(312),
            20,
            hr,
            hg,
            hb,
            true,
        );
        // Clickable [X] close button
        surf.fill_rect(w.saturating_sub(38), 11, 26, 24, 48, 42, 40, 255);
        surf.stroke_rect(w.saturating_sub(38), 11, 26, 24, 96, 86, 80, 255);
        surf.draw_text(
            scratch,
            font_body,
            "X",
            w.saturating_sub(30),
            12,
            14,
            22,
            240,
            234,
            224,
            false,
        );

        // Left sidebar column
        surf.fill_rect(1, HEADER_H, SIDEBAR_W - 1, h - HEADER_H - FOOTER_H, 19, 18, 18, 255);
        surf.fill_rect(SIDEBAR_W, HEADER_H, 1, h - HEADER_H - FOOTER_H, 60, 54, 50, 255);
        surf.draw_text(
            scratch,
            font_section,
            &format!("INSTALLED MODS ({})", snap.mods.len()),
            14,
            HEADER_H + 10,
            SIDEBAR_W - 24,
            18,
            196,
            162,
            104,
            false,
        );

        let total_entries = OverlayController::total_sidebar_entries(snap);
        for idx in 0..total_entries {
            let ry = SIDEBAR_LIST_Y + idx * SIDEBAR_ROW_H;
            if ry + SIDEBAR_ROW_H > h - FOOTER_H - 4 {
                break;
            }
            let selected = idx == ctrl.selected_mod;
            let hovered = ctrl.hovered_sidebar == Some(idx);
            if selected {
                surf.fill_rect(8, ry, SIDEBAR_W - 16, SIDEBAR_ROW_H - 4, 44, 34, 34, 255);
                surf.fill_rect(8, ry, 3, SIDEBAR_ROW_H - 4, 204, 38, 38, 255);
            } else if hovered {
                surf.fill_rect(8, ry, SIDEBAR_W - 16, SIDEBAR_ROW_H - 4, 32, 29, 28, 255);
            }

            let (title, sub, dot_rgb) = if let Some(m) = snap.mods.get(idx) {
                let dot = if m.healthy {
                    (92, 204, 138)
                } else if m.kind_badge == "DISABLED" {
                    (124, 120, 116)
                } else {
                    (226, 72, 72)
                };
                (m.title.as_str(), m.subtitle.as_str(), dot)
            } else if idx == snap.mods.len() {
                ("Keybinds", "Overlay, Prompts & Hotkeys", (126, 178, 228))
            } else if idx == snap.mods.len() + 1 {
                let has_errs = snap.inspector.recent_logs.iter().any(|(lvl, _)| *lvl >= 2);
                let dot = if has_errs {
                    (236, 118, 86)
                } else {
                    (122, 214, 186)
                };
                ("Inspector & Logs", "Live NPC, Alignment & Lua", dot)
            } else {
                let dot = if snap.selftest_passed {
                    (204, 166, 98)
                } else {
                    (226, 72, 72)
                };
                ("Backlot Runtime", "Platform & Diagnostics", dot)
            };

            surf.fill_rect(18, ry + 13, 6, 6, dot_rgb.0, dot_rgb.1, dot_rgb.2, 255);
            surf.draw_text(
                scratch,
                font_body,
                title,
                30,
                ry + 4,
                SIDEBAR_W - 44,
                19,
                244,
                238,
                228,
                false,
            );
            surf.draw_text(
                scratch,
                font_small,
                sub,
                30,
                ry + 22,
                SIDEBAR_W - 44,
                15,
                152,
                144,
                136,
                false,
            );
        }

        // Right detail & settings pane
        if ctrl.is_keybinds_selected(snap) {
            render_keybinds_pane(
                surf,
                scratch,
                font_title,
                font_section,
                font_body,
                font_small,
                snap,
                ctrl,
            );
        } else if ctrl.is_inspector_selected(snap) {
            render_inspector_pane(
                surf,
                scratch,
                font_title,
                font_section,
                font_body,
                font_small,
                snap,
                ctrl,
            );
        } else if ctrl.is_runtime_selected(snap) {
            render_runtime_pane(
                surf,
                scratch,
                font_title,
                font_section,
                font_body,
                font_small,
                snap,
                ctrl,
            );
        } else if let Some(m) = snap.mods.get(ctrl.selected_mod) {
            render_mod_detail_pane(
                surf,
                scratch,
                font_title,
                font_section,
                font_body,
                font_small,
                snap,
                m,
                ctrl,
            );
        }

        // Footer bar with Rockstar-style white keycap legend
        let foot_y = h - FOOTER_H;
        surf.fill_rect(1, foot_y, w - 2, FOOTER_H - 1, 14, 13, 13, 255);
        surf.fill_rect(1, foot_y, w - 2, 1, 76, 68, 62, 255);
        let mut rx = w.saturating_sub(12);
        if ctrl.capturing_keybind.is_some() {
            rx = draw_keycap_hint(surf, scratch, font_small, rx, foot_y + 4, "Cancel", "ESC");
            rx = draw_keycap_hint(surf, scratch, font_small, rx, foot_y + 4, "Auto", "DEL");
            surf.draw_text(
                scratch,
                font_small,
                "Press any key to bind...",
                14,
                foot_y + 7,
                rx.saturating_sub(24),
                16,
                244,
                194,
                98,
                false,
            );
        } else {
            let hud_key = super::vk_display_name(snap.overlay_keys[1]).to_ascii_uppercase();
            let reload_key = super::vk_display_name(snap.overlay_keys[2]).to_ascii_uppercase();
            rx = draw_keycap_hint(surf, scratch, font_small, rx, foot_y + 4, "Back", "ESC");
            rx = draw_keycap_hint(surf, scratch, font_small, rx, foot_y + 4, "HUD", &hud_key);
            rx = draw_keycap_hint(surf, scratch, font_small, rx, foot_y + 4, "Reload", &reload_key);
            let _ = draw_keycap_hint(surf, scratch, font_small, rx, foot_y + 4, "Select", "ENTER");
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn render_mod_detail_pane(
        surf: &mut DibSurface,
        scratch: &mut DibSurface,
        font_title: Hfont,
        font_section: Hfont,
        font_body: Hfont,
        font_small: Hfont,
        snap: &OverlaySnapshot,
        m: &super::OverlayModEntry,
        ctrl: &OverlayController,
    ) {
        let rx = RIGHT_X;
        let rw = RIGHT_W;
        let top = HEADER_H + 14;

        // Mod details summary card
        surf.fill_rect(rx, top, rw, 98, 24, 22, 22, 255);
        surf.stroke_rect(rx, top, rw, 98, 62, 56, 52, 255);
        surf.draw_text(
            scratch,
            font_title,
            &m.title,
            rx + 14,
            top + 8,
            rw - 130,
            24,
            246,
            240,
            230,
            false,
        );
        let (br, bg, bb) = if m.healthy {
            (92, 204, 138)
        } else {
            (226, 72, 72)
        };
        surf.draw_text(
            scratch,
            font_section,
            &m.kind_badge,
            rx + rw - 116,
            top + 10,
            102,
            20,
            br,
            bg,
            bb,
            true,
        );

        let mut dy = top + 36;
        for line in m.detail_lines.iter().take(3) {
            surf.draw_text(
                scratch,
                font_small,
                line,
                rx + 14,
                dy,
                rw - 28,
                18,
                178,
                170,
                160,
                false,
            );
            dy += 19;
        }

        let total_rows = m.items.len() + m.prompts.len();
        let hdr_txt = if total_rows > MOD_VISIBLE_ROWS {
            format!(
                "MOD SETTINGS ({}-{} OF {})",
                ctrl.mod_scroll + 1,
                (ctrl.mod_scroll + MOD_VISIBLE_ROWS).min(total_rows),
                total_rows
            )
        } else {
            "MOD SETTINGS".to_string()
        };
        // Settings section header
        surf.draw_text(
            scratch,
            font_section,
            &hdr_txt,
            rx,
            MOD_SETTINGS_Y - 22,
            280,
            18,
            196,
            162,
            104,
            false,
        );

        let mut cy = MOD_SETTINGS_Y;
        if total_rows == 0 {
            surf.draw_text(
                scratch,
                font_body,
                "This mod has no configurable settings.",
                rx + 8,
                cy + 6,
                rw - 16,
                22,
                150,
                142,
                134,
                false,
            );
            cy += 36;
        } else {
            let start = ctrl.mod_scroll.min(total_rows);
            let end = (start + MOD_VISIBLE_ROWS).min(total_rows);
            for row_idx in start..end {
                if cy + SETTING_ROW_H > surf.height - FOOTER_H - 8 {
                    break;
                }
                let selected = row_idx == ctrl.selected_item;
                let hovered = ctrl.hovered_item == Some(row_idx);
                if selected {
                    surf.fill_rect(rx, cy, rw, SETTING_ROW_H - 4, 42, 34, 34, 255);
                    surf.fill_rect(rx, cy, 3, SETTING_ROW_H - 4, 204, 38, 38, 255);
                } else if hovered {
                    surf.fill_rect(rx, cy, rw, SETTING_ROW_H - 4, 30, 28, 27, 255);
                }

                if let Some(item) = m.items.get(row_idx) {
                    surf.draw_text(
                        scratch,
                        font_body,
                        &item.label,
                        rx + 14,
                        cy + 7,
                        rw.saturating_sub(SLIDER_TRACK_X_FROM_RIGHT + 20),
                        22,
                        242,
                        236,
                        226,
                        false,
                    );

                    let (val_str, vr, vg, vb) = match &item.kind {
                        OverlayItemKind::Toggle(true)
                        | OverlayItemKind::PluginToggle { enabled: true, .. } => {
                            surf.fill_rect(rx + rw - 66, cy + 8, 52, 20, 34, 78, 54, 255);
                            ("ON".to_string(), 110, 224, 156)
                        }
                        OverlayItemKind::Toggle(false)
                        | OverlayItemKind::PluginToggle { enabled: false, .. } => {
                            surf.fill_rect(rx + rw - 66, cy + 8, 52, 20, 48, 44, 42, 255);
                            ("OFF".to_string(), 164, 156, 148)
                        }
                        OverlayItemKind::Slider {
                            value, min, max, ..
                        } => {
                            let cur = ctrl.effective_slider_value(item.id_hash, *value);
                            let norm = if (*max - *min).abs() > 1e-6 {
                                ((cur - min) / (max - min)).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            let bar_x = rx + rw - SLIDER_TRACK_X_FROM_RIGHT;
                            let fill_w = ((SLIDER_TRACK_W as f32) * norm) as usize;
                            surf.fill_rect(bar_x, cy + 15, SLIDER_TRACK_W, 6, 46, 42, 40, 255);
                            if fill_w > 0 {
                                surf.fill_rect(bar_x, cy + 15, fill_w, 6, 204, 38, 38, 255);
                            }
                            let thumb_x = bar_x + fill_w.min(SLIDER_TRACK_W.saturating_sub(8));
                            surf.fill_rect(thumb_x, cy + 10, 8, 16, 244, 238, 228, 255);
                            (format!("{cur:.2}"), 224, 184, 112)
                        }
                        OverlayItemKind::Choice { selected, options } => {
                            let txt = options
                                .get(*selected)
                                .map(|s| format!("< {s} >"))
                                .unwrap_or_else(|| "< - >".into());
                            (txt, 224, 184, 112)
                        }
                        OverlayItemKind::Action => {
                            surf.fill_rect(rx + rw - 74, cy + 7, 62, 22, 54, 44, 42, 255);
                            surf.stroke_rect(rx + rw - 74, cy + 7, 62, 22, 132, 94, 72, 255);
                            ("Run".to_string(), 244, 238, 228)
                        }
                        OverlayItemKind::ActionValue(live_val) => {
                            surf.draw_text(
                                scratch,
                                font_small,
                                live_val,
                                rx + rw - 178,
                                cy + 8,
                                98,
                                20,
                                224,
                                184,
                                112,
                                true,
                            );
                            surf.fill_rect(rx + rw - 74, cy + 7, 62, 22, 54, 44, 42, 255);
                            surf.stroke_rect(rx + rw - 74, cy + 7, 62, 22, 132, 94, 72, 255);
                            ("Run".to_string(), 244, 238, 228)
                        }
                        OverlayItemKind::ReadOnly(s) => (s.clone(), 164, 156, 148),
                    };
                    surf.draw_text(
                        scratch,
                        font_body,
                        &val_str,
                        rx + rw - 72,
                        cy + 7,
                        58,
                        22,
                        vr,
                        vg,
                        vb,
                        true,
                    );
                } else if let Some(prompt) = m.prompts.get(row_idx.saturating_sub(m.items.len())) {
                    let is_capturing = matches!(
                        &ctrl.capturing_keybind,
                        Some(KeybindTarget::Prompt { prompt_id_hash, .. })
                            if *prompt_id_hash == prompt.id_hash
                    );
                    let conflict = keybind_has_conflict(snap, &prompt.input_hint);
                    surf.draw_text(
                        scratch,
                        font_body,
                        &format!("Prompt: {}", prompt.label),
                        rx + 14,
                        cy + 7,
                        rw.saturating_sub(186),
                        22,
                        224,
                        218,
                        208,
                        false,
                    );
                    if conflict {
                        surf.draw_text(
                            scratch,
                            font_small,
                            "[!]",
                            rx + rw - PROMPT_KEY_PILL_RIGHT_START - 26,
                            cy + 8,
                            24,
                            20,
                            244,
                            184,
                            72,
                            true,
                        );
                    }
                    // Clickable [Key] pill (rebinds directly without triggering the prompt)
                    let pill_x = rx + rw - PROMPT_KEY_PILL_RIGHT_START;
                    let (pbg, pbd, ptxt_rgb, ptxt) = if is_capturing {
                        ((168, 36, 36), (236, 186, 98), (255, 248, 232), "KEY...")
                    } else if conflict {
                        ((74, 52, 26), (236, 176, 68), (250, 212, 118), prompt.input_hint.as_str())
                    } else {
                        ((42, 38, 36), (112, 90, 72), (236, 214, 168), prompt.input_hint.as_str())
                    };
                    surf.fill_rect(pill_x, cy + 7, PROMPT_KEY_PILL_W, 22, pbg.0, pbg.1, pbg.2, 255);
                    surf.stroke_rect(pill_x, cy + 7, PROMPT_KEY_PILL_W, 22, pbd.0, pbd.1, pbd.2, 255);
                    surf.draw_text(
                        scratch,
                        font_small,
                        ptxt,
                        pill_x + 2,
                        cy + 8,
                        PROMPT_KEY_PILL_W - 4,
                        20,
                        ptxt_rgb.0,
                        ptxt_rgb.1,
                        ptxt_rgb.2,
                        true,
                    );

                    // [Trigger] button
                    surf.fill_rect(rx + rw - 76, cy + 7, 64, 22, 54, 44, 42, 255);
                    surf.stroke_rect(rx + rw - 76, cy + 7, 64, 22, 132, 94, 72, 255);
                    surf.draw_text(
                        scratch,
                        font_small,
                        "Trigger",
                        rx + rw - 74,
                        cy + 8,
                        60,
                        20,
                        244,
                        238,
                        228,
                        true,
                    );
                }
                cy += SETTING_ROW_H;
            }
        }

        // Live meters owned by this mod (shown when space remains below settings)
        if !m.meters.is_empty() && cy + 52 < surf.height - FOOTER_H - 8 {
            cy += 10;
            surf.draw_text(
                scratch,
                font_section,
                "LIVE STATUS & METERS",
                rx,
                cy,
                220,
                18,
                196,
                162,
                104,
                false,
            );
            cy += 22;
            for meter in m.meters.iter().take(2) {
                if cy + 34 > surf.height - FOOTER_H - 6 {
                    break;
                }
                let pct = (meter.value_norm.clamp(0.0, 1.0) * 100.0).round() as u32;
                surf.draw_text(
                    scratch,
                    font_small,
                    &meter.label,
                    rx + 6,
                    cy,
                    rw - 70,
                    16,
                    228,
                    222,
                    212,
                    false,
                );
                surf.draw_text(
                    scratch,
                    font_small,
                    &format!("{pct}%"),
                    rx + rw - 54,
                    cy,
                    48,
                    16,
                    224,
                    184,
                    112,
                    true,
                );
                let bw = rw - 12;
                let fw = ((bw as f32) * meter.value_norm.clamp(0.0, 1.0)) as usize;
                surf.fill_rect(rx + 6, cy + 19, bw, 6, 42, 38, 36, 255);
                if fw > 0 {
                    surf.fill_rect(rx + 6, cy + 19, fw, 6, 196, 36, 36, 255);
                }
                cy += 34;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn render_runtime_pane(
        surf: &mut DibSurface,
        scratch: &mut DibSurface,
        font_title: Hfont,
        font_section: Hfont,
        font_body: Hfont,
        font_small: Hfont,
        snap: &OverlaySnapshot,
        ctrl: &OverlayController,
    ) {
        let rx = RIGHT_X;
        let rw = RIGHT_W;
        let top = HEADER_H + 14;

        surf.fill_rect(rx, top, rw, 84, 24, 22, 22, 255);
        surf.stroke_rect(rx, top, rw, 84, 62, 56, 52, 255);
        surf.draw_text(
            scratch,
            font_title,
            "Backlot Runtime",
            rx + 14,
            top + 8,
            240,
            24,
            246,
            240,
            230,
            false,
        );
        let ipc_str = snap
            .ipc_port
            .map(|p| format!("IPC 127.0.0.1:{p}"))
            .unwrap_or_else(|| "IPC Offline".into());
        surf.draw_text(
            scratch,
            font_small,
            &format!(
                "Self-Test: {} ({} checks)  •  {}  •  Tick {}",
                if snap.selftest_passed { "PASS" } else { "FAIL" },
                snap.selftest_checks,
                ipc_str,
                snap.tick
            ),
            rx + 14,
            top + 36,
            rw - 28,
            18,
            178,
            170,
            160,
            false,
        );
        let issues_suffix = if snap.failed_plugins > 0 {
            format!(", {} load error(s)", snap.failed_plugins)
        } else {
            String::new()
        };
        surf.draw_text(
            scratch,
            font_small,
            &format!(
                "Loaded: {} pack(s), {} plugin(s), {} quarantined{}  •  {}",
                snap.loaded_packs,
                snap.loaded_plugins,
                snap.quarantined_packs,
                issues_suffix,
                snap.game_build
            ),
            rx + 14,
            top + 56,
            rw - 28,
            18,
            156,
            148,
            140,
            false,
        );

        surf.draw_text(
            scratch,
            font_section,
            "PLATFORM CONTROLS",
            rx,
            RUNTIME_ACTIONS_Y - 22,
            200,
            18,
            196,
            162,
            104,
            false,
        );

        let hud_label = format!(
            "Show Gameplay Corner HUD ({})",
            super::vk_display_name(snap.overlay_keys[1])
        );
        let reload_label = format!(
            "Hot-Reload All Packs & Plugins ({})",
            super::vk_display_name(snap.overlay_keys[2])
        );
        let rows: [(String, String, (u8, u8, u8)); 4] = [
            (
                hud_label,
                if ctrl.hud_visible { "ON".into() } else { "OFF".into() },
                if ctrl.hud_visible {
                    (110, 224, 156)
                } else {
                    (164, 156, 148)
                },
            ),
            (
                reload_label,
                "Run".into(),
                (244, 238, 228),
            ),
            (
                "Dump Live RAGE Native Table".into(),
                "Run".into(),
                (244, 238, 228),
            ),
            (
                "Save Mod Settings & Keybinds".into(),
                "Save".into(),
                (224, 184, 112),
            ),
        ];

        let mut cy = RUNTIME_ACTIONS_Y;
        for (idx, (label, badge, rgb)) in rows.iter().enumerate() {
            let selected = idx == ctrl.selected_item;
            let hovered = ctrl.hovered_item == Some(idx);
            if selected {
                surf.fill_rect(rx, cy, rw, SETTING_ROW_H - 4, 42, 34, 34, 255);
                surf.fill_rect(rx, cy, 3, SETTING_ROW_H - 4, 204, 38, 38, 255);
            } else if hovered {
                surf.fill_rect(rx, cy, rw, SETTING_ROW_H - 4, 30, 28, 27, 255);
            }
            surf.draw_text(
                scratch,
                font_body,
                label,
                rx + 14,
                cy + 7,
                rw - 100,
                22,
                242,
                236,
                226,
                false,
            );
            surf.fill_rect(rx + rw - 72, cy + 8, 58, 20, 48, 42, 40, 255);
            surf.draw_text(
                scratch,
                font_body,
                badge,
                rx + rw - 72,
                cy + 7,
                54,
                22,
                rgb.0,
                rgb.1,
                rgb.2,
                true,
            );
            cy += SETTING_ROW_H;
        }

        if !snap.profiler.is_empty() && cy + 44 < surf.height - FOOTER_H - 8 {
            cy += 10;
            surf.draw_text(
                scratch,
                font_section,
                "PLUGIN PROFILER",
                rx,
                cy,
                200,
                18,
                196,
                162,
                104,
                false,
            );
            cy += 22;
            for p in snap.profiler.iter().take(4) {
                let row = format!(
                    "{}  —  {} calls  •  {:.0} us avg  •  {} errs",
                    p.plugin_id, p.call_count, p.avg_us, p.error_count
                );
                surf.draw_text(
                    scratch,
                    font_small,
                    &row,
                    rx + 6,
                    cy,
                    rw - 12,
                    18,
                    196,
                    188,
                    178,
                    false,
                );
                cy += 20;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn render_keybinds_pane(
        surf: &mut DibSurface,
        scratch: &mut DibSurface,
        font_title: Hfont,
        font_section: Hfont,
        font_body: Hfont,
        font_small: Hfont,
        snap: &OverlaySnapshot,
        ctrl: &OverlayController,
    ) {
        let rx = RIGHT_X;
        let rw = RIGHT_W;
        let top = HEADER_H + 14;

        surf.fill_rect(rx, top, rw, 60, 26, 24, 24, 255);
        surf.stroke_rect(rx, top, rw, 60, 62, 56, 52, 255);
        surf.draw_text(
            scratch,
            font_title,
            "Keybinds",
            rx + 14,
            top + 8,
            240,
            24,
            246,
            240,
            230,
            false,
        );
        surf.draw_text(
            scratch,
            font_small,
            "Click or Enter to capture a new key  •  Left/Right cycles prompt keys  •  Saved to keybinds.json",
            rx + 14,
            top + 36,
            rw - 28,
            16,
            188,
            180,
            170,
            false,
        );

        let total_rows = snap.keybinds.len() + 1;
        let header_txt = if total_rows > super::KEYBINDS_VISIBLE_ROWS {
            format!(
                "ACTIVE BINDINGS ({}-{} OF {})",
                ctrl.keybind_scroll + 1,
                (ctrl.keybind_scroll + super::KEYBINDS_VISIBLE_ROWS).min(total_rows),
                total_rows
            )
        } else {
            format!("ACTIVE BINDINGS ({})", snap.keybinds.len())
        };
        surf.draw_text(
            scratch,
            font_section,
            &header_txt,
            rx,
            super::KEYBINDS_LIST_Y - 22,
            280,
            18,
            196,
            162,
            104,
            false,
        );

        let mut cy = super::KEYBINDS_LIST_Y;
        let start = ctrl.keybind_scroll;
        let end = (start + super::KEYBINDS_VISIBLE_ROWS).min(total_rows);
        for row_idx in start..end {
            let selected = row_idx == ctrl.selected_item;
            let hovered = ctrl.hovered_item == Some(row_idx);
            if selected {
                surf.fill_rect(rx, cy, rw, SETTING_ROW_H - 4, 42, 34, 34, 255);
                surf.fill_rect(rx, cy, 3, SETTING_ROW_H - 4, 204, 38, 38, 255);
            } else if hovered {
                surf.fill_rect(rx, cy, rw, SETTING_ROW_H - 4, 30, 28, 27, 255);
            }

            if let Some(kb) = snap.keybinds.get(row_idx) {
                let is_capturing = ctrl.capturing_keybind.as_ref() == Some(&kb.target);
                surf.draw_text(
                    scratch,
                    font_body,
                    &kb.label,
                    rx + 14,
                    cy + 2,
                    rw.saturating_sub(148),
                    19,
                    242,
                    236,
                    226,
                    false,
                );
                surf.draw_text(
                    scratch,
                    font_small,
                    &kb.category,
                    rx + 14,
                    cy + 20,
                    rw.saturating_sub(148),
                    14,
                    152,
                    144,
                    136,
                    false,
                );

                let conflict = keybind_has_conflict(snap, &kb.key_label);
                let pill_w = if is_capturing { 112 } else { 88 };
                let pill_x = rx + rw - pill_w - 12;
                if conflict && !is_capturing {
                    surf.draw_text(
                        scratch,
                        font_small,
                        "[!]",
                        pill_x.saturating_sub(26),
                        cy + 8,
                        24,
                        20,
                        244,
                        184,
                        72,
                        true,
                    );
                }
                let (bg, border, txt_rgb, pill_txt) = if is_capturing {
                    ((168, 36, 36), (236, 186, 98), (255, 248, 232), "PRESS KEY...")
                } else if conflict {
                    ((74, 52, 26), (236, 176, 68), (250, 212, 118), kb.key_label.as_str())
                } else {
                    ((48, 42, 40), (118, 92, 72), (244, 224, 178), kb.key_label.as_str())
                };
                surf.fill_rect(pill_x, cy + 7, pill_w, 22, bg.0, bg.1, bg.2, 255);
                surf.stroke_rect(pill_x, cy + 7, pill_w, 22, border.0, border.1, border.2, 255);
                surf.draw_text(
                    scratch,
                    font_small,
                    pill_txt,
                    pill_x + 2,
                    cy + 8,
                    pill_w - 4,
                    20,
                    txt_rgb.0,
                    txt_rgb.1,
                    txt_rgb.2,
                    true,
                );
            } else {
                surf.draw_text(
                    scratch,
                    font_body,
                    "Reset All Keybinds to Defaults",
                    rx + 14,
                    cy + 7,
                    rw - 110,
                    22,
                    228,
                    174,
                    112,
                    false,
                );
                surf.fill_rect(rx + rw - 82, cy + 7, 70, 22, 54, 40, 38, 255);
                surf.stroke_rect(rx + rw - 82, cy + 7, 70, 22, 168, 84, 72, 255);
                surf.draw_text(
                    scratch,
                    font_small,
                    "Reset",
                    rx + rw - 80,
                    cy + 8,
                    66,
                    20,
                    244,
                    230,
                    216,
                    true,
                );
            }
            cy += SETTING_ROW_H;
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn render_inspector_pane(
        surf: &mut DibSurface,
        scratch: &mut DibSurface,
        font_title: Hfont,
        font_section: Hfont,
        _font_body: Hfont,
        font_small: Hfont,
        snap: &OverlaySnapshot,
        ctrl: &OverlayController,
    ) {
        let rx = RIGHT_X;
        let rw = RIGHT_W;
        let top = HEADER_H + 12;
        let insp = &snap.inspector;

        // Top live telemetry card: Focused NPC + Player World Stats
        surf.fill_rect(rx, top, rw, 86, 24, 22, 22, 255);
        surf.stroke_rect(rx, top, rw, 86, 62, 56, 52, 255);
        surf.draw_text(
            scratch,
            font_title,
            "Live Inspector & Logs",
            rx + 14,
            top + 6,
            240,
            22,
            246,
            240,
            230,
            false,
        );
        let focus_line = if insp.focused_handle != 0 {
            format!(
                "NPC #{}  •  model 0x{:08X}  •  ({:.1}, {:.1}, {:.1})  •  {:.1}m",
                insp.focused_handle,
                insp.focused_model_hash,
                insp.focused_coords[0],
                insp.focused_coords[1],
                insp.focused_coords[2],
                insp.focused_distance_m
            )
        } else {
            "Focused NPC: none (aim/lock-on to an NPC to inspect live)".to_string()
        };
        surf.draw_text(
            scratch,
            font_small,
            &focus_line,
            rx + 14,
            top + 32,
            rw - 28,
            16,
            196,
            224,
            210,
            false,
        );
        let hh = (insp.time_of_day_sec / 3600) % 24;
        let mm = (insp.time_of_day_sec / 60) % 60;
        let cash_dollars = insp.player_cash_cents as f64 / 100.0;
        let world_line = format!(
            "Cash: ${cash_dollars:.2}  •  Honor: {:+}  •  Time: {:02}:{:02}  •  Prompts: {}  •  Queue: {}",
            insp.world_reputation,
            hh,
            mm,
            insp.active_native_prompts,
            insp.pending_fiber_commands
        );
        surf.draw_text(
            scratch,
            font_small,
            &world_line,
            rx + 14,
            top + 54,
            rw - 28,
            16,
            204,
            192,
            174,
            false,
        );

        // Live Paired Alignment Nudge Sliders
        surf.draw_text(
            scratch,
            font_section,
            "LIVE PAIRED ALIGNMENT NUDGE (X / Y / Z / YAW)",
            rx,
            INSPECTOR_NUDGE_Y - 20,
            340,
            16,
            196,
            162,
            104,
            false,
        );

        let mut cy = INSPECTOR_NUDGE_Y;
        for (idx, &(label, min, max, _step)) in INSPECTOR_NUDGE_SPECS.iter().enumerate() {
            let selected = idx == ctrl.selected_item;
            let hovered = ctrl.hovered_item == Some(idx);
            if selected {
                surf.fill_rect(rx, cy, rw, INSPECTOR_ROW_H - 3, 42, 34, 34, 255);
                surf.fill_rect(rx, cy, 3, INSPECTOR_ROW_H - 3, 204, 38, 38, 255);
            } else if hovered {
                surf.fill_rect(rx, cy, rw, INSPECTOR_ROW_H - 3, 30, 28, 27, 255);
            }
            surf.draw_text(
                scratch,
                font_small,
                label,
                rx + 12,
                cy + 5,
                rw.saturating_sub(SLIDER_TRACK_X_FROM_RIGHT + 18),
                18,
                238,
                232,
                222,
                false,
            );
            let cur = ctrl.inspector_axis_value(snap, idx);
            let norm = ((cur - min) / (max - min)).clamp(0.0, 1.0);
            let bar_x = rx + rw - SLIDER_TRACK_X_FROM_RIGHT;
            let fill_w = ((SLIDER_TRACK_W as f32) * norm) as usize;
            surf.fill_rect(bar_x, cy + 11, SLIDER_TRACK_W, 5, 46, 42, 40, 255);
            if fill_w > 0 {
                surf.fill_rect(bar_x, cy + 11, fill_w, 5, 118, 198, 174, 255);
            }
            let thumb_x = bar_x + fill_w.min(SLIDER_TRACK_W.saturating_sub(8));
            surf.fill_rect(thumb_x, cy + 6, 8, 15, 244, 238, 228, 255);
            let readout = if idx == 3 {
                format!("{cur:+.0}°")
            } else {
                format!("{cur:+.2}")
            };
            surf.draw_text(
                scratch,
                font_small,
                &readout,
                rx + rw - 64,
                cy + 5,
                56,
                18,
                224,
                184,
                112,
                true,
            );
            cy += INSPECTOR_ROW_H;
        }

        // Row 4: Reset alignment offsets button
        {
            let selected = ctrl.selected_item == 4;
            let hovered = ctrl.hovered_item == Some(4);
            if selected {
                surf.fill_rect(rx, cy, rw, INSPECTOR_ROW_H - 3, 42, 34, 34, 255);
                surf.fill_rect(rx, cy, 3, INSPECTOR_ROW_H - 3, 204, 38, 38, 255);
            } else if hovered {
                surf.fill_rect(rx, cy, rw, INSPECTOR_ROW_H - 3, 30, 28, 27, 255);
            }
            surf.draw_text(
                scratch,
                font_small,
                "Reset Live Alignment Offsets to Zero",
                rx + 12,
                cy + 5,
                rw - 96,
                18,
                228,
                174,
                112,
                false,
            );
            surf.fill_rect(rx + rw - 72, cy + 4, 60, 20, 54, 40, 38, 255);
            surf.stroke_rect(rx + rw - 72, cy + 4, 60, 20, 168, 84, 72, 255);
            surf.draw_text(
                scratch,
                font_small,
                "Reset",
                rx + rw - 70,
                cy + 5,
                56,
                18,
                244,
                230,
                216,
                true,
            );
            cy += INSPECTOR_ROW_H + 8;
        }

        // Scrollable Recent Logs & Lua Errors Feed
        let total_logs = insp.recent_logs.len();
        let log_hdr = if total_logs > INSPECTOR_LOG_ROWS {
            format!(
                "RECENT LOGS & LUA ERRORS ({}-{} OF {}, SCROLL)",
                ctrl.inspector_log_scroll + 1,
                (ctrl.inspector_log_scroll + INSPECTOR_LOG_ROWS).min(total_logs),
                total_logs
            )
        } else {
            format!("RECENT LOGS & LUA ERRORS ({total_logs})")
        };
        surf.draw_text(
            scratch,
            font_section,
            &log_hdr,
            rx,
            cy,
            rw,
            16,
            196,
            162,
            104,
            false,
        );
        cy += 20;

        let log_box_h = surf.height.saturating_sub(FOOTER_H + 8 + cy);
        if log_box_h > 20 {
            surf.fill_rect(rx, cy, rw, log_box_h, 18, 17, 17, 255);
            surf.stroke_rect(rx, cy, rw, log_box_h, 54, 48, 44, 255);
            let mut ly = cy + 4;
            if insp.recent_logs.is_empty() {
                surf.draw_text(
                    scratch,
                    font_small,
                    "No recent plugin logs or Lua errors.",
                    rx + 8,
                    ly,
                    rw - 16,
                    16,
                    144,
                    138,
                    130,
                    false,
                );
            } else {
                let start = ctrl.inspector_log_scroll.min(total_logs);
                let end = (start + INSPECTOR_LOG_ROWS).min(total_logs);
                for (lvl, msg) in &insp.recent_logs[start..end] {
                    if ly + 17 > cy + log_box_h {
                        break;
                    }
                    let (lr, lg, lb) = match *lvl {
                        2 => (240, 108, 96),
                        1 => (240, 194, 98),
                        _ => (196, 190, 182),
                    };
                    surf.draw_text(
                        scratch,
                        font_small,
                        msg,
                        rx + 8,
                        ly,
                        rw - 16,
                        16,
                        lr,
                        lg,
                        lb,
                        false,
                    );
                    ly += 17;
                }
            }
        }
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
            failed_plugins: 0,
            selftest_passed: true,
            selftest_checks: 6,
            ipc_port: Some(7879),
            mods: vec![OverlayModEntry {
                id_hash: 100,
                title: "Living World".into(),
                subtitle: "Plugin • 3 settings".into(),
                kind_badge: "ACTIVE".into(),
                healthy: true,
                detail_lines: vec!["Flagship showcase mod".into()],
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
                meters: vec![OverlayHudMeterView {
                    label: "District Standing".into(),
                    value_norm: 0.72,
                }],
                prompts: vec![OverlayPromptView {
                    id_hash: 500,
                    input_hint: "E".into(),
                    label: "Greet & Check In".into(),
                }],
            }],
            hud_meters: vec![OverlayHudMeterView {
                label: "District Standing".into(),
                value_norm: 0.72,
            }],
            prompts: vec![OverlayPromptView {
                id_hash: 500,
                input_hint: "E".into(),
                label: "Greet & Check In".into(),
            }],
            profiler: Vec::new(),
            keybinds: vec![
                OverlayKeybindView {
                    target: KeybindTarget::Overlay(OverlayHotkeySlot::Drawer),
                    label: "Open Mod Manager".into(),
                    category: "Backlot Overlay".into(),
                    key_label: "F9".into(),
                },
                OverlayKeybindView {
                    target: KeybindTarget::Prompt {
                        prompt_id_hash: 500,
                        label: "Greet & Check In".into(),
                    },
                    label: "Greet & Check In".into(),
                    category: "NPC Focus Prompt".into(),
                    key_label: "E".into(),
                },
            ],
            overlay_keys: [DEFAULT_VK_DRAWER, DEFAULT_VK_HUD, DEFAULT_VK_RELOAD],
            inspector: OverlayInspectorView::default(),
        }
    }

    #[test]
    fn overlay_defaults_to_clean_native_hud_and_navigates_two_column_manager() {
        let snap = sample_snapshot();
        let mut ctrl = OverlayController::default();
        assert!(!ctrl.hud_visible, "gameplay HUD must be hidden by default");
        assert!(!ctrl.drawer_open);

        ctrl.handle_input(OverlayInput::ToggleDrawer, &snap);
        assert!(ctrl.drawer_open);

        // Toggle row 0 via click
        let row0_y = (MOD_SETTINGS_Y + 12) as i32;
        let cmd = ctrl.handle_mouse_down(&snap, (RIGHT_X + 30) as i32, row0_y);
        assert_eq!(
            cmd,
            Some(OverlayCommand::ActivateMenuItem {
                item_id_hash: 1,
                label: "District Rumors".into(),
            })
        );

        // Drag slider row 1 to right edge -> optimistic value updates immediately
        let row1_y = (MOD_SETTINGS_Y + SETTING_ROW_H + 16) as i32;
        let bar_x = (RIGHT_X + RIGHT_W - SLIDER_TRACK_X_FROM_RIGHT) as i32;
        let click_cmd = ctrl.handle_mouse_down(&snap, bar_x + (SLIDER_TRACK_W as i32) / 2, row1_y);
        assert!(matches!(
            click_cmd,
            Some(OverlayCommand::AdjustSlider { item_id_hash: 2, .. })
        ));
        let (changed, drag_cmd) =
            ctrl.handle_mouse_move(&snap, bar_x + SLIDER_TRACK_W as i32, row1_y, true);
        assert!(changed);
        match drag_cmd {
            Some(OverlayCommand::AdjustSlider { new_value, .. }) => {
                assert!((new_value - 0.25).abs() < 1e-4);
                assert!((ctrl.effective_slider_value(2, 0.02) - 0.25).abs() < 1e-4);
            }
            other => panic!("expected AdjustSlider from drag, got {other:?}"),
        }

        // Click prompt row (index 3, right after the 3 settings items) -> emits TriggerPrompt
        let prompt_row_y = (MOD_SETTINGS_Y + 3 * SETTING_ROW_H + 12) as i32;
        let prompt_cmd = ctrl.handle_mouse_down(&snap, (RIGHT_X + 30) as i32, prompt_row_y);
        assert_eq!(
            prompt_cmd,
            Some(OverlayCommand::TriggerPrompt {
                prompt_id_hash: 500,
                label: "Greet & Check In".into(),
            })
        );

        // Click sidebar entry 1 ("Keybinds"), capture a new drawer key, and cycle prompt key
        let side1_y = (SIDEBAR_LIST_Y + SIDEBAR_ROW_H + 12) as i32;
        assert!(ctrl.handle_mouse_down(&snap, 50, side1_y).is_none());
        assert!(ctrl.is_keybinds_selected(&snap));
        let kb_row0_y = (KEYBINDS_LIST_Y + 12) as i32;
        assert!(ctrl
            .handle_mouse_down(&snap, (RIGHT_X + 20) as i32, kb_row0_y)
            .is_none());
        assert_eq!(
            ctrl.capturing_keybind,
            Some(KeybindTarget::Overlay(OverlayHotkeySlot::Drawer))
        );
        assert_eq!(
            ctrl.handle_captured_vk(0x77), // F8
            Some(OverlayCommand::RebindOverlayKey {
                slot: OverlayHotkeySlot::Drawer,
                vk: 0x77,
            })
        );
        assert!(ctrl.capturing_keybind.is_none());
        // Select prompt keybind row 1 and press Right -> cycles E -> J
        ctrl.handle_input(OverlayInput::Down, &snap);
        assert_eq!(
            ctrl.handle_input(OverlayInput::Right, &snap),
            Some(OverlayCommand::RebindPromptKey {
                prompt_id_hash: 500,
                label: "Greet & Check In".into(),
                key_hint: "J".into(),
            })
        );

        // Click sidebar entry 2 ("Inspector & Logs") -> verify live alignment nudge slider & reset
        let side2_y = (SIDEBAR_LIST_Y + 2 * SIDEBAR_ROW_H + 12) as i32;
        assert!(ctrl.handle_mouse_down(&snap, 50, side2_y).is_none());
        assert!(ctrl.is_inspector_selected(&snap));
        let nudge_cmd = ctrl.handle_input(OverlayInput::Right, &snap);
        assert!(matches!(
            nudge_cmd,
            Some(OverlayCommand::AdjustPairedNudge { axis: 0, .. })
        ));

        // Click sidebar entry 3 ("Backlot Runtime") and toggle Gameplay HUD (row 0)
        let side3_y = (SIDEBAR_LIST_Y + 3 * SIDEBAR_ROW_H + 12) as i32;
        assert!(ctrl.handle_mouse_down(&snap, 50, side3_y).is_none());
        assert!(ctrl.is_runtime_selected(&snap));
        let rt_row0_y = (RUNTIME_ACTIONS_Y + 12) as i32;
        assert!(ctrl
            .handle_mouse_down(&snap, (RIGHT_X + 20) as i32, rt_row0_y)
            .is_none());
        assert!(ctrl.hud_visible);

        // Click [X] close button
        assert!(ctrl
            .handle_mouse_down(&snap, (MANAGER_W - 20) as i32, 20)
            .is_none());
        assert!(!ctrl.drawer_open);
    }

    #[test]
    fn sprint_d_mod_scroll_prompt_pill_rebind_conflict_and_header_drag() {
        let mut snap = sample_snapshot();
        // Add 9 items so the mod pane overflows MOD_VISIBLE_ROWS (7).
        for i in 10..17u64 {
            snap.mods[0].items.push(OverlayItemView {
                id_hash: i,
                label: format!("Setting {i}"),
                kind: OverlayItemKind::ActionValue(format!("{i}x")),
            });
        }
        // Add a conflicting keybind on "E".
        snap.keybinds.push(OverlayKeybindView {
            target: KeybindTarget::Prompt {
                prompt_id_hash: 501,
                label: "Second Prompt".into(),
            },
            label: "Second Prompt".into(),
            category: "NPC Focus Prompt".into(),
            key_label: "E".into(),
        });
        // Populate 12 inspector logs so log scrolling works.
        snap.inspector.recent_logs = (0..12).map(|i| (i as u8 % 3, format!("Log {i}"))).collect();

        assert!(keybind_has_conflict(&snap, "E"));
        assert!(!keybind_has_conflict(&snap, "F9"));
        assert!(!keybind_has_conflict(&snap, "Auto"));

        let mut ctrl = OverlayController::default();
        ctrl.handle_input(OverlayInput::ToggleDrawer, &snap);

        // Header drag starts cleanly and applies window offset.
        assert_eq!(ctrl.hit_test(&snap, 120, 20), ManagerHit::HeaderDrag);
        assert!(ctrl.handle_mouse_down(&snap, 120, 20).is_none());
        assert!(ctrl.dragging_header);
        assert!(ctrl.apply_window_drag(40, -25));
        assert_eq!(ctrl.window_offset, (40, -25));

        // Mouse wheel scrolls mod settings down so prompt row (index 10) becomes visible.
        assert!(ctrl.handle_scroll(&snap, 4));
        assert_eq!(ctrl.mod_scroll, 4);
        // Prompt is at index 10 -> rel_idx = 10 - 4 = 6.
        let prompt_y = (MOD_SETTINGS_Y + 6 * SETTING_ROW_H + 14) as i32;
        let pill_x = (RIGHT_X + RIGHT_W - PROMPT_KEY_PILL_RIGHT_START + 12) as i32;
        // Clicking the prompt's [Key] pill enters live capture without firing TriggerPrompt.
        assert!(ctrl.handle_mouse_down(&snap, pill_x, prompt_y).is_none());
        assert_eq!(
            ctrl.capturing_keybind,
            Some(KeybindTarget::Prompt {
                prompt_id_hash: 500,
                label: "Greet & Check In".into(),
            })
        );
        ctrl.capturing_keybind = None;

        // Clicking [Trigger] still triggers the prompt.
        let trig_x = (RIGHT_X + RIGHT_W - 40) as i32;
        assert_eq!(
            ctrl.handle_mouse_down(&snap, trig_x, prompt_y),
            Some(OverlayCommand::TriggerPrompt {
                prompt_id_hash: 500,
                label: "Greet & Check In".into(),
            })
        );

        // Switch to Inspector & Logs -> scroll logs and click Reset button (row 4).
        let side2_y = (SIDEBAR_LIST_Y + 2 * SIDEBAR_ROW_H + 12) as i32;
        ctrl.handle_mouse_down(&snap, 50, side2_y);
        assert!(ctrl.is_inspector_selected(&snap));
        assert!(ctrl.handle_scroll(&snap, 3));
        assert_eq!(ctrl.inspector_log_scroll, 3);
        let reset_y = (INSPECTOR_NUDGE_Y + 4 * INSPECTOR_ROW_H + 10) as i32;
        assert_eq!(
            ctrl.handle_mouse_down(&snap, (RIGHT_X + 20) as i32, reset_y),
            Some(OverlayCommand::AdjustPairedNudge {
                axis: 4,
                new_value: 0.0,
            })
        );
    }

    #[test]
    fn shared_state_coalesces_slider_drag_commands() {
        let mut st = OverlaySharedState::default();
        st.push_command_coalesced(OverlayCommand::AdjustSlider {
            item_id_hash: 2,
            label: "Heat Decay".into(),
            new_value: 0.05,
        });
        st.push_command_coalesced(OverlayCommand::AdjustSlider {
            item_id_hash: 2,
            label: "Heat Decay".into(),
            new_value: 0.14,
        });
        assert_eq!(st.pending_commands.len(), 1);
        match &st.pending_commands[0] {
            OverlayCommand::AdjustSlider { new_value, .. } => {
                assert!((*new_value - 0.14).abs() < 1e-5);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
