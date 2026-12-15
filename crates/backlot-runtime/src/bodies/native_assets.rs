//! Cold host-side checks cover dictionary identities and source texture bytes.
//! The native binding and game registration require independent proof.
//!
//! Native bodies are off unless `<user>/native-bodies.toml` turns them on. See
//! [`lifecycle`] for the switch and for the RDR2 route behind the game-neutral
//! loader.
pub(in crate::bodies) mod lifecycle;
mod payload;
mod probe;
pub(crate) mod startup;
use super::*;
use backlot_bridge::bridge::StreamedTextureStatus;
use backlot_vfs::{VfsError, VfsMountEntry, VfsMountSnapshot, VfsOrigin};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};

const PREFIX: &str = "backlot:/native-bodies/";
const SUFFIXES: [&str; 4] = ["_u.ydd", "_u_ab.ytd", "_l.ydd", "_l_ab.ytd"];

fn hash_hex(key: u32) -> [u8; 8] {
    std::array::from_fn(|j| b"0123456789abcdef"[((key >> (28 - j * 4)) & 15) as usize])
}

#[derive(Default)]
pub(super) struct Assets {
    sets: BTreeMap<Arc<str>, Vec<VfsMountEntry>>,
    metadata: Option<[VfsMountEntry; 2]>,
    pending_checks: Vec<usize>,
    switch: lifecycle::Switch,
    loader: backlot_bridge::body_loading::BodyLoader,
}

impl std::fmt::Debug for Assets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Native asset sets")
            .field(&self.sets.len())
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resource {
    bytes: usize,
    sha256: String,
    joaat: String,
    details: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    status: String,
    registered: bool,
    sources_sha256: Value,
    #[serde(deserialize_with = "resources")]
    resources: BTreeMap<String, Resource>,
    #[serde(rename = "geometry")]
    _geometry: serde::de::IgnoredAny,
    #[serde(rename = "limits")]
    _limits: serde::de::IgnoredAny,
}

fn resources<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, Resource>, D::Error> {
    struct Entries;
    impl<'de> serde::de::Visitor<'de> for Entries {
        type Value = BTreeMap<String, Resource>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("four unique resources")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut m: M,
        ) -> Result<Self::Value, M::Error> {
            let mut entries = BTreeMap::new();
            while let Some((k, v)) = m.next_entry()? {
                if entries.len() >= 4 || entries.insert(k, v).is_some() {
                    return Err(serde::de::Error::custom("unexpected resource"));
                }
            }
            Ok(entries)
        }
    }
    d.deserialize_map(Entries)
}

fn checked_file(
    data: &[u8],
    r: &Resource,
    index: usize,
    key: &str,
    id: u32,
    source: Option<&package::Texture>,
) -> bool {
    let flags = match index {
        0 => [162u32, 0x7000a, 2],
        2 => [162, 0x4000a, 2],
        1 | 3 => [2, 0x150, 0x60002],
        _ => return false,
    };
    if data.len() <= 16
        || data.len() != r.bytes
        || &data[..4] != b"RSC8"
        || data[4..16] != flags.map(u32::to_le_bytes).as_flattened()[..]
        || package::digest(data) != r.sha256
        || r.joaat != format!("{id:08x}")
    {
        return false;
    }
    let d = &r.details;
    let reported = if index.is_multiple_of(2) {
        let diffuse = format!("{key}_ab");
        d["name"] == format!("{key}.#dd")
            && d["key"] == id
            && d["shaders"]
                .as_array()
                .is_some_and(|s| s.len() == 2 && s.iter().all(|v| v == diffuse.as_str()))
            && d["lods"].as_array().is_some_and(|a| {
                a.len() == 3
                    && a.iter().all(|l| {
                        l["diffuse"] == diffuse
                            && l["vertices"]
                                .as_u64()
                                .is_some_and(|n| (3..=4556).contains(&n))
                            && l["indices"]
                                .as_u64()
                                .is_some_and(|n| (3..=23904).contains(&n) && n.is_multiple_of(3))
                    })
            })
    } else {
        d["name"] == key
            && d["joaat"] == r.joaat
            && d["sha256"] == r.sha256
            && d["bytes"] == r.bytes
            && matches!(d["dxgi"].as_u64(), Some(98 | 99))
            && d["system_bytes"] == 336
            && d["graphics_bytes"] == 393216
            && d["mips"].as_array().is_some_and(|m| {
                m.len() == 8
                    && m.iter().enumerate().all(|(i, v)| {
                        let n = 512usize >> i;
                        v["width"] == n && v["height"] == n && v["bytes"] == n * n
                    })
            })
    };
    reported && payload::check(&data[16..], index, key, id, d, source).is_some()
}

