use super::mock::{MockBodyGame, MockScript, ReadOn};
use super::*;
use crate::safety_gate::SessionProbe;

const A: BodySetId = BodySetId([0xa1; 32]);
const B: BodySetId = BodySetId([0xb2; 32]);

fn actor(n: u32) -> ActorKey {
    ActorKey {
        handle: EntityHandle::new(n, 1),
        incarnation: 100 + u64::from(n),
    }
}

fn confirmed() -> SafetyGate {
    let gate = SafetyGate::new(1);
    gate.observe(SessionProbe::SinglePlayer, false);
    gate
}

fn on() -> LoadSettings {
    LoadSettings {
        enabled: true,
        ..LoadSettings::DEFAULT
    }
}

/// A game with two packages and two actors, and a loader with both staged.
fn world(settings: LoadSettings) -> (BodyLoader, MockBodyGame) {
    let mut game = MockBodyGame::new();
    assert!(game.add_package(A, 1 << 20) && game.add_package(B, 1 << 20));
    assert!(game.add_actor(actor(1)) && game.add_actor(actor(2)));
    let mut loader = BodyLoader::new(settings);
    if settings.enabled {
        loader.stage(&mut game, A, 0).unwrap();
        loader.stage(&mut game, B, 0).unwrap();
    }
    (loader, game)
}

fn run(loader: &mut BodyLoader, game: &mut MockBodyGame, gate: &SafetyGate, ticks: std::ops::Range<u64>) {
    for tick in ticks {
        let before = game.calls.mutating();
        loader.tick(game, gate, tick);
        assert!(
            game.calls.mutating() - before <= 1,
            "more than one mutating step on tick {tick}"
        );
    }
}

fn kinds(loader: &mut BodyLoader) -> Vec<EventKind> {
    let mut out = Vec::new();
    loader.drain_events(|e| out.push(e.kind));
    out
}

#[test]
fn off_is_the_default_and_makes_no_adapter_call() {
    assert!(!LoadSettings::default().enabled);
    let (mut loader, mut game) = world(LoadSettings::default());
    let gate = confirmed();
    assert_eq!(loader.stage(&mut game, A, 0), Err(Fallback::Disabled));
    assert_eq!(
        loader.request_bind(A, actor(1), &gate, 0),
        Err(Fallback::Disabled)
    );
    run(&mut loader, &mut game, &gate, 1..50);
    assert_eq!(game.calls, Default::default());
    assert_eq!(loader.status(actor(1)), BodyStatus::Vanilla);
    assert_eq!(
        kinds(&mut loader),
        [EventKind::Fallback(Fallback::Disabled); 2]
    );
    assert_eq!(Fallback::Disabled.reason(), "Native bodies are off");
}

#[test]
fn lifecycle_runs_in_order_and_ends_with_nothing_left() {
    let (mut loader, mut game) = world(LoadSettings {
        prefetch: false,
        ..on()
    });
    game.script = MockScript {
        register_ticks: 3,
        bind_ticks: 2,
        restore_ticks: 1,
        ..MockScript::HAPPY
    };
    let gate = confirmed();
    run(&mut loader, &mut game, &gate, 1..5);
    assert_eq!(game.calls.game(), 0, "nothing registers before first use");

    loader.request_bind(A, actor(1), &gate, 5).unwrap();
    assert_eq!(loader.status(actor(1)), BodyStatus::Loading);
    assert_eq!(game.writes(actor(1)), 0, "a request alone writes nothing");
    run(&mut loader, &mut game, &gate, 5..20);
    assert_eq!(loader.status(actor(1)), BodyStatus::Native);
    assert_eq!(loader.set_status(A), SetStatus::Registered);
    assert_eq!(loader.set_status(B), SetStatus::Staged);
    assert_eq!(game.wearing(actor(1)), Some(A));
    assert_eq!(game.wearing(actor(2)), None, "the other actor is untouched");
    assert_eq!(loader.references(A), 1);

    assert!(loader.request_restore(actor(1), 20));
    assert!(loader.request_release(A));
    run(&mut loader, &mut game, &gate, 20..30);
    assert_eq!(loader.status(actor(1)), BodyStatus::Vanilla);
    assert_eq!(loader.set_status(A), SetStatus::Absent);
    assert_eq!(game.wearing(actor(1)), None);
    assert!(!game.published(A) && !game.staged(A));
    assert!(loader.is_idle());

    assert_eq!(
        kinds(&mut loader),
        [
            EventKind::Staged,
            EventKind::Staged,
            EventKind::RegisterStarted,
            EventKind::Registered,
            EventKind::BindStarted,
            EventKind::Bound,
            EventKind::RestoreStarted,
            EventKind::Restored,
            EventKind::Released,
        ]
    );
}

