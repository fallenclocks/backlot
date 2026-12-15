//! Game-neutral body-loading lifecycle.
//!
//! Every game follows one order: stage, register, bind, observe, restore, release.
//! [`BodyLoader`] owns that order together with the off switch, the safety gate
//! checks, the per-set reference counts, the staged-bytes budget and the fallback
//! to the vanilla body. A [`BodyLoadAdapter`] supplies the game-specific steps and
//! nothing else.
//!
//! Rules the loader enforces for every adapter:
//!
//! - Off by default. While off, no adapter method is called at all.
//! - No game call before the safety gate confirms and none after it trips, cleanup
//!   included. A tripped gate leaves unfinished work visible as
//!   [`BodyStatus::Unresolved`].
//! - At most one mutating adapter step per tick. Deadlines count ticks.
//! - Fixed capacity. `tick` and the request methods never allocate, lock or wait.
//! - Each observation is a separate fact. A finished step is believed only after
//!   the game shows the matching evidence.
//! - Any failure ends with the actor on its vanilla body and a recorded
//!   [`Fallback`], or as `Unresolved` when the restore itself cannot be confirmed.
//!
//! Nothing in this module knows a file format, a native call or an engine type.

use crate::{
    safety_gate::SafetyGate,
    types::{EntityHandle, TickId},
};

#[cfg(any(test, feature = "mock"))]
pub mod mock;

/// Body sets the loader tracks at once.
pub const MAX_SETS: usize = 8;
/// Actors the loader tracks at once.
pub const MAX_ACTORS: usize = 4;
/// Events kept until the host drains them. Older events are dropped and counted.
pub const MAX_EVENTS: usize = 32;

/// Content identity of one staged body set: the SHA-256 of its manifest.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct BodySetId(pub [u8; 32]);

impl BodySetId {
    /// "No set". Never a valid identity.
    pub const NONE: Self = Self([0; 32]);

    pub fn is_none(self) -> bool {
        self == Self::NONE
    }

    /// Parses 64 lowercase hex digits. The all-zero digest is refused.
    pub fn from_hex(text: &str) -> Option<Self> {
        fn nibble(b: u8) -> Option<u8> {
            match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                _ => None,
            }
        }
        let raw = text.as_bytes();
        if raw.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (dst, [high, low]) in out.iter_mut().zip(raw.as_chunks::<2>().0) {
            *dst = (nibble(*high)? << 4) | nibble(*low)?;
        }
        let id = Self(out);
        (!id.is_none()).then_some(id)
    }

    /// First ten lowercase hex digits, for logs and derived resource names.
    pub fn short_hex(self) -> [u8; 10] {
        core::array::from_fn(|i| {
            let byte = self.0[i / 2];
            b"0123456789abcdef"[usize::from(if i % 2 == 0 { byte >> 4 } else { byte & 15 })]
        })
    }
}

impl core::fmt::Debug for BodySetId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let short = self.short_hex();
        write!(
            f,
            "BodySetId({})",
            core::str::from_utf8(&short).unwrap_or("?")
        )
    }
}

/// One live actor. `incarnation` is a nonzero token that changes whenever the
/// game replaces the actor, including when it reuses the handle.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ActorKey {
    pub handle: EntityHandle,
    pub incarnation: u64,
}

impl ActorKey {
    pub const fn is_valid(self) -> bool {
        self.handle.raw != 0 && self.incarnation != 0
    }
}

// The incarnation can be a game address. It must never reach a log.
impl core::fmt::Debug for ActorKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ActorKey")
            .field("handle", &self.handle)
            .finish_non_exhaustive()
    }
}

/// One observed fact. "Cannot tell" is its own answer and never counts as yes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fact {
    #[default]
    Unknown,
    No,
    Yes,
}

/// Result of one non-blocking adapter step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Done,
    /// Call again on a later tick. The loader applies the deadline.
    Pending,
    Failed(&'static str),
}

/// What the game shows about a set. Each field is independent evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SetEvidence {
    /// The verified bytes are held on the host. Proves nothing about the game.
    pub host_staged: bool,
    /// The game opened and read the staged bytes through its own loader.
    pub source_read: Fact,
    /// The game's own lookup knows every name in the set.
    pub catalog_known: Fact,
    /// A stock name was found and a deliberately absent name was missing, so
    /// the lookup itself can be trusted.
    pub controls_ok: Fact,
}

/// What the game shows about one actor. Each field is independent evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ActorEvidence {
    /// The actor's rendered slots name every part of the set.
    pub wears_set: Fact,
    /// Every slot outside the set still matches the capture taken before the bind.
    pub rest_unchanged: Fact,
    /// An unselected actor of the same kind is unchanged. `Unknown` when none is present.
    pub bystander_unchanged: Fact,
}

/// The game-specific half of body loading.
///
/// Except for [`stage`](Self::stage) and [`unstage`](Self::unstage), every method
/// runs on the script thread. None may block, wait on a lock, read a file or
/// allocate. Work that takes time returns [`Step::Pending`] and is called again.
pub trait BodyLoadAdapter {
    /// Verify and pin the set's bytes on the host and return their total size.
    /// Cold path only. Idempotent. No game calls.
    fn stage(&mut self, set: BodySetId) -> Result<u64, &'static str>;

