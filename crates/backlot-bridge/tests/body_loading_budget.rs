//! Offline budget check for the body-loading lifecycle.
//!
//! The script thread may not allocate or block, and a scene has 1.4 ms of CPU
//! at p95. This test drives the loader through its whole lifecycle against the
//! headless game and fails if a tick or a request allocates, or if the loader
//! takes more than one percent of the scene budget at p95.
//!
//! Run with `--nocapture` to print the measured tick times. They describe the
//! machine that ran the test and are offline-only.
#![cfg(feature = "mock")]
// The counting allocator is the only way to observe allocations from a test.
#![allow(unsafe_code)]

use backlot_bridge::body_loading::mock::{MockBodyGame, MockScript};
use backlot_bridge::body_loading::{
    ActorKey, BodyLoader, BodySetId, BodyStatus, LoadSettings, SetStatus,
};
use backlot_bridge::{EntityHandle, SafetyGate, SessionProbe};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static MEASURING: Cell<bool> = const { Cell::new(false) };
}

struct Counting;

impl Counting {
    fn count() {
        if MEASURING.try_with(Cell::get).unwrap_or(false) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
    }
}

// SAFETY: every call is forwarded unchanged to the system allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        Self::count();
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        Self::count();
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// One percent of the approved 1.4 ms scene budget.
const LOADER_P95_LIMIT_NS: u64 = 14_000;
const CYCLES: u64 = 2_000;
const TICKS_PER_CYCLE: u64 = 40;

fn actor(n: u32) -> ActorKey {
    ActorKey {
        handle: EntityHandle::new(n, 1),
        incarnation: 100 + u64::from(n),
    }
}

#[test]
fn a_full_lifecycle_never_allocates_and_stays_inside_the_scene_budget() {
    const A: BodySetId = BodySetId([0xa1; 32]);
    const B: BodySetId = BodySetId([0xb2; 32]);
    let mut game = MockBodyGame::new();
    assert!(game.add_package(A, 1 << 20) && game.add_package(B, 1 << 20));
    assert!(game.add_actor(actor(1)) && game.add_actor(actor(2)));
    game.script = MockScript {
        register_ticks: 3,
        bind_ticks: 2,
        restore_ticks: 2,
        ..MockScript::HAPPY
    };
    let gate = SafetyGate::new(1);
    gate.observe(SessionProbe::SinglePlayer, false);
    let mut loader = BodyLoader::new(LoadSettings {
        enabled: true,
        ..LoadSettings::DEFAULT
    });
    // Staging is the cold path and may allocate in a real adapter.
    loader.stage(&mut game, A, 0).unwrap();
    loader.stage(&mut game, B, 0).unwrap();
    let mut samples: Vec<u64> = Vec::with_capacity((CYCLES * TICKS_PER_CYCLE) as usize);
    let mut events = 0u64;
    let mut native_ticks = 0u64;

    MEASURING.with(|m| m.set(true));
    let mut tick = 1u64;
    for cycle in 0..CYCLES {
        for step in 0..TICKS_PER_CYCLE {
            // Player A, then player B, both back to original. The second actor
            // rides along on A, and every fifth cycle the off switch flips.
            match step {
                0 => {
                    loader.set_enabled(true);
                    let _ = loader.request_bind(A, actor(1), &gate, tick);
                    let _ = loader.request_bind(A, actor(2), &gate, tick);
                }
                12 => {
                    let _ = loader.request_bind(B, actor(1), &gate, tick);
                }
                24 => {
                    loader.request_restore(actor(1), tick);
                    if cycle % 5 == 0 {
                        loader.set_enabled(false);
                    } else {
                        loader.request_restore(actor(2), tick);
                    }
                }
                _ => {}
            }
            let start = Instant::now();
            loader.tick(&mut game, &gate, tick);
            samples.push(start.elapsed().as_nanos() as u64);
            native_ticks += u64::from(loader.status(actor(1)) == BodyStatus::Native);
            loader.drain_events(|_| events += 1);
            tick += 1;
        }
    }
    MEASURING.with(|m| m.set(false));
    let allocations = ALLOCATIONS.load(Ordering::Relaxed);

    assert_eq!(allocations, 0, "the loader allocated on the script path");
    assert!(native_ticks > CYCLES, "the scenario never reached a native body");
    assert!(events > CYCLES * 8, "the scenario produced too few events");
    assert_eq!(loader.counters().dropped_events, 0);
    assert_eq!(loader.unresolved(), 0);
    assert_eq!(game.wearing(actor(1)), None);
    assert_ne!(loader.set_status(A), SetStatus::Absent);

    samples.sort_unstable();
    let at = |q: f64| samples[((samples.len() - 1) as f64 * q) as usize];
    let (median, p95, p99, worst) = (at(0.5), at(0.95), at(0.99), samples[samples.len() - 1]);
    println!(
        "body loader tick over {} ticks, {} steps: median {median} ns, p95 {p95} ns, p99 {p99} ns, worst {worst} ns, allocations {allocations}",
        samples.len(),
        loader.counters().steps,
    );
    assert!(
        p95 <= LOADER_P95_LIMIT_NS,
        "p95 {p95} ns is over one percent of the 1.4 ms scene budget"
    );
}
