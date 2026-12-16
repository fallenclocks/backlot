use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    ui_surface::RadialMenuEntry, CreatorOverlayState, KeyModifiers, MenuHost, MenuItem, MenuValue,
};

pub const DEFAULT_MAX_DOWN_MS: u64 = 5_000;
pub const DEFAULT_POST_CLOSE_GRACE_MS: u64 = 200;
pub const DEFAULT_DRAWER_VISIBLE_ROWS: usize = 10;
pub const MAX_DRAWER_SEARCH_LEN: usize = 48;

/// Priority-ordered input focus layers preventing mod/menu keystrokes from leaking into
/// gameplay or triggering background hotkeys while typing.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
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

/// Interactive keyboard, mouse, and gamepad cursor state for the DX12 menu drawer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawerCursorState {
    pub selected_tab: usize,
    pub selected_item: usize,
    pub scroll_offset: usize,
    pub visible_rows: usize,
    pub search_query: String,
    pub search_active: bool,
    pub hovered_item: Option<usize>,
}

impl Default for DrawerCursorState {
    fn default() -> Self {
        Self::new()
    }
}

impl DrawerCursorState {
    pub fn new() -> Self {
        Self {
            selected_tab: 0,
            selected_item: 0,
            scroll_offset: 0,
            visible_rows: DEFAULT_DRAWER_VISIBLE_ROWS,
            search_query: String::new(),
            search_active: false,
            hovered_item: None,
        }
    }

