# Offline Skyrim scene picker

Use Python 3.11+ for Windows with Tk, NumPy and SciPy. Double-click `import_skyrim_scene.pyw` or run
`py -3 tools/blender/import_skyrim_scene.pyw` from the repository. No Blender or game session is needed.

1. Choose a local Billyy or K4 OStim ZIP. Search by name, take or metadata path. Only supported two-actor candidates appear. Decoding may still reject a take.
2. Choose XP32 Extended 7z for its HDT character rigs (Windows system tar), or select both loose male and female skeleton HKX files. The two methods replace each other.
3. Choose a trusted local PyNifly reader directory containing `anim_skyrim.py` and its dependencies, then a private output folder outside Backlot/packs. No download occurs. Confirming export runs that Python code with your permissions.
4. Select one speed (zero-based). Actor 0 is initiator and actor 1 is target, in source order. Mark mature takes explicitly with **Classify this take as mature** (`--adult`). It resets on selection change. Clothing stays on by default. For Billyy scale tracks try **Bake affine centers**. This approximates joint centers and cannot preserve all scale or shear.
   For adult takes only, **Allow temporary removal of both coats** permits a separate F4 opt-in on each play. Choose it last. Changing the take, paths, rating or bake setting clears it. The unverified retail path keeps clothing on until exact outfit recovery is confirmed for both actors.
5. **Export offline** creates a fresh preview folder with a private `report.json` beside `pack/`. Review the results. Changing inputs or selection disables copying until you export again.
6. Optionally choose **Copy exported pack**, select an existing local `Backlot/packs` folder and confirm. Only the generated manifest and two clips go into a new scene-ID directory. Repeated installs are refused. A disk error can leave a partial folder. Keep source and output private and respect asset permissions.

This is an offline conversion tool. It does not launch the game, activate a scene or verify in-game alignment.
