//! Session-local proportion fits. The native skeleton owns the persistent layer.
//! Restore removes only our mask. Meshes, outfits and unrelated layers stay intact.
use super::*;
use backlot_bridge::{bones::SKEL_SPINE3, BODY_PROPORTION_CLIP_HASH, BODY_PROPORTION_MASK};

mod catalog;
use catalog::Preset;

const ACTIONS: [&str; 6] = [
    "backlot.sys.bodies.next",
    "backlot.sys.bodies.player.apply",
    "backlot.sys.bodies.player.restore",
    "backlot.sys.bodies.npc.next",
    "backlot.sys.bodies.npc.apply",
    "backlot.sys.bodies.npc.restore",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    handle: EntityHandle,
    seed: u64,
    model: u64,
}

impl From<&ActorSnapshot> for Target {
    fn from(a: &ActorSnapshot) -> Self {
        Self {
            handle: a.handle,
            seed: a.actor_seed,
            model: a.archetype_hash,
        }
    }
}

#[derive(Debug)]
pub(super) struct Bodies {
    presets: Vec<Preset>,
    choice: usize,
    npc: Option<Target>,
    // Player and selected NPC respectively. Only successful dispatches are tracked.
    fits: [Option<(Target, usize)>; 2],
}

impl Default for Bodies {
    fn default() -> Self {
        Self {
            presets: [
                ("Broad", [1.05, 1.02, 1.01]),
                ("Lean", [0.97, 0.96, 0.97]),
                ("Athletic", [1.02, 1.05, 1.04]),
            ]
            .into_iter()
            .map(|(name, scales)| Preset {
                name: name.into(),
                scales,
            })
            .collect(),
            choice: 0,
            npc: None,
            fits: [None; 2],
        }
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    pub(super) fn load_bodies(&mut self, dir: &Path) {
        self.release_bodies();
        self.bodies = Bodies::default();
        self.bodies.presets.extend(catalog::load(dir));
    }

    fn fit_distance(&self, a: &ActorSnapshot) -> Option<f32> {
        let player = self
            .main_snapshot
            .actors
            .iter()
            .find(|p| p.handle == self.main_snapshot.player_handle && p.handle.is_valid())?;
        let d = player.root.position_vec3().distance(a.root.position_vec3());
        // Native falls back to a synthetic biped even on unrelated rigs.
        // Require measured bilateral hand and limb bones before fitting.
        let bones = self.main_snapshot.bones_for(a);
        (d <= 8.0
            && a.flags.contains(ActorStateFlags::BONES_LIVE_WORLD_SPACE)
            && [
                SKEL_SPINE3,
                SKEL_L_HAND,
                SKEL_R_HAND,
                SKEL_L_UPPER_ARM,
                SKEL_R_UPPER_ARM,
                SKEL_L_THIGH,
                SKEL_R_THIGH,
            ]
            .into_iter()
            .all(|id| bones.iter().any(|(bone, _)| *bone == id))
            && a.handle.is_valid()
            && a.handle.gen != 0
            && a.actor_seed != 0
            && a.archetype_hash != 0
            && a.health_norm > 0.0
            && a.health_norm.is_finite()
            && !a.flags.intersects(
                ActorStateFlags::DEAD | ActorStateFlags::DOWNED | ActorStateFlags::RAGDOLL,
            )
            && a.skeleton.arm_span_mm > 0
            && a.skeleton.pelvis_height_mm > 0
            && !self.runner.is_actor_in_scene(a.handle)
            && !self.direct_clips.is_playing_clip(a.handle, None)
            && !self.active_custom_bodies.contains_key(&a.handle)
            && ![
                LeaseScope::FullBodyScene,
                LeaseScope::UpperBodyGesture,
                LeaseScope::Appearance,
            ]
            .into_iter()
            .any(|scope| self.leases.has_scope(a.handle, scope)))
        .then_some(d)
    }

    fn fit_actor(&self, slot: usize) -> Option<&ActorSnapshot> {
        self.main_snapshot.actors.iter().find(|a| {
            let player = self.main_snapshot.player_handle;
            let selected = if slot == 0 {
                a.handle == player
            } else {
                a.handle.raw != player.raw
                    && !a.flags.contains(ActorStateFlags::IS_PLAYER)
                    && self.bodies.npc == Some(Target::from(*a))
            };
            selected && self.fit_distance(a).is_some()
        })
    }

    fn next_fit_npc(&mut self) -> Result<(), &'static str> {
        let previous = self.bodies.npc;
        let next = self
            .main_snapshot
            .actors
            .iter()
            .filter(|a| {
                a.handle.raw != self.main_snapshot.player_handle.raw
                    && !a.flags.contains(ActorStateFlags::IS_PLAYER)
            })
            .filter_map(|a| Some((Target::from(a), self.fit_distance(a)?)))
            .min_by(|(a, da), (b, db)| {
                if let Some(prev) = previous {
                    let key = |t: &Target| (t.handle <= prev.handle, t.handle);
                    key(a).cmp(&key(b))
                } else {
                    let focus = self.main_snapshot.lock_on_target;
                    (Some(a.handle) != focus)
                        .cmp(&(Some(b.handle) != focus))
                        .then(da.total_cmp(db))
                        .then(a.handle.cmp(&b.handle))
                }
            })
            .map(|(t, _)| t);
        if next != previous {
            self.restore_fit(1)?;
            self.bodies.npc = next;
        }
        next.map(|_| ()).ok_or("No eligible NPC within 8 m")
    }

