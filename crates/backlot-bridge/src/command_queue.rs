use std::sync::{
    atomic::{AtomicU64, AtomicUsize, Ordering},
    Arc,
};

use ringbuf::{
    traits::{Consumer, Observer, Producer, Split},
    HeapCons, HeapProd, HeapRb,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::commands::{
    AnimCommand, CameraInputCommand, CommandDomain, EconomyCommand, EntityCommand, EventsCommand,
    MenuUiCommand, NativeCommand, PedCommand, VehicleCommand, WorldFxCommand,
};
use crate::types::{
    AnimClipHash, AnimDictHash, BonePoseOverride, EntityHandle, GarmentActionKind, InternedId,
    LimbSlot, SceneInstanceId, TickId, WearableFlags,
};

/// Separates guaranteed lifecycle commands from droppable per-frame procedural updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandChannel {
    /// Lossless: streaming dict requests/releases, outfit restore, collision & AI locks.
    Lifecycle,
    /// Lossy under backpressure: Two-Bone IK pins, pelvis offsets, gaze, Euphoria stiffness.
    PerFrame,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SceneCommand {
    // --- Lifecycle / Streaming (Lossless) ---
    RequestAnimDict {
        dict: AnimDictHash,
    },
    ReleaseAnimDict {
        dict: AnimDictHash,
    },
    SnapshotActorAppearance {
        actor: EntityHandle,
        scene: SceneInstanceId,
    },
    RestoreActorAppearance {
        actor: EntityHandle,
        scene: SceneInstanceId,
    },
    SetPairwiseNoCollision {
        a: EntityHandle,
        b: EntityHandle,
        suppress: bool,
    },
    SetAmbientAiLock {
        actor: EntityHandle,
        locked: bool,
    },
    /// Engage or release Epic #34 Layer-1 native kinematic scene authority (`Candidate B1`):
    /// freezes entity position while keeping world collision **ON** (preserving live combat,
    /// damage, and passerby avoidance with zero floor-fall risk) and toggles native ped IK.
    SetKinematicSceneShell {
        actor: EntityHandle,
        enabled: bool,
        disable_native_ik: bool,
    },
    /// Atomically break a ped out of an active world scenario / prop attachment
    /// (`CLEAR_PED_TASKS_IMMEDIATELY`) and optionally step it out clear of seat geometry.
    ExtractFromScenario {
        actor: EntityHandle,
        step_out_pos: Option<[f32; 3]>,
        heading_rad: f32,
    },
    ReserveAnchor {
        anchor_id: u64,
        scene: Option<SceneInstanceId>,
    },
    /// Stage 1 native locomotion handoff (`TASK_NAV_TO_COORD` / `TASK_GO_TO_ENTITY` in RAGE 9).
    NavigateToAnchor {
        actor: EntityHandle,
        target_world: [f32; 3],
        heading_rad: f32,
        stop_radius_m: f32,
        speed_mps: f32,
    },
    /// Cancel any active Stage 1 locomotion task on arrival or scene abort.
    CancelNavigation {
        actor: EntityHandle,
    },

    // --- Playback & Procedural Layering ---
    PlayLayeredClip {
        actor: EntityHandle,
        dict: AnimDictHash,
        clip: AnimClipHash,
        bone_mask: InternedId,
        blend_in_sec: f32,
        blend_out_sec: f32,
        rate: f32,
        phase: f32,
        additive: bool,
        locomotion_exit_hint: [f32; 3],
    },
    StopLayeredClip {
        actor: EntityHandle,
        bone_mask: InternedId,
        blend_out_sec: f32,
    },

    // --- Per-Frame Procedural Overrides (Lossy) ---
    SetTwoBoneIkPin {
        actor: EntityHandle,
        limb: LimbSlot,
        target_world: [f32; 3],
        pole_world: [f32; 3],
        weight: f32,
    },
    SetSixDofEffector {
        actor: EntityHandle,
        source_bone_id: u16,
        source_offset_local: [f32; 3],
        source_rot_local: [f32; 4],
        target_world: [f32; 3],
        target_rot: Option<[f32; 4]>,
        position_weight: f32,
        orientation_weight: f32,
        align_mode: u8,
    },
    SetPelvisOffset {
        actor: EntityHandle,
        delta_world: [f32; 3],
        weight: f32,
    },
    SetEuphoriaStiffness {
        actor: EntityHandle,
        body_part_mask: u32,
        stiffness: f32,
        damping: f32,
    },
    SetGazeTarget {
        actor: EntityHandle,
        target_world: [f32; 3],
        weight: f32,
    },
    /// Additive facial expression weight (0.0..=1.0) scaled dynamically by scene intensity.
    SetFacialExpression {
        actor: EntityHandle,
        expression: InternedId,
        weight: f32,
    },
    /// Smoothly adjust playback rate of an active layered clip without hard-cutting.
    SetPlaybackRate {
        actor: EntityHandle,
        bone_mask: InternedId,
        rate: f32,
    },
    /// Per-frame procedural bone pose overrides (local translation / rotation + weight).
    ApplyBonePoseOverrides {
        actor: EntityHandle,
        clip_hash: AnimClipHash,
        bone_mask: InternedId,
        additive: bool,
        weight: f32,
        overrides: Vec<BonePoseOverride>,
    },

    // --- World / Native Integration ---
    AttachProp {
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
        bone_id: u16,
        offset_local: [f32; 3],
        rotation_local_euler_deg: [f32; 3],
    },
    DetachProp {
        actor: EntityHandle,
        scene: SceneInstanceId,
        prop_model_hash: InternedId,
    },
    TriggerNativeWitnessAlert {
        witness: EntityHandle,
        subject: EntityHandle,
        tag: InternedId,
    },
    TriggerAudioCue {
        actor: EntityHandle,
        cue: InternedId,
        volume: f32,
    },
    SwapVariation {
        actor: EntityHandle,
        slot: u16,
        drawable: i32,
        texture: i32,
    },
    /// Lifecycle garment state & drawable/texture/thickness override for a ped clothing slot.
    /// `slot` is a [`crate::GarmentSlotId`] numeric id.
    SetGarmentState {
        actor: EntityHandle,
        slot: u8,
        state: u8,
        drawable: i32,
        texture: i32,
        thickness_mm: f32,
    },
    /// Engine-agnostic wardrobe action (wearable state, expression squash, sub-mesh mask,
    /// component swap, or category removal) for a ped garment slot. `slot_id` is a
    /// [`crate::GarmentSlotId`] numeric id.
    ApplyGarmentAction {
        actor: EntityHandle,
        slot_id: u8,
        state_id: u8,
        action: GarmentActionKind,
        thickness_mm: f32,
    },
    /// Reset an actor's cloth simulation after teleports, posture jumps, or wardrobe swaps.
    ResetActorCloth {
        actor: EntityHandle,
    },
    /// Per-frame native ped IK arbitration disabling leg/torso/head native solvers during
    /// procedural Backlot grounding or contact IK.
    SetPedIkControl {
        actor: EntityHandle,
        disable_leg_ik: bool,
        disable_torso_ik: bool,
        disable_head_ik: bool,
    },
    /// Per-frame capsule colliders injected from `source_actor` into `target_actor`'s cloth solver.
    InjectClothColliders {
        target_actor: EntityHandle,
        source_actor: EntityHandle,
        capsules: Vec<([f32; 3], [f32; 3], f32)>,
    },
    /// Per-frame Euphoria / NaturalMotion velocity handoff for bone-level ragdoll blending.
    SetEuphoriaVelocityHandoff {
        actor: EntityHandle,
        stiffness: f32,
        bone_velocities: Vec<(u16, [f32; 3], [f32; 3])>,
    },
    /// Equip or remove a tracked RAGE 9 wearable/prop (hat, glasses, mask, jacket, etc.).
    SetWearableProp {
        actor: EntityHandle,
        wearable: WearableFlags,
        equipped: bool,
        prop_hash: InternedId,
    },
    /// Enable/disable pre-death lethal damage interception for an actor (Acheron defeat pattern).
    SetLethalInterception {
        actor: EntityHandle,
        enabled: bool,
        floor_health_norm: f32,
    },
    /// Mutually pacify or clear pacification between two actors (preventing AI re-aggro loops).
    SetBidirectionalPacify {
        a: EntityHandle,
        b: EntityHandle,
        pacified: bool,
        clear_combat: bool,
    },

    // --- Cinematic Spring-Arm Camera ---
    SetCinematicCamera {
        scene: SceneInstanceId,
        preset: InternedId,
        focus_world: [f32; 3],
        desired_offset: [f32; 3],
        fov_deg: f32,
        blend_sec: f32,
        spring_arm_collision: bool,
    },
    ClearCinematicCamera {
        scene: SceneInstanceId,
        blend_out_sec: f32,
    },
    /// Per-frame first-person head bone visibility and camera near-clip plane override.
    SetFirstPersonHeadVisibility {
        actor: EntityHandle,
        visible: bool,
        near_clip_m: f32,
    },

    // --- Deep Event Injection, Root Transform, Controls & Native Prompts ---
    /// Inject a native or custom RAGE game event into AI / shocking event systems.
    InjectGameEvent {
        event_hash: u32,
        source_actor: Option<EntityHandle>,
        target_actor: Option<EntityHandle>,
        world_pos: [f32; 3],
        radius_m: f32,
    },
    /// Synchronize entity world matrix/root transform (default `no_offset = true` avoids +1m Z lift).
    SetActorRootTransform {
        actor: EntityHandle,
        position: [f32; 3],
        rotation: [f32; 4],
        no_offset: bool,
    },
    /// Suppress gameplay/camera/pause controls for this frame (including post-close grace window).
    SuppressGameControls {
        all: bool,
        action_hashes: Vec<u32>,
    },
    /// Register or update a native RAGE prompt (`HUD::_UI_PROMPT_*`).
    SyncNativePrompt {
        prompt_id: u64,
        control_action_hash: u32,
        label: String,
        mode: u8,
        hold_ms: u32,
        target_entity: Option<EntityHandle>,
        group_id: u64,
        tab_index: u8,
        visible: bool,
        enabled: bool,
    },
    /// Delete a registered native RAGE prompt (`HUD::_UI_PROMPT_DELETE`).
    RemoveNativePrompt {
        prompt_id: u64,
    },

    // --- Typed Domain Streams ---
    Native(NativeCommand),
    Entity(EntityCommand),
    Ped(PedCommand),
    Vehicle(VehicleCommand),
    Economy(EconomyCommand),
    CameraInput(CameraInputCommand),
    WorldFx(WorldFxCommand),
    Events(EventsCommand),
    Anim(AnimCommand),
    MenuUi(MenuUiCommand),
}

impl SceneCommand {
    pub const fn domain(&self) -> CommandDomain {
        match self {
            Self::Native(_) => CommandDomain::Native,
            Self::AttachProp { .. }
            | Self::DetachProp { .. }
            | Self::SetActorRootTransform { .. }
            | Self::Entity(_) => CommandDomain::Entity,
            Self::SnapshotActorAppearance { .. }
            | Self::RestoreActorAppearance { .. }
            | Self::SetPairwiseNoCollision { .. }
            | Self::SetAmbientAiLock { .. }
            | Self::SetKinematicSceneShell { .. }
            | Self::ExtractFromScenario { .. }
            | Self::ReserveAnchor { .. }
            | Self::NavigateToAnchor { .. }
            | Self::CancelNavigation { .. }
            | Self::SwapVariation { .. }
            | Self::SetGarmentState { .. }
            | Self::ApplyGarmentAction { .. }
            | Self::ResetActorCloth { .. }
            | Self::InjectClothColliders { .. }
            | Self::SetWearableProp { .. }
            | Self::SetLethalInterception { .. }
            | Self::SetBidirectionalPacify { .. }
            | Self::Ped(_) => CommandDomain::Ped,
            Self::Vehicle(_) => CommandDomain::Vehicle,
            Self::Economy(_) => CommandDomain::Economy,
            Self::SetCinematicCamera { .. }
            | Self::ClearCinematicCamera { .. }
            | Self::SetFirstPersonHeadVisibility { .. }
            | Self::SuppressGameControls { .. }
            | Self::CameraInput(_) => CommandDomain::CameraInput,
            Self::TriggerAudioCue { .. } | Self::WorldFx(_) => CommandDomain::WorldFx,
            Self::TriggerNativeWitnessAlert { .. }
            | Self::InjectGameEvent { .. }
            | Self::Events(_) => CommandDomain::Events,
            Self::RequestAnimDict { .. }
            | Self::ReleaseAnimDict { .. }
            | Self::PlayLayeredClip { .. }
            | Self::StopLayeredClip { .. }
            | Self::SetTwoBoneIkPin { .. }
            | Self::SetSixDofEffector { .. }
            | Self::SetPelvisOffset { .. }
            | Self::SetPedIkControl { .. }
            | Self::SetEuphoriaStiffness { .. }
            | Self::SetGazeTarget { .. }
            | Self::SetFacialExpression { .. }
            | Self::SetPlaybackRate { .. }
            | Self::ApplyBonePoseOverrides { .. }
            | Self::SetEuphoriaVelocityHandoff { .. }
            | Self::Anim(_) => CommandDomain::Anim,
            Self::SyncNativePrompt { .. } | Self::RemoveNativePrompt { .. } | Self::MenuUi(_) => {
                CommandDomain::MenuUi
            }
        }
    }

    pub const fn channel(&self) -> CommandChannel {
        match self {
            Self::Native(cmd) => cmd.channel(),
            Self::Entity(cmd) => cmd.channel(),
            Self::Ped(cmd) => cmd.channel(),
            Self::Vehicle(cmd) => cmd.channel(),
            Self::Economy(cmd) => cmd.channel(),
            Self::CameraInput(cmd) => cmd.channel(),
            Self::WorldFx(cmd) => cmd.channel(),
            Self::Events(cmd) => cmd.channel(),
            Self::Anim(cmd) => cmd.channel(),
            Self::MenuUi(cmd) => cmd.channel(),
            Self::SetTwoBoneIkPin { .. }
            | Self::SetSixDofEffector { .. }
            | Self::SetPelvisOffset { .. }
            | Self::SetPedIkControl { .. }
            | Self::SetEuphoriaStiffness { .. }
            | Self::SetGazeTarget { .. }
            | Self::SetFacialExpression { .. }
            | Self::SetPlaybackRate { .. }
            | Self::ApplyBonePoseOverrides { .. }
            | Self::InjectClothColliders { .. }
            | Self::SetEuphoriaVelocityHandoff { .. }
            | Self::SetCinematicCamera { .. }
            | Self::SetFirstPersonHeadVisibility { .. }
            | Self::SetActorRootTransform { .. }
            | Self::SuppressGameControls { .. } => CommandChannel::PerFrame,
            _ => CommandChannel::Lifecycle,
        }
    }
}

/// Command stamped with the simulation tick at which it was issued.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StampedCommand {
    pub issued_tick: TickId,
    pub command: SceneCommand,
}

