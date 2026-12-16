//! Bounded, deterministic mod menu host and pluggable frontend abstraction for Backlot.

pub mod console;
pub mod creator_overlay;
pub mod hotkeys;
pub mod input_arbiter;
pub mod native_mcm;
pub mod stage_director;
pub mod toast;
pub mod ui_surface;

pub use console::{
    ConsoleCommandResult, ConsoleCommandSpec, ConsoleLine, DevConsoleState, TextPromptQueue,
    TextPromptRequest, TextPromptResult, BUILT_IN_COMMANDS, MAX_CONSOLE_COMMANDS,
    MAX_CONSOLE_HISTORY, MAX_CONSOLE_LINES, MAX_PENDING_TEXT_PROMPTS, MAX_TEXT_PROMPT_LEN,
};

pub use creator_overlay::{
    BodyCalibrationRegion, CreatorOverlayAction, CreatorOverlayState, OverlayTimelineState,
    OverlayTuningSliders, OverlayWireframeFlags, BODY_CALIBRATION_STEP_MM,
    CREATOR_OVERLAY_ROW_COUNT, SOCKET_NUDGE_STEP_MM,
};
pub use hotkeys::{
    HotkeyConflict, HotkeyRegistration, HotkeyRegistry, KeyChord, KeyModifiers, MAX_HOTKEYS,
};
pub use input_arbiter::{
    BacklotUiController, DrawerCursorState, InputArbiter, InputFocusLevel, KeyTransition,
    RadialWheelState, DEFAULT_DRAWER_VISIBLE_ROWS, DEFAULT_MAX_DOWN_MS,
    DEFAULT_POST_CLOSE_GRACE_MS, MAX_DRAWER_SEARCH_LEN,
};
pub use native_mcm::{
    DatabindingOp, NativeDatabindingMenuBackend, NativeUiEvent, NativeUiEventKind,
};
pub use stage_director::{
    DirectorActorIdentity, DirectorActorView, DirectorHitTarget, DirectorRect, DirectorRoleColor,
    DirectorSceneView, DirectorTab, NearbyFilter, PartnersSubTab, PreviewGizmoHandle,
    QueuedSceneEntry, SceneScopeFilter, StageDirectorAction, StageDirectorLayout, StageDirectorState,
    STAGE_DIRECTOR_ALT_TOGGLE_VK, STAGE_DIRECTOR_DEFAULT_TOGGLE_VK, STAGE_DIRECTOR_MAX_CAST,
    STAGE_DIRECTOR_MAX_QUEUE, STAGE_DIRECTOR_MAX_SEARCH_LEN, STAGE_DIRECTOR_SUMMON_PRESETS,
};
pub use toast::{
    ToastMessage, ToastQueue, ToastSeverity, DEFAULT_TOAST_TTL_SEC, MAX_TOAST_QUEUE,
};
pub use ui_surface::{
    HudMeterEntry, InteractionPrompt, PromptMode, RadialMenuEntry, UiRegistry, UiSurfaceStatus,
    MAX_HUD_METERS, MAX_PROMPTS, MAX_RADIAL_ENTRIES, MAX_UI_LABEL_LEN,
    MAX_VISIBLE_MOD_PROMPTS_PER_PAGE, PROMPT_MORE_PAGE_ID_HASH,
};

use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

/// Maximum number of menu tabs registered simultaneously.
pub const MAX_MENU_TABS: usize = 32;

/// Maximum number of menu items registered simultaneously across all tabs.
pub const MAX_MENU_ITEMS: usize = 256;

/// Maximum number of pending action events buffered before draining.
pub const MAX_ACTION_QUEUE: usize = 256;

/// Errors returned by [`MenuHost`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuError {
    InvalidId,
    CapacityExceeded,
    NotFound,
    InvalidKind,
    InvalidChoiceIndex,
}

impl std::fmt::Display for MenuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId => write!(f, "menu identifier hash must be non-zero"),
            Self::CapacityExceeded => write!(f, "menu capacity limit exceeded"),
            Self::NotFound => write!(f, "menu tab or item not found"),
            Self::InvalidKind => write!(f, "menu item kind does not match operation"),
            Self::InvalidChoiceIndex => write!(f, "menu choice index out of bounds"),
        }
    }
}

impl std::error::Error for MenuError {}

/// Value and widget configuration for a [`MenuItem`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MenuValue {
    Toggle(bool),
    Slider {
        value: f32,
        min: f32,
        max: f32,
        step: f32,
    },
    Choice {
        selected: usize,
        options: Vec<String>,
    },
    Action,
    ReadOnly(String),
}

