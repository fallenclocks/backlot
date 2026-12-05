use serde::{Deserialize, Serialize};

use crate::{
    command_queue::{
        CommandChannel, CommandProducer, CommandQueueError, SceneCommand, StampedCommand,
    },
    intercept::EventInterceptionRule,
    streaming::StreamResourceKind,
    types::{AnimClipHash, AnimDictHash, EntityHandle, InternedId, TickId},
};

/// Functional subsystem routing domain for [`SceneCommand`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandDomain {
    Native,
    Entity,
    Ped,
    Vehicle,
    Economy,
    CameraInput,
    WorldFx,
    Events,
    Anim,
    MenuUi,
}

/// Low-level RAGE native / asset-table / streaming domain commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NativeCommand {
    InvokeRaw {
        hash: u64,
        args: Vec<u64>,
    },
    RegisterAnimNames {
        dict_names: Vec<(AnimDictHash, String)>,
        clip_names: Vec<(AnimClipHash, String)>,
    },
    RegisterPropNames {
        prop_names: Vec<(InternedId, String)>,
    },
    RequestStreamAsset {
        kind: StreamResourceKind,
        hash: u64,
        name: Option<String>,
    },
    ReleaseStreamAsset {
        kind: StreamResourceKind,
        hash: u64,
    },
}

impl NativeCommand {
    pub const fn channel(&self) -> CommandChannel {
        CommandChannel::Lifecycle
    }
}

/// Generic RAGE entity lifecycle and state mutations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EntityCommand {
    SetHealth {
        entity: EntityHandle,
        health: f32,
    },
    SetInvincible {
        entity: EntityHandle,
        invincible: bool,
    },
    SetFrozen {
        entity: EntityHandle,
        frozen: bool,
    },
    SetVisible {
        entity: EntityHandle,
        visible: bool,
        network_flag: bool,
    },
    DeleteEntity {
        entity: EntityHandle,
    },
}

impl EntityCommand {
    pub const fn channel(&self) -> CommandChannel {
        CommandChannel::Lifecycle
    }
}

/// Ped combat, loadout, task, core meter, and ragdoll domain commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PedCommand {
    GiveWeapon {
        ped: EntityHandle,
        weapon_hash: u32,
        ammo: i32,
        equip_now: bool,
    },
    RemoveAllWeapons {
        ped: EntityHandle,
    },
    SetWantedLevel {
        level: u8,
    },
    ClearPedTasks {
        ped: EntityHandle,
        immediately: bool,
    },
    SetRagdoll {
        ped: EntityHandle,
        duration_ms: i32,
        ragdoll_type: i32,
    },
    SetCoreMeter {
        ped: EntityHandle,
        core_index: u8,
        value: f32,
    },
    FollowEntity {
        ped: EntityHandle,
        target: EntityHandle,
        min_dist_m: f32,
        max_dist_m: f32,
    },
    GuardPosition {
        ped: EntityHandle,
        anchor_pos: [f32; 3],
        radius_m: f32,
        engage_hostiles: bool,
    },
    SandboxScenario {
        ped: EntityHandle,
        anchor_pos: [f32; 3],
        radius_m: f32,
        scenario_hash: u64,
    },
    ExitVehicle {
        ped: EntityHandle,
        vehicle: EntityHandle,
        immediate: bool,
    },
    ApplyImpulse {
        actor: EntityHandle,
        impulse_ns: [f32; 3],
        bone_id: Option<u16>,
    },
    EmitShockingEvent {
        event_type_hash: InternedId,
        world_pos: [f32; 3],
        radius_m: f32,
        source_actor: Option<EntityHandle>,
    },
    InstructReaction {
        actor: EntityHandle,
        reaction_hash: InternedId,
        target: Option<EntityHandle>,
    },
}

impl PedCommand {
    pub const fn channel(&self) -> CommandChannel {
        match self {
            Self::SetCoreMeter { .. } => CommandChannel::PerFrame,
            _ => CommandChannel::Lifecycle,
        }
    }
}

/// Vehicle spawning, repair, engine, and seating domain commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum VehicleCommand {
    SpawnVehicle {
        model_hash: u32,
        model_name: Option<String>,
        position: [f32; 3],
        heading_deg: f32,
    },
    RepairVehicle {
        vehicle: EntityHandle,
    },
    SetVehicleEngineOn {
        vehicle: EntityHandle,
        on: bool,
        instant: bool,
    },
    WarpPedIntoVehicle {
        ped: EntityHandle,
        vehicle: EntityHandle,
        seat_index: i32,
    },
}

impl VehicleCommand {
    pub const fn channel(&self) -> CommandChannel {
        CommandChannel::Lifecycle
    }
}

/// Player wallet and story economy domain commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EconomyCommand {
    AdjustCashCents { delta_cents: i32 },
    AdjustWorldReputation { delta: i32 },
}

impl EconomyCommand {
    pub const fn channel(&self) -> CommandChannel {
        CommandChannel::Lifecycle
    }
}

