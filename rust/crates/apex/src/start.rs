//! The start page (AP-SHELL-20) and the no-install card (AP-SHELL-21): what the editor area shows with nothing open.
//! Recents that still exist, a card for the session's changes, the keys that start things (read from the command
//! catalogue so they never drift), and, when no Black Ops III install is found, Locate… and sample data.

use ap_model::store::AssetStore;
use titanium::prelude::*;

use crate::commands::Command;
use crate::persist::PersistEvent;
use crate::workbench::{Install, Workbench};

/// How many recent assets the page lists.
pub const RECENT_SHOWN: usize = 10;

/// The commands the hint line names, in order.
const HINTS: [Command; 5] = [Command::QuickOpen, Command::ShowCommands, Command::OpenRecent, Command::NewAsset, Command::SaveAll];

/// "Ctrl+P Go to asset · Ctrl+Shift+P Show all commands · …", each key beside its command's name.
#[cfg(test)]
pub fn hint_line() -> String {
    hints().iter().map(|(keys, name)| format!("{keys} {name}")).collect::<Vec<_>>().join(" · ")
}

/// Each hinted command's key and name (its catalogue name without the ellipsis).
pub fn hints() -> Vec<(String, String)> {
    HINTS.iter().map(|c| (c.gesture_text(), c.info().name.trim_end_matches('…').to_owned())).collect()
}

/// The recent names that still exist, newest first, at most [`RECENT_SHOWN`] (an asset deleted since is skipped).
pub fn recent_assets<T: Copy>(recent: &[String], find: impl Fn(&str) -> Option<T>) -> Vec<(String, T)> {
    recent.iter().filter_map(|n| find(n).map(|id| (n.clone(), id))).take(RECENT_SHOWN).collect()
}

/// The session card's two lines: what changed, and whether it survives closing.
pub fn session_lines(changes: usize, assets: usize, kept: bool) -> (String, &'static str) {
    let headline = if changes == 1 {
        "1 change in this session".to_owned()
    } else {
        let s = if assets == 1 { "" } else { "s" };
        format!("{} changes across {} asset{s}", ap_model::query::group_thousands(changes), ap_model::query::group_thousands(assets))
    };
    (headline, if kept { "Kept across restarts." } else { "Held in memory. Closing Apex discards them." })
}

/// What the editor area shows with no asset open.
pub fn view(bench: &Workbench, cx: &mut Context<Workbench>) -> AnyElement {
    match &bench.install {
        Install::Loading => Card::new().flat()
            .grow()
            .child(EmptyState::new("start", "Loading the install").message("Indexing every GDT the BO3 tools list."))
            .into_any_element(),
        Install::NotFound => not_found(bench, cx),
        Install::Ready { .. } => recent_page(bench, cx),
    }
}

fn recent_page(bench: &Workbench, cx: &mut Context<Workbench>) -> AnyElement {
    let me = cx.entity();
    let Some(document) = bench.document.clone() else {
        return Card::new().flat().grow().into_any_element();
    };
    let d = document.read(cx);
    let store: &AssetStore = &d.store;
    let rows = recent_assets(&d.nav.recent, |n| store.find(n).filter(|id| !store.is_stock(*id)));
    let recent: Vec<AnyElement> = rows
        .iter()
        .enumerate()
        .map(|(i, (name, id))| {
            let (open, id) = (me.clone(), *id);
            let rec = store.record(id);
            let gdt = ap_model::query::short_gdt(store.gdt(rec.gdt()).name());
            // The type's family dot, as the tabs and the Explorer show it; a kindless type keeps the column (AP-SHELL-20).
            ListRow::new(("recent", i), name.clone())
                .tooltip(format!("{name} · {}", store.gdt(rec.gdt()).name()))
                .kind(crate::explorer::kind_of(rec.type_name()))
                .mono()
                .detail(gdt)
                .compact()
                .on_click(move |window, cx| open.update(cx, |b, cx| b.open_asset(id, false, window, cx)))
                .into_any_element()
        })
        .collect();
    let changes = store.session_change_count();
    let assets = store.changed_records().count();
    let kept = bench.persist.read(cx).is_session_kept();
    let session = (changes > 0).then(|| session_card(&me, bench, changes, assets, kept));
    let hint = hstack().gap(Space::S3).children(hints().into_iter().map(|(keys, name)| {
        hstack().gap(Space::S1).align(Align::Center).child(Kbd::new(keys)).child(text(Text::Caption, name).fg(Fg::Muted))
    }));
    Card::new().flat()
        .grow()
        .child(
            vstack()
                .grow()
                .align(Align::Center)
                .justify(Justify::Center)
                .child(
                    vstack()
                        .gap(Space::S4)
                        .width(Width::Dialog560)
                        .child(text(Text::Subhead, "Recent"))
                        .child(if recent.is_empty() {
                            text(Text::Body, "Assets you open appear here.").fg(Fg::Muted).into_any_element()
                        } else {
                            vstack().gap(Space::S0_5).children(recent).into_any_element()
                        })
                        .children(session)
                        .child(hint),
                ),
        )
        .into_any_element()
}

