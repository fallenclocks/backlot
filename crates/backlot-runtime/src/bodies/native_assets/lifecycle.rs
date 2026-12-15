//! The off switch for native bodies, and the RDR2 route behind the game-neutral
//! body-loading lifecycle in `backlot_bridge::body_loading`.
//!
//! **Off switch.** Native bodies are off unless `<user>/native-bodies.toml`
//! contains `enabled = true`. While off, no native set is read from disk, none
//! is mounted, no startup check runs and the F4 mesh actions answer
//! [`OFF`]. Restore actions stay available so a body can never be trapped.
//!
//! **What this route can do today.** Staging and the read-only texture lookup
//! are real. Publication is not: no supported way to add a fresh resource and
//! its MetaPed entries to retail RDR2 after Story Mode confirmation has been
//! shown, so [`BodyLoadAdapter::register`] always stops with a reason and the
//! actor keeps its vanilla body. This route therefore writes to no actor and
//! publishes nothing. The existing witnessed path in `native_mesh.rs` is
//! untouched and is still the only way a body pair changes.
//!
//! RDR2 assumptions made here, each of which another game would replace:
//! a set is two drawable dictionaries and two single-entry texture
//! dictionaries; names are `bl_<first ten digest digits>_{u,l}[_ab]` hashed
//! with JOAAT; the only catalog lookup is the streamed texture dictionary
//! status; an actor's identity is its handle plus its native entity binding.
use super::*;
use backlot_bridge::body_loading::{
    ActorEvidence, ActorKey, BodyLoadAdapter, BodySetId, BodyStatus, EventKind, Fact, Fallback,
    LoadEvent, SetEvidence, Step,
};
use backlot_bridge::SafetyGate;

const SETTING_FILE: &str = "native-bodies.toml";

/// What the F4 actions and the log say while the switch is off.
pub(in crate::bodies) const OFF: &str = Fallback::Disabled.reason();
const UNREADABLE: &str = "Native bodies setting unreadable";
/// The game does not have the set and Backlot has no qualified way to add it.
const NO_ROUTE: &str = "No qualified publication route";
/// Something put the textures in the game, but nothing shows the drawable or
/// its MetaPed entry. Texture presence never proves either.
const UNPROVEN: &str = "Drawable and registry unproven";
const QUEUED: &str = "First use queued";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Switch {
    Off(&'static str),
    On,
}

impl Default for Switch {
    fn default() -> Self {
        Self::Off(OFF)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Setting {
    enabled: bool,
}

/// Cold path. A missing file is the normal off state. Anything unexpected,
/// including a link or an unknown key, is also off.
pub(super) fn read_switch(user: &Path) -> Switch {
    let path = user.join(SETTING_FILE);
    if catalog::metadata(&path).is_none() {
        return Switch::Off(OFF);
    }
    let mut budget = 4 << 10;
    let parsed = package::read(&path, 4 << 10, &mut budget)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| toml::from_str::<Setting>(&text).ok());
    match parsed {
        Some(Setting { enabled: true }) => Switch::On,
        Some(Setting { enabled: false }) => Switch::Off(OFF),
        None => Switch::Off(UNREADABLE),
    }
}

fn actor_key(target: Target) -> Option<ActorKey> {
    let key = ActorKey {
        handle: target.handle,
        incarnation: target.binding?.0,
    };
    (key.is_valid() && target.handle.gen != 0).then_some(key)
}

/// One tick's view of the host as the RDR2 body route.
struct Rdr2Route<'a, B: GameBridge> {
    host: &'a mut RuntimeHost<B>,
    gate: &'a SafetyGate,
}

impl<B: GameBridge> Rdr2Route<'_, B> {
    fn identity(&self, set: BodySetId) -> Option<&str> {
        self.host
            .bodies
            .presets
            .iter()
            .filter_map(|p| p.package.as_ref())
            .map(|pkg| &*pkg.identity)
            .find(|identity| BodySetId::from_hex(identity) == Some(set))
    }

    fn ids(&self, set: BodySetId) -> Result<[u32; 4], &'static str> {
        let identity = self.identity(set).ok_or("Package unavailable")?;
        native_mesh::unique_ids(identity, &self.host.bodies.presets)
    }

    fn host_staged(&self, set: BodySetId) -> Result<u64, &'static str> {
        let identity = self.identity(set).ok_or("Package unavailable")?;
        let assets = &self.host.bodies.assets;
        if !assets.mounted(&self.host.vfs_snapshot, identity) {
            return Err("Host resources missing");
        }
        if !assets.metadata_mounted(&self.host.vfs_snapshot) {
            return Err("Host metadata missing");
        }
        Ok(assets.staged_bytes(identity))
    }

    /// Stock control, absent control and both texture dictionaries. Read-only.
    fn lookup(&self, set: BodySetId) -> Result<[Fact; 2], &'static str> {
        let ids = self.ids(set)?;
        let bridge = &self.host.bridge;
        probe::observe(self.gate, ids, |id| bridge.streamed_texture_status(id)).map(probe::facts)
    }
}

