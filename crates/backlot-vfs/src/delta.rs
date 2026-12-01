use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Load-time record domain targeted by `[[meta_patches]]` (applied strictly before RAGE bakes
/// physics/PSO/GPU state; never mutated live in RAM).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetaPatchDomain {
    CatalogSp,
    Metapeds,
    Handling,
    Weapons,
    CrimeValues,
    PhysicsTasks,
    Timecycle,
    GameConfig,
    Custom(String),
}

impl MetaPatchDomain {
    /// Canonical default virtual file path associated with this domain when `target_virtual_path` is omitted.
    pub fn default_virtual_path(&self) -> Option<&'static str> {
        match self {
            Self::CatalogSp => Some("common:/data/catalog_sp.ymt"),
            Self::Metapeds => Some("common:/data/metapeds.ymt"),
            Self::Handling => Some("common:/data/handling.meta"),
            Self::Weapons => Some("common:/data/weapons.meta"),
            Self::CrimeValues => Some("common:/data/crimevalues.ymt"),
            Self::PhysicsTasks => Some("common:/data/physicstasks.ymt"),
            Self::Timecycle => Some("common:/data/timecycle/w_clear.xml"),
            Self::GameConfig => Some("common:/data/gameconfig.xml"),
            Self::Custom(_) => None,
        }
    }
}

/// Atomic record-level delta operation applied deterministically in pack load order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MetaPatchOp {
    SetField {
        field: String,
        value: serde_json::Value,
    },
    MultiplyField {
        field: String,
        factor: f64,
    },
    AddField {
        field: String,
        delta: f64,
    },
    AppendList {
        field: String,
        value: serde_json::Value,
    },
    RemoveList {
        field: String,
        value: serde_json::Value,
    },
    InsertRecord {
        #[serde(default)]
        fields: serde_json::Map<String, serde_json::Value>,
    },
    DeleteRecord,
}

/// Composable load-time `.meta` / `.ymt` / `.xml` patch rule declared in `manifest.toml` (`[[meta_patches]]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetaPatchSpec {
    pub id: String,
    pub domain: MetaPatchDomain,
    #[serde(default)]
    pub target_virtual_path: Option<String>,
    pub record_key: String,
    pub ops: Vec<MetaPatchOp>,
}

/// Errors parsing or serializing clean-room meta record documents.
#[derive(Debug, Error)]
pub enum MetaDocError {
    #[error("JSON meta error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("TOML meta error: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("TOML serialization error: {0}")]
    TomlSer(#[from] toml::ser::Error),
    #[error("expected key=object map at meta document root")]
    InvalidRootShape,
    #[error("XML meta error: {0}")]
    InvalidXml(String),
}

/// Provenance tracking which pack wrote the winning value for `(record_key, field)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetaPatchReport {
    pub applied_ops: usize,
    pub skipped_missing_records: usize,
    pub skipped_invalid_ops: usize,
    pub winning_writers: BTreeMap<(String, String), String>,
}

/// Keyed record collection representing a parsed `.meta`, `.ymt`, or `gameconfig.xml` data file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MetaDocument {
    pub records: BTreeMap<String, serde_json::Map<String, serde_json::Value>>,
}

impl MetaDocument {
    /// Create an empty [`MetaDocument`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Deserialize a [`MetaDocument`] from UTF-8 JSON bytes (either `{ "records": { ... } }` or flat map).
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, MetaDocError> {
        let val: serde_json::Value = serde_json::from_slice(bytes)?;
        let Some(obj) = val.as_object() else {
            return Err(MetaDocError::InvalidRootShape);
        };
        if let Some(serde_json::Value::Object(inner)) = obj.get("records") {
            let mut records = BTreeMap::new();
            for (k, v) in inner {
                let rec = v.as_object().ok_or(MetaDocError::InvalidRootShape)?;
                records.insert(k.clone(), rec.clone());
            }
            return Ok(Self { records });
        }
        let mut records = BTreeMap::new();
        for (k, v) in obj {
            let rec = v.as_object().ok_or(MetaDocError::InvalidRootShape)?;
            records.insert(k.clone(), rec.clone());
        }
        Ok(Self { records })
    }