#[derive(Debug, Error)]
pub enum CommandQueueError {
    #[error("lossless lifecycle command queue full (capacity {capacity})")]
    LifecycleQueueFull { capacity: usize },
}

#[derive(Debug, Default)]
pub struct QueueTelemetry {
    pub dropped_per_frame: AtomicU64,
    pub lifecycle_high_water: AtomicUsize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueTelemetrySnapshot {
    pub dropped_per_frame: u64,
    pub lifecycle_high_water: usize,
}

pub struct CommandProducer {
    lifecycle: HeapProd<StampedCommand>,
    per_frame: HeapProd<StampedCommand>,
    lifecycle_cap: usize,
    telemetry: Arc<QueueTelemetry>,
}

impl std::fmt::Debug for CommandProducer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandProducer")
            .field("lifecycle_cap", &self.lifecycle_cap)
            .field("telemetry", &self.telemetry_snapshot())
            .finish()
    }
}

pub struct CommandConsumer {
    lifecycle: HeapCons<StampedCommand>,
    per_frame: HeapCons<StampedCommand>,
    telemetry: Arc<QueueTelemetry>,
}

impl std::fmt::Debug for CommandConsumer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandConsumer")
            .field("telemetry", &self.telemetry_snapshot())
            .finish()
    }
}

