//! Pins the workspace crate layering.
//!
//! Reads the workspace `Cargo.toml` files directly (no `cargo metadata` subprocess) and checks
//! them against the tier table below. A crate may depend only on crates in strictly lower tiers,
//! so the graph stays acyclic and crates within one tier stay independent of each other.
//!
//! Dependency kinds:
//! - `[dependencies]` and `[build-dependencies]` (including `[target.*]` variants, optional or
//!   not) define a crate's tier: it sits exactly one tier above its highest internal dependency.
//! - `[dev-dependencies]` do not move a crate between tiers, but are held to the same
//!   "strictly lower tier" rule. Cargo would tolerate an upward dev-dependency; this test does
//!   not, so a test that needs a higher-tier crate belongs in that higher-tier crate.
//!
//! If this test fails because the graph legitimately changed, update `TIERS` in the same change
//! so the new layering is reviewed rather than discovered.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use toml::{Table, Value};

/// Tier 0 has no internal dependencies; each later tier builds only on the tiers before it.
const TIERS: &[&[&str]] = &[
    // T0: leaf crates.
    &[
        "backlot-plugin-abi",
        "backlot-menu",
        "backlot-bridge",
        "backlot-scan",
        "backlot-loader",
    ],
    // T1: built only on leaf crates.
    &["backlot-vfs", "backlot-audio", "backlot-sdk", "backlot-menu-asi"],
    // T2: native hooks and the stage framework. Siblings: neither may depend on the other.
    &["backlot-native", "backlot-stage"],
    // T3
    &["backlot-cast", "backlot-asi"],
    // T4
    &["backlot-runtime"],
    // T5: entrypoints.
    &["backlot-core", "backlot-cli"],
];

/// Crates whose external dependency set is itself part of the contract (AGENTS.md section 4).
const EXTERNAL_DEP_ALLOWLIST: &[(&str, &[&str])] = &[
    ("backlot-plugin-abi", &[]),
    ("backlot-menu", &["serde"]),
];

#[derive(Debug, Default)]
struct CrateDeps {
    /// Normal + build dependencies on workspace crates.
    internal: BTreeSet<String>,
    /// Dev-dependencies on workspace crates.
    internal_dev: BTreeSet<String>,
    /// Normal + build dependencies on anything else.
    external: BTreeSet<String>,
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_toml(path: &Path) -> Table {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    text.parse::<Table>()
        .unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

/// The package a dependency entry resolves to: its key, unless it (or the `[workspace.dependencies]`
/// entry it inherits from) renames it with `package = "..."`.
fn dependency_package(key: &str, spec: &Value, workspace_deps: Option<&Table>) -> String {
    let renamed = |v: &Value| v.get("package").and_then(Value::as_str).map(str::to_owned);
    renamed(spec)
        .or_else(|| {
            let inherits = spec.get("workspace").and_then(Value::as_bool).unwrap_or(false);
            inherits
                .then(|| workspace_deps.and_then(|w| w.get(key)).and_then(renamed))
                .flatten()
        })
        .unwrap_or_else(|| key.to_owned())
}

/// Every `<kind>` table of a manifest: the top-level one plus each `[target.<cfg>.<kind>]`.
fn dependency_tables<'m>(manifest: &'m Table, kind: &str) -> Vec<&'m Table> {
    let mut out: Vec<&Table> = manifest.get(kind).and_then(Value::as_table).into_iter().collect();
    if let Some(targets) = manifest.get("target").and_then(Value::as_table) {
        out.extend(
            targets
                .values()
                .filter_map(|t| t.get(kind).and_then(Value::as_table)),
        );
    }
    out
}

