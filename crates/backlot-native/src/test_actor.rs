//! One script-owned Story Mode actor. No adoption by proximity, model, or handle alone.
use super::{joaat, rdr2_natives as n, LiveBackendMode, SafetyGate, ScrVector3, Win32Rage9Ops};
use crate::scripthook_rdr2::{arg_bool, arg_f32, arg_i32, decode_vec3};
use backlot_bridge::{
    bridge::{
        BenchStageAnchor, TestActorCommand as Command, TestActorPreset, TestActorStatus as Status,
    },
    EntityHandle,
};

const MAX_POLLS: u16 = 300;
const REQUIRED: &[u64] = &[
    n::PLAYER_PED_ID,
    n::DOES_ENTITY_EXIST,
    n::GET_ENTITY_MODEL,
    n::IS_PED_A_PLAYER,
    n::GET_ENTITY_COORDS,
    n::GET_ENTITY_HEADING,
    n::GET_SAFE_COORD_FOR_PED,
    n::REQUEST_MODEL,
    n::HAS_MODEL_LOADED,
    n::SET_MODEL_AS_NO_LONGER_NEEDED,
    n::CREATE_PED,
    n::DELETE_PED,
    n::EQUIP_META_PED_OUTFIT_PRESET,
    n::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
    n::TASK_STAND_STILL,
];

const RESET_STAGE_REQUIRED: &[u64] = &[
    n::PLAYER_PED_ID,
    n::DOES_ENTITY_EXIST,
    n::GET_ENTITY_COORDS,
    n::GET_ENTITY_HEADING,
    n::SET_ENTITY_COORDS_NO_OFFSET,
    n::SET_ENTITY_HEADING,
];

/// Verified vanilla RDR2 Story Mode (`1.0.1491.50`) MetaPed preset entry.
///
/// Every entry is hashed via `joaat` and supports `EQUIP_META_PED_OUTFIT_PRESET(..., 0, 0)`.
/// Kept strictly inside `backlot-native` so `backlot-bridge` and `backlot-cli` stay game-agnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rdr2ActorPresetSpec {
    pub id: &'static str,
    pub model_name: &'static str,
}

pub(crate) const RDR2_ACTOR_PRESETS: &[Rdr2ActorPresetSpec] = &[
    Rdr2ActorPresetSpec {
        id: "female_default",
        model_name: "A_F_M_ValTownfolk_01",
    },
    Rdr2ActorPresetSpec {
        id: "male_default",
        model_name: "A_M_M_ValTownfolk_01",
    },
    Rdr2ActorPresetSpec {
        id: "female_heavy",
        model_name: "A_F_M_SDObeseWomen_01",
    },
    Rdr2ActorPresetSpec {
        id: "male_heavy",
        model_name: "A_M_M_SDObesemen_01",
    },
    Rdr2ActorPresetSpec {
        id: "male_broad",
        model_name: "A_M_M_BlWForeman_01",
    },
    Rdr2ActorPresetSpec {
        id: "female_slender",
        model_name: "A_F_O_SDUpperClass_01",
    },
];

/// Resolve a game-agnostic preset ID (or verified vanilla RDR2 Story Mode model name from
/// [`RDR2_ACTOR_PRESETS`]) to its RAGE JOAAT hash. Unverified or empty names are rejected.
pub(crate) fn resolve_rdr2_preset_model(preset_id: &str) -> Result<u32, &'static str> {
    let trimmed = preset_id.trim();
    if trimmed.is_empty() {
        return Err("Unknown actor preset");
    }
    RDR2_ACTOR_PRESETS
        .iter()
        .find(|spec| {
            spec.id.eq_ignore_ascii_case(trimmed) || spec.model_name.eq_ignore_ascii_case(trimmed)
        })
        .map(|spec| joaat(spec.model_name))
        .ok_or("Unknown actor preset")
}

#[derive(Debug, Clone, Copy)]
struct PendingRequest {
    model: u32,
    outfit_preset: i32,
    distance_m: f32,
    lock_player_stage: bool,
    polls_left: u16,
}

#[derive(Debug, Clone, Copy)]
struct Created {
    ped: i32,
    model: u32,
    owner: u64,
    ready: bool,
}

#[derive(Debug, Default)]
pub(super) struct Slot {
    request: Option<PendingRequest>,
    pending_release: Option<u32>,
    created: Option<Created>,
    stage_anchor: Option<BenchStageAnchor>,
}

impl Slot {
    pub(super) fn matches_handle(&self, ped: i32) -> bool {
        self.created.is_some_and(|actor| actor.ped == ped)
    }
}

