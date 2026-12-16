//! Translucent two-tab in-game Stage Director dock, role-colored cast strip,
//! manifest-driven scene filtering, and sequential scene queue state model.
//!
//! Pure `serde`-only state & HiDPI layout geometry shared between overlay rendering
//! and mouse/keyboard hit-testing. Zero engine-specific hashes or model names live here.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::MAX_ACTION_QUEUE;

/// Default toggle virtual-key code (`VK_F8`).
pub const STAGE_DIRECTOR_DEFAULT_TOGGLE_VK: u32 = 0x77;

/// Fallback toggle virtual-key code (`VK_F3`), guaranteed free of plugin conflicts.
pub const STAGE_DIRECTOR_ALT_TOGGLE_VK: u32 = 0x72;

/// Maximum simultaneous cast members tracked in the Stage Director strip.
pub const STAGE_DIRECTOR_MAX_CAST: usize = 4;

/// Maximum queued scenes in the Stage Director playlist.
pub const STAGE_DIRECTOR_MAX_QUEUE: usize = 16;

/// Maximum search query characters in the Scene tab filter box.
pub const STAGE_DIRECTOR_MAX_SEARCH_LEN: usize = 40;

/// Game-agnostic preset IDs exposed in the `PARTNERS -> Summon` grid.
/// Game adapters resolve these IDs to verified native models.
pub const STAGE_DIRECTOR_SUMMON_PRESETS: &[(&str, &str)] = &[
    ("female_default", "Female Default"),
    ("male_default", "Male Default"),
    ("female_heavy", "Female Heavy"),
    ("male_heavy", "Male Heavy"),
    ("male_broad", "Male Broad"),
    ("female_slender", "Female Slender"),
];

/// Stable RGBA color assigned to a cast role slot (pink, sky blue, amber, mint).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DirectorRoleColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl DirectorRoleColor {
    pub const PALETTE: [Self; STAGE_DIRECTOR_MAX_CAST] = [
        Self { r: 244, g: 114, b: 182, a: 255 }, // Role 0: Pink
        Self { r: 96, g: 165, b: 250, a: 255 },  // Role 1: Sky Blue
        Self { r: 251, g: 191, b: 36, a: 255 },  // Role 2: Amber
        Self { r: 52, g: 211, b: 153, a: 255 },  // Role 3: Mint
    ];

    pub const fn for_slot(slot: usize) -> Self {
        Self::PALETTE[slot % Self::PALETTE.len()]
    }

    pub const fn to_rgba(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

/// Top-level dock tabs switched with `Q` / `E` or mouse click.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectorTab {
    #[default]
    Partners,
    Scene,
}

impl DirectorTab {
    pub const fn toggle(self) -> Self {
        match self {
            Self::Partners => Self::Scene,
            Self::Scene => Self::Partners,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Partners => "PARTNERS",
            Self::Scene => "SCENE",
        }
    }
}

/// Sub-tabs inside the `PARTNERS` tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartnersSubTab {
    #[default]
    Nearby,
    Summon,
}

/// Filter toggle for the `PARTNERS -> Nearby` list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NearbyFilter {
    #[default]
    All,
    Available,
}

impl NearbyFilter {
    pub const fn toggle(self) -> Self {
        match self {
            Self::All => Self::Available,
            Self::Available => Self::All,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Available => "Available",
        }
    }
}

/// Scope filter for the `SCENE` tab (`Playable` with current cast vs `All` loaded scenes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneScopeFilter {
    #[default]
    Playable,
    All,
}

impl SceneScopeFilter {
    pub const fn toggle(self) -> Self {
        match self {
            Self::Playable => Self::All,
            Self::All => Self::Playable,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Playable => "Playable",
            Self::All => "All",
        }
    }
}

/// Verified runtime actor identity bound to a picked cast slot.
/// Never re-adopted by proximity if a game handle is recycled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct DirectorActorIdentity {
    pub handle_raw: u32,
    pub handle_gen: u32,
    pub actor_seed: u64,
    pub archetype_hash: u64,
}

impl DirectorActorIdentity {
    pub const fn is_valid(self) -> bool {
        self.handle_raw != 0 && self.handle_gen != 0
    }
}

/// Snapshot view of a nearby actor shown in `PARTNERS -> Nearby` and cast strip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirectorActorView {
    pub identity: DirectorActorIdentity,
    pub label: String,
    pub distance_m: f32,
    pub height_cm: u16,
    pub is_player: bool,
    pub is_summoned: bool,
    pub available: bool,
    /// Short reason the actor cannot be cast right now (`"MOUNTED"`, `"IN SCENE"`); empty when
    /// available.
    pub status_hint: String,
    pub compatible_scene_count: u16,
}

/// Part of the ground placement gizmo under the cursor or being dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PreviewGizmoHandle {
    #[default]
    None,
    /// Inside the ring: drag slides the scene across the ground.
    Move,
    /// On the ring: drag turns the scene about its center.
    Rotate,
}

/// Snapshot view of a loaded manifest scene shown in the `SCENE` tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirectorSceneView {
    pub scene_hash: u64,
    pub scene_id: String,
    pub display_name: String,
    pub pack_id: String,
    pub tags: Vec<String>,
    pub anchors: Vec<String>,
    pub role_count: u8,
    pub playable: bool,
    pub is_mature: bool,
    pub duration_sec: f32,
}

/// Queued scene entry executed sequentially by the Stage Director playlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedSceneEntry {
    pub scene_hash: u64,
    pub scene_id: String,
    pub display_name: String,
    pub role_count: u8,
}

/// Actions emitted by [`StageDirectorState`] toward the runtime host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageDirectorAction {
    PlayScene { scene_hash: u64 },
    StopActiveScene,
    PlayQueue,
    SummonPreset { preset_id: String },
    RemoveSummoned,
    SwapCastRoles,
}

/// Interactive rectangle in screen-space viewport pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DirectorRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl DirectorRect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Clickable UI element resolved by [`StageDirectorLayout::hit_test`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectorHitTarget {
    Tab(DirectorTab),
    PartnersSubTab(PartnersSubTab),
    WatchOnlyToggle,
    NearbyFilterToggle,
    RemoveSummonedButton,
    SceneScopeToggle,
    PackFilterCycle,
    TagFilterCycle,
    AnchorFilterCycle,
    SearchBox,
    ListRow(usize),
    ListRowQueueAdd(usize),
    CastSwapButton,
    CastClearButton,
    QueuePlayButton,
    QueueStopButton,
    QueueClearButton,
    QueueMoveUp(usize),
    QueueMoveDown(usize),
    QueueRemove(usize),
}

