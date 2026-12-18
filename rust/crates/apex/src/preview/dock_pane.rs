//! The preview as a `titanium::dock` pane (AP-PREV-55): the right column's dock holds it, and its floating window is
//! the pop-out. The pane draws `DockView` (the preview's own header, subject picker and viewport), so it has no tab
//! strip of its own and shows through a hole.

use titanium::dock::{Pane, Panel, PanelEvent};
use titanium::prelude::*;

use super::{DockView, Hub};

pub(crate) struct PreviewPane {
    hub: WeakEntity<Hub>,
    view: Entity<DockView>,
    focus: titanium::actions::FocusHandle,
}

impl PreviewPane {
    pub(crate) fn new(hub: WeakEntity<Hub>, view: Entity<DockView>, cx: &mut Context<Self>) -> Self {
        PreviewPane { hub, view, focus: cx.focus_handle() }
    }
}

impl EventEmitter<PanelEvent> for PreviewPane {}

impl titanium::actions::Focusable for PreviewPane {
    fn focus_handle(&self, _: &App) -> titanium::actions::FocusHandle {
        self.focus.clone()
    }
}

impl Render for PreviewPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The dock focuses the pane it shows; drawn as a key scope, that focus stays inside the workbench's, so its
        // shortcuts (Ctrl+Shift+O among them) still reach it. A column, so the preview takes the pane's whole width
        // as it did in the column (its own card sets its height). In its own window the card sits 8 px in from the
        // window's edges, as the pop-out had it.
        let floating = self.hub.upgrade().is_some_and(|h| h.read(cx).floating);
        let column = vstack().fill().child(self.view.clone());
        key_scope("PreviewPane", &self.focus).child(if floating { column.pad(Space::S2) } else { column })
    }
}

impl Panel for PreviewPane {
    fn panel_name(&self) -> &'static str {
        "Preview"
    }

    /// Closing its floating window (the pop-out's close button) docks the preview again, unless Apex is closing
    /// (AP-PREV-55): the window took the pane with it, and the hub puts it back.
    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(hub) = self.hub.upgrade() else { return };
        cx.defer(move |cx| hub.update(cx, |h, cx| h.popout_closed(cx)));
    }
}

impl Pane for PreviewPane {
    fn tab(&self, cx: &App) -> Tab {
        Tab::new(self.hub.upgrade().map_or_else(|| "APEX — Preview".to_owned(), |h| h.read(cx).window_title(cx)))
    }

    fn holed(&self, _: &App) -> bool {
        true
    }

    fn tab_bar(&self, _: &App) -> bool {
        false
    }
}
