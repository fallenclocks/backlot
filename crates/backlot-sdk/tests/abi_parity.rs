//! Keeps the three statements of the C-ABI in step: the Rust contract
//! (`backlot-plugin-abi`), the C header (`include/plugin_sdk.h`) and the bridge's
//! capability table (`backlot_bridge::Capability`).

use std::{fs, path::PathBuf};

use backlot_bridge::Capability;
use backlot_sdk::{HostApiVTable, SdkStatus, ABI_MAJOR, ABI_MINOR};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    fs::read_to_string(workspace_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// The integer a `#define NAME <int>[u]` line gives `name`.
fn header_define(header: &str, name: &str) -> u32 {
    let prefix = format!("#define {name} ");
    let line = header
        .lines()
        .find(|line| line.starts_with(&prefix))
        .unwrap_or_else(|| panic!("include/plugin_sdk.h has no `#define {name}`"));
    let digits: String = line[prefix.len()..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits
        .parse()
        .unwrap_or_else(|_| panic!("`#define {name}` is not an integer: {line}"))
}

/// The integer an `NAME = <int>` enumerator gives `name`.
fn header_enumerator(header: &str, name: &str) -> u32 {
    let prefix = format!("{name} = ");
    let line = header
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with(&prefix))
        .unwrap_or_else(|| panic!("include/plugin_sdk.h has no enumerator `{name}`"));
    let digits: String = line[prefix.len()..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits
        .parse()
        .unwrap_or_else(|_| panic!("enumerator `{name}` is not an integer: {line}"))
}

/// Names of the function pointers declared in `GtaHostApiVTable`, in declaration order.
fn header_vtable_functions(header: &str) -> Vec<String> {
    let start = header
        .find("typedef struct GtaHostApiVTable {")
        .expect("GtaHostApiVTable in header");
    let body = &header[start..];
    let end = body
        .find("} GtaHostApiVTable;")
        .expect("end of GtaHostApiVTable");
    let mut names = Vec::new();
    let mut rest = &body[..end];
    while let Some(pos) = rest.find("(*") {
        let after = &rest[pos + 2..];
        let name: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if after[name.len()..].starts_with(")(") {
            names.push(name);
        }
        rest = after;
    }
    names
}

#[test]
fn capability_ids_and_names_match_between_abi_bridge_and_header() {
    let header = read("include/plugin_sdk.h");
    let table = backlot_plugin_abi::CAPABILITY_TABLE;
    assert_eq!(table.len(), Capability::ALL.len());
    for (&(abi_id, abi_name), cap) in table.iter().zip(Capability::ALL) {
        assert_eq!(abi_id, cap.id(), "id of `{abi_name}`");
        assert_eq!(abi_name, cap.name(), "name of capability {abi_id}");
        assert_eq!(Capability::from_id(abi_id), Some(cap));
        assert_eq!(Capability::from_name(abi_name), Some(cap));

        let define = format!("GTA_CAPABILITY_{}", abi_name.to_ascii_uppercase());
        assert_eq!(header_define(&header, &define), abi_id, "{define}");
        assert!(
            header.contains(&format!("\"{abi_name}\"")),
            "include/plugin_sdk.h does not name capability `{abi_name}`"
        );
    }
}

#[test]
#[cfg(target_pointer_width = "64")]
fn header_matches_the_rust_contract() {
    let header = read("include/plugin_sdk.h");
    assert_eq!(
        header_define(&header, "GTA_SCENE_ABI_MAJOR"),
        u32::from(ABI_MAJOR)
    );
    assert_eq!(
        header_define(&header, "GTA_SCENE_ABI_MINOR"),
        u32::from(ABI_MINOR)
    );
    assert_eq!(
        header_enumerator(&header, "GTA_SDK_BUSY"),
        SdkStatus::Busy as u32
    );
    assert_eq!(
        header_enumerator(&header, "GTA_SDK_UNSUPPORTED"),
        SdkStatus::Unsupported as u32
    );

    // Header: 16 bytes (two u16, one u32, one pointer), then one pointer per function.
    let rust_fn_count = (std::mem::size_of::<HostApiVTable>() - 16) / 8;
    let functions = header_vtable_functions(&header);
    assert_eq!(
        functions.len(),
        rust_fn_count,
        "GtaHostApiVTable and HostApiVTable declare a different number of functions"
    );
    assert_eq!(rust_fn_count, 39, "the documented vtable function count");
    // v0.11 appended query_capability; v0.12 appended the 3 companion body/micro-solve hooks.
    assert_eq!(
        &functions[functions.len() - 5..],
        [
            "remove_xpbd_tether",
            "query_capability",
            "upsert_appearance_surface",
            "clear_appearance_surface",
            "register_micro_solve_hooks",
        ]
    );
}

#[test]
fn docs_state_the_current_abi_version_and_every_capability_name() {
    let version = format!("v{ABI_MAJOR}.{ABI_MINOR}");
    for rel in [
        "README.md",
        "docs/src/content/docs/plugins/plugin-sdk-guide.mdx",
        "docs/llms.txt",
        "docs/llms-full.txt",
        "include/README.md",
    ] {
        assert!(read(rel).contains(&version), "{rel} does not state {version}");
    }
    let guide = read("docs/src/content/docs/plugins/plugin-sdk-guide.mdx");
    assert!(guide.contains("39 Functions"));
    for cap in Capability::ALL {
        for rel in [
            "docs/src/content/docs/plugins/plugin-sdk-guide.mdx",
            "docs/llms-full.txt",
        ] {
            assert!(
                read(rel).contains(cap.name()),
                "{rel} does not document capability `{}`",
                cap.name()
            );
        }
    }
    assert!(guide.contains("GTA_SDK_UNSUPPORTED"));

    let metrics = read("docs/src/data/metrics.json");
    assert!(
        metrics.contains(&format!("\"abiMinor\": {ABI_MINOR}")),
        "docs/src/data/metrics.json abiMinor drifted from {ABI_MINOR}"
    );
    assert!(
        metrics.contains("\"vtableFunctions\": 39"),
        "docs/src/data/metrics.json vtableFunctions drifted"
    );
}