#[test]
fn prefetch_registers_before_the_first_request() {
    let (mut loader, mut game) = world(on());
    let gate = confirmed();
    run(&mut loader, &mut game, &gate, 1..4);
    assert_eq!(loader.set_status(A), SetStatus::Registered);
    assert_eq!(loader.set_status(B), SetStatus::Registered);
    loader.request_bind(B, actor(2), &gate, 4).unwrap();
    run(&mut loader, &mut game, &gate, 4..5);
    assert_eq!(loader.status(actor(2)), BodyStatus::Native, "bound on the next tick");
}

#[test]
fn nothing_reaches_the_game_before_confirmation() {
    let (mut loader, mut game) = world(on());
    let gate = SafetyGate::new(30);
    for _ in 0..29 {
        gate.observe(SessionProbe::SinglePlayer, false);
    }
    assert_eq!(
        loader.request_bind(A, actor(1), &gate, 1),
        Err(Fallback::GateClosed)
    );
    run(&mut loader, &mut game, &gate, 1..100);
    assert_eq!(game.calls.game(), 0);
    gate.observe(SessionProbe::SinglePlayer, false);
    run(&mut loader, &mut game, &gate, 100..103);
    assert_eq!(loader.set_status(A), SetStatus::Registered);

    // Losing the proof pauses the loader. It does not trip it.
    gate.observe(SessionProbe::Unknown, false);
    let before = game.calls;
    loader.request_bind(A, actor(1), &gate, 103).unwrap_err();
    run(&mut loader, &mut game, &gate, 103..120);
    assert_eq!(game.calls, before);
}

#[test]
fn a_tripped_gate_makes_zero_calls_and_keeps_unfinished_work_visible() {
    let (mut loader, mut game) = world(on());
    let gate = confirmed();
    loader.request_bind(A, actor(1), &gate, 1).unwrap();
    run(&mut loader, &mut game, &gate, 1..6);
    assert_eq!(loader.status(actor(1)), BodyStatus::Native);
    loader.request_bind(B, actor(2), &gate, 6).unwrap();
    game.script.bind_ticks = 50;
    run(&mut loader, &mut game, &gate, 6..8);
    kinds(&mut loader);

    gate.trip();
    let before = game.calls.game();
    run(&mut loader, &mut game, &gate, 8..200);
    assert_eq!(game.calls.game(), before, "no call after the trip, cleanup included");
    assert_eq!(game.calls.abandon, 1);
    assert_eq!(game.wearing(actor(1)), Some(A), "no restore was attempted");
    for key in [actor(1), actor(2)] {
        assert_eq!(
            loader.status(key),
            BodyStatus::Unresolved("Safety gate tripped")
        );
    }
    assert_eq!(loader.set_status(A), SetStatus::Abandoned);
    assert!(!loader.is_idle());
    assert_eq!(loader.unresolved(), 4);
    assert!(kinds(&mut loader).ends_with(&[EventKind::Abandoned]));
    assert_eq!(
        loader.request_bind(A, actor(1), &gate, 200),
        Err(Fallback::GateTripped)
    );
    assert!(!loader.request_restore(actor(3), 200));
    assert_eq!(loader.stage(&mut game, A, 200), Err(Fallback::GateTripped));
    assert_eq!(game.calls.game(), before);
}

