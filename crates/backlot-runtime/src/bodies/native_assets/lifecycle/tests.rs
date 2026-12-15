use super::*;
use backlot_bridge::bridge::{BodyBinding, BodySlotCommand, BodySlotError, BodySlotStatus};
use backlot_bridge::{
    joaat, AnimDictHash, AnimDictStatus, BridgeCapabilities, MockBridge, SessionProbe, SurfaceHit,
};
use std::cell::Cell;

/// A game that answers texture lookups from a script and counts every call
/// that could reach an actor.
struct Game {
    mock: MockBridge,
    stock: Option<StreamedTextureStatus>,
    ours: Option<StreamedTextureStatus>,
    imported: [u32; 2],
    lookups: Cell<u32>,
    slot_reads: Cell<u32>,
    writes: u32,
}

impl GameBridge for Game {
    fn streamed_texture_status(&self, id: u32) -> Option<StreamedTextureStatus> {
        self.lookups.set(self.lookups.get() + 1);
        if id == joaat("generic_textures") {
            self.stock
        } else if self.imported.contains(&id) {
            self.ours
        } else {
            Some(StreamedTextureStatus::Missing)
        }
    }
    fn body_slot_transaction(
        &mut self,
        _: BodyBinding,
        _: BodySlotCommand,
    ) -> Result<BodySlotStatus, BodySlotError> {
        self.writes += 1;
        Err(BodySlotError::Unsupported)
    }
    fn rendered_body_slots(
        &self,
        _: EntityHandle,
    ) -> Result<backlot_bridge::bridge::RenderedBodySlots, &'static str> {
        self.slot_reads.set(self.slot_reads.get() + 1);
        Err("unsupported")
    }
    fn capabilities(&self) -> BridgeCapabilities {
        self.mock.capabilities()
    }
    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
        self.mock.capture_snapshot(tick, out);
    }
    fn execute_commands(&mut self, _: TickId, _: &[StampedCommand]) -> u32 {
        panic!("unexpected command")
    }
    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
        self.mock.anim_dict_status(dict)
    }
    fn raycast_surface(
        &self,
        _: [f32; 3],
        _: [f32; 3],
        _: f32,
        _: &[EntityHandle],
    ) -> Option<SurfaceHit> {
        None
    }
    fn resolve_actor_native_binding(&self, actor: EntityHandle) -> Option<(u64, u64)> {
        self.mock.resolve_actor_native_binding(actor)
    }
}

const IDENTITY: &str = "abcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcd";

fn confirmed() -> SafetyGate {
    let gate = SafetyGate::new(1);
    gate.observe(SessionProbe::SinglePlayer, false);
    gate
}

/// A host with a player, one textured package selected, and that package
/// staged on the host device together with its metadata.
fn host() -> RuntimeHost<Game> {
    let mut mock = MockBridge::default();
    let player = mock.spawn_actor(
        1,
        TransformPod::IDENTITY,
        SkeletonMetrics::preset_average(),
        true,
    );
    mock.set_actor_flags(
        player,
        ActorStateFlags::BONES_LIVE_WORLD_SPACE | ActorStateFlags::IS_PLAYER,
    );
    mock.set_actor_native_binding(player, 101, 1);
    let ids = native_mesh::unique_ids(IDENTITY, &[]).unwrap();
    let mut h = RuntimeHost::new(
        Game {
            mock,
            stock: Some(StreamedTextureStatus::Registered),
            ours: Some(StreamedTextureStatus::Missing),
            imported: [ids[1], ids[3]],
            lookups: Cell::new(0),
            slot_reads: Cell::new(0),
            writes: 0,
        },
        &[],
    );
    h.bridge.capture_snapshot(1, &mut h.main_snapshot);
    h.bodies.presets[0].package = Some(package::Package {
        identity: IDENTITY.into(),
        payload: (0..3)
            .map(|_| package::LoadedPart {
                mesh: catalog::tests::fixture(),
                normal_space: "model".into(),
                maps: [
                    Some(package::Texture {
                        width: 4,
                        height: 4,
                        levels: 1,
                        dxgi: 71,
                        bytes: vec![0; 8],
                    }),
                    None,
                    None,
                    None,
                ],
            })
            .collect::<Vec<_>>()
            .into(),
        ..Default::default()
    });
    let entry = |name: &str| VfsMountEntry {
        normalized_path: format!("{PREFIX}{name}"),
        owner_pack: "test".into(),
        priority: 0,
        order_index: 0,
        format: None,
        origin: VfsOrigin::Preloaded(Arc::from(*b"fixture")),
    };
    h.bodies.assets.metadata = Some([entry("owners.xml"), entry("registry.xml")]);
    startup::mount_fixture(&mut h, 0);
    h.bodies.assets.pending_checks.clear();
    h
}

