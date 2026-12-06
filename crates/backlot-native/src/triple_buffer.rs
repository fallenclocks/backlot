//! Wait-free SPSC triple buffer and wait-free SPMC N-slot snapshot ring for cross-thread
//! skeleton and DX12 overlay frame publication.
//!
//! [`SpmcSnapshotRing`] supports unlimited concurrent wait-free readers (e.g., RAGE
//! `sysTaskManager` animation workers) with zero dropped frames and SEH-safe slot leasing:
//! consumers acquire a reader pin strictly **outside** `seh::try_seh` and release it **after**
//! `seh::try_seh` returns, so an access violation inside raw memory work can never wedge a lock
//! or leak a reader count.

#![allow(unsafe_code)]

use core::{
    cell::UnsafeCell,
    fmt,
    ops::Deref,
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering},
};

const INDEX_MASK: u8 = 0b0000_0011;
const DIRTY_BIT: u8 = 0b0000_0100;

/// High bit of each `SpmcSnapshotRing` slot state word indicating exclusive producer ownership.
const WRITER_BIT: u32 = 1u32 << 31;
const READER_MASK: u32 = !WRITER_BIT;

struct AtomicFlagReset<'a>(&'a AtomicBool);

impl Drop for AtomicFlagReset<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct WriterBitReset<'a>(&'a AtomicU32);

impl Drop for WriterBitReset<'_> {
    fn drop(&mut self) {
        self.0.fetch_and(!WRITER_BIT, Ordering::Release);
    }
}

/// Raw acquired slot lease for [`SpmcSnapshotRing`] that intentionally does **not** implement
/// `Drop`, allowing callers to acquire outside `seh::try_seh`, read inside `seh::try_seh`, and
/// release unconditionally after `seh::try_seh` returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpmcSlotLease {
    pub slot_index: usize,
    pub seq: u64,
}

/// RAII reader pin for [`SpmcSnapshotRing`].
///
/// Always acquire and drop this guard **outside** any `seh::try_seh` closure (MSVC `__except`
/// skips Rust `Drop` for locals inside `try_seh`). Passing `&*guard` by shared reference into
/// `try_seh` ensures `Drop` always runs in normal Rust control flow after `try_seh` returns.
pub struct SpmcReadGuard<'a, T, const N: usize = 4> {
    ring: &'a SpmcSnapshotRing<T, N>,
    lease: SpmcSlotLease,
}

impl<T, const N: usize> fmt::Debug for SpmcReadGuard<'_, T, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpmcReadGuard")
            .field("slot_index", &self.lease.slot_index)
            .field("seq", &self.lease.seq)
            .finish()
    }
}

impl<T, const N: usize> SpmcReadGuard<'_, T, N> {
    /// Monotonic publication sequence number of the pinned snapshot (`0` before first publish).
    #[inline]
    pub fn seq(&self) -> u64 {
        self.lease.seq
    }

    /// Slot index in `0..N` currently pinned by this guard.
    #[inline]
    pub fn slot_index(&self) -> usize {
        self.lease.slot_index
    }
}

impl<T, const N: usize> Deref for SpmcReadGuard<'_, T, N> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        // SAFETY: `self.lease` holds an active reader pin (`readers >= 1`, `WRITER_BIT == 0`) on
        // `self.lease.slot_index`, preventing the producer from reclaiming or mutating this slot
        // until `Drop` executes `release_slot_raw`.
        unsafe { self.ring.slot_ref_raw(self.lease) }
    }
}

impl<T, const N: usize> Drop for SpmcReadGuard<'_, T, N> {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: Matches the exact single `acquire_slot_raw` performed when constructing `self`.
        unsafe {
            self.ring.release_slot_raw(self.lease);
        }
    }
}

/// Wait-free single-producer multi-consumer N-slot snapshot ring (`N = 4` by default).
///
/// - **Consumers** (`acquire_slot`, `acquire_slot_raw`, `consume_latest`) execute a single atomic
///   load of `active_slot` + `fetch_add(1)` on `slot_state[idx]`, allowing unlimited simultaneous
///   reader threads with zero dropped frames and zero mutual exclusion between readers.
/// - **Producer** (`publish_with`) picks a free slot `next != active_slot` whose reader count is
///   `0`, claims exclusive ownership via `CAS(0 -> WRITER_BIT)`, mutates the slot in place, publishes
///   `active_slot.store(next, Ordering::Release)`, and only then clears `WRITER_BIT` with `Release`.
pub struct SpmcSnapshotRing<T, const N: usize = 4> {
    slots: [UnsafeCell<T>; N],
    slot_state: [AtomicU32; N],
    slot_seq: [AtomicU64; N],
    active_slot: AtomicU8,
    publish_seq: AtomicU64,
    last_consumed_seq: AtomicU64,
    has_published: AtomicBool,
    producer_busy: AtomicBool,
}

