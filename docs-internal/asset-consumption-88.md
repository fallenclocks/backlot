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
