//! The start page (AP-SHELL-20) and the no-install card (AP-SHELL-21): what the editor area shows with nothing open.
//! The engraved panther and one line about the install head a centred column; under them the recents that still
//! exist, a card for the session's changes, and the commands that start things, each a row with its key (read from
//! the command catalogue so they never drift). When no Black Ops III install is found: Locate… and sample data.
//!
//! The emblem and its line sit at the same place while the install loads, once it is ready and when none is found, so
//! the page fills in under them and nothing moves.

use ap_model::query::group_thousands;
use ap_model::store::AssetStore;
use titanium::app::{MarkSize, app_mark};
use titanium::prelude::*;

use crate::commands::Command;
use crate::persist::PersistEvent;
use crate::workbench::{Install, Workbench};

/// How many recent assets the page lists.
pub const RECENT_SHOWN: usize = 10;

/// The commands the page offers, in order.
const HINTS: [Command; 5] = [Command::QuickOpen, Command::ShowCommands, Command::OpenRecent, Command::NewAsset, Command::SaveAll];

/// "Ctrl+P Go to asset · Ctrl+Shift+P Show all commands · …", each key beside its command's name.
#[cfg(test)]
pub fn hint_line() -> String {
    hints().iter().map(|(keys, name)| format!("{keys} {name}")).collect::<Vec<_>>().join(" · ")
}

/// Each offered command's key and name (its catalogue name without the ellipsis).
pub fn hints() -> Vec<(String, String)> {
    HINTS.iter().map(|c| (c.gesture_text(), c.info().name.trim_end_matches('…').to_owned())).collect()
}

/// The recent names that still exist, newest first, at most [`RECENT_SHOWN`] (an asset deleted since is skipped).
pub fn recent_assets<T: Copy>(recent: &[String], find: impl Fn(&str) -> Option<T>) -> Vec<(String, T)> {
    recent.iter().filter_map(|n| find(n).map(|id| (n.clone(), id))).take(RECENT_SHOWN).collect()
}

/// The line under the emblem: where the assets come from and how many there are, "Black Ops III · 583 assets ·
/// 12 GDTs" ("Sample data · …" when looking around without an install).
pub fn install_line(sample: bool, assets: usize, gdts: usize) -> String {
    let source = if sample { "Sample data" } else { "Black Ops III" };
    let count = |n: usize, one: &str, many: &str| format!("{} {}", group_thousands(n), if n == 1 { one } else { many });
    format!("{source} · {} · {}", count(assets, "asset", "assets"), count(gdts, "GDT", "GDTs"))
}

/// The session card's two lines: what changed, and whether it survives closing.
pub fn session_lines(changes: usize, assets: usize, kept: bool) -> (String, &'static str) {
    let headline = if changes == 1 {
        "1 change in this session".to_owned()
    } else {
        let s = if assets == 1 { "" } else { "s" };
        format!("{} changes across {} asset{s}", group_thousands(changes), group_thousands(assets))
    };
    (headline, if kept { "Kept across restarts." } else { "Held in memory. Closing Apex discards them." })
}

/// What the editor area shows with no asset open.
pub fn view(bench: &Workbench, cx: &mut Context<Workbench>) -> AnyElement {
    match &bench.install {
        Install::Loading => frame("Loading the install…".to_owned(), Vec::new(), cx),
        Install::NotFound => not_found(bench, cx),
        Install::Ready => recent_page(bench, cx),
    }
}

/// The page's frame: a centred column at a fixed distance from the top (not centred in the height, which would move
/// it as the list under it arrives), the emblem and its line, then `body`. Scrolls in a short window.
fn frame(line: String, body: Vec<AnyElement>, cx: &App) -> AnyElement {
    // The line's slot is one control high in every state, so a state without a line keeps the column's place.
    let head = vstack()
        .gap(Space::S3)
        .align(Align::Center)
        .child(app_mark(MarkSize::Large, cx))
        .child(vstack().min_height(ControlSize::Compact).align(Align::Center).child(text(Text::Caption, line).fg(Fg::Subtle)));
    Card::new()
        .flat()
        .grow()
        .child(
            vstack().grow().scroll("start-page").align(Align::Center).pad(Space::S10).child(
                vstack().gap(Space::S8).width(Width::Dialog560).pad_y(Space::S10).child(head).children(body),
            ),
        )
        .into_any_element()
}

/// A group's quiet heading ("Recent", "Start"), in line with its rows' dots.
fn group(heading: &'static str, rows: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    vstack()
        .gap(Space::S1)
        .child(hstack().pad_x(Space::S3).child(text(Text::Caption, heading).fg(Fg::Subtle)))
        .children(rows)
        .into_any_element()
}

/// The type's mark before a recent asset's name, as the tabs and the Explorer show it: its icon or 2-char micro-code
/// tile tinted in its family's hue, or its family dot when neither applies.
fn type_mark(row: ListRow, type_name: &str) -> ListRow {
    let kind = crate::explorer::kind_of(type_name);
    if let Some(icon) = crate::explorer::icon_of(type_name) {
        row.leading(Glyph::new(icon, None, type_name.to_owned()).kind(kind))
    } else if let Some(code) = crate::explorer::code_of(type_name) {
        row.leading(Glyph::code(code, kind, type_name.to_owned()))
    } else {
        row.kind(kind)
    }
}