/// Free-cam, camera overrides, and time-scale control commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CameraInputCommand {
    EnableFreeCam {
        enabled: bool,
        position: [f32; 3],
        rotation_deg: [f32; 3],
        fov_deg: f32,
    },
    UpdateFreeCamPose {
        position: [f32; 3],
        rotation_deg: [f32; 3],
        fov_deg: f32,
    },
    SetTimeScale {
        scale: f32,
    },
}

impl CameraInputCommand {
    pub const fn channel(&self) -> CommandChannel {
        match self {
            Self::UpdateFreeCamPose { .. } => CommandChannel::PerFrame,
            Self::EnableFreeCam { .. } | Self::SetTimeScale { .. } => CommandChannel::Lifecycle,
        }
    }
}

/// Weather, time-of-day, and post-FX screen effect commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WorldFxCommand {
    SetWeather {
        weather_hash: u32,
    },
    SetClockTime {
        hour: u8,
        minute: u8,
        second: u8,
    },
    TriggerScreenEffect {
        name: String,
        duration_ms: i32,
        looped: bool,
    },
    StopScreenEffect {
        name: String,
    },
    SetBlip {
        blip_id: InternedId,
        position: [f32; 3],
        target_entity: Option<EntityHandle>,
        sprite: u32,
        color: u32,
        label: String,
    },
    RemoveBlip {
        blip_id: InternedId,
    },
    SetDoorLocked {
        door_hash: u64,
        locked: bool,
    },
}

impl WorldFxCommand {
    pub const fn channel(&self) -> CommandChannel {
        CommandChannel::Lifecycle
    }
}

/// Event interception rule registration commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EventsCommand {
    AddInterceptionRule { rule: EventInterceptionRule },
    RemoveInterceptionRule { rule_id: String },
}

impl EventsCommand {
    pub const fn channel(&self) -> CommandChannel {
        CommandChannel::Lifecycle
    }
}

/// Direct standalone clip playback domain commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AnimCommand {
    PlayDirectClip {
        actor: EntityHandle,
        dict: AnimDictHash,
        clip: AnimClipHash,
        blend_in_sec: f32,
        blend_out_sec: f32,
        rate: f32,
        bone_mask: InternedId,
        looping: bool,
    },
    StopDirectClip {
        actor: EntityHandle,
        blend_out_sec: f32,
    },
}

impl AnimCommand {
    pub const fn channel(&self) -> CommandChannel {
        CommandChannel::Lifecycle
    }
}

/// Native RAGE UI databinding mutation commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MenuUiCommand {
    ApplyDatabindingOp {
        op: String,
        path: String,
        value_str: String,
        value_bool: bool,
        value_i32: i32,
    },
}

impl MenuUiCommand {
    pub const fn channel(&self) -> CommandChannel {
        CommandChannel::Lifecycle
    }
}

macro_rules! impl_from_domain {
    ($($variant:ident => $ty:ty),+ $(,)?) => {
        $(
            impl From<$ty> for SceneCommand {
                fn from(cmd: $ty) -> Self {
                    Self::$variant(cmd)
                }
            }
        )+
    };
}

impl_from_domain!(
    Native => NativeCommand,
    Entity => EntityCommand,
    Ped => PedCommand,
    Vehicle => VehicleCommand,
    Economy => EconomyCommand,
    CameraInput => CameraInputCommand,
    WorldFx => WorldFxCommand,
    Events => EventsCommand,
    Anim => AnimCommand,
    MenuUi => MenuUiCommand,
);

/// Staged per-domain command streams flushed cleanly into the SPSC bridge queue each tick.
#[derive(Debug, Default, Clone)]
pub struct DomainCommandStreams {
    pub native: Vec<StampedCommand>,
    pub entity: Vec<StampedCommand>,
    pub ped: Vec<StampedCommand>,
    pub vehicle: Vec<StampedCommand>,
    pub economy: Vec<StampedCommand>,
    pub camera_input: Vec<StampedCommand>,
    pub world_fx: Vec<StampedCommand>,
    pub events: Vec<StampedCommand>,
    pub anim: Vec<StampedCommand>,
    pub menu_ui: Vec<StampedCommand>,
}

