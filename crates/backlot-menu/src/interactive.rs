//! Controller-first interactive UI state: cancellable choice modals, non-blocking QTEs,
//! text-prompt requests, and D-pad / face-button navigation helpers.

use serde::{Deserialize, Serialize};

/// Single selectable option inside a [`ChoiceModalRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceOption {
    pub id: String,
    pub label: String,
    pub hint: Option<String>,
}

/// Request to display a cancellable controller-first choice modal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChoiceModalRequest {
    pub request_id: u64,
    pub owner_id: u64,
    pub title: String,
    pub prompt: String,
    pub options: Vec<ChoiceOption>,
    pub cancellable: bool,
    pub timeout_sec: Option<f32>,
}

/// Terminal outcome emitted when a choice modal is resolved or cancelled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChoiceModalOutcome {
    Selected {
        request_id: u64,
        owner_id: u64,
        index: usize,
        option_id: String,
    },
    Cancelled {
        request_id: u64,
        owner_id: u64,
    },
}

/// Stateful controller-navigable choice modal host.
#[derive(Debug, Clone, Default)]
pub struct ChoiceModalState {
    active: Option<ChoiceModalRequest>,
    selected_index: usize,
    elapsed_sec: f32,
    outcomes: Vec<ChoiceModalOutcome>,
}

impl ChoiceModalState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active(&self) -> Option<&ChoiceModalRequest> {
        self.active.as_ref()
    }

    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn show(&mut self, req: ChoiceModalRequest) -> bool {
        if req.request_id == 0 || req.options.is_empty() {
            return false;
        }
        // Cancel any displaced active modal cleanly so its owner gets notified.
        if let Some(prev) = self.active.take() {
            self.outcomes.push(ChoiceModalOutcome::Cancelled {
                request_id: prev.request_id,
                owner_id: prev.owner_id,
            });
        }
        self.active = Some(req);
        self.selected_index = 0;
        self.elapsed_sec = 0.0;
        true
    }

    pub fn move_selection(&mut self, delta: i32) {
        let Some(ref req) = self.active else {
            return;
        };
        let len = req.options.len() as i32;
        if len == 0 {
            return;
        }
        let next = (self.selected_index as i32 + delta).rem_euclid(len);
        self.selected_index = next as usize;
    }

    pub fn confirm(&mut self) -> Option<ChoiceModalOutcome> {
        let req = self.active.take()?;
        let idx = self.selected_index.min(req.options.len().saturating_sub(1));
        let option_id = req.options[idx].id.clone();
        let out = ChoiceModalOutcome::Selected {
            request_id: req.request_id,
            owner_id: req.owner_id,
            index: idx,
            option_id,
        };
        self.outcomes.push(out.clone());
        Some(out)
    }

    pub fn cancel(&mut self, force: bool) -> Option<ChoiceModalOutcome> {
        let req = self.active.as_ref()?;
        if !force && !req.cancellable {
            return None;
        }
        let req = self.active.take()?;
        let out = ChoiceModalOutcome::Cancelled {
            request_id: req.request_id,
            owner_id: req.owner_id,
        };
        self.outcomes.push(out.clone());
        Some(out)
    }

    pub fn tick(&mut self, dt_sec: f32) {
        let Some(timeout) = self.active.as_ref().and_then(|r| r.timeout_sec) else {
            return;
        };
        if dt_sec.is_finite() && dt_sec > 0.0 {
            self.elapsed_sec += dt_sec;
            if self.elapsed_sec >= timeout {
                let _ = self.cancel(true);
            }
        }
    }

    pub fn drain_outcomes(&mut self) -> Vec<ChoiceModalOutcome> {
        std::mem::take(&mut self.outcomes)
    }
}

/// Supported non-blocking tactical Quick-Time Event patterns.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum QteKind {
    Press {
        target_vk: u32,
    },
    Mash {
        target_vk: u32,
        required_presses: u32,
    },
    TimingBar {
        sweet_spot_min: f32,
        sweet_spot_max: f32,
        cursor_speed: f32,
    },
}

