//! What a backend can do right now, and what happened to the ops it was given.
//!
//! A [`Capability`] is a stable name for one thing a backend may or may not be able to do at
//! this moment. It is ABI and Lua surface: the numeric id is what native plugins pass to
//! `HostApiVTable::query_capability`, the snake_case name is what Lua passes to
//! `host.supports`. Ids and names are never renumbered or renamed, only appended.
//!
//! An [`OpOutcome`] is the answer a backend gives after it was handed an op, and an
//! [`OpReport`] collects those answers for a batch without allocating.

use serde::{Deserialize, Serialize};

use crate::{
    command_queue::{SceneCommand, StampedCommand},
    types::GarmentActionKind,
};

/// One thing a backend may or may not be able to do right now.
///
/// The answer is live state, not a build-time property: a backend that is not attached to a
/// game, or whose single-player safety gate is not confirmed, supports nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum Capability {
    /// Queued game commands reach the game: entities, peds, vehicles, weather, camera and
    /// clips played from the game's own animation dictionaries (`"dict|clip"`).
    GameCommands = 1,
    /// Bone poses are written to the live skeleton: `.bclip` playback, IK pins, 6-DoF
    /// effectors, pelvis offsets, Direct Touch, tethers and spring bones.
    SkeletonPose = 2,
    /// Whole clothing categories can be removed, swapped or put into a wearable state.
    GarmentCategory = 3,
    /// A garment slot can be put into a state (`worn`, `open`, `pulled_aside`, `removed`)
    /// and the actor's appearance follows.
    GarmentState = 4,
    /// A bound custom-body mesh is drawn on screen.
    CustomBodyDraw = 5,
    /// Ray and swept-sphere probes against the world return real hits.
    WorldProbe = 6,
    /// Prompts are shown through the game's own prompt UI and report completion.
    NativePrompt = 7,
}

impl Capability {
    /// Every capability, in id order.
    pub const ALL: [Self; 7] = [
        Self::GameCommands,
        Self::SkeletonPose,
        Self::GarmentCategory,
        Self::GarmentState,
        Self::CustomBodyDraw,
        Self::WorldProbe,
        Self::NativePrompt,
    ];

    /// The stable numeric id (`1..=7`). `0` is never a capability.
    pub const fn id(self) -> u32 {
        self as u32
    }

    /// The stable snake_case name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::GameCommands => "game_commands",
            Self::SkeletonPose => "skeleton_pose",
            Self::GarmentCategory => "garment_category",
            Self::GarmentState => "garment_state",
            Self::CustomBodyDraw => "custom_body_draw",
            Self::WorldProbe => "world_probe",
            Self::NativePrompt => "native_prompt",
        }
    }

    /// Looks a capability up by numeric id. Unknown ids are `None`.
    pub const fn from_id(id: u32) -> Option<Self> {
        match id {
            1 => Some(Self::GameCommands),
            2 => Some(Self::SkeletonPose),
            3 => Some(Self::GarmentCategory),
            4 => Some(Self::GarmentState),
            5 => Some(Self::CustomBodyDraw),
            6 => Some(Self::WorldProbe),
            7 => Some(Self::NativePrompt),
            _ => None,
        }
    }

    /// Looks a capability up by its exact snake_case name. Unknown names are `None`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cap| cap.name() == name)
    }

    const fn bit(self) -> u32 {
        1 << (self as u32)
    }
}

/// A set of [`Capability`] values. `Copy`, one word, no allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CapabilitySet(u32);

impl CapabilitySet {
    /// Nothing is supported.
    pub const EMPTY: Self = Self(0);

    /// Every capability known to this build.
    pub const ALL: Self = {
        let mut bits = 0;
        let mut i = 0;
        while i < Capability::ALL.len() {
            bits |= Capability::ALL[i].bit();
            i += 1;
        }
        Self(bits)
    };

    /// Returns `true` if `cap` is in the set.
    pub const fn contains(self, cap: Capability) -> bool {
        self.0 & cap.bit() != 0
    }