impl MenuValue {
    /// Sanitize slider bounds/values and choice indices so non-finite floats or
    /// out-of-range indices never enter menu state.
    pub fn sanitized(self) -> Self {
        match self {
            Self::Slider {
                value,
                min,
                max,
                step,
            } => {
                let clean_min = if min.is_finite() { min } else { 0.0 };
                let clean_max = if max.is_finite() && max >= clean_min {
                    max
                } else {
                    clean_min
                };
                let clean_step = if step.is_finite() && step >= 0.0 {
                    step
                } else {
                    0.0
                };
                let clean_val = if value.is_finite() {
                    value.clamp(clean_min, clean_max)
                } else {
                    clean_min
                };
                Self::Slider {
                    value: clean_val,
                    min: clean_min,
                    max: clean_max,
                    step: clean_step,
                }
            }
            Self::Choice { selected, options } => {
                let clean_selected = if options.is_empty() {
                    0
                } else {
                    selected.min(options.len() - 1)
                };
                Self::Choice {
                    selected: clean_selected,
                    options,
                }
            }
            other => other,
        }
    }
}

/// Registered menu tab owned by a plugin, Lua mod, or standalone ASI mod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuTab {
    pub id_hash: u64,
    pub owner_id: u64,
    pub title: String,
    pub priority: i32,
}

/// Registered menu item belonging to a [`MenuTab`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MenuItem {
    pub id_hash: u64,
    pub tab_id_hash: u64,
    pub owner_id: u64,
    pub label: String,
    pub value: MenuValue,
    pub priority: i32,
}

/// First-run welcome and controls guide state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WelcomeGuideState {
    pub title: String,
    pub pages: Vec<String>,
    pub current_page: usize,
    pub dismissed: bool,
}

impl Default for WelcomeGuideState {
    fn default() -> Self {
        Self {
            title: "Welcome to Backlot".to_string(),
            pages: vec![
                "Press F4 to open or close the Backlot Mod Menu.".to_string(),
                "Use tabs to configure installed scenes, plugins, and ASI mods.".to_string(),
            ],
            current_page: 0,
            dismissed: false,
        }
    }
}

impl WelcomeGuideState {
    pub fn new(title: impl Into<String>, pages: Vec<String>) -> Self {
        Self {
            title: title.into(),
            pages,
            current_page: 0,
            dismissed: false,
        }
    }

    pub fn dismiss(&mut self) {
        self.dismissed = true;
    }

    pub fn reopen(&mut self) {
        self.dismissed = false;
        self.current_page = 0;
    }

    pub fn next_page(&mut self) {
        if !self.pages.is_empty() && self.current_page + 1 < self.pages.len() {
            self.current_page += 1;
        }
    }

    pub fn prev_page(&mut self) {
        if self.current_page > 0 {
            self.current_page -= 1;
        }
    }

    pub fn set_page(&mut self, page: usize) {
        if self.pages.is_empty() {
            self.current_page = 0;
        } else {
            self.current_page = page.min(self.pages.len() - 1);
        }
    }
}

/// Queued interaction event emitted when a user activates or modifies a menu item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuActionEvent {
    pub tab_id_hash: u64,
    pub item_id_hash: u64,
    pub owner_id: u64,
}

/// Serializable config value exported/imported for persistent mod settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MenuConfigValue {
    Toggle(bool),
    Slider(f32),
    Choice(usize),
}

pub type PersistedMenuValue = MenuConfigValue;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MenuSettingsSnapshot {
    pub version: u32,
    pub item_values: BTreeMap<u64, PersistedMenuValue>,
    pub hotkey_overrides: BTreeMap<u64, KeyChord>,
}

impl Default for MenuSettingsSnapshot {
    fn default() -> Self {
        Self {
            version: 1,
            item_values: BTreeMap::new(),
            hotkey_overrides: BTreeMap::new(),
        }
    }
}

/// Immutable render snapshot passed to [`MenuFrontendBackend::render`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MenuRenderSnapshot {
    pub is_open: bool,
    pub tabs: Vec<MenuTab>,
    pub items: Vec<MenuItem>,
    pub welcome_guide: WelcomeGuideState,
}

/// Bounded, deterministic menu registry and state host.
#[derive(Debug, Clone)]
pub struct MenuHost {
    is_open: bool,
    tabs: Vec<MenuTab>,
    items: Vec<MenuItem>,
    action_value_labels: BTreeMap<u64, String>,
    welcome_guide: WelcomeGuideState,
    action_queue: Vec<MenuActionEvent>,
}

impl Default for MenuHost {
    fn default() -> Self {
        Self::new()
    }
}

