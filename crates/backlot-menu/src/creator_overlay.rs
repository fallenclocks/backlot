//! Compact in-game ImGui creator overlay state and action queue model.

use crate::MAX_ACTION_QUEUE;
use serde::{Deserialize, Serialize};

/// Total interactive rows displayed in the compact `[F9]` Creator Overlay.
pub const CREATOR_OVERLAY_ROW_COUNT: usize = 27;

/// Step size (millimeters) per horizontal adjustment on Body Calibrator region rows.
pub const BODY_CALIBRATION_STEP_MM: i16 = 5;

/// Step size (millimeters) per horizontal adjustment on Socket Offset nudge rows.
pub const SOCKET_NUDGE_STEP_MM: i16 = 2;

/// Single-source-of-truth HiDPI panel geometry for the `[F9]` Creator Overlay,
/// shared identically between overlay rendering and mouse pointer hit-testing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CreatorOverlayLayout {
    pub ui_scale: f32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub header_h: f32,
    pub telemetry_y: f32,
    pub telemetry_h: f32,
    pub row_y0: f32,
    pub row_h: f32,
    pub text_scale: f32,
    pub header_text_scale: f32,
}

impl CreatorOverlayLayout {
    /// Compute HiDPI-scaled panel geometry clamped strictly inside `(viewport_w, viewport_h)`
    /// so all [`CREATOR_OVERLAY_ROW_COUNT`] rows remain crisp and clickable on 720p, 1080p, 1440p, and 4K.
    pub fn compute(viewport_w: u32, viewport_h: u32, perf_hud_visible: bool) -> Self {
        let vw = viewport_w.max(480) as f32;
        let vh = viewport_h.max(360) as f32;
        let ui_scale = (vh / 1080.0).clamp(1.0, 2.0);
        let margin = (24.0 * ui_scale).round();
        let bottom_margin = (16.0 * ui_scale).round();
        let width = (480.0 * ui_scale).min((vw - 2.0 * margin).max(360.0));
        let x = (vw - (width + margin)).max(margin * 0.5);

        let header_h = (28.0 * ui_scale).round();
        let telemetry_h = (22.0 * ui_scale).round();
        let rows_top_pad = (6.0 * ui_scale).round();
        let bottom_pad = (10.0 * ui_scale).round();
        let chrome_h = header_h + telemetry_h + rows_top_pad + bottom_pad;

        let desired_row_h = (22.0 * ui_scale).round();
        let desired_text_scale = 1.15 * ui_scale;
        let rows_f = CREATOR_OVERLAY_ROW_COUNT as f32;
        let desired_height = chrome_h + rows_f * desired_row_h;
        let max_panel_h = (vh - 2.0 * bottom_margin).max(chrome_h + rows_f * 12.0);

        let (row_h, text_scale) = if desired_height <= max_panel_h {
            (desired_row_h, desired_text_scale)
        } else {
            let avail_rows_h = (max_panel_h - chrome_h).max(rows_f * 12.0);
            let fitted_row_h = (avail_rows_h / rows_f).floor().max(12.0);
            let fitted_text = (desired_text_scale * (fitted_row_h / desired_row_h))
                .clamp(0.85, desired_text_scale);
            (fitted_row_h, fitted_text)
        };
        let height = chrome_h + rows_f * row_h;

        let mut y = if perf_hud_visible {
            (246.0 * ui_scale).min(vh * 0.28)
        } else {
            (72.0 * ui_scale).min(vh * 0.10)
        };
        if y + height > vh - bottom_margin {
            y = (vh - bottom_margin - height).max(bottom_margin);
        }

        let telemetry_y = y + header_h;
        let row_y0 = telemetry_y + telemetry_h + rows_top_pad;
        let header_text_scale = (1.15 * ui_scale).min(text_scale * 1.05).max(1.0);

        Self {
            ui_scale,
            x,
            y,
            width,
            height,
            header_h,
            telemetry_y,
            telemetry_h,
            row_y0,
            row_h,
            text_scale,
            header_text_scale,
        }
    }

    /// Hit-test a pointer coordinate `(px, py)` against the interactive rows.
    /// Returns `Some(row_index)` in `0..CREATOR_OVERLAY_ROW_COUNT` when inside a row.
    pub fn hit_test_row(&self, px: f32, py: f32) -> Option<usize> {
        if px < self.x || px > self.x + self.width || py < self.row_y0 {
            return None;
        }
        let rows_end = self.row_y0 + (CREATOR_OVERLAY_ROW_COUNT as f32) * self.row_h;
        if py >= rows_end {
            return None;
        }
        let row = ((py - self.row_y0) / self.row_h) as usize;
        (row < CREATOR_OVERLAY_ROW_COUNT).then_some(row)
    }
}

