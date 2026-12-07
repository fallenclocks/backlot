use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::Arc,
};

use backlot_bridge::hash_canonical_str;
use backlot_sdk::{
    ActorQuerySnapshot, ActorWearableSnapshot, DeferredPluginAction, HookDispatchContext,
    HookEvent, HookKind, HookQueryState, LuaPluginSandbox, MutableHookEvent, PoliceBoloQuery,
    SceneCatalogItem, DEFAULT_LUA_INSTRUCTION_BUDGET, DEFAULT_LUA_MEMORY_BYTES,
};

const ALL_HOOK_KINDS: [HookKind; 27] = [
    HookKind::OnSceneStart,
    HookKind::OnSceneEnd,
    HookKind::OnInputOverride,
    HookKind::OnTick1Hz,
    HookKind::OnL2Prompt,
    HookKind::OnPromptSelected,
    HookKind::OnRadialSelected,
    HookKind::OnMenuAction,
    HookKind::OnCustomEvent,
    HookKind::OnWitnessAlert,
    HookKind::OnPreDeath,
    HookKind::OnConsequenceResolve,
    HookKind::OnHandoff,
    HookKind::OnGameTimer,
    HookKind::OnHotkey,
    HookKind::OnTickSim,
    HookKind::OnFrame,
    HookKind::OnGarmentStateChanged,
    HookKind::OnApproachFailed,
    HookKind::OnActorDamaged,
    HookKind::OnMeleeImpact,
    HookKind::OnWeaponFired,
    HookKind::OnEntityCreated,
    HookKind::OnEntityRemoved,
    HookKind::OnShockingEvent,
    HookKind::OnPhysicalImpact,
    HookKind::OnWorldEvent,
];

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn live_lua_host_keys() -> BTreeSet<String> {
    let sb = LuaPluginSandbox::new(
        "docs_parity_probe",
        DEFAULT_LUA_MEMORY_BYTES,
        DEFAULT_LUA_INSTRUCTION_BUDGET,
    )
    .expect("create sandbox");
    sb.load_script(
        r#"
        function on_tick_1hz(ev)
            local names = {}
            for k, _ in pairs(host) do
                names[#names + 1] = k
            end
            table.sort(names)
            host.set_save_data("host_keys", table.concat(names, ","))
            return "handled"
        end
        "#,
    )
    .expect("load probe script");

    let mut ctx = HookDispatchContext::default();
    let ev = HookEvent::new(HookKind::OnTick1Hz, 1, 0, 0, 0);
    sb.invoke_hook(&ev, &mut ctx).expect("invoke probe");

    let actions = ctx.drain_actions();
    let csv = actions
        .iter()
        .find_map(|a| match a {
            DeferredPluginAction::SetPluginData { key, value, .. } if key == "host_keys" => {
                Some(value.as_str())
            }
            _ => None,
        })
        .expect("probe must emit host_keys");

    csv.split(',')
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn extract_ident_after(haystack: &str, prefix: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = haystack;
    while let Some(pos) = rest.find(prefix) {
        let after = &rest[pos + prefix.len()..];
        let name: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() && after[name.len()..].starts_with('(') {
            out.insert(name);
        }
        rest = after;
    }
    out
}

fn extract_lua_code_blocks(markdown: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut in_lua = false;
    let mut current = String::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if !in_lua && trimmed == "```lua" {
            in_lua = true;
            current.clear();
        } else if in_lua && trimmed == "```" {
            in_lua = false;
            blocks.push(std::mem::take(&mut current));
        } else if in_lua {
            current.push_str(line);
            current.push('\n');
        }
    }
    blocks
}

#[test]
fn live_lua_host_matches_types_and_docs() {
    let root = workspace_root();
    let live_keys = live_lua_host_keys();
    assert!(
        live_keys.len() >= 79,
        "expected at least 79 live host.* APIs, found {}",
        live_keys.len()
    );
    assert!(live_keys.contains("supports"), "host.supports is missing");

    // 0. The count the docs advertise is the count the sandbox really exposes.
    let advertised = format!("`{}` Lua `host.*` APIs", live_keys.len());
    for rel in ["README.md", "docs/llms.txt"] {
        let txt = fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"));
        assert!(
            txt.contains(&advertised),
            "{rel} does not advertise {advertised}"
        );
    }

    // 1. types/backlot.lua must have exact 1-to-1 parity with the live Lua `host` table.
    let types_src =
        fs::read_to_string(root.join("types/backlot.lua")).expect("read types/backlot.lua");
    let types_keys = extract_ident_after(&types_src, "function host.");
    assert_eq!(
        live_keys, types_keys,
        "types/backlot.lua drifted from live Lua sandbox host table"
    );

    // 2. docs/src/content/docs/plugins/lua-api-reference.md must document every live host.* API (no omissions).
    let ref_src = fs::read_to_string(root.join("docs/src/content/docs/plugins/lua-api-reference.md"))
        .expect("read docs/src/content/docs/plugins/lua-api-reference.md");
    let ref_keys = extract_ident_after(&ref_src, "`host.");
    assert_eq!(
        live_keys, ref_keys,
        "docs/src/content/docs/plugins/lua-api-reference.md drifted from live Lua sandbox host table"
    );

    // 3. docs/llms-full.txt must list every live host.* API.
    let llms_full_src =
        fs::read_to_string(root.join("docs/llms-full.txt")).expect("read docs/llms-full.txt");
    let llms_full_keys = extract_ident_after(&llms_full_src, "`host.");
    assert_eq!(
        live_keys, llms_full_keys,
        "docs/llms-full.txt drifted from live Lua sandbox host table"
    );

    // 4. All 25 HookKind Lua callbacks must appear in types/backlot.lua and docs/llms-full.txt.
    for kind in ALL_HOOK_KINDS {
        let cb = LuaPluginSandbox::lua_callback_name(kind);
        assert!(
            types_src.contains(&format!("{cb} = nil")),
            "types/backlot.lua missing hook callback stub `{cb}`"
        );
        assert!(
            llms_full_src.contains(&format!("`{cb}(ev)`")),
            "docs/llms-full.txt missing hook callback `{cb}(ev)`"
        );
    }

    // 5. docs/src/data/metrics.json must match live Lua API & HookKind counts.
    let metrics = fs::read_to_string(root.join("docs/src/data/metrics.json"))
        .expect("read docs/src/data/metrics.json");
    assert!(
        metrics.contains(&format!("\"luaHostApis\": {}", live_keys.len())),
        "docs/src/data/metrics.json luaHostApis drifted from {}",
        live_keys.len()
    );
    assert!(
        metrics.contains(&format!("\"hookKinds\": {}", ALL_HOOK_KINDS.len())),
        "docs/src/data/metrics.json hookKinds drifted from {}",
        ALL_HOOK_KINDS.len()
    );
}

#[test]
fn lua_cookbook_recipes_load_and_execute_cleanly() {
    let root = workspace_root();
    let ref_src = fs::read_to_string(root.join("docs/src/content/docs/plugins/lua-cookbook.md"))
        .expect("read docs/src/content/docs/plugins/lua-cookbook.md");
    let recipes = extract_lua_code_blocks(&ref_src);
    assert!(
        recipes.len() >= 6,
        "expected at least 6 Lua cookbook recipes in docs/src/content/docs/plugins/lua-cookbook.md, found {}",
        recipes.len()
    );

    let player_handle: u64 = (1u64 << 32) | 1;
    let npc_handle: u64 = (1u64 << 32) | 2;

    let mut actors = BTreeMap::new();
    actors.insert(
        player_handle,
        ActorQuerySnapshot {
            actor_handle: player_handle,
            health_norm: 0.9,
            stamina_norm: 0.8,
            in_scene: 0,
            _pad: 0,
            flags: 1,
            region_hash: hash_canonical_str("downtown"),
            pos_xyz: [0.0, 0.0, 0.0],
        },
    );
    actors.insert(
        npc_handle,
        ActorQuerySnapshot {
            actor_handle: npc_handle,
            health_norm: 1.0,
            stamina_norm: 1.0,
            in_scene: 0,
            _pad: 0,
            flags: 0,
            region_hash: hash_canonical_str("downtown"),
            pos_xyz: [2.0, 0.0, 0.0],
        },
    );

    let mut actor_wearables = BTreeMap::new();
    actor_wearables.insert(
        player_handle,
        ActorWearableSnapshot {
            wearables_bits: (1 << 0) | (1 << 2) | (1 << 3),
            outfit_hash: hash_canonical_str("outfit_street_01"),
            bolo_match: 0.95,
        },
    );

    let query = Arc::new(HookQueryState {
        player_handle,
        lock_on_target: npc_handle,
        wanted_level: 2,
        delta_sec: 0.05,
        game_clock_sec: 12_345.0,
        actors,
        actor_wearables,
        police_bolo: PoliceBoloQuery {
            active: true,
            described_wearables: (1 << 0) | (1 << 2) | (1 << 3),
            recognition_confidence: 0.95,
        },
        scenes: vec![SceneCatalogItem {
            full_id: "acme.social:greet".into(),
            scene_hash: hash_canonical_str("acme.social:greet"),
            pack_id: "acme.social".into(),
            display_name: "Greet".into(),
            role_count: 2,
            tags: vec!["social".into()],
            allowed_anchors: vec!["open_ground".into()],
        }],
        ..HookQueryState::default()
    });

    let trigger_hashes = [
        (HookKind::OnPromptSelected, "my_mod:greet_or_interact"),
        (HookKind::OnConsequenceResolve, "street_mug_handoff"),
        (HookKind::OnHotkey, "disguise:drop_heat"),
        (HookKind::OnGameTimer, "companion:daily_checkin"),
    ];

    for (idx, src) in recipes.iter().enumerate() {
        let sb = LuaPluginSandbox::new(
            format!("cookbook_recipe_{}", idx + 1),
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
        )
        .expect("create recipe sandbox");
        sb.load_script(src)
            .unwrap_or_else(|e| panic!("cookbook recipe {} failed to load: {e}", idx + 1));

        for kind in ALL_HOOK_KINDS {
            let param_hash = trigger_hashes
                .iter()
                .find_map(|(k, key)| (*k == kind).then(|| hash_canonical_str(key)))
                .unwrap_or(if kind == HookKind::OnTickSim { 50_000 } else { 0 });
            let actor = if kind == HookKind::OnSceneEnd {
                npc_handle
            } else {
                player_handle
            };
            if matches!(
                kind,
                HookKind::OnActorDamaged
                    | HookKind::OnMeleeImpact
                    | HookKind::OnWeaponFired
                    | HookKind::OnShockingEvent
            ) {
                let mut mev = MutableHookEvent::new(
                    kind,
                    10,
                    param_hash as u32,
                    0,
                    player_handle,
                    npc_handle,
                    [0.0; 3],
                    5.0,
                    param_hash,
                    1.0,
                );
                let mut mctx =
                    HookDispatchContext::with_shared_query_state(vec![42], Arc::clone(&query));
                sb.invoke_mutable_hook(&mut mev, &mut mctx).unwrap_or_else(|st| {
                    panic!(
                        "cookbook recipe {} failed mutable hook {:?}: {:?}",
                        idx + 1,
                        kind,
                        st
                    )
                });
            } else {
                let ev = HookEvent::new(kind, 10, 42, actor, param_hash);
                let mut ctx =
                    HookDispatchContext::with_shared_query_state(vec![42], Arc::clone(&query));
                sb.invoke_hook(&ev, &mut ctx).unwrap_or_else(|st| {
                    panic!(
                        "cookbook recipe {} failed on {:?}: {:?}",
                        idx + 1,
                        kind,
                        st
                    )
                });
            }
        }
    }
}
