# Contributing to Backlot

Backlot is an open-source (`MIT OR Apache-2.0`), **strictly single-player** modding platform. This page is the short version of the rules; [`AGENTS.md`](AGENTS.md) holds the full engineering standards, [Contributor Guide & 15-Crate Map](https://backlot-docs.clocks.workers.dev/contributing/getting-started/) covers setup and crate tiers, and [Universal Architecture](https://backlot-docs.clocks.workers.dev/contributing/architecture/) covers the design.

## Ground Rules

- **Single-player only.** Nothing may weaken the fail-closed safety gate, and no change may issue a game call before the gate has confirmed a Story Mode session.
- **Clean-room.** Third-party code and tools may be read for facts about the game. Their code is never copied into this repository, and downloaded reference material is not kept in it.
- **Fix in the engine, not in one pack.** A defect that would affect any pack (a prop sunk into a hand, a limb bent wrongly) is fixed generically in the engine. Pack data is changed only when the data itself is wrong.
- **Primitives over hardcoding.** World, physics and event behaviour is exposed as composable primitives through the C-ABI and Lua, not built in for one use.

## Prerequisites, Build and Check

On **Windows**, `crates/backlot-native/build.rs` compiles `c_src/seh_shim.c` and `dx12_overlay_renderer.cpp`, so you need **Visual Studio Build Tools (Desktop development with C++) + Windows SDK** alongside [Rust (stable)](https://rustup.rs/). Python 3 is needed for Blender body-kit tests, and Node.js 20+ for `docs/`.

Windows PowerShell 5.1 commands (chain with `; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }`, never `&&`; on macOS/Linux, standard `&&` works for offline crates & docs):

```powershell
cargo clippy --workspace --all-targets -- -D warnings; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test --profile dev-fast --workspace; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$env:RUSTDOCFLAGS="-D warnings"; cargo doc --workspace --no-deps; Remove-Item Env:RUSTDOCFLAGS
python tools/blender/test_backlot_body_kit.py
Push-Location docs; $env:ASTRO_TELEMETRY_DISABLED="1"; npm.cmd run build; Pop-Location; Remove-Item Env:ASTRO_TELEMETRY_DISABLED
```

## Things the Tests Enforce

- **Crate layering (`cargo test --profile dev-fast -p backlot-cli --test workspace_layers`):** A crate may depend only on crates in a strictly lower tier, and `backlot-native` and `backlot-stage` never depend on each other.
- **Lua API parity (`cargo test --profile dev-fast -p backlot-sdk --test docs_parity`):** A `host.*` addition must appear in [`crates/backlot-sdk/src/lua_sandbox.rs`](crates/backlot-sdk/src/lua_sandbox.rs), [`types/backlot.lua`](types/backlot.lua), [`docs/src/content/docs/plugins/lua-api-reference.md`](docs/src/content/docs/plugins/lua-api-reference.md) and [`docs/llms-full.txt`](docs/llms-full.txt).
- **Schema parity (`cargo test --profile dev-fast -p backlot-cli --test schema_parity`):** JSON schemas under `schemas/` must match the serde structs and validate every sample under `templates/` and `showcase/`.
- **C-ABI stability (`cargo test --profile dev-fast -p backlot-sdk --test abi_parity`):** Changes are additive. Existing vtable offsets, ids and names never change.
- **Guarded entry points (`cargo test --profile dev-fast -p backlot-native --test hook_entry_guard_lint`):** Every `extern` entry in `backlot-native`, `backlot-asi` and `backlot-runtime` is gated or panic-contained.

## Picking an Issue

- **Offline / No RDR2 install needed:** Pure-Rust fixes in [Known Gaps](https://backlot-docs.clocks.workers.dev/contributing/roadmap/#known-gaps) (e.g., `veh_handler` allocation/panic guard, `ScriptHookRDR2` hook teardown race, capability checks on `DirectTouch`/tether calls, `#12` core split) or CLI/Blender tooling. See [`crates/README.md`](crates/README.md) for the crate map.
- **Live RDR2 Windows QA:** Follow the [Live QA Guide](https://backlot-docs.clocks.workers.dev/start/live-qa-guide/) to test `wired-but-unverified` paths and commit dated evidence.

## Saying What Was Verified

Use the three status labels defined in [Roadmap — Status Labels](https://backlot-docs.clocks.workers.dev/contributing/roadmap/#status-labels): **offline-only**, **wired-but-unverified**, **live-verified**. Label from the code, and pick the weaker label when unsure.

- A changelog entry ends with what was actually done: "Offline tests only", or what was seen in a dated live session.
- A feature becomes live-verified only when dated evidence is committed and cited.
- An issue that needs in-game verification stays open until then.

## Commits and Documentation

- Commit subjects follow `type(scope): summary`, for example `fix(native): ...` or `docs(audits): ...`.
- Update [`CHANGELOG.md`](CHANGELOG.md) under Unreleased for anything a user or pack author would notice.
- A new manifest key is documented in the [Animator Guide](https://backlot-docs.clocks.workers.dev/animators/animator-guide/) in the same change. A new page under `docs/src/content/docs/` is added to the sidebar in [`docs/astro.config.mjs`](docs/astro.config.mjs).
- Never commit anything under `.cache/` or `target/`.
