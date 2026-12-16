//! Playback admission is evaluated against the current immutable manifest generation.
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicU64, Ordering},
};

use backlot_bridge::{
    hash_canonical_str, joaat, ActorSnapshot, EntityHandle, InternedId, WorldSnapshot,
};

use crate::{
    bclip::{normalize_clip_key, BclipLibrary},
    manifest::{ClipSpec, ContentRating, PackManifest},
    snapshot::ManifestSnapshot,
};

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

/// Runtime-only identity. Never log or serialize native ownership tokens.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Identity {
    session: u64,
    handle: EntityHandle,
    seed: u64,
    model: u64,
    owner: u64,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("handle", &self.handle)
            .finish_non_exhaustive()
    }
}

impl Identity {
    fn matches(self, actor: &ActorSnapshot) -> bool {
        self.handle == actor.handle
            && self.seed == actor.actor_seed
            && self.model == actor.archetype_hash
    }
}

/// The session owner supplies model classifications independently of pack metadata.
#[derive(Debug)]
pub struct Evidence {
    identity: Identity,
    adult_human: bool,
    creature: bool,
}

pub trait EligibilityVerifier: std::fmt::Debug + Send + Sync {
    fn verified_adult(&self, evidence: &Evidence) -> bool;
}

#[derive(Debug)]
pub struct Development;

impl EligibilityVerifier for Development {
    fn verified_adult(&self, evidence: &Evidence) -> bool {
        evidence.adult_human && !evidence.creature
    }
}

/// No authoritative participant verification is available from the live bridge.
#[derive(Debug)]
pub struct Strict;

impl EligibilityVerifier for Strict {
    fn verified_adult(&self, _: &Evidence) -> bool {
        false
    }
}

#[derive(Debug)]
pub struct Admission {
    session: u64,
    enabled: bool,
    verifier: &'static dyn EligibilityVerifier,
    adults: Vec<u64>,
    creatures: Vec<u64>,
    observed: Vec<Evidence>,
}

impl Default for Admission {
    fn default() -> Self {
        Self::development(false, vec![], vec![])
    }
}

impl Admission {
    pub fn development(enabled: bool, adults: Vec<u64>, creatures: Vec<u64>) -> Self {
        Self {
            session: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
            enabled,
            verifier: &Development,
            adults,
            creatures,
            observed: Vec::with_capacity(128),
        }
    }

    pub fn strict() -> Self {
        Self {
            verifier: &Strict,
            ..Self::default()
        }
    }

    pub fn permits_mature(&self) -> bool {
        self.enabled
            && self
                .adults
                .iter()
                .any(|m| *m != 0 && !self.creatures.contains(m))
    }

    pub fn reset_session(&mut self) {
        self.session = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        self.observed.clear();
    }

    /// Refresh only from a newly captured world. Duplicate handles are conflicting evidence.
    /// The buffer is reserved at construction. Excess actors have no proof.
    pub fn observe(&mut self, world: &WorldSnapshot, owner: impl Fn(EntityHandle) -> Option<u64>) {
        self.observed.clear();
        if !self.permits_mature() {
            return;
        }
        for actor in &world.actors {
            if self.observed.len() == self.observed.capacity() {
                break;
            }
            let handle = actor.handle;
            let model = actor.archetype_hash;
            if !handle.is_valid()
                || handle.gen == 0
                || actor.actor_seed == 0
                || model == 0
                || !self.adults.contains(&model)
                || world
                    .actors
                    .iter()
                    .filter(|a| a.handle.raw == handle.raw)
                    .count()
                    != 1
                || (actor.anatomy_key.ped_model_hash != 0
                    && actor.anatomy_key.ped_model_hash != model)
            {
                continue;
            }
            let Some(owner) = owner(handle).filter(|v| *v != 0) else {
                continue;
            };
            self.observed.push(Evidence {
                identity: Identity {
                    session: self.session,
                    handle,
                    seed: actor.actor_seed,
                    model,
                    owner,
                },
                adult_human: true,
                creature: self.creatures.contains(&model),
            });
        }
    }

    /// An entry between ticks can revoke a stale observation but cannot grant a fresh one.
    pub fn invalidate_stale(
        &mut self,
        world: &WorldSnapshot,
        owner: impl Fn(EntityHandle) -> Option<u64>,
    ) {
        self.observed.retain(|e| {
            let id = e.identity;
            let mut matches = world
                .actors
                .iter()
                .filter(|a| a.handle.raw == id.handle.raw);
            matches.next().is_some_and(|a| {
                id.matches(a)
                    && (a.anatomy_key.ped_model_hash == 0
                        || a.anatomy_key.ped_model_hash == id.model)
            }) && matches.next().is_none()
                && owner(id.handle) == Some(id.owner)
        });
    }

