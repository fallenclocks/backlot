use std::{
    cell::Cell,
    marker::PhantomData,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex, MutexGuard, TryLockError,
    },
};

use crate::types::WorldSnapshot;

const INDEX_MASK: u8 = 0b0011;
const FRESH_BIT: u8 = 0b0100;

fn try_lock_recover<'a>(slot: &'a Mutex<WorldSnapshot>, label: &str) -> MutexGuard<'a, WorldSnapshot> {
    match slot.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => panic!("triple buffer invariant violated: {label}"),
    }
}

#[derive(Debug)]
struct TripleBufferInner {
    slots: [Mutex<WorldSnapshot>; 3],
    /// Bits 0..=1: index of the middle (ready) slot; Bit 2: set when a new snapshot was published.
    ready: AtomicU8,
}

/// Producer half of a zero-allocation, disjoint-slot triple-buffered `WorldSnapshot`.
/// Held by the main simulation tick to publish snapshots to off-thread `backlot-cast` workers.
#[derive(Debug)]
pub struct SnapshotWriter {
    inner: Arc<TripleBufferInner>,
    write_idx: u8,
    _not_sync: PhantomData<Cell<()>>,
}

/// Consumer half of a zero-allocation, disjoint-slot triple-buffered `WorldSnapshot`.
/// Held by off-thread `backlot-cast` workers.
#[derive(Debug)]
pub struct SnapshotReader {
    inner: Arc<TripleBufferInner>,
    read_idx: u8,
    _not_sync: PhantomData<Cell<()>>,
}

/// Construct a pre-allocated triple-buffered snapshot pair (`SnapshotWriter`, `SnapshotReader`).
/// Because writer, reader, and ready indices are always a disjoint permutation of `{0, 1, 2}`,
/// neither side ever contends on the same slot mutex.
pub fn triple_buffered_snapshot(
    actor_cap: usize,
    bone_cap: usize,
    anchor_cap: usize,
    witness_cap: usize,
) -> (SnapshotWriter, SnapshotReader) {
    let inner = Arc::new(TripleBufferInner {
        slots: [
            Mutex::new(WorldSnapshot::with_capacity(
                actor_cap,
                bone_cap,
                anchor_cap,
                witness_cap,
            )),
            Mutex::new(WorldSnapshot::with_capacity(
                actor_cap,
                bone_cap,
                anchor_cap,
                witness_cap,
            )),
            Mutex::new(WorldSnapshot::with_capacity(
                actor_cap,
                bone_cap,
                anchor_cap,
                witness_cap,
            )),
        ],
        ready: AtomicU8::new(1), // write = 0, ready = 1, read = 2
    });

    (
        SnapshotWriter {
            inner: Arc::clone(&inner),
            write_idx: 0,
            _not_sync: PhantomData,
        },
        SnapshotReader {
            inner,
            read_idx: 2,
            _not_sync: PhantomData,
        },
    )
}

impl SnapshotWriter {
    /// Populate the writer's exclusive slot in-place and atomically publish it.
    pub fn write_and_publish<F>(&mut self, populate: F)
    where
        F: FnOnce(&mut WorldSnapshot),
    {
        {
            let mut guard = try_lock_recover(
                &self.inner.slots[self.write_idx as usize],
                "writer slot contended",
            );
            guard.clear_in_place();
            populate(&mut guard);
        }

        let prev = self
            .inner
            .ready
            .swap(self.write_idx | FRESH_BIT, Ordering::AcqRel);
        self.write_idx = prev & INDEX_MASK;
    }
}

impl SnapshotReader {
    /// Swap in the latest published snapshot if available, returning `true` if a fresh frame arrived.
    pub fn refresh(&mut self) -> bool {
        let current = self.inner.ready.load(Ordering::Acquire);
        if (current & FRESH_BIT) == 0 {
            return false;
        }
        let prev = self.inner.ready.swap(self.read_idx, Ordering::AcqRel);
        self.read_idx = prev & INDEX_MASK;
        true
    }

    /// Borrow the reader's exclusive snapshot slot without blocking the writer.
    pub fn with_snapshot<R, F>(&self, f: F) -> R
    where
        F: FnOnce(&WorldSnapshot) -> R,
    {
        let guard = try_lock_recover(
            &self.inner.slots[self.read_idx as usize],
            "reader slot contended",
        );
        f(&guard)
    }
}
