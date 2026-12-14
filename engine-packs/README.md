# Engine packs

`rage.json` is backlot's engine pack for RAGE (`sledgehammer.engine-pack/1`): the signals that recognise a RAGE game, the ledger of every outside source and the lane it was filed under, the name hash the engine uses, one recipe, a hazard and the titles. It holds no addresses and no game bytes. The format, the checker and the recipe runner live in [Sledgehammer](https://github.com/fallenclocks/sledgehammer) (`sledgehammer-discover`, see its `packs/README.md`); a game's pack lives with the framework that earns the knowledge, so RAGE's lives here. These are not animation packs.

- **Lists of names.** `list_names` is `never`: lists such as `rdr3-nativedb` and the Script Hook RDR2 SDK's `natives.h` only score results on the owner's machine, counts only. backlot checked the hashes of the natives it calls against `natives.h`; the ledger records that, and nothing else is taken from it.
- **Refused sources.** `rage-dumper` is in the `forbidden` lane: it takes names from a non-final build's symbols and writes a decrypted copy of the game image. Nothing may cite it.
- **Recipe.** `rage.natives` labels the one call-site registry of 7,040 hashed entries that Sledgehammer's harvest found in RDR2, with the shared contract `fn(ptr)`. Its `pack verify` result needs RDR2.exe and runs on the owner's machine:

  ```text
  sledgehammer-discover pack verify --pack engine-packs/rage.json --exe <RDR2.exe> --control <a.exe> --control <b.exe> --control <c.exe>
  ```

CI checks the pack with `sledgehammer-discover pack check` at a pinned Sledgehammer commit (`.github/workflows/engine-pack.yml`).
