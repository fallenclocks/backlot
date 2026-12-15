# Asset consumption and actor ownership (#81, #82)

**offline-only** on 2026-12-14. The original control at `backlot:/controls/asset-consumption-v1.bin` uses the candidate prefix `RSC8` and byte `0xa2` followed by a private Backlot marker and one test byte. The [RedM Forge documentation](https://www.redm-forge.com/docs/) informs the identifier only. This fixture tests byte transport. It cannot be submitted to the game as a drawable. Legacy RSC7 estimates do not describe RDR2 pages.

On Story Mode build 1.0.1491.50 the coordinator sampled up to the first 8 MiB of each of 49 RPF files at the game root and under `x64/dlcpacks`. The 387,395,702 bytes sampled contained 277 `8FPR` signatures and zero raw `RSC8`, `8CSR`, `RSC7` or `7CSR` signatures. No keys or payload extraction were used. This establishes neither byte order nor page fields.

Native registration still needs verified resource metadata and a live device or streamer integration with bounded worker reads, safe unloading and a recorded game-side consumption event. The host device currently takes locks. Draw planning requires a unique actor pointer and a matching nonzero body buffer identity. The bridge supplies a skeleton signature, leaving the drawable identity unknown and dispatch disabled. Real replacement still requires verified per-draw ownership and body submesh identification, skin and material binding, preservation of native head and clothing draws, and teardown. Test with two same-model actors plus an unselected bystander. Debug cutaways and proportions changes cannot verify this.

## Private resource checks on 2026-12-14

The second local ZIP contains two A2 YDDs and two byte-identical single-entry YTDs. It has no YMT. The six model levels contain 8,904 vertices and 44,622 indices in total. The supplied diffuse name matches only the lower high-detail shader. Both drawables keep the vertex and index streams in the virtual segment. The [format notes](https://www.redm-forge.com/docs/) were a starting point. The parser checks the specific observed layouts.

Run `python -B tools/dev/rsc8_pair.py $env:BACKLOT_RSC8_TEMPLATE --name bl_check --out-dir $env:BACKLOT_RSC8_OUT` to build a private checker sleeve and matching dictionary. Add `--foot-set "$env:BACKLOT_PRIVATE_SETS/UBE"` and use another name to test one imported left foot. Use a new name for each set. The [texture notes](rsc8-texture.md) describe supported maps. Run `python -B -m unittest discover -s tools/dev -p "test_rsc8*.py"` with the template and set variables for private coverage.

These files retain private shader and resource metadata. Keep them outside packs, public artifacts and Git. The diagnostic uses the largest connected foot island, omitting separate nails, and one rigid translation from the reference footprint. It preserves the high-detail island's shape and UVs. The lower levels use edge collapses. The external skeleton, bind pose, secondary texture references, native materials and asset registration remain unverified. A round trip is **offline-only**. Never use these files to overwrite a stock component.

The F4 DX12 inspector is a separate read-only test of the imported meshes before native conversion. **Check outfits** records upper and lower slot IDs independently of the exact outfit restore check. Neither operation assigns a drawable to an actor.

In the private run, all 20 resource tests passed. The checker sleeve and three foot pairs produced eight files. Direct readback matched the source UVs, translated positions and packed normals of all 5,352 high-detail foot vertices and 349,520 BC7 bytes per foot texture. The host device served 1,055,659 bytes in total across eight resources, rejected reads past EOF and released all handles. No game-side request was observed.

## Upper and lower body pairs on 2026-12-14

First use remains **offline-only**. Set `BACKLOT_RSC8_TEMPLATE` to the private reference ZIP, `BACKLOT_PRIVATE_SETS` to the textured package parent and `BACKLOT_RSC8_BODIES` to an existing empty output directory. Run once per package, replacing UBE with HIMBO0-TNG and HIMBO1-TNG for the other two.

```powershell
python -B tools/dev/rsc8_body.py $env:BACKLOT_RSC8_TEMPLATE --body-set "$env:BACKLOT_PRIVATE_SETS/UBE" --out-dir $env:BACKLOT_RSC8_BODIES
python -B tools/dev/asset_trace.py $env:BACKLOT_ASSET_HARVEST --profile rdr2 --correlate
```

Each folder uses the first ten hex digits of the SHA-256 of the raw body-set.json. The host VFS served all 12 private resources. At highest detail, the upper and lower pairs together contained 4,619 vertices and 8,307 triangles for UBE, 4,861 and 9,012 for HIMBO0, and 4,809 and 8,911 for HIMBO1. Shared waist positions, UVs, packed normals and weights agreed at each matching detail level. All six diffuse dictionaries matched the 349,520 source BC7 bytes per dictionary. Reduction loses detail. Mixed detail levels, the rest pose on each skeleton and the full material set still need validation. Separate hands and feet are outside this conversion.

The original actor transaction is **wired-but-unverified**. It requires a distinct same-model actor already wearing all four IDs. Tests cover independent restoration, failed changes and handle reuse. The transaction cannot register the first pair. Host VFS reads and texture lookup results cannot prove a MetaPed binding.

Point `BACKLOT_ASSET_HARVEST` at a private Sledgehammer harvest. The December 13 recording links both texture queries to a shared reader and a drawable-store sibling. Both stores occur under the local pack manifest path. A writer for their shared reference is reachable from the DLC cache path. These are graph relationships only. The next requirement is evidence for registering and unloading a new resource and its MetaPed metadata after Story Mode confirmation, followed by a game-side read and independent actor checks. Do not assume startup paths are safe to call during play. Use repeatable `--anchor name=hex` arguments for other profiles and validate their topology independently.

Two December 11 Sledgehammer gameplay traces (375.4 and 399.9 seconds) corroborate the timing. The first movement episodes began at 85.8 and 85.5 seconds. Each trace sampled the candidate writer once at 34.4 seconds. The last manifest child samples were at 35.4 and 35.5 seconds and the last DLC parent samples at 58.9 and 59.2 seconds. The texture lookup appeared in five and two later sample windows respectively. Neither trace sampled the drawable sibling. Sampling can miss calls. Neither trace demonstrates a runtime registration API or tells us when the safety gate opened.

## Startup catalog experiment on 2026-12-14

**offline-only** for startup registration. The [beta 11 release notes](https://www.rdr2mods.com/downloads/rdr2/tools/76-lennys-mod-loader-rdr/page/16/) and the accompanying texture example describe additive data files and a custom manifest. The [MetaPed metadata overview](https://forum.cfx.re/t/ped-modification-and-metadata-overview-outfits-assets-expressions-shop-items-overlays-etc/5124046) describes type groups and matching tags. The drawable entries and single-entry dictionary mappings are hypotheses. Backlot does not install or start the reference loader. It cannot consume this startup layout by itself. A third-party loader active before the Story Mode check is outside Backlot's safety gate.

The example consumes the same verified body catalog and converted resources that the host reads. Supply a user folder containing `bodies`, a dedicated root containing the converter's digest directories, and an unused output directory under a private staging parent. Keep private output outside the game and Git.

```powershell
cargo run --offline --profile dev-fast -p backlot-runtime --example prepare_body_startup -- --user $env:BACKLOT_TEST_USER --native $env:BACKLOT_RSC8_BODIES --out $env:BACKLOT_STAGING
cargo run --offline --profile dev-fast -p backlot-runtime --example prepare_body_startup -- --user $env:BACKLOT_TEST_USER --native $env:BACKLOT_RSC8_BODIES --out $env:BACKLOT_STAGING --verify
```

The three-set experiment verified 12 resource payloads against the converted originals and linked six albedo owners. The generated files are `install.xml`, `manifest_backlot.ymf`, `assets_backlot.ymt` and four resources per imported set. The numeric XML root follows the reference text loader convention. Ordinary XML parsers need a root-name substitution just for structural inspection. The files are not binary PSO metadata. They do not replace any stock paths.

**wired-but-unverified** for manual F4 changes. The cold check compares the entire candidate directory at `<game>/lml/BacklotBodies` with regenerated metadata and the private resources under `<user>/native-bodies`. For a prepared package F4 requires the live host mount, two visible texture dictionaries, a compatible adult MetaPed type and a stable target in confirmed Story Mode. Both paths now require a separate same-model actor already wearing all four IDs. The native adapter rechecks the witness generation, owner, model, type and both pairs. The witness receives no writes. A catalog alone cannot authorize first use. An explicit attempt keeps the target's existing secondary maps and tint values. Only a matching upper and lower readback with the rest of the outfit unchanged yields **Tags verified**. The prepared path allows up to 120 skeleton ticks for streaming. The original witnessed path remains available with a three-tick deadline. Both use independent actor transactions. Neither verifies what the GPU rendered.

Retail evidence still needs a supported startup consumer, registry and shader validation, and a clothed visual control with an unselected same-model bystander. A future dynamic adapter also needs a verified post-confirmation API, lifetime management and safe cleanup. See the [independent design review request](asset-loader-review-prompt.md).

## Resource identity checks on 2026-12-14

**offline-only**. The cold Rust loader now inflates a single exact-length raw DEFLATE stream per resource with a fixed slot-specific limit. It checks the YDD dictionary key, internal name, both diffuse shader references, and shader selection, buffer strides, extents and counts for all three levels. It checks the single-entry YTD offsets, name, hash, dimensions and format, then compares all 349,520 BC7 bytes with the 512 through 4 pixel mip levels of the package's body diffuse DDS. This is a partial reader for the observed layout. Skinning quality, the correctness of vertex values and the game's material bindings require separate checks.

The private run accepted 12 resources from UBE and the two HIMBO packages. Five modified copies of a single package passed the previous builder after recalculating the affected report sizes and digests. The new builder rejected all five. Each copy changed one item, namely the inner YDD key, a diffuse reference, the YTD name, a diffuse pixel block or the end of the compressed stream. The untouched control passed both builds. Run `cargo test --offline --profile dev-fast -p backlot-runtime --lib native_assets` for generated tests. Set the private variables above and add `-- --include-ignored` to check all three original sets.

The next experiment requires a supported operation to register fresh resources and typed MetaPed entries after confirmation. No such operation has been demonstrated. A readback from an existing wearer establishes only that the four slot IDs were observed together. It cannot identify which asset source supplied them.

## First-use investigation on 2026-12-14

**offline-only** for first use. Backlot now assembles the dictionary owner map and the typed MetaPed list in memory at cold load. It serves them under `backlot:/native-bodies/` together with the verified resources. The installer stays outside the host VFS. Membership is checked against the same preloaded buffers. Incomplete, ambiguous or unexpected directory entries prevent staging the two catalog files. Backlot can still inspect individually valid resources.

The revised export has one owner row per drawable and per albedo. The proposed single-entry indices are 0 and 65535. The catalog omits HD fields because there are no independent HD resources. The [1491.50 schema](https://github.com/alexguirre/rage-parser-dumps/blob/abbf3f34c2988b09f76dcf6fd047d108dff10960/dumps/rdr3/b1491.50.json#L460887-L460935) describes these fields. Whether retail accepts this mapping is unknown. The earlier albedo-only layout no longer matches the current verifier. A fresh offline export goes into a new private directory. Keep it outside the game.

In the three-set export, the host device served 12 resources and two metadata files. A separate XML and RSC8 readback matched all 12 streamed files to unique owner rows, dictionary keys, typed GUIDs and original bytes. It checked category and match tags and both shader references at all three detail levels. The game has yet to request a resource through this route.

### Distinguishing requests from registration

Run `python -B tools/dev/asset_trace.py $env:BACKLOT_ASSET_HARVEST --profile rdr2 --correlate` and `python -B -m unittest discover -s tools/dev -p "test_asset_trace.py"`. The December 13 harvest identified five callers of both candidate lookup functions. The [public native data](https://github.com/alloc8or/rdr3-nativedb-data/blob/master/natives.json) identifies the component and asset bundle requests. Their recorded paths meet at one of the five callers in four and two direct calls respectively. A separate caller shares a child with the manifest path. Two references read by both branches have a single recorded writer. This writer is distinct from the earlier DLC cache candidate.

The complete recorded reverse graph contained 6,991 distinct hash targets and 354 distinct text targets within their respective groups. Four hash targets reached the request branch. No target reached either candidate writer, the manifest processor or the separate manifest-linked branch through recorded direct calls. Unrecorded and indirect calls remain unknown. In particular, the validity check for a MetaPed asset request accepts a request ID. It does not establish registry membership for a supplied drawable GUID.

| Sampled stack windows, seconds from trace start | Dec 11 A | Dec 11 B | Dec 13 |
| --- | --- | --- | --- |
| Manifest-linked caller | 285.9 | 77.4, 388.5 | 250.1, 251.9 |
| Second shared reference writer | 34.5 | 34.6 | 34.0 |
| Child shared with manifest processing | none | 31.4, 33.6 | none |
| Component and bundle request convergence | none | none | none |

The December 13 trace matched the harvest executable digest. The first two timelines came from the Sledgehammer session at the same candidate offsets. These are sampled windows. A sampled caller does not prove any particular child ran. The gate confirmation timestamp is absent. Do not infer a dispatch contract from these observations.

**wired-but-unverified** for F4 **Check mesh assets**. A selected textured package is sufficient. The probe logs host staging separately from four read-only TXD observations. The proposed positive control is `generic_textures`, the negative control is a deliberately unused name, and the remaining two IDs come from the upper and lower albedos. An unavailable or unexpected control returns an inconclusive result. Even two positive imported TXDs do not establish inner entry resolution, provenance, a registered drawable, a typed MetaPed entry or rendered output. The probe neither requests assets nor touches an actor.

The blocking experiment is still a supported, additive, revocable publication after Story Mode confirmation. Require an observed game-side read of a fresh resource and independent typed registry confirmation. A useful next recording would pair known successful publication with an otherwise identical ordinary request on the same build and time base. Sampling more ordinary requests alone cannot establish that distinction. Keep the existing-wearer check for changes until independent proof exists.

## Restart staging on 2026-12-14

**offline-only** for staging. The user accepts a restart for library changes. The goal remains switching available bodies per actor in F4 during a single session. Use a private Backlot profile containing the source packages and a separate directory of converted resource sets.

```powershell
cargo run --offline --profile dev-fast -p backlot-runtime --example prepare_body_startup -- --user $env:BACKLOT_TEST_USER --native $env:BACKLOT_RSC8_BODIES --stage
```

The command validates the source catalog, writes a temporary sibling, reloads it and publishes the complete directory as `<user>/native-bodies`. An existing target is checked in place. A conflict leaves it untouched. The private UBE and two HIMBO sets produced 12 RSC8 files and 3 reports. All 15 matched their sources byte for byte. The previous Backlot Prep receipt still verified 55 files. Its rollback does not cover this separate user folder. No game files, loader or install metadata were deployed.

**wired-but-unverified** for startup observation. After Story Mode confirmation the new build checks one staged package per tick using the same read-only controls as **Check mesh assets**. Look for `native_mesh` and `Startup check` with the upper drawable hash. No F4 selection, asset request or actor change is required. Registration remains **offline-only**.

On December 14, the elapsed times from the DirectRage foothold to tick 30 in three installed-build logs were 69.704, 74.534 and 66.365 seconds. The Sledgehammer candidate writer samples around 34 seconds belong to other launches and have different time origins. Relative ordering remains unknown. See the [focused implementation handoff](restart-registration-handoff.md) for the next experiment and its controls.