#[test]
fn a_failed_registration_writes_to_no_actor_and_withdraws_the_set() {
    for (script, expected) in [
        (
            MockScript {
                register_error: Some("No route"),
                ..MockScript::HAPPY
            },
            Fallback::RegisterFailed("No route"),
        ),
        (
            MockScript {
                controls_ok: Fact::Unknown,
                ..MockScript::HAPPY
            },
            Fallback::ControlsInconclusive,
        ),
        (
            MockScript {
                catalog_known: Fact::No,
                ..MockScript::HAPPY
            },
            Fallback::NotInCatalog,
        ),
        (
            MockScript {
                register_ticks: 10_000,
                ..MockScript::HAPPY
            },
            Fallback::RegisterTimedOut,
        ),
    ] {
        let (mut loader, mut game) = world(LoadSettings {
            prefetch: false,
            register_deadline_ticks: 20,
            ..on()
        });
        game.script = script;
        let gate = confirmed();
        loader.request_bind(A, actor(1), &gate, 1).unwrap();
        run(&mut loader, &mut game, &gate, 1..40);
        assert_eq!(loader.status(actor(1)), BodyStatus::Fallback(expected));
        assert_eq!(loader.set_status(A), SetStatus::Failed(expected));
        assert_eq!(game.calls.bind, 0, "{expected:?}");
        assert_eq!(game.writes(actor(1)), 0);
        assert_eq!(game.calls.release, 1, "whatever was published is withdrawn");
        assert!(!game.published(A));
        assert!(loader.is_idle());
        assert_eq!(
            loader.request_bind(A, actor(2), &gate, 40),
            Err(expected),
            "a failed set refuses later requests with the same reason"
        );
        // Staging again is the retry.
        game.script = MockScript::HAPPY;
        loader.stage(&mut game, A, 41).unwrap();
        loader.request_bind(A, actor(1), &gate, 41).unwrap();
        run(&mut loader, &mut game, &gate, 41..45);
        assert_eq!(loader.status(actor(1)), BodyStatus::Native);
    }
}

#[test]
fn a_bind_that_cannot_be_proved_is_undone() {
    for (script, expected) in [
        (
            MockScript {
                bind_error: Some("Actor busy"),
                ..MockScript::HAPPY
            },
            Fallback::BindFailed("Actor busy"),
        ),
        (
            MockScript {
                partial_bind: true,
                ..MockScript::HAPPY
            },
            Fallback::IncompleteBind,
        ),
        (
            MockScript {
                disturb_other_slots: true,
                ..MockScript::HAPPY
            },
            Fallback::OtherSlotsChanged,
        ),
        (
            MockScript {
                bystander_unchanged: Fact::No,
                ..MockScript::HAPPY
            },
            Fallback::BystanderChanged,
        ),
        (
            MockScript {
                read_on: ReadOn::Never,
                ..MockScript::HAPPY
            },
            Fallback::SourceNotRead,
        ),
        (
            MockScript {
                bind_ticks: 10_000,
                ..MockScript::HAPPY
            },
            Fallback::BindTimedOut,
        ),
    ] {
        let (mut loader, mut game) = world(LoadSettings {
            bind_deadline_ticks: 20,
            ..on()
        });
        game.script = script;
        let gate = confirmed();
        loader.request_bind(A, actor(1), &gate, 1).unwrap();
        run(&mut loader, &mut game, &gate, 1..40);
        assert_eq!(loader.status(actor(1)), BodyStatus::Fallback(expected));
        assert_eq!(game.wearing(actor(1)), None, "{expected:?} left a body applied");
        assert!(game.calls.restore >= 1);
        assert_eq!(loader.references(A), 0);
        assert_eq!(game.writes(actor(2)), 0);
    }
}

#[test]
fn a_lazy_source_read_counts_once_the_actor_draws_the_set() {
    let (mut loader, mut game) = world(on());
    game.script.read_on = ReadOn::Bind;
    let gate = confirmed();
    loader.request_bind(A, actor(1), &gate, 1).unwrap();
    run(&mut loader, &mut game, &gate, 1..6);
    assert_eq!(loader.status(actor(1)), BodyStatus::Native);
}

#[test]
fn a_set_is_released_only_after_its_last_actor() {
    let (mut loader, mut game) = world(on());
    let gate = confirmed();
    loader.request_bind(A, actor(1), &gate, 1).unwrap();
    loader.request_bind(A, actor(2), &gate, 1).unwrap();
    run(&mut loader, &mut game, &gate, 1..8);
    assert_eq!(loader.references(A), 2);
    assert!(loader.request_release(A));
    run(&mut loader, &mut game, &gate, 8..20);
    assert_eq!(game.calls.release, 0, "still worn by two actors");
    loader.request_restore(actor(1), 20);
    run(&mut loader, &mut game, &gate, 20..30);
    assert_eq!(game.calls.release, 0, "still worn by one actor");
    assert_eq!(game.wearing(actor(2)), Some(A));
    loader.request_restore(actor(2), 30);
    run(&mut loader, &mut game, &gate, 30..40);
    assert_eq!(game.calls.release, 1);
    assert_eq!(loader.set_status(A), SetStatus::Absent);
    assert_eq!(loader.set_status(B), SetStatus::Registered);
}

