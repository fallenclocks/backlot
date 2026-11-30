use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::MenuError;

pub const MAX_HOTKEYS: usize = 128;

/// Zero-dependency modifier bitmask (`Shift = 1`, `Ctrl = 2`, `Alt = 4`,
/// plus gamepad shoulder/trigger modifiers `LB = 8`, `RB = 16`, `LT = 32`, `RT = 64`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct KeyModifiers(pub u32);

impl KeyModifiers {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1 << 0);
    pub const CTRL: Self = Self(1 << 1);
    pub const ALT: Self = Self(1 << 2);
    pub const LB: Self = Self(1 << 3);
    pub const RB: Self = Self(1 << 4);
    pub const LT: Self = Self(1 << 5);
    pub const RT: Self = Self(1 << 6);

    pub const fn from_bits_truncate(bits: u32) -> Self {
        Self(bits & 0x7F)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn from_names(names: &[String]) -> Self {
        let mut mask = Self::NONE;
        for name in names {
            match name.trim().to_ascii_lowercase().as_str() {
                "shift" => mask = mask.union(Self::SHIFT),
                "ctrl" | "control" => mask = mask.union(Self::CTRL),
                "alt" => mask = mask.union(Self::ALT),
                "lb" | "l1" => mask = mask.union(Self::LB),
                "rb" | "r1" => mask = mask.union(Self::RB),
                "lt" | "l2" => mask = mask.union(Self::LT),
                "rt" | "r2" => mask = mask.union(Self::RT),
                _ => {}
            }
        }
        mask
    }
}

/// XInput-compatible virtual-key space for gamepad buttons (`0x5800..=0x58FF`).
pub mod gamepad_vk {
    pub const A: u32 = 0x5800;
    pub const B: u32 = 0x5801;
    pub const X: u32 = 0x5802;
    pub const Y: u32 = 0x5803;
    pub const RB: u32 = 0x5804;
    pub const LB: u32 = 0x5805;
    pub const LT: u32 = 0x5806;
    pub const RT: u32 = 0x5807;
    pub const DPAD_UP: u32 = 0x5810;
    pub const DPAD_DOWN: u32 = 0x5811;
    pub const DPAD_LEFT: u32 = 0x5812;
    pub const DPAD_RIGHT: u32 = 0x5813;
    pub const START: u32 = 0x5814;
    pub const BACK: u32 = 0x5815;
    pub const LTHUMB: u32 = 0x5816;
    pub const RTHUMB: u32 = 0x5817;
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct KeyChord {
    pub vk_code: u32,
    pub modifiers: u32,
}

impl KeyChord {
    pub const fn new(vk_code: u32, modifiers: u32) -> Self {
        Self {
            vk_code,
            modifiers: modifiers & 0x7F,
        }
    }

    pub const fn is_bound(self) -> bool {
        self.vk_code != 0
    }

    pub const fn is_gamepad(self) -> bool {
        (self.vk_code >= 0x5800 && self.vk_code <= 0x58FF) || (self.modifiers & 0x78) != 0
    }

    /// Parse human-readable keyboard or gamepad chords (e.g. `"Ctrl+K"`, `"Shift+F5"`, `"LB+DPadDown"`, `"RB+X"`).
    pub fn parse(spec: &str) -> Option<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return None;
        }
        let parts: Vec<&str> = trimmed
            .split('+')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            return None;
        }
        let mut mods = KeyModifiers::NONE;
        for &m in &parts[..parts.len() - 1] {
            match m.to_ascii_lowercase().as_str() {
                "shift" => mods = mods.union(KeyModifiers::SHIFT),
                "ctrl" | "control" => mods = mods.union(KeyModifiers::CTRL),
                "alt" => mods = mods.union(KeyModifiers::ALT),
                "lb" | "l1" => mods = mods.union(KeyModifiers::LB),
                "rb" | "r1" => mods = mods.union(KeyModifiers::RB),
                "lt" | "l2" => mods = mods.union(KeyModifiers::LT),
                "rt" | "r2" => mods = mods.union(KeyModifiers::RT),
                _ => return None,
            }
        }
        let key_token = parts[parts.len() - 1];
        let vk = parse_key_token(key_token)?;
        Some(Self::new(vk, mods.bits()))
    }

    /// Format a RAGE-style human/glyph display label (e.g. `"[Ctrl]+[K]"` or `"[LB]+[D-Pad Down]"`).
    pub fn display_label(self) -> String {
        if !self.is_bound() {
            return "Unbound".to_string();
        }
        let mut parts = Vec::new();
        let mods = KeyModifiers::from_bits_truncate(self.modifiers);
        if mods.contains(KeyModifiers::CTRL) {
            parts.push("[Ctrl]".to_string());
        }
        if mods.contains(KeyModifiers::SHIFT) {
            parts.push("[Shift]".to_string());
        }
        if mods.contains(KeyModifiers::ALT) {
            parts.push("[Alt]".to_string());
        }
        if mods.contains(KeyModifiers::LB) {
            parts.push("[LB]".to_string());
        }
        if mods.contains(KeyModifiers::RB) {
            parts.push("[RB]".to_string());
        }
        if mods.contains(KeyModifiers::LT) {
            parts.push("[LT]".to_string());
        }
        if mods.contains(KeyModifiers::RT) {
            parts.push("[RT]".to_string());
        }
        parts.push(format!("[{}]", vk_display_name(self.vk_code)));
        parts.join("+")
    }
}