impl Win32Rage9Ops {
    fn test_native(&self, hash: u64, args: &[u64]) -> Result<[u64; 3], &'static str> {
        self.call_native_readonly(hash, args)
            .ok_or("Actor native unavailable")
    }

    fn test_player(&self) -> Result<i32, &'static str> {
        let player = self.test_native(n::PLAYER_PED_ID, &[])?[0] as i32;
        if player <= 0 || self.test_native(n::DOES_ENTITY_EXIST, &[arg_i32(player)])?[0] as u32 != 1
        {
            return Err("No player");
        }
        Ok(player)
    }

    fn read_player_stage_pose(&self, player: i32) -> Result<BenchStageAnchor, &'static str> {
        let player_arg = arg_i32(player);
        let pos = decode_vec3(self.test_native(n::GET_ENTITY_COORDS, &[player_arg, 0, 0])?);
        let heading =
            f32::from_bits(self.test_native(n::GET_ENTITY_HEADING, &[player_arg])?[0] as u32);
        if !pos.iter().all(|v| v.is_finite()) || !heading.is_finite() || pos == [0.0; 3] {
            return Err("No player position");
        }
        Ok(BenchStageAnchor {
            pos,
            heading_deg: heading.rem_euclid(360.0),
        })
    }

    fn snap_player_to_stage_anchor(
        &self,
        player: i32,
        anchor: BenchStageAnchor,
    ) -> Result<(), &'static str> {
        let [x, y, z] = anchor.pos;
        self.test_native(
            n::SET_ENTITY_COORDS_NO_OFFSET,
            &[
                arg_i32(player),
                arg_f32(x),
                arg_f32(y),
                arg_f32(z),
                arg_bool(false),
                arg_bool(false),
                arg_bool(false),
            ],
        )?;
        self.test_native(
            n::SET_ENTITY_HEADING,
            &[arg_i32(player), arg_f32(anchor.heading_deg)],
        )?;
        Ok(())
    }

    /// Capture the player's initial flat-pad `(pos, heading)` once at bench start (or apply
    /// explicit coordinates/heading) and snap the player back to that exact anchor so terrain,
    /// spacing, and camera framing remain deterministic across multi-preset passes.
    pub(super) fn reset_bench_stage(
        &mut self,
        anchor_pos: Option<[f32; 3]>,
        anchor_heading_deg: Option<f32>,
    ) -> Result<BenchStageAnchor, &'static str> {
        if self.mode != LiveBackendMode::DirectRage
            || !self.safety_gate.is_some_and(SafetyGate::is_confirmed)
        {
            return Err("Story Mode required");
        }
        if !RESET_STAGE_REQUIRED
            .iter()
            .all(|&hash| self.native_resolvable(hash))
        {
            return Err("Stage reset unavailable");
        }
        if let Some(pos) = anchor_pos {
            if !pos.iter().all(|v| v.is_finite()) || pos == [0.0; 3] {
                return Err("Invalid stage anchor position");
            }
        }
        if let Some(h) = anchor_heading_deg {
            if !h.is_finite() {
                return Err("Invalid stage anchor heading");
            }
        }
        let player = self.test_player()?;
        if self.scene_holds.iter().any(|h| h.ped == player)
            || self.kinematic_shell_peds.contains(&player)
        {
            return Err("Stop scene first");
        }
        let anchor = match (anchor_pos, anchor_heading_deg) {
            (Some(pos), Some(h)) => BenchStageAnchor {
                pos,
                heading_deg: h.rem_euclid(360.0),
            },
            (Some(pos), None) => {
                let heading_deg = if let Some(prev) = self.test_actor.stage_anchor {
                    prev.heading_deg
                } else {
                    self.read_player_stage_pose(player)?.heading_deg
                };
                BenchStageAnchor { pos, heading_deg }
            }
            (None, Some(h)) => {
                let pos = if let Some(prev) = self.test_actor.stage_anchor {
                    prev.pos
                } else {
                    self.read_player_stage_pose(player)?.pos
                };
                BenchStageAnchor {
                    pos,
                    heading_deg: h.rem_euclid(360.0),
                }
            }
            (None, None) => {
                if let Some(prev) = self.test_actor.stage_anchor {
                    prev
                } else {
                    self.read_player_stage_pose(player)?
                }
            }
        };
        self.test_actor.stage_anchor = Some(anchor);
        self.snap_player_to_stage_anchor(player, anchor)?;
        Ok(anchor)
    }

    // A missing probe is not evidence of deletion. A positive mismatch retires
    // the original identity without issuing any writes to the replacement.
    fn test_identity(&self, actor: Created) -> Result<bool, &'static str> {
        let ped = arg_i32(actor.ped);
        match self.test_native(n::DOES_ENTITY_EXIST, &[ped])?[0] as u32 {
            0 => return Ok(false),
            1 => {}
            _ => return Err("Unknown actor"),
        }
        if actor.ped == self.test_player()? {
            return Ok(false);
        }
        match self.test_native(n::IS_PED_A_PLAYER, &[ped])?[0] as u32 {
            0 => {}
            1 => return Ok(false),
            _ => return Err("Unknown player"),
        }
        let model = self.read_ped_model(actor.ped);
        let owner = self.live_owner(actor.ped).ok_or("Unknown owner")?;
        if owner == 0 || model == 0 || actor.owner == 0 {
            return Err("Unknown identity");
        }
        Ok(owner == actor.owner && model == actor.model)
    }

    pub(super) fn verified_test_ped(&self) -> Option<i32> {
        let actor = self.test_actor.created?;
        (actor.ready && self.test_identity(actor) == Ok(true)).then_some(actor.ped)
    }

    pub(super) fn stand_test_actor(&self, ped: i32) -> Result<(), &'static str> {
        self.test_native(n::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[arg_i32(ped), 1])?;
        self.test_native(n::TASK_STAND_STILL, &[arg_i32(ped), arg_i32(-1)])?;
        Ok(())
    }

    fn test_position(
        &mut self,
        distance_m: f32,
        lock_player_stage: bool,
    ) -> Result<([f32; 3], f32), &'static str> {
        let base = if lock_player_stage {
            self.reset_bench_stage(None, None)?
        } else {
            let player = self.test_player()?;
            self.read_player_stage_pose(player)?
        };
        let [x, y, z] = base.pos;
        let heading = base.heading_deg;
        let (sin, cos) = heading.to_radians().sin_cos();
        let target_x = x - distance_m * sin;
        let target_y = y + distance_m * cos;
        let facing = (heading + 180.0).rem_euclid(360.0);

        let mut safe = ScrVector3::from_array([f32::NAN; 3]);
        let hit = self.test_native(
            n::GET_SAFE_COORD_FOR_PED,
            &[
                arg_f32(target_x),
                arg_f32(target_y),
                arg_f32(z),
                // arg 3 is `onlyOnPavement` (GSC_FLAG_ONLY_PAVEMENT); passing 1 rejects dirt,
                // grass, camp pads, and unpaved RDR2 towns.
                arg_bool(false),
                (&raw mut safe) as usize as u64,
                0,
            ],
        )?;
        let [a, b, c] = safe.to_array();
        let max_radial = distance_m + 1.0;
        let min_forward = (distance_m - 0.8).max(0.6);
        if hit[0] as u32 == 1
            && [a, b, c].iter().all(|v| v.is_finite())
            && (a - x).hypot(b - y) <= max_radial
            && (b - y) * cos - (a - x) * sin >= min_forward
            && (c - z).abs() <= 2.0
        {
            return Ok(([a, b, c], facing));
        }

        // Fallback when navmesh safe-coord is absent or snaps outside the forward envelope
        // (e.g., camp pads, open terrain, wooden porches): probe terrain collision directly and
        // require a finite, walkable surface within 2.0 m vertically of the player.
        if self.native_resolvable(n::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD) {
            let mut height = arg_f32(f32::NAN);
            let mut normal = ScrVector3::from_array([f32::NAN; 3]);
            let ground = self.test_native(
                n::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD,
                &[
                    arg_f32(target_x),
                    arg_f32(target_y),
                    arg_f32(z + 0.5),
                    (&raw mut height) as usize as u64,
                    (&raw mut normal) as usize as u64,
                ],
            )?;
            let ground_z = f32::from_bits(height as u32);
            let [nx, ny, nz] = normal.to_array();
            let norm_len = (nx * nx + ny * ny + nz * nz).sqrt();
            if ground[0] as u32 == 1
                && ground_z.is_finite()
                && (ground_z - z).abs() <= 2.0
                && nx.is_finite()
                && ny.is_finite()
                && nz.is_finite()
                && norm_len > 1e-4
                && (nz / norm_len) >= 0.7
            {
                return Ok(([target_x, target_y, ground_z], facing));
            }
        }

        Err("No safe ground ahead")
    }

    fn create_test_actor(&mut self, req: PendingRequest) -> Result<Status, &'static str> {
        let ([x, y, z], heading) = self.test_position(req.distance_m, req.lock_player_stage)?;
        let ped = self.test_native(
            n::CREATE_PED,
            &[
                req.model.into(),
                arg_f32(x),
                arg_f32(y),
                arg_f32(z),
                arg_f32(heading),
                0,
                1,
                0,
                0,
            ],
        )?[0] as i32;
        if ped <= 0 {
            return Err("Actor creation failed");
        }
        // Bind synchronously. A later resolver result could refer to a different
        // owner and must never be adopted if creation failed to yield an identity.
        let mut actor = Created {
            ped,
            model: req.model,
            owner: self.live_owner(ped).unwrap_or(0),
            ready: false,
        };
        self.test_actor.created = Some(actor);
        if !self.test_identity(actor)? {
            self.test_actor.created = None;
            return Err("Actor identity changed");
        }
        self.test_native(
            n::EQUIP_META_PED_OUTFIT_PRESET,
            &[arg_i32(ped), arg_i32(req.outfit_preset), 0],
        )?;
        self.stand_test_actor(ped)?;
        actor.ready = true;
        self.test_actor.created = Some(actor);
        Ok(Status::Ready(EntityHandle::new(ped as u32, 1)))
    }

    fn release_test_model(&mut self) -> Result<(), &'static str> {
        if let Some(model) = self.test_actor.pending_release {
            self.test_native(n::SET_MODEL_AS_NO_LONGER_NEEDED, &[model.into()])?;
            self.test_actor.pending_release = None;
        }
        Ok(())
    }

    pub(super) fn advance_test_actor(&mut self, command: Command) -> Result<Status, &'static str> {
        if self.mode != LiveBackendMode::DirectRage
            || !self.safety_gate.is_some_and(SafetyGate::is_confirmed)
        {
            return Err("Story Mode required");
        }
        self.release_test_model()?;
        let spawn_preset = match &command {
            Command::SpawnFemale => Some(TestActorPreset::new("female_default")),
            Command::SpawnMale => Some(TestActorPreset::new("male_default")),
            Command::SpawnPreset(preset) => Some(preset.clone()),
            Command::Poll | Command::Remove => None,
        };
        if let Some(preset) = spawn_preset {
            if self.test_actor.created.is_some() || self.test_actor.request.is_some() {
                return Err("Remove current actor first");
            }
            if preset.outfit_preset < 0 {
                return Err("Invalid outfit preset");
            }
            let model = resolve_rdr2_preset_model(&preset.preset_id)?;
            if !self.owner_resolver_available()
                || !REQUIRED.iter().all(|&hash| self.native_resolvable(hash))
                || (preset.lock_player_stage
                    && !RESET_STAGE_REQUIRED
                        .iter()
                        .all(|&hash| self.native_resolvable(hash)))
            {
                return Err("Actor support unavailable");
            }
            self.test_player()?;
            self.test_native(n::REQUEST_MODEL, &[model.into(), 0])?;
            self.test_actor.request = Some(PendingRequest {
                model,
                outfit_preset: preset.outfit_preset,
                distance_m: preset.clamped_distance_m(),
                lock_player_stage: preset.lock_player_stage,
                polls_left: MAX_POLLS,
            });
            return Ok(Status::Loading);
        }
        if let Some(req) = self.test_actor.request.take() {
            self.test_actor.pending_release = Some(req.model);
            let result = if command == Command::Remove {
                Ok(Status::Empty)
            } else {
                match self.test_native(n::HAS_MODEL_LOADED, &[req.model.into()]) {
                    Ok(value) if value[0] as u32 == 1 => self.create_test_actor(req),
                    Ok(_) if req.polls_left > 1 => {
                        self.test_actor.request = Some(PendingRequest {
                            polls_left: req.polls_left - 1,
                            ..req
                        });
                        self.test_actor.pending_release = None;
                        return Ok(Status::Loading);
                    }
                    Ok(_) => Err("Actor loading timed out"),
                    Err(e) => Err(e),
                }
            };
            self.release_test_model()?;
            return result;
        }
        let Some(actor) = self.test_actor.created else {
            return Ok(Status::Empty);
        };
        if !self.test_identity(actor)? {
            self.test_actor.created = None;
            return Ok(Status::Empty);
        }
        if command == Command::Poll {
            return actor
                .ready
                .then_some(Status::Ready(EntityHandle::new(actor.ped as u32, 1)))
                .ok_or("Remove unfinished actor");
        }
        if self.scene_holds.iter().any(|h| h.ped == actor.ped)
            || self.kinematic_shell_peds.contains(&actor.ped)
        {
            return Err("Stop scene first");
        }
        let mut handle = arg_i32(actor.ped);
        self.test_native(n::DELETE_PED, &[(&raw mut handle) as usize as u64])?;
        if self.test_identity(actor)? {
            return Err("Actor removal pending");
        }
        self.test_actor.created = None;
        self.forget_scene_ped(actor.ped);
        Ok(Status::Empty)
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use super::*;
    use crate::{
        LiveNativeHandlerTable, Rage9NativeOps, ScrNativeCallContext as Ctx, SessionProbe,
    };
    use std::sync::{
        atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::Relaxed},
        Mutex,
    };

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static ALIVE: AtomicBool = AtomicBool::new(false);
    static LOADED: AtomicBool = AtomicBool::new(false);
    static DELETE_OK: AtomicBool = AtomicBool::new(false);
    static PLAYER: AtomicU32 = AtomicU32::new(42);
    static MODEL: AtomicU32 = AtomicU32::new(0);
    static OUTFIT: AtomicI32 = AtomicI32::new(-1);
    static RELEASES: AtomicU32 = AtomicU32::new(0);
    static DELETES: AtomicU32 = AtomicU32::new(0);
    static STANDS: AtomicU32 = AtomicU32::new(0);
    static NATIVE_CALLS: AtomicU32 = AtomicU32::new(0);
    static PLAYER_X: AtomicU32 = AtomicU32::new(0);
    static PLAYER_Y: AtomicU32 = AtomicU32::new(0);
    static PLAYER_Z: AtomicU32 = AtomicU32::new(0);
    static PLAYER_HEADING: AtomicU32 = AtomicU32::new(0);
    static SET_COORDS_CALLS: AtomicU32 = AtomicU32::new(0);
    static SET_HEADING_CALLS: AtomicU32 = AtomicU32::new(0);
    static SAFE_COORD_OK: AtomicBool = AtomicBool::new(true);
    static SAFE_COORD_PAVEMENT_ARG: AtomicI32 = AtomicI32::new(-1);
    static GROUND_PROBE_OK: AtomicBool = AtomicBool::new(false);
    static GROUND_PROBE_Z: AtomicU32 = AtomicU32::new(0);
    static GROUND_PROBE_NZ: AtomicU32 = AtomicU32::new(0);
    static CREATED_X: AtomicU32 = AtomicU32::new(0);
    static CREATED_Y: AtomicU32 = AtomicU32::new(0);
    static CREATED_Z: AtomicU32 = AtomicU32::new(0);

    fn reset_fixture() {
        ALIVE.store(false, Relaxed);
        LOADED.store(false, Relaxed);
        DELETE_OK.store(false, Relaxed);
        PLAYER.store(42, Relaxed);
        MODEL.store(0, Relaxed);
        OUTFIT.store(-1, Relaxed);
        RELEASES.store(0, Relaxed);
        DELETES.store(0, Relaxed);
        STANDS.store(0, Relaxed);
        NATIVE_CALLS.store(0, Relaxed);
        PLAYER_X.store(10.0_f32.to_bits(), Relaxed);
        PLAYER_Y.store(10.0_f32.to_bits(), Relaxed);
        PLAYER_Z.store(2.0_f32.to_bits(), Relaxed);
        PLAYER_HEADING.store(0.0_f32.to_bits(), Relaxed);
        SET_COORDS_CALLS.store(0, Relaxed);
        SET_HEADING_CALLS.store(0, Relaxed);
        SAFE_COORD_OK.store(true, Relaxed);
        SAFE_COORD_PAVEMENT_ARG.store(-1, Relaxed);
        GROUND_PROBE_OK.store(false, Relaxed);
        GROUND_PROBE_Z.store(1.0_f32.to_bits(), Relaxed);
        GROUND_PROBE_NZ.store(1.0_f32.to_bits(), Relaxed);
        CREATED_X.store(0, Relaxed);
        CREATED_Y.store(0, Relaxed);
        CREATED_Z.store(0, Relaxed);
    }

    unsafe extern "C" fn yes(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        (*c).set_result_bool(true);
    }
    unsafe extern "C" fn zero(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        (*c).set_result_u64(0);
    }
    unsafe extern "C" fn player(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        (*c).set_result_u64(PLAYER.load(Relaxed).into());
    }
    unsafe extern "C" fn exists(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        let id = (*c).arg_u64(0);
        (*c).set_result_bool(id == Some(42) || ALIVE.load(Relaxed));
    }
    unsafe extern "C" fn coords(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        (*c).set_result_vec3([
            f32::from_bits(PLAYER_X.load(Relaxed)),
            f32::from_bits(PLAYER_Y.load(Relaxed)),
            f32::from_bits(PLAYER_Z.load(Relaxed)),
        ]);
    }
    unsafe extern "C" fn heading(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        (*c).set_result_u64(PLAYER_HEADING.load(Relaxed).into());
    }
    unsafe extern "C" fn set_coords(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        SET_COORDS_CALLS.fetch_add(1, Relaxed);
        if let (Some(x), Some(y), Some(z)) = ((*c).arg_u64(1), (*c).arg_u64(2), (*c).arg_u64(3)) {
            PLAYER_X.store(x as u32, Relaxed);
            PLAYER_Y.store(y as u32, Relaxed);
            PLAYER_Z.store(z as u32, Relaxed);
        }
    }
    unsafe extern "C" fn set_heading(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        SET_HEADING_CALLS.fetch_add(1, Relaxed);
        if let Some(h) = (*c).arg_u64(1) {
            PLAYER_HEADING.store(h as u32, Relaxed);
        }
    }
    unsafe extern "C" fn ground(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        SAFE_COORD_PAVEMENT_ARG.store((*c).arg_u64(3).unwrap_or(99) as i32, Relaxed);
        if !SAFE_COORD_OK.load(Relaxed) {
            (*c).set_result_bool(false);
            return;
        }
        let x = f32::from_bits((*c).arg_u64(0).unwrap() as u32);
        let y = f32::from_bits((*c).arg_u64(1).unwrap() as u32);
        let z = f32::from_bits((*c).arg_u64(2).unwrap() as u32);
        let ptr = (*c).arg_u64(4).unwrap() as *mut ScrVector3;
        *ptr = ScrVector3::from_array([x, y, z - 1.0]);
        (*c).set_result_bool(true);
    }
    unsafe extern "C" fn ground_z_normal(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        if !GROUND_PROBE_OK.load(Relaxed) {
            (*c).set_result_bool(false);
            return;
        }
        let height_ptr = (*c).arg_u64(3).unwrap() as *mut u64;
        let normal_ptr = (*c).arg_u64(4).unwrap() as *mut ScrVector3;
        let gz = f32::from_bits(GROUND_PROBE_Z.load(Relaxed));
        let nz = f32::from_bits(GROUND_PROBE_NZ.load(Relaxed));
        let nx = (1.0 - nz * nz).max(0.0).sqrt();
        *height_ptr = arg_f32(gz);
        *normal_ptr = ScrVector3::from_array([nx, 0.0, nz]);
        (*c).set_result_bool(true);
    }
    unsafe extern "C" fn loaded(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        (*c).set_result_bool(LOADED.load(Relaxed));
    }
    unsafe extern "C" fn release(_: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        RELEASES.fetch_add(1, Relaxed);
    }
    unsafe extern "C" fn equip_outfit(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        OUTFIT.store((*c).arg_u64(1).unwrap_or(0) as i32, Relaxed);
    }
    unsafe extern "C" fn stand(_: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        STANDS.fetch_add(1, Relaxed);
    }
    unsafe extern "C" fn model(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        (*c).set_result_u64(MODEL.load(Relaxed).into());
    }
    unsafe extern "C" fn create(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        if (*c).arg_u64(5) == Some(0) && (*c).arg_count == 9 {
            MODEL.store((*c).arg_u64(0).unwrap() as u32, Relaxed);
            CREATED_X.store((*c).arg_u64(1).unwrap() as u32, Relaxed);
            CREATED_Y.store((*c).arg_u64(2).unwrap() as u32, Relaxed);
            CREATED_Z.store((*c).arg_u64(3).unwrap() as u32, Relaxed);
            ALIVE.store(true, Relaxed);
            (*c).set_result_u64(88);
        }
    }
    unsafe extern "C" fn delete(c: *mut Ctx) {
        NATIVE_CALLS.fetch_add(1, Relaxed);
        DELETES.fetch_add(1, Relaxed);
        let ptr = (*c).arg_u64(0).unwrap() as *mut i32;
        if *ptr == 88 && DELETE_OK.load(Relaxed) {
            ALIVE.store(false, Relaxed);
        }
        *ptr = 0; // Clearing the passed slot alone is not evidence of deletion.
    }

    fn build_test_ops_with_ground_probe(include_ground_probe: bool) -> Win32Rage9Ops {
        let mut table = LiveNativeHandlerTable::new();
        for &hash in REQUIRED.iter().chain(RESET_STAGE_REQUIRED.iter()) {
            let handler: unsafe extern "C" fn(*mut Ctx) = match hash {
                n::PLAYER_PED_ID => player,
                n::DOES_ENTITY_EXIST => exists,
                n::GET_ENTITY_MODEL => model,
                n::IS_PED_A_PLAYER => zero,
                n::GET_ENTITY_HEADING => heading,
                n::GET_ENTITY_COORDS => coords,
                n::SET_ENTITY_COORDS_NO_OFFSET => set_coords,
                n::SET_ENTITY_HEADING => set_heading,
                n::GET_SAFE_COORD_FOR_PED => ground,
                n::CREATE_PED => create,
                n::DELETE_PED => delete,
                n::HAS_MODEL_LOADED => loaded,
                n::SET_MODEL_AS_NO_LONGER_NEEDED => release,
                n::EQUIP_META_PED_OUTFIT_PRESET => equip_outfit,
                n::TASK_STAND_STILL => stand,
                _ => yes,
            };
            table.register(hash, handler);
        }
        if include_ground_probe {
            table.register(n::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD, ground_z_normal);
        }
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        ops.test_owner = Some((88, 0x10000));
        ops
    }

    fn build_test_ops() -> Win32Rage9Ops {
        build_test_ops_with_ground_probe(true)
    }

    #[test]
    fn verified_rdr2_preset_table_hashes_match_known_joaat_values() {
        assert_eq!(resolve_rdr2_preset_model("female_default"), Ok(0xF666_E887));
        assert_eq!(resolve_rdr2_preset_model("male_default"), Ok(0x838F_50CE));
        assert_eq!(resolve_rdr2_preset_model("female_heavy"), Ok(0x8DC3_DD27));
        assert_eq!(resolve_rdr2_preset_model("male_heavy"), Ok(0x36E3_135B));
        assert_eq!(resolve_rdr2_preset_model("male_broad"), Ok(0x5B91_D27E));
        assert_eq!(resolve_rdr2_preset_model("female_slender"), Ok(0x4057_BCEE));
        assert_eq!(resolve_rdr2_preset_model("A_M_M_SDObesemen_01"), Ok(0x36E3_135B));
        assert_eq!(resolve_rdr2_preset_model(""), Err("Unknown actor preset"));
        assert_eq!(resolve_rdr2_preset_model("   "), Err("Unknown actor preset"));
        assert_eq!(resolve_rdr2_preset_model("unverified_ped_99"), Err("Unknown actor preset"));
    }

    #[test]
    fn test_actor_owns_only_its_creation_and_checks_delete_readback() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_fixture();
        static GATE: SafetyGate = SafetyGate::new(1);
        let mut ops = build_test_ops();
        ops.bind_safety_gate(&GATE);
        use Command::*;
        assert!(ops.test_actor(SpawnFemale).is_err());
        GATE.observe(SessionProbe::SinglePlayer, false);
        assert_eq!(ops.test_actor(SpawnMale), Ok(Status::Loading));
        assert_eq!(ops.test_actor(Remove), Ok(Status::Empty));
        assert_eq!(RELEASES.load(Relaxed), 1);
        assert_eq!(ops.test_actor(SpawnFemale), Ok(Status::Loading));
        for _ in 1..MAX_POLLS {
            assert_eq!(ops.test_actor(Poll), Ok(Status::Loading));
        }
        assert!(ops.test_actor(Poll).is_err());
        assert_eq!(RELEASES.load(Relaxed), 2);
        LOADED.store(true, Relaxed);
        let actor = EntityHandle::new(88, 1);
        assert_eq!(ops.test_actor(SpawnFemale), Ok(Status::Loading));
        assert_eq!(ops.test_actor(Poll), Ok(Status::Ready(actor)));
        assert_eq!(MODEL.load(Relaxed), joaat("A_F_M_ValTownfolk_01"));
        assert_eq!(OUTFIT.load(Relaxed), 0);
        assert_eq!(RELEASES.load(Relaxed), 3);
        assert!(ops.test_actor(SpawnMale).is_err());
        assert_eq!(ops.test_actor(Poll), Ok(Status::Ready(actor)));
        assert_eq!(STANDS.load(Relaxed), 1);
        ops.set_ambient_ai_lock(actor, false);
        assert_eq!(STANDS.load(Relaxed), 2);
        ops.test_owner = None;
        assert!(ops.test_actor(Remove).is_err());
        ops.test_owner = Some((88, 0x20000));
        assert_eq!(ops.test_actor(Remove), Ok(Status::Empty));
        assert_eq!(DELETES.load(Relaxed), 0);
        assert_eq!(ops.test_actor(SpawnMale), Ok(Status::Loading));
        assert_eq!(ops.test_actor(Poll), Ok(Status::Ready(actor)));
        PLAYER.store(88, Relaxed);
        assert_eq!(ops.test_actor(Remove), Ok(Status::Empty));
        assert_eq!(DELETES.load(Relaxed), 0);
        PLAYER.store(42, Relaxed);
        assert_eq!(ops.test_actor(SpawnMale), Ok(Status::Loading));
        assert_eq!(ops.test_actor(Poll), Ok(Status::Ready(actor)));
        assert!(ops.test_actor(Remove).is_err());
        assert_eq!(DELETES.load(Relaxed), 1);
        DELETE_OK.store(true, Relaxed);
        assert_eq!(ops.test_actor(Remove), Ok(Status::Empty));
        assert_eq!(ops.test_actor(Remove), Ok(Status::Empty));
        assert_eq!(DELETES.load(Relaxed), 2);
    }

    #[test]
    fn spawn_preset_resolves_model_equips_outfit_and_rejects_unknown_or_empty() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_fixture();
        LOADED.store(true, Relaxed);
        DELETE_OK.store(true, Relaxed);
        static GATE: SafetyGate = SafetyGate::new(1);
        GATE.observe(SessionProbe::SinglePlayer, false);
        let mut ops = build_test_ops();
        ops.bind_safety_gate(&GATE);

        // Unknown / empty presets and negative outfit index fail without requesting any model.
        let calls_before = NATIVE_CALLS.load(Relaxed);
        assert_eq!(
            ops.test_actor(Command::SpawnPreset(TestActorPreset::new(""))),
            Err("Unknown actor preset")
        );
        assert_eq!(
            ops.test_actor(Command::SpawnPreset(TestActorPreset::new("bogus_model"))),
            Err("Unknown actor preset")
        );
        assert_eq!(
            ops.test_actor(Command::SpawnPreset(TestActorPreset {
                preset_id: "male_heavy".into(),
                outfit_preset: -2,
                distance_m: 1.8,
                lock_player_stage: false,
            })),
            Err("Invalid outfit preset")
        );
        assert_eq!(NATIVE_CALLS.load(Relaxed), calls_before);

        // Verified preset resolves via joaat, equips outfit_preset, and locks ambient AI.
        let actor = EntityHandle::new(88, 1);
        assert_eq!(
            ops.test_actor(Command::SpawnPreset(TestActorPreset {
                preset_id: "male_heavy".into(),
                outfit_preset: 2,
                distance_m: 2.2,
                lock_player_stage: false,
            })),
            Ok(Status::Loading)
        );
        assert_eq!(ops.test_actor(Command::Poll), Ok(Status::Ready(actor)));
        assert_eq!(MODEL.load(Relaxed), joaat("A_M_M_SDObesemen_01"));
        assert_eq!(OUTFIT.load(Relaxed), 2);
        assert_eq!(STANDS.load(Relaxed), 1);

        // Recycled handle (changed owner) refuses DELETE_PED cleanly.
        ops.test_owner = Some((88, 0x99999));
        assert_eq!(ops.test_actor(Command::Remove), Ok(Status::Empty));
        assert_eq!(DELETES.load(Relaxed), 0);
    }

    #[test]
    fn safety_gate_refuses_spawn_and_reset_before_confirmation_and_after_trip_with_zero_native_calls()
    {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_fixture();
        LOADED.store(true, Relaxed);
        static GATE: SafetyGate = SafetyGate::new(2);
        let mut ops = build_test_ops();
        ops.bind_safety_gate(&GATE);

        // Before confirmation: zero native calls allowed.
        assert_eq!(
            ops.test_actor(Command::SpawnPreset(TestActorPreset::new("female_heavy"))),
            Err("Story Mode required")
        );
        assert_eq!(
            ops.reset_bench_stage(None, None),
            Err("Story Mode required")
        );
        assert_eq!(NATIVE_CALLS.load(Relaxed), 0);

        // One probe is still unconfirmed when threshold is 2.
        GATE.observe(SessionProbe::SinglePlayer, false);
        assert_eq!(
            ops.reset_bench_stage(Some([10.0, 20.0, 3.0]), Some(90.0)),
            Err("Story Mode required")
        );
        assert_eq!(NATIVE_CALLS.load(Relaxed), 0);

        // Confirm gate, then trip it via Online probe.
        GATE.observe(SessionProbe::SinglePlayer, false);
        assert!(ops.reset_bench_stage(None, None).is_ok());
        GATE.observe(SessionProbe::Online, false);
        let calls_at_trip = NATIVE_CALLS.load(Relaxed);

        // After trip: zero native calls allowed for both spawn and stage reset.
        assert_eq!(
            ops.test_actor(Command::SpawnPreset(TestActorPreset::new("male_broad"))),
            Err("Story Mode required")
        );
        assert_eq!(ops.test_actor(Command::Poll), Err("Story Mode required"));
        assert_eq!(ops.test_actor(Command::Remove), Err("Story Mode required"));
        assert_eq!(
            ops.reset_bench_stage(None, None),
            Err("Story Mode required")
        );
        assert_eq!(NATIVE_CALLS.load(Relaxed), calls_at_trip);
    }

    #[test]
    fn reset_stage_captures_initial_anchor_and_restores_coordinates_and_heading() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_fixture();
        PLAYER_X.store(125.5_f32.to_bits(), Relaxed);
        PLAYER_Y.store((-42.25_f32).to_bits(), Relaxed);
        PLAYER_Z.store(68.0_f32.to_bits(), Relaxed);
        PLAYER_HEADING.store(135.0_f32.to_bits(), Relaxed);
        static GATE: SafetyGate = SafetyGate::new(1);
        GATE.observe(SessionProbe::SinglePlayer, false);
        let mut ops = build_test_ops();
        ops.bind_safety_gate(&GATE);

        // First call captures current player pose and snaps to it.
        let captured = ops.reset_bench_stage(None, None).unwrap();
        assert_eq!(captured.pos, [125.5, -42.25, 68.0]);
        assert!((captured.heading_deg - 135.0).abs() < 1e-4);
        assert_eq!(SET_COORDS_CALLS.load(Relaxed), 1);
        assert_eq!(SET_HEADING_CALLS.load(Relaxed), 1);

        // Simulate player drifting during a scene pass, then restore stored anchor.
        PLAYER_X.store(200.0_f32.to_bits(), Relaxed);
        PLAYER_Y.store((-99.0_f32).to_bits(), Relaxed);
        PLAYER_Z.store(71.5_f32.to_bits(), Relaxed);
        PLAYER_HEADING.store(15.0_f32.to_bits(), Relaxed);

        let restored = ops.reset_bench_stage(None, None).unwrap();
        assert_eq!(restored, captured);
        assert_eq!(f32::from_bits(PLAYER_X.load(Relaxed)), 125.5);
        assert_eq!(f32::from_bits(PLAYER_Y.load(Relaxed)), -42.25);
        assert_eq!(f32::from_bits(PLAYER_Z.load(Relaxed)), 68.0);
        assert_eq!(f32::from_bits(PLAYER_HEADING.load(Relaxed)), 135.0);
        assert_eq!(SET_COORDS_CALLS.load(Relaxed), 2);
        assert_eq!(SET_HEADING_CALLS.load(Relaxed), 2);

        // Explicit coords/heading update the anchor and wrap negative headings cleanly.
        let explicit = ops
            .reset_bench_stage(Some([300.0, 400.0, 50.0]), Some(-90.0))
            .unwrap();
        assert_eq!(explicit.pos, [300.0, 400.0, 50.0]);
        assert!((explicit.heading_deg - 270.0).abs() < 1e-4);
        assert_eq!(f32::from_bits(PLAYER_X.load(Relaxed)), 300.0);
        assert_eq!(f32::from_bits(PLAYER_HEADING.load(Relaxed)), 270.0);

        // Non-finite or zero anchor is rejected.
        assert_eq!(
            ops.reset_bench_stage(Some([f32::NAN, 0.0, 1.0]), None),
            Err("Invalid stage anchor position")
        );
        assert_eq!(
            ops.reset_bench_stage(Some([0.0, 0.0, 0.0]), None),
            Err("Invalid stage anchor position")
        );
        assert_eq!(
            ops.reset_bench_stage(None, Some(f32::INFINITY)),
            Err("Invalid stage anchor heading")
        );
    }

    #[test]
    fn safe_coord_disables_pavement_only_and_falls_back_to_ground_z_probe() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        reset_fixture();
        LOADED.store(true, Relaxed);
        DELETE_OK.store(true, Relaxed);
        static GATE: SafetyGate = SafetyGate::new(1);
        GATE.observe(SessionProbe::SinglePlayer, false);
        let mut ops = build_test_ops();
        ops.bind_safety_gate(&GATE);

        // Primary path: GET_SAFE_COORD_FOR_PED must pass onlyOnPavement = false (0).
        let actor = EntityHandle::new(88, 1);
        assert_eq!(
            ops.test_actor(Command::SpawnPreset(TestActorPreset::new("male_heavy"))),
            Ok(Status::Loading)
        );
        assert_eq!(ops.test_actor(Command::Poll), Ok(Status::Ready(actor)));
        assert_eq!(SAFE_COORD_PAVEMENT_ARG.load(Relaxed), 0);
        assert_eq!(ops.test_actor(Command::Remove), Ok(Status::Empty));

        // Fallback path: GET_SAFE_COORD_FOR_PED returns false (e.g. dirt road / camp pad),
        // GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD returns walkable ground -> spawn succeeds.
        SAFE_COORD_OK.store(false, Relaxed);
        GROUND_PROBE_OK.store(true, Relaxed);
        GROUND_PROBE_Z.store(1.15_f32.to_bits(), Relaxed);
        GROUND_PROBE_NZ.store(0.95_f32.to_bits(), Relaxed);
        assert_eq!(
            ops.test_actor(Command::SpawnPreset(TestActorPreset {
                preset_id: "male_heavy".into(),
                outfit_preset: 0,
                distance_m: 2.0,
                lock_player_stage: false,
            })),
            Ok(Status::Loading)
        );
        assert_eq!(ops.test_actor(Command::Poll), Ok(Status::Ready(actor)));
        assert!((f32::from_bits(CREATED_X.load(Relaxed)) - 10.0).abs() < 1e-4);
        assert!((f32::from_bits(CREATED_Y.load(Relaxed)) - 12.0).abs() < 1e-4);
        assert!((f32::from_bits(CREATED_Z.load(Relaxed)) - 1.15).abs() < 1e-4);
        assert_eq!(ops.test_actor(Command::Remove), Ok(Status::Empty));

        // Steep slope (normal.z < 0.7) is rejected cleanly.
        GROUND_PROBE_NZ.store(0.5_f32.to_bits(), Relaxed);
        assert_eq!(
            ops.test_actor(Command::SpawnPreset(TestActorPreset::new("male_heavy"))),
            Ok(Status::Loading)
        );
        assert_eq!(ops.test_actor(Command::Poll), Err("No safe ground ahead"));

        // Out-of-range vertical drop (> 2.0 m from player Z) is rejected cleanly.
        GROUND_PROBE_NZ.store(1.0_f32.to_bits(), Relaxed);
        GROUND_PROBE_Z.store((-2.5_f32).to_bits(), Relaxed);
        assert_eq!(
            ops.test_actor(Command::SpawnPreset(TestActorPreset::new("male_heavy"))),
            Ok(Status::Loading)
        );
        assert_eq!(ops.test_actor(Command::Poll), Err("No safe ground ahead"));

        // Missing ground probe native still fails closed when safe coord returns false.
        let mut ops_no_probe = build_test_ops_with_ground_probe(false);
        ops_no_probe.bind_safety_gate(&GATE);
        GROUND_PROBE_Z.store(1.0_f32.to_bits(), Relaxed);
        assert_eq!(
            ops_no_probe.test_actor(Command::SpawnPreset(TestActorPreset::new("male_heavy"))),
            Ok(Status::Loading)
        );
        assert_eq!(
            ops_no_probe.test_actor(Command::Poll),
            Err("No safe ground ahead")
        );
    }
}