#[test]
fn switching_sets_goes_through_the_original_each_time() {
    let (mut loader, mut game) = world(on());
    game.script.restore_ticks = 2;
    let gate = confirmed();
    loader.request_bind(A, actor(1), &gate, 1).unwrap();
    run(&mut loader, &mut game, &gate, 1..6);
    loader.request_bind(B, actor(1), &gate, 6).unwrap();
    assert_eq!(loader.status(actor(1)), BodyStatus::Restoring);
    assert_eq!(loader.references(A), 1);
    assert_eq!(loader.references(B), 1);
    loader.tick(&mut game, &gate, 6);
    loader.tick(&mut game, &gate, 7);
    loader.tick(&mut game, &gate, 8);
    assert_eq!(game.wearing(actor(1)), None, "original first");
    run(&mut loader, &mut game, &gate, 9..12);
    assert_eq!(loader.status(actor(1)), BodyStatus::Native);
    assert_eq!(game.wearing(actor(1)), Some(B));
    loader.request_restore(actor(1), 12);
    run(&mut loader, &mut game, &gate, 12..20);
    assert_eq!(game.wearing(actor(1)), None);
    assert_eq!(loader.status(actor(1)), BodyStatus::Vanilla);
    // Asking for the set an actor already wears changes nothing.
    loader.request_bind(A, actor(2), &gate, 20).unwrap();
    run(&mut loader, &mut game, &gate, 20..23);
    let writes = game.writes(actor(2));
    loader.request_bind(A, actor(2), &gate, 23).unwrap();
    run(&mut loader, &mut game, &gate, 23..30);
    assert_eq!(game.writes(actor(2)), writes);
}

#[test]
fn a_lost_or_replaced_actor_receives_no_write() {
    let (mut loader, mut game) = world(on());
    let gate = confirmed();
    loader.request_bind(A, actor(1), &gate, 1).unwrap();
    run(&mut loader, &mut game, &gate, 1..6);
    // The game replaces the actor and reuses the handle.
    game.remove_actor(actor(1));
    let reused = ActorKey {
        incarnation: 999,
        ..actor(1)
    };
    assert!(game.add_actor(reused));
    run(&mut loader, &mut game, &gate, 6..12);
    assert_eq!(
        loader.status(actor(1)),
        BodyStatus::Fallback(Fallback::ActorLost)
    );
    assert_eq!(game.writes(reused), 0, "the new actor on that handle is untouched");
    assert_eq!(loader.status(reused), BodyStatus::Vanilla);
    assert_eq!(loader.references(A), 0);

    // An actor that disappears while it is still queued just falls back.
    let binds = game.calls.bind;
    loader.request_bind(A, actor(2), &gate, 12).unwrap();
    game.remove_actor(actor(2));
    run(&mut loader, &mut game, &gate, 12..14);
    assert_eq!(
        loader.status(actor(2)),
        BodyStatus::Fallback(Fallback::ActorLost)
    );
    assert_eq!(game.calls.bind, binds);
}

#[test]
fn turning_the_switch_off_restores_then_withdraws() {
    let (mut loader, mut game) = world(on());
    let gate = confirmed();
    loader.request_bind(A, actor(1), &gate, 1).unwrap();
    run(&mut loader, &mut game, &gate, 1..6);
    loader.request_bind(B, actor(2), &gate, 6).unwrap();
    game.script.bind_ticks = 100;
    loader.tick(&mut game, &gate, 6);
    game.script.bind_ticks = 0;

    loader.set_enabled(false);
    run(&mut loader, &mut game, &gate, 7..20);
    for key in [actor(1), actor(2)] {
        assert_eq!(loader.status(key), BodyStatus::Fallback(Fallback::Disabled));
        assert_eq!(game.wearing(key), None);
    }
    assert!(!game.published(A) && !game.published(B));
    assert_eq!(loader.set_status(A), SetStatus::Staged, "host copy is kept");
    assert!(loader.is_idle());
    let before = game.calls;
    run(&mut loader, &mut game, &gate, 20..40);
    assert_eq!(game.calls, before, "off and idle means no calls");

    loader.set_enabled(true);
    run(&mut loader, &mut game, &gate, 40..44);
    assert_eq!(loader.set_status(A), SetStatus::Registered);
}

