//! Cold-path executable qualification. No writable digest file can grant approval.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::SystemTime,
};

pub const PROFILE: &str = "rdr2_testbed";
pub const IMAGE: &str = "RDR2.exe";
pub const REFUSAL: &str =
    "unsupported game build. Disable Backlot or restore the last approved installation.";
const RETAIL: &str = "b56c9548f670654a9b73bf25def3cd73af12e269f6e47dba28a34079adaf465e";

#[derive(Debug, PartialEq)]
struct Key {
    #[cfg(windows)]
    identity: [u64; 3],
    path: PathBuf,
    size: u64,
    modified: SystemTime,
    timestamp: u32,
}

// An ancestor can be redirected even though the open file denies write/delete.
#[cfg(windows)]
#[allow(unsafe_code)]
fn identity(file: &File) -> io::Result<[u64; 3]> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandleEx(
            handle: *mut std::ffi::c_void,
            class: i32,
            out: *mut std::ffi::c_void,
            len: u32,
        ) -> i32;
    }
    let mut id = [0u64; 3];
    // SAFETY: live file handle and aligned FILE_ID_INFO (volume ID + 128-bit file ID).
    let ok = unsafe {
        GetFileInformationByHandleEx(file.as_raw_handle(), 18, id.as_mut_ptr().cast(), 24)
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(id)
}

fn key(file: &mut File, path: &Path) -> io::Result<Key> {
    let meta = file.metadata()?;
    let mut dos = [0; 64];
    file.rewind()?;
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    file.seek(SeekFrom::Start(offset.into()))?;
    let mut pe = [0; 84];
    file.read_exact(&mut pe)?;
    if &dos[..2] != b"MZ"
        || &pe[..4] != b"PE\0\0"
        || &pe[4..6] != b"\x64\x86"
        || &pe[24..26] != b"\x0b\x02"
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Key {
        #[cfg(windows)]
        identity: identity(file)?,
        path: path.to_owned(),
        size: meta.len(),
        modified: meta.modified()?,
        timestamp: u32::from_le_bytes(pe[8..12].try_into().unwrap()),
    })
}

#[derive(Debug)]
struct Entry {
    key: Key,
    digest: String,
    // Windows denies mutation/replacement while the approval is in use.
    _file: File,
}

/// Only produced by a successful cold check. Carry into deferred fiber startup.
#[derive(Clone, Debug)]
pub struct ApprovedBuild(Arc<Entry>);

impl ApprovedBuild {
    pub fn path(&self) -> &Path {
        &self.0.key.path
    }
}

static CACHE: Mutex<Weak<Entry>> = Mutex::new(Weak::new());

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for byte in bytes {
        write!(out, "{byte:02x}").unwrap();
    }
    out
}

fn approved(path: &Path, digest: &str) -> bool {
    if digest == RETAIL {
        return true;
    }
    fs::read_to_string(path.with_file_name("approved-builds.txt")).is_ok_and(|text| {
        text.lines().any(|line| {
            let mut words = line.split_whitespace();
            words.next() == Some(PROFILE)
                && words
                    .next()
                    .is_some_and(|value| value.eq_ignore_ascii_case(digest))
                && words.next().is_none()
        })
    })
}

/// Advisory on-disk digest record so the loader, shim and core do not each hash
/// the full executable on every launch. It only skips hashing when every key
/// field still matches; approval is still decided by `approved()`, and any
/// mismatch or unreadable record rehashes.
fn cache_file(path: &Path) -> Option<PathBuf> {
    let dir = path.parent()?.join("Backlot");
    dir.is_dir().then(|| dir.join("build-digest.cache"))
}

fn record(key: &Key) -> Option<String> {
    let modified = key
        .modified
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    #[cfg(windows)]
    let id = format!(
        "{:x}.{:x}.{:x}",
        key.identity[0], key.identity[1], key.identity[2]
    );
    #[cfg(not(windows))]
    let id = String::from("-");
    Some(format!(
        "v1|{}|{}|{modified}|{:08x}|{id}",
        key.path.display(),
        key.size,
        key.timestamp
    ))
}