impl<B: GameBridge> BodyLoadAdapter for Rdr2Route<'_, B> {
    // The cold load already verified and mounted the bytes. This only checks
    // that they are still the ones the host device serves.
    fn stage(&mut self, set: BodySetId) -> Result<u64, &'static str> {
        self.ids(set)?;
        self.host_staged(set)
    }

    // The mount belongs to the VFS snapshot for the whole session.
    fn unstage(&mut self, _set: BodySetId) {}

    fn register(&mut self, set: BodySetId) -> Step {
        if let Err(why) = self.host_staged(set) {
            return Step::Failed(why);
        }
        match self.lookup(set) {
            Err(why) => Step::Failed(why),
            Ok([controls, _]) if controls != Fact::Yes => {
                Step::Failed("Texture controls inconclusive")
            }
            Ok([_, Fact::Yes]) => Step::Failed(UNPROVEN),
            Ok(_) => Step::Failed(NO_ROUTE),
        }
    }

    fn observe_set(&mut self, set: BodySetId) -> SetEvidence {
        let [controls_ok, textures] = self.lookup(set).unwrap_or_default();
        SetEvidence {
            host_staged: self.host_staged(set).is_ok(),
            // The host device has no retail mount, so a game read cannot happen.
            source_read: Fact::Unknown,
            // Two of the four names can be looked up. Finding them leaves the
            // drawables unknown, so this is never `Yes`.
            catalog_known: if textures == Fact::No {
                Fact::No
            } else {
                Fact::Unknown
            },
            controls_ok,
        }
    }

    // Unreachable while `register` cannot finish. First use also needs proof of
    // the drawable and of typed registry membership before any actor write.
    fn bind(&mut self, _set: BodySetId, _actor: ActorKey) -> Step {
        Step::Failed(UNPROVEN)
    }

    fn observe_actor(&mut self, set: BodySetId, actor: ActorKey) -> ActorEvidence {
        let wears_set = match self.ids(set) {
            Ok(ids) if self.gate.is_confirmed() => {
                match self.host.bridge.rendered_body_slots(actor.handle) {
                    Ok(slots) => match (slots.upper, slots.lower) {
                        (Some(u), Some(l))
                            if [u.drawable, u.albedo, l.drawable, l.albedo] == ids =>
                        {
                            Fact::Yes
                        }
                        _ => Fact::No,
                    },
                    Err(_) => Fact::Unknown,
                }
            }
            _ => Fact::Unknown,
        };
        ActorEvidence {
            wears_set,
            ..Default::default()
        }
    }

    // This route never writes to an actor, so there is nothing to put back.
    fn restore(&mut self, _actor: ActorKey) -> Step {
        Step::Done
    }

    // This route never publishes, so there is nothing to withdraw.
    fn release(&mut self, _set: BodySetId) -> Step {
        Step::Done
    }

    fn actor_alive(&self, actor: ActorKey) -> bool {
        self.host
            .main_snapshot
            .actors
            .iter()
            .any(|a| a.handle == actor.handle)
            && self.host.fit_binding(actor.handle) == Some(Binding(actor.incarnation))
    }

    fn abandon(&mut self) {}
}

