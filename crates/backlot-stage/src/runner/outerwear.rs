//! Pair-scoped temporary coats. Requires complete wearable states and exact readback.
use super::{ActiveScene, EntityHandle, InternedId, ManifestSnapshot};

/// Menu eligibility only. The active scene must independently validate its cast.
pub fn configured(snapshot: &ManifestSnapshot, hash: InternedId) -> bool {
    use crate::manifest::ContentRating::Mature;
    snapshot.scene_pack_ratings.get(&hash) == Some(&Mature)
        && snapshot.scenes.get(&hash).is_some_and(|spec| {
            spec.shared_origin()
                && spec.content_rating == Mature
                && spec.tags.iter().any(|tag| tag == "adult")
                && spec.tags.iter().any(|tag| tag == "temporary_coats")
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Coat,
    ClosedCoat,
}

/// Snapshots are owned values, including every component, wearable state,
/// tint and layer. No body selection, shell or fit changes are permitted.
pub trait ExactOuterwear {
    type Outfit: Eq;

    /// Return None unless identity, all reads, writes and readback are supported.
    fn capture(&self, actor: EntityHandle) -> Option<(u64, Self::Outfit)>;
    /// Confirm removal is possible before either actor is touched.
    fn ready(&self, actor: EntityHandle, owner: u64, category: Category) -> bool;
    /// Both writes must revalidate the owner and generation before mutating.
    fn remove(&mut self, actor: EntityHandle, owner: u64, category: Category) -> bool;
    fn restore(&mut self, actor: EntityHandle, owner: u64, outfit: &Self::Outfit) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Unchanged,
    Active,
    Pending,
    Restored,
    Failed,
}

#[must_use = "finish on completion, cancellation and failed starts, retry while pending"]
#[derive(Debug)]
pub struct Transaction<T> {
    saved: [Option<(EntityHandle, u64, T)>; 2],
    attempts: u8,
    status: Status,
}

impl<T: Eq> Transaction<T> {
    pub fn start(
        scene: &ActiveScene,
        pair: [EntityHandle; 2],
        categories: [Option<Category>; 2],
        backend: &mut impl ExactOuterwear<Outfit = T>,
    ) -> Self {
        let mut tx = Self {
            saved: [None, None],
            attempts: 0,
            status: Status::Unchanged,
        };
        if !scene.permits_outerwear(pair) || categories == [None; 2] {
            return tx;
        }
        let [Some(first), Some(second)] = pair.map(|actor| backend.capture(actor)) else {
            return tx;
        };
        if first.0 == 0 || second.0 == 0 || first.0 == second.0 {
            return tx;
        }
        for (i, owner) in [first.0, second.0].into_iter().enumerate() {
            if categories[i].is_some_and(|category| !backend.ready(pair[i], owner, category)) {
                return tx;
            }
        }
        tx.status = Status::Active;
        for (i, (owner, outfit)) in [first, second].into_iter().enumerate() {
            let Some(category) = categories[i] else {
                continue;
            };
            // A rejected write may already have changed the actor.
            tx.saved[i] = Some((pair[i], owner, outfit));
            if !backend.remove(pair[i], owner, category) {
                tx.finish(backend);
                break;
            }
        }
        tx
    }

    pub fn status(&self) -> Status {
        self.status
    }

    /// A proven replacement must never inherit a pending restore.
    pub fn retire(&mut self, actor: EntityHandle) {
        for entry in &mut self.saved {
            if entry.as_ref().is_some_and(|(handle, _, _)| *handle == actor) {
                *entry = None;
            }
        }
    }

    pub fn unresolved(&self) -> bool {
        self.saved.iter().any(Option::is_some)
    }

    /// One explicit retry, never restart automatic retries after exhaustion.
    pub fn retry(&mut self, backend: &mut impl ExactOuterwear<Outfit = T>) -> Status {
        if self.status == Status::Failed {
            self.status = Status::Pending;
            self.attempts = 2;
        }
        self.finish(backend)
    }

    /// One pass per call. Release successful actors immediately, never replay
    /// writes on a replacement or retry indefinitely after actor loss.
    pub fn finish(&mut self, backend: &mut impl ExactOuterwear<Outfit = T>) -> Status {
        if !matches!(self.status, Status::Active | Status::Pending) {
            return self.status;
        }
        self.attempts += 1;
        for entry in self.saved.iter_mut().rev() {
            let Some((actor, owner, original)) = entry.as_ref() else {
                continue;
            };
            let Some((current, outfit)) = backend.capture(*actor) else {
                continue;
            };
            if current == *owner
                && (outfit == *original
                    || (backend.restore(*actor, *owner, original)
                        && backend
                            .capture(*actor)
                            .is_some_and(|(id, result)| id == *owner && result == *original)))
            {
                *entry = None;
            }
        }
        self.status = if self.saved.iter().all(Option::is_none) {
            Status::Restored
        } else if self.attempts >= 3 {
            Status::Failed
        } else {
            Status::Pending
        };
        self.status
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{manifest::parse_manifest_toml, runner::SceneRunner, snapshot::ManifestManager};
    use std::collections::BTreeMap;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Outfit {
        coat: Option<Category>,
        tint: u8,
        state: u32,
    }
    struct Mock {
        actors: [Option<(u64, Outfit)>; 3],
        reject_second: bool,
        failed: bool,
        dishonest: bool,
        restores: [u8; 3],
    }
    impl ExactOuterwear for Mock {
        type Outfit = Outfit;
        fn capture(&self, actor: EntityHandle) -> Option<(u64, Outfit)> {
            self.actors[actor.raw as usize - 1]
        }
        fn ready(&self, actor: EntityHandle, owner: u64, category: Category) -> bool {
            self.capture(actor).is_some_and(|(id, outfit)| id == owner && outfit.coat == Some(category))
        }
        fn remove(&mut self, actor: EntityHandle, owner: u64, category: Category) -> bool {
            let (id, outfit) = self.actors[actor.raw as usize - 1].as_mut().unwrap();
            assert_eq!(*id, owner);
            assert_eq!(outfit.coat, Some(category));
            outfit.coat = None;
            !(self.reject_second && actor.raw == 2)
        }
        fn restore(&mut self, actor: EntityHandle, owner: u64, outfit: &Outfit) -> bool {
            let i = actor.raw as usize - 1;
            self.restores[i] += 1;
            assert_eq!(self.actors[i].unwrap().0, owner);
            if i == 0 && self.failed {
                return false;
            }
            self.actors[i] = Some((owner, *outfit));
            if i == 0 && self.dishonest {
                self.actors[i].as_mut().unwrap().1.state += 1;
            }
            true
        }
    }

    #[test]
    fn paired_wardrobe_recovery() {
        use crate::manifest::ContentRating::Mature;
        let mut pack = parse_manifest_toml(super::super::tests::SHARED_PAIR).unwrap();
        pack.pack.content_rating = Mature;
        pack.scenes[0].content_rating = Mature;
        pack.scenes[0].tags.push("adult".into());
        pack.scenes[0].tags.push("temporary_coats".into());
        let mut cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut cmds);
        let mut runner = SceneRunner::new(1);
        let pair = [EntityHandle::new(1, 1), EntityHandle::new(2, 1)];
        runner.admission = crate::admission::Admission::fixtures(&pair);
        let sid = runner
            .start_scene(
                &mut manager,
                super::super::hash_canonical_str("test.origin:pair"),
                BTreeMap::from([("a".into(), pair[0]), ("b".into(), pair[1])]),
                None,
                &mut cmds,
            )
            .unwrap();
        let scene = runner.active_scene(sid).unwrap();
        let categories = [Some(Category::Coat), Some(Category::ClosedCoat)];
        let initial = [1, 2, 3].map(|i| {
            Some((
                i,
                Outfit {
                    coat: categories[(i - 1) as usize % 2],
                    tint: i as u8,
                    state: i as u32 + 70,
                },
            ))
        });
        let mut mock = Mock {
            actors: initial,
            reject_second: false,
            failed: false,
            dishonest: false,
            restores: [0; 3],
        };
        assert_eq!(
            Transaction::start(scene, pair, [None; 2], &mut mock).status(),
            Status::Unchanged
        );
        mock.actors[1] = None;
        assert_eq!(
            Transaction::start(scene, pair, categories, &mut mock).status(),
            Status::Unchanged
        );
        assert_eq!(mock.actors[0], initial[0]);
        mock.actors = initial;
        mock.reject_second = true;
        let mut tx = Transaction::start(scene, pair, categories, &mut mock);
        assert_eq!(tx.status(), Status::Restored);
        assert_eq!(tx.finish(&mut mock), Status::Restored);
        assert_eq!(mock.restores, [1, 1, 0]);
        assert_eq!(mock.actors, initial);
        mock.reject_second = false;
        let mut tx = Transaction::start(scene, pair, categories, &mut mock);
        assert_eq!(tx.status(), Status::Active);
        mock.failed = true;
        assert_eq!(tx.finish(&mut mock), Status::Pending);
        mock.failed = false;
        mock.dishonest = true;
        assert_eq!(tx.finish(&mut mock), Status::Pending);
        mock.dishonest = false;
        assert_eq!(tx.finish(&mut mock), Status::Restored);
        assert_eq!(mock.actors, initial);
        assert_eq!(mock.restores, [4, 2, 0]);
        let mut tx = Transaction::start(scene, pair, [categories[0], None], &mut mock);
        assert_eq!(mock.actors[1], initial[1]);
        mock.actors[0] = None;
        assert_eq!(tx.finish(&mut mock), Status::Pending);
        mock.actors[0] = initial[2];
        assert_eq!(tx.finish(&mut mock), Status::Pending);
        assert_eq!(tx.finish(&mut mock), Status::Failed);
        assert_eq!(tx.finish(&mut mock), Status::Failed);
        assert_eq!(mock.restores, [4, 2, 0]);
        assert_eq!(mock.actors[0], initial[2]);
    }
}
