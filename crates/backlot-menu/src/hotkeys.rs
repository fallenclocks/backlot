use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::MenuError;

pub const MAX_HOTKEYS: usize = 128;

/// Zero-dependency modifier bitmask (`Shift = 1`, `Ctrl = 2`, `Alt = 4`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct KeyModifiers(pub u32);

impl KeyModifiers {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1 << 0);
    pub const CTRL: Self = Self(1 << 1);
    pub const ALT: Self = Self(1 << 2);

    pub const fn from_bits_truncate(bits: u32) -> Self {
        Self(bits & 0x07)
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
                _ => {}
            }
        }
        mask
    }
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
            modifiers: modifiers & 0x07,
        }
    }

    pub const fn is_bound(self) -> bool {
        self.vk_code != 0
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

        let conflict = self.find_conflict(
            reg.action_id_hash,
            reg.active_chord,
            reg.allow_conflict,
            &reg.owner_name,
        );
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
        let (allow_conflict, owner_name) = {
            let reg = self
                .bindings
                .get(&action_id_hash)
                .ok_or(MenuError::NotFound)?;
            (reg.allow_conflict, reg.owner_name.clone())
        };

        let conflict = self.find_conflict(action_id_hash, new_chord, allow_conflict, &owner_name);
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

    /// Unbind duplicate colliding active chords cleanly and clear recorded conflict notices.
    pub fn auto_resolve_conflicts(&mut self) -> usize {
        let mut seen: Vec<(u64, KeyChord)> = Vec::new();
        let mut resolved = self.conflicts.len();
        self.conflicts.clear();
        for reg in self.bindings.values_mut() {
            if !reg.active_chord.is_bound() || reg.allow_conflict {
                continue;
            }
            if seen.iter().any(|(_, c)| *c == reg.active_chord) {
                reg.active_chord = KeyChord::default();
                resolved += 1;
            } else {
                seen.push((reg.action_id_hash, reg.active_chord));
            }
        }
        resolved
    }

    /// Restore every hotkey binding back to its plugin-declared default chord.
    pub fn reset_all_to_defaults(&mut self) {
        self.conflicts.clear();
        let ids: Vec<u64> = self.bindings.keys().copied().collect();
        for id in ids {
            if let Some(reg) = self.bindings.get_mut(&id) {
                reg.active_chord = reg.default_chord;
            }
        }
        let _ = self.auto_resolve_conflicts();
    }

    fn find_conflict(
        &self,
        action_id_hash: u64,
        chord: KeyChord,
        allow_conflict: bool,
        requested_owner: &str,
    ) -> Option<HotkeyConflict> {
        if !chord.is_bound() || allow_conflict {
            return None;
        }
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
                    requested_owner: requested_owner.to_string(),
                })
            } else {
                None
            }
        })
    }
}
