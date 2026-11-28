# Backlot

**Backlot** (`backlot-*`) is a content-agnostic, single-player-only scene orchestration, procedural Two-Bone IK alignment, and ambient NPC simulation framework targeting Grand Theft Auto VI (RAGE 9 on Windows `x86_64`), with full headless development and simulation tooling on macOS (`arm64`) and Windows.

## Workspace Architecture

| Crate / Path | Role |
| :--- | :--- |
| `crates/backlot-bridge` | Engine-agnostic POD contracts, generational `EntityHandle`, 5 mm quantized `SkeletonMetrics`, triple-buffered `WorldSnapshot`, wait-free dual-channel SPSC `CommandQueue`, `GameBridge`, and opt-in `MockBridge` (`mock` feature). |
| `crates/backlot-stage` | `manifest.toml` parser (`schema_version = 1`), semantic/SemVer/IK linter, generational `ManifestSnapshot` + `AnimStreamLedger`, synchronous N-actor `SceneRunner` (2-stage approach + capture radius), Two-Bone IK solver, and persistent `AlignmentNudgeStore`. |
| `crates/backlot-cast` | Off-thread `1Hz` ambient NPC sim (`ActorSim` + `CastReadView`), deterministic SplitMix64 `PersonalityTraits`, custom meters, timed tags, pairwise `RelationshipMemory`, bounded LRU `ProfileRegistry`, and atomic checksummed JSON sidecars. |
| `crates/backlot-sdk` | Versioned C-ABI v0.1 (`include/plugin_sdk.h`), cross-platform dynamic plugin loader, priority `HookDispatcher` with panic circuit breaker, and hardened Lua 5.4 (`mlua`) sandbox. |
| `crates/backlot-scan` | Offline IDA wildcard `AobPattern` scanner (`scan_unique` refuses ambiguity), `SignatureChain` fallbacks, checked `resolve_rel32`, PE32+ header parser, and `OffsetCache`. |
| `crates/backlot-native` | Windows-gated (`#[cfg(target_os = "windows")]`) RAGE 9 signature table & future live game bridge. |
| `crates/backlot-asi` | Production `cdylib` composition root (`panic = "unwind"`), `RuntimeHost<B: GameBridge>` with off-thread `CastWorker`, zero-alloc `CrashRingBuffer`, and fail-closed SP/anti-cheat safety gate. |
| `crates/backlot-cli` | Dual-format (`human \| json`) CLI (`lint`, `ik-probe`, `sim`, `diff`, `inspect-save`, `abi-check`, `conformance`, `smoke-mock`) and browser **Backlot Live Studio** (`studio`). |
| `tools/blender/backlot_export.py` | Dual-mode Blender 4.x / 5.x add-on & standalone CLI exporting `manifest.toml` + `rig_export_report.json`. |
| `schemas/` & `templates/` | JSON Schema Draft 2020-12 (`manifest.schema.json`), sample 5-scene pack, and Rust/C++/C#/Lua plugin templates. |

## Quickstart

```bash
# Run full workspace unit tests & strict clippy
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

# Verify production .asi cdylib compiles without MockBridge
cargo build --release -p backlot-asi

# Launch Backlot Live Studio (http://127.0.0.1:7878)
cargo run -p backlot-cli -- studio --pack templates/sample-anim-pack/manifest.toml

# Verify Blender exporter -> backlot-cli lint pipeline
python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-blender-demo --lint

# Verify Lua & native C-ABI plugin conformance
cargo run -p backlot-cli -- conformance templates/sample-plugin-lua/plugin.lua --format json
clang++ -std=c++17 -shared -fPIC -I include templates/sample-plugin-cpp/plugin.cpp -o /tmp/sample_cpp_plugin.dylib
cargo run -p backlot-cli -- conformance /tmp/sample_cpp_plugin.dylib --format json
```

## License

Dual-licensed under `MIT OR Apache-2.0`.
