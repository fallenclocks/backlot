//! One script-owned Story Mode actor. No adoption by proximity, model, or handle alone.
use super::{joaat, rdr2_natives as n, LiveBackendMode, SafetyGate, ScrVector3, Win32Rage9Ops};
use crate::scripthook_rdr2::{arg_f32, arg_i32, decode_vec3};
use backlot_bridge::{
    bridge::{TestActorCommand as Command, TestActorStatus as Status},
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

#[derive(Debug, Clone, Copy)]
struct Created {
    ped: i32,
    model: u32,
    owner: u64,
    ready: bool,
}

#[derive(Debug, Default)]
pub(super) struct Slot {
    request: Option<(u32, u16)>,
    pending_release: Option<u32>,
    created: Option<Created>,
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

    fn test_position(&self) -> Result<([f32; 3], f32), &'static str> {
        let player = arg_i32(self.test_player()?);
        let [x, y, z] = decode_vec3(self.test_native(n::GET_ENTITY_COORDS, &[player, 0, 0])?);
        let heading = f32::from_bits(self.test_native(n::GET_ENTITY_HEADING, &[player])?[0] as u32);
        if ![x, y, z, heading].iter().all(|v| v.is_finite()) || [x, y, z] == [0.0; 3] {
            return Err("No player position");
        }
        let (sin, cos) = heading.to_radians().sin_cos();
        let mut safe = ScrVector3::from_array([f32::NAN; 3]);
        let hit = self.test_native(
            n::GET_SAFE_COORD_FOR_PED,
            &[
                arg_f32(x - 1.8 * sin),
                arg_f32(y + 1.8 * cos),
                arg_f32(z),
                1,
                (&raw mut safe) as usize as u64,
                0,
            ],
        )?;
        let [a, b, c] = safe.to_array();
        if hit[0] as u32 != 1
            || ![a, b, c].iter().all(|v| v.is_finite())
            || (a - x).hypot(b - y) > 2.8
            || (b - y) * cos - (a - x) * sin < 1.0
            || (c - z).abs() > 1.6
        {
            return Err("No safe ground ahead");
        }
        Ok(([a, b, c], (heading + 180.0).rem_euclid(360.0)))
    }

    fn create_test_actor(&mut self, model: u32) -> Result<Status, &'static str> {
        let ([x, y, z], heading) = self.test_position()?;
        let ped = self.test_native(
            n::CREATE_PED,
            &[
                model.into(),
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
            model,
            owner: self.live_owner(ped).unwrap_or(0),
            ready: false,
        };
        self.test_actor.created = Some(actor);
        if !self.test_identity(actor)? {
            self.test_actor.created = None;
            return Err("Actor identity changed");
        }
        self.test_native(n::EQUIP_META_PED_OUTFIT_PRESET, &[arg_i32(ped), 0, 0])?;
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
        if matches!(command, Command::SpawnFemale | Command::SpawnMale) {
            if self.test_actor.created.is_some() || self.test_actor.request.is_some() {
                return Err("Remove current actor first");
            }
            if !self.owner_resolver_available()
                || !REQUIRED.iter().all(|&hash| self.native_resolvable(hash))
            {
                return Err("Actor support unavailable");
            }
            self.test_player()?;
            let model = if command == Command::SpawnFemale {
                joaat("A_F_M_ValTownfolk_01")
            } else {
                joaat("A_M_M_ValTownfolk_01")
            };
            self.test_native(n::REQUEST_MODEL, &[model.into(), 0])?;
            self.test_actor.request = Some((model, MAX_POLLS));
            return Ok(Status::Loading);
        }
        if let Some((model, left)) = self.test_actor.request.take() {
            self.test_actor.pending_release = Some(model);
            let result = if command == Command::Remove {
                Ok(Status::Empty)
            } else {
                match self.test_native(n::HAS_MODEL_LOADED, &[model.into()]) {
                    Ok(value) if value[0] as u32 == 1 => self.create_test_actor(model),
                    Ok(_) if left > 1 => {
                        self.test_actor.request = Some((model, left - 1));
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
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

    static ALIVE: AtomicBool = AtomicBool::new(false);
    static LOADED: AtomicBool = AtomicBool::new(false);
    static DELETE_OK: AtomicBool = AtomicBool::new(false);
    static PLAYER: AtomicU32 = AtomicU32::new(42);
    static MODEL: AtomicU32 = AtomicU32::new(0);
    static RELEASES: AtomicU32 = AtomicU32::new(0);
    static DELETES: AtomicU32 = AtomicU32::new(0);
    static STANDS: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" fn yes(c: *mut Ctx) {
        (*c).set_result_bool(true);
    }
    unsafe extern "C" fn zero(c: *mut Ctx) {
        (*c).set_result_u64(0);
    }
    unsafe extern "C" fn player(c: *mut Ctx) {
        (*c).set_result_u64(PLAYER.load(Relaxed).into());
    }
    unsafe extern "C" fn exists(c: *mut Ctx) {
        let id = (*c).arg_u64(0);
        (*c).set_result_bool(id == Some(42) || ALIVE.load(Relaxed));
    }
    unsafe extern "C" fn coords(c: *mut Ctx) {
        (*c).set_result_vec3([10.0, 10.0, 2.0]);
    }
    unsafe extern "C" fn ground(c: *mut Ctx) {
        let ptr = (*c).arg_u64(4).unwrap() as *mut ScrVector3;
        *ptr = ScrVector3::from_array([10.0, 11.8, 1.0]);
        (*c).set_result_bool(true);
    }
    unsafe extern "C" fn loaded(c: *mut Ctx) {
        (*c).set_result_bool(LOADED.load(Relaxed));
    }
    unsafe extern "C" fn release(_: *mut Ctx) {
        RELEASES.fetch_add(1, Relaxed);
    }
    unsafe extern "C" fn stand(_: *mut Ctx) {
        STANDS.fetch_add(1, Relaxed);
    }
    unsafe extern "C" fn model(c: *mut Ctx) {
        (*c).set_result_u64(MODEL.load(Relaxed).into());
    }
    unsafe extern "C" fn create(c: *mut Ctx) {
        if (*c).arg_u64(5) == Some(0) && (*c).arg_count == 9 {
            MODEL.store((*c).arg_u64(0).unwrap() as u32, Relaxed);
            ALIVE.store(true, Relaxed);
            (*c).set_result_u64(88);
        }
    }
    unsafe extern "C" fn delete(c: *mut Ctx) {
        DELETES.fetch_add(1, Relaxed);
        let ptr = (*c).arg_u64(0).unwrap() as *mut i32;
        if *ptr == 88 && DELETE_OK.load(Relaxed) {
            ALIVE.store(false, Relaxed);
        }
        *ptr = 0; // Clearing the passed slot alone is not evidence of deletion.
    }

    #[test]
    fn test_actor_owns_only_its_creation_and_checks_delete_readback() {
        static GATE: SafetyGate = SafetyGate::new(1);
        let mut table = LiveNativeHandlerTable::new();
        for &hash in REQUIRED {
            let handler: unsafe extern "C" fn(*mut Ctx) = match hash {
                n::PLAYER_PED_ID => player,
                n::DOES_ENTITY_EXIST => exists,
                n::GET_ENTITY_MODEL => model,
                n::IS_PED_A_PLAYER | n::GET_ENTITY_HEADING => zero,
                n::GET_ENTITY_COORDS => coords,
                n::GET_SAFE_COORD_FOR_PED => ground,
                n::CREATE_PED => create,
                n::DELETE_PED => delete,
                n::HAS_MODEL_LOADED => loaded,
                n::SET_MODEL_AS_NO_LONGER_NEEDED => release,
                n::TASK_STAND_STILL => stand,
                _ => yes,
            };
            table.register(hash, handler);
        }
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        ops.test_owner = Some((88, 0x10000));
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
}