impl MenuHost {
    pub fn new() -> Self {
        Self {
            is_open: false,
            tabs: Vec::new(),
            items: Vec::new(),
            action_value_labels: BTreeMap::new(),
            welcome_guide: WelcomeGuideState::default(),
            action_queue: Vec::new(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub fn set_open(&mut self, open: bool) {
        self.is_open = open;
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    pub fn tabs(&self) -> &[MenuTab] {
        &self.tabs
    }

    pub fn items(&self) -> &[MenuItem] {
        &self.items
    }

    pub fn items_for_tab(&self, tab_id_hash: u64) -> Vec<&MenuItem> {
        self.items
            .iter()
            .filter(|item| item.tab_id_hash == tab_id_hash)
            .collect()
    }

    pub fn get_item(&self, item_id_hash: u64) -> Option<&MenuItem> {
        self.items.iter().find(|item| item.id_hash == item_id_hash)
    }

    pub fn get_value(&self, item_id_hash: u64) -> Option<&MenuValue> {
        self.get_item(item_id_hash).map(|item| &item.value)
    }

    pub fn get_toggle(&self, item_id_hash: u64) -> Option<bool> {
        match self.get_value(item_id_hash)? {
            MenuValue::Toggle(v) => Some(*v),
            _ => None,
        }
    }

    pub fn get_slider(&self, item_id_hash: u64) -> Option<f32> {
        match self.get_value(item_id_hash)? {
            MenuValue::Slider { value, .. } => Some(*value),
            _ => None,
        }
    }

    pub fn get_choice(&self, item_id_hash: u64) -> Option<usize> {
        match self.get_value(item_id_hash)? {
            MenuValue::Choice { selected, .. } => Some(*selected),
            _ => None,
        }
    }

    pub fn welcome_guide(&self) -> &WelcomeGuideState {
        &self.welcome_guide
    }

    pub fn welcome_guide_mut(&mut self) -> &mut WelcomeGuideState {
        &mut self.welcome_guide
    }

    /// Register or update a menu tab in-place.
    pub fn register_tab(&mut self, tab: MenuTab) -> Result<(), MenuError> {
        if tab.id_hash == 0 {
            return Err(MenuError::InvalidId);
        }
        if let Some(existing) = self.tabs.iter_mut().find(|t| t.id_hash == tab.id_hash) {
            *existing = tab;
        } else {
            if self.tabs.len() >= MAX_MENU_TABS {
                return Err(MenuError::CapacityExceeded);
            }
            self.tabs.push(tab);
        }
        self.sort_tabs();
        Ok(())
    }

    /// Register or update a menu item in-place, sanitizing slider/choice values while
    /// preserving live user-modified values when updating an item of the same widget kind.
    pub fn register_item(&mut self, mut item: MenuItem) -> Result<(), MenuError> {
        if item.id_hash == 0 || item.tab_id_hash == 0 {
            return Err(MenuError::InvalidId);
        }
        item.value = item.value.sanitized();
        if let Some(existing) = self.items.iter_mut().find(|i| i.id_hash == item.id_hash) {
            let preserved_value = match (&existing.value, item.value) {
                (MenuValue::Toggle(cur), MenuValue::Toggle(_)) => MenuValue::Toggle(*cur),
                (
                    MenuValue::Slider { value: cur, .. },
                    MenuValue::Slider { min, max, step, .. },
                ) => MenuValue::Slider {
                    value: if cur.is_finite() {
                        cur.clamp(min, max)
                    } else {
                        min
                    },
                    min,
                    max,
                    step,
                },
                (
                    MenuValue::Choice { selected: cur, .. },
                    MenuValue::Choice { options, .. },
                ) => MenuValue::Choice {
                    selected: if options.is_empty() {
                        0
                    } else {
                        (*cur).min(options.len() - 1)
                    },
                    options,
                },
                (_, new_val) => new_val,
            };
            existing.tab_id_hash = item.tab_id_hash;
            existing.owner_id = item.owner_id;
            existing.label = item.label;
            existing.value = preserved_value;
            existing.priority = item.priority;
        } else {
            if self.items.len() >= MAX_MENU_ITEMS {
                return Err(MenuError::CapacityExceeded);
            }
            self.items.push(item);
        }
        self.sort_items();
        Ok(())
    }

    /// Activate an action item or toggle a toggle item, queueing a [`MenuActionEvent`].
    pub fn activate_item(&mut self, item_id_hash: u64) -> Result<(), MenuError> {
        let Some(item) = self.items.iter_mut().find(|i| i.id_hash == item_id_hash) else {
            return Err(MenuError::NotFound);
        };
        match &mut item.value {
            MenuValue::Action => {}
            MenuValue::Toggle(v) => {
                *v = !*v;
            }
            MenuValue::Slider { .. } | MenuValue::Choice { .. } | MenuValue::ReadOnly(_) => {
                return Err(MenuError::InvalidKind);
            }
        }
        let ev = MenuActionEvent {
            tab_id_hash: item.tab_id_hash,
            item_id_hash: item.id_hash,
            owner_id: item.owner_id,
        };
        self.push_action(ev);
        Ok(())
    }

    /// Set a toggle item's boolean state and queue a [`MenuActionEvent`].
    pub fn set_toggle(&mut self, item_id_hash: u64, value: bool) -> Result<(), MenuError> {
        let Some(item) = self.items.iter_mut().find(|i| i.id_hash == item_id_hash) else {
            return Err(MenuError::NotFound);
        };
        match &mut item.value {
            MenuValue::Toggle(v) => *v = value,
            _ => return Err(MenuError::InvalidKind),
        }
        let ev = MenuActionEvent {
            tab_id_hash: item.tab_id_hash,
            item_id_hash: item.id_hash,
            owner_id: item.owner_id,
        };
        self.push_action(ev);
        Ok(())
    }

    /// Set a slider item's value (sanitized/clamped to `[min, max]`) and queue an action.
    pub fn set_slider(&mut self, item_id_hash: u64, value: f32) -> Result<(), MenuError> {
        let Some(item) = self.items.iter_mut().find(|i| i.id_hash == item_id_hash) else {
            return Err(MenuError::NotFound);
        };
        match &mut item.value {
            MenuValue::Slider {
                value: current,
                min,
                max,
                ..
            } => {
                *current = if value.is_finite() {
                    value.clamp(*min, *max)
                } else {
                    *min
                };
            }
            _ => return Err(MenuError::InvalidKind),
        }
        let ev = MenuActionEvent {
            tab_id_hash: item.tab_id_hash,
            item_id_hash: item.id_hash,
            owner_id: item.owner_id,
        };
        self.push_action(ev);
        Ok(())
    }

    /// Set a choice item's selected index and queue a [`MenuActionEvent`].
    pub fn set_choice(&mut self, item_id_hash: u64, selected: usize) -> Result<(), MenuError> {
        let Some(item) = self.items.iter_mut().find(|i| i.id_hash == item_id_hash) else {
            return Err(MenuError::NotFound);
        };
        match &mut item.value {
            MenuValue::Choice {
                selected: cur,
                options,
            } => {
                if selected >= options.len() {
                    return Err(MenuError::InvalidChoiceIndex);
                }
                *cur = selected;
            }
            _ => return Err(MenuError::InvalidKind),
        }
        let ev = MenuActionEvent {
            tab_id_hash: item.tab_id_hash,
            item_id_hash: item.id_hash,
            owner_id: item.owner_id,
        };
        self.push_action(ev);
        Ok(())
    }

    /// Update a read-only display row's text value.
    pub fn set_readonly(&mut self, item_id_hash: u64, text: impl Into<String>) -> Result<(), MenuError> {
        let Some(item) = self.items.iter_mut().find(|i| i.id_hash == item_id_hash) else {
            return Err(MenuError::NotFound);
        };
        match &mut item.value {
            MenuValue::ReadOnly(cur) => {
                *cur = text.into();
                Ok(())
            }
            _ => Err(MenuError::InvalidKind),
        }
    }

    /// Drain all queued menu action events in FIFO order.
    pub fn drain_actions(&mut self) -> Vec<MenuActionEvent> {
        std::mem::take(&mut self.action_queue)
    }

    /// Pop the oldest queued menu action event in FIFO order.
    pub fn pop_action(&mut self) -> Option<MenuActionEvent> {
        if self.action_queue.is_empty() {
            None
        } else {
            Some(self.action_queue.remove(0))
        }
    }

    /// Remove all tabs, items, and queued actions owned by `owner_id`.
    /// Attach or clear a live value label displayed on an action row.
    pub fn set_item_value_label(&mut self, item_id_hash: u64, label: impl Into<String>) {
        let lbl = label.into();
        if lbl.trim().is_empty() {
            self.action_value_labels.remove(&item_id_hash);
        } else {
            self.action_value_labels.insert(item_id_hash, lbl);
        }
    }

    pub fn item_value_label(&self, item_id_hash: u64) -> Option<&str> {
        self.action_value_labels.get(&item_id_hash).map(String::as_str)
    }

    pub fn clear_owner(&mut self, owner_id: u64) {
        self.tabs.retain(|t| t.owner_id != owner_id);
        for item in &self.items {
            if item.owner_id == owner_id {
                self.action_value_labels.remove(&item.id_hash);
            }
        }
        self.items.retain(|i| i.owner_id != owner_id);
        self.action_queue.retain(|a| a.owner_id != owner_id);
    }

    /// Export configurable item values keyed by `item_id_hash` in deterministic order.
    pub fn export_config_map(&self) -> BTreeMap<u64, MenuConfigValue> {
        let mut map = BTreeMap::new();
        for item in &self.items {
            match &item.value {
                MenuValue::Toggle(v) => {
                    map.insert(item.id_hash, MenuConfigValue::Toggle(*v));
                }
                MenuValue::Slider { value, .. } => {
                    map.insert(item.id_hash, MenuConfigValue::Slider(*value));
                }
                MenuValue::Choice { selected, .. } => {
                    map.insert(item.id_hash, MenuConfigValue::Choice(*selected));
                }
                MenuValue::Action | MenuValue::ReadOnly(_) => {}
            }
        }
        map
    }

    /// Apply previously exported configuration values to matching items, returning
    /// the number of items updated.
    pub fn apply_config_map(&mut self, map: &BTreeMap<u64, MenuConfigValue>) -> usize {
        let mut applied = 0;
        for item in &mut self.items {
            let Some(cfg) = map.get(&item.id_hash) else {
                continue;
            };
            match (&mut item.value, cfg) {
                (MenuValue::Toggle(v), MenuConfigValue::Toggle(new_v)) => {
                    *v = *new_v;
                    applied += 1;
                }
                (
                    MenuValue::Slider {
                        value,
                        min,
                        max,
                        ..
                    },
                    MenuConfigValue::Slider(new_v),
                ) => {
                    *value = if new_v.is_finite() {
                        new_v.clamp(*min, *max)
                    } else {
                        *min
                    };
                    applied += 1;
                }
                (
                    MenuValue::Choice { selected, options },
                    MenuConfigValue::Choice(new_idx),
                ) if !options.is_empty() => {
                    *selected = (*new_idx).min(options.len() - 1);
                    applied += 1;
                }
                _ => {}
            }
        }
        applied
    }

    /// Build a deterministic render snapshot for a [`MenuFrontendBackend`].
    pub fn snapshot(&self) -> MenuRenderSnapshot {
        MenuRenderSnapshot {
            is_open: self.is_open,
            tabs: self.tabs.clone(),
            items: self.items.clone(),
            welcome_guide: self.welcome_guide.clone(),
        }
    }

    fn sort_tabs(&mut self) {
        self.tabs
            .sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id_hash.cmp(&b.id_hash)));
    }

    fn sort_items(&mut self) {
        self.items
            .sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id_hash.cmp(&b.id_hash)));
    }