/// Construct a dual-channel wait-free SPSC command queue pair.
pub fn command_queue_pair(
    lifecycle_capacity: usize,
    per_frame_capacity: usize,
) -> (CommandProducer, CommandConsumer) {
    let (l_prod, l_cons) = HeapRb::<StampedCommand>::new(lifecycle_capacity).split();
    let (p_prod, p_cons) = HeapRb::<StampedCommand>::new(per_frame_capacity).split();
    let telemetry = Arc::new(QueueTelemetry::default());

    (
        CommandProducer {
            lifecycle: l_prod,
            per_frame: p_prod,
            lifecycle_cap: lifecycle_capacity,
            telemetry: Arc::clone(&telemetry),
        },
        CommandConsumer {
            lifecycle: l_cons,
            per_frame: p_cons,
            telemetry,
        },
    )
}

impl CommandProducer {
    /// Route a command into its appropriate channel (`Lifecycle` vs `PerFrame`).
    /// `Lifecycle` commands return an explicit error on overflow; `PerFrame` commands
    /// drop cleanly and increment telemetry so critical state restores are never crowded out.
    pub fn push(&mut self, issued_tick: TickId, command: SceneCommand) -> Result<(), CommandQueueError> {
        let channel = command.channel();
        let stamped = StampedCommand {
            issued_tick,
            command,
        };
        match channel {
            CommandChannel::Lifecycle => {
                self.lifecycle
                    .try_push(stamped)
                    .map_err(|_| CommandQueueError::LifecycleQueueFull {
                        capacity: self.lifecycle_cap,
                    })?;
                let occupied = self.lifecycle.occupied_len();
                self.telemetry
                    .lifecycle_high_water
                    .fetch_max(occupied, Ordering::Relaxed);
                Ok(())
            }
            CommandChannel::PerFrame => {
                if self.per_frame.try_push(stamped).is_err() {
                    self.telemetry
                        .dropped_per_frame
                        .fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            }
        }
    }

    pub fn telemetry_snapshot(&self) -> QueueTelemetrySnapshot {
        QueueTelemetrySnapshot {
            dropped_per_frame: self.telemetry.dropped_per_frame.load(Ordering::Relaxed),
            lifecycle_high_water: self.telemetry.lifecycle_high_water.load(Ordering::Relaxed),
        }
    }
}

impl CommandConsumer {
    /// Drain all pending commands into `out`, executing `Lifecycle` commands strictly
    /// before `PerFrame` procedural overrides on the host simulation tick.
    pub fn drain_into(&mut self, out: &mut Vec<StampedCommand>) -> usize {
        let start_len = out.len();
        out.extend(self.lifecycle.pop_iter());
        out.extend(self.per_frame.pop_iter());
        out.len() - start_len
    }

    pub fn telemetry_snapshot(&self) -> QueueTelemetrySnapshot {
        QueueTelemetrySnapshot {
            dropped_per_frame: self.telemetry.dropped_per_frame.load(Ordering::Relaxed),
            lifecycle_high_water: self.telemetry.lifecycle_high_water.load(Ordering::Relaxed),
        }
    }
}
