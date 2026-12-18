//! `asset://` links (AP-LIB-13..18, AP-BOOT-01..04): Radiant's asset hyperlinks. A start with links hands them down a
//! per-user, per-session named pipe to the Apex that is running and exits; a plain start opens its own window. Links
//! that arrive while the GDTs are loading wait for the load; taking one brings the window to the front. The parsing is
//! `ap_model::link`, the pipe `ap_files::links`.

use ap_model::link::{AssetLink, is_link};
use ap_model::record::RecordId;
use ap_stock::StockHit;
use titanium::prelude::*;

use crate::guard::GuardedSpawn as _;
use crate::workbench::Workbench;

/// The kinds a link without a type searches the stock index by.
pub const LINK_KINDS: [&str; 6] = ["xmodel", "material", "image", "weapon", "xanim", "attachmentunique"];

/// The pipe this user's Apex in this Windows session listens on.
pub fn pipe_name() -> String {
    // A development run (the Chase harness) names its own pipe, so it never meets the Apex the user is running.
    if let Some(name) = std::env::var("APEX_LINK_PIPE").ok().filter(|n| !n.is_empty()) {
        return name;
    }
    let user = std::env::var("USERNAME").unwrap_or_default();
    ap_files::links::pipe_name(&user, winx::processes::session_id().unwrap_or(0))
}

/// The links among the command line's arguments (anything that starts with `asset://`, well-formed or not).
pub fn links_in(args: impl IntoIterator<Item = String>) -> Vec<String> {
    args.into_iter().filter(|a| is_link(a)).collect()
}

/// A start with links hands them to the running Apex; true when one took them and this process should exit
/// (AP-LIB-15). The running Apex is allowed to come to the front first: this process got the click.
pub fn forward(links: &[String]) -> bool {
    ap_files::links::try_forward(links, &pipe_name(), || {
        winx::foreground::allow_set_foreground_any();
    })
}

/// The alert for a link that isn't one (AP-LIB-17).
pub fn malformed(link: &str) -> String {
    format!("Apex can't open '{link}': an asset link is asset://<name>.<type>, e.g. asset://ar_standard.bulletweapon.")
}

/// What opening a link finds nothing for (AP-LIB-18), by whether the stock library is installed and indexing.
pub fn not_found(link: &AssetLink, stock_present: bool, indexing: bool) -> String {
    if stock_present && indexing {
        format!("{} isn't in the loaded GDTs, and the stock library is still being indexed. Open the link again when it is done.", link.name)
    } else if stock_present {
        if link.type_name.is_empty() {
            format!("There's no asset named {} in the loaded GDTs or the stock library.", link.name)
        } else {
            format!("There's no {} named {} in the loaded GDTs or the stock library.", link.type_name, link.name)
        }
    } else if link.type_name.is_empty() {
        format!("There's no asset named {} in the loaded GDTs.", link.name)
    } else {
        format!("There's no {} named {} in the loaded GDTs.", link.type_name, link.name)
    }
}

/// Why a copy link can't be offered.
pub fn clone_unavailable(indexing: bool) -> &'static str {
    if indexing {
        "The stock library is still being indexed. Open the link again when it is done."
    } else {
        "The stock library isn't available, so Apex can't offer a copy of a shipped asset."
    }
}

/// What a copy link says when the game ships no such asset.
pub fn not_shipped(link: &AssetLink) -> String {
    if link.type_name.is_empty() {
        format!("The game doesn't ship an asset named {}.", link.name)
    } else {
        format!("The game doesn't ship a {} named {}.", link.type_name, link.name)
    }
}

/// The app's end of the pipe, held for its lifetime; `exit.rs` stops it first on the way out (AP-BOOT-21).
pub struct LinkHold(pub ap_files::links::LinkListener);

impl titanium::actions::gpui::Global for LinkHold {}

/// The links waiting for the GDTs, and whether they have loaded.
#[derive(Default)]
pub struct Links {
    /// The main window, to bring forward and open links in (its root is a wrapper, so it is kept, not looked for).
    pub(crate) window: Option<titanium::actions::gpui::AnyWindowHandle>,
    pending: Vec<String>,
    ready: bool,
    drain: Option<Task<()>>,
    /// Lookups in the stock index in flight, one per link: a later link must not cancel an earlier one.
    finds: Vec<Task<()>>,
}

impl Links {
    /// A link came in: it waits for the load.
    fn push(&mut self, link: String) {
        self.pending.push(link);
    }

    /// The GDTs are in.
    fn mark_ready(&mut self) {
        self.ready = true;
    }

    /// The links that may open now, in the order they came: none until the GDTs have loaded (AP-LIB-16).
    fn take_ready(&mut self) -> Vec<String> {
        if self.ready { std::mem::take(&mut self.pending) } else { Vec::new() }
    }
}

