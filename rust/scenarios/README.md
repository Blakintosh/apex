# Chase scenarios for Apex

Every check Chase runs against Apex, one file per area. A `.chase` file is a list of actions and checks (see
`J:\Github\titanium-kit\docs\chase.md`, "As built: scenarios and the runner"). A `.sh` file drives the app itself, for
what a scenario can't do: restarting it, changing the environment it starts with, or changing a file another program
would change. Most lines name a row id from `docs/rust/parity.md` (AP-…) in their header comment.

## How to run them

Needs `APEX_TEST_BO3` set to a Black Ops III install (read only), Git's `bash` and Python on the PATH for the `.sh`
files.

```sh
cargo xtask smoke-ui                  # tier 2: the ~10 scenarios in smoke/, one build, ~5 min
cargo xtask smoke                     # the release smoke (smoke/smoke.chase)
rust/scenarios/run-all.sh             # every group (ui, extended, to), debug build, PASS/FAIL per file and a summary
rust/scenarios/run-all.sh --only extended   # one group (repeat --only for more)
rust/scenarios/run-all.sh --smoke     # also the release smoke run (builds release; slow)
cargo xtask nightly                   # tier 3: workspace tests, extended scenarios, perf, release smoke, one report
```

[`docs/rust/testing.md`](../../docs/rust/testing.md) says which to run when, what each costs, and the rules the scenarios follow.

By hand, from `rust/`. `target/` below is the cargo target folder: `J:/cargo-target` when the `.cargo/config.toml`
above the repo shares one between workspaces (`cargo metadata` prints `target_directory`).

```sh
cargo build -q -p apex -p chase --features apex/chase
target/debug/chase check scenarios/smoke/ap-undo-wiring.chase   # one or more named ones, each on fresh data
target/debug/chase check scenarios/extended/ap-cmd-keys.chase  # an extended one
target/debug/chase launch app --fresh                     # a fresh fixture, to look at the app by hand
target/debug/chase hot scenarios/to/table.chase           # rebuild, replay to a screen and screenshot it
```

`chase check` gives each scenario a fresh app on a fresh copy of the fixture (`chase.toml` `[data]`, made by
`xtask/fake-install/make.ps1`). The fixture is described in `xtask/fake-install/assets.md`. Scenarios name assets by
their name (`ar_an94_zm`, `wpn_t7_camo`, `t7_loot_melee_bowie_view_ub`) rather than by position, so a new GDT in the
fixture doesn't move them. `scenarios/smoke/` has its own `chase.toml` (release build, its own pipe name) for `smoke.chase`, run with
`--smoke` or `cargo xtask smoke`; the UI smoke files beside it run from `rust/` with the top-level `chase.toml`.

## Smoke scenarios (`scenarios/smoke/`, tier 2: `cargo xtask smoke-ui`)

One per area, about 10, on a debug build: open/explorer, edit and undo, save, preview, table, palette, notetracks, compare, dialogs and Esc, shell layout. Each selects by accessible names (a row, a button, a tab), not by position, generated ids or pixels. `docs/rust/testing.md` has the rules.

| File | Covers |
|---|---|
| `smoke/ap-brw-explorer-flows.chase` | Explorer: Left/Right fold and unfold derived assets; Shift+↓ extends the selection and the row menu lists both; Ctrl+← closes every group; the search dropdown's type pills, GDT field and Problems filter; Ctrl+Enter turns the query into chips (AP-BRW-12, -25, -29, -31..33) |
| `smoke/ap-pal-palette.chase` | The palette: its sentence and Tab stays in the dialog; the list keys clamp at both ends; Enter runs the selection; a right click runs nothing; `type:` word query; `@` lists the open asset's properties; a GDT picker (AP-PAL-01..04, -08, -13, -14) |
| `smoke/ap-prev-dock.chase` | The docked preview of the AN-94 view model: header, overlay, corner grip, Lock and Unlock, Maximize to the Preview layout and back (AP-PREV-35, -40, -49, -53, -54, -56, -57) |
| `smoke/ap-save-flows.chase` | Ctrl+S with nothing to save; with typing still in a field (committed first); with a changed checkbox; Restore previous refused while the GDT has unsaved changes, then done after the save (AP-SAVE-01, -02, -19, AP-SESS-10) |
| `smoke/ap-shell-layout.chase` | The card's splitters, the Preview layout and the way back (AP-SHELL-04, -07, -23, -25, -27, AP-CMD-36, AP-SET-10) |
| `smoke/ap-tbl-table-flows.chase` | Table bulk bar ("Apply to N assets") and Apply; a cell edit as one table step; Esc reverts a typed cell; ⚠ on a value that isn't allowed; Tab walks cells and scrolls far columns in; Ctrl+Z / Ctrl+Y and the title bar's undo/redo step the table's stack (AP-TBL-15..18, -20, -22, -26, -27) |
| `smoke/ap-undo-wiring.chase` | Title bar undo and redo step the history; Ctrl+Z throws away typing before it undoes anything; the status names what was undone (AP-UNDO-06, -13, -14, -17) |
| `smoke/ap-win-08-escape.chase` | Esc closes only the top layer; About closes on Esc; Enter runs a dialog's default; window keys return once the layers are gone (AP-WIN-08, AP-SHELL-08) |
| `smoke/ap-cmp-compare.chase` | Compare ar_an94_zm with the other assets of its type: the add box, Differences only, Esc clears then closes, ✕ on the only column, ◀ copies a differing value into the base as one undo step (AP-CMP-01, AP-DOCK-05, -06, -07) |
| `smoke/ap-note-smoke.chase` | The AN-94 reload anim: a note row selects, + Add note adds one, Ctrl+Z takes it away (AP-NOTE-13, -14, -21) |

