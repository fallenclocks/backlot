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
    /// Keyed cleanly by `<handlingName>`, `<PoolName>`, `<Name>`, `<ModelName>`, or `<id>`,
    /// handling nested `<Item>` sub-elements via explicit tag depth tracking.
    pub fn from_rage_xml_str(src: &str) -> Result<Self, MetaDocError> {
        let mut records = BTreeMap::new();
        let mut auto_idx = 0usize;
        for (start, end) in find_top_level_item_spans(src)? {
            let block = &src[start..end];
            let Some(open_end) = block.find('>') else {
                continue;
            };
            if open_end > 0 && block.as_bytes()[open_end - 1] == b'/' {
                continue;
            }
            let close_len = "</Item>".len();
            if block.len() < open_end + 1 + close_len {
                continue;
            }
            let body = &block[open_end + 1..block.len() - close_len];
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

fn find_top_level_item_spans(src: &str) -> Result<Vec<(usize, usize)>, MetaDocError> {
    let mut spans = Vec::new();
    let bytes = src.as_bytes();
    let mut pos = 0usize;
    let mut depth = 0usize;
    let mut top_start = 0usize;

    while pos < bytes.len() {
        let Some(rel_lt) = src[pos..].find('<') else {
            break;
        };
        let tag_pos = pos + rel_lt;
        let rest = &src[tag_pos..];
        if rest.starts_with("<!--") {
            if let Some(end_c) = rest.find("-->") {
                pos = tag_pos + end_c + 3;
                continue;
            }
            return Err(MetaDocError::InvalidXml("unclosed XML comment".into()));
        }
        if rest.starts_with("<Item") {
            let next_ch = rest.as_bytes().get(5).copied();
            if matches!(next_ch, Some(b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n')) {
                let Some(gt) = rest.find('>') else {
                    return Err(MetaDocError::InvalidXml("unclosed <Item> opening tag".into()));
                };
                let self_closing = gt > 0 && rest.as_bytes()[gt - 1] == b'/';
                if depth == 0 {
                    top_start = tag_pos;
                }
                if !self_closing {
                    depth += 1;
                } else if depth == 0 {
                    spans.push((tag_pos, tag_pos + gt + 1));
                }
                pos = tag_pos + gt + 1;
                continue;
            }
        }
        if rest.starts_with("</Item>") {
            if depth == 0 {
                return Err(MetaDocError::InvalidXml("unmatched </Item> closing tag".into()));
            }
            depth -= 1;
            pos = tag_pos + "</Item>".len();
            if depth == 0 {
                spans.push((top_start, pos));
            }
            continue;
        }
        if let Some(gt) = rest.find('>') {
            pos = tag_pos + gt + 1;
        } else {
            break;
        }
    }

    if depth != 0 {
        return Err(MetaDocError::InvalidXml("missing </Item> closing tag".into()));
    }
    Ok(spans)
}

fn item_block_record_key(block: &str, fallback_idx: &mut usize) -> String {
    let Some(gt) = block.find('>') else {
        let k = format!("item_{}", *fallback_idx);
        *fallback_idx += 1;
        return k;
    };
    let close_len = "</Item>".len();
    let body = if block.len() >= gt + 1 + close_len && block.ends_with("</Item>") {
        &block[gt + 1..block.len() - close_len]
    } else {
        ""
    };
    let fields = parse_xml_scalar_fields(body);
    ["handlingName", "PoolName", "Name", "ModelName", "id"]
        .iter()
        .find_map(|key| fields.get(*key).and_then(|v| v.as_str()).map(ToString::to_string))
        .unwrap_or_else(|| {
            let k = format!("item_{}", *fallback_idx);
            *fallback_idx += 1;
            k
        })
}

fn format_xml_field_element(field: &str, val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::String(s) => format!("<{field}>{}</{field}>", escape_xml(s)),
        serde_json::Value::Number(n) => format!("<{field} value=\"{n}\" />"),
        serde_json::Value::Bool(b) => format!("<{field} value=\"{b}\" />"),
        serde_json::Value::Array(arr) => {
            let mut out = format!("<{field}>\n");
            for elem in arr {
                let txt = match elem {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                out.push_str(&format!("      <Entry>{}</Entry>\n", escape_xml(&txt)));
            }
            out.push_str(&format!("    </{field}>"));
            out
        }
        serde_json::Value::Null | serde_json::Value::Object(_) => {
            format!("<{field}>{}</{field}>", escape_xml(&val.to_string()))
        }
    }
}

fn find_direct_field_span(block: &str, field: &str) -> Option<(usize, usize)> {
    let open_gt = block.find('>')?;
    if block.as_bytes().get(open_gt.saturating_sub(1)) == Some(&b'/') {
        return None;
    }
    let inner_start = open_gt + 1;
    let inner_end = block.rfind("</Item>")?;
    let mut pos = inner_start;
    let mut depth = 0usize;

    while pos < inner_end {
        let Some(rel_lt) = block[pos..inner_end].find('<') else {
            break;
        };
        let tag_pos = pos + rel_lt;
        let rest = &block[tag_pos..inner_end];
        if rest.starts_with("<!--") {
            if let Some(end_c) = rest.find("-->") {
                pos = tag_pos + end_c + 3;
                continue;
            }
            break;
        }
        let Some(gt) = rest.find('>') else {
            break;
        };
        let raw_tag = &rest[1..gt];
        if let Some(closing) = raw_tag.strip_prefix('/') {
            let _ = closing;
            depth = depth.saturating_sub(1);
            pos = tag_pos + gt + 1;
            continue;
        }
        let self_closing = raw_tag.trim_end().ends_with('/');
        let tag_name = raw_tag
            .trim_end_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        if depth == 0 && tag_name == field {
            if self_closing {
                return Some((tag_pos, tag_pos + gt + 1));
            }
            let close_tag = format!("</{field}>");
            if let Some(close_rel) = block[tag_pos + gt + 1..inner_end].find(&close_tag) {
                return Some((tag_pos, tag_pos + gt + 1 + close_rel + close_tag.len()));
            }
        }
        if !self_closing && !raw_tag.starts_with('!') && !raw_tag.starts_with('?') {
            depth += 1;
        }
        pos = tag_pos + gt + 1;
    }
    None
}

fn read_xml_field_number(elem: &str) -> Option<f64> {
    let gt = elem.find('>')?;
    let head = &elem[..gt];
    if let Some(attr) = extract_value_attr(head) {
        return attr.trim().parse::<f64>().ok();
    }
    let body_start = gt + 1;
    let close_start = elem.rfind("</")?;
    if close_start >= body_start {
        return elem[body_start..close_start].trim().parse::<f64>().ok();
    }
    None
}

fn set_xml_field_preserving_block(block: &mut String, field: &str, val: &serde_json::Value) {
    let formatted = format_xml_field_element(field, val);
    if let Some((start, end)) = find_direct_field_span(block, field) {
        block.replace_range(start..end, &formatted);
        return;
    }
    if let Some(close_pos) = block.rfind("</Item>") {
        let insert = format!("  {formatted}\n  ");
        block.insert_str(close_pos, &insert);
    }
}

/// Apply `[[meta_patches]]` over raw RAGE XML bytes while preserving attributes, comments,
/// formatting, and untouched nested `<Item>` subtrees (`metapeds.ymt`, `handling.meta`, etc.).
pub fn patch_rage_xml_preserving_tree(
    base_xml: &str,
    patches: &[(&str, &MetaPatchSpec)],
) -> Result<(String, MetaPatchReport), MetaDocError> {
    let spans = find_top_level_item_spans(base_xml)?;
    let mut report = MetaPatchReport::default();

    struct ItemEntry {
        start: usize,
        end: usize,
        key: String,
        text: String,
        deleted: bool,
    }

    let mut fallback_idx = 0usize;
    let mut items: Vec<ItemEntry> = spans
        .iter()
        .map(|&(start, end)| {
            let text = base_xml[start..end].to_string();
            let key = item_block_record_key(&text, &mut fallback_idx);
            ItemEntry {
                start,
                end,
                key,
                text,
                deleted: false,
            }
        })
        .collect();
    let mut inserted_items: Vec<(String, String)> = Vec::new();

    for (pack_id, patch) in patches {
        let find_item_idx = |items: &[ItemEntry], k: &str| {
            items.iter().position(|it| !it.deleted && it.key == k)
        };
        let find_ins_idx = |ins: &[(String, String)], k: &str| {
            ins.iter().position(|(ik, _)| ik == k)
        };

        for op in &patch.ops {
            match op {
                MetaPatchOp::InsertRecord { fields } => {
                    let mut new_block = String::from("<Item>\n");
                    new_block.push_str(&format!("    <Name>{}</Name>\n", escape_xml(&patch.record_key)));
                    for (fk, fv) in fields {
                        if fk != "Name" {
                            new_block.push_str(&format!(
                                "    {}\n",
                                format_xml_field_element(fk, fv)
                            ));
                        }
                        report
                            .winning_writers
                            .insert((patch.record_key.clone(), fk.clone()), (*pack_id).to_string());
                    }
                    new_block.push_str("  </Item>");
                    if let Some(idx) = find_item_idx(&items, &patch.record_key) {
                        items[idx].text = new_block;
                    } else if let Some(idx) = find_ins_idx(&inserted_items, &patch.record_key) {
                        inserted_items[idx].1 = new_block;
                    } else {
                        inserted_items.push((patch.record_key.clone(), new_block));
                    }
                    report.applied_ops += 1;
                }
                MetaPatchOp::DeleteRecord => {
                    if let Some(idx) = find_item_idx(&items, &patch.record_key) {
                        items[idx].deleted = true;
                        report
                            .winning_writers
                            .insert((patch.record_key.clone(), "*".to_string()), (*pack_id).to_string());
                        report.applied_ops += 1;
                    } else if let Some(idx) = find_ins_idx(&inserted_items, &patch.record_key) {
                        inserted_items.remove(idx);
                        report.applied_ops += 1;
                    } else {
                        report.skipped_missing_records += 1;
                    }
                }
                MetaPatchOp::SetField { field, value } => {
                    if let Some(idx) = find_item_idx(&items, &patch.record_key) {
                        set_xml_field_preserving_block(&mut items[idx].text, field, value);
                        report
                            .winning_writers
                            .insert((patch.record_key.clone(), field.clone()), (*pack_id).to_string());
                        report.applied_ops += 1;
                    } else if let Some(idx) = find_ins_idx(&inserted_items, &patch.record_key) {
                        set_xml_field_preserving_block(&mut inserted_items[idx].1, field, value);
                        report
                            .winning_writers
                            .insert((patch.record_key.clone(), field.clone()), (*pack_id).to_string());
                        report.applied_ops += 1;
                    } else {
                        report.skipped_missing_records += 1;
                    }
                }
                MetaPatchOp::MultiplyField { field, factor } => {
                    if !factor.is_finite() {
                        report.skipped_invalid_ops += 1;
                        continue;
                    }
                    let target = if let Some(idx) = find_item_idx(&items, &patch.record_key) {
                        Some(&mut items[idx].text)
                    } else {
                        find_ins_idx(&inserted_items, &patch.record_key)
                            .map(|idx| &mut inserted_items[idx].1)
                    };
                    let Some(block_text) = target else {
                        report.skipped_missing_records += 1;
                        continue;
                    };
                    let Some((fs, fe)) = find_direct_field_span(block_text, field) else {
                        report.skipped_invalid_ops += 1;
                        continue;
                    };
                    let Some(cur) = read_xml_field_number(&block_text[fs..fe]) else {
                        report.skipped_invalid_ops += 1;
                        continue;
                    };
                    let Some(num) = serde_json::Number::from_f64(cur * factor) else {
                        report.skipped_invalid_ops += 1;
                        continue;
                    };
                    set_xml_field_preserving_block(block_text, field, &serde_json::Value::Number(num));
                    report
                        .winning_writers
                        .insert((patch.record_key.clone(), field.clone()), (*pack_id).to_string());
                    report.applied_ops += 1;
                }
                MetaPatchOp::AddField { field, delta } => {
                    if !delta.is_finite() {
                        report.skipped_invalid_ops += 1;
                        continue;
                    }
                    let target = if let Some(idx) = find_item_idx(&items, &patch.record_key) {
                        Some(&mut items[idx].text)
                    } else {
                        find_ins_idx(&inserted_items, &patch.record_key)
                            .map(|idx| &mut inserted_items[idx].1)
                    };
                    let Some(block_text) = target else {
                        report.skipped_missing_records += 1;
                        continue;
                    };
                    let Some((fs, fe)) = find_direct_field_span(block_text, field) else {
                        report.skipped_invalid_ops += 1;
                        continue;
                    };
                    let Some(cur) = read_xml_field_number(&block_text[fs..fe]) else {
                        report.skipped_invalid_ops += 1;
                        continue;
                    };
                    let Some(num) = serde_json::Number::from_f64(cur + delta) else {
                        report.skipped_invalid_ops += 1;
                        continue;
                    };
                    set_xml_field_preserving_block(block_text, field, &serde_json::Value::Number(num));
                    report
                        .winning_writers
                        .insert((patch.record_key.clone(), field.clone()), (*pack_id).to_string());
                    report.applied_ops += 1;
                }
                MetaPatchOp::AppendList { field, value } => {
                    let target = if let Some(idx) = find_item_idx(&items, &patch.record_key) {
                        Some(&mut items[idx].text)
                    } else {
                        find_ins_idx(&inserted_items, &patch.record_key)
                            .map(|idx| &mut inserted_items[idx].1)
                    };
                    let Some(block_text) = target else {
                        report.skipped_missing_records += 1;
                        continue;
                    };
                    let val_txt = match value {
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    let entry_xml = format!("<Entry>{}</Entry>", escape_xml(&val_txt));
                    if let Some((fs, fe)) = find_direct_field_span(block_text, field) {
                        let existing = &block_text[fs..fe];
                        if !existing.contains(&entry_xml) {
                            if let Some(rel_close) = existing.rfind(&format!("</{field}>")) {
                                block_text.insert_str(fs + rel_close, &format!("  {entry_xml}\n    "));
                            }
                        }
                    } else {
                        set_xml_field_preserving_block(
                            block_text,
                            field,
                            &serde_json::Value::Array(vec![value.clone()]),
                        );
                    }
                    report
                        .winning_writers
                        .insert((patch.record_key.clone(), field.clone()), (*pack_id).to_string());
                    report.applied_ops += 1;
                }
                MetaPatchOp::RemoveList { field, value } => {
                    let target = if let Some(idx) = find_item_idx(&items, &patch.record_key) {
                        Some(&mut items[idx].text)
                    } else {
                        find_ins_idx(&inserted_items, &patch.record_key)
                            .map(|idx| &mut inserted_items[idx].1)
                    };
                    let Some(block_text) = target else {
                        report.skipped_missing_records += 1;
                        continue;
                    };
                    let val_txt = match value {
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    let entry_xml = format!("<Entry>{}</Entry>", escape_xml(&val_txt));
                    if let Some((fs, fe)) = find_direct_field_span(block_text, field) {
                        let replaced = block_text[fs..fe].replace(&entry_xml, "");
                        block_text.replace_range(fs..fe, &replaced);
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

    let mut out = String::with_capacity(base_xml.len() + inserted_items.len() * 128);
    let mut cursor = 0usize;
    for it in &items {
        if it.start > cursor {
            out.push_str(&base_xml[cursor..it.start]);
        }
        if !it.deleted {
            out.push_str(&it.text);
        }
        cursor = it.end;
    }
    let tail = &base_xml[cursor..];
    if inserted_items.is_empty() {
        out.push_str(tail);
    } else if let Some(last_close) = tail.rfind("</") {
        out.push_str(&tail[..last_close]);
        for (_, blk) in &inserted_items {
            out.push_str("  ");
            out.push_str(blk);
            out.push('\n');
        }
        out.push_str(&tail[last_close..]);
    } else {
        out.push_str(tail);
        for (_, blk) in &inserted_items {
            out.push('\n');
            out.push_str(blk);
        }
    }

    Ok((out, report))
}
