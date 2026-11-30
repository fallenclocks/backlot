use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex},
};

use backlot_bridge::{
    hash_canonical_str, ActorIdentitySnapshot, ActorStateFlags, EntityHandle, StateTarget,
    StateValue, TransformPod, WorldSnapshot,
};
use backlot_cast::{ActorSim, StatModifierOp};
use backlot_sdk::{
    pack_delta_us, pack_opaque_handle, unpack_opaque_handle, ActorQuerySnapshot,
    ChannelQuerySnapshot, ColdQueryProvider, DeferredPluginAction, HookDispatchContext,
    HookDispatcher, HookEvent, HookKind, HookPayloadData, HookQueryState, LuaPluginSandbox,
    RelationshipSnapshot, RumorSnapshot, SdkStatus, ABI_MAJOR, ABI_MINOR,
    DEFAULT_LUA_INSTRUCTION_BUDGET, DEFAULT_LUA_MEMORY_BYTES, IFACE_CHANNEL_ARBITER_V1,
    IFACE_DEBUG_DRAW_V1, IFACE_PHYSICS_V1, IFACE_STATE_BAG_V1, IFACE_TAG_TRIE_V1,
};
use backlot_stage::{ChannelArbiter, ChannelKind, ChannelTarget, ChannelValue, EmergencyReleaseMask};
use mlua::{ChunkMode, Function, Lua, LuaOptions, StdLib};
use serde::{Deserialize, Serialize};

use crate::diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};
use crate::flag_value;

const ALL_HOOK_KINDS: [HookKind; 35] = [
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
    HookKind::OnStateChanged,
    HookKind::OnRegionChanged,
    HookKind::OnTimeSkip,
    HookKind::OnConsoleCommand,
    HookKind::OnScenePreparing,
    HookKind::OnSceneNodeEntering,
    HookKind::OnOutfitChanged,
    HookKind::OnItemEquipped,
    HookKind::OnEntityStreamedIn,
    HookKind::OnCombatStateChanged,
    HookKind::OnActorWeaponChanged,
    HookKind::OnFallLanded,
    HookKind::OnRagdollChanged,
    HookKind::OnMenuOpen,
    HookKind::OnChoiceResolved,
    HookKind::OnQteFinished,
];