`smoke/smoke.chase` is the release smoke (below); the other files in `smoke/` are the UI smoke set.

## Extended scenarios (`scenarios/extended/`, tier 3: nightly)

Every other per-area scenario, kept and run by `cargo xtask nightly` (or `scenarios/run-all.sh --only extended`), not per change.

| File | Covers |
|---|---|
| `extended/ap-anim-popout.chase` | The preview pops out to its own window and docks back, restoring the preview over the dock and its splitter (AP-ANIM-12) |
| `extended/ap-anim-xanim-editor.chase` | The xanim editor on the AN-94 reload anim: the preview over the notetracks dock and a properties panel; the dock's transport, lanes, table and keys (AP-ANIM-01, -05, -06, -10, -11, -12; AP-NOTE-08, -10, -13, -14, -21, -22, -25..28) |
| `extended/ap-cmd-keys.chase` | Commands the unit tests can't reach: Ctrl+S saves two GDTs; a bare key in the search box stays text; Ctrl+E lists recents; F2 renames; Delete removes with Ctrl+Z to restore; Open parent; Ctrl+F and Ctrl+T (AP-CMD-03, -09, -14, -17, -22, -26, -30, -32) |
| `extended/ap-data-32-load-waves.sh` | The install is read in waves: the status shows `Indexing source_data · n of total files · n assets`, then `Loaded n GDTs · n assets from Black Ops III in X.X s`. Drain slowed by env vars (AP-DATA-32, AP-BOOT-20) |
| `extended/ap-edt-form-rail.chase` | Form rail lists an extension's sections and marks the one in view; the property filter finds rows by an extension's id as words; Shift+Tab into a row selects it (AP-EDT-20, -23, -24) |
| `extended/ap-edt-inspector-header.chase` | With nothing open there is no Inspector column (0.4.4 hides the right column); an open asset's tab carries its type glyph; the header's More actions menu greys out what can't run; the editor's Changed view lists this session's edits (AP-EDT-26, -28, -38, -41, AP-SHELL-14, AP-SHELL-26) |
| `extended/ap-ext-form-surfaces.chase` | weapon-tech's off line and Turn on button; turning on is one undo step; Copy as weapon_tech.cfg in the section header and the palette's `>` list; Tab into a toggle row (AP-EXT-08, -16, AP-EDT-24, AP-CMD-50) |
| `extended/ap-line-items.chase` | Tag items suggest the model's bones and commit on a pick; a slot's Replace button is the tab stop and opens its menu from the keyboard; a line-list cell opens its popup and closes on Esc or a click outside (AP-LINE-03, -06, -14, -15, AP-PROP-19, -22, -62, -72) |
| `extended/ap-prev-chrome.chase` | The preview's chrome on the AN-94 reload anim: overlay chips and pills, the Lighting menu and what it keeps, looking through the tag, the keyboard going to the preview on a click (AP-PREV-35, -42, -49, -58, -59) |
| `extended/ap-prev-env.sh` | The scripted-verification env hooks (`APEX_PREVIEW_ANIM_T`, `_PLAY`, `_FP`, `_FOV`, `_JOINTS`, …) each drive a real preview on the AN-94 reload anim (AP-PREV-71, -35, -38, -42, -49, -59). Renders through the GPU, so it is slower |
| `extended/ap-prev-recoil.sh` | The recoil preview of ar_an94_zm with the fixture's sim-fixture module: the module's question card, Load module…, and the controls (A toggles Hip and ADS, Space fires, R resets) (AP-PREV-63, -68) |
| `extended/ap-prev-state.sh` | What the preview keeps across a restart: the Lighting pick (PreviewLightState) and the corner grip's saved sizes (AP-PREV-42, -57). Restarts the app |
| `extended/ap-prop-24-parts.chase` | A value in parts: a label line and a row per part; a comma list typed into a part fills the parts as one undo step; a list that doesn't fit is refused; ↑/↓ walk the parts (AP-PROP-24) |
| `extended/ap-prop-field-text.chase` | An extension row's tooltip names its extension; the key-matrix switch says what the grid is (AP-PROP-37, -41, -44, -73) |
| `extended/ap-prop-keys.chase` | A reference's list closes on Alt+↓ and opens whole when none is open; one that matches nothing says so; Ctrl+arrows step a number, plain arrows walk the rows (AP-PROP-05, -08, -64, -65, -67) |
| `extended/ap-save-conflict.sh` | A GDT another program changed after Apex read it: Ctrl+S opens "Changed on disk"; Cancel writes nothing; Take the file's drops the change; Keep mine writes it over the file's value. The file is changed by the script (AP-SAVE-21) |
| `extended/ap-save-locked.sh` | A GDT another program holds open: Ctrl+S names it in a Retry banner and keeps the change; once the holder lets go, Retry saves. The holder is a second PowerShell process the script starts and kills (AP-SAVE-15) |
| `extended/ap-sess-restore.sh` | An unsaved change and two open tabs survive a clean close: after relaunch the change is back, both tabs are open, the active one is active, and the journal ended with `bye` (AP-SESS-08, -09, -12, AP-SAVE-28). Restarts the app |
| `extended/ap-shell-34-35-overlays.chase` | A dialog holds the window's shortcuts; focus returns to where it was when an overlay closes; a scrim click cancels; the palette's Esc returns focus to the search (AP-SHELL-33, -34, -35) |
| `extended/ap-shell-banners.sh` | With a comma decimal symbol, one banner names it, floats over the editor, and Esc unwinds table mode before the banner (AP-SHELL-11, -12, -40, AP-DOCK-10). Sets `APEX_DECIMAL_SYMBOL` before launch; waits for the load before using the palette |
| `extended/ap-tbl-open.chase` | Open results as table over a search that matches nothing says so and opens nothing (AP-TBL-01) |
| `extended/ap-tbl-selection.chase` | Open N as table over a Shift-selection opens those rows; the table's bulk Apply sets the status line and a plain cell edit doesn't replace it (AP-TBL-04, AP-TBL-33) |
| `extended/ap-win-01-menus.chase` | Menu bar behaves like a Windows one: one open at a time; pointing at a neighbour opens it; clicking the open name, Esc, a click elsewhere or choosing an item closes it. About is a popup under the mark (AP-WIN-01) |
| `extended/ap-win-02-03-menu-keys.chase` | Alt+letter opens a menu; F10 opens the first; Left/Right move along the bar while one is open, wrapping; View > Theme is one radio group (AP-WIN-02, -03) |
| `extended/ap-win-04-05-focus.chase` | Tab and Shift+Tab walk the window in reading order with a visible ring; every button, checkbox and tab is named (AP-WIN-04, -05) |
| `extended/ap-win-06-07-explorer-keys.chase` | The Explorer is one tab stop; arrows, Home, End and paging move the selection; Shift+F10 and the Menu key open the row's menu; a tab's own menu (AP-WIN-06, -07) |
| `extended/ap-win-09-10-scroll-split.chase` | A list shows its scrollbar once it overflows and the wheel scrolls it; the Explorer splitter catches a few pixels either side and follows the pointer (AP-WIN-09, -10) |
| `extended/ap-win-14-fields.chase` | Text fields edit as Windows fields do (select, replace, Home/End, Backspace, undo); Esc clears a search box (AP-WIN-14) |
| `extended/ap-win-explorer-strip.chase` | Ctrl+B folds the Explorer to a 44 px strip that brings it back by a click, Enter or Space (AP-SHELL-23) |

