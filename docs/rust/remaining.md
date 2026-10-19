# Remaining work

What's left before the Rust Apex matches 0.4.4, taken from the audit of `parity.md` on 16 Oct 2026. Each ◐ or ☐ row in
`parity.md` has a **Left:** note that says exactly what's missing. This file groups those rows into work packages
that one agent can take on, ordered by how much a user would notice the gap.

After the audit `parity.md` has 388 ☑, 516 ◐ and 40 ☐. Of the ☐ rows, 13 won't be ported by design (the C# Shots runner,
Avalonia logging and warm-up, dead code, the GL fallback): AP-SHOTS-01/04/05/06/07/08/15/16/17, AP-BOOT-22,
AP-SHELL-41, AP-DATA-16 and AP-DATA-105. They're left out below.

Difficulty is the model a package needs: **Opus** for new design or tricky concurrency and rendering, **Sonnet** for
filling gaps where the design is settled, **Haiku** for tests of code that already exists. Many ◐ rows already have the
code and are missing only a test or Chase scenario. The packages say so where that's the case.

**Human** marks a check an agent can't do: a real BO3 install and its tools (saves read by APE and the linker,
Radiant, gdtdb, stocklib, Dragon), DPI changes and moves between monitors, a real update and relaunch, the installer,
foreground rules, mouse side buttons, real audio devices, and Narrator or Inspect. The last section lists them all.

## In progress

Other agents are working on these. Don't start them again.

| Package | Rows |
|---|---|
| Palette and commands | AP-PAL-10/11/12, AP-CMD-04/05/34/35/50, AP-EDT-04/07/40 |
| Explorer | AP-BRW-09/10/12/13/15/16/18/21/23/25/26/27/28/29, AP-CMD-45, AP-SHELL-38 |
| Robustness | AP-BOOT-07/08/09/11/13, AP-SAVE-17/26/29, AP-EXT-03/17, AP-BRW-43, AP-SET-08/13 |
| Data-layer tests | AP-DATA-10/13/14/23/28/48/54/56/82/83/103 |

## Open packages, by user impact

### 1. Saving in the app
- **Rows:** AP-SAVE-01, -02, -03, -05, -07, -08, -14, -15, -19, -21, -22, -24, -28, -30, -31, -33
- **Touches:** `apex/src/persist/{save,save_text,conflicts,alerts}.rs`, `ap-files/src/save/tests.rs`,
  `ap-model/tests/model_plan.rs`, `ap-gdt/tests/write_splice.rs`, new Chase scenarios
- **Work:** the save and conflict code is mostly in ap-files and ap-gdt. Still missing: tests and scenarios for Ctrl+S,
  the banners, the conflict dialog, restore and the mock-mode refusal, plus the few strings the notes list.
- **Difficulty:** Sonnet · **Deps:** Robustness (SAVE-17/26/29, in progress)
- **Human:** AP-SAVE-05 (corpus run on the real install), AP-SAVE-30 (Radiant and `gdtdb /update`), AP-SAVE-31 (open an
  Apex-saved GDT in APE and run the linker)

### 2. Undo and redo wiring
- **Rows:** AP-UNDO-06, -07, -10, -12, -13, -14, -17, -18, -20
- **Touches:** `apex/src/{overlays,workbench}.rs`, `apex/src/editor/{mod,keys,buttons}.rs`, `apex/src/chrome/mod.rs`,
  `ap-model/tests/model_undo.rs`
- **Work:** how undo is routed between the form, tables and parts, the "Undid …" wording, and the toolbar state, with
  tests.
- **Difficulty:** Sonnet · **Deps:** none

### 3. Session journal and restore in the app
- **Rows:** AP-SESS-01, -03, -05, -08, -09, -10, -11, -12, -13
- **Touches:** `apex/src/persist/{session,restore,mod,journal_map}.rs`, `apex/src/workbench/persisted.rs`,
  `ap-model/src/store/replay.rs`, `ap-model/src/placement/retype.rs`
- **Work:** the mock-mode journal, replaying a change of class (`cls`), restoring tabs, and tests for close and the
  alerts.
