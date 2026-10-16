//! The stock helper's path (AP-LIB-01, AP-LIB-05): "Install" on the offer card and in Components. The helper has no
//! release feed yet, so as in 0.4.4 "Install" does not download anything: it points Apex at a `stocklib.exe` that is
//! already on this machine, and the library is read again with it. Leaving the path empty goes back to looking in the
//! usual places (`STOCKLIB_PATH`, then `<BO3>\bin\stocklib`).

use ap_stock::{StockEnv, StockLibrary};
use titanium::prelude::*;

use super::Stock;

/// What the panel says first.
pub const INTRO: &str = "The BO3 Mod Tools stock helper (stocklib.exe) reads the game's own fastfiles so Apex can search them and copy any of them into a map. There is no download for it yet: point Apex at the stocklib.exe you have.";

struct Panel {
    stock: Entity<Stock>,
    path: Entity<TextInput>,
    error: Option<SharedString>,
    browse: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl Panel {
    /// Checks the path the way 0.4.4 did: nothing goes back to the usual places, a path that holds no stocklib.exe is
    /// refused in the panel, a good one is kept at once and the library read again with it.
    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let typed = self.path.read(cx).value().trim().trim_matches('"').to_owned();
        if typed.is_empty() {
            self.stock.update(cx, |s, cx| s.use_helper(None, cx));
            return true;
        }
        let bo3 = self.stock.read(cx).bo3.clone();
        let Some(found) = StockLibrary::locate(bo3.as_deref(), Some(&typed), &StockEnv::default()) else {
            self.error = Some("There is no stocklib.exe at that path.".into());
            window.refresh();
            return false;
        };
        let shown = found.to_string_lossy().into_owned();
        self.stock.update(cx, |s, cx| {
            s.use_helper(Some(&shown), cx);
            cx.emit(super::Note(format!("Using the stock helper at {shown}")));
        });
        true
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pick = titanium::app::pick_file("Choose stocklib.exe".into(), cx);
        self.browse = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(file) = pick.await {
                this.update_in(cx, |this, window, cx| {
                    let text = file.to_string_lossy().into_owned();
                    this.path.update(cx, |input, cx| input.set_value(text, window, cx));
                    this.error = None;
                    window.refresh();
                })
                .ok();
            }
        }));
    }
}

/// Opens the helper panel over `window`.
pub fn open(window: &mut Window, cx: &mut App) {
    let Some(stock) = Stock::get(cx) else { return };
    if titanium::overlay::is_dialog_open(window, cx) {
        return;
    }
    let current = crate::persist::settings::snapshot(cx).stocklib_path.clone().or_else(|| {
        stock.read(cx).library.exe_path().map(|p| p.to_string_lossy().into_owned())
    });
    let panel = cx.new(|cx| {
        let path = cx.new(|cx| text_input("Path to stocklib.exe", window, cx));
        if let Some(current) = current {
            path.update(cx, |input, cx| input.set_value(current, window, cx));
        }
        let typed = cx.subscribe(&path, |this: &mut Panel, _, event: &TextInputEvent, cx| {
            if matches!(event, TextInputEvent::Change) && this.error.take().is_some() {
                cx.notify();
            }
        });
        Panel { stock, path, error: None, browse: None, _subs: vec![typed] }
    });
    let focus = panel.read(cx).path.clone();
    window.defer(cx, move |window, cx| focus.update(cx, |i, cx| i.focus(window, cx)));
    titanium::overlay::open_dialog(window, cx, move |_, cx| {
        let p = panel.read(cx);
        let this = panel.clone();
        let go = panel.clone();
        let body = vstack()
            .gap(Space::S3)
            .child(text(Text::Body, INTRO).fg(Fg::Muted))
            .child(
                Field::new(
                    "stocklib.exe",
                    hstack()
                        .gap(Space::S2)
                        .align(Align::Center)
                        .child(vstack().grow().child(TextField::new(&p.path).mono()))
                        .child(
                            Button::new("stock-helper-browse", "Browse…")
                                .size(ControlSize::Compact)
                                .on_click(move |_, window, cx| this.update(cx, |s, cx| s.browse(window, cx))),
                        ),
                )
                .error(p.error.clone()),
            );
        DialogSpec::new("Stock helper", body, Verb::new("Use this helper"), move |window, cx| {
            if go.update(cx, |s, cx| s.accept(window, cx)) {
                titanium::overlay::close_dialog(window, cx);
            }
            window.refresh();
        })
        .width(Width::Dialog560)
    });
}