const ALL_CHANNELS: [&str; 12] = [
    "control_lock",
    "hud_hidden",
    "fast_travel",
    "time_scale",
    "combat_ignored",
    "ambient_suspend",
    "ai_flags",
    "agency_flags",
    "forbid_scene",
    "transform_pin",
    "gravity_scale",
    "invincible",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkApiSchema {
    pub schema_version: u32,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub cabi_interfaces: Vec<CabiInterfaceSpec>,
    pub hook_kinds: Vec<HookKindSpec>,
    pub channels: Vec<String>,
    pub lua_host_functions: Vec<String>,
    pub lua_string_helpers: Vec<String>,
    pub lua_globals: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CabiInterfaceSpec {
    pub name: String,
    pub id_hex: String,
    pub version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookKindSpec {
    pub id: u32,
    pub lua_callback: String,
}

fn live_lua_host_keys() -> Result<BTreeSet<String>, String> {
    let sb = LuaPluginSandbox::new(
        "export_docs_probe",
        DEFAULT_LUA_MEMORY_BYTES,
        DEFAULT_LUA_INSTRUCTION_BUDGET,
    )
    .map_err(|e| e.to_string())?;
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
    .map_err(|e| e.to_string())?;

    let mut ctx = HookDispatchContext::default();
    let ev = HookEvent::new(HookKind::OnTick1Hz, 1, 0, 0, 0);
    sb.invoke_hook(&ev, &mut ctx)
        .map_err(|s| format!("probe hook failed: {s:?}"))?;

    let actions = ctx.drain_actions();
    let csv = actions
        .iter()
        .find_map(|a| match a {
            DeferredPluginAction::SetPluginData { key, value, .. } if key == "host_keys" => {
                Some(value.as_str())
            }
            _ => None,
        })
        .ok_or_else(|| "probe script did not emit host_keys".to_string())?;

    Ok(csv
        .split(',')
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect())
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

pub fn build_live_sdk_api_schema() -> Result<SdkApiSchema, String> {
    let host_keys: Vec<String> = live_lua_host_keys()?.into_iter().collect();
    let hook_kinds = ALL_HOOK_KINDS
        .iter()
        .map(|&kind| HookKindSpec {
            id: kind as u32,
            lua_callback: LuaPluginSandbox::lua_callback_name(kind).to_string(),
        })
        .collect();
    let cabi_interfaces = vec![
        CabiInterfaceSpec {
            name: "backlot.iface.state_bag".to_string(),
            id_hex: format!("0x{IFACE_STATE_BAG_V1:016x}"),
            version: 1,
        },
        CabiInterfaceSpec {
            name: "backlot.iface.channel_arbiter".to_string(),
            id_hex: format!("0x{IFACE_CHANNEL_ARBITER_V1:016x}"),
            version: 1,
        },
        CabiInterfaceSpec {
            name: "backlot.iface.tag_trie".to_string(),
            id_hex: format!("0x{IFACE_TAG_TRIE_V1:016x}"),
            version: 1,
        },
        CabiInterfaceSpec {
            name: "backlot.iface.physics".to_string(),
            id_hex: format!("0x{IFACE_PHYSICS_V1:016x}"),
            version: 1,
        },
        CabiInterfaceSpec {
            name: "backlot.iface.debug_draw".to_string(),
            id_hex: format!("0x{IFACE_DEBUG_DRAW_V1:016x}"),
            version: 1,
        },
    ];
    Ok(SdkApiSchema {
        schema_version: 1,
        abi_major: ABI_MAJOR,
        abi_minor: ABI_MINOR,
        cabi_interfaces,
        hook_kinds,
        channels: ALL_CHANNELS.iter().map(|s| (*s).to_string()).collect(),
        lua_host_functions: host_keys,
        lua_string_helpers: vec![
            "string.split".into(),
            "string.trim".into(),
            "string.replace".into(),
            "string.starts_with".into(),
            "string.ends_with".into(),
        ],
        lua_globals: vec!["host".into(), "backlot.spawn".into()],
    })
}

pub fn cmd_export_docs(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("export-docs");
    let check_only = args.iter().any(|a| a == "--check");
    let root = PathBuf::from(flag_value(args, "--root").unwrap_or("."));
    let schema_path = root.join("schemas/sdk_api.json");

    let live_schema = match build_live_sdk_api_schema() {
        Ok(s) => s,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0960".into(),
                severity: Severity::Error,
                path: None,
                field: None,
                message: format!("failed to introspect live SDK API: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    if !check_only {
        if let Some(parent) = schema_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let serialized = serde_json::to_string_pretty(&live_schema).unwrap_or_default() + "\n";
        if let Err(e) = fs::write(&schema_path, serialized) {
            report.push(Diagnostic {
                code: "E0961".into(),
                severity: Severity::Error,
                path: Some(schema_path.display().to_string()),
                field: None,
                message: format!("failed to write schemas/sdk_api.json: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    }

    // Validate schemas/sdk_api.json against live introspection, types/backlot.lua, docs, and plugin_sdk.h.
    let live_set: BTreeSet<String> = live_schema.lua_host_functions.iter().cloned().collect();

    match fs::read_to_string(&schema_path) {
        Ok(raw) => match serde_json::from_str::<SdkApiSchema>(&raw) {
            Ok(disk_schema) => {
                let disk_set: BTreeSet<String> =
                    disk_schema.lua_host_functions.iter().cloned().collect();
                if disk_set != live_set || disk_schema.abi_minor != ABI_MINOR {
                    report.push(Diagnostic {
                        code: "E0962".into(),
                        severity: Severity::Error,
                        path: Some(schema_path.display().to_string()),
                        field: Some("lua_host_functions".into()),
                        message: format!(
                            "schemas/sdk_api.json drifted from live SDK (disk={} live={}, abi_minor disk={} live={})",
                            disk_set.len(),
                            live_set.len(),
                            disk_schema.abi_minor,
                            ABI_MINOR
                        ),
                        hint: Some("Run `backlot-cli export-docs` without `--check` to refresh schemas/sdk_api.json.".into()),
                    });
                }
            }
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0962".into(),
                    severity: Severity::Error,
                    path: Some(schema_path.display().to_string()),
                    field: None,
                    message: format!("invalid JSON in schemas/sdk_api.json: {e}"),
                    hint: None,
                });
            }
        },
        Err(e) => {
            report.push(Diagnostic {
                code: "E0962".into(),
                severity: Severity::Error,
                path: Some(schema_path.display().to_string()),
                field: None,
                message: format!("missing schemas/sdk_api.json: {e}"),
                hint: Some("Run `backlot-cli export-docs` to generate schemas/sdk_api.json.".into()),
            });
        }
    }

    let checks = [
        ("types/backlot.lua", "function host."),
        ("docs/lua-api-reference.md", "`host."),
        ("docs/llms-full.txt", "`host."),
    ];
    for (rel, prefix) in checks {
        let p = root.join(rel);
        match fs::read_to_string(&p) {
            Ok(text) => {
                let found = extract_ident_after(&text, prefix);
                if found != live_set {
                    let missing: Vec<&String> = live_set.difference(&found).collect();
                    let extra: Vec<&String> = found.difference(&live_set).collect();
                    report.push(Diagnostic {
                        code: "E0963".into(),
                        severity: Severity::Error,
                        path: Some(p.display().to_string()),
                        field: Some("host".into()),
                        message: format!(
                            "{rel} drifted from live Lua host table (missing={missing:?}, extra={extra:?})"
                        ),
                        hint: Some("Update the file to match `schemas/sdk_api.json`.".into()),
                    });
                }
            }
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0963".into(),
                    severity: Severity::Error,
                    path: Some(p.display().to_string()),
                    field: None,
                    message: format!("failed to read {rel}: {e}"),
                    hint: None,
                });
            }
        }
    }

    let header_path = root.join("include/plugin_sdk.h");
    if let Ok(hdr) = fs::read_to_string(&header_path) {
        let expected_minor = format!("#define GTA_SCENE_ABI_MINOR {ABI_MINOR}");
        if !hdr.contains(&expected_minor) {
            report.push(Diagnostic {
                code: "E0964".into(),
                severity: Severity::Error,
                path: Some(header_path.display().to_string()),
                field: Some("GTA_SCENE_ABI_MINOR".into()),
                message: format!("include/plugin_sdk.h missing `{expected_minor}`"),
                hint: None,
            });
        }
    }

    if report.ok {
        report.push(Diagnostic {
            code: "I0960".into(),
            severity: Severity::Info,
            path: Some(schema_path.display().to_string()),
            field: None,
            message: format!(
                "SDK API parity OK (C-ABI v{ABI_MAJOR}.{ABI_MINOR}, {} hooks, {} host.* functions, {} channels)",
                live_schema.hook_kinds.len(),
                live_schema.lua_host_functions.len(),
                live_schema.channels.len()
            ),
            hint: None,
        });
    }

    println!("{}", report.render(format));
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub fn cmd_new(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("new");
    let positional: Vec<&str> = args
        .iter()
        .enumerate()
        .filter_map(|(idx, a)| {
            if a.starts_with("--") {
                return None;
            }
            if idx > 0 && matches!(args[idx - 1].as_str(), "--format" | "--id") {
                return None;
            }
            Some(a.as_str())
        })
        .collect();

    if positional.len() < 2 {
        report.push(Diagnostic {
            code: "E0970".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli new <pack|plugin> <target_dir> [--id <id>] [--format human|json]".into(),
            hint: Some("Example: `backlot-cli new plugin my_mod --id community.my_mod`".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let kind = positional[0];
    let target_dir = PathBuf::from(positional[1]);
    let default_stem = target_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("sample")
        .to_ascii_lowercase()
        .replace([' ', '_'], "-");
    let id = flag_value(args, "--id")
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("community.{default_stem}"));

    if let Err(e) = fs::create_dir_all(&target_dir) {
        report.push(Diagnostic {
            code: "E0971".into(),
            severity: Severity::Error,
            path: Some(target_dir.display().to_string()),
            field: None,
            message: format!("failed to create directory: {e}"),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    match kind {
        "pack" => {
            let manifest_toml = format!(
                r#"schema_version = 1
include = ["generated.scenes.toml"]

[pack]
id = "{id}"
name = "{default_stem}"
version = "0.1.0"
authors = ["Author"]
min_framework_version = "0.1.0"
tags = ["social"]

[bone_masks.full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
preserve_cloth_hair = true
"#
            );
            let generated_scenes_toml = format!(
                r#"# Auto-generated or modular scene definitions included by manifest.toml.
[[scenes]]
id = "greet"
display_name = "Friendly Greeting"
entry_node = "wave"
priority = 50
allowed_anchors = ["open_ground"]

[[scenes.roles]]
slot = "initiator"
required = true
skeleton_tags = ["humanoid_biped"]
archetype_tags = ["any"]

[[scenes.roles]]
slot = "partner"
required = true
skeleton_tags = ["humanoid_biped"]
archetype_tags = ["any"]

[[scenes.nodes]]
id = "wave"
posture_in = "standing"
posture_out = "standing"
duration_sec = 2.0
looping = false

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "{id}_dict"
  anim_clip = "wave_a"
  bone_mask = "{id}:full_body"

  [[scenes.nodes.clips]]
  role = "partner"
  anim_dict = "{id}_dict"
  anim_clip = "wave_b"
  bone_mask = "{id}:full_body"
"#
            );
            let m_path = target_dir.join("manifest.toml");
            let g_path = target_dir.join("generated.scenes.toml");
            if let Err(e) = fs::write(&m_path, manifest_toml).and_then(|()| fs::write(&g_path, generated_scenes_toml)) {
                report.push(Diagnostic {
                    code: "E0972".into(),
                    severity: Severity::Error,
                    path: Some(target_dir.display().to_string()),
                    field: None,
                    message: format!("failed to write pack template: {e}"),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
            report.push(Diagnostic {
                code: "I0970".into(),
                severity: Severity::Info,
                path: Some(target_dir.display().to_string()),
                field: None,
                message: format!("scaffolded split-manifest pack `{id}` (manifest.toml + generated.scenes.toml)"),
                hint: Some(format!("Verify with `backlot-cli lint {} --format json`.", target_dir.display())),
            });
        }
        "plugin" => {
            let tests_dir = target_dir.join("tests");
            let _ = fs::create_dir_all(&tests_dir);
            let plugin_toml = format!(
                r#"schema_version = 1

[plugin]
id = "{id}"
name = "{default_stem}"
version = "0.1.0"
entry = "plugin.lua"
capabilities = []

[config]
enabled = "true"
"#
            );
            let plugin_lua = format!(
                r#"-- Backlot Lua 5.4 Plugin (`{id}`)
local state = {{
    ticks = 0,
}}

function on_reload_save()
    return state
end

function on_reload_restore(saved)
    if saved and saved.ticks then
        state.ticks = saved.ticks
    end
end

host.export("get_ticks", function()
    return state.ticks
end)

function on_tick_1hz(ev)
    state.ticks = state.ticks + 1
    local player = host.get_player()
    if player then
        host.state_set("actor", player, "{id}.ticks", state.ticks, {{ persist = false }})
    end
    return "pass_through"
end
"#
            );
            let test_lua = format!(
                r#"-- Headless MockWorld test for `{id}` (`backlot-cli test`)
function test_ticks_increment_and_write_state()
    local player = mock.spawn_actor(101, 1)
    mock.tick(3, 1.0)
    assert_eq(mock.call_export("get_ticks"), 3, "expected 3 ticks")
    assert_eq(mock.get_state("actor", player, "{id}.ticks"), 3, "expected state_bag updated")
end
"#
            );
            if let Err(e) = fs::write(target_dir.join("plugin.toml"), plugin_toml)
                .and_then(|()| fs::write(target_dir.join("plugin.lua"), plugin_lua))
                .and_then(|()| fs::write(tests_dir.join("plugin_test.lua"), test_lua))
            {
                report.push(Diagnostic {
                    code: "E0972".into(),
                    severity: Severity::Error,
                    path: Some(target_dir.display().to_string()),
                    field: None,
                    message: format!("failed to write plugin template: {e}"),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
            report.push(Diagnostic {
                code: "I0971".into(),
                severity: Severity::Info,
                path: Some(target_dir.display().to_string()),
                field: None,
                message: format!("scaffolded Lua 5.4 plugin `{id}` (plugin.toml + plugin.lua + tests/plugin_test.lua)"),
                hint: Some(format!("Test headlessly with `backlot-cli test {} --format json`.", target_dir.display())),
            });
        }
        other => {
            report.push(Diagnostic {
                code: "E0970".into(),
                severity: Severity::Error,
                path: None,
                field: None,
                message: format!("unknown template kind `{other}` (expected `pack` or `plugin`)"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    }

    println!("{}", report.render(format));
    ExitCode::SUCCESS
}

// ============================================================================
// Headless `MockWorld` Lua TDD Runner (`backlot-cli test`)
// ============================================================================

#[derive(Debug)]
struct MockWorldState {
    tick: u64,
    sim_time_sec: f64,
    game_clock_sec: f64,
    region_hash: u64,
    next_raw_id: u32,
    player_handle: u64,
    actors: BTreeMap<u64, (u64, ActorQuerySnapshot)>,
    sim: ActorSim,
    channels: ChannelArbiter,
    plugin_name: String,
    sandbox: Arc<Mutex<LuaPluginSandbox>>,
    dispatcher: HookDispatcher,
}

#[derive(Debug)]
struct MockColdProvider {
    cast_view: Arc<backlot_cast::CastReadView>,
    channels: ChannelArbiter,
    actors: BTreeMap<u64, ActorQuerySnapshot>,
    plugin_name: String,
}

impl ColdQueryProvider for MockColdProvider {
    fn state_get(&self, target: StateTarget, key: &str, reader_owner: &str) -> Option<StateValue> {
        let requester_id = if reader_owner.is_empty() {
            0
        } else {
            hash_canonical_str(reader_owner)
        };
        self.cast_view
            .state_bag()
            .get(target, key, requester_id)
            .cloned()
    }

    fn query_channel(&self, actor_handle: u64, channel_id: u8) -> ChannelQuerySnapshot {
        let Some(kind) = ChannelKind::from_u8(channel_id) else {
            return ChannelQuerySnapshot::default();
        };
        let target = if actor_handle == 0 {
            ChannelTarget::World
        } else {
            let (raw, gen) = unpack_opaque_handle(actor_handle);
            ChannelTarget::Actor(EntityHandle::new(raw, gen))
        };
        ChannelQuerySnapshot {
            mask: self.channels.query_mask(target, kind),
            scalar: self.channels.query_min_f32(target, kind, 1.0, 0.0, 10.0),
            flag: self.channels.query_bool(target, kind, false),
            owner_count: self.channels.claim_count_for(target, kind),
        }
    }

    fn has_tag_prefix(&self, actor_handle: u64, prefix: &str) -> bool {
        let (raw, gen) = unpack_opaque_handle(actor_handle);
        self.cast_view
            .has_gameplay_tag_for_handle(EntityHandle::new(raw, gen), prefix)
    }

    fn get_actor_identity(&self, actor_handle: u64) -> Option<ActorIdentitySnapshot> {
        let snap = self.actors.get(&actor_handle)?;
        let (raw, gen) = unpack_opaque_handle(actor_handle);
        let flags = ActorStateFlags::from_bits_truncate(snap.flags);
        Some(ActorIdentitySnapshot {
            actor_handle: EntityHandle::new(raw, gen),
            display_name: format!("actor_{raw}"),
            model_hash: 0,
            body_type: if flags.contains(ActorStateFlags::FEMALE_BODY) {
                "feminine"
            } else {
                "masculine"
            },
            species: if flags.contains(ActorStateFlags::NON_HUMAN) {
                "non_human"
            } else {
                "human"
            },
            rig_profile: "human_biped",
            posture: flags.posture_label(),
            is_law_enforcement: flags.contains(ActorStateFlags::LAW_ENFORCEMENT),
            is_companion: flags.contains(ActorStateFlags::COMPANION),
            heading_yaw_rad: 0.0,
        })
    }

    fn list_tracked_actors(&self) -> Vec<u64> {
        self.actors.keys().copied().collect()
    }

    fn get_relationship(&self, actor_a: u64, actor_b: u64) -> Option<RelationshipSnapshot> {
        let (ra, ga) = unpack_opaque_handle(actor_a);
        let (rb, gb) = unpack_opaque_handle(actor_b);
        let rel = self
            .cast_view
            .relationship_for_handles(EntityHandle::new(ra, ga), EntityHandle::new(rb, gb))?;
        Some(RelationshipSnapshot {
            affinity: rel.familiarity,
            trust: rel.trust,
            tension: rel.grudge,
            interaction_count: 0,
            last_interaction_tick: 0,
        })
    }

    fn get_district_rumors(&self, district_hash: u64) -> Vec<RumorSnapshot> {
        self.cast_view
            .chronicle()
            .rumors()
            .iter()
            .filter(|r| r.region_id == district_hash)
            .map(|r| RumorSnapshot {
                kind: r.tag.clone(),
                actor_handle: r.subject_seed.unwrap_or(0),
                intensity: r.severity,
                tick: r.created_time_sec as u64,
            })
            .collect()
    }

    fn get_effective_stat(&self, actor_handle: u64, stat_key: &str, base: f32) -> f32 {
        let (raw, gen) = unpack_opaque_handle(actor_handle);
        self.cast_view
            .effective_stat_for_handle(EntityHandle::new(raw, gen), stat_key, base)
    }

    fn is_plugin_loaded(&self, plugin_id: &str) -> bool {
        plugin_id == self.plugin_name
    }
}

impl MockWorldState {
    fn new(plugin_name: String, plugin_source: &str, plugin_dir: Option<PathBuf>) -> Result<Self, String> {
        let sandbox = LuaPluginSandbox::with_plugin_dir_and_config(
            plugin_name.clone(),
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
            plugin_dir,
            BTreeMap::new(),
        )
        .map_err(|e| e.to_string())?;
        sandbox.load_script(plugin_source).map_err(|e| e.to_string())?;
        let plugin_id_hash = sandbox.plugin_id_hash();

        let mut dispatcher = HookDispatcher::default();
        let defined: Vec<HookKind> = ALL_HOOK_KINDS
            .into_iter()
            .filter(|&k| sandbox.has_hook_callback(k))
            .collect();
        let shared = Arc::new(Mutex::new(sandbox));
        for kind in defined {
            let sb = Arc::clone(&shared);
            dispatcher.register(
                kind,
                plugin_name.clone(),
                plugin_id_hash,
                0,
                Box::new(move |ev, ctx| {
                    let guard = sb.lock().map_err(|_| SdkStatus::InternalError)?;
                    guard.invoke_hook(ev, ctx)
                }),
            );
        }

        Ok(Self {
            tick: 0,
            sim_time_sec: 0.0,
            game_clock_sec: 0.0,
            region_hash: hash_canonical_str("mock_region"),
            next_raw_id: 1,
            player_handle: 0,
            actors: BTreeMap::new(),
            sim: ActorSim::default(),
            channels: ChannelArbiter::new(),
            plugin_name,
            sandbox: shared,
            dispatcher,
        })
    }

    fn spawn_actor(&mut self, seed: u64, flags: u32) -> u64 {
        let raw = self.next_raw_id;
        self.next_raw_id += 1;
        let handle = pack_opaque_handle(raw, 1);
        if (flags & ActorStateFlags::IS_PLAYER.bits()) != 0 || self.player_handle == 0 {
            self.player_handle = handle;
        }
        self.actors.insert(
            handle,
            (
                seed,
                ActorQuerySnapshot {
                    actor_handle: handle,
                    health_norm: 1.0,
                    stamina_norm: 1.0,
                    in_scene: 0,
                    flags,
                    region_hash: self.region_hash,
                    pos_xyz: [0.0, 0.0, 0.0],
                    _pad: 0,
                },
            ),
        );
        self.sync_world_snapshot();
        handle
    }

    fn sync_world_snapshot(&mut self) {
        let mut snap = WorldSnapshot::with_capacity(self.actors.len().max(4), 0, 0, 0);
        snap.tick = self.tick;
        snap.sim_time_sec = self.sim_time_sec;
        snap.game_clock_sec = self.game_clock_sec;
        snap.venue_tag = self.region_hash;
        for (&opaque, &(seed, ref aq)) in &self.actors {
            let (raw, gen) = unpack_opaque_handle(opaque);
            snap.actors.push(backlot_bridge::ActorSnapshot {
                handle: EntityHandle::new(raw, gen),
                actor_seed: seed,
                archetype_hash: 0,
                root: TransformPod {
                    position: aq.pos_xyz,
                    rotation: [0.0, 0.0, 0.0, 1.0],
                },
                velocity: [0.0; 3],
                ground_normal: [0.0, 0.0, 1.0],
                skeleton: backlot_bridge::SkeletonMetrics::preset_average(),
                bone_slice: (0, 0),
                flags: ActorStateFlags::from_bits_truncate(aq.flags),
                wearables: backlot_bridge::WearableFlags::empty(),
                outfit_hash: 0,
                health_norm: aq.health_norm,
                stamina_norm: aq.stamina_norm,
                active_anchor_id: None,
                vehicle_handle: None,
                vehicle_seat: None,
            });
        }
        let mut cmds = Vec::new();
        let _ = self.sim.tick_1hz_with_actor_tags(&snap, &[], &mut cmds);
        let _ = self.channels.tick(0.0, &snap);
    }

    fn build_dispatch_context(&self, delta_sec: f32, payload: Option<HookPayloadData>) -> HookDispatchContext {
        let actors: BTreeMap<u64, ActorQuerySnapshot> = self
            .actors
            .iter()
            .map(|(&h, &(_, snap))| (h, snap))
            .collect();
        let qs = HookQueryState {
            world_tick: self.tick,
            game_clock_sec: self.game_clock_sec,
            delta_sec,
            player_handle: self.player_handle,
            actors: actors.clone(),
            ..HookQueryState::default()
        };
        let cold = Arc::new(MockColdProvider {
            cast_view: Arc::new(self.sim.snapshot_read_view()),
            channels: self.channels.clone(),
            actors,
            plugin_name: self.plugin_name.clone(),
        });
        let mut ctx = HookDispatchContext::with_query_state(vec![], qs).with_cold_query(cold);
        if let Some(p) = payload {
            ctx.set_payload(Some(p));
        }
        ctx
    }

    fn dispatch_and_apply(&mut self, ev: &HookEvent, delta_sec: f32, payload: Option<HookPayloadData>) {
        let mut ctx = self.build_dispatch_context(delta_sec, payload);
        let _ = self.dispatcher.dispatch(ev, &mut ctx);
        let actions = ctx.drain_actions();
        for action in actions {
            match action {
                DeferredPluginAction::StateSet {
                    target,
                    key,
                    value,
                    owner,
                    options,
                } => {
                    self.sim.state_bag.set(
                        target,
                        key,
                        value,
                        hash_canonical_str(&owner),
                        options,
                        self.sim_time_sec,
                    );
                }
                DeferredPluginAction::AcquireChannel {
                    actor_handle,
                    channel_id,
                    owner,
                    key,
                    mask,
                    scalar,
                    flag,
                    ttl_sec,
                    emergency_mask,
                } => {
                    if let Some(kind) = ChannelKind::from_u8(channel_id) {
                        let target = if actor_handle == 0 {
                            ChannelTarget::World
                        } else {
                            let (raw, gen) = unpack_opaque_handle(actor_handle);
                            ChannelTarget::Actor(EntityHandle::new(raw, gen))
                        };
                        let val = match kind {
                            ChannelKind::TimeScale | ChannelKind::GravityScale => {
                                ChannelValue::Float(scalar.unwrap_or(1.0))
                            }
                            ChannelKind::ControlLock
                            | ChannelKind::AmbientSuspend
                            | ChannelKind::AiFlags
                            | ChannelKind::AgencyFlags => ChannelValue::Mask(mask),
                            _ => ChannelValue::Bool(flag.unwrap_or(mask != 0)),
                        };
                        self.channels.acquire(
                            target,
                            kind,
                            hash_canonical_str(&owner),
                            key,
                            val,
                            0,
                            ttl_sec,
                            EmergencyReleaseMask::from_bits_truncate(emergency_mask),
                        );
                    }
                }
                DeferredPluginAction::ReleaseChannel {
                    actor_handle,
                    channel_id,
                    owner,
                    key,
                } => {
                    if let Some(kind) = ChannelKind::from_u8(channel_id) {
                        let target = if actor_handle == 0 {
                            ChannelTarget::World
                        } else {
                            let (raw, gen) = unpack_opaque_handle(actor_handle);
                            ChannelTarget::Actor(EntityHandle::new(raw, gen))
                        };
                        self.channels
                            .release(target, kind, hash_canonical_str(&owner), &key);
                    }
                }
                DeferredPluginAction::AddStatusTag {
                    actor_handle,
                    tag,
                    duration_sec,
                } => {
                    if let Some(&(seed, _)) = self.actors.get(&actor_handle) {
                        self.sim.add_status_tag(
                            seed,
                            &tag,
                            duration_sec.map(|d| self.sim_time_sec + d),
                        );
                    }
                }
                DeferredPluginAction::RemoveStatusTag { actor_handle, tag } => {
                    if let Some(&(seed, _)) = self.actors.get(&actor_handle) {
                        self.sim.remove_status_tag(seed, &tag);
                    }
                }
                DeferredPluginAction::SetStatModifier {
                    actor_handle,
                    stat_key,
                    mod_key,
                    op,
                    value,
                    ttl_sec,
                } => {
                    if let Some(&(seed, _)) = self.actors.get(&actor_handle) {
                        let stat_op = match op {
                            1 => StatModifierOp::Mul,
                            2 => StatModifierOp::Override,
                            _ => StatModifierOp::Add,
                        };
                        self.sim
                            .set_stat_modifier(seed, &mod_key, &stat_key, stat_op, value, ttl_sec);
                    }
                }
                DeferredPluginAction::ClearStatModifier {
                    actor_handle,
                    mod_key,
                    ..
                } => {
                    if let Some(&(seed, _)) = self.actors.get(&actor_handle) {
                        self.sim.clear_stat_modifier(seed, &mod_key);
                    }
                }
                DeferredPluginAction::AdjustRelationship {
                    actor_a,
                    actor_b,
                    affinity_delta,
                    trust_delta,
                    tension_delta,
                } => {
                    let (ra, ga) = unpack_opaque_handle(actor_a);
                    let (rb, gb) = unpack_opaque_handle(actor_b);
                    let _ = self.sim.adjust_relationship(
                        EntityHandle::new(ra, ga),
                        EntityHandle::new(rb, gb),
                        affinity_delta,
                        trust_delta,
                        tension_delta,
                    );
                }
                DeferredPluginAction::AdvanceGameClock { delta_sec } => {
                    self.game_clock_sec += delta_sec;
                    let _ = self.sim.advance_game_clock(delta_sec);
                }
                _ => {}
            }
        }
    }
}

type TestCaseOutcome = (String, Result<(), String>);

fn run_single_test_file(
    plugin_name: &str,
    plugin_source: &str,
    plugin_dir: Option<PathBuf>,
    test_path: &Path,
) -> Result<Vec<TestCaseOutcome>, String> {
    let test_src = fs::read_to_string(test_path)
        .map_err(|e| format!("failed to read test file `{}`: {e}", test_path.display()))?;

    let lua = Lua::new_with(
        StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH,
        LuaOptions::default(),
    )
    .map_err(|e| e.to_string())?;

    let world = Arc::new(Mutex::new(MockWorldState::new(
        plugin_name.to_string(),
        plugin_source,
        plugin_dir,
    )?));

    let mock_tbl = lua.create_table().map_err(|e| e.to_string())?;

    let w_spawn = Arc::clone(&world);
    mock_tbl
        .set(
            "spawn_actor",
            lua.create_function(move |_, (seed_opt, flags_opt): (Option<u64>, Option<u32>)| {
                let mut w = w_spawn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("mock world lock poisoned".into()))?;
                let seed = seed_opt.unwrap_or(w.next_raw_id as u64);
                let flags = flags_opt.unwrap_or(0);
                Ok(w.spawn_actor(seed, flags) as i64)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

    let w_flags = Arc::clone(&world);
    mock_tbl
        .set(
            "set_flags",
            lua.create_function(move |_, (actor, flags): (i64, u32)| {
                let mut w = w_flags
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("mock world lock poisoned".into()))?;
                if let Some((_, snap)) = w.actors.get_mut(&(actor as u64)) {
                    snap.flags = flags;
                }
                w.sync_world_snapshot();
                Ok(true)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

    let w_tick = Arc::clone(&world);
    mock_tbl
        .set(
            "tick",
            lua.create_function(move |_, (count_opt, dt_opt): (Option<u32>, Option<f32>)| {
                let mut w = w_tick
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("mock world lock poisoned".into()))?;
                let count = count_opt.unwrap_or(1).min(1000);
                let dt = dt_opt.unwrap_or(1.0);
                for _ in 0..count {
                    w.tick += 1;
                    w.sim_time_sec += dt as f64;
                    w.game_clock_sec += dt as f64;
                    w.sync_world_snapshot();
                    let ev = HookEvent::new(HookKind::OnTick1Hz, w.tick, 0, 0, pack_delta_us(dt));
                    w.dispatch_and_apply(&ev, dt, None);
                }
                Ok(true)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

    let w_clock = Arc::clone(&world);
    mock_tbl
        .set(
            "advance_clock",
            lua.create_function(move |_, delta_sec: f64| {
                let mut w = w_clock
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("mock world lock poisoned".into()))?;
                w.tick += 1;
                w.game_clock_sec += delta_sec;
                let _ = w.sim.advance_game_clock(delta_sec);
                if delta_sec >= 60.0 {
                    let ev = HookEvent::new(HookKind::OnTimeSkip, w.tick, 0, 0, delta_sec as u64);
                    let payload = Some(HookPayloadData {
                        kind: HookKind::OnTimeSkip as u32,
                        topic_hash: 0,
                        payload_utf8: String::new(),
                        extra_u64: delta_sec as u64,
                        extra_f32: delta_sec as f32,
                    });
                    w.dispatch_and_apply(&ev, 0.0, payload);
                }
                Ok(true)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

    let w_emit = Arc::clone(&world);
    mock_tbl
        .set(
            "emit",
            lua.create_function(
                move |_, (topic, actor_opt, payload_json_opt): (String, Option<i64>, Option<String>)| {
                    let mut w = w_emit.lock().map_err(|_| {
                        mlua::Error::RuntimeError("mock world lock poisoned".into())
                    })?;
                    w.tick += 1;
                    let topic_hash = hash_canonical_str(&topic);
                    let ev = HookEvent::new(
                        HookKind::OnCustomEvent,
                        w.tick,
                        0,
                        actor_opt.unwrap_or(0) as u64,
                        topic_hash,
                    );
                    let payload = payload_json_opt.map(|p| HookPayloadData {
                        kind: HookKind::OnCustomEvent as u32,
                        topic_hash,
                        payload_utf8: p,
                        extra_u64: 0,
                        extra_f32: 0.0,
                    });
                    w.dispatch_and_apply(&ev, 0.0, payload);
                    Ok(true)
                },
            )
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

    let w_export = Arc::clone(&world);
    mock_tbl
        .set(
            "call_export",
            lua.create_function(move |lua, (name, args_json_opt): (String, Option<String>)| {
                let w = w_export
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("mock world lock poisoned".into()))?;
                let sb = w
                    .sandbox
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("sandbox lock poisoned".into()))?;
                let res_json = sb
                    .invoke_export(&name, args_json_opt.as_deref().unwrap_or("[]"))
                    .map_err(|s| mlua::Error::RuntimeError(format!("export `{name}` failed: {s:?}")))?;
                let val: serde_json::Value =
                    serde_json::from_str(&res_json).unwrap_or(serde_json::Value::Null);
                match val {
                    serde_json::Value::Null => Ok(mlua::Value::Nil),
                    serde_json::Value::Bool(b) => Ok(mlua::Value::Boolean(b)),
                    serde_json::Value::Number(n) => {
                        if let Some(i) = n.as_i64() {
                            Ok(mlua::Value::Integer(i))
                        } else {
                            Ok(mlua::Value::Number(n.as_f64().unwrap_or(0.0)))
                        }
                    }
                    serde_json::Value::String(s) => Ok(mlua::Value::String(lua.create_string(&s)?)),
                    other => Ok(mlua::Value::String(lua.create_string(other.to_string())?)),
                }
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

    let w_state = Arc::clone(&world);
    mock_tbl
        .set(
            "get_state",
            lua.create_function(
                move |lua, (target_kind, target_id, key): (String, i64, String)| {
                    let w = w_state.lock().map_err(|_| {
                        mlua::Error::RuntimeError("mock world lock poisoned".into())
                    })?;
                    let target = match target_kind.as_str() {
                        "world" => StateTarget::World,
                        "plugin" => StateTarget::Plugin(target_id as u64),
                        "actor" => StateTarget::Actor(target_id as u64),
                        "vehicle" => StateTarget::Vehicle(target_id as u64),
                        "scene" => StateTarget::Scene(target_id as u64),
                        _ => return Ok(mlua::Value::Nil),
                    };
                    let Some(val) = w.sim.state_bag.get(target, &key, 0) else {
                        return Ok(mlua::Value::Nil);
                    };
                    Ok(match val {
                        StateValue::Null => mlua::Value::Nil,
                        StateValue::Bool(b) => mlua::Value::Boolean(*b),
                        StateValue::Int(i) => mlua::Value::Integer(*i),
                        StateValue::Float(f) => mlua::Value::Number(*f),
                        StateValue::String(s) => mlua::Value::String(lua.create_string(s)?),
                    })
                },
            )
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

    let globals = lua.globals();
    globals.set("mock", mock_tbl).map_err(|e| e.to_string())?;
    globals
        .set(
            "assert_eq",
            lua.create_function(
                |_, (actual, expected, msg_opt): (mlua::Value, mlua::Value, Option<String>)| {
                    if actual != expected {
                        let msg = msg_opt.unwrap_or_else(|| "assert_eq failed".to_string());
                        return Err(mlua::Error::RuntimeError(format!(
                            "{msg}: actual={actual:?}, expected={expected:?}"
                        )));
                    }
                    Ok(())
                },
            )
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

    lua.load(&test_src)
        .set_mode(ChunkMode::Text)
        .set_name(test_path.display().to_string())
        .exec()
        .map_err(|e| e.to_string())?;

    let mut test_names = Vec::new();
    for pair in globals.pairs::<String, mlua::Value>() {
        let (name, val) = pair.map_err(|e| e.to_string())?;
        if name.starts_with("test_") && matches!(val, mlua::Value::Function(_)) {
            test_names.push(name);
        }
    }
    test_names.sort();

    let mut results = Vec::new();
    for name in test_names {
        let func: Function = globals.get(name.as_str()).map_err(|e| e.to_string())?;
        let r = func.call::<()>(()).map_err(|e| e.to_string());
        results.push((name, r));
    }
    Ok(results)
}

pub fn cmd_test(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("test");
    let target = args
        .iter()
        .find(|a| !a.starts_with("--") && a.as_str() != "json" && a.as_str() != "human");

    let Some(target) = target else {
        report.push(Diagnostic {
            code: "E0980".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli test <plugin_dir> [--format human|json]".into(),
            hint: Some("Runs `tests/*_test.lua` against `plugin.lua` in a headless MockWorld.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };

    let plugin_dir = PathBuf::from(target);
    let plugin_lua = plugin_dir.join("plugin.lua");
    let plugin_source = match fs::read_to_string(&plugin_lua) {
        Ok(s) => s,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0981".into(),
                severity: Severity::Error,
                path: Some(plugin_lua.display().to_string()),
                field: None,
                message: format!("failed to read plugin.lua: {e}"),
                hint: Some("Pass a plugin directory containing `plugin.lua` and `tests/*_test.lua`.".into()),
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let plugin_name = plugin_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("plugin")
        .to_string();

    let tests_dir = plugin_dir.join("tests");
    let mut test_files = Vec::new();
    if let Ok(entries) = fs::read_dir(&tests_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.ends_with("_test.lua"))
            {
                test_files.push(p);
            }
        }
    }
    test_files.sort();

    if test_files.is_empty() {
        report.push(Diagnostic {
            code: "W0982".into(),
            severity: Severity::Warning,
            path: Some(tests_dir.display().to_string()),
            field: None,
            message: "no `tests/*_test.lua` files found".into(),
            hint: Some("Create `tests/plugin_test.lua` with `function test_...()` cases.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::SUCCESS;
    }

    let mut passed = 0usize;
    let mut failed = 0usize;
    for tf in &test_files {
        match run_single_test_file(&plugin_name, &plugin_source, Some(plugin_dir.clone()), tf) {
            Ok(cases) => {
                for (case_name, outcome) in cases {
                    match outcome {
                        Ok(()) => {
                            passed += 1;
                            report.push(Diagnostic {
                                code: "I0980".into(),
                                severity: Severity::Info,
                                path: Some(tf.display().to_string()),
                                field: Some(case_name),
                                message: "PASS".into(),
                                hint: None,
                            });
                        }
                        Err(err) => {
                            failed += 1;
                            report.push(Diagnostic {
                                code: "E0983".into(),
                                severity: Severity::Error,
                                path: Some(tf.display().to_string()),
                                field: Some(case_name),
                                message: format!("FAIL: {err}"),
                                hint: None,
                            });
                        }
                    }
                }
            }
            Err(err) => {
                failed += 1;
                report.push(Diagnostic {
                    code: "E0984".into(),
                    severity: Severity::Error,
                    path: Some(tf.display().to_string()),
                    field: None,
                    message: err,
                    hint: None,
                });
            }
        }
    }

    report.push(Diagnostic {
        code: if failed == 0 { "I0981" } else { "E0985" }.into(),
        severity: if failed == 0 {
            Severity::Info
        } else {
            Severity::Error
        },
        path: Some(plugin_dir.display().to_string()),
        field: None,
        message: format!("plugin tests finished: {passed} passed, {failed} failed"),
        hint: None,
    });

    println!("{}", report.render(format));
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaffold_pack_and_plugin_pass_lint_and_mock_world_tests() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_cli_sdk_tools_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let pack_dir = tmp.join("demo_pack");
        let args_pack = vec![
            "pack".to_string(),
            pack_dir.display().to_string(),
            "--id".to_string(),
            "acme.demo-pack".to_string(),
        ];
        assert_eq!(cmd_new(&args_pack, OutputFormat::Json), ExitCode::SUCCESS);

        // Parse and lint the scaffolded split-manifest pack (include = ["generated.scenes.toml"])
        let raw_manifest = fs::read_to_string(pack_dir.join("manifest.toml")).unwrap();
        let parsed = backlot_stage::parse_manifest_toml_with_base_dir(&raw_manifest, &pack_dir)
            .expect("split manifest must parse");
        assert_eq!(parsed.scenes.len(), 1);
        let lint_issues = backlot_stage::lint_manifest(&parsed);
        assert!(lint_issues.is_empty(), "lint issues: {lint_issues:?}");

        // Scaffold a Lua plugin and execute its headless MockWorld tests
        let plugin_dir = tmp.join("demo_plugin");
        let args_plugin = vec![
            "plugin".to_string(),
            plugin_dir.display().to_string(),
            "--id".to_string(),
            "acme.demo_plugin".to_string(),
        ];
        assert_eq!(cmd_new(&args_plugin, OutputFormat::Json), ExitCode::SUCCESS);

        let args_test = vec![plugin_dir.display().to_string()];
        assert_eq!(cmd_test(&args_test, OutputFormat::Json), ExitCode::SUCCESS);

        let _ = fs::remove_dir_all(&tmp);
    }
}
