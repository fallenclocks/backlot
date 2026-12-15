//! The bridge owns the spawned ped. Runtime owns only a request and a verified
//! snapshot identity. Never derive an ownership claim from proximity or focus.
use super::*;
use backlot_bridge::bridge::{TestActorCommand as Command, TestActorStatus as Status};

#[derive(Debug, Default)]
pub(super) struct OwnedActor {
    pub(super) disabled: bool,
    pub(super) state: State,
    pub(super) message: &'static str,
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) enum State {
    #[default]
    Empty,
    Pending(Option<EntityHandle>),
    Selected(Target),
    Retry(Option<EntityHandle>),
}

impl State {
    fn handle(self) -> Option<EntityHandle> {
        match self {
            Self::Empty => None,
            Self::Pending(h) | Self::Retry(h) => h,
            Self::Selected(t) => Some(t.handle),
        }
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    pub(crate) fn has_test_actor(&self) -> bool {
        !matches!(self.bodies.test_actor.state, State::Empty)
    }

    pub(super) fn test_actor_label(&self) -> String {
        let owned = &self.bodies.test_actor;
        if owned.message.is_empty() {
            "None".into()
        } else if let Some(actor) = owned.state.handle() {
            format!("{} #{}", owned.message, actor.raw)
        } else {
            owned.message.into()
        }
    }

    fn actor_event(&mut self, message: &'static str, handle: Option<EntityHandle>) {
        self.bodies.test_actor.message = message;
        self.log_body_event(Event::new(
            "test_actor",
            "NPC",
            message,
            [
                handle.unwrap_or(EntityHandle::INVALID),
                EntityHandle::INVALID,
            ],
            "",
        ));
    }

    fn actor_busy(&self, actor: EntityHandle) -> bool {
        self.preserves_appearance(actor)
            || self.active_custom_bodies.contains_key(&actor)
            || self.direct_clips.is_playing_clip(actor, None)
            || [
                LeaseScope::FullBodyScene,
                LeaseScope::VehicleSeat,
                LeaseScope::Appearance,
                LeaseScope::AiPackage,
                LeaseScope::UpperBodyGesture,
                LeaseScope::GazeAndSpeech,
                LeaseScope::ObserveOnly,
            ]
            .into_iter()
            .any(|scope| self.leases.has_scope(actor, scope))
    }

    fn cast_busy(&self) -> bool {
        self.runner.active_count() != 0
            || self.runner.active_fading_release_count() != 0
            || self.preview_instance().is_some()
            || self.coat_restore_pending()
    }

    pub(super) fn spawn_test_actor(&mut self, female: bool) -> Result<(), &'static str> {
        let result = self.try_spawn_test_actor(female);
        if let Err(reason) = result {
            if !self.has_test_actor() {
                self.bodies.test_actor.message = reason;
            }
            self.log_body_event(Event::new(
                "test_actor",
                if female {
                    "Spawn woman rejected"
                } else {
                    "Spawn man rejected"
                },
                reason,
                [EntityHandle::INVALID; 2],
                "",
            ));
        }
        result
    }

