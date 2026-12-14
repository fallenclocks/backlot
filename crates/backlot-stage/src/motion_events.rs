//! Offline contact candidates in the authored pose, before scaling or IK.
//! Detection never changes the solver's constraints or the authored tracks.
use crate::{
    contact_windows::{annotated, detect, speeds, Limits, Window},
    support_alignment::{sample, validate_take, Anchor, Contact, Role},
    Bclip,
};
use backlot_bridge::{bone_name_to_id, bones::*};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Plane {
    pub role: String,
    pub bone: String,
    /// Expected height of the joint center at support, including sole/seat offset.
    pub height_m: f32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub proximity: Limits,
    pub support: Limits,
    pub max_slide_m: f32,
    pub planes: Vec<Plane>,
    /// One entry per input contact. Null selects inferred timing for that pair.
    pub intervals: Vec<Option<Vec<[u32; 2]>>>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            proximity: Limits {
                enter_m: 0.15,
                exit_m: 0.18,
                enter_speed_m_s: 0.25,
                exit_speed_m_s: 0.4,
                min_ms: 100,
            },
            support: Limits {
                enter_m: 0.025,
                exit_m: 0.045,
                enter_speed_m_s: 0.08,
                exit_speed_m_s: 0.14,
                min_ms: 100,
            },
            max_slide_m: 0.03,
            planes: vec![],
            intervals: vec![],
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Timing {
    pub a: Anchor,
    pub b: Anchor,
    pub detected: Vec<Window>,
    pub annotated: bool,
    /// Inclusive ranges for diagnostics. The complete take is always retained.
    pub intervals: Vec<[u32; 2]>,
    pub active_ticks: usize,
}

#[derive(Debug, Serialize)]
pub struct SupportWindow {
    #[serde(flatten)]
    pub window: Window,
    pub excursion_m: f32,
    pub sliding: bool,
}

#[derive(Debug, Serialize)]
pub struct SupportTrack {
    pub bone: String,
    pub height_m: f32,
    pub estimated_height: bool,
    pub windows: Vec<SupportWindow>,
}

#[derive(Debug, Serialize)]
pub struct ActorEvidence {
    pub role: String,
    pub clip_id: String,
    /// True when at least one body joint uses an average rest offset.
    pub canonical_proxy: bool,
    pub missing_feet: Vec<String>,
    pub supports: Vec<SupportTrack>,
}

#[derive(Debug, Serialize)]
pub struct Events {
    pub fps: u16,
    pub frames: u32,
    pub actors: Vec<ActorEvidence>,
    pub contacts: Vec<Timing>,
}

pub(crate) type Paths = BTreeMap<u16, Vec<Vec3>>;

fn support_track(
    bone: u16,
    path: &[Vec3],
    height_m: f32,
    estimated_height: bool,
    fps: u16,
    options: &Options,
) -> Result<SupportTrack, String> {
    let distance: Vec<_> = path.iter().map(|p| (p.z - height_m).abs()).collect();
    let windows = detect(&distance, &speeds(path, fps), fps, &options.support)?
        .into_iter()
        .map(|window| {
            let range = &path[window.first_tick as usize..=window.last_tick as usize];
            let excursion_m = range
                .iter()
                .map(|p| (p.truncate() - range[0].truncate()).length())
                .fold(0., f32::max);
            SupportWindow {
                window,
                excursion_m,
                sliding: excursion_m > options.max_slide_m,
            }
        })
        .collect();
    Ok(SupportTrack {
        bone: bone_id_to_name(bone).unwrap().into(),
        height_m,
        estimated_height,
        windows,
    })
}

fn timing(
    a: &[Vec3],
    b: &[Vec3],
    fps: u16,
    options: &Options,
    contact: &Contact,
    index: usize,
) -> Result<Timing, String> {
    let diff: Vec<_> = a.iter().zip(b).map(|(x, y)| *x - *y).collect();
    let distances: Vec<_> = diff.iter().map(|d| d.length()).collect();
    let detected = detect(&distances, &speeds(&diff, fps), fps, &options.proximity)?;
    let labels = options.intervals.get(index).and_then(Option::as_ref);
    let intervals = if let Some(v) = labels {
        annotated(a.len(), v)?;
        v.clone()
    } else {
        detected
            .iter()
            .map(|w| [w.first_tick, w.last_tick])
            .collect()
    };
    let active_ticks = intervals.iter().map(|[s, e]| (e - s + 1) as usize).sum();
    Ok(Timing {
        a: contact.a.clone(),
        b: contact.b.clone(),
        detected,
        annotated: labels.is_some(),
        intervals,
        active_ticks,
    })
}

fn supports(
    role: &Role,
    clip: &Bclip,
    paths: &Paths,
    planes: &BTreeMap<u16, f32>,
    options: &Options,
) -> Result<ActorEvidence, String> {
    let present = |bone| clip.tracks.iter().any(|t| t.bone_id == bone);
    let mut missing_feet = vec![];
    let mut heights = planes.clone();
    let mut low = vec![];
    for bone in [SKEL_L_FOOT, SKEL_R_FOOT] {
        if present(bone) {
            low.extend(paths[&bone].iter().map(|p| p.z));
        } else {
            missing_feet.push(bone_id_to_name(bone).unwrap().into());
        }
    }
    // A shared low band avoids independently declaring the elevated foot planted.
    // It is an estimate only, even if a clip never touches a real floor.
    if !low.is_empty() {
        let i = (low.len() - 1) / 20;
        let height = *low.select_nth_unstable_by(i, f32::total_cmp).1;
        for bone in [SKEL_L_FOOT, SKEL_R_FOOT] {
            if present(bone) {
                heights.entry(bone).or_insert(height);
            }
        }
    }
    let supports = heights
        .into_iter()
        .map(|(id, h)| {
            support_track(
                id,
                &paths[&id],
                h,
                !planes.contains_key(&id),
                clip.header.fps,
                options,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let canonical_proxy = paths.keys().any(|id| {
        *id != SKEL_ROOT
            && !clip
                .tracks
                .iter()
                .any(|t| t.bone_id == *id && t.translations.is_some())
    });
    Ok(ActorEvidence {
        role: role.role.clone(),
        clip_id: format!("{:016x}", clip.header.clip_id_hash),
        canonical_proxy,
        missing_feet,
        supports,
    })
}

fn endpoint(
    roles: &[Role],
    clips: &[Bclip],
    role: &str,
    bone: &str,
) -> Result<(usize, u16), String> {
    let i = roles
        .iter()
        .position(|r| r.role == role)
        .ok_or_else(|| format!("unknown role {role}"))?;
    let id = bone_name_to_id(bone)
        .filter(|&id| {
            bone_parent_id(id).is_some() && clips[i].tracks.iter().any(|t| t.bone_id == id)
        })
        .ok_or_else(|| format!("missing body joint {role}/{bone}"))?;
    Ok((i, id))
}

/// Evaluate original geometry at every key. Multiple roles must already share
/// the same clock and coordinate system. No take-specific rules are applied.
pub fn motion_events(
    roles: &[Role],
    clips: &[Bclip],
    contacts: &[Contact],
    options: &Options,
) -> Result<Events, String> {
    evaluate(roles, clips, contacts, options).map(|(events, _)| events)
}

pub(crate) fn evaluate(
    roles: &[Role],
    clips: &[Bclip],
    contacts: &[Contact],
    options: &Options,
) -> Result<(Events, Vec<Paths>), String> {
    validate_take(roles, clips)?;
    if contacts.len() > 64
        || options.planes.len() > 64
        || (!options.intervals.is_empty() && options.intervals.len() != contacts.len())
        || !options.max_slide_m.is_finite()
        || options.max_slide_m < 0.
    {
        return Err("expected up to 64 contacts and planes, matching intervals and a nonnegative slide limit".into());
    }
    let fps = clips[0].header.fps;
    let frames = clips[0].header.frame_count;
    for limits in [&options.proximity, &options.support] {
        detect(&[0.], &[0.], fps, limits)?;
    }
    let mut planes = vec![BTreeMap::new(); roles.len()];
    for p in &options.planes {
        let (i, id) = endpoint(roles, clips, &p.role, &p.bone)?;
        if !(-1000.0..=1000.).contains(&p.height_m) || planes[i].insert(id, p.height_m).is_some() {
            return Err("invalid or duplicate support plane".into());
        }
    }
    let mut pairs = BTreeSet::new();
    let mut anchors = vec![];
    for c in contacts {
        let a = endpoint(roles, clips, &c.a.role, &c.a.bone)?;
        let b = endpoint(roles, clips, &c.b.role, &c.b.bone)?;
        if a.0 == b.0
            || !(0.0001..=10000.).contains(&c.weight)
            || !pairs.insert((a.min(b), a.max(b)))
        {
            return Err("expected distinct cross-role pairs with positive weights".into());
        }
        anchors.push((a, b));
    }
    let mut paths = Vec::with_capacity(roles.len());
    let mut actors = vec![];
    for (i, clip) in clips.iter().enumerate() {
        let mut path = Paths::new();
        for tick in 0..frames {
            for (id, p) in sample(clip, tick) {
                path.entry(id)
                    .or_insert_with(|| Vec::with_capacity(frames as usize))
                    .push(p);
            }
        }
        actors.push(supports(&roles[i], clip, &path, &planes[i], options)?);
        paths.push(path);
    }
    let mut result = vec![];
    for (i, ((a, u), (b, v))) in anchors.into_iter().enumerate() {
        result.push(timing(
            &paths[a][&u],
            &paths[b][&v],
            fps,
            options,
            &contacts[i],
            i,
        )?);
    }
    Ok((
        Events {
            fps,
            frames,
            actors,
            contacts: result,
        },
        paths,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bclip::{BclipFlags, BclipHeader, BclipTrack, BCLIP_VERSION},
        support_alignment::Support,
    };
    pub(super) fn role(name: &str) -> Role {
        Role {
            role: name.into(),
            scale: 1.,
            pivot_m: [0.; 3],
            support: Support::Fixed,
            max_root_m: 0.,
            max_hand_m: 0.,
        }
    }
    pub(super) fn clip(xs: &[f32]) -> Bclip {
        let n = xs.len() as u32;
        Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::empty(),
                fps: 10,
                bone_count: 1,
                frame_count: n,
                marker_count: 0,
                reserved: 950,
                duration_ms: (n - 1) * 100,
                clip_id_hash: 7,
            },
            tracks: vec![BclipTrack {
                bone_id: SKEL_PELVIS,
                translations: Some(xs.iter().map(|&x| [x, 0., 0.]).collect()),
                rotations: None,
            }],
            root_motion: None,
            markers: vec![],
        }
    }
    pub(super) fn pair() -> Contact {
        let p = |name: &str| Anchor {
            role: name.into(),
            bone: "SKEL_Pelvis".into(),
        };
        Contact {
            a: p("a"),
            b: p("b"),
            weight: 1.,
        }
    }

    #[test]
    fn co_motion_is_relative_and_a_label_preserves_the_estimate() {
        let clips = [
            clip(&[0., 1., 2., 3., 4., 5.]),
            clip(&[1., 1.1, 2.1, 3.1, 4.1, 6.]),
        ];
        let roles = [role("a"), role("b")];
        let mut config = Options::default();
        let run = |c: &Options| motion_events(&roles, &clips, &[pair()], c).unwrap();
        assert_eq!(run(&config).contacts[0].intervals, [[2, 4]]);
        config.intervals = vec![Some(vec![[0, 1], [4, 4]])];
        let out = run(&config);
        let contact = &out.contacts[0];
        assert!(contact.annotated);
        assert_eq!(contact.active_ticks, 3);
        assert_eq!(contact.detected[0].first_tick, 2);
        assert_eq!(contact.detected[0].last_tick, 4);
        assert!(out.actors[0].canonical_proxy);
        assert_eq!(out.actors[0].missing_feet.len(), 2);
        assert!(out.actors[0].supports.is_empty());
    }

    #[test]
    fn known_seat_distinguishes_stationary_sliding_and_hovering() {
        let mut config = Options::default();
        config.planes.push(Plane {
            role: "a".into(),
            bone: "SKEL_Pelvis".into(),
            height_m: 0.95,
        });
        let support = |xs: &[f32], cfg: &Options| {
            motion_events(&[role("a")], &[clip(xs)], &[], cfg)
                .unwrap()
                .actors
                .remove(0)
                .supports
                .remove(0)
        };
        let fixed = support(&[0.; 12], &config);
        assert!(!fixed.estimated_height);
        assert!(!fixed.windows[0].sliding);
        let slow: Vec<_> = (0..12).map(|i| i as f32 * 0.005).collect();
        assert!(support(&slow, &config).windows[0].sliding);
        config.planes[0].height_m = 0.75;
        assert!(support(&slow, &config).windows.is_empty());
    }

    #[test]
    fn foot_candidates_share_a_band_and_do_not_promote_a_raised_foot() {
        let mut c = clip(&[0.; 6]);
        for (id, z) in [(SKEL_L_FOOT, 0.), (SKEL_R_FOOT, 0.2)] {
            c.tracks.push(BclipTrack {
                bone_id: id,
                translations: Some(vec![[0., 0., z]; 6]),
                rotations: None,
            });
        }
        c.header.bone_count = 3;
        let out = motion_events(&[role("a")], &[c], &[], &Options::default()).unwrap();
        let supports = &out.actors[0].supports;
        assert_eq!(supports.len(), 2);
        assert!(supports.iter().all(|s| s.estimated_height));
        assert_eq!(
            supports
                .iter()
                .find(|s| s.bone == "SKEL_L_Foot")
                .unwrap()
                .windows
                .len(),
            1
        );
        assert!(supports
            .iter()
            .find(|s| s.bone == "SKEL_R_Foot")
            .unwrap()
            .windows
            .is_empty());
    }

    #[test]
    fn invalid_evidence_never_becomes_an_empty_success() {
        let clips = [clip(&[0., 0.]), clip(&[0., 0.])];
        let roles = [role("a"), role("b")];
        let mut config = Options {
            intervals: vec![Some(vec![[0, 2]])],
            ..Options::default()
        };
        let check =
            |options: &Options| assert!(motion_events(&roles, &clips, &[pair()], options).is_err());
        check(&config);
        config.intervals.clear();
        config.planes.push(Plane {
            role: "b".into(),
            bone: "SKEL_R_Foot".into(),
            height_m: 0.,
        });
        check(&config);
        config.planes.clear();
        config.support.exit_m = -1.;
        check(&config);
        assert!(motion_events(&roles, &clips, &[pair(), pair()], &Options::default()).is_err());
        assert!(motion_events(
            &roles,
            &[clip(&[0.; 3]), clip(&[0.; 2])],
            &[],
            &Options::default()
        )
        .is_err());
    }

    #[test]
    fn strict_reach_keeps_the_full_take_even_when_all_active_samples_pass() {
        let mut a = role("a");
        a.scale = 1.1;
        a.pivot_m[2] = 0.95;
        let roles = [a, role("b")];
        let clips = [clip(&[0., 0., 1.]), clip(&[0.; 3])];
        let run = |o: &Options| {
            crate::reach_diagnostics::diagnose(&roles, &clips, &[pair()], o, 5.)
                .unwrap()
                .1
        };
        let mut options = Options::default();
        let d = run(&options);
        assert_eq!(d.active_passed, Some(true));
        assert_eq!(d.full_passed, Some(false));
        assert_eq!(d.pairs[0].full.budget_misses, 1);
        let w = d.pairs[0].full.shared_root.as_ref().unwrap();
        assert_eq!(w.ticks, [0, 2]);
        assert!((w.minimum_peak_mm - 50.).abs() < 0.001);
        assert!(d.pairs[0].active.as_ref().unwrap().shared_root.is_none());
        assert_eq!(d.pairs[0].full.peak.as_ref().unwrap().tick, 2);
        assert_eq!(d.pairs[0].active.as_ref().unwrap().samples, 2);
        options.intervals = vec![Some(vec![[0, 0], [2, 2]])];
        let labeled = run(&options);
        assert_eq!(labeled.active_passed, Some(false));
        assert_eq!(
            labeled.pairs[0]
                .active
                .as_ref()
                .unwrap()
                .shared_root
                .as_ref()
                .unwrap()
                .ticks,
            [0, 2]
        );
        assert_eq!(labeled.pairs[0].active.as_ref().unwrap().budget_misses, 1);
        assert_eq!(labeled.pairs[0].full.samples, 3);
    }

    #[test]
    fn missing_timing_and_unpaired_roles_have_no_active_verdict() {
        let roles = [role("a"), role("b")];
        let clips = [clip(&[0.; 3]), clip(&[1.; 3])];
        let (_, d) =
            crate::reach_diagnostics::diagnose(&roles, &clips, &[pair()], &Options::default(), 5.)
                .unwrap();
        assert_eq!(d.full_passed, Some(true));
        assert_eq!(d.active_passed, None);
        assert_eq!(d.active_pairs, 0);
        assert!(d.pairs[0].active.is_none());
        let (_, d) = crate::reach_diagnostics::diagnose(
            &roles[..1],
            &clips[..1],
            &[],
            &Options::default(),
            5.,
        )
        .unwrap();
        assert_eq!(d.full_passed, None);
        assert!(d.limbs.is_empty());
        assert_eq!(d.missing_chains.len(), 4);
        assert!(crate::reach_diagnostics::diagnose(
            &roles,
            &clips,
            &[pair()],
            &Options::default(),
            f32::NAN
        )
        .is_err());
    }

    #[test]
    fn scaled_straight_arm_reports_extension_limit_even_with_spare_wrist_budget() {
        let mut a = role("a");
        a.scale = 0.9;
        a.max_hand_m = 1.;
        let mut c = clip(&[0.; 3]);
        for (bone, x) in [
            (SKEL_L_UPPER_ARM, 1.),
            (SKEL_L_FOREARM, 0.25),
            (SKEL_L_HAND, 0.25),
        ] {
            c.tracks.push(BclipTrack {
                bone_id: bone,
                translations: Some(vec![[x, 0., 0.]; 3]),
                rotations: None,
            });
        }
        c.header.bone_count = 4;
        let mut contact = pair();
        contact.a.bone = "SKEL_L_Hand".into();
        let (_, r) = crate::reach_diagnostics::diagnose(
            &[a, role("b")],
            &[c, clip(&[0.; 3])],
            &[contact],
            &Options::default(),
            5.,
        )
        .unwrap();
        assert_eq!(r.limbs.len(), 1);
        assert!(r.limbs[0].least_extension_slack_mm < 0.001);
        assert_eq!(r.pairs[0].full.arm_reach_misses, 3);
        assert!(r.pairs[0].full.shared_root.is_none());
        assert_eq!(r.pairs[0].full.budget_misses, 0);
    }
}
