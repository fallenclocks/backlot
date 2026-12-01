use std::collections::BTreeMap;

use backlot_bridge::{
    hash_canonical_str, EntityHandle, PedCommand, SceneCommand, VehicleCommand, WorldSnapshot,
};
use backlot_stage::{EmergencyReleaseMask, EntityLeaseRegistry, LeaseScope};
use serde::{Deserialize, Serialize};

/// 24-hour AI routine behavior dispatched when an actor schedule window is active.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AiPackageKind {
    Follow {
        #[serde(default)]
        target_is_player: bool,
        #[serde(default)]
        target_seed: Option<u64>,
        min_dist_m: f32,
        max_dist_m: f32,
    },
    Guard {
        anchor_pos: [f32; 3],
        radius_m: f32,
        #[serde(default = "default_true")]
        engage_hostiles: bool,
    },
    Sandbox {
        anchor_pos: [f32; 3],
        radius_m: f32,
        scenario_tag: String,
    },
    RideAlong {
        #[serde(default)]
        target_is_player: bool,
        #[serde(default)]
        target_seed: Option<u64>,
        #[serde(default = "default_passenger_seat")]
        preferred_seat: i32,
    },
}

fn default_true() -> bool {
    true
}

fn default_passenger_seat() -> i32 {
    0
}

/// Time-of-day AI window evaluated modulo 86,400 seconds (supports midnight wraparound).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduleWindow {
    pub id: String,
    pub start_sec_of_day: u32,
    pub end_sec_of_day: u32,
    #[serde(default)]
    pub priority: u8,
    pub package: AiPackageKind,
}

impl ScheduleWindow {
    /// Returns `true` if `sec_of_day` (`0..86400`) falls inside `[start, end)`, including wraparound
    /// windows where `start_sec_of_day > end_sec_of_day` (e.g. `22:00..06:00`).
    pub const fn is_active_at(&self, sec_of_day: u32) -> bool {
        let s = self.start_sec_of_day % 86_400;
        let e = self.end_sec_of_day % 86_400;
        let t = sec_of_day % 86_400;
        if s == e {
            true
        } else if s < e {
            t >= s && t < e
        } else {
            t >= s || t < e
        }
    }
}

/// Declarative 24-hour daily routine assigned to a specific NPC (`actor_seed`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActorScheduleSpec {
    pub actor_seed: u64,
    pub windows: Vec<ScheduleWindow>,
}

/// Evaluates 24h AI package windows against `WorldSnapshot.time_of_day_sec` while respecting
/// [`EntityLeaseRegistry`] (yielding automatically whenever a scene claims `FullBodyScene` / `VehicleSeat`).
#[derive(Debug, Default)]
pub struct ScheduleEvaluator {
    schedules: BTreeMap<u64, ActorScheduleSpec>,
    active_window_ids: BTreeMap<u64, String>,
}

impl ScheduleEvaluator {
    /// Create a new empty [`ScheduleEvaluator`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Register or replace an NPC's 24h [`ActorScheduleSpec`].
    pub fn register_schedule(&mut self, spec: ActorScheduleSpec) {
        self.schedules.insert(spec.actor_seed, spec);
    }

    /// Remove an NPC's 24h schedule and forget active state.
    pub fn unregister_schedule(&mut self, actor_seed: u64) -> bool {
        self.active_window_ids.remove(&actor_seed);
        self.schedules.remove(&actor_seed).is_some()
    }

    /// Inspect the currently active schedule window ID for `actor_seed`, if any.
    pub fn active_window_id(&self, actor_seed: u64) -> Option<&str> {
        self.active_window_ids.get(&actor_seed).map(String::as_str)
    }

    /// Export active window map (`actor_seed -> window_id`) for `GTASIM1` persistence.
    pub fn snapshot_active(&self) -> BTreeMap<u64, String> {
        self.active_window_ids.clone()
    }

    /// Restore active window IDs from persisted cosave state.
    pub fn restore_active(&mut self, loaded: BTreeMap<u64, String>) {
        self.active_window_ids = loaded;
    }

    /// Tick all scheduled actors against `world.time_of_day_sec`, emitting edge-triggered
    /// `PedCommand` / `VehicleCommand` mutations only on window change (or resumption after scene yield).
    pub fn tick(
        &mut self,
        world: &WorldSnapshot,
        leases: &mut EntityLeaseRegistry,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        self.tick_with_scene_actors(world, leases, &[], out_cmds);
    }

