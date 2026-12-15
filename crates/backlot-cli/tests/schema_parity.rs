//! Guard against drift between `schemas/*.schema.json` and the serde structs that read and
//! write the same documents.
//!
//! The schemas are hand-written and ship in the Creator SDK for editor validation, while the
//! structs (all `deny_unknown_fields`) are what Backlot actually parses. Nothing else ties the
//! two together, so a field added to a struct was silently rejected by the schema. For each
//! schema this test checks, without a JSON-Schema dependency:
//!
//! 1. **Every key the struct writes is declared.** A fully-populated fixture is parsed into the
//!    struct and serialised back; every emitted key must be declared by the schema, and the
//!    fixture must leave no declared field unset (so a new `Option`/`Vec` field cannot hide).
//! 2. **Nothing stale is declared.** Every schema property and every `$defs` entry must be
//!    reached by that serialised fixture.
//! 3. **Required-ness matches serde.** Each key is removed from the serialised fixture in turn;
//!    the struct must refuse the document exactly when the schema lists the key as `required`.
//! 4. **Defaults validate.** With every optional scalar and scalar list removed, the struct's
//!    own defaults (re-serialised) must still satisfy the schema's value constraints.
//! 5. **Real packs validate.** Every sample under `templates/` and `showcase/` must validate
//!    both as authored and after a struct round-trip (which adds every default the code writes).
//!
//! The validator below covers only the keywords these schemas use for structure and value
//! ranges. `pattern`, `propertyNames`, `uniqueItems` and `format` are not evaluated.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use backlot_sdk::{MenuManifest, PluginManifest};
use backlot_stage::{BodyProfileSpec, PackManifest};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

/// Manifest sections whose items the schema deliberately leaves open (`{ "type": "object" }`):
/// their structs live in `backlot-vfs` / `backlot-audio` and are not mirrored in the schema, so
/// there is nothing to compare and the fixture does not have to populate them.
const MANIFEST_OPEN_SECTIONS: &[&str] = &[
    "#/properties/vfs_mounts",
    "#/properties/meta_patches",
    "#/properties/mlo_carve_outs",
    "#/properties/world_swaps",
    "#/properties/pool_hints",
    "#/properties/audio_overrides",
    "#/properties/radio_stations",
];

/// Schema nodes exempt from the required-ness comparison, with the reason.
const REQUIRED_EXEMPT: &[(&str, &str)] = &[
    // `LayerConditionNode` is an internally tagged enum: which keys are mandatory depends on
    // `op`. The schema lists the union of all variant keys and requires only `op`.
    ("#/$defs/LayerConditionNode", "*"),
    // `body_profile.toml` authoring contract: the parser defaults a missing `schema_version` to
    // 1, but the schema asks authors to state it. Both writers (`backlot-cli calibrate-mesh`,
    // the Blender exporter) always emit it.
    ("#", "schema_version"),
    ("#/$defs/BodyProfileSpec", "schema_version"),
];

const PLUGIN_FIXTURE: &str = r#"
id = "backlot.schema-parity-plugin"
name = "Schema Parity Plugin"
version = "1.0.0"
author = "Backlot"
description = "Fully-populated plugin manifest fixture."
entry = "plugin.lua"
kind = "lua"
enabled = false
dependencies = ["backlot.other-plugin"]
capabilities = ["on_frame"]

[default_config]
mode = "fixture"
"#;

const MENU_FIXTURE: &str = r#"
[tab]
id = "fixture.tab"
title = "Fixture"
priority = 5

[[items]]
id = "fixture.choice"
tab_id = "fixture.tab"
label = "Choice"
kind = "choice"
default_bool = true
default_f32 = 0.5
min = 0.0
max = 2.0
step = 0.25
options = ["a", "b"]
text = "Pick one"
priority = 3

[[hotkeys]]
id = "fixture.hotkey"
label = "Hotkey"
vk = 117
modifiers = ["ctrl"]
allow_conflict = true
"#;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load_schema(name: &str) -> Value {
    let path = repo_root().join("schemas").join(name);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{} is not valid JSON: {e}", path.display()))
}

#[derive(Debug, Clone)]
enum Seg {
    Key(String),
    Index(usize),
}

fn render(path: &[Seg]) -> String {
    let mut out = String::from("$");
    for seg in path {
        match seg {
            Seg::Key(k) => {
                out.push('.');
                out.push_str(k);
            }
            Seg::Index(i) => out.push_str(&format!("[{i}]")),
        }
    }
    out
}