- **Difficulty:** Opus for the `cls` replay, Sonnet for the rest · **Deps:** package 1
- **Human:** AP-SESS-08 (kill the process, relaunch and see "closed unexpectedly")

### 4. Field editors: table cells, line lists and parts
- **Rows:** AP-PROP-19, -20, -21, -22, -23, -24, -31, -59, -62, -65, -67, -69, -72
- **Touches:** `apex/src/cells.rs`, `apex/src/table/*`, `apex/src/editor/{slots,extensions,widgets}.rs`, Titanium
  `props/{line_list,slots,reference,suggest}.rs`, `ap-model/src/lines.rs`, `ap-ext/src/parts.rs`
- **Work:** field editors inside table cells, parts fields, the reference popup's messages and where suggestions come
  from.
- **Difficulty:** Opus · **Deps:** none

### 5. Line-list item editors and skin overrides
- **Rows:** AP-LINE-03, -04, -05, -06, -07, -08, -09, -10, -12, -13, -14, -15
- **Touches:** Titanium `props/{line_list,slots}.rs`, `apex/src/editor/{widgets,slots}.rs`, `apex/src/cells.rs`,
  `ap-files/src/field_files.rs`
- **Work:** reference and bone fields on each item with their ⚠, the skin-override slot list, and the line-list popup
  in a table cell.
- **Difficulty:** Opus · **Deps:** package 4 (they share the cell and popup code)

### 6. Editor form: filter, rail and keyboard
- **Rows:** AP-EDT-16, -17, -19, -20, -23, -24, -25, -32, -42
- **Touches:** `apex/src/editor/{form,render,keys,goto,mod}.rs`
- **Work:** the rail's current item, All and folding, the form filter, splicing lists into the form, and the form's
  keys.
- **Difficulty:** Opus · **Deps:** none
- **Human:** AP-EDT-24 (a keyboard pass)

### 7. Field editors: tooltips, colour and text
- **Rows:** AP-PROP-10, -28, -32, -37, -38, -41, -44, -57, -73
- **Touches:** `apex/src/editor/{render,widgets}.rs`, Titanium `props/{row,scrub,color}.rs`, `apex/src/chrome/regional.rs`
- **Difficulty:** Sonnet · **Deps:** none
- **Human:** AP-PROP-32 (set the Windows decimal symbol to a comma)

### 8. Inspector and asset header
- **Rows:** AP-EDT-08, -09, -26, -27, -28, -41
- **Touches:** `apex/src/editor/{inspector,render}.rs`, the ap-model store
- **Difficulty:** Sonnet · **Deps:** none

### 9. Tabs, history and back/forward
- **Rows:** AP-EDT-03, -06, -35, -37, -38; AP-SHELL-14, -15, -16, -29, -30
- **Touches:** `apex/src/{tabs,workbench}.rs`, `apex/src/chrome/mod.rs`, `apex/src/dialogs/mod.rs`, Titanium `tabs.rs`
- **Difficulty:** Sonnet · **Deps:** Palette and commands (EDT-04/07/40, in progress)
- **Human:** AP-EDT-06 and AP-SHELL-29 (mouse side buttons)

### 10. Stock library, links and Explorer flows that remain
- **Rows:** AP-LIB-05, -08, -11, -15, -16, -19; AP-BRW-08, -11, -14, -31, -32, -33, -38, -45; AP-BOOT-02, -04, -16, -18
- **Touches:** `apex/src/stock/{explorer,clone/mod}.rs`, `apex/src/{links,explorer}.rs`, `apex/src/dialogs/{mod,place,class,rename}.rs`,
  `ap-files/src/links.rs`, winx `pipes/server.rs`, Chase scenarios
- **Work:** the "Show more" and clone results, how a link opens and what it says, the gates that make you save first
  before a move, change of class or rename, and exact tokens in the search.
- **Difficulty:** Sonnet · **Deps:** Explorer (in progress)
- **Human:** AP-LIB-11 (a real clone), AP-LIB-15, AP-LIB-16, AP-BOOT-02 and AP-BOOT-16 (a link from Radiant brings the
  window to the front, minimised or not)