fn read_set(
    root: &Path,
    pkg: &package::Package,
    ids: [u32; 4],
    budget: &mut u64,
) -> Option<Vec<VfsMountEntry>> {
    let stem = format!("bl_{}", &pkg.identity[..10]);
    let dir = root.join(&stem);
    if !catalog::metadata(&dir)?.is_dir() {
        return None;
    }
    let mut count = 0;
    for file in std::fs::read_dir(&dir).ok()?.take(6) {
        let name = file.ok()?.file_name().into_string().ok()?;
        if name != "report.json" && !SUFFIXES.iter().any(|s| name == format!("{stem}{s}")) {
            return None;
        }
        count += 1;
    }
    if count != 5 {
        return None;
    }
    let bytes = package::read(&dir.join("report.json"), 64 << 10, budget).ok()?;
    let r: Report = serde_json::from_slice(&bytes).ok()?;
    if r.status != "offline-only"
        || r.registered
        || r.sources_sha256["manifest"] != pkg.identity.as_ref()
        || r.sources_sha256["mesh"] != pkg.source_hashes[0]
        || r.sources_sha256["diffuse"] != pkg.source_hashes[1]
        || pkg.source_hashes[1].is_empty()
    {
        return None;
    }
    let mut files = Vec::with_capacity(4);
    for (i, s) in SUFFIXES.iter().enumerate() {
        let name = format!("{stem}{s}");
        let record = r.resources.get(&name)?;
        let data = package::read(&dir.join(&name), 512 << 10, budget).ok()?;
        let diffuse = pkg.payload.first()?.maps[0].as_ref();
        if !checked_file(&data, record, i, &name[..name.len() - 4], ids[i], diffuse) {
            return None;
        }
        files.push(VfsMountEntry {
            normalized_path: format!("{PREFIX}{stem}/{name}"),
            owner_pack: "backlot.native-bodies".into(),
            priority: 0,
            order_index: i,
            format: None,
            origin: VfsOrigin::Preloaded(data.into()),
        });
    }
    Some(files)
}

/// The off switch is read first. While it is off nothing under `root` is opened.
pub(super) fn load(user: &Path, root: &Path, presets: &[Preset]) -> Assets {
    let switch = lifecycle::read_switch(user);
    let mut out = if switch == lifecycle::Switch::On {
        load_sets(user, root, presets)
    } else {
        Assets::default()
    };
    out.switch = switch;
    out
}

fn load_sets(user: &Path, root: &Path, presets: &[Preset]) -> Assets {
    let mut out = Assets::default();
    if ![user, root]
        .iter()
        .all(|p| catalog::metadata(p).is_some_and(|m| m.is_dir()))
    {
        return out;
    }
    let mut budget = 64 << 20;
    for pkg in presets.iter().filter_map(|p| p.package.as_ref()) {
        if out.sets.contains_key(&pkg.identity) {
            continue;
        }
        let Ok(ids) = native_mesh::unique_ids(&pkg.identity, presets) else {
            continue;
        };
        if let Some(files) = read_set(root, pkg, ids, &mut budget) {
            out.sets.insert(pkg.identity.clone(), files);
        }
    }
    out.metadata = startup::host_metadata(root, presets, &out);
    if out.metadata.is_some() {
        out.pending_checks = presets
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(i, preset)| {
                out.sets
                    .contains_key(&preset.package.as_ref()?.identity)
                    .then_some(i)
            })
            .collect();
    }
    out
}