impl<B: GameBridge> RuntimeHost<B> {
    /// `Err` with the logged reason while the off switch, Safe Mode or a
    /// skipped startup keeps native bodies off.
    pub(in crate::bodies) fn native_bodies_on(&self) -> Result<(), &'static str> {
        match self.bodies.assets.switch {
            Switch::Off(why) => Err(why),
            Switch::On if self.safe_mode_active || self.bodies.test_actor.disabled => Err(OFF),
            Switch::On => Ok(()),
        }
    }

    fn first_use_target(&self, slot: usize) -> Option<ActorKey> {
        self.fit_actor(slot)
            .map(|a| self.fit_target(a))
            .and_then(actor_key)
    }

    /// The selected package is verified and served by the host device.
    pub(in crate::bodies) fn first_use_staged(&self) -> bool {
        self.bodies.presets[self.bodies.choice]
            .package
            .as_ref()
            .is_some_and(|pkg| {
                self.bodies
                    .assets
                    .mounted(&self.vfs_snapshot, &pkg.identity)
            })
    }

    /// The lifecycle holds this slot's actor, so the witnessed path must wait.
    pub(in crate::bodies) fn first_use_active(&self, slot: usize) -> bool {
        self.first_use_target(slot).is_some_and(|key| {
            !matches!(
                self.bodies.assets.loader.status(key),
                BodyStatus::Vanilla | BodyStatus::Fallback(_)
            )
        })
    }

    pub(in crate::bodies) fn request_first_use(
        &mut self,
        slot: usize,
        gate: &SafetyGate,
    ) -> Result<(), &'static str> {
        self.native_bodies_on()?;
        let choice = self.bodies.choice;
        let set = self.bodies.presets[choice]
            .package
            .as_ref()
            .and_then(|pkg| BodySetId::from_hex(&pkg.identity))
            .ok_or("Invalid mesh identity")?;
        let key = self
            .first_use_target(slot)
            .ok_or("Select an available actor")?;
        let tick = self.last_tick;
        let mut loader = std::mem::take(&mut self.bodies.assets.loader);
        loader.set_enabled(true);
        let mut route = Rdr2Route { host: self, gate };
        let queued = loader
            .stage(&mut route, set, tick)
            .and_then(|()| loader.request_bind(set, key, gate, tick));
        self.bodies.assets.loader = loader;
        queued.map_err(Fallback::reason)?;
        self.mesh_result(slot, QUEUED, Some(choice));
        Ok(())
    }

    pub(in crate::bodies) fn restore_first_use(&mut self, slot: usize) {
        if let Some(key) = self.first_use_target(slot) {
            let tick = self.last_tick;
            self.bodies.assets.loader.request_restore(key, tick);
        }
    }

    /// Once per tick, from the startup check's call site. With nothing in
    /// flight this is two short scans and no game call. Work in flight is
    /// always ticked, so Safe Mode winds it down and a tripped gate stops it.
    pub(in crate::bodies) fn drive_body_lifecycle(&mut self, gate: &SafetyGate) {
        let idle = &self.bodies.assets.loader;
        if !idle.needs_tick() && idle.pending_events() == 0 {
            return;
        }
        let wanted = self.native_bodies_on().is_ok();
        let tick = self.last_tick;
        let mut loader = std::mem::take(&mut self.bodies.assets.loader);
        loader.set_enabled(wanted);
        loader.tick(&mut Rdr2Route { host: self, gate }, gate, tick);
        loader.drain_events(|event| self.log_load_event(event));
        self.bodies.assets.loader = loader;
    }

    fn log_load_event(&mut self, event: LoadEvent) {
        let (role, result) = match event.kind {
            EventKind::Staged => ("Body set", "Host staged"),
            EventKind::Evicted => ("Body set", "Evicted from host"),
            EventKind::RegisterStarted => ("Body set", "Registering"),
            EventKind::Registered => ("Body set", "Registered"),
            EventKind::RegisterFailed(why) => ("Body set not registered", why.reason()),
            EventKind::Released => ("Body set", "Released"),
            EventKind::BindStarted => ("Actor", "Binding"),
            EventKind::Bound => ("Actor", "Native body verified"),
            EventKind::RestoreStarted => ("Actor", "Restoring"),
            EventKind::Restored => ("Actor", "Restored"),
            EventKind::Fallback(why) => ("Vanilla body kept", why.reason()),
            EventKind::Unresolved(why) => ("Unresolved", why),
            EventKind::Abandoned => ("Body loading", "Stopped by the safety gate"),
        };
        let short = event.set.short_hex();
        self.log_body_event(Event::new(
            "native_body",
            role,
            result,
            [event.actor, EntityHandle::INVALID],
            std::str::from_utf8(&short).unwrap_or(""),
        ));
        let outcome = matches!(
            event.kind,
            EventKind::Bound | EventKind::Fallback(_) | EventKind::Unresolved(_)
        );
        if !outcome || !event.actor.is_valid() {
            return;
        }
        let slot = if event.actor == self.main_snapshot.player_handle {
            0
        } else if self.bodies.npc.is_some_and(|t| t.handle == event.actor) {
            1
        } else {
            return;
        };
        self.mesh_result(slot, result, None);
        if matches!(event.kind, EventKind::Bound) {
            self.push_toast_info("Native body", result);
        } else {
            self.push_toast_warning("Native body", result);
        }
    }
}

#[cfg(test)]
impl Assets {
    pub(in crate::bodies) fn switch_on_for_tests(&mut self) {
        self.switch = Switch::On;
    }
}

#[cfg(test)]
mod tests;
