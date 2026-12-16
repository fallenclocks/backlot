//! Offline caller comparison. This module is never linked into the game.
#![allow(unsafe_code)]

use super::*;
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use StreamResourceKind::{AnimDict, Model, PtfxAsset};

const KEY: u64 = 17;
const CLASSES: [StreamResourceKind; 3] = [Model, AnimDict, PtfxAsset];

#[cfg(test)]
mod recorder {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Recorder {
        native: u64,
        arg: Option<u64>,
        result: [u64; 3],
        names: BTreeMap<(StreamResourceKind, String), u64>,
        loaded: BTreeSet<(StreamResourceKind, u64)>,
        counts: BTreeMap<(StreamResourceKind, u64), (i64, i64)>,
    }

    thread_local! {
        static DATA: RefCell<Recorder> = RefCell::new(Recorder::default());
    }

    pub(super) fn begin() {
        DATA.with_borrow_mut(|r| *r = Recorder::default());
    }

    pub(super) fn observe(event: Event) {
        DATA.with_borrow_mut(|r| {
            match event.op {
                "reset" => {
                    r.loaded.clear();
                    r.names.clear();
                }
                // Deliver raw completions, including stale and unowned notifications.
                "ready" => {
                    r.loaded.insert((event.class, event.hash));
                }
                "request" => {
                    if let Some(name) = event.name {
                        r.names.insert((event.class, name.into()), event.hash);
                    }
                }
                _ => {}
            }
        });
    }

    pub(super) fn counts(event: Event) -> (i64, i64, i64) {
        DATA.with_borrow(|r| {
            let (requests, unloads) = r
                .counts
                .get(&(event.class, event.hash))
                .copied()
                .unwrap_or_default();
            let outstanding = r.counts.values().map(|(a, b)| a - b).sum();
            (requests, unloads, outstanding)
        })
    }

    pub(super) fn mock() -> Win32Rage9Ops {
        unsafe extern "C" fn register(_: *mut core::ffi::c_void, _: scripthook_rdr2::ScriptMainFn) {
        }
        unsafe extern "C" fn unregister(_: *mut core::ffi::c_void) {}
        unsafe extern "C" fn wait(_: u32) {}
        unsafe extern "C" fn init(hash: u64) {
            DATA.with_borrow_mut(|r| {
                r.native = hash;
                r.arg = None;
            });
        }
        unsafe extern "C" fn push(arg: u64) {
            DATA.with_borrow_mut(|r| {
                r.arg.get_or_insert(arg);
            });
        }
        unsafe extern "C" fn call() -> *mut u64 {
            use rdr2_natives::*;
            DATA.with_borrow_mut(|r| {
                let mut value = match r.native {
                    PLAYER_PED_ID => 77,
                    GET_ENTITY_MODEL => 123,
                    DOES_ENTITY_EXIST | IS_MODEL_VALID => 1,
                    _ => 0,
                };
                for (class, request, unload, poll) in [
                    (
                        Model,
                        REQUEST_MODEL,
                        SET_MODEL_AS_NO_LONGER_NEEDED,
                        HAS_MODEL_LOADED,
                    ),
                    (
                        AnimDict,
                        REQUEST_ANIM_DICT,
                        REMOVE_ANIM_DICT,
                        HAS_ANIM_DICT_LOADED,
                    ),
                    (
                        PtfxAsset,
                        REQUEST_NAMED_PTFX_ASSET,
                        REMOVE_NAMED_PTFX_ASSET,
                        HAS_NAMED_PTFX_ASSET_LOADED,
                    ),
                ] {
                    if ![request, unload, poll].contains(&r.native) {
                        continue;
                    }
                    let Some(arg) = r.arg.filter(|arg| *arg != 0) else {
                        continue;
                    };
                    let hash = if class == Model {
                        arg
                    } else {
                        // SAFETY: these mock native calls receive a synchronous, live
                        // NUL-terminated arena or stack string from Win32Rage9Ops.
                        let name =
                            unsafe { std::ffi::CStr::from_ptr(arg as *const std::ffi::c_char) };
                        let Some(&key) = r.names.get(&(class, name.to_string_lossy().into_owned()))
                        else {
                            continue;
                        };
                        key
                    };
                    let key = (class, hash);
                    if r.native == request {
                        r.counts.entry(key).or_default().0 += 1;
                    } else if r.native == unload {
                        r.counts.entry(key).or_default().1 += 1;
                        r.loaded.remove(&key);
                    } else {
                        value = u64::from(r.loaded.contains(&key));
                    }
                }
                r.result = [value, 0, 0];
                r.result.as_mut_ptr()
            })
        }
        Win32Rage9Ops::from_scripthook(scripthook_rdr2::ScriptHookRdr2Exports::from_test_fns(
            register, unregister, wait, init, push, call,
        ))
    }
}