    pub fn filtered_items<'a>(&self, host: &'a MenuHost, tab_id_hash: u64) -> Vec<&'a MenuItem> {
        let items = host.items_for_tab(tab_id_hash);
        if self.search_query.is_empty() {
            return items;
        }
        let needle = self.search_query.to_ascii_lowercase();
        items
            .into_iter()
            .filter(|item| item.label.to_ascii_lowercase().contains(&needle))
            .collect()
    }

    pub fn ensure_selection_visible(&mut self, item_count: usize) {
        let rows = self.visible_rows.max(1);
        if item_count == 0 {
            self.selected_item = 0;
            self.scroll_offset = 0;
            return;
        }
        self.selected_item = self.selected_item.min(item_count - 1);
        let max_scroll = item_count.saturating_sub(rows);
        self.scroll_offset = self.scroll_offset.min(max_scroll);
        if self.selected_item < self.scroll_offset {
            self.scroll_offset = self.selected_item;
        } else if self.selected_item >= self.scroll_offset + rows {
            self.scroll_offset = (self.selected_item + 1).saturating_sub(rows);
        }
    }

    pub fn push_search_char(&mut self, ch: char) {
        if !ch.is_control() && self.search_query.len() < MAX_DRAWER_SEARCH_LEN {
            self.search_query.push(ch);
            self.selected_item = 0;
            self.scroll_offset = 0;
            self.hovered_item = None;
        }
    }

    pub fn pop_search_char(&mut self) {
        if self.search_query.pop().is_some() {
            self.selected_item = 0;
            self.scroll_offset = 0;
            self.hovered_item = None;
        }
    }

    pub fn clear_search(&mut self) {
        self.search_query.clear();
        self.search_active = false;
        self.selected_item = 0;
        self.scroll_offset = 0;
        self.hovered_item = None;
    }

    pub fn scroll_by(&mut self, host: &MenuHost, delta: i32) {
        self.clamp_to_host(host);
        let tabs = host.tabs();
        let Some(tab) = tabs.get(self.selected_tab) else {
            return;
        };
        let count = self.filtered_items(host, tab.id_hash).len();
        let rows = self.visible_rows.max(1);
        let max_scroll = count.saturating_sub(rows);
        let next = ((self.scroll_offset as isize) + (delta as isize)).clamp(0, max_scroll as isize)
            as usize;
        self.scroll_offset = next;
        if self.selected_item < self.scroll_offset {
            self.selected_item = self.scroll_offset;
        } else if count > 0 && self.selected_item >= self.scroll_offset + rows {
            self.selected_item = (self.scroll_offset + rows - 1).min(count - 1);
        }
    }

    pub fn update_hover(
        &mut self,
        host: &MenuHost,
        panel_x: f32,
        panel_y: f32,
        cursor_x: f32,
        cursor_y: f32,
    ) -> Option<usize> {
        self.clamp_to_host(host);
        let tabs = host.tabs();
        let Some(tab) = tabs.get(self.selected_tab) else {
            self.hovered_item = None;
            return None;
        };
        let rows = self.visible_rows.max(1);
        let row_start_y = panel_y + 80.0;
        let max_y = row_start_y + (rows as f32) * 20.0;
        if cursor_x < panel_x
            || cursor_x > panel_x + 440.0
            || cursor_y < row_start_y
            || cursor_y >= max_y
        {
            self.hovered_item = None;
            return None;
        }
        let vis_idx = ((cursor_y - row_start_y) / 20.0) as usize;
        let idx = self.scroll_offset + vis_idx;
        let count = self.filtered_items(host, tab.id_hash).len();
        if vis_idx < rows && idx < count {
            self.hovered_item = Some(idx);
        } else {
            self.hovered_item = None;
        }
        self.hovered_item
    }

    /// Seven-pixel cells in the 420px header. Reserve both edge buttons and
    /// scroll the tab window just far enough to expose the selected title.
    pub fn tab_strip<'a>(
        &self,
        host: &'a MenuHost,
    ) -> impl Iterator<Item = (usize, f32, f32, &'a str)> + use<'a> {
        const CELLS: usize = 54;
        let tabs = host.tabs();
        let n = tabs.len().max(1);
        let active = self.selected_tab.min(n - 1);
        let width = |s: &str| s.chars().take(CELLS - 3).count() + 3;
        let mut start = active;
        let mut used = 0;
        for (i, tab) in tabs.iter().enumerate().take(active + 1).rev() {
            used += width(&tab.title);
            if used > CELLS {
                break;
            }
            start = i;
        }
        let titles = tabs
            .iter()
            .enumerate()
            .skip(start)
            .scan(0, move |x, (i, tab)| {
                let w = width(&tab.title);
                let left = *x;
                *x += w;
                if *x > CELLS {
                    return None;
                }
                let end = tab
                    .title
                    .char_indices()
                    .nth(CELLS - 3)
                    .map_or(tab.title.len(), |p| p.0);
                Some((
                    i,
                    31.0 + left as f32 * 7.0,
                    w as f32 * 7.0,
                    &tab.title[..end],
                ))
            });
        let arrows = (tabs.len() > 1).then_some(());
        arrows
            .map(|_| ((active + n - 1) % n, 10.0, 21.0, "<"))
            .into_iter()
            .chain(titles)
            .chain(arrows.map(|_| ((active + 1) % n, 409.0, 21.0, ">")))
    }

    pub fn hit_test_and_click(
        &mut self,
        host: &mut MenuHost,
        panel_x: f32,
        panel_y: f32,
        click_x: f32,
        click_y: f32,
    ) -> bool {
        self.clamp_to_host(host);
        let tabs = host.tabs();
        if tabs.is_empty() {
            return false;
        }
        if click_x >= panel_x
            && click_x <= panel_x + 440.0
            && click_y >= panel_y + 52.0
            && click_y < panel_y + 76.0
        {
            for (idx, x, width, _) in self.tab_strip(host) {
                if (panel_x + x..panel_x + x + width).contains(&click_x) {
                    self.selected_tab = idx;
                    self.selected_item = 0;
                    self.scroll_offset = 0;
                    self.hovered_item = None;
                    self.clamp_to_host(host);
                    return true;
                }
            }
            return false;
        }

        if let Some(idx) = self.update_hover(host, panel_x, panel_y, click_x, click_y) {
            self.selected_item = idx;
            return self.activate(host);
        }
        false
    }

    pub fn clamp_to_host(&mut self, host: &MenuHost) {
        let tabs = host.tabs();
        if tabs.is_empty() {
            self.selected_tab = 0;
            self.selected_item = 0;
            self.scroll_offset = 0;
            self.hovered_item = None;
            return;
        }
        self.selected_tab = self.selected_tab.min(tabs.len() - 1);
        let count = self
            .filtered_items(host, tabs[self.selected_tab].id_hash)
            .len();
        self.ensure_selection_visible(count);
        if self.hovered_item.is_some_and(|h| h >= count) {
            self.hovered_item = None;
        }
    }

    pub fn move_up(&mut self, host: &MenuHost) {
        self.clamp_to_host(host);
        let tabs = host.tabs();
        if tabs.is_empty() {
            return;
        }
        let count = self
            .filtered_items(host, tabs[self.selected_tab].id_hash)
            .len();
        if count > 0 {
            self.selected_item = if self.selected_item == 0 {
                count - 1
            } else {
                self.selected_item - 1
            };
            self.ensure_selection_visible(count);
        }
    }

    pub fn move_down(&mut self, host: &MenuHost) {
        self.clamp_to_host(host);
        let tabs = host.tabs();
        if tabs.is_empty() {
            return;
        }
        let count = self
            .filtered_items(host, tabs[self.selected_tab].id_hash)
            .len();
        if count > 0 {
            self.selected_item = (self.selected_item + 1) % count;
            self.ensure_selection_visible(count);
        }
    }

    pub fn next_tab(&mut self, host: &MenuHost) {
        let count = host.tab_count();
        if count > 0 {
            self.selected_tab = (self.selected_tab + 1) % count;
            self.selected_item = 0;
            self.scroll_offset = 0;
            self.hovered_item = None;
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
            self.scroll_offset = 0;
            self.hovered_item = None;
            self.clamp_to_host(host);
        }
    }

    pub fn adjust_horizontal(&mut self, host: &mut MenuHost, delta: i32) -> bool {
        self.clamp_to_host(host);
        let tabs = host.tabs();
        let Some(tab) = tabs.get(self.selected_tab) else {
            return false;
        };
        let items = self.filtered_items(host, tab.id_hash);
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
            MenuValue::Action => true, // Consume arrows without firing a button.
            MenuValue::ReadOnly(_) => false,
        }
    }

    pub fn activate(&mut self, host: &mut MenuHost) -> bool {
        self.clamp_to_host(host);
        let tabs = host.tabs();
        let Some(tab) = tabs.get(self.selected_tab) else {
            return false;
        };
        let items = self.filtered_items(host, tab.id_hash);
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
    pub director: crate::StageDirectorState,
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
        } else if (self.director.visible && !self.director.rmb_camera_held)
            || menu_open
            || self.radial.open
        {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MenuItem, MenuTab};

    fn host_with_many_items(count: usize) -> MenuHost {
        let mut host = MenuHost::new();
        host.register_tab(MenuTab {
            id_hash: 1,
            owner_id: 10,
            title: "Main".into(),
            priority: 10,
        })
        .unwrap();
        host.register_tab(MenuTab {
            id_hash: 2,
            owner_id: 10,
            title: "Extra".into(),
            priority: 0,
        })
        .unwrap();
        for i in 0..count {
            host.register_item(MenuItem {
                id_hash: 100 + i as u64,
                tab_id_hash: 1,
                owner_id: 10,
                label: if i == 11 {
                    "Special Target Option".into()
                } else {
                    format!("Option {i:02}")
                },
                value: MenuValue::Toggle(false),
                priority: 100 - i as i32,
            })
            .unwrap();
        }
        host
    }

    #[test]
    fn header_tracks_every_tab_and_never_fires_actions_with_arrows() {
        let mut host = host_with_many_items(0);
        host.register_item(MenuItem {
            id_hash: 77,
            tab_id_hash: 1,
            owner_id: 10,
            label: "Restore".into(),
            value: MenuValue::Action,
            priority: 0,
        })
        .unwrap();
        for i in 3..=10 {
            host.register_tab(MenuTab {
                id_hash: i,
                owner_id: 10,
                title: format!("Extra panel {i} with a long title"),
                priority: -(i as i32),
            })
            .unwrap();
        }
        let mut cursor = DrawerCursorState::new();
        assert!(cursor.adjust_horizontal(&mut host, 1));
        assert!(cursor.adjust_horizontal(&mut host, -1));
        assert!(host.drain_actions().is_empty());
        assert!(cursor.activate(&mut host));
        assert_eq!(host.drain_actions().len(), 1);
        for i in 0..host.tab_count() {
            assert_eq!(cursor.selected_tab, i);
            let mut found = false;
            for (idx, x, w, text) in cursor.tab_strip(&host) {
                assert!(x >= 10.0 && x + w <= 430.0);
                found |= idx == i && text == host.tabs()[i].title;
            }
            assert!(found);
            assert!(cursor.hit_test_and_click(&mut host, 24.0, 24.0, 439.0, 86.0));
        }
        assert_eq!(cursor.selected_tab, 0);
        assert!(cursor.hit_test_and_click(&mut host, 24.0, 24.0, 39.0, 86.0));
        assert_eq!(cursor.selected_tab, host.tab_count() - 1);
    }

    #[test]
    fn drawer_cursor_scrolls_filters_by_search_and_handles_mouse_clicks() {
        let mut host = host_with_many_items(15);
        let mut cursor = DrawerCursorState::new();
        assert_eq!(cursor.visible_rows, DEFAULT_DRAWER_VISIBLE_ROWS);

        for _ in 0..12 {
            cursor.move_down(&host);
        }
        assert_eq!(cursor.selected_item, 12);
        assert_eq!(cursor.scroll_offset, 3);

        cursor.scroll_by(&host, -2);
        assert_eq!(cursor.scroll_offset, 1);

        // Search filter narrows directly to "Special Target Option".
        cursor.search_active = true;
        for ch in "target".chars() {
            cursor.push_search_char(ch);
        }
        assert_eq!(cursor.filtered_items(&host, 1).len(), 1);
        assert!(cursor.activate(&mut host));
        assert_eq!(host.get_toggle(111), Some(true));

        cursor.clear_search();
        assert_eq!(cursor.filtered_items(&host, 1).len(), 15);

        // Mouse click on visible row 0 toggles item at scroll_offset (0).
        cursor.scroll_offset = 0;
        assert!(cursor.hit_test_and_click(&mut host, 24.0, 24.0, 120.0, 108.0));
        assert_eq!(host.get_toggle(100), Some(true));

        // Mouse click on tab header 1 ("Extra") switches tab.
        assert!(cursor.hit_test_and_click(&mut host, 24.0, 24.0, 114.0, 86.0));
        assert_eq!(cursor.selected_tab, 1);
    }
}