/// Single-source-of-truth HiDPI geometry for the translucent left-hand Stage Director dock,
/// bottom-left role-colored cast strip, and optional queue panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageDirectorLayout {
    pub ui_scale: f32,
    pub dock: DirectorRect,
    pub header: DirectorRect,
    pub tab_partners: DirectorRect,
    pub tab_scene: DirectorRect,
    pub toolbar_row1: DirectorRect,
    pub toolbar_row2: DirectorRect,
    pub subtab_nearby: DirectorRect,
    pub subtab_summon: DirectorRect,
    pub watch_toggle: DirectorRect,
    pub nearby_filter_btn: DirectorRect,
    pub remove_summon_btn: DirectorRect,
    pub scene_scope_btn: DirectorRect,
    pub pack_filter_btn: DirectorRect,
    pub tag_filter_btn: DirectorRect,
    pub anchor_filter_btn: DirectorRect,
    pub search_box: DirectorRect,
    pub list_area: DirectorRect,
    pub row_h: f32,
    pub visible_rows: usize,
    pub queue_add_btn_w: f32,
    pub cast_strip: DirectorRect,
    pub cast_swap_btn: DirectorRect,
    pub cast_clear_btn: DirectorRect,
    pub queue_panel: DirectorRect,
    pub queue_play_btn: DirectorRect,
    pub queue_stop_btn: DirectorRect,
    pub queue_clear_btn: DirectorRect,
    pub queue_list_y0: f32,
    pub queue_row_h: f32,
    pub queue_visible_rows: usize,
    pub text_scale: f32,
    pub small_text_scale: f32,
}

impl StageDirectorLayout {
    /// Compute HiDPI-scaled geometry clamped inside `(viewport_w, viewport_h)`.
    /// Occupies ~30% width on the left so the right ~70% remains clear for live 3D picking and preview.
    pub fn compute(viewport_w: u32, viewport_h: u32, queue_len: usize) -> Self {
        let vw = viewport_w.max(640) as f32;
        let vh = viewport_h.max(480) as f32;
        let ui_scale = (vh / 1080.0).clamp(0.85, 2.0);
        let margin = (18.0 * ui_scale).round();
        let pad = (10.0 * ui_scale).round();
        let gap = (8.0 * ui_scale).round();

        let dock_w = (vw * 0.30).clamp(360.0 * ui_scale, 520.0 * ui_scale).min(vw - 2.0 * margin);
        let cast_h = (118.0 * ui_scale).round();
        let dock_y = margin;
        let dock_h = (vh - 2.0 * margin - cast_h - gap).max(240.0 * ui_scale);
        let dock = DirectorRect::new(margin, dock_y, dock_w, dock_h);

        let header_h = (28.0 * ui_scale).round();
        let header = DirectorRect::new(dock.x, dock.y, dock.w, header_h);

        let tab_h = (28.0 * ui_scale).round();
        let tab_y = header.y + header.h;
        let half_w = (dock.w * 0.5).floor();
        let tab_partners = DirectorRect::new(dock.x, tab_y, half_w, tab_h);
        let tab_scene = DirectorRect::new(dock.x + half_w, tab_y, dock.w - half_w, tab_h);

        let tool_h = (26.0 * ui_scale).round();
        let inner_x = dock.x + pad;
        let inner_w = (dock.w - 2.0 * pad).max(200.0);
        let row1_y = tab_y + tab_h + (6.0 * ui_scale).round();
        let row2_y = row1_y + tool_h + (4.0 * ui_scale).round();
        let toolbar_row1 = DirectorRect::new(inner_x, row1_y, inner_w, tool_h);
        let toolbar_row2 = DirectorRect::new(inner_x, row2_y, inner_w, tool_h);

        // PARTNERS toolbar buttons
        let sub_w = ((inner_w - 2.0 * gap) * 0.30).floor();
        let subtab_nearby = DirectorRect::new(inner_x, row1_y, sub_w, tool_h);
        let subtab_summon = DirectorRect::new(inner_x + sub_w + gap, row1_y, sub_w, tool_h);
        let watch_x = subtab_summon.x + subtab_summon.w + gap;
        let watch_toggle =
            DirectorRect::new(watch_x, row1_y, (inner_x + inner_w - watch_x).max(60.0), tool_h);

        let nearby_filter_btn = DirectorRect::new(inner_x, row2_y, (inner_w * 0.48).floor(), tool_h);
        let remove_summon_btn = DirectorRect::new(
            inner_x + (inner_w * 0.52).floor(),
            row2_y,
            (inner_w * 0.48).floor(),
            tool_h,
        );

        // SCENE toolbar chips (row1: Scope + Pack + Tag + Anchor; row2: Search)
        let chip_w = ((inner_w - 3.0 * (4.0 * ui_scale).round()) / 4.0).floor();
        let chip_gap = (4.0 * ui_scale).round();
        let scene_scope_btn = DirectorRect::new(inner_x, row1_y, chip_w, tool_h);
        let pack_filter_btn = DirectorRect::new(inner_x + (chip_w + chip_gap), row1_y, chip_w, tool_h);
        let tag_filter_btn =
            DirectorRect::new(inner_x + 2.0 * (chip_w + chip_gap), row1_y, chip_w, tool_h);
        let anchor_filter_btn = DirectorRect::new(
            inner_x + 3.0 * (chip_w + chip_gap),
            row1_y,
            (inner_x + inner_w - (inner_x + 3.0 * (chip_w + chip_gap))).max(chip_w),
            tool_h,
        );
        let search_box = toolbar_row2;

        // Scrollable list area
        let list_y = row2_y + tool_h + (8.0 * ui_scale).round();
        let footer_h = (22.0 * ui_scale).round();
        let list_h = (dock.y + dock.h - list_y - footer_h - pad).max(60.0);
        let list_area = DirectorRect::new(inner_x, list_y, inner_w, list_h);
        let row_h = (26.0 * ui_scale).round().max(18.0);
        let visible_rows = ((list_h / row_h).floor() as usize).clamp(1, 24);
        let queue_add_btn_w = (28.0 * ui_scale).round();

        // Bottom-left cast strip
        let cast_y = dock.y + dock.h + gap;
        let cast_strip = DirectorRect::new(margin, cast_y, dock_w, cast_h);
        let btn_h = (22.0 * ui_scale).round();
        let btn_w = (68.0 * ui_scale).round();
        let cast_clear_btn = DirectorRect::new(
            cast_strip.x + cast_strip.w - pad - btn_w,
            cast_strip.y + (5.0 * ui_scale).round(),
            btn_w,
            btn_h,
        );
        let cast_swap_btn = DirectorRect::new(
            cast_clear_btn.x - gap - btn_w,
            cast_strip.y + (5.0 * ui_scale).round(),
            btn_w,
            btn_h,
        );

        // Optional Queue panel docked to the immediate right of the main dock (only when non-empty)
        let queue_row_h = (24.0 * ui_scale).round().max(16.0);
        let queue_visible_rows = queue_len.clamp(1, 8);
        let queue_w = (260.0 * ui_scale).round().min((vw - dock.x - dock.w - 2.0 * margin).max(180.0));
        let queue_h = if queue_len > 0 {
            (62.0 * ui_scale).round() + (queue_visible_rows as f32) * queue_row_h + pad
        } else {
            0.0
        };
        let queue_panel = DirectorRect::new(dock.x + dock.w + gap, dock.y, queue_w, queue_h);
        let q_btn_y = queue_panel.y + (28.0 * ui_scale).round();
        let q_btn_w = ((queue_w - 2.0 * pad - 2.0 * chip_gap) / 3.0).floor();
        let queue_play_btn = DirectorRect::new(queue_panel.x + pad, q_btn_y, q_btn_w, btn_h);
        let queue_stop_btn =
            DirectorRect::new(queue_play_btn.x + q_btn_w + chip_gap, q_btn_y, q_btn_w, btn_h);
        let queue_clear_btn =
            DirectorRect::new(queue_stop_btn.x + q_btn_w + chip_gap, q_btn_y, q_btn_w, btn_h);
        let queue_list_y0 = q_btn_y + btn_h + (6.0 * ui_scale).round();

        Self {
            ui_scale,
            dock,
            header,
            tab_partners,
            tab_scene,
            toolbar_row1,
            toolbar_row2,
            subtab_nearby,
            subtab_summon,
            watch_toggle,
            nearby_filter_btn,
            remove_summon_btn,
            scene_scope_btn,
            pack_filter_btn,
            tag_filter_btn,
            anchor_filter_btn,
            search_box,
            list_area,
            row_h,
            visible_rows,
            queue_add_btn_w,
            cast_strip,
            cast_swap_btn,
            cast_clear_btn,
            queue_panel,
            queue_play_btn,
            queue_stop_btn,
            queue_clear_btn,
            queue_list_y0,
            queue_row_h,
            queue_visible_rows,
            text_scale: (1.05 * ui_scale).clamp(0.85, 1.9),
            small_text_scale: (0.9 * ui_scale).clamp(0.75, 1.6),
        }
    }