    /// Offline tools create an explicit cast of human mock actors with fixed incarnations.
    #[cfg(any(test, feature = "mock"))]
    pub fn offline_humans(world: &WorldSnapshot) -> Self {
        let models = world.actors.iter().map(|a| a.archetype_hash).collect();
        let mut result = Self::development(true, models, vec![]);
        result.observe(world, |actor| Some(u64::from(actor.raw)));
        result
    }

    #[cfg(test)]
    pub(crate) fn fixtures(handles: &[EntityHandle]) -> Self {
        let mut result = Self::development(true, vec![0x1000], vec![]);
        for &handle in handles {
            result.observed.push(Evidence {
                identity: Identity {
                    session: result.session,
                    handle,
                    seed: handle.raw.into(),
                    model: 0x1000,
                    owner: handle.raw.into(),
                },
                adult_human: true,
                creature: false,
            });
        }
        result
    }

    pub(crate) fn identity(&self, actor: EntityHandle) -> Option<Identity> {
        let identity = self
            .observed
            .iter()
            .find(|e| {
                e.identity.handle == actor
                    && e.identity.session == self.session
                    && self.verifier.verified_adult(e)
            })?
            .identity;
        self.observed
            .iter()
            .all(|e| e.identity.handle == actor || e.identity.owner != identity.owner)
            .then_some(identity)
    }

    fn check(
        &self,
        rating: ContentRating,
        actors: impl IntoIterator<Item = EntityHandle>,
    ) -> Result<(), &'static str> {
        if rating == ContentRating::Sfw {
            return Ok(());
        }
        if !self.permits_mature() {
            return Err("Mature playback is disabled");
        }
        let mut seen = [0_u32; 16];
        for (index, actor) in actors.into_iter().enumerate() {
            if index >= seen.len() || seen[..index].contains(&actor.raw) {
                return Err("Ambiguous or unsupported participant list");
            }
            self.identity(actor)
                .ok_or("Adult participant eligibility not established")?;
            seen[index] = actor.raw;
        }
        (seen[0] != 0).then_some(()).ok_or("Missing participants")
    }

    pub fn scene(
        &self,
        snapshot: &ManifestSnapshot,
        id: InternedId,
        actors: impl IntoIterator<Item = EntityHandle>,
    ) -> Result<(), &'static str> {
        self.check(
            snapshot
                .effective_rating(id)
                .ok_or("Unknown scene provenance")?,
            actors,
        )
    }

    pub fn clip(
        &self,
        snapshot: &ManifestSnapshot,
        library: &BclipLibrary,
        reference: &str,
        actor: EntityHandle,
    ) -> Result<(), &'static str> {
        self.check(
            snapshot.provenance.clip_rating(library, reference)?,
            [actor],
        )
    }

    pub(crate) fn pin(
        &self,
        snapshot: &ManifestSnapshot,
        id: InternedId,
        actors: impl Iterator<Item = EntityHandle>,
    ) -> Option<Cast> {
        let mut cast = Cast::default();
        if snapshot.effective_rating(id)? == ContentRating::Mature {
            for (index, actor) in actors.enumerate() {
                *cast.members.get_mut(index)? = Some(self.identity(actor)?);
            }
            cast.members[0]?;
        }
        Some(cast)
    }
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Cast {
    members: [Option<Identity>; 16],
}

impl Cast {
    pub(crate) fn valid(
        &self,
        admission: &Admission,
        snapshot: &ManifestSnapshot,
        id: InternedId,
        world: &WorldSnapshot,
    ) -> bool {
        if self.members[0].is_none() {
            return snapshot.effective_rating(id) != Some(ContentRating::Mature);
        }
        snapshot.effective_rating(id).is_some()
            && self.members.iter().flatten().all(|identity| {
                admission.identity(identity.handle) == Some(*identity)
                    && world.actors.iter().any(|actor| identity.matches(actor))
            })
    }
}

impl ManifestSnapshot {
    pub fn effective_rating(&self, id: InternedId) -> Option<ContentRating> {
        let scene = self.scenes.get(&id)?;
        let pack = self.scene_pack_ratings.get(&id)?;
        Some(
            if *pack == ContentRating::Mature
                || scene.content_rating == ContentRating::Mature
                || self.provenance.restricted_overrides.contains(&id)
            {
                ContentRating::Mature
            } else {
                ContentRating::Sfw
            },
        )
    }

    /// Bare names must identify a unique scene. Use this at both IPC boundaries.
    pub fn resolve_scene_id(&self, name: &str) -> Option<InternedId> {
        let name = name.trim();
        let hash = hash_canonical_str(name);
        if self.scenes.contains_key(&hash) {
            return Some(hash);
        }
        let mut matches = self
            .scenes
            .iter()
            .filter(|(_, scene)| scene.id.eq_ignore_ascii_case(name));
        let (&id, _) = matches.next()?;
        matches.next().is_none().then_some(id)
    }
}

