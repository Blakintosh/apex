# Apex patch to gpui-component 0.7.3

This folder is the crates.io release of gpui-component 0.7.3 with one change, wired in by `[patch.crates-io]` in
`rust/Cargo.toml`.

- `src/menu/menu_item.rs`: `MenuItemElement` no longer calls `.aria_selected(self.selected)`. GPUI writes any aria
  selected state into the AccessKit node, and AccessKit (`Node::is_invocable`) gives Invoke only to nodes with no
  selected state, so every popup-menu item (app menu, tab menu, context menus) had no action for UI Automation
  (AP-CMD-51). The keyboard highlight is a highlight, not a selection, so nothing is lost.
- `src/input/clear_button.rs`: the clear (x) button inside an input gets the accessible name "Clear" (it had none).
- `src/menu/popup_menu.rs`: a submenu item gets a click handler that selects it (which opens it), so it has an action for UI Automation; it had none (opening was hover and arrow keys only).

Remove the folder and the patch when gpui-component stops setting it. `tests/` and `Cargo.toml.orig` were dropped.