fn parse_key_token(token: &str) -> Option<u32> {
    let lower = token.trim().to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix("0x") {
        return u32::from_str_radix(hex, 16).ok().filter(|&v| v != 0);
    }
    if lower.len() == 1 {
        let b = lower.as_bytes()[0];
        if b.is_ascii_alphabetic() {
            return Some(b.to_ascii_uppercase() as u32);
        }
        if b.is_ascii_digit() {
            return Some(b as u32);
        }
    }
    if let Some(num) = lower.strip_prefix('f') {
        if let Ok(n) = num.parse::<u32>() {
            if (1..=12).contains(&n) {
                return Some(0x70 + (n - 1));
            }
        }
    }
    match lower.as_str() {
        "enter" | "return" => Some(0x0D),
        "esc" | "escape" => Some(0x1B),
        "space" => Some(0x20),
        "tab" => Some(0x09),
        "backspace" => Some(0x08),
        "up" => Some(0x26),
        "down" => Some(0x28),
        "left" => Some(0x25),
        "right" => Some(0x27),
        "insert" | "ins" => Some(0x2D),
        "delete" | "del" => Some(0x2E),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        "tilde" | "grave" | "`" => Some(0xC0),
        // Gamepad buttons (Xbox / PlayStation aliases)
        "pad_a" | "gamepad_a" | "cross" => Some(gamepad_vk::A),
        "pad_b" | "gamepad_b" | "circle" => Some(gamepad_vk::B),
        "pad_x" | "gamepad_x" | "square" => Some(gamepad_vk::X),
        "pad_y" | "gamepad_y" | "triangle" => Some(gamepad_vk::Y),
        "lb" | "l1" => Some(gamepad_vk::LB),
        "rb" | "r1" => Some(gamepad_vk::RB),
        "lt" | "l2" => Some(gamepad_vk::LT),
        "rt" | "r2" => Some(gamepad_vk::RT),
        "dpadup" | "dpad_up" => Some(gamepad_vk::DPAD_UP),
        "dpaddown" | "dpad_down" => Some(gamepad_vk::DPAD_DOWN),
        "dpadleft" | "dpad_left" => Some(gamepad_vk::DPAD_LEFT),
        "dpadright" | "dpad_right" => Some(gamepad_vk::DPAD_RIGHT),
        "start" | "options" => Some(gamepad_vk::START),
        "back" | "select" | "share" => Some(gamepad_vk::BACK),
        "lthumb" | "l3" => Some(gamepad_vk::LTHUMB),
        "rthumb" | "r3" => Some(gamepad_vk::RTHUMB),
        _ => None,
    }
}