// SAFETY: Every slot is either exclusively owned by the active producer (`slot_state == WRITER_BIT`)
// or immutably shared by zero or more readers (`WRITER_BIT == 0`), synchronized via Release/Acquire
// RMW chains on `slot_state[i]` and `active_slot`.
unsafe impl<T: Send, const N: usize> Send for SpmcSnapshotRing<T, N> {}
// SAFETY: `T: Sync` is required because multiple consumer threads may hold `&T` to `active_slot`
// simultaneously.
unsafe impl<T: Send + Sync, const N: usize> Sync for SpmcSnapshotRing<T, N> {}

impl<T, const N: usize> fmt::Debug for SpmcSnapshotRing<T, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpmcSnapshotRing")
            .field("slots", &N)
            .field("has_published", &self.has_published.load(Ordering::Relaxed))
            .field("active_slot", &self.active_slot.load(Ordering::Relaxed))
            .field("publish_seq", &self.publish_seq.load(Ordering::Relaxed))
            .field("active_readers", &self.active_readers_total())
            .finish()
    }
}

impl<T: Default, const N: usize> Default for SpmcSnapshotRing<T, N> {
    fn default() -> Self {
        Self::new(T::default)
    }
}

impl<T, const N: usize> SpmcSnapshotRing<T, N> {
    /// Construct a new N-slot SPMC snapshot ring initialized via `init`.
    pub fn new(mut init: impl FnMut() -> T) -> Self {
        const {
            assert!(N >= 2 && N <= 64, "SpmcSnapshotRing requires 2..=64 slots");
        }
        Self {
            slots: core::array::from_fn(|_| UnsafeCell::new(init())),
            slot_state: core::array::from_fn(|_| AtomicU32::new(0)),
            slot_seq: core::array::from_fn(|_| AtomicU64::new(0)),
            active_slot: AtomicU8::new(0),
            publish_seq: AtomicU64::new(0),
            last_consumed_seq: AtomicU64::new(0),
            has_published: AtomicBool::new(false),
            producer_busy: AtomicBool::new(false),
        }
    }

    /// Returns `true` once at least one snapshot has been published.
    #[inline]
    pub fn has_published(&self) -> bool {
        self.has_published.load(Ordering::Acquire)
    }

    /// Total number of currently pinned readers across all slots (diagnostic/test helper).
    #[inline]
    pub fn active_readers_total(&self) -> u32 {
        let mut total = 0u32;
        for st in &self.slot_state {
            total = total.saturating_add(st.load(Ordering::Acquire) & READER_MASK);
        }
        total
    }

    /// Pick a free non-active slot with `readers == 0`, populate it exclusively via `f`, and
    /// publish it atomically as the new `active_slot`.
    ///
    /// Returns `false` only if another producer is concurrently active or every non-active slot
    /// remains pinned beyond the bounded retry budget (safe fallback without data races).
    pub fn publish_with(&self, f: impl FnOnce(&mut T)) -> bool {
        if self
            .producer_busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return false;
        }
        let _prod_guard = AtomicFlagReset(&self.producer_busy);

        let active = (self.active_slot.load(Ordering::Acquire) as usize) % N;
        let mut claimed: Option<usize> = None;

        // Scan up to N - 1 non-active slots starting after `active`. Under normal frame rates
        // this succeeds on the very first candidate; under artificial tight-loop multi-thread
        // stress, briefly spin/yield so in-flight readers on stale slots can finish their ~1 us
        // critical section without causing spurious publish failures.
        for attempt in 0..4096u32 {
            for offset in 1..N {
                let cand = (active + offset) % N;
                if self.slot_state[cand]
                    .compare_exchange(0, WRITER_BIT, Ordering::AcqRel, Ordering::Relaxed)
                    .is_ok()
                {
                    claimed = Some(cand);
                    break;
                }
            }
            if claimed.is_some() {
                break;
            }
            if attempt < 64 {
                core::hint::spin_loop();
            } else {
                std::thread::yield_now();
            }
        }