/// One declared key seen in an instance: where it sits and whether the schema requires it.
#[derive(Debug, Clone)]
struct KeySite {
    parent: Vec<Seg>,
    key: String,
    required: bool,
    schema_ptr: String,
}

/// Minimal structural JSON-Schema walk over one instance.
struct Walk<'s> {
    root: &'s Value,
    /// Fixture mode: a declared key holding `null`, `[]` or `{}` is an error.
    require_populated: bool,
    open_sections: &'s [&'s str],
    errors: Vec<String>,
    /// Schema pointer of every object schema visited -> instance keys seen there.
    seen: BTreeMap<String, BTreeSet<String>>,
    visited_defs: BTreeSet<String>,
    sites: Vec<KeySite>,
}

impl<'s> Walk<'s> {
    fn new(root: &'s Value, require_populated: bool, open_sections: &'s [&'s str]) -> Self {
        Self {
            root,
            require_populated,
            open_sections,
            errors: Vec::new(),
            seen: BTreeMap::new(),
            visited_defs: BTreeSet::new(),
            sites: Vec::new(),
        }
    }

    fn fail(&mut self, path: &[Seg], msg: impl AsRef<str>) {
        self.errors.push(format!("{}: {}", render(path), msg.as_ref()));
    }

    fn check(&mut self, value: &Value, schema: &'s Value, ptr: &str, path: &[Seg]) {
        if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
            let target = reference.strip_prefix('#').and_then(|p| self.root.pointer(p));
            let Some(target) = target else {
                self.fail(path, format!("unresolvable $ref `{reference}` at {ptr}"));
                return;
            };
            if let Some(def) = reference.strip_prefix("#/$defs/") {
                self.visited_defs.insert(def.to_string());
            }
            self.check(value, target, reference, path);
            return;
        }

        for keyword in ["oneOf", "anyOf"] {
            if let Some(branches) = schema.get(keyword).and_then(Value::as_array) {
                self.check_alternatives(value, branches, &format!("{ptr}/{keyword}"), path);
            }
        }

        if let Some(ty) = schema.get("type") {
            let allowed: Vec<&str> = match ty {
                Value::String(s) => vec![s.as_str()],
                Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            if !allowed.iter().any(|t| type_matches(value, t)) {
                self.fail(path, format!("expected type {allowed:?} ({ptr}), got {value}"));
                return;
            }
        }
        if let Some(expected) = schema.get("const") {
            if !json_eq(expected, value) {
                self.fail(path, format!("expected const {expected} ({ptr}), got {value}"));
            }
        }
        if let Some(options) = schema.get("enum").and_then(Value::as_array) {
            if !options.iter().any(|o| json_eq(o, value)) {
                self.fail(path, format!("{value} is not one of {options:?} ({ptr})"));
            }
        }

        match value {
            Value::Number(n) => self.check_number(n.as_f64().unwrap_or(f64::NAN), schema, ptr, path),
            Value::String(s) => {
                let len = s.chars().count() as u64;
                if schema.get("minLength").and_then(Value::as_u64).is_some_and(|m| len < m)
                    || schema.get("maxLength").and_then(Value::as_u64).is_some_and(|m| len > m)
                {
                    self.fail(path, format!("string length {len} outside bounds ({ptr})"));
                }
            }
            Value::Array(items) => self.check_array(items, schema, ptr, path),
            Value::Object(map) => self.check_object(map, schema, ptr, path),
            Value::Null | Value::Bool(_) => {}
        }
    }

    /// `oneOf` / `anyOf`: accept the first branch the instance satisfies and keep what that
    /// branch recorded. (Exactly-one semantics of `oneOf` are not enforced.)
    fn check_alternatives(&mut self, value: &Value, branches: &'s [Value], ptr: &str, path: &[Seg]) {
        let mut first_errors = Vec::new();
        for (idx, branch) in branches.iter().enumerate() {
            let mut trial = Walk::new(self.root, self.require_populated, self.open_sections);
            trial.check(value, branch, &format!("{ptr}/{idx}"), path);
            if trial.errors.is_empty() {
                for (k, v) in trial.seen {
                    self.seen.entry(k).or_default().extend(v);
                }
                self.visited_defs.extend(trial.visited_defs);
                self.sites.extend(trial.sites);
                return;
            }
            if first_errors.is_empty() {
                first_errors = trial.errors;
            }
        }
        self.fail(
            path,
            format!("matches no alternative of {ptr}; first branch said: {}", first_errors.join(" | ")),
        );
    }

    fn check_number(&mut self, n: f64, schema: &Value, ptr: &str, path: &[Seg]) {
        // Tolerance: `f32` fields widen to `f64` on serialisation (0.6f32 -> 0.6000000238...).
        const EPS: f64 = 1e-6;
        let bound = |k: &str| schema.get(k).and_then(Value::as_f64);
        let bad = bound("minimum").is_some_and(|m| n < m - EPS)
            || bound("maximum").is_some_and(|m| n > m + EPS)
            || bound("exclusiveMinimum").is_some_and(|m| n <= m)
            || bound("exclusiveMaximum").is_some_and(|m| n >= m);
        if bad {
            self.fail(path, format!("{n} is outside the numeric bounds of {ptr}"));
        }
    }

    fn check_array(&mut self, items: &[Value], schema: &'s Value, ptr: &str, path: &[Seg]) {
        let len = items.len() as u64;
        if schema.get("minItems").and_then(Value::as_u64).is_some_and(|m| len < m)
            || schema.get("maxItems").and_then(Value::as_u64).is_some_and(|m| len > m)
        {
            self.fail(path, format!("array length {len} outside bounds ({ptr})"));
        }
        let prefix = schema.get("prefixItems").and_then(Value::as_array);
        let rest = schema.get("items");
        for (idx, item) in items.iter().enumerate() {
            let mut child = path.to_vec();
            child.push(Seg::Index(idx));
            if let Some(sub) = prefix.and_then(|p| p.get(idx)) {
                self.check(item, sub, &format!("{ptr}/prefixItems/{idx}"), &child);
            } else if let Some(sub) = rest {
                self.check(item, sub, &format!("{ptr}/items"), &child);
            }
        }
    }

    fn check_object(
        &mut self,
        map: &serde_json::Map<String, Value>,
        schema: &'s Value,
        ptr: &str,
        path: &[Seg],
    ) {
        let props = schema.get("properties").and_then(Value::as_object);
        let required: BTreeSet<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|r| r.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        for key in &required {
            if map.get(*key).is_none_or(Value::is_null) {
                self.fail(path, format!("missing required key `{key}` ({ptr})"));
            }
        }
        if props.is_some() {
            self.seen.entry(ptr.to_string()).or_default();
        }
        let additional = schema.get("additionalProperties");
        for (key, value) in map {
            let mut child = path.to_vec();
            child.push(Seg::Key(key.clone()));
            if let Some(sub) = props.and_then(|p| p.get(key)) {
                let sub_ptr = format!("{ptr}/properties/{key}");
                self.seen.entry(ptr.to_string()).or_default().insert(key.clone());
                self.sites.push(KeySite {
                    parent: path.to_vec(),
                    key: key.clone(),
                    required: required.contains(key.as_str()),
                    schema_ptr: ptr.to_string(),
                });
                let unset = value.is_null()
                    || value.as_array().is_some_and(Vec::is_empty)
                    || value.as_object().is_some_and(serde_json::Map::is_empty);
                if unset && self.require_populated && !self.open_sections.contains(&sub_ptr.as_str()) {
                    self.fail(
                        &child,
                        "the fully-populated fixture leaves this field unset; set it so the keys \
                         below it are compared against the schema",
                    );
                }
                if !value.is_null() {
                    self.check(value, sub, &sub_ptr, &child);
                }
            } else {
                match additional {
                    Some(Value::Bool(false)) => self.fail(
                        &child,
                        format!("the struct accepts key `{key}` but the schema does not declare it ({ptr})"),
                    ),
                    Some(sub @ Value::Object(_)) if !value.is_null() => {
                        self.check(value, sub, &format!("{ptr}/additionalProperties"), &child);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Schema properties and `$defs` the instance never reached (fixture mode only).
    fn stale_declarations(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (ptr, seen) in &self.seen {
            let declared = self
                .root
                .pointer(&ptr[1..])
                .and_then(|s| s.get("properties"))
                .and_then(Value::as_object);
            for key in declared.into_iter().flat_map(|d| d.keys()) {
                if !seen.contains(key) {
                    out.push(format!(
                        "schema declares `{key}` at {ptr} but the struct never writes it \
                         (stale property, or a `skip_serializing` field)"
                    ));
                }
            }
        }
        if let Some(defs) = self.root.get("$defs").and_then(Value::as_object) {
            for def in defs.keys().filter(|d| !self.visited_defs.contains(*d)) {
                out.push(format!("schema `$defs/{def}` is never reached from a struct field"));
            }
        }
        out
    }
}

fn type_matches(value: &Value, ty: &str) -> bool {
    match ty {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "number" => value.is_number(),
        // Strict on purpose: a float-typed struct field must not sit behind an `integer` schema.
        "integer" => value.is_i64() || value.is_u64(),
        _ => false,
    }
}

fn json_eq(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-9,
        _ => a == b,
    }
}

/// The object that holds `site.key` inside `doc`.
fn holder<'d>(doc: &'d mut Value, site: &KeySite) -> &'d mut serde_json::Map<String, Value> {
    let mut cursor = doc;
    for seg in &site.parent {
        cursor = match seg {
            Seg::Key(k) => &mut cursor[k.as_str()],
            Seg::Index(i) => &mut cursor[*i],
        };
    }
    cursor.as_object_mut().expect("key site parent is an object")
}

fn contains_object(value: &Value) -> bool {
    match value {
        Value::Object(_) => true,
        Value::Array(items) => items.iter().any(contains_object),
        _ => false,
    }
}

fn is_required_exempt(site: &KeySite) -> bool {
    REQUIRED_EXEMPT
        .iter()
        .any(|(ptr, key)| *ptr == site.schema_ptr && (*key == "*" || *key == site.key))
}

/// Parity checks 1-4 for one schema against the struct `T`, using a fully-populated instance.
fn assert_struct_parity<T: Serialize + DeserializeOwned>(
    schema_name: &str,
    full: &T,
    open_sections: &[&str],
) {
    let schema = load_schema(schema_name);
    let doc = serde_json::to_value(full).expect("serialise fixture");
    let mut walk = Walk::new(&schema, true, open_sections);
    walk.check(&doc, &schema, "#", &[]);
    let mut problems = std::mem::take(&mut walk.errors);
    problems.extend(walk.stale_declarations());

    let mut reported = BTreeSet::new();
    for site in walk.sites.iter().filter(|s| !is_required_exempt(s)) {
        let mut pruned = doc.clone();
        holder(&mut pruned, site).remove(&site.key);
        let serde_requires = serde_json::from_value::<T>(pruned).is_err();
        if serde_requires != site.required && reported.insert((&site.schema_ptr, &site.key)) {
            problems.push(format!(
                "`{}` at {}: schema says {}, but the struct {} a document without it",
                site.key,
                site.schema_ptr,
                if site.required { "required" } else { "optional" },
                if serde_requires { "rejects" } else { "accepts" },
            ));
        }
    }

    // Defaults: drop every optional scalar / scalar list (keeping nested tables so their own
    // defaults are exercised too), let serde fill the defaults in, and re-validate.
    let mut minimal = doc.clone();
    for site in walk.sites.iter().filter(|s| !s.required && !is_required_exempt(s)) {
        let table = holder(&mut minimal, site);
        if table.get(&site.key).is_some_and(|v| !contains_object(v)) {
            table.remove(&site.key);
        }
    }
    match serde_json::from_value::<T>(minimal) {
        Ok(defaulted) => {
            let written = serde_json::to_value(&defaulted).expect("serialise defaults");
            let mut defaults_walk = Walk::new(&schema, false, &[]);
            defaults_walk.check(&written, &schema, "#", &[]);
            problems.extend(
                defaults_walk
                    .errors
                    .into_iter()
                    .map(|e| format!("the struct's own default is rejected by the schema: {e}")),
            );
        }
        Err(e) => problems.push(format!("struct rejects the defaults-only document: {e}")),
    }

    assert!(
        problems.is_empty(),
        "schemas/{schema_name} has drifted from its serde struct:\n  {}",
        problems.join("\n  ")
    );
}

fn collect_named(dir: &Path, file_name: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target") {
                collect_named(&path, file_name, out);
            }
        } else if path.file_name().is_some_and(|n| n == file_name) {
            out.push(path);
        }
    }
}