impl DomainCommandStreams {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, tick: TickId, command: impl Into<SceneCommand>) {
        let command = command.into();
        let domain = command.domain();
        let stamped = StampedCommand {
            issued_tick: tick,
            command,
        };
        match domain {
            CommandDomain::Native => self.native.push(stamped),
            CommandDomain::Entity => self.entity.push(stamped),
            CommandDomain::Ped => self.ped.push(stamped),
            CommandDomain::Vehicle => self.vehicle.push(stamped),
            CommandDomain::Economy => self.economy.push(stamped),
            CommandDomain::CameraInput => self.camera_input.push(stamped),
            CommandDomain::WorldFx => self.world_fx.push(stamped),
            CommandDomain::Events => self.events.push(stamped),
            CommandDomain::Anim => self.anim.push(stamped),
            CommandDomain::MenuUi => self.menu_ui.push(stamped),
        }
    }

    pub fn domain_slice(&self, domain: CommandDomain) -> &[StampedCommand] {
        match domain {
            CommandDomain::Native => &self.native,
            CommandDomain::Entity => &self.entity,
            CommandDomain::Ped => &self.ped,
            CommandDomain::Vehicle => &self.vehicle,
            CommandDomain::Economy => &self.economy,
            CommandDomain::CameraInput => &self.camera_input,
            CommandDomain::WorldFx => &self.world_fx,
            CommandDomain::Events => &self.events,
            CommandDomain::Anim => &self.anim,
            CommandDomain::MenuUi => &self.menu_ui,
        }
    }

    pub fn total_len(&self) -> usize {
        self.native.len()
            + self.entity.len()
            + self.ped.len()
            + self.vehicle.len()
            + self.economy.len()
            + self.camera_input.len()
            + self.world_fx.len()
            + self.events.len()
            + self.anim.len()
            + self.menu_ui.len()
    }

    pub fn clear(&mut self) {
        self.native.clear();
        self.entity.clear();
        self.ped.clear();
        self.vehicle.clear();
        self.economy.clear();
        self.camera_input.clear();
        self.world_fx.clear();
        self.events.clear();
        self.anim.clear();
        self.menu_ui.clear();
    }

    /// Drain all domain streams in deterministic subsystem order into `out`.
    pub fn drain_into_vec(&mut self, out: &mut Vec<StampedCommand>) {
        out.append(&mut self.native);
        out.append(&mut self.entity);
        out.append(&mut self.ped);
        out.append(&mut self.vehicle);
        out.append(&mut self.economy);
        out.append(&mut self.camera_input);
        out.append(&mut self.world_fx);
        out.append(&mut self.events);
        out.append(&mut self.anim);
        out.append(&mut self.menu_ui);
    }

    /// Drain all staged domain streams into a bridge SPSC [`CommandProducer`].
    pub fn drain_into_queue(
        &mut self,
        producer: &mut CommandProducer,
    ) -> Result<(), CommandQueueError> {
        let mut drained = Vec::with_capacity(self.total_len());
        self.drain_into_vec(&mut drained);
        for stamped in drained {
            producer.push(stamped.issued_tick, stamped.command)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_streams_route_and_drain_all_domains() {
        let mut streams = DomainCommandStreams::new();
        streams.push(1, EconomyCommand::AdjustCashCents { delta_cents: 500 });
        streams.push(1, PedCommand::SetWantedLevel { level: 0 });
        streams.push(
            1,
            CameraInputCommand::UpdateFreeCamPose {
                position: [1.0, 2.0, 3.0],
                rotation_deg: [0.0, 0.0, 90.0],
                fov_deg: 55.0,
            },
        );
        assert_eq!(streams.domain_slice(CommandDomain::Economy).len(), 1);
        assert_eq!(streams.domain_slice(CommandDomain::Ped).len(), 1);
        assert_eq!(streams.domain_slice(CommandDomain::CameraInput).len(), 1);
        assert_eq!(
            streams.domain_slice(CommandDomain::CameraInput)[0]
                .command
                .channel(),
            CommandChannel::PerFrame
        );
        assert_eq!(streams.total_len(), 3);

        let mut flat = Vec::new();
        streams.drain_into_vec(&mut flat);
        assert_eq!(flat.len(), 3);
        assert_eq!(streams.total_len(), 0);
    }

    #[test]
    fn domain_streams_route_garment_cloth_and_ik_control_commands() {
        use crate::types::GarmentActionKind;

        let mut streams = DomainCommandStreams::new();
        let actor = EntityHandle::new(7, 1);

        streams.push(
            10,
            SceneCommand::ApplyGarmentAction {
                actor,
                slot_id: 2,
                state_id: 1,
                action: GarmentActionKind::WearableState {
                    state_hash: 0xABCD_1234,
                },
                thickness_mm: 3.5,
            },
        );
        streams.push(10, SceneCommand::ResetActorCloth { actor });
        streams.push(
            10,
            SceneCommand::SetPedIkControl {
                actor,
                disable_leg_ik: true,
                disable_torso_ik: false,
                disable_head_ik: true,
            },
        );

        let ped_cmds = streams.domain_slice(CommandDomain::Ped);
        let anim_cmds = streams.domain_slice(CommandDomain::Anim);
        assert_eq!(ped_cmds.len(), 2);
        assert_eq!(anim_cmds.len(), 1);
        assert_eq!(ped_cmds[0].command.channel(), CommandChannel::Lifecycle);
        assert_eq!(ped_cmds[1].command.channel(), CommandChannel::Lifecycle);
        assert_eq!(anim_cmds[0].command.channel(), CommandChannel::PerFrame);
    }
}
