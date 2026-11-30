# Backlot Starter Templates

Copy any template below to start a new animation pack, conditional override, menu mod, or native/Lua plugin.

| Template | Type | Purpose |
| :--- | :--- | :--- |
| `sample-anim-pack/` | `manifest.toml` Pack | Multi-actor scene graph, IK pins, bone masks, and posture transitions. |
| `sample-override-pack/` | `manifest.toml` Pack | Non-destructive `[[overrides]]` swapping clips/audio on another pack. |
| `sample-plugin-lua/` | Lua 5.4 Plugin | Event-driven `plugin.toml` + `menu.toml` + `plugin.lua` using `host.*` APIs. |
| `sample-plugin-cpp/` | C++17 Native Plugin | Native DLL using `include/backlot_sdk.hpp` + `include/plugin_sdk.h` (C-ABI `v0.8`). |
| `sample-plugin-rust/` | Rust `cdylib` Plugin | Zero-dep Rust plugin using `backlot-plugin-abi` + `src/backlot_wrapper.rs` (C-ABI `v0.8`). |
| `sample-plugin-csharp/` | C# .NET 8 NativeAOT | NativeAOT unmanaged C-ABI `v0.8` plugin (`SamplePlugin.csproj`). |
| `sample-menu-mod/` | Standalone Menu Mod | C++17 `.asi` targeting `include/backlot_menu.h` (`BacklotMenu.asi`). |

## Verification Commands

```bash
# Lint & audit all pack templates across body builds, then simulate together
cargo run -p backlot-cli -- lint templates --format json
cargo run -p backlot-cli -- audit templates --matrix fast --format json
cargo run -p backlot-cli -- sim --packs-dir templates --ticks 120 --format json

# Verify Lua plugin conformance
cargo run -p backlot-cli -- conformance templates/sample-plugin-lua/plugin.lua --format json

# Build & verify Rust plugin template (macOS)
cargo build --manifest-path templates/sample-plugin-rust/Cargo.toml
cargo run -p backlot-cli -- conformance templates/sample-plugin-rust/target/debug/libsample_plugin_rust.dylib --format json

# Build & verify C++17 plugin template (macOS / Windows)
clang++ -std=c++17 -shared -fPIC -I include templates/sample-plugin-cpp/plugin.cpp -o /tmp/sample_cpp_plugin.dylib
cargo run -p backlot-cli -- conformance /tmp/sample_cpp_plugin.dylib --format json
```