/// Anatomical body region tuned by the `[F9]` Live Body Calibrator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyCalibrationRegion {
    ChestAnterior,
    ChestPosterior,
    BellyAnterior,
    PelvisAnterior,
    HipWidth,
    LimbRadius,
}

impl BodyCalibrationRegion {
    pub const ALL: [Self; 6] = [
        Self::ChestAnterior,
        Self::ChestPosterior,
        Self::BellyAnterior,
        Self::PelvisAnterior,
        Self::HipWidth,
        Self::LimbRadius,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ChestAnterior => "chest_anterior",
            Self::ChestPosterior => "chest_posterior",
            Self::BellyAnterior => "belly_anterior",
            Self::PelvisAnterior => "pelvis_anterior",
            Self::HipWidth => "hip_width",
            Self::LimbRadius => "limb_radius",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ChestAnterior => "Body Chest Ant",
            Self::ChestPosterior => "Body Chest Post",
            Self::BellyAnterior => "Body Belly Ant",
            Self::PelvisAnterior => "Body Pelvis Ant",
            Self::HipWidth => "Body Hip Width",
            Self::LimbRadius => "Body Limb Radius",
        }
    }

    pub const fn clamp_bounds_mm(self) -> (i16, i16) {
        match self {
            Self::LimbRadius => (-80, 100),
            _ => (-150, 150),
        }
    }
}

/// Wireframe and debug visualization toggles for the creator overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OverlayWireframeFlags {
    pub show_sockets: bool,
    pub show_corridors: bool,
    pub show_ik_pins: bool,
    pub show_sdf_slice: bool,
}

/// Timeline playback and active node inspection state for the creator overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayTimelineState {
    pub paused: bool,
    pub playback_rate: f32,
    pub phase_warp_profile: u8,
    pub active_scene_id: Option<u64>,
    pub active_node_id: String,
    pub normalized_phase: f32,
}

impl Default for OverlayTimelineState {
    fn default() -> Self {
        Self {
            paused: false,
            playback_rate: 1.0,
            phase_warp_profile: 0,
            active_scene_id: None,
            active_node_id: String::new(),
            normalized_phase: 0.0,
        }
    }
}

/// Live tuning sliders for spatial nudges, spring physics, and contact drivers.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayTuningSliders {
    pub nudge_dy_mm: f32,
    pub nudge_dz_mm: f32,
    pub spring_freq_scale: f32,
    pub spring_damping_scale: f32,
    pub contact_driver_weight: f32,
    pub first_person_stabilizer: bool,
}

impl Default for OverlayTuningSliders {
    fn default() -> Self {
        Self {
            nudge_dy_mm: 0.0,
            nudge_dz_mm: 0.0,
            spring_freq_scale: 1.0,
            spring_damping_scale: 1.0,
            contact_driver_weight: 1.0,
            first_person_stabilizer: false,
        }
    }
}

/// Commands emitted by the compact creator overlay toward the runtime host.
#[derive(Debug, Clone, PartialEq)]
pub enum CreatorOverlayAction {
    TogglePause,
    StepFrame,
    SetPlaybackRate(f32),
    SetPhaseWarp(u8),
    JumpToNode { scene_id: u64, node_id: String },
    CycleGarmentState { slot: u8, state: u8 },
    ToggleFirstPersonStabilizer(bool),
    HotReloadPacks,
    SaveNudges,
    ToggleBodyProxyWireframe,
    ToggleCorridorDebugWireframe,
    AdjustBodyRegionMm {
        region: BodyCalibrationRegion,
        delta_mm: i16,
    },
    ResetBodyCalibration,
    SaveUserBodyCalibration,
    ExportAuthorBodyProfile,
}

/// Complete state of the compact in-game ImGui creator overlay.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreatorOverlayState {
    pub visible: bool,
    pub selected_row: usize,
    pub wireframes: OverlayWireframeFlags,
    pub show_body_proxy: bool,
    pub show_corridor_debug: bool,
    pub body_chest_ant_delta_mm: i16,
    pub body_chest_post_delta_mm: i16,
    pub body_belly_ant_delta_mm: i16,
    pub body_pelvis_ant_delta_mm: i16,
    pub body_hip_width_delta_mm: i16,
    pub body_limb_radius_delta_mm: i16,
    pub selected_socket_name: String,
    pub socket_offset_nudge_mm: [i16; 3],
    pub timeline: OverlayTimelineState,
    pub sliders: OverlayTuningSliders,
    action_queue: Vec<CreatorOverlayAction>,
}