    /// Serialize to canonical UTF-8 JSON bytes.
    pub fn to_json_bytes(&self) -> Result<Vec<u8>, MetaDocError> {
        Ok(serde_json::to_vec_pretty(&self.records)?)
    }

    /// Parse a TOML document whose top-level `[records.<key>]` or `[<key>]` tables represent records.
    pub fn from_toml_str(src: &str) -> Result<Self, MetaDocError> {
        let val: serde_json::Value = toml::from_str(src)?;
        let Some(obj) = val.as_object() else {
            return Err(MetaDocError::InvalidRootShape);
        };
        let root_map = match obj.get("records") {
            Some(serde_json::Value::Object(inner)) => inner,
            _ => obj,
        };
        let mut records = BTreeMap::new();
        for (k, v) in root_map {
            let rec = v.as_object().ok_or(MetaDocError::InvalidRootShape)?;
            records.insert(k.clone(), rec.clone());
        }
        Ok(Self { records })
    }

    /// Serialize to UTF-8 TOML string.
    pub fn to_toml_string(&self) -> Result<String, MetaDocError> {
        Ok(toml::to_string_pretty(&self.records)?)
    }

    /// Clean-room parser for RAGE `<Item> ... </Item>` XML tables (e.g. `handling.meta` / `gameconfig.xml`).
    /// Keyed cleanly by `<handlingName>`, `<PoolName>`, `<Name>`, `<ModelName>`, or `<id>`.
    pub fn from_rage_xml_str(src: &str) -> Result<Self, MetaDocError> {
        let mut records = BTreeMap::new();
        let mut cursor = src;
        let mut auto_idx = 0usize;
        while let Some(start) = cursor.find("<Item") {
            let after_start = &cursor[start..];
            let Some(tag_end) = after_start.find('>') else {
                return Err(MetaDocError::InvalidXml("unclosed <Item> opening tag".into()));
            };
            // Skip self-closing `<Item .../>` empty tags cleanly.
            if tag_end > 0 && after_start.as_bytes()[tag_end - 1] == b'/' {
                cursor = &after_start[tag_end + 1..];
                continue;
            }
            let body_start = tag_end + 1;
            let Some(close_rel) = after_start[body_start..].find("</Item>") else {
                return Err(MetaDocError::InvalidXml("missing </Item> closing tag".into()));
            };
            let body = &after_start[body_start..body_start + close_rel];
            let mut fields = parse_xml_scalar_fields(body);
            let record_key = ["handlingName", "PoolName", "Name", "ModelName", "id"]
                .iter()
                .find_map(|key| fields.get(*key).and_then(|v| v.as_str()).map(ToString::to_string))
                .unwrap_or_else(|| {
                    let k = format!("item_{auto_idx}");
                    auto_idx += 1;
                    k
                });
            fields
                .entry("id".to_string())
                .or_insert_with(|| serde_json::Value::String(record_key.clone()));
            records.insert(record_key, fields);
            cursor = &after_start[body_start + close_rel + "</Item>".len()..];
        }
        Ok(Self { records })
    }

