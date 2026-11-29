use serde::{Deserialize, Serialize};

use crate::abi::SdkStatus;

pub const MAX_PROMPTS: usize = 64;
pub const MAX_RADIAL_ENTRIES: usize = 64;
pub const MAX_HUD_METERS: usize = 32;
pub const MAX_UI_LABEL_LEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InteractionPrompt {
    pub id_hash: u64,
    pub plugin_id_hash: u64,
    pub scene_hash: u64,
    pub label: String,
    pub input_hint: String,
    pub priority: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RadialMenuEntry {
    pub id_hash: u64,
    pub plugin_id_hash: u64,
    pub category_hash: u64,
    pub action_hash: u64,
    pub label: String,
    pub priority: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HudMeterEntry {
    pub id_hash: u64,
    pub plugin_id_hash: u64,
    pub meter_key_hash: u64,
    pub label: String,
    pub value_norm: f32,
    pub visible: bool,
}

fn validate_label(label: &str) -> SdkStatus {
    if label.is_empty() {
        SdkStatus::InvalidHandle
    } else if label.len() > MAX_UI_LABEL_LEN {
        SdkStatus::BufferTooSmall
    } else {
        SdkStatus::Ok
    }
}

fn upsert_bounded<T>(
    items: &mut Vec<T>,
    max_len: usize,
    id_hash: u64,
    label: &str,
    item: T,
    get_id: impl Fn(&T) -> u64,
) -> SdkStatus {
    if id_hash == 0 {
        return SdkStatus::InvalidHandle;
    }
    let label_status = validate_label(label);
    if label_status != SdkStatus::Ok {
        return label_status;
    }
    if let Some(existing) = items.iter_mut().find(|e| get_id(e) == id_hash) {
        *existing = item;
        return SdkStatus::Ok;
    }
    if items.len() >= max_len {
        return SdkStatus::BudgetExceeded;
    }
    items.push(item);
    SdkStatus::Ok
}

/// Bounded, deterministic registry for declarative plugin UI prompts, radial entries, and HUD meters.
#[derive(Debug, Default, Clone)]
pub struct UiRegistry {
    prompts: Vec<InteractionPrompt>,
    radial_entries: Vec<RadialMenuEntry>,
    hud_meters: Vec<HudMeterEntry>,
}

impl UiRegistry {
    pub fn register_prompt(&mut self, prompt: InteractionPrompt) -> SdkStatus {
        if prompt.input_hint.len() > MAX_UI_LABEL_LEN {
            return SdkStatus::BufferTooSmall;
        }
        let id_hash = prompt.id_hash;
        let label_len_check = prompt.label.clone();
        upsert_bounded(
            &mut self.prompts,
            MAX_PROMPTS,
            id_hash,
            &label_len_check,
            prompt,
            |p| p.id_hash,
        )
    }

    pub fn register_radial_entry(&mut self, entry: RadialMenuEntry) -> SdkStatus {
        let id_hash = entry.id_hash;
        let label = entry.label.clone();
        upsert_bounded(
            &mut self.radial_entries,
            MAX_RADIAL_ENTRIES,
            id_hash,
            &label,
            entry,
            |e| e.id_hash,
        )
    }

    pub fn set_hud_meter(&mut self, mut meter: HudMeterEntry) -> SdkStatus {
        meter.value_norm = if meter.value_norm.is_finite() {
            meter.value_norm.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let id_hash = meter.id_hash;
        let label = meter.label.clone();
        upsert_bounded(
            &mut self.hud_meters,
            MAX_HUD_METERS,
            id_hash,
            &label,
            meter,
            |m| m.id_hash,
        )
    }

    pub fn merge_from(&mut self, other: UiRegistry) {
        for prompt in other.prompts {
            let _ = self.register_prompt(prompt);
        }
        for entry in other.radial_entries {
            let _ = self.register_radial_entry(entry);
        }
        for meter in other.hud_meters {
            let _ = self.set_hud_meter(meter);
        }
    }

    pub fn clear_plugin(&mut self, plugin_id_hash: u64) {
        self.prompts
            .retain(|p| p.plugin_id_hash != plugin_id_hash);
        self.radial_entries
            .retain(|e| e.plugin_id_hash != plugin_id_hash);
        self.hud_meters
            .retain(|m| m.plugin_id_hash != plugin_id_hash);
    }

    pub fn clear_owner(&mut self, owner_hash: u64) {
        self.clear_plugin(owner_hash);
    }

    pub fn prompts(&self) -> Vec<&InteractionPrompt> {
        let mut out: Vec<&InteractionPrompt> = self.prompts.iter().collect();
        out.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.id_hash.cmp(&b.id_hash))
        });
        out
    }

    pub fn radial_entries(&self) -> Vec<&RadialMenuEntry> {
        let mut out: Vec<&RadialMenuEntry> = self.radial_entries.iter().collect();
        out.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.id_hash.cmp(&b.id_hash))
        });
        out
    }

    pub fn hud_meters(&self) -> Vec<&HudMeterEntry> {
        let mut out: Vec<&HudMeterEntry> = self.hud_meters.iter().collect();
        out.sort_by_key(|a| a.id_hash);
        out
    }
}
