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
    InsertTabRow {
        list_path: String,
        tab_id_hash: u64,
        title: String,
        container_name: String,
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
            list_path: tabs_list.clone(),
        });

        for tab in &snapshot.tabs {
            let tab_name = format!("tab_{:016x}", tab.id_hash);
            let tab_list = format!("{}.{}.items", self.root_path, tab_name);
            self.pending_ops.push(DatabindingOp::EnsureContainer {
                parent_path: self.root_path.clone(),
                name: tab_name.clone(),
            });
            self.pending_ops.push(DatabindingOp::InsertTabRow {
                list_path: tabs_list.clone(),
                tab_id_hash: tab.id_hash,
                title: tab.title.clone(),
                container_name: tab_name,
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
                    && same_item_structure(&a.value, &b.value)
            });

        if !same_structure {
            self.emit_full_rebuild(snapshot);
            self.last_snapshot = Some(snapshot.clone());
            return Ok(());
        }

        let prev_by_id: BTreeMap<u64, &MenuValue> =
            prev.items.iter().map(|i| (i.id_hash, &i.value)).collect();
        let mut diff_ops = Vec::new();
        for item in &snapshot.items {
            let Some(old_val) = prev_by_id.get(&item.id_hash) else {
                continue;
            };
            if *old_val == &item.value {
                continue;
            }
            match (&old_val, &item.value) {
                (MenuValue::Toggle(_), MenuValue::Toggle(v)) => {
                    diff_ops.push(DatabindingOp::WriteBool {
                        item_id_hash: item.id_hash,
                        value: *v,
                    });
                }
                (MenuValue::Slider { .. }, MenuValue::Slider { value, .. }) => {
                    diff_ops.push(DatabindingOp::WriteFloat {
                        item_id_hash: item.id_hash,
                        value: *value,
                    });
                }
                (MenuValue::Choice { .. }, MenuValue::Choice { selected, .. }) => {
                    diff_ops.push(DatabindingOp::WriteInt {
                        item_id_hash: item.id_hash,
                        value: *selected as i32,
                    });
                }
                (MenuValue::ReadOnly(_), MenuValue::ReadOnly(text)) => {
                    diff_ops.push(DatabindingOp::WriteString {
                        item_id_hash: item.id_hash,
                        value: text.clone(),
                    });
                }
                _ => {}
            }
        }
        self.pending_ops.extend(diff_ops);

        self.last_snapshot = Some(snapshot.clone());
        Ok(())
    }
}

fn same_item_structure(a: &MenuValue, b: &MenuValue) -> bool {
    match (a, b) {
        (MenuValue::Toggle(_), MenuValue::Toggle(_))
        | (MenuValue::Action, MenuValue::Action)
        | (MenuValue::ReadOnly(_), MenuValue::ReadOnly(_)) => true,
        (
            MenuValue::Slider {
                min: a_min,
                max: a_max,
                step: a_step,
                ..
            },
            MenuValue::Slider {
                min: b_min,
                max: b_max,
                step: b_step,
                ..
            },
        ) => a_min == b_min && a_max == b_max && a_step == b_step,
        (MenuValue::Choice { options: a_opts, .. }, MenuValue::Choice { options: b_opts, .. }) => {
            a_opts == b_opts
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MenuItem, MenuTab};

    #[test]
    fn rebuild_inserts_tab_rows_and_detects_slider_or_choice_structural_changes() {
        let mut backend = NativeDatabindingMenuBackend::default();
        let snap1 = MenuRenderSnapshot {
            is_open: true,
            tabs: vec![MenuTab {
                id_hash: 10,
                owner_id: 1,
                title: "Tab One".into(),
                priority: 1,
            }],
            items: vec![
                MenuItem {
                    id_hash: 100,
                    tab_id_hash: 10,
                    owner_id: 1,
                    label: "Toggle".into(),
                    value: MenuValue::Toggle(false),
                    priority: 1,
                },
                MenuItem {
                    id_hash: 101,
                    tab_id_hash: 10,
                    owner_id: 1,
                    label: "Slider".into(),
                    value: MenuValue::Slider {
                        value: 0.5,
                        min: 0.0,
                        max: 1.0,
                        step: 0.1,
                    },
                    priority: 2,
                },
            ],
            welcome_guide: Default::default(),
        };
        backend.render(&snap1).unwrap();
        let ops1 = backend.drain_ops();
        assert!(ops1.iter().any(|op| matches!(
            op,
            DatabindingOp::InsertTabRow { list_path, tab_id_hash: 10, .. } if list_path == "backlot_mcm.tabs"
        )));

        // Change BOTH toggle value AND slider max -> must trigger clean full rebuild with NO leaked WriteBool!
        let mut snap2 = snap1.clone();
        snap2.items[0].value = MenuValue::Toggle(true);
        snap2.items[1].value = MenuValue::Slider {
            value: 1.5,
            min: 0.0,
            max: 2.0,
            step: 0.1,
        };
        backend.render(&snap2).unwrap();
        let ops2 = backend.drain_ops();
        assert!(!ops2
            .iter()
            .any(|op| matches!(op, DatabindingOp::WriteBool { .. })));
        assert!(ops2
            .iter()
            .any(|op| matches!(op, DatabindingOp::InsertSliderRow { max, .. } if (*max - 2.0).abs() < 1e-6)));
    }
}