#[derive(Clone, Copy, serde::Serialize)]
struct Event {
    op: &'static str,
    owner: u64,
    class: StreamResourceKind,
    hash: u64,
    session: u64,
    name: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq)]
enum Caller {
    Normal,
    Prop,
    Delete,
    Forget,
    Scene,
    SkipRelease,
}

fn capture(events: &[Event], caller: Caller) -> Vec<Value> {
    recorder::begin();
    let mut bridge = Rage9Bridge::new(recorder::mock());
    let prop = matches!(caller, Caller::Prop | Caller::Delete | Caller::Forget);
    let actor = EntityHandle::new(77, 1);
    let mut rows = Vec::new();
    for (i, event) in events.iter().enumerate() {
        let Event {
            op,
            owner,
            class,
            hash,
            name,
            ..
        } = *event;
        recorder::observe(*event);
        let ops = &mut bridge.ops;
        match op {
            "reset" => bridge = Rage9Bridge::new(recorder::mock()),
            "ready" => {}
            "request" if prop => {
                ops.attach_prop(
                    actor,
                    owner,
                    hash,
                    backlot_bridge::bones::SKEL_R_HAND,
                    [0.; 3],
                    [0.; 3],
                );
                assert_eq!(ops.pending_prop_attaches.len(), 1);
            }
            "retry" => {
                let before = ops.pending_prop_attaches[0].retries;
                ops.capture_snapshot(i as u64, &mut WorldSnapshot::default());
                assert_eq!(ops.pending_prop_attaches[0].retries, before - 1);
            }
            "release" if prop => {
                match caller {
                    Caller::Delete => ops.delete_entity(actor),
                    Caller::Forget => ops.forget_scene_ped(Win32Rage9Ops::resolve_entity_id(actor)),
                    _ => ops.detach_prop(actor, owner, hash),
                }
                assert!(ops.pending_prop_attaches.is_empty());
            }
            "release" if caller == Caller::SkipRelease => {}
            "request" | "release" => {
                let command = if caller == Caller::Scene {
                    if let Some(name) = name {
                        ops.register_anim_names(&[(hash, name.into())], &[]);
                    }
                    if op == "request" {
                        SceneCommand::RequestAnimDict { dict: hash }
                    } else {
                        SceneCommand::ReleaseAnimDict { dict: hash }
                    }
                } else if op == "request" {
                    SceneCommand::Native(NativeCommand::RequestStreamAsset {
                        kind: class,
                        hash,
                        name: name.map(str::to_owned),
                    })
                } else {
                    SceneCommand::Native(NativeCommand::ReleaseStreamAsset { kind: class, hash })
                };
                let tick = i as u64 + 1;
                assert_eq!(
                    bridge.execute_commands(
                        tick,
                        &[StampedCommand {
                            issued_tick: tick,
                            command
                        }]
                    ),
                    0
                );
            }
            _ => unreachable!(),
        }
        let ops = &bridge.ops;
        let ledger = &ops.stream_ledger;
        let refs = ledger.refs(class, hash);
        let mut residual = 0_u64;
        for kind in CLASSES {
            for key in ledger.keys_of_kind(kind) {
                residual += u64::from(ledger.refs(kind, key));
            }
        }
        let readiness = ops.stream_resource_status(class, hash);
        if class == AnimDict {
            assert_eq!(
                bridge.dict_states.get(&hash).copied(),
                (readiness != AnimDictStatus::Unloaded).then_some(readiness)
            );
        }
        let (requests, unloads, outstanding) = recorder::counts(*event);
        let mut row = json!(event);
        row["refs"] = json!(refs);
        row["readiness"] = json!(format!("{readiness:?}").to_ascii_lowercase());
        row["loaded"] = json!(ledger.loaded_of_kind(class).contains(&hash));
        row["requests"] = json!(requests);
        row["unloads"] = json!(unloads);
        row["residual"] = json!(residual);
        row["outstanding"] = json!(outstanding);
        rows.push(row);
    }
    rows
}

