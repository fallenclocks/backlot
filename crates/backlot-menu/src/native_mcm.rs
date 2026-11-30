use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{MenuError, MenuFrontendBackend, MenuHost, MenuRenderSnapshot, MenuValue};

/// Low-level RAGE `DATABINDING::*` mutation emitted by [`NativeDatabindingMenuBackend`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DatabindingOp {
    EnsureContainer {
        parent_path: String,
        name: String,
    },
    ClearList {
        list_path: String,
    },
    InsertToggleRow {
        list_path: String,
        item_id_hash: u64,
        label: String,
        value: bool,
    },
    InsertSliderRow {
        list_path: String,
        item_id_hash: u64,
        label: String,
        value: f32,
        min: f32,
        max: f32,
        step: f32,
    },
    InsertChoiceRow {
        list_path: String,
        item_id_hash: u64,
        label: String,
        selected: usize,
        options: Vec<String>,
    },
    InsertActionRow {
        list_path: String,
        item_id_hash: u64,
        label: String,
    },
    InsertReadOnlyRow {
        list_path: String,
        item_id_hash: u64,
        label: String,
        text: String,
    },
    WriteBool {
        item_id_hash: u64,
        value: bool,
    },
    WriteFloat {
        item_id_hash: u64,
        value: f32,
    },
    WriteInt {
        item_id_hash: u64,
        value: i32,
    },
    WriteString {
        item_id_hash: u64,
        value: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeUiEventKind {
    Activate,
    ToggleChanged,
    SliderChanged,
    ChoiceChanged,
    MenuOpened,
    MenuClosed,
}

/// Incoming native UI event read from RAGE `UIEVENTS::EVENTS_UI_GET_MESSAGE`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeUiEvent {
    pub kind: NativeUiEventKind,
    pub item_id_hash: u64,
    pub bool_val: bool,
    pub float_val: f32,
    pub int_val: i32,
}

/// Concrete [`MenuFrontendBackend`] translating [`MenuHost`] snapshots into minimal RAGE
/// `DATABINDING` tree diffs (Skyrim-style MCM inside RAGE's native pause/settings UI app)
/// and mapping incoming `UIEVENTS` back into [`MenuHost`].
#[derive(Debug, Clone)]
pub struct NativeDatabindingMenuBackend {
    pub root_path: String,
    available: bool,
    last_snapshot: Option<MenuRenderSnapshot>,
    pending_ops: Vec<DatabindingOp>,
}

impl Default for NativeDatabindingMenuBackend {
    fn default() -> Self {
        Self::new("backlot_mcm", true)
    }
}

impl NativeDatabindingMenuBackend {
    pub fn new(root_path: impl Into<String>, available: bool) -> Self {
        Self {
            root_path: root_path.into(),
            available,
            last_snapshot: None,
            pending_ops: Vec::new(),
        }
    }

    pub fn set_available(&mut self, available: bool) {
        self.available = available;
    }

    pub fn drain_ops(&mut self) -> Vec<DatabindingOp> {
        std::mem::take(&mut self.pending_ops)
    }

    /// Translate an incoming native UI event into [`MenuHost`] state mutations and queued actions.
    pub fn apply_native_event(
        &self,
        host: &mut MenuHost,
        ev: &NativeUiEvent,
    ) -> Result<(), MenuError> {
        match ev.kind {
            NativeUiEventKind::MenuOpened => {
                host.set_open(true);
                Ok(())
            }
            NativeUiEventKind::MenuClosed => {
                host.set_open(false);
                Ok(())
            }
            NativeUiEventKind::Activate => host.activate_item(ev.item_id_hash),
            NativeUiEventKind::ToggleChanged => host.set_toggle(ev.item_id_hash, ev.bool_val),
            NativeUiEventKind::SliderChanged => host.set_slider(ev.item_id_hash, ev.float_val),
            NativeUiEventKind::ChoiceChanged => {
                if ev.int_val < 0 {
                    return Err(MenuError::InvalidChoiceIndex);
                }
                host.set_choice(ev.item_id_hash, ev.int_val as usize)
            }
        }
    }

