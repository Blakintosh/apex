# Fixture assets: which one to open for each case

`make.ps1` (run by `chase launch app` and `chase check` through chase.toml's `[data]` step) copies these GDTs from the
install into `{data}\install\source_data`, with the files they name. Open the asset by name in the Explorer search
(`Search assets`) or from the Explorer tree. Names only: none of the install's files are in this repo.

Turn the cases off with `APEX_TEST_CASES=off` (the copy then has only the preview and the default 8 GDTs). `-Bulk`
adds the perf set: `chase launch app --fresh` makes the copy without it, so run `make.ps1 -Data <fixture folder> -Bulk` by
hand afterwards (it copies over the existing folder).

| Case | Asset to open | GDT | What is there |
|---|---|---|---|
| Kick table (24 rows, AP-EXT / weapon-tech `wtKick#`) | `h1_ak47_mp` (bulletweapon) | `ak47_stats.gdt` | `weapon-tech` is on (`wtEnabled` 1) and `wtKick1`..`wtKick24` are written in `ak47_stats.gdtx`, the fixture's own sidecar. The "Kick patterns" table should show 24 rows (its max); the Kick section isn't scrolled into view by Chase yet, so only the open is checked. |
| Key matrix, 8 by 4 | `entity_rifle_player` (entitysoundimpacts) | `entitysoundimpacts.gdt` | Section "Entity Sound Impacts": 8 rows by 4 columns, 32 properties (AP-MTX-01). |
| Key matrix, 10 by 6 | `entity_enter` (entityfximpacts) | `entityfximpacts.gdt` | Section "Entity FX Impacts": 10 rows by 6 columns, 60 properties. Its effect files aren't copied, so the status bar shows problems for it. |
| Material with image file rows | `mtl_fan_palm_tree_bark_01` (material) | `ww2_foliage_model_files.gdt` | Its colour, normal and gloss maps are image assets; `colorMap` is `i_fan_palm_tree_bark_01_c`. Its images are copied with their caches. |
| Image file row | `i_fan_palm_tree_bark_01_c` (image) | `ww2_foliage_model_files.gdt` | `baseImage` is a file row pointing at a 990 KB PNG under `model_export`, copied. |
| Model with skinOverride and several surfaces | `t7_loot_melee_bowie_view_ub` (xmodel) | `melee_bowie.gdt` | `skinOverride` is set and the export has 4 materials (surfaces). Its `.XMODEL_BIN` and `.xmodel_export` are copied, with the materials and images its skinOverride names. |
| Several surfaces, already in the preview | `wpn_t7_loot_ar_an94_view_meme` (xmodel) | `ar_an94.gdt` | 10 materials and a `skinOverride`. It is in the preview GDT, but only its `.XMODEL_BIN` is copied (no `.xmodel_export`). |
| Perf: many assets (about 19,500 in 50 GDTs, 14.6 MB) | any asset in the `-Bulk` GDTs; `s2_berlin_models.gdt` alone has 4,789 | the 50 names in `make.ps1` | Files they name aren't copied, so their file rows show as missing. |

The default GDT set (`APEX_TEST_GDTS` unset) is still the 8 smallest GDTs over 2 KB. The preview is still `ar_an94.gdt`
(`APEX_TEST_PREVIEW_GDT`).

How these were chosen: a scan with the ap-gdt and ap-gdf crates over the install's deffiles and `source_data`, read only.
A section is a matrix when `ap_model::key_grid::detect` finds a grid in it (the types with one are entityfximpacts,
entitysoundimpacts, gasweapon and grenadeweapon; the last two have a 4 by 6 "Left-Hand Grip Adjustment" grid).

## Stock library

`make.ps1` copies the install's `bin\stocklib\stocklib.exe` to `{data}\stocklib` and a copy of the `stock.db` the real
install's index made to `{data}\stock\<hash>\stock.db`, where the hash is ap-stock's install hash of the fixture's install
folder. chase.toml's `[env]` sets `STOCKLIB_PATH` and `BO3MODTOOLS_STOCK_DIR` to those folders. Nothing is indexed and
nothing is written to the real install or to `%LOCALAPPDATA%\BO3ModTools`. `APEX_TEST_STOCK=off` leaves the helper out,
and the Stock library then says it isn't installed. Checked in Chase: the Stock sounds card (`Stock sounds` in the palette)
lists 50,900 aliases from the copied database.