/// Request to start a non-blocking QTE overlay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QteRequest {
    pub qte_id: u64,
    pub owner_id: u64,
    pub label: String,
    pub duration_sec: f32,
    pub kind: QteKind,
}

/// Terminal result of a completed, failed, or cancelled QTE.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct QteOutcome {
    pub qte_id: u64,
    pub owner_id: u64,
    pub succeeded: bool,
    pub cancelled: bool,
    pub progress: f32,
}

/// Non-blocking QTE runner (ticks alongside simulation without stalling frames).
#[derive(Debug, Clone, Default)]
pub struct QteState {
    active: Option<QteRequest>,
    elapsed_sec: f32,
    presses: u32,
    cursor_pos: f32,
    cursor_dir: f32,
    outcomes: Vec<QteOutcome>,
}

impl QteState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active(&self) -> Option<&QteRequest> {
        self.active.as_ref()
    }

    pub fn progress(&self) -> f32 {
        let Some(ref req) = self.active else {
            return 0.0;
        };
        match req.kind {
            QteKind::Press { .. } => 0.0,
            QteKind::Mash {
                required_presses, ..
            } => (self.presses as f32 / required_presses.max(1) as f32).clamp(0.0, 1.0),
            QteKind::TimingBar { .. } => self.cursor_pos,
        }
    }

    pub fn start(&mut self, req: QteRequest) -> bool {
        if req.qte_id == 0 || !req.duration_sec.is_finite() || req.duration_sec <= 0.0 {
            return false;
        }
        if let Some(prev) = self.active.take() {
            self.outcomes.push(QteOutcome {
                qte_id: prev.qte_id,
                owner_id: prev.owner_id,
                succeeded: false,
                cancelled: true,
                progress: 0.0,
            });
        }
        self.active = Some(req);
        self.elapsed_sec = 0.0;
        self.presses = 0;
        self.cursor_pos = 0.0;
        self.cursor_dir = 1.0;
        true
    }

    pub fn submit_input(&mut self, vk_code: u32) -> Option<QteOutcome> {
        let req = self.active.as_ref()?;
        match req.kind {
            QteKind::Press { target_vk } => {
                if target_vk == 0 || vk_code == target_vk {
                    let req = self.active.take()?;
                    let out = QteOutcome {
                        qte_id: req.qte_id,
                        owner_id: req.owner_id,
                        succeeded: true,
                        cancelled: false,
                        progress: 1.0,
                    };
                    self.outcomes.push(out);
                    return Some(out);
                }
            }
            QteKind::Mash {
                target_vk,
                required_presses,
            } => {
                if target_vk == 0 || vk_code == target_vk {
                    self.presses = self.presses.saturating_add(1);
                    if self.presses >= required_presses.max(1) {
                        let req = self.active.take()?;
                        let out = QteOutcome {
                            qte_id: req.qte_id,
                            owner_id: req.owner_id,
                            succeeded: true,
                            cancelled: false,
                            progress: 1.0,
                        };
                        self.outcomes.push(out);
                        return Some(out);
                    }
                }
            }
            QteKind::TimingBar {
                sweet_spot_min,
                sweet_spot_max,
                ..
            } => {
                let hit = self.cursor_pos >= sweet_spot_min && self.cursor_pos <= sweet_spot_max;
                let progress = self.cursor_pos;
                let req = self.active.take()?;
                let out = QteOutcome {
                    qte_id: req.qte_id,
                    owner_id: req.owner_id,
                    succeeded: hit,
                    cancelled: false,
                    progress,
                };
                self.outcomes.push(out);
                return Some(out);
            }
        }
        None
    }

    pub fn cancel(&mut self) -> Option<QteOutcome> {
        let progress = self.progress();
        let req = self.active.take()?;
        let out = QteOutcome {
            qte_id: req.qte_id,
            owner_id: req.owner_id,
            succeeded: false,
            cancelled: true,
            progress,
        };
        self.outcomes.push(out);
        Some(out)
    }

    pub fn tick(&mut self, dt_sec: f32) {
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return;
        }
        let Some(req) = self.active.as_ref() else {
            return;
        };
        self.elapsed_sec += dt_sec;
        if let QteKind::TimingBar { cursor_speed, .. } = req.kind {
            let speed = if cursor_speed.is_finite() && cursor_speed > 0.0 {
                cursor_speed
            } else {
                1.0
            };
            self.cursor_pos += self.cursor_dir * speed * dt_sec;
            if self.cursor_pos >= 1.0 {
                self.cursor_pos = 1.0;
                self.cursor_dir = -1.0;
            } else if self.cursor_pos <= 0.0 {
                self.cursor_pos = 0.0;
                self.cursor_dir = 1.0;
            }
        }
        if self.elapsed_sec >= req.duration_sec {
            let progress = self.progress();
            if let Some(expired) = self.active.take() {
                self.outcomes.push(QteOutcome {
                    qte_id: expired.qte_id,
                    owner_id: expired.owner_id,
                    succeeded: false,
                    cancelled: false,
                    progress,
                });
            }
        }
    }

    pub fn drain_outcomes(&mut self) -> Vec<QteOutcome> {
        std::mem::take(&mut self.outcomes)
    }
}