#[test]
fn an_unconfirmed_restore_stays_unresolved_until_it_is_retried() {
    let (mut loader, mut game) = world(on());
    let gate = confirmed();
    loader.request_bind(A, actor(1), &gate, 1).unwrap();
    run(&mut loader, &mut game, &gate, 1..6);
    game.script.restore_error = Some("Outfit pending");
    loader.request_restore(actor(1), 6);
    run(&mut loader, &mut game, &gate, 6..10);
    assert_eq!(
        loader.status(actor(1)),
        BodyStatus::Unresolved("Outfit pending")
    );
    assert_eq!(loader.references(A), 1, "the set stays while the actor may wear it");
    assert!(loader.request_release(A));
    run(&mut loader, &mut game, &gate, 10..20);
    assert_eq!(game.calls.release, 0);
    assert_eq!(
        loader.request_bind(B, actor(1), &gate, 20),
        Err(Fallback::Unresolved)
    );

    game.script.restore_error = None;
    game.script.restore_ticks = 10_000;
    assert!(loader.request_restore(actor(1), 20));
    run(&mut loader, &mut game, &gate, 20..200);
    assert_eq!(
        loader.status(actor(1)),
        BodyStatus::Unresolved("Restore timed out")
    );

    game.script.restore_ticks = 0;
    assert!(loader.request_restore(actor(1), 200));
    run(&mut loader, &mut game, &gate, 200..210);
    assert_eq!(loader.status(actor(1)), BodyStatus::Vanilla);
    assert_eq!(game.wearing(actor(1)), None);
    assert_eq!(game.calls.release, 1);
    assert_eq!(loader.unresolved(), 0);
}

#[test]
fn a_failed_release_leaves_the_set_visible() {
    let (mut loader, mut game) = world(on());
    let gate = confirmed();
    run(&mut loader, &mut game, &gate, 1..4);
    game.script.release_error = Some("Catalog busy");
    loader.request_release(A);
    run(&mut loader, &mut game, &gate, 4..8);
    assert_eq!(loader.set_status(A), SetStatus::Unresolved("Catalog busy"));
    assert!(!loader.is_idle());
    assert_eq!(
        loader.request_bind(A, actor(1), &gate, 8),
        Err(Fallback::Unresolved)
    );
    assert_eq!(loader.stage(&mut game, A, 8), Err(Fallback::Unresolved));
}

#[test]
fn the_budget_evicts_the_oldest_unused_set_and_then_refuses() {
    let mut game = MockBodyGame::new();
    let ids: Vec<BodySetId> = (1..=4).map(|n| BodySetId([n; 32])).collect();
    for id in &ids {
        game.add_package(*id, 40 << 20);
    }
    game.add_package(BodySetId([9; 32]), 65 << 20);
    game.add_actor(actor(1));
    let mut loader = BodyLoader::new(LoadSettings {
        prefetch: false,
        ..on()
    });
    let gate = confirmed();
    loader.stage(&mut game, ids[0], 0).unwrap();
    assert_eq!(loader.staged_bytes(), 40 << 20);
    // The second set does not fit beside the first, which nothing uses.
    loader.stage(&mut game, ids[1], 1).unwrap();
    assert_eq!(loader.set_status(ids[0]), SetStatus::Absent);
    assert!(!game.staged(ids[0]) && game.staged(ids[1]));
    assert_eq!(loader.staged_bytes(), 40 << 20);

    // A set an actor holds is never evicted.
    loader.request_bind(ids[1], actor(1), &gate, 2).unwrap();
    assert_eq!(loader.stage(&mut game, ids[2], 2), Err(Fallback::OverBudget));
    assert!(!game.staged(ids[2]), "a refused set is not left on the host");
    assert_eq!(loader.set_status(ids[1]), SetStatus::Staged);
    assert_eq!(
        loader.stage(&mut game, BodySetId([9; 32]), 3),
        Err(Fallback::OverBudget)
    );
    assert_eq!(
        loader.stage(&mut game, BodySetId([8; 32]), 3),
        Err(Fallback::StageFailed("Package unavailable"))
    );
    assert_eq!(
        loader.stage(&mut game, BodySetId::NONE, 3),
        Err(Fallback::NotStaged)
    );
    assert!(kinds(&mut loader).contains(&EventKind::Evicted));
}