    pub fn export_item_values(&self) -> BTreeMap<u64, PersistedMenuValue> {
        self.export_config_map()
    }

    pub fn apply_item_values(&mut self, values: &BTreeMap<u64, PersistedMenuValue>) -> usize {
        self.apply_config_map(values)
    }

    fn push_action(&mut self, ev: MenuActionEvent) {
        if self.action_queue.len() < MAX_ACTION_QUEUE {
            self.action_queue.push(ev);
        }
    }
}

/// Pluggable frontend renderer for [`MenuHost`] snapshots.
pub trait MenuFrontendBackend: std::fmt::Debug {
    fn backend_name(&self) -> &'static str;
    fn is_available(&self) -> bool;
    fn render(&mut self, snapshot: &MenuRenderSnapshot) -> Result<(), String>;
}

/// Day-1 pause drawer frontend backend (always available).
#[derive(Debug, Default)]
pub struct DrawerMenuBackend {
    pub render_count: u64,
    pub last_snapshot: Option<MenuRenderSnapshot>,
}

impl DrawerMenuBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MenuFrontendBackend for DrawerMenuBackend {
    fn backend_name(&self) -> &'static str {
        "drawer"
    }

    fn is_available(&self) -> bool {
        true
    }

    fn render(&mut self, snapshot: &MenuRenderSnapshot) -> Result<(), String> {
        self.render_count = self.render_count.saturating_add(1);
        self.last_snapshot = Some(snapshot.clone());
        Ok(())
    }
}