fn session_card(me: &Entity<Workbench>, bench: &Workbench, changes: usize, assets: usize, kept: bool) -> AnyElement {
    let (headline, detail) = session_lines(changes, assets, kept);
    let run = |id: &'static str, label: &'static str, command: Command| {
        let me = me.clone();
        Button::new(id, label).tooltip(command.tip()).size(ControlSize::Compact).on_click(move |_, window, cx| {
            me.update(cx, |b, cx| b.run(command, window, cx));
        })
    };
    let show = {
        let persist = bench.persist.clone();
        Button::new("start-show-changed", "Show changed assets")
            .size(ControlSize::Compact)
            .on_click(move |_, _, cx| persist.update(cx, |_, cx| cx.emit(PersistEvent::ShowChanged)))
    };
    vstack()
        .gap(Space::S2)
        .pad(Space::S3)
        .border(Border::Default)
        .radius(Radius::Lg)
        .child(text(Text::BodyStrong, headline))
        .child(text(Text::Caption, detail).fg(Fg::Muted))
        .child(
            hstack()
                .gap(Space::S2)
                .child(run("start-discard", "Discard all changes", Command::DiscardAll))
                .child(show)
                .child(spacer())
                .child(run("start-save", "Save all", Command::SaveAll).kind(ButtonKind::Primary)),
        )
        .into_any_element()
}

/// "Black Ops III mod tools not found": Locate…, the reason a chosen folder was refused, and sample data.
fn not_found(bench: &Workbench, cx: &mut Context<Workbench>) -> AnyElement {
    let (locate, sample) = (cx.entity(), cx.entity());
    let c = &bench.chrome;
    let mut find = Button::new("locate", "Locate…").kind(ButtonKind::Primary).focus_now(!c.locate_focused.replace(true)).on_click(move |_, _, cx| locate.update(cx, |b, cx| b.locate(cx)));
    if c.locating {
        find = find.busy(true);
    }
    let error = c.locate_error.clone();
    Card::new().flat()
        .grow()
        .child(
            vstack()
                .grow()
                .align(Align::Center)
                .justify(Justify::Center)
                .child(
                    vstack()
                        .gap(Space::S3)
                        .align(Align::Center)
                        .width(Width::Dialog560)
                        .child(text(Text::Display, "Black Ops III mod tools not found"))
                        .child(
                            text(Text::Body, "Apex looks for the Black Ops III folder that holds deffiles and source_data.")
                                .fg(Fg::Muted),
                        )
                        .child(
                            hstack().gap(Space::S2).child(find).child(
                                Button::new("sample-data", "Look around with sample data")
                                    .kind(ButtonKind::Ghost)
                                    .on_click(move |_, window, cx| sample.update(cx, |b, cx| b.look_around(window, cx))),
                            ),
                        )
                        // Two lines are always reserved, so a refusal never shifts the card.
                        .child(
                            vstack()
                                .min_height(ControlSize::Large)
                                .child(text(Text::Caption, error.unwrap_or_default()).intent(Intent::Danger)),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_shell_20_the_hint_line_is_read_from_the_catalogue() {
        assert_eq!(
            hint_line(),
            "Ctrl+P Go to asset · Ctrl+Shift+P Show all commands · Ctrl+E Open recent · Ctrl+N New asset · Ctrl+S Save all"
        );
    }

    #[test]
    fn ap_shell_20_recents_that_still_exist_at_most_ten() {
        let names: Vec<String> = (0..14).map(|i| format!("a{i}")).collect();
        let shown = recent_assets(&names, |n| (n != "a1").then_some(n.len()));
        assert_eq!(shown.len(), RECENT_SHOWN);
        assert_eq!(shown[0].0, "a0");
        assert_eq!(shown[1].0, "a2");
    }

    #[test]
    fn ap_shell_20_the_session_card_words() {
        assert_eq!(session_lines(1, 1, true), ("1 change in this session".to_owned(), "Kept across restarts."));
        assert_eq!(
            session_lines(5, 2, false),
            ("5 changes across 2 assets".to_owned(), "Held in memory. Closing Apex discards them.")
        );
        assert_eq!(session_lines(3, 1, true).0, "3 changes across 1 asset");
    }
}