/// Check 4: every real `file_name` under `templates/` and `showcase/` validates as authored and
/// after a round-trip through `T`.
fn assert_samples_validate<T: Serialize + DeserializeOwned>(schema_name: &str, file_name: &str) {
    let schema = load_schema(schema_name);
    let mut files = Vec::new();
    for top in ["templates", "showcase"] {
        collect_named(&repo_root().join(top), file_name, &mut files);
    }
    files.sort();
    assert!(!files.is_empty(), "no sample `{file_name}` found under templates/ or showcase/");

    let mut problems = Vec::new();
    for file in &files {
        let text = fs::read_to_string(file).expect("read sample");
        let shown = file.strip_prefix(repo_root()).unwrap_or(file).display().to_string();
        let authored: Value = toml::from_str(&text).unwrap_or_else(|e| panic!("{shown}: {e}"));
        let parsed: T = toml::from_str(&text)
            .unwrap_or_else(|e| panic!("{shown} no longer parses into its struct: {e}"));
        let written = serde_json::to_value(&parsed).expect("serialise sample");
        for (label, doc) in [("as authored", &authored), ("as the code writes it", &written)] {
            let mut walk = Walk::new(&schema, false, &[]);
            walk.check(doc, &schema, "#", &[]);
            problems.extend(walk.errors.into_iter().map(|e| format!("{shown} ({label}): {e}")));
        }
    }
    assert!(
        problems.is_empty(),
        "schemas/{schema_name} rejects real sample files:\n  {}",
        problems.join("\n  ")
    );
}