impl CreatorOverlayState {
    /// Construct a new creator overlay state with default visibility (`false`),
    /// default scales (`1.0`), zeroed body calibration deltas, and an empty action queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Toggle overlay visibility and return the updated visibility state.
    pub fn toggle_visible(&mut self) -> bool {
        self.visible = !self.visible;
        self.visible
    }

    /// Returns `true` for rows that support left/right horizontal slider adjustment on click.
    pub const fn row_is_horizontal_slider(row: usize) -> bool {
        matches!(row, 2..=8 | 13..=21)
    }

    /// Read the signed millimeter delta for a [`BodyCalibrationRegion`].
    pub const fn body_region_delta_mm(&self, region: BodyCalibrationRegion) -> i16 {
        match region {
            BodyCalibrationRegion::ChestAnterior => self.body_chest_ant_delta_mm,
            BodyCalibrationRegion::ChestPosterior => self.body_chest_post_delta_mm,
            BodyCalibrationRegion::BellyAnterior => self.body_belly_ant_delta_mm,
            BodyCalibrationRegion::PelvisAnterior => self.body_pelvis_ant_delta_mm,
            BodyCalibrationRegion::HipWidth => self.body_hip_width_delta_mm,
            BodyCalibrationRegion::LimbRadius => self.body_limb_radius_delta_mm,
        }
    }

    /// Set the signed millimeter delta for `region` (clamped to anatomical safety bounds).
    pub fn set_body_region_delta_mm(&mut self, region: BodyCalibrationRegion, value_mm: i16) {
        let (lo, hi) = region.clamp_bounds_mm();
        let clamped = value_mm.clamp(lo, hi);
        match region {
            BodyCalibrationRegion::ChestAnterior => self.body_chest_ant_delta_mm = clamped,
            BodyCalibrationRegion::ChestPosterior => self.body_chest_post_delta_mm = clamped,
            BodyCalibrationRegion::BellyAnterior => self.body_belly_ant_delta_mm = clamped,
            BodyCalibrationRegion::PelvisAnterior => self.body_pelvis_ant_delta_mm = clamped,
            BodyCalibrationRegion::HipWidth => self.body_hip_width_delta_mm = clamped,
            BodyCalibrationRegion::LimbRadius => self.body_limb_radius_delta_mm = clamped,
        }
    }

    /// Add `delta_mm` (clamped) to `region` and return the actual applied signed delta.
    pub fn apply_body_region_delta_mm(&mut self, region: BodyCalibrationRegion, delta_mm: i16) -> i16 {
        let prev = self.body_region_delta_mm(region);
        let (lo, hi) = region.clamp_bounds_mm();
        let next = prev.saturating_add(delta_mm).clamp(lo, hi);
        self.set_body_region_delta_mm(region, next);
        next.saturating_sub(prev)
    }

    /// Zero all live body calibration region deltas and socket offset nudges.
    pub fn reset_body_calibration(&mut self) {
        self.body_chest_ant_delta_mm = 0;
        self.body_chest_post_delta_mm = 0;
        self.body_belly_ant_delta_mm = 0;
        self.body_pelvis_ant_delta_mm = 0;
        self.body_hip_width_delta_mm = 0;
        self.body_limb_radius_delta_mm = 0;
        self.socket_offset_nudge_mm = [0; 3];
    }

