//! Headless game for the body-loading lifecycle.
//!
//! `MockBodyGame` plays the part of a game's loader, catalog and actors. A test
//! scripts how long each step takes, where it fails and what the game then
//! shows, and reads back every call the loader made. Like the loader it uses
//! fixed arrays, so the budget test can prove that a tick does not allocate.

use super::{
    ActorEvidence, ActorKey, BodyLoadAdapter, BodySetId, Fact, SetEvidence, Step, MAX_ACTORS,
    MAX_SETS,
};
use crate::types::EntityHandle;

/// When the mock game reads the staged bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOn {
    Register,
    /// Lazily, when the first actor draws the set.
    Bind,
    Never,
}

/// How the mock game behaves. Change it between ticks to script a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MockScript {
    /// `Pending` answers before a step finishes.
    pub register_ticks: u32,
    pub register_error: Option<&'static str>,
    /// What the catalog lookup answers for a published set.
    pub catalog_known: Fact,
    pub controls_ok: Fact,
    pub read_on: ReadOn,
    pub bind_ticks: u32,
    pub bind_error: Option<&'static str>,
    /// Apply only part of the set.
    pub partial_bind: bool,
    /// Change a slot outside the set while binding.
    pub disturb_other_slots: bool,
    pub bystander_unchanged: Fact,
    pub restore_ticks: u32,
    pub restore_error: Option<&'static str>,
    pub release_error: Option<&'static str>,
}

impl MockScript {
    /// A game where every step succeeds on the first call.
    pub const HAPPY: Self = Self {
        register_ticks: 0,
        register_error: None,
        catalog_known: Fact::Yes,
        controls_ok: Fact::Yes,
        read_on: ReadOn::Register,
        bind_ticks: 0,
        bind_error: None,
        partial_bind: false,
        disturb_other_slots: false,
        bystander_unchanged: Fact::Unknown,
        restore_ticks: 0,
        restore_error: None,
        release_error: None,
    };
}

/// Every call the loader made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MockCalls {
    pub stage: u32,
    pub unstage: u32,
    pub register: u32,
    pub observe_set: u32,
    pub bind: u32,
    pub observe_actor: u32,
    pub restore: u32,
    pub release: u32,
    pub abandon: u32,
}

impl MockCalls {
    /// Calls that change the game.
    pub fn mutating(&self) -> u32 {
        self.register + self.bind + self.restore + self.release
    }

    /// Calls that reach the game at all.
    pub fn game(&self) -> u32 {
        self.mutating() + self.observe_set + self.observe_actor
    }
}

#[derive(Debug, Clone, Copy)]
struct MockSet {
    id: BodySetId,
    bytes: u64,
    staged: bool,
    published: bool,
    read_by_game: bool,
    progress: u32,
}

#[derive(Debug, Clone, Copy)]
struct MockActor {
    key: ActorKey,
    alive: bool,
    wearing: BodySetId,
    partial: bool,
    other_slots_changed: bool,
    progress: u32,
    writes: u32,
}

const NO_KEY: ActorKey = ActorKey {
    handle: EntityHandle::INVALID,
    incarnation: 0,
};

/// A scripted game. See the module documentation.
#[derive(Debug, Clone)]
pub struct MockBodyGame {
    pub script: MockScript,
    pub calls: MockCalls,
    sets: [MockSet; MAX_SETS],
    actors: [MockActor; MAX_ACTORS],
}

impl Default for MockBodyGame {
    fn default() -> Self {
        Self::new()
    }
}

impl MockBodyGame {
    pub const fn new() -> Self {
        Self {
            script: MockScript::HAPPY,
            calls: MockCalls {
                stage: 0,
                unstage: 0,
                register: 0,
                observe_set: 0,
                bind: 0,
                observe_actor: 0,
                restore: 0,
                release: 0,
                abandon: 0,
            },
            sets: [MockSet {
                id: BodySetId::NONE,
                bytes: 0,
                staged: false,
                published: false,
                read_by_game: false,
                progress: 0,
            }; MAX_SETS],
            actors: [MockActor {
                key: NO_KEY,
                alive: false,
                wearing: BodySetId::NONE,
                partial: false,
                other_slots_changed: false,
                progress: 0,
                writes: 0,
            }; MAX_ACTORS],
        }
    }

    /// Put a converted package "on disk". Returns `false` when the mock is full.
    pub fn add_package(&mut self, id: BodySetId, bytes: u64) -> bool {
        match self.sets.iter_mut().find(|s| s.id.is_none()) {
            Some(slot) => {
                slot.id = id;
                slot.bytes = bytes;
                true
            }
            None => false,
        }
    }

    /// Spawn an actor wearing its original body. Returns `false` when full.
    pub fn add_actor(&mut self, key: ActorKey) -> bool {
        match self.actors.iter_mut().find(|a| !a.alive) {
            Some(slot) => {
                *slot = MockActor {
                    key,
                    alive: true,
                    wearing: BodySetId::NONE,
                    partial: false,
                    other_slots_changed: false,
                    progress: 0,
                    writes: 0,
                };
                true
            }
            None => false,
        }
    }

    /// The game removes the actor. Its handle may be reused by `add_actor`.
    pub fn remove_actor(&mut self, key: ActorKey) {
        if let Some(a) = self.actors.iter_mut().find(|a| a.alive && a.key == key) {
            a.alive = false;
        }
    }

    /// The set the actor wears, or `None` for its original body or a missing actor.
    pub fn wearing(&self, key: ActorKey) -> Option<BodySetId> {
        self.actor(key)
            .map(|a| a.wearing)
            .filter(|set| !set.is_none())
    }

