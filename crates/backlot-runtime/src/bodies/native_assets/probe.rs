//! Read-only first-use diagnostic. Never request, apply, or release assets here.
//! A control failure makes the TXD result inconclusive. Neither result grants
//! permission to change a body or proves the MetaPed registry contains it.
use super::*;
use backlot_bridge::{body_loading::Fact, joaat, SafetyGate};

const STOCK: u32 = joaat("generic_textures");
const ABSENT: u32 = joaat("bl_control_missing_7f34f026");

pub(super) fn observe(
    gate: &SafetyGate,
    ids: [u32; 4],
    mut lookup: impl FnMut(u32) -> Option<StreamedTextureStatus>,
) -> Result<[Option<StreamedTextureStatus>; 4], &'static str> {
    if ids.contains(&STOCK) || ids.contains(&ABSENT) {
        return Err("Control ID conflict");
    }
    let mut results = [None; 4];
    for (out, key) in results.iter_mut().zip([STOCK, ABSENT, ids[1], ids[3]]) {
        if !gate.is_confirmed() {
            return Err("Story Mode required");
        }
        *out = lookup(key);
    }
    gate.is_confirmed()
        .then_some(results)
        .ok_or("Story Mode required")
}

/// Whether the two controls behaved, and whether both imported texture
/// dictionaries were found. Neither fact says anything about a drawable.
pub(super) fn facts(results: [Option<StreamedTextureStatus>; 4]) -> [Fact; 2] {
    use StreamedTextureStatus::*;
    let controls = match (results[0], results[1]) {
        (Some(Registered | Loaded), Some(Missing)) => Fact::Yes,
        (None, _) | (_, None) => Fact::Unknown,
        _ => Fact::No,
    };
    let textures = match (results[2], results[3]) {
        (Some(Registered | Loaded), Some(Registered | Loaded)) => Fact::Yes,
        (None, _) | (_, None) => Fact::Unknown,
        _ => Fact::No,
    };
    [controls, textures]
}