    /// Format display labels for all [`CREATOR_OVERLAY_ROW_COUNT`] interactive rows.
    pub fn row_labels(&self) -> [String; CREATOR_OVERLAY_ROW_COUNT] {
        let sock_label = if self.selected_socket_name.is_empty() {
            "none"
        } else {
            self.selected_socket_name.as_str()
        };
        [
            format!(
                "Play / Pause: {}",
                if self.timeline.paused { "PAUSED" } else { "PLAYING" }
            ),
            format!(
                "Step Frame: scene={:?} phase={:.2}",
                self.timeline.active_scene_id, self.timeline.normalized_phase
            ),
            format!("Playback Rate: {:.2}x", self.timeline.playback_rate),
            format!("Phase Warp: profile={}", self.timeline.phase_warp_profile),
            format!("Nudge dY: {:.1} mm", self.sliders.nudge_dy_mm),
            format!("Nudge dZ: {:.1} mm", self.sliders.nudge_dz_mm),
            format!("Spring Freq Scale: {:.2}x", self.sliders.spring_freq_scale),
            format!(
                "Spring Damp Scale: {:.2}x",
                self.sliders.spring_damping_scale
            ),
            format!(
                "Contact Driver Wt: {:.2}",
                self.sliders.contact_driver_weight
            ),
            format!(
                "1P Head Stabilizer: {}",
                if self.sliders.first_person_stabilizer {
                    "ON"
                } else {
                    "OFF"
                }
            ),
            format!(
                "Wireframes: C={} S={} IK={} SDF={}",
                self.wireframes.show_corridors as u8,
                self.wireframes.show_sockets as u8,
                self.wireframes.show_ik_pins as u8,
                self.wireframes.show_sdf_slice as u8,
            ),
            format!(
                "Body Proxy 3D Wireframe: {}",
                if self.show_body_proxy { "ON" } else { "OFF" }
            ),
            format!(
                "Corridor & Ground Debug: {}",
                if self.show_corridor_debug { "ON" } else { "OFF" }
            ),
            format!("Body Chest Ant: {:+} mm", self.body_chest_ant_delta_mm),
            format!("Body Chest Post: {:+} mm", self.body_chest_post_delta_mm),
            format!("Body Belly Ant: {:+} mm", self.body_belly_ant_delta_mm),
            format!("Body Pelvis Ant: {:+} mm", self.body_pelvis_ant_delta_mm),
            format!("Body Hip Width: {:+} mm", self.body_hip_width_delta_mm),
            format!("Body Limb Radius: {:+} mm", self.body_limb_radius_delta_mm),
            format!(
                "Socket [{sock_label}] dX: {:+} mm",
                self.socket_offset_nudge_mm[0]
            ),
            format!(
                "Socket [{sock_label}] dY: {:+} mm",
                self.socket_offset_nudge_mm[1]
            ),
            format!(
                "Socket [{sock_label}] dZ: {:+} mm",
                self.socket_offset_nudge_mm[2]
            ),
            "Action: Reset Body Calibration".to_string(),
            "Action: Save User Body Calibration".to_string(),
            "Action: Export Author body_profile.toml".to_string(),
            "Action: Save Alignment Nudges".to_string(),
            "Action: Hot Reload Packs & Scripts".to_string(),
        ]
    }

    /// Move the active selection cursor up one row, wrapping at the top.
    pub fn move_up(&mut self) {
        if self.selected_row == 0 || self.selected_row >= CREATOR_OVERLAY_ROW_COUNT {
            self.selected_row = CREATOR_OVERLAY_ROW_COUNT - 1;
        } else {
            self.selected_row -= 1;
        }
    }

    /// Move the active selection cursor down one row, wrapping at the bottom.
    pub fn move_down(&mut self) {
        self.selected_row = (self.selected_row + 1) % CREATOR_OVERLAY_ROW_COUNT;
    }

    fn adjust_body_row(&mut self, region: BodyCalibrationRegion, delta: i32) {
        let step_i32 = delta.saturating_mul(i32::from(BODY_CALIBRATION_STEP_MM));
        let step = step_i32.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let applied = self.apply_body_region_delta_mm(region, step);
        if applied != 0 {
            self.push_action(CreatorOverlayAction::AdjustBodyRegionMm {
                region,
                delta_mm: applied,
            });
        }
    }

    fn adjust_socket_axis(&mut self, axis: usize, delta: i32) {
        let step_i32 = delta.saturating_mul(i32::from(SOCKET_NUDGE_STEP_MM));
        let step = step_i32.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        self.socket_offset_nudge_mm[axis] = self.socket_offset_nudge_mm[axis]
            .saturating_add(step)
            .clamp(-150, 150);
    }

