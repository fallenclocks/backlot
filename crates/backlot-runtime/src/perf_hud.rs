//! `resmon`-style live performance tracker and docked DX12 Perf HUD renderer.

use backlot_bridge::{LivePerfSummary, LivePluginProfileEntry, TickId};
use backlot_native::{OverlayColor, OverlayDrawList};
use serde::{Deserialize, Serialize};

/// Target 60 FPS frame budget in microseconds (16.667 ms).
pub const DEFAULT_FRAME_BUDGET_US: u64 = 16_667;
const EMA_ALPHA: f64 = 0.15;

/// Single-tick execution timing breakdown across core runtime subsystems (microseconds).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TickTimingBreakdown {
    pub total_us: u64,
    pub bridge_us: u64,
    pub stage_us: u64,
    pub cast_us: u64,
    pub audio_us: u64,
    pub hooks_us: u64,
    pub overlay_us: u64,
}

/// Rolling EMA and peak frame/subsystem performance accumulator.
#[derive(Debug, Clone)]
pub struct PerfHudTracker {
    pub frame_budget_us: u64,
    pub last_tick: TickId,
    pub sample_count: u64,
    pub total_ema_us: f64,
    pub total_max_us: u64,
    pub bridge_ema_us: f64,
    pub stage_ema_us: f64,
    pub cast_ema_us: f64,
    pub audio_ema_us: f64,
    pub hooks_ema_us: f64,
    pub overlay_ema_us: f64,
}

impl Default for PerfHudTracker {
    fn default() -> Self {
        Self::new(DEFAULT_FRAME_BUDGET_US)
    }
}

fn update_ema(prev: f64, sample: u64, first: bool) -> f64 {
    let s = sample as f64;
    if first {
        s
    } else {
        prev * (1.0 - EMA_ALPHA) + s * EMA_ALPHA
    }
}

impl PerfHudTracker {
    pub fn new(frame_budget_us: u64) -> Self {
        Self {
            frame_budget_us: frame_budget_us.max(1000),
            last_tick: 0,
            sample_count: 0,
            total_ema_us: 0.0,
            total_max_us: 0,
            bridge_ema_us: 0.0,
            stage_ema_us: 0.0,
            cast_ema_us: 0.0,
            audio_ema_us: 0.0,
            hooks_ema_us: 0.0,
            overlay_ema_us: 0.0,
        }
    }

    pub fn record_tick(&mut self, tick: TickId, sample: TickTimingBreakdown) {
        let first = self.sample_count == 0;
        self.last_tick = tick;
        self.sample_count = self.sample_count.saturating_add(1);
        self.total_max_us = self.total_max_us.max(sample.total_us);
        self.total_ema_us = update_ema(self.total_ema_us, sample.total_us, first);
        self.bridge_ema_us = update_ema(self.bridge_ema_us, sample.bridge_us, first);
        self.stage_ema_us = update_ema(self.stage_ema_us, sample.stage_us, first);
        self.cast_ema_us = update_ema(self.cast_ema_us, sample.cast_us, first);
        self.audio_ema_us = update_ema(self.audio_ema_us, sample.audio_us, first);
        self.hooks_ema_us = update_ema(self.hooks_ema_us, sample.hooks_us, first);
        self.overlay_ema_us = update_ema(self.overlay_ema_us, sample.overlay_us, first);
    }

    pub fn to_live_summary(
        &self,
        present_count: u64,
        gpu_draws_completed: u64,
        overlay_command_count: u64,
        viewport: (u32, u32),
        safe_mode_active: bool,
    ) -> LivePerfSummary {
        let budget = self.frame_budget_us.max(1) as f64;
        let budget_percent = ((self.total_ema_us / budget) * 100.0).clamp(0.0, 999.9) as f32;
        let estimated_fps = if self.total_ema_us > 1.0 {
            (1_000_000.0 / self.total_ema_us).clamp(1.0, 240.0) as f32
        } else {
            60.0
        };
        LivePerfSummary {
            tick: self.last_tick,
            sample_count: self.sample_count,
            frame_budget_us: self.frame_budget_us,
            total_ema_us: self.total_ema_us,
            total_max_us: self.total_max_us,
            budget_percent,
            estimated_fps,
            bridge_ema_us: self.bridge_ema_us,
            stage_ema_us: self.stage_ema_us,
            cast_ema_us: self.cast_ema_us,
            audio_ema_us: self.audio_ema_us,
            hooks_ema_us: self.hooks_ema_us,
            overlay_ema_us: self.overlay_ema_us,
            present_count,
            gpu_draws_completed,
            overlay_command_count,
            viewport_w: viewport.0.max(1),
            viewport_h: viewport.1.max(1),
            safe_mode_active,
        }
    }

