# Backlot Starter Templates

Copy any template below to start a new animation pack, conditional override, menu mod, or native/Lua plugin.

| Template | Type | Purpose |
| :--- | :--- | :--- |
| `sample-anim-pack/` | `manifest.toml` Pack | Multi-actor scene graph, IK pins, bone masks, and posture transitions. |
| `sample-override-pack/` | `manifest.toml` Pack | Non-destructive `[[overrides]]` swapping clips/audio on another pack. |
| `sample-plugin-lua/` | Lua 5.4 Plugin | Event-driven `plugin.toml` + `menu.toml` + `plugin.lua` using `host.*` APIs. |
| `sample-plugin-cpp/` | C++17 Native Plugin | Native DLL using `include/backlot_sdk.hpp` + `include/plugin_sdk.h` (C-ABI `v0.12`). |
| `sample-plugin-rust/` | Rust `cdylib` Plugin | Zero-dep Rust plugin using `backlot-plugin-abi` + `src/backlot_wrapper.rs` (C-ABI `v0.12`). |
| `sample-menu-mod/` | Standalone Menu Mod | C++17 `.asi` targeting `include/backlot_menu.h` (`BacklotMenu.asi`). |

## Verification Commands (Windows PowerShell 5.1)

```powershell
# Lint & audit all pack templates across body builds, then simulate together
cargo run -p backlot-cli -- lint templates --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo run -p backlot-cli -- audit templates --matrix fast --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo run -p backlot-cli -- sim --packs-dir templates --ticks 120 --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# Verify Lua plugin conformance
cargo run -p backlot-cli -- conformance templates/sample-plugin-lua/plugin.lua --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# Build & verify Rust plugin template (Windows x64)
cargo build --manifest-path templates/sample-plugin-rust/Cargo.toml; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo run -p backlot-cli -- conformance templates/sample-plugin-rust/target/debug/sample_plugin_rust.dll --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# Build & verify C++17 plugin template (Windows x64 MSVC Developer Prompt)
cl /nologo /LD /std:c++17 /Iinclude templates\sample-plugin-cpp\plugin.cpp /Fe:sample_cpp_plugin.dll; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo run -p backlot-cli -- conformance sample_cpp_plugin.dll --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
```

On macOS/Linux (offline CI/dev testing), build `.dylib` / `.so` outputs instead (`clang++ -std=c++17 -shared -fPIC -I include templates/sample-plugin-cpp/plugin.cpp -o /tmp/sample_cpp_plugin.dylib` on macOS, or `.so` on Linux) and check `templates/sample-plugin-rust/target/debug/libsample_plugin_rust.dylib` (`.so` on Linux).
