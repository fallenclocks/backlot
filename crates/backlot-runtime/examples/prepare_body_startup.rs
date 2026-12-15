//! Offline-only startup package builder. Run with the default menu feature.
#[cfg(feature = "menu")]
fn main() -> Result<(), String> {
    use std::path::PathBuf;
    const USAGE: &str="Usage: prepare_body_startup --user <user> --native <converted directory> (--out <folder> [--verify] | --stage)";
    let mut args = std::env::args_os().skip(1);
    let mut path = |flag: &str| {
        if args.next().as_deref() != Some(std::ffi::OsStr::new(flag)) {
            return Err(USAGE);
        }
        args.next()
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .ok_or(USAGE)
    };
    let user = path("--user")?;
    let native = path("--native")?;
    let out = match args.next().as_deref() {
        Some(s) if s == "--stage" && args.next().is_none() => {
            let count = backlot_runtime::stage_body_startup(&user, &native)?;
            println!("Verified {count} body sets for Backlot startup. Game registration remains unverified.");
            return Ok(());
        }
        Some(s) if s == "--out" => args
            .next()
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .ok_or(USAGE)?,
        _ => return Err(USAGE.into()),
    };
    let check = match args.next() {
        None => false,
        Some(s) if s == "--verify" && args.next().is_none() => true,
        _ => return Err(USAGE.into()),
    };
    let count = backlot_runtime::prepare_body_startup(&user, &native, &out, check)?;
    println!("Verified {count} body sets and {} resource files (offline-only). No game registration attempted.",count*4);
    Ok(())
}

#[cfg(not(feature = "menu"))]
fn main() -> Result<(), String> {
    Err("Enable the menu feature to build a body catalog".into())
}