fn replay(checker: &std::ffi::OsStr, events: &[Event]) -> Vec<Value> {
    let mut child = Command::new(checker)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(child.stdin.take().unwrap(), events).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "external replay failed: {}",
        output.status
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
#[ignore = "optional external streaming comparison"]
fn rage_ext_caller_parity() {
    let Some(checker) = std::env::var_os("BACKLOT_RAGE_EXT_CHECKER").filter(|p| !p.is_empty())
    else {
        eprintln!("skipping external comparison: BACKLOT_RAGE_EXT_CHECKER unset");
        return;
    };
    let request = Event {
        op: "request",
        owner: 1,
        class: Model,
        hash: KEY,
        session: 1,
        name: Some("fixture"),
    };
    let release = Event {
        op: "release",
        name: None,
        ..request
    };
    let ready = Event {
        op: "ready",
        ..release
    };
    let dict = Event {
        class: AnimDict,
        ..request
    };
    let drop_dict = Event {
        class: AnimDict,
        ..release
    };
    let fx = Event {
        class: PtfxAsset,
        ..request
    };
    let drop_fx = Event {
        class: PtfxAsset,
        ..release
    };
    let prop_events = vec![
        request,
        Event {
            op: "retry",
            ..release
        },
        release,
    ];
    let cases = [
        (
            "repeated cancel with surviving owner",
            Caller::Normal,
            vec![
                request,
                Event {
                    owner: 2,
                    ..request
                },
                Event {
                    owner: 2,
                    ..release
                },
                Event {
                    owner: 2,
                    ..release
                },
                release,
            ],
        ),
        (
            "delete entity after retry",
            Caller::Delete,
            prop_events.clone(),
        ),
        (
            "forget scene ped after retry",
            Caller::Forget,
            prop_events.clone(),
        ),
        (
            "known good",
            Caller::Normal,
            vec![
                request,
                Event {
                    hash: KEY + 1,
                    ..request
                },
                release,
                Event {
                    hash: KEY + 1,
                    ..release
                },
            ],
        ),
        (
            "two owners and partial cancel",
            Caller::Scene,
            vec![
                dict,
                Event { owner: 2, ..dict },
                drop_dict,
                Event {
                    owner: 2,
                    ..drop_dict
                },
                Event {
                    owner: 2,
                    ..drop_dict
                },
            ],
        ),
        (
            "late readiness",
            Caller::Normal,
            vec![
                request,
                Event {
                    owner: 2,
                    ..request
                },
                release,
                Event { owner: 2, ..ready },
                Event {
                    owner: 2,
                    ..release
                },
                ready,
            ],
        ),
        (
            "unknown dictionary",
            Caller::Normal,
            vec![Event { name: None, ..dict }, drop_dict, drop_dict],
        ),
        (
            "unknown particle asset",
            Caller::Normal,
            vec![Event { name: None, ..fx }, drop_fx],
        ),
        (
            "cross-class teardown",
            Caller::Normal,
            vec![request, dict, fx, drop_dict, release, drop_fx],
        ),
        (
            "reset and stale completion",
            Caller::Normal,
            vec![
                request,
                Event {
                    op: "reset",
                    session: 2,
                    ..release
                },
                Event {
                    session: 2,
                    ..request
                },
                ready,
                Event {
                    session: 2,
                    ..release
                },
            ],
        ),
        (
            "same-session reacquire",
            Caller::Normal,
            vec![request, release, request, ready, release],
        ),
        ("prop retry", Caller::Prop, prop_events),
        ("broken caller", Caller::SkipRelease, vec![request, release]),
    ];
    for (label, caller, events) in cases {
        let actual = capture(&events, caller);
        let expected = replay(&checker, &events);
        assert_eq!(actual.len(), expected.len(), "{label}");
        let first = actual.iter().zip(&expected).position(|(a, b)| a != b);
        if let Some(i) = first {
            eprintln!(
                "{label}: first divergence at event {}: Backlot={} expected={}",
                i + 1,
                actual[i],
                expected[i]
            );
        } else {
            eprintln!("{label}: matched");
        }
        eprintln!("{label} trace: {}", json!(actual));
        // Pin the entire difference, including later events and teardown. A changed
        // discrepancy requires review even if the first differing field is unchanged.
        let mut observed = expected.clone();
        match label {
            "repeated cancel with surviving owner" => {
                // Both implementations count keys rather than distinct owners.
                for rows in [&expected, &actual] {
                    assert_eq!(rows[2]["refs"], 1);
                    assert_eq!(rows[3]["refs"], 0);
                    assert_eq!(rows[3]["unloads"], 1);
                    assert_eq!(rows[3]["outstanding"], 0);
                    assert_eq!(rows[4]["unloads"], 1);
                }
                eprintln!("{label}: shared early unload at event 4, owner 1 still holds the key");
            }
            "two owners and partial cancel" | "cross-class teardown" => {
                for row in &mut observed {
                    if row["class"] == "anim_dict" && row["refs"] == 0 {
                        assert_eq!(row["readiness"], "unloaded");
                        row["readiness"] = json!("loading");
                    }
                }
            }
            "reset and stale completion" => {
                for rows in [&expected, &actual] {
                    for i in [1, 4] {
                        assert_eq!(rows[i]["residual"], 0);
                        assert_eq!(rows[i]["outstanding"], 1);
                    }
                }
                eprintln!("{label}: shared outstanding request at event 2 and teardown");
                assert_eq!(expected[3]["readiness"], "loading");
                observed[3]["readiness"] = json!("loaded");
            }
            "late readiness" | "same-session reacquire" => {
                assert_eq!(expected[3]["loaded"], true);
                observed[3]["loaded"] = json!(false);
                if label == "late readiness" {
                    assert_eq!(expected[5]["readiness"], "unloaded");
                    observed[5]["readiness"] = json!("loaded");
                }
            }
            "unknown dictionary" | "unknown particle asset" => {
                assert_eq!(expected[0]["requests"], 1);
                assert_eq!(expected[1]["unloads"], 1);
                for row in &mut observed {
                    row["requests"] = json!(0);
                    row["outstanding"] = json!(0);
                    row["unloads"] = json!(0);
                }
                if label == "unknown dictionary" {
                    observed[0]["readiness"] = json!("loaded");
                }
            }
            "prop retry" | "delete entity after retry" | "forget scene ped after retry" => {
                assert_eq!(expected[1]["requests"], 1);
                assert_eq!(expected[2]["unloads"], 1);
                for (i, row) in observed.iter_mut().enumerate() {
                    row["refs"] = json!(0);
                    row["residual"] = json!(0);
                    row["readiness"] = json!("unloaded");
                    row["requests"] = json!(if i == 0 { 1 } else { 2 });
                    row["outstanding"] = row["requests"].clone();
                    row["unloads"] = json!(0);
                }
            }
            "broken caller" => {
                assert_eq!(first, Some(1));
                assert_eq!(expected[1]["residual"], 0);
                for key in ["refs", "residual", "readiness", "unloads", "outstanding"] {
                    observed[1][key] = expected[0][key].clone();
                }
            }
            _ => {}
        }
        assert_eq!(actual, observed, "unexpected difference in {label}");
    }
}