    /// The set with `cap` added.
    #[must_use]
    pub const fn with(self, cap: Capability) -> Self {
        Self(self.0 | cap.bit())
    }

    /// The set with `cap` removed.
    #[must_use]
    pub const fn without(self, cap: Capability) -> Self {
        Self(self.0 & !cap.bit())
    }

    /// The set with `cap` added when `on` is true and removed otherwise.
    #[must_use]
    pub const fn with_if(self, cap: Capability, on: bool) -> Self {
        if on {
            self.with(cap)
        } else {
            self.without(cap)
        }
    }

    /// The capabilities of this set that are not in `other`.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Returns `true` if no capability is in the set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The capabilities in the set, in id order.
    pub fn iter(self) -> impl Iterator<Item = Capability> {
        Capability::ALL
            .into_iter()
            .filter(move |cap| self.contains(*cap))
    }
}

/// What a backend did with one op.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpOutcome {
    /// The backend carried the op out, or accepted it and will finish it on a later tick
    /// (for example once an asset has streamed in).
    Applied,
    /// The backend cannot do this in its current state. Nothing happened.
    Unsupported,
    /// The backend can do this and tried, but it did not take effect (the target could not
    /// be resolved, or the game refused the call).
    Failed,
}

impl OpOutcome {
    /// Returns `true` only for [`OpOutcome::Applied`].
    pub const fn is_applied(self) -> bool {
        matches!(self, Self::Applied)
    }
}

/// The ops whose outcome a backend reports, as finely as it can tell them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum BridgeOp {
    /// A layer of bone pose overrides (`.bclip` playback, scene and solver output).
    BonePoseOverrides = 0,
    /// A two-bone IK pin on a hand or foot.
    TwoBoneIkPin = 1,
    /// A 6-DoF effector on a hand or foot.
    SixDofEffector = 2,
    /// A pelvis offset.
    PelvisOffset = 3,
    /// A garment slot state change (`SetGarmentState`).
    GarmentState = 4,
    /// Removing, swapping or re-stating a clothing category (`ApplyGarmentAction`).
    GarmentCategoryAction = 5,
    /// A garment action on a slot the engine has no clothing category for.
    GarmentUncategorizedSlot = 6,
    /// A garment expression squash (`ApplyGarmentAction`).
    GarmentExpressionSquash = 7,
    /// A garment sub-mesh mask (`ApplyGarmentAction`).
    GarmentSubMeshMask = 8,
    /// Drawing a bound custom-body mesh.
    CustomBodyDraw = 9,
    /// Preview or shared-origin animation owns the actor and preserves appearance.
    PreviewAppearanceLocked = 10,
    /// Scene lease lacks a complete outfit snapshot.
    OutfitCaptureUnavailable = 11,
    /// Restoration failed or the original owner could no longer be verified.
    OutfitRestore = 12,
}

impl BridgeOp {
    /// Every reported op, in id order.
    pub const ALL: [Self; 13] = [
        Self::BonePoseOverrides,
        Self::TwoBoneIkPin,
        Self::SixDofEffector,
        Self::PelvisOffset,
        Self::GarmentState,
        Self::GarmentCategoryAction,
        Self::GarmentUncategorizedSlot,
        Self::GarmentExpressionSquash,
        Self::GarmentSubMeshMask,
        Self::CustomBodyDraw,
        Self::PreviewAppearanceLocked,
        Self::OutfitCaptureUnavailable,
        Self::OutfitRestore,
    ];