    /// Emit deterministic clean-room RAGE `<BacklotMeta><Item>...</Item></BacklotMeta>` XML bytes.
    pub fn to_rage_xml_string(&self, root_tag: &str) -> String {
        let tag = if root_tag.trim().is_empty() {
            "BacklotMeta"
        } else {
            root_tag.trim()
        };
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!("<{tag}>\n"));
        for (key, fields) in &self.records {
            out.push_str("  <Item>\n");
            if !fields.contains_key("Name")
                && !fields.contains_key("handlingName")
                && !fields.contains_key("PoolName")
                && !fields.contains_key("id")
            {
                out.push_str(&format!("    <id>{}</id>\n", escape_xml(key)));
            }
            for (field, val) in fields {
                match val {
                    serde_json::Value::String(s) => {
                        out.push_str(&format!(
                            "    <{field}>{}</{field}>\n",
                            escape_xml(s)
                        ));
                    }
                    serde_json::Value::Number(n) => {
                        out.push_str(&format!("    <{field} value=\"{n}\" />\n"));
                    }
                    serde_json::Value::Bool(b) => {
                        out.push_str(&format!("    <{field} value=\"{b}\" />\n"));
                    }
                    serde_json::Value::Array(arr) => {
                        out.push_str(&format!("    <{field}>\n"));
                        for elem in arr {
                            out.push_str(&format!(
                                "      <Entry>{}</Entry>\n",
                                escape_xml(&elem.to_string())
                            ));
                        }
                        out.push_str(&format!("    </{field}>\n"));
                    }
                    serde_json::Value::Null | serde_json::Value::Object(_) => {
                        out.push_str(&format!(
                            "    <{field}>{}</{field}>\n",
                            escape_xml(&val.to_string())
                        ));
                    }
                }
            }
            out.push_str("  </Item>\n");
        }
        out.push_str(&format!("</{tag}>\n"));
        out
    }

    /// Apply ordered `(pack_id, &MetaPatchSpec)` deltas deterministically and record provenance.
    pub fn apply_patches(&mut self, patches: &[(&str, &MetaPatchSpec)]) -> MetaPatchReport {
        let mut report = MetaPatchReport::default();
        for (pack_id, patch) in patches {
            for op in &patch.ops {
                match op {
                    MetaPatchOp::InsertRecord { fields } => {
                        let rec = self
                            .records
                            .entry(patch.record_key.clone())
                            .or_default();
                        for (k, v) in fields {
                            rec.insert(k.clone(), v.clone());
                            report
                                .winning_writers
                                .insert((patch.record_key.clone(), k.clone()), (*pack_id).to_string());
                        }
                        report.applied_ops += 1;
                    }
                    MetaPatchOp::DeleteRecord => {
                        if self.records.remove(&patch.record_key).is_some() {
                            report
                                .winning_writers
                                .insert((patch.record_key.clone(), "*".to_string()), (*pack_id).to_string());
                            report.applied_ops += 1;
                        } else {
                            report.skipped_missing_records += 1;
                        }
                    }
                    MetaPatchOp::SetField { field, value } => {
                        let Some(rec) = self.records.get_mut(&patch.record_key) else {
                            report.skipped_missing_records += 1;
                            continue;
                        };
                        rec.insert(field.clone(), value.clone());
                        report
                            .winning_writers
                            .insert((patch.record_key.clone(), field.clone()), (*pack_id).to_string());
                        report.applied_ops += 1;
                    }
                    MetaPatchOp::MultiplyField { field, factor } => {
                        if !factor.is_finite() {
                            report.skipped_invalid_ops += 1;
                            continue;
                        }
                        let Some(rec) = self.records.get_mut(&patch.record_key) else {
                            report.skipped_missing_records += 1;
                            continue;
                        };
                        let Some(cur) = rec.get(field).and_then(|v| v.as_f64()) else {
                            report.skipped_invalid_ops += 1;
                            continue;
                        };
                        let next = cur * factor;
                        if let Some(num) = serde_json::Number::from_f64(next) {
                            rec.insert(field.clone(), serde_json::Value::Number(num));
                            report
                                .winning_writers
                                .insert((patch.record_key.clone(), field.clone()), (*pack_id).to_string());
                            report.applied_ops += 1;
                        } else {
                            report.skipped_invalid_ops += 1;
                        }
                    }
                    MetaPatchOp::AddField { field, delta } => {
                        if !delta.is_finite() {
                            report.skipped_invalid_ops += 1;
                            continue;
                        }
                        let Some(rec) = self.records.get_mut(&patch.record_key) else {
                            report.skipped_missing_records += 1;
                            continue;
                        };
                        let Some(cur) = rec.get(field).and_then(|v| v.as_f64()) else {
                            report.skipped_invalid_ops += 1;
                            continue;
                        };
                        let next = cur + delta;
                        if let Some(num) = serde_json::Number::from_f64(next) {
                            rec.insert(field.clone(), serde_json::Value::Number(num));
                            report
                                .winning_writers
                                .insert((patch.record_key.clone(), field.clone()), (*pack_id).to_string());
                            report.applied_ops += 1;
                        } else {
                            report.skipped_invalid_ops += 1;
                        }
                    }
                    MetaPatchOp::AppendList { field, value } => {
                        let Some(rec) = self.records.get_mut(&patch.record_key) else {
                            report.skipped_missing_records += 1;
                            continue;
                        };
                        let arr = rec
                            .entry(field.clone())
                            .or_insert_with(|| serde_json::Value::Array(Vec::new()));
                        if let Some(list) = arr.as_array_mut() {
                            if !list.contains(value) {
                                list.push(value.clone());
                            }
                            report
                                .winning_writers
                                .insert((patch.record_key.clone(), field.clone()), (*pack_id).to_string());
                            report.applied_ops += 1;
                        } else {
                            report.skipped_invalid_ops += 1;
                        }
                    }
                    MetaPatchOp::RemoveList { field, value } => {
                        let Some(rec) = self.records.get_mut(&patch.record_key) else {
                            report.skipped_missing_records += 1;
                            continue;
                        };
                        if let Some(list) = rec.get_mut(field).and_then(|v| v.as_array_mut()) {
                            list.retain(|item| item != value);
                            report
                                .winning_writers
                                .insert((patch.record_key.clone(), field.clone()), (*pack_id).to_string());
                            report.applied_ops += 1;
                        } else {
                            report.skipped_invalid_ops += 1;
                        }
                    }
                }
            }
        }
        report
    }
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn parse_scalar_value(raw: &str) -> serde_json::Value {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("true") {
        return serde_json::Value::Bool(true);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return serde_json::Value::Bool(false);
    }
    if let Ok(i) = trimmed.parse::<i64>() {
        return serde_json::Value::Number(i.into());
    }
    if let Ok(f) = trimmed.parse::<f64>() {
        if let Some(n) = serde_json::Number::from_f64(f) {
            return serde_json::Value::Number(n);
        }
    }
    serde_json::Value::String(trimmed.to_string())
}