    fn emit_full_rebuild(&mut self, snapshot: &MenuRenderSnapshot) {
        self.pending_ops.push(DatabindingOp::EnsureContainer {
            parent_path: "".into(),
            name: self.root_path.clone(),
        });
        let tabs_list = format!("{}.tabs", self.root_path);
        self.pending_ops.push(DatabindingOp::ClearList {
            list_path: tabs_list,
        });

        for tab in &snapshot.tabs {
            let tab_name = format!("tab_{:016x}", tab.id_hash);
            let tab_list = format!("{}.{}.items", self.root_path, tab_name);
            self.pending_ops.push(DatabindingOp::EnsureContainer {
                parent_path: self.root_path.clone(),
                name: tab_name,
            });
            self.pending_ops.push(DatabindingOp::ClearList {
                list_path: tab_list.clone(),
            });
            for item in snapshot
                .items
                .iter()
                .filter(|i| i.tab_id_hash == tab.id_hash)
            {
                let op = match &item.value {
                    MenuValue::Toggle(v) => DatabindingOp::InsertToggleRow {
                        list_path: tab_list.clone(),
                        item_id_hash: item.id_hash,
                        label: item.label.clone(),
                        value: *v,
                    },
                    MenuValue::Slider {
                        value,
                        min,
                        max,
                        step,
                    } => DatabindingOp::InsertSliderRow {
                        list_path: tab_list.clone(),
                        item_id_hash: item.id_hash,
                        label: item.label.clone(),
                        value: *value,
                        min: *min,
                        max: *max,
                        step: *step,
                    },
                    MenuValue::Choice { selected, options } => DatabindingOp::InsertChoiceRow {
                        list_path: tab_list.clone(),
                        item_id_hash: item.id_hash,
                        label: item.label.clone(),
                        selected: *selected,
                        options: options.clone(),
                    },
                    MenuValue::Action => DatabindingOp::InsertActionRow {
                        list_path: tab_list.clone(),
                        item_id_hash: item.id_hash,
                        label: item.label.clone(),
                    },
                    MenuValue::ReadOnly(text) => DatabindingOp::InsertReadOnlyRow {
                        list_path: tab_list.clone(),
                        item_id_hash: item.id_hash,
                        label: item.label.clone(),
                        text: text.clone(),
                    },
                };
                self.pending_ops.push(op);
            }
        }
    }
}

impl MenuFrontendBackend for NativeDatabindingMenuBackend {
    fn backend_name(&self) -> &'static str {
        "native_databinding_mcm"
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn render(&mut self, snapshot: &MenuRenderSnapshot) -> Result<(), String> {
        if !self.available {
            return Err("native_databinding_mcm backend is unavailable".into());
        }
        let Some(prev) = self.last_snapshot.as_ref() else {
            self.emit_full_rebuild(snapshot);
            self.last_snapshot = Some(snapshot.clone());
            return Ok(());
        };

        let same_structure = prev.tabs == snapshot.tabs
            && prev.items.len() == snapshot.items.len()
            && prev.items.iter().zip(&snapshot.items).all(|(a, b)| {
                a.id_hash == b.id_hash
                    && a.tab_id_hash == b.tab_id_hash
                    && a.label == b.label
                    && a.priority == b.priority
                    && std::mem::discriminant(&a.value) == std::mem::discriminant(&b.value)
            });

        if !same_structure {
            self.emit_full_rebuild(snapshot);
            self.last_snapshot = Some(snapshot.clone());
            return Ok(());
        }

        let prev_by_id: BTreeMap<u64, &MenuValue> =
            prev.items.iter().map(|i| (i.id_hash, &i.value)).collect();
        for item in &snapshot.items {
            let Some(old_val) = prev_by_id.get(&item.id_hash) else {
                continue;
            };
            if *old_val == &item.value {
                continue;
            }
            match (&old_val, &item.value) {
                (MenuValue::Toggle(_), MenuValue::Toggle(v)) => {
                    self.pending_ops.push(DatabindingOp::WriteBool {
                        item_id_hash: item.id_hash,
                        value: *v,
                    });
                }
                (MenuValue::Slider { .. }, MenuValue::Slider { value, .. }) => {
                    self.pending_ops.push(DatabindingOp::WriteFloat {
                        item_id_hash: item.id_hash,
                        value: *value,
                    });
                }
                (MenuValue::Choice { .. }, MenuValue::Choice { selected, options }) => {
                    if prev.items.iter().any(|p| {
                        p.id_hash == item.id_hash
                            && matches!(&p.value, MenuValue::Choice { options: po, .. } if po != options)
                    }) {
                        self.emit_full_rebuild(snapshot);
                        break;
                    }
                    self.pending_ops.push(DatabindingOp::WriteInt {
                        item_id_hash: item.id_hash,
                        value: *selected as i32,
                    });
                }
                (MenuValue::ReadOnly(_), MenuValue::ReadOnly(text)) => {
                    self.pending_ops.push(DatabindingOp::WriteString {
                        item_id_hash: item.id_hash,
                        value: text.clone(),
                    });
                }
                _ => {}
            }
        }

        self.last_snapshot = Some(snapshot.clone());
        Ok(())
    }
}