/// Controller D-pad and face-button navigation actions for [`crate::DrawerMenuBackend`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControllerNavAction {
    Up,
    Down,
    Left,
    Right,
    PrevTab,
    NextTab,
    Confirm,
    Cancel,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_modal_navigates_confirms_and_cancels_on_timeout() {
        let mut modal = ChoiceModalState::new();
        assert!(modal.show(ChoiceModalRequest {
            request_id: 10,
            owner_id: 1,
            title: "Encounter".into(),
            prompt: "Choose action".into(),
            options: vec![
                ChoiceOption { id: "a".into(), label: "Accept".into(), hint: None },
                ChoiceOption { id: "b".into(), label: "Decline".into(), hint: None },
            ],
            cancellable: true,
            timeout_sec: Some(5.0),
        }));
        modal.move_selection(1);
        assert_eq!(modal.selected_index(), 1);
        let out = modal.confirm().unwrap();
        assert_eq!(
            out,
            ChoiceModalOutcome::Selected {
                request_id: 10,
                owner_id: 1,
                index: 1,
                option_id: "b".into(),
            }
        );

        assert!(modal.show(ChoiceModalRequest {
            request_id: 11,
            owner_id: 1,
            title: "Timed".into(),
            prompt: "Quick!".into(),
            options: vec![ChoiceOption { id: "x".into(), label: "X".into(), hint: None }],
            cancellable: false,
            timeout_sec: Some(2.0),
        }));
        assert!(modal.cancel(false).is_none());
        modal.tick(2.5);
        let outcomes = modal.drain_outcomes();
        assert!(matches!(
            outcomes.last(),
            Some(ChoiceModalOutcome::Cancelled { request_id: 11, .. })
        ));
    }

    #[test]
    fn qte_supports_mash_and_timing_bar_non_blocking() {
        let mut qte = QteState::new();
        assert!(qte.start(QteRequest {
            qte_id: 1,
            owner_id: 7,
            label: "Break Free".into(),
            duration_sec: 3.0,
            kind: QteKind::Mash {
                target_vk: 0x5800,
                required_presses: 3,
            },
        }));
        assert!(qte.submit_input(0x5800).is_none());
        assert!(qte.submit_input(0x5800).is_none());
        let win = qte.submit_input(0x5800).unwrap();
        assert!(win.succeeded && !win.cancelled);

        assert!(qte.start(QteRequest {
            qte_id: 2,
            owner_id: 7,
            label: "Parry".into(),
            duration_sec: 2.0,
            kind: QteKind::TimingBar {
                sweet_spot_min: 0.4,
                sweet_spot_max: 0.6,
                cursor_speed: 1.0,
            },
        }));
        qte.tick(0.5);
        let hit = qte.submit_input(0x5800).unwrap();
        assert!(hit.succeeded);
    }
}