    fn dispatch_fit(&mut self, actor: EntityHandle, overrides: Vec<BonePoseOverride>) -> bool {
        let cmd = StampedCommand {
            issued_tick: self.last_tick,
            command: SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash: BODY_PROPORTION_CLIP_HASH,
                bone_mask: BODY_PROPORTION_MASK,
                additive: false,
                weight: if overrides.is_empty() { 0.0 } else { 1.0 },
                overrides,
            },
        };
        // Reports accumulate across batches. Preserve earlier diagnostics without
        // attributing a previous refusal to this one-command dispatch.
        let prior = self.bridge.take_op_report();
        self.note_op_report(prior);
        let dropped = self.bridge.execute_commands(self.last_tick, &[cmd]);
        let report = self.bridge.take_op_report();
        self.note_op_report(report);
        dropped == 0
            && !report.is_failed(BridgeOp::BonePoseOverrides)
            && !report.is_unsupported(BridgeOp::BonePoseOverrides)
    }

    fn apply_fit(&mut self, slot: usize) -> Result<(), &'static str> {
        let caps = self.live_capabilities();
        if self.safe_mode_active
            || !caps.contains(Capability::GameCommands)
            || !caps.contains(Capability::SkeletonPose)
        {
            return Err("Skeleton pose unavailable");
        }
        let actor = self.fit_actor(slot).map(Target::from).ok_or(if slot == 0 {
            "Player unavailable"
        } else {
            "Select a nearby NPC first"
        })?;
        if self.bodies.fits[slot].is_some_and(|(old, _)| old != actor) {
            self.restore_fit(slot)?;
        }
        let choice = self.bodies.choice;
        let [chest, arms, thighs] = self.bodies.presets[choice].scales;
        let overrides = [
            (SKEL_SPINE3, chest),
            (SKEL_L_UPPER_ARM, arms),
            (SKEL_R_UPPER_ARM, arms),
            (SKEL_L_THIGH, thighs),
            (SKEL_R_THIGH, thighs),
        ]
        .into_iter()
        .map(|(bone_id, scale)| BonePoseOverride {
            bone_id,
            local_translation: None,
            local_rotation: None,
            local_scale: Some([scale.clamp(0.94, 1.06); 3]),
            weight: 1.0,
        })
        .collect();
        if !self.dispatch_fit(actor.handle, overrides) {
            return Err("Bridge rejected fit");
        }
        self.bodies.fits[slot] = Some((actor, choice));
        Ok(())
    }

    fn restore_fit(&mut self, slot: usize) -> Result<(), &'static str> {
        if let Some((actor, _)) = self.bodies.fits[slot] {
            if !self.dispatch_fit(actor.handle, Vec::new()) {
                return Err("Bridge rejected restore");
            }
            self.bodies.fits[slot] = None;
        }
        Ok(())
    }

    pub(super) fn release_bodies(&mut self) {
        for slot in 0..2 {
            let _ = self.restore_fit(slot);
        }
        self.forget_bodies();
    }

    pub(super) fn forget_bodies(&mut self) {
        self.bodies.fits = [None; 2];
        self.bodies.npc = None;
    }

    // Called under LiveBootstrapSession's confirmed gate after snapshot capture.
    // Never re-apply every frame. A stale actor gets only a mask-specific release.
    pub(super) fn reconcile_bodies(&mut self) {
        for slot in 0..2 {
            let Some((target, _)) = self.bodies.fits[slot] else {
                continue;
            };
            let release = self.safe_mode_active
                || !self.live_capabilities().contains(Capability::SkeletonPose)
                || self.fit_actor(slot).map(Target::from) != Some(target);
            if release
                && self.restore_fit(slot).is_err()
                && !self
                    .main_snapshot
                    .actors
                    .iter()
                    .any(|a| Target::from(a) == target)
            {
                // A despawned handle can no longer accept commands.
                self.bodies.fits[slot] = None;
            }
        }
        if self.bodies.npc.is_some() && self.fit_actor(1).is_none() {
            self.bodies.npc = None;
        }
    }

    pub(super) fn register_bodies_tab(&mut self, owner_id: u64) {
        let tab_id_hash = hash_canonical_str("backlot.sys.bodies");
        if self
            .menu_host
            .register_tab(MenuTab {
                id_hash: tab_id_hash,
                owner_id,
                title: "Bodies".into(),
                priority: -99,
            })
            .is_err()
        {
            return;
        }
        let state = |slot: usize| {
            self.bodies.fits[slot].map_or_else(
                || "No fit".to_owned(),
                |(_, i)| format!("Sent: {}", self.bodies.presets[i].name),
            )
        };
        let npc = self.fit_actor(1).map_or_else(
            || "Select within 8 m".into(),
            |a| {
                format!(
                    "{}#{} / {:.1} m",
                    if Some(a.handle) == self.main_snapshot.lock_on_target {
                        "Focus "
                    } else {
                        ""
                    },
                    a.handle.raw,
                    self.fit_distance(a).unwrap_or_default()
                )
            },
        );
        let rows = [
            (
                "Next fit",
                self.bodies.presets[self.bodies.choice].name.clone(),
            ),
            ("Apply to player", state(0)),
            ("Restore player", "Clear fit".into()),
            ("Next NPC", npc),
            ("Apply to NPC", state(1)),
            ("Restore NPC", "Clear fit".into()),
        ];
        for (i, (label, value)) in rows.into_iter().enumerate() {
            let id_hash = hash_canonical_str(ACTIONS[i]);
            if self
                .menu_host
                .register_item(MenuItem {
                    id_hash,
                    owner_id,
                    tab_id_hash,
                    label: label.into(),
                    value: MenuValue::Action,
                    priority: 100 - i as i32,
                })
                .is_ok()
            {
                self.menu_host.set_item_value_label(id_hash, value);
            }
        }
        let _ = self.menu_host.register_item(MenuItem {
            id_hash: hash_canonical_str("backlot.sys.bodies.mode"),
            owner_id,
            tab_id_hash,
            label: "Proportions only".into(),
            value: MenuValue::ReadOnly("No mesh swap".into()),
            priority: 90,
        });
    }

    pub(super) fn handle_bodies_action(&mut self, item: u64) -> bool {
        let Some(i) = ACTIONS
            .iter()
            .position(|key| hash_canonical_str(key) == item)
        else {
            return false;
        };
        self.reconcile_bodies();
        let result = match i {
            0 => {
                self.bodies.choice = (self.bodies.choice + 1) % self.bodies.presets.len();
                Ok(())
            }
            3 => self.next_fit_npc(),
            1 | 4 => self.apply_fit(i / 3),
            _ => self.restore_fit(i / 3),
        };
        match result {
            Err(reason) => self.push_toast_warning("Bodies", reason),
            Ok(()) if matches!(i, 1 | 4) => self.push_toast_info("Bodies", "Proportion fit sent"),
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::{mock::MockObstacle, MockBridge, ObstacleKind};

    fn fixture() -> (RuntimeHost<MockBridge>, EntityHandle, EntityHandle) {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        bridge.set_terrain_slope_deg(4.0);
        bridge.set_world_perception_enabled(true);
        bridge.add_mock_obstacle(MockObstacle::new(
            ObstacleKind::Wall,
            [0.0, 3.0, 1.5],
            [3.0, 0.1, 1.5],
        ));
        let mut spawn = |seed, x| {
            let handle = bridge.spawn_actor(
                seed,
                TransformPod {
                    position: [x, 0.0, 0.0],
                    ..TransformPod::IDENTITY
                },
                SkeletonMetrics::preset_average(),
                seed == 1,
            );
            let mut flags = ActorStateFlags::BONES_LIVE_WORLD_SPACE;
            flags.set(ActorStateFlags::IS_PLAYER, seed == 1);
            assert!(bridge.set_actor_flags(handle, flags));
            handle
        };
        let player = spawn(1, 0.0);
        spawn(2, 3.0);
        let npc = spawn(3, 1.0);
        let mut host = RuntimeHost::new(bridge, &[]);
        assert!(host.guarded_tick(1));
        host.sync_builtin_system_tabs();
        (host, player, npc)
    }

    #[test]
    fn independent_scale_layers_and_cleanup() {
        let (mut host, player, npc) = fixture();
        for i in [1, 0, 3, 4] {
            host.handle_builtin_system_action(hash_canonical_str(ACTIONS[i]));
        }
        for (actor, chest) in [(player, 1.05), (npc, 0.97)] {
            let poses = host.bridge.last_pose_overrides(actor).unwrap();
            assert_eq!(poses.len(), 5);
            assert_eq!(poses[0].bone_id, SKEL_SPINE3);
            assert_eq!(poses[0].local_scale, Some([chest; 3]));
            assert!(poses.iter().all(|p| p.local_translation.is_none()
                && p.local_rotation.is_none()
                && p.weight == 1.0));
        }
        assert!(host.guarded_tick(2));
        assert_eq!(host.bridge.pose_override_apply_count(), 2);
        host.handle_builtin_system_action(hash_canonical_str(ACTIONS[5]));
        assert!(host.bridge.last_pose_overrides(npc).is_none());
        assert!(host.bridge.last_pose_overrides(player).is_some());
        host.apply_fit(1).unwrap();
        host.next_fit_npc().unwrap();
        assert!(host.bridge.last_pose_overrides(npc).is_none());
        host.prepare_for_save_or_load(3);
        assert!(host.bridge.last_pose_overrides(player).is_none());
        assert!(host.bodies.npc.is_none());
    }

    #[test]
    fn stale_selection_and_rejected_dispatch_never_fall_back() {
        let (mut host, player, npc) = fixture();
        host.next_fit_npc().unwrap();
        host.apply_fit(1).unwrap();
        host.main_snapshot
            .actors
            .iter_mut()
            .find(|a| a.handle == npc)
            .unwrap()
            .actor_seed += 1;
        host.handle_builtin_system_action(hash_canonical_str(ACTIONS[4]));
        assert!(host.bodies.npc.is_none());
        assert!(host.bridge.last_pose_overrides(npc).is_none());
        assert!(host.bridge.last_pose_overrides(player).is_none());
        host.next_fit_npc().unwrap();
        assert!(host.bridge.despawn_actor(npc));
        assert!(host.apply_fit(1).is_err());
        assert!(host.bodies.fits[1].is_none());
        host.bridge.set_capability(Capability::SkeletonPose, false);
        assert!(host.apply_fit(0).is_err());
        assert_eq!(host.bridge.pose_override_apply_count(), 1);
    }

    #[test]
    fn leaving_range_releases_only_the_npc() {
        let (mut host, player, npc) = fixture();
        host.next_fit_npc().unwrap();
        host.apply_fit(0).unwrap();
        host.apply_fit(1).unwrap();
        host.main_snapshot
            .actors
            .iter_mut()
            .find(|a| a.handle == npc)
            .unwrap()
            .root
            .position[0] = 9.0;
        host.reconcile_bodies();
        assert!(host.bodies.npc.is_none());
        assert!(host.bridge.last_pose_overrides(npc).is_none());
        assert!(host.bridge.last_pose_overrides(player).is_some());
    }

    #[test]
    fn safety_halt_forgets_without_sending_restore() {
        let (mut host, player, _) = fixture();
        host.apply_fit(0).unwrap();
        host.halt_without_native_output(2);
        assert_eq!(host.bodies.fits, [None; 2]);
        assert!(host.bridge.last_pose_overrides(player).is_some());
    }

    #[test]
    fn focused_selection_is_explicit_and_requires_live_biped_bones() {
        let (mut host, player, near) = fixture();
        let far = host
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle != player && a.handle != near)
            .unwrap()
            .handle;
        host.main_snapshot.lock_on_target = Some(far);
        host.next_fit_npc().unwrap();
        assert_eq!(host.fit_actor(1).unwrap().handle, far);
        host.main_snapshot.lock_on_target = Some(near);
        host.reconcile_bodies();
        assert_eq!(host.fit_actor(1).unwrap().handle, far);
        let actor = host
            .main_snapshot
            .actors
            .iter_mut()
            .find(|a| a.handle == far)
            .unwrap();
        actor.flags.insert(ActorStateFlags::RAGDOLL);
        host.reconcile_bodies();
        assert!(host.apply_fit(1).is_err());
        let actor = host
            .main_snapshot
            .actors
            .iter_mut()
            .find(|a| a.handle == near)
            .unwrap();
        actor.flags.remove(ActorStateFlags::BONES_LIVE_WORLD_SPACE);
        assert!(host.next_fit_npc().is_err());
        let actor = host
            .main_snapshot
            .actors
            .iter_mut()
            .find(|a| a.handle == near)
            .unwrap();
        actor.flags.insert(ActorStateFlags::BONES_LIVE_WORLD_SPACE);
        actor.bone_slice.1 = 2;
        assert!(host.next_fit_npc().is_err());
    }

    #[test]
    fn f4_draws_all_six_action_values() {
        let (mut host, _, npc) = fixture();
        host.menu_host.set_open(true);
        host.ui_ctrl.drawer.selected_tab = host
            .menu_host
            .tabs()
            .iter()
            .position(|t| t.title == "Bodies")
            .unwrap();
        for i in [1, 0, 3, 4] {
            host.handle_builtin_system_action(hash_canonical_str(ACTIONS[i]));
        }
        let list = host.build_overlay_draw_list(1, None, 1920, 1080);
        for label in [
            "Next fit: [RUN | Lean]",
            "Apply to player: [RUN | Sent: Broad]",
            "Restore player: [RUN | Clear fit]",
            &format!("Next NPC: [RUN | #{} / 1.0 m]", npc.raw),
            "Apply to NPC: [RUN | Sent: Lean]",
            "Restore NPC: [RUN | Clear fit]",
        ] {
            assert!(
                list.commands.iter().any(|command| matches!(command,
                    backlot_native::OverlayCommand::Text { text, .. } if text.contains(label)
                )),
                "missing {label}"
            );
        }
    }

    #[test]
    fn zero_dropped_does_not_hide_failed_or_unsupported_pose_ops() {
        use backlot_bridge::{
            AnimDictHash, AnimDictStatus, BridgeCapabilities, OpOutcome, SurfaceHit,
        };

        #[derive(Debug)]
        struct RefusingBridge(MockBridge, OpReport, OpOutcome);

        impl GameBridge for RefusingBridge {
            fn capabilities(&self) -> BridgeCapabilities {
                self.0.capabilities()
            }
            fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
                self.0.capture_snapshot(tick, out);
            }
            fn execute_commands(&mut self, _: TickId, _: &[StampedCommand]) -> u32 {
                self.1.record(BridgeOp::BonePoseOverrides, self.2);
                0
            }
            fn take_op_report(&mut self) -> OpReport {
                self.1.take()
            }
            fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
                self.0.anim_dict_status(dict)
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
        }

        let mut bridge = MockBridge::default();
        let player = bridge.spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        bridge.set_actor_flags(
            player,
            ActorStateFlags::IS_PLAYER | ActorStateFlags::BONES_LIVE_WORLD_SPACE,
        );
        let mut host = RuntimeHost::new(
            RefusingBridge(bridge, OpReport::EMPTY, OpOutcome::Failed),
            &[],
        );
        host.bridge.capture_snapshot(1, &mut host.main_snapshot);
        assert!(host.apply_fit(0).is_err());
        assert!(host.reported_ops().is_failed(BridgeOp::BonePoseOverrides));
        assert!(host.bodies.fits[0].is_none());
        host.bridge.2 = OpOutcome::Unsupported;
        assert!(host.apply_fit(0).is_err());
        assert!(host
            .reported_ops()
            .is_unsupported(BridgeOp::BonePoseOverrides));
        assert!(host.bodies.fits[0].is_none());
        host.bridge.1 = OpReport::unsupported(BridgeOp::BonePoseOverrides);
        host.bridge.2 = OpOutcome::Applied;
        host.apply_fit(0).unwrap();
        host.bridge.2 = OpOutcome::Failed;
        assert!(host.restore_fit(0).is_err());
        assert!(host.bodies.fits[0].is_some());
    }
}