    /// Returns `true` when `(px, py)` falls over any Stage Director panel (blocking 3D world click-through).
    pub fn contains_point(&self, px: f32, py: f32, queue_visible: bool) -> bool {
        self.dock.contains(px, py)
            || self.cast_strip.contains(px, py)
            || (queue_visible && self.queue_panel.h > 0.0 && self.queue_panel.contains(px, py))
    }

    /// Resolve a screen coordinate `(px, py)` against the interactive controls for the current tab/subtab.
    pub fn hit_test(
        &self,
        px: f32,
        py: f32,
        tab: DirectorTab,
        subtab: PartnersSubTab,
        list_count: usize,
        queue_len: usize,
    ) -> Option<DirectorHitTarget> {
        if self.tab_partners.contains(px, py) {
            return Some(DirectorHitTarget::Tab(DirectorTab::Partners));
        }
        if self.tab_scene.contains(px, py) {
            return Some(DirectorHitTarget::Tab(DirectorTab::Scene));
        }
        if self.cast_swap_btn.contains(px, py) {
            return Some(DirectorHitTarget::CastSwapButton);
        }
        if self.cast_clear_btn.contains(px, py) {
            return Some(DirectorHitTarget::CastClearButton);
        }

        match tab {
            DirectorTab::Partners => {
                if self.subtab_nearby.contains(px, py) {
                    return Some(DirectorHitTarget::PartnersSubTab(PartnersSubTab::Nearby));
                }
                if self.subtab_summon.contains(px, py) {
                    return Some(DirectorHitTarget::PartnersSubTab(PartnersSubTab::Summon));
                }
                if self.watch_toggle.contains(px, py) {
                    return Some(DirectorHitTarget::WatchOnlyToggle);
                }
                if subtab == PartnersSubTab::Nearby && self.nearby_filter_btn.contains(px, py) {
                    return Some(DirectorHitTarget::NearbyFilterToggle);
                }
                if subtab == PartnersSubTab::Summon && self.remove_summon_btn.contains(px, py) {
                    return Some(DirectorHitTarget::RemoveSummonedButton);
                }
            }
            DirectorTab::Scene => {
                if self.scene_scope_btn.contains(px, py) {
                    return Some(DirectorHitTarget::SceneScopeToggle);
                }
                if self.pack_filter_btn.contains(px, py) {
                    return Some(DirectorHitTarget::PackFilterCycle);
                }
                if self.tag_filter_btn.contains(px, py) {
                    return Some(DirectorHitTarget::TagFilterCycle);
                }
                if self.anchor_filter_btn.contains(px, py) {
                    return Some(DirectorHitTarget::AnchorFilterCycle);
                }
                if self.search_box.contains(px, py) {
                    return Some(DirectorHitTarget::SearchBox);
                }
            }
        }

        if self.list_area.contains(px, py) {
            let row = ((py - self.list_area.y) / self.row_h) as usize;
            if row < self.visible_rows && row < list_count {
                if tab == DirectorTab::Scene
                    && px >= self.list_area.x + self.list_area.w - self.queue_add_btn_w
                {
                    return Some(DirectorHitTarget::ListRowQueueAdd(row));
                }
                return Some(DirectorHitTarget::ListRow(row));
            }
        }

        if queue_len > 0 && self.queue_panel.contains(px, py) {
            if self.queue_play_btn.contains(px, py) {
                return Some(DirectorHitTarget::QueuePlayButton);
            }
            if self.queue_stop_btn.contains(px, py) {
                return Some(DirectorHitTarget::QueueStopButton);
            }
            if self.queue_clear_btn.contains(px, py) {
                return Some(DirectorHitTarget::QueueClearButton);
            }
            if py >= self.queue_list_y0 {
                let row = ((py - self.queue_list_y0) / self.queue_row_h) as usize;
                let shown = queue_len.min(self.queue_visible_rows);
                if row < shown {
                    let right = self.queue_panel.x + self.queue_panel.w - (10.0 * self.ui_scale).round();
                    let icon_w = (20.0 * self.ui_scale).round();
                    if px >= right - icon_w {
                        return Some(DirectorHitTarget::QueueRemove(row));
                    }
                    if px >= right - 2.0 * icon_w {
                        return Some(DirectorHitTarget::QueueMoveDown(row));
                    }
                    if px >= right - 3.0 * icon_w {
                        return Some(DirectorHitTarget::QueueMoveUp(row));
                    }
                }
            }
        }

        None
    }
}