    fn try_spawn_test_actor(&mut self, female: bool) -> Result<(), &'static str> {
        if self.has_test_actor() {
            return Err("Remove the test actor first");
        }
        let player = self.main_snapshot.player_handle;
        let caps = self.live_capabilities();
        if self.safe_mode_active
            || self.bodies.test_actor.disabled
            || !caps.contains(Capability::GameCommands)
            || !caps.contains(Capability::SkeletonPose)
            || !player.is_valid()
            || self.fit_actor(0).is_none()
            || self.fit_binding(player).is_none()
        {
            return Err("Test actor unavailable");
        }
        if self.cast_busy()
            || self.actor_busy(player)
            || self.bodies.npc.is_some_and(|t| self.actor_busy(t.handle))
        {
            return Err("Cast busy");
        }
        if self.bodies.native[1].active() { return Err("Restore the NPC mesh first"); }
        if self.bodies.fits[1].is_some() || self.bodies.clothing[1].has_snapshot() {
            return Err("Restore the NPC fit first");
        }
        let command = if female {
            Command::SpawnFemale
        } else {
            Command::SpawnMale
        };
        let handle = match self.bridge.test_actor(command) {
            Ok(Status::Ready(actor)) => Some(actor),
            Ok(Status::Loading) => None,
            Ok(Status::Empty) => return Err("Spawn unavailable"),
            Err(reason) => return Err(reason),
        };
        self.require_explicit_pair();
        self.bodies.npc = None;
        self.bodies.clothing[1] = Default::default();
        self.bodies.test_actor.state = State::Pending(handle);
        self.actor_event(
            if female {
                "Spawning woman"
            } else {
                "Spawning man"
            },
            handle,
        );
        Ok(())
    }

    // Called only after capture, never from repeated menu reconciliation against
    // a pre-spawn snapshot. Once selected, never re-bind a recycled handle.
    pub(crate) fn poll_test_actor(&mut self) {
        let previous = match self.bodies.test_actor.state {
            State::Pending(h) => h,
            State::Selected(target) if self.bodies.npc != Some(target) => {
                self.bodies.test_actor.state = State::Retry(Some(target.handle));
                self.actor_event("Lost actor - remove", Some(target.handle));
                return;
            }
            _ => return,
        };
        if self.safe_mode_active
            || self.bodies.test_actor.disabled
            || !self.live_capabilities().contains(Capability::GameCommands)
            || self.cast_busy()
        {
            return;
        }
        let actor = match self.bridge.test_actor(Command::Poll) {
            Ok(Status::Loading) => return,
            Ok(Status::Ready(h)) if previous.is_none_or(|old| old == h) => h,
            Ok(Status::Empty) => {
                self.bodies.test_actor.state = State::Empty;
                self.actor_event("Spawn ended", previous);
                return;
            }
            result => {
                self.bodies.test_actor.state = State::Retry(previous);
                self.actor_event(
                    result.err().unwrap_or("Identity changed - remove"),
                    previous,
                );
                return;
            }
        };
        if previous.is_none() {
            self.bodies.test_actor.state = State::Pending(Some(actor));
            self.actor_event("Waiting for pose", Some(actor));
        }
        if actor.raw == self.main_snapshot.player_handle.raw || self.actor_busy(actor) {
            return;
        }
        let Some(a) = self.main_snapshot.actors.iter().find(|a| {
            a.handle == actor
                && !a.flags.contains(ActorStateFlags::IS_PLAYER)
                && self.fit_distance(a).is_some()
        }) else {
            return;
        };
        let target = self.fit_target(a);
        if target.binding.is_none() || self.same_body_owner(target) != Some(true) {
            return;
        }
        self.require_explicit_pair();
        self.bodies.npc = Some(target);
        self.bodies.test_actor.state = State::Selected(target);
        self.actor_event("Selected", Some(actor));
    }

    pub(crate) fn remove_test_actor(&mut self) -> Result<(), &'static str> {
        let result = self.try_remove_test_actor();
        if let Err(reason) = result {
            let actor = self
                .bodies
                .test_actor
                .state
                .handle()
                .unwrap_or(EntityHandle::INVALID);
            self.bodies.test_actor.message = reason;
            self.log_body_event(Event::new(
                "test_actor",
                "Remove rejected",
                reason,
                [actor, EntityHandle::INVALID],
                "",
            ));
        }
        result
    }

    fn try_remove_test_actor(&mut self) -> Result<(), &'static str> {
        if !self.has_test_actor() {
            return Ok(());
        }
        let actor = self.bodies.test_actor.state.handle();
        if !self.cast_busy() { self.restore_native_mesh(1)?; }
        if self.cast_busy()
            || actor.is_some_and(|a| {
                self.actor_busy(a)
                    || self
                        .pending_init_cmds
                        .iter()
                        .chain(&self.cmd_scratch)
                        .any(|cmd| preview::targets_actor(cmd, a))
            })
        {
            return Err("Release the test actor first");
        }
        if let Some(fit) = self.bodies.fits[1] {
            if Some(fit.target.handle) != actor {
                return Err("NPC fit belongs to another actor");
            }
            self.restore_fit(1)?;
        }
        if self.bodies.clothing[1].has_snapshot() {
            return Err("Dress the test actor first");
        }
        self.require_explicit_pair();
        self.bodies.npc = None;
        self.bodies.test_actor.state = State::Retry(actor);
        match self.bridge.test_actor(Command::Remove) {
            Ok(Status::Empty) => {
                self.bodies.test_actor.state = State::Empty;
                self.bodies.clothing[1] = Default::default();
                self.actor_event("Removed", actor);
                Ok(())
            }
            result => Err(result.err().unwrap_or("Retry removal")),
        }
    }
}