fn vk_display_name(vk: u32) -> String {
    if (0x41..=0x5A).contains(&vk) || (0x30..=0x39).contains(&vk) {
        return ((vk as u8) as char).to_string();
    }
    if (0x70..=0x7B).contains(&vk) {
        return format!("F{}", vk - 0x70 + 1);
    }
    match vk {
        0x0D => "Enter".to_string(),
        0x1B => "Esc".to_string(),
        0x20 => "Space".to_string(),
        0x09 => "Tab".to_string(),
        0xC0 => "~".to_string(),
        gamepad_vk::A => "A".to_string(),
        gamepad_vk::B => "B".to_string(),
        gamepad_vk::X => "X".to_string(),
        gamepad_vk::Y => "Y".to_string(),
        gamepad_vk::LB => "LB".to_string(),
        gamepad_vk::RB => "RB".to_string(),
        gamepad_vk::LT => "LT".to_string(),
        gamepad_vk::RT => "RT".to_string(),
        gamepad_vk::DPAD_UP => "D-Pad Up".to_string(),
        gamepad_vk::DPAD_DOWN => "D-Pad Down".to_string(),
        gamepad_vk::DPAD_LEFT => "D-Pad Left".to_string(),
        gamepad_vk::DPAD_RIGHT => "D-Pad Right".to_string(),
        gamepad_vk::START => "Start".to_string(),
        gamepad_vk::BACK => "Back".to_string(),
        gamepad_vk::LTHUMB => "L3".to_string(),
        gamepad_vk::RTHUMB => "R3".to_string(),
        other => format!("0x{other:02X}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyRegistration {
    pub action_id_hash: u64,
    pub owner_id: u64,
    pub owner_name: String,
    pub label: String,
    pub default_chord: KeyChord,
    pub active_chord: KeyChord,
    pub allow_conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyConflict {
    pub chord: KeyChord,
    pub existing_action: u64,
    pub existing_owner: String,
    pub requested_action: u64,
    pub requested_owner: String,
}

#[derive(Debug, Clone, Default)]
pub struct HotkeyRegistry {
    bindings: BTreeMap<u64, HotkeyRegistration>,
    conflicts: Vec<HotkeyConflict>,
}

impl HotkeyRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    pub fn conflicts(&self) -> &[HotkeyConflict] {
        &self.conflicts
    }

    pub fn all(&self) -> Vec<&HotkeyRegistration> {
        self.bindings.values().collect()
    }

    pub fn get(&self, action_id_hash: u64) -> Option<&HotkeyRegistration> {
        self.bindings.get(&action_id_hash)
    }

    pub fn register(
        &mut self,
        mut reg: HotkeyRegistration,
    ) -> Result<Option<HotkeyConflict>, MenuError> {
        if reg.action_id_hash == 0 {
            return Err(MenuError::InvalidId);
        }
        if !self.bindings.contains_key(&reg.action_id_hash) && self.bindings.len() >= MAX_HOTKEYS {
            return Err(MenuError::CapacityExceeded);
        }

        let conflict = self.find_conflict(reg.action_id_hash, reg.active_chord, reg.allow_conflict);
        if let Some(ref c) = conflict {
            // Unbind conflicting new registration so two mods don't collide silently.
            reg.active_chord = KeyChord::default();
            self.conflicts.push(c.clone());
        }
        self.bindings.insert(reg.action_id_hash, reg);
        Ok(conflict)
    }

    pub fn rebind(
        &mut self,
        action_id_hash: u64,
        new_chord: KeyChord,
    ) -> Result<Option<HotkeyConflict>, MenuError> {
        let allow_conflict = self
            .bindings
            .get(&action_id_hash)
            .ok_or(MenuError::NotFound)?
            .allow_conflict;

        let conflict = self.find_conflict(action_id_hash, new_chord, allow_conflict);
        if let Some(ref c) = conflict {
            self.conflicts.push(c.clone());
            return Ok(conflict);
        }
        if let Some(entry) = self.bindings.get_mut(&action_id_hash) {
            entry.active_chord = new_chord;
        }
        Ok(None)
    }

    pub fn clear_owner(&mut self, owner_id: u64) {
        self.bindings.retain(|_, b| b.owner_id != owner_id);
    }

    pub fn dispatch_key_press(&self, chord: KeyChord) -> Vec<u64> {
        if !chord.is_bound() {
            return Vec::new();
        }
        let mut actions: Vec<u64> = self
            .bindings
            .values()
            .filter(|b| b.active_chord == chord)
            .map(|b| b.action_id_hash)
            .collect();
        actions.sort_unstable();
        actions
    }

    pub fn export_user_overrides(&self) -> BTreeMap<u64, KeyChord> {
        self.bindings
            .iter()
            .filter(|(_, b)| b.active_chord != b.default_chord)
            .map(|(&id, b)| (id, b.active_chord))
            .collect()
    }

    pub fn apply_user_overrides(&mut self, overrides: &BTreeMap<u64, KeyChord>) {
        for (&action_id, &chord) in overrides {
            if self.bindings.contains_key(&action_id) {
                let _ = self.rebind(action_id, chord);
            }
        }
    }

    fn find_conflict(
        &self,
        action_id_hash: u64,
        chord: KeyChord,
        allow_conflict: bool,
    ) -> Option<HotkeyConflict> {
        if !chord.is_bound() || allow_conflict {
            return None;
        }
        let requested_owner = self
            .bindings
            .get(&action_id_hash)
            .map(|b| b.owner_name.clone())
            .unwrap_or_default();
        self.bindings.values().find_map(|existing| {
            if existing.action_id_hash != action_id_hash
                && !existing.allow_conflict
                && existing.active_chord == chord
            {
                Some(HotkeyConflict {
                    chord,
                    existing_action: existing.action_id_hash,
                    existing_owner: existing.owner_name.clone(),
                    requested_action: action_id_hash,
                    requested_owner: requested_owner.clone(),
                })
            } else {
                None
            }
        })
    }
}
