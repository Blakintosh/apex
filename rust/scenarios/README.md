# Chase scenarios for Apex

Every check Chase runs against Apex, one file per area. A `.chase` file is a list of actions and checks (see
`J:\Github\titanium-kit\docs\chase.md`, "As built: scenarios and the runner"). A `.sh` file drives the app itself, for
what a scenario can't do: restarting it, changing the environment it starts with, or changing a file another program
would change. Most lines name a row id from `docs/rust/parity.md` (AP-…) in their header comment.

## How to run them

Needs `APEX_TEST_BO3` set to a Black Ops III install (read only), Git's `bash` and Python on the PATH for the `.sh`
files.

```sh
rust/scenarios/run-all.sh             # every scenario, debug build, prints PASS/FAIL per file and a summary
rust/scenarios/run-all.sh --smoke     # also the release smoke run in scenarios/smoke/ (builds release; slow)
```

By hand, from `rust/`:

```sh
cargo build -q -p apex -p chase --features apex/chase
target/debug/chase check                                  # every top-level scenario, each on fresh data
target/debug/chase check scenarios/ap-save-flows.chase    # one or more named ones
target/debug/chase launch app --fresh                     # a fresh fixture, to look at the app by hand
target/debug/chase hot scenarios/to/table.chase           # rebuild, replay to a screen and screenshot it
```

`chase check` gives each scenario a fresh app on a fresh copy of the fixture (`chase.toml` `[data]`, made by
`xtask/fake-install/make.ps1`). The fixture is described in `xtask/fake-install/assets.md`. Scenarios name assets by
their name (`ar_an94_zm`, `wpn_t7_camo`, `t7_loot_melee_bowie_view_ub`) rather than by position, so a new GDT in the
fixture doesn't move them. `scenarios/smoke/` has its own `chase.toml` (release build, its own pipe name) and is run
with `--smoke`, or by `cargo xtask smoke`.

## Top-level scenarios (`chase check`)