fn drive(h: &mut RuntimeHost<Game>, gate: &SafetyGate, ticks: u64) {
    for _ in 0..ticks {
        h.last_tick += 1;
        h.probe_next_startup_body(gate);
    }
}

fn player_status(h: &RuntimeHost<Game>) -> BodyStatus {
    let key = h.first_use_target(0).unwrap();
    h.bodies.assets.loader.status(key)
}

#[test]
fn one_setting_turns_native_bodies_on_and_anything_else_is_off() {
    let dir = std::env::temp_dir().join(format!("backlot_native_switch_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(SETTING_FILE);
    assert_eq!(read_switch(&dir), Switch::Off(OFF), "no file is the default");
    assert_eq!(OFF, "Native bodies are off");
    for (text, expected) in [
        ("enabled = true\n", Switch::On),
        ("enabled = false\n", Switch::Off(OFF)),
        ("enabled = true\nroute = \"startup\"\n", Switch::Off(UNREADABLE)),
        ("enabled = \"yes\"\n", Switch::Off(UNREADABLE)),
        ("not toml at all [", Switch::Off(UNREADABLE)),
    ] {
        std::fs::write(&file, text).unwrap();
        assert_eq!(read_switch(&dir), expected, "{text:?}");
    }
    std::fs::write(&file, vec![b'#'; 5 << 10]).unwrap();
    assert_eq!(read_switch(&dir), Switch::Off(UNREADABLE), "oversized");

    // Off means the native folder is never opened, whatever it holds.
    std::fs::write(&file, "enabled = false\n").unwrap();
    let native = dir.join("native-bodies");
    std::fs::create_dir_all(native.join("bl_abcdefabcd")).unwrap();
    let off = load(&dir, &native, &[]);
    assert_eq!(off.switch, Switch::Off(OFF));
    assert!(off.sets.is_empty() && off.metadata.is_none() && off.pending_checks.is_empty());
    std::fs::write(&file, "enabled = true\n").unwrap();
    assert_eq!(load(&dir, &native, &[]).switch, Switch::On);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn off_refuses_every_native_entry_and_never_asks_the_game() {
    let mut h = host();
    let gate = confirmed();
    assert_eq!(h.native_bodies_on(), Err(OFF));
    for action in 0..2 {
        h.native_action(action, &gate);
        assert_eq!(h.native_label(action), OFF);
    }
    assert_eq!(h.check_mesh_registration(&gate), OFF);
    assert_eq!(h.request_first_use(0, &gate), Err(OFF));
    h.bodies.assets.pending_checks.push(0);
    drive(&mut h, &gate, 20);
    assert_eq!(h.bridge.lookups.get(), 0);
    assert_eq!(h.bridge.slot_reads.get(), 0);
    assert_eq!(h.bridge.writes, 0);
    assert_eq!(player_status(&h), BodyStatus::Vanilla);
    // Restore stays reachable while off.
    h.native_action(2, &gate);
    assert_eq!(h.bridge.writes, 0);

    // Safe Mode overrides the setting.
    h.bodies.assets.switch_on_for_tests();
    h.safe_mode_active = true;
    assert_eq!(h.native_bodies_on(), Err(OFF));
    h.native_action(0, &gate);
    assert_eq!(h.native_label(0), OFF);
    assert_eq!(h.bridge.lookups.get(), 0);
}

#[test]
fn first_use_keeps_the_vanilla_body_and_logs_the_step_that_stopped_it() {
    let mut h = host();
    h.bodies.assets.switch_on_for_tests();
    let gate = confirmed();

    // The game does not know the set and Backlot cannot publish it.
    h.native_action(0, &gate);
    assert_eq!(h.native_label(0), QUEUED);
    assert_eq!(player_status(&h), BodyStatus::Loading);
    assert!(h.first_use_active(0));
    h.native_action(0, &gate);
    assert_eq!(h.native_label(0), "Actor busy");
    drive(&mut h, &gate, 4);
    assert_eq!(h.native_label(0), NO_ROUTE);
    assert_eq!(
        player_status(&h),
        BodyStatus::Fallback(Fallback::RegisterFailed(NO_ROUTE))
    );
    assert!(h.bodies.assets.loader.is_idle());

    // Something else put the textures in the game. That proves no drawable.
    h.bridge.ours = Some(StreamedTextureStatus::Loaded);
    h.native_action(0, &gate);
    drive(&mut h, &gate, 4);
    assert_eq!(h.native_label(0), UNPROVEN);

    // A lookup that cannot tell stock from absent decides nothing.
    h.bridge.stock = None;
    h.native_action(0, &gate);
    drive(&mut h, &gate, 4);
    assert_eq!(h.native_label(0), "Texture controls inconclusive");

    // A set the host device no longer serves is not a first use at all.
    h.vfs_snapshot = Arc::new(VfsMountSnapshot::default());
    h.native_action(0, &gate);
    assert_eq!(h.native_label(0), native_mesh::NO_WEARER);

    assert_eq!(h.bridge.writes, 0, "no actor write on any failed registration");
    assert!(h.bodies.assets.loader.counters().fallbacks >= 3);
}

#[test]
fn a_tripped_gate_or_a_lost_actor_ends_first_use_without_a_call() {
    let mut h = host();
    h.bodies.assets.switch_on_for_tests();
    let gate = confirmed();
    h.native_action(0, &gate);
    assert_eq!(h.native_label(0), QUEUED);
    let key = h.first_use_target(0).unwrap();
    gate.trip();
    let lookups = h.bridge.lookups.get();
    drive(&mut h, &gate, 20);
    assert_eq!(h.bridge.lookups.get(), lookups);
    assert_eq!(h.bridge.writes, 0);
    assert_eq!(
        h.bodies.assets.loader.status(key),
        BodyStatus::Fallback(Fallback::GateTripped),
        "nothing was written, so nothing is unresolved"
    );
    h.native_action(0, &gate);
    assert_eq!(h.native_label(0), "Story Mode required");

    // A fresh session: the actor is replaced while its request is queued.
    let mut h = host();
    h.bodies.assets.switch_on_for_tests();
    let gate = confirmed();
    h.native_action(0, &gate);
    let key = h.first_use_target(0).unwrap();
    let player = h.main_snapshot.player_handle;
    h.bridge.mock.set_actor_native_binding(player, 202, 1);
    drive(&mut h, &gate, 3);
    assert_eq!(
        h.bodies.assets.loader.status(key),
        BodyStatus::Fallback(Fallback::ActorLost)
    );
    assert_eq!(h.bridge.writes, 0);
    assert_eq!(h.bridge.slot_reads.get(), 0);
}

#[test]
fn the_route_reports_only_what_rdr2_can_show() {
    let mut h = host();
    h.bodies.assets.switch_on_for_tests();
    let gate = confirmed();
    let set = BodySetId::from_hex(IDENTITY).unwrap();
    let key = h.first_use_target(0).unwrap();
    h.bridge.ours = Some(StreamedTextureStatus::Registered);
    let mut route = Rdr2Route {
        host: &mut h,
        gate: &gate,
    };
    assert_eq!(route.stage(set), Ok(28), "four seven-byte fixtures");
    assert_eq!(
        route.observe_set(set),
        SetEvidence {
            host_staged: true,
            source_read: Fact::Unknown,
            catalog_known: Fact::Unknown,
            controls_ok: Fact::Yes,
        }
    );
    assert_eq!(route.register(set), Step::Failed(UNPROVEN));
    assert_eq!(route.bind(set, key), Step::Failed(UNPROVEN));
    assert_eq!(route.observe_actor(set, key), ActorEvidence::default());
    assert!(route.actor_alive(key));
    assert!(!route.actor_alive(ActorKey {
        incarnation: 7,
        ..key
    }));
    assert_eq!(
        route.stage(BodySetId([7; 32])),
        Err("Package unavailable")
    );
    assert_eq!(h.bridge.writes, 0);
}
