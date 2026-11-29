# Body & Wardrobe Override Pack Guide (Zero-Code)

Author persistent body proportions, garment thickness/state rules, and `.bsdf` local SDF proxies without writing Lua or C++.

1. **Create a Pack Folder:** Drop `packs/<your.pack>/manifest.toml` with `[pack]` metadata and optional `[[body_proxies]]`, `[[garment_rules]]`, and `[[anim_layers]]` tables.
2. **Declare Garment Rules:** Map `slot` (`"top"`, `"bottom"`, `"outerwear"`, `"footwear"`, etc.) to `thickness_mm` and `drawable`/`texture` overrides for `"worn"`, `"open"`, `"displaced"`, and `"removed"` states.
3. **Bake `.bsdf` Local SDFs (Blender → Backlot):** Export mesh surface distances in parent-bone local space to `sdfs/<proxy>.bsdf` (`16x16x16` quantized `i8` grid, `32 B` header + `4096 B` voxels + `8 B` FNV-1a-64 trailer = `4,136` bytes) using `tools/blender/backlot_export.py` or `backlot-cli bake-bsdf`.
4. **Reference `.bsdf` in `manifest.toml`:** Point `[body_proxies.<id>]` `sdf_path = "sdfs/<proxy>.bsdf"` so Stage 2 bidirectional yield & corridor contact solvers push out cleanly against custom body shapes.
5. **Validate & Hot-Reload:** Run `cargo run -p backlot-cli -- lint packs/<your.pack>/manifest.toml` and press **Hot-Reload Packs** in Creator Studio (or send `HotReloadPacks` over Studio IPC).
