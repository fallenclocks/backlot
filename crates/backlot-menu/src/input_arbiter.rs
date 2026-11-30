use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{ui_surface::RadialMenuEntry, CreatorOverlayState, KeyModifiers, MenuHost, MenuValue};

pub const DEFAULT_MAX_DOWN_MS: u64 = 5_000;
pub const DEFAULT_POST_CLOSE_GRACE_MS: u64 = 200;

/// Priority-ordered input focus layers preventing mod/menu keystrokes from leaking into
/// gameplay or triggering background hotkeys while typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
pub enum InputFocusLevel {
    #[default]
    Gameplay = 0,
    ModHotkeys = 1,
    MenuDrawer = 2,
    CreatorOverlay = 3,
    NativePauseMenu = 4,
    TextInputModal = 5,
}

impl InputFocusLevel {
    pub const fn is_overlay_or_modal(self) -> bool {
        matches!(
            self,
            Self::MenuDrawer | Self::CreatorOverlay | Self::NativePauseMenu | Self::TextInputModal
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyTransition {
    Pressed,
    HeldRepeat,
    Released,
    Ignored,
}

/// Deterministic keyboard/focus arbiter enforcing:
/// - stale-key expiration after `max_down_ms` (mitigating Alt-Tab swallowed `WM_KEYUP`),
/// - `WM_KILLFOCUS` full held-key & modifier reset,
/// - focus-stack hotkey gating, and
/// - a 200 ms post-close grace window blocking gameplay/pause-menu bleed after closing overlays.
#[derive(Debug, Clone)]
pub struct InputArbiter {
    focus: InputFocusLevel,
    held_keys_ms: BTreeMap<u32, u64>,
    current_modifiers: u32,
    suppress_until_ms: u64,
    max_down_ms: u64,
    post_close_grace_ms: u64,
}

impl Default for InputArbiter {
    fn default() -> Self {
        Self::new()
    }
}

impl InputArbiter {
    pub fn new() -> Self {
        Self {
            focus: InputFocusLevel::Gameplay,
            held_keys_ms: BTreeMap::new(),
            current_modifiers: 0,
            suppress_until_ms: 0,
            max_down_ms: DEFAULT_MAX_DOWN_MS,
            post_close_grace_ms: DEFAULT_POST_CLOSE_GRACE_MS,
        }
    }

    pub fn focus(&self) -> InputFocusLevel {
        self.focus
    }

    pub fn set_focus(&mut self, next: InputFocusLevel, now_ms: u64) {
        if self.focus.is_overlay_or_modal() && !next.is_overlay_or_modal() {
            self.suppress_until_ms = now_ms.saturating_add(self.post_close_grace_ms);
        }
        self.focus = next;
    }

    pub fn modifiers(&self) -> u32 {
        self.current_modifiers
    }

    pub fn set_modifiers(&mut self, mask: u32) {
        self.current_modifiers = mask & 0x07;
    }

    pub fn allows_mod_hotkeys(&self) -> bool {
        matches!(
            self.focus,
            InputFocusLevel::Gameplay | InputFocusLevel::ModHotkeys
        )
    }

    /// Returns `true` whenever a UI overlay/modal is open OR within the post-close grace window.
    pub fn should_suppress_game_controls(&self, now_ms: u64) -> bool {
        self.focus.is_overlay_or_modal() || now_ms < self.suppress_until_ms
    }

    /// Returns `true` when raw Win32 `WndProc` keyboard events should be swallowed from the game.
    pub fn should_swallow_game_key(&self, now_ms: u64) -> bool {
        self.should_suppress_game_controls(now_ms)
    }

    pub fn on_focus_lost(&mut self) {
        self.held_keys_ms.clear();
        self.current_modifiers = 0;
    }

    pub fn expire_stale_keys(&mut self, now_ms: u64) {
        let max_down = self.max_down_ms;
        self.held_keys_ms
            .retain(|_, down_at| now_ms.saturating_sub(*down_at) <= max_down);
    }

    pub fn is_key_down(&mut self, vk: u32, now_ms: u64) -> bool {
        self.expire_stale_keys(now_ms);
        self.held_keys_ms.contains_key(&vk)
    }

    fn update_modifier_from_vk(&mut self, vk: u32, is_down: bool) {
        let bit = match vk {
            0x10 | 0xA0 | 0xA1 => KeyModifiers::SHIFT.bits(),
            0x11 | 0xA2 | 0xA3 => KeyModifiers::CTRL.bits(),
            0x12 | 0xA4 | 0xA5 => KeyModifiers::ALT.bits(),
            _ => return,
        };
        if is_down {
            self.current_modifiers |= bit;
        } else {
            self.current_modifiers &= !bit;
        }
    }

    pub fn on_key_event(&mut self, vk: u32, is_down: bool, now_ms: u64) -> KeyTransition {
        self.expire_stale_keys(now_ms);
        if vk == 0 {
            return KeyTransition::Ignored;
        }
        self.update_modifier_from_vk(vk, is_down);
        if is_down {
            if let std::collections::btree_map::Entry::Vacant(e) = self.held_keys_ms.entry(vk) {
                e.insert(now_ms);
                KeyTransition::Pressed
            } else {
                KeyTransition::HeldRepeat
            }
        } else if self.held_keys_ms.remove(&vk).is_some() {
            KeyTransition::Released
        } else {
            KeyTransition::Ignored
        }
    }
}

/// Interactive keyboard cursor state for the DX12 menu drawer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrawerCursorState {
    pub selected_tab: usize,
    pub selected_item: usize,
}

impl DrawerCursorState {
    pub fn clamp_to_host(&mut self, host: &MenuHost) {
        let tabs = host.tabs();
        if tabs.is_empty() {
            self.selected_tab = 0;
            self.selected_item = 0;
            return;
        }
        self.selected_tab = self.selected_tab.min(tabs.len() - 1);
        let items = host.items_for_tab(tabs[self.selected_tab].id_hash);
        if items.is_empty() {
            self.selected_item = 0;
        } else {
            self.selected_item = self.selected_item.min(items.len() - 1);
        }
    }

    pub fn move_up(&mut self, host: &MenuHost) {
        self.clamp_to_host(host);
        let tabs = host.tabs();
        if tabs.is_empty() {
            return;
        }
        let count = host.items_for_tab(tabs[self.selected_tab].id_hash).len();
        if count > 0 {
            self.selected_item = if self.selected_item == 0 {
                count - 1
            } else {
                self.selected_item - 1
            };
        }
    }

    pub fn move_down(&mut self, host: &MenuHost) {
        self.clamp_to_host(host);
        let tabs = host.tabs();
        if tabs.is_empty() {
            return;
        }
        let count = host.items_for_tab(tabs[self.selected_tab].id_hash).len();
        if count > 0 {
            self.selected_item = (self.selected_item + 1) % count;
        }
    }

    pub fn next_tab(&mut self, host: &MenuHost) {
        let count = host.tab_count();
        if count > 0 {
            self.selected_tab = (self.selected_tab + 1) % count;
            self.selected_item = 0;
            self.clamp_to_host(host);
        }
    }

    pub fn prev_tab(&mut self, host: &MenuHost) {
        let count = host.tab_count();
        if count > 0 {
            self.selected_tab = if self.selected_tab == 0 {
                count - 1
            } else {
                self.selected_tab - 1
            };
            self.selected_item = 0;
            self.clamp_to_host(host);
        }
    }

    pub fn adjust_horizontal(&mut self, host: &mut MenuHost, delta: i32) -> bool {
        self.clamp_to_host(host);
        let tabs = host.tabs();
        let Some(tab) = tabs.get(self.selected_tab) else {
            return false;
        };
        let items = host.items_for_tab(tab.id_hash);
        let Some(item) = items.get(self.selected_item) else {
            return false;
        };
        let item_id = item.id_hash;
        match &item.value {
            MenuValue::Toggle(v) => {
                let next = !*v;
                host.set_toggle(item_id, next).is_ok()
            }
            MenuValue::Slider {
                value,
                min,
                max,
                step,
            } => {
                let s = if *step > 0.0 {
                    *step
                } else {
                    ((*max - *min) * 0.05).max(0.01)
                };
                let next = (*value + s * (delta as f32)).clamp(*min, *max);
                host.set_slider(item_id, next).is_ok()
            }
            MenuValue::Choice { selected, options } => {
                if options.is_empty() {
                    false
                } else {
                    let len = options.len();
                    let next = if delta >= 0 {
                        (*selected + 1) % len
                    } else if *selected == 0 {
                        len - 1
                    } else {
                        *selected - 1
                    };
                    host.set_choice(item_id, next).is_ok()
                }
            }
            MenuValue::Action => host.activate_item(item_id).is_ok(),
            MenuValue::ReadOnly(_) => false,
        }
    }

    pub fn activate(&mut self, host: &mut MenuHost) -> bool {
        self.clamp_to_host(host);
        let tabs = host.tabs();
        let Some(tab) = tabs.get(self.selected_tab) else {
            return false;
        };
        let items = host.items_for_tab(tab.id_hash);
        let Some(item) = items.get(self.selected_item).cloned() else {
            return false;
        };
        match item.value {
            MenuValue::Toggle(v) => host.set_toggle(item.id_hash, !v).is_ok(),
            MenuValue::Action => host.activate_item(item.id_hash).is_ok(),
            _ => self.adjust_horizontal(host, 1),
        }
    }
}

/// Interactive radial quick-action wheel state over [`crate::UiRegistry::radial_entries`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RadialWheelState {
    pub open: bool,
    pub selected_idx: usize,
    pub category_filter: Option<u64>,
}

impl RadialWheelState {
    pub fn toggle(&mut self) -> bool {
        self.open = !self.open;
        self.open
    }