    /// The snake_case name used in logs.
    pub const fn name(self) -> &'static str {
        match self {
            Self::BonePoseOverrides => "bone_pose_overrides",
            Self::TwoBoneIkPin => "two_bone_ik_pin",
            Self::SixDofEffector => "six_dof_effector",
            Self::PelvisOffset => "pelvis_offset",
            Self::GarmentState => "garment_state",
            Self::GarmentCategoryAction => "garment_category_action",
            Self::GarmentUncategorizedSlot => "garment_uncategorized_slot",
            Self::GarmentExpressionSquash => "garment_expression_squash",
            Self::GarmentSubMeshMask => "garment_sub_mesh_mask",
            Self::CustomBodyDraw => "custom_body_draw",
            Self::PreviewAppearanceLocked => "preview_appearance_locked",
            Self::OutfitCaptureUnavailable => "outfit_capture_unavailable",
            Self::OutfitRestore => "outfit_restore",
        }
    }

    /// The capability a caller checks before asking for this op. Without it the op is
    /// [`OpOutcome::Unsupported`]; with it a backend can still refuse or fail a single
    /// request (a clothing slot the engine has no category for, an actor it cannot resolve).
    pub const fn capability(self) -> Capability {
        match self {
            Self::BonePoseOverrides
            | Self::TwoBoneIkPin
            | Self::SixDofEffector
            | Self::PelvisOffset => Capability::SkeletonPose,
            Self::GarmentState => Capability::GarmentState,
            Self::PreviewAppearanceLocked
            | Self::OutfitCaptureUnavailable
            | Self::OutfitRestore
            | Self::GarmentCategoryAction
            | Self::GarmentUncategorizedSlot
            | Self::GarmentExpressionSquash
            | Self::GarmentSubMeshMask => Capability::GarmentCategory,
            Self::CustomBodyDraw => Capability::CustomBodyDraw,
        }
    }

    /// The reported op a command asks the backend to carry out, if any.
    ///
    /// A command that only clears state (a zero weight, an empty override list) asks for
    /// nothing a backend could fail to do, so it maps to `None` and is never reported.
    pub fn of_command(cmd: &SceneCommand) -> Option<Self> {
        let active = |w: f32| w.is_finite() && w > 1e-4;
        match cmd {
            SceneCommand::ApplyBonePoseOverrides {
                weight, overrides, ..
            } => (weight.is_finite() && *weight > 0.0 && !overrides.is_empty())
                .then_some(Self::BonePoseOverrides),
            SceneCommand::SetTwoBoneIkPin { weight, .. } => {
                active(*weight).then_some(Self::TwoBoneIkPin)
            }
            SceneCommand::SetSixDofEffector {
                position_weight,
                orientation_weight,
                ..
            } => (active(*position_weight) || active(*orientation_weight))
                .then_some(Self::SixDofEffector),
            SceneCommand::SetPelvisOffset { weight, .. } => {
                active(*weight).then_some(Self::PelvisOffset)
            }
            SceneCommand::SetGarmentState { .. } => Some(Self::GarmentState),
            SceneCommand::ApplyGarmentAction { action, .. } => Some(match action {
                GarmentActionKind::ExpressionSquash { .. } => Self::GarmentExpressionSquash,
                GarmentActionKind::SubMeshMask { .. } => Self::GarmentSubMeshMask,
                GarmentActionKind::WearableState { .. }
                | GarmentActionKind::ComponentSwap { .. }
                | GarmentActionKind::RemoveCategory { .. } => Self::GarmentCategoryAction,
            }),
            _ => None,
        }
    }

    /// Returns `true` if the command at `index` is a `SetGarmentState` that only records the
    /// `ApplyGarmentAction` right after it (same actor, same slot).
    ///
    /// The scene wardrobe emits the two as a pair: the action is what changes the game and
    /// is reported on its own, so a backend that cannot apply the bare state must not report
    /// the record as an unsupported op. A `SetGarmentState` with no action behind it (a
    /// plugin, IPC or overlay request) is a request in its own right and is reported.
    pub fn is_garment_action_record(cmds: &[StampedCommand], index: usize) -> bool {
        let Some(SceneCommand::SetGarmentState { actor, slot, .. }) =
            cmds.get(index).map(|c| &c.command)
        else {
            return false;
        };
        matches!(
            cmds.get(index + 1).map(|c| &c.command),
            Some(SceneCommand::ApplyGarmentAction {
                actor: next_actor,
                slot_id,
                ..
            }) if next_actor == actor && slot_id == slot
        )
    }

    const fn bit(self) -> u32 {
        1 << (self as u32)
    }
}