impl Assets {
    fn append(&self, snap: &mut VfsMountSnapshot) -> Result<(), VfsError> {
        if let Some(path) = snap
            .entries
            .keys()
            .chain(snap.conflicts.iter().map(|c| &c.normalized_path))
            .find(|k| k.starts_with(PREFIX))
        {
            return Err(VfsError::InvalidPreload(path.clone()));
        }
        for file in self
            .sets
            .values()
            .flatten()
            .chain(self.metadata.iter().flatten())
        {
            snap.entries
                .insert(file.normalized_path.clone(), file.clone());
        }
        Ok(())
    }
    fn same_preload(snap: &VfsMountSnapshot, f: &VfsMountEntry) -> bool {
        matches!(
            (&f.origin, snap.entries.get(&f.normalized_path).map(|e| &e.origin)),
            (VfsOrigin::Preloaded(a), Some(VfsOrigin::Preloaded(b))) if Arc::ptr_eq(a, b)
        )
    }

    fn metadata_mounted(&self, snap: &VfsMountSnapshot) -> bool {
        self.metadata
            .as_ref()
            .is_some_and(|files| files.iter().all(|f| Self::same_preload(snap, f)))
    }

    fn mounted(&self, snap: &VfsMountSnapshot, identity: &str) -> bool {
        self.sets
            .get(identity)
            .is_some_and(|files| files.iter().all(|f| Self::same_preload(snap, f)))
    }

