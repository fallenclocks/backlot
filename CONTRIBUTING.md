# Contributing to Backlot

Backlot is an open-source (`MIT OR Apache-2.0`), **strictly single-player** modding platform. This page is the short version of the rules; [`AGENTS.md`](AGENTS.md) holds the full engineering standards and [Universal Architecture](https://backlot-docs.clocks.workers.dev/contributing/architecture/) the design.

## Ground Rules

- **Single-player only.** Nothing may weaken the fail-closed safety gate, and no change may issue a game call before the gate has confirmed a Story Mode session.
- **Clean-room.** Third-party code and tools may be read for facts about the game. Their code is never copied into this repository, and downloaded reference material is not kept in it.
- **Fix in the engine, not in one pack.** A defect that would affect any pack (a prop sunk into a hand, a limb bent wrongly) is fixed generically in the engine. Pack data is changed only when the data itself is wrong.
- **Primitives over hardcoding.** World, physics and event behaviour is exposed as composable primitives through the C-ABI and Lua, not built in for one use.

## Build and Check

Commands are for Windows PowerShell 5.1. Chain with `; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }`, never `&&`.

```powershell
cargo clippy --workspace --all-targets -- -D warnings; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test --profile dev-fast --workspace; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
python tools/blender/test_backlot_body_kit.py
```

Run the Python test when you touch the body kit, `.bmesh` files or Blender scripts. CI also builds rustdoc with warnings as errors.

## Things the Tests Enforce

- **Crate layering.** A crate may depend only on crates in a strictly lower tier, and `backlot-native` and `backlot-stage` never depend on each other (`workspace_layers`).
- **Lua API parity.** A `host.*` addition must appear in [`crates/backlot-sdk/src/lua_sandbox.rs`](crates/backlot-sdk/src/lua_sandbox.rs), [`types/backlot.lua`](types/backlot.lua), [`docs/src/content/docs/plugins/lua-api-reference.md`](docs/src/content/docs/plugins/lua-api-reference.md) and [`docs/llms-full.txt`](docs/llms-full.txt) (`docs_parity`).
- **Schema parity.** The JSON schemas under `schemas/` must match the serde structs, and every sample under `templates/` and `showcase/` must validate (`schema_parity`).
- **C-ABI stability.** Changes are additive. Existing vtable offsets, ids and names never change (`abi_parity` and the layout tests).
- **Guarded entry points.** Every `extern` entry in `backlot-native`, `backlot-asi` and `backlot-runtime` is gated or panic-contained.

## Saying What Was Verified

Use the three status labels defined in [Roadmap — Status Labels](https://backlot-docs.clocks.workers.dev/contributing/roadmap/#status-labels): **offline-only**, **wired-but-unverified**, **live-verified**. Label from the code, and pick the weaker label when unsure.

- A changelog entry ends with what was actually done: "Offline tests only", or what was seen in a dated live session.
- A feature becomes live-verified only when dated evidence is committed and cited.
- An issue that needs in-game verification stays open until then.
- The manual in-game loop is described in the [Live QA Guide](https://backlot-docs.clocks.workers.dev/start/live-qa-guide/).

## Commits and Documentation

- Commit subjects follow `type(scope): summary`, for example `fix(native): ...` or `docs(audits): ...`.
- Update [`CHANGELOG.md`](CHANGELOG.md) under Unreleased for anything a user or pack author would notice.
- A new manifest key is documented in the [Animator Guide](https://backlot-docs.clocks.workers.dev/animators/animator-guide/) in the same change. A new page under `docs/src/content/docs/` is added to the sidebar in [`docs/astro.config.mjs`](docs/astro.config.mjs).
- Never commit anything under `.cache/` or `target/`.