/// The ops that were [`OpOutcome::Unsupported`] or [`OpOutcome::Failed`] in a batch.
///
/// Two bit sets, so recording an outcome and merging reports never allocates. An op that was
/// both unsupported and failed in the same batch is in both sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpReport {
    unsupported: u32,
    failed: u32,
}

impl OpReport {
    /// Nothing to report: every op was applied.
    pub const EMPTY: Self = Self {
        unsupported: 0,
        failed: 0,
    };

    /// Records what happened to one `op`. [`OpOutcome::Applied`] records nothing.
    pub fn record(&mut self, op: BridgeOp, outcome: OpOutcome) {
        match outcome {
            OpOutcome::Applied => {}
            OpOutcome::Unsupported => self.unsupported |= op.bit(),
            OpOutcome::Failed => self.failed |= op.bit(),
        }
    }

    /// Adds everything in `other` to this report.
    pub fn merge(&mut self, other: Self) {
        self.unsupported |= other.unsupported;
        self.failed |= other.failed;
    }

    /// Returns the report and leaves [`OpReport::EMPTY`] behind.
    pub fn take(&mut self) -> Self {
        std::mem::take(self)
    }

    /// A report in which only `op` was unsupported.
    pub const fn unsupported(op: BridgeOp) -> Self {
        Self {
            unsupported: op.bit(),
            failed: 0,
        }
    }

    /// The unsupported ops as a bit set, for a lock-free hand-over between threads of
    /// control. Only [`OpReport::from_unsupported_bits`] gives the bits a meaning.
    pub const fn unsupported_bits(self) -> u32 {
        self.unsupported
    }

    /// Rebuilds a report from [`OpReport::unsupported_bits`].
    pub const fn from_unsupported_bits(bits: u32) -> Self {
        Self {
            unsupported: bits,
            failed: 0,
        }
    }

    /// Returns `true` if every op was applied.
    pub const fn is_empty(self) -> bool {
        self.unsupported == 0 && self.failed == 0
    }

    /// Returns `true` if `op` was unsupported at least once.
    pub const fn is_unsupported(self, op: BridgeOp) -> bool {
        self.unsupported & op.bit() != 0
    }

    /// Returns `true` if `op` failed at least once.
    pub const fn is_failed(self, op: BridgeOp) -> bool {
        self.failed & op.bit() != 0
    }

    /// The entries of this report that `seen` does not already hold.
    #[must_use]
    pub const fn minus(self, seen: Self) -> Self {
        Self {
            unsupported: self.unsupported & !seen.unsupported,
            failed: self.failed & !seen.failed,
        }
    }

    /// The ops that were unsupported, in id order.
    pub fn unsupported_ops(self) -> impl Iterator<Item = BridgeOp> {
        BridgeOp::ALL
            .into_iter()
            .filter(move |op| self.is_unsupported(*op))
    }