### 11. Window chrome, pane layout and the preview window
- **Rows:** AP-SHELL-01, -03, -04, -05, -06, -07, -13, -19, -23, -24, -25, -26, -27, -28, -31
- **Touches:** `apex/src/chrome/{mod,panes}.rs`, `apex/src/workbench.rs`, `apex/src/main.rs`,
  `apex/src/preview/{mod,dock,window}.rs`, `apex/src/editor/render.rs`, Titanium `shell.rs` and `holes.rs`
- **Work:** the top row's layout and sizes, the splitters' limits and how they're saved, and where the pop-out preview
  window opens and how it's restored.
- **Difficulty:** Opus · **Deps:** none
- **Human:** AP-SHELL-03 (Windows transparency), AP-SHELL-13 and AP-SHELL-19 (Windows 11 caption), AP-SHELL-31
  (restoring across monitors)

### 12. Status line, banners and shell overlays
- **Rows:** AP-SHELL-08, -09, -10, -11, -12, -18, -20, -21, -22, -32, -33, -34, -35, -36, -37, -39, -40; AP-DOCK-10
- **Touches:** `apex/src/persist/{alerts,mod}.rs`, `apex/src/{workbench,overlays,palette,commands}.rs`,
  `apex/src/chrome/{mod,regional}.rs`, `apex/src/dialogs/mod.rs`, `apex/src/stock/sounds/mod.rs`
