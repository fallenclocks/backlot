//! Native slots are independently reversible. A verified file does not prove registration.
use super::*;
use backlot_bridge::bridge::{
    BodyBinding, BodySlotCommand as Command, BodySlotError as Error, BodySlotSource,
    BodySlotStatus as Status, PreparedBody, RenderedBodySlots, StreamedTextureStatus,
};

#[derive(Clone, Copy, Debug)]
struct Transaction {
    target: Target,
    applied: Option<usize>,
    requested: Option<usize>,
    pending: bool,
    restoring: bool,
    tick: TickId,
}

#[derive(Debug, Default)]
pub(super) struct Slot {
    current: Option<Transaction>,
    result: &'static str,
}

impl Slot {
    pub(super) fn transitioning(&self) -> bool {
        self.current.is_some_and(|t| t.pending || t.restoring)
    }

    pub(super) fn active(&self) -> bool {
        self.current.is_some()
    }
}

fn prepared(identity: &str, female: bool) -> Option<PreparedBody> {
    if !package::valid_digest(identity) {
        return None;
    }
    Some(PreparedBody {
        stem: identity.as_bytes()[..10].try_into().ok()?,
        female,
    })
}

fn ids(identity: &str) -> Option<[u32; 4]> {
    prepared(identity, false)?.ids()
}

pub(super) fn unique_ids(selected: &str, presets: &[Preset]) -> Result<[u32; 4], &'static str> {
    let keys = ids(selected).ok_or("Invalid mesh identity")?;
    if keys
        .iter()
        .enumerate()
        .any(|(i, k)| *k == 0 || keys[..i].contains(k))
        || presets
            .iter()
            .filter_map(|p| p.package.as_ref())
            .any(|other| {
                &*other.identity != selected
                    && ids(&other.identity).is_some_and(|v| v.iter().any(|k| keys.contains(k)))
            })
    {
        return Err("Ambiguous mesh identity");
    }
    Ok(keys)
}

pub(super) const NO_WEARER: &str = "No matching wearer";
pub(super) const NO_TEXTURE: &str = "Startup texture missing";

fn binding(target: Target) -> Option<BodyBinding> {
    let model = u32::try_from(target.model).ok()?;
    let owner = target.binding?.0;
    (target.handle.is_valid()
        && target.handle.gen != 0
        && target.seed != 0
        && owner != 0
        && model != 0)
        .then_some(BodyBinding {
            actor: target.handle,
            owner,
            model,
        })
}

fn matches_slots(slots: RenderedBodySlots, model: u32, keys: [u32; 4]) -> bool {
    let (Some(u), Some(l)) = (slots.upper, slots.lower) else {
        return false;
    };
    slots.model == model && [u.drawable, u.albedo, l.drawable, l.albedo] == keys
}

