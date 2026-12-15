//! Actor-local MetaPed tags. No hash-only registration or cross-session recipes.
use super::{
    BodyBinding as Binding, BodySlotCommand as Command, BodySlotError as Error,
    BodySlotStatus as Status, LiveBackendMode, Rdr2ComponentSnapshot as Tag, SafetyGate,
    Win32Rage9Ops,
};
use crate::rdr2_natives as n;
use crate::Rage9NativeOps;
use backlot_bridge::bridge::BodySlotSource;

type Pair = [Tag; 2];
type Outcome = Result<Status, Error>;
const WAIT_TICKS: u64 = 3;
const STREAM_WAIT_TICKS: u64 = 120;

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    tags: [Tag; 64],
    count: usize,
    indices: [usize; 2],
    kind: u64,
}

impl Snapshot {
    fn pair(&self) -> Pair {
        self.indices.map(|i| self.tags[i])
    }

    fn compatible(&self, other: &Self) -> bool {
        self.count == other.count
            && self.indices == other.indices
            && self.kind == other.kind
            && (0..self.count).all(|i| self.indices.contains(&i) || self.tags[i] == other.tags[i])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Applying(u64, u64),
    NeedsUndo,
    Applied,
    Undo,
    Restoring,
}

#[derive(Debug)]
pub(super) struct Transaction {
    pub(super) binding: Binding,
    original: Snapshot,
    previous: Pair,
    intended: Pair,
    phase: Phase,
}

impl Transaction {
    // During recovery a partially written pair may mix only the two
    // observed endpoints. A third tag belongs to another wardrobe writer.
    fn owns(&self, current: &Snapshot) -> bool {
        if current.kind != self.original.kind {
            return false;
        }
        let pair = current.pair();
        if self.phase == Phase::Applied {
            return pair == self.intended;
        }
        (0..2).all(|i| {
            pair[i] == self.previous[i]
                || pair[i] == self.intended[i]
                || (self.phase == Phase::Restoring && pair[i] == self.original.pair()[i])
        })
    }