| File | Covers |
|---|---|
| `ap-brw-explorer-flows.chase` | Explorer: Left/Right fold and unfold derived assets; Shift+↓ extends the selection and the row menu lists both; Ctrl+← closes every group; the search dropdown's type pills, GDT field and Problems filter; Ctrl+Enter turns the query into chips (AP-BRW-12, -25, -29, -31..33) |
| `ap-data-32-load-waves.sh` | The install is read in waves: the status shows `Indexing source_data · n of total files · n assets`, then `Loaded n GDTs · n assets from Black Ops III`. Drain slowed by env vars (AP-DATA-32, AP-BOOT-20) |
| `ap-edt-form-rail.chase` | Form rail lists an extension's sections and marks the one in view; the property filter finds rows by an extension's id as words; Shift+Tab into a row selects it (AP-EDT-20, -23, -24) |
| `ap-edt-inspector-header.chase` | Inspector says so with nothing open; an open tab carries its type glyph; the header's More actions menu greys out what can't run; the editor's Changed view lists this session's changes (AP-EDT-26, -28, -38, -41, AP-SHELL-14) |
| `ap-ext-form-surfaces.chase` | weapon-tech's off line and Turn on button; turning on is one undo step; Copy as weapon_tech.cfg in the section header and the palette's `>` list; Tab into a toggle row (AP-EXT-08, -16, AP-EDT-24, AP-CMD-50) |
| `ap-line-items.chase` | Tag items suggest the model's bones and commit on a pick; a slot's Replace button is the tab stop and opens its menu from the keyboard; a line-list cell opens its popup and closes on Esc or a click outside (AP-LINE-03, -06, -14, -15, AP-PROP-19, -22, -62, -72) |
| `ap-save-conflict.sh` | A GDT another program changed after Apex read it: Ctrl+S opens "Changed on disk"; Cancel writes nothing; Take the file's drops the change; Keep mine writes it over the file's value. The file is changed by the script (AP-SAVE-21) |
| `ap-save-flows.chase` | Ctrl+S with nothing to save; with typing still in a field (committed first); with a changed checkbox; Restore previous refused while the GDT has unsaved changes, then done after the save (AP-SAVE-01, -02, -19, AP-SESS-10) |
| `ap-save-locked.sh` | A GDT another program holds open: Ctrl+S names it in a Retry banner and keeps the change; once the holder lets go, Retry saves. The holder is a second PowerShell process the script starts and kills (AP-SAVE-15) |
| `ap-sess-restore.sh` | An unsaved change and two open tabs survive a clean close: after relaunch the change is back, both tabs are open, the active one is active, and the journal ended with `bye` (AP-SESS-08, -09, -12, AP-SAVE-28). Restarts the app |
| `ap-shell-34-35-overlays.chase` | A dialog holds the window's shortcuts; focus returns to where it was when an overlay closes; a scrim click cancels; the palette's Esc returns focus to the search (AP-SHELL-33, -34, -35) |
| `ap-shell-banners.sh` | With a comma decimal symbol, one banner names it, floats over the editor, and Esc unwinds table mode before the banner (AP-SHELL-11, -12, -40, AP-DOCK-10). Sets `APEX_DECIMAL_SYMBOL` before launch |
| `ap-tbl-open.chase` | Open results as table over a search that matches nothing says so and opens nothing (AP-TBL-01) |
| `ap-tbl-table-flows.chase` | Table bulk bar ("Apply to N assets") and Apply; a cell edit as one table step; Esc reverts a typed cell; ⚠ on a value that isn't allowed; Tab walks cells and scrolls far columns in; Ctrl+Z / Ctrl+Y and the title bar's undo/redo step the table's stack (AP-TBL-15..18, -20, -22, -26, -27) |
| `ap-undo-wiring.chase` | Title bar undo and redo step the history; Ctrl+Z throws away typing before it undoes anything; the status names what was undone (AP-UNDO-06, -13, -14, -17) |
| `ap-win-01-menus.chase` | Menu bar behaves like a Windows one: one open at a time; pointing at a neighbour opens it; clicking the open name, Esc, a click elsewhere or choosing an item closes it. About is a popup under the mark (AP-WIN-01) |
| `ap-win-02-03-menu-keys.chase` | Alt+letter opens a menu; F10 opens the first; Left/Right move along the bar while one is open, wrapping; View > Theme is one radio group (AP-WIN-02, -03) |
| `ap-win-04-05-focus.chase` | Tab and Shift+Tab walk the window in reading order with a visible ring; every button, checkbox and tab is named (AP-WIN-04, -05) |
| `ap-win-06-07-explorer-keys.chase` | The Explorer is one tab stop; arrows, Home, End and paging move the selection; Shift+F10 and the Menu key open the row's menu; a tab's own menu (AP-WIN-06, -07) |
| `ap-win-08-escape.chase` | Esc closes only the top layer; About closes on Esc; Enter runs a dialog's default; window keys return once the layers are gone (AP-WIN-08, AP-SHELL-08) |
| `ap-win-09-10-scroll-split.chase` | A list shows its scrollbar once it overflows and the wheel scrolls it; the Explorer splitter catches a few pixels either side and follows the pointer (AP-WIN-09, -10) |
| `ap-win-14-fields.chase` | Text fields edit as Windows fields do (select, replace, Home/End, Backspace, undo); Esc clears a search box (AP-WIN-14) |
| `ap-win-explorer-strip.chase` | Ctrl+B folds the Explorer to a 44 px strip that brings it back by a click, Enter or Space (AP-SHELL-23) |

## "Get me to this screen" scenarios (`scenarios/to/`)

Used by `chase hot` to put the app on a screen, and also run as checks by `run-all.sh`.

| File | Covers |
|---|---|
| `to/compare.chase` | Compare ar_an94_zm with the other assets of its type: the add box, Differences only, Esc clears then closes, ✕ on the only column, ◀ copies a differing value into the base as one undo step (AP-CMP-01, AP-DOCK-05, -06, -07) |
| `to/records.chase` | Open h1_ak47 and search for "kick" (weapon-tech's kick table). Steps only, no checks |
| `to/table.chase` | Open the bulletweapons as a table and tick two rows (`h1_ak47_mp`, `ar_an94_zm`) |

## Smoke (`scenarios/smoke/`)

| File | Covers |
|---|---|
| `smoke/smoke.chase` | The release build on the fixture: the window is up, the install loads, an AN-94 xanim opens in a tab, Play and Pause take (AP-SHOTS-75). Its `chase.toml` builds release and sets a crash-log folder; `cargo xtask smoke` also checks no crash log was written |

## Authoring notes

- A check retries for 3 s by default. The first check of a scenario waits 15 s (`timeout 15000`), because a cold start
  on a busy machine can take longer.
- A checkbox below the fold is hidden and a click on it goes nowhere. Scroll its form first (`scroll 300 role:row "…"`).
- Pick a type pill, GDT or asset by name. The busiest-type pills change with the fixture; check `xtask/fake-install/assets.md`
  before naming one.
- A new scenario goes in this folder with its AP ids in the header comment, and a row here.