/// Complete state of the in-game Stage Director overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct StageDirectorState {
    pub visible: bool,
    pub toggle_vk: u32,
    pub tab: DirectorTab,
    pub partners_subtab: PartnersSubTab,
    pub nearby_filter: NearbyFilter,
    pub watch_only: bool,
    pub scene_scope: SceneScopeFilter,
    pub pack_filter: Option<String>,
    pub tag_filter: Option<String>,
    pub anchor_filter: Option<String>,
    pub search_query: String,
    pub search_active: bool,
    pub selected_index: usize,
    pub scroll_offset: usize,
    pub hovered_list_row: Option<usize>,
    pub hovered_world_actor: Option<DirectorActorIdentity>,
    pub pointer_pos: Option<[f32; 2]>,
    pub rmb_camera_held: bool,
    /// Verified identities of explicitly picked actors (excluding implicit Role 0 player when `!watch_only`).
    pub picked_partners: Vec<DirectorActorIdentity>,
    pub player_identity: Option<DirectorActorIdentity>,
    pub nearby_actors: Vec<DirectorActorView>,
    pub scenes: Vec<DirectorSceneView>,
    pub queue: Vec<QueuedSceneEntry>,
    pub queue_running: bool,
    pub status_banner: String,
    pub preview_time_sec: f32,
    /// User-placed ground world position `[x, y, z]` of the scene center. `None` leaves the scene
    /// where it would stage by itself.
    pub preview_anchor: Option<[f32; 3]>,
    /// User-placed world yaw of the initiator (degrees, `z_up_rh`, `-Y` forward, wrapped to
    /// `(-180, 180]`). `None` keeps the facing the scene would stage with by itself. Placement is
    /// absolute so it does not drift when the cast moves after it was set.
    pub preview_yaw_deg: Option<f32>,
    /// True while sliding the 3D scene preview across the ground with LMB.
    pub preview_dragging: bool,
    /// True while turning the 3D scene preview by its ring with LMB.
    pub preview_rotating: bool,
    /// Gizmo part under the cursor, for hover feedback.
    pub preview_gizmo_hover: PreviewGizmoHandle,
    pending_actions: Vec<StageDirectorAction>,
}

/// Wrap a yaw in degrees to `(-180, 180]`.
fn wrap_yaw_deg(deg: f32) -> f32 {
    let mut next = deg % 360.0;
    if next > 180.0 {
        next -= 360.0;
    } else if next <= -180.0 {
        next += 360.0;
    }
    next
}

impl Default for StageDirectorState {
    fn default() -> Self {
        Self::new()
    }
}

impl StageDirectorState {
    pub fn new() -> Self {
        Self {
            visible: false,
            toggle_vk: STAGE_DIRECTOR_DEFAULT_TOGGLE_VK,
            tab: DirectorTab::Partners,
            partners_subtab: PartnersSubTab::Nearby,
            nearby_filter: NearbyFilter::All,
            watch_only: false,
            scene_scope: SceneScopeFilter::Playable,
            pack_filter: None,
            tag_filter: None,
            anchor_filter: None,
            search_query: String::new(),
            search_active: false,
            selected_index: 0,
            scroll_offset: 0,
            hovered_list_row: None,
            hovered_world_actor: None,
            pointer_pos: None,
            rmb_camera_held: false,
            picked_partners: Vec::new(),
            player_identity: None,
            nearby_actors: Vec::new(),
            scenes: Vec::new(),
            queue: Vec::new(),
            queue_running: false,
            status_banner: String::new(),
            preview_time_sec: 0.0,
            preview_anchor: None,
            preview_yaw_deg: None,
            preview_dragging: false,
            preview_rotating: false,
            preview_gizmo_hover: PreviewGizmoHandle::None,
            pending_actions: Vec::new(),
        }
    }

    pub fn open(&mut self) {
        self.visible = true;
        self.search_active = false;
        self.rmb_camera_held = false;
        self.end_preview_drag();
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.search_active = false;
        self.rmb_camera_held = false;
        self.end_preview_drag();
        self.hovered_list_row = None;
        self.hovered_world_actor = None;
        self.pointer_pos = None;
    }

    /// Release any gizmo drag and hover (mouse up, focus loss, tab switch, close).
    pub fn end_preview_drag(&mut self) {
        self.preview_dragging = false;
        self.preview_rotating = false;
        self.preview_gizmo_hover = PreviewGizmoHandle::None;
    }

    /// True once the user has moved or turned the scene away from where it stages by itself.
    pub fn has_preview_placement(&self) -> bool {
        self.preview_anchor.is_some() || self.preview_yaw_deg.is_some()
    }

    /// Pin the scene to an absolute ground position and initiator yaw (degrees).
    pub fn place_preview(&mut self, anchor: [f32; 3], yaw_deg: f32) {
        if anchor.iter().all(|v| v.is_finite()) && yaw_deg.is_finite() {
            self.preview_anchor = Some(anchor);
            self.preview_yaw_deg = Some(wrap_yaw_deg(yaw_deg));
        }
    }