fn full_body_profile() -> BodyProfileSpec {
    backlot_stage::parse_body_profile_toml(include_str!("fixtures/schema_parity/body_profile.toml"))
        .expect("body_profile fixture parses")
}

#[test]
fn every_schema_file_is_valid_json() {
    let dir = repo_root().join("schemas");
    let mut count = 0;
    for entry in fs::read_dir(&dir).expect("read schemas/").flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "json") {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let schema = load_schema(&name);
            assert!(schema.get("$schema").is_some(), "{name} has no $schema");
            count += 1;
        }
    }
    assert!(count >= 5, "expected the five Backlot schemas, found {count}");
}

#[test]
fn manifest_schema_matches_pack_manifest_struct() {
    let mut manifest =
        backlot_stage::parse_manifest_toml(include_str!("fixtures/schema_parity/manifest.toml"))
            .expect("manifest fixture parses");
    // The schema fixture must populate mutually exclusive IK fields. Validate the
    // reach on its own, then include the table only for the serialization checks.
    let pair = include_str!("../src/scaffold/pair.toml").replace("$id", "fixture.reach");
    let reach = include_str!("../../../tools/dev/paired-reach/paired-hands.toml");
    let mut paired = backlot_stage::parse_manifest_toml(&format!("{pair}\n{reach}"))
        .expect("paired reach fixture parses");
    manifest.scenes[0].nodes[0].paired_hands = paired.scenes[0].nodes[0].paired_hands.take();
    manifest.body_profiles.push(full_body_profile());
    assert_struct_parity("manifest.schema.json", &manifest, MANIFEST_OPEN_SECTIONS);
}

