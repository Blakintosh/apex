//! The Explorer: the install's GDTs, each opening to its assets (AP-BRW). Grouped by GDT file, collapsed by default,
//! rows built only for expanded groups.

use std::collections::HashSet;

use ap_model::record::RecordId;
use titanium::prelude::*;

/// One GDT as the Explorer lists it.
pub struct GdtGroup {
    /// The short name, `zm_weapons`.
    pub short: SharedString,
    /// Relative to the install, `source_data/zm_weapons.gdt`.
    pub name: SharedString,
    /// Records with their names and types, in file order.
    pub assets: Vec<(RecordId, SharedString, SharedString)>,
}

/// What a row points at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowRef {
    Group(usize),
    Asset(usize, usize),
}

#[derive(Default)]
pub struct Explorer {
    pub groups: Vec<GdtGroup>,
    expanded: HashSet<usize>,
    rows: Vec<RowRef>,
    pub selected: Option<(usize, usize)>,

}

impl Explorer {
    pub fn set_groups(&mut self, groups: Vec<GdtGroup>) {
        self.groups = groups;
        self.expanded.clear();
        self.selected = None;
        self.rebuild();
    }

    pub fn asset_count(&self) -> usize {
        self.groups.iter().map(|g| g.assets.len()).sum()
    }

    fn rebuild(&mut self) {
        self.rows.clear();
        for (g, group) in self.groups.iter().enumerate() {
            self.rows.push(RowRef::Group(g));
            if self.expanded.contains(&g) {
                self.rows.extend((0..group.assets.len()).map(|a| RowRef::Asset(g, a)));
            }
        }
    }

    /// Applies a tree event; returns the asset to open when one was activated or selected.
    pub fn handle(&mut self, event: TreeEvent, cx: &mut Context<Self>) -> Option<RecordId> {
        let opened = match event {
            TreeEvent::ToggleGroup { index } | TreeEvent::Activate { index } | TreeEvent::Select { index, .. }
                if matches!(self.rows.get(index), Some(RowRef::Group(_))) =>
            {
                if let Some(RowRef::Group(g)) = self.rows.get(index).copied() {
                    if !self.expanded.remove(&g) {
                        self.expanded.insert(g);
                    }
                    self.rebuild();
                }
                None
            }
            TreeEvent::Select { index, .. } | TreeEvent::Activate { index } => match self.rows.get(index) {
                Some(RowRef::Asset(g, a)) => {
                    self.selected = Some((*g, *a));
                    self.groups.get(*g).and_then(|group| group.assets.get(*a)).map(|(id, _, _)| *id)
                }
                _ => None,
            },
            _ => None,
        };
        cx.notify();
        opened
    }
}

impl TreeSource for Explorer {
    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn row(&self, index: usize, _cx: &App) -> Option<TreeRow> {
        match *self.rows.get(index)? {
            RowRef::Group(g) => {
                let group = self.groups.get(g)?;
                Some(TreeRow::Header { label: group.short.clone(), count: group.assets.len(), collapsed: !self.expanded.contains(&g) })
            }
            RowRef::Asset(g, a) => {
                let (_, name, kind) = self.groups.get(g)?.assets.get(a)?;
                Some(TreeRow::Item {
                    key: format!("{g}:{a}").into(),
                    title: name.clone(),
                    subtitle: None,
                    favourite: false,
                    selected: self.selected == Some((g, a)),
                    cells: vec![Cell::Text { text: kind.clone(), fg: Fg::Subtle, mono: false }],
                })
            }
        }
    }

    fn context_menu(&self, _index: usize, _cx: &App) -> Vec<MenuEntry> {
        Vec::new()
    }
}
