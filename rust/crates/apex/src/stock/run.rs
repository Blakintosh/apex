//! The commands the stock library adds or changes (AP-CMD-42, AP-BRW-33, AP-LIB-08): Use in map, Create local copy,
//! Components and Stock sounds, and what every other asset command says when it is aimed at a shipped asset (a stock
//! tab is read-only: it is never renamed, moved, deleted, pinned or compared).

use ap_model::record::RecordId;
use titanium::prelude::*;

use crate::commands::Command;
use crate::workbench::Workbench;

/// Why an edit is refused on a shipped asset.
pub const READ_ONLY: &str = "A shipped asset can't be changed. Create a local copy first.";

/// The asset commands a shipped asset refuses, and the words for each.
fn refusal(command: Command) -> Option<&'static str> {
    match command {
        Command::Rename
        | Command::Duplicate
        | Command::DuplicateTo
        | Command::MoveTo
        | Command::Derive
        | Command::Underive
        | Command::ChangeWeaponClass
        | Command::Delete
        | Command::CutAssets
        | Command::CopyAssets
        | Command::Compare
        | Command::AddProperty
        | Command::UndoAllChanges
        | Command::GoToParent
        | Command::GoToReference => Some(READ_ONLY),
        Command::Pin => Some("Shipped assets aren't pinned."),
        Command::Reveal => Some("A shipped asset isn't in a GDT, so there is nothing to reveal."),
        _ => None,
    }
}

/// Why `command` can't run when the open asset is a shipped one or the stock helper isn't installed; `None` when it
/// can, or the command isn't stock-related.
pub fn reason(bench: &Workbench, command: Command, cx: &App) -> Option<&'static str> {
    let present = bench.stock_ui.stock.as_ref().is_some_and(|s| s.read(cx).can_ask());
    let active = bench.tabs.active_id().filter(|&id| bench.is_stock_id(id, cx));
    match command {
        Command::Components | Command::StockSounds if !present => Some("Stock helper not installed"),
        Command::Components | Command::StockSounds => None,
        Command::UseInMap if !present => Some("Stock helper not installed"),
        Command::UseInMap => match active {
            None => Some("Open a shipped asset first"),
            Some(_) if !bench.stock_ui.stock.as_ref().is_some_and(|s| s.read(cx).use_ok()) => {
                Some("Dragon doesn't carry stock assets here; see Components")
            }
            Some(_) => None,
        },
        Command::CreateLocalCopy if !present => Some("Stock helper not installed"),
        Command::CreateLocalCopy => active.is_none().then_some("Open a shipped asset first"),
        other => active.and(refusal(other)),
    }
}

impl Workbench {
    /// The stock asset a command acts on: the first shipped one among `ids`, else the open tab when it is one.
    fn stock_target(&self, ids: &[RecordId], cx: &App) -> Option<RecordId> {
        ids.iter().copied().find(|&id| self.is_stock_id(id, cx)).or_else(|| self.tabs.active_id().filter(|&id| self.is_stock_id(id, cx)))
    }

    /// Runs a command that is the stock library's own. Returns whether it was one.
    pub(crate) fn run_stock_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.run_stock_aimed(command, &[], window, cx)
    }

    /// [`Workbench::run_stock_command`] for a command aimed at these assets (the Explorer's menu).
    pub(crate) fn run_stock_aimed(&mut self, command: Command, ids: &[RecordId], window: &mut Window, cx: &mut Context<Self>) -> bool {
        match command {
            Command::Components => super::components::open(cx),
            Command::StockSounds => self.open_sounds(window, cx),
            Command::UseInMap | Command::CreateLocalCopy => {
                let Some(id) = self.stock_target(ids, cx) else {
                    self.set_note("Open a shipped asset first.".into(), cx);
                    return true;
                };
                if command == Command::UseInMap {
                    self.open_use_in_map(id, window, cx);
                } else {
                    self.open_clone(id, None, window, cx);
                }
            }
            other => return self.refuse_stock(other, ids, cx),
        }
        true
    }

    /// Any other asset command aimed at a shipped asset says why it can't. Returns whether it was refused.
    pub(crate) fn refuse_stock(&mut self, command: Command, ids: &[RecordId], cx: &mut Context<Self>) -> bool {
        let Some(why) = refusal(command).filter(|_| ids.iter().any(|&id| self.is_stock_id(id, cx))) else { return false };
        self.set_note(why.into(), cx);
        true
    }
}