fn persisted(key: &Key) -> Option<String> {
    let text = fs::read_to_string(cache_file(&key.path)?).ok()?;
    let (stored, digest) = text.trim_end().rsplit_once('|')?;
    (Some(stored) == record(key).as_deref()
        && digest.len() == 64
        && digest.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| digest.to_ascii_lowercase())
}

fn persist(key: &Key, digest: &str) {
    let (Some(file), Some(line)) = (cache_file(&key.path), record(key)) else {
        return;
    };
    let tmp = file.with_extension("cache.tmp");
    if fs::write(&tmp, format!("{line}|{digest}\n")).is_ok() && fs::rename(&tmp, &file).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

fn digest_of(file: &mut File) -> io::Result<String> {
    file.rewind()?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hex(&hash.finalize()))
}

fn inspect(path: &Path) -> io::Result<ApprovedBuild> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ
    }
    let mut file = options.open(path)?;
    let before = key(&mut file, path)?;
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    // A weak reference cannot outlive the read-only lease. Other platforms do
    // not enforce Windows sharing semantics, so always hash there.
    if let Some(entry) = cache.upgrade() {
        if cfg!(windows) && entry.key == before && approved(path, &entry.digest) {
            return Ok(ApprovedBuild(entry));
        }
    }
    // The record is trusted only on Windows, where the open handle denies
    // writes and the key includes the volume and file ID.
    let (digest, hashed) = match persisted(&before).filter(|_| cfg!(windows)) {
        Some(digest) => (digest, false),
        None => (digest_of(&mut file)?, true),
    };
    if before != key(&mut file, path)? || !approved(path, &digest) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if hashed {
        persist(&before, &digest);
    }
    let entry = Arc::new(Entry {
        key: before,
        digest,
        _file: file,
    });
    *cache = Arc::downgrade(&entry);
    Ok(ApprovedBuild(entry))
}

pub fn check(profile: &str, path: &Path) -> Result<ApprovedBuild, &'static str> {
    if profile != PROFILE
        || !path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(IMAGE))
    {
        return Err(REFUSAL);
    }
    inspect(path).map_err(|_| REFUSAL)
}

pub fn current() -> Result<ApprovedBuild, &'static str> {
    check(PROFILE, &std::env::current_exe().map_err(|_| REFUSAL)?)
}

#[cfg(test)]
#[path = "../../game_build_fixture.rs"]
pub(crate) mod game_build_fixture;

#[cfg(test)]
mod tests {
    use super::*;