    /// Drop the host copy. Cold path only. No game calls.
    fn unstage(&mut self, set: BodySetId);

    /// Publish the set to the game's own loader and catalog.
    fn register(&mut self, set: BodySetId) -> Step;

    /// Read-only. Called after a finished `register` and after a finished `bind`.
    fn observe_set(&mut self, set: BodySetId) -> SetEvidence;

    /// Apply the whole set to one actor. A failure must leave either nothing
    /// written or something `restore` can undo.
    fn bind(&mut self, set: BodySetId, actor: ActorKey) -> Step;

    /// Read-only.
    fn observe_actor(&mut self, set: BodySetId, actor: ActorKey) -> ActorEvidence;

    /// Put the actor's original body back. Return `Done` only once the original
    /// is observed. For a lost or replaced actor, drop the record and return
    /// `Done` without writing. Never write to a reused handle.
    fn restore(&mut self, actor: ActorKey) -> Step;

    /// Withdraw the set from the game. Called only when no actor holds it.
    fn release(&mut self, set: BodySetId) -> Step;

    /// Whether the actor is still the same live actor. Answered from the
    /// adapter's current snapshot. No writes.
    fn actor_alive(&self, actor: ActorKey) -> bool;

    /// The safety gate tripped. Drop host-side records. Zero game calls.
    fn abandon(&mut self);
}

/// Why an actor has, or keeps, its vanilla body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fallback {
    /// The off switch is off.
    Disabled,
    /// Single player is not proved yet, or no longer.
    GateClosed,
    GateTripped,
    InvalidActor,
    NotStaged,
    StageFailed(&'static str),
    OverBudget,
    NoCapacity,
    RegisterFailed(&'static str),
    RegisterTimedOut,
    /// The game's lookup could not be trusted.
    ControlsInconclusive,
    /// The game's lookup does not know the set.
    NotInCatalog,
    BindFailed(&'static str),
    BindTimedOut,
    /// The game never read the staged bytes.
    SourceNotRead,
    /// The actor did not end up wearing the whole set.
    IncompleteBind,
    OtherSlotsChanged,
    BystanderChanged,
    ActorLost,
    /// An earlier restore or release is still unresolved.
    Unresolved,
}

impl Fallback {
    /// Short text for logs and the menu.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Disabled => "Native bodies are off",
            Self::GateClosed => "Story Mode required",
            Self::GateTripped => "Safety gate tripped",
            Self::InvalidActor => "Actor unavailable",
            Self::NotStaged => "Body set not staged",
            Self::OverBudget => "Body memory budget full",
            Self::NoCapacity => "Too many body sets or actors",
            Self::RegisterTimedOut => "Registration timed out",
            Self::ControlsInconclusive => "Lookup controls inconclusive",
            Self::NotInCatalog => "Game does not know the body set",
            Self::BindTimedOut => "Bind timed out",
            Self::SourceNotRead => "Game did not read the body set",
            Self::IncompleteBind => "Body only partly applied",
            Self::OtherSlotsChanged => "Other slots changed",
            Self::BystanderChanged => "Bystander changed",
            Self::ActorLost => "Actor lost",
            Self::Unresolved => "Earlier restore unresolved",
            Self::StageFailed(why) | Self::RegisterFailed(why) | Self::BindFailed(why) => why,
        }
    }
}

/// What body an actor has as far as the loader can prove.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyStatus {
    /// Never touched, or restored on request.
    Vanilla,
    /// On the vanilla body because loading was refused or failed.
    Fallback(Fallback),
    Loading,
    /// Bound, and every required observation was positive.
    Native,
    Restoring,
    /// A restore was not confirmed. Never reported as vanilla.
    Unresolved(&'static str),
}

/// Where a set is in the lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetStatus {
    Absent,
    Staged,
    Registering,
    Registered,
    Releasing,
    Failed(Fallback),
    /// A release was not confirmed. The set may still be in the game's catalog.
    Unresolved(&'static str),
    /// The safety gate tripped while the set was in the game.
    Abandoned,
}

/// Settings for one loader. The default is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadSettings {
    /// The off switch.
    pub enabled: bool,
    /// Upper bound for bytes held on the host across all staged sets.
    pub staged_budget_bytes: u64,
    pub register_deadline_ticks: u32,
    pub bind_deadline_ticks: u32,
    /// Also bounds a release.
    pub restore_deadline_ticks: u32,
    /// Register every staged set as soon as the gate confirms, ahead of the
    /// first bind, so first use never waits on the game's loader.
    pub prefetch: bool,
}

impl LoadSettings {
    pub const DEFAULT: Self = Self {
        enabled: false,
        staged_budget_bytes: 64 << 20,
        register_deadline_ticks: 600,
        bind_deadline_ticks: 120,
        restore_deadline_ticks: 120,
        prefetch: true,
    };
}