#[test]
fn body_profile_schema_matches_body_profile_struct() {
    assert_struct_parity("body_profile.schema.json", &full_body_profile(), &[]);
}

#[test]
fn plugin_schema_matches_plugin_manifest_struct() {
    let plugin: PluginManifest = toml::from_str(PLUGIN_FIXTURE).expect("plugin fixture parses");
    assert_struct_parity("plugin.schema.json", &plugin, &[]);
}

#[test]
fn menu_schema_matches_menu_manifest_struct() {
    let menu: MenuManifest = toml::from_str(MENU_FIXTURE).expect("menu fixture parses");
    assert_struct_parity("menu.schema.json", &menu, &[]);
}

#[test]
fn sample_manifests_validate_against_manifest_schema() {
    assert_samples_validate::<PackManifest>("manifest.schema.json", "manifest.toml");
}

#[test]
fn sample_body_profiles_validate_against_body_profile_schema() {
    assert_samples_validate::<BodyProfileSpec>("body_profile.schema.json", "body_profile.toml");
}

#[test]
fn sample_plugin_manifests_validate_against_plugin_schema() {
    assert_samples_validate::<PluginManifest>("plugin.schema.json", "plugin.toml");
}

#[test]
fn sample_menu_manifests_validate_against_menu_schema() {
    assert_samples_validate::<MenuManifest>("menu.schema.json", "menu.toml");
}

#[test]
fn rig_calibration_fixture_validates_against_its_schema() {
    let schema = load_schema("rig_calibration.schema.json");
    let path = repo_root().join("schemas/fixtures/rdr2_human_calibration.json");
    let doc: Value = serde_json::from_str(&fs::read_to_string(&path).expect("read fixture"))
        .expect("fixture is valid JSON");
    let mut walk = Walk::new(&schema, false, &[]);
    walk.check(&doc, &schema, "#", &[]);
    assert!(
        walk.errors.is_empty(),
        "schemas/fixtures/rdr2_human_calibration.json does not validate:\n  {}",
        walk.errors.join("\n  ")
    );
}