    /// Hand the scene back to where it stages by itself.
    pub fn reset_preview_placement(&mut self) {
        self.preview_anchor = None;
        self.preview_yaw_deg = None;
        self.end_preview_drag();
    }

    /// Turn a placed scene by `delta_deg`, wrapped to `(-180, 180]`. A scene that has no placed
    /// yaw yet is left alone: the caller pins it with [`Self::place_preview`] first.
    pub fn rotate_preview_yaw(&mut self, delta_deg: f32) {
        if !delta_deg.is_finite() {
            return;
        }
        if let Some(yaw) = self.preview_yaw_deg.as_mut() {
            *yaw = wrap_yaw_deg(*yaw + delta_deg);
        }
    }

    pub fn toggle(&mut self) -> bool {
        if self.visible {
            self.close();
        } else {
            self.open();
        }
        self.visible
    }

    pub fn switch_tab(&mut self, tab: DirectorTab) {
        if self.tab != tab {
            self.tab = tab;
            self.selected_index = 0;
            self.scroll_offset = 0;
            self.hovered_list_row = None;
            self.search_active = false;
            self.end_preview_drag();
        }
    }

    pub fn set_partners_subtab(&mut self, subtab: PartnersSubTab) {
        if self.partners_subtab != subtab {
            self.partners_subtab = subtab;
            self.selected_index = 0;
            self.scroll_offset = 0;
            self.hovered_list_row = None;
        }
    }

    /// Return the effective ordered cast identities for scene playback & role coloring.
    /// When `watch_only` is `false`, the verified player occupies Role 0 followed by picked partners.
    /// When `watch_only` is `true`, only explicitly picked partners occupy Roles 0..N.
    pub fn effective_cast(&self) -> Vec<DirectorActorIdentity> {
        let mut out = Vec::with_capacity(STAGE_DIRECTOR_MAX_CAST);
        if !self.watch_only {
            if let Some(player) = self.player_identity.filter(|id| id.is_valid()) {
                out.push(player);
            }
        }
        for &partner in &self.picked_partners {
            if out.len() >= STAGE_DIRECTOR_MAX_CAST {
                break;
            }
            if partner.is_valid() && !out.contains(&partner) {
                out.push(partner);
            }
        }
        out
    }

    /// Role index (`0..STAGE_DIRECTOR_MAX_CAST`) of a given verified actor, if currently in the cast.
    pub fn role_slot_of(&self, identity: DirectorActorIdentity) -> Option<usize> {
        self.effective_cast()
            .into_iter()
            .position(|id| id == identity)
    }

    /// Pick a partner into the cast (idempotent; respects [`STAGE_DIRECTOR_MAX_CAST`]).
    /// Returns `true` if the actor was newly added.
    pub fn pick_partner(&mut self, identity: DirectorActorIdentity) -> bool {
        if !identity.is_valid() {
            return false;
        }
        if !self.watch_only && self.player_identity == Some(identity) {
            return false;
        }
        if self.picked_partners.contains(&identity) {
            return false;
        }
        let max_partners = if self.watch_only {
            STAGE_DIRECTOR_MAX_CAST
        } else {
            STAGE_DIRECTOR_MAX_CAST.saturating_sub(usize::from(self.player_identity.is_some()))
        };
        if self.picked_partners.len() >= max_partners {
            self.status_banner = format!("Cast limit ({STAGE_DIRECTOR_MAX_CAST}) reached");
            return false;
        }
        self.picked_partners.push(identity);
        true
    }

    /// Unpick a previously selected partner. Returns `true` if removed.
    pub fn unpick_partner(&mut self, identity: DirectorActorIdentity) -> bool {
        let before = self.picked_partners.len();
        self.picked_partners.retain(|&id| id != identity);
        self.picked_partners.len() != before
    }

    /// Toggle partner membership in the cast. Returns `true` if now picked.
    pub fn toggle_partner(&mut self, identity: DirectorActorIdentity) -> bool {
        if self.picked_partners.contains(&identity) {
            self.unpick_partner(identity);
            false
        } else {
            self.pick_partner(identity)
        }
    }

    /// Prune any picked partners whose verified `(handle, seed, model)` is no longer present in `live`.
    pub fn retain_live_partners(&mut self, live: &[DirectorActorIdentity]) {
        self.picked_partners.retain(|id| live.contains(id));
    }

    pub fn clear_partners(&mut self) {
        self.picked_partners.clear();
    }

    pub fn swap_cast_order(&mut self) {
        if self.picked_partners.len() >= 2 {
            self.picked_partners.swap(0, 1);
        }
        self.push_action(StageDirectorAction::SwapCastRoles);
    }

    pub fn toggle_watch_only(&mut self) {
        self.watch_only = !self.watch_only;
        if !self.watch_only {
            if let Some(player) = self.player_identity {
                self.picked_partners.retain(|&id| id != player);
            }
            let max_partners =
                STAGE_DIRECTOR_MAX_CAST.saturating_sub(usize::from(self.player_identity.is_some()));
            self.picked_partners.truncate(max_partners);
        }
    }

    /// Nearby actors matching the current `NearbyFilter`.
    pub fn filtered_nearby(&self) -> Vec<&DirectorActorView> {
        self.nearby_actors
            .iter()
            .filter(|a| match self.nearby_filter {
                NearbyFilter::All => true,
                NearbyFilter::Available => a.available,
            })
            .collect()
    }

    /// Distinct pack IDs across all loaded scenes, sorted deterministically.
    pub fn distinct_packs(&self) -> Vec<String> {
        let set: BTreeSet<&str> = self.scenes.iter().map(|s| s.pack_id.as_str()).collect();
        set.into_iter().map(String::from).collect()
    }

    /// Distinct manifest tags across all loaded scenes, sorted deterministically.
    pub fn distinct_tags(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for s in &self.scenes {
            for t in &s.tags {
                if !t.is_empty() {
                    set.insert(t.as_str());
                }
            }
        }
        set.into_iter().map(String::from).collect()
    }

    /// Distinct anchor names across all loaded scenes, sorted deterministically.
    pub fn distinct_anchors(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for s in &self.scenes {
            for a in &s.anchors {
                if !a.is_empty() {
                    set.insert(a.as_str());
                }
            }
        }
        set.into_iter().map(String::from).collect()
    }

