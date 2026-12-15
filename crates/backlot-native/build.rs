fn main() {
    println!("cargo:rerun-if-changed=c_src/inspect_dx12.inl");
    println!("cargo:rerun-if-changed=c_src/seh_shim.c");
    println!("cargo:rerun-if-changed=c_src/dx12_overlay_renderer.cpp");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut build = cc::Build::new();
        build.file("c_src/seh_shim.c");
        build.compile("backlot_seh_shim");

        let mut dx12_build = cc::Build::new();
        dx12_build.cpp(true).file("c_src/dx12_overlay_renderer.cpp");
        dx12_build.compile("backlot_dx12_renderer");
    }
}
