# Apex design passes

The log of the refinement passes that follow `design-direction.md`. Each pass captures the states in
`rust/scenarios/design/shots.sh` (23 states at 1100, 1600 and 2200 px wide in graphite, and at 1600 in light: 92
shots), lists the worst things found and records what was done. Shots are not kept in the repo.

## What the shots cover

Start screen, the asset list (open, hovered, filtered, no match), a weapon's form (at rest, a focused field, long
text, filtered, no match, Problems, Changed with nothing changed), Go to asset, the command list, a menu with its
submenu, New asset, Compare, an xmodel, a material, a key matrix, an xanim with its notetracks, a kick table, and six
tabs open.

Not covered yet: Settings, About, the update card, the stock library (index, clone, sounds), Publish and the other tool
windows, Uses / Used by / Family, the bulk bar, drag and drop, the crash and the "mod tools not found" screens, the
floating preview window, text sizes above 100 %, slate, midnight and treyarch, and an install of 10,000 assets or more.

## Pass 1 (2026-12-08): the ten worst, all fixed

| # | Found | Fix |
|---|---|---|
| 1 | Text boxes were 32 px and touched; every other editor was 28 px with gaps. Their fill was a different grey from a dropdown's. | titanium `TextBox` takes `ControlSize`'s height and text style and the `raised` fill. |
| 2 | Text with no style of its own drew at GPUI's 16 px: menus, pane headers, the session chip, status counts. | The window root sets Body; chrome buttons, menus and tooltips use the scale. |
| 3 | Eleven kit files set text in hand-written sizes (10.5, 11, 11.5, 12, 12.5, 13). | All moved to `Text` tokens. |
| 4 | A property filter that matched nothing left a blank pane: the extension's off line kept the list from being empty. | A form a filter empties gets no off line, so it says "No properties match the filter." |
| 5 | The notetracks table overflowed its panel: headers overlapped, cells were cut off. | The note list is at least 440 px; under 480 it shows Frame, Action and Parameters. |
| 6 | Key matrix values were cut through their first letter. | The tail shows after an ellipsis, measured from the square's width. |
| 7 | Tab titles were cut ("reloaa") and trimmed twice ("melee…......"). | Public Sans Italic is bundled, titles are measured at the size drawn, and a tab may be 264 px. |
| 8 | Filters: the Name box was narrower than the other three; "Search in" was smaller text and changed height. | One slot after every box; the row is Body and a control high. |
| 9 | The section rail marked no section when an asset opened. | The first section is current when nothing above it is a heading. |
| 10 | Start screen hints ran off the pane; the palette's selection moved its row 2 px; the view tabs were 24 px beside a 28 px filter; tabs sat 8 px in from the card's edge; a short window left the asset list two rows. | Hints wrap; the selection bar is always there; the view tabs are a control high; tabs start at the edge; the list keeps 210 px. |

## Pass 2: found and fixed

- A clicked group header in the asset list kept the keyboard's outline. The outline now shows only after a key moves the
  cursor.
- A 26-character tab title was still trimmed a second time at 248 px: the limit is 264.

## Pass 3: found and fixed

- Command list rows with no second line held their title above the row's centre. The second line is drawn only when
  there is one. Not confirmed in a shot: the command list did not open in the last capture.

## Left open, for a decision

- **The asset list's selection and its marks.** The selected row has a bar, a wash and an outline, and the problem and
  changed marks are boxed. Both are heavier than the direction wants, and both were made that way for low vision
  (issue #1). Changing them is a keep or cut.
- **Compare stays up when another asset is opened.** The tab strip then names one asset and the pane compares another.
- **The value column stops at 360 px** (AP-PROP-02), so a wide window has an empty right third.
- **The preview's messages** show raw errors ("no material could be built: …") in a plain box.
- **The command list's glyphs** are text characters of uneven weight.

## Checks run on the final build

- `cargo test -p titanium` and `cargo test -p apex`: pass (Apex 477).
- titanium-kit `tools/check.sh`: green (kit, lint, docs, Apex, Blackbird, Lidar).
- The ten UI smoke scenarios: nine pass as written. `ap-brw-explorer-flows` passes with its one native right-click
  removed: that step opens Windows' own menu, which waits for input whenever the test app is the foreground window.
  `ap-shell-layout` was updated for the Filters' new default (rows start off).
- Performance gates: not run. `cargo xtask perf` ran another checkout's binary, and the machine was busy.

## Pass 4 (2026-12-08): chrome, editor, Explorer, Start page and the xanim dock

Done beside a kit pass (titanium T-014 to T-018: deeper surfaces, whole-pixel type, radii 3/4/6/8/0, floating
elevation, vector type icons). Three things here go past `design-direction.md` at the owner's request and are the only
exceptions to "still": the row a jump lands on flashes once (the kit's 800 ms fade), a copy says "Copied" in the
editor's header for 1.2 s, and a clean save says "Saved" in the top row for 1.3 s. None takes or gives room.

| Area | Before | After |
|---|---|---|
| Top chrome | Title bar 40, top row 44; "No changes" always shown | Both 36. A centred "Search assets or commands… Ctrl+P" opens Go to asset. The session chip is drawn only with changes ("n unsaved" and Save) or just after a save ("Saved"). |
| Mark | The 48 px logo shrunk to 20: dark on dark | A mark drawn for 20 px (`crates/apex/assets/brand`, made by `tools/brand/make_mark.py`), a light head on dark themes and a dark one on light, and a low-contrast emblem for the Start page. |
| Left column | "Assets, Group" over a "GDT files" column header; pickers hanging outside the Filters' boxes; a 250 px empty Preview row while an xanim is open | One header naming the grouping; each picker inside its box; rows that are off are dimmer; the Preview row folds to its header while an xanim's editor holds the preview. |
| Editor | A 102 to 108 px header; view tabs as flat strings; rail and form with no line between; `[ Detail ]` in vector rows | An 84 px header of one height with or without a parent, identifiers in mono; counts with an amber dot on Changed and a rose one on Problems; a hairline beside the rail; `Detail`. |
| Start page | "Recent" and a wrapped line of key hints | The emblem, one line of what is loaded, Recent with type icons and the GDT at the right, and the five commands as rows that run them. The same frame while loading and with no install, so nothing moves. |
| Xanim dock | Loose readout text; a table header out of step with its cells | Play as the one filled control, a recessed zero-padded timecode, one column layout for header and rows, the kit's frame grid and playhead cap. The note count gives way under 800 px so Add note is never cut off. |
| Preview | "Preview This asset" as one phrase; raw error strings | The subject as its own compact picker; an error as a headline with its subject and the raw text behind Show details. |
| Type marks | Text characters | The kit's icons in the tree, the tabs, Recent and the palette (assets, properties, GDTs and the commands that have one). |

Left open: types with no icon of their own (attachment, weaponcamo, character, vehicle, zbarrier) keep their glyph;
a Checkbox label and a placeholder cannot be dimmed, so a Filters row that is off dims only its text; the asset name is
in the text face (the kit has no mono style at title size); `explorer.rs`'s `Explorer::new` is 102 lines against
clippy's 100 (it was before this pass).

Checks: `cargo test -p apex` 503 passed; `titanium-lint lint` no findings; shots at 1600 in graphite and light and at
1100 in graphite (start, list, weapon, unsaved, saved, filtered, problems, both palettes, a menu, New asset, an xmodel,
a material, an xanim).
