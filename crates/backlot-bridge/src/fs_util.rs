use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn sibling_file_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("backlot.dat")
}

/// Returns the `.bak` sibling path for `path` (`<file_name>.bak`).
pub fn backup_path_for(path: &Path) -> PathBuf {
    let file_name = sibling_file_name(path);
    path.with_file_name(format!("{file_name}.bak"))
}

/// Atomically write `bytes` to `path` via a unique PID+sequence `.tmp` sibling,
/// `sync_all()`, and `fs::rename`, cleaning up the `.tmp` file on failure.
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let file_name = sibling_file_name(path);
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = path.with_file_name(format!("{file_name}.{}.{seq}.tmp", std::process::id()));

    let res = (|| -> io::Result<()> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    res
}

/// Atomically write `bytes` to `path`, first rotating any existing `path` contents
/// atomically into `<file_name>.bak`.
pub fn write_file_atomic_with_backup(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let file_name = sibling_file_name(path);
    let pid = std::process::id();
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = path.with_file_name(format!("{file_name}.{pid}.{seq}.tmp"));
    let bak_tmp_path = path.with_file_name(format!("{file_name}.{pid}.{seq}.bak.tmp"));
    let bak_path = backup_path_for(path);

    let res = (|| -> io::Result<()> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        if path.exists() {
            if let Ok(existing) = fs::read(path) {
                let mut bak = File::create(&bak_tmp_path)?;
                bak.write_all(&existing)?;
                bak.sync_all()?;
                drop(bak);
                fs::rename(&bak_tmp_path, &bak_path)?;
            }
        }
        fs::rename(&tmp_path, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        let _ = fs::remove_file(&bak_tmp_path);
    }
    res
}