#[test]
fn capacity_is_fixed_and_refusals_are_reasons_not_panics() {
    let mut game = MockBodyGame::new();
    game.add_package(A, 1);
    let mut loader = BodyLoader::new(LoadSettings {
        prefetch: false,
        ..on()
    });
    loader.stage(&mut game, A, 0).unwrap();
    let gate = confirmed();
    for n in 1..=MAX_ACTORS as u32 {
        game.add_actor(actor(n));
        loader.request_bind(A, actor(n), &gate, 0).unwrap();
    }
    assert_eq!(
        loader.request_bind(A, actor(99), &gate, 0),
        Err(Fallback::NoCapacity)
    );
    assert_eq!(
        loader.request_bind(A, ActorKey { incarnation: 0, ..actor(1) }, &gate, 0),
        Err(Fallback::InvalidActor)
    );
    assert_eq!(
        loader.request_bind(B, actor(1), &gate, 0),
        Err(Fallback::NotStaged)
    );
    // A queued request that is withdrawn before any write just disappears.
    assert!(loader.request_restore(actor(1), 0));
    assert_eq!(loader.status(actor(1)), BodyStatus::Vanilla);
    assert_eq!(game.calls.game(), 0);
}

#[test]
fn a_host_can_skip_ticks_exactly_when_nothing_is_in_flight() {
    let (mut loader, mut game) = world(LoadSettings {
        prefetch: false,
        ..on()
    });
    let gate = confirmed();
    assert!(!loader.needs_tick(), "staged sets alone wait for first use");
    assert_eq!(loader.pending_events(), 2);
    loader.request_bind(A, actor(1), &gate, 1).unwrap();
    assert!(loader.needs_tick());
    run(&mut loader, &mut game, &gate, 1..6);
    assert!(loader.needs_tick(), "a bound actor can still be lost");
    game.script.bind_error = Some("Actor busy");
    loader.request_bind(B, actor(2), &gate, 6).unwrap();
    run(&mut loader, &mut game, &gate, 6..12);
    assert_eq!(
        loader.status(actor(2)),
        BodyStatus::Fallback(Fallback::BindFailed("Actor busy"))
    );
    loader.request_restore(actor(1), 12);
    loader.request_release(A);
    loader.request_release(B);
    run(&mut loader, &mut game, &gate, 12..20);
    assert!(!loader.needs_tick() && loader.is_idle());
    let before = game.calls;
    run(&mut loader, &mut game, &gate, 20..30);
    assert_eq!(game.calls, before);

    // Prefetch is work: a staged set is waiting to be registered.
    let (mut loader, mut game) = world(on());
    assert!(loader.needs_tick());
    loader.set_enabled(false);
    assert!(!loader.needs_tick());
    loader.set_enabled(true);
    loader.request_bind(A, actor(1), &gate, 1).unwrap();
    gate.trip();
    assert!(loader.needs_tick(), "the trip still has to be seen once");
    loader.tick(&mut game, &gate, 1);
    assert!(!loader.needs_tick());
}

#[test]
fn the_event_ring_drops_the_oldest_and_counts_them() {
    let (mut loader, _game) = world(LoadSettings::default());
    let gate = confirmed();
    for tick in 0..(MAX_EVENTS as u64 + 5) {
        let _ = loader.request_bind(A, actor(1), &gate, tick);
    }
    assert_eq!(loader.counters().dropped_events, 5);
    let mut ticks = Vec::new();
    loader.drain_events(|e| ticks.push(e.tick));
    assert_eq!(ticks.len(), MAX_EVENTS);
    assert_eq!(ticks[0], 5);
    assert!(ticks.windows(2).all(|w| w[0] + 1 == w[1]));
}

#[test]
fn identities_parse_strictly_and_never_print_the_incarnation() {
    let hex = "0123456789abcdef".repeat(4);
    let id = BodySetId::from_hex(&hex).unwrap();
    assert_eq!(&id.short_hex(), b"0123456789");
    assert_eq!(format!("{id:?}"), "BodySetId(0123456789)");
    assert!(BodySetId::from_hex(&hex.to_uppercase()).is_none());
    assert!(BodySetId::from_hex(&hex[1..]).is_none());
    assert!(BodySetId::from_hex(&"0".repeat(64)).is_none());
    let key = ActorKey {
        handle: EntityHandle::new(7, 3),
        incarnation: 0xdead_beef,
    };
    let shown = format!("{key:?}");
    assert!(shown.contains("raw: 7") && !shown.contains("3735928559"));
}

/// The script thread may not block or allocate. Everything outside the tests
/// and the mock has to stay free of the types that do.
#[test]
fn the_loader_source_has_no_blocking_or_heap_types() {
    let source = include_str!("../body_loading.rs");
    for banned in [
        "Mutex", "RwLock", "Condvar", "std::fs", "std::thread", "Vec<", "Box<", "String",
        "format!", "HashMap", "BTreeMap", "Arc<", "Rc<",
    ] {
        assert!(
            !source.contains(banned),
            "body_loading.rs must not use {banned}"
        );
    }
}
