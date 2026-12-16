# CLAUDE.md — Backlot Engineering Quick Reference

> **Canonical Sources:** [`AGENTS.md`](AGENTS.md) holds the full engineering rules, crate tier map, North Star status table, and Blender/custom-body pipeline contract. See [`docs/src/content/docs/contributing/architecture.md`](docs/src/content/docs/contributing/architecture.md) and [`docs/src/content/docs/contributing/roadmap.md`](docs/src/content/docs/contributing/roadmap.md) for deep specs, and [`docs-internal/NORTHSTAR_AUDIT_PROMPT.md`](docs-internal/NORTHSTAR_AUDIT_PROMPT.md) for gap audits.

## Summary
**Current direction** · Follow the [animation roadmap](ANIMATION_ROADMAP.md) and [#38](https://github.com/fallenclocks/backlot/issues/38) for implementation order. Prioritize RDR2 Story Mode playback and the shared headless solver. Keep Backlot builds independent of private host code. The existing workspace describes today's integration. GTA VI and Fable are unverified targets.

Playback admission · **wired-but-unverified**. The stricter pack or scene rating applies. Mature playback requires explicit opt-in and current adult human evidence for every participant. Creatures are SFW-only. Recheck queued and running playback, reject ambiguous restricted clips and block starts during unresolved restoration. Use BACKLOT_ADMISSION_MODE=strict for public builds. Offline QA uses synthetic participants.

Paired animation · **offline-only** tools generate and edit motion with `new pair` and `key-clip`, then check poses, drift and contact gaps with `audit --expect --review`. Runtime `paired_hands` correction is **wired-but-unverified**.

[Skyrim preview in Story Mode](docs/src/content/docs/start/skyrim-preview.md) covers **offline-only** body and motion conversion and **wired-but-unverified** F4 proportion fitting and paired playback. Imported geometry stays offline.

- **16 Acyclic Crates:** Dependency tiers (`T0`–`T5`) are enforced by [`crates/backlot-cli/tests/workspace_layers.rs`](crates/backlot-cli/tests/workspace_layers.rs) (`backlot-native` and `backlot-stage` are `T2` siblings that must never depend on each other; see [`crates/README.md`](crates/README.md)).
- **Non-Negotiables:** Native-first rendering (`VS2`/`VS3`; post-Present DX12 is `DebugCutawayOnly`); vanilla compatibility with measured fidelity tiers; composable platform primitives (`Observe & Layer, Never Hijack`); zero heap allocations/blocking locks on script-fiber hot paths; fail-closed 30-probe Online/AC gate; SEH/VEH `try_read_mem`.
- **C-ABI & Docs Parity:** Keep C-ABI `v0.12` (`39` vtable functions, `27` hooks) and Lua 5.4 (`93` `host.*` APIs) synchronized across [`crates/backlot-sdk/src/lua_sandbox.rs`](crates/backlot-sdk/src/lua_sandbox.rs), [`types/backlot.lua`](types/backlot.lua), [`docs/src/content/docs/plugins/lua-api-reference.md`](docs/src/content/docs/plugins/lua-api-reference.md), [`docs/src/content/docs/plugins/lua-cookbook.md`](docs/src/content/docs/plugins/lua-cookbook.md), [`docs/src/content/docs/plugins/plugin-sdk-guide.mdx`](docs/src/content/docs/plugins/plugin-sdk-guide.mdx), [`docs/src/data/metrics.json`](docs/src/data/metrics.json), and [`docs/llms-full.txt`](docs/llms-full.txt) (`docs_parity` & `abi_parity` tests).
- **Status Labels:** Use **offline-only**, **wired-but-unverified**, or **live-verified** strictly from code and committed evidence ([`roadmap.md`](docs/src/content/docs/contributing/roadmap.md#status-labels)). Live-verified in retail `RDR2.exe` Story Mode today: `#12` `BacklotCore.dll` hot-reload (`2026-12-07`), the unattended `10/10` `live cycle` pass ([`2026-12-06-rdr2-live-cycle/`](docs-internal/evidence/2026-12-06-rdr2-live-cycle/README.md)), and **Epic `#34` Phases 0–3** native scene authority + Stage-1 1,280-bone `PRE_EXPR_IK` + `tonic_care_feed` **`10/10` Epic `#17` strict live QA gates** (`9.71 mm` mean tip-to-mouth error, `0.0°` `PH_R_Hand`, `0` SEH faults; [`2026-12-08-epic34-phase3-phase4/`](docs-internal/evidence/2026-12-08-epic34-phase3-phase4/README.md)). Most other rows remain `wired-but-unverified` or `offline-only`.

## Build & Verify (Windows PowerShell 5.1)
Always chain with `; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }`, never `&&`. Never commit `.cache/` or `docs/dist/`.

```powershell
cargo clippy --workspace --all-targets -- -D warnings; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test --profile dev-fast --workspace; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
python tools/blender/test_backlot_body_kit.py
```