    /// Adjust the currently selected slider, toggle, or enum row (`delta` is typically `-1` or `+1`).
    pub fn adjust_horizontal(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }
        let d = delta as f32;
        match self.selected_row {
            0 => {
                self.timeline.paused = !self.timeline.paused;
                self.push_action(CreatorOverlayAction::TogglePause);
            }
            1 => {
                self.push_action(CreatorOverlayAction::StepFrame);
            }
            2 => {
                self.timeline.playback_rate =
                    ((self.timeline.playback_rate + 0.1 * d) * 10.0).round() / 10.0;
                self.timeline.playback_rate = self.timeline.playback_rate.clamp(0.1, 4.0);
                self.push_action(CreatorOverlayAction::SetPlaybackRate(
                    self.timeline.playback_rate,
                ));
            }
            3 => {
                let next = ((self.timeline.phase_warp_profile as i32 + delta).rem_euclid(4)) as u8;
                self.timeline.phase_warp_profile = next;
                self.push_action(CreatorOverlayAction::SetPhaseWarp(next));
            }
            4 => {
                self.sliders.nudge_dy_mm =
                    (self.sliders.nudge_dy_mm + 1.0 * d).clamp(-200.0, 200.0);
            }
            5 => {
                self.sliders.nudge_dz_mm =
                    (self.sliders.nudge_dz_mm + 1.0 * d).clamp(-200.0, 200.0);
            }
            6 => {
                self.sliders.spring_freq_scale =
                    ((self.sliders.spring_freq_scale + 0.1 * d) * 10.0).round() / 10.0;
                self.sliders.spring_freq_scale = self.sliders.spring_freq_scale.clamp(0.1, 3.0);
            }
            7 => {
                self.sliders.spring_damping_scale =
                    ((self.sliders.spring_damping_scale + 0.1 * d) * 10.0).round() / 10.0;
                self.sliders.spring_damping_scale =
                    self.sliders.spring_damping_scale.clamp(0.1, 3.0);
            }
            8 => {
                self.sliders.contact_driver_weight =
                    ((self.sliders.contact_driver_weight + 0.1 * d) * 10.0).round() / 10.0;
                self.sliders.contact_driver_weight =
                    self.sliders.contact_driver_weight.clamp(0.0, 1.0);
            }
            9 => {
                self.sliders.first_person_stabilizer = !self.sliders.first_person_stabilizer;
                self.push_action(CreatorOverlayAction::ToggleFirstPersonStabilizer(
                    self.sliders.first_person_stabilizer,
                ));
            }
            10 => {
                let cur_mask = (self.wireframes.show_corridors as i32)
                    | ((self.wireframes.show_sockets as i32) << 1)
                    | ((self.wireframes.show_ik_pins as i32) << 2)
                    | ((self.wireframes.show_sdf_slice as i32) << 3);
                let next_mask = (cur_mask + delta).rem_euclid(16);
                self.wireframes.show_corridors = (next_mask & 1) != 0;
                self.wireframes.show_sockets = (next_mask & 2) != 0;
                self.wireframes.show_ik_pins = (next_mask & 4) != 0;
                self.wireframes.show_sdf_slice = (next_mask & 8) != 0;
            }
            11 => {
                self.show_body_proxy = !self.show_body_proxy;
                self.push_action(CreatorOverlayAction::ToggleBodyProxyWireframe);
            }
            12 => {
                self.show_corridor_debug = !self.show_corridor_debug;
                self.push_action(CreatorOverlayAction::ToggleCorridorDebugWireframe);
            }
            13 => self.adjust_body_row(BodyCalibrationRegion::ChestAnterior, delta),
            14 => self.adjust_body_row(BodyCalibrationRegion::ChestPosterior, delta),
            15 => self.adjust_body_row(BodyCalibrationRegion::BellyAnterior, delta),
            16 => self.adjust_body_row(BodyCalibrationRegion::PelvisAnterior, delta),
            17 => self.adjust_body_row(BodyCalibrationRegion::HipWidth, delta),
            18 => self.adjust_body_row(BodyCalibrationRegion::LimbRadius, delta),
            19 => self.adjust_socket_axis(0, delta),
            20 => self.adjust_socket_axis(1, delta),
            21 => self.adjust_socket_axis(2, delta),
            _ => {}
        }
    }

    /// Activate the currently selected row (toggles booleans, cycles warps/wireframes, or enqueues actions).
    pub fn activate_selected(&mut self) {
        match self.selected_row {
            0 => {
                self.timeline.paused = !self.timeline.paused;
                self.push_action(CreatorOverlayAction::TogglePause);
            }
            1 => self.push_action(CreatorOverlayAction::StepFrame),
            2 | 3 => self.adjust_horizontal(1),
            9 => {
                self.sliders.first_person_stabilizer = !self.sliders.first_person_stabilizer;
                self.push_action(CreatorOverlayAction::ToggleFirstPersonStabilizer(
                    self.sliders.first_person_stabilizer,
                ));
            }
            10 => {
                let any_on = self.wireframes.show_corridors
                    || self.wireframes.show_sockets
                    || self.wireframes.show_ik_pins;
                self.wireframes.show_corridors = !any_on;
                self.wireframes.show_sockets = !any_on;
                self.wireframes.show_ik_pins = !any_on;
            }
            11 => {
                self.show_body_proxy = !self.show_body_proxy;
                self.push_action(CreatorOverlayAction::ToggleBodyProxyWireframe);
            }
            12 => {
                self.show_corridor_debug = !self.show_corridor_debug;
                self.push_action(CreatorOverlayAction::ToggleCorridorDebugWireframe);
            }
            22 => {
                self.reset_body_calibration();
                self.push_action(CreatorOverlayAction::ResetBodyCalibration);
            }
            23 => self.push_action(CreatorOverlayAction::SaveUserBodyCalibration),
            24 => self.push_action(CreatorOverlayAction::ExportAuthorBodyProfile),
            25 => self.push_action(CreatorOverlayAction::SaveNudges),
            26 => self.push_action(CreatorOverlayAction::HotReloadPacks),
            _ => {}
        }
    }

    /// Enqueue a [`CreatorOverlayAction`] in FIFO order up to [`MAX_ACTION_QUEUE`].
    pub fn push_action(&mut self, action: CreatorOverlayAction) {
        if self.action_queue.len() < MAX_ACTION_QUEUE {
            self.action_queue.push(action);
        }
    }

    /// Drain all queued [`CreatorOverlayAction`] items in FIFO order.
    pub fn drain_actions(&mut self) -> Vec<CreatorOverlayAction> {
        std::mem::take(&mut self.action_queue)
    }

    /// Number of actions currently queued awaiting drain.
    pub fn pending_action_count(&self) -> usize {
        self.action_queue.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_use_expected_scales_and_visibility() {
        let state = CreatorOverlayState::new();
        assert!(!state.visible);
        assert_eq!(state.wireframes, OverlayWireframeFlags::default());
        assert!(!state.wireframes.show_sockets);
        assert!(!state.wireframes.show_corridors);
        assert!(!state.wireframes.show_ik_pins);
        assert!(!state.wireframes.show_sdf_slice);
        assert!(!state.show_body_proxy);
        assert!(!state.show_corridor_debug);
        assert_eq!(state.body_chest_ant_delta_mm, 0);
        assert_eq!(state.body_chest_post_delta_mm, 0);
        assert_eq!(state.body_belly_ant_delta_mm, 0);
        assert_eq!(state.body_pelvis_ant_delta_mm, 0);
        assert_eq!(state.body_hip_width_delta_mm, 0);
        assert_eq!(state.body_limb_radius_delta_mm, 0);
        assert!(state.selected_socket_name.is_empty());
        assert_eq!(state.socket_offset_nudge_mm, [0, 0, 0]);

        assert!(!state.timeline.paused);
        assert_eq!(state.timeline.playback_rate, 1.0);
        assert_eq!(state.timeline.phase_warp_profile, 0);
        assert_eq!(state.timeline.active_scene_id, None);
        assert!(state.timeline.active_node_id.is_empty());
        assert_eq!(state.timeline.normalized_phase, 0.0);

        assert_eq!(state.sliders.nudge_dy_mm, 0.0);
        assert_eq!(state.sliders.nudge_dz_mm, 0.0);
        assert_eq!(state.sliders.spring_freq_scale, 1.0);
        assert_eq!(state.sliders.spring_damping_scale, 1.0);
        assert_eq!(state.sliders.contact_driver_weight, 1.0);
        assert!(!state.sliders.first_person_stabilizer);
        assert_eq!(state.pending_action_count(), 0);
    }

    #[test]
    fn toggle_visible_flips_state() {
        let mut state = CreatorOverlayState::new();
        assert!(!state.visible);
        assert!(state.toggle_visible());
        assert!(state.visible);
        assert!(!state.toggle_visible());
        assert!(!state.visible);
    }

    #[test]
    fn push_and_drain_actions_preserve_fifo_order() {
        let mut state = CreatorOverlayState::new();
        state.push_action(CreatorOverlayAction::TogglePause);
        state.push_action(CreatorOverlayAction::SetPlaybackRate(0.5));
        state.push_action(CreatorOverlayAction::JumpToNode {
            scene_id: 42,
            node_id: "beat_02".to_string(),
        });
        state.push_action(CreatorOverlayAction::CycleGarmentState { slot: 1, state: 2 });
        state.push_action(CreatorOverlayAction::ToggleFirstPersonStabilizer(true));
        state.push_action(CreatorOverlayAction::HotReloadPacks);
        state.push_action(CreatorOverlayAction::SaveNudges);
        state.push_action(CreatorOverlayAction::ToggleBodyProxyWireframe);
        state.push_action(CreatorOverlayAction::ToggleCorridorDebugWireframe);
        state.push_action(CreatorOverlayAction::AdjustBodyRegionMm {
            region: BodyCalibrationRegion::ChestAnterior,
            delta_mm: 15,
        });
        state.push_action(CreatorOverlayAction::ResetBodyCalibration);
        state.push_action(CreatorOverlayAction::SaveUserBodyCalibration);
        state.push_action(CreatorOverlayAction::ExportAuthorBodyProfile);

        assert_eq!(state.pending_action_count(), 13);
        let drained = state.drain_actions();
        assert_eq!(state.pending_action_count(), 0);
        assert_eq!(
            drained,
            vec![
                CreatorOverlayAction::TogglePause,
                CreatorOverlayAction::SetPlaybackRate(0.5),
                CreatorOverlayAction::JumpToNode {
                    scene_id: 42,
                    node_id: "beat_02".to_string(),
                },
                CreatorOverlayAction::CycleGarmentState { slot: 1, state: 2 },
                CreatorOverlayAction::ToggleFirstPersonStabilizer(true),
                CreatorOverlayAction::HotReloadPacks,
                CreatorOverlayAction::SaveNudges,
                CreatorOverlayAction::ToggleBodyProxyWireframe,
                CreatorOverlayAction::ToggleCorridorDebugWireframe,
                CreatorOverlayAction::AdjustBodyRegionMm {
                    region: BodyCalibrationRegion::ChestAnterior,
                    delta_mm: 15,
                },
                CreatorOverlayAction::ResetBodyCalibration,
                CreatorOverlayAction::SaveUserBodyCalibration,
                CreatorOverlayAction::ExportAuthorBodyProfile,
            ]
        );
        assert!(state.drain_actions().is_empty());
    }

    #[test]
    fn action_queue_is_bounded_at_max_action_queue() {
        let mut state = CreatorOverlayState::new();
        for i in 0..(MAX_ACTION_QUEUE + 16) {
            state.push_action(CreatorOverlayAction::SetPhaseWarp((i % 256) as u8));
        }
        assert_eq!(state.pending_action_count(), MAX_ACTION_QUEUE);
        let drained = state.drain_actions();
        assert_eq!(drained.len(), MAX_ACTION_QUEUE);
        assert_eq!(drained.first(), Some(&CreatorOverlayAction::SetPhaseWarp(0)));
    }

    #[test]
    fn navigation_adjust_and_activate_emit_expected_actions_and_wireframes() {
        let mut state = CreatorOverlayState::new();
        assert_eq!(state.selected_row, 0);
        state.move_up();
        assert_eq!(state.selected_row, CREATOR_OVERLAY_ROW_COUNT - 1);
        state.activate_selected();
        assert_eq!(
            state.drain_actions(),
            vec![CreatorOverlayAction::HotReloadPacks]
        );

        state.move_down();
        assert_eq!(state.selected_row, 0);
        state.activate_selected();
        assert!(state.timeline.paused);

        state.selected_row = 2;
        state.adjust_horizontal(5);
        assert!((state.timeline.playback_rate - 1.5).abs() < 1e-4);

        state.selected_row = 10;
        state.activate_selected();
        assert!(state.wireframes.show_corridors && state.wireframes.show_sockets);
        assert!(!state.drain_actions().is_empty());
    }

    #[test]
    fn body_calibrator_and_wireframe_rows_emit_actions_and_respect_bounds() {
        let mut state = CreatorOverlayState::new();
        let labels = state.row_labels();
        assert_eq!(labels.len(), CREATOR_OVERLAY_ROW_COUNT);
        assert!(labels[11].contains("Body Proxy"));
        assert!(labels[12].contains("Corridor"));
        assert!(labels[22].contains("Reset Body Calibration"));
        assert!(labels[23].contains("Save User Body Calibration"));
        assert!(labels[24].contains("Export Author body_profile.toml"));

        // Row 11: Body Proxy wireframe toggle
        state.selected_row = 11;
        state.activate_selected();
        assert!(state.show_body_proxy);

        // Row 12: Corridor debug wireframe toggle
        state.selected_row = 12;
        state.adjust_horizontal(1);
        assert!(state.show_corridor_debug);

        // Rows 13..=18: all 6 body calibration regions
        for (idx, region) in BodyCalibrationRegion::ALL.iter().enumerate() {
            state.selected_row = 13 + idx;
            assert!(CreatorOverlayState::row_is_horizontal_slider(state.selected_row));
            state.adjust_horizontal(2);
            assert_eq!(
                state.body_region_delta_mm(*region),
                2 * BODY_CALIBRATION_STEP_MM
            );
        }

        // Clamping invariant on extreme horizontal input
        state.selected_row = 13;
        state.adjust_horizontal(100);
        assert_eq!(state.body_chest_ant_delta_mm, 150);
        state.selected_row = 18;
        state.adjust_horizontal(-100);
        assert_eq!(state.body_limb_radius_delta_mm, -80);

        // Socket nudge rows 19..=21
        state.selected_socket_name = "chest_center".into();
        state.selected_row = 19;
        state.adjust_horizontal(3);
        state.selected_row = 20;
        state.adjust_horizontal(-2);
        state.selected_row = 21;
        state.adjust_horizontal(4);
        assert_eq!(state.socket_offset_nudge_mm, [6, -4, 8]);
        assert!(state.row_labels()[19].contains("chest_center"));

        // Row 23: SaveUserBodyCalibration, Row 24: ExportAuthorBodyProfile
        state.selected_row = 23;
        state.activate_selected();
        state.selected_row = 24;
        state.activate_selected();

        // Row 22: ResetBodyCalibration clears all 6 regions + socket nudges
        state.selected_row = 22;
        state.activate_selected();
        assert_eq!(state.body_chest_ant_delta_mm, 0);
        assert_eq!(state.body_chest_post_delta_mm, 0);
        assert_eq!(state.body_belly_ant_delta_mm, 0);
        assert_eq!(state.body_pelvis_ant_delta_mm, 0);
        assert_eq!(state.body_hip_width_delta_mm, 0);
        assert_eq!(state.body_limb_radius_delta_mm, 0);
        assert_eq!(state.socket_offset_nudge_mm, [0, 0, 0]);

        let actions = state.drain_actions();
        assert!(actions.contains(&CreatorOverlayAction::ToggleBodyProxyWireframe));
        assert!(actions.contains(&CreatorOverlayAction::ToggleCorridorDebugWireframe));
        assert!(actions.contains(&CreatorOverlayAction::SaveUserBodyCalibration));
        assert!(actions.contains(&CreatorOverlayAction::ExportAuthorBodyProfile));
        assert!(actions.contains(&CreatorOverlayAction::ResetBodyCalibration));
        assert!(actions.iter().any(|a| matches!(
            a,
            CreatorOverlayAction::AdjustBodyRegionMm {
                region: BodyCalibrationRegion::HipWidth,
                delta_mm: 10
            }
        )));
    }

    #[test]
    fn hidpi_layout_fits_all_27_rows_and_hit_tests_cleanly_across_720p_1080p_1440p_4k() {
        for (vw, vh) in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)] {
            for perf_hud in [false, true] {
                let lay = CreatorOverlayLayout::compute(vw, vh, perf_hud);
                assert!(lay.x >= 0.0 && lay.x + lay.width <= vw as f32 + 0.5);
                assert!(lay.y >= 0.0 && lay.y + lay.height <= vh as f32 + 0.5);
                let last_row_bottom =
                    lay.row_y0 + (CREATOR_OVERLAY_ROW_COUNT as f32) * lay.row_h;
                assert!(
                    last_row_bottom <= lay.y + lay.height,
                    "all 27 rows must fit inside panel at {vw}x{vh} (perf_hud={perf_hud})"
                );
                // First & last row centers hit-test accurately; telemetry bar does not trigger row 0.
                let mid_x = lay.x + lay.width * 0.5;
                assert_eq!(lay.hit_test_row(mid_x, lay.telemetry_y + 2.0), None);
                assert_eq!(lay.hit_test_row(mid_x, lay.row_y0 + lay.row_h * 0.5), Some(0));
                assert_eq!(
                    lay.hit_test_row(
                        mid_x,
                        lay.row_y0 + ((CREATOR_OVERLAY_ROW_COUNT - 1) as f32 + 0.5) * lay.row_h
                    ),
                    Some(CREATOR_OVERLAY_ROW_COUNT - 1)
                );
            }
        }
        // Verify 1440p HiDPI scaling increases panel width & text readability over 1080p.
        let l1080 = CreatorOverlayLayout::compute(1920, 1080, false);
        let l1440 = CreatorOverlayLayout::compute(2560, 1440, false);
        assert!(l1440.width > l1080.width + 100.0);
        assert!(l1440.text_scale > l1080.text_scale * 1.25);
        assert!(l1440.row_h > l1080.row_h);
    }
}
