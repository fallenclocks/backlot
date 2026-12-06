//! Source lint: every `extern "system"` / `extern "C"` function *definition* that the game or
//! Windows can call into must contain a panic boundary.
//!
//! A hook entry, window procedure or thread entry is called by foreign code. Rust must never
//! unwind into that caller, and a hook entry must also do nothing unless the safety gate is
//! confirmed. Both rules are carried by `safety_gate::hook_entry_guard`; entries that must run
//! with the gate closed (cleanup of Backlot's own state) use a bare `catch_unwind` instead.
//!
//! This test reads the crate sources and fails when a definition has neither marker in its
//! body and is not named in [`ALLOWLIST`]. It is a text scan, not a parser: it blanks comments
//! and string literals, drops `#[cfg(test)] mod` blocks, and matches braces.

use std::fs;
use std::path::{Path, PathBuf};

/// A body containing either of these is accepted.
const GUARD_MARKERS: [&str; 2] = ["hook_entry_guard(", "catch_unwind("];

/// Source roots scanned, relative to the workspace `crates/` directory.
const SCANNED_ROOTS: [&str; 3] = ["backlot-native/src", "backlot-asi/src", "backlot-runtime/src"];

#[derive(Debug)]
struct Allowed {
    /// Path relative to `crates/`, forward slashes.
    file: &'static str,
    name: &'static str,
    /// Why this definition needs neither a gate check nor a panic boundary.
    reason: &'static str,
}

/// Definitions that are deliberately unguarded. Keep each reason to one line and re-check the
/// function body before adding to this list: the default answer is "wrap it in
/// `hook_entry_guard`".
const ALLOWLIST: &[Allowed] = &[
    Allowed {
        file: "backlot-native/src/dx12_overlay.rs",
        name: "dummy_wnd_proc",
        reason: "probe-window WndProc: a single DefWindowProcA call, no Rust code that can panic",
    },
    Allowed {
        file: "backlot-native/src/frame_capture.rs",
        name: "enum_proc_window",
        reason: "EnumWindows callback run synchronously inside our own capture call: integer \
                 compares and three Win32 calls, no allocation, indexing or unwrap",
    },
    Allowed {
        file: "backlot-asi/src/win32_entry.rs",
        name: "DllMain",
        reason: "loader entry, not a hook: atomics plus Win32 calls only; real work runs on \
                 backlot_bootstrap_thread, which has its own catch_unwind",
    },
    Allowed {
        file: "backlot-runtime/src/diagnostics.rs",
        name: "veh_handler",
        reason: "crash-path VEH, not a hook: runs only for fatal hardware exceptions and always \
                 continues the search. It DOES allocate (format!, Vec, PathBuf) and has no \
                 catch_unwind today; tolerated only because the process is already dying",
    },
];

