//! An explicit local-player bookmark, shared across saves. Never auto-applied.
use super::*;
use std::io::Write;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};

const FILE: &str = "player-fit-v1.json";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    model: u64,
    identity: String,
}

#[derive(Debug, Clone)]
struct Bookmark {
    model: u64,
    identity: Arc<str>,
}

#[derive(Debug)]
struct Store {
    root: std::path::PathBuf,
    completed: AtomicU8,
}

#[derive(Debug)]
pub(crate) enum Save {
    Favorite(FavoriteWrite),
    Clothing(Arc<StructuredFileLogger>, &'static str, &'static str),
}

impl Save {
    pub(crate) fn run(self) {
        match self {
            Self::Favorite(write) => write.run(),
            Self::Clothing(logger, actor, result) => {
                let _ = logger.log("INFO", "fitting_clothes", &format!("{actor}: {result}"));
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct FavoriteWrite {
    store: Arc<Store>,
    bookmark: Bookmark,
}

impl FavoriteWrite {
    fn run(self) {
        let success = self.write().is_ok();
        self.store
            .completed
            .store(if success { 1 } else { 2 }, Ordering::Release);
    }
    fn write(&self) -> std::io::Result<()> {
        let root = &self.store.root;
        if !catalog::metadata(root).is_some_and(|m| m.is_dir()) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let path = root.join(FILE);
        let tmp = root.join(format!("{FILE}.{}.tmp", std::process::id()));
        let mut file = std::fs::File::create_new(&tmp)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec(&Record {
                model: self.bookmark.model,
                identity: self.bookmark.identity.to_string(),
            })?)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(tmp);
        }
        result
    }
}

#[derive(Default, Debug)]
pub(super) struct Favorites {
    store: Option<Arc<Store>>,
    pending: Option<Bookmark>,
    saved: Option<Bookmark>,
    failed: bool,
}

impl Favorites {
    pub(super) fn load(root: &Path) -> Self {
        if !catalog::metadata(root).is_some_and(|m| m.is_dir()) {
            return Self::default();
        }
        let saved = package::read(&root.join(FILE), 512, &mut 512)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Record>(&bytes).ok())
            .filter(|b| b.model != 0 && package::valid_digest(&b.identity))
            .map(|b| Bookmark {
                model: b.model,
                identity: b.identity.into(),
            });
        Self {
            saved,
            store: Some(Arc::new(Store {
                root: root.into(),
                completed: AtomicU8::new(0),
            })),
            ..Self::default()
        }
    }
    pub(super) fn poll(&mut self) {
        if self.pending.is_none() {
            return;
        }
        match self
            .store
            .as_ref()
            .unwrap()
            .completed
            .swap(0, Ordering::AcqRel)
        {
            1 => {
                self.saved = self.pending.take();
                self.failed = false;
            }
            2 => {
                self.pending = None;
                self.failed = true;
            }
            _ => {}
        }
    }
    pub(super) fn status(&self) -> &'static str {
        if self.pending.is_some() {
            "Requested"
        } else if self.failed {
            "Failed - retry"
        } else {
            "All saves"
        }
    }
    pub(super) fn label(&self) -> String {
        self.saved.as_ref().map_or_else(
            || "None".into(),
            |b| format!("Model {:X} / #{}", b.model, &b.identity[..12]),
        )
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    fn bookmark_player(&self) -> Result<Target, &'static str> {
        let a = self
            .fit_actor(0)
            .filter(|a| a.flags.contains(ActorStateFlags::IS_PLAYER))
            .ok_or("Player unavailable")?;
        let t = self.fit_target(a);
        t.binding.ok_or("Player identity unavailable")?;
        Ok(t)
    }
    pub(super) fn save_player_fit(&mut self) -> Result<(), &'static str> {
        let player = self.bookmark_player()?;
        let fit = self.bodies.fits[0]
            .filter(|f| f.target == player && f.state == FitState::Active)
            .ok_or("Apply a package to the player first")?;
        let package = self.bodies.presets[fit.choice]
            .package
            .as_ref()
            .ok_or("Only verified packages can be saved")?;
        let fav = &mut self.bodies.favorite;
        if fav.pending.is_some() {
            return Err("Save in progress");
        }
        let store = fav.store.clone().ok_or("User directory unavailable")?;
        let bookmark = Bookmark {
            model: player.model,
            identity: package.identity.clone(),
        };
        let mut ctrl = self
            .worker_shared
            .control
            .try_lock()
            .map_err(|_| "Busy - retry save")?;
        if ctrl.pending_requests.len() == ctrl.pending_requests.capacity() {
            return Err("Busy - retry save");
        }
        ctrl.pending_requests
            .push_back(WorkerRequest::SaveFit(Save::Favorite(FavoriteWrite {
                store,
                bookmark: bookmark.clone(),
            })));
        fav.pending = Some(bookmark);
        self.worker_shared.wake.notify_all();
        Ok(())
    }
    pub(super) fn recall_player_fit(&mut self) -> Result<(), &'static str> {
        let player = self.bookmark_player()?;
        let fav = &self.bodies.favorite;
        if fav.pending.is_some() || fav.failed {
            return Err("Save incomplete");
        }
        let saved = fav.saved.as_ref().ok_or("No saved player fit")?;
        if player.model != saved.model {
            return Err("Saved player model differs");
        }
        let choice = self
            .bodies
            .presets
            .iter()
            .position(|p| {
                p.package
                    .as_ref()
                    .is_some_and(|pkg| pkg.identity == saved.identity)
            })
            .ok_or("Saved package changed or missing")?;
        let old = self.bodies.choice;
        self.bodies.choice = choice;
        let result = self.apply_fit(0);
        self.bodies.choice = old;
        result
    }
}