    /// Tick all scheduled actors against `world.time_of_day_sec`, yielding immediately for any
    /// actor currently controlled by an active synchronous scene (`active_scene_actors`).
    pub fn tick_with_scene_actors(
        &mut self,
        world: &WorldSnapshot,
        leases: &mut EntityLeaseRegistry,
        active_scene_actors: &[EntityHandle],
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let tod = world.time_of_day_sec % 86_400;
        let owner_hash = hash_canonical_str("backlot.cast.schedule");

        let seeds: Vec<u64> = self.schedules.keys().copied().collect();
        for seed in seeds {
            let Some(spec) = self.schedules.get(&seed) else {
                continue;
            };
            let Some(actor) = world.actors.iter().find(|a| a.actor_seed == seed) else {
                continue;
            };
            if active_scene_actors.contains(&actor.handle) {
                self.active_window_ids.remove(&seed);
                continue;
            }

            let best = spec
                .windows
                .iter()
                .filter(|w| w.is_active_at(tod))
                .max_by_key(|w| w.priority);

            let Some(window) = best else {
                if self.active_window_ids.remove(&seed).is_some() {
                    out_cmds.push(
                        PedCommand::ClearPedTasks {
                            ped: actor.handle,
                            immediately: false,
                        }
                        .into(),
                    );
                }
                continue;
            };

            // Yield cleanly to higher-priority FullBodyScene / VehicleSeat leases without fighting scenes!
            if leases
                .acquire(
                    actor.handle,
                    owner_hash,
                    LeaseScope::AiPackage,
                    10,
                    Some(2.0),
                    EmergencyReleaseMask::empty(),
                    out_cmds,
                )
                .is_none()
            {
                self.active_window_ids.remove(&seed);
                continue;
            }

            if self
                .active_window_ids
                .get(&seed)
                .is_some_and(|cur| cur == &window.id)
            {
                continue;
            }

            self.active_window_ids.insert(seed, window.id.clone());
            Self::emit_package_cmd(actor.handle, &window.package, world, out_cmds);
        }
    }

    fn emit_package_cmd(
        ped: EntityHandle,
        package: &AiPackageKind,
        world: &WorldSnapshot,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        match package {
            AiPackageKind::Follow {
                target_is_player,
                target_seed,
                min_dist_m,
                max_dist_m,
            } => {
                let target = if *target_is_player {
                    Some(world.player_handle)
                } else {
                    target_seed.and_then(|s| {
                        world
                            .actors
                            .iter()
                            .find(|a| a.actor_seed == s)
                            .map(|a| a.handle)
                    })
                };
                if let Some(target_h) = target {
                    if target_h.is_valid() {
                        out_cmds.push(
                            PedCommand::FollowEntity {
                                ped,
                                target: target_h,
                                min_dist_m: *min_dist_m,
                                max_dist_m: *max_dist_m,
                            }
                            .into(),
                        );
                    }
                }
            }
            AiPackageKind::Guard {
                anchor_pos,
                radius_m,
                engage_hostiles,
            } => {
                out_cmds.push(
                    PedCommand::GuardPosition {
                        ped,
                        anchor_pos: *anchor_pos,
                        radius_m: *radius_m,
                        engage_hostiles: *engage_hostiles,
                    }
                    .into(),
                );
            }
            AiPackageKind::Sandbox {
                anchor_pos,
                radius_m,
                scenario_tag,
            } => {
                out_cmds.push(
                    PedCommand::SandboxScenario {
                        ped,
                        anchor_pos: *anchor_pos,
                        radius_m: *radius_m,
                        scenario_hash: hash_canonical_str(scenario_tag),
                    }
                    .into(),
                );
            }
            AiPackageKind::RideAlong {
                target_is_player,
                target_seed,
                preferred_seat,
            } => {
                let leader = if *target_is_player {
                    world.actors.iter().find(|a| a.handle == world.player_handle)
                } else {
                    target_seed
                        .and_then(|s| world.actors.iter().find(|a| a.actor_seed == s))
                };
                if let Some(veh) = leader.and_then(|l| l.vehicle_handle) {
                    out_cmds.push(
                        VehicleCommand::WarpPedIntoVehicle {
                            ped,
                            vehicle: veh,
                            seat_index: *preferred_seat,
                        }
                        .into(),
                    );
                }
            }
        }
    }
}