fn recent_page(bench: &Workbench, cx: &mut Context<Workbench>) -> AnyElement {
    let me = cx.entity();
    let Some(document) = bench.document.clone() else {
        return frame(String::new(), Vec::new(), cx);
    };
    let d = document.read(cx);
    let store: &AssetStore = &d.store;
    let line = install_line(bench.chrome.sample, store.len(), store.gdts().count());
    let rows = recent_assets(&d.nav.recent, |n| store.find(n).filter(|id| !store.is_stock(*id)));
    // Mono name at the left, the short GDT name as a quieter suffix at the right: the suffixes form one column.
    let recent: Vec<AnyElement> = rows
        .iter()
        .enumerate()
        .map(|(i, (name, id))| {
            let (open, id) = (me.clone(), *id);
            let rec = store.record(id);
            let gdt = ap_model::query::short_gdt(store.gdt(rec.gdt()).name());
            let row = ListRow::new(("recent", i), name.clone())
                .tooltip(format!("{name} · {}", store.gdt(rec.gdt()).name()))
                .mono()
                .compact()
                .trailing(text(Text::Caption, gdt).fg(Fg::Subtle))
                .on_click(move |window, cx| open.update(cx, |b, cx| b.open_asset(id, false, window, cx)));
            type_mark(row, rec.type_name()).into_any_element()
        })
        .collect();
    let recent = if recent.is_empty() {
        vec![hstack().pad_x(Space::S3).child(text(Text::Body, "Assets you open appear here.").fg(Fg::Muted)).into_any_element()]
    } else {
        recent
    };
    let changes = store.session_change_count();
    let assets = store.changed_records().count();
    let kept = bench.persist.read(cx).is_session_kept();
    let session = (changes > 0).then(|| session_card(&me, bench, changes, assets, kept));
    let mut body = vec![group("Recent", recent)];
    body.extend(session);
    body.push(group("Start", start_rows(&me, bench, cx)));
    frame(line, body, cx)
}

/// The commands that start things, one row each: the name, its key as a keycap, and a click that runs it. One that
/// can't run now (Save all with nothing to save) is dimmed, says why, and does nothing.
fn start_rows(me: &Entity<Workbench>, bench: &Workbench, cx: &App) -> Vec<AnyElement> {
    HINTS
        .iter()
        .zip(hints())
        .enumerate()
        .map(|(i, (&command, (keys, name)))| {
            // `kind(None)` keeps the dot's column, so these names line up with the recents' above.
            let row = ListRow::new(("start-command", i), name).compact().kind(None).trailing(Kbd::chord(keys));
            match crate::dialogs::reason(bench, command, cx) {
                Some(why) => row.dimmed(true).tooltip(why),
                None => {
                    let me = me.clone();
                    row.on_click(move |window, cx| me.update(cx, |b, cx| b.run(command, window, cx)))
                }
            }
            .into_any_element()
        })
        .collect()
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
        .radius(Radius::Sm)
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

/// "Black Ops III mod tools not found": Locate…, the reason a chosen folder was refused, and sample data. Under the
/// same emblem as the start page, so locating an install fills the page in without moving it.
fn not_found(bench: &Workbench, cx: &mut Context<Workbench>) -> AnyElement {
    let (locate, sample) = (cx.entity(), cx.entity());
    let c = &bench.chrome;
    let mut find = Button::new("locate", "Locate…").kind(ButtonKind::Primary).focus_now(!c.locate_focused.replace(true)).on_click(move |_, _, cx| locate.update(cx, |b, cx| b.locate(cx)));
    if c.locating {
        find = find.busy(true);
    }
    let error = c.locate_error.clone();
    let card = vstack()
        .gap(Space::S3)
        .align(Align::Center)
        .child(text(Text::Display, "Black Ops III mod tools not found"))
        .child(text(Text::Body, "Apex looks for the Black Ops III folder that holds deffiles and source_data.").fg(Fg::Muted))
        .child(
            hstack().gap(Space::S2).child(find).child(
                Button::new("sample-data", "Look around with sample data")
                    .kind(ButtonKind::Ghost)
                    .on_click(move |_, window, cx| sample.update(cx, |b, cx| b.look_around(window, cx))),
            ),
        )
        // Two lines are always reserved, so a refusal never shifts the card.
        .child(vstack().min_height(ControlSize::Large).child(text(Text::Caption, error.unwrap_or_default()).intent(Intent::Danger)));
    frame(String::new(), vec![card.into_any_element()], cx)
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

    #[test]
    fn ap_shell_20_the_install_line_counts_assets_and_gdts() {
        assert_eq!(install_line(false, 583, 12), "Black Ops III · 583 assets · 12 GDTs");
        assert_eq!(install_line(false, 12_345, 1), "Black Ops III · 12,345 assets · 1 GDT");
        assert_eq!(install_line(true, 1, 2), "Sample data · 1 asset · 2 GDTs");
        assert_eq!(install_line(true, 0, 0), "Sample data · 0 assets · 0 GDTs");
    }
}