    /// Writes the game received for this actor.
    pub fn writes(&self, key: ActorKey) -> u32 {
        self.actor(key).map_or(0, |a| a.writes)
    }

    /// Whether the set is in the game's catalog.
    pub fn published(&self, id: BodySetId) -> bool {
        self.set(id).is_some_and(|s| s.published)
    }

    /// Whether the host still holds the set's bytes.
    pub fn staged(&self, id: BodySetId) -> bool {
        self.set(id).is_some_and(|s| s.staged)
    }

    fn set(&self, id: BodySetId) -> Option<&MockSet> {
        self.sets.iter().find(|s| !s.id.is_none() && s.id == id)
    }

    fn set_mut(&mut self, id: BodySetId) -> Option<&mut MockSet> {
        self.sets.iter_mut().find(|s| !s.id.is_none() && s.id == id)
    }

    fn actor(&self, key: ActorKey) -> Option<&MockActor> {
        self.actors.iter().find(|a| a.alive && a.key == key)
    }

    fn actor_mut(&mut self, key: ActorKey) -> Option<&mut MockActor> {
        self.actors.iter_mut().find(|a| a.alive && a.key == key)
    }
}

impl BodyLoadAdapter for MockBodyGame {
    fn stage(&mut self, set: BodySetId) -> Result<u64, &'static str> {
        self.calls.stage += 1;
        let slot = self.set_mut(set).ok_or("Package unavailable")?;
        slot.staged = true;
        Ok(slot.bytes)
    }

    fn unstage(&mut self, set: BodySetId) {
        self.calls.unstage += 1;
        if let Some(slot) = self.set_mut(set) {
            slot.staged = false;
        }
    }

    fn register(&mut self, set: BodySetId) -> Step {
        self.calls.register += 1;
        let script = self.script;
        if let Some(why) = script.register_error {
            return Step::Failed(why);
        }
        let Some(slot) = self.set_mut(set) else {
            return Step::Failed("Package unavailable");
        };
        if slot.progress < script.register_ticks {
            slot.progress += 1;
            return Step::Pending;
        }
        slot.progress = 0;
        slot.published = true;
        slot.read_by_game |= script.read_on == ReadOn::Register;
        Step::Done
    }

    fn observe_set(&mut self, set: BodySetId) -> SetEvidence {
        self.calls.observe_set += 1;
        let script = self.script;
        let Some(slot) = self.set(set) else {
            return SetEvidence::default();
        };
        SetEvidence {
            host_staged: slot.staged,
            source_read: if slot.read_by_game { Fact::Yes } else { Fact::No },
            catalog_known: if slot.published {
                script.catalog_known
            } else {
                Fact::No
            },
            controls_ok: script.controls_ok,
        }
    }

    fn bind(&mut self, set: BodySetId, actor: ActorKey) -> Step {
        self.calls.bind += 1;
        let script = self.script;
        if let Some(why) = script.bind_error {
            return Step::Failed(why);
        }
        if !self.published(set) {
            return Step::Failed("Set not published");
        }
        let Some(slot) = self.actor_mut(actor) else {
            return Step::Failed("Actor unavailable");
        };
        if slot.progress < script.bind_ticks {
            slot.progress += 1;
            return Step::Pending;
        }
        slot.progress = 0;
        slot.wearing = set;
        slot.partial = script.partial_bind;
        slot.other_slots_changed = script.disturb_other_slots;
        slot.writes += 1;
        if script.read_on == ReadOn::Bind {
            if let Some(source) = self.set_mut(set) {
                source.read_by_game = true;
            }
        }
        Step::Done
    }

    fn observe_actor(&mut self, set: BodySetId, actor: ActorKey) -> ActorEvidence {
        self.calls.observe_actor += 1;
        let bystander_unchanged = self.script.bystander_unchanged;
        let Some(slot) = self.actor(actor) else {
            return ActorEvidence::default();
        };
        ActorEvidence {
            wears_set: if slot.wearing == set && !slot.partial {
                Fact::Yes
            } else {
                Fact::No
            },
            rest_unchanged: if slot.other_slots_changed {
                Fact::No
            } else {
                Fact::Yes
            },
            bystander_unchanged,
        }
    }

    fn restore(&mut self, actor: ActorKey) -> Step {
        self.calls.restore += 1;
        let script = self.script;
        // A lost or replaced actor gets no write.
        let Some(slot) = self.actor_mut(actor) else {
            return Step::Done;
        };
        if let Some(why) = script.restore_error {
            return Step::Failed(why);
        }
        if slot.progress < script.restore_ticks {
            slot.progress += 1;
            return Step::Pending;
        }
        slot.progress = 0;
        if !slot.wearing.is_none() || slot.other_slots_changed {
            slot.writes += 1;
        }
        slot.wearing = BodySetId::NONE;
        slot.partial = false;
        slot.other_slots_changed = false;
        Step::Done
    }

    fn release(&mut self, set: BodySetId) -> Step {
        self.calls.release += 1;
        if let Some(why) = self.script.release_error {
            return Step::Failed(why);
        }
        if let Some(slot) = self.set_mut(set) {
            slot.published = false;
            slot.read_by_game = false;
            slot.progress = 0;
        }
        Step::Done
    }

    fn actor_alive(&self, actor: ActorKey) -> bool {
        self.actor(actor).is_some()
    }

    fn abandon(&mut self) {
        self.calls.abandon += 1;
    }
}
