//! Automatic crash-loop Safe Mode state tracking and O(log N) binary-search mod bisection.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use backlot_bridge::write_file_atomic;
use serde::{Deserialize, Serialize};

/// Number of consecutive unclean boots before Backlot enters crash-loop Safe Mode automatically.
pub const DEFAULT_CRASH_LOOP_THRESHOLD: u32 = 3;

/// Number of completed ticks required after startup before the current boot is marked healthy.
pub const HEALTHY_BOOT_TICK_THRESHOLD: u64 = 300;

/// Outcome of recording one boot outcome during an active [`ModBisectSession`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BisectStepResult {
    /// Narrowed candidate window; another test boot is required.
    Continue {
        step: u32,
        remaining: usize,
        active_count: usize,
    },
    /// Binary search converged on a single failing mod ID.
    FoundCulprit(String),
    /// No candidates remained or the search ended without isolating a single mod.
    Inconclusive,
}

/// Interactive binary-search helper that isolates a crashing pack or plugin in `ceil(log2(N))` boots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModBisectSession {
    pub candidates: Vec<String>,
    pub low: usize,
    pub high: usize,
    pub step: u32,
    #[serde(default)]
    pub culprit: Option<String>,
}

impl ModBisectSession {
    /// Initialize a binary search over `candidates` (sorted & deduplicated cleanly).
    pub fn start(candidates: Vec<String>) -> Self {
        let dedup: BTreeSet<String> = candidates
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect();
        let list: Vec<String> = dedup.into_iter().collect();
        let high = list.len();
        let culprit = if high == 1 {
            list.first().cloned()
        } else {
            None
        };
        Self {
            candidates: list,
            low: 0,
            high,
            step: 1,
            culprit,
        }
    }

    fn split_mid(&self) -> usize {
        let len = self.high.saturating_sub(self.low);
        if len <= 1 {
            self.high
        } else {
            self.low + len.div_ceil(2)
        }
    }

    /// Subset of candidates that should remain enabled on the current bisection step.
    pub fn active_subset(&self) -> &[String] {
        if self.low >= self.high || self.high > self.candidates.len() {
            return &[];
        }
        let mid = self.split_mid();
        &self.candidates[self.low..mid]
    }

    /// All candidate IDs outside the currently active slice (to skip during this bisection boot).
    pub fn disabled_subset(&self) -> Vec<String> {
        let mid = self.split_mid();
        self.candidates
            .iter()
            .enumerate()
            .filter(|(idx, _)| *idx < self.low || *idx >= mid)
            .map(|(_, id)| id.clone())
            .collect()
    }

    /// Narrow `[low, high)` based on whether the active slice crashed (`true`) or ran cleanly (`false`).
    pub fn record_outcome(&mut self, crashed: bool) -> BisectStepResult {
        if let Some(c) = &self.culprit {
            return BisectStepResult::FoundCulprit(c.clone());
        }
        if self.low >= self.high || self.high > self.candidates.len() {
            return BisectStepResult::Inconclusive;
        }
        let mid = self.split_mid();
        if crashed {
            self.high = mid;
        } else {
            // The active half `[low, mid)` ran cleanly; test the upper half `[mid, high)`.
            self.low = mid;
        }

        let remaining = self.high.saturating_sub(self.low);
        if remaining == 0 {
            return BisectStepResult::Inconclusive;
        }
        if remaining == 1 {
            let c = self.candidates[self.low].clone();
            self.culprit = Some(c.clone());
            return BisectStepResult::FoundCulprit(c);
        }

        self.step = self.step.saturating_add(1);
        let active_count = self.active_subset().len();
        BisectStepResult::Continue {
            step: self.step,
            remaining,
            active_count,
        }
    }
}

/// Decision returned by [`SafeModeState::begin_boot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeModeBootDecision {
    pub safe_mode_active: bool,
    pub reason: Option<String>,
    pub unclean_boot_streak: u32,
}