    fn cycle_optional_filter(current: &mut Option<String>, values: &[String]) {
        if values.is_empty() {
            *current = None;
            return;
        }
        *current = match current.as_deref() {
            None => Some(values[0].clone()),
            Some(cur) => {
                let next_idx = values
                    .iter()
                    .position(|v| v == cur)
                    .map(|i| i + 1)
                    .unwrap_or(0);
                values.get(next_idx).cloned()
            }
        };
    }

    pub fn cycle_pack_filter(&mut self) {
        let packs = self.distinct_packs();
        Self::cycle_optional_filter(&mut self.pack_filter, &packs);
        self.selected_index = 0;
        self.scroll_offset = 0;
    }

    pub fn cycle_tag_filter(&mut self) {
        let tags = self.distinct_tags();
        Self::cycle_optional_filter(&mut self.tag_filter, &tags);
        self.selected_index = 0;
        self.scroll_offset = 0;
    }

    pub fn cycle_anchor_filter(&mut self) {
        let anchors = self.distinct_anchors();
        Self::cycle_optional_filter(&mut self.anchor_filter, &anchors);
        self.selected_index = 0;
        self.scroll_offset = 0;
    }

    /// Scenes matching the active `Playable`/`All`, `Pack`, `Tag`, `Anchor`, and search filters.
    pub fn filtered_scenes(&self) -> Vec<&DirectorSceneView> {
        let q = self.search_query.trim().to_ascii_lowercase();
        self.scenes
            .iter()
            .filter(|s| {
                if self.scene_scope == SceneScopeFilter::Playable && !s.playable {
                    return false;
                }
                if let Some(ref pack) = self.pack_filter {
                    if &s.pack_id != pack {
                        return false;
                    }
                }
                if let Some(ref tag) = self.tag_filter {
                    if !s.tags.iter().any(|t| t == tag) {
                        return false;
                    }
                }
                if let Some(ref anchor) = self.anchor_filter {
                    if !s.anchors.iter().any(|a| a == anchor) {
                        return false;
                    }
                }
                if !q.is_empty() {
                    let matches = s.display_name.to_ascii_lowercase().contains(&q)
                        || s.scene_id.to_ascii_lowercase().contains(&q)
                        || s.pack_id.to_ascii_lowercase().contains(&q)
                        || s.tags.iter().any(|t| t.to_ascii_lowercase().contains(&q));
                    if !matches {
                        return false;
                    }
                }
                true
            })
            .collect()
    }

    /// Number of rows in the currently active list (`Nearby`, `Summon`, or `Scene`).
    pub fn active_list_len(&self) -> usize {
        match self.tab {
            DirectorTab::Partners => match self.partners_subtab {
                PartnersSubTab::Nearby => self.filtered_nearby().len(),
                PartnersSubTab::Summon => STAGE_DIRECTOR_SUMMON_PRESETS.len(),
            },
            DirectorTab::Scene => self.filtered_scenes().len(),
        }
    }

    /// Scene currently hovered or selected on the `SCENE` tab (drives live 3D hologram preview).
    pub fn preview_target_scene(&self) -> Option<&DirectorSceneView> {
        if self.tab != DirectorTab::Scene {
            return None;
        }
        let scenes = self.filtered_scenes();
        if scenes.is_empty() {
            return None;
        }
        let idx = self
            .hovered_list_row
            .map(|r| self.scroll_offset + r)
            .filter(|&i| i < scenes.len())
            .unwrap_or_else(|| self.selected_index.min(scenes.len() - 1));
        scenes.get(idx).copied()
    }

    pub fn clamp_selection(&mut self, visible_rows: usize) {
        let len = self.active_list_len();
        let vis = visible_rows.max(1);
        if len == 0 {
            self.selected_index = 0;
            self.scroll_offset = 0;
            return;
        }
        self.selected_index = self.selected_index.min(len - 1);
        if self.selected_index < self.scroll_offset {
            self.scroll_offset = self.selected_index;
        } else if self.selected_index >= self.scroll_offset + vis {
            self.scroll_offset = self.selected_index + 1 - vis;
        }
        let max_scroll = len.saturating_sub(vis);
        self.scroll_offset = self.scroll_offset.min(max_scroll);
    }

    pub fn move_selection(&mut self, delta: isize, visible_rows: usize) {
        let len = self.active_list_len();
        if len == 0 {
            self.selected_index = 0;
            self.scroll_offset = 0;
            return;
        }
        let cur = self.selected_index.min(len - 1) as isize;
        let next = (cur + delta).rem_euclid(len as isize) as usize;
        self.selected_index = next;
        self.clamp_selection(visible_rows);
    }

    pub fn scroll_by(&mut self, delta: isize, visible_rows: usize) {
        let len = self.active_list_len();
        let max_scroll = len.saturating_sub(visible_rows.max(1));
        let next = (self.scroll_offset as isize + delta).clamp(0, max_scroll as isize) as usize;
        self.scroll_offset = next;
    }

    pub fn push_search_char(&mut self, ch: char) {
        if self.search_query.len() < STAGE_DIRECTOR_MAX_SEARCH_LEN && !ch.is_control() {
            self.search_query.push(ch);
            self.selected_index = 0;
            self.scroll_offset = 0;
        }
    }

    pub fn pop_search_char(&mut self) {
        if self.search_query.pop().is_some() {
            self.selected_index = 0;
            self.scroll_offset = 0;
        }
    }

    pub fn clear_search(&mut self) {
        self.search_query.clear();
        self.search_active = false;
        self.selected_index = 0;
        self.scroll_offset = 0;
    }

    /// Append a scene to the sequential queue (bounded by [`STAGE_DIRECTOR_MAX_QUEUE`]).
    pub fn enqueue_scene(&mut self, scene: &DirectorSceneView) -> bool {
        if self.queue.len() >= STAGE_DIRECTOR_MAX_QUEUE {
            self.status_banner = format!("Queue full ({STAGE_DIRECTOR_MAX_QUEUE} max)");
            return false;
        }
        self.queue.push(QueuedSceneEntry {
            scene_hash: scene.scene_hash,
            scene_id: scene.scene_id.clone(),
            display_name: scene.display_name.clone(),
            role_count: scene.role_count,
        });
        true
    }

    pub fn queue_move_up(&mut self, idx: usize) {
        if idx > 0 && idx < self.queue.len() {
            self.queue.swap(idx - 1, idx);
        }
    }