    // An outfit can change independently after a verified swap. Preserve the
    // new nonbody multiset while keeping the first pair as the restore recipe.
    fn refresh_outfit(&mut self, mut current: Snapshot) {
        for (i, tag) in current.indices.into_iter().zip(self.original.pair()) {
            current.tags[i] = tag;
        }
        self.original = current;
    }
}

impl Win32Rage9Ops {
    fn body_gate(&self) -> Result<(), Error> {
        if !self.safety_gate.is_some_and(SafetyGate::is_confirmed) {
            return Err(Error::GateClosed);
        }
        if self.retirement_overflow
            || self.mode != LiveBackendMode::DirectRage
            || !self.owner_resolver_available()
        {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    fn body_identity(&self, who: Binding) -> Result<(), Error> {
        self.body_gate()?;
        let ped = i32::try_from(who.actor.raw).map_err(|_| Error::StaleActor)?;
        if !who.actor.is_valid()
            || who.actor.gen == 0
            || who.owner == 0
            || self.retired_peds.contains(&ped)
        {
            return Err(Error::StaleActor);
        }
        if matches!(who.model, 0 | u32::MAX) {
            return Err(Error::Unsupported);
        }
        match self.call_native_readonly(n::DOES_ENTITY_EXIST, &[who.actor.raw.into()]) {
            Some([0, ..]) => return Err(Error::OwnerChanged),
            Some([1, ..]) => {}
            _ => return Err(Error::Unavailable),
        }
        let model = self.read_ped_model(ped);
        if model == 0 || self.model_unavailable(ped) {
            return Err(Error::Unavailable);
        }
        if model != who.model
            || !self
                .actor_owner_matches(who.actor, who.owner)
                .ok_or(Error::Unavailable)?
        {
            return Err(Error::OwnerChanged);
        }
        self.body_gate()
    }

    fn body_snapshot(&self, who: Binding) -> Result<Snapshot, Error> {
        let ped = who.actor.raw;
        let read = || {
            self.body_identity(who)?;
            let query = |hash| {
                self.call_native_readonly(hash, &[ped.into()])
                    .map(|r| r[0])
                    .ok_or(Error::Unavailable)
            };
            let kind = query(n::GET_META_PED_TYPE)?;
            let count = query(n::GET_NUM_COMPONENTS_IN_PED)? as usize;
            if kind > 1 || !(2..=64).contains(&count) {
                return Err(Error::Unsupported);
            }
            let mut result = Snapshot {
                tags: [Tag::default(); 64],
                count,
                indices: [0; 2],
                kind,
            };
            let tags = &mut result.tags[..count];
            self.read_rendered_tags(ped as i32, tags)
                .map_err(|_| Error::Unavailable)?;
            tags.sort_unstable_by_key(|t| {
                (
                    t.category_hash,
                    t.drawable_hash,
                    t.albedo_hash,
                    t.normal_hash,
                    t.material_hash,
                    t.palette_hash,
                    t.tint0,
                    t.tint1,
                    t.tint2,
                )
            });
            for (slot, category) in [n::PED_CATEGORY_BODIES_UPPER, n::PED_CATEGORY_BODIES_LOWER]
                .into_iter()
                .enumerate()
            {
                let mut matches = tags
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.category_hash == category);
                let (i, t) = matches.next().ok_or(Error::Unsupported)?;
                if matches.next().is_some() || t.drawable_hash == 0 || t.albedo_hash == 0 {
                    return Err(Error::Unsupported);
                }
                result.indices[slot] = i;
            }
            self.body_identity(who)?;
            Ok(result)
        };
        let first = read()?;
        if read()? != first {
            return Err(Error::Conflict);
        }
        Ok(first)
    }

    fn witness_pair(
        &self,
        target: Binding,
        kind: u64,
        source: BodySlotSource,
    ) -> Result<Pair, Error> {
        let witness = source.witness;
        if witness.actor.raw == target.actor.raw
            || witness.owner == target.owner
            || witness.model != target.model
        {
            return Err(Error::Unsupported);
        }
        let proof = self.body_snapshot(witness)?;
        let [upper, lower] = proof.pair();
        if proof.kind != kind
            || (
                upper.drawable_hash,
                upper.albedo_hash,
                lower.drawable_hash,
                lower.albedo_hash,
            ) != (
                source.upper_drawable,
                source.upper_albedo,
                source.lower_drawable,
                source.lower_albedo,
            )
        {
            return Err(Error::Unsupported);
        }
        Ok([upper, lower])
    }

    fn write_body_pair(&mut self, target: Binding, pair: Pair) -> Result<(), Error> {
        let ped = target.actor.raw;
        for t in pair {
            self.body_identity(target)?;
            self.call_native_readonly(
                n::SET_META_PED_TAG,
                &[
                    ped.into(),
                    t.drawable_hash.into(),
                    t.albedo_hash.into(),
                    t.normal_hash.into(),
                    t.material_hash.into(),
                    t.palette_hash.into(),
                    t.tint0 as u64,
                    t.tint1 as u64,
                    t.tint2 as u64,
                ],
            )
            .ok_or(Error::Unavailable)?;
        }
        self.body_identity(target)?;
        if !self.flush_ped_variation(ped as i32) {
            return Err(Error::Unavailable);
        }
        self.body_identity(target)
    }

    // Poll is read-only except for one bounded rollback after an apply deadline.
    // A failed recovery never discards the original or retries writes in a loop.
    fn check_body_result(&mut self, i: usize, failed_write: bool) -> Outcome {
        let result = self.read_body_result(i, failed_write);
        if result == Err(Error::Unavailable) {
            let tx = self.body_slots[i].as_mut().unwrap();
            if matches!(tx.phase, Phase::Applying(..)) {
                tx.phase = Phase::NeedsUndo;
            }
            return Ok(Status::RecoveryPending);
        }
        result
    }

    fn read_body_result(&mut self, i: usize, failed_write: bool) -> Outcome {
        let tx = self.body_slots[i].as_ref().unwrap();
        let binding = tx.binding;
        self.body_identity(binding)?;
        let current = self.body_snapshot(binding);
        self.body_identity(binding)?;
        let verified = current
            .as_ref()
            .ok()
            .filter(|s| tx.original.compatible(s))
            .map(Snapshot::pair);
        match tx.phase {
            Phase::Applied => {
                if current.as_ref().is_ok_and(|s| tx.owns(s)) {
                    Ok(Status::Applied)
                } else {
                    Err(Error::Conflict)
                }
            }
            Phase::Applying(..) | Phase::NeedsUndo => {
                let (start, wait_ticks) = match tx.phase {
                    Phase::Applying(start, wait) => (start, wait),
                    _ => (0, 0),
                };
                let failed_write = failed_write || tx.phase == Phase::NeedsUndo;
                if !failed_write && verified == Some(tx.intended) {
                    self.body_slots[i].as_mut().unwrap().phase = Phase::Applied;
                    return Ok(Status::Applied);
                }
                if !failed_write
                    && self.skeleton_tick.saturating_sub(start) < wait_ticks
                    && (current.as_ref().is_ok_and(|s| tx.original.compatible(s))
                        || (wait_ticks == STREAM_WAIT_TICKS && current.is_err()))
                {
                    return Ok(Status::Pending);
                }
                let pair = tx.previous;
                let owned = current.as_ref().is_ok_and(|s| tx.owns(s));
                self.body_slots[i].as_mut().unwrap().phase = Phase::Undo;
                if !owned {
                    return Ok(Status::RecoveryPending);
                }
                let failed = self.write_body_pair(binding, pair).is_err();
                self.check_recovery(i, failed)
            }
            Phase::Restoring | Phase::Undo => self.finish_recovery(i, verified, failed_write),
        }
    }

    fn check_recovery(&mut self, i: usize, failed: bool) -> Outcome {
        let tx = self.body_slots[i].as_ref().unwrap();
        let current = self.body_snapshot(tx.binding);
        self.body_identity(tx.binding)?;
        let verified = current
            .as_ref()
            .ok()
            .filter(|s| tx.original.compatible(s))
            .map(Snapshot::pair);
        self.finish_recovery(i, verified, failed)
    }

    fn finish_recovery(&mut self, i: usize, verified: Option<Pair>, failed: bool) -> Outcome {
        let tx = self.body_slots[i].as_mut().unwrap();
        let undo = tx.phase == Phase::Undo;
        let wanted = if undo {
            tx.previous
        } else {
            tx.original.pair()
        };
        if failed || verified != Some(wanted) {
            return Ok(Status::RecoveryPending);
        }
        if undo && wanted != tx.original.pair() {
            tx.phase = Phase::Applied;
            tx.intended = wanted;
        } else {
            self.body_slots[i] = None;
        }
        Ok(if undo {
            Status::RolledBack
        } else {
            Status::Restored
        })
    }

    pub(super) fn update_body_slots(&mut self, target: Binding, command: Command) -> Outcome {
        self.body_gate()?;
        // Do not let a stale caller evict a valid transaction. Only live
        // evidence about the saved identity may retire a slot.
        for i in 0..self.body_slots.len() {
            if let Some(saved) = self.body_slots[i].as_ref().map(|tx| tx.binding) {
                if self.retired_peds.contains(&(saved.actor.raw as i32))
                    || self.body_identity(saved) == Err(Error::OwnerChanged)
                {
                    self.body_slots[i] = None;
                    if saved == target {
                        return Err(Error::OwnerChanged);
                    }
                }
            }
        }
        self.body_identity(target)?;
        let index = self.body_slots.iter().position(|entry| {
            entry
                .as_ref()
                .is_some_and(|t| t.binding.actor.raw == target.actor.raw)
        });
        if let Some(i) = index {
            if self.body_slots[i].as_ref().unwrap().binding != target {
                return Err(Error::OwnerChanged);
            }
        }
        if command == Command::Poll {
            return self.check_body_result(index.ok_or(Error::Conflict)?, false);
        }
        if !self.native_resolvable(n::SET_META_PED_TAG)
            || !self.native_resolvable(n::UPDATE_PED_VARIATION)
        {
            return Err(Error::Unavailable);
        }
        if command == Command::Restore {
            let Some(i) = index else {
                return Ok(Status::Restored);
            };
            let current = self.body_snapshot(target)?;
            let tx = self.body_slots[i].as_mut().unwrap();
            if !tx.owns(&current) {
                return Err(Error::Conflict);
            }
            if tx.phase == Phase::Applied {
                tx.previous = tx.intended;
                tx.refresh_outfit(current);
            } else if !tx.original.compatible(&current) {
                return Ok(Status::RecoveryPending);
            }
            let pair = tx.original.pair();
            tx.phase = Phase::Restoring;
            let failed = self.write_body_pair(target, pair).is_err();
            return self.check_body_result(i, failed);
        }
        let i = match (command, index) {
            (Command::Begin(_) | Command::BeginPrepared(..), None) => self
                .body_slots
                .iter()
                .position(Option::is_none)
                .ok_or(Error::Busy)?,
            (Command::Change(_) | Command::ChangePrepared(..), Some(i))
                if self.body_slots[i].as_ref().unwrap().phase == Phase::Applied =>
            {
                i
            }
            _ => return Err(Error::Busy),
        };
        let before = self.body_snapshot(target)?;
        let previous = before.pair();
        let (intended, wait_ticks) = match command {
            Command::Begin(src) | Command::Change(src) => {
                let pair = self.witness_pair(target, before.kind, src)?;
                (pair, WAIT_TICKS)
            }
            Command::BeginPrepared(body, witness) | Command::ChangePrepared(body, witness) => {
                if before.kind != u64::from(body.female) {
                    return Err(Error::Unsupported);
                }
                let [ud, ua, ld, la] = body.ids().ok_or(Error::Unsupported)?;
                self.witness_pair(target, before.kind, BodySlotSource {
                    witness,
                    upper_drawable: ud,
                    upper_albedo: ua,
                    lower_drawable: ld,
                    lower_albedo: la,
                })?;
                // Never borrow another ped's secondary maps or palette. Even
                // changing from a witnessed pair uses this actor's baseline.
                let mut pair = self.body_slots[i]
                    .as_ref()
                    .map_or(previous, |tx| tx.original.pair());
                pair[0].drawable_hash = ud;
                pair[0].albedo_hash = ua;
                pair[1].drawable_hash = ld;
                pair[1].albedo_hash = la;
                (pair, STREAM_WAIT_TICKS)
            }
            _ => return Err(Error::Busy),
        };
        if intended == previous || self.body_snapshot(target)? != before {
            return Err(Error::Conflict);
        }
        match command {
            Command::Begin(src) | Command::Change(src) => self.body_identity(src.witness)?,
            Command::BeginPrepared(_, witness) | Command::ChangePrepared(_, witness) => {
                // Texture visibility supplements the independently observed pair.
                use super::StreamedTextureStatus::{Loaded, Registered};
                for tag in intended {
                    self.body_gate()?;
                    let status = self.streamed_texture_status(tag.albedo_hash);
                    self.body_gate()?;
                    if !matches!(status, Some(Registered | Loaded)) {
                        return Err(Error::Unavailable);
                    }
                }
                self.body_identity(witness)?;
                self.body_identity(target)?;
            }
            _ => return Err(Error::Busy),
        }
        let phase = Phase::Applying(self.skeleton_tick, wait_ticks);
        if let Some(tx) = &mut self.body_slots[i] {
            if !tx.owns(&before) {
                return Err(Error::Conflict);
            }
            tx.refresh_outfit(before);
            tx.phase = phase;
            tx.previous = previous;
            tx.intended = intended;
        } else {
            self.body_slots[i] = Some(Transaction {
                binding: target,
                original: before,
                previous,
                intended,
                phase,
            });
        }
        let failed = self.write_body_pair(target, intended).is_err();
        self.check_body_result(i, failed)
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use super::*;
    use crate::{LiveNativeHandlerTable, Rage9Bridge, ScrNativeCallContext as Ctx, SessionProbe};
    use backlot_bridge::{EntityHandle, GameBridge};
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    static GATE: SafetyGate = SafetyGate::new(1);
    static UPPER: AtomicU32 = AtomicU32::new(10);
    static LOWER: AtomicU32 = AtomicU32::new(11);
    static NPC_UPPER: AtomicU32 = AtomicU32::new(40);
    static NPC_LOWER: AtomicU32 = AtomicU32::new(41);
    static SHIRT: AtomicU32 = AtomicU32::new(103);
    static WITNESS: AtomicU32 = AtomicU32::new(20);
    static WRITES: AtomicU32 = AtomicU32::new(0);
    static FAULT: AtomicU32 = AtomicU32::new(0);
    static SOURCE_WRITES: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" fn one(c: *mut Ctx) {
        (*c).set_result_u64(1);
    }
    unsafe extern "C" fn model(c: *mut Ctx) {
        (*c).set_result_u64(u64::from(FAULT.load(Relaxed) != 5));
    }
    unsafe extern "C" fn count(c: *mut Ctx) {
        (*c).set_result_u64(4);
    }
    unsafe extern "C" fn category(c: *mut Ctx) {
        let i = (*c).arg_u64(1).unwrap();
        let cat = match i {
            0 => n::PED_CATEGORY_BODIES_UPPER,
            1 => n::PED_CATEGORY_BODIES_LOWER,
            2 => n::PED_CATEGORY_HEADS,
            _ => n::PED_CATEGORY_SHIRTS_FULL,
        };
        (*c).set_result_u64(cat.into());
    }
    unsafe extern "C" fn guid(c: *mut Ctx) {
        let c = &mut *c;
        let i = c.arg_u64(1).unwrap() as u32;
        let id = match (c.arg_u64(0), i) {
            (Some(44), 0) => NPC_UPPER.load(Relaxed),
            (Some(44), 1) => NPC_LOWER.load(Relaxed),
            (Some(42), 3) => SHIRT.load(Relaxed),
            (Some(42), 0) => UPPER.load(Relaxed),
            (Some(42), 1) => LOWER.load(Relaxed),
            (Some(42), 2) if FAULT.load(Relaxed) == 2 && UPPER.load(Relaxed) == 20 => 777,
            (_, 0..=1) => WITNESS.load(Relaxed) + i,
            _ => 100 + i,
        };
        for k in 0..4 {
            *(c.arg_u64(2 + k).unwrap() as *mut u32) = id + 1000 * k as u32;
        }
        c.set_result_u64(1);
    }
    unsafe extern "C" fn tint(c: *mut Ctx) {
        let c = &mut *c;
        let id = match (c.arg_u64(0), c.arg_u64(1)) {
            (Some(44), Some(0)) => NPC_UPPER.load(Relaxed),
            (Some(44), Some(1)) => NPC_LOWER.load(Relaxed),
            (Some(42), Some(0)) => UPPER.load(Relaxed),
            (Some(42), Some(1)) => LOWER.load(Relaxed),
            (_, Some(i @ 0..=1)) => WITNESS.load(Relaxed) + i as u32,
            _ => 0,
        };
        for k in 0..4 {
            *(c.arg_u64(2 + k).unwrap() as *mut u32) = id + k as u32;
        }
        c.set_result_u64(1);
    }
    unsafe extern "C" fn set(c: *mut Ctx) {
        let c = &mut *c;
        if !matches!(c.arg_u64(0), Some(42 | 44)) {
            SOURCE_WRITES.fetch_add(1, Relaxed);
            return;
        }
        WRITES.fetch_add(1, Relaxed);
        let id = c.arg_u64(1).unwrap() as u32;
        if (0..4).any(|k| {
            c.arg_u64(k + 2) != Some((id + if k < 3 { 1000 * (k + 1) as u32 } else { 0 }).into())
                || c.arg_u64(k + 5) != Some((id + k as u32).into())
        }) {
            return;
        }
        if FAULT.load(Relaxed) == 1 && id == 21 {
            return;
        }
        let slot = match (c.arg_u64(0), id & 1) {
            (Some(44), 0) => &NPC_UPPER,
            (Some(44), _) => &NPC_LOWER,
            (_, 0) => &UPPER,
            _ => &LOWER,
        };
        slot.store(id, Relaxed);
        if FAULT.load(Relaxed) == 4 {
            FAULT.store(5, Relaxed);
        }
        if FAULT.load(Relaxed) == 3 {
            GATE.observe(SessionProbe::Online, false);
        }
    }

    #[test]
    fn streamed_texture_status_requires_two_definite_answers_and_a_live_gate() {
        use super::super::StreamedTextureStatus::*;
        static TXD_GATE: SafetyGate = SafetyGate::new(1);
        unsafe extern "C" fn exists(ctx: *mut Ctx) {
            let c = &mut *ctx;
            if let Some(id) = c.arg_u64(0) {
                if id != 6 && c.arg_count == 1 {
                    c.set_result_bool(id != 1 && id != 4);
                }
            }
        }
        unsafe extern "C" fn loaded(ctx: *mut Ctx) {
            let c = &mut *ctx;
            let id = c.arg_u64(0).unwrap_or(0);
            if id == 7 {
                TXD_GATE.observe(SessionProbe::Online, false);
            }
            c.set_result_u64(match id {
                3 | 4 => 1,
                5 => 2,
                _ => 0,
            });
        }
        let mut table = LiveNativeHandlerTable::new();
        table.register(n::DOES_STREAMED_TXD_EXIST, exists);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        ops.bind_safety_gate(&TXD_GATE);
        let mut bridge = Rage9Bridge::new_strict(ops);
        TXD_GATE.observe(SessionProbe::SinglePlayer, false);
        assert_eq!(bridge.streamed_texture_status(1), None);
        bridge.bind_current_thread_as_script_fiber();
        assert_eq!(bridge.streamed_texture_status(1), None);
        bridge
            .ops_mut()
            .direct_natives
            .register(n::HAS_STREAMED_TXD_LOADED, loaded);
        assert_eq!(bridge.streamed_texture_status(1), Some(Missing));
        assert_eq!(bridge.streamed_texture_status(2), Some(Registered));
        assert_eq!(bridge.streamed_texture_status(3), Some(Loaded));
        for id in [0, u32::MAX, 4, 5, 6, 7, 3] {
            assert_eq!(bridge.streamed_texture_status(id), None);
        }
    }

    #[test]
    fn prepared_slots_require_both_textures_and_check_each_actor_after_writes() {
        use backlot_bridge::bridge::PreparedBody;
        use std::cell::Cell;
        use Command::*;
        static SESSION: SafetyGate = SafetyGate::new(1);
        const A: PreparedBody = PreparedBody {
            stem: *b"0123456789",
            female: true,
        };
        const B: PreparedBody = PreparedBody {
            stem: *b"abcdef0123",
            female: true,
        };
        const ORIGINAL: [[u32; 8]; 4] = [
            [11, 12, 13, 14, 15, 16, 17, 18],
            [21, 22, 23, 24, 25, 26, 27, 28],
            [31, 32, 33, 34, 35, 36, 37, 38],
            [41, 42, 43, 44, 45, 46, 47, 48],
        ];
        thread_local! {
            static ROWS: Cell<[[u32; 8]; 4]> = const { Cell::new(ORIGINAL) };
            static WORN: Cell<PreparedBody> = const { Cell::new(A) };
            static MISSING: Cell<u32> = const { Cell::new(0) };
            static DROP_DRAWABLE: Cell<u32> = const { Cell::new(0) };
            static COUNT: Cell<usize> = const { Cell::new(0) };
        }
        unsafe extern "C" fn exists(c: *mut Ctx) {
            let c = &mut *c;
            c.set_result_bool(c.arg_u64(0) != Some(MISSING.get().into()));
        }
        unsafe extern "C" fn read<const OFFSET: usize>(c: *mut Ctx) {
            let c = &mut *c;
            let i = c.arg_u64(1).unwrap() as usize;
            let row = if i < 2 && c.arg_u64(0) == Some(43) {
                let keys = WORN.get().ids().unwrap();
                [keys[2*i], keys[2*i+1], 91, 92, 93, 94, 95, 96]
            } else if i < 2 {
                ROWS.get()[usize::from(c.arg_u64(0) == Some(44)) * 2 + i]
            } else {
                [100 + i as u32; 8]
            };
            for k in 0..4 {
                *(c.arg_u64(k + 2).unwrap() as *mut u32) = row[OFFSET + k];
            }
            c.set_result_u64(1);
        }
        unsafe extern "C" fn write(c: *mut Ctx) {
            let c = &mut *c;
            COUNT.set(COUNT.get() + 1);
            let values = std::array::from_fn(|k| c.arg_u64(k + 1).unwrap() as u32);
            if values[0] == DROP_DRAWABLE.get() {
                return;
            }
            let offset = match c.arg_u64(0) {
                Some(42) => 0,
                Some(44) => 2,
                _ => return,
            };
            let mut rows = ROWS.get();
            for i in offset..offset + 2 {
                if values[2..] == ORIGINAL[i][2..] {
                    rows[i] = values;
                }
            }
            ROWS.set(rows);
        }

        let mut table = LiveNativeHandlerTable::new();
        for hash in [
            n::DOES_ENTITY_EXIST,
            n::GET_ENTITY_MODEL,
            n::GET_META_PED_TYPE,
            n::UPDATE_PED_VARIATION,
        ] {
            table.register(hash, one);
        }
        table.register(n::GET_NUM_COMPONENTS_IN_PED, count);
        table.register(n::GET_META_PED_COMPONENT_CATEGORY, category);
        table.register(n::GET_META_PED_ASSET_GUID, read::<0>);
        table.register(n::GET_META_PED_ASSET_TINT, read::<4>);
        table.register(n::SET_META_PED_TAG, write);
        table.register(n::DOES_STREAMED_TXD_EXIST, exists);
        table.register(n::HAS_STREAMED_TXD_LOADED, exists);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        ops.bind_safety_gate(&SESSION);
        ops.test_owner = Some((42, 0x10000));
        ops.test_witness = [Some((43, 0x30000)), Some((44, 0x40000))];
        let mut b = Rage9Bridge::new(ops);
        b.bind_current_thread_as_script_fiber();
        let player = Binding {
            actor: EntityHandle::new(42, 1),
            owner: 0x10000,
            model: 1,
        };
        let npc = Binding {
            actor: EntityHandle::new(44, 1),
            owner: 0x40000,
            model: 1,
        };
        b.known_generations.insert(42, 1);
        b.known_generations.insert(44, 1);
        let witness = Binding {
            actor: EntityHandle::new(43, 1),
            owner: 0x30000,
            model: 1,
        };
        assert_eq!(
            A.ids().unwrap()[0],
            backlot_bridge::joaat("bl_0123456789_u")
        );
        assert_eq!(
            B.ids().unwrap()[3],
            backlot_bridge::joaat("bl_abcdef0123_l_ab")
        );
        b.known_generations.insert(43, 1);
        assert_eq!(
            b.body_slot_transaction(player, BeginPrepared(A, witness)),
            Err(Error::GateClosed)
        );
        SESSION.observe(SessionProbe::SinglePlayer, false);
        for invalid in [
            PreparedBody { female: false, ..A },
            PreparedBody {
                stem: *b"ABCDEF0123",
                ..A
            },
        ] {
            assert_eq!(
                b.body_slot_transaction(player, BeginPrepared(invalid, witness)),
                Err(Error::Unsupported)
            );
        }
        for i in [1, 3] {
            MISSING.set(A.ids().unwrap()[i]);
            assert_eq!(
                b.body_slot_transaction(player, BeginPrepared(A, witness)),
                Err(Error::Unavailable)
            );
        }
        assert_eq!(COUNT.get(), 0);
        MISSING.set(0);
        // Both TXDs resolve. A mismatched, recycled or self witness still fails.
        assert_eq!(b.body_slot_transaction(player, BeginPrepared(B, witness)), Err(Error::Unsupported));
        assert_eq!(b.body_slot_transaction(player, BeginPrepared(A, player)), Err(Error::Unsupported));
        b.known_generations.insert(43, 2);
        assert_eq!(b.body_slot_transaction(player, BeginPrepared(A, witness)), Err(Error::StaleActor));
        b.known_generations.insert(43, 1);
        assert_eq!(COUNT.get(), 0);
        assert_eq!(
            b.body_slot_transaction(player, BeginPrepared(A, witness)),
            Ok(Status::Applied)
        );
        let writes = COUNT.get();
        assert_eq!(b.body_slot_transaction(player, ChangePrepared(B, witness)), Err(Error::Unsupported));
        assert_eq!(COUNT.get(), writes);
        WORN.set(B);
        assert_eq!(
            b.body_slot_transaction(npc, BeginPrepared(B, witness)),
            Ok(Status::Applied)
        );
        let applied = ROWS.get();
        for (i, row) in applied.iter().enumerate() {
            let ids = if i < 2 { A } else { B }.ids().unwrap();
            let offset = (i % 2) * 2;
            assert_eq!(row[..2], ids[offset..offset + 2]);
            assert_eq!(row[2..], ORIGINAL[i][2..]);
        }
        DROP_DRAWABLE.set(B.ids().unwrap()[2]);
        assert_eq!(
            b.body_slot_transaction(player, ChangePrepared(B, witness)),
            Ok(Status::Pending)
        );
        b.ops_mut().skeleton_tick = WAIT_TICKS + 1;
        assert_eq!(b.body_slot_transaction(player, Poll), Ok(Status::Pending));
        b.ops_mut().skeleton_tick = STREAM_WAIT_TICKS;
        assert_eq!(
            b.body_slot_transaction(player, Poll),
            Ok(Status::RolledBack)
        );
        assert_eq!(ROWS.get(), applied);
        DROP_DRAWABLE.set(0);
        assert_eq!(
            b.body_slot_transaction(player, ChangePrepared(B, witness)),
            Ok(Status::Applied)
        );
        assert_eq!(
            b.body_slot_transaction(player, Restore),
            Ok(Status::Restored)
        );
        assert_eq!(ROWS.get()[..2], ORIGINAL[..2]);
        assert_eq!(ROWS.get()[2..], applied[2..]);
        assert_eq!(b.body_slot_transaction(npc, Restore), Ok(Status::Restored));
        assert_eq!(ROWS.get(), ORIGINAL);
    }

    #[test]
    fn body_tags_require_a_stable_live_witness_and_recover_the_original() {
        let mut table = LiveNativeHandlerTable::new();
        for hash in [
            n::DOES_ENTITY_EXIST,
            n::GET_META_PED_TYPE,
            n::UPDATE_PED_VARIATION,
        ] {
            table.register(hash, one);
        }
        table.register(n::GET_ENTITY_MODEL, model);
        table.register(n::GET_NUM_COMPONENTS_IN_PED, count);
        table.register(n::GET_META_PED_COMPONENT_CATEGORY, category);
        table.register(n::GET_META_PED_ASSET_GUID, guid);
        table.register(n::GET_META_PED_ASSET_TINT, tint);
        table.register(n::SET_META_PED_TAG, set);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        ops.bind_safety_gate(&GATE);
        ops.test_owner = Some((42, 0x10000));
        ops.test_witness = [Some((43, 0x20000)), Some((44, 0x40000))];
        let mut b = Rage9Bridge::new(ops);
        b.bind_current_thread_as_script_fiber();
        let target = Binding {
            actor: EntityHandle::new(42, 1),
            owner: 0x10000,
            model: 1,
        };
        let witness = Binding {
            actor: EntityHandle::new(43, 1),
            owner: 0x20000,
            model: 1,
        };
        let source = |id: u32| BodySlotSource {
            witness,
            upper_drawable: id,
            upper_albedo: id + 1000,
            lower_drawable: id + 1,
            lower_albedo: id + 1001,
        };
        use Command::*;
        let begin = Begin(source(20));
        b.known_generations.insert(42, 1);
        assert_eq!(
            b.body_slot_transaction(target, begin),
            Err(Error::StaleActor)
        );
        b.known_generations.insert(43, 1);
        assert_eq!(
            b.body_slot_transaction(target, begin),
            Err(Error::GateClosed)
        );
        GATE.observe(SessionProbe::SinglePlayer, false);
        assert_eq!(
            b.body_slot_transaction(target, Begin(source(30))),
            Err(Error::Unsupported)
        );
        assert_eq!(WRITES.load(Relaxed), 0);
        FAULT.store(1, Relaxed);
        assert_eq!(b.body_slot_transaction(target, begin), Ok(Status::Pending));
        b.ops_mut().skeleton_tick = WAIT_TICKS;
        assert_eq!(
            b.body_slot_transaction(target, Poll),
            Ok(Status::RolledBack)
        );
        assert_eq!(UPPER.load(Relaxed), 10);
        FAULT.store(2, Relaxed);
        assert_eq!(
            b.body_slot_transaction(target, begin),
            Ok(Status::RolledBack)
        );
        FAULT.store(0, Relaxed);
        assert_eq!(b.body_slot_transaction(target, begin), Ok(Status::Applied));
        let npc = Binding {
            actor: EntityHandle::new(44, 1),
            owner: 0x40000,
            model: 1,
        };
        b.known_generations.insert(44, 1);
        assert_eq!(b.body_slot_transaction(npc, begin), Ok(Status::Applied));
        assert_eq!(NPC_UPPER.load(Relaxed), 20);
        WITNESS.store(30, Relaxed);
        assert_eq!(
            b.body_slot_transaction(target, Change(source(30))),
            Ok(Status::Applied)
        );
        assert_eq!(LOWER.load(Relaxed), 31);
        assert_eq!(NPC_LOWER.load(Relaxed), 21);
        SHIRT.store(777, Relaxed);
        UPPER.store(90, Relaxed);
        let n = WRITES.load(Relaxed);
        assert_eq!(
            b.body_slot_transaction(target, Restore),
            Err(Error::Conflict)
        );
        assert_eq!(WRITES.load(Relaxed), n);
        UPPER.store(30, Relaxed);
        assert_eq!(
            b.body_slot_transaction(target, Restore),
            Ok(Status::Restored)
        );
        assert_eq!((UPPER.load(Relaxed), LOWER.load(Relaxed)), (10, 11));
        assert_eq!(SHIRT.load(Relaxed), 777);
        assert_eq!(NPC_LOWER.load(Relaxed), 21);
        b.known_generations.remove(&44);
        assert_eq!(b.body_slot_transaction(npc, Poll), Ok(Status::Applied));
        assert_eq!(
            b.body_slot_transaction(npc, Change(source(30))),
            Err(Error::StaleActor)
        );
        b.ops_mut().retirement_overflow = true;
        assert_eq!(
            b.body_slot_transaction(npc, Restore),
            Err(Error::Unavailable)
        );
        b.ops_mut().retirement_overflow = false;
        assert_eq!(b.body_slot_transaction(npc, Restore), Ok(Status::Restored));
        assert_eq!((NPC_UPPER.load(Relaxed), NPC_LOWER.load(Relaxed)), (40, 41));
        assert_eq!(
            b.body_slot_transaction(npc, Restore),
            Err(Error::StaleActor)
        );
        b.known_generations.insert(44, 1);
        assert_eq!(
            b.body_slot_transaction(npc, Begin(source(30))),
            Ok(Status::Applied)
        );
        b.known_generations.insert(44, 2);
        let writes = WRITES.load(Relaxed);
        assert_eq!(
            b.body_slot_transaction(npc, Restore),
            Err(Error::OwnerChanged)
        );
        assert_eq!(WRITES.load(Relaxed), writes);
        let replacement = Binding {
            actor: EntityHandle::new(44, 2),
            ..npc
        };
        WITNESS.store(20, Relaxed);
        assert_eq!(
            b.body_slot_transaction(replacement, begin),
            Ok(Status::Applied)
        );
        assert_eq!(
            b.body_slot_transaction(npc, Restore),
            Err(Error::OwnerChanged)
        );
        assert_eq!(
            b.body_slot_transaction(replacement, Restore),
            Ok(Status::Restored)
        );
        assert_eq!(NPC_UPPER.load(Relaxed), 30);
        FAULT.store(4, Relaxed);
        let writes = WRITES.load(Relaxed);
        assert_eq!(
            b.body_slot_transaction(target, begin),
            Ok(Status::RecoveryPending)
        );
        assert_eq!(WRITES.load(Relaxed), writes + 1);
        FAULT.store(0, Relaxed);
        assert_eq!(
            b.body_slot_transaction(target, Poll),
            Ok(Status::RolledBack)
        );
        assert_eq!((UPPER.load(Relaxed), LOWER.load(Relaxed)), (10, 11));
        WITNESS.store(20, Relaxed);
        assert_eq!(b.body_slot_transaction(target, begin), Ok(Status::Applied));
        let writes = WRITES.load(Relaxed);
        b.ops_mut().test_owner = Some((42, 0x30000));
        assert_eq!(
            b.body_slot_transaction(target, Restore),
            Err(Error::OwnerChanged)
        );
        assert_eq!(WRITES.load(Relaxed), writes);
        let target = Binding {
            owner: 0x30000,
            ..target
        };
        FAULT.store(3, Relaxed);
        WITNESS.store(30, Relaxed);
        assert_eq!(
            b.body_slot_transaction(target, Begin(source(30))),
            Err(Error::GateClosed)
        );
        assert_eq!(WRITES.load(Relaxed), writes + 1);
        assert_eq!(SOURCE_WRITES.load(Relaxed), 0);
    }
}