    pub fn cycle_next(&mut self, entry_count: usize) {
        if entry_count > 0 {
            self.selected_idx = (self.selected_idx + 1) % entry_count;
        }
    }

    pub fn cycle_prev(&mut self, entry_count: usize) {
        if entry_count > 0 {
            self.selected_idx = if self.selected_idx == 0 {
                entry_count - 1
            } else {
                self.selected_idx - 1
            };
        }
    }

    pub fn activate(&self, entries: &[&RadialMenuEntry]) -> Option<u64> {
        if entries.is_empty() {
            return None;
        }
        let idx = self.selected_idx.min(entries.len() - 1);
        Some(entries[idx].action_hash)
    }
}

/// Unified overlay/focus controller synchronizing `MenuHost`, `CreatorOverlayState`,
/// `RadialWheelState`, and `InputArbiter`.
#[derive(Debug, Clone, Default)]
pub struct BacklotUiController {
    pub arbiter: InputArbiter,
    pub drawer: DrawerCursorState,
    pub radial: RadialWheelState,
    pub creator: CreatorOverlayState,
    pub text_modal_open: bool,
}

impl BacklotUiController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sync_focus(&mut self, menu_open: bool, native_pause_open: bool, now_ms: u64) {
        let next = if self.text_modal_open {
            InputFocusLevel::TextInputModal
        } else if native_pause_open {
            InputFocusLevel::NativePauseMenu
        } else if self.creator.visible {
            InputFocusLevel::CreatorOverlay
        } else if menu_open || self.radial.open {
            InputFocusLevel::MenuDrawer
        } else {
            InputFocusLevel::Gameplay
        };
        self.arbiter.set_focus(next, now_ms);
    }

    /// Unified control suppression reducer combining UI overlay/grace state and scene locks.
    pub fn should_suppress_controls(&self, scene_requests_suppression: bool, now_ms: u64) -> bool {
        scene_requests_suppression || self.arbiter.should_suppress_game_controls(now_ms)
    }
}
