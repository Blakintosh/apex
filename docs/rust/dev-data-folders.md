# Where a development build keeps its files

A release build keeps the real folders (`%APPDATA%\Apex`, `%LOCALAPPDATA%\Apex`). Every other build (anything with
`debug_assertions`: `cargo run`, `cargo test`, the debug exe Chase builds) defaults to the same layout under `Apex-dev`,
so running a debug `Apex.exe` without the `APEX_*` variables cannot touch the user's settings, session journal or
backups. The status bar shows "Dev build: settings in %LOCALAPPDATA%\Apex-dev" (or the override folder) at the right.

| What | Release default | Non-release default | Override |
| --- | --- | --- | --- |
| `ui.json`, extensions | `%APPDATA%\Apex` | `%APPDATA%\Apex-dev` | `APEX_SETTINGS_DIR`, `APEX_DATA_DIR`, `APEX_EXTENSIONS_DIR` |
| machine-local files (module consent, simulated-answer store) | `%LOCALAPPDATA%\Apex` | `%LOCALAPPDATA%\Apex-dev` | same |
| crash logs, `updates.log` | `%LOCALAPPDATA%\Apex\logs` | `%LOCALAPPDATA%\Apex-dev\logs` | `APEX_LOG_DIR` |
| session journal | `%LOCALAPPDATA%\Apex\session` | `%LOCALAPPDATA%\Apex-dev\session` | `APEX_SESSION_DIR` |
| backups | `%LOCALAPPDATA%\Apex\backups` | `%LOCALAPPDATA%\Apex-dev\backups` | `APEX_BACKUP_DIR` |
| ToolsGfx cache | `%LOCALAPPDATA%\Apex\ToolsGfxCache` | `%LOCALAPPDATA%\Apex-dev\ToolsGfxCache` | `APEX_TOOLSGFX_CACHE_DIR` |
| stock indexes | `%LOCALAPPDATA%\BO3ModTools\stock` | `%LOCALAPPDATA%\Apex-dev\stock` | `BO3MODTOOLS_STOCK_DIR` |

Explicit overrides always win, in either kind of build. Not moved: the component registry
(`%LOCALAPPDATA%\BO3ModTools\components`; other tools write it and Apex only reads it, unless `APEX_DATA_DIR` is set) and
the updater's download folder under `%TEMP%`.

The choice is made by `ap_files::settings::folder_name(release)` and `APP_FOLDER` (`ap-files`), and by the same
`cfg!(debug_assertions)` test in `ap-render-data` (ToolsGfx cache), `ap-stock` (`StockEnv::default_stock_root`) and
`ap-ext` (`registry::directory`), which do not depend on ap-files. Each lookup has a `*_named` or explicit-kind variant
that tests use to check both kinds. A release build run by a harness is the one case the folder name does not protect:
`cargo xtask smoke` (`rust/scenarios/smoke/chase.toml`) and `rust/chase.toml` set every variable above to scratch folders.

Rows: AP-SET-03, AP-BOOT-23. Fix note: parity.md, "Fixed from 0.4.4".
