fn main() {
    println!("cargo:rerun-if-changed=c_src/seh_shim.c");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut build = cc::Build::new();
        build.file("c_src/seh_shim.c");
        build.compile("backlot_seh_shim");
    }
}