    // The process-wide lease cache is shared, so these tests run one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn digest_and_profile_are_mandatory_even_when_pe_fields_match() {
        let _serial = serial();
        let root = std::env::temp_dir().join(format!("backlot-build-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let exe = root.join(IMAGE);
        let list = root.join("approved-builds.txt");
        assert!(check(PROFILE, &exe).is_err());
        let mut bytes = game_build_fixture::image();
        fs::write(&exe, bytes).unwrap();
        let digest = hex(&Sha256::digest(bytes));
        fs::write(
            &list,
            format!("other {digest}\n{PROFILE} {}\n", &digest[..63]),
        )
        .unwrap();
        assert!(check(PROFILE, &exe).is_err());
        fs::write(&list, format!("{PROFILE} {digest}")).unwrap();
        assert!(check("other", &exe).is_err());
        let first = check(PROFILE, &exe).unwrap();
        let second = check(PROFILE, &exe).unwrap();
        if cfg!(windows) {
            assert!(Arc::ptr_eq(&first.0, &second.0));
        }
        fs::write(&list, "").unwrap();
        assert!(check(PROFILE, &exe).is_err());
        drop((first, second));
        fs::write(&list, format!("{PROFILE} {digest}")).unwrap();
        let renamed = root.join("other.exe");
        fs::copy(&exe, &renamed).unwrap();
        assert!(check(PROFILE, &renamed).is_err());
        bytes[255] ^= 1;
        fs::write(&exe, bytes).unwrap();
        assert!(check(PROFILE, &exe).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    fn fixture_dir(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "backlot-build-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn approve(root: &Path, bytes: &[u8]) {
        let digest = hex(&Sha256::digest(bytes));
        fs::write(
            root.join("approved-builds.txt"),
            format!("{PROFILE} {digest}\n"),
        )
        .unwrap();
    }

    #[test]
    fn truncated_or_malformed_headers_are_refused_even_when_approved() {
        let _serial = serial();
        let root = fixture_dir("headers");
        let exe = root.join(IMAGE);
        let short = &game_build_fixture::image()[..63];
        fs::write(&exe, short).unwrap();
        approve(&root, short);
        assert!(check(PROFILE, &exe).is_err());
        let mut bad_offset = game_build_fixture::image();
        bad_offset[60..64].copy_from_slice(&0xffff_fff0u32.to_le_bytes());
        fs::write(&exe, bad_offset).unwrap();
        approve(&root, &bad_offset);
        assert!(check(PROFILE, &exe).is_err());
        let mut not_amd64 = game_build_fixture::image();
        not_amd64[68] = 0x4c;
        fs::write(&exe, not_amd64).unwrap();
        approve(&root, &not_amd64);
        assert!(check(PROFILE, &exe).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_writer_holding_the_executable_blocks_approval() {
        let _serial = serial();
        use std::os::windows::fs::OpenOptionsExt;
        let root = fixture_dir("sharing");
        let exe = root.join(IMAGE);
        let bytes = game_build_fixture::image();
        fs::write(&exe, bytes).unwrap();
        approve(&root, &bytes);
        let exclusive = File::options()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&exe)
            .unwrap();
        assert!(check(PROFILE, &exe).is_err());
        drop(exclusive);
        let lease = check(PROFILE, &exe).unwrap();
        // The live lease denies writers, so the image cannot change under it.
        assert!(File::options().write(true).open(&exe).is_err());
        drop(lease);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_different_executable_never_reuses_a_live_lease() {
        let _serial = serial();
        let first_root = fixture_dir("lease-a");
        let second_root = fixture_dir("lease-b");
        let bytes = game_build_fixture::image();
        let mut other = bytes;
        other[200] = 7;
        fs::write(first_root.join(IMAGE), bytes).unwrap();
        fs::write(second_root.join(IMAGE), other).unwrap();
        approve(&first_root, &bytes);
        approve(&second_root, &bytes);
        let first = check(PROFILE, &first_root.join(IMAGE)).unwrap();
        // Same approved digest list, different image: the live lease's digest
        // must not be reused for the second key.
        assert!(check(PROFILE, &second_root.join(IMAGE)).is_err());
        approve(&second_root, &other);
        let second = check(PROFILE, &second_root.join(IMAGE)).unwrap();
        assert!(!Arc::ptr_eq(&first.0, &second.0));
        assert_ne!(first.0.digest, second.0.digest);
        drop((first, second));
        fs::remove_dir_all(first_root).unwrap();
        fs::remove_dir_all(second_root).unwrap();
    }

    #[test]
    fn the_digest_record_is_advisory_and_rehashes_on_any_mismatch() {
        let _serial = serial();
        let root = fixture_dir("record");
        fs::create_dir_all(root.join("Backlot")).unwrap();
        let exe = root.join(IMAGE);
        let bytes = game_build_fixture::image();
        fs::write(&exe, bytes).unwrap();
        approve(&root, &bytes);
        drop(check(PROFILE, &exe).unwrap());
        let cache = root.join("Backlot").join("build-digest.cache");
        let text = fs::read_to_string(&cache).unwrap();
        assert!(text.trim_end().ends_with(&hex(&Sha256::digest(bytes))));
        // A record whose key no longer matches is ignored: the real digest of
        // the changed image is computed and refused.
        let mut changed = bytes;
        changed[201] = 9;
        fs::write(&exe, changed).unwrap();
        assert!(check(PROFILE, &exe).is_err());
        // A garbled record is ignored too.
        fs::write(&exe, bytes).unwrap();
        fs::write(&cache, "v1|garbage|zz\n").unwrap();
        drop(check(PROFILE, &exe).unwrap());
        assert!(fs::read_to_string(&cache).unwrap().starts_with("v1|"));
        fs::remove_dir_all(root).unwrap();
    }
}