fn extract_value_attr(attrs: &str) -> Option<&str> {
    let idx = attrs.find("value=")?;
    let rest = &attrs[idx + "value=".len()..];
    let quote = rest.as_bytes().first().copied()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let inner = &rest[1..];
    let end = inner.find(quote as char)?;
    Some(&inner[..end])
}

fn parse_xml_scalar_fields(body: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut map = serde_json::Map::new();
    let mut cur = body;
    while let Some(open) = cur.find('<') {
        let after = &cur[open + 1..];
        if after.starts_with('/') || after.starts_with('!') || after.starts_with('?') {
            if let Some(gt) = after.find('>') {
                cur = &after[gt + 1..];
            } else {
                break;
            }
            continue;
        }
        let Some(gt) = after.find('>') else {
            break;
        };
        let tag_content = after[..gt].trim();
        let self_closing = tag_content.ends_with('/');
        let tag_trimmed = tag_content.trim_end_matches('/').trim();
        let mut parts = tag_trimmed.splitn(2, char::is_whitespace);
        let tag_name = parts.next().unwrap_or("");
        let attrs = parts.next().unwrap_or("");
        if tag_name.is_empty() {
            cur = &after[gt + 1..];
            continue;
        }
        if self_closing {
            if let Some(v) = extract_value_attr(attrs) {
                map.insert(tag_name.to_string(), parse_scalar_value(v));
            }
            cur = &after[gt + 1..];
            continue;
        }
        let close_tag = format!("</{tag_name}>");
        let inner_start = &after[gt + 1..];
        if let Some(close_idx) = inner_start.find(&close_tag) {
            let inner = inner_start[..close_idx].trim();
            if !inner.contains('<') {
                map.insert(tag_name.to_string(), parse_scalar_value(inner));
            }
            cur = &inner_start[close_idx + close_tag.len()..];
        } else {
            cur = &after[gt + 1..];
        }
    }
    map
}