/// Stub backend for future native pause-menu tab integration.
#[derive(Debug, Default)]
pub struct NativePauseMenuStubBackend;

impl NativePauseMenuStubBackend {
    pub fn new() -> Self {
        Self
    }
}

impl MenuFrontendBackend for NativePauseMenuStubBackend {
    fn backend_name(&self) -> &'static str {
        "native_pause_menu_stub"
    }

    fn is_available(&self) -> bool {
        false
    }

    fn render(&mut self, _snapshot: &MenuRenderSnapshot) -> Result<(), String> {
        Err("native pause menu hook is not yet wired".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_tabs_and_items_respects_bounds_and_updates_in_place() {
        let mut host = MenuHost::new();

        for i in 1..=MAX_MENU_TABS as u64 {
            host.register_tab(MenuTab {
                id_hash: i,
                owner_id: 1,
                title: format!("Tab {i}"),
                priority: i as i32,
            })
            .expect("tab within capacity");
        }
        assert_eq!(host.tab_count(), MAX_MENU_TABS);

        // Updating an existing tab at capacity succeeds.
        host.register_tab(MenuTab {
            id_hash: 1,
            owner_id: 1,
            title: "Updated Tab 1".to_string(),
            priority: 999,
        })
        .expect("in-place update at capacity");
        assert_eq!(host.tabs()[0].title, "Updated Tab 1");

        // Adding a new tab beyond capacity fails cleanly.
        assert_eq!(
            host.register_tab(MenuTab {
                id_hash: 9999,
                owner_id: 1,
                title: "Overflow".to_string(),
                priority: 0,
            }),
            Err(MenuError::CapacityExceeded)
        );
    }

    #[test]
    fn slider_sanitizes_nan_inf_and_bounds() {
        let mut host = MenuHost::new();
        host.register_tab(MenuTab {
            id_hash: 10,
            owner_id: 1,
            title: "General".to_string(),
            priority: 0,
        })
        .unwrap();

        host.register_item(MenuItem {
            id_hash: 100,
            tab_id_hash: 10,
            owner_id: 1,
            label: "Intensity".to_string(),
            value: MenuValue::Slider {
                value: f32::NAN,
                min: 0.5,
                max: 2.0,
                step: -1.0,
            },
            priority: 1,
        })
        .unwrap();

        match &host.items()[0].value {
            MenuValue::Slider {
                value,
                min,
                max,
                step,
            } => {
                assert_eq!(*value, 0.5);
                assert_eq!(*min, 0.5);
                assert_eq!(*max, 2.0);
                assert_eq!(*step, 0.0);
            }
            other => panic!("unexpected value: {other:?}"),
        }

        host.set_slider(100, f32::INFINITY).unwrap();
        assert!(matches!(
            host.items()[0].value,
            MenuValue::Slider { value, .. } if (value - 0.5).abs() < f32::EPSILON
        ));

        host.set_slider(100, 99.0).unwrap();
        assert!(matches!(
            host.items()[0].value,
            MenuValue::Slider { value, .. } if (value - 2.0).abs() < f32::EPSILON
        ));
    }

    #[test]
    fn actions_config_roundtrip_and_clear_owner() {
        let mut host = MenuHost::new();
        host.register_tab(MenuTab {
            id_hash: 1,
            owner_id: 10,
            title: "Mod A".to_string(),
            priority: 1,
        })
        .unwrap();
        host.register_tab(MenuTab {
            id_hash: 2,
            owner_id: 20,
            title: "Mod B".to_string(),
            priority: 2,
        })
        .unwrap();

        host.register_item(MenuItem {
            id_hash: 11,
            tab_id_hash: 1,
            owner_id: 10,
            label: "Enable".to_string(),
            value: MenuValue::Toggle(false),
            priority: 1,
        })
        .unwrap();
        host.register_item(MenuItem {
            id_hash: 12,
            tab_id_hash: 1,
            owner_id: 10,
            label: "Trigger".to_string(),
            value: MenuValue::Action,
            priority: 0,
        })
        .unwrap();
        host.register_item(MenuItem {
            id_hash: 21,
            tab_id_hash: 2,
            owner_id: 20,
            label: "Mode".to_string(),
            value: MenuValue::Choice {
                selected: 0,
                options: vec!["A".into(), "B".into()],
            },
            priority: 0,
        })
        .unwrap();

        host.set_toggle(11, true).unwrap();
        host.activate_item(12).unwrap();
        host.set_choice(21, 1).unwrap();
        assert_eq!(host.set_choice(21, 5), Err(MenuError::InvalidChoiceIndex));

        let actions = host.drain_actions();
        assert_eq!(actions.len(), 3);
        assert!(host.drain_actions().is_empty());

        let exported = host.export_config_map();
        assert_eq!(exported.get(&11), Some(&MenuConfigValue::Toggle(true)));
        assert_eq!(exported.get(&21), Some(&MenuConfigValue::Choice(1)));

        host.set_toggle(11, false).unwrap();
        let applied = host.apply_config_map(&exported);
        assert_eq!(applied, 2);
        assert_eq!(host.items_for_tab(1)[0].value, MenuValue::Toggle(true));

        host.clear_owner(10);
        assert_eq!(host.tab_count(), 1);
        assert_eq!(host.item_count(), 1);
    }

    #[test]
    fn welcome_guide_and_frontends_behave_cleanly() {
        let mut host = MenuHost::new();
        host.welcome_guide_mut().next_page();
        assert_eq!(host.welcome_guide().current_page, 1);
        host.welcome_guide_mut().dismiss();
        assert!(host.welcome_guide().dismissed);
        host.welcome_guide_mut().reopen();
        assert!(!host.welcome_guide().dismissed);
        assert_eq!(host.welcome_guide().current_page, 0);

        let snap = host.snapshot();
        let mut drawer = DrawerMenuBackend::new();
        assert!(drawer.is_available());
        assert_eq!(drawer.backend_name(), "drawer");
        drawer.render(&snap).unwrap();
        assert_eq!(drawer.render_count, 1);

        let mut stub = NativePauseMenuStubBackend::new();
        assert!(!stub.is_available());
        assert!(stub.render(&snap).is_err());
    }

    #[test]
    fn hotkey_registry_detects_conflicts_rebinds_and_roundtrips_settings() {
        let mut hk = HotkeyRegistry::new();
        let chord_f5 = KeyChord::new(0x74, KeyModifiers::NONE.bits());
        let chord_f6 = KeyChord::new(0x75, KeyModifiers::CTRL.bits());

        assert!(hk
            .register(HotkeyRegistration {
                action_id_hash: 101,
                owner_id: 1,
                owner_name: "mod_a".into(),
                label: "Open A".into(),
                default_chord: chord_f5,
                active_chord: chord_f5,
                allow_conflict: false,
            })
            .unwrap()
            .is_none());

        // Second mod requesting the same F5 chord triggers a conflict and is unbound.
        let conflict = hk
            .register(HotkeyRegistration {
                action_id_hash: 202,
                owner_id: 2,
                owner_name: "mod_b".into(),
                label: "Open B".into(),
                default_chord: chord_f5,
                active_chord: chord_f5,
                allow_conflict: false,
            })
            .unwrap();
        let c = conflict.expect("conflict must be reported");
        assert_eq!(c.existing_owner, "mod_a");
        assert_eq!(c.requested_owner, "mod_b");
        assert_eq!(hk.conflicts().len(), 1);
        assert!(!hk.get(202).unwrap().active_chord.is_bound());
        assert_eq!(hk.dispatch_key_press(chord_f5), vec![101]);

        // Rebind 202 to Ctrl+F6 -> succeeds without conflict.
        assert!(hk.rebind(202, chord_f6).unwrap().is_none());
        assert_eq!(hk.dispatch_key_press(chord_f6), vec![202]);

        let overrides = hk.export_user_overrides();
        assert_eq!(overrides.get(&202), Some(&chord_f6));

        let mut hk2 = HotkeyRegistry::new();
        hk2.register(HotkeyRegistration {
            action_id_hash: 202,
            owner_id: 2,
            owner_name: "mod_b".into(),
            label: "Open B".into(),
            default_chord: chord_f5,
            active_chord: chord_f5,
            allow_conflict: false,
        })
        .unwrap();
        hk2.apply_user_overrides(&overrides);
        assert_eq!(hk2.dispatch_key_press(chord_f6), vec![202]);
    }

    #[test]
    fn re_registering_item_preserves_user_value_and_getters_work() {
        let mut host = MenuHost::new();
        host.register_tab(MenuTab {
            id_hash: 1,
            owner_id: 1,
            title: "Settings".into(),
            priority: 1,
        })
        .unwrap();
        host.register_item(MenuItem {
            id_hash: 10,
            tab_id_hash: 1,
            owner_id: 1,
            label: "Enable".into(),
            value: MenuValue::Toggle(false),
            priority: 2,
        })
        .unwrap();
        host.register_item(MenuItem {
            id_hash: 11,
            tab_id_hash: 1,
            owner_id: 1,
            label: "Scale".into(),
            value: MenuValue::Slider {
                value: 1.0,
                min: 0.0,
                max: 5.0,
                step: 0.5,
            },
            priority: 1,
        })
        .unwrap();
        host.register_item(MenuItem {
            id_hash: 12,
            tab_id_hash: 1,
            owner_id: 1,
            label: "Style".into(),
            value: MenuValue::Choice {
                selected: 0,
                options: vec!["A".into(), "B".into(), "C".into()],
            },
            priority: 0,
        })
        .unwrap();

        host.set_toggle(10, true).unwrap();
        host.set_slider(11, 4.0).unwrap();
        host.set_choice(12, 2).unwrap();
        assert_eq!(host.get_toggle(10), Some(true));
        assert_eq!(host.get_slider(11), Some(4.0));
        assert_eq!(host.get_choice(12), Some(2));
        assert_eq!(host.get_toggle(11), None);

        // Re-registering with updated labels/bounds must preserve user choices/toggles (clamped).
        host.register_item(MenuItem {
            id_hash: 10,
            tab_id_hash: 1,
            owner_id: 1,
            label: "Enable Feature".into(),
            value: MenuValue::Toggle(false),
            priority: 2,
        })
        .unwrap();
        host.register_item(MenuItem {
            id_hash: 11,
            tab_id_hash: 1,
            owner_id: 1,
            label: "Scale (Updated)".into(),
            value: MenuValue::Slider {
                value: 1.0,
                min: 0.0,
                max: 3.0,
                step: 0.25,
            },
            priority: 1,
        })
        .unwrap();
        host.register_item(MenuItem {
            id_hash: 12,
            tab_id_hash: 1,
            owner_id: 1,
            label: "Style (Updated)".into(),
            value: MenuValue::Choice {
                selected: 0,
                options: vec!["A".into(), "B".into()],
            },
            priority: 0,
        })
        .unwrap();

        assert_eq!(host.get_toggle(10), Some(true));
        assert_eq!(host.get_slider(11), Some(3.0));
        assert_eq!(host.get_choice(12), Some(1));
        assert_eq!(host.get_item(10).unwrap().label, "Enable Feature");
    }

    #[test]
    fn input_arbiter_handles_focus_grace_window_and_stale_keys() {
        let mut arb = InputArbiter::new();
        assert!(arb.allows_mod_hotkeys());
        assert!(!arb.should_suppress_game_controls(100));

        // Opening menu blocks mod hotkeys and suppresses game controls.
        arb.set_focus(InputFocusLevel::MenuDrawer, 100);
        assert!(!arb.allows_mod_hotkeys());
        assert!(arb.should_suppress_game_controls(150));

        // Closing menu keeps 200ms post-close grace window active before releasing controls.
        arb.set_focus(InputFocusLevel::Gameplay, 200);
        assert!(arb.allows_mod_hotkeys());
        assert!(arb.should_suppress_game_controls(300));
        assert!(!arb.should_suppress_game_controls(400));

        // Stale held key expires after 5000ms (Alt-Tab stuck-key guard), and focus loss clears keys.
        assert_eq!(arb.on_key_event(0x74, true, 500), KeyTransition::Pressed);
        assert_eq!(arb.on_key_event(0x74, true, 600), KeyTransition::HeldRepeat);
        assert!(arb.is_key_down(0x74, 1_000));
        assert!(!arb.is_key_down(0x74, 6_000));
        assert_eq!(arb.on_key_event(0x41, true, 6_100), KeyTransition::Pressed);
        arb.on_focus_lost();
        assert!(!arb.is_key_down(0x41, 6_150));
    }

    #[test]
    fn native_databinding_mcm_diffs_and_applies_ui_events() {
        let mut host = MenuHost::new();
        host.register_tab(MenuTab {
            id_hash: 1,
            owner_id: 7,
            title: "Living World".into(),
            priority: 10,
        })
        .unwrap();
        host.register_item(MenuItem {
            id_hash: 10,
            tab_id_hash: 1,
            owner_id: 7,
            label: "Enable Greetings".into(),
            value: MenuValue::Toggle(false),
            priority: 5,
        })
        .unwrap();
        host.register_item(MenuItem {
            id_hash: 11,
            tab_id_hash: 1,
            owner_id: 7,
            label: "Chatter Rate".into(),
            value: MenuValue::Slider {
                value: 0.5,
                min: 0.0,
                max: 1.0,
                step: 0.1,
            },
            priority: 4,
        })
        .unwrap();

        let mut backend = NativeDatabindingMenuBackend::default();
        backend.render(&host.snapshot()).unwrap();
        let initial_ops = backend.drain_ops();
        assert!(initial_ops
            .iter()
            .any(|op| matches!(op, DatabindingOp::InsertToggleRow { item_id_hash: 10, value: false, .. })));
        assert!(initial_ops
            .iter()
            .any(|op| matches!(op, DatabindingOp::InsertSliderRow { item_id_hash: 11, .. })));

        // Simulate user interacting with native pause-menu UIEVENTS -> updates MenuHost.
        backend
            .apply_native_event(
                &mut host,
                &NativeUiEvent {
                    kind: NativeUiEventKind::ToggleChanged,
                    item_id_hash: 10,
                    bool_val: true,
                    float_val: 0.0,
                    int_val: 0,
                },
            )
            .unwrap();
        backend
            .apply_native_event(
                &mut host,
                &NativeUiEvent {
                    kind: NativeUiEventKind::SliderChanged,
                    item_id_hash: 11,
                    bool_val: false,
                    float_val: 0.9,
                    int_val: 0,
                },
            )
            .unwrap();
        assert_eq!(host.get_toggle(10), Some(true));
        assert_eq!(host.get_slider(11), Some(0.9));
        assert_eq!(host.drain_actions().len(), 2);

        // Next render emits minimal WriteBool/WriteFloat diffs without ClearList rebuild!
        backend.render(&host.snapshot()).unwrap();
        let diff_ops = backend.drain_ops();
        assert_eq!(
            diff_ops,
            vec![
                DatabindingOp::WriteBool {
                    item_id_hash: 10,
                    value: true,
                },
                DatabindingOp::WriteFloat {
                    item_id_hash: 11,
                    value: 0.9,
                },
            ]
        );
    }

    #[test]
    fn action_value_labels_attach_and_clear_with_owner() {
        let mut host = MenuHost::new();
        let owner = 900u64;
        host.register_tab(MenuTab {
            id_hash: 100,
            owner_id: owner,
            title: "Sys".into(),
            priority: 1,
        })
        .unwrap();
        host.register_item(MenuItem {
            id_hash: 200,
            tab_id_hash: 100,
            owner_id: owner,
            label: "Resolve".into(),
            value: MenuValue::Action,
            priority: 10,
        })
        .unwrap();
        host.set_item_value_label(200, "2 conflict(s)");
        assert_eq!(host.item_value_label(200), Some("2 conflict(s)"));
        host.set_item_value_label(200, "   ");
        assert_eq!(host.item_value_label(200), None);
        host.set_item_value_label(200, "Clean");
        host.clear_owner(owner);
        assert_eq!(host.item_value_label(200), None);
    }
}