## "Get me to this screen" scenarios (`scenarios/to/`)

Used by `chase hot` to put the app on a screen, and also run as checks by `run-all.sh`. (The Compare one moved to `smoke/ap-cmp-compare.chase`.)

| File | Covers |
|---|---|
| `to/records.chase` | Open h1_ak47 and search for "kick" (weapon-tech's kick table). Steps only, no checks |
| `to/table.chase` | Open the bulletweapons as a table and tick two rows (`h1_ak47_mp`, `ar_an94_zm`) |

## Release smoke (`scenarios/smoke/smoke.chase`)

| File | Covers |
|---|---|
| `smoke/smoke.chase` | The release build on the fixture: the window is up, the install loads, an AN-94 xanim opens in a tab, Play and Pause take (AP-SHOTS-75). Its `chase.toml` builds release and sets a crash-log folder; `cargo xtask smoke` also checks no crash log was written |

## Authoring notes

- A check retries for 3 s by default. The first check of a scenario waits 15 s (`timeout 15000`), because a cold start
  on a busy machine can take longer.
- A checkbox below the fold is hidden and a click on it goes nowhere. Scroll its form first (`scroll 300 role:row "…"`).
- Pick a type pill, GDT or asset by name. The busiest-type pills change with the fixture; check `xtask/fake-install/assets.md`
  before naming one.
- A new scenario goes in `extended/` (or, if it is the one per-area smoke, `smoke/`) with its AP ids in the header comment, and a row here. Select by accessible names; see `docs/rust/testing.md`.
