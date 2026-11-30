//! Wait-free SPSC triple buffer for cross-thread skeleton and DX12 overlay frame publication.
//!
//! Producer (simulation/script fiber) writes into an exclusive back buffer and atomically swaps
//! it into `shared` with the dirty bit set. Consumer (render / `crSkeleton::Update` worker) swaps
//! the latest clean/dirty slot in O(1) without ever locking or waiting on the producer.

#![allow(unsafe_code)]

use core::{
    cell::UnsafeCell,
    fmt,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
};

const INDEX_MASK: u8 = 0b0000_0011;
const DIRTY_BIT: u8 = 0b0000_0100;

struct AtomicFlagReset<'a>(&'a AtomicBool);

impl Drop for AtomicFlagReset<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Lock-free / wait-free single-producer single-consumer triple buffer.
///
/// Uses atomic single-slot ownership guards (`producer_busy` / `consumer_busy`) so safe callers
/// cannot accidentally create mutable aliasing even if invoked from unexpected threads.
pub struct TripleBuffer<T> {
    slots: [UnsafeCell<T>; 3],
    shared: AtomicU8,
    producer_idx: AtomicU8,
    consumer_idx: AtomicU8,
    has_published: AtomicBool,
    producer_busy: AtomicBool,
    consumer_busy: AtomicBool,
}

// SAFETY: Every slot index in `{0, 1, 2}` is strictly partitioned between `producer_idx`,
// `shared`, and `consumer_idx`, and access to producer/consumer slots is mutually guarded.
unsafe impl<T: Send> Send for TripleBuffer<T> {}
// SAFETY: `T: Send` safely crosses producer/consumer threads via acquire-release swaps on `shared`.
unsafe impl<T: Send> Sync for TripleBuffer<T> {}

impl<T> fmt::Debug for TripleBuffer<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TripleBuffer")
            .field("has_published", &self.has_published.load(Ordering::Relaxed))
            .field("shared", &self.shared.load(Ordering::Relaxed))
            .field("producer_idx", &self.producer_idx.load(Ordering::Relaxed))
            .field("consumer_idx", &self.consumer_idx.load(Ordering::Relaxed))
            .finish()
    }
}

impl<T: Default> Default for TripleBuffer<T> {
    fn default() -> Self {
        Self::new(T::default)
    }
}

impl<T> TripleBuffer<T> {
    /// Construct a new triple buffer initialized via `init`.
    pub fn new(mut init: impl FnMut() -> T) -> Self {
        Self {
            slots: [
                UnsafeCell::new(init()),
                UnsafeCell::new(init()),
                UnsafeCell::new(init()),
            ],
            shared: AtomicU8::new(1),
            producer_idx: AtomicU8::new(0),
            consumer_idx: AtomicU8::new(2),
            has_published: AtomicBool::new(false),
            producer_busy: AtomicBool::new(false),
            consumer_busy: AtomicBool::new(false),
        }
    }

    /// Returns `true` once at least one frame has been published.
    pub fn has_published(&self) -> bool {
        self.has_published.load(Ordering::Acquire)
    }

    /// Mutate the producer's exclusive back buffer and publish it atomically.
    ///
    /// Returns `false` if another producer invocation is simultaneously active on another thread.
    pub fn publish_with(&self, f: impl FnOnce(&mut T)) -> bool {
        if self
            .producer_busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return false;
        }
        let _guard = AtomicFlagReset(&self.producer_busy);

        let p = self.producer_idx.load(Ordering::Acquire) & INDEX_MASK;
        // SAFETY: `p` is exclusively owned by the active producer and disjoint from `shared` / `consumer_idx`.
        let slot_mut = unsafe { &mut *self.slots[p as usize].get() };
        f(slot_mut);

        let prev = self.shared.swap(p | DIRTY_BIT, Ordering::AcqRel);
        self.producer_idx.store(prev & INDEX_MASK, Ordering::Release);
        self.has_published.store(true, Ordering::Release);
        true
    }

    /// Read the latest published frame on the consumer side without blocking.
    ///
    /// Passes `(&T, is_fresh)` where `is_fresh` is `true` if a new frame was swapped in since the
    /// previous consume call. Returns `None` only if another consumer invocation is concurrently active.
    pub fn consume_latest<R>(&self, f: impl FnOnce(&T, bool) -> R) -> Option<R> {
        if self
            .consumer_busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return None;
        }
        let _guard = AtomicFlagReset(&self.consumer_busy);

        let mut c = self.consumer_idx.load(Ordering::Acquire) & INDEX_MASK;
        let mut fresh = false;
        if (self.shared.load(Ordering::Acquire) & DIRTY_BIT) != 0 {
            let prev = self.shared.swap(c, Ordering::AcqRel);
            c = prev & INDEX_MASK;
            self.consumer_idx.store(c, Ordering::Release);
            fresh = true;
        }

        // SAFETY: `c` is exclusively owned by the consumer and synchronized via `AcqRel` swap.
        let slot_ref = unsafe { &*self.slots[c as usize].get() };
        Some(f(slot_ref, fresh))
    }
}