    /// Render the docked top-right `resmon`-style Perf HUD panel into `dl`.
    pub fn render_overlay(
        &self,
        dl: &mut OverlayDrawList,
        viewport_w: u32,
        _viewport_h: u32,
        summary: &LivePerfSummary,
        top_plugins: &[LivePluginProfileEntry],
    ) {
        let shown_plugins: Vec<&LivePluginProfileEntry> = top_plugins.iter().take(5).collect();
        let panel_w = 432.0;
        let panel_h = 114.0 + (shown_plugins.len() as f32) * 20.0;
        let x0 = (viewport_w as f32 - panel_w - 16.0).max(16.0);
        let y0 = 16.0;

        let border_color = if summary.safe_mode_active || summary.budget_percent >= 90.0 {
            OverlayColor::RED
        } else if summary.budget_percent >= 60.0 {
            OverlayColor::AMBER
        } else {
            OverlayColor::ACCENT
        };

        dl.push_filled_rect(x0, y0, panel_w, panel_h, OverlayColor::PANEL_BG);
        dl.push_rect_outline(x0, y0, panel_w, panel_h, 1.5, border_color);
        dl.push_filled_rect(x0 + 1.0, y0 + 1.0, panel_w - 2.0, 26.0, OverlayColor::HEADER_BG);

        let title = if summary.safe_mode_active {
            "BACKLOT RESMON [F10]  [SAFE MODE]"
        } else {
            "BACKLOT RESMON [F10]"
        };
        dl.push_text(
            x0 + 10.0,
            y0 + 8.0,
            1.2,
            if summary.safe_mode_active {
                OverlayColor::AMBER
            } else {
                OverlayColor::CYAN
            },
            title,
        );

        let bar_x = x0 + 10.0;
        let bar_y = y0 + 34.0;
        let bar_w = panel_w - 20.0;
        let fill_ratio = (summary.budget_percent / 100.0).clamp(0.0, 1.0);
        let bar_color = if summary.budget_percent >= 90.0 {
            OverlayColor::RED
        } else if summary.budget_percent >= 60.0 {
            OverlayColor::AMBER
        } else {
            OverlayColor::GREEN
        };
        dl.push_filled_rect(bar_x, bar_y, bar_w, 8.0, OverlayColor::rgba(36, 44, 58, 220));
        dl.push_filled_rect(bar_x, bar_y, bar_w * fill_ratio, 8.0, bar_color);

        dl.push_text(
            bar_x,
            y0 + 48.0,
            1.1,
            OverlayColor::WHITE,
            format!(
                "Tick: {:.0}us (max {}us) | Budget: {:.1}% (~{:.0} FPS cap)",
                summary.total_ema_us,
                summary.total_max_us,
                summary.budget_percent,
                summary.estimated_fps
            ),
        );
        dl.push_text(
            bar_x,
            y0 + 66.0,
            1.05,
            OverlayColor::rgba(195, 210, 230, 255),
            format!(
                "Brg:{:.0} Stg:{:.0} Cst:{:.0} Aud:{:.0} Hk:{:.0} Ovr:{:.0} us",
                summary.bridge_ema_us,
                summary.stage_ema_us,
                summary.cast_ema_us,
                summary.audio_ema_us,
                summary.hooks_ema_us,
                summary.overlay_ema_us
            ),
        );
        dl.push_text(
            bar_x,
            y0 + 84.0,
            1.0,
            OverlayColor::rgba(165, 185, 210, 255),
            format!(
                "DX12 Present:{} GPU:{} Cmds:{} ({}x{})",
                summary.present_count,
                summary.gpu_draws_completed,
                summary.overlay_command_count,
                summary.viewport_w,
                summary.viewport_h
            ),
        );

        let mut row_y = y0 + 104.0;
        for plugin in shown_plugins {
            let short_id: String = plugin.plugin_id.chars().take(20).collect();
            let col = if plugin.disabled_hooks > 0 {
                OverlayColor::RED
            } else if plugin.ema_us > 1000.0 {
                OverlayColor::AMBER
            } else {
                OverlayColor::WHITE
            };
            dl.push_text(
                bar_x,
                row_y,
                1.05,
                col,
                format!(
                    "{:<20} ema:{:>5.0}us max:{:>5}us err:{}",
                    short_id, plugin.ema_us, plugin.max_us, plugin.error_count
                ),
            );
            row_y += 20.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perf_hud_tracker_computes_ema_budget_and_renders_overlay() {
        let mut tracker = PerfHudTracker::new(16_667);
        tracker.record_tick(
            1,
            TickTimingBreakdown {
                total_us: 1000,
                bridge_us: 200,
                stage_us: 300,
                cast_us: 150,
                audio_us: 100,
                hooks_us: 200,
                overlay_us: 50,
            },
        );
        tracker.record_tick(
            2,
            TickTimingBreakdown {
                total_us: 2000,
                bridge_us: 400,
                stage_us: 500,
                cast_us: 250,
                audio_us: 150,
                hooks_us: 500,
                overlay_us: 200,
            },
        );

        let summary = tracker.to_live_summary(10, 8, 25, (1920, 1080), false);
        assert_eq!(summary.tick, 2);
        assert_eq!(summary.total_max_us, 2000);
        // 1000 * 0.85 + 2000 * 0.15 = 1150 us
        assert!((summary.total_ema_us - 1150.0).abs() < 1e-4);
        assert!(summary.budget_percent > 5.0 && summary.budget_percent < 10.0);

        let mut dl = OverlayDrawList::default();
        dl.clear_for_tick(2, 1920, 1080);
        let plugins = vec![LivePluginProfileEntry {
            plugin_id: "acme.combat-mod".into(),
            plugin_id_hash: 0x1234,
            call_count: 10,
            avg_us: 120.0,
            ema_us: 140.0,
            max_us: 300,
            error_count: 0,
            disabled_hooks: 0,
            last_error: None,
        }];
        tracker.render_overlay(&mut dl, 1920, 1080, &summary, &plugins);
        assert!(!dl.commands.is_empty());
        assert!(dl.commands.iter().any(|c| matches!(
            c,
            backlot_native::OverlayCommand::Text { text, .. } if text.contains("BACKLOT RESMON")
        )));
    }
}
