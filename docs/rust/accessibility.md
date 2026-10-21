# Windows accessibility (UI Automation) for the Rust port

Status: research, 17 Oct 2026; the first slice (WP0 to WP3, plus number-field SetValue from WP4) landed the same day.
See "What the first slice did" at the end.

## Summary

The premise that the Rust port "exposes nothing to Windows" is wrong. The pinned GPUI (`gpui-pre 0.3.9`, via
`gpui-kit =0.7.3`) already ships an AccessKit integration with a Windows UIA adapter, wired to the window's HWND. It is
switched on by default. A live UIA client reads a real tree from `target/debug/Apex.exe` today: menu bar buttons, the
Explorer tree, tabs, a property list with combo boxes, check boxes and edit fields, and a status bar. The Titanium kit
already sets roles, names and values on its components (110 `.role(...)` / `Role::` uses in `titanium-kit/crates`).

So options (a) and (b) are unnecessary and (c) is already done. The work is closing gaps in what is exposed, not
building a provider. The kit's Chase semantic registry (`.test_support()`) is a separate, parallel mechanism; it does
not feed AccessKit and does not need to.

## 1. What the pinned GPUI has

Versions from `rust/Cargo.lock`: `gpui-kit 0.7.3`, `gpui-base 0.7.3`, `gpui-component 0.7.3`, `gpui-pre 0.3.9` (with
`gpui-pre-windows 0.3.9`), `accesskit 0.24.1`, `accesskit_consumer 0.38.0`, `accesskit_windows 0.34.0`. The lock also
holds `gpui-fast 0.1.8`, which has the same design; gpui-kit's default features use gpui-pre.

Where it lives (cargo registry, `gpui-pre-0.3.9/src` unless stated):

- `_accessibility.rs`: the user guide (roles, IDs, actions, synthetic children). `window/a11y.rs`: the per-window
  `A11y` state, the tree build and the action dispatch.
- Tree build: each `Drawable::prepaint` pushes a node for every element that has both an `.id()` and a `.role()`. The
  AccessKit `NodeId` is derived from the `GlobalElementId` (ancestor ids composed), so ids must be stable and unique
  per frame. `window.rs` ~3673-3795 builds a `TreeUpdate` per frame and calls `platform_window.a11y_tree_update`.
- Activation is lazy: the tree is only built while an assistive client is connected (`a11y.is_active()`, set by
  `WM_GETOBJECT`). With no client the cost is nil. `Application::new_inaccessible` forces it off; nothing in the
  kit or Apex calls it.
- Windows adapter, `gpui-pre-windows-0.3.9/src/window.rs` 1080-1140 and `events.rs`: `a11y_init` creates
  `accesskit_windows::Adapter::new(hwnd, is_focused, action_handler)`; `WM_GETOBJECT` goes to
  `adapter.handle_wm_getobject`; `WM_ACTIVATE` goes to `update_window_focus_state`; tree updates go through
  `update_if_active` and then `events.raise()` (the borrow is released first to survive re-entrant `WM_GETOBJECT`).