impl Default for LoadSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What happened, for the host's log. `Copy` and fixed size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadEvent {
    pub tick: TickId,
    pub set: BodySetId,
    /// [`EntityHandle::INVALID`] for events about a set alone.
    pub actor: EntityHandle,
    pub kind: EventKind,
    /// Ticks the finished phase took. Zero for events that start a phase.
    pub elapsed_ticks: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Staged,
    Evicted,
    RegisterStarted,
    Registered,
    /// The set did not reach the game. Whatever was published is withdrawn.
    RegisterFailed(Fallback),
    BindStarted,
    Bound,
    RestoreStarted,
    Restored,
    Released,
    /// The actor keeps or returns to its vanilla body.
    Fallback(Fallback),
    Unresolved(&'static str),
    /// The safety gate tripped. No further game calls will be made.
    Abandoned,
}

/// Running totals for measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LoadCounters {
    /// Mutating adapter steps taken.
    pub steps: u64,
    pub fallbacks: u32,
    pub dropped_events: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SetPhase {
    Free,
    Staged,
    Registering,
    Registered,
    /// Withdrawing. `Some` when a failed registration is being cleaned up.
    Releasing(Option<Fallback>),
    Failed(Fallback),
    Unresolved(&'static str),
    Abandoned,
}

#[derive(Debug, Clone, Copy)]
struct SetSlot {
    id: BodySetId,
    phase: SetPhase,
    bytes: u64,
    since: TickId,
    order: u64,
    drop_when_unused: bool,
}

impl SetSlot {
    const FREE: Self = Self {
        id: BodySetId::NONE,
        phase: SetPhase::Free,
        bytes: 0,
        since: 0,
        order: 0,
        drop_when_unused: false,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActorPhase {
    Free,
    /// Waiting for its set to be registered.
    Waiting,
    Binding,
    Bound,
    /// `Some` when the restore is a fallback, `None` when it was requested.
    Restoring(Option<Fallback>),
    /// Back on the vanilla body. The slot is reusable and keeps the reason.
    Fallen(Fallback),
    Unresolved(&'static str),
}

#[derive(Debug, Clone, Copy)]
struct ActorSlot {
    key: ActorKey,
    set: BodySetId,
    /// Set to bind once the current one is restored.
    next: BodySetId,
    phase: ActorPhase,
    since: TickId,
}

impl ActorSlot {
    const FREE: Self = Self {
        key: ActorKey {
            handle: EntityHandle::INVALID,
            incarnation: 0,
        },
        set: BodySetId::NONE,
        next: BodySetId::NONE,
        phase: ActorPhase::Free,
        since: 0,
    };

    fn holds(&self, set: BodySetId) -> bool {
        match self.phase {
            ActorPhase::Free | ActorPhase::Fallen(_) => false,
            _ => self.set == set || self.next == set,
        }
    }
}

const NO_EVENT: LoadEvent = LoadEvent {
    tick: 0,
    set: BodySetId::NONE,
    actor: EntityHandle::INVALID,
    kind: EventKind::Abandoned,
    elapsed_ticks: 0,
};

fn elapsed(now: TickId, since: TickId) -> u32 {
    u32::try_from(now.saturating_sub(since)).unwrap_or(u32::MAX)
}

/// The lifecycle state machine. One per game session.
#[derive(Debug, Clone)]
pub struct BodyLoader {
    settings: LoadSettings,
    sets: [SetSlot; MAX_SETS],
    actors: [ActorSlot; MAX_ACTORS],
    events: [LoadEvent; MAX_EVENTS],
    event_head: usize,
    event_len: usize,
    counters: LoadCounters,
    next_order: u64,
    abandoned: bool,
}

impl Default for BodyLoader {
    fn default() -> Self {
        Self::new(LoadSettings::DEFAULT)
    }
}

impl BodyLoader {
    pub const fn new(settings: LoadSettings) -> Self {
        Self {
            settings,
            sets: [SetSlot::FREE; MAX_SETS],
            actors: [ActorSlot::FREE; MAX_ACTORS],
            events: [NO_EVENT; MAX_EVENTS],
            event_head: 0,
            event_len: 0,
            counters: LoadCounters {
                steps: 0,
                fallbacks: 0,
                dropped_events: 0,
            },
            next_order: 0,
            abandoned: false,
        }
    }

    pub fn settings(&self) -> LoadSettings {
        self.settings
    }

    pub fn enabled(&self) -> bool {
        self.settings.enabled
    }

    /// The off switch. Turning it off restores every actor and withdraws every
    /// set over the following ticks. It never skips the restore.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.settings.enabled = enabled;
    }

    pub fn counters(&self) -> LoadCounters {
        self.counters
    }

    /// Bytes currently held on the host for staged sets.
    pub fn staged_bytes(&self) -> u64 {
        self.sets
            .iter()
            .filter(|s| s.phase != SetPhase::Free)
            .fold(0, |sum, s| sum.saturating_add(s.bytes))
    }

    /// Actors that currently hold `set`, bound or on the way.
    pub fn references(&self, set: BodySetId) -> usize {
        self.actors.iter().filter(|a| a.holds(set)).count()
    }

    pub fn status(&self, actor: ActorKey) -> BodyStatus {
        match self.actor_index(actor).map(|i| self.actors[i].phase) {
            None | Some(ActorPhase::Free) => BodyStatus::Vanilla,
            Some(ActorPhase::Waiting | ActorPhase::Binding) => BodyStatus::Loading,
            Some(ActorPhase::Bound) => BodyStatus::Native,
            Some(ActorPhase::Restoring(_)) => BodyStatus::Restoring,
            Some(ActorPhase::Fallen(why)) => BodyStatus::Fallback(why),
            Some(ActorPhase::Unresolved(why)) => BodyStatus::Unresolved(why),
        }
    }

    pub fn set_status(&self, set: BodySetId) -> SetStatus {
        match self.set_index(set).map(|i| self.sets[i].phase) {
            None | Some(SetPhase::Free) => SetStatus::Absent,
            Some(SetPhase::Staged) => SetStatus::Staged,
            Some(SetPhase::Registering) => SetStatus::Registering,
            Some(SetPhase::Registered) => SetStatus::Registered,
            Some(SetPhase::Releasing(_)) => SetStatus::Releasing,
            Some(SetPhase::Failed(why)) => SetStatus::Failed(why),
            Some(SetPhase::Unresolved(why)) => SetStatus::Unresolved(why),
            Some(SetPhase::Abandoned) => SetStatus::Abandoned,
        }
    }

    /// Nothing is in the game and nothing is in flight.
    pub fn is_idle(&self) -> bool {
        self.unresolved() == 0
            && self.actors.iter().all(|a| {
                matches!(a.phase, ActorPhase::Free | ActorPhase::Fallen(_))
            })
            && self.sets.iter().all(|s| {
                matches!(
                    s.phase,
                    SetPhase::Free | SetPhase::Staged | SetPhase::Failed(_)
                )
            })
    }

    /// Whether `tick` has anything to do. A host can skip the call, and any
    /// per-tick setup around it, while this is `false`. In-flight work keeps
    /// it `true` until a tripped gate has been seen once.
    pub fn needs_tick(&self) -> bool {
        if self.abandoned {
            return false;
        }
        self.actors.iter().any(|a| {
            matches!(
                a.phase,
                ActorPhase::Waiting
                    | ActorPhase::Binding
                    | ActorPhase::Bound
                    | ActorPhase::Restoring(_)
            )
        }) || self.sets.iter().any(|s| match s.phase {
            SetPhase::Registering | SetPhase::Registered | SetPhase::Releasing(_) => true,
            SetPhase::Staged | SetPhase::Failed(_) => {
                s.drop_when_unused
                    || (s.phase == SetPhase::Staged && self.settings.enabled && self.settings.prefetch)
            }
            SetPhase::Free | SetPhase::Unresolved(_) | SetPhase::Abandoned => false,
        })
    }

    /// Events waiting for [`drain_events`](Self::drain_events).
    pub fn pending_events(&self) -> usize {
        self.event_len
    }

    /// Actors and sets whose restore or release was never confirmed.
    pub fn unresolved(&self) -> usize {
        self.actors
            .iter()
            .filter(|a| matches!(a.phase, ActorPhase::Unresolved(_)))
            .count()
            + self
                .sets
                .iter()
                .filter(|s| matches!(s.phase, SetPhase::Unresolved(_) | SetPhase::Abandoned))
                .count()
    }

    /// Hands every pending event to `sink`, oldest first.
    pub fn drain_events(&mut self, mut sink: impl FnMut(LoadEvent)) {
        while self.event_len > 0 {
            let event = self.events[self.event_head];
            self.event_head = (self.event_head + 1) % MAX_EVENTS;
            self.event_len -= 1;
            sink(event);
        }
    }

    /// Stage one set on the host. Cold path: call it at startup, off the script
    /// thread. Makes no game call, so it does not need the gate.
    pub fn stage<A: BodyLoadAdapter>(
        &mut self,
        adapter: &mut A,
        set: BodySetId,
        now: TickId,
    ) -> Result<(), Fallback> {
        let refusal = if self.abandoned {
            Some(Fallback::GateTripped)
        } else if !self.settings.enabled {
            Some(Fallback::Disabled)
        } else if set.is_none() {
            Some(Fallback::NotStaged)
        } else {
            None
        };
        if let Some(why) = refusal {
            return Err(self.refuse(set, EntityHandle::INVALID, why, now));
        }
        if let Some(i) = self.set_index(set) {
            match self.sets[i].phase {
                // A failed set may be staged again. Its slot is reused below.
                SetPhase::Failed(_) => self.sets[i] = SetSlot::FREE,
                SetPhase::Unresolved(_) | SetPhase::Abandoned => {
                    return Err(self.refuse(
                        set,
                        EntityHandle::INVALID,
                        Fallback::Unresolved,
                        now,
                    ));
                }
                _ => return Ok(()),
            }
        }
        let bytes = match adapter.stage(set) {
            Ok(bytes) => bytes,
            Err(why) => {
                return Err(self.refuse(
                    set,
                    EntityHandle::INVALID,
                    Fallback::StageFailed(why),
                    now,
                ));
            }
        };
        loop {
            let over = self.staged_bytes().saturating_add(bytes) > self.settings.staged_budget_bytes;
            let full = self.free_set().is_none();
            if !over && !full {
                break;
            }
            let Some(victim) = self.eviction_candidate() else {
                adapter.unstage(set);
                let why = if over {
                    Fallback::OverBudget
                } else {
                    Fallback::NoCapacity
                };
                return Err(self.refuse(set, EntityHandle::INVALID, why, now));
            };
            let evicted = self.sets[victim].id;
            adapter.unstage(evicted);
            self.sets[victim] = SetSlot::FREE;
            self.push(now, evicted, EntityHandle::INVALID, EventKind::Evicted, 0);
        }
        let Some(slot) = self.free_set() else {
            adapter.unstage(set);
            return Err(self.refuse(set, EntityHandle::INVALID, Fallback::NoCapacity, now));
        };
        self.next_order += 1;
        self.sets[slot] = SetSlot {
            id: set,
            phase: SetPhase::Staged,
            bytes,
            since: now,
            order: self.next_order,
            drop_when_unused: false,
        };
        self.push(now, set, EntityHandle::INVALID, EventKind::Staged, 0);
        Ok(())
    }

    /// Ask for `set` on `actor`. Queues the work and makes no game call. An
    /// actor that already wears another set is restored to its original first.
    pub fn request_bind(
        &mut self,
        set: BodySetId,
        actor: ActorKey,
        gate: &SafetyGate,
        now: TickId,
    ) -> Result<(), Fallback> {
        let refusal = if self.abandoned || gate.is_tripped() {
            Some(Fallback::GateTripped)
        } else if !self.settings.enabled {
            Some(Fallback::Disabled)
        } else if !gate.is_confirmed() {
            Some(Fallback::GateClosed)
        } else if !actor.is_valid() {
            Some(Fallback::InvalidActor)
        } else {
            match self.set_index(set).map(|i| self.sets[i].phase) {
                Some(SetPhase::Staged | SetPhase::Registering | SetPhase::Registered) => None,
                Some(SetPhase::Failed(why)) => Some(why),
                Some(SetPhase::Unresolved(_) | SetPhase::Abandoned) => Some(Fallback::Unresolved),
                Some(SetPhase::Releasing(_) | SetPhase::Free) | None => Some(Fallback::NotStaged),
            }
        };
        if let Some(why) = refusal {
            return Err(self.refuse(set, actor.handle, why, now));
        }
        let slot = match self.actor_index(actor) {
            Some(i) => i,
            None => match self.actors.iter().position(|a| {
                matches!(a.phase, ActorPhase::Free | ActorPhase::Fallen(_))
            }) {
                Some(i) => {
                    self.actors[i] = ActorSlot {
                        key: actor,
                        ..ActorSlot::FREE
                    };
                    i
                }
                None => return Err(self.refuse(set, actor.handle, Fallback::NoCapacity, now)),
            },
        };
        let current = self.actors[slot];
        match current.phase {
            ActorPhase::Unresolved(_) => {
                return Err(self.refuse(set, actor.handle, Fallback::Unresolved, now));
            }
            ActorPhase::Free | ActorPhase::Fallen(_) | ActorPhase::Waiting => {
                self.actors[slot] = ActorSlot {
                    key: actor,
                    set,
                    next: BodySetId::NONE,
                    phase: ActorPhase::Waiting,
                    since: now,
                };
            }
            ActorPhase::Bound if current.set == set => {}
            ActorPhase::Binding | ActorPhase::Bound => {
                self.actors[slot].next = set;
                self.actors[slot].phase = ActorPhase::Restoring(None);
                self.actors[slot].since = now;
                self.push(now, current.set, actor.handle, EventKind::RestoreStarted, 0);
            }
            ActorPhase::Restoring(_) => self.actors[slot].next = set,
        }
        Ok(())
    }

    /// Ask for the actor's original body. Also retries an unresolved restore.
    /// Returns `false` when the loader holds nothing for the actor.
    pub fn request_restore(&mut self, actor: ActorKey, now: TickId) -> bool {
        let Some(i) = self.actor_index(actor) else {
            return false;
        };
        let slot = self.actors[i];
        match slot.phase {
            ActorPhase::Free | ActorPhase::Fallen(_) => false,
            ActorPhase::Waiting => {
                // Nothing was written yet, so there is nothing to undo.
                self.actors[i] = ActorSlot::FREE;
                true
            }
            ActorPhase::Restoring(_) => {
                self.actors[i].next = BodySetId::NONE;
                true
            }
            ActorPhase::Binding | ActorPhase::Bound | ActorPhase::Unresolved(_) => {
                self.actors[i].next = BodySetId::NONE;
                self.actors[i].phase = ActorPhase::Restoring(None);
                self.actors[i].since = now;
                self.push(now, slot.set, actor.handle, EventKind::RestoreStarted, 0);
                true
            }
        }
    }

    /// Withdraw `set` from the game and drop it from the host once no actor
    /// holds it. Returns `false` when the set is unknown.
    pub fn request_release(&mut self, set: BodySetId) -> bool {
        match self.set_index(set) {
            Some(i) => {
                self.sets[i].drop_when_unused = true;
                true
            }
            None => false,
        }
    }

    /// Advance the lifecycle. Call once per tick on the script thread.
    pub fn tick<A: BodyLoadAdapter>(&mut self, adapter: &mut A, gate: &SafetyGate, now: TickId) {
        if self.abandoned {
            return;
        }
        if gate.is_tripped() {
            self.abandon(adapter, now);
            return;
        }
        if !gate.is_confirmed() {
            return;
        }
        if !self.settings.enabled {
            self.wind_down(now);
        }
        self.drop_lost_actors(adapter, now);
        // One mutating step per tick, safest work first.
        let _ = self.step_restore(adapter, now)
            || self.step_release(adapter, now)
            || self.step_register(adapter, now)
            || self.step_bind(adapter, now)
            || self.start_next(adapter, now);
    }

    fn set_index(&self, set: BodySetId) -> Option<usize> {
        if set.is_none() {
            return None;
        }
        self.sets
            .iter()
            .position(|s| s.phase != SetPhase::Free && s.id == set)
    }

    fn actor_index(&self, actor: ActorKey) -> Option<usize> {
        self.actors
            .iter()
            .position(|a| a.phase != ActorPhase::Free && a.key == actor)
    }

    fn free_set(&self) -> Option<usize> {
        self.sets.iter().position(|s| s.phase == SetPhase::Free)
    }

    /// Oldest set that is only on the host and that no actor holds.
    fn eviction_candidate(&self) -> Option<usize> {
        self.sets
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                matches!(s.phase, SetPhase::Staged | SetPhase::Failed(_))
                    && self.references(s.id) == 0
            })
            .min_by_key(|(_, s)| s.order)
            .map(|(i, _)| i)
    }

    fn push(&mut self, tick: TickId, set: BodySetId, actor: EntityHandle, kind: EventKind, elapsed_ticks: u32) {
        if self.event_len == MAX_EVENTS {
            self.event_head = (self.event_head + 1) % MAX_EVENTS;
            self.event_len -= 1;
            self.counters.dropped_events = self.counters.dropped_events.saturating_add(1);
        }
        let at = (self.event_head + self.event_len) % MAX_EVENTS;
        self.events[at] = LoadEvent {
            tick,
            set,
            actor,
            kind,
            elapsed_ticks,
        };
        self.event_len += 1;
    }

    fn refuse(&mut self, set: BodySetId, actor: EntityHandle, why: Fallback, now: TickId) -> Fallback {
        self.counters.fallbacks = self.counters.fallbacks.saturating_add(1);
        self.push(now, set, actor, EventKind::Fallback(why), 0);
        why
    }

    fn fall(&mut self, i: usize, why: Fallback, now: TickId) {
        let slot = self.actors[i];
        self.actors[i].phase = ActorPhase::Fallen(why);
        self.actors[i].next = BodySetId::NONE;
        self.counters.fallbacks = self.counters.fallbacks.saturating_add(1);
        self.push(now, slot.set, slot.key.handle, EventKind::Fallback(why), 0);
    }

    fn start_restore(&mut self, i: usize, why: Fallback, now: TickId) {
        let slot = self.actors[i];
        self.actors[i].phase = ActorPhase::Restoring(Some(why));
        self.actors[i].next = BodySetId::NONE;
        self.actors[i].since = now;
        self.push(now, slot.set, slot.key.handle, EventKind::RestoreStarted, 0);
    }

    fn actor_unresolved(&mut self, i: usize, why: &'static str, now: TickId) {
        let slot = self.actors[i];
        self.actors[i].phase = ActorPhase::Unresolved(why);
        self.push(now, slot.set, slot.key.handle, EventKind::Unresolved(why), 0);
    }

    fn overdue(now: TickId, since: TickId, deadline: u32) -> bool {
        now.saturating_sub(since) > u64::from(deadline)
    }

    fn abandon<A: BodyLoadAdapter>(&mut self, adapter: &mut A, now: TickId) {
        self.abandoned = true;
        for i in 0..MAX_ACTORS {
            match self.actors[i].phase {
                ActorPhase::Waiting => self.fall(i, Fallback::GateTripped, now),
                ActorPhase::Binding | ActorPhase::Bound | ActorPhase::Restoring(_) => {
                    self.actor_unresolved(i, Fallback::GateTripped.reason(), now);
                }
                ActorPhase::Free | ActorPhase::Fallen(_) | ActorPhase::Unresolved(_) => {}
            }
        }
        for slot in &mut self.sets {
            if matches!(
                slot.phase,
                SetPhase::Registering | SetPhase::Registered | SetPhase::Releasing(_)
            ) {
                slot.phase = SetPhase::Abandoned;
            }
        }
        adapter.abandon();
        self.push(
            now,
            BodySetId::NONE,
            EntityHandle::INVALID,
            EventKind::Abandoned,
            0,
        );
    }

    /// The off switch went off. Queue the orderly way back. No game call here.
    fn wind_down(&mut self, now: TickId) {
        for i in 0..MAX_ACTORS {
            match self.actors[i].phase {
                ActorPhase::Waiting => self.fall(i, Fallback::Disabled, now),
                ActorPhase::Binding | ActorPhase::Bound => {
                    self.start_restore(i, Fallback::Disabled, now);
                }
                _ => {}
            }
        }
    }

    fn drop_lost_actors<A: BodyLoadAdapter>(&mut self, adapter: &mut A, now: TickId) {
        for i in 0..MAX_ACTORS {
            let slot = self.actors[i];
            match slot.phase {
                ActorPhase::Waiting if !adapter.actor_alive(slot.key) => {
                    self.fall(i, Fallback::ActorLost, now);
                }
                ActorPhase::Binding | ActorPhase::Bound if !adapter.actor_alive(slot.key) => {
                    // The adapter drops its record without writing to the handle.
                    self.start_restore(i, Fallback::ActorLost, now);
                }
                _ => {}
            }
        }
    }

    fn step_restore<A: BodyLoadAdapter>(&mut self, adapter: &mut A, now: TickId) -> bool {
        let Some(i) = self
            .actors
            .iter()
            .position(|a| matches!(a.phase, ActorPhase::Restoring(_)))
        else {
            return false;
        };
        let slot = self.actors[i];
        let ActorPhase::Restoring(why) = slot.phase else {
            return false;
        };
        if Self::overdue(now, slot.since, self.settings.restore_deadline_ticks) {
            self.actor_unresolved(i, "Restore timed out", now);
            return true;
        }
        self.counters.steps += 1;
        match adapter.restore(slot.key) {
            Step::Pending => {}
            Step::Failed(reason) => self.actor_unresolved(i, reason, now),
            Step::Done => {
                if adapter.observe_actor(slot.set, slot.key).wears_set == Fact::Yes {
                    self.actor_unresolved(i, "Restore not observed", now);
                    return true;
                }
                self.push(
                    now,
                    slot.set,
                    slot.key.handle,
                    EventKind::Restored,
                    elapsed(now, slot.since),
                );
                match why {
                    Some(reason) => self.fall(i, reason, now),
                    None if !slot.next.is_none() && self.settings.enabled => {
                        self.actors[i] = ActorSlot {
                            key: slot.key,
                            set: slot.next,
                            next: BodySetId::NONE,
                            phase: ActorPhase::Waiting,
                            since: now,
                        };
                    }
                    None => self.actors[i] = ActorSlot::FREE,
                }
            }
        }
        true
    }

    fn step_release<A: BodyLoadAdapter>(&mut self, adapter: &mut A, now: TickId) -> bool {
        let unwanted = self.sets.iter().position(|s| {
            s.phase == SetPhase::Registered
                && (s.drop_when_unused || !self.settings.enabled)
                && self.references(s.id) == 0
        });
        if let Some(i) = unwanted {
            self.sets[i].phase = SetPhase::Releasing(None);
            self.sets[i].since = now;
        }
        let Some(i) = self
            .sets
            .iter()
            .position(|s| matches!(s.phase, SetPhase::Releasing(_)))
        else {
            // A set that never reached the game can be dropped without a call.
            if let Some(i) = self.sets.iter().position(|s| {
                s.drop_when_unused
                    && matches!(s.phase, SetPhase::Staged | SetPhase::Failed(_))
                    && self.references(s.id) == 0
            }) {
                adapter.unstage(self.sets[i].id);
                self.sets[i] = SetSlot::FREE;
            }
            return false;
        };
        let slot = self.sets[i];
        let SetPhase::Releasing(why) = slot.phase else {
            return false;
        };
        if Self::overdue(now, slot.since, self.settings.restore_deadline_ticks) {
            self.sets[i].phase = SetPhase::Unresolved("Release timed out");
            self.push(
                now,
                slot.id,
                EntityHandle::INVALID,
                EventKind::Unresolved("Release timed out"),
                0,
            );
            return true;
        }
        self.counters.steps += 1;
        match adapter.release(slot.id) {
            Step::Pending => {}
            Step::Failed(reason) => {
                self.sets[i].phase = SetPhase::Unresolved(reason);
                self.push(
                    now,
                    slot.id,
                    EntityHandle::INVALID,
                    EventKind::Unresolved(reason),
                    0,
                );
            }
            Step::Done => {
                self.push(
                    now,
                    slot.id,
                    EntityHandle::INVALID,
                    EventKind::Released,
                    elapsed(now, slot.since),
                );
                match why {
                    Some(reason) => self.sets[i].phase = SetPhase::Failed(reason),
                    None if slot.drop_when_unused => {
                        adapter.unstage(slot.id);
                        self.sets[i] = SetSlot::FREE;
                    }
                    None => self.sets[i].phase = SetPhase::Staged,
                }
            }
        }
        true
    }

    /// A registration failed. Actors waiting on it keep their vanilla body, and
    /// whatever was published is withdrawn on the following ticks.
    fn fail_register(&mut self, i: usize, why: Fallback, now: TickId) {
        let set = self.sets[i].id;
        let took = elapsed(now, self.sets[i].since);
        self.sets[i].phase = SetPhase::Releasing(Some(why));
        self.sets[i].since = now;
        self.counters.fallbacks = self.counters.fallbacks.saturating_add(1);
        self.push(
            now,
            set,
            EntityHandle::INVALID,
            EventKind::RegisterFailed(why),
            took,
        );
        for a in 0..MAX_ACTORS {
            if self.actors[a].phase == ActorPhase::Waiting && self.actors[a].set == set {
                self.fall(a, why, now);
            }
        }
    }

    fn step_register<A: BodyLoadAdapter>(&mut self, adapter: &mut A, now: TickId) -> bool {
        let Some(i) = self
            .sets
            .iter()
            .position(|s| s.phase == SetPhase::Registering)
        else {
            return false;
        };
        let slot = self.sets[i];
        if Self::overdue(now, slot.since, self.settings.register_deadline_ticks) {
            self.fail_register(i, Fallback::RegisterTimedOut, now);
            return true;
        }
        self.counters.steps += 1;
        match adapter.register(slot.id) {
            Step::Pending => {}
            Step::Failed(reason) => self.fail_register(i, Fallback::RegisterFailed(reason), now),
            Step::Done => {
                let seen = adapter.observe_set(slot.id);
                let missing = if !seen.host_staged {
                    Some(Fallback::NotStaged)
                } else if seen.controls_ok != Fact::Yes {
                    Some(Fallback::ControlsInconclusive)
                } else if seen.catalog_known != Fact::Yes {
                    Some(Fallback::NotInCatalog)
                } else {
                    None
                };
                match missing {
                    Some(why) => self.fail_register(i, why, now),
                    None => {
                        self.sets[i].phase = SetPhase::Registered;
                        self.push(
                            now,
                            slot.id,
                            EntityHandle::INVALID,
                            EventKind::Registered,
                            elapsed(now, slot.since),
                        );
                    }
                }
            }
        }
        true
    }

    fn step_bind<A: BodyLoadAdapter>(&mut self, adapter: &mut A, now: TickId) -> bool {
        let Some(i) = self
            .actors
            .iter()
            .position(|a| a.phase == ActorPhase::Binding)
        else {
            return false;
        };
        let slot = self.actors[i];
        if Self::overdue(now, slot.since, self.settings.bind_deadline_ticks) {
            self.start_restore(i, Fallback::BindTimedOut, now);
            return true;
        }
        self.counters.steps += 1;
        match adapter.bind(slot.set, slot.key) {
            Step::Pending => {}
            Step::Failed(reason) => self.start_restore(i, Fallback::BindFailed(reason), now),
            Step::Done => {
                let actor = adapter.observe_actor(slot.set, slot.key);
                let set = adapter.observe_set(slot.set);
                let missing = if actor.wears_set != Fact::Yes {
                    Some(Fallback::IncompleteBind)
                } else if actor.rest_unchanged != Fact::Yes {
                    Some(Fallback::OtherSlotsChanged)
                } else if actor.bystander_unchanged == Fact::No {
                    Some(Fallback::BystanderChanged)
                } else if set.source_read != Fact::Yes {
                    Some(Fallback::SourceNotRead)
                } else {
                    None
                };
                match missing {
                    Some(why) => self.start_restore(i, why, now),
                    None => {
                        self.actors[i].phase = ActorPhase::Bound;
                        self.push(
                            now,
                            slot.set,
                            slot.key.handle,
                            EventKind::Bound,
                            elapsed(now, slot.since),
                        );
                    }
                }
            }
        }
        true
    }

    fn start_next<A: BodyLoadAdapter>(&mut self, adapter: &mut A, now: TickId) -> bool {
        if !self.settings.enabled {
            return false;
        }
        // An actor queued behind a restore can find that its set failed meanwhile.
        for i in 0..MAX_ACTORS {
            if self.actors[i].phase != ActorPhase::Waiting {
                continue;
            }
            match self.set_status(self.actors[i].set) {
                SetStatus::Staged | SetStatus::Registering | SetStatus::Registered => {}
                SetStatus::Failed(why) => self.fall(i, why, now),
                SetStatus::Absent | SetStatus::Releasing => self.fall(i, Fallback::NotStaged, now),
                SetStatus::Unresolved(_) | SetStatus::Abandoned => {
                    self.fall(i, Fallback::Unresolved, now);
                }
            }
        }
        let ready = self.actors.iter().position(|a| {
            a.phase == ActorPhase::Waiting
                && self
                    .set_index(a.set)
                    .is_some_and(|s| self.sets[s].phase == SetPhase::Registered)
        });
        if let Some(i) = ready {
            let slot = self.actors[i];
            self.actors[i].phase = ActorPhase::Binding;
            self.actors[i].since = now;
            self.push(now, slot.set, slot.key.handle, EventKind::BindStarted, 0);
            return self.step_bind(adapter, now);
        }
        let wanted = self.sets.iter().position(|s| {
            s.phase == SetPhase::Staged
                && !s.drop_when_unused
                && (self.settings.prefetch || self.references(s.id) > 0)
        });
        if let Some(i) = wanted {
            let id = self.sets[i].id;
            self.sets[i].phase = SetPhase::Registering;
            self.sets[i].since = now;
            self.push(now, id, EntityHandle::INVALID, EventKind::RegisterStarted, 0);
            return self.step_register(adapter, now);
        }
        false
    }
}

#[cfg(test)]
mod tests;