fn conclusion(results: [Option<StreamedTextureStatus>; 4]) -> &'static str {
    use StreamedTextureStatus::*;
    match results {
        [Some(Registered | Loaded), Some(Missing), upper, lower] => match (upper, lower) {
            (None, _) | (_, None) => "Texture lookup unavailable",
            (Some(Missing), Some(Missing)) => "Neither texture dictionary found",
            (Some(Missing), _) => "Upper texture dictionary missing",
            (_, Some(Missing)) => "Lower texture dictionary missing",
            _ => "Both dictionaries found. Mesh unverified",
        },
        _ => "Texture controls inconclusive",
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    pub(in crate::bodies) fn check_mesh_registration(&mut self, gate: &SafetyGate) -> &'static str {
        if let Err(off) = self.native_bodies_on() {
            return off;
        }
        if !gate.is_confirmed() || self.safe_mode_active || self.bodies.test_actor.disabled {
            return "Story Mode required";
        }
        if !self.native_package_available() {
            return "Select a textured mesh";
        }
        self.probe_package(self.bodies.choice, gate, "Registration check")
    }

    // Exactly one private package per confirmed tick. The queue is built at
    // cold load. No polling loop, deferred writes or dependence on menu state.
    //
    // This is also the one per-tick entry the runtime gives native bodies, so
    // the lifecycle is driven from here. It has to run on a tripped gate too.
    pub(crate) fn probe_next_startup_body(&mut self, gate: &SafetyGate) -> Option<&'static str> {
        self.drive_body_lifecycle(gate);
        if self.bodies.assets.pending_checks.is_empty()
            || self.native_bodies_on().is_err()
            || !gate.is_confirmed()
        {
            return None;
        }
        let choice = self.bodies.assets.pending_checks.pop()?;
        Some(self.probe_package(choice, gate, "Startup check"))
    }

    fn probe_package(
        &mut self,
        choice: usize,
        gate: &SafetyGate,
        label: &'static str,
    ) -> &'static str {
        let b = &self.bodies;
        let Some(pkg) = b.presets.get(choice).and_then(|p| p.package.as_ref()) else {
            return "Package unavailable";
        };
        let ids = match native_mesh::unique_ids(&pkg.identity, &b.presets) {
            Ok(ids) => ids,
            Err(reason) => return reason,
        };
        let host = if !b.assets.mounted(&self.vfs_snapshot, &pkg.identity) {
            "Host resources missing"
        } else if !b.assets.metadata_mounted(&self.vfs_snapshot) {
            "Host metadata missing"
        } else {
            "Host catalog staged"
        };
        let results = match observe(gate, ids, |id| self.bridge.streamed_texture_status(id)) {
            Ok(answers) => answers,
            Err(reason) => return reason,
        };
        let no_actor = [EntityHandle::INVALID; 2];
        self.log_body_event(Event::new(
            "native_mesh",
            "Host catalog",
            host,
            no_actor,
            "",
        ));
        for ((role, hash), result) in [
            ("Stock TXD", STOCK),
            ("Absent TXD", ABSENT),
            ("Upper TXD", ids[1]),
            ("Lower TXD", ids[3]),
        ]
        .into_iter()
        .zip(results)
        {
            let status = match result {
                Some(StreamedTextureStatus::Registered) => "Registered",
                Some(StreamedTextureStatus::Loaded) => "Loaded",
                Some(StreamedTextureStatus::Missing) => "Missing",
                None => "Unknown",
            };
            let hex = hash_hex(hash);
            self.log_body_event(Event::new(
                "native_mesh",
                role,
                status,
                no_actor,
                std::str::from_utf8(&hex).unwrap(),
            ));
        }
        let result = conclusion(results);
        let upper = hash_hex(ids[0]);
        self.log_body_event(Event::new(
            "native_mesh",
            label,
            result,
            no_actor,
            std::str::from_utf8(&upper).unwrap(),
        ));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::SessionProbe;
    use StreamedTextureStatus::*;

    #[test]
    fn control_misses_and_false_positives_never_confirm_a_dictionary() {
        let yes = Some(Registered);
        let no = Some(Missing);
        for row in [
            [no, no, yes, yes],
            [yes, yes, yes, yes],
            [None, no, no, no],
            [yes, None, no, no],
        ] {
            assert_eq!(conclusion(row), "Texture controls inconclusive");
        }
        assert_eq!(
            conclusion([yes, no, None, no]),
            "Texture lookup unavailable"
        );
        assert_eq!(
            conclusion([yes, no, no, no]),
            "Neither texture dictionary found"
        );
        assert_eq!(
            conclusion([yes, no, no, yes]),
            "Upper texture dictionary missing"
        );
        assert_eq!(
            conclusion([yes, no, yes, no]),
            "Lower texture dictionary missing"
        );
        assert_eq!(
            conclusion([Some(Loaded), no, yes, Some(Loaded)]),
            "Both dictionaries found. Mesh unverified"
        );
    }

    #[test]
    fn no_probe_before_confirmation_or_after_a_trip() {
        let keys = [1, 2, 3, 4];
        for end in 1..=4 {
            let gate = SafetyGate::new(30);
            for _ in 0..29 {
                gate.observe(SessionProbe::SinglePlayer, false);
            }
            assert!(observe(&gate, keys, |_| panic!("early read")).is_err());
            gate.observe(SessionProbe::SinglePlayer, false);
            assert!(observe(&gate, [1, STOCK, 3, 4], |_| panic!("aliased control")).is_err());
            let mut reads = Vec::new();
            assert_eq!(
                observe(&gate, keys, |id| {
                    reads.push(id);
                    if reads.len() == end {
                        gate.observe(SessionProbe::Online, false);
                    }
                    Some(Registered)
                }),
                Err("Story Mode required")
            );
            assert_eq!(reads, &[STOCK, ABSENT, 2, 4][..end]);
            assert!(observe(&gate, keys, |_| panic!("late read")).is_err());
        }
    }
}