fn reason(error: Error) -> &'static str {
    match error {
        Error::GateClosed => "Story Mode required",
        Error::StaleActor => "Actor unavailable",
        Error::OwnerChanged => "Actor replaced",
        Error::Unsupported => "Mesh unsupported",
        Error::Unavailable => "Native slots unavailable",
        Error::Busy => "Actor busy",
        Error::Conflict => "Mesh conflict",
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    pub(crate) fn native_mesh_pending(&self) -> bool {
        self.bodies.native.iter().any(Slot::active)
    }

    pub(crate) fn native_mesh_bound(&self, actor: EntityHandle) -> bool {
        self.bodies
            .native
            .iter()
            .any(|s| s.current.is_some_and(|t| t.target.handle == actor))
    }

    pub(super) fn native_package_available(&self) -> bool {
        let p = &self.bodies.presets[self.bodies.choice];
        p.error.is_none()
            && p.package.as_ref().is_some_and(|pkg| {
                pkg.payload.len() == 3 && pkg.payload.iter().all(|part| part.maps[0].is_some())
            })
    }

    pub(super) fn native_label(&self, slot: usize) -> String {
        let state = &self.bodies.native[slot];
        if let Some(i) = state.current.and_then(|t| t.applied) {
            return format!("{} / {}", self.bodies.presets[i].name, state.result);
        }
        if state.result.is_empty() {
            if self.prepared_body_candidate(self.bodies.choice).is_some() {
                "Catalog only".into()
            } else {
                "Check worn pair".into()
            }
        } else {
            state.result.into()
        }
    }

    fn mesh_busy(&self, actor: EntityHandle) -> bool {
        self.runner.active_count() != 0
            || self.coat_restore_pending()
            || self.direct_clips.is_playing_clip(actor, None)
            || [
                LeaseScope::Appearance,
                LeaseScope::FullBodyScene,
                LeaseScope::VehicleSeat,
            ]
            .into_iter()
            .any(|scope| self.leases.has_scope(actor, scope))
    }

    fn source_for(
        &self,
        target: BodyBinding,
        keys: [u32; 4],
        gate: &backlot_bridge::SafetyGate,
    ) -> Result<BodySlotSource, &'static str> {
        let [upper_drawable, upper_albedo, lower_drawable, lower_albedo] = keys;
        for a in self.main_snapshot.actors.iter().take(32) {
            if !gate.is_confirmed() {
                return Err("Story Mode required");
            }
            if a.handle.raw == target.actor.raw
                || a.handle.raw == self.main_snapshot.player_handle.raw
                || self
                    .bodies
                    .npc
                    .is_some_and(|t| t.handle.raw == a.handle.raw)
                || a.flags.contains(ActorStateFlags::IS_PLAYER)
                || a.archetype_hash != u64::from(target.model)
                || self.native_mesh_bound(a.handle)
            {
                continue;
            }
            let Some(witness) = binding(self.fit_target(a)) else {
                continue;
            };
            if witness.owner == target.owner {
                continue;
            }
            if self
                .bridge
                .rendered_body_slots(a.handle)
                .is_ok_and(|s| matches_slots(s, target.model, keys))
            {
                return Ok(BodySlotSource {
                    witness,
                    upper_drawable,
                    upper_albedo,
                    lower_drawable,
                    lower_albedo,
                });
            }
        }
        Err(NO_WEARER)
    }

    fn start_native_mesh(
        &mut self,
        slot: usize,
        gate: &backlot_bridge::SafetyGate,
    ) -> Result<(), &'static str> {
        if self.safe_mode_active
            || !gate.is_confirmed()
            || !self.live_capabilities().contains(Capability::GameCommands)
        {
            return Err("Story Mode required");
        }
        if !self.native_package_available() {
            return Err("Select a textured mesh");
        }
        let choice = self.bodies.choice;
        let keys = unique_ids(
            &self.bodies.presets[choice]
                .package
                .as_ref()
                .unwrap()
                .identity,
            &self.bodies.presets,
        )?;
        let target = self
            .fit_actor(slot)
            .map(|a| self.fit_target(a))
            .ok_or("Select an available actor")?;
        let bound = binding(target).ok_or("Actor unavailable")?;
        if self.mesh_busy(target.handle)
            || self.bodies.clothing[slot].fitting_in_progress()
            || self.bodies.remove_on_apply
        {
            return Err("Actor busy or clothing pending");
        }
        let prior = self.bodies.native[slot].current;
        if prior.is_some_and(|t| t.pending || t.restoring || t.target != target) {
            return Err("Restore mesh first");
        }
        self.log_streaming_evidence(choice, keys, bound.actor, gate);
        // A local catalog and TXD visibility say nothing about the drawable
        // registry. Both paths need a separate, already-rendered pair.
        let command = if let Some(female) = self.prepared_body_candidate(choice) {
            for id in [keys[1], keys[3]] {
                if !gate.is_confirmed() {
                    return Err("Story Mode required");
                }
                match self.bridge.streamed_texture_status(id) {
                    Some(StreamedTextureStatus::Loaded | StreamedTextureStatus::Registered) => {}
                    Some(StreamedTextureStatus::Missing) => return Err(NO_TEXTURE),
                    None => return Err("Texture check unavailable"),
                }
            }
            let pkg = self.bodies.presets[choice].package.as_ref().unwrap();
            let src = prepared(&pkg.identity, female).ok_or("Invalid mesh identity")?;
            let witness = self.source_for(bound, keys, gate)?.witness;
            if prior.is_some() {
                Command::ChangePrepared(src, witness)
            } else {
                Command::BeginPrepared(src, witness)
            }
        } else {
            let source = self.source_for(bound, keys, gate)?;
            if prior.is_some() {
                Command::Change(source)
            } else {
                Command::Begin(source)
            }
        };
        if !gate.is_confirmed() || self.same_body_owner(target) != Some(true) {
            return Err("Actor unavailable");
        }
        let tx = Transaction {
            target,
            applied: prior.and_then(|t| t.applied),
            requested: Some(choice),
            pending: true,
            restoring: false,
            tick: self.last_tick,
        };
        self.native_command(slot, tx, command)
    }

    pub(super) fn mesh_result(&mut self, slot: usize, message: &'static str, choice: Option<usize>) {
        let actor = self.bodies.native[slot].current.map_or_else(
            || {
                if slot == 0 {
                    self.main_snapshot.player_handle
                } else {
                    self.bodies.npc.map_or(EntityHandle::INVALID, |t| t.handle)
                }
            },
            |t| t.target.handle,
        );
        self.bodies.native[slot].result = message;
        self.log_body_event(Event::new(
            "native_mesh",
            ["Player", "NPC"][slot],
            message,
            [actor, EntityHandle::INVALID],
            choice.map_or("", |i| self.bodies.presets[i].name.as_str()),
        ));
    }

    fn native_command(
        &mut self,
        slot: usize,
        mut tx: Transaction,
        cmd: Command,
    ) -> Result<(), &'static str> {
        tx.tick = self.last_tick;
        let bound = binding(tx.target).ok_or("Actor unavailable")?;
        let status = self.bridge.body_slot_transaction(bound, cmd);
        let mut keep = true;
        let message = match status {
            Ok(Status::Applied) => {
                tx.applied = tx.requested.or(tx.applied);
                tx.pending = false;
                "Tags verified"
            }
            Ok(Status::Pending) => {
                tx.pending = true;
                "Pending"
            }
            Ok(Status::RecoveryPending) => {
                tx.pending = true;
                "Recovery pending"
            }
            Ok(Status::Restored) => {
                keep = false;
                "Restored"
            }
            Ok(Status::RolledBack) => {
                tx.pending = false;
                keep = tx.applied.is_some();
                "Rolled back"
            }
            Err(err) => {
                if err == Error::OwnerChanged {
                    self.bodies.native[slot].current = None;
                } else if let Some(old) = self.bodies.native[slot].current.as_mut() {
                    old.tick = self.last_tick;
                }
                return Err(reason(err));
            }
        };
        self.bodies.native[slot].current = keep.then_some(tx);
        if self.bodies.native[slot].result != message || !matches!(cmd, Command::Poll) {
            self.mesh_result(slot, message, tx.requested.or(tx.applied));
        }
        Ok(())
    }

    pub(super) fn restore_native_mesh(&mut self, slot: usize) -> Result<(), &'static str> {
        let Some(mut tx) = self.bodies.native[slot].current else {
            return Ok(());
        };
        if self.mesh_busy(tx.target.handle) {
            return Err("Actor busy");
        }
        tx.restoring = true;
        self.native_command(slot, tx, Command::Restore)?;
        if self.bodies.native[slot].active() {
            return Err("Restore pending");
        }
        Ok(())
    }

    pub(crate) fn release_native_meshes(&mut self) {
        for slot in 0..2 {
            if let Err(msg) = self.restore_native_mesh(slot) {
                self.mesh_result(slot, msg, None);
            }
        }
    }

    pub(super) fn poll_native_meshes(&mut self) {
        for slot in 0..2 {
            let Some(tx) = self.bodies.native[slot].current else {
                continue;
            };
            if tx.tick == self.last_tick {
                continue;
            }
            let lost = self.safe_mode_active || self.retained_actor(slot, tx.target).is_none();
            let result = if (lost || tx.restoring) && !tx.pending {
                self.restore_native_mesh(slot)
            } else if tx.pending {
                self.native_command(slot, tx, Command::Poll)
            } else {
                continue;
            };
            if let Err(msg) = result {
                if self.bodies.native[slot].result == msg {
                    continue;
                }
                self.mesh_result(slot, msg, tx.requested);
            }
        }
    }

    /// The off switch comes first. With no actor wearing the pair yet, a set
    /// that is staged on the host is a first use, and only the lifecycle may
    /// attempt that. It keeps the vanilla body and logs why when it cannot.
    fn apply_native_mesh(
        &mut self,
        slot: usize,
        gate: &backlot_bridge::SafetyGate,
    ) -> Result<(), &'static str> {
        self.native_bodies_on()?;
        if self.first_use_active(slot) {
            return Err("Actor busy");
        }
        match self.start_native_mesh(slot, gate) {
            Err(NO_WEARER | NO_TEXTURE) if self.first_use_staged() => {
                self.request_first_use(slot, gate)
            }
            other => other,
        }
    }

    pub(super) fn native_action(&mut self, index: usize, gate: &backlot_bridge::SafetyGate) {
        let slot = index % 2;
        let result = if !gate.is_confirmed() {
            Err("Story Mode required")
        } else if index < 2 {
            self.apply_native_mesh(slot, gate)
        } else {
            self.restore_first_use(slot);
            self.restore_native_mesh(slot)
        };
        if let Err(msg) = result {
            self.mesh_result(slot, msg, Some(self.bodies.choice));
            self.push_toast_warning("Native mesh", msg);
        } else {
            self.push_toast_info("Native mesh", self.bodies.native[slot].result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::{
        bridge::RenderedBodySlot, joaat, AnimDictHash, AnimDictStatus, BridgeCapabilities,
        MockBridge, SurfaceHit,
    };

    struct Probe {
        mock: MockBridge,
        witness: EntityHandle,
        rendered: RenderedBodySlots,
        textures: Option<(u32, u32)>,
        commands: Vec<(EntityHandle, Command)>,
    }

    impl GameBridge for Probe {
        fn streamed_texture_status(&self, id: u32) -> Option<StreamedTextureStatus> {
            let (a, b) = self.textures?;
            Some(if id == a || id == b {
                StreamedTextureStatus::Registered
            } else {
                StreamedTextureStatus::Missing
            })
        }
        fn capabilities(&self) -> BridgeCapabilities {
            self.mock.capabilities()
        }
        fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
            self.mock.capture_snapshot(tick, out);
        }
        fn execute_commands(&mut self, _: TickId, _: &[StampedCommand]) -> u32 {
            panic!("unexpected fit command")
        }
        fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
            self.mock.anim_dict_status(dict)
        }
        fn raycast_surface(
            &self,
            _: [f32; 3],
            _: [f32; 3],
            _: f32,
            _: &[EntityHandle],
        ) -> Option<SurfaceHit> {
            None
        }
        fn resolve_actor_native_binding(&self, actor: EntityHandle) -> Option<(u64, u64)> {
            self.mock.resolve_actor_native_binding(actor)
        }
        fn rendered_body_slots(
            &self,
            actor: EntityHandle,
        ) -> Result<RenderedBodySlots, &'static str> {
            if actor == self.witness {
                Ok(self.rendered)
            } else {
                Err("unsupported")
            }
        }
        fn body_slot_transaction(
            &mut self,
            target: BodyBinding,
            cmd: Command,
        ) -> Result<Status, Error> {
            self.commands.push((target.actor, cmd));
            Ok(match cmd {
                Command::Begin(_) | Command::BeginPrepared(..) => Status::Pending,
                Command::Change(_) | Command::ChangePrepared(..) => Status::RolledBack,
                Command::Poll => Status::Applied,
                Command::Restore => Status::Restored,
            })
        }
    }

    #[test]
    fn native_selection_requires_exact_independent_witness_and_restores_each_actor() {
        let mut mock = MockBridge::default();
        let [player, npc, witness] = [1u64, 2, 3].map(|seed| {
            let h = mock.spawn_actor(
                seed,
                TransformPod::IDENTITY,
                SkeletonMetrics::preset_average(),
                seed == 1,
            );
            let mut flags = ActorStateFlags::BONES_LIVE_WORLD_SPACE;
            flags.set(ActorStateFlags::IS_PLAYER, seed == 1);
            mock.set_actor_flags(h, flags);
            mock.set_actor_native_binding(h, 100 + seed, 1);
            h
        });
        let id = "a".repeat(64);
        let [u, ua, l, la] = ids(&id).unwrap();
        assert_eq!(u, joaat("bl_aaaaaaaaaa_u"));
        assert_eq!(la, joaat("bl_aaaaaaaaaa_l_ab"));
        let slot = |drawable, albedo| {
            Some(RenderedBodySlot {
                category: 1,
                drawable,
                albedo,
                normal: 1,
                material: 1,
            })
        };
        let rendered = RenderedBodySlots {
            model: 0x1000,
            upper: slot(u, ua),
            lower: slot(l, la),
        };
        let mut h = RuntimeHost::new(
            Probe {
                mock,
                witness: npc,
                rendered,
                commands: vec![],
                textures: None,
            },
            &[],
        );
        h.bodies.assets.switch_on_for_tests();
        h.bridge.capture_snapshot(1, &mut h.main_snapshot);
        h.bodies.npc = Some(
            h.fit_target(
                h.main_snapshot
                    .actors
                    .iter()
                    .find(|a| a.handle == npc)
                    .unwrap(),
            ),
        );
        let pkg = package::Package {
            identity: id.clone().into(),
            payload: (0..3)
                .map(|_| package::LoadedPart {
                    mesh: catalog::tests::fixture(),
                    normal_space: "model".into(),
                    maps: [
                        Some(package::Texture {
                            width: 4,
                            height: 4,
                            levels: 1,
                            dxgi: 71,
                            bytes: vec![0; 8],
                        }),
                        None,
                        None,
                        None,
                    ],
                })
                .collect::<Vec<_>>()
                .into(),
            ..Default::default()
        };
        h.bodies.presets[0].package = Some(pkg.clone());
        let gate = backlot_bridge::SafetyGate::new(1);
        assert!(h.start_native_mesh(0, &gate).is_err());
        gate.observe(backlot_bridge::SessionProbe::SinglePlayer, false);
        assert_eq!(h.start_native_mesh(0, &gate), Err("No matching wearer"));
        h.bridge.witness = witness;
        h.bridge.rendered.lower = slot(l, la ^ 1);
        assert_eq!(h.start_native_mesh(0, &gate), Err("No matching wearer"));
        h.bridge.rendered = rendered;
        h.bodies.presets[1].package = Some(package::Package {
            identity: format!("aaaaaaaaaa{}", "b".repeat(54)).into(),
            ..pkg
        });
        assert_eq!(
            h.start_native_mesh(0, &gate),
            Err("Ambiguous mesh identity")
        );
        h.bodies.presets[1].package = None;
        assert!(h.bridge.commands.is_empty());
        for i in 0..2 {
            h.start_native_mesh(i, &gate).unwrap();
        }
        assert!(h.remove_confirmed_clothing(0).is_err());
        h.bridge.witness = EntityHandle::INVALID;
        h.last_tick += 1;
        h.poll_native_meshes();
        assert!(h.native_label(0).contains("Tags verified"));
        assert!(h.native_mesh_bound(player) && h.native_mesh_bound(npc));
        assert!(h.bodies.fits.iter().all(Option::is_none));
        h.bridge.witness = witness;
        h.start_native_mesh(1, &gate).unwrap();
        assert!(h.native_label(1).contains("Rolled back"));
        h.restore_native_mesh(0).unwrap();
        assert!(!h.native_mesh_bound(player) && h.native_mesh_bound(npc));
        h.release_native_meshes();
        assert!(!h.native_mesh_pending());
        assert!(h.bridge.commands.iter().all(|(actor, _)| *actor != witness));

        // A matching directory alone cannot authorize even the initial attempt.
        h.bridge.witness = EntityHandle::INVALID;
        h.bodies.startup_matched = true;
        assert_eq!(h.start_native_mesh(0, &gate), Err("No matching wearer"));
        native_assets::startup::mount_fixture(&mut h, 0);
        let sent = h.bridge.commands.len();
        assert_eq!(
            h.start_native_mesh(0, &gate),
            Err("Texture check unavailable")
        );
        h.bridge.textures = Some((ua, 0));
        assert_eq!(
            h.start_native_mesh(0, &gate),
            Err("Startup texture missing")
        );
        assert_eq!(h.bridge.commands.len(), sent);
        h.bridge.textures = Some((ua, la));
        // No wearer or target is needed to check dictionary visibility. The
        // test bridge lacks the stock control, so even two hits are inconclusive.
        let cold_gate = backlot_bridge::SafetyGate::new(1);
        assert_eq!(h.probe_next_startup_body(&cold_gate), None);
        cold_gate.observe(backlot_bridge::SessionProbe::SinglePlayer, false);
        h.bodies.choice = 1;
        assert_eq!(h.probe_next_startup_body(&cold_gate), Some("Texture controls inconclusive"));
        assert_eq!(h.bodies.choice, 1);
        assert_eq!(h.probe_next_startup_body(&cold_gate), None);
        h.bodies.choice = 0;
        assert_eq!(h.check_mesh_registration(&gate), "Texture controls inconclusive");
        assert_eq!(h.bridge.commands.len(), sent);
        for i in 0..2 {
            assert_eq!(h.start_native_mesh(i, &gate), Err("No matching wearer"));
        }
        assert_eq!(h.bridge.commands.len(), sent);
        assert!(!h.native_mesh_pending());
        h.bridge.witness = witness;
        for i in 0..2 {
            h.start_native_mesh(i, &gate).unwrap();
            assert!(
                matches!(h.bridge.commands.last(), Some((_, Command::BeginPrepared(src, w))) if w.actor == witness && src.ids()==Some([u,ua,l,la]))
            );
            assert_eq!(h.native_label(i), "Pending");
        }
        h.last_tick += 1;
        h.poll_native_meshes();
        assert!(h.native_label(0).contains("Tags verified"));
        h.bridge.witness = EntityHandle::INVALID;
        let sent = h.bridge.commands.len();
        assert_eq!(h.start_native_mesh(1, &gate), Err("No matching wearer"));
        assert_eq!(h.bridge.commands.len(), sent);
        assert!(h.native_mesh_bound(npc));
        h.bridge.witness = witness;
        h.start_native_mesh(1, &gate).unwrap();
        assert!(matches!(
            h.bridge.commands.last(),
            Some((_, Command::ChangePrepared(..)))
        ));
        assert!(h.native_label(1).contains("Rolled back"));
        h.restore_native_mesh(0).unwrap();
        assert!(!h.native_mesh_bound(player) && h.native_mesh_bound(npc));
        h.release_native_meshes();
        assert!(!h.native_mesh_pending());
    }
}