/// Entries that must be found and must be guarded. Protects against the scanner silently
/// matching nothing after a refactor.
const MUST_BE_GUARDED: &[(&str, &str)] = &[
    ("backlot-native/src/cr_skeleton_hook.rs", "cr_skeleton_update_detour_entry"),
    ("backlot-native/src/cr_skeleton_hook.rs", "cr_frame_fast_pose_detour_entry"),
    ("backlot-native/src/cr_skeleton_hook.rs", "crmt_node_expressions_task_detour_entry"),
    ("backlot-native/src/cr_skeleton_hook.rs", "crmt_node_expression_task_detour_entry"),
    ("backlot-native/src/direct_fiber.rs", "direct_fiber_detour_entry"),
    ("backlot-native/src/dx12_overlay.rs", "hooked_wnd_proc"),
    ("backlot-native/src/dx12_overlay.rs", "hooked_execute_command_lists"),
    ("backlot-native/src/dx12_overlay.rs", "hooked_present"),
    ("backlot-native/src/dx12_overlay.rs", "hooked_resize_buffers"),
    ("backlot-native/src/vulkan_overlay.rs", "hooked_vk_create_swapchain"),
    ("backlot-native/src/vulkan_overlay.rs", "hooked_vk_destroy_swapchain"),
    ("backlot-native/src/vulkan_overlay.rs", "hooked_vk_queue_present"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExternFnDef {
    name: String,
    line: usize,
    guarded: bool,
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_scanned_abi(abi: &str) -> bool {
    matches!(abi, "system" | "C" | "system-unwind" | "C-unwind")
}

fn blank(out: &mut [char], from: usize, to: usize) {
    let to = to.min(out.len());
    for c in out.iter_mut().take(to).skip(from) {
        if *c != '\n' {
            *c = ' ';
        }
    }
}

/// Returns the source as chars with comments and literal contents replaced by spaces. Newlines
/// are kept so positions still map to line numbers. ABI strings (`"system"`, `"C"`) survive
/// because the definition matcher needs them.
fn sanitize(src: &str) -> Vec<char> {
    let s: Vec<char> = src.chars().collect();
    let mut out = s.clone();
    let n = s.len();
    let mut i = 0;
    while i < n {
        let c = s[i];
        if c == '/' && i + 1 < n && s[i + 1] == '/' {
            let mut j = i;
            while j < n && s[j] != '\n' {
                j += 1;
            }
            blank(&mut out, i, j);
            i = j;
            continue;
        }
        if c == '/' && i + 1 < n && s[i + 1] == '*' {
            let mut depth = 1usize;
            let mut j = i + 2;
            while j < n && depth > 0 {
                if s[j] == '/' && j + 1 < n && s[j + 1] == '*' {
                    depth += 1;
                    j += 2;
                } else if s[j] == '*' && j + 1 < n && s[j + 1] == '/' {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            blank(&mut out, i, j);
            i = j;
            continue;
        }
        if c == 'r' {
            // Raw string `r"…"`, `r#"…"#`, `br"…"`, `cr"…"`. `r` must start a token (or follow
            // a lone `b` / `c` prefix).
            let starts_token = i == 0
                || !is_ident_char(s[i - 1])
                || (matches!(s[i - 1], 'b' | 'c') && (i < 2 || !is_ident_char(s[i - 2])));
            if starts_token {
                let mut j = i + 1;
                let mut hashes = 0usize;
                while j < n && s[j] == '#' {
                    hashes += 1;
                    j += 1;
                }
                if j < n && s[j] == '"' {
                    let start = j + 1;
                    let mut k = start;
                    while k < n {
                        if s[k] == '"' && k + hashes < n && (1..=hashes).all(|h| s[k + h] == '#') {
                            break;
                        }
                        k += 1;
                    }
                    blank(&mut out, start, k);
                    i = (k + 1 + hashes).min(n);
                    continue;
                }
            }
        }
        if c == '"' {
            let start = i + 1;
            let mut k = start;
            while k < n && s[k] != '"' {
                if s[k] == '\\' {
                    k += 1;
                }
                k += 1;
            }
            let k = k.min(n);
            let content: String = s[start..k].iter().collect();
            if !is_scanned_abi(&content) {
                blank(&mut out, start, k);
            }
            i = k + 1;
            continue;
        }
        if c == '\'' {
            if i + 1 < n && s[i + 1] == '\\' {
                // Escaped char literal: skip the escaped char, then run to the closing quote.
                let mut k = i + 3;
                while k < n && s[k] != '\'' {
                    k += 1;
                }
                blank(&mut out, i + 1, k);
                i = k + 1;
                continue;
            }
            if i + 2 < n && s[i + 2] == '\'' {
                blank(&mut out, i + 1, i + 2);
                i += 3;
                continue;
            }
            // Otherwise a lifetime: nothing to blank.
        }
        i += 1;
    }
    out
}

fn skip_ws(text: &[char], mut i: usize) -> usize {
    while i < text.len() && text[i].is_whitespace() {
        i += 1;
    }
    i
}

fn starts_with_at(text: &[char], i: usize, pat: &str) -> bool {
    (i..).zip(pat.chars()).all(|(k, p)| text.get(k) == Some(&p))
}

/// `true` when `pat` occurs at `i` as a whole word.
fn word_at(text: &[char], i: usize, pat: &str) -> bool {
    let len = pat.chars().count();
    starts_with_at(text, i, pat)
        && (i == 0 || !is_ident_char(text[i - 1]))
        && (i + len >= text.len() || !is_ident_char(text[i + len]))
}

fn read_ident(text: &[char], i: usize) -> (String, usize) {
    let mut k = i;
    while k < text.len() && is_ident_char(text[k]) {
        k += 1;
    }
    (text[i..k].iter().collect(), k)
}

/// Index one past the delimiter that closes the one opened at `open`.
fn matching_close(text: &[char], open: usize, open_c: char, close_c: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < text.len() {
        if text[i] == open_c {
            depth += 1;
        } else if text[i] == close_c {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

/// Blanks every `#[cfg(test)] mod name { … }` block in sanitized text.
fn blank_cfg_test_modules(text: &mut [char]) {
    let mut i = 0;
    while i < text.len() {
        if !starts_with_at(text, i, "#[cfg(") {
            i += 1;
            continue;
        }
        let attr_start = i;
        let Some(attr_end) = matching_close(text, i + 1, '[', ']') else {
            return;
        };
        let attr: String = text[attr_start..attr_end].iter().collect();
        let tokens: Vec<&str> = attr
            .split(|c: char| !is_ident_char(c))
            .filter(|t| !t.is_empty())
            .collect();
        let is_test_cfg =
            tokens.contains(&"test") && !tokens.contains(&"not") && !tokens.contains(&"any");
        i = attr_end;
        if !is_test_cfg {
            continue;
        }
        // Skip further attributes and visibility, then require `mod name {`.
        let mut k = skip_ws(text, attr_end);
        while starts_with_at(text, k, "#[") {
            match matching_close(text, k + 1, '[', ']') {
                Some(end) => k = skip_ws(text, end),
                None => return,
            }
        }
        if word_at(text, k, "pub") {
            k = skip_ws(text, k + 3);
            if k < text.len() && text[k] == '(' {
                match matching_close(text, k, '(', ')') {
                    Some(end) => k = skip_ws(text, end),
                    None => return,
                }
            }
        }
        if !word_at(text, k, "mod") {
            continue;
        }
        let (_, after_name) = read_ident(text, skip_ws(text, k + 3));
        let brace = skip_ws(text, after_name);
        if brace >= text.len() || text[brace] != '{' {
            continue;
        }
        let Some(end) = matching_close(text, brace, '{', '}') else {
            return;
        };
        blank(text, attr_start, end);
        i = end;
    }
}

/// Finds every `extern "system" fn name(…) { … }` / `extern "C" fn name(…) { … }` definition in
/// sanitized text. Function-pointer types (no name) and bodiless declarations are skipped.
fn find_extern_fn_defs(text: &[char]) -> Vec<ExternFnDef> {
    let mut defs = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if !word_at(text, i, "extern") {
            i += 1;
            continue;
        }
        let mut k = skip_ws(text, i + "extern".len());
        i += 1;
        if k >= text.len() || text[k] != '"' {
            continue;
        }
        let abi_start = k + 1;
        let mut abi_end = abi_start;
        while abi_end < text.len() && text[abi_end] != '"' {
            abi_end += 1;
        }
        let abi: String = text[abi_start..abi_end.min(text.len())].iter().collect();
        if !is_scanned_abi(&abi) {
            continue;
        }
        k = skip_ws(text, abi_end + 1);
        if !word_at(text, k, "fn") {
            continue; // `extern "C" { … }` block
        }
        k = skip_ws(text, k + 2);
        let (name, after_name) = read_ident(text, k);
        if name.is_empty() {
            continue; // fn-pointer type: `extern "system" fn(…)`
        }
        let name_pos = k;
        k = skip_ws(text, after_name);
        if k < text.len() && text[k] == '<' {
            // Generic parameters; a `>` that is part of `->` does not close them.
            let mut depth = 0usize;
            while k < text.len() {
                if text[k] == '<' {
                    depth += 1;
                } else if text[k] == '>' && text[k - 1] != '-' {
                    depth -= 1;
                    if depth == 0 {
                        k += 1;
                        break;
                    }
                }
                k += 1;
            }
            k = skip_ws(text, k);
        }
        if k >= text.len() || text[k] != '(' {
            continue;
        }
        let Some(after_params) = matching_close(text, k, '(', ')') else {
            continue;
        };
        // Return type / where clause: run to the first `{` or `;` outside brackets.
        let mut depth = 0usize;
        let mut j = after_params;
        let mut body_open = None;
        while j < text.len() {
            match text[j] {
                '(' | '[' => depth += 1,
                ')' | ']' => depth = depth.saturating_sub(1),
                '{' if depth == 0 => {
                    body_open = Some(j);
                    break;
                }
                ';' if depth == 0 => break,
                _ => {}
            }
            j += 1;
        }
        let Some(open) = body_open else {
            continue; // declaration without a body
        };
        let Some(end) = matching_close(text, open, '{', '}') else {
            continue;
        };
        let body: String = text[open..end].iter().collect();
        let line = text[..name_pos].iter().filter(|&&c| c == '\n').count() + 1;
        defs.push(ExternFnDef {
            name,
            line,
            guarded: GUARD_MARKERS.iter().any(|m| body.contains(m)),
        });
        // Continue inside the body too: nested definitions are scanned on their own.
    }
    defs
}

fn scan_source(src: &str) -> Vec<ExternFnDef> {
    let mut text = sanitize(src);
    blank_cfg_test_modules(&mut text);
    find_extern_fn_defs(&text)
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("backlot-native lives under crates/")
        .to_path_buf()
}

/// `(relative file, definition)` for every scanned definition in the real sources.
fn scan_workspace() -> Vec<(String, ExternFnDef)> {
    let crates = crates_dir();
    let mut found = Vec::new();
    for root in SCANNED_ROOTS {
        let mut files = Vec::new();
        collect_rs_files(&crates.join(root), &mut files);
        files.sort();
        for file in files {
            let src = fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", file.display()));
            let rel = file
                .strip_prefix(&crates)
                .expect("scanned file is under crates/")
                .to_string_lossy()
                .replace('\\', "/");
            for def in scan_source(&src) {
                found.push((rel.clone(), def));
            }
        }
    }
    found
}

#[test]
fn every_extern_entry_is_guarded_or_allowlisted() {
    let found = scan_workspace();

    let mut violations = Vec::new();
    for (file, def) in &found {
        let allowed = ALLOWLIST
            .iter()
            .any(|a| a.file == file && a.name == def.name);
        if !def.guarded && !allowed {
            violations.push(format!("  {file}:{} `{}`", def.line, def.name));
        }
    }
    assert!(
        violations.is_empty(),
        "extern \"system\"/\"C\" definitions with neither `hook_entry_guard(` nor `catch_unwind(` \
         in their body:\n{}\nWrap the Rust work in `crate::safety_gate::hook_entry_guard(|| …)` \
         (gate check + panic boundary). Only if the function genuinely cannot panic and is not a \
         hook entry, add it to ALLOWLIST in {} with a one-line reason.",
        violations.join("\n"),
        file!(),
    );

    // An allowlist entry must keep pointing at a real, still-unguarded definition.
    for allowed in ALLOWLIST {
        assert!(!allowed.reason.trim().is_empty(), "{} needs a reason", allowed.name);
        let hit = found
            .iter()
            .find(|(file, def)| file == allowed.file && def.name == allowed.name);
        match hit {
            None => panic!(
                "stale ALLOWLIST entry: `{}` is no longer defined in {}",
                allowed.name, allowed.file
            ),
            Some((_, def)) => assert!(
                !def.guarded,
                "`{}` in {} is guarded now; remove it from ALLOWLIST",
                allowed.name, allowed.file
            ),
        }
    }
}

#[test]
fn scanner_finds_the_known_hook_entries_and_they_are_guarded() {
    let found = scan_workspace();
    for (file, name) in MUST_BE_GUARDED {
        let hit = found
            .iter()
            .find(|(f, def)| f == file && def.name == *name)
            .unwrap_or_else(|| panic!("scanner no longer finds `{name}` in {file}"));
        assert!(hit.1.guarded, "`{name}` in {file} lost its guard");
    }
}

#[test]
fn scanner_reports_an_unguarded_definition() {
    let src = r#"
        mod win32 {
            unsafe extern "system" fn hooked_new_thing(a: *mut c_void) -> i32 {
                let orig = ORIG.load(Ordering::Acquire);
                orig(a)
            }
        }
    "#;
    assert_eq!(
        scan_source(src),
        vec![ExternFnDef {
            name: "hooked_new_thing".into(),
            line: 3,
            guarded: false,
        }]
    );
}

#[test]
fn scanner_accepts_either_guard_and_ignores_markers_in_comments_and_strings() {
    let src = r#"
        unsafe extern "C" fn gated(task: *mut c_void) -> u8 {
            let _ = crate::safety_gate::hook_entry_guard(|| work(task));
            1
        }
        pub unsafe extern "system" fn contained(
            a: u32,
            b: u32,
        ) -> i32 {
            let _ = std::panic::catch_unwind(|| cleanup(a, b));
            0
        }
        extern "C" fn only_in_comment() {
            // hook_entry_guard(|| …) would go here
            /* catch_unwind( */
        }
        extern "C" fn only_in_string() -> &'static str {
            "catch_unwind("
        }
    "#;
    let defs = scan_source(src);
    let state: Vec<(&str, bool)> = defs.iter().map(|d| (d.name.as_str(), d.guarded)).collect();
    assert_eq!(
        state,
        vec![
            ("gated", true),
            ("contained", true),
            ("only_in_comment", false),
            ("only_in_string", false),
        ]
    );
}

#[test]
fn scanner_skips_pointer_types_declarations_and_test_modules() {
    let src = r##"
        type FnPresent = unsafe extern "system" fn(*mut c_void, u32, u32) -> i32;
        struct Procs { wait: unsafe extern "C" fn(u32), }
        extern "system" {
            fn VirtualProtect(addr: *mut c_void, size: usize, new: u32, old: *mut u32) -> i32;
        }
        extern "C" {
            fn backlot_seh_try_call(thunk: unsafe extern "C" fn(*mut c_void), ctx: *mut c_void) -> i32;
        }
        trait Abi { unsafe extern "C" fn declared_only(x: u32) -> [u8; 4]; }
        fn takes_pointer(cb: unsafe extern "system" fn(isize) -> i32) { let _ = cb; }
        fn braces_in_literals() -> (&'static str, char, &'static str) { ("}{", '{', r#"}"}"#) }

        #[cfg(test)]
        mod tests {
            unsafe extern "C" fn mock_handler(_ctx: *mut c_void) {}
        }

        #[cfg(not(test))]
        mod live {
            unsafe extern "C" fn real_entry(_ctx: *mut c_void) {}
        }

        #[cfg(test)]
        #[allow(dead_code)]
        pub(crate) mod more_tests {
            unsafe extern "system" fn another_mock() -> u32 { 0 }
        }

        unsafe extern "system" fn after_everything<'a>(p: &'a u8) -> u8 { *p }
    "##;
    let names: Vec<String> = scan_source(src).into_iter().map(|d| d.name).collect();
    assert_eq!(names, vec!["real_entry", "after_everything"]);
}
