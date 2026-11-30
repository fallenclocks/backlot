//! Compact in-game ImGui creator overlay state and action queue model.

use crate::MAX_ACTION_QUEUE;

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
    pub nudge_dx_mm: f32,
    pub nudge_dy_mm: f32,
    pub nudge_dz_mm: f32,
    pub nudge_dyaw_deg: f32,
    pub spring_freq_scale: f32,
    pub spring_damping_scale: f32,
    pub contact_driver_weight: f32,
    pub first_person_stabilizer: bool,
}

impl Default for OverlayTuningSliders {
    fn default() -> Self {
        Self {
            nudge_dx_mm: 0.0,
            nudge_dy_mm: 0.0,
            nudge_dz_mm: 0.0,
            nudge_dyaw_deg: 0.0,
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
    SetNudge {
        dx_mm: f32,
        dy_mm: f32,
        dz_mm: f32,
        dyaw_deg: f32,
    },
    HotReloadPacks,
    SaveNudges,
}

/// Complete state of the compact in-game ImGui creator overlay.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreatorOverlayState {
    pub visible: bool,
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
}
