# Apex design direction

Written 2026-12-08, before the refinement passes. It says how Apex should feel, what it is measured against and what
it deliberately does not do. The passes and their evidence are logged in `design-passes.md`.

## How it should feel

Apex is a bench instrument. A modder opens a weapon with 1,300 properties, changes four of them and saves. The window
should feel like a well-made measuring tool: still, exact, and quiet until something needs attention.

- **The values are the content.** A value that is set reads at full strength. An empty field, a label and the chrome
  around them recede. Opening an asset, the eye should land on what is set and what is wrong, not on a grid of boxes.
- **One rhythm.** Every row of the form sits on the same pitch, whatever control it holds. Every pane header is the
  same height. Edges that line up in the layout line up on screen, to the pixel.
- **One accent, used for "you are here".** The current tab, the current row, the focused field. A problem is rose, a
  change is amber, and neither appears unless there is one.
- **Still.** Nothing moves when data arrives, a state changes or the pointer passes over. Only things that float
  (menus, dialogs, tooltips) animate, and only on the way in.
- **Familiar.** The layout is APE's: Preview, asset list and Filters down the left, the open assets on the right. A
  mod tools user should recognise where everything is before noticing that it looks better.

## References

| Reference | What Apex takes from it |
|---|---|
| **Linear** | Density without clutter: one text size doing most of the work, hierarchy from weight and tone, hairlines for structure, a selection that is one quiet wash, and every action reachable from the keyboard. |
| **Stripe Dashboard** | Form rigour: labels and values on a strict grid, controls of one height, monospace for identifiers and numbers, states (error, disabled, read-only) that are distinct at a glance. |
| **Things 3** | Calm and completeness: every empty, loading and overflow state is designed, never left to the default, and nothing on screen is louder than it needs to be. |

## What Apex deliberately does not do

- **No layout changes away from APE.** Panes stay where APE puts them. No features are cut or added in these passes.
- **No rounded cards, gradients, glows or shadows on anything that doesn't float.** Panes are square and meet at
  hairlines; only controls keep 2 px corners (titanium's geometry, Datum D-016).
- **No heading typeface and no decoration.** Public Sans for text, Source Code Pro for data, one accent per theme.
- **No motion on content.** No skeleton shimmer, no row slide-ins, no animated counters. Loading is a still state.
- **No confirmation dialogs for things undo can reverse.**
- **No colour that carries meaning alone**, and no icon without a name.
- **No one-off values.** Every length, size, radius and colour is a titanium token; a gap in the kit is fixed in the
  kit.

## Tokens

The tokens exist before any of this work: `titanium/tokens/themes.json` (colour roles, five themes, from
`brands/bo3-mod-tools` in the Datum design system) and `titanium/src/tokens.rs` (`Space`, `Radius`, `ControlSize`,
`Text`, `Width`, `motion`). The kit's lint bans raw lengths and colours in app code. Where a pass finds a missing
token or a component drawing the wrong one, the fix goes in the kit.

## How a pass is judged

Each pass captures every screen and state it covers at three window widths, in a dark and the light theme, and lists
the ten worst things as a hostile senior designer would. A pass is done when all ten are fixed and re-captured. The
work stops when a pass finds nothing worse than a nitpick, and not before three passes.
