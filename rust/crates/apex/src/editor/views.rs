//! The editor's pieces drawn as views of their own, so a frame that changes one piece redraws that piece and reuses the
//! others from the last frame: a keystroke or the caret's blink in a field redraws the form, not the Inspector; typing in
//! the Explorer, the status bar or the preview redraws none of them.
//!
//! How GPUI caches decides the shape. A cached view's last frame is reused until the view is notified (a view notified
//! marks its ancestors too). A cached view that redraws redraws every cached view inside it, so caching pays only under a
//! view that is not cached itself. So the editor is not cached: it lays its pieces out every frame, which is cheap, and
//! the heavy pieces under it are (`cached_grow`, the Inspector's `cached_view_px`).
//!
//! What keeps a cached piece from going stale: each one follows the editor, so every `cx.notify()` on the editor redraws
//! it, exactly as when everything redrew; a piece's own events (a scroll, a hover, a keystroke in one of its fields)
//! notify the piece itself. A notify made while a frame is being drawn reaches only the next frame, so nothing here is
//! told to redraw from inside `render`.

use titanium::prelude::*;

use super::AssetEditor;

/// Which piece a [`PieceView`] draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Piece {
    /// The header and the toolbar (view tabs, filter). Not cached (its height is its content's), but a view, so the
    /// toolbar's relayout redraws it without telling the editor's followers.
    Header,
    /// The section rail and the form's rows (cached).
    Form,
    /// An xanim's properties panel in the right column (cached).
    Panel,
}

pub(super) struct PieceView {
    editor: WeakEntity<AssetEditor>,
    piece: Piece,
    _follow: Option<Subscription>,
}

impl PieceView {
    /// A piece of `editor`; a cached piece (`follow`) redraws whenever the editor is notified.
    pub(super) fn new(editor: &Entity<AssetEditor>, piece: Piece, follow: bool, cx: &mut Context<Self>) -> Self {
        let follow = follow.then(|| cx.observe(editor, |_, _, cx| cx.notify()));
        PieceView { editor: editor.downgrade(), piece, _follow: follow }
    }
}

impl Render for PieceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let piece = self.piece;
        let me = cx.entity().downgrade();
        match self.editor.upgrade() {
            Some(editor) => editor.update(cx, |e, cx| match piece {
                Piece::Header => e.header_piece(me, window, cx),
                Piece::Form => e.form_piece(cx),
                Piece::Panel => e.panel_piece(window, cx),
            }),
            None => vstack().into_any_element(),
        }
    }
}