#[derive(Debug, Default)]
pub(crate) struct Provenance {
    restricted_packs: BTreeSet<String>,
    restricted_overrides: BTreeSet<InternedId>,
    restricted_paths: BTreeSet<String>,
    restricted_native: BTreeSet<(u32, u32)>,
}

impl Provenance {
    pub(crate) fn compile(packs: &[PackManifest]) -> Self {
        let mut result = Self::default();
        let mut restricted = BTreeSet::new();
        for pack in packs {
            if pack.pack.content_rating == ContentRating::Mature {
                result.restricted_packs.insert(pack.pack.id.clone());
                for ov in &pack.overrides {
                    result
                        .restricted_overrides
                        .insert(hash_canonical_str(&ov.target_scene));
                }
            }
            for scene in &pack.scenes {
                if pack.pack.content_rating == ContentRating::Mature
                    || scene.content_rating == ContentRating::Mature
                {
                    restricted.insert(hash_canonical_str(&format!(
                        "{}:{}",
                        pack.pack.id, scene.id
                    )));
                }
            }
        }
        restricted.extend(&result.restricted_overrides);
        for pack in packs {
            for scene in &pack.scenes {
                let id = hash_canonical_str(&format!("{}:{}", pack.pack.id, scene.id));
                if restricted.contains(&id) {
                    for clip in scene.nodes.iter().flat_map(|n| &n.clips) {
                        result.record(&pack.pack.id, clip);
                    }
                }
            }
            for ov in &pack.overrides {
                if restricted.contains(&hash_canonical_str(&ov.target_scene)) {
                    for clip in &ov.clip_replacements {
                        result.record(&pack.pack.id, clip);
                        if let Some((owner, _)) = ov.target_scene.split_once(':') {
                            result.record(owner, clip);
                        }
                    }
                }
            }
        }
        result
    }

    fn record(&mut self, pack: &str, clip: &ClipSpec) {
        if let Some(path) = &clip.bclip_path {
            let path = normalize_clip_key(path);
            self.restricted_paths.insert(format!("{pack}:{path}"));
            // Unscoped fallback is possible when a pack-local file is missing.
            self.restricted_paths.insert(path);
        }
        if !clip.anim_dict.trim().is_empty() && !clip.anim_clip.trim().is_empty() {
            self.restricted_native
                .insert((joaat(clip.anim_dict.trim()), joaat(clip.anim_clip.trim())));
        }
    }

    pub(crate) fn restricted_key(&self, key: &str) -> bool {
        self.restricted_paths.contains(key)
            || key
                .split_once(':')
                .is_some_and(|(owner, _)| self.restricted_packs.contains(owner))
    }

    pub(crate) fn restricted_native(&self, dict: u64, clip: u64) -> bool {
        self.restricted_native.contains(&(dict as u32, clip as u32))
    }

    pub(crate) fn clip_rating(
        &self,
        library: &BclipLibrary,
        reference: &str,
    ) -> Result<ContentRating, &'static str> {
        let reference = reference.trim();
        let mut found = false;
        let mut restricted = false;
        for key in library
            .keys()
            .filter(|key| matches_reference(key, reference))
        {
            restricted |= self.restricted_key(key);
            if found && restricted {
                return Err("Ambiguous restricted clip reference");
            }
            found = true;
        }
        if !found {
            if let Some((dict, clip)) = reference
                .split_once('|')
                .or_else(|| reference.split_once(':'))
            {
                restricted = self
                    .restricted_native
                    .contains(&(joaat(dict.trim()), joaat(clip.trim())));
            }
        }
        Ok(if restricted {
            ContentRating::Mature
        } else {
            ContentRating::Sfw
        })
    }
}

/// Match all possible library resolutions, including loose files shadowing a pack stem.
/// Compare normalized bytes without constructing candidate strings on the script fiber.
fn matches_reference(key: &str, reference: &str) -> bool {
    let mut name = reference;
    while let Some(rest) = name.strip_prefix("./").or_else(|| name.strip_prefix(".\\")) {
        name = rest;
    }
    let matches = |value: &str| {
        value
            .bytes()
            .eq(name.bytes().map(|b| if b == b'\\' { b'/' } else { b }))
    };
    let path = key.split_once(':').map_or(key, |(_, path)| path);
    let file = path.rsplit('/').next().unwrap_or(path);
    [key, key.strip_prefix("clips/").unwrap_or(key), file]
        .into_iter()
        .any(|candidate| {
            matches(candidate) || candidate.strip_suffix(".bclip").is_some_and(matches)
        })
}
