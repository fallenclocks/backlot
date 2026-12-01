//! Compact in-game ImGui creator overlay state and action queue model.

use crate::MAX_ACTION_QUEUE;

/// Total interactive rows displayed in the compact `[F9]` Creator Overlay.
pub const CREATOR_OVERLAY_ROW_COUNT: usize = 13;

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
}

/// Complete state of the compact in-game ImGui creator overlay.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreatorOverlayState {
    pub visible: bool,
    pub selected_row: usize,
    pub wireframes: OverlayWireframeFlags,
    pub timeline: OverlayTimelineState,
    pub sliders: OverlayTuningSliders,
    action_queue: Vec<CreatorOverlayAction>,
}

impl CreatorOverlayState {
    /// Construct a new creator overlay state with default visibility (`false`),
    /// default scales (`1.0`), and an empty action queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Toggle overlay visibility and return the updated visibility state.
    pub fn toggle_visible(&mut self) -> bool {
        self.visible = !self.visible;
        self.visible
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
            11 => self.push_action(CreatorOverlayAction::SaveNudges),
            12 => self.push_action(CreatorOverlayAction::HotReloadPacks),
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

        assert_eq!(state.pending_action_count(), 7);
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
}