- **Work:** the status line and problem banners; overlays that are dialogs in the port but popups in 0.4.4 (About,
  What's new); the no-install card; keeping shortcuts inert under a modal; focus going back to where it was when an
  overlay closes; the order in which Esc closes layers (DOCK-10, Opus).
- **Difficulty:** Sonnet, Opus for DOCK-10 · **Deps:** none
- **Human:** AP-SHELL-22 (the native folder picker)

### 13. Preview: loading, errors and the animated viewmodel
- **Rows:** AP-PREV-02, -04, -06, -07, -08, -17, -19, -20, -21, -22, -23, -24, -26, -27, -31, -32, -34
- **Touches:** `apex/src/preview/{pane,pane_view,anim}.rs`, `ap-render/src/preview/{load,compose,auto_lod}.rs`,
  `apex/src/chrome/crash.rs`, `apex/src/commands.rs`
- **Work:** how a load goes and what its errors say; putting hands and gun together; the Dragon checks; the transport
  keys, scrubbing and first-person view.
- **Difficulty:** Opus for PREV-20 to -24, Sonnet for the rest · **Deps:** none
- **Human:** AP-PREV-02 (first run of the stock helper), AP-PREV-20 (real Dragon with a v39 xmesh), AP-PREV-27, -31
  and -32 (focus rules, how a scrub feels, switching between the docked, xanim editor and pop-out previews)

### 14. Preview: UI scenarios, renderer proofs and failure surfacing
- **Rows:** AP-PREV-35, -36, -37, -38, -40, -41, -42, -43, -44, -46, -47, -49, -50, -51, -52, -53, -54, -55, -56, -57, -58,
  -59, -63, -67, -68, -71
- **Touches:** `apex/src/preview/{pane_view,dock,views,mod,window,subjects,data,pane}.rs`,
  `ap-render/src/{renderer,timer}.rs`, `ap-render/src/assets/{pose,kick}.rs`, `ap-render/src/preview/{reuse,stats_log}.rs`,
  `ap-render/tests/oracle.rs`, viewport `host.rs`, Titanium `holes.rs`, Chase scenarios
- **Work:** most of this is Chase scenarios (chips, flyout, dock, lock, grip, compact, recoil controls). Renderer proofs
  (first-person camera, joints, kick, framing, drawing only on demand, the prepared-model cache) and showing failures
  (renderer errors, fallback reasons, GPU timing, stats-log events) need Opus.
- **Difficulty:** Sonnet for the scenarios, Opus for the renderer and failures · **Deps:** package 13
- **Human:** AP-PREV-41 (idle GPU use), AP-PREV-49 (a look), AP-PREV-55 (monitor placement), AP-PREV-71

### 15. Table mode
- **Rows:** AP-TBL-01, -03, -06, -09, -21, -22, -23, -26, -27, -32, -34
- **Touches:** `apex/src/table/{mod,view}.rs`, `apex/src/{cells,commands,palette,overlays,explorer}.rs`,
  `apex/src/stock/run.rs`, the Titanium DataGrid, ap-model store bodies
- **Work:** cell marks and kinds, the table's keys, commands that apply an extension to many assets, how the table
  opens, and loading the bodies of assets the live scan hasn't read yet (TBL-01/03/32, Opus).
- **Difficulty:** Sonnet, Opus for TBL-01/03/32 · **Deps:** Palette and commands (PAL-10 is the background scan), package 4
- **Human:** AP-TBL-34 (switches through assistive tech)

### 16. Record tables and key matrix
- **Rows:** AP-TBL-36, -39, -40, -41, -42, -43, -44, -45, -46, -47, -48, -50, -54, -55, -56, -57; AP-MTX-02, -05, -06, -07,
  -08, -09, -10, -11, -12, -13
- **Touches:** `apex/src/editor/{records,render,form,widgets}.rs`, `apex/src/cells.rs`, Titanium
  `props/{record_table,matrix}.rs`, `hscroll.rs` and `flow_list.rs`, `ap-ext/src/table.rs`, `rust/budgets.toml`
- **Work:** keys and focus in record tables and the key matrix, reserving the form's row heights (TBL-56), and the
  table perf budget.
- **Difficulty:** Sonnet · **Deps:** none

### 17. Extension surfaces on the form
- **Rows:** AP-EXT-08, -09, -10, -16
- **Touches:** `apex/src/editor/{render,extensions,form,mod}.rs`, workbench banners, ap-ext (`asset`, `consumer`, `export`, `registry`)
- **Difficulty:** Sonnet · **Deps:** Robustness (EXT-03/17, in progress)

### 18. Stock sounds window and notetrack audio
- **Rows:** AP-SND-03, -04, -07, -10, -11, -14, -15, -16, -19, -20, -21, -22, -24, -26, -28
- **Touches:** `apex/src/stock/sounds/{mod,model}.rs`, `apex/src/stock/{sound_copy,run,mod}.rs`,
  `ap-audio/src/{device,timeline,output}.rs`, `apex/src/preview/{pane,anim}.rs`
- **Work:** the Stock sounds window (it should be a card in the centre, not its own window, plus its states and copy),
  wiring `on_undecodable`, and going quiet when the view detaches. AP-SND-07: the output isn't 0.4.4's event-synced
  40 ms WASAPI.
- **Difficulty:** Opus for the window, Sonnet for the audio wiring · **Deps:** none
- **Human:** AP-SND-07 (listen on a real device), AP-SND-11 (unplug the device), AP-SND-21 (play a real stock sound)

### 19. Xanim editor and notetracks dock
- **Rows:** AP-ANIM-01, -05, -06, -07, -08, -09, -10, -11, -12; AP-NOTE-08, -10, -13, -14, -21, -22, -24, -25, -26, -27,
  -28, -29, -34, -35
- **Touches:** `apex/src/anim_panel/mod.rs`, `apex/src/notetracks/{view,mod}.rs`, Titanium `notes.rs` and
  `note_picker.rs`, `rust/budgets.toml`, new xanim Chase scenarios
- **Work:** most of the code is there, but no Chase scenario covers the xanim editor or the dock. NOTE-08/10/13/34/35
  have real gaps: the dock table's frame, scrolling the lanes and the note picker.
- **Difficulty:** Sonnet · **Deps:** none

### 20. Compare panel
- **Rows:** AP-DOCK-01, -02, -04, -05, -06, -07; AP-CMP-01, -08
- **Touches:** `apex/src/compare/{view,mod,model_tests}.rs`, `rust/scenarios/smoke/ap-cmp-compare.chase`
- **Difficulty:** Sonnet · **Deps:** none

### 21. Commands: availability, menus and wiring
- **Rows:** AP-CMD-01, -06, -12, -13, -15, -23, -24, -27, -28, -29, -31, -36, -37, -38, -43, -44, -47, -48, -49;
  AP-WIN-17, AP-CMD-51
- **Touches:** `apex/src/palette.rs` (`NOT_WIRED`), `apex/src/{workbench,commands,explorer}.rs`,
  `apex/src/dialogs/mod.rs` (reason and checked state), `apex/src/chrome/{mod,panes}.rs`,
  `apex/src/editor/{render,buttons,extensions}.rs`
- **Work:** four commands with no handler (Show all tabs, Show changed assets, Show assets with problems, Clear all
  filters), when commands are enabled and the reasons when they aren't, checked menu items, the F6 pane order with the
  preview, Inspector and xanim editor, and the Inspector's layout. CMD-51 is UI Automation Invoke for menu items,
  built in Titanium `menu.rs` and winx.
- **Difficulty:** Sonnet, Opus for CMD-51 · **Deps:** Palette and commands (in progress)

### 22. Boot, settings and exit
- **Rows:** AP-BOOT-05, -10, -14, -15, -20, -21; AP-SET-10, -11
- **Touches:** `apex/src/{main,workbench}.rs`, `apex/src/chrome/{mod,crash}.rs`, `apex/src/persist/{settings,mod}.rs`,
  winx `dll_dirs.rs`
- **Work:** startup order, the background posts after the first frame, the load status line, the exit sequence and
  settings restore. BOOT-05 (DLL directories) is Haiku.
- **Difficulty:** Sonnet · **Deps:** Robustness (in progress)
- **Human:** AP-BOOT-05 (a stray `dxgi.dll` never loads), AP-BOOT-10 (a real fatal panic, its box and the restore on the
  next launch), AP-SET-11 (first run with no `ui.json`)

### 23. Updates
- **Rows:** AP-UPD-02, -03, -06, -07, -08, -09, -10, -11, -12, -13, -15, -16, -17, -18, -20; AP-CMD-40
- **Touches:** `apex/src/chrome/updates_view.rs`, `apex/src/updates.rs`, Titanium `menu.rs` and `titlebar_parts.rs`,
  updates crate `io_tests.rs` and `state_tests.rs` (a local HTTP server), a Chase scenario with `GSCODE_UPDATE_FEED`
- **Work:** the view needs a menu item that stays open, its glyph and tooltip, and the 320 px flyout. The updater's
  download, checksum and failure paths need tests.
- **Difficulty:** Sonnet · **Deps:** none
- **Human:** AP-UPD-11, AP-UPD-16 (a real Install now, then relaunch), AP-UPD-17 (close with Install on close), AP-CMD-40
  (a real update check). The installer itself is outside this checklist and needs a human run.

### 24. Renderer and viewport host
- **Rows:** AP-RND-01, -02, -03, -04, -13, -18, -19, -23, -28, -30, -34, -35, -36, -37, -39, -40, -41, -42
- **Touches:** viewport `{host,thread,device}.rs` and `tests/host.rs`, `ap-render/src/{renderer,device,constants}.rs`,
  `ap-render/src/passes/{overlay,frame}.rs`, `ap-render/src/assets/{gpu_model,prepare,material}.rs`,
  `ap-render/src/shaders/{compiler,bindings,layout}.rs`, `ap-render/src/gpu/readback.rs`
- **Work:** most of it is tests on a WARP device. RND-28/30 check shader compiling and bindings, RND-40/41 the
  diagnostics and readback.
- **Difficulty:** Sonnet, Haiku for RND-40/41 · **Deps:** none
- **Human:** AP-RND-13 and AP-RND-42 (oracle renders against the BO3 install)

### 25. Data layer: install lookup and the watcher
- **Rows:** AP-DATA-01, -02, -29, -31, -32, -40, -42
- **Touches:** `ap-render/src/data/{mod,gdt_index}.rs`, `ap-render-data/src/assets/gdt.rs`, `ap-files/src/{sources,watcher}.rs`,
  `apex/src/persist/watch.rs`, `apex/src/workbench.rs`
- **Work:** DATA-01 (finding the data layer's root) isn't ported. Decide whether to port it or mark it not ported.
  Also re-indexing the watcher's batches and the startup load.
- **Difficulty:** Sonnet · **Deps:** Data-layer tests (in progress)
- **Human:** AP-DATA-32 (startup on the real install), AP-DATA-40 (the real `stocklib.exe`), AP-DATA-42 (the real
  `gdtdb.exe /update` after a save and after a clone)

### 26. Tests for code that exists: commands, palette and table
- **Rows:** AP-CMD-03, -09, -10, -14, -17, -18, -19, -20, -21, -22, -25, -26, -30, -32, -41, -42, -46; AP-PAL-01, -02, -03,
  -04, -06, -07, -08, -09, -13, -14, -15; AP-TBL-04, -13, -15, -16, -17, -18, -19, -20, -24, -25, -28, -29, -30, -31, -33;
  AP-EXT-01
- **Touches:** new `rust/scenarios/*.chase`, tests in `apex/src/{commands,palette}.rs`, `apex/src/table/model_tests.rs`,
  `ap-ext/tests/loader.rs`
- **Work:** the code is there. These rows need only a test or scenario each.
- **Difficulty:** Haiku or Sonnet · **Deps:** Palette and commands (in progress) for the PAL rows
- **Human:** AP-CMD-41 (with Radiant), AP-PAL-15 (live timing), AP-TBL-24

### 27. Tests for code that exists: field editors and editor panes
- **Rows:** AP-PROP-01, -02, -03, -05, -06, -08, -11, -13, -14, -15, -17, -18, -25, -26, -27, -29, -42, -43, -45, -46, -50,
  -52, -53, -54, -55, -58, -60, -61, -63, -64, -66, -70, -71; AP-EDT-02, -13, -14, -31, -33, -36, -43, -45, -46
- **Touches:** new `rust/scenarios/*.chase`, `apex/src/editor/{widgets,render,keys,form_tests,enablers,buttons}.rs`,
  `apex/src/chrome/panes.rs`, Titanium `props/*.rs`
- **Difficulty:** Sonnet · **Deps:** packages 4 and 7 (so the scenarios aren't rewritten)
- **Human:** AP-EDT-33, AP-EDT-36 (click paths), AP-EDT-43 (dragging the splitter)

### 28. Chase flows from the Shots checklist
- **Rows:** AP-SHOTS-18, -19, -20, -21, -22, -23, -24, -25, -26, -29, -30, -31, -34, -35, -36, -37, -38, -39, -40, -41, -42,
  -43, -44, -47, -48, -49, -50, -51, -52, -53, -54, -55, -56, -57, -58, -59, -60, -63, -64, -65, -70, -72
- **Touches:** `rust/scenarios/*.chase`, across `apex/src/{editor,explorer,tabs,dialogs,table,anim_panel,notetracks,preview,stock,chrome}`
- **Work:** the C# Shots runner itself isn't ported. Its flows are a checklist for cargo tests and Chase. Many of them
  close once packages 1 to 27 add their scenarios, so do this one last and count what's still missing.
- **Difficulty:** Sonnet · **Deps:** most of the packages above

### 29. Perf gates and render goldens
- **Rows:** AP-SHOTS-09, -10, -11, -12, -14, -27, -33, -66, -67, -68
- **Touches:** chase `src/{probe,main}.rs` (read `budgets.toml`, p95 slack, thread CPU), `rust/perf/*.chase`,
  `rust/budgets.toml`, xtask, `ap-render/tests` (offscreen readback), `ap-render/src/gpu/readback.rs`
- **Difficulty:** Opus · **Deps:** package 24 (readback)
- **Human:** AP-SHOTS-11 and AP-SHOTS-27 (need a real BO3 install)

### 30. Smoke, release and live-install runs
- **Rows:** AP-SHOTS-73, -74, -75, -76
- **Touches:** `rust/xtask` (smoke, release), `rust/scenarios/smoke`, `.github/workflows/build.yml`
- **Difficulty:** Sonnet · **Deps:** package 28
- **Human:** AP-SHOTS-73 and AP-SHOTS-74 (need a real BO3 install)

### 31. Windows conventions and theme that remain
- **Rows:** AP-THEME-09, AP-WIN-13, -15, -16, -18, -20
- **Touches:** `apex/src/chrome/{panes,mod}.rs`, Titanium `viewport_ui.rs` (a fixed palette for the chips)
- **Work:** the code is mostly done. What's left are human checks.
- **Difficulty:** Haiku · **Deps:** none
- **Human:** AP-WIN-13 (double-click, edge snap and Snap layouts on Windows 11), AP-WIN-15 (150% and 200% scaling and
  moving between monitors), AP-WIN-16 (closing with edits or a Stock copy running), AP-WIN-18 (side buttons and middle
  click), AP-WIN-20 (coming to the front over another app)

### 32. Kit gaps behind Apex's stopgaps
- **Rows:** none of their own: each is a Titanium component Apex draws from GPUI today, under an
  `#[allow(clippy::disallowed_methods)]` that titanium-lint (TI-ARCH-03) reports until it's gone
- **Touches:** titanium-kit `crates/titanium/src/{button,shell,primitives,field}.rs` and a new suggestion popup; then
  `apex/src/chrome/items.rs`, `apex/src/chrome/mod.rs` (`chrome_top_row`), `apex/src/editor/render.rs`
  (`header_texts`), `apex/src/explorer/suggest_view.rs`
- **Work:** four kit components, each with its story and rustdoc sections, then delete the stopgap:
  - `IconButton` with a Redo icon, and an amber (changed) text button: the title bar's Undo/Redo and the status
    bar's problems count and version (`chrome/items.rs`)
  - the top row keeping its trailing controls out of the window-drag area, so the command box needs no `occlude()`
    wrapper (`chrome/mod.rs`)
  - selectable read-only text in the Title and Caption styles: the asset header (`editor/render.rs`)
  - a suggestion popup that hangs from a text box without taking its focus (`explorer/suggest_view.rs`)
- **Difficulty:** Sonnet (Opus for the drag area) · **Deps:** a titanium-kit commit and a `rev` bump

## Checks only a human can do

An agent can't do these. Run them on a real machine once the package they belong to has landed.

- **Real BO3 install and its tools:** AP-SAVE-05, AP-SAVE-30, AP-SAVE-31 (APE and the linker read an Apex save),
  AP-DATA-32, AP-DATA-40, AP-DATA-42, AP-PREV-02, AP-PREV-20 (Dragon), AP-RND-13, AP-RND-42, AP-LIB-11, AP-CMD-41,
  AP-SHOTS-11, -27, -73, -74
- **DPI and monitors:** AP-WIN-15, AP-SHELL-31, AP-PREV-55
- **A real update and relaunch:** AP-UPD-11, AP-UPD-16, AP-UPD-17, AP-CMD-40. The installer also needs a human run.
- **Foreground rules and links from Radiant:** AP-BOOT-02, AP-BOOT-16, AP-LIB-15, AP-LIB-16, AP-WIN-20
- **Windows 11 chrome:** AP-SHELL-03, AP-SHELL-13, AP-SHELL-19, AP-WIN-13
- **Mouse side buttons:** AP-WIN-18, AP-EDT-06, AP-SHELL-29
- **Audio hardware:** AP-SND-07, AP-SND-11, AP-SND-21
- **Crashes and first run:** AP-BOOT-08, AP-BOOT-10, AP-SESS-08, AP-SET-11
- **Assistive tech:** AP-CMD-51 (Narrator or Inspect, and UI Automation Invoke still needs building), AP-TBL-34
- **Feel and looks:** AP-PREV-27, -31, -32, -41, -49, -71, AP-EDT-24, -33, -36, -43, AP-PROP-32, AP-PAL-15, AP-TBL-24,
  AP-WIN-16, AP-SHELL-22, AP-BOOT-05
