//! Session-local playback policy. Environment access is confined to host construction.
use super::*;
use backlot_stage::admission::Admission;

fn models(value: &str) -> Option<Vec<u64>> {
    if value.is_empty() {
        return Some(Vec::new());
    }
    value
        .split(',')
        .map(|item| {
            let item = item.trim();
            u64::from_str_radix(item.strip_prefix("0x").unwrap_or(item), 16)
                .ok()
                .filter(|v| *v != 0)
        })
        .collect()
}

/// Development keeps Mature playback opted in by default (project-owner decision,
/// 15 December 2026); participants still need an adult human model entry.
pub(super) fn configured() -> Admission {
    fn setting(name: &str, fallback: &str) -> Option<String> {
        match std::env::var(name) {
            Ok(value) => Some(value),
            Err(std::env::VarError::NotPresent) => Some(fallback.to_owned()),
            Err(_) => None,
        }
    }
    if setting("BACKLOT_ADMISSION_MODE", "development").as_deref() != Some("development") {
        return Admission::strict();
    }
    let enabled = match setting("BACKLOT_MATURE_OPT_IN", "1").as_deref() {
        Some("0") => false,
        Some("1") => true,
        _ => return Admission::strict(),
    };
    let Some(adults) = setting("BACKLOT_ADULT_HUMAN_MODELS", "").and_then(|s| models(&s)) else {
        return Admission::strict();
    };
    let Some(creatures) = setting("BACKLOT_CREATURE_MODELS", "").and_then(|s| models(&s)) else {
        return Admission::strict();
    };
    Admission::development(enabled, adults, creatures)
}

impl<B: GameBridge> RuntimeHost<B> {
    pub(super) fn playback_ready(&mut self) -> Result<(), &'static str> {
        #[cfg(feature = "menu")]
        if self.playback_recovery_pending() {
            return Err("Resolve outstanding restoration before playback");
        }
        self.runner
            .admission
            .invalidate_stale(&self.main_snapshot, |actor| {
                self.bridge
                    .resolve_actor_native_binding(actor)
                    .map(|binding| binding.0)
            });
        Ok(())
    }
}