/// Workspace members by package name, with their dependencies split into internal/external.
fn load_workspace() -> BTreeMap<String, CrateDeps> {
    let root = workspace_root();
    let root_manifest = read_toml(&root.join("Cargo.toml"));
    let workspace = root_manifest["workspace"].as_table().expect("[workspace] table");
    let workspace_deps = workspace.get("dependencies").and_then(Value::as_table);

    let mut manifests = BTreeMap::new();
    for member in workspace["members"].as_array().expect("workspace.members") {
        let member = member.as_str().expect("member path is a string");
        assert!(
            !member.contains('*'),
            "workspace member `{member}` is a glob; teach workspace_layers.rs to expand it"
        );
        let manifest = read_toml(&root.join(member).join("Cargo.toml"));
        let name = manifest["package"]["name"].as_str().expect("package.name").to_owned();
        assert!(
            manifests.insert(name.clone(), manifest).is_none(),
            "duplicate workspace package `{name}`"
        );
    }

    let names: BTreeSet<String> = manifests.keys().cloned().collect();
    let mut out = BTreeMap::new();
    for (name, manifest) in &manifests {
        let mut deps = CrateDeps::default();
        for kind in ["dependencies", "build-dependencies", "dev-dependencies"] {
            for table in dependency_tables(manifest, kind) {
                for (key, spec) in table {
                    let package = dependency_package(key, spec, workspace_deps);
                    let internal = names.contains(&package);
                    match (kind, internal) {
                        ("dev-dependencies", true) => deps.internal_dev.insert(package),
                        ("dev-dependencies", false) => false,
                        (_, true) => deps.internal.insert(package),
                        (_, false) => deps.external.insert(package),
                    };
                }
            }
        }
        out.insert(name.clone(), deps);
    }
    out
}

fn tier_of(name: &str) -> Option<usize> {
    TIERS.iter().position(|tier| tier.contains(&name))
}

#[test]
fn tier_table_lists_every_workspace_crate_exactly_once() {
    let workspace = load_workspace();
    let mut problems = Vec::new();
    for name in workspace.keys() {
        let hits = TIERS.iter().flat_map(|t| t.iter()).filter(|n| *n == name).count();
        if hits != 1 {
            problems.push(format!("workspace crate `{name}` appears {hits} times in TIERS (expected 1)"));
        }
    }
    for listed in TIERS.iter().flat_map(|t| t.iter()) {
        if !workspace.contains_key(*listed) {
            problems.push(format!("TIERS lists `{listed}`, which is not a workspace member"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn crates_depend_only_on_strictly_lower_tiers() {
    let workspace = load_workspace();
    let mut problems = Vec::new();
    for (name, deps) in &workspace {
        let Some(tier) = tier_of(name) else { continue };
        let kinds = [("depends on", &deps.internal), ("dev-depends on", &deps.internal_dev)];
        for (verb, set) in kinds {
            for dep in set {
                match tier_of(dep) {
                    Some(dep_tier) if dep_tier < tier => {}
                    Some(dep_tier) => problems.push(format!(
                        "`{name}` (T{tier}) {verb} `{dep}` (T{dep_tier}); only lower tiers are allowed"
                    )),
                    None => problems.push(format!("`{name}` {verb} `{dep}`, which has no tier")),
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// The table is the real graph, not merely one valid ordering of it: each crate sits exactly one
/// tier above its highest normal/build dependency (tier 0 when it has none).
#[test]
fn tier_table_matches_dependency_depth() {
    let workspace = load_workspace();
    let mut problems = Vec::new();
    for (name, deps) in &workspace {
        let Some(tier) = tier_of(name) else { continue };
        let expected = deps
            .internal
            .iter()
            .filter_map(|d| tier_of(d))
            .max()
            .map_or(0, |highest| highest + 1);
        if tier != expected {
            problems.push(format!(
                "`{name}` is listed in T{tier} but its dependencies {:?} place it in T{expected}",
                deps.internal
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn native_and_stage_do_not_depend_on_each_other() {
    let workspace = load_workspace();
    for (a, b) in [("backlot-native", "backlot-stage"), ("backlot-stage", "backlot-native")] {
        let deps = &workspace[a];
        assert!(
            !deps.internal.contains(b) && !deps.internal_dev.contains(b),
            "`{a}` must not depend on `{b}` (not even as a dev-dependency): they are sibling \
             layers that meet only in backlot-runtime"
        );
    }
}

#[test]
fn isolated_crates_keep_their_external_dependency_contract() {
    let workspace = load_workspace();
    for (name, allowed) in EXTERNAL_DEP_ALLOWLIST {
        let deps = &workspace[*name];
        let allowed: BTreeSet<String> = allowed.iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(
            deps.external, allowed,
            "`{name}` external dependencies changed; AGENTS.md section 4 pins them"
        );
        assert!(deps.internal.is_empty(), "`{name}` must not depend on workspace crates");
    }
}
