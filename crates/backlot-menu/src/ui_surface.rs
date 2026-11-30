use serde::{Deserialize, Serialize};

pub const MAX_PROMPTS: usize = 64;
pub const MAX_RADIAL_ENTRIES: usize = 64;
pub const MAX_HUD_METERS: usize = 32;
pub const MAX_UI_LABEL_LEN: usize = 128;

/// Engine-agnostic status returned by [`UiRegistry`] registration methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiSurfaceStatus {
    Ok,
    InvalidHandle,
    BufferTooSmall,
    BudgetExceeded,
}

/// Native RAGE prompt activation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PromptMode {
    #[default]
    Press,
    Release,
    Hold {
        duration_ms: u32,
    },
    Mash {
        count: u16,
    },
}

impl PromptMode {
    pub fn to_wire_code(&self) -> (u8, u32) {
        match self {
            Self::Press => (0, 0),
            Self::Release => (1, 0),
            Self::Hold { duration_ms } => (2, *duration_ms),
            Self::Mash { count } => (3, *count as u32),
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InteractionPrompt {
    pub id_hash: u64,
    pub plugin_id_hash: u64,
    pub scene_hash: u64,
    pub label: String,
    pub input_hint: String,
    pub priority: i32,
    #[serde(default)]
    pub mode: PromptMode,
    #[serde(default)]
    pub target_entity: Option<u64>,
    #[serde(default)]
    pub group_id: u64,
    #[serde(default)]
    pub tab_index: u8,
    #[serde(default)]
    pub radius_m: f32,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl InteractionPrompt {
    pub fn simple(
        id_hash: u64,
        plugin_id_hash: u64,
        scene_hash: u64,
        label: impl Into<String>,
        input_hint: impl Into<String>,
        priority: i32,
    ) -> Self {
        Self {
            id_hash,
            plugin_id_hash,
            scene_hash,
            label: label.into(),
            input_hint: input_hint.into(),
            priority,
            mode: PromptMode::Press,
            target_entity: None,
            group_id: 0,
            tab_index: 0,
            radius_m: 0.0,
            visible: true,
            enabled: true,
        }
    }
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

fn validate_label(label: &str) -> UiSurfaceStatus {
    if label.is_empty() {
        UiSurfaceStatus::InvalidHandle
    } else if label.len() > MAX_UI_LABEL_LEN {
        UiSurfaceStatus::BufferTooSmall
    } else {
        UiSurfaceStatus::Ok
    }
}

fn upsert_bounded<T>(
    items: &mut Vec<T>,
    max_len: usize,
    id_hash: u64,
    label: &str,
    item: T,
    get_id: impl Fn(&T) -> u64,
) -> UiSurfaceStatus {
    if id_hash == 0 {
        return UiSurfaceStatus::InvalidHandle;
    }
    let label_status = validate_label(label);
    if label_status != UiSurfaceStatus::Ok {
        return label_status;
    }
    if let Some(existing) = items.iter_mut().find(|e| get_id(e) == id_hash) {
        *existing = item;
        return UiSurfaceStatus::Ok;
    }
    if items.len() >= max_len {
        return UiSurfaceStatus::BudgetExceeded;
    }
    items.push(item);
    UiSurfaceStatus::Ok
}

/// Bounded, deterministic registry for declarative plugin UI prompts, radial entries, and HUD meters.
#[derive(Debug, Default, Clone)]
pub struct UiRegistry {
    prompts: Vec<InteractionPrompt>,
    radial_entries: Vec<RadialMenuEntry>,
    hud_meters: Vec<HudMeterEntry>,
}

impl UiRegistry {
    pub fn register_prompt(&mut self, mut prompt: InteractionPrompt) -> UiSurfaceStatus {
        if prompt.input_hint.len() > MAX_UI_LABEL_LEN {
            return UiSurfaceStatus::BufferTooSmall;
        }
        if !prompt.radius_m.is_finite() || prompt.radius_m < 0.0 {
            prompt.radius_m = 0.0;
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

    pub fn remove_prompt(&mut self, id_hash: u64) -> bool {
        let before = self.prompts.len();
        self.prompts.retain(|p| p.id_hash != id_hash);
        self.prompts.len() != before
    }

    pub fn set_prompt_state(&mut self, id_hash: u64, visible: bool, enabled: bool) -> bool {
        if let Some(p) = self.prompts.iter_mut().find(|p| p.id_hash == id_hash) {
            p.visible = visible;
            p.enabled = enabled;
            true
        } else {
            false
        }
    }

    pub fn remove_radial_entry(&mut self, id_hash: u64) -> bool {
        let before = self.radial_entries.len();
        self.radial_entries.retain(|e| e.id_hash != id_hash);
        self.radial_entries.len() != before
    }

    pub fn remove_hud_meter(&mut self, id_hash: u64) -> bool {
        let before = self.hud_meters.len();
        self.hud_meters.retain(|m| m.id_hash != id_hash);
        self.hud_meters.len() != before
    }

    pub fn register_radial_entry(&mut self, entry: RadialMenuEntry) -> UiSurfaceStatus {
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

    pub fn set_hud_meter(&mut self, mut meter: HudMeterEntry) -> UiSurfaceStatus {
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
