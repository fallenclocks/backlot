//! Resolve external joint IDs once. Storage order need not be topological.
use backlot_bridge::bones::{BIPED_V1_PARENTS, SKEL_L_HAND, SKEL_PELVIS, SKEL_R_HAND};

pub(crate) struct Binding<const N: usize, const S: usize> {
    ids: [u16; N],
    pub parents: [Option<usize>; N],
    /// Pelvis through the common parent of both clavicles, inclusive.
    pub spine: [usize; S],
    pub arms: [[usize; 4]; 2],
}

impl<const N: usize, const S: usize> Binding<N, S> {
    pub const fn index(&self, id: u16) -> Option<usize> {
        let mut i = 0;
        while i < N {
            if self.ids[i] == id {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    pub const fn resolve(
        joints: [(u16, Option<u16>); N],
        pelvis: u16,
        hands: [u16; 2],
    ) -> Option<Self> {
        let mut rig = Self {
            ids: [0; N],
            parents: [None; N],
            spine: [0; S],
            arms: [[0; 4]; 2],
        };
        let mut i = 0;
        while i < N {
            rig.ids[i] = joints[i].0;
            i += 1;
        }
        i = 0;
        while i < N {
            if rig.index(rig.ids[i]).unwrap() != i {
                return None;
            }
            if let Some(parent) = joints[i].1 {
                let Some(p) = rig.index(parent) else {
                    return None;
                };
                rig.parents[i] = Some(p);
            }
            i += 1;
        }
        // Walk even the placement ancestry and unbound branches. No cycle is valid.
        i = 0;
        while i < N {
            let mut cursor = Some(i);
            let mut depth = 0;
            while let Some(idx) = cursor {
                if depth == N {
                    return None;
                }
                cursor = rig.parents[idx];
                depth += 1;
            }
            i += 1;
        }
        let mut used = [false; N];
        let mut side = 0;
        while side < 2 {
            let mut next = rig.index(hands[side]);
            let mut j = 4;
            while j > 0 {
                j -= 1;
                let Some(idx) = next else { return None };
                if used[idx] {
                    return None;
                }
                used[idx] = true;
                rig.arms[side][j] = idx;
                next = rig.parents[idx];
            }
            j = S;
            while j > 0 {
                j -= 1;
                let Some(idx) = next else { return None };
                if side == 0 {
                    if used[idx] {
                        return None;
                    }
                    used[idx] = true;
                    rig.spine[j] = idx;
                } else if rig.spine[j] != idx {
                    return None;
                }
                next = rig.parents[idx];
            }
            side += 1;
        }
        if S == 0 || rig.ids[rig.spine[0]] != pelvis {
            return None;
        }
        Some(rig)
    }

    pub const fn ids<const M: usize>(&self, indices: [usize; M]) -> [u16; M] {
        let mut out = [0; M];
        let mut i = 0;
        while i < M {
            out[i] = self.ids[indices[i]];
            i += 1;
        }
        out
    }

    pub fn parent(&self, id: u16) -> Option<u16> {
        let idx = self.index(id)?;
        // Stage's local pose starts at the pelvis, excluding the placement root.
        (idx != self.spine[0]).then_some(self.ids[self.parents[idx]?])
    }
}

pub(crate) const LEGACY: Binding<22, 5> =
    Binding::resolve(BIPED_V1_PARENTS, SKEL_PELVIS, [SKEL_L_HAND, SKEL_R_HAND])
        .expect("canonical biped must have two complete arms and a common chest");
pub(crate) const ARMS: [[u16; 4]; 2] = [LEGACY.ids(LEGACY.arms[0]), LEGACY.ids(LEGACY.arms[1])];
pub(crate) const SPINE: [u16; 5] = LEGACY.ids(LEGACY.spine);

pub(crate) fn upper_arm_name(left: bool) -> &'static str {
    backlot_bridge::bones::bone_id_to_name(ARMS[usize::from(!left)][1])
        .expect("canonical upper arm must have a name")
}
