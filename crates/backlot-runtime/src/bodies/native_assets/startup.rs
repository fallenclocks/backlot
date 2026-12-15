//! Private, additive startup experiment. These XML fields describe a candidate
//! loader format. Neither files on disk nor a streamed texture prove a drawable
//! was registered. No loader is installed or called by this module.
use super::*;
use std::{fmt::Write as _, fs, io::Write as _};

const INSTALL: &str = "install.xml";
const MANIFEST: &str = "manifest_backlot.ymf";
const METAPED: &str = "assets_backlot.ymt";
type Files = BTreeMap<String, Arc<[u8]>>;

#[derive(Default)]
struct Metadata {
    // Drawables and albedos, first male then female.
    groups: [[String; 2]; 2],
    owners: String,
    streams: String,
}

impl Metadata {
    fn pair(&mut self, stem: &str, female: bool) {
        for (side, category) in [("u", "bodies_upper"), ("l", "bodies_lower")] {
            let drawable = format!("{stem}_{side}");
            let diffuse = format!("{drawable}_ab");
            for (i, guid) in [&drawable, &diffuse].into_iter().enumerate() {
                let dst = &mut self.groups[i][usize::from(female)];
                write!(dst, r#"<Item><slodMask value="0"/><slodMask1 value="0"/><slodMask2 value="0"/><guid>{guid}</guid>"#).unwrap();
                if i == 0 {
                    write!(
                        dst,
                        "<propertyTags><Item>{category}</Item></propertyTags><matchTags>"
                    )
                    .unwrap();
                } else {
                    write!(dst, "<propertyTags/><matchTags><Item>{diffuse}</Item>").unwrap();
                }
                writeln!(dst, r#"<Item>{drawable}</Item></matchTags><restrictions/><expressions/><expressionSet/><lodThresh0 value="0.00000000"/><lodThresh1 value="0.00000000"/><slodColor value="0xFFFFFFFF"/><slodLayer value="0"/><shaderId value="0"/><useTintPalette value="false"/></Item>"#).unwrap();
                // Both validated profiles have one entry and no HD companion.
                // Index 0 / absent is a candidate mapping, not a retail guarantee.
                writeln!(self.owners, r#"<Item key="{guid}"><owner>{guid}</owner><index1 value="0"/><index2 value="65535"/></Item>"#).unwrap();
            }
            writeln!(self.streams, "<StreamingFile>{drawable}.ydd</StreamingFile>\n<StreamingFile>{diffuse}.ytd</StreamingFile>").unwrap();
        }
    }

    fn finish(self, files: &mut Files) {
        // The reference parser accepts a numeric type hash as a tag. This is
        // loader-specific text, not a binary PSO and not general-purpose XML.
        let mut registry =
            String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<0x1EDEE47E>\n");
        for (i, group) in ["drawable", "albedo", "normal", "material"]
            .iter()
            .enumerate()
        {
            for (j, kind) in ["Male", "Female", "Teen", "Animal"].iter().enumerate() {
                match self
                    .groups
                    .get(i)
                    .and_then(|g| g.get(j))
                    .filter(|s| !s.is_empty())
                {
                    Some(rows) => writeln!(registry, "<{group}{kind}>\n{rows}</{group}{kind}>"),
                    None => writeln!(registry, "<{group}{kind}/>"),
                }
                .unwrap();
            }
        }
        registry.push_str("<tints/>\n</0x1EDEE47E>\n");
        let manifest = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<CPackFileMetaData>
<MapDataGroups/><HDTxdBindingArray/><imapDependencies/><imapDependencies_2/><itypDependencies_2/>
<Interiors/><UNK_MEMBER_0xE4E2A5F7/><UNK_MEMBER_0x637C584A/><txdRelationships/><UNK_MEMBER_0x7DDADF44/>
<UNK_MEMBER_0x7F091F5A>
{}</UNK_MEMBER_0x7F091F5A>
</CPackFileMetaData>
"#,
            self.owners
        );
        let install = format!(
            r#"<EasyInstall>
<Name>Backlot Bodies</Name><Author>Backlot</Author><Version>1.0.0</Version><Metadata/>
<Resources><Resource>
{}<DataFile type="LML_RPF_MANIFEST">{MANIFEST}</DataFile>
<DataFile type="METAPED_ASSETS">{METAPED}</DataFile>
</Resource></Resources>
</EasyInstall>
"#,
            self.streams
        );
        for (name, data) in [
            (METAPED, registry),
            (MANIFEST, manifest),
            (INSTALL, install),
        ] {
            files.insert(name.to_owned(), data.into_bytes().into());
        }
    }
}

fn directory(path: &Path) -> bool {
    catalog::metadata(path).is_some_and(|m| m.is_dir())
}

fn exact_names(dir: &Path, names: &std::collections::BTreeSet<String>) -> Result<(), String> {
    if !directory(dir) {
        return Err("Missing or linked catalog directory".into());
    }
    let mut remaining = names.clone();
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        if !name.to_str().is_some_and(|n| remaining.remove(n)) {
            return Err("Unexpected, ambiguous or invalid catalog entry".into());
        }
    }
    if !remaining.is_empty() {
        return Err("Incomplete catalog".into());
    }
    Ok(())
}

fn assemble(root: &Path, presets: &[Preset], assets: &Assets) -> Result<Files, String> {
    if assets.sets.is_empty() {
        return Err("No verified native body resources".into());
    }
    let mut files = Files::new();
    let mut metadata = Metadata::default();
    let mut names = std::collections::BTreeSet::new();
    for (id, resources) in &assets.sets {
        let mut matching = presets
            .iter()
            .filter_map(|p| p.package.as_ref())
            .filter(|p| p.identity == *id);
        let pkg = matching.next().ok_or("Unknown package")?;
        if matching.next().is_some() || resources.len() != 4 || !package::valid_digest(id) {
            return Err("Ambiguous or incomplete package".into());
        }
        let stem = format!("bl_{}", &id[..10]);
        names.insert(stem.clone());
        for (suffix, resource) in SUFFIXES.iter().zip(resources) {
            let name = format!("{stem}{suffix}");
            let VfsOrigin::Preloaded(data) = &resource.origin else {
                return Err("Missing preloaded resource".into());
            };
            if resource.normalized_path != format!("{PREFIX}{stem}/{name}")
                || files.insert(name, data.clone()).is_some()
            {
                return Err("Unexpected or duplicate native resource".into());
            }
        }
        metadata.pair(&stem, pkg.female);
    }
    exact_names(root, &names)?;
    metadata.finish(&mut files);
    Ok(files)
}

// Stage the same owner table and typed registry as the private export. The
// loader-specific installer is never mounted. Both metadata entries travel with
// one immutable VFS snapshot, regardless of whether any external loader exists.
pub(super) fn host_metadata(
    root: &Path,
    presets: &[Preset],
    assets: &Assets,
) -> Option<[VfsMountEntry; 2]> {
    let files = assemble(root, presets, assets).ok()?;
    Some([MANIFEST, METAPED].map(|name| VfsMountEntry {
        normalized_path: format!("{PREFIX}{name}"),
        owner_pack: "backlot.native-bodies".into(),
        priority: 0,
        order_index: usize::from(name == METAPED),
        format: None,
        origin: VfsOrigin::Preloaded(files[name].clone()),
    }))
}

fn verify(out: &Path, files: &Files) -> Result<(), String> {
    exact_names(out, &files.keys().cloned().collect())?;
    let mut budget = 65 << 20;
    for (name, expected) in files {
        let data = package::read(&out.join(name), expected.len() as u64, &mut budget)?;
        if data != expected.as_ref() {
            return Err(format!("Mismatched startup resource {name}"));
        }
    }
    Ok(())
}

fn write_new(out: &Path, files: &Files) -> Result<(), String> {
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !directory(parent) || out.file_name().is_none() {
        return Err("Choose a new directory under an existing folder".into());
    }
    fs::create_dir(out).map_err(|e| e.to_string())?;
    // Publish the entry point last. Never replace a previous kit.
    for (name, data) in files
        .iter()
        .filter(|(n, _)| n.as_str() != INSTALL)
        .chain(files.get_key_value(INSTALL))
    {
        let path = out.join(name);
        fs::File::create_new(&path)
            .and_then(|mut f| f.write_all(data))
            .map_err(|e| e.to_string())?;
    }
    verify(out, files)
}

/// Prepare Backlot's private startup input. The game directory is never a
/// destination. A second run checks the existing set without replacing it.
pub fn stage_body_startup(user: &Path, native: &Path) -> Result<usize, String> {
    stage_sets(user, native, &catalog::load(user))
}

fn stage_sets(user: &Path, native: &Path, presets: &[Preset]) -> Result<usize, String> {
    let assets = load(user, native, presets);
    let expected = assemble(native, presets, &assets)?;
    let target = user.join("native-bodies");
    let verify_copy = |dir: &Path| {
        let actual = load(user, dir, presets);
        if assemble(dir, presets, &actual)? != expected {
            return Err("Native body files differ from the verified source".to_owned());
        }
        Ok(())
    };
    match fs::symlink_metadata(&target) {
        Ok(_) => {
            verify_copy(&target)
                .map_err(|e| format!("Existing native-bodies left unchanged: {e}"))?;
            return Ok(assets.sets.len());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    // A sibling directory cannot become visible to the startup reader until
    // the complete batch, including its reports, passes a second cold load.
    let temp = user.join(format!(
        ".native-bodies-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos()
    ));
    fs::create_dir(&temp).map_err(|e| e.to_string())?;
    let mut created = Vec::new();
    let mut folders = Vec::new();
    let write = |dir: &Path, name: &str, data: &[u8], created: &mut Vec<std::path::PathBuf>| {
        let path = dir.join(name);
        let mut file = fs::File::create_new(&path).map_err(|e| e.to_string())?;
        created.push(path);
        file.write_all(data)
            .and_then(|()| file.sync_all())
            .map_err(|e| e.to_string())
    };
    let result = (|| {
        let mut budget = 64 << 20;
        for identity in assets.sets.keys() {
            let stem = format!("bl_{}", &identity[..10]);
            let dir = temp.join(&stem);
            fs::create_dir(&dir).map_err(|e| e.to_string())?;
            folders.push(dir.clone());
            let source = native.join(&stem);
            if !directory(native) || !directory(&source) {
                return Err("Native source directory changed".to_owned());
            }
            let report = package::read(&source.join("report.json"), 64 << 10, &mut budget)?;
            write(&dir, "report.json", &report, &mut created)?;
            for suffix in SUFFIXES {
                let name = format!("{stem}{suffix}");
                write(&dir, &name, &expected[&name], &mut created)?;
            }
        }
        verify_copy(&temp)?;
        if !matches!(fs::symlink_metadata(&target), Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            return Err("Destination changed while staging".to_owned());
        }
        fs::rename(&temp, &target).map_err(|e| e.to_string())?;
        Ok(assets.sets.len())
    })();
    if result.is_err() {
        for file in created {
            let _ = fs::remove_file(file);
        }
        for dir in folders {
            let _ = fs::remove_dir(dir);
        }
        let _ = fs::remove_dir(temp);
    }
    result
}

/// Build a private startup experiment in a new directory or verify an existing
/// one exactly. No loader, original model or game archive is modified.
pub fn prepare_body_startup(
    user: &Path,
    native: &Path,
    out: &Path,
    verify_only: bool,
) -> Result<usize, String> {
    let presets = catalog::load(user);
    let assets = load(user, native, &presets);
    let files = assemble(native, &presets, &assets)?;
    if verify_only {
        verify(out, &files)?
    } else {
        write_new(out, &files)?
    }
    Ok(assets.sets.len())
}

pub(in crate::bodies) fn matches_install(
    game: &Path,
    native: &Path,
    presets: &[Preset],
    assets: &Assets,
) -> bool {
    let loader = game.join("lml");
    directory(game)
        && directory(&loader)
        && assemble(native, presets, assets)
            .and_then(|files| verify(&loader.join("BacklotBodies"), &files))
            .is_ok()
}

impl<B: GameBridge> RuntimeHost<B> {
    pub(in crate::bodies) fn prepared_body_candidate(&self, choice: usize) -> Option<bool> {
        let b = &self.bodies;
        let pkg = b.presets.get(choice)?.package.as_ref()?;
        (b.startup_matched
            && !self.safe_mode_active
            && !b.test_actor.disabled
            && b.assets.mounted(&self.vfs_snapshot, &pkg.identity))
        .then_some(pkg.female)
    }
}

#[cfg(test)]
fn fixture_files(id: &str) -> Vec<VfsMountEntry> {
    let stem = format!("bl_{}", &id[..10]);
    SUFFIXES
        .iter()
        .map(|s| VfsMountEntry {
            normalized_path: format!("{PREFIX}{stem}/{stem}{s}"),
            owner_pack: "test".into(),
            priority: 0,
            order_index: 0,
            format: None,
            origin: VfsOrigin::Preloaded(Arc::from(*b"fixture")),
        })
        .collect()
}

#[cfg(test)]
pub(in crate::bodies) fn mount_fixture<B: GameBridge>(h: &mut RuntimeHost<B>, choice: usize) {
    let pkg = h.bodies.presets[choice].package.as_ref().unwrap();
    h.bodies
        .assets
        .sets
        .insert(pkg.identity.clone(), fixture_files(&pkg.identity));
    h.bodies.assets.pending_checks.push(choice);
    let mut snapshot = VfsMountSnapshot::default();
    h.bodies.assets.append(&mut snapshot).unwrap();
    h.vfs_snapshot = Arc::new(snapshot);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    #[ignore = "requires BACKLOT_RSC8_BODIES and BACKLOT_PRIVATE_SETS"]
    fn private_stage_checks_all_sets_and_leaves_existing_files_untouched() {
        use std::path::PathBuf;
        let root = PathBuf::from(std::env::var_os("BACKLOT_RSC8_BODIES").unwrap());
        let sets = PathBuf::from(std::env::var_os("BACKLOT_PRIVATE_SETS").unwrap());
        let presets = catalog::load(sets.parent().unwrap());
        let dest = std::env::temp_dir().join(format!(
            "backlot-restart-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dest).unwrap();
        let staged = dest.join("native-bodies");
        assert_eq!(stage_sets(&dest, &root, &presets), Ok(3));
        assert_eq!(stage_sets(&dest, &root, &presets), Ok(3));
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
        let dir = fs::read_dir(&staged)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let report = dir.join("report.json");
        fs::write(&report, b"preserve this").unwrap();
        assert!(stage_sets(&dest, &root, &presets).is_err());
        assert_eq!(fs::read(report).unwrap(), b"preserve this");
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
        fs::remove_dir_all(&dest).unwrap();
    }

    #[test]
    fn catalog_is_additive_exact_and_bound_to_the_whole_install() {
        let temp = std::env::temp_dir().join(format!(
            "backlot-body-catalog-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&temp).unwrap();
        let root = temp.join("native-bodies");
        let loader = temp.join("lml");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&loader).unwrap();
        let out = loader.join("BacklotBodies");
        let mut assets = Assets::default();
        let mut presets = Vec::new();
        for (n, female) in [('a', false), ('b', true)] {
            let id: Arc<str> = n.to_string().repeat(64).into();
            fs::create_dir(root.join(format!("bl_{}", &id[..10]))).unwrap();
            assets.sets.insert(id.clone(), fixture_files(&id));
            presets.push(Preset {
                package: Some(package::Package {
                    identity: id,
                    female,
                    ..Default::default()
                }),
                error: None,
                name: "Display name <&>".into(),
                scales: [1.; 3],
            });
        }
        let files = assemble(&root, &presets, &assets).unwrap();
        assert_eq!(files.len(), 11);
        presets.reverse();
        assert_eq!(assemble(&root, &presets, &assets).unwrap(), files);
        let registry = std::str::from_utf8(&files[METAPED]).unwrap();
        assert!(registry.contains("<drawableTeen/>") && registry.contains("<drawableAnimal/>"));
        assert!(!registry.contains("Display name"));
        let manifest = std::str::from_utf8(&files[MANIFEST]).unwrap();
        assert_eq!(manifest.matches("<Item key=").count(), 8);
        assert!(!manifest.contains("<ownerHd") && !registry.contains("<guidHd"));
        for name in files
            .keys()
            .filter(|n| n.ends_with(".ydd") || n.ends_with(".ytd"))
        {
            let (stem, _) = name.rsplit_once('.').unwrap();
            assert_eq!(manifest.matches(&format!(
                r#"<Item key="{stem}"><owner>{stem}</owner><index1 value="0"/><index2 value="65535"/></Item>"#
            )).count(), 1);
            assert_eq!(registry.matches(&format!("<guid>{stem}</guid>")).count(), 1);
        }
        assets.metadata = host_metadata(&root, &presets, &assets);
        let mut snap = VfsMountSnapshot::default();
        assets.append(&mut snap).unwrap();
        assert_eq!(snap.len(), 10);
        assert!(assets.metadata_mounted(&snap));
        assert!(!snap.entries.contains_key(&format!("{PREFIX}{INSTALL}")));
        let other = host_metadata(&root, &presets, &assets).unwrap();
        snap.entries
            .insert(other[0].normalized_path.clone(), other[0].clone());
        assert!(!assets.metadata_mounted(&snap));
        for (group, name) in [("Male", "bl_aaaaaaaaaa"), ("Female", "bl_bbbbbbbbbb")] {
            for kind in ["drawable", "albedo"] {
                let rows = registry
                    .split_once(&format!("<{kind}{group}>"))
                    .unwrap()
                    .1
                    .split_once(&format!("</{kind}{group}>"))
                    .unwrap()
                    .0;
                assert_eq!(rows.matches(&format!("<guid>{name}_")).count(), 2);
            }
        }
        assert!(!matches_install(&temp, &root, &presets, &assets));
        write_new(&out, &files).unwrap();
        assert!(write_new(&out, &files).is_err());
        assert!(matches_install(&temp, &root, &presets, &assets));
        for (name, data) in &files {
            let path = out.join(name);
            let mut changed = data.to_vec();
            changed[0] ^= 1;
            fs::write(&path, changed).unwrap();
            assert!(!matches_install(&temp, &root, &presets, &assets));
            fs::write(path, data).unwrap();
        }
        fs::write(out.join("extra"), b"extra").unwrap();
        assert!(verify(&out, &files).is_err());
        presets.push(presets[0].clone());
        assert!(assemble(&root, &presets, &assets).is_err());
        presets.pop();
        fs::create_dir(root.join("unverified")).unwrap();
        assert!(host_metadata(&root, &presets, &assets).is_none());
        assert!(assemble(&root, &presets, &assets).is_err());
        fs::remove_dir_all(temp).unwrap();
    }
}