/// What a link asks for, worked out against the loaded GDTs (AP-BOOT-18).
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Not an `asset://<name>.<type>` link.
    Malformed,
    /// The copy dialog on the shipped asset (`?stock=clone`).
    Clone(AssetLink),
    /// A loaded asset of that name (and type, if the link has one).
    Local(RecordId),
    /// Nothing loaded: look in the stock library.
    Stock(AssetLink),
}

/// Decides what `link` opens. A link with a type wants that type (or its weapon family); one without wants any asset
/// of the name.
pub fn classify(link: &str, store: &ap_model::store::AssetStore) -> Outcome {
    let Ok(parsed) = AssetLink::parse(link) else { return Outcome::Malformed };
    if parsed.stock_clone {
        return Outcome::Clone(parsed);
    }
    let found = store.find_typed(&parsed.type_name, &parsed.name);
    // find_typed falls back to any asset of the name.
    let local = found.filter(|&id| {
        parsed.type_name.is_empty() || {
            let ty = store.record(id).type_name();
            ty.eq_ignore_ascii_case(&parsed.type_name)
                || (parsed.type_name.eq_ignore_ascii_case("weapon") && ap_model::store::is_weapon_type(ty))
        }
    });
    match local {
        Some(id) => Outcome::Local(id),
        None => Outcome::Stock(parsed),
    }
}

impl Workbench {
    /// A link arrived (a later start's, or this start's own): it opens now, or once the GDTs have loaded.
    pub(crate) fn receive_link(&mut self, link: String, cx: &mut Context<Self>) {
        self.links.push(link);
        self.schedule_links(cx);
    }

    /// The GDTs are in (or there are none to wait for): open the links that came meanwhile.
    pub(crate) fn links_ready(&mut self, cx: &mut Context<Self>) {
        self.links.mark_ready();
        self.schedule_links(cx);
    }

    /// Links open with a window in hand, one turn later: they arrive on a task and from inside the load.
    fn schedule_links(&mut self, cx: &mut Context<Self>) {
        if self.links.pending.is_empty() {
            return;
        }
        let Some(handle) = self.links.window else { return };
        let this = cx.entity();
        self.links.drain = Some(cx.spawn(async move |_, cx| {
            handle
                .update(cx, |_, window, cx| {
                    // Taking a link brings the window to the front, however it ends.
                    window.activate_window();
                    this.update(cx, |this, cx| this.open_pending_links(window, cx));
                })
                .ok();
        }));
    }

    fn open_pending_links(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for link in self.links.take_ready() {
            self.open_link(&link, window, cx);
        }
    }

    /// Opens the asset a link names: a loaded one, else the shipped one of that name; `?stock=clone` opens the copy
    /// dialog on the shipped asset (AP-LIB-14, AP-LIB-18).
    pub(crate) fn open_link(&mut self, link: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else {
            match AssetLink::parse(link) {
                Ok(parsed) => self.notice(not_found(&parsed, false, false), cx),
                Err(_) => self.notice(malformed(link), cx),
            }
            return;
        };
        match classify(link, &document.read(cx).store) {
            Outcome::Malformed => self.notice(malformed(link), cx),
            Outcome::Clone(parsed) => self.find_stock_for(parsed, true, window, cx),
            Outcome::Local(id) => self.opened_from_link(id, window, cx),
            Outcome::Stock(parsed) => self.find_stock_for(parsed, false, window, cx),
        }
    }