    pub fn queue_move_down(&mut self, idx: usize) {
        if idx + 1 < self.queue.len() {
            self.queue.swap(idx, idx + 1);
        }
    }

    pub fn queue_remove(&mut self, idx: usize) {
        if idx < self.queue.len() {
            self.queue.remove(idx);
            if self.queue.is_empty() {
                self.queue_running = false;
            }
        }
    }

    pub fn queue_clear(&mut self) {
        self.queue.clear();
        self.queue_running = false;
    }

    /// Activate the currently selected row (`Enter` / click).
    pub fn activate_selected(&mut self) {
        match self.tab {
            DirectorTab::Partners => match self.partners_subtab {
                PartnersSubTab::Nearby => {
                    let target = self
                        .filtered_nearby()
                        .get(self.selected_index)
                        .map(|a| a.identity);
                    if let Some(id) = target {
                        self.toggle_partner(id);
                    }
                }
                PartnersSubTab::Summon => {
                    if let Some(&(preset_id, _)) =
                        STAGE_DIRECTOR_SUMMON_PRESETS.get(self.selected_index)
                    {
                        self.push_action(StageDirectorAction::SummonPreset {
                            preset_id: preset_id.to_string(),
                        });
                    }
                }
            },
            DirectorTab::Scene => {
                let target = self
                    .filtered_scenes()
                    .get(self.selected_index)
                    .map(|s| s.scene_hash);
                if let Some(scene_hash) = target {
                    self.push_action(StageDirectorAction::PlayScene { scene_hash });
                }
            }
        }
    }

    /// Handle a resolved UI click from [`StageDirectorLayout::hit_test`].
    pub fn handle_hit(&mut self, target: DirectorHitTarget, visible_rows: usize) {
        match target {
            DirectorHitTarget::Tab(t) => self.switch_tab(t),
            DirectorHitTarget::PartnersSubTab(sub) => self.set_partners_subtab(sub),
            DirectorHitTarget::WatchOnlyToggle => self.toggle_watch_only(),
            DirectorHitTarget::NearbyFilterToggle => {
                self.nearby_filter = self.nearby_filter.toggle();
                self.clamp_selection(visible_rows);
            }
            DirectorHitTarget::RemoveSummonedButton => {
                self.push_action(StageDirectorAction::RemoveSummoned);
            }
            DirectorHitTarget::SceneScopeToggle => {
                self.scene_scope = self.scene_scope.toggle();
                self.selected_index = 0;
                self.scroll_offset = 0;
            }
            DirectorHitTarget::PackFilterCycle => self.cycle_pack_filter(),
            DirectorHitTarget::TagFilterCycle => self.cycle_tag_filter(),
            DirectorHitTarget::AnchorFilterCycle => self.cycle_anchor_filter(),
            DirectorHitTarget::SearchBox => {
                self.search_active = !self.search_active;
            }
            DirectorHitTarget::ListRow(vis_row) => {
                let abs_idx = self.scroll_offset + vis_row;
                if abs_idx < self.active_list_len() {
                    self.selected_index = abs_idx;
                    self.activate_selected();
                }
            }
            DirectorHitTarget::ListRowQueueAdd(vis_row) => {
                let abs_idx = self.scroll_offset + vis_row;
                let cloned = self.filtered_scenes().get(abs_idx).cloned().cloned();
                if let Some(scene) = cloned {
                    self.enqueue_scene(&scene);
                }
            }
            DirectorHitTarget::CastSwapButton => self.swap_cast_order(),
            DirectorHitTarget::CastClearButton => self.clear_partners(),
            DirectorHitTarget::QueuePlayButton => {
                if !self.queue.is_empty() {
                    self.push_action(StageDirectorAction::PlayQueue);
                }
            }
            DirectorHitTarget::QueueStopButton => {
                self.queue_running = false;
                self.push_action(StageDirectorAction::StopActiveScene);
            }
            DirectorHitTarget::QueueClearButton => self.queue_clear(),
            DirectorHitTarget::QueueMoveUp(idx) => self.queue_move_up(idx),
            DirectorHitTarget::QueueMoveDown(idx) => self.queue_move_down(idx),
            DirectorHitTarget::QueueRemove(idx) => self.queue_remove(idx),
        }
    }

    pub fn push_action(&mut self, action: StageDirectorAction) {
        if self.pending_actions.len() < MAX_ACTION_QUEUE {
            self.pending_actions.push(action);
        }
    }