- Actions in: `Click` (calls the click listeners at the node's bounds), `Focus`, `Blur`, and anything registered with
  `.on_a11y_action(AccessibleAction::X, ...)`. A node advertises `Click` only if it has click listeners, `Focus` if it
  tracks a focus handle. `Window::debug_a11y_tree_json()` dumps the tree for tests.
- Focus: the focused element's node id is reported as the tree's focus; a focused element with no id+role logs
  "a11y: focused element has no accessibility node" once per focus change.

Observed with a UIA client against the debug build (PowerShell `UIAutomationClient`, ~8 s after launch):

- `Zed::Window` root, 107 elements. MenuBar, 6 menu buttons with InvokePattern, Edit with ValuePattern, Tree
  "Explorer", rows as DataItem with Invoke, Tab and TabItem (SelectionItem), a close Button per tab, ListItems
  (SelectionItem), ComboBoxes (Selection, Value, ExpandCollapse), CheckBoxes (Toggle), ScrollBar (Value), StatusBar.
- Opening File through UIA Invoke worked; the popup appears as a `Menu` in the same HWND's tree, and it takes focus
  (`FocusedElement` became the Menu).
- The app has no child HWNDs. The 3D preview is a DirectComposition visual inside the GPUI window (`viewport`
  `compose.rs`), and the floating preview is a second GPUI window owned by the main one (`apex/src/preview/window.rs`),
  so it gets its own adapter automatically.

Upstream Zed: GPUI gained AccessKit support in Zed itself (the 0.3.9 snapshot has the module and docs; a GitHub search
of `zed-industries/zed` for "accesskit" returns 23 issues/PRs, with merged follow-ups such as "gpui: add aria_current
builder and AccessKit node propagation", October 2026). I did not check the Zed changelog for a shipped release or for
what has changed since the 0.3.9 snapshot. A web search found nothing useful, so confirm before relying on it.

## 2. Options, ranked

| | Option | Effort | Completeness |
|---|---|---|---|
| 0 | **Use the built-in GPUI AccessKit and fix gaps** (recommended) | Small to medium | High for controls; custom-drawn surfaces need work |
| c | Upgrade gpui-kit/gpui-pre | Small if a newer pin exists, but a kit-wide churn (`=0.7.3` is pinned in two repos) | Only worth it for specific fixes below |
| a | A second AccessKit adapter driven from the kit's semantic registry | Large, and it would fight the existing one | Equal at best; the registry has no actions, no stable AccessKit ids, and `test-support` is compiled out of release |
| b | Hand-written UIA provider (`windows` crate) | Very large (IRawElementProviderFragment trees, events, patterns, threading) | Equal at best; this is what AccessKit already is |

Why (a) and (b) lose: a second adapter on the same HWND would need its own `WM_GETOBJECT` handling that collides with
GPUI's, and (b) re-implements `accesskit_windows`. Neither reaches anything the built-in path can't. (a) has one real
use: the registry knows things AccessKit lacks (component kind, disabled reason). That belongs in `help_text` /
description on the AccessKit node, set by the same Titanium components, not in a second tree.

## 3. Gaps found (what the work packages fix)

1. **Menu items have no Invoke.** `gpui-component 0.7.3` `menu_item.rs` calls `.aria_selected(self.selected)` on every
   item (always `Some`), and `accesskit_consumer::Node::is_invocable` requires `is_selected().is_none()`. So items get
   no Invoke, and `MenuItem` gets no SelectionItem either, so they expose no action at all. Probe: `Save all`,
   `Exit`, `New GDT…` in the File menu all return "Unsupported Pattern" for Invoke. This is the real cause behind
   AP-CMD-51 (context menus use the same popup menu). Fix needs a one-line change (do not set `aria_selected` on
   menu items; the highlight is not a selection) in a vendored/patched `gpui-component`, or a Titanium menu item that
   does not use `MenuItemElement`.
2. **Window has no name.** Root `Window` Name is empty (`window.set_window_title` is what feeds it; Apex uses a custom
   title bar). Give the window a title ("Apex", plus the asset when helpful). Same for the preview window.
3. **Some buttons/radios have no pattern.** `More actions` (32 px menu trigger), the `Show` segmented group's
   RadioButtons (All / Set / Changed / Problems) and `No changes` show no Invoke or SelectionItem. The first is likely
   a trigger using `on_mouse_down`; radios set `aria_selected` and only non-selected ones get `on_click`, and
   `RadioButton` + selected state yields no pattern in `accesskit_windows`. Needs a per-component audit.
4. **Check boxes are named by their state.** The CheckBoxes in the property list are named "Off"; the real label is a
   sibling `Text` (which is also exposed with a bogus InvokePattern, from a label that focuses its field). Set
   `aria_label` from the row name and mark labels `Role::Label` without click.
5. **Field values via assistive tech.** AP-PROP-10 says `gpui-kit` doesn't route a `SetValue` action. The GPUI hook is
   `on_a11y_action(AccessibleAction::SetValue, ...)` on the number field; add it in Titanium's field editors.
6. **Focus.** With nothing focused the UIA focus is the window. Per-control focus works for popups (the Menu took
   focus). Audit that every focus handle in Titanium belongs to an element with id+role; watch for the
   "no accessibility node" log lines.
7. **No AutomationId.** UIA clients that script Apex (Inspect, UIA tests, and the old Shots-style checks) can't pick
   elements by id. `accesskit` has `author_id`; GPUI 0.3.9 doesn't set it. Names are the only handle unless GPUI is
   patched.
8. **The viewport is opaque.** The DirectComposition preview has no node. Add one `Role::Image` (or `Canvas`) node
   named "Preview" with a state description inside the preview pane element.
9. **Custom-drawn surfaces** (the data table cells, AP-TBL-34, the code/log views, and the palette rows) need an audit.
   Cells are named "<column>: <value>" in the registry; check the AccessKit tree says the same, and add synthetic
   children (`a11y_synthetic_children`) for any canvas-drawn text.
10. **Live regions.** The status line and banners (AP-WIN-05) need `aria_live`; AccessKit 0.24 supports `Live::Polite`
    and `Assertive`, GPUI exposes them as aria builders; verify they raise UIA notification events.

Not a risk after all: DirectComposition holes (AccessKit works on the HWND's UIA provider, independent of rendering),
and a separate preview HWND (it is a second GPUI window with its own adapter).

Real risks: frame cost while a client is connected (the tree is rebuilt every frame; measure with Narrator running and
a large Explorer, which already virtualises, so only on-screen rows should appear: 107 elements at startup); duplicate
`GlobalElementId`s silently drop nodes in release (rows built from `text!` in loops); and the Chase registry and
AccessKit names drifting apart (add a T2 test that compares them).

## 4. Work packages

Sizes: S under half a day, M a day or two, L several days.

| # | Package | Size | Notes |
|---|---|---|---|
| WP0 | **Harness**: a Chase verb or test helper that dumps the AccessKit tree (`debug_a11y_tree_json`) for a screen, plus a small script that drives UIA (Invoke, Toggle, Value) against a launched build. Corrects AP-CMD-51 and AP-PROP-10 text in `parity.md` | S | The PowerShell probe used here is the starting point |
| WP1 | Window titles (main and preview) | S | Gap 2 |
| WP2 | Menu item Invoke: patched or replaced menu item; covers app menu, tab menu, editor menu and context menus (AP-CMD-51) | M | Gap 1; decide patch vs. replacement in the kit |
| WP3 | Button/radio/segmented audit: every Titanium button, toggle, segmented control and menu trigger gets the right pattern (Invoke, Toggle, SelectionItem, ExpandCollapse for triggers) | M | Gap 3, 4 |
| WP4 | Field editors: labels on check boxes/switches, SetValue on number and text fields, Value on combo boxes, read-only flags (AP-PROP-10) | M | Gaps 4, 5 |
| WP5 | Focus audit: every focusable has id+role; focus order; focus moves announced when panes and dialogs open and close | M | Gap 6 |
| WP6 | Custom surfaces: tables/cells (AP-TBL-34), palette rows, tab strip, log view, viewport node | L | Gaps 8, 9 |
| WP7 | Live regions for the status line, banners, toasts (AP-WIN-05) | S | Gap 10 |
| WP8 | Chase T2 test per screen: AccessKit tree vs registry; cargo tests for roles/names | M | Keeps drift out |
| WP9 | Human pass with Narrator and NVDA over the main flows; fix what reads badly | M | Cannot be automated |
| WP10 | Optional: AutomationId through a GPUI patch; measure frame cost with a client attached | M | Gap 7 |

Minimum useful first slice (about 3 days): WP0, WP1, WP2, and the WP3 subset for plain buttons, menu triggers and
toggles. That gives a working screen-reader path through the menu bar, the app menu, tabs, dialogs' buttons and
context menus, with a way to test it. Focus and names mostly already work; the slice mainly adds Invoke for menu items,
a window name, and the tests that keep it that way. WP4 and WP6 follow, since property editing and the tables are the
bulk of the use.

## 5. Parity row corrections to make

- AP-CMD-51: "no UI Automation provider" should read: the provider exists (GPUI AccessKit); context-menu items lack
  Invoke because `gpui-component`'s `MenuItemElement` sets `aria_selected`.
- AP-PROP-10: the spin-button/Value claim holds; SetValue needs `on_a11y_action(SetValue)` in Titanium (the kit can
  register it), not a change to gpui-kit.

## 6. What the first slice did

Run it: `cargo xtask a11y` (needs `APEX_TEST_BO3`; `--dump [--out FILE]` prints the UIA tree, `--act invoke|toggle|select|
setvalue --target NAME` drives one element). It launches Apex only through `chase launch app --fresh` on the scratch
fixture, runs `scenarios/extended/a11y-open.chase`, attaches `xtask/a11y/uia.ps1` to that pid by window handle, and quits through
`chase quit`. The check fails (exit 1) when a window has no name, an enabled button has no pattern, a check box is named
by its state, a radio button has no SelectionItem, a menu-bar menu item has no Invoke, invoking an item does not close
its menu, or SetValue does not reach a number field.

- WP0 harness: done. The pop-out is found by process id and window handle (UIA's desktop children missed it).
- WP1 window titles: the titles were already set on both windows (the main window reads "<asset> - Apex", the pop-out
  "<asset> - APEX Preview"); the check keeps them so. Gap 2 above was a probe made before the first title sync.
- WP2 menu item Invoke: **needed a patch.** `MenuItemElement` is crate-private inside gpui-component's `PopupMenu`, and
  the `aria_selected` call is in its `render`; nothing in Titanium can reach it. `rust/vendor/gpui-component` is the
  0.7.3 release with a documented change (PATCH.md), wired by `[patch.crates-io]`: no `aria_selected` on menu items, a
  click action on submenu items (they opened only on hover or arrow keys), and the name "Clear" on an input's clear
  button. Blackbird is unaffected until it adds the same patch.
- WP3 buttons: the empty-handler trick. A trigger that opens on a mouse press (Kit's dropdown menu and popover) has no
  click listener, so its node has no Click and UIA offers no Invoke; GPUI's own Click fallback presses the node's
  centre, which is exactly what opens it. An empty `on_click` on the trigger makes the node advertise Click. Applied in
  Titanium to `MenuButton`, `SplitButton`, `FlyoutButton`, `UpdateChip`, `OverlayChip`, the reference field's buttons and
  the number field's step buttons. The caption buttons and the hold button (Fire) got `on_a11y_action(Click)` that
  minimizes, maximizes or closes, or fires once. `Segmented` and the channel pills set `aria_toggled` beside
  `aria_selected`, because SelectionItem for a radio button comes from the toggled state. The dead "No changes" chip is a
  disabled button.
- WP4 (part): `Checkbox::accessible_name` and `TextField::accessible_name` (additive) name the property list's check
  boxes and text fields by the property ("Do Not Damage Owner") instead of "On" or "Off" and "". Chase selectors for them
  follow: `role:checkbox "Enabled" | checked`. `ScrubNumber` handles SetValue (AP-PROP-10).

Found on the way, not fixed:

- GPUI 0.3.9 has no `aria_disabled`, so a disabled Titanium control is enabled to UI Automation (and has no pattern).
  The harness skips a short list of names known to be disabled in its state and any name Chase's tree marks disabled.
  A real fix is a GPUI patch (WP10) or `aria_description` carrying the reason (AccessKit's description is not
  UIA HelpText on Windows, so it would need checking).
- Property row labels expose a bogus Invoke and an empty name (a label with a click that focuses its field).
- Separators in popup menus are `MenuItem`s with no name.
- Right-click menus use the same popup but the harness does not open one yet.

## 7. Low vision (issue #1, 21 Oct 2026)

Everything above is about screen readers. Issue #1 came from a user with low vision, which nothing had checked:
neighbouring panes differed by 1.05 to 1.10:1, pane edges were 1.24 to 1.49:1, the changed mark was a 6 px dot the
same size and shape as the type dot, and the selected row was a 15% tint (1.14:1 in Light).

Done:
- A high-contrast theme: Midnight (View › Theme › High contrast) has near-black neutral surfaces, every hairline and
  pane edge at 4.8:1 or more, and near-white text. A Windows dark contrast theme picks it. The other themes keep
  their own look. Raising every theme to 3:1 overfit them, so it was undone. `brand-kit check`: 0 errors.
- Signals with shape as well as colour: type glyphs, ↳ for derived, outlined changed (dot) and problem (vector
  triangle) chips with counts, and a selection outline as well as the tint.
- Windows contrast themes: `winx::accessibility::contrast_colors` and `titanium::theme::set_contrast` draw with the
  user's own system colours. `APEX_HIGH_CONTRAST=1` stands in for High Contrast Black in a test run.

- Text size: View › Text size (100 to 150%) and Ctrl+= / Ctrl+- / Ctrl+0 zoom the whole UI on top of Windows' scale,
  as a higher DPI would: text, controls, hit areas and window sizes together, crisp, live on every open window. It
  lives in the patched Windows platform (`rust/vendor/gpui-pre-windows`, `gpui_windows::zoom`), because Titanium
  sizes everything in fixed pixels and GPUI's own `set_scale_factor` exists only in test builds.

Open:
- Windows' "Make text bigger" (Accessibility › Text size) isn't followed yet. It could feed the same zoom.
- A contrast test across every theme for edges, selection and marks (`brand-kit check` covers the tokens, not the
  composition).