    fn opened_from_link(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        self.open_asset(id, false, window, cx);
        // The tree shows it too when the search lets it; a hidden one stays hidden (Show in tree asks).
        if let Some(row) = self.explorer.update(cx, |e, cx| e.reveal_if_listed(id, cx)) {
            self.tree_scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        let name = self.document.as_ref().map(|d| d.read(cx).store.record(id).name().to_owned()).unwrap_or_default();
        self.set_note(format!("Opened {name} from a link").into(), cx);
    }

    /// Looks the link's asset up in the stock index (off the UI thread) and opens it.
    fn find_stock_for(&mut self, link: AssetLink, clone: bool, window: &mut Window, cx: &mut Context<Self>) {
        let stock = self.stock_ui.stock.clone();
        let present = stock.as_ref().is_some_and(|s| s.read(cx).can_ask());
        let indexing = stock.as_ref().is_some_and(|s| s.read(cx).state() == ap_stock::StockState::Indexing);
        let db = stock.as_ref().filter(|s| s.read(cx).searchable()).and_then(|s| s.read(cx).library.db());
        let Some(db) = db else {
            self.notice(if clone { clone_unavailable(indexing).to_owned() } else { not_found(&link, present, indexing) }, cx);
            return;
        };
        let kinds: Vec<String> = LINK_KINDS.iter().map(|k| (*k).to_owned()).collect();
        let (name, type_name) = (link.name.clone(), link.type_name.clone());
        let found = cx.guarded_spawn(move || db.find(&type_name, &name, &kinds).ok().flatten());
        let task = cx.spawn_in(window, async move |this, cx| {
            let hit: Option<StockHit> = found.await.flatten();
            this.update_in(cx, |this, window, cx| {
                let Some(hit) = hit else {
                    this.notice(if clone { not_shipped(&link) } else { not_found(&link, present, indexing) }, cx);
                    return;
                };
                let Some(id) = this.open_stock_hit(&hit, false, window, cx) else { return };
                this.set_note(format!("Opened {} from a link", link.name).into(), cx);
                if clone {
                    this.open_clone(id, Some(link.map.clone()), window, cx);
                }
            })
            .ok();
        });
        self.links.finds.push(task);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_assets::{id, root, store};

    fn loaded() -> ap_model::store::AssetStore {
        store(&[root("ar_standard", "bulletweapon", &[]), root("mule", "xmodel", &[])], &[])
    }

    #[test]
    fn ap_lib_16_links_wait_for_the_load_and_open_in_the_order_they_came() {
        let mut links = Links::default();
        links.push("asset://a.xmodel".into());
        links.push("asset://b.xmodel".into());
        assert!(links.take_ready().is_empty(), "nothing opens while the GDTs load");
        links.push("asset://c.xmodel".into());
        links.mark_ready();
        assert_eq!(links.take_ready(), ["asset://a.xmodel", "asset://b.xmodel", "asset://c.xmodel"]);
        assert!(links.take_ready().is_empty(), "each link opens once");
        links.push("asset://d.xmodel".into());
        assert_eq!(links.take_ready(), ["asset://d.xmodel"], "after the load a link opens at once");
    }

    #[test]
    fn ap_boot_18_a_link_opens_the_loaded_asset_or_asks_the_stock_library() {
        let s = loaded();
        assert_eq!(classify("asset://ar_standard.bulletweapon", &s), Outcome::Local(id(&s, "ar_standard")));
        assert_eq!(classify("asset://AR_STANDARD.BulletWeapon", &s), Outcome::Local(id(&s, "ar_standard")), "case is ignored");
        assert_eq!(classify("asset://ar_standard.weapon", &s), Outcome::Local(id(&s, "ar_standard")), "weapon is the family");
        assert_eq!(classify("asset://mule", &s), Outcome::Local(id(&s, "mule")), "no type: any asset of the name");
        assert!(matches!(classify("asset://ar_standard.xmodel", &s), Outcome::Stock(l) if l.name == "ar_standard"), "the wrong type is not it");
        assert!(matches!(classify("asset://gone.material", &s), Outcome::Stock(_)));
        assert_eq!(classify("asset://", &s), Outcome::Malformed);
        assert_eq!(classify("asset://.", &s), Outcome::Malformed);
    }

    #[test]
    fn ap_boot_18_a_copy_link_goes_to_the_copy_dialog_even_for_a_loaded_name() {
        let s = loaded();
        assert!(matches!(classify("asset://ar_standard.bulletweapon?stock=clone", &s), Outcome::Clone(l) if l.stock_clone));
    }

    #[test]
    fn ap_lib_15_only_asset_links_among_the_arguments_are_links() {
        let args = ["C:\\x.gdt", "asset://a.b", "ASSET://c.d?stock=clone", "--flag", "asset://"].map(String::from);
        assert_eq!(links_in(args), ["asset://a.b", "ASSET://c.d?stock=clone", "asset://"]);
    }

    #[test]
    fn ap_lib_17_a_malformed_link_says_what_a_link_is() {
        assert_eq!(
            malformed("asset://"),
            "Apex can't open 'asset://': an asset link is asset://<name>.<type>, e.g. asset://ar_standard.bulletweapon."
        );
    }

    #[test]
    fn ap_lib_18_a_link_nothing_answers_says_where_it_looked() {
        let typed = AssetLink::new("ar_standard", "bulletweapon");
        let untyped = AssetLink::new("ar_standard", "");
        assert_eq!(not_found(&typed, false, false), "There's no bulletweapon named ar_standard in the loaded GDTs.");
        assert_eq!(not_found(&untyped, false, false), "There's no asset named ar_standard in the loaded GDTs.");
        assert_eq!(not_found(&typed, true, false), "There's no bulletweapon named ar_standard in the loaded GDTs or the stock library.");
        assert_eq!(not_found(&untyped, true, false), "There's no asset named ar_standard in the loaded GDTs or the stock library.");
        assert_eq!(
            not_found(&typed, true, true),
            "ar_standard isn't in the loaded GDTs, and the stock library is still being indexed. Open the link again when it is done."
        );
        assert_eq!(not_shipped(&typed), "The game doesn't ship a bulletweapon named ar_standard.");
        assert_eq!(not_shipped(&untyped), "The game doesn't ship an asset named ar_standard.");
        assert_eq!(clone_unavailable(true), "The stock library is still being indexed. Open the link again when it is done.");
        assert_eq!(clone_unavailable(false), "The stock library isn't available, so Apex can't offer a copy of a shipped asset.");
    }
}
