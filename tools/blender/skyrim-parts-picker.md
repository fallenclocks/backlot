# Import a Skyrim SE body set

**Offline-only.** Check one matching body, pair of hands and pair of feet against a shared skeleton. Save a [versioned body set](skyrim-materials.md) with three skinned meshes and optional local DDS maps. Clothing, native head fit and in-game rendering remain unverified.

## Choose the sources

Use Python 3.11+ with Tk and NumPy 2.x. Double-click [import_skyrim_parts.pyw](import_skyrim_parts.pyw) on Windows or run `python tools/blender/import_skyrim_parts.pyw`. You can also select **Import body set…** in [import_skyrim_body.pyw](import_skyrim_body.pyw). Use local files you have permission to convert. RAR and 7z require Windows' built-in tar.

1. Select **Female** or **Male**. Changing sex clears both source selections.
2. Click **Choose body…** and open an archive or a loose third-person body NIF. When several complete sets appear, choose the folder and weight in the list. Weight 0 and weight 1 are separate builds. Save each under its own name.
3. Choose a shape for any blank row. Confirm all three filenames and shapes. Only the selected shapes are kept.
4. Click **Choose skeleton…**, open the BodySlide and Outfit Studio 7z, then choose the matching Skyrim SE rig from the list. Confirm the member and source paths before checking. You can also select a matching loose skeleton and confirm it in the list.

| Source | Body selection | Shapes in body, hands, feet order | BodySlide skeleton |
| --- | --- | --- | --- |
| UBE SE 2.0 RAR | Female, UBE SE 2.0 Release | `BaseShape`, `Hands`, `Feet` | `skeleton_female_sse.nif` |
| CBBE 3BA ZIP | Female, `00 Base`, weight 0 or 1 | `3BA`, `Hands`, `Feet` | `skeleton_female_sse.nif` |
| HIMBO V5 Core 7z | Male, `meshes/actors/character/character assets`, weight 0 or 1 | `HIMBO - Body HP`, `HIMBO - Hands`, `HIMBO - Feet` | `skeleton_male_sse.nif` |

For loose files, choose e.g. `malebody_0.nif` beside `malehands_0.nif` and `malefeet_0.nif`. Female sets use the prefix `female`. For generic `body.nif`, `hands.nif`, `feet.nif` you must know the intended sex and build. The picker cannot infer those from generic names. A loose `skeleton.nif` is treated as male. Use a matching SSE rig.

An archive with separate body variants and feet but no hands, such as TNG 4.2.7, cannot supply a complete set on its own. Choose a complete prebuilt folder from the same build. Avoid substituting a different endpoint or first-person mesh. See [male parts](skyrim-male.md) for tested combinations and details of helper motion lost on export.

## Check and save

- Leave **m/unit** blank to normalize the body pelvis to 0.95 m. Enter a positive decimal to override the shared scale. Keep **Fit hands to rig** enabled to fit hand and finger joints.
- Choose **Skin archive…** or **Skin folder…** containing the referenced textures tree. UBE Release can reuse its own archive. HIMBO can use the matching The New Gentleman skin archive. Alternatively select **Use neutral** to deliberately omit all maps.
- Select **Check set**. Enable **Merge helper weights** only if losing independent helper motion is acceptable. Enable **Remove zero-area faces** only if discarding these triangles is acceptable. UBE Release may require both. If unmapped weighted bones remain, conversion stops. Use a supported build. For boundary errors, recheck the build, weight and selected shapes.
- Pair counts describe the source meshes at rest. Check the maximum exported rest gap at each wrist and ankle. This includes every matched copy of a split vertex after conversion. A gap above 0.25 mm triggers a warning and still allows saving. Inspect that seam before using the set.
- Review the scale, geometry, pivot gaps, merged weights, removed faces and unused vertices. Changing a selection or conversion option requires a new check.
- The picker writes the meshes and optional settings in a temporary folder under the chosen parent. The set appears under its final name only when complete. If another process claims that name first, choose another name.
- Confirm **Parent folder…** and enter a fresh set name such as `Studio-Weight0`. The Windows default is `%LOCALAPPDATA%\Backlot\user\bodies`. **Save new set** checks the source hashes and reconverts against the preview hashes before creating the new set directory with `body-set.json`, optional DDS files, `body.bmesh`, `hands.bmesh` and `feet.bmesh`. Existing sets are protected.
- **Save settings** optionally adds `settings.json` containing private absolute paths, member names and hashes. Keep it local. Replay trusted settings with `python tools/blender/skyrim_recipe.py "C:\MySets\Studio-Weight0\settings.json"`. Add `--out` followed by a new directory to export again.

See the [single-mesh picker](skyrim-body.md) for slider mapping or the [parts CLI](skyrim-parts.md) for individual custom file paths.
