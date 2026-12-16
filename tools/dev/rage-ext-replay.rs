//! Standalone offline adapter. Compile separately against the selected external
//! host library. The pinned project check has no event input or event output.
use rage_ext_host::{
    streaming::{ResourceStreamLedger, StreamResourceKind as Kind},
    AnimDictStatus,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, io};

fn main() {
    let mut events: Vec<Value> = serde_json::from_reader(io::stdin().lock()).unwrap();
    let mut ledger = ResourceStreamLedger::new();
    let mut session = 1;
    let mut counts = BTreeMap::new();
    for (tick, row) in events.iter_mut().enumerate() {
        let kind = match row["class"].as_str().unwrap() {
            "model" => Kind::Model,
            "anim_dict" => Kind::AnimDict,
            "ptfx_asset" => Kind::PtfxAsset,
            other => panic!("unknown class {other}"),
        };
        let hash = row["hash"].as_u64().unwrap();
        let origin = row["session"].as_u64().unwrap();
        let (requests, unloads) = counts.entry((kind, hash)).or_insert((0_u64, 0_u64));
        match row["op"].as_str().unwrap() {
            "reset" => {
                session = origin;
                ledger = ResourceStreamLedger::new();
            }
            "ready" => {
                // The pinned replay filters at the host boundary, not in set_status.
                if session == origin && ledger.refs(kind, hash) != 0 {
                    ledger.set_status(kind, hash, AnimDictStatus::Loaded);
                }
            }
            "request" => {
                assert_eq!(origin, session);
                *requests +=
                    u64::from(ledger.request(kind, hash, row["name"].as_str(), tick as u64 + 1));
            }
            "release" => {
                assert_eq!(origin, session);
                *unloads += u64::from(ledger.release_taking_name(kind, hash).is_some());
            }
            "retry" => {} // Polling does not acquire another ownership reference.
            other => panic!("unknown operation {other}"),
        }
        let mut residual = 0_u64;
        for class in [Kind::Model, Kind::AnimDict, Kind::PtfxAsset] {
            for key in ledger.keys_of_kind(class) {
                residual += u64::from(ledger.refs(class, key));
            }
        }
        row["refs"] = json!(ledger.refs(kind, hash));
        row["readiness"] = json!(format!("{:?}", ledger.status(kind, hash)).to_ascii_lowercase());
        row["loaded"] = json!(ledger.loaded_of_kind(kind).contains(&hash));
        row["requests"] = json!(*requests);
        row["unloads"] = json!(*unloads);
        row["residual"] = json!(residual);
        let outstanding: i64 = counts
            .values()
            .map(|(requests, unloads)| *requests as i64 - *unloads as i64)
            .sum();
        row["outstanding"] = json!(outstanding);
    }
    serde_json::to_writer(io::stdout().lock(), &events).unwrap();
}