    fn staged_bytes(&self, identity: &str) -> u64 {
        self.sets.get(identity).into_iter().flatten().fold(0, |sum, f| {
            sum + match &f.origin {
                VfsOrigin::Preloaded(bytes) => bytes.len() as u64,
                _ => 0,
            }
        })
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    pub(crate) fn append_native_assets(&self, snap: &mut VfsMountSnapshot) -> Result<(), VfsError> {
        if self.safe_mode_active || self.bodies.test_actor.disabled {
            return Ok(());
        }
        self.bodies.assets.append(snap)
    }

    pub(super) fn log_streaming_evidence(
        &mut self,
        choice: usize,
        keys: [u32; 4],
        actor: EntityHandle,
        gate: &backlot_bridge::SafetyGate,
    ) {
        let pkg = self.bodies.presets[choice].package.as_ref().unwrap();
        let mounted = self
            .bodies
            .assets
            .mounted(&self.vfs_snapshot, &pkg.identity);
        let metadata = self.bodies.assets.metadata_mounted(&self.vfs_snapshot);
        self.log_body_event(Event::new(
            "native_mesh",
            "Owner map / registry",
            if mounted && metadata {
                "Host staged only"
            } else {
                "Host catalog incomplete"
            },
            [actor, EntityHandle::INVALID],
            "",
        ));
        for (i, key) in keys.into_iter().enumerate() {
            let status = if i.is_multiple_of(2) {
                if mounted {
                    "Host mounted"
                } else {
                    "Not installed on host"
                }
            } else {
                match gate
                    .is_confirmed()
                    .then(|| self.bridge.streamed_texture_status(key))
                    .flatten()
                {
                    Some(StreamedTextureStatus::Loaded) => "Game loaded",
                    Some(StreamedTextureStatus::Registered) => "Game registered",
                    Some(StreamedTextureStatus::Missing) if mounted => "Host mounted only",
                    Some(StreamedTextureStatus::Missing) => "Not installed",
                    None if mounted => "Host mounted, game unknown",
                    None => "Host absent, game unknown",
                }
            };
            let hex = hash_hex(key);
            self.log_body_event(Event::new(
                "native_mesh",
                [
                    "Upper drawable",
                    "Upper albedo",
                    "Lower drawable",
                    "Lower albedo",
                ][i],
                status,
                [actor, EntityHandle::INVALID],
                std::str::from_utf8(&hex).unwrap(),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_vfs::BacklotFiDevice;

    #[test]
    fn resource_rejects_truncation_wrong_digest_and_wrong_half() {
        let key = "bl_1234567890_u";
        let id = backlot_bridge::joaat(key);
        let diffuse = format!("{key}_ab");
        let data = [0x38435352u32, 162, 0x7000a, 2, 42].map(u32::to_le_bytes);
        let data = data.as_flattened();
        let lod = serde_json::json!({"vertices":3,"indices":3,"diffuse":diffuse});
        let mut record = Resource {
            bytes: data.len(),
            sha256: package::digest(data),
            joaat: format!("{id:08x}"),
            details: serde_json::json!({"name":format!("{key}.#dd"),"key":id,
                "shaders":[diffuse,diffuse],"lods":[lod,lod,lod]}),
        };
        // A rehashed envelope with a fabricated payload used to pass.
        assert!(!checked_file(data, &record, 0, key, id, None));
        assert!(!checked_file(&data[..19], &record, 0, key, id, None));
        assert!(!checked_file(data, &record, 2, key, id, None));
        record.sha256 = "0".repeat(64);
        assert!(!checked_file(data, &record, 0, key, id, None));
    }

    #[test]
    fn private_mount_is_exclusive_and_old_handles_survive_unmount() {
        let path = format!("{PREFIX}bl_test/file.ydd");
        let mut assets = Assets::default();
        assets.sets.insert(
            "case".into(),
            vec![VfsMountEntry {
                normalized_path: path.clone(),
                owner_pack: "test".into(),
                priority: 0,
                order_index: 0,
                format: None,
                origin: VfsOrigin::Preloaded(Arc::from(*b"RSC8")),
            }],
        );
        let mut snap = VfsMountSnapshot::default();
        assets.append(&mut snap).unwrap();
        assert!(assets.append(&mut snap).is_err());
        let device = BacklotFiDevice::new();
        let published = device.publish(snap, BTreeMap::new()).unwrap();
        assert!(assets.mounted(&published, "case"));
        let handle = device.open_preloaded(&path).unwrap().unwrap();
        device
            .publish(VfsMountSnapshot::default(), BTreeMap::new())
            .unwrap();
        assert!(device.open_preloaded(&path).unwrap().is_none());
        let mut bytes = [0; 4];
        assert!(device.read_exact_bulk(handle, 0, &mut bytes));
        assert_eq!(&bytes, b"RSC8");
        assert!(device.close(handle));
    }

    #[test]
    #[ignore = "requires BACKLOT_RSC8_BODIES and BACKLOT_PRIVATE_SETS"]
    fn private_native_bodies() {
        let root = std::path::PathBuf::from(std::env::var_os("BACKLOT_RSC8_BODIES").unwrap());
        let sets = std::path::PathBuf::from(std::env::var_os("BACKLOT_PRIVATE_SETS").unwrap());
        let user = sets.parent().unwrap();
        let presets = catalog::load(user);
        let assets = load_sets(user, &root, &presets);
        let mut snap = VfsMountSnapshot::default();
        assets.append(&mut snap).unwrap();
        assert_eq!(snap.len(), 14);
        assert_eq!(assets.pending_checks.len(), 3);
        assert!(assets.metadata_mounted(&snap));
        let device = BacklotFiDevice::new();
        let published = device.publish(snap, BTreeMap::new()).unwrap();
        for entry in assets.metadata.as_ref().unwrap() {
            let handle = device
                .open_preloaded(&entry.normalized_path)
                .unwrap()
                .unwrap();
            let mut data = vec![0; device.file_size(handle).unwrap()];
            assert!(device.read_exact_bulk(handle, 0, &mut data));
            let VfsOrigin::Preloaded(expected) = &entry.origin else {
                panic!()
            };
            assert_eq!(data, expected.as_ref());
            assert!(device.close(handle));
        }
        for (id, files) in &assets.sets {
            assert!(assets.mounted(&published, id));
            for file in files {
                let handle = device
                    .open_preloaded(&file.normalized_path)
                    .unwrap()
                    .unwrap();
                let mut data = vec![0; device.file_size(handle).unwrap()];
                assert!(device.read_exact_bulk(handle, 0, &mut data));
                let VfsOrigin::Preloaded(expected) = &file.origin else {
                    panic!()
                };
                assert_eq!(package::digest(&data), package::digest(expected));
                assert!(device.close(handle));
            }
        }
    }
}