    /// The ops that failed, in id order.
    pub fn failed_ops(self) -> impl Iterator<Item = BridgeOp> {
        BridgeOp::ALL
            .into_iter()
            .filter(move |op| self.is_failed(*op))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_ids_and_names_are_stable_and_round_trip() {
        let expected = [
            (1, "game_commands"),
            (2, "skeleton_pose"),
            (3, "garment_category"),
            (4, "garment_state"),
            (5, "custom_body_draw"),
            (6, "world_probe"),
            (7, "native_prompt"),
        ];
        assert_eq!(Capability::ALL.len(), expected.len());
        for (cap, (id, name)) in Capability::ALL.into_iter().zip(expected) {
            assert_eq!(cap.id(), id);
            assert_eq!(cap.name(), name);
            assert_eq!(Capability::from_id(id), Some(cap));
            assert_eq!(Capability::from_name(name), Some(cap));
        }
        assert_eq!(Capability::from_id(0), None);
        assert_eq!(Capability::from_id(8), None);
        assert_eq!(Capability::from_name(""), None);
        assert_eq!(Capability::from_name("Skeleton_Pose"), None);
        assert_eq!(Capability::from_name("teleport"), None);
    }

    #[test]
    fn capability_set_adds_removes_and_serializes_as_one_integer() {
        let mut set = CapabilitySet::EMPTY;
        assert!(set.is_empty());
        assert!(!set.contains(Capability::SkeletonPose));

        set = set.with(Capability::SkeletonPose).with(Capability::WorldProbe);
        assert_eq!(
            set.difference(CapabilitySet::EMPTY.with(Capability::WorldProbe)),
            CapabilitySet::EMPTY.with(Capability::SkeletonPose)
        );
        assert!(set.contains(Capability::SkeletonPose));
        assert!(set.contains(Capability::WorldProbe));
        assert!(!set.contains(Capability::GarmentState));
        assert_eq!(
            set.iter().collect::<Vec<_>>(),
            vec![Capability::SkeletonPose, Capability::WorldProbe]
        );

        set = set.without(Capability::SkeletonPose);
        assert!(!set.contains(Capability::SkeletonPose));
        assert_eq!(set.with_if(Capability::WorldProbe, false), CapabilitySet::EMPTY);

        for cap in Capability::ALL {
            assert!(CapabilitySet::ALL.contains(cap));
        }
        assert_eq!(CapabilitySet::default(), CapabilitySet::EMPTY);

        let json = serde_json::to_string(&set).unwrap();
        assert_eq!(json, "64");
        assert_eq!(serde_json::from_str::<CapabilitySet>(&json).unwrap(), set);
    }

    #[test]
    fn op_report_records_merges_and_subtracts_without_losing_entries() {
        let mut report = OpReport::EMPTY;
        report.record(BridgeOp::PelvisOffset, OpOutcome::Applied);
        assert!(report.is_empty());

        report.record(BridgeOp::GarmentState, OpOutcome::Unsupported);
        report.record(BridgeOp::GarmentState, OpOutcome::Unsupported);
        report.record(BridgeOp::TwoBoneIkPin, OpOutcome::Failed);
        assert!(report.is_unsupported(BridgeOp::GarmentState));
        assert!(!report.is_failed(BridgeOp::GarmentState));
        assert!(report.is_failed(BridgeOp::TwoBoneIkPin));
        assert_eq!(
            report.unsupported_ops().collect::<Vec<_>>(),
            vec![BridgeOp::GarmentState]
        );
        assert_eq!(
            report.failed_ops().collect::<Vec<_>>(),
            vec![BridgeOp::TwoBoneIkPin]
        );

        let mut other = OpReport::EMPTY;
        other.record(BridgeOp::CustomBodyDraw, OpOutcome::Unsupported);
        let mut merged = report;
        merged.merge(other);
        assert!(merged.is_unsupported(BridgeOp::CustomBodyDraw));

        // Only the entries that are new since `report` remain.
        let fresh = merged.minus(report);
        assert_eq!(
            fresh.unsupported_ops().collect::<Vec<_>>(),
            vec![BridgeOp::CustomBodyDraw]
        );
        assert_eq!(fresh.failed_ops().count(), 0);

        let taken = merged.take();
        assert!(merged.is_empty());
        assert!(!taken.is_empty());
    }

    #[test]
    fn every_reported_op_names_the_capability_it_needs() {
        for op in BridgeOp::ALL {
            assert!(!op.name().is_empty());
            assert!(Capability::ALL.contains(&op.capability()));
        }
        assert_eq!(
            BridgeOp::BonePoseOverrides.capability(),
            Capability::SkeletonPose
        );
        assert_eq!(BridgeOp::GarmentState.capability(), Capability::GarmentState);
    }

    #[test]
    fn commands_map_to_reported_ops_only_when_they_ask_for_something() {
        use crate::types::EntityHandle;

        let actor = EntityHandle::new(1, 1);
        let pelvis = |weight| SceneCommand::SetPelvisOffset {
            actor,
            delta_world: [0.0, 0.0, -0.05],
            weight,
        };
        assert_eq!(BridgeOp::of_command(&pelvis(1.0)), Some(BridgeOp::PelvisOffset));
        assert_eq!(BridgeOp::of_command(&pelvis(0.0)), None);
        assert_eq!(BridgeOp::of_command(&pelvis(f32::NAN)), None);

        let empty_pose = SceneCommand::ApplyBonePoseOverrides {
            actor,
            clip_hash: 1,
            bone_mask: 2,
            additive: false,
            weight: 1.0,
            overrides: Vec::new(),
        };
        assert_eq!(BridgeOp::of_command(&empty_pose), None);

        let garment = SceneCommand::SetGarmentState {
            actor,
            slot: 3,
            state: 1,
            drawable: 0,
            texture: 0,
            thickness_mm: 0.0,
        };
        assert_eq!(BridgeOp::of_command(&garment), Some(BridgeOp::GarmentState));

        let action = |action| SceneCommand::ApplyGarmentAction {
            actor,
            slot_id: 3,
            state_id: 1,
            action,
            thickness_mm: 0.0,
        };
        assert_eq!(
            BridgeOp::of_command(&action(GarmentActionKind::RemoveCategory {
                category_hash: 0,
                drop_as_prop: false,
            })),
            Some(BridgeOp::GarmentCategoryAction)
        );
        assert_eq!(
            BridgeOp::of_command(&action(GarmentActionKind::SubMeshMask { hide_chunk_bits: 1 })),
            Some(BridgeOp::GarmentSubMeshMask)
        );
        assert_eq!(
            BridgeOp::of_command(&SceneCommand::CancelNavigation { actor }),
            None
        );
    }

    #[test]
    fn a_garment_state_followed_by_its_action_is_a_record_not_a_request() {
        use crate::types::EntityHandle;

        let actor = EntityHandle::new(1, 1);
        let other = EntityHandle::new(2, 1);
        let state = |actor, slot| StampedCommand {
            issued_tick: 1,
            command: SceneCommand::SetGarmentState {
                actor,
                slot,
                state: 1,
                drawable: 0,
                texture: 0,
                thickness_mm: 1.0,
            },
        };
        let action = |actor, slot_id| StampedCommand {
            issued_tick: 1,
            command: SceneCommand::ApplyGarmentAction {
                actor,
                slot_id,
                state_id: 1,
                action: GarmentActionKind::WearableState { state_hash: 7 },
                thickness_mm: 1.0,
            },
        };

        let batch = [
            state(actor, 3),
            action(actor, 3),
            state(actor, 3),
            action(actor, 4),
            state(actor, 3),
            action(other, 3),
            state(actor, 3),
        ];
        assert!(BridgeOp::is_garment_action_record(&batch, 0));
        // An action is never a record, and a state is one only for its own actor and slot.
        assert!(!BridgeOp::is_garment_action_record(&batch, 1));
        assert!(!BridgeOp::is_garment_action_record(&batch, 2));
        assert!(!BridgeOp::is_garment_action_record(&batch, 4));
        // The last command has nothing after it; an index past the end is simply not one.
        assert!(!BridgeOp::is_garment_action_record(&batch, 6));
        assert!(!BridgeOp::is_garment_action_record(&batch, 7));
    }

    #[test]
    fn unsupported_ops_survive_the_bit_hand_over() {
        let mut report = OpReport::unsupported(BridgeOp::GarmentState);
        report.merge(OpReport::unsupported(BridgeOp::BonePoseOverrides));
        let rebuilt = OpReport::from_unsupported_bits(report.unsupported_bits());
        assert_eq!(rebuilt, report);
        assert_eq!(
            rebuilt.unsupported_ops().collect::<Vec<_>>(),
            vec![BridgeOp::BonePoseOverrides, BridgeOp::GarmentState]
        );
        assert_eq!(OpReport::from_unsupported_bits(0), OpReport::EMPTY);
    }
}
