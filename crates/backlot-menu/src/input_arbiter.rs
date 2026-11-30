use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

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
/// - `WM_KILLFOCUS` full held-key reset,
/// - focus-stack hotkey gating, and
/// - a 200 ms post-close grace window blocking gameplay/pause-menu bleed after closing overlays.
#[derive(Debug, Clone)]
pub struct InputArbiter {
    focus: InputFocusLevel,
    held_keys_ms: BTreeMap<u32, u64>,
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
            suppress_until_ms: 0,
            max_down_ms: DEFAULT_MAX_DOWN_MS,
            post_close_grace_ms: DEFAULT_POST_CLOSE_GRACE_MS,
        }
    }

    pub fn focus(&self) -> InputFocusLevel {
        self.focus
    }

    pub fn set_focus(&mut self, next: InputFocusLevel, now_ms: u64) {
        if self.focus.is_overlay_or_modal() && next == InputFocusLevel::Gameplay {
            self.suppress_until_ms = now_ms.saturating_add(self.post_close_grace_ms);
        }
        self.focus = next;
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

    pub fn on_focus_lost(&mut self) {
        self.held_keys_ms.clear();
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

    pub fn on_key_event(&mut self, vk: u32, is_down: bool, now_ms: u64) -> KeyTransition {
        self.expire_stale_keys(now_ms);
        if vk == 0 {
            return KeyTransition::Ignored;
        }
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