/// Persistent Safe Mode & crash-loop sentinel serialized to `<data_root>/user/safe_mode.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SafeModeState {
    pub schema_version: u32,
    pub forced_enabled: bool,
    pub auto_triggered: bool,
    pub unclean_boot_streak: u32,
    pub crash_threshold: u32,
    pub boot_in_progress: bool,
    pub last_boot_started_ms: u64,
    pub last_clean_shutdown_ms: u64,
    pub last_culprit: Option<String>,
    pub bisect: Option<ModBisectSession>,
}

impl Default for SafeModeState {
    fn default() -> Self {
        Self {
            schema_version: 1,
            forced_enabled: false,
            auto_triggered: false,
            unclean_boot_streak: 0,
            crash_threshold: DEFAULT_CRASH_LOOP_THRESHOLD,
            boot_in_progress: false,
            last_boot_started_ms: 0,
            last_clean_shutdown_ms: 0,
            last_culprit: None,
            bisect: None,
        }
    }
}

impl SafeModeState {
    pub fn is_active(&self) -> bool {
        self.forced_enabled || self.auto_triggered
    }

    /// Record startup at `now_ms`. If the prior boot never reached [`Self::mark_boot_healthy`],
    /// increments `unclean_boot_streak` and trips `auto_triggered` once `crash_threshold` is met.
    pub fn begin_boot(&mut self, now_ms: u64) -> SafeModeBootDecision {
        if self.crash_threshold == 0 {
            self.crash_threshold = DEFAULT_CRASH_LOOP_THRESHOLD;
        }
        if self.boot_in_progress {
            self.unclean_boot_streak = self.unclean_boot_streak.saturating_add(1);
            if self.unclean_boot_streak >= self.crash_threshold {
                self.auto_triggered = true;
            }
        }
        self.boot_in_progress = true;
        self.last_boot_started_ms = now_ms;

        let reason = if self.forced_enabled {
            Some("Safe Mode manually enabled".to_string())
        } else if self.auto_triggered {
            Some(match &self.last_culprit {
                Some(culprit) => format!(
                    "Crash-loop auto-Safe Mode after {} unclean boot(s); suspected culprit: {culprit}",
                    self.unclean_boot_streak
                ),
                None => format!(
                    "Crash-loop auto-Safe Mode after {} unclean boot(s)",
                    self.unclean_boot_streak
                ),
            })
        } else {
            None
        };

        SafeModeBootDecision {
            safe_mode_active: self.is_active(),
            reason,
            unclean_boot_streak: self.unclean_boot_streak,
        }
    }

    /// Mark the current boot healthy (called after passing `HEALTHY_BOOT_TICK_THRESHOLD` or clean shutdown).
    pub fn mark_boot_healthy(&mut self, now_ms: u64) {
        self.boot_in_progress = false;
        self.unclean_boot_streak = 0;
        self.last_clean_shutdown_ms = now_ms;
    }

    /// Explicitly record a trapped fatal crash/panic with optional attributed culprit.
    pub fn record_crash(&mut self, culprit: Option<String>, now_ms: u64) {
        self.boot_in_progress = true;
        self.last_boot_started_ms = now_ms;
        if let Some(c) = culprit.filter(|s| !s.trim().is_empty()) {
            self.last_culprit = Some(c);
        }
        self.unclean_boot_streak = self.unclean_boot_streak.saturating_add(1);
        let thresh = self.crash_threshold.max(1);
        if self.unclean_boot_streak >= thresh {
            self.auto_triggered = true;
        }
    }

    /// Force Safe Mode on or off; turning it off also resets crash-loop auto-trigger state.
    pub fn set_forced(&mut self, enabled: bool) {
        self.forced_enabled = enabled;
        if !enabled {
            self.auto_triggered = false;
            self.boot_in_progress = false;
            self.unclean_boot_streak = 0;
        }
    }
}

pub fn safe_mode_path(data_root: &Path) -> PathBuf {
    data_root.join("user").join("safe_mode.toml")
}