    pub fn drain_actions(&mut self) -> Vec<StageDirectorAction> {
        std::mem::take(&mut self.pending_actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(raw: u32) -> DirectorActorIdentity {
        DirectorActorIdentity {
            handle_raw: raw,
            handle_gen: 1,
            actor_seed: u64::from(raw) * 17,
            archetype_hash: 0xAA00 + u64::from(raw),
        }
    }

    fn sample_scene(
        hash: u64,
        name: &str,
        pack: &str,
        tags: &[&str],
        anchors: &[&str],
        playable: bool,
    ) -> DirectorSceneView {
        DirectorSceneView {
            scene_hash: hash,
            scene_id: name.to_ascii_lowercase().replace(' ', "_"),
            display_name: name.into(),
            pack_id: pack.into(),
            tags: tags.iter().map(|s| (*s).into()).collect(),
            anchors: anchors.iter().map(|s| (*s).into()).collect(),
            role_count: 2,
            playable,
            is_mature: false,
            duration_sec: 4.0,
        }
    }

    #[test]
    fn cast_picking_watch_only_and_identity_retention() {
        let mut dir = StageDirectorState::new();
        dir.player_identity = Some(id(10));
        assert_eq!(dir.effective_cast(), vec![id(10)]);
        assert_eq!(dir.role_slot_of(id(10)), Some(0));

        assert!(dir.pick_partner(id(20)));
        assert!(!dir.pick_partner(id(20)), "duplicate pick is a no-op");
        assert_eq!(dir.effective_cast(), vec![id(10), id(20)]);
        assert_eq!(dir.role_slot_of(id(20)), Some(1));

        // Watch-only excludes player from effective cast so picked NPCs play alone.
        dir.toggle_watch_only();
        assert!(dir.watch_only);
        assert!(dir.pick_partner(id(30)));
        assert_eq!(dir.effective_cast(), vec![id(20), id(30)]);
        assert_eq!(dir.role_slot_of(id(10)), None);
        assert_eq!(dir.role_slot_of(id(20)), Some(0));
        assert_eq!(dir.role_slot_of(id(30)), Some(1));

        // Recycled handle with changed seed/model is pruned cleanly.
        let mut recycled = id(30);
        recycled.actor_seed = 999_999;
        dir.retain_live_partners(&[id(20), recycled]);
        assert_eq!(dir.effective_cast(), vec![id(20)]);
    }

    #[test]
    fn scene_filters_search_and_queue_operations_work() {
        let mut dir = StageDirectorState::new();
        dir.scenes = vec![
            sample_scene(1, "Tonic Feed", "pack.tonic", &["care", "kneel"], &["open_ground"], true),
            sample_scene(2, "Wall Pin", "pack.cqc", &["combat"], &["wall"], false),
            sample_scene(3, "Camp Toast", "pack.social", &["social"], &["open_ground", "chair"], true),
        ];
        dir.switch_tab(DirectorTab::Scene);

        // Default Playable scope hides non-playable Wall Pin.
        assert_eq!(dir.filtered_scenes().len(), 2);

        // Toggle to All shows all 3.
        dir.handle_hit(DirectorHitTarget::SceneScopeToggle, 10);
        assert_eq!(dir.filtered_scenes().len(), 3);

        // Anchor filter cycles cleanly.
        dir.cycle_anchor_filter(); // chair
        assert_eq!(dir.anchor_filter.as_deref(), Some("chair"));
        assert_eq!(dir.filtered_scenes().len(), 1);
        assert_eq!(dir.filtered_scenes()[0].scene_hash, 3);

        // Reset anchor filter to None via full cycle (chair -> open_ground -> wall -> None).
        dir.cycle_anchor_filter();
        dir.cycle_anchor_filter();
        dir.cycle_anchor_filter();
        assert_eq!(dir.anchor_filter, None);

        // Search narrows by substring.
        for ch in "tonic".chars() {
            dir.push_search_char(ch);
        }
        assert_eq!(dir.filtered_scenes().len(), 1);
        assert_eq!(dir.filtered_scenes()[0].scene_hash, 1);

        // Enqueue via '+' button, reorder, play, remove.
        dir.clear_search();
        dir.handle_hit(DirectorHitTarget::ListRowQueueAdd(0), 10);
        dir.handle_hit(DirectorHitTarget::ListRowQueueAdd(2), 10);
        assert_eq!(dir.queue.len(), 2);
        assert_eq!(dir.queue[0].scene_hash, 1);
        assert_eq!(dir.queue[1].scene_hash, 3);
        dir.handle_hit(DirectorHitTarget::QueueMoveUp(1), 10);
        assert_eq!(dir.queue[0].scene_hash, 3);
        dir.handle_hit(DirectorHitTarget::QueuePlayButton, 10);
        assert_eq!(dir.drain_actions(), vec![StageDirectorAction::PlayQueue]);
    }

    #[test]
    fn hidpi_layout_keeps_dock_left_and_hit_tests_cleanly() {
        for (w, h) in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)] {
            let lay = StageDirectorLayout::compute(w, h, 3);
            assert!(lay.dock.x >= 0.0);
            assert!(lay.dock.x + lay.dock.w < (w as f32) * 0.45);
            assert!(lay.cast_strip.y + lay.cast_strip.h <= h as f32);
            assert!(lay.visible_rows >= 4);

            // Right half of the screen is open for 3D world picking.
            assert!(!lay.contains_point((w as f32) * 0.75, (h as f32) * 0.5, true));

            // Tab buttons hit-test accurately.
            assert_eq!(
                lay.hit_test(
                    lay.tab_scene.x + 10.0,
                    lay.tab_scene.y + 10.0,
                    DirectorTab::Partners,
                    PartnersSubTab::Nearby,
                    5,
                    3
                ),
                Some(DirectorHitTarget::Tab(DirectorTab::Scene))
            );

            // Queue '+' hit-tests on right edge of scene rows.
            assert_eq!(
                lay.hit_test(
                    lay.list_area.x + lay.list_area.w - 4.0,
                    lay.list_area.y + 4.0,
                    DirectorTab::Scene,
                    PartnersSubTab::Nearby,
                    5,
                    3
                ),
                Some(DirectorHitTarget::ListRowQueueAdd(0))
            );
        }
    }

    #[test]
    fn preview_placement_rotate_and_reset_wraps_cleanly() {
        let mut dir = StageDirectorState::new();
        assert!(!dir.has_preview_placement());
        // An unplaced scene has no yaw of its own to turn.
        dir.rotate_preview_yaw(30.0);
        assert_eq!(dir.preview_yaw_deg, None);

        dir.place_preview([1.2, 3.4, 0.0], 0.0);
        assert!(dir.has_preview_placement());
        dir.preview_dragging = true;
        dir.preview_rotating = true;
        dir.preview_gizmo_hover = PreviewGizmoHandle::Rotate;
        dir.rotate_preview_yaw(195.0);
        assert!((dir.preview_yaw_deg.unwrap() - (-165.0)).abs() < 1e-4);
        dir.rotate_preview_yaw(-30.0);
        assert!((dir.preview_yaw_deg.unwrap() - 165.0).abs() < 1e-4);
        dir.rotate_preview_yaw(f32::NAN);
        assert!((dir.preview_yaw_deg.unwrap() - 165.0).abs() < 1e-4);
        dir.place_preview([f32::NAN, 0.0, 0.0], 10.0);
        assert_eq!(dir.preview_anchor, Some([1.2, 3.4, 0.0]));
        dir.place_preview([2.0, 2.0, 0.5], 540.0);
        assert!((dir.preview_yaw_deg.unwrap() - 180.0).abs() < 1e-4);

        // Closing the dock drops the drag but keeps the placement for the next open.
        dir.close();
        assert!(!dir.preview_dragging && !dir.preview_rotating);
        assert_eq!(dir.preview_gizmo_hover, PreviewGizmoHandle::None);
        assert_eq!(dir.preview_anchor, Some([2.0, 2.0, 0.5]));

        dir.reset_preview_placement();
        assert!(!dir.has_preview_placement());
        assert!(!dir.preview_dragging);
    }
}