        let Some(next) = claimed else {
            return false;
        };

        // Guard clears `WRITER_BIT` with `Release` both on normal completion and on panic unwind.
        let writer_guard = WriterBitReset(&self.slot_state[next]);
        // SAFETY: `slot_state[next]` transitioned `0 -> WRITER_BIT` via `AcqRel` CAS, proving all
        // prior readers released this slot and no new reader can access it while `WRITER_BIT` is set.
        let slot_mut = unsafe { &mut *self.slots[next].get() };
        f(slot_mut);

        let next_seq = self
            .publish_seq
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        self.slot_seq[next].store(next_seq, Ordering::Relaxed);

        // Advertise `next` BEFORE clearing `WRITER_BIT`. A reader that already loaded a stale
        // `active_slot == next` must not be able to pin the slot until it really is the active
        // one; otherwise it reads this snapshot one publish early and then the previous one on
        // its next read (ticks going backwards). Readers that race here see `WRITER_BIT`, back
        // off and retry. Clearing the bit with `Release` is what publishes the slot writes and
        // `slot_seq` to them.
        self.active_slot.store(next as u8, Ordering::Release);
        drop(writer_guard);
        self.has_published.store(true, Ordering::Release);
        true
    }

    /// Acquire a raw reader pin on the current `active_slot` without a `Drop` guard.
    ///
    /// Caller **must** pair every returned [`SpmcSlotLease`] with exactly one call to
    /// [`Self::release_slot_raw`] strictly outside any `seh::try_seh` block.
    #[inline]
    pub fn acquire_slot_raw(&self) -> SpmcSlotLease {
        loop {
            let idx = (self.active_slot.load(Ordering::Acquire) as usize) % N;
            let prev = self.slot_state[idx].fetch_add(1, Ordering::AcqRel);
            if (prev & WRITER_BIT) == 0 {
                let seq = self.slot_seq[idx].load(Ordering::Acquire);
                return SpmcSlotLease {
                    slot_index: idx,
                    seq,
                };
            }
            // Producer wrapped around and claimed `idx` between our `active_slot.load()` and
            // `fetch_add(1)`; back off cleanly and retry with the newer `active_slot`.
            self.slot_state[idx].fetch_sub(1, Ordering::Release);
            core::hint::spin_loop();
        }
    }

    /// Borrow the snapshot pinned by `lease`.
    ///
    /// # Safety
    /// `lease` must have been obtained from [`Self::acquire_slot_raw`] on `self` and not yet
    /// released via [`Self::release_slot_raw`].
    #[inline]
    pub unsafe fn slot_ref_raw(&self, lease: SpmcSlotLease) -> &T {
        unsafe { &*self.slots[lease.slot_index].get() }
    }

    /// Release a reader pin acquired via [`Self::acquire_slot_raw`].
    ///
    /// # Safety
    /// Must be called exactly once per `lease` obtained from [`Self::acquire_slot_raw`] on `self`,
    /// after all references obtained from [`Self::slot_ref_raw`] have ended.
    #[inline]
    pub unsafe fn release_slot_raw(&self, lease: SpmcSlotLease) {
        self.slot_state[lease.slot_index].fetch_sub(1, Ordering::Release);
    }

    /// Acquire an RAII reader guard on the latest published snapshot without blocking or dropping.
    #[inline]
    pub fn acquire_slot(&self) -> SpmcReadGuard<'_, T, N> {
        let lease = self.acquire_slot_raw();
        SpmcReadGuard { ring: self, lease }
    }

    /// Read the latest published snapshot on any concurrent consumer thread without blocking or
    /// dropping frames.
    ///
    /// Passes `(&T, is_fresh)` where `is_fresh` is `true` if `seq` is strictly greater than any
    /// previously consumed sequence number. Always returns `Some(...)`.
    pub fn consume_latest<R>(&self, f: impl FnOnce(&T, bool) -> R) -> Option<R> {
        let guard = self.acquire_slot();
        let seq = guard.seq();
        let prev = self.last_consumed_seq.fetch_max(seq, Ordering::AcqRel);
        let is_fresh = seq > prev;
        Some(f(&guard, is_fresh))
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

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    };

    use super::*;

    #[derive(Clone, Default)]
    struct StressPayload {
        tick: u64,
        checksum: u64,
        words: [u64; 8],
    }

    #[test]
    fn spmc_ring_8_readers_1_producer_zero_drops_and_tear_free() {
        let ring = Arc::new(SpmcSnapshotRing::<StressPayload, 4>::default());
        let done = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(std::sync::Barrier::new(9));
        let total_reads = Arc::new(AtomicU64::new(0));
        let dropped_reads = Arc::new(AtomicU64::new(0));

        let mut readers = Vec::new();
        for _ in 0..8 {
            let r_ring = Arc::clone(&ring);
            let r_done = Arc::clone(&done);
            let r_barrier = Arc::clone(&barrier);
            let r_reads = Arc::clone(&total_reads);
            let r_drops = Arc::clone(&dropped_reads);
            readers.push(std::thread::spawn(move || {
                r_barrier.wait();
                let mut prev_tick = 0u64;
                let mut local_reads = 0u64;
                while !r_done.load(Ordering::Acquire) || local_reads < 200 {
                    match r_ring.consume_latest(|snap, _| {
                        let t = snap.tick;
                        assert_eq!(snap.checksum, t.wrapping_mul(0x9E37_79B9_7F4A_7C15));
                        if t == 0 {
                            assert_eq!(snap.words, [0; 8]);
                        } else {
                            for (i, &w) in snap.words.iter().enumerate() {
                                assert_eq!(w, t.wrapping_add(i as u64));
                            }
                        }
                        t
                    }) {
                        Some(t) => {
                            assert!(
                                t >= prev_tick,
                                "SPMC snapshot tick went backwards: {t} < {prev_tick}"
                            );
                            prev_tick = t;
                            local_reads += 1;
                        }
                        None => {
                            r_drops.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                r_reads.fetch_add(local_reads, Ordering::Relaxed);
            }));
        }

        barrier.wait();
        for tick in 1..=8_000u64 {
            let ok = ring.publish_with(|dst| {
                dst.tick = tick;
                dst.checksum = tick.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                for (i, w) in dst.words.iter_mut().enumerate() {
                    *w = tick.wrapping_add(i as u64);
                }
            });
            assert!(ok, "producer publish failed at tick {tick}");
        }
        done.store(true, Ordering::Release);

        for h in readers {
            h.join().expect("reader thread completes cleanly");
        }

        assert_eq!(dropped_reads.load(Ordering::Acquire), 0);
        assert!(total_reads.load(Ordering::Acquire) >= 1_600);
        assert_eq!(ring.active_readers_total(), 0);
        assert_eq!(ring.consume_latest(|s, _| s.tick), Some(8_000));
        assert_eq!(ring.active_readers_total(), 0);
    }

    #[test]
    fn spmc_ring_acquire_outside_seh_never_leaks_readers_on_fault() {
        let ring = SpmcSnapshotRing::<u64, 4>::default();
        assert!(ring.publish_with(|v| *v = 42));

        // Acquire outside `seh::try_seh`, trigger fault inside `try_seh`, release after `try_seh`.
        let lease = ring.acquire_slot_raw();
        assert_eq!(ring.active_readers_total(), 1);

        let val_ref = unsafe { ring.slot_ref_raw(lease) };
        let seh_res = crate::seh::try_seh(|| {
            let observed = *val_ref;
            #[cfg(target_os = "windows")]
            {
                // Deliberately dereference an unmapped page inside SEH.
                let bad = 0x10usize as *const u64;
                let _ = unsafe { core::ptr::read_volatile(bad) };
            }
            observed
        });
        unsafe { ring.release_slot_raw(lease) };

        #[cfg(target_os = "windows")]
        assert!(seh_res.is_err(), "expected SEH fault on unmapped address");
        #[cfg(not(target_os = "windows"))]
        assert_eq!(seh_res, Ok(42));

        assert_eq!(ring.active_readers_total(), 0);
        assert!(ring.publish_with(|v| *v = 99));
        assert_eq!(ring.consume_latest(|v, fresh| (*v, fresh)), Some((99, true)));
        assert_eq!(ring.active_readers_total(), 0);
    }
}