/// Load `safe_mode.toml` defensively; missing or corrupt files fall back to defaults.
pub fn load_safe_mode_state(path: &Path) -> SafeModeState {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return SafeModeState::default();
    };
    toml::from_str::<SafeModeState>(&raw).unwrap_or_default()
}

pub fn save_safe_mode_state_atomic(path: &Path, state: &SafeModeState) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let raw = toml::to_string_pretty(state).map_err(io::Error::other)?;
    write_file_atomic(path, raw.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_unclean_boots_trip_safe_mode_and_healthy_boot_resets() {
        let mut st = SafeModeState::default();
        assert!(!st.is_active());

        // Boot 1 (clean first boot)
        let d1 = st.begin_boot(1000);
        assert!(!d1.safe_mode_active);
        assert_eq!(d1.unclean_boot_streak, 0);

        // Boot 2 (prior boot crashed before healthy tick)
        let d2 = st.begin_boot(2000);
        assert!(!d2.safe_mode_active);
        assert_eq!(d2.unclean_boot_streak, 1);

        // Boot 3
        let d3 = st.begin_boot(3000);
        assert!(!d3.safe_mode_active);
        assert_eq!(d3.unclean_boot_streak, 2);

        // Boot 4 hits threshold 3 -> auto_triggered!
        let d4 = st.begin_boot(4000);
        assert!(d4.safe_mode_active);
        assert!(st.auto_triggered);
        assert_eq!(d4.unclean_boot_streak, 3);
        assert!(d4.reason.unwrap().contains("auto-Safe Mode"));

        // Healthy shutdown resets streak, while auto_triggered remains until explicitly cleared
        st.mark_boot_healthy(5000);
        assert_eq!(st.unclean_boot_streak, 0);
        assert!(!st.boot_in_progress);
        assert!(st.is_active());

        // Clearing Safe Mode resets forced + auto_triggered
        st.set_forced(false);
        assert!(!st.is_active());
        assert!(!st.auto_triggered);
        assert_eq!(st.unclean_boot_streak, 0);
    }

    #[test]
    fn bisect_session_isolates_first_and_second_half_culprits_in_log_steps() {
        let mods: Vec<String> = (1..=8).map(|i| format!("mod_{i}")).collect();

        // Target in first half ("mod_2")
        let mut s1 = ModBisectSession::start(mods.clone());
        let mut steps1 = 0;
        loop {
            steps1 += 1;
            let crashed = s1.active_subset().iter().any(|m| m == "mod_2");
            match s1.record_outcome(crashed) {
                BisectStepResult::Continue { .. } => {}
                BisectStepResult::FoundCulprit(c) => {
                    assert_eq!(c, "mod_2");
                    break;
                }
                BisectStepResult::Inconclusive => panic!("unexpected inconclusive result"),
            }
            assert!(steps1 <= 4);
        }

        // Target in second half ("mod_7")
        let mut s2 = ModBisectSession::start(mods);
        let mut steps2 = 0;
        loop {
            steps2 += 1;
            let crashed = s2.active_subset().iter().any(|m| m == "mod_7");
            match s2.record_outcome(crashed) {
                BisectStepResult::Continue { .. } => {}
                BisectStepResult::FoundCulprit(c) => {
                    assert_eq!(c, "mod_7");
                    break;
                }
                BisectStepResult::Inconclusive => panic!("unexpected inconclusive result"),
            }
            assert!(steps2 <= 4);
        }
    }

    #[test]
    fn safe_mode_toml_persists_and_recovers_on_corrupt_input() {
        let dir = std::env::temp_dir().join(format!("backlot_safemode_io_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = safe_mode_path(&dir);

        let mut st = SafeModeState::default();
        st.record_crash(Some("bad.lua".into()), 9999);
        save_safe_mode_state_atomic(&path, &st).unwrap();
        let loaded = load_safe_mode_state(&path);
        assert_eq!(loaded, st);

        std::fs::write(&path, "not valid = [ toml").unwrap();
        assert_eq!(load_safe_mode_state(&path), SafeModeState::default());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
